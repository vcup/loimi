//! Stable slice identity for the durable forwarding record.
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
