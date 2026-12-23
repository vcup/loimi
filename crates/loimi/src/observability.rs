//! Observability (v0.7.0): a bounded in-process sampler and the HTTP surfaces
//! built on it.
//!
//! # What is real here
//!
//! * Every point in GET /api/v1/observability/series is a sample this process
//!   actually took. There is no interpolation and no zero fill: a metric that
//!   could not be observed is null with a named reason in `errors`, and a
//!   sample the sampler missed is reported in `gaps` instead of being drawn as
//!   a straight line. History lives in memory only (`persisted: false`); after
//!   a restart it is empty.
//! * GET /api/v1/observability/stream is SSE (`event: snapshot`, `id`, `retry`,
//!   `age_ms`, `stale`, `values`, `dropped_events`, `source_degraded`). The
//!   broadcast channel is bounded; a slow subscriber is told how many events it
//!   lost instead of blocking the sampler.
//! * GET /api/v1/observability/overview aggregates current observations as
//!   named blocks. Every block carries `evidence` and `captured_at`, and
//!   anything this backend cannot observe says so with a named reason.
//! * GET /api/v1/observability/routes is the raw-rtnetlink RPDB/table
//!   observation (`observed`) plus an optional FIB lookup (`derived`).
//!   /proc/net/route is not used. NAT session counts are `unobserved` because
//!   ownct exposes no userspace session table.
//!
//! # Environment overrides (tests only)
//!
//! LOIMI_OBSERVABILITY_INTERVAL_MS (default 5000, 100..=600000) and
//! LOIMI_OBSERVABILITY_RETENTION_SECS (default 43200, 60..=604800) exist so
//! tests do not have to wait for the production cadence. An out-of-range or
//! unparsable value is ignored in favour of the named default and recorded in
//! the overview `sampler.env_ignored` list; it never changes production config.

use crate::api::{ApiError, AppState};
use axum::{
    Json, Router,
    extract::RawQuery,
    http::{HeaderMap, StatusCode},
    response::sse::{Event, KeepAlive, Sse},
    routing::get,
};
use futures::Stream;
use loimi_core::{
    Error, InterfaceInventory,
    config::{Config, WanConfig, WanMode},
    network::{
        RouteEntry, RoutingLookup, RoutingRule, RoutingTable, observe_routing,
        observe_routing_lookup,
    },
    observation::{SOURCE_REVISION, captured_at},
    ownct,
};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    convert::Infallible,
    net::IpAddr,
    path::Path,
    sync::{Arc, Mutex, OnceLock, Weak},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::broadcast;

/// Default sampling interval. Overridable only by the test env var below.
pub const DEFAULT_INTERVAL_MS: u64 = 5_000;
/// Default retention: 12 hours.
pub const DEFAULT_RETENTION_SECS: u64 = 43_200;
/// Default window: 5 minutes.
pub const DEFAULT_WINDOW_SECS: u64 = 300;
/// Test-only override for the sampling interval (milliseconds).
pub const INTERVAL_ENV: &str = "LOIMI_OBSERVABILITY_INTERVAL_MS";
/// Test-only override for the retained history (seconds).
pub const RETENTION_ENV: &str = "LOIMI_OBSERVABILITY_RETENTION_SECS";
const INTERVAL_MIN_MS: u64 = 100;
const INTERVAL_MAX_MS: u64 = 600_000;
const RETENTION_MIN_SECS: u64 = 60;
const RETENTION_MAX_SECS: u64 = 604_800;
/// Bounded broadcast buffer: a slow SSE subscriber is told how many events it
/// lost instead of applying backpressure to the sampler.
const BROADCAST_CAPACITY: usize = 64;
/// Upper bound on replayed snapshots for one `Last-Event-ID` reconnect.
const REPLAY_MAX: usize = 256;
/// A snapshot older than max(3 intervals, this) is stale.
const STALE_GRACE_MS: u64 = 15_000;
const STREAM_RETRY_MS: u64 = 5_000;
const WINDOW_STAGE: &str = "observability_window";
const ROUTES_STAGE: &str = "observability_routes";
const CACHE_ATTRIBUTION_UNOBSERVED: &str =
    "the management resolver has no cache and LAN DNS exposes no per-query cache-hit attribution";
const CACHE_CLASSIFICATION_UNOBSERVED: &str = "LAN DNS reports aggregate cache hits/misses only; positive/NXDOMAIN/NODATA/resolution-failure classification and serve-stale are not exposed";
const UPSTREAM_HEALTH_UNOBSERVED: &str =
    "backend exposes no per-upstream sent/retried/failed/avg-latency counters";

// --- metric catalogue ------------------------------------------------------

/// One sampled metric. `rate_of` marks a derived per-second rate computed from
/// two adjacent samples of the named counter; `unobserved` marks a metric this
/// backend cannot observe at all, with the reason it states.
struct MetricSpec {
    key: &'static str,
    label: &'static str,
    unit: &'static str,
    evidence: &'static str,
    unobserved: Option<&'static str>,
    rate_of: Option<&'static str>,
}

