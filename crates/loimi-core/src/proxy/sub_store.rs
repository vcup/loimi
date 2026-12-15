//! Local subscription edits. The revision covers the entire configuration.
use crate::Config;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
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
    fn read(&self) -> Result<(String, u64), &'static str> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY)
            .open(&self.path)
            .map_err(|_| IO)?;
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
        Ok((text, meta.ino()))
    }
}
fn revision(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}
fn summary(text: &str) -> Result<Value, &'static str> {
    let config = Config::parse_kdl(text).map_err(|_| "invalid configuration")?;
    let names = config
        .proxy
        .ok_or("missing proxy block")?
        .subscriptions
        .into_iter()
        .map(|s| s.name)
        .collect::<Vec<_>>();
    Ok(json!({"schema_version":1,"revision":revision(text),"subscriptions":names}))
}
pub fn list(path: &Path) -> Result<Value, &'static str> {
    summary(&Target::open(path)?.read()?.0)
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
    let (text, _) = Target::open(path)?.read()?;
    authorize(&text, expected_token)?;
    summary(&text)
}

fn authorize(text: &str, expected_token: &str) -> Result<(), &'static str> {
    let config = Config::parse_kdl(text).map_err(|_| "forbidden")?;
    if config.management.token != expected_token
        || config.proxy.and_then(|p| p.manage_subscriptions) != Some(true)
    {
        return Err("forbidden");
    }
    Ok(())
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
    let meta = directory.metadata().map_err(|_| IO)?;
    if meta.mode() & 0o022 != 0 || meta.uid() != unsafe { libc::geteuid() } {
        return Err(IO);
    }
    directory.lock().map_err(|_| IO)?;
    let (before, inode) = target.read()?;
    // Check the current local authorization under the same lock as the CAS.
    if let Some(token) = token {
        authorize(&before, token)?;
    }
    if revision(&before) != expected {
        return Err(CONFLICT);
    }
    let body = input()?;
    let after = super::sub_edit::edit(&before, name, body.as_deref())
        .map_err(|_| "invalid subscription change")?;
    if after.len() > LIMIT {
        return Err("configuration too large");
    }
    let result = summary(&after)?;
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
}
