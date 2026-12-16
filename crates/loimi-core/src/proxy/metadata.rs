//! Advisory account information only. Never retain free-form remote text,
//! links, filenames or raw headers in the public snapshot or Debug output.
use base64::{Engine, engine::general_purpose::*};
use reqwest::header::HeaderMap;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Default, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Metadata {
    upload_bytes: Option<u64>,
    download_bytes: Option<u64>,
    used_bytes: Option<u64>,
    total_bytes: Option<u64>,
    remaining_bytes: Option<u64>,
    expires_at: Option<u64>,
    update_interval_secs: Option<u64>,
    has_title: bool,
    has_status: bool,
    has_filename: bool,
    expires_date: Option<time::Date>,
    has_web_page: bool,
    has_support_url: bool,
}

fn decode(s: &str) -> Option<String> {
    [STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD]
        .iter()
        .find_map(|engine| engine.decode(s).ok())
        .and_then(|v| String::from_utf8(v).ok())
}

// Only report presence. Never decode or persist a remote filename.
fn has_filename(disposition: &str) -> bool {
    let mut quoted = false;
    let mut escaped = false;
    let parameters = disposition.split(|c| {
        if escaped {
            escaped = false;
        } else if quoted && c == '\\' {
            escaped = true;
        } else if c == '"' {
            quoted = !quoted;
        } else if !quoted && c == ';' {
            return true;
        }
        false
    });
    parameters.skip(1).any(|parameter| {
        let Some((key, value)) = parameter.split_once('=') else {
            return false;
        };
        let value = value.trim();
        if key.trim().eq_ignore_ascii_case("filename*") {
            let mut parts = value.splitn(3, '\'');
            return parts.next().is_some_and(|charset| !charset.is_empty())
                && parts.next().is_some()
                && parts.next().is_some_and(|name| !name.is_empty());
        }
        if !key.trim().eq_ignore_ascii_case("filename") {
            return false;
        }
        if let Some(inner) = value.strip_prefix('"') {
            return inner
                .strip_suffix('"')
                .is_some_and(|name| !name.trim().is_empty());
        }
        !value.is_empty() && !value.contains('"')
    })
}

impl Metadata {
    /// Input has already passed the subscription download size limit.
    pub fn parse(headers: &HeaderMap, body: &[u8]) -> Self {
        let header = |key: &str| {
            headers
                .get(key)
                .and_then(|h| std::str::from_utf8(h.as_bytes()).ok())
                .map(str::trim)
                .filter(|s| !s.is_empty())
        };
        let mut meta = Self {
            has_title: header("profile-title").is_some_and(|s| match s.strip_prefix("base64:") {
                Some(encoded) => decode(encoded).is_some_and(|text| !text.trim().is_empty()),
                None => true,
            }),
            has_filename: header("content-disposition").is_some_and(has_filename),
            has_web_page: header("profile-web-page-url").is_some(),
            has_support_url: header("support-url").is_some(),
            update_interval_secs: header("profile-update-interval")
                .and_then(|s| s.parse::<u64>().ok())
                .filter(|h| *h > 0)
                .and_then(|hours| hours.checked_mul(3600)),
            ..Self::default()
        };
        if let Some(text) = header("subscription-userinfo") {
            meta.user_info(text);
        }
        if let Ok(raw) = super::feeds::text(body) {
            let text = super::feeds::content(&raw);
            if let Some(status) = text.lines().next().and_then(|s| s.strip_prefix("STATUS=")) {
                meta.has_status = !status.trim().is_empty();
                meta.user_info(status);
                meta.shadowrocket(status);
            } else if text.starts_with('{') {
                meta.sip008(text);
            }
        }
        meta
    }

    fn user_info(&mut self, text: &str) {
        for field in text.split([';', ',']) {
            let Some((key, value)) = field.split_once('=') else {
                continue;
            };
            let Ok(n) = value.trim().parse::<u64>() else {
                continue;
            };
            let dest = match key.trim().to_ascii_lowercase().as_str() {
                "upload" => &mut self.upload_bytes,
                "download" => &mut self.download_bytes,
                "total" if n > 0 => &mut self.total_bytes,
                "expire" if n > 0 => &mut self.expires_at,
                _ => continue,
            };
            dest.get_or_insert(n);
        }
        self.used_bytes = self
            .upload_bytes
            .zip(self.download_bytes)
            .and_then(|(a, b)| a.checked_add(b));
    }