const METRICS: &[MetricSpec] = &[
    MetricSpec {
        key: "proxy.traffic_up_bytes",
        label: "代理上传",
        unit: "bytes",
        evidence: "observed",
        unobserved: None,
        rate_of: None,
    },
    MetricSpec {
        key: "proxy.traffic_down_bytes",
        label: "代理下载",
        unit: "bytes",
        evidence: "observed",
        unobserved: None,
        rate_of: None,
    },
    MetricSpec {
        key: "proxy.traffic_udp_up_packets",
        label: "UDP 上行包",
        unit: "count",
        evidence: "observed",
        unobserved: None,
        rate_of: None,
    },
    MetricSpec {
        key: "proxy.traffic_udp_down_packets",
        label: "UDP 下行包",
        unit: "count",
        evidence: "observed",
        unobserved: None,
        rate_of: None,
    },
    MetricSpec {
        key: "proxy.tcp_sessions",
        label: "TCP 会话",
        unit: "sessions",
        evidence: "observed",
        unobserved: None,
        rate_of: None,
    },
    MetricSpec {
        key: "proxy.udp_sessions",
        label: "UDP 会话",
        unit: "sessions",
        evidence: "observed",
        unobserved: None,
        rate_of: None,
    },
    MetricSpec {
        key: "proxy.probe_success",
        label: "主动探测成功",
        unit: "count",
        evidence: "observed",
        unobserved: None,
        rate_of: None,
    },
    MetricSpec {
        key: "proxy.probe_failure",
        label: "主动探测失败",
        unit: "count",
        evidence: "observed",
        unobserved: None,
        rate_of: None,
    },
    MetricSpec {
        key: "proxy.no_alive",
        label: "无可用节点",
        unit: "count",
        evidence: "observed",
        unobserved: None,
        rate_of: None,
    },
    MetricSpec {
        key: "proxy.generation",
        label: "代理配置代",
        unit: "count",
        evidence: "observed",
        unobserved: None,
        rate_of: None,
    },
    MetricSpec {
        key: "proxy.running",
        label: "代理运行标志",
        unit: "bool",
        evidence: "observed",
        unobserved: None,
        rate_of: None,
    },
    MetricSpec {
        key: "proxy.paused",
        label: "代理暂停标志",
        unit: "bool",
        evidence: "observed",
        unobserved: None,
        rate_of: None,
    },
    MetricSpec {
        key: "lan.dhcp.discover",
        label: "DHCP DISCOVER",
        unit: "count",
        evidence: "observed",
        unobserved: None,
        rate_of: None,
    },
    MetricSpec {
        key: "lan.dhcp.request",
        label: "DHCP REQUEST",
        unit: "count",
        evidence: "observed",
        unobserved: None,
        rate_of: None,
    },
    MetricSpec {
        key: "lan.dhcp.decline",
        label: "DHCP DECLINE",
        unit: "count",
        evidence: "observed",
        unobserved: None,
        rate_of: None,
    },
    MetricSpec {
        key: "lan.dhcp.release",
        label: "DHCP RELEASE",
        unit: "count",
        evidence: "observed",
        unobserved: None,
        rate_of: None,
    },
    MetricSpec {
        key: "lan.dhcp.offers",
        label: "DHCP OFFER",
        unit: "count",
        evidence: "observed",
        unobserved: None,
        rate_of: None,
    },
    MetricSpec {
        key: "lan.dhcp.acks",
        label: "DHCP ACK",
        unit: "count",
        evidence: "observed",
        unobserved: None,
        rate_of: None,
    },
    MetricSpec {
        key: "lan.dhcp.naks",
        label: "DHCP NAK",
        unit: "count",
        evidence: "observed",
        unobserved: None,
        rate_of: None,
    },
    MetricSpec {
        key: "lan.dhcp.other_server",
        label: "DHCP 其他服务器",
        unit: "count",
        evidence: "observed",
        unobserved: None,
        rate_of: None,
    },
    MetricSpec {
        key: "lan.dhcp.malformed",
        label: "DHCP 畸形包",
        unit: "count",
        evidence: "observed",
        unobserved: None,
        rate_of: None,
    },
    MetricSpec {
        key: "lan.dhcp.lease_errors",
        label: "DHCP 租约错误",
        unit: "count",
        evidence: "observed",
        unobserved: None,
        rate_of: None,
    },
    MetricSpec {
        key: "lan.dhcp.quarantined",
        label: "DHCP 隔离丢弃",
        unit: "count",
        evidence: "observed",
        unobserved: None,
        rate_of: None,
    },
    MetricSpec {
        key: "lan.dhcp.silent",
        label: "DHCP 静默丢弃",
        unit: "count",
        evidence: "observed",
        unobserved: None,
        rate_of: None,
    },
    MetricSpec {
        key: "lan.dns.authoritative",
        label: "DNS 权威应答",
        unit: "count",
        evidence: "observed",
        unobserved: None,
        rate_of: None,
    },
    MetricSpec {
        key: "lan.dns.cache_hits",
        label: "DNS 缓存命中",
        unit: "count",
        evidence: "observed",
        unobserved: None,
        rate_of: None,
    },
    MetricSpec {
        key: "lan.dns.cache_misses",
        label: "DNS 缓存未命中",
        unit: "count",
        evidence: "observed",
        unobserved: None,
        rate_of: None,
    },
    MetricSpec {
        key: "lan.dns.cache_entries",
        label: "DNS 缓存条目",
        unit: "count",
        evidence: "observed",
        unobserved: None,
        rate_of: None,
    },
    MetricSpec {
        key: "lan.dns.cache_capacity",
        label: "DNS 缓存容量",
        unit: "count",
        evidence: "observed",
        unobserved: None,
        rate_of: None,
    },
    MetricSpec {
        key: "lan.dns.upstream_attempts",
        label: "DNS 上游尝试",
        unit: "count",
        evidence: "observed",
        unobserved: None,
        rate_of: None,
    },
    MetricSpec {
        key: "lan.dns.upstream_failures",
        label: "DNS 上游失败",
        unit: "count",
        evidence: "observed",
        unobserved: None,
        rate_of: None,
    },
    MetricSpec {
        key: "lan.dns.forwarded",
        label: "DNS 转发",
        unit: "count",
        evidence: "observed",
        unobserved: None,
        rate_of: None,
    },
    MetricSpec {
        key: "lan.dns.servfail",
        label: "DNS SERVFAIL",
        unit: "count",
        evidence: "observed",
        unobserved: None,
        rate_of: None,
    },
    MetricSpec {
        key: "lan.dns.rejected",
        label: "DNS 拒绝",
        unit: "count",
        evidence: "observed",
        unobserved: None,
        rate_of: None,
    },
    MetricSpec {
        key: "lan.dns.tcp_fallback",
        label: "DNS TCP 回退",
        unit: "count",
        evidence: "observed",
        unobserved: None,
        rate_of: None,
    },
    MetricSpec {
        key: "lan.dns.timeout",
        label: "DNS 超时",
        unit: "count",
        evidence: "observed",
        unobserved: None,
        rate_of: None,
    },
    MetricSpec {
        key: "iface.rx_bytes",
        label: "接口接收字节（非回环合计）",
        unit: "bytes",
        evidence: "observed",
        unobserved: None,
        rate_of: None,
    },
    MetricSpec {
        key: "iface.tx_bytes",
        label: "接口发送字节（非回环合计）",
        unit: "bytes",
        evidence: "observed",
        unobserved: None,
        rate_of: None,
    },
    MetricSpec {
        key: "proxy.traffic_up_rate_bytes_per_sec",
        label: "代理上传速率",
        unit: "bytes_per_sec",
        evidence: "derived",
        unobserved: None,
        rate_of: Some("proxy.traffic_up_bytes"),
    },
    MetricSpec {
        key: "proxy.traffic_down_rate_bytes_per_sec",
        label: "代理下载速率",
        unit: "bytes_per_sec",
        evidence: "derived",
        unobserved: None,
        rate_of: Some("proxy.traffic_down_bytes"),
    },
    MetricSpec {
        key: "lan.dhcp.discover_rate_per_sec",
        label: "DHCP DISCOVER 速率",
        unit: "per_sec",
        evidence: "derived",
        unobserved: None,
        rate_of: Some("lan.dhcp.discover"),
    },
    MetricSpec {
        key: "lan.dhcp.acks_rate_per_sec",
        label: "DHCP ACK 速率",
        unit: "per_sec",
        evidence: "derived",
        unobserved: None,
        rate_of: Some("lan.dhcp.acks"),
    },
    MetricSpec {
        key: "lan.dns.forwarded_rate_per_sec",
        label: "DNS 转发速率",
        unit: "per_sec",
        evidence: "derived",
        unobserved: None,
        rate_of: Some("lan.dns.forwarded"),
    },
    MetricSpec {
        key: "lan.dns.servfail_rate_per_sec",
        label: "DNS SERVFAIL 速率",
        unit: "per_sec",
        evidence: "derived",
        unobserved: None,
        rate_of: Some("lan.dns.servfail"),
    },
    MetricSpec {
        key: "iface.rx_rate_bytes_per_sec",
        label: "接口接收速率",
        unit: "bytes_per_sec",
        evidence: "derived",
        unobserved: None,
        rate_of: Some("iface.rx_bytes"),
    },
    MetricSpec {
        key: "iface.tx_rate_bytes_per_sec",
        label: "接口发送速率",
        unit: "bytes_per_sec",
        evidence: "derived",
        unobserved: None,
        rate_of: Some("iface.tx_bytes"),
    },
    MetricSpec {
        key: "nat.sessions",
        label: "NAT 会话",
        unit: "count",
        evidence: "observed",
        unobserved: Some(ownct::SESSION_TABLE_UNOBSERVED),
        rate_of: None,
    },
    MetricSpec {
        key: "nat.bindings",
        label: "NAT 绑定",
        unit: "count",
        evidence: "observed",
        unobserved: Some(ownct::SESSION_TABLE_UNOBSERVED),
        rate_of: None,
    },
    MetricSpec {
        key: "lan.dns.cache_hit_attribution",
        label: "DNS 逐查询缓存命中归因",
        unit: "count",
        evidence: "observed",
        unobserved: Some(CACHE_ATTRIBUTION_UNOBSERVED),
        rate_of: None,
    },
    MetricSpec {
        key: "lan.dns.upstream_health",
        label: "DNS 逐上游健康",
        unit: "count",
        evidence: "observed",
        unobserved: Some(UPSTREAM_HEALTH_UNOBSERVED),
        rate_of: None,
    },
];

// --- state -----------------------------------------------------------------

#[derive(Debug, Clone)]
struct StartInfo {
    started_at: String,
    interval_ms: u64,
    retention_secs: u64,
    env_ignored: Vec<String>,
}

#[derive(Clone)]
struct Sample {
    sequence: u64,
    captured_at: String,
    t_ms: i64,
    values: BTreeMap<String, Option<f64>>,
    errors: BTreeMap<String, String>,
}

#[derive(Clone)]
struct Gap {
    start: String,
    end: String,
    start_ms: i64,
    end_ms: i64,
    reason: &'static str,
    missing: u64,
}

struct History {
    samples: VecDeque<Arc<Sample>>,
    gaps: VecDeque<Gap>,
    next_sequence: u64,
}

impl History {
    fn new() -> Self {
        Self {
            samples: VecDeque::new(),
            gaps: VecDeque::new(),
            next_sequence: 1,
        }
    }
}

static START_LOCK: Mutex<()> = Mutex::new(());
static START: OnceLock<StartInfo> = OnceLock::new();
static CONFIG: OnceLock<Config> = OnceLock::new();
static HISTORY: Mutex<Option<History>> = Mutex::new(None);
static LAN: Mutex<Option<Weak<crate::lan_api::LanSurface>>> = Mutex::new(None);
static BROADCAST: OnceLock<broadcast::Sender<Arc<Sample>>> = OnceLock::new();

fn start_info() -> Option<&'static StartInfo> {
    START.get()
}

fn sender() -> broadcast::Sender<Arc<Sample>> {
    BROADCAST
        .get_or_init(|| broadcast::channel(BROADCAST_CAPACITY).0)
        .clone()
}

fn lan_surface() -> Option<Arc<crate::lan_api::LanSurface>> {
    LAN.lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .as_ref()
        .and_then(Weak::upgrade)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or(0)
}

fn rfc3339_ms(ms: i64) -> String {
    time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000)
        .ok()
        .and_then(|time| {
            time.format(&time::format_description::well_known::Rfc3339)
                .ok()
        })
        .unwrap_or_else(captured_at)
}

/// Idempotent sampler start.
///
/// The first call parses the test env overrides, attaches the configuration
/// (for the overview WAN block), creates the in-memory history and spawns the
/// sampler thread. Later calls return `Ok(())` without changing anything.
/// `state_dir` is accepted for a stable call site and deliberately not written:
/// history is process-local and empty after a restart (`persisted: false`).
pub fn start(config: &Config, state_dir: &Path) -> Result<(), Error> {
    let _guard = START_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if START.get().is_some() {
        return Ok(());
    }
    let mut env_ignored = Vec::new();
    let (interval_ms, note) = parse_env_interval(std::env::var(INTERVAL_ENV).ok().as_deref());
    if let Some(note) = note {
        env_ignored.push(note);
    }
    let (retention_secs, note) = parse_env_retention(std::env::var(RETENTION_ENV).ok().as_deref());
    if let Some(note) = note {
        env_ignored.push(note);
    }
    let _ = state_dir;
    let _ = CONFIG.set(config.clone());
    *HISTORY
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(History::new());
    if let Err(error) = spawn_sampler(interval_ms, retention_secs) {
        *HISTORY
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        return Err(error);
    }
    let info = StartInfo {
        started_at: rfc3339_ms(now_ms()),
        interval_ms,
        retention_secs,
        env_ignored,
    };
    let _ = START.set(info);
    tracing::info!(interval_ms, retention_secs, "observability sampler started");
    Ok(())
}

/// Register the LAN surface whose counters feed `lan.*` metrics and overview
/// blocks. Safe to call before or after [`start`]; the sampler upgrades the
/// weak reference on every tick so a dropped surface becomes a named
/// `lan_surface_not_attached` reason instead of stale numbers.
pub fn attach_lan(surface: Arc<crate::lan_api::LanSurface>) {
    *LAN.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Arc::downgrade(&surface));
}

