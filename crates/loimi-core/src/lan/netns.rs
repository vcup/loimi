//! The network namespace a record belongs to, and why a path cannot be one.
//!
//! # The gap this closes (B7)
//!
//! [`crate::lan::forwarding`] and [`crate::lan::source_validation`] keep one record
//! per **network namespace**, because `net.ipv4.ip_forward` and the per-interface
//! `rp_filter` vector are namespace-scoped resources. Until this module the record
//! said so in prose and was keyed by a *path*: `DEFAULT_STATE_PATH` is
//! `/run/loimi/forwarding.toml`, and `/run` is **not** namespaced — a network
//! namespace virtualises the network stack, nothing else. Two consequences, both
//! measured against two namespaces sharing one `/run`:
//!
//! * **Adoption across namespaces.** Namespace A records baseline `0` (its
//!   `ip_forward` was off) and enables forwarding. Namespace B, whose operator had
//!   `ip_forward = 1` before the gateway existed, opens the *same* file, finds an
//!   owner digests that matches its own spelling, and adopts `0` as its pre-state.
//!   B's `stop` then writes `0` into B's namespace — a value B never observed, on
//!   a host where B's own pre-state was `1`. The record was faithful to its
//!   protocol; the namespace was not in the protocol.
//! * **False refusal between namespaces.** Two gateways in two namespaces with two
//!   different lease files both fully own their own namespace, and yet each sees a
//!   record naming the other slice and refuses with `forwarding_foreign`. The
//!   refusal is meant for "another slice in *this* namespace", and it was being
//!   raised for "another namespace".
//!
//! Both are the same defect: the resource is per namespace and the identity was per
//! path. The fix is to put the namespace into the identity.
//!
//! # What identifies a namespace (B7, then B8)
//!
//! [`NetnsIdentity`] is `(netns_id, boot_id, cookie)`.
//!
//! * `netns_id` is the **inode of `/proc/self/ns/net`**, read as a link
//!   (`net:[4026531833]`). It is the number `NS_GET_*` ioctls and `stat`
//!   (`st_ino`) both report, and it is what distinguishes two namespaces in one
//!   boot.
//! * `boot_id` is `/proc/sys/kernel/random/boot_id`, the kernel's own per-boot
//!   UUID.
//! * `cookie` is **`SO_NETNS_COOKIE`** (`getsockopt(2)` on any socket, decimal
//!   text), the kernel's per-namespace **incarnation** number. B7 read a pair and
//!   was wrong for one measured reason: **nsfs inode numbers are reused inside a
//!   single boot.** They are drawn from a low counter and handed back when a
//!   namespace dies, so two successive `unshare -n` invocations on this host both
//!   reported inode `4026532838` (and `4026532921`) while their cookies were
//!   `14330`/`14336` (and `14332`/`14338`). `/run` survives a namespace's death, so
//!   a record from the *dead* incarnation sat at the path the *new* incarnation's
//!   default was derived from, carried the same `(inode, boot)`, and was adopted:
//!   the new namespace's operator had `ip_forward = 1`, the record said `0`, and
//!   the first `stop` wrote `0` — B7 again, one dimension down. The cookie is the
//!   only namespace fact in this list that is unique for the life of the boot
//!   (`net->net_cookie` is drawn once per namespace from a per-boot generator and
//!   never reused), and it is the dimension that closes B8.
//!
//! The boot id is not decoration either: cookies are seeded per boot, so a record
//! on a durable filesystem can outlive the boot that minted one.
//!
//! # What happens when any of them cannot be read
//!
//! [`NetnsIdentity::read`] fails with [`UNREADABLE`], naming what could not be read
//! and why, and **no caller falls back to a smaller identity**. A gateway that
//! cannot prove which namespace incarnation it is in cannot prove which record is
//! its own, and guessing is how two namespaces share one pre-state — the fallback
//! B7 already refused for the inode/boot pair is refused again here for the cookie.
//! The kernel that gained `SO_NETNS_COOKIE` is 5.14; a host that answers
//! `ENOPROTOOPT` is told exactly that, and told that this build has no two-dimension
//! fallback by design. The refusal is a *host* fact rather than slice damage, so
//! callers that turn it into a lifecycle word keep the slice `已停用` (see
//! `service.rs`'s capability-gap path): nothing was started, nothing is owed, and
//! `需恢复` would claim a debt that does not exist.
//!
//! # Why the identity is read once, at plan time
//!
//! [`crate::lan::LanPlan`] is documented as a pure configuration contract, and this
//! module is the one place where that purity yields — deliberately, and with a
//! named consequence. The plan is where the record *path* is decided, so it is where
//! the namespace must be decided too; reading it later would let `apply` and
//! `release` disagree with each other across a `setns(2)`. The consequence is the
//! fix: the same configuration resolved in two namespaces now yields two plans with
//! two record paths, which is exactly the property B7 was missing. The seam is
//! [`NetnsProbe`] (plus [`NetnsCookieReader`] inside it) so a test can decide every
//! failure without a kernel.

