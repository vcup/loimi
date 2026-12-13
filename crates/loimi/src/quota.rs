//! Quota journal shared by the serving supervisor and local CLI. The caller holds the directory lock.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{Read, Write},
    path::Path,
};
use time::{Duration, OffsetDateTime};
const BAD: &str = "invalid quota request";
const IO: &str = "quota storage unavailable";
const CORRUPT: &str = "invalid quota journal";
const MAX: u64 = 16 * 1024 * 1024;
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Sim,
    Outlet,
    Group,
}
type Key = (Scope, u32);
#[derive(Clone, Copy, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Policy {
    scope: Scope,
    id: u32,
    day: u8,
    offset_minutes: i16,
    soft: u64,
    hard: u64,
}
#[derive(Clone, Copy, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Sample {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    device: Option<[u64; 4]>,
    sim: u32,
    outlet: u32,
    group: u32,
    generation: u64,
    at: i64,
    bits: u8,
    up: u64,
    down: u64,
}
impl Sample {
    fn counter_mask(self) -> u64 {
        u64::MAX >> (64 - self.bits)
    }

    fn delta_from(self, old: Self) -> (u64, u64) {
        let mask = self.counter_mask();
        (
            self.up.wrapping_sub(old.up) & mask,
            self.down.wrapping_sub(old.down) & mask,
        )
    }
}
#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Configure(Policy),
    Sample(Sample),
    Report { scope: Scope, id: u32, at: i64 },
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    version: u8,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    effective: BTreeMap<usize, u64>,
    events: Vec<Request>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    live_tail: Option<[usize; 2]>,
}
#[derive(Default)]
struct Usage {
    up: u64,
    down: u64,
    last: i64,
    crossed: bool,
    gap: bool,
    group_samples: BTreeMap<u32, i64>,
}

impl Usage {
    fn oldest_sample(&self) -> i64 {
        self.group_samples
            .values()
            .copied()
            .min()
            .unwrap_or(self.last)
    }
}
#[derive(Default)]
struct Ledger {
    rules: BTreeMap<Key, Policy>,
    last: BTreeMap<Key, Sample>,
    usage: BTreeMap<(Key, i64), Usage>,
}
impl Policy {
    fn start(self, at: i64) -> Result<i64, &'static str> {
        if !(0..=253_370_764_799).contains(&at) {
            return Err(BAD);
        }
        let offset = Duration::minutes(self.offset_minutes.into());
        let local = OffsetDateTime::from_unix_timestamp(at).map_err(|_| BAD)? + offset;
        let first = local.date().replace_day(1).map_err(|_| BAD)?;
        let month = if local.day() < self.day {
            first.previous_day().ok_or(BAD)?
        } else {
            first
        };
        Ok((month
            .replace_day(self.day)
            .map_err(|_| BAD)?
            .midnight()
            .assume_utc()
            - offset)
            .unix_timestamp())
    }
}
impl Sample {
    fn keys(self) -> [Key; 3] {
        [
            (Scope::Sim, self.sim),
            (Scope::Outlet, self.outlet),
            (Scope::Group, self.group),
        ]
    }
}
impl Ledger {
    fn apply(&mut self, r: Request) -> Result<bool, &'static str> {
        match r {
            Request::Configure(p) => {
                if p.id == 0
                    || !(1..=28).contains(&p.day)
                    || p.offset_minutes.unsigned_abs() > 840
                    || p.soft == 0
                    || p.soft >= p.hard
                {
                    return Err(BAD);
                }
                let key = (p.scope, p.id);
                if let Some(old) = self.rules.get(&key) {
                    if *old == p {
                        return Ok(false);
                    }
                    return Err("quota policy already exists");
                }
                self.rules.insert(key, p);
                Ok(true)
            }
            Request::Report { .. } => Err(BAD),
            Request::Sample(s) => {
                if !matches!(s.bits, 32 | 64) || s.generation == 0 {
                    return Err(BAD);
                }
                if (s.up | s.down) > s.counter_mask() {
                    return Err(BAD);
                }
                let [sim, outlet, _] = s.keys();
                if self.last.get(&outlet) == Some(&s) && self.last.get(&sim) == Some(&s) {
                    return Ok(false);
                }
                let mut up = s.up;
                let mut down = s.down;
                let mut previous = None;
                for key in [sim, outlet] {
                    if let Some(old) = self.last.get(&key) {
                        if old.at >= s.at || old.generation > s.generation {
                            return Err("stale quota sample");
                        }
                        if old.generation == s.generation {
                            if old.keys() != s.keys()
                                || old.bits != s.bits
                                || old.device != s.device
                            {
                                return Err(BAD);
                            }
                            (up, down) = s.delta_from(*old);
                            previous = Some(old.at);
                        } else if previous.is_some() {
                            return Err(BAD);
                        }
                    }
                }
                // A displaced SIM or outlet cannot resume its former generation.
                if previous.is_some() && self.last.get(&sim) != self.last.get(&outlet) {
                    return Err(BAD);
                }
                let baseline = s.device.is_some() && previous.is_none();
                if baseline {
                    up = 0;
                    down = 0;
                }
                for key in s.keys() {
                    let p = *self.rules.get(&key).ok_or("missing quota policy")?;
                    let start = p.start(s.at)?;
                    let u = self.usage.entry((key, start)).or_default();
                    u.up = u.up.checked_add(up).ok_or(BAD)?;
                    u.down = u.down.checked_add(down).ok_or(BAD)?;
                    u.up.checked_add(u.down).ok_or(BAD)?;
                    u.last = u.last.max(s.at);
                    if key.0 == Scope::Group {
                        u.group_samples.insert(s.outlet, s.at);
                    }
                    u.crossed |= previous.is_some_and(|t| t < start);
                    u.gap |= baseline;
                }
                self.last.insert(sim, s);
                self.last.insert(outlet, s);
                Ok(true)
            }
        }
    }
    fn period(&self, key: Key, at: i64) -> Result<(Policy, i64, &Usage), &'static str> {
        let p = *self.rules.get(&key).ok_or("missing quota policy")?;
        let start = p.start(at)?;
        let u = self
            .usage
            .get(&(key, start))
            .ok_or("no quota observations")?;
        Ok((p, start, u))
    }
    fn report(&self, key: Key, at: i64) -> Result<Value, &'static str> {
        let (p, start, u) = self.period(key, at)?;
        let total = u.up + u.down;
        let action = if total >= p.hard {
            "exclude_new_flows"
        } else if total >= p.soft {
            "warn"
        } else {
            "allow"
        };
        Ok(
            json!({"period_start":start,"offset_minutes":p.offset_minutes,"up":u.up,"down":u.down,"last_sample":u.last,"oldest_sample":u.oldest_sample(),"crossed_period":u.crossed,"action":action,"soft":p.soft,"hard":p.hard,"coverage_gap":u.gap,"local_estimate":true,"overshoot_bound":null}),
        )
    }
}
fn load(path: &Path) -> Result<Journal, &'static str> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Journal {
                version: 1,
                effective: BTreeMap::new(),
                events: vec![],
                live_tail: None,
            });
        }
        Ok(m) if m.is_file() && m.len() <= MAX => {}
        _ => return Err(IO),
    }
    let mut data = Vec::new();
    File::open(path)
        .map_err(|_| IO)?
        .take(MAX + 1)
        .read_to_end(&mut data)
        .map_err(|_| IO)?;
    let j: Journal = serde_json::from_slice(&data).map_err(|_| CORRUPT)?;
    if j.version != 1 || data.len() as u64 > MAX {
        return Err(CORRUPT);
    }
    Ok(j)
}
fn save(dir: &Path, path: &Path, j: &Journal) -> Result<(), &'static str> {
    let data = serde_json::to_vec(j).map_err(|_| IO)?;
    if data.len() as u64 > MAX {
        return Err("quota journal full");
    }
    let tmp = dir.join(".quota.tmp");
    let mut f = crate::state::staging_file(&tmp).map_err(|_| IO)?;
    if f.write_all(&data)
        .and_then(|_| f.sync_all())
        .and_then(|_| fs::rename(&tmp, path))
        .is_err()
    {
        let _ = fs::remove_file(tmp);
        return Err(IO);
    }
    File::open(dir).and_then(|d| d.sync_all()).map_err(|_| IO)
}
#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub(crate) sim: u32,
    pub(crate) outlet: u32,
    pub(crate) group: u32,
}

