//! Local IPv4 evidence for a PPP session and optional pppd ownership.
use crate::Error;
mod weighted;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    io::{self, Read},
    net::{Ipv4Addr, Ipv6Addr},
    os::fd::AsRawFd,
    os::unix::process::ExitStatusExt,
    process::{Child, ChildStderr, Command, ExitStatus, Stdio},
    sync::{
        Arc, Condvar, LazyLock, Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
pub use weighted::weighted_hook;

/// pppd reads `+ua` with `fgets` into `MAXNAMELEN`/`MAXSECRETLEN` (256) buffers
/// using `fgets(buf, 256 - 1, ...)`: 254 characters plus NUL at most. A username
/// line must also leave room for its newline, so the limits are 253 and 254 bytes.
pub const USERNAME_MAX: usize = 253;
pub const PASSWORD_MAX: usize = 254;

/// `ARPHRD_ETHER` and `ARPHRD_PPP` from `<linux/if_arp.h>`; the values
/// `/sys/class/net/<dev>/type` and `SIOCGIFHWADDR` report as `sa_family`.
const ARPHRD_ETHER: i32 = 1;
const ARPHRD_PPP: i32 = 512;

/// Bounded tail of pppd's stderr kept for diagnostics. Reading never stops, so
/// a verbose pppd cannot fill the pipe and block on a write.
const STDERR_TAIL_BYTES: usize = 4096;
/// At most this many non-empty trailing lines form the summary.
const STDERR_SUMMARY_LINES: usize = 3;
/// Upper bound on the summary in characters, including a truncation marker.
const STDERR_SUMMARY_CHARS: usize = 512;
/// How long a failed child's stderr pipe is drained before summarizing.
const STDERR_DRAIN_TIMEOUT: Duration = Duration::from_millis(250);
/// Small per-interface table of the most recent managed dial failure.
const LAST_ERROR_LIMIT: usize = 64;
/// Replacement for credential text that would otherwise appear in a summary.
const REDACTED: &str = "[***]";
/// Substrings that mark a pppd stderr line as a diagnostic rather than noise
/// (banner, license and usage text). Matched case-insensitively.
const STDERR_ERROR_HINTS: &[&str] = &[
    "error",
    "fail",
    "unrecognized",
    "unknown",
    "invalid",
    "cannot",
    "can't",
    "couldn't",
    "unable",
    "permission",
    "denied",
    "refused",
    "privilege",
    "requires root",
    "no such",
    "not found",
    "not supported",
    "does not support",
    "missing",
    "timeout",
    "timed out",
    "aborted",
];

/// Managed PPPoE connection identity. The password is only ever written to the
/// private `+ua` file; it is absent from `Debug` output and from command arguments.
#[derive(Clone, PartialEq, Eq)]
pub struct PppoeCredentials {
    pub device: String,
    pub username: String,
    pub password: String,
}

impl std::fmt::Debug for PppoeCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PppoeCredentials")
            .field("device", &self.device)
            .finish_non_exhaustive()
    }
}

impl PppoeCredentials {
    pub fn new(device: &str, username: &str, password: &str) -> Result<Self, Error> {
        let credentials = Self {
            device: device.into(),
            username: username.into(),
            password: password.into(),
        };
        credentials.validate()?;
        Ok(credentials)
    }

    /// Reject values pppd cannot or must not read from the `+ua` file. Messages
    /// name the field only, never the supplied value.
    pub fn validate(&self) -> Result<(), Error> {
        for (valid, message) in [
            (valid_device(&self.device), "invalid PPPoE device"),
            (valid_username(&self.username), "invalid PPPoE username"),
            (valid_password(&self.password), "invalid PPPoE password"),
        ] {
            if !valid {
                return Err(Error::new("pppoe", message).with_kind("pppoe_credentials_invalid"));
            }
        }
        Ok(())
    }
}

fn valid_interface_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() < libc::IFNAMSIZ
        && !matches!(name, "lo" | "." | "..")
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
}

pub fn valid_interface(name: &str) -> bool {
    valid_interface_name(name)
}

pub fn valid_device(name: &str) -> bool {
    valid_interface_name(name)
}

pub fn valid_username(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= USERNAME_MAX
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"@._+-".contains(&b))
}

pub fn valid_password(password: &str) -> bool {
    !password.is_empty()
        && password.len() <= PASSWORD_MAX
        && !password.bytes().any(|b| matches!(b, b'\r' | b'\n' | 0))
}

/// Kernel interface type (`ARPHRD_*`) of `device`, read with `SIOCGIFHWADDR`.
/// The ioctl proves the interface exists in this network namespace and returns
/// its hardware type in one call; `/sys/class/net` can be incomplete in a
/// private namespace, so it is not used for the decision.
fn device_type(device: &str) -> io::Result<i32> {
    let socket = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    // SAFETY: `ifreq` is plain-old data and an all-zero value is a valid
    // starting point before the name is copied in.
    let mut request: libc::ifreq = unsafe { std::mem::zeroed() };
    if device.len() >= request.ifr_name.len() || device.as_bytes().contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    for (slot, byte) in request.ifr_name.iter_mut().zip(device.bytes()) {
        *slot = byte as libc::c_char;
    }
    // SAFETY: a successful SIOCGIFHWADDR on this IPv4 socket fills
    // `ifr_hwaddr` with a `sockaddr` whose `sa_family` is the ARPHRD type.
    unsafe {
        if libc::ioctl(socket.as_raw_fd(), libc::SIOCGIFHWADDR, &mut request) < 0 {
            return Err(io::Error::last_os_error());
        }
        let address = std::ptr::addr_of!(request.ifr_ifru.ifru_hwaddr)
            .cast::<libc::sockaddr>()
            .read_unaligned();
        Ok(i32::from(address.sa_family))
    }
}

/// Refuse a `device` that is absent, of another type, or not observable right
/// now. This runs before pppd starts, so a missing USB adapter becomes a named,
/// retryable failure instead of a generic pppd exit. The device is never opened
/// or modified here. A probe error is reported as retryable rather than as
/// absence, so a transient failure cannot be mistaken for a missing adapter.
fn validate_device_with(
    device: &str,
    probe: impl FnOnce(&str) -> io::Result<i32>,
) -> Result<(), Error> {
    let kind = match probe(device) {
        Ok(kind) => kind,
        Err(error) if matches!(error.raw_os_error(), Some(code) if code == libc::ENODEV || code == libc::ENOENT) =>
        {
            return Err(
                Error::new("pppoe", format!("PPPoE device {device} does not exist"))
                    .with_kind("pppoe_device_missing"),
            );
        }
        Err(_) => {
            return Err(Error::new(
                "pppoe",
                format!("PPPoE device {device} cannot be inspected"),
            )
            .with_kind("pppoe_device_unavailable"));
        }
    };
    if kind == ARPHRD_ETHER || kind == ARPHRD_PPP {
        return Ok(());
    }
    Err(Error::new(
        "pppoe",
        format!("PPPoE device {device} is not an Ethernet or PPP interface"),
    )
    .with_kind("pppoe_device_type"))
}

fn validate_device(device: &str) -> Result<(), Error> {
    validate_device_with(device, device_type)
}

/// Bytes kept from the tail of pppd's stderr plus whether the pipe reached EOF.
struct Tail {
    bytes: VecDeque<u8>,
    /// Overflow cut a line in the middle and no newline followed in the window;
    /// drop everything up to the next newline so the retained tail never starts
    /// with a fragment of a line (which could be the tail of a credential).
    discard_partial: bool,
    eof: bool,
}

/// Reader thread draining pppd's stderr until EOF, keeping only a bounded tail.
/// Reading never stops: a full pipe would block pppd on write, and closing the
/// read end early would kill pppd with SIGPIPE.
struct StderrCapture {
    shared: Arc<(Mutex<Tail>, Condvar)>,
    reader: Option<thread::JoinHandle<()>>,
}

/// Append bytes to the bounded tail. On overflow it keeps the newest bytes and
/// drops the partial line now at the start, so the tail always begins at a line
/// boundary: a leading fragment could be the tail end of a credential pppd
/// echoed, which whole-value redaction could no longer recognize.
fn extend_tail(tail: &mut Tail, mut chunk: &[u8]) {
    if tail.discard_partial {
        match chunk.iter().position(|&byte| byte == b'\n') {
            Some(position) => {
                chunk = &chunk[position + 1..];
                tail.discard_partial = false;
            }
            None => return,
        }
    }
    tail.bytes.extend(chunk);
    if tail.bytes.len() <= STDERR_TAIL_BYTES {
        return;
    }
    let excess = tail.bytes.len() - STDERR_TAIL_BYTES;
    tail.bytes.drain(..excess);
    match tail.bytes.iter().position(|&byte| byte == b'\n') {
        Some(position) => {
            tail.bytes.drain(..=position);
        }
        None => {
            tail.bytes.clear();
            tail.discard_partial = true;
        }
    }
}

