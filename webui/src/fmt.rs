//! Pure formatting helpers shared by views and charts.
//!
//! Rules: bytes use binary units, rates are per second, durations are compact
//! Chinese units, timestamps keep the wire RFC3339 text when a relative label
//! would be ambiguous. Nothing here rounds a missing value into a zero: callers
//! pass `Option` and render `未观察` themselves.

/// Format an integer with thousands separators (ASCII comma).
pub fn count(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Format a byte count with binary units (B / KiB / MiB / GiB / TiB).
pub fn bytes(value: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    if value < 1024 {
        return format!("{value} B");
    }
    let mut scaled = value as f64;
    let mut unit = 0;
    while scaled >= 1024.0 && unit < UNITS.len() - 1 {
        scaled /= 1024.0;
        unit += 1;
    }
    if scaled >= 100.0 {
        format!("{:.0} {}", scaled, UNITS[unit])
    } else if scaled >= 10.0 {
        format!("{:.1} {}", scaled, UNITS[unit])
    } else {
        format!("{:.2} {}", scaled, UNITS[unit])
    }
}

/// Format a per-second rate from a byte counter delta and elapsed milliseconds.
/// Returns `None` when the elapsed time is not positive (no rate is invented).
pub fn rate_per_second(delta: f64, elapsed_ms: f64) -> Option<f64> {
    (elapsed_ms > 0.0).then(|| delta * 1000.0 / elapsed_ms)
}

/// Format a byte-per-second rate.
pub fn rate(value: f64) -> String {
    if !value.is_finite() || value < 0.0 {
        return "未观察".into();
    }
    format!("{}/s", bytes(value.round() as u64))
}

/// Format a compact duration from seconds (e.g. `1h 05m`, `12m`, `45s`).
pub fn duration_secs(seconds: u64) -> String {
    if seconds < 60 {
        return format!("{seconds}s");
    }
    let minutes = seconds / 60;
    if minutes < 60 {
        let rest = seconds % 60;
        return if rest == 0 {
            format!("{minutes}m")
        } else {
            format!("{minutes}m {rest:02}s")
        };
    }
    let hours = minutes / 60;
    let rest = minutes % 60;
    if hours < 24 {
        return if rest == 0 {
            format!("{hours}h")
        } else {
            format!("{hours}h {rest:02}m")
        };
    }
    let days = hours / 24;
    let rest = hours % 24;
    if rest == 0 {
        format!("{days}d")
    } else {
        format!("{days}d {rest:02}h")
    }
}

/// Format a percentage with one decimal; `None` when the denominator is zero.
pub fn percent(part: u64, whole: u64) -> Option<f64> {
    (whole > 0).then(|| part as f64 * 100.0 / whole as f64)
}

pub fn percent_text(value: f64) -> String {
    if !value.is_finite() {
        return "未观察".into();
    }
    if value > 0.0 && value < 0.1 {
        return "<0.1%".into();
    }
    format!("{value:.1}%")
}

/// Format milliseconds for latency displays.
pub fn elapsed_ms(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms} ms")
    } else if ms < 60_000 {
        format!("{:.2} s", ms as f64 / 1000.0)
    } else {
        format!("{:.1} min", ms as f64 / 60_000.0)
    }
}

/// Parse an RFC3339 instant to Unix milliseconds. Returns `None` for anything
/// that is not a complete, offset-aware timestamp — a partial time is unknown,
/// not "now".
pub fn parse_rfc3339_ms(value: &str) -> Option<i64> {
    let bytes = value.as_bytes();
    if bytes.len() < 20 || bytes[4] != b'-' || bytes[7] != b'-' || !matches!(bytes[10], b'T' | b't')
    {
        return None;
    }
    let year: i64 = value.get(0..4)?.parse().ok()?;
    if !bytes[0..4].iter().all(u8::is_ascii_digit) {
        return None;
    }
    let month = two_digits(bytes, 5)?;
    let day = two_digits(bytes, 8)?;
    let hour = two_digits(bytes, 11)?;
    let minute = two_digits(bytes, 14)?;
    let second = two_digits(bytes, 17)?;
    let mut index = 19;
    let mut millis = 0i64;
    if bytes.get(index) == Some(&b'.') {
        index += 1;
        let start = index;
        while bytes.get(index).is_some_and(u8::is_ascii_digit) {
            index += 1;
        }
        let digits = &value[start..index];
        if digits.is_empty() {
            return None;
        }
        let mut padded = digits.chars().take(3).collect::<String>();
        while padded.len() < 3 {
            padded.push('0');
        }
        millis = padded.parse().ok()?;
    }
    let offset_seconds = match bytes.get(index) {
        Some(b'Z') | Some(b'z') => 0,
        Some(sign @ (b'+' | b'-')) => {
            let hours = two_digits(bytes, index + 1)?;
            let minutes = two_digits(bytes, index + 4)?;
            if bytes.get(index + 3) != Some(&b':') {
                return None;
            }
            let magnitude = i64::from(hours) * 3600 + i64::from(minutes) * 60;
            if *sign == b'+' { magnitude } else { -magnitude }
        }
        _ => return None,
    };
    let days = days_from_civil(year, month, day)?;
    let seconds =
        days * 86_400 + i64::from(hour) * 3600 + i64::from(minute) * 60 + i64::from(second)
            - offset_seconds;
    Some(seconds * 1000 + millis)
}

fn two_digits(bytes: &[u8], at: usize) -> Option<u32> {
    let digits = bytes.get(at..at + 2)?;
    if !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    Some(u32::from(digits[0] - b'0') * 10 + u32::from(digits[1] - b'0'))
}