use crate::Error;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The refusal a namespace identity that cannot be read produces.
pub const UNREADABLE: &str = "netns_unreadable";

/// Where the kernel answers "which network namespace am I in".
pub const NETNS_PATH: &str = "/proc/self/ns/net";
/// Where the kernel answers "which boot am I in".
pub const BOOT_ID_PATH: &str = "/proc/sys/kernel/random/boot_id";
/// The socket option that answers "which incarnation of that namespace am I in".
///
/// `SO_NETNS_COOKIE`, added in Linux 5.14 (`e8b9eab99232`, "net: retrieve netns
/// cookie via getsocketopt"). The value is `net->net_cookie`: drawn once when the
/// namespace is set up and never reused for the life of the boot, which is what
/// makes it the dimension that survives nsfs inode reuse. Spelled as the number
/// rather than through `libc::SO_NETNS_COOKIE` so a build against an older libc
/// cannot silently read a different option.
pub const NETNS_COOKIE_OPTION: libc::c_int = 71;

/// The directory the per-namespace default records live in.
///
/// One directory, two records: the forwarding record and the reverse-path record
/// are the same namespace's two resources and are derived from one another (see
/// [`crate::lan::plan::LanPlan::source_validation_state_path`]), so a namespace
/// that moves one moves both.
pub const RECORD_DIRECTORY: &str = "/run/loimi";
/// The forwarding record's file-name prefix, completed with the namespace identity.
pub const FORWARDING_PREFIX: &str = "forwarding-";
/// The reverse-path record's file-name prefix, completed with the namespace identity.
pub const SOURCE_VALIDATION_PREFIX: &str = "source-validation-";
/// Both default records are TOML documents.
pub const RECORD_SUFFIX: &str = ".toml";
/// The pre-global record every namespace shared, before B7 gave the name an inode.
///
/// It is [`crate::lan::forwarding::DEFAULT_STATE_PATH`] spelled once, because the
/// upgrade refusal has to name the file an operator is looking for *and* the one this
/// build now writes — and a second literal is a second place for the two to drift.
pub const PRE_B7_FORWARDING_PATH: &str = "/run/loimi/forwarding.toml";
/// The reverse-path record's pre-global name, beside the forwarding one.
pub const PRE_B7_SOURCE_VALIDATION_PATH: &str = "/run/loimi/source-validation.toml";

/// The B7 default names for one inode: what a build without the cookie wrote.
///
/// Two of them, because B7 derived both records from the same `<inode>` and B8's
/// upgrade has to see both: a v2 forwarding record left at
/// `forwarding-<inode>.toml` is the pre-state this build must refuse, and the paired
/// v2 reverse-path record at `source-validation-<inode>.toml` holds baselines that
/// belong to nobody provable. `inode` is the *decimal* nsfs inode text
/// ([`NetnsIdentity::netns_id`]).
pub fn b7_forwarding_path(inode: &str) -> PathBuf {
    Path::new(RECORD_DIRECTORY).join(format!("{FORWARDING_PREFIX}{inode}{RECORD_SUFFIX}"))
}

/// The B7 reverse-path record's default name for one inode (see
/// [`b7_forwarding_path`]).
pub fn b7_source_validation_path(inode: &str) -> PathBuf {
    Path::new(RECORD_DIRECTORY).join(format!("{SOURCE_VALIDATION_PREFIX}{inode}{RECORD_SUFFIX}"))
}

/// A record an earlier build derived for this namespace, found where this build no
/// longer looks (B7's inode-only name, or the pre-B7 file every namespace shared).
///
/// It is *evidence*, never a record this build may act on: it names no incarnation
/// (B7's did not) or no namespace at all (the pre-B7 file), so the only safe answer
/// is the named refusal plus the value it carries, which is the operator's only
/// evidence of the pre-state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupersededRecord {
    /// The file found at an earlier build's default name.
    pub path: PathBuf,
    /// The file's text when it can be read, never adopted and never written.
    ///
    /// Deliberately the *whole document*: which field holds the pre-state is the
    /// record shape's business, so each module reads its own field out of this text
    /// ([`crate::lan::forwarding`] `baseline`, [`crate::lan::source_validation`]
    /// `baselines`) instead of this type guessing. A file that is not text is
    /// `None` — reported as such, never as absent.
    pub carried: Option<String>,
    /// Which earlier form derived this name.
    pub form: SupersededForm,
}