impl StderrCapture {
    fn spawn(mut pipe: ChildStderr) -> Self {
        let shared: Arc<(Mutex<Tail>, Condvar)> = Arc::new((
            Mutex::new(Tail {
                bytes: VecDeque::new(),
                discard_partial: false,
                eof: false,
            }),
            Condvar::new(),
        ));
        let worker = Arc::clone(&shared);
        let spawned = thread::Builder::new()
            .name("pppoe-stderr".into())
            .spawn(move || {
                let mut chunk = [0u8; 1024];
                loop {
                    match pipe.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(n) => {
                            let (lock, _) = &*worker;
                            let mut tail = lock.lock().unwrap_or_else(|e| e.into_inner());
                            extend_tail(&mut tail, &chunk[..n]);
                        }
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }
                let (lock, ready) = &*worker;
                let mut tail = lock.lock().unwrap_or_else(|e| e.into_inner());
                tail.eof = true;
                ready.notify_all();
            });
        let mut capture = Self {
            shared,
            reader: None,
        };
        match spawned {
            Ok(reader) => capture.reader = Some(reader),
            Err(_) => {
                // The failed spawn dropped the pipe, closing its read end; mark
                // the capture finished so nobody waits for a tail that will
                // never arrive. This only happens under thread exhaustion.
                let (lock, ready) = &*capture.shared;
                let mut tail = lock.lock().unwrap_or_else(|e| e.into_inner());
                tail.eof = true;
                ready.notify_all();
            }
        }
        capture
    }

    /// Wait at most `STDERR_DRAIN_TIMEOUT` for the reader to reach EOF, then
    /// return the retained tail. The reader is joined only after EOF; a still
    /// running pppd keeps its reader alive for a later call.
    fn collect(&mut self) -> Vec<u8> {
        let (lock, ready) = &*self.shared;
        let deadline = Instant::now() + STDERR_DRAIN_TIMEOUT;
        let mut tail = lock.lock().unwrap_or_else(|e| e.into_inner());
        while !tail.eof {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            if remaining.is_zero() {
                break;
            }
            let (next, timeout) = ready
                .wait_timeout(tail, remaining)
                .unwrap_or_else(|e| e.into_inner());
            tail = next;
            if timeout.timed_out() {
                break;
            }
        }
        let eof = tail.eof;
        let bytes: Vec<u8> = tail.bytes.iter().copied().collect();
        drop(tail);
        if eof && let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        bytes
    }
}

/// Drop ANSI CSI escapes and control characters other than newline and tab.
fn plain_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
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
        if ch == '\n' || ch == '\t' || !ch.is_control() {
            out.push(ch);
        }
    }
    out
}

fn diagnostic_line(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    lower.contains("pppd:") || STDERR_ERROR_HINTS.iter().any(|hint| lower.contains(hint))
}

fn truncate_chars(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let mut out: String = text.chars().take(limit.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Turn the captured stderr tail into one bounded summary. Credentials are
/// redacted before any filtering or truncation, so a secret can neither be
/// emitted nor survive as a partial fragment at a cut. Diagnostic lines (pppd
/// error text) are preferred over the version banner and usage noise that pppd
/// prints after an option error; only the last few of them are kept.
fn summarize_stderr(bytes: &[u8], username: &str, password: &str) -> String {
    // Redact the exact output first, then strip terminal controls and redact
    // again using the stripped credential forms: a control sequence (from
    // pppd, a wrapped log, or a password that itself contains controls) must
    // not keep the whole value from matching and leave its remainder exposed.
    let mut raw = String::from_utf8_lossy(bytes).into_owned();
    for secret in secrets(username, password) {
        raw = raw.replace(secret, REDACTED);
    }
    let mut text = plain_text(&raw);
    let stripped: Vec<String> = secrets(username, password)
        .into_iter()
        .map(plain_text)
        .filter(|secret| !secret.is_empty())
        .collect();
    for secret in &stripped {
        text = text.replace(secret.as_str(), REDACTED);
    }
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let diagnostic = lines.iter().any(|line| diagnostic_line(line));
    let chosen: Vec<&str> = if diagnostic {
        lines
            .iter()
            .copied()
            .filter(|line| diagnostic_line(line))
            .collect()
    } else {
        lines
    };
    let summary = pick_lines(chosen, diagnostic).join(" | ");
    truncate_chars(&summary, STDERR_SUMMARY_CHARS)
}

/// Keep at most `STDERR_SUMMARY_LINES` distinct lines. Diagnostic output is
/// chronological: the first error names the cause and the last ones show the
/// final state, so a long diagnostic keeps both ends. Output with no diagnostic
/// marker is ordinary text; its tail is what matters.
fn pick_lines<'a>(lines: Vec<&'a str>, diagnostic: bool) -> Vec<&'a str> {
    let mut unique: Vec<&'a str> = Vec::new();
    for line in lines {
        if !unique.contains(&line) {
            unique.push(line);
        }
    }
    if unique.len() <= STDERR_SUMMARY_LINES {
        return unique;
    }
    if diagnostic {
        let tail = unique.len() - (STDERR_SUMMARY_LINES - 1);
        let mut kept = unique[..1].to_vec();
        kept.extend_from_slice(&unique[tail..]);
        kept
    } else {
        unique.split_off(unique.len() - STDERR_SUMMARY_LINES)
    }
}

/// Non-empty credential values, longest first so a password containing the
/// username (or the reverse) is replaced whole rather than in pieces.
fn secrets<'a>(username: &'a str, password: &'a str) -> Vec<&'a str> {
    let mut secrets: Vec<&str> = Vec::new();
    if !password.is_empty() {
        secrets.push(password);
    }
    if !username.is_empty() && username != password {
        secrets.push(username);
    }
    secrets.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
    secrets
}

/// Classify a pppd exit and attach the redacted stderr summary. Codes 19, 2 and
/// 4 keep their historical wording; other documented pppd codes and signal
/// deaths get their own kind so callers can tell them apart.
fn exit_failure(exit: ExitStatus, summary: &str) -> (&'static str, String) {
    let detail = if summary.is_empty() {
        String::new()
    } else {
        format!(": {summary}")
    };
    if let Some(code) = exit.code() {
        let (kind, base) = match code {
            19 => ("pppoe_auth_failed", "PPP authentication failed"),
            2 => ("pppoe_options_rejected", "pppd options rejected"),
            4 => ("pppoe_kernel_unavailable", "kernel PPP unavailable"),
            3 => ("pppoe_privilege_required", "pppd requires root privilege"),
            5 => ("pppoe_terminated", "pppd was terminated by a signal"),
            10 => ("pppoe_negotiation_failed", "PPP negotiation failed"),
            1 => ("pppoe_fatal", "pppd terminated with a fatal error"),
            _ => ("pppoe_exited", "pppd exited"),
        };
        let message = match code {
            1 | 2 | 3 | 4 | 5 | 10 | 19 => format!("{base} (pppd exit {code}){detail}"),
            _ => format!("{base} with status {code}{detail}"),
        };
        return (kind, message);
    }
    let signal = exit.signal().unwrap_or(0);
    (
        "pppoe_signaled",
        format!("pppd terminated by signal {signal}{detail}"),
    )
}

type LastErrors = BTreeMap<String, (u64, Value)>;

/// Per-interface table of recent managed dial failures in this process. It is
/// bounded so a long-lived gateway cannot accumulate diagnostics forever.
static LAST_ERRORS: LazyLock<Mutex<LastErrors>> = LazyLock::new(|| Mutex::new(BTreeMap::new()));
static LAST_ERROR_SEQUENCE: AtomicU64 = AtomicU64::new(0);

fn last_errors() -> MutexGuard<'static, LastErrors> {
    LAST_ERRORS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Most recent managed dial failure recorded for `interface` in this process,
/// as the `last_error` object exposed by status: `kind`, `message`, `exit_code`,
/// `signal`, redacted `stderr` summary and `captured_at`. `None` means no
/// failure is recorded since the last clean start or live check. It is not
/// persisted across gateway restarts and is not proof of link health.
pub fn last_error(interface: &str) -> Option<Value> {
    last_errors().get(interface).map(|(_, value)| value.clone())
}

fn clear_last_error(interface: &str) {
    if !valid_interface(interface) {
        return;
    }
    last_errors().remove(interface);
}

