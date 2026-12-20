//! Local subscription edits.
//!
//! Without `proxy.subscription-store` the revision covers the entire main
//! configuration and edits splice the main file. With a store, the main file
//! and its includes stay read-only, edits land in the store fragment, and the
//! revision is the SHA-256 of the store content (missing store = empty).
use super::subscription::Subscription;
use crate::Config;
use kdl::KdlDocument;
use serde_json::{Value, json};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Component, Path, PathBuf},
};
const IO: &str = "cannot access local configuration";
const CONFLICT: &str = "configuration revision changed";
const READ_ONLY: &str = "configuration with proxy includes is read-only";
const DUPLICATE: &str = "duplicate subscription name";
const INVALID_STORE: &str = "invalid subscription store";
const LIMIT: usize = 8 * 1024 * 1024;
// Keep all reads and the rename relative to the same locked directory inode.
struct Target {
    directory: File,
    path: PathBuf,
}
fn pinned(file: &File) -> PathBuf {
    format!("/proc/self/fd/{}", file.as_raw_fd()).into()
}
impl Target {
    fn open(path: &Path) -> Result<Self, &'static str> {
        let mut directory =
            File::open(if path.is_absolute() { "/" } else { "." }).map_err(|_| IO)?;
        for part in path.parent().ok_or(IO)?.components() {
            let name = match part {
                Component::RootDir | Component::CurDir => continue,
                Component::ParentDir => std::ffi::OsStr::new(".."),
                Component::Normal(n) => n,
                _ => return Err(IO),
            };
            directory = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
                .open(pinned(&directory).join(name))
                .map_err(|_| IO)?;
        }
        let path = pinned(&directory).join(path.file_name().ok_or(IO)?);
        Ok(Self { directory, path })
    }
    /// Read the target if it exists. A missing file is `None`; every other
    /// refusal (symlink, hard link, loose permissions, wrong owner, oversize,
    /// non-regular file) is `IO`.
    fn read_optional(&self) -> Result<Option<(String, u64)>, &'static str> {
        let file = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY)
            .open(&self.path)
        {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(IO),
        };
        let meta = file.metadata().map_err(|_| IO)?;
        if !meta.is_file()
            || meta.nlink() != 1
            || meta.mode() & 0o022 != 0
            || meta.uid() != unsafe { libc::geteuid() }
            || meta.len() > LIMIT as u64
        {
            return Err(IO);
        }
        let mut text = String::new();
        file.take(LIMIT as u64 + 1)
            .read_to_string(&mut text)
            .map_err(|_| IO)?;
        if text.len() > LIMIT {
            return Err(IO);
        }
        Ok(Some((text, meta.ino())))
    }
    fn read(&self) -> Result<(String, u64), &'static str> {
        self.read_optional()?.ok_or(IO)
    }
}
fn summary(config: Config, revision: String) -> Result<Value, &'static str> {
    let names = config
        .proxy
        .ok_or("missing proxy block")?
        .subscriptions
        .into_iter()
        .map(|s| s.name)
        .collect::<Vec<_>>();
    Ok(json!({"schema_version":1,"revision":revision,"subscriptions":names}))
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(bytes))
}

fn check_directory(directory: &File) -> Result<(), &'static str> {
    let meta = directory.metadata().map_err(|_| IO)?;
    if meta.mode() & 0o022 != 0 || meta.uid() != unsafe { libc::geteuid() } {
        return Err(IO);
    }
    Ok(())
}

fn lock_directory(directory: &File) -> Result<(), &'static str> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        match directory.try_lock() {
            Ok(()) => return Ok(()),
            Err(std::fs::TryLockError::WouldBlock) => {
                std::thread::sleep(std::time::Duration::from_millis(20));
                if std::time::Instant::now() >= deadline {
                    return Err(IO);
                }
            }
            Err(_) => return Err(IO),
        }
    }
}

fn directory_identity(directory: &File) -> Result<(u64, u64), &'static str> {
    let meta = directory.metadata().map_err(|_| IO)?;
    Ok((meta.dev(), meta.ino()))
}

/// Why a store merge was refused. Local CLI callers only see a stable string;
/// `Config::load` keeps the original validation error stage.
enum MergeError {
    Duplicate,
    Store,
    Config(crate::Error),
}

fn invalid_for(token: Option<&str>) -> &'static str {
    if token.is_some() {
        "forbidden"
    } else {
        "invalid configuration"
    }
}

fn open_store(path: &Path) -> Result<Target, &'static str> {
    let target = Target::open(path)?;
    check_directory(&target.directory)?;
    Ok(target)
}