/// Which earlier default a [`SupersededRecord`] was found at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SupersededForm {
    /// B7: `forwarding-<inode>.toml` / `source-validation-<inode>.toml`. Names the
    /// namespace inode and the boot inside the file, but not the incarnation, so two
    /// incarnations of one inode resolved to this one file.
    Inode,
    /// Pre-B7: `forwarding.toml` / `source-validation.toml` under
    /// [`RECORD_DIRECTORY`]. Every namespace on the host shared it.
    Shared,
}

impl SupersededForm {
    /// The word a refusal and a docs page use for this form.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Inode => "b7",
            Self::Shared => "pre_b7",
        }
    }
}

/// The record `record_path` **supersedes**, if an earlier build left one behind.
///
/// The gate is the derived name itself: `record_path` must be
/// `<prefix><inode>-<cookie>.toml` for **this** incarnation, i.e. a path this build
/// derived rather than one an operator configured. Only a derived path can say which
/// earlier names used to sit where it now sits — a configured
/// `lan.forwarding-state-path` has neighbours that are nobody's predecessors, and
/// guessing that `<dir>/forwarding.toml` is a pre-B7 file would refuse a start over
/// an unrelated file the operator named.
///
/// The B7 name is checked first because it is the more recent form, then the pre-B7
/// shared file. Existence is what decides; the file's *content* is read only for the
/// message (see [`SupersededRecord::carried`]) and never interpreted, adopted or
/// written.
pub fn superseded_record(
    record_path: &Path,
    prefix: &str,
    netns: &NetnsIdentity,
) -> Option<SupersededRecord> {
    let name = record_path.file_name()?.to_str()?;
    let directory = record_path.parent()?;
    if name != format!("{prefix}{}{RECORD_SUFFIX}", netns.record_stem()) {
        // Not a derived name for this incarnation: an operator named this path.
        return None;
    }
    // The shared form has no inode at all, and no dash either: `forwarding.toml`,
    // not `forwarding-.toml`. The prefix carries the separator for the keyed forms, so
    // the shared name is the prefix with its trailing `-` removed.
    let shared_stem = prefix.strip_suffix('-').unwrap_or(prefix);
    let candidates = [
        (
            SupersededForm::Inode,
            directory.join(format!("{prefix}{}{RECORD_SUFFIX}", netns.netns_id())),
        ),
        (
            SupersededForm::Shared,
            directory.join(format!("{shared_stem}{RECORD_SUFFIX}")),
        ),
    ];
    for (form, path) in candidates {
        if path.exists() {
            // Read for the refusal's message only: a value this build cannot place is
            // evidence, not a pre-state. A file that is not text is reported as such
            // rather than as absent.
            let carried = std::fs::read_to_string(&path)
                .ok()
                .map(|text| text.trim().to_owned())
                .filter(|text| !text.is_empty());
            return Some(SupersededRecord {
                path,
                carried,
                form,
            });
        }
    }
    None
}

/// One network namespace incarnation, for the life of one boot.
///
/// `netns_id` is the nsfs inode as decimal text, `boot_id` the kernel's per-boot
/// UUID, and `cookie` the `SO_NETNS_COOKIE` value as decimal text. All three are
/// `String` rather than numbers because they are read from `/proc` and from a socket
/// and written into a TOML record: a value this build cannot parse is evidence it
/// cannot interpret, and it is refused by name rather than coerced. A `u64` field
/// would silently accept a truncated read as a smaller inode.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NetnsIdentity {
    netns_id: String,
    boot_id: String,
    cookie: String,
}

