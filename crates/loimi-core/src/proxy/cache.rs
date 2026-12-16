//! One private, crash-safe snapshot per configuration identity.
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, ErrorKind, Read, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::{Component, Path, PathBuf},
};

const MAX_BYTES: usize = 8 * 1024 * 1024;

#[derive(Default)]
struct Snapshot(Vec<u8>);
impl Write for Snapshot {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.len() > MAX_BYTES - self.0.len() {
            return Err(ErrorKind::FileTooLarge.into());
        }
        self.0.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
pub(super) fn encode(value: &impl serde::Serialize) -> Result<Vec<u8>, String> {
    let mut sink = Snapshot::default();
    serde_json::to_writer(&mut sink, value).map_err(|_| "subscription exceeds byte limit")?;
    Ok(sink.0)
}
const MAGIC: &[u8] = b"LOIMI-SUB-1";

// Resolve every component relative to a pinned directory. O_NOFOLLOW only
// protects the final component of each open.
fn pinned(fd: &File) -> PathBuf {
    format!("/proc/self/fd/{}", fd.as_raw_fd()).into()
}
fn directory(path: &Path, create: bool) -> io::Result<File> {
    let mut parent = File::open(if path.is_absolute() { "/" } else { "." })?;
    for part in path.components() {
        let name = match part {
            Component::Normal(name) => name,
            Component::RootDir | Component::CurDir => continue,
            _ => return Err(ErrorKind::InvalidInput.into()),
        };
        let next = pinned(&parent).join(name);
        let open = || {
            OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
                .open(&next)
        };
        parent = match open() {
            Err(e) if create && e.kind() == ErrorKind::NotFound => {
                if let Err(e) = fs::DirBuilder::new().mode(0o700).create(&next)
                    && e.kind() != ErrorKind::AlreadyExists
                {
                    return Err(e);
                }
                parent.sync_all()?;
                open()?
            }
            result => result?,
        };
    }
    let meta = parent.metadata()?;
    if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err(ErrorKind::PermissionDenied.into());
    }
    Ok(parent)
}

fn filename(identity: &[u8]) -> String {
    format!("{:x}.snapshot", Sha256::digest(identity))
}
fn checksum(identity: &[u8], body: &[u8]) -> [u8; 32] {
    snapshot_hash(&Sha256::digest(identity).into(), body)
}
fn snapshot_hash(key: &[u8; 32], body: &[u8]) -> [u8; 32] {
    Sha256::new()
        .chain_update(MAGIC)
        .chain_update(key)
        .chain_update(body)
        .finalize()
        .into()
}
fn check(meta: &fs::Metadata) -> io::Result<()> {
    if !meta.is_file()
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.mode() & 0o7777 != 0o600
        || meta.nlink() > 1
    {
        return Err(ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

pub(super) fn load(dir: &Path, identity: &[u8]) -> io::Result<Option<Vec<u8>>> {
    let open = || {
        let root = directory(dir, false)?;
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(pinned(&root).join(filename(identity)))
    };
    let file = match open() {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        result => result?,
    };
    verified(&file, &Sha256::digest(identity).into()).map(Some)
}

fn verified(mut file: &File, key: &[u8; 32]) -> io::Result<Vec<u8>> {
    check(&file.metadata()?)?;
    let mut hash = [0; 32];
    file.read_exact(&mut hash)?;
    let mut body = Vec::new();
    file.take(MAX_BYTES as u64 + 1).read_to_end(&mut body)?;
    if body.len() > MAX_BYTES || snapshot_hash(key, &body) != hash {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(body)
}

/// Only prune checksum-verified snapshots belonging to this private directory.
/// Unknown files and damaged snapshots are left untouched.
pub(super) fn retain(dir: &Path, identities: &[Vec<u8>]) -> io::Result<()> {
    retain_with_sync(dir, identities, File::sync_all)
}

fn retain_with_sync(
    dir: &Path,
    identities: &[Vec<u8>],
    sync: impl FnOnce(&File) -> io::Result<()>,
) -> io::Result<()> {
    let root = match directory(dir, false) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        result => result?,
    };
    lock_subscription(&root)?;
    let keep: std::collections::HashSet<_> = identities.iter().map(|id| filename(id)).collect();
    for entry in fs::read_dir(pinned(&root))? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(hex) = name.strip_suffix(".snapshot") else {
            continue;
        };
        if hex.len() != 64
            || !hex.bytes().all(|b| matches!(b,b'0'..=b'9'|b'a'..=b'f'))
            || keep.contains(name)
        {
            continue;
        }
        let key = std::array::from_fn(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap());
        let path = entry.path();
        if check(&entry.metadata()?).is_err() {
            continue;
        }
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&path)?;
        match verified(&file, &key) {
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::InvalidData | ErrorKind::UnexpectedEof | ErrorKind::PermissionDenied
                ) =>
            {
                continue;
            }
            result => {
                result?;
            }
        }
        let current = fs::symlink_metadata(&path)?;
        let original = file.metadata()?;
        if check(&current).is_err()
            || current.dev() != original.dev()
            || current.ino() != original.ino()
        {
            continue;
        }
        fs::remove_file(path)?;
    }
    // A previous attempt may have unlinked snapshots but failed to sync.
    sync(&root)
}