fn record_failure(
    interface: &str,
    error: &Error,
    exit_code: Option<i32>,
    signal: Option<i32>,
    stderr: Option<&str>,
) {
    if !valid_interface(interface) {
        return;
    }
    let value = json!({
        "kind": error.kind().unwrap_or("pppoe"),
        "message": error.message(),
        "exit_code": exit_code,
        "signal": signal,
        "stderr": stderr,
        "captured_at": crate::observation::captured_at(),
    });
    remember(&mut last_errors(), interface, value);
}

/// Store a record, replacing any previous one for the same interface. When the
/// table is full the oldest recorded entry is dropped (approximate by insertion
/// order, which is all the table needs: it is a diagnostic convenience).
fn remember(table: &mut LastErrors, interface: &str, value: Value) {
    let sequence = LAST_ERROR_SEQUENCE.fetch_add(1, Ordering::Relaxed) + 1;
    table.insert(interface.to_string(), (sequence, value));
    while table.len() > LAST_ERROR_LIMIT {
        let Some(oldest) = table
            .iter()
            .min_by_key(|(_, (sequence, _))| *sequence)
            .map(|(key, _)| key.clone())
        else {
            break;
        };
        table.remove(&oldest);
    }
}

/// Record a failed start and return the same error to the caller.
fn fail_after(interface: &str, error: Error) -> Error {
    record_failure(interface, &error, None, None, None);
    error
}

fn pppd_command(interface: &str, credentials: &PppoeCredentials, ipv6: bool) -> Command {
    let mut command = Command::new("/usr/sbin/pppd");
    // pppd switches its option channel from the tty channel to the PPPoE
    // plugin's channel as soon as it reads `nic-<device>`. TTY-only options
    // (`nocrtscts`, `nolock`, `local`, `logfd`) are no longer recognised after
    // that switch and pppd exits with "unrecognized option"; keep them first.
    // `logfd 2` moves pppd's log from stdout (the default for a detached child)
    // to stderr, which Loimi reads through a bounded pipe for diagnostics.
    command
        .args(["nocrtscts", "nolock", "local", "logfd", "2"])
        .arg("plugin")
        .arg("pppoe.so")
        .arg(format!("nic-{}", credentials.device))
        .args(["ifname", interface])
        .args([
            "nodetach",
            "persist",
            "maxfail",
            "0",
            "holdoff",
            "10",
            "noipdefault",
            "nodefaultroute",
            "usepeerdns",
            "hide-password",
            "noresolvconf",
            "noauth",
            "noproxyarp",
            "mtu",
            "1492",
            "mru",
            "1492",
            "lcp-echo-interval",
            "20",
            "lcp-echo-failure",
            "3",
        ])
        .arg(if ipv6 { "+ipv6" } else { "noipv6" });
    if ipv6 {
        command.arg("nodefaultroute6");
    }
    command
}

/// Own only the foreground child, never a PID read from disk.
pub struct Session {
    hook: Option<weighted::State>,
    weighted: bool,
    ipv6: bool,
    child: Option<Child>,
    /// Retained stderr reader; `None` once the child is gone and it is joined.
    stderr: Option<StderrCapture>,
    interface: String,
    credentials: PppoeCredentials,
    route: Option<(u64, Ipv4Addr)>,
}

impl Session {
    pub fn start(interface: &str, credentials: PppoeCredentials) -> Result<Self, Error> {
        Self::start_session(interface, credentials, false, false)
    }

    /// Run IPv6CP alongside IPCP; router discovery and PD belong to the caller.
    pub fn start_ipv6(interface: &str, credentials: PppoeCredentials) -> Result<Self, Error> {
        Self::start_session(interface, credentials, false, true)
    }

    /// The weighted route owner checks conflicts and publishes the default.
    pub fn start_weighted(
        interface: &str,
        credentials: PppoeCredentials,
        ipv6: bool,
    ) -> Result<Self, Error> {
        Self::start_session(interface, credentials, true, ipv6)
    }