    fn shadowrocket(&mut self, status: &str) {
        let (traffic, date) = status.split_once("Expires:").unwrap_or((status, ""));
        if self.expires_at.is_none() {
            self.expires_date = parse_date(date.trim());
        }
        for field in traffic.trim_matches(['🚀', '💡']).split(',') {
            let Some((key, value)) = field.trim().split_once(':') else {
                continue;
            };
            let Some(n) = quantity(value.trim()) else {
                continue;
            };
            match key.trim() {
                "↑" => self.upload_bytes.get_or_insert(n),
                "↓" => self.download_bytes.get_or_insert(n),
                "TOT" if n > 0 => self.total_bytes.get_or_insert(n),
                _ => continue,
            };
        }
        self.used_bytes = self
            .upload_bytes
            .zip(self.download_bytes)
            .and_then(|(a, b)| a.checked_add(b));
    }
    fn sip008(&mut self, text: &str) {
        #[derive(Deserialize)]
        struct Account {
            version: u32,
            bytes_used: Option<u64>,
            bytes_remaining: Option<u64>,
        }
        let Ok(Account {
            version: 1,
            bytes_used,
            bytes_remaining,
        }) = serde_json::from_str(text)
        else {
            return;
        };
        // An aggregate below either known direction cannot fill a missing total.
        let minimum = self.minimum_usage();
        if bytes_used.is_some_and(|used| u128::from(used) < minimum) && self.used_bytes.is_none() {
            return;
        }
        self.used_bytes = self.used_bytes.or(bytes_used);
        if let Some(total) = self.total_bytes {
            // A complete header wins. Only fill a missing, plausible remainder.
            if self.used_bytes.is_none() {
                self.remaining_bytes =
                    bytes_remaining.filter(|&n| minimum + u128::from(n) <= u128::from(total));
            }
        } else if bytes_used.is_none() || bytes_used == self.used_bytes {
            self.remaining_bytes = bytes_remaining;
            self.total_bytes = self
                .used_bytes
                .zip(bytes_remaining)
                .and_then(|(a, b)| a.checked_add(b));
        }
    }

    pub(super) fn suggested_interval(&self, local: u64) -> u64 {
        self.update_interval_secs
            .map_or(local, |v| v.max(60).min(local))
    }
    fn minimum_usage(&self) -> u128 {
        u128::from(self.upload_bytes.unwrap_or_default())
            + u128::from(self.download_bytes.unwrap_or_default())
    }
    fn remaining(&self) -> Option<u64> {
        // A missing direction or u64 overflow leaves the exact usage unknown.
        if self
            .total_bytes
            .is_some_and(|total| self.minimum_usage() >= u128::from(total))
        {
            return Some(0);
        }
        self.total_bytes
            .zip(self.used_bytes)
            .map(|(t, u)| t.saturating_sub(u))
            .or(self.remaining_bytes)
    }
    fn deadline(&self) -> Option<u64> {
        self.expires_at.or_else(|| {
            // Date-only subscriptions remain valid through the UTC calendar day.
            let start = self.expires_date?.midnight().assume_utc().unix_timestamp();
            Some((start + 86_400).try_into().unwrap_or(0))
        })
    }
    fn expired(&self, now: u64) -> Option<bool> {
        self.deadline().map(|end| end <= now)
    }

    pub(super) async fn while_valid<T>(&self, work: impl Future<Output = T>) -> Option<T> {
        self.run_until_expiry(work, || {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
        })
        .await
    }

