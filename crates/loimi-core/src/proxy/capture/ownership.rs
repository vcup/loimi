use super::{GuardIdentity, conflict, default_table, shadows_mark};
use std::{
    fs::{File, OpenOptions},
    io::{self, Write},
    os::fd::AsRawFd,
    os::unix::{
        fs::{MetadataExt, OpenOptionsExt},
        process::CommandExt,
    },
    path::Path,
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
            "installed-v2 {} {} {} {index} {lan:?}\n",
            boot.trim(),
            ns.dev(),
            ns.ino()
        );
        std::fs::create_dir_all("/run")?;
        let euid = unsafe { libc::geteuid() };
        check_runtime_directory(Path::new("/run"), euid)?;
        let path = format!("/run/loimi-capture-{}.lock", ns.ino());
        let file = open_lock(Path::new(&path), euid)?;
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
    pub fn recover(&self, lan: &str) -> io::Result<Option<GuardIdentity>> {
        self.recover_with(lan, &mut |args| inspect_command(args))
    }
    fn recover_with(
        &self,
        lan: &str,
        run: &mut dyn FnMut(&[&str]) -> io::Result<String>,
    ) -> io::Result<Option<GuardIdentity>> {
        use std::os::unix::fs::FileExt;
        let mut saved = vec![0; usize::try_from(self.file.metadata()?.len().min(8192)).unwrap()];
        self.file.read_exact_at(&mut saved, 0)?;
        if saved.is_empty() {
            return Ok(None);
        }
        // The identity comes from our own record: a changed environment must
        // not make an older installation look like a foreign one, or the
        // reverse. Anything unparseable is evidence this build cannot act on.
        let identity = saved_identity(&saved)?;
        let snapshot = inspect_with(lan, identity, run)?;
        if snapshot.iter().all(Vec::is_empty) {
            self.file.set_len(0)?;
            return Ok(None);
        }
        if record(&self.id, identity, &snapshot)?.as_bytes() != saved {
            return Err(unavailable(identity));
        }
        Ok(Some(identity))
    }
    // Reuse the exact startup predicate and the committed ownership record.
    // Do not advance the shared guard descriptor offset or change its contents.
    pub async fn monitor(
        &self,
        lan: &str,
        events: &super::super::net_events::NetEvents,
        identity: GuardIdentity,
    ) -> io::Result<()> {
        use std::os::unix::fs::FileExt;
        use tokio::time::{Duration, sleep};

        let mut saved = vec![0; usize::try_from(self.file.metadata()?.len().min(8192)).unwrap()];
        self.file.read_exact_at(&mut saved, 0)?;
        // Recheck once before waiting for events: a change that happened
        // between commit and this monitor, or while a transient inspection
        // failure was being retried, may have no queued event left to wake us.
        let initial_lan = lan.to_owned();
        let initial =
            tokio::task::spawn_blocking(move || inspect(&initial_lan, identity)).await??;
        verify(&self.id, identity, &saved, &initial)?;
        loop {
            // Coalesce bursts. Events arriving during inspection stay queued.
            sleep(Duration::from_millis(250)).await;
            if !events.changed() {
                continue;
            }
            let lan = lan.to_owned();
            let current = tokio::task::spawn_blocking(move || inspect(&lan, identity)).await??;
            verify(&self.id, identity, &saved, &current)?;
        }
    }
    pub fn commit(&self, lan: &str, identity: GuardIdentity) -> io::Result<()> {
        let data = record(&self.id, identity, &inspect(lan, identity)?)?;
        self.file.set_len(0)?;
        (&self.file).write_all(data.as_bytes())
    }
    // Re-verify after the recovering guard published its snapshot and before
    // telling it that the objects are ours to remove later.
    pub fn confirm(&self, lan: &str, identity: GuardIdentity) -> io::Result<()> {
        use std::os::unix::fs::FileExt;
        let mut saved = vec![0; usize::try_from(self.file.metadata()?.len().min(8192)).unwrap()];
        self.file.read_exact_at(&mut saved, 0)?;
        let current = inspect(lan, identity)?;
        verify(&self.id, identity, &saved, &current)
    }
    // Claim the chosen identity before the guard adds anything. A crash between
    // the first addition and the full snapshot then leaves an identity-only
    // record: recovery sees objects it cannot verify and refuses to start
    // instead of silently orphaning them. An empty snapshot clears the claim.
    pub fn reserve(&self, identity: GuardIdentity) -> io::Result<()> {
        self.file.set_len(0)?;
        (&self.file).write_all(identity_line(identity).as_bytes())
    }
}
/// Whether a runtime directory is safe to create the per-netns route lock in.
///
/// It must be a real directory owned by this process's effective uid (a user
/// namespace or capability deployment) or by root (the usual host layout), and
/// must not be group- or other-writable. Requiring root ownership would refuse
/// a capability process that can create and own its own lock; requiring only
/// the effective uid would refuse the normal root-owned `/run`. Neither weakens
/// the boundary: a non-owner still cannot create or replace a lock inside an
/// unwritable directory.
fn runtime_directory_safe(is_dir: bool, owner: u32, mode: u32, euid: u32) -> bool {
    is_dir && (owner == euid || owner == 0) && mode & 0o022 == 0
}
/// The lock file itself must belong to this process and only to it: another
/// uid's file, a group/other-accessible file, or a hard link could let a
/// foreign process observe or replace the ownership record and adopt or remove
/// routes it does not own.
fn lock_file_safe(is_file: bool, owner: u32, mode: u32, nlink: u64, euid: u32) -> bool {
    is_file && owner == euid && mode & 0o077 == 0 && nlink == 1
}
fn check_runtime_directory(path: &Path, euid: u32) -> io::Result<()> {
    let run = std::fs::symlink_metadata(path)?;
    if !runtime_directory_safe(run.is_dir(), run.uid(), run.mode(), euid) {
        return Err(io::Error::other("unsafe proxy runtime directory"));
    }
    Ok(())
}
fn open_lock(path: &Path, euid: u32) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .append(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let m = file.metadata()?;
    if !lock_file_safe(m.is_file(), m.uid(), m.mode(), m.nlink(), euid) {
        return Err(io::Error::other("unsafe proxy route lock"));
    }
    Ok(file)
}
/// Upper bound on a logged stderr summary, in characters including the
/// truncation marker.
pub(super) const STDERR_SUMMARY_CHARS: usize = 512;
fn truncate_chars(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(limit.saturating_sub(1)).collect();
    out.push('…');
    out
}
/// Turn successful stderr from an `ip` invocation into one log-safe, bounded
/// warning. Control characters could forge log lines and a verbose command
/// could flood the log, so terminal escape sequences are removed, whitespace
/// is collapsed, and the text is truncated. The command carries no secret
/// arguments, so there is nothing further to redact.
pub(super) fn stderr_warning(bytes: &[u8]) -> Option<String> {
    let raw = String::from_utf8_lossy(bytes);
    let mut text = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for next in chars.by_ref() {
                    if ('\u{40}'..='\u{7e}').contains(&next) {
                        break;
                    }
                }
            } else {
                chars.next();
            }
            continue;
        }
        if ch.is_control() {
            if matches!(ch, '\n' | '\r' | '\t') {
                text.push(' ');
            }
            continue;
        }
        text.push(ch);
    }
    let summary = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if summary.is_empty() {
        return None;
    }
    Some(truncate_chars(&summary, STDERR_SUMMARY_CHARS))
}
/// Run an inspection command. A non-zero exit is a failure and keeps stderr
/// for the error; a successful exit is authoritative even when the command
/// warns on stderr, which is logged (bounded and control-free) instead of
/// being mistaken for a conflict. Only stdout is parsed.
pub(super) fn run_ip(program: &Path, args: &[&str]) -> io::Result<std::process::Output> {
    let output = Command::new(program).args(args).output()?;
    if output.status.success()
        && let Some(warning) = stderr_warning(&output.stderr)
    {
        tracing::warn!(
            program = %program.display(),
            warning = %warning,
            "route inspection reported stderr warnings"
        );
    }
    Ok(output)
}
fn lock(file: &File) -> io::Result<()> {
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(io::Error::other(
            "proxy route guard already active or lock unavailable",
        ));
    }
    Ok(())
}
fn unavailable(identity: GuardIdentity) -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!(
            "proxy route guard unavailable: incomplete or unowned routes (table {}, priority {})",
            identity.table, identity.priority
        ),
    )
}
// The committed record is the only proof that the objects seen now are the
// ones this installation created; anything else must not be adopted or removed.
fn verify(id: &str, identity: GuardIdentity, saved: &[u8], current: &Snapshot) -> io::Result<()> {
    if record(id, identity, current)?.as_bytes() != saved {
        return Err(unavailable(identity));
    }
    Ok(())
}
type Snapshot = [Vec<String>; 4];
fn record(id: &str, identity: GuardIdentity, s: &Snapshot) -> io::Result<String> {
    if !s.iter().all(|rows| rows.len() == 1) {
        return Err(unavailable(identity));
    }
    Ok(format!("{}{id}{s:?}\n", identity_line(identity)))
}
fn identity_line(identity: GuardIdentity) -> String {
    format!(
        "installed-v2 {} {} {:#x} {}\n",
        identity.table, identity.priority, identity.mark, identity.protocol
    )
}
fn saved_identity(saved: &[u8]) -> io::Result<GuardIdentity> {
    let text = std::str::from_utf8(saved).map_err(|_| {
        io::Error::other("proxy route guard unavailable: malformed ownership record")
    })?;
    let mut fields = text.lines().next().unwrap_or_default().split_whitespace();
    let malformed =
        || io::Error::other("proxy route guard unavailable: malformed ownership record");
    let (Some("installed-v2"), Some(table), Some(priority), Some(mark), Some(protocol), None) = (
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
    ) else {
        return Err(malformed());
    };
    let number = |value: &str| -> io::Result<u32> {
        if let Some(hex) = value.strip_prefix("0x") {
            u32::from_str_radix(hex, 16).map_err(|_| malformed())
        } else {
            value.parse().map_err(|_| malformed())
        }
    };
    let mark = number(mark)?;
    let protocol = u8::try_from(number(protocol)?).map_err(|_| malformed())?;
    // The mark is compiled into the eBPF program and the protocol is part of
    // the installed object grammar; a record naming others is not ours.
    if mark != super::GUARD_MARK || protocol != super::GUARD_PROTOCOL {
        return Err(malformed());
    }
    Ok(GuardIdentity {
        table: number(table)?,
        priority: number(priority)?,
        mark,
        protocol,
    })
}
fn inspect(lan: &str, identity: GuardIdentity) -> io::Result<Snapshot> {
    inspect_with(lan, identity, &mut |args| inspect_command(args))
}
fn inspect_command(args: &[&str]) -> io::Result<String> {
    inspect_program(Path::new("ip"), args)
}
fn inspect_program(program: &Path, args: &[&str]) -> io::Result<String> {
    let out = run_ip(program, args).map_err(|error| {
        io::Error::new(
            io::ErrorKind::WouldBlock,
            format!("proxy route inspection failed: {error}"),
        )
    })?;
    if !out.status.success() {
        return Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            format!(
                "proxy route inspection failed: {}\n{}",
                String::from_utf8_lossy(&out.stderr),
                String::from_utf8_lossy(&out.stdout)
            ),
        ));
    }
    String::from_utf8(out.stdout).map_err(|_| {
        io::Error::new(
            io::ErrorKind::WouldBlock,
            "proxy route inspection failed: output is not UTF-8",
        )
    })
}
fn inspect_with(
    lan: &str,
    identity: GuardIdentity,
    run: &mut dyn FnMut(&[&str]) -> io::Result<String>,
) -> io::Result<Snapshot> {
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
            let mut args = vec![family, "-N", "-o"];
            args.extend_from_slice(query);
            let output = run(&args)?;
            if j == 0 {
                defaults.extend(output.lines().filter_map(default_table));
            } else if output
                .lines()
                .any(|line| shadows_mark(line, lan, &defaults, identity.priority))
            {
                let earliest = output
                    .lines()
                    .filter(|line| shadows_mark(line, lan, &defaults, identity.priority))
                    .filter_map(super::rule_priority)
                    .min()
                    .unwrap_or_default();
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!(
                        "proxy route guard: {family} mark {:#x} overlaps an earlier routing rule at priority {earliest}",
                        identity.mark
                    ),
                ));
            }
            snapshot[i * 2 + j] = output
                .lines()
                .filter(|line| conflict(line, identity.table, identity.priority))
                .map(str::to_owned)
                .collect();
        }
    }
    Ok(snapshot)
}
#[test]
fn complete_snapshot_only() {
    let identity = GuardIdentity::default();
    let s: Snapshot = std::array::from_fn(|i| vec![format!("resource {i}")]);
    let data = record("boot netns lan", identity, &s).unwrap();
    assert_ne!(data, record("other", identity, &s).unwrap());
    let moved = GuardIdentity {
        table: 19635,
        priority: 99,
        ..identity
    };
    assert_ne!(data, record("boot netns lan", moved, &s).unwrap());
    for i in 0..4 {
        let mut changed = s.clone();
        changed[i].clear();
        assert!(record("boot netns lan", identity, &changed).is_err());
        changed[i].push("foreign".into());
        assert_ne!(data, record("boot netns lan", identity, &changed).unwrap());
        changed[i].extend(s[i].clone());
        assert!(record("boot netns lan", identity, &changed).is_err());
    }
    for saved in ["installed-v1 boot netns\n", "installed-v2\n", "", "garbage"] {
        assert!(saved_identity(saved.as_bytes()).is_err(), "{saved}");
    }
    let parsed = saved_identity(data.as_bytes()).unwrap();
    assert_eq!(parsed, identity);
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
        GuardIdentity::default(),
    )
    .unwrap();
    {
        use std::io::Write;
        guard
            .0
            .stdin
            .as_mut()
            .unwrap()
            .write_all(b"adopt\n")
            .unwrap();
    }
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
#[test]
fn runtime_directory_accepts_effective_or_root_owner_but_rejects_foreign_or_writable() {
    use std::os::unix::fs::PermissionsExt;
    let euid = unsafe { libc::geteuid() };
    let dir = tempfile::tempdir().unwrap();
    // A directory we own with no group/other write is usable, as is the root-owned
    // /run a capability process normally sees.
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
    check_runtime_directory(dir.path(), euid).unwrap();
    assert!(runtime_directory_safe(true, 0, 0o755, euid));
    assert!(runtime_directory_safe(true, euid, 0o700, euid));
    // The root-owned /run a capability process normally sees is acceptable,
    // but a directory owned by someone else is not, regardless of which side
    // holds which uid.
    assert!(!runtime_directory_safe(
        true,
        euid.wrapping_add(1),
        0o755,
        euid
    ));
    assert!(!runtime_directory_safe(true, 12345, 0o700, 54321));
    assert!(!runtime_directory_safe(false, 0, 0o755, 0));
    // Group- or other-writable runtime directories are never trusted.
    for mode in [0o775, 0o777] {
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(mode)).unwrap();
        let error = check_runtime_directory(dir.path(), euid).unwrap_err();
        assert_eq!(
            error.to_string(),
            "unsafe proxy runtime directory",
            "{mode:o}"
        );
    }
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    // A directory owned by an unrelated account is foreign, even when unwritable.
    if euid != 0 {
        let foreign = euid.checked_add(1).unwrap();
        let error = check_runtime_directory(dir.path(), foreign).unwrap_err();
        assert_eq!(error.to_string(), "unsafe proxy runtime directory");
        assert!(!runtime_directory_safe(true, foreign, 0o700, euid));
    }
    // A symlink to a safe directory is not itself a directory.
    let link = dir.path().join("run-link");
    std::os::unix::fs::symlink(dir.path(), &link).unwrap();
    let error = check_runtime_directory(&link, euid).unwrap_err();
    assert_eq!(error.to_string(), "unsafe proxy runtime directory");
}
#[test]
fn lock_file_must_belong_to_the_effective_uid_and_be_private_and_unlinked() {
    use std::os::unix::fs::PermissionsExt;
    let euid = unsafe { libc::geteuid() };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("route.lock");
    std::fs::write(&path, "").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    // A 0600 file we own opens as the route lock.
    let file = open_lock(&path, euid).unwrap();
    assert_eq!(file.metadata().unwrap().mode() & 0o777, 0o600);
    drop(file);
    // Another account's file is a foreign lock, even at 0600. The predicate is
    // checked with another owner even when this process is root, so a root
    // daemon cannot silently adopt a lock another account prepared.
    assert!(!lock_file_safe(true, euid.wrapping_add(1), 0o600, 1, euid));
    assert!(!lock_file_safe(false, euid, 0o600, 1, euid));
    assert!(!lock_file_safe(true, 12345, 0o600, 1, 54321));
    let foreign = euid.checked_add(1).unwrap();
    let error = open_lock(&path, foreign).unwrap_err();
    assert_eq!(error.to_string(), "unsafe proxy route lock");
    // Group/other access and hard links are refused.
    for mode in [0o640, 0o644, 0o604, 0o666] {
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        let error = open_lock(&path, euid).unwrap_err();
        assert_eq!(error.to_string(), "unsafe proxy route lock", "{mode:o}");
    }
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let link = dir.path().join("route-hardlink.lock");
    std::fs::hard_link(&path, &link).unwrap();
    let error = open_lock(&path, euid).unwrap_err();
    assert_eq!(error.to_string(), "unsafe proxy route lock");
    assert!(!lock_file_safe(true, euid, 0o600, 2, euid));
    // A symlink is never followed into an otherwise acceptable target.
    let symlink = dir.path().join("route-symlink.lock");
    std::os::unix::fs::symlink(&path, &symlink).unwrap();
    assert!(open_lock(&symlink, euid).is_err());
}
#[test]
fn successful_inspection_warnings_do_not_fail_and_errors_keep_stderr() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("ip");
    std::fs::write(
        &script,
        "#!/bin/sh\nprintf 'warning: netlink: Route cache flush timed out\\n' >&2\nprintf '0: from all lookup 255 proto 2\\n'\n",
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    let args = ["-4", "-N", "-o", "-d", "rule", "show"];
    // Exit status, not stderr, decides success. Only stdout is parsed.
    assert_eq!(
        inspect_program(&script, &args).unwrap(),
        "0: from all lookup 255 proto 2\n"
    );
    std::fs::write(
        &script,
        "#!/bin/sh\nprintf 'warning: partial output\\n' >&2\nprintf 'RTNETLINK answers: Operation not permitted\\n' >&2\nexit 1\n",
    )
    .unwrap();
    let error = inspect_program(&script, &args).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
    let message = error.to_string();
    assert!(
        message.contains("RTNETLINK answers: Operation not permitted"),
        "{message}"
    );
}