fn spawn_sampler(interval_ms: u64, retention_secs: u64) -> Result<(), Error> {
    std::thread::Builder::new()
        .name("observability-sampler".into())
        .spawn(move || {
            let mut next = std::time::Instant::now();
            loop {
                publish_sample(collect_sample(), interval_ms, retention_secs);
                next += Duration::from_millis(interval_ms);
                let now = std::time::Instant::now();
                if next > now {
                    std::thread::sleep(next - now);
                } else {
                    // Fell behind (a slow LAN read): take the next sample at once;
                    // `publish_sample` reports the missed slots as a gap.
                    next = now;
                }
            }
        })
        .map(|_| ())
        .map_err(|error| {
            Error::new(
                "observability_start",
                format!("cannot start observability sampler thread: {error}"),
            )
        })
}

// --- environment and window parsing ----------------------------------------

fn parse_env_value(
    name: &str,
    raw: Option<&str>,
    default: u64,
    min: u64,
    max: u64,
) -> (u64, Option<String>) {
    let Some(raw) = raw else {
        return (default, None);
    };
    match raw.trim().parse::<u64>() {
        Ok(value) if (min..=max).contains(&value) => (value, None),
        Ok(value) => (
            default,
            Some(format!(
                "{name}={value} out of range {min}..={max}; using default {default}"
            )),
        ),
        Err(_) => (
            default,
            Some(format!(
                "{name}={raw:?} is not an integer; using default {default}"
            )),
        ),
    }
}

/// Parse `LOIMI_OBSERVABILITY_INTERVAL_MS`: `(effective_value, ignored_note)`.
pub fn parse_env_interval(raw: Option<&str>) -> (u64, Option<String>) {
    parse_env_value(
        INTERVAL_ENV,
        raw,
        DEFAULT_INTERVAL_MS,
        INTERVAL_MIN_MS,
        INTERVAL_MAX_MS,
    )
}

/// Parse `LOIMI_OBSERVABILITY_RETENTION_SECS`: `(effective_value, ignored_note)`.
pub fn parse_env_retention(raw: Option<&str>) -> (u64, Option<String>) {
    parse_env_value(
        RETENTION_ENV,
        raw,
        DEFAULT_RETENTION_SECS,
        RETENTION_MIN_SECS,
        RETENTION_MAX_SECS,
    )
}

/// Resolve the requested series window against the retained span.
///
/// Accepted forms: plain seconds (`300`), or a suffix (`300s`, `5m`, `1h`).
/// Missing/empty means `min(300, retention)`. Zero, unparsable, overflowing,
/// or larger-than-retention values are refused with a message the caller turns
/// into a `400 observability_window` envelope.
pub fn parse_window(raw: Option<&str>, retention_secs: u64) -> Result<u64, String> {
    let default = DEFAULT_WINDOW_SECS.min(retention_secs);
    let Some(raw) = raw.map(str::trim).filter(|text| !text.is_empty()) else {
        return Ok(default);
    };
    let (digits, multiplier) = match raw.as_bytes().last() {
        Some(b's' | b'S') => (&raw[..raw.len() - 1], 1_u64),
        Some(b'm' | b'M') => (&raw[..raw.len() - 1], 60_u64),
        Some(b'h' | b'H') => (&raw[..raw.len() - 1], 3_600_u64),
        _ => (raw, 1_u64),
    };
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(format!(
            "window {raw:?} is not a positive duration; use seconds (e.g. 300) or a suffix like 5m/1h"
        ));
    }
    let value: u64 = digits
        .parse()
        .map_err(|_| format!("window {raw:?} is too large"))?;
    let seconds = value
        .checked_mul(multiplier)
        .ok_or_else(|| format!("window {raw:?} is too large"))?;
    if seconds == 0 {
        return Err("window must be greater than zero seconds".into());
    }
    if seconds > retention_secs {
        return Err(format!(
            "window {seconds}s exceeds retention {retention_secs}s; the sampler keeps at most {retention_secs}s of history"
        ));
    }
    Ok(seconds)
}

// --- sampling --------------------------------------------------------------

fn read_counter_file(path: &Path) -> Option<u64> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

/// Sum of `/sys/class/net/<if>/statistics/{rx,tx}_bytes` over every non-loopback
/// interface. Returns `None` when no interface counter could be read: a zero
/// sum would claim "no traffic", which this process did not observe.
fn interface_counters() -> Option<(u64, u64)> {
    let entries = std::fs::read_dir("/sys/class/net").ok()?;
    let mut rx = 0u64;
    let mut tx = 0u64;
    let mut seen = 0usize;
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name == "lo" {
            continue;
        }
        let base = entry.path();
        let (Some(read), Some(written)) = (
            read_counter_file(&base.join("statistics/rx_bytes")),
            read_counter_file(&base.join("statistics/tx_bytes")),
        ) else {
            continue;
        };
        rx = rx.saturating_add(read);
        tx = tx.saturating_add(written);
        seen += 1;
    }
    (seen > 0).then_some((rx, tx))
}

fn number_at(value: &Value, path: &[&str]) -> Option<f64> {
    let mut current = value;
    for key in path {
        current = current.get(*key)?;
    }
    current.as_f64()
}

fn bool_at(value: &Value, key: &str) -> Option<f64> {
    value
        .get(key)
        .and_then(Value::as_bool)
        .map(|flag| if flag { 1.0 } else { 0.0 })
}

fn lan_specs() -> impl Iterator<Item = &'static MetricSpec> {
    METRICS.iter().filter(|spec| {
        spec.key.starts_with("lan.") && spec.rate_of.is_none() && spec.unobserved.is_none()
    })
}

fn proxy_specs() -> impl Iterator<Item = &'static MetricSpec> {
    METRICS.iter().filter(|spec| {
        spec.key.starts_with("proxy.") && spec.rate_of.is_none() && spec.unobserved.is_none()
    })
}

/// Take one real sample. Every metric this process cannot observe right now is
/// left `None` with a named reason in `errors`; nothing is filled with zero.
fn collect_sample() -> Sample {
    let t_ms = now_ms();
    let captured_at = rfc3339_ms(t_ms);
    let mut values: BTreeMap<String, Option<f64>> = BTreeMap::new();
    let mut errors: BTreeMap<String, String> = BTreeMap::new();
    for spec in METRICS {
        values.insert(spec.key.to_string(), None);
    }

    // Proxy: counters exist only while the proxy runtime is running.
    let proxy = loimi_core::proxy::runtime::snapshot();
    if proxy.get("running").and_then(Value::as_bool) == Some(true) {
        let readings: [(&str, Option<f64>); 11] = [
            (
                "proxy.traffic_up_bytes",
                number_at(&proxy, &["traffic", "upload_bytes"]),
            ),
            (
                "proxy.traffic_down_bytes",
                number_at(&proxy, &["traffic", "download_bytes"]),
            ),
            (
                "proxy.traffic_udp_up_packets",
                number_at(&proxy, &["traffic", "udp_upload_packets"]),
            ),
            (
                "proxy.traffic_udp_down_packets",
                number_at(&proxy, &["traffic", "udp_download_packets"]),
            ),
            ("proxy.tcp_sessions", number_at(&proxy, &["tcp_sessions"])),
            ("proxy.udp_sessions", number_at(&proxy, &["udp_sessions"])),
            ("proxy.probe_success", number_at(&proxy, &["probe_success"])),
            ("proxy.probe_failure", number_at(&proxy, &["probe_failure"])),
            ("proxy.no_alive", number_at(&proxy, &["no_alive"])),
            ("proxy.generation", number_at(&proxy, &["generation"])),
            ("proxy.running", bool_at(&proxy, "running")),
        ];
        for (key, reading) in readings {
            match reading {
                Some(value) => {
                    values.insert(key.to_string(), Some(value));
                }
                None => {
                    errors.insert(key.to_string(), "proxy_snapshot_missing_field".into());
                }
            }
        }
        match bool_at(&proxy, "paused") {
            Some(value) => {
                values.insert("proxy.paused".into(), Some(value));
            }
            None => {
                errors.insert("proxy.paused".into(), "proxy_snapshot_missing_field".into());
            }
        }
    } else {
        for spec in proxy_specs() {
            errors.insert(spec.key.to_string(), "proxy_not_running".into());
        }
    }

    // LAN: counters are placeholders unless the slice is actually running.
    match lan_surface() {
        None => {
            for spec in lan_specs() {
                errors.insert(spec.key.to_string(), "lan_surface_not_attached".into());
            }
        }
        Some(surface) => match surface.status() {
            Err(error) => {
                let reason = format!(
                    "lan_status_error:{}:{}",
                    error.stage(),
                    error.kind().unwrap_or("error")
                );
                for spec in lan_specs() {
                    errors.insert(spec.key.to_string(), reason.clone());
                }
            }
            Ok(status) if status.state != "运行中" => {
                let reason = format!("lan_not_running:{}", status.reason);
                for spec in lan_specs() {
                    errors.insert(spec.key.to_string(), reason.clone());
                }
            }
            Ok(status) => match serde_json::to_value(&status) {
                Err(error) => {
                    let reason = format!("lan_status_encode:{error}");
                    for spec in lan_specs() {
                        errors.insert(spec.key.to_string(), reason.clone());
                    }
                }
                Ok(status_value) => {
                    // A slice serving DHCP without a DNS listener has real DHCP
                    // counters and placeholder DNS counters (zeros). Report the
                    // DNS metrics as unobserved for that named reason instead of
                    // publishing zeros that would read as "no DNS traffic".
                    let dns_unobserved = status
                        .dns_bind_error
                        .as_ref()
                        .map(|failure| format!("lan_dns_bind_failed: {}", failure.message));
                    for spec in lan_specs() {
                        let Some((group, field)) = spec
                            .key
                            .strip_prefix("lan.")
                            .and_then(|rest| rest.split_once('.'))
                        else {
                            continue;
                        };
                        if group == "dns"
                            && let Some(reason) = &dns_unobserved
                        {
                            errors.insert(spec.key.to_string(), reason.clone());
                            continue;
                        }
                        match number_at(&status_value, &[group, field]) {
                            Some(value) => {
                                values.insert(spec.key.to_string(), Some(value));
                            }
                            None => {
                                errors.insert(
                                    spec.key.to_string(),
                                    "lan_status_missing_field".into(),
                                );
                            }
                        }
                    }
                }
            },
        },
    }

    // Interface byte counters straight from sysfs.
    match interface_counters() {
        Some((rx, tx)) => {
            values.insert("iface.rx_bytes".into(), Some(rx as f64));
            values.insert("iface.tx_bytes".into(), Some(tx as f64));
        }
        None => {
            errors.insert(
                "iface.rx_bytes".into(),
                "interface_counters_unreadable".into(),
            );
            errors.insert(
                "iface.tx_bytes".into(),
                "interface_counters_unreadable".into(),
            );
        }
    }

    // Metrics this backend cannot observe at all, with their named reasons.
    for spec in METRICS {
        if let Some(reason) = spec.unobserved {
            errors.insert(spec.key.to_string(), reason.to_string());
        }
    }

    Sample {
        sequence: 0,
        captured_at,
        t_ms,
        values,
        errors,
    }
}