type LiveResult = Result<bool, &'static str>;

/// Persist successful samples together, then evaluate the final shared group totals.
/// A missing or stale device excludes its own line, not unrelated counters.
pub(crate) fn sample_live(
    dir: &Path,
    links: &[(&str, Binding)],
    at: i64,
) -> Result<Vec<LiveResult>, &'static str> {
    sample_live_at(
        dir,
        links,
        Path::new("/sys/class/net"),
        Path::new("/proc/sys/kernel/random/boot_id"),
        at,
    )
}

fn sample_live_at(
    dir: &Path,
    links: &[(&str, Binding)],
    root: &Path,
    boot: &Path,
    at: i64,
) -> Result<Vec<LiveResult>, &'static str> {
    let path = dir.join("quota.json");
    let mut journal = load(&path)?;
    let mut ledger = replay(&journal)?;
    let mut devices = BTreeMap::new();
    let samples: Vec<_> = links
        .iter()
        .map(|&(interface, b)| {
            let sample = counters(
                Collect {
                    expected_generation: None,
                    interface: interface.into(),
                    sim: b.sim,
                    outlet: b.outlet,
                    group: b.group,
                },
                root,
                boot,
                at,
                &ledger,
            )?;
            *devices.entry(sample.device).or_insert(0) += 1;
            Ok(sample)
        })
        .collect();
    let initial_len = journal.events.len();
    let mut editable = true;
    let mut observed = Vec::with_capacity(samples.len());
    for s in samples {
        observed.push(s.and_then(|s| {
            if devices[&s.device] != 1 {
                return Err("duplicate counter source");
            }
            // Rules and ordering are checked before apply mutates usage. An
            // arithmetic failure during apply aborts the whole transaction.
            let [sim, outlet, _] = s.keys();
            let mut oldest = [sim, outlet]
                .into_iter()
                .filter_map(|k| ledger.last.get(&k));
            if oldest.clone().any(|old| old.at > s.at) {
                return Err("future quota sample");
            }
            for k in s.keys() {
                ledger
                    .rules
                    .get(&k)
                    .ok_or("missing quota policy")?
                    .start(at)?;
            }
            if let Some(old) = oldest.clone().find(|old| old.at == s.at) {
                // A previous generation or local collector can have just
                // committed in this second. Retry the counter on the next tick.
                if old.device == s.device && old.keys() == s.keys() {
                    return Ok(*old);
                }
                return Err("stale quota sample");
            }
            if let Some(old) = oldest.next() {
                let same_period = s.keys().into_iter().all(|k| {
                    let p = ledger.rules[&k];
                    p.start(s.at) == p.start(old.at)
                });
                if same_period
                    && s.generation == old.generation
                    && s.device == old.device
                    && s.keys() == old.keys()
                {
                    if s.up == old.up && s.down == old.down && s.at / 3600 == old.at / 3600 {
                        return Ok(*old);
                    }
                } else {
                    editable = false;
                }
            } else {
                editable = false;
            }
            Ok(s)
        }));
        if let Some(Ok(s)) = observed.last().copied()
            && ledger.apply(Request::Sample(s))?
        {
            journal.events.push(Request::Sample(s));
        }
    }
    let results = observed
        .into_iter()
        .map(|s| s.and_then(|s| effective(&ledger, &s, at).map(|bytes| bytes == 0)))
        .collect();
    if journal.events.len() != initial_len {
        // Keep exact CLI samples and every baseline/period transition. For
        // serve sampling keep the latest successful point per hour when the
        // whole batch is continuous; same-period deltas still telescope.
        let mut start = initial_len;
        if editable
            && let Some([from, to]) = journal.live_tail
            && from < to
            && to == initial_len
            && to - from == journal.events.len() - initial_len
            && journal.effective.range(from..).next().is_none()
            && journal.events[from..to]
                .iter()
                .zip(&journal.events[initial_len..])
                .all(|(old, new)| {
                    matches!((old, new), (Request::Sample(a), Request::Sample(b))
                    if a.keys() == b.keys() && a.device == b.device && a.generation == b.generation
                    && a.at / 3600 == b.at / 3600)
                })
        {
            journal.events.drain(from..to);
            start = from;
        }
        journal.live_tail = editable.then_some([start, journal.events.len()]);
        save(dir, &path, &journal)?;
    }
    Ok(results)
}