impl NetnsIdentity {
    /// An identity from its three already-validated parts.
    ///
    /// Validated again here so a seam cannot construct an identity the record would
    /// then refuse: every part must be non-empty and free of whitespace, because the
    /// forwarding record is a TOML document and the values end up in a file name.
    pub fn new(
        netns_id: impl Into<String>,
        boot_id: impl Into<String>,
        cookie: impl Into<String>,
    ) -> Result<Self, Error> {
        let (netns_id, boot_id, cookie) = (netns_id.into(), boot_id.into(), cookie.into());
        for (label, value) in [
            ("netns_id", &netns_id),
            ("boot_id", &boot_id),
            ("netns_cookie", &cookie),
        ] {
            if value.is_empty() {
                return Err(identity_error(format!("{label} is empty")));
            }
            if value.chars().any(char::is_whitespace) {
                return Err(identity_error(format!(
                    "{label} {value:?} contains whitespace"
                )));
            }
        }
        // The inode and the cookie are decimal numbers in every kernel that reports
        // them; anything else is a line this build did not mean to read (a mount
        // namespace link, a truncated buffer, a mis-sized `getsockopt`). The boot id
        // is a UUID with hyphens, so it is checked for shape rather than parsed as a
        // number.
        for (label, value) in [("netns_id", &netns_id), ("netns_cookie", &cookie)] {
            if !value.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(identity_error(format!(
                    "{label} {value:?} is not a decimal number"
                )));
            }
        }
        if !boot_id
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
        {
            return Err(identity_error(format!("boot_id {boot_id:?} is not a UUID")));
        }
        Ok(Self {
            netns_id,
            boot_id,
            cookie,
        })
    }

    /// The namespace inode, as the kernel reported it.
    pub fn netns_id(&self) -> &str {
        &self.netns_id
    }

    /// The boot the namespace belongs to.
    pub fn boot_id(&self) -> &str {
        &self.boot_id
    }

    /// The namespace's incarnation cookie, as `SO_NETNS_COOKIE` reported it.
    pub fn cookie(&self) -> &str {
        &self.cookie
    }

    /// True when `other` is this namespace **incarnation** in this boot.
    ///
    /// All three parts are compared, in the order the refusals are worded: an inode
    /// alone is reused inside a boot (B8), and an inode plus boot is reused across
    /// boots (B7's own caveat).
    pub fn same(&self, other: &Self) -> bool {
        self.netns_id == other.netns_id
            && self.boot_id == other.boot_id
            && self.cookie == other.cookie
    }

    /// The forwarding record's default path for this namespace incarnation.
    pub fn forwarding_state_path(&self) -> PathBuf {
        self.record_path(FORWARDING_PREFIX)
    }

    /// The reverse-path record's default path for this namespace incarnation.
    pub fn source_validation_state_path(&self) -> PathBuf {
        self.record_path(SOURCE_VALIDATION_PREFIX)
    }

    /// The file name stem this identity owns: `<inode>-<cookie>`.
    ///
    /// Both numbers are in the *name* on purpose. The inode alone was B7's default
    /// and is reused inside a boot, so the second incarnation's default path was the
    /// dead one's — the measured B8 adoption. The cookie is what makes two
    /// incarnations of one inode two paths.
    pub fn record_stem(&self) -> String {
        format!("{}-{}", self.netns_id, self.cookie)
    }

    fn record_path(&self, prefix: &str) -> PathBuf {
        Path::new(RECORD_DIRECTORY).join(format!("{prefix}{}{RECORD_SUFFIX}", self.record_stem()))
    }
}

impl std::fmt::Display for NetnsIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "net:[{}] boot {} cookie {}",
            self.netns_id, self.boot_id, self.cookie
        )
    }
}

/// The socket seam for `SO_NETNS_COOKIE`, so a test can decide every failure.
///
/// Separate from [`NetnsProbe`] because it is a different *kind* of fact — a socket
/// option rather than a file under `/proc` — and because it is the seam a host
/// without the option exercises.
pub trait NetnsCookieReader: Send + Sync {
    /// The cookie of the network namespace this process is in, as decimal text.
    fn cookie(&self) -> Result<String, Error>;
}

/// `SO_NETNS_COOKIE` from a real socket in the calling process's namespace.
///
/// The socket is created and closed inside the call: the option reports the
/// namespace of the *socket*, so a long-lived socket would report the namespace of
/// whatever process created it, and a cached one would report a stale incarnation
/// after a `setns(2)`.
#[derive(Debug, Clone, Copy, Default)]
pub struct SocketNetnsCookie;

impl SocketNetnsCookie {
    pub fn new() -> Self {
        Self
    }
}