// --- gaps, adjacency and derived rates -------------------------------------

/// How far a sample may slip past the expected interval before the sampler
/// reports the missed slots as a gap (and derived rates refuse to bridge it).
/// 1.5x the interval, the same threshold the WebUI applies to a series, so the
/// server-declared gaps and the client's own spacing check agree.
fn gap_threshold_ms(interval_ms: u64) -> u64 {
    interval_ms.saturating_mul(3) / 2
}

/// Number of missed sample slots for a spacing of `dt_ms`, or `None` when the
/// spacing is within scheduling tolerance.
fn missed_slots(dt_ms: i64, interval_ms: u64) -> Option<u64> {
    if dt_ms <= 0 {
        return None;
    }
    let dt = dt_ms as u64;
    (dt > gap_threshold_ms(interval_ms)).then(|| (dt / interval_ms.max(1)).saturating_sub(1))
}

fn adjacent(dt_ms: i64, interval_ms: u64) -> bool {
    dt_ms > 0 && (dt_ms as u64) <= gap_threshold_ms(interval_ms)
}

/// Counter delta over two adjacent samples, per second. `None` when the pair is
/// not adjacent, either counter is unobserved, or the counter went backwards
/// (a reset, never a negative rate).
fn rate_between(
    previous: Option<f64>,
    current: Option<f64>,
    dt_ms: i64,
    interval_ms: u64,
) -> Result<f64, &'static str> {
    if !adjacent(dt_ms, interval_ms) {
        return Err("previous_sample_not_adjacent");
    }
    match (previous, current) {
        (Some(before), Some(after)) if after >= before => {
            Ok((after - before) / dt_ms as f64 * 1000.0)
        }
        (Some(before), Some(_)) if before.is_finite() => Err("counter_reset"),
        _ => Err("counter_unobserved"),
    }
}

fn fill_rates(sample: &mut Sample, previous: Option<&Sample>, interval_ms: u64) {
    for spec in METRICS {
        let Some(base) = spec.rate_of else {
            continue;
        };
        let outcome = match previous {
            None => Err("no_previous_sample"),
            Some(previous) => {
                let dt = sample.t_ms - previous.t_ms;
                let before = previous.values.get(base).copied().flatten();
                let after = sample.values.get(base).copied().flatten();
                rate_between(before, after, dt, interval_ms)
            }
        };
        match outcome {
            Ok(value) => {
                sample.values.insert(spec.key.to_string(), Some(value));
                sample.errors.remove(spec.key);
            }
            Err(reason) => {
                sample.values.insert(spec.key.to_string(), None);
                sample
                    .errors
                    .insert(spec.key.to_string(), reason.to_string());
            }
        }
    }
}

// --- history and broadcast -------------------------------------------------

fn history_snapshot() -> (Vec<Arc<Sample>>, Vec<Gap>) {
    let guard = HISTORY
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    match guard.as_ref() {
        Some(history) => (
            history.samples.iter().cloned().collect(),
            history.gaps.iter().cloned().collect(),
        ),
        None => (Vec::new(), Vec::new()),
    }
}

fn latest_sample() -> Option<Arc<Sample>> {
    let guard = HISTORY
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard
        .as_ref()
        .and_then(|history| history.samples.back().cloned())
}

fn publish_sample(mut sample: Sample, interval_ms: u64, retention_secs: u64) {
    let event = {
        let mut guard = HISTORY
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(history) = guard.as_mut() else {
            return;
        };
        let previous = history.samples.back().cloned();
        if let Some(previous) = previous.as_deref() {
            let dt = sample.t_ms - previous.t_ms;
            if let Some(missing) = missed_slots(dt, interval_ms) {
                history.gaps.push_back(Gap {
                    start: previous.captured_at.clone(),
                    end: sample.captured_at.clone(),
                    start_ms: previous.t_ms,
                    end_ms: sample.t_ms,
                    reason: "sampler_missed",
                    missing,
                });
            }
        }
        fill_rates(&mut sample, previous.as_deref(), interval_ms);
        sample.sequence = history.next_sequence;
        history.next_sequence += 1;
        let sample = Arc::new(sample);
        history.samples.push_back(sample.clone());
        let cutoff = sample.t_ms - (retention_secs as i64).saturating_mul(1000);
        while history.samples.front().is_some_and(|old| old.t_ms < cutoff) {
            history.samples.pop_front();
        }
        while history.gaps.front().is_some_and(|gap| gap.end_ms < cutoff) {
            history.gaps.pop_front();
        }
        sample
    };
    let _ = sender().send(event);
}

fn sample_values(sample: &Sample) -> Value {
    let mut values = Map::new();
    for (key, value) in &sample.values {
        values.insert(
            key.clone(),
            match value {
                Some(number) => numeric_json(*number),
                None => Value::Null,
            },
        );
    }
    Value::Object(values)
}

/// Counters are integers; rates are not. Serialize a whole value as an integer
/// so a byte counter stays exact in JSON instead of turning into `12747088735.0`.
fn numeric_json(value: f64) -> Value {
    if value.is_finite() && value.fract() == 0.0 && value.abs() <= 9_007_199_254_740_992.0 {
        json!(value as i64)
    } else {
        json!(value)
    }
}

fn point_json(sample: &Sample, previous: Option<&Sample>) -> Value {
    let mut point = json!({
        "captured_at": sample.captured_at,
        "t_ms": sample.t_ms,
        "sequence": sample.sequence,
        "since_previous_ms": previous.map(|previous| (sample.t_ms - previous.t_ms).max(0) as u64),
        "values": sample_values(sample),
    });
    if !sample.errors.is_empty() {
        point["errors"] = json!(sample.errors);
    }
    point
}

fn metric_declaration(spec: &MetricSpec) -> Value {
    match spec.unobserved {
        Some(reason) => json!({
            "key": spec.key,
            "label": spec.label,
            "unit": spec.unit,
            "evidence": spec.evidence,
            "unobserved": true,
            "reason": reason,
        }),
        None => json!({
            "key": spec.key,
            "label": spec.label,
            "unit": spec.unit,
            "evidence": spec.evidence,
        }),
    }
}

/// Age past which a snapshot is labelled stale: three missed intervals or 15s.
fn is_stale(age_ms: u64, interval_ms: u64) -> bool {
    age_ms > interval_ms.saturating_mul(3).max(STALE_GRACE_MS)
}

fn snapshot_json(sample: &Sample, interval_ms: u64, dropped: Option<u64>) -> Value {
    let age_ms = (now_ms() - sample.t_ms).max(0) as u64;
    let mut unobserved = Vec::new();
    for (key, value) in &sample.values {
        if value.is_none() {
            unobserved.push(json!({
                "field": key,
                "reason": sample.errors.get(key).map(String::as_str).unwrap_or("unobserved"),
            }));
        }
    }
    let mut body = json!({
        "schema_version": 1,
        "id": sample.sequence.to_string(),
        "sequence": sample.sequence,
        "captured_at": sample.captured_at,
        "source_revision": SOURCE_REVISION,
        "age_ms": age_ms,
        "stale": is_stale(age_ms, interval_ms),
        "values": sample_values(sample),
        "unobserved": unobserved,
    });
    if !sample.errors.is_empty() {
        body["errors"] = json!(sample.errors);
    }
    if let Some(count) = dropped {
        body["dropped_events"] = json!(count);
        body["source_degraded"] = json!({"reason": "subscriber_lagged"});
    }
    body
}

fn snapshot_event(sample: &Sample, interval_ms: u64, dropped: Option<u64>) -> Event {
    Event::default()
        .event("snapshot")
        .id(sample.sequence.to_string())
        .retry(Duration::from_millis(STREAM_RETRY_MS))
        .data(snapshot_json(sample, interval_ms, dropped).to_string())
}

fn unobserved_event(reason: &str) -> Event {
    Event::default()
        .event("snapshot")
        .retry(Duration::from_millis(STREAM_RETRY_MS))
        .data(
            json!({
                "schema_version": 1,
                "unobserved": {"field": "sampler", "reason": reason},
                "reason": reason,
            })
            .to_string(),
        )
}

// --- SSE stream ------------------------------------------------------------

struct StreamState {
    rx: broadcast::Receiver<Arc<Sample>>,
    pending: VecDeque<Event>,
    interval_ms: u64,
    last_sent: u64,
}

