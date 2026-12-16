use super::{conflict, default_table, shadows_mark};
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::fd::AsRawFd,
    os::unix::{
        fs::{MetadataExt, OpenOptionsExt},
        process::CommandExt,
    },
    process::Command,
};

pub(super) struct Lease {
    file: File,
    id: String,
}
impl Lease {
    pub fn acquire(lan: &str) -> io::Result<Self> {
        let ns = std::fs::metadata("/proc/thread-self/ns/net")?;
        let boot = std::fs::read_to_string("/proc/sys/kernel/random/boot_id")?;
        let name = std::ffi::CString::new(lan)?;
        let index = unsafe { libc::if_nametoindex(name.as_ptr()) };
        if index == 0 {
            return Err(io::Error::last_os_error());
        }
        let id = format!(
            "installed-v1 {} {} {} {index} {lan:?}\n",
            boot.trim(),
            ns.dev(),
            ns.ino()
        );
        std::fs::create_dir_all("/run")?;
        let run = std::fs::symlink_metadata("/run")?;
        if !run.is_dir() || run.uid() != 0 || run.mode() & 0o022 != 0 {
            return Err(io::Error::other("unsafe proxy runtime directory"));
        }
        let path = format!("/run/loimi-capture-{}.lock", ns.ino());
        let file = OpenOptions::new()
            .read(true)
            .append(true)
            .create(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?;
        let m = file.metadata()?;
        if !m.is_file() || m.uid() != 0 || m.mode() & 0o077 != 0 || m.nlink() != 1 {
            return Err(io::Error::other("unsafe proxy route lock"));
        }
        lock(&file)?;
        Ok(Self { file, id })
    }
    pub fn inherit(&self, cmd: &mut Command) {
        // Keep the same flock in both processes, including during rollback.
        let fd = self.file.as_raw_fd();
        unsafe {
            cmd.pre_exec(move || {
                if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        cmd.arg(format!("/proc/self/fd/{fd}"));
    }
    pub fn recover(&self, lan: &str) -> io::Result<bool> {
        let snapshot = inspect(lan)?;
        if snapshot.iter().all(Vec::is_empty) {
            self.file.set_len(0)?;
            return Ok(false);
        }
        let mut saved = Vec::new();
        (&self.file).take(8192).read_to_end(&mut saved)?;
        if record(&self.id, &snapshot)?.as_bytes() != saved {
            return Err(unavailable());
        }
        Ok(true)
    }
    // Reuse the exact startup predicate and the committed ownership record.
    // Do not advance the shared guard descriptor offset or change its contents.
    pub async fn monitor(
        &self,
        lan: &str,
        events: &super::super::net_events::NetEvents,
    ) -> io::Result<()> {
        use std::os::unix::fs::FileExt;
        use tokio::time::{Duration, sleep};

        let mut saved = vec![0; usize::try_from(self.file.metadata()?.len().min(8192)).unwrap()];
        self.file.read_exact_at(&mut saved, 0)?;
        loop {
            // Coalesce bursts. Events arriving during inspection stay queued.
            sleep(Duration::from_millis(250)).await;
            if !events.changed() {
                continue;
            }
            let lan = lan.to_owned();
            let current = tokio::task::spawn_blocking(move || inspect(&lan)).await??;
            if record(&self.id, &current)?.as_bytes() != saved {
                return Err(unavailable());
            }
        }
    }
    pub fn commit(&self, lan: &str) -> io::Result<()> {
        let data = record(&self.id, &inspect(lan)?)?;
        (&self.file).write_all(data.as_bytes())
    }
}
fn lock(file: &File) -> io::Result<()> {
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(io::Error::other(
            "proxy route guard already active or lock unavailable",
        ));
    }
    Ok(())
}
fn unavailable() -> io::Error {
    io::Error::other("proxy table 19536 or priority 100 unavailable: incomplete or unowned routes")
}
type Snapshot = [Vec<String>; 4];
fn record(id: &str, s: &Snapshot) -> io::Result<String> {
    if !s.iter().all(|rows| rows.len() == 1) {
        return Err(unavailable());
    }
    Ok(format!("{id}{s:?}\n"))
}
fn inspect(lan: &str) -> io::Result<Snapshot> {
    let mut snapshot = Snapshot::default();
    for (i, family) in ["-4", "-6"].into_iter().enumerate() {
        let mut defaults = std::collections::HashSet::new();
        for (j, query) in [
            ["route", "show", "table", "all"].as_slice(),
            &["-d", "rule", "show"],
        ]
        .into_iter()
        .enumerate()
        {
            let out = Command::new("ip")
                .args([family, "-N", "-o"])
                .args(query)
                .output()?;
            if !out.status.success() || !out.stderr.is_empty() {
                return Err(io::Error::other(format!(
                    "proxy {family} route inspection failed: {}",
                    String::from_utf8_lossy(&out.stderr)
                )));
            }
            let output = std::str::from_utf8(&out.stdout).map_err(io::Error::other)?;
            if j == 0 {
                defaults.extend(output.lines().filter_map(default_table));
            } else if output
                .lines()
                .any(|line| shadows_mark(line, lan, &defaults))
            {
                return Err(io::Error::other(format!(
                    "proxy {family} mark 0x4c50 overlaps an earlier routing rule"
                )));
            }
            snapshot[i * 2 + j] = output
                .lines()
                .filter(|line| conflict(line))
                .map(str::to_owned)
                .collect();
        }
    }
    Ok(snapshot)
}
#[test]
fn complete_snapshot_only() {
    let s: Snapshot = std::array::from_fn(|i| vec![format!("resource {i}")]);
    let data = record("boot netns lan", &s).unwrap();
    assert_ne!(data, record("other", &s).unwrap());
    for i in 0..4 {
        let mut changed = s.clone();
        changed[i].clear();
        assert!(record("boot netns lan", &changed).is_err());
        changed[i].push("foreign".into());
        assert_ne!(data, record("boot netns lan", &changed).unwrap());
        changed[i].extend(s[i].clone());
        assert!(record("boot netns lan", &changed).is_err());
    }
}
#[test]
fn adopted_guard_invalidates_before_cleanup() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("ip");
    std::fs::write(
        &script,
        "#!/bin/sh
case \"$*\" in *\" show \"*) echo snapshot; exit 0;; esac
[ ! -s state ] || exit 1
echo $* >> calls
",
    )
    .unwrap();
    std::fs::set_permissions(script, std::fs::Permissions::from_mode(0o700)).unwrap();
    let state = dir.path().join("state");
    std::fs::write(&state, "installed").unwrap();
    let file = OpenOptions::new()
        .read(true)
        .append(true)
        .open(&state)
        .unwrap();
    lock(&file).unwrap();
    let mut cmd = Command::new("/bin/sh");
    cmd.current_dir(dir.path()).env("PATH", dir.path());
    let mut guard = super::Routes::spawn(
        "lan0",
        cmd,
        Some(Lease {
            file,
            id: String::new(),
        }),
        true,
    )
    .unwrap();
    drop(guard.1.take());
    assert!(lock(&File::open(&state).unwrap()).is_err());
    drop(guard);
    let calls = std::fs::read_to_string(dir.path().join("calls")).unwrap();
    assert_eq!(calls.lines().count(), 4);
    assert!(calls.lines().all(|line| line.contains(" del ")));
}
#[test]
fn exclusive() {
    let file = tempfile::NamedTempFile::new().unwrap();
    lock(file.as_file()).unwrap();
    assert!(lock(&file.reopen().unwrap()).is_err());
}