/// Parse a store fragment: top-level `subscription` nodes only, no schema,
/// proxy or include nodes. The fragment is decoded through the same KDL schema
/// as the main file so a store cannot smuggle in fields the schema rejects.
fn parse_store(text: &str, directory: &File) -> Result<Vec<Subscription>, MergeError> {
    let document = KdlDocument::parse_v2(text).map_err(|_| MergeError::Store)?;
    if document
        .nodes()
        .iter()
        .any(|node| node.name().value() != "subscription")
    {
        return Err(MergeError::Store);
    }
    let wrapped = format!(
        "schema 1\nmanagement {{ listen \"127.0.0.1:1\"; token \"0123456789abcdef0123456789abcdef\"; }}\ndns {{ upstream \"192.0.2.1:53\"; }}\nlan {{ enabled #true; interface \"lan0\"; address \"192.168.1.1/24\"; pool-start \"192.168.1.5\"; pool-end \"192.168.1.50\"; lease-path \"/tmp/test.leases\"; }}\nproxy {{ default \"reject\"; {text} }}"
    );
    let (config, _, _) = crate::kdl_config::load_local_unvalidated(&wrapped, directory)
        .map_err(|_| MergeError::Store)?;
    Ok(config
        .proxy
        .map(|proxy| proxy.subscriptions)
        .unwrap_or_default())
}

fn merge_store_config(
    config: &mut Config,
    store_text: &str,
    directory: &File,
) -> Result<(), MergeError> {
    let store = parse_store(store_text, directory)?;
    let proxy = config.proxy.as_mut().ok_or(MergeError::Store)?;
    let mut seen = std::collections::HashSet::new();
    for subscription in proxy.subscriptions.iter().chain(store.iter()) {
        if !seen.insert(subscription.name.clone()) {
            return Err(MergeError::Duplicate);
        }
    }
    proxy.subscriptions.extend(store);
    config.validate().map_err(MergeError::Config)
}

/// Merge the writable subscription store into a loaded configuration.
///
/// `Config::load` calls this after decoding the main file (and its includes)
/// without validation: a main rule may reference `group:<store-subscription>`,
/// which only exists after the merge. A missing store is an empty store; the
/// store must be an owner-only regular file in an owner-only directory, and
/// the merged configuration is validated before returning.
pub fn merge_store(config: &mut Config, store_path: &Path) -> Result<(), crate::Error> {
    let store_error = || crate::Error::new("config_proxy", "invalid subscription store");
    if config
        .proxy
        .as_ref()
        .and_then(|proxy| proxy.subscription_store.as_deref())
        != Some(store_path)
    {
        return Err(store_error());
    }
    let store = Target::open(store_path).map_err(|_| store_error())?;
    check_directory(&store.directory).map_err(|_| store_error())?;
    let text = store
        .read_optional()
        .map_err(|_| store_error())?
        .map(|value| value.0)
        .unwrap_or_default();
    merge_store_config(config, &text, &store.directory).map_err(|error| match error {
        MergeError::Duplicate => crate::Error::new("config_proxy", "duplicate subscription name"),
        MergeError::Store => store_error(),
        MergeError::Config(error) => error,
    })
}

pub fn list(path: &Path) -> Result<Value, &'static str> {
    read_summary(path, None)
}

fn read_summary(path: &Path, token: Option<&str>) -> Result<Value, &'static str> {
    let target = Target::open(path)?;
    let (text, _) = target.read()?;
    let (mut config, main_revision, _) = load_main_unvalidated(&text, &target.directory, token)?;
    let Some(store_path) = config
        .proxy
        .as_ref()
        .and_then(|proxy| proxy.subscription_store.clone())
    else {
        config.validate().map_err(|_| invalid_for(token))?;
        return summary(config, main_revision);
    };
    let store = open_store(&store_path).map_err(|_| INVALID_STORE)?;
    let store_text = store
        .read_optional()
        .map_err(|_| INVALID_STORE)?
        .map(|value| value.0)
        .unwrap_or_default();
    let revision = sha256_hex(store_text.as_bytes());
    merge_store_config(&mut config, &store_text, &store.directory).map_err(
        |error| match error {
            MergeError::Duplicate => DUPLICATE,
            MergeError::Store => INVALID_STORE,
            MergeError::Config(_) => invalid_for(token),
        },
    )?;
    summary(config, revision)
}
pub fn update(
    path: &Path,
    name: &str,
    expected: &str,
    input: Option<&Path>,
) -> Result<Value, &'static str> {
    transaction(path, name, expected, None, || {
        input
            .map(|path| Target::open(path)?.read().map(|v| v.0))
            .transpose()
    })
}

// An HTTP request can supply only the fragment, never a filesystem path.
pub fn managed(
    path: &Path,
    expected_token: &str,
    change: Option<(&str, &str, Option<&str>)>,
) -> Result<Value, &'static str> {
    if let Some((name, expected, body)) = change {
        return transaction(path, name, expected, Some(expected_token), || {
            Ok(body.map(str::to_owned))
        });
    }
    read_summary(path, Some(expected_token))
}

fn load(
    text: &str,
    directory: &File,
    token: Option<&str>,
) -> Result<(Config, String, bool), &'static str> {
    let invalid = invalid_for(token);
    let loaded = crate::kdl_config::load_local(text, directory).map_err(|_| invalid)?;
    let config = &loaded.0;
    if let Some(expected) = token
        && (config.management.token != expected
            || config.proxy.as_ref().and_then(|p| p.manage_subscriptions) != Some(true))
    {
        return Err("forbidden");
    }
    Ok(loaded)
}