fn stream_events(state: StreamState) -> impl Stream<Item = Result<Event, Infallible>> {
    futures::stream::unfold(state, |mut state| async move {
        loop {
            if let Some(event) = state.pending.pop_front() {
                return Some((Ok(event), state));
            }
            match state.rx.recv().await {
                Ok(sample) => {
                    if sample.sequence <= state.last_sent {
                        continue;
                    }
                    state.last_sent = sample.sequence;
                    let event = snapshot_event(&sample, state.interval_ms, None);
                    return Some((Ok(event), state));
                }
                Err(broadcast::error::RecvError::Lagged(count)) => {
                    // The subscriber fell behind and the bounded buffer dropped
                    // events. Tell it how many, from the newest real sample;
                    // never block the sampler for a slow reader.
                    if let Some(sample) = latest_sample()
                        && sample.sequence > state.last_sent
                    {
                        state.last_sent = sample.sequence;
                        let event = snapshot_event(&sample, state.interval_ms, Some(count));
                        return Some((Ok(event), state));
                    }
                }
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    })
}

fn window_error(message: String) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, WINDOW_STAGE, message)
}

async fn stream(
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, ApiError> {
    let info = start_info().ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "observability_stream",
            "the observability sampler has not been started; no samples exist",
        )
    })?;
    let window = parse_window(
        query_value(raw.as_deref(), "window").as_deref(),
        info.retention_secs,
    )
    .map_err(window_error)?;
    let last_id = headers
        .get("last-event-id")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .and_then(|text| text.parse::<u64>().ok())
        .or_else(|| {
            query_value(raw.as_deref(), "last-event-id")
                .and_then(|text| text.trim().parse::<u64>().ok())
        });
    // Subscribe before reading history so a sample published between the two
    // is either replayed or delivered live, never missed; `last_sent` drops the
    // duplicate when it is in both.
    let rx = sender().subscribe();
    let (samples, _gaps) = history_snapshot();
    let window_start = now_ms() - (window as i64).saturating_mul(1000);
    let mut replay: Vec<Arc<Sample>> = samples
        .into_iter()
        .filter(|sample| sample.t_ms >= window_start)
        .collect();
    let mut pending = VecDeque::new();
    let last_sent = match last_id {
        Some(id) => {
            replay.retain(|sample| sample.sequence > id);
            if replay.len() > REPLAY_MAX {
                replay = replay.split_off(replay.len() - REPLAY_MAX);
            }
            let last_sent = replay.last().map(|sample| sample.sequence).unwrap_or(id);
            for sample in &replay {
                pending.push_back(snapshot_event(sample, info.interval_ms, None));
            }
            last_sent
        }
        None => {
            let last_sent = replay.last().map(|sample| sample.sequence).unwrap_or(0);
            match replay.last() {
                Some(latest) => {
                    pending.push_back(snapshot_event(latest, info.interval_ms, None));
                }
                None => pending.push_back(unobserved_event("no_sample_yet")),
            }
            last_sent
        }
    };
    let state = StreamState {
        rx,
        pending,
        interval_ms: info.interval_ms,
        last_sent,
    };
    Ok(Sse::new(stream_events(state)).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keepalive"),
    ))
}

// --- series ----------------------------------------------------------------

async fn series(RawQuery(raw): RawQuery) -> Result<Json<Value>, ApiError> {
    let info = start_info();
    let retention = info
        .map(|info| info.retention_secs)
        .unwrap_or(DEFAULT_RETENTION_SECS);
    let window = parse_window(query_value(raw.as_deref(), "window").as_deref(), retention)
        .map_err(window_error)?;
    let captured = captured_at();
    let Some(info) = info else {
        return Ok(Json(json!({
            "schema_version": 1,
            "captured_at": captured,
            "source_revision": SOURCE_REVISION,
            "window_secs": window,
            "sample_interval_ms": DEFAULT_INTERVAL_MS,
            "retention_secs": retention,
            "source": "sampler",
            "evidence": "observed",
            "history_started_at": null,
            "points": [],
            "gaps": [],
            "metrics": [],
            "unobserved": {"field": "sampler", "reason": "sampler_not_started"},
            "reason": "sampler_not_started",
        })));
    };
    let (samples, gaps) = history_snapshot();
    let now = now_ms();
    let start_ms = now - (window as i64).saturating_mul(1000);
    let mut points = Vec::new();
    for (index, sample) in samples.iter().enumerate() {
        if sample.t_ms < start_ms {
            continue;
        }
        let previous = index
            .checked_sub(1)
            .and_then(|previous| samples.get(previous))
            .map(Arc::as_ref);
        points.push(point_json(sample, previous));
    }
    let gaps: Vec<Value> = gaps
        .iter()
        .filter(|gap| gap.end_ms >= start_ms)
        .map(|gap| {
            json!({
                "start": gap.start,
                "end": gap.end,
                "start_ms": gap.start_ms,
                "end_ms": gap.end_ms,
                "reason": gap.reason,
                "missing": gap.missing,
            })
        })
        .collect();
    let metrics: Vec<Value> = METRICS.iter().map(metric_declaration).collect();
    Ok(Json(json!({
        "schema_version": 1,
        "captured_at": captured,
        "source_revision": SOURCE_REVISION,
        "window_secs": window,
        "sample_interval_ms": info.interval_ms,
        "retention_secs": info.retention_secs,
        "source": "sampler",
        "evidence": "observed",
        "history_started_at": info.started_at,
        "points": points,
        "gaps": gaps,
        "metrics": metrics,
    })))
}

// --- overview --------------------------------------------------------------

fn unobserved_block(reason: impl Into<String>, captured_at: String) -> Value {
    json!({
        "evidence": "unobserved",
        "unobserved": true,
        "captured_at": captured_at,
        "reason": reason.into(),
    })
}

fn proxy_block() -> Value {
    let captured = captured_at();
    let snapshot = loimi_core::proxy::runtime::snapshot();
    if snapshot.get("running").and_then(Value::as_bool) != Some(true) {
        return unobserved_block("proxy_not_running", captured);
    }
    let field = |key: &str| snapshot.get(key).cloned().unwrap_or(Value::Null);
    let traffic =
        |key: &str| number_at(&snapshot, &["traffic", key]).map_or(Value::Null, numeric_json);
    json!({
        "evidence": "observed",
        "captured_at": captured,
        "running": true,
        "paused": field("paused"),
        "generation": field("generation"),
        "tcp_sessions": field("tcp_sessions"),
        "udp_sessions": field("udp_sessions"),
        "probe_success": field("probe_success"),
        "probe_failure": field("probe_failure"),
        "no_alive": field("no_alive"),
        "nodes": field("nodes"),
        "subscriptions": field("subscriptions"),
        "traffic_up_bytes": traffic("upload_bytes"),
        "traffic_down_bytes": traffic("download_bytes"),
        "traffic_udp_up_packets": traffic("udp_upload_packets"),
        "traffic_udp_down_packets": traffic("udp_download_packets"),
        "last_dial_failure": field("last_dial_failure"),
        "last_tcp_end": field("last_tcp_end"),
    })
}

fn lan_block() -> Value {
    let captured = captured_at();
    let Some(surface) = lan_surface() else {
        return unobserved_block("lan_surface_not_attached", captured);
    };
    match surface.status() {
        Err(error) => unobserved_block(
            format!(
                "lan_status:{}:{}",
                error.stage(),
                error.kind().unwrap_or("error")
            ),
            captured,
        ),
        Ok(status) if status.state != "运行中" => {
            let reason = if status.reason.is_empty() {
                "lan_not_running".to_string()
            } else {
                status.reason.clone()
            };
            let mut block = unobserved_block(reason, status.captured_at.clone());
            if let Value::Object(map) = &mut block {
                map.insert("state".into(), json!(status.state));
            }
            block
        }
        Ok(status) => {
            let plan = status.plan.clone();
            let nat = status.nat.clone();
            let dhcp = status.dhcp;
            let leases = status.leases;
            let dns_bind_error = status.dns_bind_error.clone();
            json!({
                "evidence": "observed",
                "captured_at": status.captured_at,
                "state": status.state,
                "reason": status.reason,
                "plan": plan,
                "nat": nat,
                "dhcp": dhcp,
                "dns_bind_error": dns_bind_error,
                "leases": leases,
                "restored": status.restored,
                "book_opened": status.book_opened,
            })
        }
    }
}

fn interfaces_block() -> Value {
    let captured = captured_at();
    match InterfaceInventory::discover() {
        Err(error) => unobserved_block(
            format!(
                "interface_inventory:{}:{}",
                error.stage(),
                error.kind().unwrap_or("error")
            ),
            captured,
        ),
        Ok(inventory) => {
            let names: Vec<&str> = inventory
                .interfaces
                .iter()
                .map(|interface| interface.name.as_str())
                .collect();
            let netns = inventory
                .interfaces
                .iter()
                .find_map(|interface| interface.netns.clone());
            let mut block = json!({
                "evidence": "observed",
                "captured_at": inventory.captured_at,
                "count": inventory.interfaces.len(),
                "names": names,
                "netns": netns,
            });
            let counters = interface_counters();
            if let Value::Object(map) = &mut block {
                match counters {
                    Some((rx, tx)) => {
                        map.insert("rx_bytes_total".into(), json!(rx));
                        map.insert("tx_bytes_total".into(), json!(tx));
                    }
                    None => {
                        map.insert("rx_bytes_total".into(), Value::Null);
                        map.insert("tx_bytes_total".into(), Value::Null);
                        map.insert(
                            "counter_reason".into(),
                            json!("interface_counters_unreadable"),
                        );
                    }
                }
            }
            block
        }
    }
}

fn wan_mode_name(mode: WanMode) -> &'static str {
    match mode {
        WanMode::Static => "static",
        WanMode::Dhcp => "dhcp",
        WanMode::Pppoe => "pppoe",
    }
}