// The fixtures below are verbatim `ip -N -o` output captured from iproute2:
// route table references are only printed for non-main tables, and rules
// print their priority as `N:` followed by the selector.
#[cfg(test)]
fn inspect_fixture(
    routes: &str,
    rules: &str,
    identity: GuardIdentity,
    lan: &str,
) -> io::Result<Snapshot> {
    let mut run = |args: &[&str]| -> io::Result<String> {
        Ok(match args {
            [_, _, _, "route", ..] => routes.to_owned(),
            _ => rules.to_owned(),
        })
    };
    inspect_with(lan, identity, &mut run)
}
#[cfg(test)]
fn inspect_v4_only(
    routes: &str,
    rules: &str,
    identity: GuardIdentity,
    lan: &str,
) -> io::Result<Snapshot> {
    let mut run = |args: &[&str]| -> io::Result<String> {
        Ok(if args[0] == "-4" {
            match args {
                [_, _, _, "route", ..] => routes.to_owned(),
                _ => rules.to_owned(),
            }
        } else {
            String::new()
        })
    };
    inspect_with(lan, identity, &mut run)
}
#[test]
fn inspect_reports_a_shadow_at_the_earliest_priority() {
    let identity = GuardIdentity::default();
    let routes = "default dev lo table 123 proto 3\n";
    for rules in [
        "0: from all lookup 255\n70: from all iif lan0 lookup 123\n32766: from all lookup 254\n",
        "0: from all lookup 255\n70: from all iif lan0 blackhole\n32766: from all lookup 254\n",
        "0: from all lookup 255\n70: from all fwmark 0x4c00/0xff00 lookup 123\n32766: from all lookup 254\n",
    ] {
        let error = inspect_fixture(routes, rules, identity, "lan0").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
        assert_eq!(
            error.to_string(),
            "proxy route guard: -4 mark 0x4c50 overlaps an earlier routing rule at priority 70"
        );
    }
    // Rules after the guard, rules matching another mark/device, and lookups
    // without a default route do not intercept it.
    for rules in [
        "0: from all lookup 255\n100: from all iif lan0 lookup 123\n",
        "0: from all lookup 255\n70: from all fwmark 0x4d00/0xff00 lookup 123\n",
        "0: from all lookup 255\n70: from all iif wan0 lookup 123\n",
        "0: from all lookup 255\n70: from all iif lan0 lookup 124\n",
    ] {
        inspect_fixture(routes, rules, identity, "lan0").unwrap();
    }
}
#[test]
fn inspect_selects_only_the_owned_objects() {
    let identity = GuardIdentity {
        table: 19635,
        priority: 69,
        ..GuardIdentity::default()
    };
    let routes = concat!(
        "default via 192.0.2.2 dev wan0 \n",
        "default dev lo table 19536 proto 3\n",
        "local default dev lo table 19635 proto 196 scope host metric 19536 \n",
        "198.51.100.0/24 dev lo table 19635 proto 197 \n",
        "2 127.0.0.0/8 dev lo table 255 proto 2\n",
    );
    let rules = concat!(
        "0: from all lookup 255 proto 2\n",
        "69: from all fwmark 0x4c50 iif lan0 lookup 19635 proto 196\n",
        "69: from all iif lan0 lookup 123 proto 0\n",
        "100: from all lookup 19536 proto 0\n",
    );
    let snapshot = inspect_v4_only(routes, rules, identity, "lan0").unwrap();
    // Two routes and two rules in the allocated table/priority make the
    // snapshot incomplete, which record() must reject.
    assert_eq!(snapshot[0].len(), 2);
    assert_eq!(snapshot[1].len(), 2);
    assert!(snapshot[2].is_empty() && snapshot[3].is_empty());
    assert!(record("id", identity, &snapshot).is_err());

    let snapshot = inspect_fixture(
        "local default dev lo table 19635 proto 196 scope host metric 19536 \n",
        "69: from all fwmark 0x4c50 iif lan0 lookup 19635 proto 196\n",
        identity,
        "lan0",
    )
    .unwrap();
    assert_eq!(snapshot[0].len(), 1);
    assert_eq!(snapshot[1].len(), 1);
    assert!(snapshot[0][0].contains("table 19635"));
    assert!(snapshot[1][0].starts_with("69:"));
    assert!(record("id", identity, &snapshot).is_ok());
}
#[test]
fn transient_inspection_failures_are_retryable_not_fatal() {
    let identity = GuardIdentity::default();
    let mut run = |args: &[&str]| -> io::Result<String> {
        assert!(args.contains(&"route") || args.contains(&"rule"));
        Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "proxy route inspection failed: transient",
        ))
    };
    let error = inspect_with("lan0", identity, &mut run).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
    let message = error.to_string();
    for fatal in [
        "unavailable: incomplete or unowned routes",
        "overlaps an earlier routing rule",
        "malformed ownership record",
        "proxy route guard",
        "proxy guard identity",
    ] {
        assert!(!message.contains(fatal), "{message}");
    }
}
#[cfg(test)]
fn lease_with(saved: &str) -> (tempfile::NamedTempFile, Lease) {
    let path = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(path.path(), saved).unwrap();
    let file = OpenOptions::new()
        .read(true)
        .append(true)
        .open(path.path())
        .unwrap();
    (
        path,
        Lease {
            file,
            id: "installed-v2 test".into(),
        },
    )
}
#[cfg(test)]
fn saved_fixture(identity: GuardIdentity, s: &Snapshot) -> String {
    record("installed-v2 test", identity, s).unwrap()
}
#[cfg(test)]
fn fixtures(identity: GuardIdentity) -> (String, String) {
    let route = format!(
        "2 default dev lo table {} proto 196 scope 254 metric 19536 \ndefault dev lo table 123 proto 3\n",
        identity.table
    );
    let rule = format!(
        "{}: from all fwmark 0x4c50 iif lan0 lookup {} proto 196\n",
        identity.priority, identity.table
    );
    (route, rule)
}
#[test]
fn recovery_requires_the_exact_committed_record() {
    let identity = GuardIdentity {
        table: 19635,
        priority: 69,
        ..GuardIdentity::default()
    };
    let (route, rule) = fixtures(identity);
    let mut run = |args: &[&str]| -> io::Result<String> {
        Ok(match args {
            [_, _, _, "route", ..] => route.clone(),
            _ => rule.clone(),
        })
    };
    // Empty record: nothing to recover, and the guard allocates a fresh identity.
    let (path, lease) = lease_with("");
    assert_eq!(lease.recover_with("lan0", &mut run).unwrap(), None);
    assert_eq!(std::fs::read_to_string(path.path()).unwrap(), "");
    // A complete record matching live state is adopted with its saved identity.
    let snapshot = inspect_with("lan0", identity, &mut run).unwrap();
    let saved = saved_fixture(identity, &snapshot);
    let (path, lease) = lease_with(&saved);
    assert_eq!(
        lease.recover_with("lan0", &mut run).unwrap(),
        Some(identity)
    );
    assert_eq!(std::fs::read_to_string(path.path()).unwrap(), saved);
    // A record whose objects changed externally is neither adopted nor edited.
    let mut foreign = |args: &[&str]| -> io::Result<String> {
        Ok(match args {
            [_, _, _, "route", ..] => route.replace("proto 196", "proto 197"),
            _ => rule.clone(),
        })
    };
    let error = lease.recover_with("lan0", &mut foreign).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(
        error.to_string(),
        "proxy route guard unavailable: incomplete or unowned routes (table 19635, priority 69)"
    );
    assert_eq!(std::fs::read_to_string(path.path()).unwrap(), saved);
    // A reservation written before a crash is not ownership of whatever is
    // there now: a full record is required to adopt it.
    let (path, lease) = lease_with(&identity_line(identity));
    let error = lease.recover_with("lan0", &mut run).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(
        std::fs::read_to_string(path.path()).unwrap(),
        identity_line(identity)
    );
    // If the objects are gone, an abandoned record is cleared and reallocated.
    let mut empty = |args: &[&str]| -> io::Result<String> {
        Ok(match args {
            [_, _, _, "route", ..] => String::new(),
            _ => "0: from all lookup 255 proto 2\n".to_owned(),
        })
    };
    let (path, lease) = lease_with(&saved);
    assert_eq!(lease.recover_with("lan0", &mut empty).unwrap(), None);
    assert_eq!(std::fs::read_to_string(path.path()).unwrap(), "");
    // Records from another format are evidence this build cannot act on.
    for saved in [
        "installed-v1 boot dev ino idx \"lan0\"\n",
        "garbage",
        "installed-v2 1 2\n",
    ] {
        let (path, lease) = lease_with(saved);
        let error = lease.recover_with("lan0", &mut run).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Other);
        assert_eq!(
            error.to_string(),
            "proxy route guard unavailable: malformed ownership record"
        );
        assert_eq!(std::fs::read_to_string(path.path()).unwrap(), saved);
    }
    // An inspection failure during recovery is transient, and does not touch
    // the record; the next attempt can still adopt it.
    let (path, lease) = lease_with(&saved);
    let mut failing = |_args: &[&str]| -> io::Result<String> {
        Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "proxy route inspection failed: busy",
        ))
    };
    let error = lease.recover_with("lan0", &mut failing).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
    assert_eq!(std::fs::read_to_string(path.path()).unwrap(), saved);
}
#[test]
fn monitor_mismatch_and_shadow_are_fatal_but_transient_failures_are_not() {
    let identity = GuardIdentity::default();
    let (route, rule) = fixtures(identity);
    let snapshot = inspect_fixture(&route, &rule, identity, "lan0").unwrap();
    let saved = saved_fixture(identity, &snapshot);
    let mut current = |args: &[&str]| -> io::Result<String> {
        Ok(match args {
            [_, _, _, "route", ..] => route.clone(),
            _ => rule.clone(),
        })
    };
    let now = inspect_with("lan0", identity, &mut current).unwrap();
    verify("installed-v2 test", identity, saved.as_bytes(), &now).unwrap();
    // A foreign replacement of one object invalidates the record.
    let mut replaced = |args: &[&str]| -> io::Result<String> {
        Ok(match args {
            [_, _, _, "route", ..] => route.clone(),
            _ => "100: from all fwmark 0x4c50 iif lan0 lookup 123 proto 197\n".to_owned(),
        })
    };
    let now = inspect_with("lan0", identity, &mut replaced).unwrap();
    let error = verify("installed-v2 test", identity, saved.as_bytes(), &now).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert!(error.to_string().contains("incomplete or unowned routes"));
    // A new earlier shadow is detected by inspection itself.
    let mut shadowed = |args: &[&str]| -> io::Result<String> {
        Ok(match args {
            [_, _, _, "route", ..] => route.clone(),
            _ => format!("{rule}70: from all iif lan0 lookup 123 proto 0\n"),
        })
    };
    let error = inspect_with("lan0", identity, &mut shadowed).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
    assert!(
        error
            .to_string()
            .contains("overlaps an earlier routing rule at priority 70")
    );
    // The fatal list in proxy/runtime.rs matches every ownership failure.
    for error in [
        error,
        verify("installed-v2 test", identity, saved.as_bytes(), &now).unwrap_err(),
    ] {
        let message = error.to_string();
        assert!(
            message.contains("proxy route guard")
                || message.contains("overlaps an earlier routing rule")
        );
    }
}
#[test]
fn reserve_and_commit_replace_the_record_atomically_enough() {
    let (path, lease) = lease_with("");
    let identity = GuardIdentity {
        table: 19635,
        priority: 69,
        ..GuardIdentity::default()
    };
    lease.reserve(identity).unwrap();
    assert_eq!(
        std::fs::read_to_string(path.path()).unwrap(),
        identity_line(identity)
    );
    lease.reserve(GuardIdentity::default()).unwrap();
    assert_eq!(
        std::fs::read_to_string(path.path()).unwrap(),
        identity_line(GuardIdentity::default())
    );
}