fn replay(j: &Journal) -> Result<Ledger, &'static str> {
    let mut ledger = Ledger::default();
    for &event in &j.events {
        if !ledger.apply(event).map_err(|_| CORRUPT)? {
            return Err(CORRUPT);
        }
    }
    Ok(ledger)
}

fn effective(ledger: &Ledger, s: &Sample, at: i64) -> Result<u64, &'static str> {
    let mut remaining = u64::MAX;
    for key in s.keys() {
        let (p, start, u) = ledger.period(key, at)?;
        if s.at < start || u.last > at {
            return Err(BAD);
        }
        remaining = remaining.min(p.hard.saturating_sub(u.up + u.down));
    }
    Ok(remaining)
}

pub fn balances(
    dir: &Path,
    at: i64,
    links: impl Iterator<Item = (Binding, u64)>,
) -> Result<Vec<u64>, &'static str> {
    let ledger = replay(&load(&dir.join("quota.json"))?)?;
    let mut seen = std::collections::BTreeSet::new();
    links
        .map(|(b, generation)| {
            let s = ledger.last.get(&(Scope::Sim, b.sim)).ok_or(BAD)?;
            if s.outlet != b.outlet
                || s.group != b.group
                || s.generation != generation
                || ledger.last.get(&(Scope::Outlet, b.outlet)) != Some(s)
                || !seen.insert(b.outlet)
            {
                return Err(BAD);
            }
            effective(&ledger, s, at)
        })
        .collect()
}

pub fn run(input: Value, dir: &Path) -> Result<Value, String> {
    run_at(
        input,
        dir,
        Path::new("/sys/class/net"),
        Path::new("/proc/sys/kernel/random/boot_id"),
        OffsetDateTime::now_utc().unix_timestamp(),
    )
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Statement {
    Reconcile {
        sim: u32,
        period_start: i64,
        at: i64,
        billed_bytes: u64,
    },
}

fn reconcile(input: Value, mut journal: Journal, now: i64) -> Result<Value, String> {
    let Statement::Reconcile {
        sim,
        period_start,
        at,
        billed_bytes,
    } = serde_json::from_value(input).map_err(|_| BAD)?;
    if at > now || period_start > at {
        return Err(BAD.into());
    }
    // Validate the full ledger before projecting the statement cutoff.
    replay(&journal)?;
    journal
        .events
        .retain(|event| !matches!(event,Request::Sample(s) if s.at>at));
    let ledger = replay(&journal)?;
    let (policy, start, usage) = ledger.period((Scope::Sim, sim), at)?;
    if start != period_start {
        return Err("billing period mismatch".into());
    }
    let local = usage.up + usage.down;
    Ok(json!({
    "sim":sim,"period_start":start,"at":at,"last_sample":usage.last,
    "lag_seconds":at-usage.last,"coverage_gap":usage.gap,"crossed_period":usage.crossed,
    "local_bytes":local,"billed_bytes":billed_bytes,"difference_bytes":local.abs_diff(billed_bytes),
    "higher":if local>billed_bytes{"local"}else if local<billed_bytes{"carrier"}else{"equal"},
    "local_at_limit":local>=policy.hard,"carrier_at_limit":billed_bytes>=policy.hard
    }))
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Query {
    Exposure {
        scope: Scope,
        id: u32,
        rate_bps: u64,
        reaction_seconds: u64,
    },
}

fn exposure(input: Value, ledger: &Ledger, at: i64) -> Result<Value, &'static str> {
    let Query::Exposure {
        scope,
        id,
        rate_bps,
        reaction_seconds,
    } = serde_json::from_value(input).map_err(|_| BAD)?;
    if rate_bps == 0 || id == 0 {
        return Err(BAD);
    }
    let key = (scope, id);
    let policy = *ledger.rules.get(&key).ok_or("missing quota policy")?;
    let start = policy.start(at)?;
    let usage = ledger.usage.get(&(key, start));
    if usage.is_some_and(|u| u.last > at) {
        return Err("future quota sample");
    }
    // Bound aggregate traffic from the oldest outlet snapshot, not the freshest.
    let last = usage.map(Usage::oldest_sample);
    let lag = last.map(|t| (at - t) as u64);
    let local = usage.map(|u| u.up + u.down);
    let gap = usage.is_none_or(|u| {
        u.gap
            || scope == Scope::Group
                && ledger.last.iter().any(|(&(scope, outlet), sample)| {
                    scope == Scope::Outlet
                        && sample.group == id
                        && !u.group_samples.contains_key(&outlet)
                })
    });
    let crossed = usage.is_some_and(|u| u.crossed);
    let bounds = || -> Result<(u64, u64), &'static str> {
        let total = local.ok_or("unobserved")?;
        if gap {
            return Err("coverage_gap");
        }
        if crossed {
            return Err("crossed_period");
        }
        let end = i64::try_from(reaction_seconds)
            .ok()
            .and_then(|s| at.checked_add(s))
            .ok_or("overflow")?;
        if policy.start(end).map_err(|_| "overflow")? != start {
            return Err("reaction_crosses_period");
        }
        let seconds = lag.ok_or("unobserved")? + reaction_seconds;
        let bytes = (u128::from(rate_bps) * u128::from(seconds)).div_ceil(8);
        let over = (u128::from(total) + bytes).saturating_sub(u128::from(policy.hard));
        Ok((
            u64::try_from(bytes).map_err(|_| "overflow")?,
            u64::try_from(over).map_err(|_| "overflow")?,
        ))
    };
    let result = bounds();
    Ok(json!({
        "scope":scope,"id":id,"rate_bps":rate_bps,"reaction_seconds":reaction_seconds,
        "at":at,"period_start":start,"last_sample":last,"lag_seconds":lag,
        "hard":policy.hard,"local_bytes":local,"coverage_gap":gap,"crossed_period":crossed,
        "local_estimate":true,"additional_bytes_bound":result.ok().map(|b| b.0),
        "overshoot_bound":result.ok().map(|b| b.1),"unknown_reason":result.err()
    }))
}