fn wan_status(wan: &WanConfig) -> Result<Value, Error> {
    match wan.mode {
        WanMode::Static => wan.plan()?.status(),
        WanMode::Dhcp => loimi_core::wan_dhcp::status(&wan.interface),
        WanMode::Pppoe => loimi_core::pppoe::status(&wan.interface),
    }
}

fn wan_block(config: &Config) -> Value {
    let captured = captured_at();
    let Some(wan) = config.wan.as_ref() else {
        return unobserved_block("no_wan_configured", captured);
    };
    let mode = wan_mode_name(wan.mode);
    let interface = wan.interface.clone();
    let mut block = match wan_status(wan) {
        Ok(status) => {
            let mut block = json!({
                "evidence": "observed",
                "captured_at": captured,
                "interface": interface,
                "mode": mode,
            });
            if let (Value::Object(map), Value::Object(status)) = (&mut block, status) {
                for (key, value) in status {
                    if key == "schema_version" {
                        continue;
                    }
                    map.insert(key, value);
                }
            }
            block
        }
        Err(error) => {
            let mut block = unobserved_block(
                format!(
                    "wan_status:{}:{}",
                    error.stage(),
                    error.kind().unwrap_or("error")
                ),
                captured,
            );
            if let Value::Object(map) = &mut block {
                map.insert("interface".into(), json!(interface));
                map.insert("mode".into(), json!(mode));
            }
            block
        }
    };
    if !config.uplinks.is_empty() {
        let uplinks: Vec<Value> = config
            .uplinks
            .iter()
            .map(|uplink| {
                let mode = wan_mode_name(uplink.wan.mode);
                match wan_status(&uplink.wan) {
                    Ok(status) => json!({
                        "id": uplink.id,
                        "priority": uplink.priority,
                        "interface": uplink.wan.interface,
                        "mode": mode,
                        "evidence": "observed",
                        "status": status,
                    }),
                    Err(error) => json!({
                        "id": uplink.id,
                        "priority": uplink.priority,
                        "interface": uplink.wan.interface,
                        "mode": mode,
                        "evidence": "unobserved",
                        "unobserved": true,
                        "reason": format!("wan_status:{}:{}", error.stage(), error.kind().unwrap_or("error")),
                    }),
                }
            })
            .collect();
        if let Value::Object(map) = &mut block {
            map.insert("uplinks".into(), json!(uplinks));
        }
    }
    block
}

fn routing_block() -> Value {
    let captured = captured_at();
    match observe_routing() {
        Err(error) => unobserved_block(
            format!(
                "routing_observe:{}:{}",
                error.stage(),
                error.kind().unwrap_or("error")
            ),
            captured,
        ),
        Ok(observation) => {
            let mut families: Vec<&str> = Vec::new();
            for table in &observation.tables {
                if !families.contains(&table.family.as_str()) {
                    families.push(&table.family);
                }
            }
            let tables: Vec<Value> = observation
                .tables
                .iter()
                .map(|table| {
                    json!({
                        "family": table.family,
                        "table": table.table_name.clone().unwrap_or_else(|| table.table.to_string()),
                        "table_id": table.table,
                        "routes": table.routes.len(),
                    })
                })
                .collect();
            json!({
                "evidence": "observed",
                "captured_at": observation.captured_at,
                "source": observation.source,
                "rule_count": observation.rules.len(),
                "table_count": observation.tables.len(),
                "families": families,
                "tables": tables,
            })
        }
    }
}

fn nat_block() -> Value {
    let attachments = ownct::attachments();
    let listed: Vec<String> = attachments
        .iter()
        .map(|attachment| {
            format!(
                "{} {} {} (ifindex {}, verified {})",
                attachment.interface,
                attachment.family,
                attachment.scope,
                attachment.ifindex,
                attachment.verified
            )
        })
        .collect();
    let mut block = unobserved_block(ownct::SESSION_TABLE_UNOBSERVED, captured_at());
    if let Value::Object(map) = &mut block {
        map.insert("attach_count".into(), json!(attachments.len()));
        map.insert("attachments".into(), json!(listed));
    }
    block
}

fn dns_block() -> Value {
    let captured = captured_at();
    let Some(surface) = lan_surface() else {
        return unobserved_block("lan_surface_not_attached", captured);
    };
    match surface.status() {
        Err(error) => unobserved_block(
            format!(
                "lan_status:{}:{}",
                error.stage(),
                error.kind().unwrap_or("error")
            ),
            captured,
        ),
        Ok(status) if status.state != "运行中" => {
            let reason = if status.reason.is_empty() {
                "lan_not_running".to_string()
            } else {
                status.reason.clone()
            };
            let mut block = unobserved_block(reason, status.captured_at.clone());
            if let Value::Object(map) = &mut block {
                map.insert("state".into(), json!(status.state));
            }
            block
        }
        Ok(status) => {
            let dns = &status.dns;
            let plan = status.plan.as_ref();
            if let Some(failure) = &status.dns_bind_error {
                // The LAN DNS listener never bound: the counters are placeholders
                // (zeros), not a measurement of a resolver's traffic. The failure
                // is named so a reader cannot mistake the zeros for an idle DNS.
                let mut block = unobserved_block(
                    format!("lan_dns_bind_failed: {}", failure.message),
                    status.captured_at.clone(),
                );
                if let Value::Object(map) = &mut block {
                    map.insert("state".into(), json!(status.state));
                    map.insert("dns_bind_error".into(), json!(failure));
                }
                return block;
            }
            json!({
                "evidence": "observed",
                "captured_at": status.captured_at,
                "state": status.state,
                "dns_bind_error": Value::Null,
                "forwarded": dns.forwarded,
                "servfail": dns.servfail,
                "rejected": dns.rejected,
                "timeout": dns.timeout,
                "cache_hits": dns.cache_hits,
                "cache_misses": dns.cache_misses,
                "cache_entries": dns.cache_entries,
                "cache_capacity": dns.cache_capacity,
                "upstream_attempts": dns.upstream_attempts,
                "upstream_failures": dns.upstream_failures,
                "authoritative": dns.authoritative,
                "tcp_fallback": dns.tcp_fallback,
                "upstreams": plan.map(|plan| plan.dns_upstreams.clone()).unwrap_or_default(),
                "listen": plan.map(|plan| plan.dns_listen.clone()),
                "cache_hit_attribution": "unobserved",
                "cache_hit_attribution_reason": CACHE_ATTRIBUTION_UNOBSERVED,
                "upstream_health": "unobserved",
                "upstream_health_reason": UPSTREAM_HEALTH_UNOBSERVED,
                "cache_classification": "unobserved",
                "cache_classification_reason": CACHE_CLASSIFICATION_UNOBSERVED,
            })
        }
    }
}

fn sampler_block(info: Option<&'static StartInfo>, samples: usize) -> Value {
    let captured = captured_at();
    let Some(info) = info else {
        let mut block = unobserved_block("sampler_not_started", captured);
        if let Value::Object(map) = &mut block {
            map.insert("samples".into(), json!(samples));
        }
        return block;
    };
    json!({
        "evidence": "observed",
        "captured_at": captured,
        "started_at": info.started_at,
        "sample_interval_ms": info.interval_ms,
        "retention_secs": info.retention_secs,
        "samples": samples,
        "persisted": false,
        "env_ignored": info.env_ignored,
    })
}

async fn blocking_block(name: &'static str, work: fn() -> Value) -> Value {
    match tokio::task::spawn_blocking(work).await {
        Ok(value) => value,
        Err(error) => unobserved_block(format!("{name}_worker:{error}"), captured_at()),
    }
}

async fn overview() -> Json<Value> {
    let captured = captured_at();
    let info = start_info();
    let (samples, _gaps) = history_snapshot();
    let sample_count = samples.len();
    let history = json!({
        "persisted": false,
        "started_at": info.map(|info| info.started_at.clone()),
        "samples": sample_count,
        "retention_secs": info.map(|info| info.retention_secs).unwrap_or(DEFAULT_RETENTION_SECS),
        "sample_interval_ms": info.map(|info| info.interval_ms).unwrap_or(DEFAULT_INTERVAL_MS),
    });
    let proxy = blocking_block("proxy", proxy_block).await;
    let lan = blocking_block("lan", lan_block).await;
    let dns = blocking_block("dns", dns_block).await;
    let nat = blocking_block("nat", nat_block).await;
    let interfaces = blocking_block("interfaces", interfaces_block).await;
    let routing = blocking_block("routing", routing_block).await;
    let wan = match CONFIG.get() {
        Some(config) => {
            let config = config.clone();
            match tokio::task::spawn_blocking(move || wan_block(&config)).await {
                Ok(block) => block,
                Err(error) => unobserved_block(format!("wan_worker:{error}"), captured.clone()),
            }
        }
        None => unobserved_block("config_not_attached", captured.clone()),
    };
    let sampler = sampler_block(info, sample_count);
    Json(json!({
        "schema_version": 1,
        "captured_at": captured,
        "source_revision": SOURCE_REVISION,
        "evidence": "observed",
        "history": history,
        "blocks": {
            "proxy": proxy,
            "lan": lan,
            "interfaces": interfaces,
            "wan": wan,
            "routing": routing,
            "nat": nat,
            "dns": dns,
            "sampler": sampler,
        },
    }))
}

// --- routes: RPDB rules, tables and an optional FIB lookup ------------------

fn rule_flag_names(flags: u32) -> Vec<&'static str> {
    let mut names = Vec::new();
    for (bit, name) in [
        (0x1_u32, "permanent"),
        (0x2, "invert"),
        (0x4, "unresolved"),
        (0x8, "iif_detached"),
        (0x10, "oif_detached"),
        (0x10000, "find_saddr"),
    ] {
        if flags & bit != 0 {
            names.push(name);
        }
    }
    if flags & !(0x1 | 0x2 | 0x4 | 0x8 | 0x10 | 0x10000) != 0 {
        names.push("unknown");
    }
    names
}