/// Decode the main configuration without validating it, so a store can be
/// discovered even when a main rule references a `group:` the store supplies.
fn load_main_unvalidated(
    text: &str,
    directory: &File,
    token: Option<&str>,
) -> Result<(Config, String, bool), &'static str> {
    let loaded = crate::kdl_config::load_local_unvalidated(text, directory)
        .map_err(|_| invalid_for(token))?;
    if let Some(expected) = token
        && (loaded.0.management.token != expected
            || loaded.0.proxy.as_ref().and_then(|p| p.manage_subscriptions) != Some(true))
    {
        return Err("forbidden");
    }
    Ok(loaded)
}

fn transaction(
    path: &Path,
    name: &str,
    expected: &str,
    token: Option<&str>,
    input: impl FnOnce() -> Result<Option<String>, &'static str>,
) -> Result<Value, &'static str> {
    let target = Target::open(path)?;
    let directory = &target.directory;
    check_directory(directory)?;
    // Bound contention before reading permissions or accepting a revision.
    lock_directory(directory)?;
    let (before, inode) = target.read()?;
    let (config, _, _) = load_main_unvalidated(&before, directory, token)?;
    if let Some(store_path) = config
        .proxy
        .as_ref()
        .and_then(|proxy| proxy.subscription_store.clone())
    {
        let main_identity = directory_identity(directory)?;
        return store_transaction(
            &config,
            &store_path,
            main_identity,
            name,
            expected,
            token,
            input,
        );
    }
    // Check the current local authorization under the same lock as the CAS.
    let (_, revision, included) = load(&before, directory, token)?;
    if included {
        return Err(READ_ONLY);
    }
    if revision != expected {
        return Err(CONFLICT);
    }
    let body = input()?;
    let after = super::sub_edit::edit(&before, name, body.as_deref())
        .map_err(|_| "invalid subscription change")?;
    if after.len() > LIMIT {
        return Err("configuration too large");
    }
    let (config, revision, included) = load(&after, directory, None)?;
    if included {
        return Err(READ_ONLY);
    }
    let result = summary(config, revision)?;
    let mut temp = tempfile::NamedTempFile::new_in(pinned(directory)).map_err(|_| IO)?;
    temp.as_file()
        .set_permissions(std::fs::Permissions::from_mode(0o600))
        .map_err(|_| IO)?;
    temp.write_all(after.as_bytes()).map_err(|_| IO)?;
    temp.as_file().sync_all().map_err(|_| IO)?;
    if target.read()? != (before, inode) {
        return Err(CONFLICT);
    }
    temp.persist(&target.path).map_err(|_| IO)?;
    directory
        .sync_all()
        .map_err(|_| "configuration saved but directory sync failed")?;
    Ok(result)
}