fn run_at(input: Value, dir: &Path, root: &Path, boot: &Path, at: i64) -> Result<Value, String> {
    if !input.is_object() {
        return Err(BAD.into());
    }
    let path = dir.join("quota.json");
    let mut j = load(&path)?;
    if input["op"] == "reconcile" {
        return reconcile(input, j, at);
    }
    let mut ledger = replay(&j)?;
    if input["op"] == "exposure" {
        return Ok(exposure(input, &ledger, at)?);
    }
    if input["op"] == "overview" {
        if input != json!({"op":"overview"}) {
            return Err(BAD.into());
        }
        let mut rows = Vec::new();
        for (&key, policy) in &ledger.rules {
            let start = policy.start(at)?;
            let mut row = if ledger.usage.contains_key(&(key, start)) {
                let mut report = ledger.report(key, at)?;
                let last = report["last_sample"].as_i64().ok_or(CORRUPT)?;
                if last > at {
                    return Err("future quota sample".into());
                }
                report["lag_seconds"] = json!(at - last);
                report
            } else {
                json!({"period_start":start,"action":"unobserved","soft":policy.soft,"hard":policy.hard})
            };
            row["scope"] = json!(key.0);
            row["id"] = json!(key.1);
            rows.push(row);
        }
        rows.sort_by_key(|v| match v["action"].as_str() {
            Some("exclude_new_flows") => 0,
            Some("warn") => 1,
            Some("unobserved") => 2,
            _ => 3,
        });
        return Ok(json!({"at":at,"rows":rows}));
    }
    if input["op"] == "collect_batch" {
        let Batch::CollectBatch { lines } = serde_json::from_value(input).map_err(|_| BAD)?;
        let mut names = BTreeSet::new();
        let mut sims = BTreeSet::new();
        let mut outlets = BTreeSet::new();
        if lines.is_empty()
            || lines.iter().any(|c| {
                !names.insert(&c.interface) || !sims.insert(c.sim) || !outlets.insert(c.outlet)
            })
        {
            return Err(BAD.into());
        }
        // Resolve every binding against the same pre-batch ledger.
        let mut devices = BTreeSet::new();
        let mut pending = Vec::with_capacity(lines.len());
        for c in lines {
            let s = counters(c, root, boot, at, &ledger)?;
            if !devices.insert(s.device.ok_or(BAD)?) {
                return Err("duplicate counter source".into());
            }
            pending.push(s);
        }
        let mut samples = Vec::with_capacity(pending.len());
        for s in pending {
            let changed = ledger.apply(Request::Sample(s))?;
            samples.push((s, changed));
        }
        // Shared groups must reflect the final total on every line.
        let mut results = Vec::new();
        for &(s, changed) in &samples {
            let mut result = sample_result(&ledger, s, changed)?;
            if changed {
                j.effective
                    .insert(j.events.len(), effective(&ledger, &s, at)?);
                j.events.push(Request::Sample(s));
            }
            result["outlet_id"] = json!(s.outlet);
            results.push(result);
        }
        let changed = samples.iter().any(|(_, changed)| *changed);
        if changed {
            save(dir, &path, &j)?;
        }
        return Ok(json!({"changed":changed,"at":at,"lines":results}));
    }
    let r: Request = if input["op"] == "collect" {
        let Single::Collect(c) = serde_json::from_value(input).map_err(|_| BAD)?;
        Request::Sample(counters(c, root, boot, at, &ledger)?)
    } else {
        if input.get("device").is_some() {
            return Err(BAD.into());
        }
        serde_json::from_value(input).map_err(|_| BAD)?
    };
    if let Request::Report { scope, id, at } = r {
        return Ok(ledger.report((scope, id), at)?);
    }
    let changed = ledger.apply(r)?;
    let out = if let Request::Sample(s) = r {
        sample_result(&ledger, s, changed)?
    } else {
        json!({"changed":changed})
    };
    if changed {
        if let Request::Sample(s) = r
            && s.device.is_some()
        {
            j.effective
                .insert(j.events.len(), effective(&ledger, &s, at)?);
        }
        j.events.push(r);
        save(dir, &path, &j)?;
    }
    Ok(out)
}
fn sample_result(ledger: &Ledger, s: Sample, changed: bool) -> Result<Value, &'static str> {
    let mut out = json!({"changed":changed});
    if s.device.is_some() {
        out["effective_bytes"] = json!(effective(ledger, &s, s.at)?);
        out["generation"] = json!(s.generation);
        out["at"] = json!(s.at);
        out["coverage_gap"] = json!(ledger.period((Scope::Outlet, s.outlet), s.at)?.2.gap);
    }
    for (name, key) in ["sim", "outlet", "group"].into_iter().zip(s.keys()) {
        out[name] = ledger.report(key, s.at)?["action"].clone();
    }
    Ok(out)
}
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Batch {
    CollectBatch { lines: Vec<Collect> },
}
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Single {
    Collect(Collect),
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Collect {
    expected_generation: Option<u64>,
    interface: String,
    sim: u32,
    outlet: u32,
    group: u32,
}

fn counters(
    c: Collect,
    root: &Path,
    boot: &Path,
    at: i64,
    ledger: &Ledger,
) -> Result<Sample, &'static str> {
    if c.interface.contains('/') || c.interface.starts_with('.') || c.interface.is_empty() {
        return Err(BAD);
    }
    let net = root.join(&c.interface);
    let unavailable = "interface counters unavailable";
    let read = |p: &Path| fs::read_to_string(p).map_err(|_| unavailable);
    let number = |p: &Path| read(p)?.trim().parse::<u64>().map_err(|_| unavailable);
    let identity = || {
        // Keep existing USB journal tags; other links need no device symlink.
        let mut devnum = 0;
        let device = net.join("device");
        if device.try_exists().map_err(|_| unavailable)? {
            let path = device.canonicalize().map_err(|_| unavailable)?;
            if let Some(usb) = path
                .ancestors()
                .find(|p| p.join("idVendor").is_file() && p.join("idProduct").is_file())
            {
                devnum = number(&usb.join("devnum"))?;
            }
        }
        let epoch = u128::from_str_radix(&read(boot)?.trim().replace('-', ""), 16)
            .map_err(|_| unavailable)?;
        Ok::<_, &str>([
            (epoch >> 64) as u64,
            epoch as u64,
            number(&net.join("ifindex"))?,
            devnum,
        ])
    };
    let tag = identity()?;
    let up = number(&net.join("statistics/tx_bytes"))?;
    let down = number(&net.join("statistics/rx_bytes"))?;
    if identity()? != tag {
        return Err(unavailable);
    }
    let mut s = Sample {
        sim: c.sim,
        outlet: c.outlet,
        group: c.group,
        at,
        generation: 1,
        bits: 64,
        up,
        down,
        device: Some(tag),
    };
    let [sim, outlet, _] = s.keys();
    for old in ledger.last.values().filter(|o| o.device == Some(tag)) {
        // A displaced endpoint retains its counter history, not device ownership.
        let [old_sim, old_outlet, _] = old.keys();
        if old.keys() != s.keys()
            && ledger.last.get(&old_sim) == Some(old)
            && ledger.last.get(&old_outlet) == Some(old)
        {
            return Err("interface already bound");
        }
    }
    let a = ledger.last.get(&sim);
    let b = ledger.last.get(&outlet);
    if let Some(old) =
        a.filter(|o| Some(*o) == b && o.device == Some(tag) && o.up <= up && o.down <= down)
    {
        s.generation = old.generation;
    } else if let Some(last) = a.into_iter().chain(b).map(|o| o.generation).max() {
        s.generation = last.checked_add(1).ok_or(BAD)?;
    }
    if c.expected_generation.is_some_and(|g| g != s.generation) {
        return Err("device generation changed");
    }
    Ok(s)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_counters_withdraw_shared_group_and_restore_at_period_rollover() {
        let state = configured();
        let sys = tempfile::tempdir().unwrap();
        let boot = sys.path().join("boot");
        fs::write(&boot, "1").unwrap();
        let setup = |name, index| {
            let device = sys.path().join(name);
            fs::create_dir_all(device.join("statistics")).unwrap();
            fs::write(device.join("ifindex"), index).unwrap();
            fs::write(device.join("statistics/rx_bytes"), "10").unwrap();
            fs::write(device.join("statistics/tx_bytes"), "100").unwrap();
        };
        setup("wan0", "11");
        setup("wan1", "12");
        let interfaces = [
            (
                "wan0",
                Binding {
                    sim: 1,
                    outlet: 1,
                    group: 1,
                },
            ),
            (
                "wan1",
                Binding {
                    sim: 2,
                    outlet: 2,
                    group: 1,
                },
            ),
        ];
        let collect =
            |at| sample_live_at(state.path(), &interfaces, sys.path(), &boot, at).unwrap();
        let before_new_month = 1704038400 - 3;
        assert_eq!(collect(before_new_month), [Ok(false), Ok(false)]);
        for interface in ["wan0", "wan1"] {
            fs::write(
                sys.path().join(interface).join("statistics/tx_bytes"),
                "150",
            )
            .unwrap();
        }
        assert_eq!(collect(before_new_month + 1), [Ok(true), Ok(true)]);
        assert_eq!(collect(before_new_month + 2), [Ok(true), Ok(true)]);
        assert_eq!(collect(1704038400), [Ok(false), Ok(false)]);
        let observed = run(
            json!({"op":"report","scope":"group","id":1,"at":1704038399}),
            state.path(),
        )
        .unwrap();
        assert_eq!(observed["up"], 100);
    }

    fn configured() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        for scope in ["sim", "outlet", "group"] {
            for id in 1..=3 {
                let p = json!({"op":"configure","scope":scope,"id":id,"day":1,"offset_minutes":480,"soft":80,"hard":100});
                assert_eq!(run(p, d.path()).unwrap()["changed"], true);
            }
        }
        d
    }
    fn sample() -> Value {
        json!({"op":"sample","sim":1,"outlet":1,"group":1,"generation":1,"at":1704038400,"bits":32,"up":60,"down":20})
    }
    fn report() -> Value {
        json!({"op":"report","scope":"group","id":1,"at":1704038400})
    }
    #[test]
    fn exposure_rounds_up_and_handles_overflow() {
        let d = configured();
        let dir = d.path();
        run(sample(), dir).unwrap();
        let query = |rate: u64, reaction: u64| {
            run_at(
                json!({"op":"exposure","scope":"sim","id":1,"rate_bps":rate,"reaction_seconds":reaction}),
                dir,
                dir,
                dir,
                1704038401,
            )
        };
        let before = fs::read(dir.join("quota.json")).unwrap();
        let v = query(81, 1).unwrap();
        assert_eq!(v["additional_bytes_bound"], 21);
        assert_eq!(v["overshoot_bound"], 1);
        assert_eq!(query(1, 0).unwrap()["overshoot_bound"], 0);
        assert_eq!(
            query(u64::MAX, 7).unwrap()["additional_bytes_bound"],
            u64::MAX
        );
        for v in [query(u64::MAX, 8).unwrap(), query(1, u64::MAX).unwrap()] {
            assert_eq!(v["unknown_reason"], "overflow");
            assert!(v["overshoot_bound"].is_null());
        }
        assert!(query(0, 1).is_err());
        assert_eq!(before, fs::read(dir.join("quota.json")).unwrap());
    }
    #[test]
    fn exposure_does_not_bridge_periods_or_gaps() {
        let d = configured();
        let dir = d.path();
        let start = 1704038400;
        let query = |at, reaction: u64| {
            run_at(json!({"op":"exposure","scope":"group","id":1,"rate_bps":8,"reaction_seconds":reaction}), dir, dir, dir, at).unwrap()
        };
        let mut s = sample();
        s["at"] = json!(start - 1);
        run(s, dir).unwrap();
        assert_eq!(query(start - 1, 0)["overshoot_bound"], 0);
        assert_eq!(
            query(start - 1, 1)["unknown_reason"],
            "reaction_crosses_period"
        );
        assert_eq!(query(start, 0)["unknown_reason"], "unobserved");
        run(sample(), dir).unwrap();
        assert_eq!(query(start, 0)["unknown_reason"], "crossed_period");
        let path = dir.join("quota.json");
        let mut j = load(&path).unwrap();
        let mut baseline: Sample = serde_json::from_value({
            let mut s = sample();
            s.as_object_mut().unwrap().remove("op");
            s
        })
        .unwrap();
        baseline.device = Some([1; 4]);
        baseline.generation = 2;
        baseline.at = start + 1;
        j.events.push(Request::Sample(baseline));
        save(dir, &path, &j).unwrap();
        assert_eq!(query(start + 1, 1)["unknown_reason"], "coverage_gap");
        assert!(query(start + 1, 1)["overshoot_bound"].is_null());
    }
    #[test]
    fn group_exposure_waits_for_known_members_in_new_period() {
        let d = configured();
        let dir = d.path();
        let start = 1704038400;
        let mut other = sample();
        other["sim"] = json!(2);
        other["outlet"] = json!(2);
        other["at"] = json!(start - 1);
        run(other.clone(), dir).unwrap();
        run(sample(), dir).unwrap();
        let query = || {
            run_at(
                json!({"op":"exposure","scope":"group","id":1,"rate_bps":8,"reaction_seconds":0}),
                dir,
                dir,
                dir,
                start + 1,
            )
            .unwrap()
        };
        let missing = query();
        assert_eq!(missing["coverage_gap"], true);
        assert_eq!(missing["unknown_reason"], "coverage_gap");
        assert!(missing["overshoot_bound"].is_null());
        other["at"] = json!(start + 1);
        other["generation"] = json!(2);
        run(other, dir).unwrap();
        let complete = query();
        assert_eq!(complete["coverage_gap"], false);
        assert_eq!(complete["lag_seconds"], 1);
        assert_eq!(complete["overshoot_bound"], 61);
        let report = run(
            json!({"op":"report","scope":"group","id":1,"at":start+1}),
            dir,
        )
        .unwrap();
        assert_eq!(report["last_sample"], start + 1);
        assert_eq!(report["oldest_sample"], start);
        let report = run(
            json!({"op":"report","scope":"outlet","id":2,"at":start+1}),
            dir,
        )
        .unwrap();
        assert_eq!(report["oldest_sample"], report["last_sample"]);
    }

    #[test]
    fn statement_is_read_only_and_excludes_later_samples() {
        let d = configured();
        let dir = d.path();
        let mut s = sample();
        run(s.clone(), dir).unwrap();
        s["at"] = json!(1704038410);
        s["down"] = json!(40);
        run(s, dir).unwrap();
        let path = dir.join("quota.json");
        let before = fs::read(&path).unwrap();
        let mut q = json!({"op":"reconcile","sim":1,"period_start":1704038400,"at":1704038405,"billed_bytes":105});
        let v = run(q.clone(), dir).unwrap();
        assert_eq!(v["local_bytes"], 80);
        assert_eq!(v["lag_seconds"], 5);
        assert_eq!(v["difference_bytes"], 25);
        assert_eq!(v["higher"], "carrier");
        assert_eq!(v["carrier_at_limit"], true);
        assert_eq!(v["local_at_limit"], false);
        q["at"] = json!(1704038410);
        q["billed_bytes"] = json!(100);
        assert_eq!(run(q.clone(), dir).unwrap()["higher"], "equal");
        q["period_start"] = json!(1704038401);
        assert_eq!(run(q, dir).unwrap_err(), "billing period mismatch");
        assert_eq!(before, fs::read(path).unwrap());
    }
    #[test]
    fn replay_migration_and_group_limit() {
        let d = configured();
        let run = |v| super::run(v, d.path());
        let mut s = sample();
        assert_eq!(run(s.clone()).unwrap()["sim"], "warn");
        assert_eq!(run(s.clone()).unwrap()["changed"], false);
        s["outlet"] = json!(2);
        s["at"] = json!(1704038401);
        assert!(run(s.clone()).is_err());
        s["generation"] = json!(2);
        s["up"] = json!(0);
        let result = run(s).unwrap();
        assert_eq!(result["sim"], "exclude_new_flows");
        assert_eq!(result["outlet"], "allow");
        let mut other = sample();
        other["sim"] = json!(3);
        other["outlet"] = json!(3);
        assert_eq!(run(other).unwrap()["group"], "exclude_new_flows");
        assert_eq!(run(report()).unwrap()["down"], 60);
        assert!(run(sample()).is_err());
    }
    #[test]
    fn batch_is_atomic_and_reports_final_group() {
        let d = configured();
        let root = d.path();
        let boot = root.join("boot");
        fs::write(&boot, "1").unwrap();
        let mut lines = Vec::new();
        for id in 1..=3 {
            let interface = format!("usb{id}");
            let net = root.join(&interface);
            for sub in ["device", "statistics"] {
                fs::create_dir_all(net.join(sub)).unwrap();
            }
            for name in [
                "device/idVendor",
                "device/idProduct",
                "device/devnum",
                "statistics/tx_bytes",
                "statistics/rx_bytes",
                "ifindex",
            ] {
                fs::write(net.join(name), id.to_string()).unwrap();
            }
            lines.push(json!({"interface":interface,"sim":id,"outlet":id,"group":1}));
        }
        let collect = |lines: &[Value], at| {
            run_at(
                json!({"op":"collect_batch","lines":lines}),
                root,
                root,
                &boot,
                at,
            )
        };
        let t = 1704038400;
        assert!(collect(&[], t).is_err());
        std::os::unix::fs::symlink(root.join("usb1"), root.join("alias")).unwrap();
        let mut aliases = lines.clone();
        aliases[2]["interface"] = json!("alias");
        assert_eq!(
            collect(&aliases, t).unwrap_err(),
            "duplicate counter source"
        );
        assert_eq!(collect(&lines, t).unwrap()["changed"], true);
        assert_eq!(collect(&lines, t).unwrap()["changed"], false);
        let snapshot = || fs::read(root.join("quota.json")).unwrap();
        let old = snapshot();
        let mut pinned = lines.clone();
        for line in &mut pinned {
            line["expected_generation"] = json!(1);
        }
        fs::write(root.join("usb3/device/devnum"), "99").unwrap();
        assert_eq!(
            collect(&pinned, t + 1).unwrap_err(),
            "device generation changed"
        );
        assert_eq!(old, snapshot());
        fs::write(root.join("usb3/device/devnum"), "3").unwrap();
        for field in ["interface", "sim", "outlet", "group"] {
            let mut bad = lines.clone();
            bad[2][field] = if field == "group" {
                json!(2)
            } else {
                lines[0][field].clone()
            };
            assert!(collect(&bad, t + 1).is_err());
        }
        assert!(collect(&lines, t - 1).is_err());
        for id in 1..=3 {
            fs::write(
                root.join(format!("usb{id}/statistics/tx_bytes")),
                (40 + id).to_string(),
            )
            .unwrap();
        }
        assert!(collect(&lines, t).is_err());
        fs::write(root.join("usb3/statistics/rx_bytes"), "bad").unwrap();
        assert!(collect(&lines, t + 1).is_err());
        assert_eq!(snapshot(), old);
        fs::write(root.join("usb3/statistics/rx_bytes"), "3").unwrap();
        let out = collect(&lines, t + 1).unwrap();
        for i in 0..3 {
            assert_eq!(out["lines"][i]["group"], "exclude_new_flows");
            assert_eq!(out["lines"][i]["effective_bytes"], 0);
        }
        let journal = load(&root.join("quota.json")).unwrap();
        assert_eq!(
            journal.effective.values().copied().collect::<Vec<_>>(),
            [100, 100, 100, 0, 0, 0]
        );
    }
    #[test]
    fn displaced_binding_releases_device_without_resetting_usage() {
        let d = configured();
        let root = d.path();
        let boot = root.join("boot");
        fs::write(&boot, "1").unwrap();
        for id in 1..=2 {
            let net = root.join(format!("usb{id}"));
            fs::create_dir_all(net.join("device")).unwrap();
            fs::create_dir_all(net.join("statistics")).unwrap();
            for field in [
                "device/idVendor",
                "device/idProduct",
                "device/devnum",
                "ifindex",
                "statistics/rx_bytes",
            ] {
                fs::write(net.join(field), id.to_string()).unwrap();
            }
        }
        let collect = |dev: u32, sim: u32, outlet: u32, tx: u64, offset: i64| {
            fs::write(
                root.join(format!("usb{dev}/statistics/tx_bytes")),
                tx.to_string(),
            )
            .unwrap();
            run_at(
                json!({"op":"collect","interface":format!("usb{dev}"),"sim":sim,"outlet":outlet,"group":1}),
                root,
                root,
                &boot,
                1704038400 + offset,
            )
        };
        collect(1, 1, 1, 1000, 0).unwrap();
        collect(1, 1, 1, 1100, 1).unwrap();
        assert_eq!(
            collect(1, 2, 1, 1100, 2).unwrap_err(),
            "interface already bound"
        );
        let path = root.join("quota.json");
        let before = fs::read(&path).unwrap();
        fs::write(root.join("usb2/statistics/tx_bytes"), "9000").unwrap();
        let mut lines = [
            json!({"interface":"usb2","sim":1,"outlet":2,"group":1}),
            json!({"interface":"usb1","sim":2,"outlet":1,"group":1}),
        ];
        for _ in 0..2 {
            let batch = json!({"op":"collect_batch","lines":lines});
            assert_eq!(
                run_at(batch, root, root, &boot, 1704038402).unwrap_err(),
                "interface already bound"
            );
            assert_eq!(fs::read(&path).unwrap(), before);
            lines.reverse();
        }
        let moved = collect(2, 1, 2, 9000, 2).unwrap();
        assert_eq!(moved["sim"], "exclude_new_flows");
        assert_eq!(moved["generation"], 2);
        let reused = collect(1, 2, 1, 1200, 3).unwrap();
        assert_eq!(reused["generation"], 2);
        assert_eq!(reused["outlet"], "exclude_new_flows");
        assert_eq!(reused["sim"], "allow");
        collect(1, 2, 1, 1207, 4).unwrap();
        collect(2, 1, 2, 9011, 5).unwrap();
        for (scope, id, bytes) in [
            ("sim", 1, 111),
            ("sim", 2, 7),
            ("outlet", 1, 107),
            ("outlet", 2, 11),
            ("group", 1, 118),
        ] {
            let report = run(
                json!({"op":"report","scope":scope,"id":id,"at":1704038405}),
                root,
            )
            .unwrap();
            assert_eq!(report["up"], bytes);
            assert_eq!(report["down"], 0);
        }
    }
    #[test]
    fn usb_replay_keeps_totals_across_resets() {
        check_resets("usb0", "device/devnum");
    }
    #[test]
    fn wired_replay_keeps_totals_across_resets() {
        check_resets("eth0", "ifindex");
        check_resets("eth0", "boot");
    }
    fn check_resets(interface: &str, identity_field: &str) {
        let d = configured();
        let root = d.path();
        let net = root.join(interface);
        if identity_field == "device/devnum" {
            fs::create_dir_all(net.join("device")).unwrap();
            for name in ["device/idVendor", "device/idProduct"] {
                fs::write(net.join(name), "1").unwrap();
            }
        }
        fs::create_dir_all(net.join("statistics")).unwrap();
        for name in ["statistics/rx_bytes", "ifindex", "boot"] {
            fs::write(net.join(name), "1").unwrap();
        }
        let path = root.join("quota.json");
        let mut journal = load(&path).unwrap();
        for (i, (dev, tx, generation, total)) in [
            (1, 1000, 1, 0),
            (1, 1020, 1, 20),
            (1, 4, 2, 20),
            (2, 999, 3, 20),
            (2, 1001, 3, 22),
        ]
        .into_iter()
        .enumerate()
        {
            let at = 1704038400 + i as i64;
            fs::write(net.join(identity_field), format!("{dev}")).unwrap();
            fs::write(net.join("statistics/tx_bytes"), format!("{tx}")).unwrap();
            let c = Collect {
                expected_generation: None,
                interface: interface.into(),
                sim: 1,
                outlet: 1,
                group: 1,
            };
            let s = counters(c, root, &net.join("boot"), at, &replay(&journal).unwrap()).unwrap();
            assert_eq!(s.generation, generation);
            journal.events.push(Request::Sample(s));
            save(root, &path, &journal).unwrap();
            let result = run(json!({"op":"report","scope":"group","id":1,"at":at}), root).unwrap();
            assert_eq!(result["up"], total);
            assert_eq!(result["coverage_gap"], true);
        }
    }
    #[test]
    fn mixed_offsets_keep_independent_period_totals() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path();
        // Midnight on 2024-01-01 in UTC+08:00, UTC and UTC-05:30.
        let bounds = [
            ("sim", 480, 1704038400),
            ("group", 0, 1704067200),
            ("outlet", -330, 1704087000),
        ];
        for (scope, offset_minutes, _) in bounds {
            run(
                json!({"op":"configure","scope":scope,"id":1,"day":1,
                "offset_minutes":offset_minutes,"soft":25,"hard":40}),
                dir,
            )
            .unwrap();
        }
        for (i, at) in [bounds[0].2 - 1, bounds[0].2, bounds[1].2, bounds[2].2]
            .into_iter()
            .enumerate()
        {
            let mut s = sample();
            s["at"] = json!(at);
            s["up"] = json!((i + 1) * 10);
            s["down"] = json!((i + 1) * 5);
            run(s, dir).unwrap();
        }
        for (i, (scope, offset, boundary)) in bounds.into_iter().enumerate() {
            let query = |at| run(json!({"op":"report","scope":scope,"id":1,"at":at}), dir).unwrap();
            let old = query(boundary - 1);
            let new = query(boundary);
            assert_eq!(old["period_start"], boundary - 31 * 86400);
            assert_eq!(new["period_start"], boundary);
            assert_eq!(new["offset_minutes"], offset);
            assert_eq!(old["crossed_period"], false);
            assert_eq!(new["crossed_period"], true);
            assert_eq!(old["up"], (i + 1) * 10);
            assert_eq!(old["down"], (i + 1) * 5);
            assert_eq!(new["up"], (3 - i) * 10);
            assert_eq!(new["down"], (3 - i) * 5);
            assert_eq!(new["action"], ["exclude_new_flows", "warn", "allow"][i]);
        }
    }

    #[test]
    fn month_boundary_and_wrap() {
        let d = configured();
        let mut s = sample();
        s["at"] = json!(1704038399);
        s["up"] = json!(u32::MAX);
        run(s, d.path()).unwrap();
        run(sample(), d.path()).unwrap();
        let v = run(report(), d.path()).unwrap();
        assert_eq!(v["up"], 61);
        assert_eq!(v["down"], 0);
        assert_eq!(v["crossed_period"], true);
        assert_eq!(v["period_start"], 1704038400);
    }
    #[test]
    fn rejects_unknown_overflow_and_corruption() {
        let d = configured();
        let mut s = sample();
        s["secret"] = json!("private");
        assert_eq!(run(s, d.path()).unwrap_err(), BAD);
        let mut s = sample();
        s["bits"] = json!(64);
        s["up"] = json!(u64::MAX);
        assert!(run(s, d.path()).is_err());
        assert!(run(report(), d.path()).is_err());
        let path = d.path().join("quota.json");
        fs::write(&path, b"broken").unwrap();
        assert_eq!(run(sample(), d.path()).unwrap_err(), CORRUPT);
        assert_eq!(fs::read(path).unwrap(), b"broken");
    }
}