fn rule_json(rule: &RoutingRule) -> Value {
    json!({
        "family": rule.family,
        "priority": rule.priority,
        "table": rule.table_name.clone().unwrap_or_else(|| rule.table.to_string()),
        "table_id": rule.table,
        "table_name": rule.table_name,
        "action": rule.action,
        "src": rule.src,
        "dst": rule.dst,
        "iif": rule.iif,
        "oif": rule.oif,
        "fwmark": rule.fwmark.map(|value| format!("0x{value:x}")),
        "fwmask": rule.fwmask.map(|value| format!("0x{value:x}")),
        "goto": rule.goto,
        "protocol": rule.protocol,
        "flags": rule_flag_names(rule.flags),
        "flags_bits": rule.flags,
    })
}

/// The UI shows `dst` and `prefixlen` as separate columns, so a route whose
/// core form is `<address>/<len>` is split here; `default` stays `default`.
fn split_dst(dst: &str, prefixlen: u8) -> (String, u32) {
    match dst.rsplit_once('/') {
        Some((address, length)) => (
            address.to_string(),
            length.parse::<u32>().unwrap_or(u32::from(prefixlen)),
        ),
        None => (dst.to_string(), u32::from(prefixlen)),
    }
}

fn route_json(route: &RouteEntry) -> Value {
    let (dst, prefixlen) = split_dst(&route.dst, route.prefixlen);
    json!({
        "family": route.family,
        "table": route.table,
        "table_name": route.table_name,
        "dst": dst,
        "prefixlen": prefixlen,
        "gateway": route.gateway,
        "dev": route.dev,
        "ifindex": route.ifindex,
        "metric": route.metric,
        "protocol": route.protocol,
        "scope": route.scope,
        "type": route.route_type,
        "prefsrc": route.prefsrc,
        "multipath_hops": route.multipath_hops,
        "nexthop_id": route.nexthop_id,
        "expires_secs": route.expires_secs,
    })
}

fn table_json(table: &RoutingTable) -> Value {
    json!({
        "family": table.family,
        "table": table.table_name.clone().unwrap_or_else(|| table.table.to_string()),
        "table_id": table.table,
        "table_name": table.table_name,
        "routes": table.routes.iter().map(route_json).collect::<Vec<_>>(),
    })
}

fn lookup_json(lookup: &RoutingLookup) -> Value {
    json!({
        "evidence": "derived",
        "captured_at": lookup.captured_at,
        "destination": lookup.destination,
        "source": lookup.source,
        "family": lookup.family,
        "table": lookup.table_name.clone().or_else(|| lookup.table.map(|table| table.to_string())),
        "table_id": lookup.table,
        "table_name": lookup.table_name,
        "route_type": lookup.route_type,
        "scope": lookup.scope,
        "protocol": lookup.protocol,
        "gateway": lookup.gateway,
        "dev": lookup.dev,
        "prefsrc": lookup.prefsrc,
        "matched_prefixlen": lookup.matched_prefixlen,
        "note": lookup.note,
    })
}

async fn routing(RawQuery(raw): RawQuery) -> Result<Json<Value>, ApiError> {
    let captured = captured_at();
    let destination = query_value(raw.as_deref(), "destination")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let source = query_value(raw.as_deref(), "source")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    if source.is_some() && destination.is_none() {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            ROUTES_STAGE,
            "source requires destination",
        ));
    }
    let destination_ip = match destination.as_deref() {
        Some(text) => Some(text.parse::<IpAddr>().map_err(|_| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                ROUTES_STAGE,
                "destination must be an IPv4 or IPv6 address",
            )
        })?),
        None => None,
    };
    let source_ip = match source.as_deref() {
        Some(text) => Some(text.parse::<IpAddr>().map_err(|_| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                ROUTES_STAGE,
                "source must be an IPv4 or IPv6 address",
            )
        })?),
        None => None,
    };
    if let (Some(destination_ip), Some(source_ip)) = (destination_ip, source_ip)
        && destination_ip.is_ipv4() != source_ip.is_ipv4()
    {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            ROUTES_STAGE,
            "source and destination address families differ",
        ));
    }
    let (observation, lookup) = tokio::task::spawn_blocking(move || {
        let observation = observe_routing();
        let lookup = destination
            .as_deref()
            .map(|destination| observe_routing_lookup(destination, source.as_deref()));
        (observation, lookup)
    })
    .await
    .map_err(|error| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            ROUTES_STAGE,
            format!("routing worker failed: {error}"),
        )
    })?;
    let lookup_block = match lookup {
        None => json!({
            "evidence": "unobserved",
            "unobserved": true,
            "reason": "destination_not_requested",
        }),
        Some(Ok(lookup)) => lookup_json(&lookup),
        Some(Err(error)) => unobserved_block(
            format!(
                "lookup:{}:{}",
                error.stage(),
                error.kind().unwrap_or("error")
            ),
            captured.clone(),
        ),
    };
    match observation {
        Ok(observation) => {
            let rules: Vec<Value> = observation.rules.iter().map(rule_json).collect();
            let tables: Vec<Value> = observation.tables.iter().map(table_json).collect();
            Ok(Json(json!({
                "schema_version": 1,
                "captured_at": observation.captured_at,
                "source_revision": SOURCE_REVISION,
                "evidence": "observed",
                "source": observation.source,
                "rules": rules,
                "tables": tables,
                "lookup": lookup_block,
            })))
        }
        Err(error) => Ok(Json(json!({
            "schema_version": 1,
            "captured_at": captured,
            "source_revision": SOURCE_REVISION,
            "evidence": "unobserved",
            "unobserved": true,
            "reason": format!("routing_observe:{}:{}", error.stage(), error.kind().unwrap_or("error")),
            "rules": [],
            "tables": [],
            "lookup": lookup_block,
        }))),
    }
}

// --- routing table registration --------------------------------------------

/// Observability routes merged by `api.rs` before the auth layer.
pub(crate) fn routes() -> Router<AppState> {
    routes_for::<AppState>()
}

/// The same routes with no application state, for product tests that drive the
/// module directly (the real server merges [`routes`]).
pub fn standalone_routes() -> Router {
    routes_for::<()>()
}

fn routes_for<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
{
    Router::new()
        .route("/api/v1/observability/series", get(series))
        .route("/api/v1/observability/overview", get(overview))
        .route("/api/v1/observability/stream", get(stream))
        .route("/api/v1/observability/routes", get(routing))
}