impl NetnsCookieReader for SocketNetnsCookie {
    fn cookie(&self) -> Result<String, Error> {
        // `SOCK_DGRAM` + `AF_UNIX` is enough: the option does not depend on the
        // protocol family, and a datagram socket needs no privileges.
        // SAFETY: both descriptors are owned by this call and closed on every path;
        // the `getsockopt` buffer is a live `u64` with its size passed beside it.
        let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_DGRAM, 0) };
        if fd < 0 {
            return Err(identity_error(format!(
                "a socket cannot be created to read SO_NETNS_COOKIE: {}; this gateway \
                 cannot name the namespace incarnation its records belong to, and an \
                 inode-and-boot identity is not unique for the life of a record \
                 (nsfs inode numbers are reused inside one boot), so there is no \
                 smaller identity to fall back to",
                std::io::Error::last_os_error()
            )));
        }
        let mut cookie: u64 = 0;
        let mut length = std::mem::size_of::<u64>() as libc::socklen_t;
        // SAFETY: `fd` is live, `cookie`/`length` are live locals of exactly the
        // sizes the option expects.
        let result = unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                NETNS_COOKIE_OPTION,
                &mut cookie as *mut u64 as *mut libc::c_void,
                &mut length,
            )
        };
        let error = std::io::Error::last_os_error();
        // SAFETY: `fd` was created above and is not used after this point.
        unsafe { libc::close(fd) };
        if result != 0 {
            let hint = if error.raw_os_error() == Some(libc::ENOPROTOOPT) {
                " this kernel does not implement the option (Linux 5.14 added it); a build \
                 of this gateway for that host must provide the cookie some other way, and \
                 this one refuses rather than fall back to the two-dimension identity B8 \
                 rejected"
            } else {
                ""
            };
            return Err(identity_error(format!(
                "SO_NETNS_COOKIE cannot be read: {error}; a gateway that cannot name the \
                 namespace incarnation its records belong to cannot name its forwarding \
                 record either.{hint}"
            )));
        }
        if length as usize != std::mem::size_of::<u64>() {
            return Err(identity_error(format!(
                "SO_NETNS_COOKIE returned {length} bytes, not the 8 this build reads; a \
                 truncated (or widened) answer is not an identity this build can store"
            )));
        }
        Ok(cookie.to_string())
    }
}

/// The filesystem seam for the namespace identity, so a test can decide every
/// failure this module and its callers can meet.
pub trait NetnsProbe: Send + Sync {
    fn identity(&self) -> Result<NetnsIdentity, Error>;
}

/// The real `/proc`, with both files under one configurable root, plus the cookie.
///
/// `root` is a `/proc` mount point, not a directory of the records: the two files
/// keep their kernel-relative paths under it, so a fixture can be a temporary
/// directory and no assertion reaches the host's own namespace. The cookie is not a
/// file, so it is a second seam: a fixture supplies one, production reads the
/// socket.
#[derive(Clone)]
pub struct ProcNetns {
    root: PathBuf,
    cookie: Arc<dyn NetnsCookieReader>,
}

impl std::fmt::Debug for ProcNetns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProcNetns")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

impl ProcNetns {
    /// A probe whose cookie comes from a real socket.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self::with_cookie(root, Arc::new(SocketNetnsCookie))
    }

    /// A probe with the cookie seam replaced (a fixture, or a host without the
    /// option).
    pub fn with_cookie(root: impl Into<PathBuf>, cookie: Arc<dyn NetnsCookieReader>) -> Self {
        Self {
            root: root.into(),
            cookie,
        }
    }

    pub fn system() -> Self {
        Self::new("/proc")
    }

    /// `/proc/self/ns/net` under this root.
    pub fn netns_path(&self) -> PathBuf {
        self.root.join("self").join("ns").join("net")
    }

    /// `/proc/sys/kernel/random/boot_id` under this root.
    pub fn boot_id_path(&self) -> PathBuf {
        self.root
            .join("sys")
            .join("kernel")
            .join("random")
            .join("boot_id")
    }
}

impl Default for ProcNetns {
    fn default() -> Self {
        Self::system()
    }
}

/// Parses a `readlink(2)` answer such as `net:[4026531833]` into the inode text.
///
/// Refuses every other shape by name. A `net:[...]` link is the kernel's own
/// spelling for the network namespace; `mnt:`, `pid:` and a bare path are other
/// namespaces and must not be silently accepted as "a number was found".
pub fn parse_netns_link(link: &Path, value: &str) -> Result<String, Error> {
    let value = value.trim();
    let Some(inner) = value
        .strip_prefix("net:[")
        .and_then(|rest| rest.strip_suffix(']'))
    else {
        return Err(identity_error(format!(
            "{} read {value:?}, which is not a network-namespace link (net:[<inode>])",
            link.display()
        )));
    };
    if inner.is_empty() {
        return Err(identity_error(format!(
            "{} read {value:?}, which names no inode",
            link.display()
        )));
    }
    Ok(inner.to_owned())
}