    async fn run_until_expiry<T>(
        &self,
        work: impl Future<Output = T>,
        clock: impl Fn() -> std::time::Duration,
    ) -> Option<T> {
        use std::time::Duration;
        if self.remaining() == Some(0) {
            return None;
        }
        let Some(deadline) = self.deadline().map(Duration::from_secs) else {
            return Some(work.await);
        };
        tokio::pin!(work);
        loop {
            let now = clock();
            if now >= deadline {
                return None;
            }
            // Bound waits even for extreme timestamps and recheck wall-clock adjustments.
            let wait = (deadline - now).min(Duration::from_secs(1));
            tokio::select! {
                biased;
                _ = tokio::time::sleep(wait) => continue,
                value = &mut work => return (clock()<deadline).then_some(value),
            }
        }
    }
    pub(super) fn blocked(&self, now: u64) -> bool {
        self.expired(now) == Some(true) || self.remaining() == Some(0)
    }
    pub fn status(&self, now_unix: u64) -> Value {
        let mut status = json!(self);
        status["remaining_bytes"] = json!(self.remaining());
        status["expires_date"] = json!(self.expires_date.map(|d| d.to_string()));
        let expired = self.expired(now_unix);
        status["expired"] = json!(expired);
        status
    }
}

fn parse_date(text: &str) -> Option<time::Date> {
    let mut parts = text.split('-');
    let year = parts.next()?.parse().ok()?;
    let month = time::Month::try_from(parts.next()?.parse::<u8>().ok()?).ok()?;
    let day = parts.next()?.parse().ok()?;
    if parts.next().is_some() || year < 1970 {
        return None;
    }
    time::Date::from_calendar_date(year, month, day).ok()
}