/// Edit the store fragment under the store directory lock. The main file and
/// its includes are never written; they are read once to authorize the change
/// and to validate the merged result.
fn store_transaction(
    main: &Config,
    store_path: &Path,
    main_identity: (u64, u64),
    name: &str,
    expected: &str,
    token: Option<&str>,
    input: impl FnOnce() -> Result<Option<String>, &'static str>,
) -> Result<Value, &'static str> {
    let store = open_store(store_path).map_err(|_| INVALID_STORE)?;
    // The store may share its directory with the main file; locking the same
    // directory twice through two file descriptions would block on ourselves.
    if directory_identity(&store.directory)? != main_identity {
        lock_directory(&store.directory)?;
    }
    let before = store.read_optional().map_err(|_| INVALID_STORE)?;
    let text = before
        .as_ref()
        .map(|value| value.0.clone())
        .unwrap_or_default();
    if sha256_hex(text.as_bytes()) != expected {
        return Err(CONFLICT);
    }
    let body = input()?;
    let after = super::sub_edit::edit_store(&text, name, body.as_deref())
        .map_err(|_| "invalid subscription change")?;
    if after.len() > LIMIT {
        return Err("configuration too large");
    }
    let mut merged = main.clone();
    merge_store_config(&mut merged, &after, &store.directory).map_err(|error| match error {
        MergeError::Duplicate => DUPLICATE,
        // The new fragment did not decode: the request is the invalid part.
        MergeError::Store => "invalid subscription change",
        MergeError::Config(_) => invalid_for(token),
    })?;
    let result = summary(merged, sha256_hex(after.as_bytes()))?;
    let mut temp = tempfile::NamedTempFile::new_in(pinned(&store.directory)).map_err(|_| IO)?;
    temp.as_file()
        .set_permissions(std::fs::Permissions::from_mode(0o600))
        .map_err(|_| IO)?;
    temp.write_all(after.as_bytes()).map_err(|_| IO)?;
    temp.as_file().sync_all().map_err(|_| IO)?;
    let current = store.read_optional().map_err(|_| INVALID_STORE)?;
    let unchanged = match (&before, &current) {
        (None, None) => true,
        (Some((old_text, old_inode)), Some((new_text, new_inode))) => {
            old_text == new_text && old_inode == new_inode
        }
        _ => false,
    };
    if !unchanged {
        return Err(CONFLICT);
    }
    temp.persist(&store.path).map_err(|_| IO)?;
    store
        .directory
        .sync_all()
        .map_err(|_| "configuration saved but directory sync failed")?;
    Ok(result)
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    const BASE: &str = r#"schema 1
management { listen "127.0.0.1:8000"; token "01234567890123456789012345678901"; }
dns { upstream "192.0.2.1:53"; }
lan { enabled #true; interface "lan0"; address "192.168.1.1/24"; pool-start "192.168.1.5"; pool-end "192.168.1.50"; lease-path "/tmp/test.leases"; }
proxy { default "reject"; /* 留存 */ }
"#;

    const TOKEN: &str = "01234567890123456789012345678901";
    const FRAGMENT: &str =
        r#"subscription "feed" { url "https://example.org/private"; interval-secs 60; }"#;
    fn revision(text: &str) -> String {
        use sha2::{Digest, Sha256};
        format!("{:x}", Sha256::digest(text))
    }

    #[test]
    fn large_single_file_keeps_its_revision() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("main.kdl");
        let text = format!("{BASE}//{}", "x".repeat(4 * 1024 * 1024));
        fs::write(&path, &text).unwrap();
        assert!(Config::load(&path).is_ok());
        assert_eq!(list(&path).unwrap()["revision"], revision(&text));
    }

    #[test]
    fn includes_are_merged_authorized_and_read_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config");
        let part = dir.path().join("part.kdl");
        let main = BASE.replace(
            "/* 留存 */",
            &format!(
                r#"{}; include "part.kdl";"#,
                FRAGMENT.replace("feed", "local")
            ),
        );
        let contents = format!("manage-subscriptions #true; {FRAGMENT}\n");
        fs::write(&path, &main).unwrap();
        fs::write(&part, &contents).unwrap();
        let first = list(&path).unwrap();
        assert_eq!(first["subscriptions"], json!(["local", "feed"]));
        assert_eq!(managed(&path, TOKEN, None).unwrap(), first);
        assert!(!first.to_string().contains("private"));
        assert_eq!(managed(&path, "wrong", None), Err("forbidden"));
        let rev = first["revision"].as_str().unwrap();
        for name in ["local", "feed"] {
            for body in [None, Some(FRAGMENT)] {
                let change = Some((name, rev, body));
                assert_eq!(managed(&path, "wrong", change), Err("forbidden"));
                assert_eq!(managed(&path, TOKEN, change), Err(READ_ONLY));
                assert_eq!(
                    update(&path, name, rev, body.map(|_| part.as_path())),
                    Err(READ_ONLY)
                );
            }
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), main);
        assert_eq!(fs::read_to_string(&part).unwrap(), contents);
        fs::write(&part, contents.replace("private", "changed")).unwrap();
        let second = managed(&path, TOKEN, None).unwrap();
        assert_ne!(second["revision"], first["revision"]);
        assert_eq!(second, list(&path).unwrap());
        fs::write(&part, FRAGMENT).unwrap();
        assert_eq!(managed(&path, TOKEN, None), Err("forbidden"));
        assert_eq!(
            managed(&path, TOKEN, Some(("feed", rev, None))),
            Err("forbidden")
        );
    }

    #[test]
    fn external_save_after_initial_check_aborts_publication() {
        for replace in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("config");
            fs::write(&path, BASE).unwrap();
            let external = if replace {
                BASE.to_owned()
            } else {
                format!("// saved locally\n{BASE}")
            };
            let result = transaction(&path, "feed", &revision(BASE), None, || {
                if replace {
                    let other = dir.path().join("external");
                    fs::write(&other, &external).unwrap();
                    fs::rename(other, &path).unwrap();
                } else {
                    fs::write(&path, &external).unwrap();
                }
                Ok(Some(FRAGMENT.to_owned()))
            });
            assert_eq!(result, Err(CONFLICT));
            assert_eq!(fs::read_to_string(&path).unwrap(), external);
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        }
    }
    #[test]
    fn managed_requires_current_local_permission_before_cas() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config");
        let enabled = BASE.replace("default", "manage-subscriptions #true; default");
        let rev = revision(&enabled);
        for disabled in [
            BASE.into(),
            enabled.replace("#true; default", "#false; default"),
            enabled.replace(TOKEN, "11111111111111111111111111111111"),
        ] {
            fs::write(&path, &disabled).unwrap();
            for change in [
                None,
                Some(("feed", rev.as_str(), Some(FRAGMENT))),
                Some(("feed", rev.as_str(), None)),
            ] {
                assert_eq!(managed(&path, TOKEN, change), Err("forbidden"));
            }
            assert_eq!(fs::read_to_string(&path).unwrap(), disabled);
        }
    }
    #[test]
    fn managed_changes_preserve_local_port_rules() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config");
        let input = BASE.replace(
            "default",
            r#"manage-subscriptions #true;
            rule {
                network "udp"; dscp 0
                exclude-source-port "5000-5010"; exclude-source-port "65535"
                exclude-port "80"; exclude-port "440-443"; exclude-port "80"
                exclude-source "192.0.2.1"; exclude-source "2001:db8::/32"
                exclude-destination "198.51.100.0/24"; exclude-destination "2001:db8:1::1"
                action "reject"
            }
            rule { action "direct"; }
            default"#,
        );
        fs::write(&path, input).unwrap();
        let read_rules = || {
            crate::Config::parse(&fs::read_to_string(&path).unwrap())
                .unwrap()
                .proxy
                .unwrap()
                .rules
        };
        let original = read_rules();
        assert_eq!(original[0].exclude_ports, ["80", "440-443", "80"]);
        assert!(original[1].exclude_ports.is_empty());
        assert_eq!(original[0].dscp, Some(0));
        assert_eq!(original[1].dscp, None);
        assert_eq!(original[0].exclude_source_ports, ["5000-5010", "65535"]);
        assert_eq!(original[0].exclude_sources, ["192.0.2.1", "2001:db8::/32"]);
        assert_eq!(
            original[0].exclude_destinations,
            ["198.51.100.0/24", "2001:db8:1::1"]
        );
        assert!(original[1].exclude_sources.is_empty());
        assert!(original[1].exclude_destinations.is_empty());
        let mut current = managed(&path, TOKEN, None).unwrap();
        let replacement = FRAGMENT.replace("private", "updated");
        for change in [Some(FRAGMENT), Some(replacement.as_str()), None] {
            let revision = current["revision"].as_str().unwrap();
            let next = managed(&path, TOKEN, Some(("feed", revision, change))).unwrap();
            assert_ne!(next["revision"].as_str().unwrap(), revision);
            current = next;
            assert_eq!(read_rules(), original);
        }
    }
    #[test]
    fn managed_edit_is_atomic_and_redacted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config");
        fs::write(
            &path,
            BASE.replace("default", "manage-subscriptions #true; default"),
        )
        .unwrap();
        let first = managed(&path, TOKEN, None).unwrap();
        let rev = first["revision"].as_str().unwrap();
        let put = || managed(&path, TOKEN, Some(("feed", rev, Some(FRAGMENT))));
        let result = std::thread::scope(|scope| {
            let other = scope.spawn(put);
            [put(), other.join().unwrap()]
        });
        assert!(result.contains(&Err(CONFLICT)));
        let saved = result.into_iter().find_map(Result::ok).unwrap();
        assert_eq!(saved["subscriptions"], json!(["feed"]));
        assert!(!saved.to_string().contains("private"));
        let rev = saved["revision"].as_str().unwrap();
        assert_eq!(
            managed(&path, TOKEN, Some(("feed", rev, Some("private {")))),
            Err("invalid subscription change")
        );
        assert_eq!(managed(&path, TOKEN, None).unwrap(), saved);
        let deleted = managed(&path, TOKEN, Some(("feed", rev, None))).unwrap();
        assert_eq!(deleted["subscriptions"], json!([]));
        assert_eq!(list(&path).unwrap(), deleted);
    }
    #[test]
    fn rejects_unsafe_files_and_paths() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("config");
        fs::write(&path, BASE).unwrap();
        let alias = d.path().join("alias");
        fs::hard_link(&path, &alias).unwrap();
        assert_eq!(list(&path), Err(IO));
        let sub = d.path().join("dir");
        fs::create_dir(&sub).unwrap();
        let config = sub.join("config");
        fs::write(&config, BASE).unwrap();
        let link = d.path().join("via-link");
        std::os::unix::fs::symlink(&sub, &link).unwrap();
        assert_eq!(list(&link.join("config")), Err(IO));
        fs::set_permissions(&config, fs::Permissions::from_mode(0o666)).unwrap();
        assert_eq!(list(&config), Err(IO));
        fs::set_permissions(&config, fs::Permissions::from_mode(0o600)).unwrap();
        fs::set_permissions(&sub, fs::Permissions::from_mode(0o777)).unwrap();
        assert_eq!(update(&config, "feed", &revision(BASE), None), Err(IO));
        assert_eq!(fs::read_to_string(&config).unwrap(), BASE);
    }
    #[test]
    fn pinned_target_ignores_parent_replacement() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("dir");
        fs::create_dir(&dir).unwrap();
        let path = dir.join("config");
        fs::write(&path, BASE).unwrap();
        let target = Target::open(&path).unwrap();
        fs::rename(&dir, d.path().join("original")).unwrap();
        fs::create_dir(&dir).unwrap();
        fs::write(&path, "unrelated").unwrap();
        assert_eq!(target.read().unwrap().0, BASE);
    }
    #[test]
    fn concurrent_update() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("config");
        fs::write(&path, BASE).unwrap();
        let input = d.path().join("input");
        fs::write(
            &input,
            r#"subscription "feed" { url "https://example.org/private"; interval-secs 60; }"#,
        )
        .unwrap();
        let rev = revision(BASE);
        let write = || update(&path, "feed", &rev, Some(&input));
        let results = std::thread::scope(|scope| {
            let a = scope.spawn(write);
            let b = write();
            [a.join().unwrap(), b]
        });
        assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
        assert!(results.contains(&Err(CONFLICT)));
        let output = list(&path).unwrap();
        assert!(!output.to_string().contains("private"));
        assert_eq!(output["subscriptions"], json!(["feed"]));
        assert_eq!(path.metadata().unwrap().mode() & 0o777, 0o600);
        let current = output["revision"].as_str().unwrap();
        fs::write(&input, "invalid private").unwrap();
        assert!(update(&path, "feed", current, Some(&input)).is_err());
        assert_eq!(list(&path).unwrap(), output);
        let link = d.path().join("link");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(update(&link, "feed", current, None).is_err());
        assert_eq!(
            update(&path, "feed", current, None).unwrap()["subscriptions"],
            json!([])
        );
    }

    // --- subscription-store -------------------------------------------------

    fn store_base(store: &Path) -> String {
        BASE.replace(
            "proxy { default \"reject\"; /* 留存 */ }",
            &format!(
                "proxy {{ manage-subscriptions #true; subscription-store {:?}; subscription \"main-feed\" {{ url \"https://example.invalid/main-feed\"; interval-secs 60; }}; default \"reject\"; }}",
                store.display().to_string()
            ),
        )
    }

    const STORE_SUB: &str =
        r#"subscription "extra" { url "https://example.invalid/private-feed"; interval-secs 60; }"#;

    #[test]
    fn store_first_put_creates_a_private_fragment_and_never_writes_main() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config");
        let store = dir.path().join("subscriptions.kdl");
        let main = store_base(&store);
        fs::write(&path, &main).unwrap();
        let initial = list(&path).unwrap();
        // A missing store is an empty store: the empty-string digest is stable.
        assert_eq!(initial["revision"], revision(""));
        assert_eq!(initial["subscriptions"], json!(["main-feed"]));
        assert!(!store.exists());
        let put = managed(
            &path,
            TOKEN,
            Some((
                "extra",
                initial["revision"].as_str().unwrap(),
                Some(STORE_SUB),
            )),
        )
        .unwrap();
        assert_eq!(put["subscriptions"], json!(["main-feed", "extra"]));
        assert_eq!(put["revision"], revision(STORE_SUB));
        assert_eq!(fs::read_to_string(&store).unwrap(), STORE_SUB);
        assert_eq!(store.metadata().unwrap().mode() & 0o777, 0o600);
        assert_eq!(fs::read_to_string(&path).unwrap(), main);
        assert!(!put.to_string().contains("private-feed"));
        assert_eq!(list(&path).unwrap(), put);
        assert_eq!(managed(&path, TOKEN, None).unwrap(), put);
        // The revision covers the store, not the main file: touching the main
        // file does not invalidate a pending store edit.
        fs::write(&path, format!("// local edit\n{main}")).unwrap();
        let deleted = managed(
            &path,
            TOKEN,
            Some(("extra", put["revision"].as_str().unwrap(), None)),
        )
        .unwrap();
        assert_eq!(deleted["subscriptions"], json!(["main-feed"]));
        assert_eq!(deleted["revision"], revision(""));
        assert_eq!(fs::read_to_string(&store).unwrap(), "");
    }

    #[test]
    fn store_merges_with_main_and_rejects_duplicates() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config");
        let store = dir.path().join("subscriptions.kdl");
        fs::write(&path, store_base(&store)).unwrap();
        fs::write(
            &store,
            format!("// kept\n{STORE_SUB}\nsubscription \"second\" {{ url \"https://example.invalid/second\"; interval-secs 60; }}\n"),
        )
        .unwrap();
        fs::set_permissions(&store, fs::Permissions::from_mode(0o600)).unwrap();
        let merged = list(&path).unwrap();
        assert_eq!(
            merged["subscriptions"],
            json!(["main-feed", "extra", "second"])
        );
        // Config::load sees the same merged view and validates the result.
        let config = Config::load(&path).unwrap();
        assert_eq!(
            config
                .proxy
                .unwrap()
                .subscriptions
                .iter()
                .map(|s| s.name.as_str())
                .collect::<Vec<_>>(),
            ["main-feed", "extra", "second"]
        );
        // A store entry that repeats a main/include name is a configuration
        // error, not a silent override; the store text is left untouched.
        let duplicate = STORE_SUB.replace("extra", "main-feed");
        fs::write(&store, &duplicate).unwrap();
        let error = Config::load(&path).unwrap_err();
        assert_eq!(error.stage(), "config_proxy");
        assert_eq!(error.message(), "duplicate subscription name");
        assert_eq!(list(&path), Err(DUPLICATE));
        assert_eq!(managed(&path, TOKEN, None), Err(DUPLICATE));
        assert_eq!(fs::read_to_string(&store).unwrap(), duplicate);
        // A put that would collide with a main name is refused before writing.
        fs::write(&store, STORE_SUB).unwrap();
        let rev = revision(STORE_SUB);
        let colliding = STORE_SUB.replace("extra", "main-feed");
        assert_eq!(
            managed(
                &path,
                TOKEN,
                Some(("main-feed", rev.as_str(), Some(&colliding)))
            ),
            Err(DUPLICATE)
        );
        assert_eq!(fs::read_to_string(&store).unwrap(), STORE_SUB);
    }

    #[test]
    fn store_is_writable_while_an_included_main_stays_read_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config");
        let part = dir.path().join("part.kdl");
        let store = dir.path().join("subscriptions.kdl");
        let main = store_base(&store).replace(
            "default \"reject\";",
            &format!(
                "{}; include \"part.kdl\"; default \"reject\";",
                FRAGMENT.replace("feed", "included")
            ),
        );
        let contents = "// include stays read-only\n".to_owned();
        fs::write(&path, &main).unwrap();
        fs::write(&part, &contents).unwrap();
        let initial = managed(&path, TOKEN, None).unwrap();
        assert_eq!(initial["revision"], revision(""));
        assert_eq!(initial["subscriptions"], json!(["main-feed", "included"]));
        // Main config with includes is read-only for legacy edits, but the
        // store remains the writable target.
        // Deleting an included subscription through the store is refused
        // because the store does not contain it; the include stays untouched.
        assert_eq!(
            managed(
                &path,
                TOKEN,
                Some(("included", initial["revision"].as_str().unwrap(), None))
            ),
            Err("invalid subscription change")
        );
        let put = managed(
            &path,
            TOKEN,
            Some((
                "extra",
                initial["revision"].as_str().unwrap(),
                Some(STORE_SUB),
            )),
        )
        .unwrap();
        assert_eq!(
            put["subscriptions"],
            json!(["main-feed", "included", "extra"])
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), main);
        assert_eq!(fs::read_to_string(&part).unwrap(), contents);
        assert_eq!(fs::read_to_string(&store).unwrap(), STORE_SUB);
        // The merged configuration validates through Config::load as well.
        assert_eq!(
            Config::load(&path)
                .unwrap()
                .proxy
                .unwrap()
                .subscriptions
                .len(),
            3
        );
    }

    #[test]
    fn store_validates_after_merge_so_rules_may_name_store_groups() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config");
        let store = dir.path().join("subscriptions.kdl");
        let main = store_base(&store).replace(
            "default \"reject\";",
            "rule { action \"group:extra\"; }; default \"reject\";",
        );
        fs::write(&path, &main).unwrap();
        // Without the store the main file alone does not validate; with the
        // store merged in, the group reference resolves.
        assert_eq!(
            crate::kdl_config::load_path_unvalidated(&path)
                .unwrap()
                .validate()
                .unwrap_err()
                .stage(),
            "config_proxy"
        );
        // Until a store supplies the group, even an authenticated read fails
        // closed (`forbidden` is how the token path reports an invalid local
        // configuration, so it never leaks the reason). The operator creates
        // the first fragment locally or through the CLI, then the merged view
        // validates and HTTP/CLI edits resume.
        assert_eq!(managed(&path, TOKEN, None), Err("forbidden"));
        fs::write(&store, STORE_SUB).unwrap();
        fs::set_permissions(&store, fs::Permissions::from_mode(0o600)).unwrap();
        let initial = managed(&path, TOKEN, None).unwrap();
        assert_eq!(initial["subscriptions"], json!(["main-feed", "extra"]));
        let rev = initial["revision"].as_str().unwrap();
        let rotated = STORE_SUB.replace("private-feed", "rotated");
        let put = managed(&path, TOKEN, Some(("extra", rev, Some(rotated.as_str())))).unwrap();
        assert_eq!(put["subscriptions"], json!(["main-feed", "extra"]));
        assert_eq!(
            Config::load(&path)
                .unwrap()
                .proxy
                .unwrap()
                .subscriptions
                .len(),
            2
        );
    }

    #[test]
    fn store_cas_invalid_fragments_and_unsafe_paths_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config");
        let store = dir.path().join("subscriptions.kdl");
        fs::write(&path, store_base(&store)).unwrap();
        let initial = list(&path).unwrap();
        let rev = initial["revision"].as_str().unwrap();
        assert_eq!(
            managed(&path, TOKEN, Some(("extra", "wrong", Some(STORE_SUB)))),
            Err(CONFLICT)
        );
        assert!(!store.exists());
        for bad in [
            "private {",
            "schema 1",
            "proxy { default \"reject\"; }",
            r#"subscription "other" { url "https://example.invalid/x"; interval-secs 60; }"#,
            r#"subscription "extra" { url "ftp://bad"; interval-secs 60; }"#,
        ] {
            assert!(
                managed(&path, TOKEN, Some(("extra", rev, Some(bad)))).is_err(),
                "{bad}"
            );
            assert!(!store.exists(), "{bad}");
        }
        assert_eq!(list(&path).unwrap(), initial);
        let put = managed(&path, TOKEN, Some(("extra", rev, Some(STORE_SUB)))).unwrap();
        assert_eq!(fs::read_to_string(&store).unwrap(), STORE_SUB);
        // An invalid replacement leaves the existing store byte-identical.
        let current = put["revision"].as_str().unwrap();
        assert_eq!(
            managed(&path, TOKEN, Some(("extra", current, Some("private {")))),
            Err("invalid subscription change")
        );
        assert_eq!(fs::read_to_string(&store).unwrap(), STORE_SUB);
        // Editing preserves comments and other nodes in the store.
        let commented = format!("// top\n{STORE_SUB}\n// bottom\n");
        fs::write(&store, &commented).unwrap();
        let rev = revision(&commented);
        let updated = STORE_SUB.replace("private-feed", "updated");
        let replaced = managed(
            &path,
            TOKEN,
            Some(("extra", rev.as_str(), Some(updated.as_str()))),
        )
        .unwrap();
        let saved = fs::read_to_string(&store).unwrap();
        assert!(
            saved.starts_with("// top\n") && saved.ends_with("\n// bottom\n"),
            "{saved}"
        );
        assert!(saved.contains("updated"));
        assert_eq!(replaced["revision"], revision(&saved));
    }

    #[test]
    fn store_refuses_links_loose_permissions_and_unowned_directories() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config");
        let store = dir.path().join("subscriptions.kdl");
        fs::write(&path, store_base(&store)).unwrap();
        let initial = list(&path).unwrap();
        let rev = initial["revision"].as_str().unwrap();
        // Store symlink.
        let target = dir.path().join("real.kdl");
        fs::write(&target, STORE_SUB).unwrap();
        std::os::unix::fs::symlink(&target, &store).unwrap();
        assert_eq!(list(&path), Err(INVALID_STORE));
        assert_eq!(
            managed(&path, TOKEN, Some(("extra", rev, Some(STORE_SUB)))),
            Err(INVALID_STORE)
        );
        fs::remove_file(&store).unwrap();
        // Store hard link.
        fs::write(&store, STORE_SUB).unwrap();
        fs::set_permissions(&store, fs::Permissions::from_mode(0o600)).unwrap();
        let alias = dir.path().join("alias.kdl");
        fs::hard_link(&store, &alias).unwrap();
        assert_eq!(list(&path), Err(INVALID_STORE));
        fs::remove_file(&alias).unwrap();
        // Store writable by group/other. Read bits are not the boundary: like
        // the main file, only group/other *write* is refused.
        fs::set_permissions(&store, fs::Permissions::from_mode(0o666)).unwrap();
        assert_eq!(list(&path), Err(INVALID_STORE));
        fs::set_permissions(&store, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(list(&path).is_ok());
        fs::set_permissions(&store, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(list(&path).is_ok());
        // Store parent directory writable by others. The store lives in its own
        // state directory here so the main file's directory stays private.
        let state = dir.path().join("state");
        fs::create_dir(&state).unwrap();
        fs::set_permissions(&state, fs::Permissions::from_mode(0o700)).unwrap();
        let store = state.join("subscriptions.kdl");
        fs::rename(dir.path().join("subscriptions.kdl"), &store).unwrap();
        fs::write(&path, store_base(&store)).unwrap();
        let rev = list(&path).unwrap()["revision"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(list(&path).is_ok());
        fs::set_permissions(&state, fs::Permissions::from_mode(0o777)).unwrap();
        assert_eq!(list(&path), Err(INVALID_STORE));
        assert_eq!(
            managed(&path, TOKEN, Some(("extra", &rev, Some(STORE_SUB)))),
            Err(INVALID_STORE)
        );
        fs::set_permissions(&state, fs::Permissions::from_mode(0o700)).unwrap();
        // A store that is a directory is refused too.
        fs::remove_file(&store).unwrap();
        fs::create_dir(&store).unwrap();
        assert_eq!(list(&path), Err(INVALID_STORE));
    }

    #[test]
    fn store_permission_and_cas_checks_run_under_the_store_lock() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config");
        let store = dir.path().join("subscriptions.kdl");
        fs::write(&path, store_base(&store)).unwrap();
        let initial = list(&path).unwrap();
        let rev = initial["revision"].as_str().unwrap().to_owned();
        let put = || managed(&path, TOKEN, Some(("extra", &rev, Some(STORE_SUB))));
        let results = std::thread::scope(|scope| {
            let other = scope.spawn(put);
            [put(), other.join().unwrap()]
        });
        assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
        assert!(results.contains(&Err(CONFLICT)));
        assert_eq!(fs::read_to_string(&store).unwrap(), STORE_SUB);
        assert_eq!(store.metadata().unwrap().mode() & 0o777, 0o600);
        // The store requires the same local authorization as the legacy path.
        let disabled = store_base(&store).replace("manage-subscriptions #true; ", "");
        fs::write(&path, &disabled).unwrap();
        let current = revision(STORE_SUB);
        assert_eq!(managed(&path, TOKEN, None), Err("forbidden"));
        assert_eq!(
            managed(&path, TOKEN, Some(("extra", &current, None))),
            Err("forbidden")
        );
        assert_eq!(fs::read_to_string(&store).unwrap(), STORE_SUB);
        // Local CLI edits do not require manage-subscriptions (they already
        // need local access); only the authorization flag for HTTP is checked.
        let deleted = update(&path, "extra", &current, None).unwrap();
        assert_eq!(deleted["subscriptions"], json!(["main-feed"]));
    }
}