fn query_value(raw: Option<&str>, key: &str) -> Option<String> {
    let raw = raw?;
    for pair in raw.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        if name == key {
            return Some(percent_decode(value));
        }
    }
    None
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' if index + 2 < bytes.len() => {
                let high = (bytes[index + 1] as char).to_digit(16);
                let low = (bytes[index + 2] as char).to_digit(16);
                match (high, low) {
                    (Some(high), Some(low)) => {
                        out.push((high * 16 + low) as u8);
                        index += 3;
                    }
                    _ => {
                        out.push(b'%');
                        index += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(fwmark: Option<u32>, flags: u32) -> RoutingRule {
        RoutingRule {
            family: "inet".into(),
            priority: 100,
            table: 254,
            table_name: Some("main".into()),
            action: "lookup".into(),
            src: None,
            dst: None,
            iif: None,
            oif: None,
            fwmark,
            fwmask: None,
            goto: None,
            protocol: None,
            flags,
        }
    }

    fn route(dst: &str, prefixlen: u8) -> RouteEntry {
        RouteEntry {
            family: "inet".into(),
            table: 254,
            table_name: Some("main".into()),
            dst: dst.into(),
            prefixlen,
            gateway: Some("192.0.2.1".into()),
            dev: Some("eth0".into()),
            ifindex: Some(2),
            metric: Some(100),
            protocol: "boot".into(),
            scope: "global".into(),
            route_type: "unicast".into(),
            prefsrc: None,
            multipath_hops: None,
            nexthop_id: None,
            expires_secs: None,
        }
    }

    #[test]
    fn window_accepts_seconds_and_suffixes_and_rejects_the_rest() {
        for (raw, expected) in [
            (None, 300),
            (Some(""), 300),
            (Some("300"), 300),
            (Some("900"), 900),
            (Some("300s"), 300),
            (Some("5m"), 300),
            (Some("15m"), 900),
            (Some("1h"), 3600),
            (Some("12h"), 43200),
        ] {
            assert_eq!(parse_window(raw, 43_200).unwrap(), expected, "{raw:?}");
        }
        // The default is capped by a shorter retention instead of failing.
        assert_eq!(parse_window(None, 120).unwrap(), 120);
        assert_eq!(parse_window(Some("60"), 120).unwrap(), 60);
        for raw in [
            "0",
            "abc",
            "-5",
            "1.5",
            "1h30m",
            "43201",
            "99999999999999999999",
        ] {
            assert!(parse_window(Some(raw), 43_200).is_err(), "{raw:?}");
        }
        // A window wider than the retained span is refused, not clamped.
        assert!(parse_window(Some("301"), 300).is_err());
        assert!(parse_window(Some("3600"), 900).is_err());
    }

    #[test]
    fn env_overrides_accept_only_their_range_and_name_the_fallback() {
        assert_eq!(parse_env_interval(None), (5_000, None));
        assert_eq!(parse_env_interval(Some("100")), (100, None));
        assert_eq!(parse_env_interval(Some("600000")), (600_000, None));
        assert_eq!(parse_env_interval(Some(" 250 ")), (250, None));
        let (value, note) = parse_env_interval(Some("99"));
        assert_eq!(value, 5_000);
        let note = note.unwrap();
        assert!(note.contains(INTERVAL_ENV) && note.contains("99") && note.contains("5000"));
        let (value, note) = parse_env_interval(Some("abc"));
        assert_eq!(value, 5_000);
        assert!(note.unwrap().contains("abc"));
        assert_eq!(parse_env_retention(None), (43_200, None));
        assert_eq!(parse_env_retention(Some("60")), (60, None));
        assert_eq!(parse_env_retention(Some("604800")), (604_800, None));
        let (value, note) = parse_env_retention(Some("5"));
        assert_eq!(value, 43_200);
        let note = note.unwrap();
        assert!(note.contains(RETENTION_ENV) && note.contains("5") && note.contains("43200"));
        let (value, note) = parse_env_retention(Some("-1"));
        assert_eq!(value, 43_200);
        assert!(note.is_some());
    }

    #[test]
    fn gaps_are_only_declared_when_a_slot_was_actually_missed() {
        // 5 s interval: one 5 s tick is on time, 7.5 s is still within tolerance.
        assert_eq!(missed_slots(5_000, 5_000), None);
        assert_eq!(missed_slots(7_500, 5_000), None);
        // One missed slot: 10 s spacing (> 7.5 s) reports 1 missed sample.
        assert_eq!(missed_slots(10_000, 5_000), Some(1));
        // Two missed slots: 15 s spacing reports 2.
        assert_eq!(missed_slots(15_000, 5_000), Some(2));
        // A clock that went backwards is not a gap.
        assert_eq!(missed_slots(-5_000, 5_000), None);
        assert_eq!(missed_slots(0, 5_000), None);
        // Test cadence: 100 ms interval, 300 ms spacing misses 2 slots.
        assert_eq!(missed_slots(300, 100), Some(2));
        assert_eq!(missed_slots(150, 100), None);
    }

    #[test]
    fn derived_rates_refuse_gaps_resets_and_unobserved_counters() {
        // 100 bytes over 5 s = 20 B/s.
        assert_eq!(
            rate_between(Some(100.0), Some(200.0), 5_000, 5_000),
            Ok(20.0)
        );
        // A non-adjacent pair cannot produce a rate.
        assert_eq!(
            rate_between(Some(100.0), Some(500.0), 15_000, 5_000),
            Err("previous_sample_not_adjacent")
        );
        // A counter reset is not a negative rate.
        assert_eq!(
            rate_between(Some(500.0), Some(100.0), 5_000, 5_000),
            Err("counter_reset")
        );
        assert_eq!(
            rate_between(None, Some(100.0), 5_000, 5_000),
            Err("counter_unobserved")
        );
        assert_eq!(
            rate_between(Some(100.0), None, 5_000, 5_000),
            Err("counter_unobserved")
        );
        assert_eq!(rate_between(Some(0.0), Some(0.0), 5_000, 5_000), Ok(0.0));
    }

    #[test]
    fn a_sample_is_stale_only_after_three_intervals_or_fifteen_seconds() {
        assert!(!is_stale(0, 5_000));
        assert!(!is_stale(15_000, 5_000));
        assert!(is_stale(15_001, 5_000));
        // A 100 ms test cadence does not make a 2 s old sample "fresh".
        assert!(!is_stale(15_000, 100));
        assert!(is_stale(15_001, 100));
        // A 10 s production interval gets three intervals (30 s).
        assert!(!is_stale(30_000, 10_000));
        assert!(is_stale(30_001, 10_000));
    }

    #[test]
    fn snapshot_marks_unobserved_fields_and_lag_without_inventing_values() {
        let mut values = BTreeMap::new();
        values.insert("proxy.tcp_sessions".into(), Some(4.0));
        values.insert("nat.sessions".into(), None);
        let mut errors = BTreeMap::new();
        errors.insert("nat.sessions".into(), "ownct has no session table".into());
        let sample = Sample {
            sequence: 7,
            captured_at: "2026-12-18T00:00:00Z".into(),
            t_ms: now_ms(),
            values,
            errors,
        };
        let healthy = snapshot_json(&sample, 5_000, None);
        assert_eq!(healthy["id"], "7");
        assert_eq!(healthy["sequence"], 7);
        assert_eq!(healthy["values"]["proxy.tcp_sessions"], 4);
        assert!(healthy["values"]["nat.sessions"].is_null());
        assert_eq!(healthy["unobserved"][0]["field"], "nat.sessions");
        assert_eq!(
            healthy["unobserved"][0]["reason"],
            "ownct has no session table"
        );
        assert!(healthy.get("dropped_events").is_none());
        assert!(healthy.get("source_degraded").is_none());
        assert_eq!(healthy["stale"], false);

        let lagged = snapshot_json(&sample, 5_000, Some(12));
        assert_eq!(lagged["dropped_events"], 12);
        assert_eq!(lagged["source_degraded"]["reason"], "subscriber_lagged");
        // Lagging does not alter the values that were observed.
        assert_eq!(lagged["values"]["proxy.tcp_sessions"], 4);
    }

    #[test]
    fn first_event_before_any_sample_is_a_named_unobserved_marker() {
        let event = unobserved_event("no_sample_yet");
        let text = format!("{event:?}");
        assert!(text.contains("no_sample_yet"), "{text}");
    }

    #[test]
    fn rules_keep_the_raw_facts_and_translate_flags_for_the_ui() {
        let shaped = rule_json(&rule(Some(0x200), 0x1 | 0x10000));
        assert_eq!(shaped["family"], "inet");
        assert_eq!(shaped["priority"], 100);
        assert_eq!(shaped["table"], "main");
        assert_eq!(shaped["table_id"], 254);
        assert_eq!(shaped["table_name"], "main");
        assert_eq!(shaped["action"], "lookup");
        assert_eq!(shaped["fwmark"], "0x200");
        assert!(shaped["fwmask"].is_null());
        assert_eq!(shaped["flags"], json!(["permanent", "find_saddr"]));
        assert_eq!(shaped["flags_bits"], 0x1 | 0x10000);
        // A rule with no named table still carries a string for the UI.
        let mut custom = rule(None, 0);
        custom.table = 100;
        custom.table_name = None;
        let shaped = rule_json(&custom);
        assert_eq!(shaped["table"], "100");
        assert_eq!(shaped["table_id"], 100);
        assert!(shaped["table_name"].is_null());
        assert_eq!(shaped["flags"], json!([]));
    }

    #[test]
    fn route_dst_is_split_into_address_and_prefixlen_for_the_table() {
        let shaped = route_json(&route("192.0.2.0/24", 24));
        assert_eq!(shaped["dst"], "192.0.2.0");
        assert_eq!(shaped["prefixlen"], 24);
        assert_eq!(shaped["type"], "unicast");
        assert_eq!(shaped["protocol"], "boot");
        assert_eq!(shaped["gateway"], "192.0.2.1");
        assert_eq!(shaped["dev"], "eth0");
        // `default` is a real destination word, not an address to split.
        let default = route_json(&route("default", 0));
        assert_eq!(default["dst"], "default");
        assert_eq!(default["prefixlen"], 0);
        // An IPv6 prefix splits the same way.
        let v6 = route_json(&route("2001:db8::/32", 32));
        assert_eq!(v6["dst"], "2001:db8::");
        assert_eq!(v6["prefixlen"], 32);
    }

    #[test]
    fn counters_stay_integers_while_rates_stay_fractional() {
        assert_eq!(numeric_json(12_747_088_735.0), json!(12_747_088_735_i64));
        assert_eq!(numeric_json(0.0), json!(0));
        assert_eq!(numeric_json(20.5), json!(20.5));
        assert_eq!(numeric_json(-1.0), json!(-1));
        // Beyond 2^53 the float cannot represent every integer; keep the float.
        assert!(numeric_json(1.0e20).is_f64());
    }

    #[test]
    fn query_parsing_handles_encoding_and_missing_values() {
        assert_eq!(
            query_value(Some("window=300"), "window").as_deref(),
            Some("300")
        );
        assert_eq!(
            query_value(
                Some("destination=127.0.0.1&source=192.0.2.1"),
                "destination"
            )
            .as_deref(),
            Some("127.0.0.1")
        );
        assert_eq!(
            query_value(Some("window=5m&window=300"), "window").as_deref(),
            Some("5m")
        );
        assert_eq!(query_value(Some("other=1"), "window"), None);
        assert_eq!(query_value(None, "window"), None);
        assert_eq!(query_value(Some("window"), "window").as_deref(), Some(""));
        assert_eq!(percent_decode("2001%3Adb8%3A%3A1"), "2001:db8::1");
        assert_eq!(percent_decode("a+b"), "a b");
        assert_eq!(percent_decode("bad%zz"), "bad%zz");
    }

    #[test]
    fn metric_catalogue_declares_every_rate_as_derived_and_nat_as_unobserved() {
        for spec in METRICS {
            if spec.rate_of.is_some() {
                assert_eq!(spec.evidence, "derived", "{}", spec.key);
                assert!(
                    METRICS.iter().any(|other| Some(other.key) == spec.rate_of),
                    "{} names a base that is not declared",
                    spec.key
                );
            }
            if spec.key.starts_with("nat.") {
                assert_eq!(spec.unobserved, Some(ownct::SESSION_TABLE_UNOBSERVED));
            }
            assert!(!spec.label.is_empty(), "{}", spec.key);
            assert!(!spec.unit.is_empty(), "{}", spec.key);
        }
        // The four windows the UI offers are all selectable at the default
        // retention, and the 12 h window is exactly the default retention.
        for seconds in [300u64, 900, 3600, 21600, 43200] {
            assert_eq!(
                parse_window(Some(&seconds.to_string()), DEFAULT_RETENTION_SECS).unwrap(),
                seconds
            );
        }
    }
}