    fn start_session(
        interface: &str,
        credentials: PppoeCredentials,
        weighted: bool,
        ipv6: bool,
    ) -> Result<Self, Error> {
        if !valid_interface(interface) {
            return Err(
                Error::new("pppoe", "invalid PPP interface").with_kind("pppoe_interface_invalid")
            );
        }
        credentials
            .validate()
            .map_err(|error| fail_after(interface, error))?;
        if credentials.device == interface {
            return Err(fail_after(
                interface,
                Error::new("pppoe", "PPPoE device must differ from interface")
                    .with_kind("pppoe_device_conflict"),
            ));
        }
        // Refuse a missing or wrong-type device before touching pppd. A USB
        // adapter that is not plugged in yet is a retryable, named failure.
        validate_device(&credentials.device).map_err(|error| fail_after(interface, error))?;
        // An existing default route is external configuration and may coexist.
        // Only a same-name PPP interface makes starting pppd ambiguous.
        if status(interface).map_err(|error| fail_after(interface, error))?["reason"]
            != "interface_missing"
        {
            return Err(fail_after(
                interface,
                Error::new("pppoe", "PPP interface already present")
                    .with_kind("pppoe_interface_exists"),
            ));
        }
        let mut command = pppd_command(interface, &credentials, ipv6);
        let hook = Some(
            weighted::State::configure(&mut command, &credentials, ipv6).map_err(|_| {
                fail_after(
                    interface,
                    Error::new("pppoe", "cannot prepare private PPP runtime state")
                        .with_kind("pppoe_state_failed"),
                )
            })?,
        );
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|_| {
                fail_after(
                    interface,
                    Error::new("pppoe", "cannot start pppd").with_kind("pppoe_spawn_failed"),
                )
            })?;
        let stderr = child.stderr.take().map(StderrCapture::spawn);
        // A clean start supersedes any earlier failure for this interface. The
        // process may still fail during negotiation; `check` records that.
        clear_last_error(interface);
        Ok(Self {
            weighted,
            ipv6,
            child: Some(child),
            stderr,
            interface: interface.into(),
            credentials,
            hook,
            route: None,
        })
    }
    pub fn check(&mut self) -> Result<(), Error> {
        let Some(child) = self.child.as_mut() else {
            return Err(Error::new("pppoe", "session stopped"));
        };
        let exit = match child.try_wait() {
            Ok(exit) => exit,
            Err(_) => {
                return Err(fail_after(
                    &self.interface,
                    Error::new("pppoe", "cannot inspect pppd process")
                        .with_kind("pppoe_check_failed"),
                ));
            }
        };
        let Some(exit) = exit else {
            clear_last_error(&self.interface);
            return Ok(());
        };
        let raw = self
            .stderr
            .as_mut()
            .map(StderrCapture::collect)
            .unwrap_or_default();
        let summary =
            summarize_stderr(&raw, &self.credentials.username, &self.credentials.password);
        let (kind, message) = exit_failure(exit, &summary);
        let error = Error::new("pppoe", message).with_kind(kind);
        record_failure(
            &self.interface,
            &error,
            exit.code(),
            exit.signal(),
            (!summary.is_empty()).then_some(summary.as_str()),
        );
        Err(error)
    }

    /// We keep the reader until pppd exits so the pipe never closes under it;
    /// once the child is gone this joins the reader and frees its buffer.
    fn drain_stderr(&mut self) {
        if let Some(mut capture) = self.stderr.take() {
            let _ = capture.collect();
        }
    }
    /// Publish only after the caller has prepared LAN and NAT for this link.
    /// External default routes are preserved: our identity is added beside
    /// them, and the kernel refuses (never replaces) a conflicting route.
    pub fn publish_route(
        &mut self,
        expected_ifindex: u64,
        expected_address: Ipv4Addr,
    ) -> Result<(), Error> {
        self.check()?;
        let state = status(&self.interface)?;
        if !can_publish(&state, expected_ifindex, expected_address) || !self.owns_link(&state) {
            return Err(Error::new(
                "pppoe",
                "PPP link changed or default route already published",
            ));
        }
        self.change_route("add", expected_address)?;
        self.route = Some((expected_ifindex, expected_address));
        match status(&self.interface) {
            Ok(after) if published(&after, expected_ifindex, expected_address) => Ok(()),
            _ => {
                self.withdraw_route()?;
                Err(Error::new("pppoe", "PPP route verification failed"))
            }
        }
    }

    fn change_route(&self, action: &str, address: Ipv4Addr) -> Result<(), Error> {
        let output = Command::new("ip")
            .args([
                "-4",
                "route",
                action,
                "default",
                "dev",
                &self.interface,
                "src",
                &address.to_string(),
                "proto",
                "static",
                "table",
                "main",
            ])
            .output()?;
        if !output.status.success() {
            return Err(Error::new("pppoe", "PPP default route update failed"));
        }
        Ok(())
    }

    pub fn withdraw_route(&mut self) -> Result<(), Error> {
        let Some((index, address)) = self.route else {
            return Ok(());
        };
        // Kernel removes device routes when pppd destroys the interface.
        let state = status(&self.interface)?;
        if state["ifindex"] == index
            && query(&["-4", "route", "show", "table", "main", "default"])?
                .iter()
                .any(|r| default_matches(r, &self.interface, address))
        {
            self.change_route("del", address)?;
        }
        self.route = None;
        Ok(())
    }
    pub fn stop(&mut self) -> Result<(), Error> {
        let _state = self.hook.take();
        let cleanup = self.withdraw_route();
        if let Some(child) = self.child.as_mut()
            && child.try_wait()?.is_none()
        {
            // SAFETY: the exclusively owned child cannot have its PID reused before wait.
            if unsafe { libc::kill(child.id() as _, libc::SIGTERM) } != 0
                && child.try_wait()?.is_none()
            {
                return Err(Error::new("pppoe", "cannot terminate pppd"));
            }
            let deadline = Instant::now() + Duration::from_secs(8);
            while child.try_wait()?.is_none() {
                if Instant::now() >= deadline {
                    child.kill()?;
                    child.wait()?;
                    self.child = None;
                    self.drain_stderr();
                    return Err(Error::new(
                        "pppoe",
                        "forced pppd shutdown; verify route cleanup",
                    ));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        self.child = None;
        self.drain_stderr();
        cleanup
    }
    pub fn redial(&mut self) -> Result<(), Error> {
        let interface = self.interface.clone();
        self.credentials
            .validate()
            .map_err(|error| fail_after(&interface, error))?;
        let weighted = self.weighted;
        let credentials = self.credentials.clone();
        self.stop()?;
        *self = Self::start_session(&interface, credentials, weighted, self.ipv6)?;
        Ok(())
    }
    pub fn dns(&self) -> Result<Vec<Ipv4Addr>, Error> {
        let state = status(&self.interface)?;
        if !link_ready(state["reason"].as_str().unwrap_or("")) {
            return Ok(vec![]);
        }
        Ok(self.link_dns(&state).unwrap_or_default())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

fn nameservers(text: &str) -> Vec<Ipv4Addr> {
    let mut out = vec![];
    for line in text.lines() {
        let mut words = line.split_ascii_whitespace();
        if words.next() == Some("nameserver")
            && let Some(ip) = words.next().and_then(|v| v.parse::<Ipv4Addr>().ok())
            && !ip.is_unspecified()
            && !ip.is_loopback()
            && !ip.is_multicast()
            && !ip.is_broadcast()
            && !out.contains(&ip)
        {
            out.push(ip)
        }
    }
    out
}

fn query(args: &[&str]) -> Result<Vec<Value>, Error> {
    let output = Command::new("ip").arg("-j").args(args).output()?;
    if !output.status.success() {
        return Err(Error::new("pppoe", "ip inspection failed").with_kind("pppoe_observe_failed"));
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|_| Error::new("pppoe", "invalid ip JSON").with_kind("pppoe_observe_failed"))
}

/// Read current namespace state without opening credentials or private state.
pub fn status(interface: &str) -> Result<Value, Error> {
    // Include links without IPv4 while IPCP is negotiating.
    let links = query(&["address", "show"])?;
    let defaults = query(&["-4", "route", "show", "table", "main", "default"])?;
    status_from(interface, &links, &defaults, || {
        query(&["-6", "route", "show", "table", "main"])
    })
}

/// Shape the status object from already read kernel state. The IPv6 routes are
/// read only for an up PPP link, so a missing interface never runs extra `ip`
/// queries. `last_error` is always present: an object after a recorded failure,
/// otherwise `null`.
fn status_from(
    interface: &str,
    links: &[Value],
    defaults: &[Value],
    ipv6_routes: impl FnOnce() -> Result<Vec<Value>, Error>,
) -> Result<Value, Error> {
    let mut state = snapshot(interface, links, defaults);
    if let Some(link) = links.iter().find(|l| l["ifname"] == interface)
        && link["link_type"] == "ppp"
        && ["UP", "LOWER_UP", "POINTOPOINT"]
            .into_iter()
            .all(|flag| has_flag(link, flag))
    {
        let routes = ipv6_routes()?;
        state["ipv6"] = ipv6_status(interface, link, &routes);
    }
    // The last recorded failure belongs to the managed session for this
    // interface, not to the current kernel snapshot. It is shown even while
    // the interface is absent, which is exactly when a failure is useful.
    attach_last_error(interface, &mut state);
    Ok(state)
}

/// Add the in-process dial-failure record to a status snapshot. Kept separate
/// so the status JSON shape can be tested without running `ip`.
fn attach_last_error(interface: &str, state: &mut Value) {
    state["last_error"] = last_error(interface).unwrap_or(Value::Null);
}

fn link_local(value: &Value) -> Option<Ipv6Addr> {
    value
        .as_str()?
        .parse::<Ipv6Addr>()
        .ok()
        .filter(Ipv6Addr::is_unicast_link_local)
}

fn ipv6_status(interface: &str, link: &Value, routes: &[Value]) -> Value {
    let addresses = link["addr_info"].as_array().into_iter().flatten();
    let mut local = addresses
        .filter(|a| {
            a["family"] == "inet6"
                && a["scope"] == "link"
                && !["tentative", "dadfailed", "deprecated"]
                    .into_iter()
                    .any(|f| a[f] == true || has_flag(a, f))
        })
        .filter_map(|a| link_local(&a["local"]));
    let (Some(local), None) = (local.next(), local.next()) else {
        return json!({"reason":"link_local_missing_or_ambiguous"});
    };
    // Linux pppd installs a direct /128 host route to the IPv6CP peer.
    let mut peers = routes
        .iter()
        .filter(|r| {
            r["dev"] == interface
                && r["gateway"].is_null()
                && r["nexthops"].is_null()
                && !has_flag(r, "linkdown")
                && (r["type"].is_null() || r["type"] == "unicast")
        })
        .filter_map(|r| {
            let dst = r["dst"].as_str()?;
            dst.strip_suffix("/128")
                .unwrap_or(dst)
                .parse::<Ipv6Addr>()
                .ok()
        })
        .filter(|peer| peer.is_unicast_link_local() && *peer != local);
    match (peers.next(), peers.next()) {
        (Some(peer), None) => json!({"reason":"negotiated", "local":local, "peer":peer}),
        _ => json!({"reason":"peer_missing_or_ambiguous", "local":local}),
    }
}

/// Owned PPP default route identity: the PPP device, static protocol, our
/// local address as source, no gateway, and metric 0. Other default routes
/// are external and are neither adopted nor removed.
fn default_matches(route: &Value, interface: &str, address: Ipv4Addr) -> bool {
    route["dst"] == "default"
        && (route["type"].is_null() || route["type"] == "unicast")
        && route["nexthops"].is_null()
        && route["nhid"].is_null()
        && route["dev"] == interface
        && route["protocol"] == "static"
        && route["prefsrc"] == address.to_string()
        && route["gateway"].is_null()
        && route
            .get("metric")
            .is_none_or(|metric| metric.is_null() || metric.as_u64() == Some(0))
}

/// States after a valid IPv4 address exists. Both "own missing" and "own
/// present" states are usable for DNS and publication decisions.
fn link_ready(reason: &str) -> bool {
    matches!(
        reason,
        "configured" | "default_missing" | "default_external" | "default_shared"
    )
}

fn can_publish(state: &Value, index: u64, address: Ipv4Addr) -> bool {
    matches!(
        state["reason"].as_str(),
        Some("default_missing" | "default_external")
    ) && state["ifindex"] == index
        && state["address"] == address.to_string()
}

fn published(state: &Value, index: u64, address: Ipv4Addr) -> bool {
    matches!(
        state["reason"].as_str(),
        Some("configured" | "default_shared")
    ) && state["ifindex"] == index
        && state["address"] == address.to_string()
}

fn has_flag(item: &Value, flag: &str) -> bool {
    item["flags"]
        .as_array()
        .is_some_and(|flags| flags.iter().any(|f| f == flag))
}

fn snapshot(interface: &str, links: &[Value], defaults: &[Value]) -> Value {
    let Some(link) = links.iter().find(|l| l["ifname"] == interface) else {
        return json!({"schema_version":1,"mode":"pppoe","interface":interface,"reason":"interface_missing","reachability":null});
    };
    let up = has_flag(link, "UP");
    let carrier = has_flag(link, "LOWER_UP");
    // A PPP session owns one IPv4 address. Extra IPv4 addresses on the link
    // are external configuration and do not hide the PPP /32 address.
    let mut candidates = Vec::new();
    for address in link["addr_info"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|a| a["family"] == "inet")
    {
        if address["scope"] != "global" || address["prefixlen"] != 32 {
            continue;
        }
        let Some(ip) = address["local"]
            .as_str()
            .and_then(|s| s.parse::<Ipv4Addr>().ok())
        else {
            continue;
        };
        if ip.is_unspecified() || ip.is_multicast() || ip.is_loopback() || ip.is_broadcast() {
            continue;
        }
        // Under iproute2 JSON a point-to-point address carries its negotiated
        // peer as "address" (older fixtures may spell the same field "peer").
        let peer = ["address", "peer"].into_iter().any(|key| {
            address[key]
                .as_str()
                .and_then(|peer| peer.parse::<Ipv4Addr>().ok())
                .is_some_and(|peer| peer != ip)
        });
        candidates.push((ip, peer));
    }
    let local = if let [(only, _)] = candidates.as_slice() {
        Some(*only)
    } else {
        // Several /32s: a matching own default route's prefsrc identifies the
        // PPP local; otherwise a unique peer-bearing address does.
        let routed: Vec<_> = candidates
            .iter()
            .filter(|(ip, _)| {
                defaults
                    .iter()
                    .any(|route| default_matches(route, interface, *ip))
            })
            .map(|(ip, _)| *ip)
            .collect();
        let peer_bearing: Vec<_> = candidates
            .iter()
            .filter(|(_, peer)| *peer)
            .map(|(ip, _)| *ip)
            .collect();
        match (routed.as_slice(), peer_bearing.as_slice()) {
            ([only], _) => Some(*only),
            ([], [only]) => Some(*only),
            _ => None,
        }
    };
    let ambiguous = local.is_none() && !candidates.is_empty();
    let own = local.map_or(0, |address| {
        defaults
            .iter()
            .filter(|route| default_matches(route, interface, address))
            .count()
    });
    let matches = own > 0;
    let foreign = defaults.len().saturating_sub(own);
    let reason = if link["link_type"] != "ppp" || !has_flag(link, "POINTOPOINT") {
        "not_ppp"
    } else if !up {
        "interface_down"
    } else if !carrier {
        "no_carrier"
    } else if ambiguous {
        "address_conflict"
    } else if local.is_none() {
        "address_missing"
    } else if defaults.is_empty() {
        "default_missing"
    } else if matches && foreign == 0 {
        "configured"
    } else if matches {
        "default_shared"
    } else {
        "default_external"
    };
    json!({
        "schema_version":1,"mode":"pppoe", "interface":interface, "ifindex":link["ifindex"],
        "mtu":link["mtu"], "admin_up":up, "carrier":carrier, "reason":reason, "address":local,
        "prefix_len":local.map(|_| 32), "main_default_matches":matches,
        "foreign_defaults":foreign, "reachability":null
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_validation_and_redaction() {
        assert!(valid_device("eth1"));
        for name in [
            "",
            "lo",
            ".",
            "..",
            "-eth1",
            "a b",
            "a/b",
            "abcdefghijklmnop",
        ] {
            assert!(!valid_device(name), "{name}");
        }
        for name in ["demo@isp", "user+tag", "a.b-c_d"] {
            assert!(valid_username(name), "{name}");
        }
        let long_user = "u".repeat(USERNAME_MAX);
        let long_password = "p".repeat(PASSWORD_MAX);
        assert!(valid_username(&long_user));
        for name in ["", "a b", "a/b", "a\nb"] {
            assert!(!valid_username(name), "{name}");
        }
        assert!(!valid_username(&"u".repeat(USERNAME_MAX + 1)));
        for password in ["secret", "p@ss \"word\" $HOME", long_password.as_str()] {
            assert!(valid_password(password), "{password}");
        }
        for password in ["", "line\nbreak", "cr\rhere", "nul\0byte"] {
            assert!(!valid_password(password), "{password:?}");
        }
        assert!(!valid_password(&"p".repeat(PASSWORD_MAX + 1)));

        let credentials = PppoeCredentials::new("eth1", "demo@isp", "PRIVATE-SECRET").unwrap();
        let debug = format!("{credentials:?}");
        assert!(
            debug.contains("eth1")
                && !debug.contains("PRIVATE-SECRET")
                && !debug.contains("demo@isp")
        );
        let error = PppoeCredentials::new("eth1", "bad user", "PRIVATE-SECRET").unwrap_err();
        assert!(!error.to_string().contains("PRIVATE-SECRET"));
        assert!(!error.to_string().contains("bad user"));

        let command = pppd_command("ppp0", &credentials, true);
        let args: Vec<_> = command
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args[..12],
            [
                "nocrtscts",
                "nolock",
                "local",
                "logfd",
                "2",
                "plugin",
                "pppoe.so",
                "nic-eth1",
                "ifname",
                "ppp0",
                "nodetach",
                "persist"
            ]
        );
        // pppd 2.5.5 switches to the PPPoE plugin option table at `nic-<dev>`;
        // tty options after that point are rejected as unrecognized.
        let plugin = args.iter().position(|a| a == "plugin").unwrap();
        let nic = args.iter().position(|a| a == "nic-eth1").unwrap();
        for tty in ["nocrtscts", "nolock", "local"] {
            let at = args.iter().position(|a| a == tty).unwrap();
            assert!(
                at < plugin && plugin < nic,
                "{tty} must precede plugin/nic: {args:?}"
            );
        }
        let logfd = args.iter().position(|a| a == "logfd").unwrap();
        assert_eq!(args[logfd + 1], "2", "pppd log messages go to stderr");
        assert!(logfd < plugin && plugin < nic, "logfd is a tty option");
        assert!(
            args.iter()
                .all(|a| !a.contains("PRIVATE-SECRET") && !a.contains("demo@isp"))
        );
        for option in [
            "noipdefault",
            "nodefaultroute",
            "usepeerdns",
            "hide-password",
            "noresolvconf",
            "noauth",
            "noproxyarp",
            "nocrtscts",
            "nolock",
            "local",
            "+ipv6",
            "nodefaultroute6",
        ] {
            assert!(args.iter().any(|a| a == option), "{option}");
        }
        let value = |option: &str| {
            let i = args.iter().position(|a| a == option).unwrap();
            args[i + 1].clone()
        };
        assert_eq!(value("mtu"), "1492");
        assert_eq!(value("mru"), "1492");
        assert_eq!(value("lcp-echo-interval"), "20");
        assert_eq!(value("lcp-echo-failure"), "3");
        let without = pppd_command("ppp0", &credentials, false);
        let args: Vec<_> = without
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(args.contains(&"noipv6".into()) && !args.contains(&"+ipv6".into()));
        assert!(!args.contains(&"nodefaultroute6".into()));

        // Session::start validates before touching the network or spawning pppd.
        let error = match Session::start(
            "ppp0",
            PppoeCredentials {
                device: "ppp0".into(),
                username: "user".into(),
                password: "secret".into(),
            },
        ) {
            Ok(_) => panic!("same device and interface must be refused"),
            Err(error) => error,
        };
        assert_eq!(error.stage(), "pppoe");
        assert_eq!(error.kind(), Some("pppoe_device_conflict"));
        // This test uses a real interface name as the logical PP interface, so
        // drop the in-process record it caused.
        clear_last_error("ppp0");
        assert!(!error.to_string().contains("secret"));
    }
    #[test]
    fn dns_and_owned_child_cleanup() {
        assert_eq!(
            nameservers(
                "nameserver 127.0.0.1
nameserver 192.0.2.1
nameserver 192.0.2.1
nameserver junk"
            ),
            [Ipv4Addr::new(192, 0, 2, 1)]
        );
        let mut session = Session {
            weighted: false,
            ipv6: false,
            hook: None,
            child: Some(Command::new("sleep").arg("30").spawn().unwrap()),
            stderr: None,
            interface: String::new(),
            credentials: PppoeCredentials {
                device: "eth0".into(),
                username: "user".into(),
                password: "secret".into(),
            },
            route: None,
        };
        session.check().unwrap();
        session.stop().unwrap();
        session.stop().unwrap();
        assert!(session.check().is_err());
    }

    #[test]
    fn observable_own_and_foreign_defaults() {
        let mut links = [json!({"ifname":"ppp0","ifindex":4,"link_type":"ppp",
            "flags":["UP","LOWER_UP","POINTOPOINT"],
            "addr_info":[{"family":"inet","scope":"global","local":"192.0.2.2",
                "peer":"192.0.2.1","prefixlen":32}]})];
        let own = json!({"dst":"default","dev":"ppp0","protocol":"static",
            "prefsrc":"192.0.2.2","metric":0});
        let foreign = json!({"dst":"default","dev":"eth0","protocol":"dhcp",
            "gateway":"10.0.0.1","prefsrc":"10.0.0.2","metric":100});
        let routes = [own.clone(), foreign.clone()];
        let check = |links: &[Value], routes: &[Value]| snapshot("ppp0", links, routes);
        let ok = check(&links, &[own.clone()]);
        let waiting = check(&links, &[]);
        let external = check(&links, &[foreign.clone()]);
        let shared = check(&links, &routes);
        let address = Ipv4Addr::new(192, 0, 2, 2);
        assert!(can_publish(&waiting, 4, address));
        assert!(can_publish(&external, 4, address));
        assert!(!can_publish(&shared, 4, address));
        assert!(!can_publish(&ok, 4, address));
        assert!(published(&ok, 4, address));
        assert!(published(&shared, 4, address));
        assert!(!published(&waiting, 4, address));
        assert!(!published(&external, 4, address));
        assert!(!can_publish(&waiting, 5, address));
        assert!(!can_publish(&waiting, 4, Ipv4Addr::new(192, 0, 2, 3)));
        assert_eq!(ok["reason"], "configured");
        assert_eq!(ok["address"], "192.0.2.2");
        assert_eq!(ok["prefix_len"], 32);
        assert_eq!(ok["main_default_matches"], true);
        assert_eq!(ok["foreign_defaults"], 0);
        assert_eq!(external["reason"], "default_external");
        assert_eq!(external["main_default_matches"], false);
        assert_eq!(external["foreign_defaults"], 1);
        assert_eq!(shared["reason"], "default_shared");
        assert_eq!(shared["main_default_matches"], true);
        assert_eq!(shared["foreign_defaults"], 1);
        assert_eq!(waiting["reason"], "default_missing");
        assert_eq!(waiting["main_default_matches"], false);
        assert_eq!(waiting["foreign_defaults"], 0);
        assert_eq!(check(&[], &[])["reason"], "interface_missing");
        links[0]["addr_info"] = json!([]);
        assert_eq!(check(&links, &[])["reason"], "address_missing");
        links[0]["flags"] = json!(["POINTOPOINT"]);
        assert_eq!(check(&links, &[])["reason"], "interface_down");
        links[0]["link_type"] = json!("ether");
        assert_eq!(check(&links, &[])["reason"], "not_ppp");
    }

    #[test]
    fn extra_addresses_are_tolerated_but_wrong_own_address_is_a_conflict() {
        let own = json!({"dst":"default","dev":"ppp0","protocol":"static",
            "prefsrc":"192.0.2.2","metric":0});
        let mut link = json!({"ifname":"ppp0","ifindex":4,"link_type":"ppp",
            "flags":["UP","LOWER_UP","POINTOPOINT"],
            "addr_info":[{"family":"inet","scope":"global","local":"192.0.2.9",
                "prefixlen":24},
                {"family":"inet","scope":"global","local":"192.0.2.2",
                    "peer":"192.0.2.1","prefixlen":32}]});
        let state = snapshot("ppp0", &[link.clone()], &[own.clone()]);
        assert_eq!(state["reason"], "configured");
        assert_eq!(state["address"], "192.0.2.2");
        assert_eq!(state["prefix_len"], 32);
        assert_eq!(state["foreign_defaults"], 0);
        // An extra local address and a foreign default are both preserved.
        let foreign = json!({"dst":"default","dev":"eth0","protocol":"static",
            "gateway":"10.0.0.1","prefsrc":"10.0.0.2","metric":100});
        let state = snapshot("ppp0", &[link.clone()], &[own.clone(), foreign]);
        assert_eq!(state["reason"], "default_shared");
        assert_eq!(state["foreign_defaults"], 1);
        // Without a usable /32 global address IPCP has not completed: missing.
        link["addr_info"] = json!([{"family":"inet","scope":"global",
            "local":"192.0.2.9","prefixlen":24}]);
        let state = snapshot("ppp0", &[link.clone()], &[own.clone()]);
        assert_eq!(state["reason"], "address_missing");
        assert_eq!(state["foreign_defaults"], 1);
        assert!(state["address"].is_null());
        // Two indistinguishable /32s are a conflict for the PPP address itself.
        link["addr_info"] = json!([
            {"family":"inet","scope":"global","local":"192.0.2.9","prefixlen":32},
            {"family":"inet","scope":"global","local":"192.0.2.10","prefixlen":32}
        ]);
        let state = snapshot("ppp0", &[link], &[own]);
        assert_eq!(state["reason"], "address_conflict");
        assert_eq!(state["address"], Value::Null);
    }

    #[test]
    fn identical_shape_foreign_default_is_not_adopted_or_removed() {
        let own = json!({"dst":"default","dev":"ppp0","protocol":"static",
            "prefsrc":"192.0.2.2","metric":0});
        let other = json!({"dst":"default","dev":"ppp0","protocol":"static",
            "prefsrc":"192.0.2.9","metric":0});
        let mut foreign_dev = own.clone();
        foreign_dev["prefsrc"] = json!("192.0.2.9");
        let mut foreign_metric = own.clone();
        foreign_metric["metric"] = json!(100);
        let mut foreign_proto = own.clone();
        foreign_proto["protocol"] = json!("boot");
        let mut foreign_gateway = own.clone();
        foreign_gateway["gateway"] = json!("192.0.2.1");
        let mut foreign_device = own.clone();
        foreign_device["dev"] = json!("eth0");
        let address = Ipv4Addr::new(192, 0, 2, 2);
        for route in [
            other,
            foreign_dev,
            foreign_metric,
            foreign_proto.clone(),
            foreign_gateway,
            foreign_device,
        ] {
            assert!(!default_matches(&route, "ppp0", address), "{route}");
        }
        assert!(default_matches(&own, "ppp0", address));
        let mut link = json!({"ifname":"ppp0","ifindex":4,"link_type":"ppp",
            "flags":["UP","LOWER_UP","POINTOPOINT"],
            "addr_info":[{"family":"inet","scope":"global","local":"192.0.2.2",
                "peer":"192.0.2.1","prefixlen":32}]});
        let state = snapshot(
            "ppp0",
            &[link.clone()],
            &[foreign_proto.clone(), own.clone()],
        );
        assert_eq!(state["reason"], "default_shared");
        assert_eq!(state["foreign_defaults"], 1);
        // A foreign route with our shape but another address is external.
        let state = snapshot("ppp0", &[link.clone()], &[foreign_proto]);
        assert_eq!(state["reason"], "default_external");
        link["addr_info"][0]["local"] = json!("192.0.2.3");
        let state = snapshot("ppp0", &[link], &[own]);
        assert_eq!(state["reason"], "default_external");
        assert_eq!(state["foreign_defaults"], 1);
    }

    #[test]
    fn multiple_32s_pick_routed_or_peer_bearing_address() {
        let address = Ipv4Addr::new(192, 0, 2, 2);
        let own = json!({"dst":"default","dev":"ppp0","protocol":"static",
            "prefsrc":"192.0.2.2","metric":0});
        let link_with = |addresses: Value| {
            json!({"ifname":"ppp0","ifindex":4,"link_type":"ppp",
                "flags":["UP","LOWER_UP","POINTOPOINT"], "addr_info":addresses})
        };
        let extra = json!({"family":"inet","scope":"global","local":"192.0.2.9",
            "prefixlen":32});
        // A peer-bearing /32 is the PPP address; the plain extra /32 is external.
        let link = link_with(json!([
            extra,
            {"family":"inet","scope":"global","local":"192.0.2.2",
                "address":"192.0.2.1","prefixlen":32}
        ]));
        let state = snapshot("ppp0", &[link.clone()], &[own.clone()]);
        assert_eq!(state["reason"], "configured");
        assert_eq!(state["address"], "192.0.2.2");
        assert_eq!(state["foreign_defaults"], 0);
        // Two plain /32s are resolved only by the own route's prefsrc.
        let link = link_with(json!([
            {"family":"inet","scope":"global","local":"192.0.2.9","prefixlen":32},
            {"family":"inet","scope":"global","local":"192.0.2.2","prefixlen":32}
        ]));
        let state = snapshot("ppp0", &[link.clone()], &[own.clone()]);
        assert_eq!(state["reason"], "configured");
        assert_eq!(state["address"], "192.0.2.2");
        // Without a route or peer to distinguish them the link is ambiguous.
        let state = snapshot("ppp0", &[link], &[]);
        assert_eq!(state["reason"], "address_conflict");
        assert!(state["address"].is_null());
        assert!(default_matches(&own, "ppp0", address));
    }

    #[test]
    fn device_probe_names_absence_type_and_retryable_failure() {
        let error = |result: io::Result<i32>| validate_device_with("eth9", |_| result).unwrap_err();
        let missing = error(Err(io::Error::from_raw_os_error(libc::ENODEV)));
        assert_eq!(missing.stage(), "pppoe");
        assert_eq!(missing.kind(), Some("pppoe_device_missing"));
        assert!(missing.message().contains("eth9"));
        let unroutable = error(Err(io::Error::from_raw_os_error(libc::ENOENT)));
        assert_eq!(unroutable.kind(), Some("pppoe_device_missing"));
        let unavailable = error(Err(io::Error::from_raw_os_error(libc::EPERM)));
        assert_eq!(unavailable.kind(), Some("pppoe_device_unavailable"));
        // Only kernel "no such device" means the interface is absent; other
        // errors stay retryable rather than claiming absence.
        let odd = error(Err(io::Error::from_raw_os_error(libc::ENXIO)));
        assert_eq!(odd.kind(), Some("pppoe_device_unavailable"));
        assert_ne!(
            unavailable.kind(),
            missing.kind(),
            "absence is not retryable"
        );
        let wrong = error(Ok(772));
        assert_eq!(wrong.kind(), Some("pppoe_device_type"));
        assert!(wrong.message().contains("eth9"));
        // Ethernet and PPP interfaces are both valid devices.
        assert!(validate_device_with("eth9", |_| Ok(1)).is_ok());
        assert!(validate_device_with("ppp9", |_| Ok(512)).is_ok());
        // The production probe reads the real namespace; no privilege needed.
        assert_eq!(
            validate_device("lo").unwrap_err().kind(),
            Some("pppoe_device_type")
        );
        assert_eq!(
            validate_device("ppptest9").unwrap_err().kind(),
            Some("pppoe_device_missing")
        );
    }

    #[test]
    fn stderr_tail_is_bounded_and_starts_at_a_line() {
        let tail = |chunks: &[&[u8]]| {
            let mut tail = Tail {
                bytes: VecDeque::new(),
                discard_partial: false,
                eof: false,
            };
            for chunk in chunks {
                extend_tail(&mut tail, chunk);
            }
            let bytes: Vec<u8> = tail.bytes.iter().copied().collect();
            (String::from_utf8(bytes).unwrap(), tail.discard_partial)
        };
        // A single oversized line with no newline keeps nothing: the window
        // holds a fragment of a line that could end in a credential's tail.
        let (text, partial) = tail(&[vec![b'x'; STDERR_TAIL_BYTES + 100].leak()]);
        assert!(text.is_empty() && partial);
        // The next newline re-synchronizes and later lines are kept.
        let (text, partial) = tail(&[b"short\n", b"x"]);
        assert_eq!(text, "short\nx");
        assert!(!partial);
        let (text, partial) = tail(&[&[b'x'; STDERR_TAIL_BYTES], b"\ntail\n"]);
        assert_eq!(text, "tail\n");
        assert!(!partial);
        // Overflow inside one chunk drops the partial first line only.
        let big = format!("{}first\nsecond\n", "z".repeat(STDERR_TAIL_BYTES));
        let (text, _) = tail(&[big.as_bytes()]);
        assert!(text.len() <= STDERR_TAIL_BYTES);
        assert!(text.starts_with("second\n") || text.ends_with("first\nsecond\n"));
        assert!(!text.starts_with('z'));
    }

    #[test]
    fn stderr_summary_redacts_credentials_and_prefers_diagnostics() {
        let username = "account@isp";
        let password = "p@ss \"word\" $HOME";
        let stderr = format!(
            "/usr/sbin/pppd: unrecognized option 'bogus'\n\
             ppp v2.5.5\n\
             Usage: pppd [ options ]\n\
             Warning: secret {password} and {username}\n\
             error: peer rejected {username} with {password}\n"
        );
        let summary = summarize_stderr(stderr.as_bytes(), username, password);
        assert!(!summary.contains(username) && !summary.contains(password));
        assert!(!summary.contains("Usage:") && !summary.contains("ppp v2.5.5"));
        assert!(summary.contains("unrecognized option"), "{summary}");
        assert!(summary.contains("peer rejected"), "{summary}");
        assert!(summary.contains(REDACTED), "{summary}");
        assert!(
            summary.lines().count() == 1,
            "joined into one line: {summary}"
        );
        // A control sequence inside the echoed secret cannot shield it.
        let disguised = format!("error: {}\u{1b}[31m{}\n", &password[..3], &password[3..]);
        let summary = summarize_stderr(disguised.as_bytes(), "nouser", password);
        assert!(!summary.contains(&password[3..]), "{summary}");
        assert!(!summary.contains("\u{1b}"), "{summary}");
        // Line selection keeps at most three distinct lines: first and last.
        let many = (1..=6)
            .map(|i| format!("error: problem {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let summary = summarize_stderr(many.as_bytes(), "user@isp", "secret-pass");
        assert!(summary.starts_with("error: problem 1"), "{summary}");
        assert!(summary.ends_with("error: problem 6"), "{summary}");
        assert_eq!(summary.matches(" | ").count(), 2, "{summary}");
    }

    #[test]
    fn stderr_summary_without_hints_and_truncation() {
        let plain = "alpha\nbeta\ngamma\ndelta\n";
        let summary = summarize_stderr(plain.as_bytes(), "user@isp", "secret-pass");
        assert_eq!(summary, "beta | gamma | delta");
        let repeated = "alpha\nalpha\nbeta\n";
        assert_eq!(
            summarize_stderr(repeated.as_bytes(), "user@isp", "secret-pass"),
            "alpha | beta"
        );
        assert_eq!(summarize_stderr(b"\n \n", "user@isp", "secret-pass"), "");
        let long = format!("error: {}", "e".repeat(STDERR_SUMMARY_CHARS * 2));
        let summary = summarize_stderr(long.as_bytes(), "user@isp", "secret-pass");
        assert_eq!(summary.chars().count(), STDERR_SUMMARY_CHARS);
        assert!(summary.ends_with('…') && !summary.contains('\n'));
        // CRLF and invalid UTF-8 do not break the summary.
        let summary = summarize_stderr(
            b"error: one\r\nerror: two\xff\r\n",
            "user@isp",
            "secret-pass",
        );
        assert_eq!(summary, "error: one | error: two\u{fffd}");
        // A single-line credential is removed from every echoed occurrence.
        let summary = summarize_stderr(b"error: p p p", "u", "p");
        assert!(
            !summary.contains('p') || summary.contains(REDACTED),
            "{summary}"
        );
        assert_eq!(summary, "error: [***] [***] [***]");
    }

    #[test]
    fn pppd_exit_codes_map_to_named_kinds_and_messages() {
        let exit = |code: i32| ExitStatus::from_raw(code << 8);
        let cases = [
            (19, "pppoe_auth_failed", "PPP authentication failed"),
            (2, "pppoe_options_rejected", "pppd options rejected"),
            (4, "pppoe_kernel_unavailable", "kernel PPP unavailable"),
            (
                3,
                "pppoe_privilege_required",
                "pppd requires root privilege",
            ),
            (5, "pppoe_terminated", "pppd was terminated by a signal"),
            (10, "pppoe_negotiation_failed", "PPP negotiation failed"),
            (1, "pppoe_fatal", "pppd terminated with a fatal error"),
            (42, "pppoe_exited", "pppd exited"),
        ];
        for (code, kind, base) in cases {
            let (actual, message) = exit_failure(exit(code), "error: details");
            assert_eq!(actual, kind, "{code}");
            assert!(message.starts_with(base), "{message}");
            assert!(
                message.contains(&format!("exit {code}")) || code == 42,
                "{message}"
            );
            assert!(message.ends_with(": error: details"));
            let (_, bare) = exit_failure(exit(code), "");
            assert!(!bare.contains(": "), "{bare}");
        }
        // A child killed by a signal has no exit code; report the signal.
        let (kind, message) = exit_failure(ExitStatus::from_raw(9), "");
        assert_eq!(kind, "pppoe_signaled");
        assert!(
            message.starts_with("pppd terminated by signal 9"),
            "{message}"
        );
        let (_, message) = exit_failure(ExitStatus::from_raw(15), "error: gone");
        assert!(message.contains("signal 15") && message.ends_with(": error: gone"));
    }

    #[test]
    fn last_error_record_is_bounded_cleared_and_not_shared() {
        let name = "ppptest-last";
        clear_last_error(name);
        assert!(last_error(name).is_none());
        let error = Error::new("pppoe", "PPP authentication failed").with_kind("pppoe_auth_failed");
        record_failure(name, &error, Some(19), None, Some("error: auth"));
        let value = last_error(name).unwrap();
        assert_eq!(value["kind"], "pppoe_auth_failed");
        assert_eq!(value["message"], "PPP authentication failed");
        assert_eq!(value["exit_code"], 19);
        assert!(value["signal"].is_null());
        assert_eq!(value["stderr"], "error: auth");
        assert!(
            value["captured_at"]
                .as_str()
                .is_some_and(|at| at.ends_with('Z') && at.contains('T'))
        );
        assert!(last_error("ppptest-other").is_none());
        // A later failure replaces the earlier one for the same interface.
        let error = Error::new("pppoe", "pppd exited with status 1").with_kind("pppoe_exited");
        record_failure(name, &error, Some(1), None, None);
        let value = last_error(name).unwrap();
        assert_eq!(value["kind"], "pppoe_exited");
        assert!(value["stderr"].is_null());
        assert_eq!(value["exit_code"], 1);
        clear_last_error(name);
        assert!(last_error(name).is_none());
        // Invalid or empty names never enter the table (nor clear it).
        record_failure("", &error, Some(1), None, None);
        record_failure("bad name", &error, Some(1), None, None);
        assert!(last_error("").is_none() && last_error("bad name").is_none());

        // The table drops its earliest record when full; this exercises the
        // bound on a private map so the process-wide table stays clean.
        let mut table = LastErrors::new();
        for i in 0..LAST_ERROR_LIMIT + 5 {
            remember(&mut table, &format!("ppptest-{i}"), json!({"kind":"pppoe"}));
        }
        assert_eq!(table.len(), LAST_ERROR_LIMIT);
        assert!(!table.contains_key("ppptest-0"));
        assert!(table.contains_key(&format!("ppptest-{}", LAST_ERROR_LIMIT + 4)));
        let mut table = LastErrors::new();
        remember(&mut table, "same", json!({"kind":"old"}));
        remember(&mut table, "same", json!({"kind":"new"}));
        assert_eq!(table.len(), 1);
        assert_eq!(table["same"].1["kind"], "new");
    }

    #[test]
    fn status_reports_last_error_even_without_the_interface() {
        let name = "ppptest-status";
        clear_last_error(name);
        let no_v6 = || -> Result<Vec<Value>, Error> { panic!("ipv6 routes read for absent link") };
        let before = status_from(name, &[], &[], no_v6).unwrap();
        assert_eq!(before["reason"], "interface_missing");
        assert!(before["last_error"].is_null());
        let error = Error::new("pppoe", "PPPoE device eth9 does not exist")
            .with_kind("pppoe_device_missing");
        record_failure(name, &error, None, None, None);
        let after = status_from(name, &[], &[], no_v6).unwrap();
        assert_eq!(after["reason"], "interface_missing");
        assert_eq!(after["last_error"]["kind"], "pppoe_device_missing");
        assert_eq!(
            after["last_error"]["message"],
            "PPPoE device eth9 does not exist"
        );
        // A healthy snapshot still carries the last recorded failure, and the
        // IPv6 route read happens (only) for an up PPP link.
        let link = json!({"ifname":name,"ifindex":4,"link_type":"ppp",
            "flags":["UP","LOWER_UP","POINTOPOINT"],
            "addr_info":[{"family":"inet","scope":"global","local":"192.0.2.2",
                "prefixlen":32,"address":"192.0.2.1"}]});
        let state = status_from(name, &[link], &[], || Ok(vec![])).unwrap();
        assert_eq!(state["reason"], "default_missing");
        assert_eq!(state["last_error"]["kind"], "pppoe_device_missing");
        assert_eq!(state["ipv6"]["reason"], "link_local_missing_or_ambiguous");
        clear_last_error(name);
    }

    #[test]
    fn start_session_reports_device_failure_before_touching_pppd() {
        let name = "ppptest-start";
        let clear = || {
            clear_last_error(name);
            clear_last_error("ppptest-device");
            clear_last_error("ppptest-user");
        };
        clear();
        // A missing device is refused with a named, retryable error before
        // `ip` or pppd runs.
        let credentials = PppoeCredentials {
            device: "ppptest9".into(),
            username: "account@isp".into(),
            password: "PRIVATE-SECRET".into(),
        };
        let error = Session::start(name, credentials).err().unwrap();
        assert_eq!(error.stage(), "pppoe");
        assert_eq!(error.kind(), Some("pppoe_device_missing"));
        assert!(error.message().contains("ppptest9"));
        assert!(!error.to_string().contains("PRIVATE-SECRET"));
        let recorded = last_error(name).unwrap();
        assert_eq!(recorded["kind"], "pppoe_device_missing");
        assert!(recorded["exit_code"].is_null() && recorded["captured_at"].is_string());
        assert_eq!(recorded["message"], error.message());
        assert!(!recorded.to_string().contains("PRIVATE-SECRET"));
        assert!(!recorded.to_string().contains("account@isp"));

        // Same-name device and interface is still refused first.
        let error = Session::start(
            "ppptest-device",
            PppoeCredentials {
                device: "ppptest-device".into(),
                username: "user".into(),
                password: "secret".into(),
            },
        )
        .err()
        .unwrap();
        assert_eq!(error.kind(), Some("pppoe_device_conflict"));
        assert_eq!(
            last_error("ppptest-device").unwrap()["kind"],
            "pppoe_device_conflict"
        );

        // Credential validation failures record a kind and echo no secret.
        let error = Session::start(
            "ppptest-user",
            PppoeCredentials {
                device: "eth1".into(),
                username: "bad user".into(),
                password: "PRIVATE-SECRET".into(),
            },
        )
        .err()
        .unwrap();
        assert_eq!(error.kind(), Some("pppoe_credentials_invalid"));
        assert_eq!(
            last_error("ppptest-user").unwrap()["kind"],
            "pppoe_credentials_invalid"
        );
        assert!(!error.to_string().contains("PRIVATE-SECRET"));
        clear();
    }

    #[test]
    fn check_records_redacted_exit_and_clears_for_a_live_child() {
        let name = "ppptest-check";
        clear_last_error(name);
        let mut child = Command::new("sh")
            .args([
                "-c",
                "printf 'Warning: secret-pass for account@isp\\nerror: auth failed for account@isp\\n' >&2; exit 19",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stderr = child.stderr.take().map(StderrCapture::spawn);
        let mut session = Session {
            weighted: false,
            ipv6: false,
            hook: None,
            child: Some(child),
            stderr,
            interface: name.into(),
            credentials: PppoeCredentials {
                device: "eth1".into(),
                username: "account@isp".into(),
                password: "secret-pass".into(),
            },
            route: None,
        };
        let error = loop {
            match session.check() {
                Ok(()) => std::thread::sleep(Duration::from_millis(10)),
                Err(error) => break error,
            }
        };
        assert_eq!(error.stage(), "pppoe");
        assert_eq!(error.kind(), Some("pppoe_auth_failed"));
        assert!(
            error.message().starts_with("PPP authentication failed"),
            "{error}"
        );
        assert!(
            error.message().contains("error: auth failed for [***]"),
            "{error}"
        );
        assert!(!error.to_string().contains("secret-pass"), "{error}");
        assert!(!error.to_string().contains("account@isp"), "{error}");
        let recorded = last_error(name).unwrap();
        assert_eq!(recorded["kind"], "pppoe_auth_failed");
        assert_eq!(recorded["exit_code"], 19);
        assert!(recorded["signal"].is_null());
        assert_eq!(recorded["message"], error.message());
        assert_eq!(recorded["stderr"], "error: auth failed for [***]");
        assert!(!recorded.to_string().contains("secret-pass"));
        assert!(!recorded.to_string().contains("account@isp"));
        // Stop does not clear the record, and a stopped session's check must
        // neither overwrite nor clear it.
        session.stop().unwrap();
        assert_eq!(last_error(name).unwrap()["kind"], "pppoe_auth_failed");
        let stopped = session.check().unwrap_err();
        assert_eq!(stopped.message(), "session stopped");
        assert_eq!(last_error(name).unwrap()["kind"], "pppoe_auth_failed");

        // A live child clears any earlier failure on a successful check.
        let live = "ppptest-live";
        clear_last_error(live);
        record_failure(
            live,
            &Error::new("pppoe", "old").with_kind("pppoe_exited"),
            Some(1),
            None,
            None,
        );
        let mut session = Session {
            weighted: false,
            ipv6: false,
            hook: None,
            child: Some(Command::new("sleep").arg("30").spawn().unwrap()),
            stderr: None,
            interface: live.into(),
            credentials: PppoeCredentials {
                device: "eth0".into(),
                username: "user".into(),
                password: "secret".into(),
            },
            route: None,
        };
        session.check().unwrap();
        assert!(last_error(live).is_none());
        session.stop().unwrap();
        clear_last_error(name);
        clear_last_error(live);
    }
}