fn days_from_civil(year: i64, month: u32, day: u32) -> Option<i64> {
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month = i64::from(month);
    let day = i64::from(day);
    let day_of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    Some(era * 146_097 + day_of_era - 719_468)
}

/// A relative age label ("刚刚", "12 秒前", "3 分钟前", "2 小时前", "4 天前").
pub fn relative_age(now_ms: i64, then_ms: i64) -> String {
    let age = (now_ms - then_ms).max(0) / 1000;
    match age {
        0..=4 => "刚刚".into(),
        5..=59 => format!("{age} 秒前"),
        60..=3599 => format!("{} 分钟前", age / 60),
        3600..=86_399 => format!("{} 小时前", age / 3600),
        _ => format!("{} 天前", age / 86_400),
    }
}

/// Shorten a long opaque id for display; the full value stays in the title.
pub fn short_id(value: &str, keep: usize) -> String {
    let chars: Vec<char> = value.chars().collect();
    if chars.len() <= keep + 3 {
        return value.to_string();
    }
    let head: String = chars.iter().take(keep).collect();
    format!("{head}…")
}

/// Replace control characters so a gateway string cannot break the layout.
pub fn clean(value: &str) -> String {
    value
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect::<String>()
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_have_grouping_separators() {
        assert_eq!(count(0), "0");
        assert_eq!(count(999), "999");
        assert_eq!(count(1000), "1,000");
        assert_eq!(count(1_234_567), "1,234,567");
    }

    #[test]
    fn bytes_use_binary_units_with_stable_precision() {
        assert_eq!(bytes(0), "0 B");
        assert_eq!(bytes(1023), "1023 B");
        assert_eq!(bytes(1024), "1.00 KiB");
        assert_eq!(bytes(1536), "1.50 KiB");
        assert_eq!(bytes(10 * 1024 * 1024), "10.0 MiB");
        assert_eq!(bytes(150 * 1024 * 1024), "150 MiB");
        assert_eq!(bytes(3 * 1024 * 1024 * 1024 * 1024), "3.00 TiB");
    }

    #[test]
    fn rates_refuse_a_zero_elapsed_window() {
        assert_eq!(rate_per_second(100.0, 0.0), None);
        assert_eq!(rate_per_second(100.0, -5.0), None);
        let rate_value = rate_per_second(1024.0, 1000.0).unwrap();
        assert!((rate_value - 1024.0).abs() < 1e-9);
        assert_eq!(rate(1024.0), "1.00 KiB/s");
        assert_eq!(rate(f64::NAN), "未观察");
    }

    #[test]
    fn durations_are_compact() {
        assert_eq!(duration_secs(45), "45s");
        assert_eq!(duration_secs(60), "1m");
        assert_eq!(duration_secs(65), "1m 05s");
        assert_eq!(duration_secs(3600), "1h");
        assert_eq!(duration_secs(3900), "1h 05m");
        assert_eq!(duration_secs(86_400), "1d");
        assert_eq!(duration_secs(90_000), "1d 01h");
    }

    #[test]
    fn percentages_need_a_denominator() {
        assert_eq!(percent(1, 0), None);
        assert_eq!(percent(1, 4), Some(25.0));
        assert_eq!(percent_text(25.0), "25.0%");
        assert_eq!(percent_text(0.02), "<0.1%");
        assert_eq!(percent_text(f64::NAN), "未观察");
    }

    #[test]
    fn elapsed_formats_ms_seconds_and_minutes() {
        assert_eq!(elapsed_ms(42), "42 ms");
        assert_eq!(elapsed_ms(1500), "1.50 s");
        assert_eq!(elapsed_ms(90_000), "1.5 min");
    }

    #[test]
    fn rfc3339_parses_offsets_and_fractions() {
        assert_eq!(parse_rfc3339_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_rfc3339_ms("1970-01-01T00:00:01.500Z"), Some(1500));
        assert_eq!(parse_rfc3339_ms("1970-01-01T09:00:00+09:00"), Some(0));
        assert_eq!(
            parse_rfc3339_ms("2026-12-18T12:00:00Z"),
            Some(1_797_595_200_000)
        );
    }

    #[test]
    fn rfc3339_rejects_partial_or_naive_timestamps() {
        assert_eq!(parse_rfc3339_ms("2026-12-18"), None);
        assert_eq!(parse_rfc3339_ms("2026-12-18T12:00:00"), None);
        assert_eq!(parse_rfc3339_ms("2026-13-18T12:00:00Z"), None);
        assert_eq!(parse_rfc3339_ms("not a time"), None);
        assert_eq!(parse_rfc3339_ms("2026-12-18T12:00:00.Z"), None);
    }

    #[test]
    fn relative_ages_are_human_readable() {
        let now = 1_000_000_000;
        assert_eq!(relative_age(now, now - 1000), "刚刚");
        assert_eq!(relative_age(now, now - 12_000), "12 秒前");
        assert_eq!(relative_age(now, now - 180_000), "3 分钟前");
        assert_eq!(relative_age(now, now - 7_200_000), "2 小时前");
        assert_eq!(relative_age(now, now - 172_800_000), "2 天前");
    }

    #[test]
    fn short_ids_keep_the_head_and_control_characters_are_cleaned() {
        assert_eq!(short_id("op-1234567890", 6), "op-123…");
        assert_eq!(short_id("op-1", 6), "op-1");
        assert_eq!(clean("a\nb\tc "), "a b c");
    }
}
