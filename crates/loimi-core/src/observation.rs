use time::{OffsetDateTime, format_description::well_known::Rfc3339};

/// Stable source identity for observations produced by this build.
pub const SOURCE_REVISION: &str = concat!("loimi-", env!("CARGO_PKG_VERSION"));

/// RFC 3339 UTC timestamp from the gateway clock.
pub fn captured_at() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .expect("RFC3339 formatting is infallible for a UTC timestamp")
}