// SI and IEC units are distinct. Truncate fractions of a byte.
fn quantity(text: &str) -> Option<u64> {
    let idx = text
        .find(|c: char| c.is_ascii_alphabetic())
        .unwrap_or(text.len());
    let (value, unit) = text.split_at(idx);
    let factor: u128 = match unit {
        "B" | "" => 1,
        "KB" => 1000,
        "MB" => 1_000_000,
        "GB" => 1_000_000_000,
        "TB" => 1_000_000_000_000,
        "KiB" => 1 << 10,
        "MiB" => 1 << 20,
        "GiB" => 1 << 30,
        "TiB" => 1 << 40,
        _ => return None,
    };
    let value = value.trim();
    let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
    if !whole
        .bytes()
        .chain(fraction.bytes())
        .all(|b| b.is_ascii_digit())
        || fraction.len() > 18
    {
        return None;
    }
    let scale = 10_u128.pow(fraction.len() as u32);
    let whole = u128::from(whole.parse::<u64>().ok()?);
    let part = if fraction.is_empty() {
        0
    } else {
        fraction.parse::<u128>().ok()?
    };
    (whole * factor + part * factor / scale).try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_account_admission() {
        let mut m = Metadata::default();
        assert!(!m.blocked(100));
        m.expires_at = Some(101);
        assert!(!m.blocked(100));
        assert!(m.blocked(101));
        m.expires_at = None;
        m.remaining_bytes = Some(0);
        assert!(m.blocked(102));
        m.remaining_bytes = Some(10);
        assert!(!m.blocked(102));
        m.update_interval_secs = Some(2);
        assert_eq!(m.suggested_interval(3600), 60);
        assert_eq!(m.suggested_interval(30), 30);
    }
    #[test]
    fn filename_requires_a_nonempty_parameter() {
        for (value, expected) in [
            ("attachment; filename_hint=private", false),
            ("attachment; filename", false),
            ("attachment; filename=", false),
            (r#"attachment; filename="""#, false),
            (r#"attachment; note="x;filename=private""#, false),
            (r#"attachment; note="x\";filename=private""#, false),
            (r#"attachment; FileName = "private;name""#, true),
            ("attachment; filename*=UTF-8''private%20name", true),
            ("attachment; filename*=UTF-8''", false),
            ("attachment; filename*=private", false),
        ] {
            let mut headers = HeaderMap::new();
            headers.insert("content-disposition", value.parse().unwrap());
            let info = Metadata::parse(&headers, b"");
            assert_eq!(info.has_filename, expected, "{value}");
            assert!(!info.status(0).to_string().contains("private"));
        }
    }
    #[test]
    fn precedence_and_redaction() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "subscription-userinfo",
            " upload = 15; Download=11; total=20; expire=100; secret=test-private"
                .parse()
                .unwrap(),
        );
        headers.insert("profile-title", "base64:dGVzdC1wcml2YXRl".parse().unwrap());
        headers.insert(
            "profile-web-page-url",
            "https://test-private.invalid/".parse().unwrap(),
        );
        headers.insert(
            "content-disposition",
            "attachment; filename=test-private".parse().unwrap(),
        );
        headers.insert("profile-update-interval", "6".parse().unwrap());
        let info = Metadata::parse(
            &headers,
            b"STATUS=upload=2;download=1;expire=7;test-private",
        );
        let snapshot = info.status(100);
        assert_eq!(snapshot["expired"], true);
        assert_eq!(info.status(99)["expired"], false);
        assert_eq!(snapshot["remaining_bytes"], 0);
        assert_eq!(snapshot["used_bytes"], 26);
        assert_eq!(snapshot["update_interval_secs"], 21600);
        assert!(info.has_title && info.has_filename && info.has_web_page && info.has_status);
        let encoded = serde_json::to_string(&info).unwrap();
        assert_eq!(serde_json::from_str::<Metadata>(&encoded).unwrap(), info);
        for text in [encoded, format!("{info:?}"), snapshot.to_string()] {
            assert!(!text.contains("test-private") && !text.contains("dGVzdC1wcml2YXRl"));
        }
    }
    #[test]
    fn status_date_and_units() {
        let line = "STATUS=🚀↑:1.25GB,↓:2.50GB,TOT:5GB💡Expires:1970-1-1\nss://test";
        for body in [line.to_owned(), STANDARD.encode(line)] {
            let m = Metadata::parse(&HeaderMap::new(), body.as_bytes());
            assert_eq!(m.status(86399)["remaining_bytes"], 1_250_000_000);
            assert_eq!(m.status(86399)["expired"], false);
            assert_eq!(m.status(86400)["expired"], true);
            assert_eq!(m.status(86400)["expires_date"], "1970-01-01");
        }
        assert_eq!(quantity("1.5 GiB"), Some(1_610_612_736));
        assert_eq!(quantity("1.5.1GB"), None);
        assert!(parse_date("2025-02-29").is_none());
    }
    #[tokio::test(start_paused = true)]
    async fn cancels_at_timestamp_and_next_utc_midnight() {
        use std::time::Duration;
        for m in [
            Metadata {
                expires_at: Some(86400),
                ..Default::default()
            },
            Metadata {
                expires_date: parse_date("1970-01-01"),
                ..Default::default()
            },
        ] {
            let start = tokio::time::Instant::now();
            let now = || Duration::from_millis(86_399_750) + start.elapsed();
            let (tx, mut rx) = tokio::sync::oneshot::channel::<()>();
            let work = async move {
                let _guard = tx;
                std::future::pending::<()>().await
            };
            assert_eq!(m.run_until_expiry(work, now).await, None);
            assert_eq!(start.elapsed(), Duration::from_millis(250));
            assert!(matches!(
                rx.try_recv(),
                Err(tokio::sync::oneshot::error::TryRecvError::Closed)
            ));
            assert!(m.blocked(86400));
            assert!(!m.blocked(86399));
        }
    }
    #[tokio::test]
    async fn rejects_before_poll_and_rechecks_completion() {
        let m = Metadata {
            expires_at: Some(1),
            ..Default::default()
        };
        assert_eq!(
            m.while_valid(async { panic!("expired work was polled") })
                .await,
            None::<()>
        );
        let now = std::cell::Cell::new(std::time::Duration::ZERO);
        assert_eq!(
            m.run_until_expiry(
                async {
                    now.set(std::time::Duration::from_secs(1));
                    42
                },
                || now.get()
            )
            .await,
            None
        );
        assert_eq!(
            Metadata::default().while_valid(async { 42 }).await,
            Some(42)
        );
        let empty = Metadata {
            remaining_bytes: Some(0),
            ..Default::default()
        };
        assert_eq!(empty.while_valid(async { 42 }).await, None);
    }
    #[test]
    fn sip008() {
        let h = HeaderMap::new();
        let m = Metadata::parse(
            &h,
            br#"{"version":1,"bytes_used":9,"bytes_remaining":3,"servers":[]}"#,
        );
        assert_eq!(m.total_bytes, Some(12));
        assert_eq!(m.status(10)["remaining_bytes"], 3);
        assert_eq!(
            Metadata::parse(&h, br#"{"version":2,"bytes_used":9}"#),
            Metadata::default()
        );
    }
    #[test]
    fn sip008_remaining_complements_partial_headers() {
        let mut h = HeaderMap::new();
        let body = br#"{"version":1,"bytes_remaining":0,"servers":[]}"#;
        h.insert("subscription-userinfo", "total=100".parse().unwrap());
        let m = Metadata::parse(&h, body);
        assert_eq!(m.remaining(), Some(0));
        assert!(m.blocked(0));
        assert_eq!(m.used_bytes, None);
        h.insert(
            "subscription-userinfo",
            "upload=2;download=3;total=100".parse().unwrap(),
        );
        let m = Metadata::parse(&h, body);
        assert_eq!(m.remaining(), Some(95));
        assert!(!m.blocked(0));
        h.insert("subscription-userinfo", "total=100".parse().unwrap());
        let inconsistent = Metadata::parse(&h, br#"{"version":1,"bytes_remaining":101}"#);
        assert_eq!(inconsistent.remaining(), None);
    }
    #[test]
    fn sip008_remaining_complements_header_usage() {
        let mut h = HeaderMap::new();
        h.insert(
            "subscription-userinfo",
            "upload=2;download=3".parse().unwrap(),
        );
        let parse = |body: &[u8]| Metadata::parse(&h, body);
        let m = parse(br#"{"version":1,"bytes_remaining":7}"#);
        assert_eq!(m.total_bytes, Some(12));
        assert_eq!(m.remaining(), Some(7));
        assert!(parse(br#"{"version":1,"bytes_remaining":0}"#).blocked(0));
        let conflict = parse(br#"{"version":1,"bytes_used":6,"bytes_remaining":0}"#);
        assert_eq!(conflict.used_bytes, Some(5));
        assert_eq!(conflict.remaining(), None);
        assert!(!conflict.blocked(0));
        let large = parse(br#"{"version":1,"bytes_remaining":18446744073709551615}"#);
        assert_eq!(large.total_bytes, None);
        assert_eq!(large.remaining(), Some(u64::MAX));
    }
    #[test]
    fn partial_usage_limits_body_remainder() {
        let mut h = HeaderMap::new();
        h.insert(
            "subscription-userinfo",
            "upload=60;total=100".parse().unwrap(),
        );
        for (remaining, expected) in [(0, Some(0)), (40, Some(40)), (41, None)] {
            let body = json!({"version":1,"bytes_remaining":remaining}).to_string();
            assert_eq!(Metadata::parse(&h, body.as_bytes()).remaining(), expected);
        }
    }
    #[test]
    fn known_exhaustion_survives_missing_or_overflowing_usage() {
        for fields in [
            "total=100;upload=100",
            "total=100;download=101",
            "total=18446744073709551615;upload=18446744073709551614;download=2",
        ] {
            let mut h = HeaderMap::new();
            h.insert("subscription-userinfo", fields.parse().unwrap());
            for body in ["", r#"{"version":1,"bytes_used":1,"bytes_remaining":99}"#] {
                let meta = Metadata::parse(&h, body.as_bytes());
                assert_eq!(meta.remaining(), Some(0), "{fields}");
                assert!(meta.blocked(0));
                assert_eq!(meta.used_bytes, None);
            }
        }
    }
    #[test]
    fn unknown_and_overflow() {
        let mut h = HeaderMap::new();
        h.insert(
            "subscription-userinfo",
            "upload=18446744073709551615;download=1;total=0;expire=0"
                .parse()
                .unwrap(),
        );
        h.insert(
            "profile-update-interval",
            "18446744073709551615".parse().unwrap(),
        );
        let m = Metadata::parse(&h, b"bad");
        for key in [
            "used_bytes",
            "remaining_bytes",
            "expired",
            "total_bytes",
            "update_interval_secs",
        ] {
            assert!(m.status(10)[key].is_null())
        }
    }
}