pub(super) fn store(dir: &Path, identity: &[u8], bytes: &[u8]) -> io::Result<()> {
    store_with_lock(dir, identity, bytes, |file| {
        file.try_lock().map_err(Into::into)
    })
}

pub(super) fn store_subscription(dir: &Path, identity: &[u8], bytes: &[u8]) -> io::Result<()> {
    store_with_lock(dir, identity, bytes, lock_subscription)
}

fn lock_subscription(file: &File) -> io::Result<()> {
    use std::{
        fs::TryLockError,
        time::{Duration, Instant},
    };
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(()),
            Err(TryLockError::Error(e)) => return Err(e),
            Err(TryLockError::WouldBlock) => {
                if Instant::now() >= deadline {
                    return Err(ErrorKind::TimedOut.into());
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
}

fn store_with_lock(
    dir: &Path,
    identity: &[u8],
    bytes: &[u8],
    lock: impl FnOnce(&File) -> io::Result<()>,
) -> io::Result<()> {
    if bytes.len() > MAX_BYTES {
        return Err(ErrorKind::InvalidInput.into());
    }
    let root = directory(dir, true)?;
    lock(&root)?;
    let base = pinned(&root);
    let dst = base.join(filename(identity));
    match fs::symlink_metadata(&dst) {
        Ok(meta) => check(&meta)?,
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    // The directory lock excludes live writers. Skip any unverified staging file.
    let prefix = format!(".tmp-{}-", filename(identity));
    let (tmp, mut file) = (0..8)
        .find_map(|index| {
            let path = base.join(format!("{prefix}{index}"));
            let create = || {
                OpenOptions::new()
                    .write(true)
                    .mode(0o600)
                    .create_new(true)
                    .open(&path)
            };
            let result = match create() {
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                    let staged = OpenOptions::new()
                        .read(true)
                        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                        .open(&path)
                        .ok()?;
                    verified(&staged, &Sha256::digest(identity).into()).ok()?;
                    let current = fs::symlink_metadata(&path).ok()?;
                    let original = staged.metadata().ok()?;
                    if current.ino() != original.ino()
                        || current.dev() != original.dev()
                        || check(&current).is_err()
                    {
                        return None;
                    }
                    fs::remove_file(&path).and_then(|_| create())
                }
                result => result,
            };
            Some(result.map(|file| (path, file)))
        })
        .unwrap_or_else(|| {
            let staged = tempfile::Builder::new()
                .prefix(&prefix)
                .tempfile_in(&base)?;
            let (file, path) = staged.keep().map_err(|e| e.error)?;
            Ok((path, file))
        })?;
    let publish = || {
        file.write_all(&checksum(identity, bytes))?;
        file.write_all(bytes)?;
        file.sync_all()?;
        #[cfg(test)]
        if interrupt_before_publish() {
            std::process::exit(77);
        }
        fs::rename(&tmp, dst)
    };
    if let Err(e) = publish() {
        let _ = fs::remove_file(tmp);
        return Err(e);
    }
    root.sync_all()?;
    // A concurrent fork can keep the open file description alive until exec.
    root.unlock()
}

#[cfg(test)]
std::thread_local! { static INTERRUPT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
#[cfg(test)]
fn interrupt_before_publish() -> bool {
    INTERRUPT.get()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};
    #[test]
    fn escaped_body_cannot_replace_snapshot() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("feeds");
        let key = b"fixture";
        store(&dir, key, b"known").unwrap();
        let escaped = "\"".repeat(MAX_BYTES / 2);
        assert!(encode(&escaped).is_err());
        assert_eq!(load(&dir, key).unwrap().unwrap(), b"known");
        assert_eq!(encode(&"a").unwrap(), b"\"a\"");
    }
    #[test]
    fn retry_revocation_syncs_even_after_unlink() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("private");
        store(&dir, b"a", b"secret").unwrap();
        for _ in 0..2 {
            let err = retain_with_sync(&dir, &[], |_| {
                assert!(matches!(
                    File::open(&dir).unwrap().try_lock(),
                    Err(fs::TryLockError::WouldBlock)
                ));
                Err(io::Error::from_raw_os_error(libc::EIO))
            })
            .unwrap_err();
            assert_eq!(err.raw_os_error(), Some(libc::EIO));
            assert!(load(&dir, b"a").unwrap().is_none());
        }
        retain(&dir, &[]).unwrap();
    }

    #[test]
    fn prune_only_revoked_snapshots() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("private");
        retain(&dir, &[]).unwrap();
        assert!(!dir.exists());
        for id in [b"a", b"b", b"c", b"d"] {
            store(&dir, id, b"secret").unwrap();
        }
        let link = root.path().join("alias");
        symlink(&dir, &link).unwrap();
        assert!(retain(&link, &[]).is_err());
        let foreign = dir.join(filename(b"foreign"));
        fs::copy(dir.join(filename(b"a")), &foreign).unwrap();
        let sym = dir.join(filename(b"sym"));
        symlink(&foreign, &sym).unwrap();
        fs::hard_link(dir.join(filename(b"c")), root.path().join("hard")).unwrap();
        fs::set_permissions(dir.join(filename(b"d")), fs::Permissions::from_mode(0o644)).unwrap();
        fs::write(dir.join("other.snapshot"), b"third party").unwrap();
        retain(&dir, &[b"a".to_vec()]).unwrap();
        assert_eq!(load(&dir, b"a").unwrap().unwrap(), b"secret");
        assert!(load(&dir, b"b").unwrap().is_none());
        retain(&dir, &[]).unwrap();
        assert!(load(&dir, b"a").unwrap().is_none());
        assert!(foreign.exists() && sym.is_symlink());
        assert!(dir.join(filename(b"c")).exists() && dir.join(filename(b"d")).exists());
        assert_eq!(
            fs::read(dir.join("other.snapshot")).unwrap(),
            b"third party"
        );
    }
    #[test]
    fn staging_skips_truncated_and_linked_files() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("private");
        store_subscription(&dir, b"id", b"old").unwrap();
        let prefix = format!(".tmp-{}-", filename(b"id"));
        let partial = dir.join(format!("{prefix}0"));
        fs::write(&partial, b"partial").unwrap();
        fs::set_permissions(&partial, fs::Permissions::from_mode(0o600)).unwrap();
        let link = dir.join(format!("{prefix}1"));
        symlink(&partial, &link).unwrap();
        for i in 2..8 {
            fs::write(dir.join(format!("{prefix}{i}")), b"other").unwrap();
        }
        store_subscription(&dir, b"id", b"new").unwrap();
        assert_eq!(load(&dir, b"id").unwrap().unwrap(), b"new");
        assert!(link.is_symlink());
        assert_eq!(fs::read(partial).unwrap(), b"partial");
    }
    #[test]
    fn interrupted_before_rename() {
        const KEY: &str = "LOIMI_CACHE_INTERRUPT_TEST_DIR";
        if let Some(dir) = std::env::var_os(KEY) {
            INTERRUPT.set(true);
            store_subscription(Path::new(&dir), b"id", b"unpublished").unwrap();
            panic!("publication unexpectedly completed");
        }
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("private");
        store_subscription(&dir, b"id", b"old").unwrap();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("interrupted_before_rename")
            .env(KEY, &dir)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(77));
        assert_eq!(load(&dir, b"id").unwrap().unwrap(), b"old");
        store_subscription(&dir, b"id", b"next").unwrap();
        assert_eq!(load(&dir, b"id").unwrap().unwrap(), b"next");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    }
    #[test]
    fn restore_in_fresh_process() {
        const KEY: &str = "LOIMI_CACHE_CHILD_TEST_DIR";
        if let Some(path) = std::env::var_os(KEY) {
            assert_eq!(
                load(Path::new(&path), b"fixture").unwrap().unwrap(),
                b"snapshot"
            );
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("private");
        store(&dir, b"fixture", b"snapshot").unwrap();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("restore_in_fresh_process")
            .env(KEY, dir)
            .output()
            .unwrap();
        assert!(result.status.success());
        assert!(String::from_utf8_lossy(&result.stdout).contains("1 passed"));
    }
    #[test]
    fn reopen_and_replace() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("private");
        assert_eq!(load(&dir, b"a").unwrap(), None);
        store(&dir, b"a", b"first").unwrap();
        let path = dir.join(filename(b"a"));
        assert_eq!(path.metadata().unwrap().mode() & 0o777, 0o600);
        let old = File::open(&path).unwrap();
        store(&dir, b"a", b"second").unwrap();
        assert_ne!(
            old.metadata().unwrap().ino(),
            path.metadata().unwrap().ino()
        );
        assert_eq!(load(&dir, b"a").unwrap().unwrap(), b"second");
        assert_eq!(load(&dir, b"b").unwrap(), None);
        fs::copy(&path, dir.join(filename(b"b"))).unwrap();
        assert!(load(&dir, b"b").is_err());
        let mut data = fs::read(&path).unwrap();
        data[32] ^= 1;
        fs::write(&path, data).unwrap();
        assert!(load(&dir, b"a").is_err());
    }
    #[test]
    fn refuses_links_and_public_files() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("private");
        store(&dir, b"a", b"payload").unwrap();
        let path = dir.join(filename(b"a"));
        let link = root.path().join("link");
        symlink(&dir, &link).unwrap();
        assert!(store(&link.join("child"), b"b", b"bad").is_err());
        symlink(&path, dir.join(filename(b"b"))).unwrap();
        assert!(load(&dir, b"b").is_err());
        assert!(store(&dir, b"b", b"bad").is_err());
        assert_eq!(load(&dir, b"a").unwrap().unwrap(), b"payload");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(load(&dir, b"a").is_err());
    }
}