/// Parses a boot id, refusing an empty file and any non-UUID shape.
pub fn parse_boot_id(path: &Path, value: &str) -> Result<String, Error> {
    let value = value.trim();
    if value.is_empty() {
        return Err(identity_error(format!(
            "{} is empty; this host cannot name the boot its records belong to",
            path.display()
        )));
    }
    if !value
        .bytes()
        .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
    {
        return Err(identity_error(format!(
            "{} read {value:?}, which is not a boot id",
            path.display()
        )));
    }
    Ok(value.to_owned())
}

/// Parses a namespace cookie, refusing an empty answer and any non-decimal shape.
pub fn parse_netns_cookie(value: &str) -> Result<String, Error> {
    let value = value.trim();
    if value.is_empty() {
        return Err(identity_error(String::from(
            "SO_NETNS_COOKIE is empty; this host cannot name the namespace incarnation its \
             records belong to",
        )));
    }
    if !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(identity_error(format!(
            "SO_NETNS_COOKIE read {value:?}, which is not a decimal cookie"
        )));
    }
    Ok(value.to_owned())
}

impl NetnsProbe for ProcNetns {
    fn identity(&self) -> Result<NetnsIdentity, Error> {
        let link = self.netns_path();
        let target = std::fs::read_link(&link).map_err(|error| {
            identity_error(format!(
                "{} cannot be read: {error}; a gateway that cannot name its network \
                 namespace cannot name its forwarding record either, and guessing a \
                 path would let two namespaces share one pre-state",
                link.display()
            ))
        })?;
        let netns_id = parse_netns_link(&link, &target.to_string_lossy())?;
        let boot_path = self.boot_id_path();
        let raw = std::fs::read_to_string(&boot_path).map_err(|error| {
            identity_error(format!(
                "{} cannot be read: {error}; namespace inode numbers recur across \
                 boots, so an identity without the boot is not unique for the life of \
                 a record on a durable filesystem",
                boot_path.display()
            ))
        })?;
        let boot_id = parse_boot_id(&boot_path, &raw)?;
        let cookie = self.cookie.cookie()?;
        let cookie = parse_netns_cookie(&cookie)?;
        NetnsIdentity::new(netns_id, boot_id, cookie)
    }
}

fn identity_error(detail: String) -> Error {
    Error::new("lan_netns", detail).with_kind(UNREADABLE)
}

/// True when `value` is a shape this build writes as a `netns_id`.
///
/// The record's field is read back as data, so a truncated or padded value is a
/// record this build did not write, not an identity to compare against.
pub fn is_netns_id(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit())
}

/// True when `value` is a shape this build writes as a `boot_id`.
pub fn is_boot_id(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
}

