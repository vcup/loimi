//! The stable identity of one LAN slice, and why it is a digest of a spelling.
//!
//! A slice is its **lease file**: the cross-process lock is `<lease_path>.lock`,
//! the durable forwarding baseline is `<lease_path>.forwarding`, and the nftables
//! escape hatch stamps `loimi-lan:<lan_cidr>:<digest>` on the one machine-global
//! table name. Two of those three resources are shared with slices the lock cannot
//! order — `ip loimi` is one name for the whole host, and a baseline file can be
//! reached through two spellings of one inode — so both carry this identity and
//! both must be able to answer "did *this* slice write you?".
//!
//! The digest is deliberately **not** in [`crate::lan::nat`]: the nftables escape
//! hatch is a `--features nat-netfilter` build, while `net.ipv4.ip_forward` and its
//! record belong to *every* backend, including the default `nat-none` build. A
//! record whose owner cannot be stamped in the default build would be a second
//! weaker identity, which is exactly the duplication this module exists to prevent.
//!
//! # Why FNV-1a, written out
//!
//! [`std::hash`]'s `DefaultHasher` is **unspecified and may change between
//! releases**. An identity that re-keys itself on an upgrade turns every running
//! gateway's own table into a stranger's and every recorded baseline into evidence
//! no one can claim: the operator meets a `nat_foreign_table` refusal and a
//! `forwarding_foreign` refusal on resources Loimi itself wrote. A published, fixed
//! construction is stable across processes, builds, machines and Rust versions,
//! which is the whole requirement here.
//!
//! # Why the configured spelling, and not a canonicalised path
//!
//! [`crate::lan::LanPlan`] is a pure configuration contract that performs no
//! filesystem work, so identity may not depend on resolving `..`, following
//! symlinks or the current directory. Two configs that spell one file two ways are
//! therefore two slices, and they refuse each other with zero mutation rather than
//! guessing they are one gateway. That is the fail-closed direction: the cost is
//! one operator `nft delete table ip loimi` (or one deleted baseline record), not a
//! silently deleted live table or a sysctl restored from somebody else's record.
//!
//! The digest is over the path's bytes ([`OsStr::as_encoded_bytes`]), so a non-UTF-8
//! path still has an identity instead of being rejected or lossily converted. 64
//! bits is not a cryptographic digest: it separates collaborators, not attackers,
//! and the resources it names are already an unprivileged operator's to delete.

use std::path::Path;

/// FNV-1a (64-bit) parameters: the published offset basis and prime.
const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// Hex digits of [`lease_digest`] in every identity string (64-bit, zero-padded).
pub const LEASE_DIGEST_DIGITS: usize = 16;

/// A stable digest of the configured lease-path spelling.
///
/// The input is the path **as configured**, not a canonicalised one: see the module
/// docs for why, and for the cost of the choice.
pub fn lease_digest(lease_path: &Path) -> String {
    let mut hash = FNV_OFFSET_BASIS;
    for byte in lease_path.as_os_str().as_encoded_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    format!("{hash:0width$x}", width = LEASE_DIGEST_DIGITS)
}

/// True when `value` is a well-formed [`lease_digest`]: exactly
/// [`LEASE_DIGEST_DIGITS`] lowercase hex digits.
///
/// Checked rather than assumed: an identity field read back from a file is data,
/// and a truncated or uppercase digest is a record this build did not write.
pub fn is_lease_digest(value: &str) -> bool {
    value.len() == LEASE_DIGEST_DIGITS
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}