/// True when `value` is a shape this build writes as a `netns_cookie`.
pub fn is_netns_cookie(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `NetnsCookieReader` a test decides.
    struct Fixed(&'static str);

    impl NetnsCookieReader for Fixed {
        fn cookie(&self) -> Result<String, Error> {
            Ok(self.0.to_owned())
        }
    }

    fn probe(root: &Path, netns: &str, boot: &str, cookie: &'static str) -> ProcNetns {
        let netns_link = root.join("self/ns/net");
        std::fs::create_dir_all(netns_link.parent().unwrap()).unwrap();
        // A symlink is what `/proc/self/ns/net` is; `read_link` must be what reads it.
        let _ = std::fs::remove_file(&netns_link);
        std::os::unix::fs::symlink(netns, &netns_link).unwrap();
        let boot_path = root.join("sys/kernel/random/boot_id");
        std::fs::create_dir_all(boot_path.parent().unwrap()).unwrap();
        std::fs::write(&boot_path, format!("{boot}\n")).unwrap();
        ProcNetns::with_cookie(root, Arc::new(Fixed(cookie)))
    }

    #[test]
    fn the_identity_is_the_link_the_boot_and_the_cookie() {
        let dir = tempfile::tempdir().unwrap();
        let netns = probe(
            dir.path(),
            "net:[4026533011]",
            "0123abcd-4567-89ef-0123-456789abcdef",
            "14330",
        );
        let identity = netns.identity().unwrap();
        assert_eq!(identity.netns_id(), "4026533011");
        assert_eq!(identity.boot_id(), "0123abcd-4567-89ef-0123-456789abcdef");
        assert_eq!(identity.cookie(), "14330");
        assert_eq!(identity.record_stem(), "4026533011-14330");
        // Both numbers are in the default name: the inode alone is B7's default and
        // is reused inside a boot (B8).
        assert_eq!(
            identity.forwarding_state_path(),
            PathBuf::from("/run/loimi/forwarding-4026533011-14330.toml")
        );
        assert_eq!(
            identity.source_validation_state_path(),
            PathBuf::from("/run/loimi/source-validation-4026533011-14330.toml")
        );
    }

    #[test]
    fn a_superseded_record_is_found_only_beside_a_derived_name() {
        // The gate the M-b fix rests on, stated on the helper rather than through a
        // plan: only a name *this build derived* can say which earlier names used to
        // sit where it now sits. An operator's configured path has neighbours that are
        // nobody's predecessors, and refusing a start over one of them would be a new
        // bug in place of the old one.
        let dir = tempfile::tempdir().unwrap();
        let netns = NetnsIdentity::new(
            "4026533011",
            "0123abcd-4567-89ef-0123-456789abcdef",
            "14330",
        )
        .unwrap();
        for (prefix, shared_stem) in [
            (FORWARDING_PREFIX, "forwarding"),
            (SOURCE_VALIDATION_PREFIX, "source-validation"),
        ] {
            let derived = dir
                .path()
                .join(format!("{prefix}{}.toml", netns.record_stem()));
            // Nothing beside it: no earlier record.
            assert_eq!(
                superseded_record(&derived, prefix, &netns),
                None,
                "{prefix}"
            );

            // A configured path is not a derived name: its neighbours are the
            // operator's own files, so nothing is looked for beside it.
            let configured = dir.path().join("my-record.toml");
            std::fs::write(dir.path().join(format!("{shared_stem}.toml")), "0\n").unwrap();
            assert_eq!(
                superseded_record(&configured, prefix, &netns),
                None,
                "{prefix}: an operator's path has no predecessor"
            );

            // The pre-B7 shared file: no inode, and no stray dash in the name either.
            let shared = superseded_record(&derived, prefix, &netns)
                .expect("the shared record is an earlier build's default");
            assert_eq!(shared.form, SupersededForm::Shared);
            assert_eq!(shared.path, dir.path().join(format!("{shared_stem}.toml")));
            assert_eq!(shared.carried.as_deref(), Some("0"));

            // The B7 inode-only name outranks it, because it is the more recent form.
            let b7 = dir
                .path()
                .join(format!("{prefix}{}.toml", netns.netns_id()));
            std::fs::write(&b7, "baseline = \"1\"\n").unwrap();
            let found = superseded_record(&derived, prefix, &netns)
                .expect("the B7 default is an earlier build's default");
            assert_eq!(found.form, SupersededForm::Inode);
            assert_eq!(found.path, b7);

            // ... and this build's own record is not a predecessor of itself.
            std::fs::write(&derived, "schema_version = 3\n").unwrap();
            assert_eq!(
                superseded_record(&derived, prefix, &netns).map(|item| item.form),
                Some(SupersededForm::Inode),
                "{prefix}: the B7 file is still the one named, not this build's own"
            );
            std::fs::remove_file(&b7).unwrap();
            std::fs::remove_file(dir.path().join(format!("{shared_stem}.toml"))).unwrap();
            assert_eq!(
                superseded_record(&derived, prefix, &netns),
                None,
                "{prefix}: this build's own record is not a superseded one"
            );
            std::fs::remove_file(&derived).unwrap();
        }
    }

    #[test]
    fn two_namespaces_are_two_identities_and_one_namespace_is_one() {
        let boot = "0123abcd-4567-89ef-0123-456789abcdef";
        let one = NetnsIdentity::new("4026533011", boot, "14330").unwrap();
        let same = one.clone();
        let other_ns = NetnsIdentity::new("4026533012", boot, "14331").unwrap();
        // The same inode number in another boot is another namespace: nsfs inode
        // numbers are per-boot counters, so this pair is what keeps a record unique
        // when it lives on a durable filesystem.
        let other_boot = NetnsIdentity::new(
            "4026533011",
            "ffffffff-0000-1111-2222-333344445555",
            "14330",
        )
        .unwrap();
        // B8: the same inode in the *same* boot with another cookie is another
        // namespace incarnation. That is the case B7 could not see, and the one the
        // measured reuse produces (`4026532838` twice in one boot, cookies
        // `14330`/`14336`).
        let other_incarnation = NetnsIdentity::new("4026533011", boot, "14336").unwrap();
        assert!(one.same(&same));
        assert!(!one.same(&other_ns));
        assert!(
            !one.same(&other_boot),
            "an inode number recurs across boots"
        );
        assert!(
            !one.same(&other_incarnation),
            "an inode number is reused inside one boot: the cookie is the dimension \
             that separates two incarnations"
        );
        assert_ne!(
            one.forwarding_state_path(),
            other_ns.forwarding_state_path(),
            "two namespaces never share a default record"
        );
        assert_ne!(
            one.forwarding_state_path(),
            other_incarnation.forwarding_state_path(),
            "two incarnations of one inode never share a default record"
        );
        assert_ne!(
            one.source_validation_state_path(),
            other_incarnation.source_validation_state_path(),
            "the reverse-path record moves with the forwarding one"
        );
    }

    #[test]
    fn a_netns_link_that_is_not_a_network_namespace_is_refused_by_name() {
        let link = Path::new("/proc/self/ns/net");
        for value in ["mnt:[4026531841]", "net:", "net:[]", "4026531833", ""] {
            let error = parse_netns_link(link, value).unwrap_err();
            assert_eq!(error.kind(), Some(UNREADABLE), "{value:?}: {error}");
        }
        assert_eq!(
            parse_netns_link(link, "net:[4026531833]").unwrap(),
            "4026531833"
        );
        // The trailing newline a `readlink -f` pipeline adds is trimmed, not refused.
        assert_eq!(parse_netns_link(link, "net:[7]\n").unwrap(), "7");
    }

    #[test]
    fn an_unreadable_proc_fails_closed_and_never_falls_back_to_a_path() {
        // The whole point: no identity means no claim. A probe whose `/proc` has
        // neither file refuses, and the message says why guessing is not an option.
        let dir = tempfile::tempdir().unwrap();
        let netns = ProcNetns::new(dir.path());
        let error = netns.identity().unwrap_err();
        assert_eq!(error.kind(), Some(UNREADABLE), "{error}");
        assert!(
            error
                .message()
                .contains("cannot name its network namespace")
        );
        // A namespace link with no boot id refuses too: the inode alone recurs.
        let dir = tempfile::tempdir().unwrap();
        let partial = probe(dir.path(), "net:[1]", "0123abcd", "1");
        std::fs::remove_file(partial.boot_id_path()).unwrap();
        let error = partial.identity().unwrap_err();
        assert_eq!(error.kind(), Some(UNREADABLE), "{error}");
        assert!(error.message().contains("recur across"));
    }

    #[test]
    fn a_host_without_the_cookie_option_fails_closed() {
        // B8's fail-closed half. The option is the only per-incarnation fact this
        // build can read, so a host that cannot answer it must not be served the
        // two-dimension identity: that identity is exactly the one that adopted a
        // dead incarnation's pre-state.
        struct Unavailable;

        impl NetnsCookieReader for Unavailable {
            fn cookie(&self) -> Result<String, Error> {
                Err(identity_error(String::from(
                    "SO_NETNS_COOKIE cannot be read: Operation not supported (os error 95)",
                )))
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let readable = probe(
            dir.path(),
            "net:[4026533011]",
            "0123abcd-4567-89ef-0123-456789abcdef",
            "1",
        );
        let unavailable = ProcNetns::with_cookie(readable.root.clone(), Arc::new(Unavailable));
        let error = unavailable.identity().unwrap_err();
        assert_eq!(error.kind(), Some(UNREADABLE), "{error}");
        assert!(error.message().contains("SO_NETNS_COOKIE"), "{error}");
        // And a malformed answer is refused by name rather than stored.
        for value in ["", " ", "abc", "-1", "1 2"] {
            let error = parse_netns_cookie(value).unwrap_err();
            assert_eq!(error.kind(), Some(UNREADABLE), "{value:?}: {error}");
        }
        assert_eq!(parse_netns_cookie("14330\n").unwrap(), "14330");
    }

    #[test]
    fn an_identity_with_a_malformed_part_is_refused_rather_than_stored() {
        for (netns, boot, cookie) in [
            ("", "0123abcd", "1"),
            ("40 26", "0123abcd", "1"),
            ("notanumber", "0123abcd", "1"),
            ("4026533011", "", "1"),
            ("4026533011", "not a boot", "1"),
            ("4026533011", "0123abcd", ""),
            ("4026533011", "0123abcd", "14 330"),
            ("4026533011", "0123abcd", "notanumber"),
        ] {
            let error = NetnsIdentity::new(netns, boot, cookie).unwrap_err();
            assert_eq!(
                error.kind(),
                Some(UNREADABLE),
                "{netns:?}/{boot:?}/{cookie:?}: {error}"
            );
        }
    }
}
