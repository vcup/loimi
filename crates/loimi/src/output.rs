//! Terminal projections of the CLI payloads. Only include public fields deliberately.
//! In particular, never fall back to printing a whole object or a server-supplied command.
use loimi::cli::{
    Command, ConfigAction, InterfaceAction, LanAction, ProxyAction, QuotaAction,
    SubscriptionAction, WanAction,
};
use serde_json::Value;
use unicode_width::UnicodeWidthStr;

const DETAILS: &str = "Use --output json for the full response.";

// A feed name, a DHCP hostname or a diagnostic can contain terminal controls.
fn display(s: &str) -> String {
    // Treat URL credentials, authorization headers and inline assignments as private.
    let lower = s.to_ascii_lowercase();
    if lower.contains("://")
        || lower.split_whitespace().any(|word| word == "bearer")
        || ["authorization", "token", "password", "secret"]
            .iter()
            .any(|key| {
                lower.match_indices(key).any(|(i, _)| {
                    lower[i + key.len()..]
                        .trim_start_matches([' ', '\t', '"', '\''])
                        .starts_with([':', '='])
                })
            })
    {
        return "[redacted]".into();
    }
    // Preserve names and paths literally except for invisible/control characters.
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\'' | '"' | '\\' => out.push(c),
            _ => out.extend(c.escape_debug()),
        }
    }
    out
}

fn scalar(v: &Value) -> String {
    match v {
        Value::String(s) => display(s),
        Value::Bool(true) => "yes".into(),
        Value::Bool(false) => "no".into(),
        Value::Number(n) => n.to_string(),
        _ => "-".into(),
    }
}

fn fields<const N: usize>(v: &Value, keys: [&str; N]) -> [String; N] {
    keys.map(|key| scalar(&v[key]))
}

fn list(v: &Value, item: fn(&Value) -> String) -> String {
    match v.as_array().map(Vec::as_slice) {
        Some([]) => "none".into(),
        Some(values) => values.iter().map(item).collect::<Vec<_>>().join(", "),
        None => "-".into(),
    }
}

fn table<const N: usize>(
    v: &Value,
    empty: &str,
    header: [&str; N],
    row: impl Fn(&Value) -> [String; N],
) -> String {
    let Some(rows) = v.as_array() else {
        return format!("List unavailable. {DETAILS}");
    };
    if rows.is_empty() {
        return empty.into();
    }
    let mut lines = vec![header.map(str::to_owned)];
    lines.extend(rows.iter().map(row));
    // A single long name must not pad every other row by the same amount.
    let mut widths = [0; N];
    for line in &lines {
        for (width, field) in widths.iter_mut().zip(line) {
            *width = (*width).max(field.width()).min(24);
        }
    }
    let mut out = String::new();
    for line in lines {
        if !out.is_empty() {
            out.push('\n');
        }
        for (i, field) in line.iter().enumerate() {
            out.push_str(field);
            if i + 1 < N {
                out.extend(std::iter::repeat_n(
                    ' ',
                    2 + widths[i].saturating_sub(field.width()),
                ));
            }
        }
    }
    out
}

pub fn text(command: &Command, v: &Value) -> String {
    match command {
        Command::Status => status(v),
        Command::Config(ConfigAction::Init) => {
            let [state, path, listen] = fields(v, ["status", "path", "listen"]);
            format!(
                "Config {state}  {path}\nManagement address  {listen}\nNext: loimi config check (use the same --config path)"
            )
        }
        Command::Config(ConfigAction::Check) => {
            let [state, listen, lan] = fields(v, ["status", "listen", "lan_enabled"]);
            let mut lines = vec![format!(
                "Config {state}\nManagement address  {listen}\nLAN enabled         {lan}"
            )];
            if let Some(warnings) = v["warnings"].as_array()
                && !warnings.is_empty()
            {
                lines.push(format!("Warnings: {}", warnings.len()));
                for warning in warnings {
                    lines.push(format!(
                        "  [{}] {}",
                        scalar(&warning["code"]),
                        scalar(&warning["message"])
                    ));
                }
            }
            lines.join("\n")
        }
        Command::Dns(_) => {
            let [name, kind, outcome, source, ms] = fields(
                v,
                ["name", "record_type", "outcome", "upstream", "elapsed_ms"],
            );
            let answers = table(&v["answers"], "No answers.", ["ADDRESS", "TTL (s)"], |a| {
                fields(a, ["address", "ttl"])
            });
            format!("{name}  {kind}  {outcome}  via {source}  {ms} ms\n{answers}")
        }
        Command::Interface(action) => interface(action, v),
        Command::Lan(action) => lan(action, v),
        Command::Wan(action) => wan(action, v),
        Command::Proxy(action) => proxy(action, v),
        Command::Quota(args) => quota(&args.action, v),
        Command::Maintenance(_) => maintenance(v),
        Command::Admin(args) => loimi::cli::admin::text(&args.action, v),
        Command::Quickstart | Command::Serve { .. } | Command::Completion { .. } => DETAILS.into(),
    }
}

fn status(v: &Value) -> String {
    let [version, uptime, captured] = fields(v, ["version", "uptime_seconds", "captured_at"]);
    let [up, total] = fields(&v["network"], ["up_count", "interface_count"]);
    let dns = list(&v["dns"]["upstreams"], scalar);
    let components = table(
        &v["components"],
        "No components reported.",
        ["SERVICE", "STATE", "REASON"],
        |c| fields(c, ["name", "state", "reason"]),
    );
    format!(
        "Loimi {version}  uptime {uptime}s  {captured}\nInterfaces  {up}/{total} links up\nDNS upstreams  {dns}\n\n{components}"
    )
}

fn cidr(v: &Value) -> String {
    let [address, prefix] = fields(v, ["address", "prefixlen"]);
    format!("{address}/{prefix}")
}

fn interface(action: &InterfaceAction, v: &Value) -> String {
    match action {
        InterfaceAction::List => table(
            &v["interfaces"],
            "No interfaces.",
            ["ID", "NAME", "LINK", "MTU", "ADDRESSES"],
            |item| {
                let [id, name, link, mtu] = fields(item, ["id", "name", "link_state", "mtu"]);
                [id, name, link, mtu, list(&item["addresses"], cidr)]
            },
        ),
        InterfaceAction::Get { .. } | InterfaceAction::Set(_) => {
            let [id, name, revision] = fields(v, ["interface_id", "name", "config_revision"]);
            let management = scalar(&v["management_binding"]["carries_management"]);
            let mut lines = vec![format!(
                "{id} ({name})  revision {revision}  carries management: {management}"
            )];
            for key in ["desired", "effective", "applied", "actual"] {
                let state = &v[key];
                let admin = scalar(&state["admin_state"]);
                let addresses = list(&state["addresses"], cidr);
                lines.push(format!("{key:<10} admin {admin:<8} {addresses}"));
            }
            if let Some(reason) = v["applied_unavailable_reason"].as_str() {
                lines.push(format!("Applied state unavailable: {}", display(reason)));
            }
            for key in ["active_operation", "last_operation"] {
                if v[key].is_object() {
                    let [id, phase] = fields(&v[key], ["id", "phase"]);
                    lines.push(format!("{}  {id}  {phase}", key.replace('_', " ")));
                }
            }
            lines.join("\n")
        }
        InterfaceAction::Plan(_) => {
            let [plan, id, revision] = fields(v, ["plan_id", "interface_id", "expected_revision"]);
            let mut change = scalar(&v["change"]["action"]);
            if change == "ipv4_replace" && v["change"]["ipv4"].is_null() {
                change.push_str(" (remove)");
            }
            for key in ["replace_target", "ipv4"] {
                if v["change"][key].is_object() {
                    change.push_str(&format!("  {key}: {}", cidr(&v["change"][key])));
                }
            }
            let expires = scalar(&v["validity"]["expires_at"]);
            let risk = scalar(&v["impact"]["management_loss_risk"]);
            let [blocked, reason] = fields(&v["self_lock"], ["blocked", "reason"]);
            let warnings = list(&v["warnings"], scalar);
            let steps = table(&v["steps"], "No steps.", ["IRREVERSIBLE", "STEP"], |s| {
                fields(s, ["irreversible", "title"])
            });
            format!(
                "Plan {plan}  {id}  {change}\nExpected revision  {revision}  expires {expires}\nManagement loss risk: {risk}\nBlocked: {blocked} ({reason})\nWarnings: {warnings}\n{steps}"
            )
        }
        InterfaceAction::Apply(_) | InterfaceAction::Operation { .. } => operation(v),
        InterfaceAction::Reconcile(_) => {
            let mut lines = vec![];
            if let Some(operations) = v["operations"].as_array() {
                lines.push(format!("Operations: {}", operations.len()));
                lines.extend(operations.iter().map(operation));
            }
            lines.push(table(
                &v["failures"],
                "No failures reported separately.",
                ["INTERFACE", "FAILED STAGE", "KIND"],
                |failure| {
                    let [stage, kind] = fields(&failure["error"], ["stage", "kind"]);
                    [scalar(&failure["interface_id"]), stage, kind]
                },
            ));
            lines.join("\n")
        }
    }
}

fn operation(v: &Value) -> String {
    let [id, phase, action] = fields(v, ["id", "phase", "action"]);
    let target = scalar(&v["target"]["id"]);
    let [persisted, applied] = fields(&v["revisions"], ["persisted", "applied"]);
    let mut result = format!(
        "Operation {id}  {target}  {action}  phase: {phase}\nRevisions  persisted: {persisted}  applied: {applied}"
    );
    if v["error"].is_object() {
        let [stage, kind, outcome] = fields(&v["error"], ["stage", "kind", "outcome"]);
        result.push_str(&format!("\nError  {stage}  {kind}  {outcome}"));
    }
    if v["phase"] != "applied" {
        let allowed = list(&v["recovery"]["allowed_actions"], scalar);
        result.push_str(&format!("\nRecovery actions: {allowed}"));
    }
    result
}

fn lease_summary(opened: &Value, summary: &Value) -> String {
    let capacity = scalar(&summary["capacity"]);
    // A closed book has placeholder counts. Its capacity is still meaningful.
    match opened.as_bool() {
        Some(true) => {
            let [bound, offered, quarantined, free] =
                fields(summary, ["bound", "offered", "quarantined", "free"]);
            format!(
                "Lease book open  capacity {capacity}  bound {bound}  offered {offered}  quarantined {quarantined}  free {free}"
            )
        }
        Some(false) => format!("Lease book closed  configured capacity {capacity}"),
        None => "Lease book state unknown".into(),
    }
}

fn lan(action: &LanAction, v: &Value) -> String {
    if matches!(action, LanAction::Leases) {
        if v["enabled"] == false {
            return "LAN disabled. Lease book closed.".into();
        }
        let summary = lease_summary(&v["opened"], &v["summary"]);
        if v["opened"] != true {
            return summary;
        }
        let rows = table(
            &v["leases"],
            "No leases.",
            ["ADDRESS", "CLIENT", "STATE", "LEFT (s)", "HOSTNAME"],
            |lease| {
                let keys = [
                    "address",
                    "client",
                    "state",
                    "seconds_remaining",
                    "hostname",
                ];
                fields(lease, keys)
            },
        );
        return format!("{summary}\n{rows}");
    }
    let config = matches!(action, LanAction::Config);
    let state = scalar(&v["state"]);
    let mut lines = vec![if config {
        format!("LAN config  {state}")
    } else {
        format!("LAN  {state}  {}", scalar(&v["reason"]))
    }];
    let plan = &v["plan"];
    if plan.is_object() {
        let [interface, gateway, prefix] = fields(plan, ["interface", "gateway", "prefixlen"]);
        let [start, end] = fields(plan, ["pool_start", "pool_end"]);
        let [listen, masquerade] = fields(plan, ["dns_listen", "masquerade"]);
        let dns = list(&plan["dns_upstreams"], scalar);
        lines.push(format!("Plan  {interface}  {gateway}/{prefix}  masquerade: {masquerade}\nDHCP pool  {start} - {end}\nDNS  {listen}  upstreams: {dns}"));
    }
    if v["nat"].is_object() {
        let [nat, reason, owned, strict] = fields(
            &v["nat"],
            ["state", "reason", "owned", "source_validation_strict"],
        );
        lines.push(format!(
            "NAT  {nat}  {reason}  owned: {owned}  strict source validation: {strict}"
        ));
    }
    if !config && v["reason"] != "lan_disabled" {
        lines.push(lease_summary(&v["book_opened"], &v["leases"]));
    }
    lines.join("\n")
}

fn observation(v: &Value) -> String {
    let [interface, reason, admin, carrier] =
        fields(v, ["interface", "reason", "admin_up", "carrier"]);
    let address = if v["expected_address"].is_string() {
        let [addr, gw, matches, route] = fields(
            v,
            [
                "expected_address",
                "expected_gateway",
                "address_matches",
                "main_default_matches",
            ],
        );
        let foreign = v.get("foreign_defaults").and_then(Value::as_u64);
        let foreign = foreign
            .map(|n| format!("  foreign defaults: {n}"))
            .unwrap_or_default();
        format!(
            "expected {addr} via {gw}  address matches: {matches}  route matches: {route}{foreign}"
        )
    } else {
        let [mode, addr, gw] = fields(v, ["mode", "address", "gateway"]);
        format!("{mode}  address {addr}  gateway {gw}")
    };
    format!("{interface}  {reason}  admin up: {admin}  carrier: {carrier}\n  {address}")
}

fn wan(action: &WanAction, v: &Value) -> String {
    if matches!(action, WanAction::Inspect) {
        let mut lines = vec!["Local WAN observation  (daemon selection unknown)".to_string()];
        if let Some(links) = v["uplinks"].as_array() {
            for link in links {
                let [id, interface, error] = fields(link, ["id", "interface", "error"]);
                if link["observation"].is_object() {
                    lines.push(format!("{id}  {}", observation(&link["observation"])));
                } else {
                    lines.push(format!(
                        "{id}  {interface}  observation unavailable: {error}"
                    ));
                }
            }
        } else {
            lines.push(observation(v));
        }
        return lines.join("\n");
    }
    let [restart, read_only] = fields(v, ["restart_required", "read_only"]);
    let mut lines = vec![format!(
        "WAN  restart required: {restart}  read only: {read_only}"
    )];
    if v["active_uplink_ids"].is_array() {
        let selected = list(&v["active_uplink_ids"], scalar);
        lines.push(format!(
            "Selected: {selected}  offline: {}",
            scalar(&v["offline"])
        ));
        lines.push(table(
            &v["uplink_status"],
            "No uplink status.",
            ["UPLINK", "SELECTED", "REASON"],
            |s| fields(s, ["id", "selected", "reason"]),
        ));
    }
    for (label, single, multiple) in [
        ("Active", "active", "active_uplinks"),
        ("Desired", "config", "uplinks"),
    ] {
        if let Some(links) = v[multiple].as_array()
            && !links.is_empty()
        {
            for link in links {
                let [id, priority] = fields(link, ["id", "priority"]);
                lines.push(format!(
                    "{label}  {id}  priority {priority}  {}",
                    wan_config(&link["wan"])
                ));
            }
        } else if v[single].is_object() {
            lines.push(format!("{label}  {}", wan_config(&v[single])));
        } else if v.get(single) == Some(&Value::Null)
            && v[multiple].as_array().is_some_and(Vec::is_empty)
        {
            lines.push(format!("{label}  none"));
        }
    }
    if v["observation"].is_object() {
        lines.push(format!("Observed  {}", observation(&v["observation"])));
    }
    lines.join("\n")
}

fn wan_config(v: &Value) -> String {
    let [interface, mode, address, gateway, ipv6] =
        fields(v, ["interface", "mode", "address", "gateway", "ipv6"]);
    let mut out =
        format!("{interface}  {mode}  address {address}  gateway {gateway}  IPv6: {ipv6}");
    // PPPoE names the physical device and account; the password is write-only
    // and never part of any API readback.
    if mode == "pppoe" {
        let [device, username] = fields(v, ["device", "username"]);
        out.push_str(&format!("  device {device}  username {username}"));
    }
    out
}

fn proxy(action: &ProxyAction, v: &Value) -> String {
    if v["running"] == false {
        if let Some(unavailable) = v.get("unavailable").filter(|u| u.is_object()) {
            let [reason, error] = fields(unavailable, ["reason", "error"]);
            return format!("Proxy  unavailable: {reason}  {error}");
        }
        // When the runtime is absent, all session / probe counters are placeholders.
        return "Proxy  running: no".into();
    }
    let [running, generation] = fields(v, ["running", "generation"]);
    match action {
        ProxyAction::Status | ProxyAction::Pause | ProxyAction::Resume | ProxyAction::Reload => {
            let [paused, nodes, tcp, udp] =
                fields(v, ["paused", "nodes", "tcp_sessions", "udp_sessions"]);
            let [success, failure, no_alive] =
                fields(v, ["probe_success", "probe_failure", "no_alive"]);
            let feeds = table(
                &v["subscriptions"],
                "No runtime subscriptions.",
                ["SUBSCRIPTION", "STATE", "NODES", "BLOCKED", "LAST ERROR"],
                |f| {
                    let keys = ["name", "state", "nodes", "account_blocked", "last_error"];
                    fields(f, keys)
                },
            );
            format!(
                "Proxy  running: {running}  paused: {paused}  generation {generation}\nNodes {nodes}  sessions: {tcp} TCP, {udp} UDP\nProbes  success {success}  failure {failure}\nRejected for lack of live nodes: {no_alive}\n{feeds}"
            )
        }
        ProxyAction::Diagnostics => {
            let [hits, misses] = fields(&v["endpoint_cache"], ["hits", "misses"]);
            let evicted = scalar(&v["decisions_evicted"]);
            let rows = table(
                &v["recent_decisions"],
                "No recent decisions.",
                ["SEQ", "NETWORK", "ACTION", "RESULT", "REASON"],
                |d| fields(d, ["sequence", "network", "action", "result", "reason"]),
            );
            format!(
                "Proxy  running: {running}  generation {generation}\nEndpoint cache  hits {hits}  misses {misses}\nRecent decisions  evicted {evicted}\n{rows}"
            )
        }
        ProxyAction::Check { name, .. } => {
            let [network, ok] = fields(v, ["network", "ok"]);
            format!("{}  {network}  check passed: {ok}", display(name))
        }
        ProxyAction::Group(_) => {
            let Some(groups) = v["groups"].as_array() else {
                return DETAILS.into();
            };
            if groups.is_empty() {
                return "No proxy groups.".into();
            }
            groups.iter().map(|g| {
                let [sub, group, selected, rev, manual, invalid] = fields(g, ["subscription", "group", "selected", "revision", "override", "invalid"]);
                let members = list(&g["members"], scalar);
                format!("{sub} / {group}  revision {rev}\n  Selected: {selected}  override: {manual}  invalid selection: {invalid}\n  Members: {members}")
            }).collect::<Vec<_>>().join("\n")
        }
        ProxyAction::Subscription(SubscriptionAction::Refresh { name }) => {
            format!(
                "Refresh {}  {}\nCheck progress with loimi proxy status.",
                display(name),
                scalar(&v["status"])
            )
        }
        ProxyAction::Subscription(action) => {
            let revision = scalar(&v["revision"]);
            let names = list(&v["subscriptions"], scalar);
            let mut result =
                format!("Config revision  {revision}\nConfigured subscriptions: {names}");
            if !matches!(action, SubscriptionAction::List) {
                result.push_str("\nUse loimi proxy reload to activate the change.");
            }
            result
        }
    }
}

fn timestamp(v: &Value) -> String {
    v.as_i64()
        .and_then(|t| time::OffsetDateTime::from_unix_timestamp(t).ok())
        .and_then(|t| {
            t.format(&time::format_description::well_known::Rfc3339)
                .ok()
        })
        .unwrap_or_else(|| scalar(v))
}

fn quota(action: &QuotaAction, v: &Value) -> String {
    match action {
        QuotaAction::List => {
            let columns = [
                "SCOPE", "ID", "ACTION", "UP (B)", "DOWN (B)", "SOFT (B)", "HARD (B)", "GAP",
            ];
            let keys = [
                "scope",
                "id",
                "action",
                "up",
                "down",
                "soft",
                "hard",
                "coverage_gap",
            ];
            let rows = table(
                &v["rows"],
                "No quotas. See loimi quota add --help.",
                columns,
                |row| fields(row, keys),
            );
            if v["rows"].as_array().is_none_or(Vec::is_empty) {
                return rows;
            }
            format!(
                "Quota estimates at {}\n{rows}\nScopes may overlap. Do not sum the rows.",
                timestamp(&v["at"])
            )
        }
        QuotaAction::Add {
            scope,
            id,
            soft,
            hard,
            day,
            offset_minutes,
        } => {
            let result = match v["changed"].as_bool() {
                Some(true) => "added",
                Some(false) => "unchanged",
                None => "change unknown",
            };
            format!(
                "Quota {scope} {id}  {result}\nSoft {soft} B  hard {hard} B  billing day {day}  UTC offset {offset_minutes:+} min\nReview with loimi quota list."
            )
        }
        QuotaAction::Collect {
            interface,
            sim,
            outlet,
            group,
            ..
        } => {
            let at = timestamp(&v["at"]);
            let [generation, remaining] = fields(v, ["generation", "effective_bytes"]);
            let [gap, changed] = fields(v, ["coverage_gap", "changed"]);
            format!(
                "{}  SIM {sim}  outlet {outlet}  group {group}\nSample {at}  generation {generation}  changed: {changed}\nLowest estimated balance: {remaining} B  outlet coverage gap: {gap}",
                display(interface)
            )
        }
        QuotaAction::Show { scope, id, .. } => {
            let [action, up, down, soft, hard] =
                fields(v, ["action", "up", "down", "soft", "hard"]);
            let [period, offset] = fields(v, ["period_start", "offset_minutes"]);
            let last = timestamp(&v["last_sample"]);
            let oldest = timestamp(&v["oldest_sample"]);
            let [gap, crossed] = fields(v, ["coverage_gap", "crossed_period"]);
            format!(
                "Quota {scope} {id}  {action}\nLocal estimate  up {up} B  down {down} B  soft {soft} B  hard {hard} B\nPeriod start {period}  UTC offset {offset} min\nLatest sample {last}  oldest sample {oldest}\nCoverage gap: {gap}  crossed period: {crossed}"
            )
        }
        QuotaAction::Exposure { scope, id, .. } => {
            let at = timestamp(&v["at"]);
            let hard = scalar(&v["hard"]);
            let usage = match (v["local_bytes"].as_u64(), v["lag_seconds"].as_u64()) {
                (Some(local), Some(lag)) => format!("Local estimate {local} B  sample lag {lag}s"),
                _ if v["unknown_reason"] == "unobserved" => {
                    "No samples for this billing period.".into()
                }
                _ => "Usage unavailable.".into(),
            };
            let [rate, reaction] = fields(v, ["rate_bps", "reaction_seconds"]);
            let bound = if !v["overshoot_bound"].is_u64() || !v["unknown_reason"].is_null() {
                format!("Overshoot bound unknown: {}", scalar(&v["unknown_reason"]))
            } else {
                let [additional, over] = fields(v, ["additional_bytes_bound", "overshoot_bound"]);
                format!("Upper bounds  additional {additional} B  overshoot {over} B")
            };
            format!(
                "Quota {scope} {id} at {at}  hard {hard} B\n{usage}\n{bound}\nAssumes at most {rate} bit/s in total and all traffic stops within {reaction}s."
            )
        }
        QuotaAction::Reconcile { .. } => {
            let [sim, period, at, lag] = fields(v, ["sim", "period_start", "at", "lag_seconds"]);
            let [local, billed, difference, higher] = fields(
                v,
                ["local_bytes", "billed_bytes", "difference_bytes", "higher"],
            );
            let [local_limit, carrier_limit] = fields(v, ["local_at_limit", "carrier_at_limit"]);
            let [gap, crossed] = fields(v, ["coverage_gap", "crossed_period"]);
            format!(
                "SIM {sim}  period start {period}  cutoff {at}  sample lag {lag}s\nLocal estimate {local} B  at limit: {local_limit}\nCarrier bill   {billed} B  at limit: {carrier_limit}\nDifference {difference} B  higher: {higher}\nCoverage gap: {gap}  crossed period: {crossed}"
            )
        }
    }
}

fn maintenance(v: &Value) -> String {
    let rows = table(
        &v["windows"],
        "No maintenance windows.",
        ["ID", "LINE", "PHASE", "CENTS", "UPDATED", "ADDRESS"],
        |row| {
            let [id, line, phase, cents, address] =
                fields(row, ["id", "line", "phase", "cost_cents", "address"]);
            [id, line, phase, cents, timestamp(&row["at"]), address]
        },
    );
    let Some(windows) = v["windows"].as_array() else {
        return rows;
    };
    let [timeout, limit, budget] = fields(
        v,
        [
            "timeout_seconds",
            "per_line_hourly_limit",
            "hourly_budget_cents",
        ],
    );
    let impact = scalar(&v["impact"]);
    let mut result = format!(
        "Manual maintenance  {timeout}s from request\nHourly limits: {limit} per line, {budget} cents total\n{rows}"
    );
    if windows
        .iter()
        .any(|w| matches!(w["phase"].as_str(), Some("requested" | "confirmed")))
    {
        result.push_str(&format!(
            "\nImpact: {impact}. Loimi does not perform the work."
        ));
    }
    if let [window] = windows.as_slice()
        && let Some(id) = window["id"].as_u64()
    {
        if window["phase"] != "requested" && window["requested_at"].is_number() {
            result.push_str(&format!(
                "\nRequested {}",
                timestamp(&window["requested_at"])
            ));
        }
        match window["phase"].as_str() {
            Some("requested") => result.push_str(&format!(
                "\nReview before confirming: loimi maintenance confirm {id} --help"
            )),
            Some("confirmed") => result.push_str(&format!(
                "\nAfter the work, record its outcome: loimi maintenance complete {id} --help"
            )),
            _ => {}
        }
    }
    result
}

pub fn error(envelope: &Value) -> String {
    let [status, stage, message] = fields(envelope, ["status", "stage", "error"]);
    let kind = envelope["kind"].as_str().unwrap_or_default();
    let label = if kind.is_empty() {
        stage.clone()
    } else {
        format!("{stage}/{}", display(kind))
    };
    let mut lines = vec![format!("error: {status} [{label}] {message}")];
    if envelope["retry"] == "query_status_first" {
        lines.push(format!(
            "Check loimi lan status first ({}).",
            scalar(&envelope["status_path"])
        ));
    }
    if let Some(action) = envelope["operator_action"].as_str() {
        let note = scalar(&envelope["operator_action_note"]);
        lines.push(format!("{}: {note}", display(action)));
    } else if kind == "operation_needs_recovery" {
        let [id, phase] = fields(envelope, ["operation_id", "phase"]);
        // Only embed the gateway-generated ID format in a copyable command.
        let arg = match id.strip_prefix("op-") {
            Some(s) if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit() || b == b'-') => &id,
            _ => "<ID>",
        };
        lines.push(format!("Operation {id}  phase: {phase}\nInspect with loimi interface operation --id {arg} before reconciling."));
    } else {
        let tip = match (stage.as_str(), kind) {
            ("config_read", _) => {
                "Check --config and file permissions. Create a new configuration with loimi config init."
            }
            ("config_init", _) => {
                "Use an unused path in a directory you own, with no group or other write access."
            }
            (s, _) if s.starts_with("config_") => {
                "Review the KDL configuration, then run loimi config check."
            }
            ("client_http" | "client_json" | "listen", _) => {
                "Check the service and the management address shown by loimi config check."
            }
            ("client_status", _) if message.starts_with("HTTP 401:") => {
                "Check that --config points to the configuration used by the service."
            }
            ("subscription_config", _) => match message.as_str() {
                "missing proxy block" => "Use --config with a KDL file that defines a proxy block.",
                "configuration revision changed" | "invalid subscription change" => {
                    "Check names and the new revision with loimi proxy subscription list."
                }
                _ => "Check --config, file permissions and loimi config check.",
            },
            ("proxy_select", _) => "Check members and revisions with loimi proxy group list.",
            (s, _) if s.starts_with("proxy_") => {
                "Inspect loimi proxy status and loimi proxy diagnostics."
            }
            (_, "self_lock") => {
                "Use an independent management connection before changing this interface."
            }
            (
                _,
                "revision_conflict" | "plan_expired" | "plan_not_found" | "precondition_failed",
            ) => "Read loimi interface get <ID> and review a new plan before applying changes.",
            (_, "idempotency_conflict" | "ack_unknown" | "observe_unknown") => {
                "Inspect loimi interface operation --idempotency-key <KEY> before making another change."
            }
            (_, "interface_not_found") => "Find the interface ID with loimi interface list.",
            (_, "irreversible_unconfirmed") => {
                "Review irreversible steps and management access before confirming the plan."
            }
            ("operation_lookup", _) => {
                "Check the operation ID or original idempotency key. A missing record does not prove a write failed."
            }
            ("governance_state", _) => {
                "Use an absolute, unlocked --state-dir you own (mode 0700), or check the configured state path."
            }
            ("maintenance", _) if message == "maintenance storage unavailable" => {
                "Check the state directory, clock and maintenance ledger before changing a window."
            }
            ("maintenance", _) => {
                "Check window IDs, phases and limits with loimi maintenance status."
            }
            ("quota", _) => match message.as_str() {
                "quota policy already exists" => {
                    "Check loimi quota list. Adding a quota cannot overwrite a different policy."
                }
                "missing quota policy" => {
                    "Check loimi quota list. Use loimi quota add --help to create a missing policy."
                }
                "interface counters unavailable" => {
                    "Check the local Linux interface name and access to its byte counters."
                }
                "no quota observations" => {
                    "Check the billing period. See loimi quota collect --help to sample an interface."
                }
                "billing period mismatch" => {
                    "Use the period start from loimi quota show sim <ID> --at <UNIX>."
                }
                "device generation changed" | "interface already bound" => {
                    "Verify the interface and its SIM, outlet and group bindings before collecting again."
                }
                "stale quota sample" | "future quota sample" => {
                    "Check the system clock and the last sample in loimi quota show <SCOPE> <ID>."
                }
                "quota storage unavailable" | "quota journal full" | "invalid quota journal" => {
                    "Check permissions and available space. Preserve the ledger before repairing it."
                }
                _ => "Check the policy IDs and limits with loimi quota list.",
            },
            (s, _) if s.starts_with("lan_") => "Inspect loimi lan status and loimi lan config.",
            ("wan_status" | "wan_config" | "wan_waiting", _) => {
                "Use loimi wan inspect for local observations without the service."
            }
            (s, _) if s.starts_with("dns_") => "Check the upstreams with loimi status.",
            _ => return lines.join("\n"),
        };
        lines.push(tip.into());
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use loimi::cli::Cli;
    use serde_json::json;

    fn render(args: &str, v: Value) -> String {
        let cmd = Cli::try_parse_from(std::iter::once("loimi").chain(args.split_whitespace()))
            .unwrap()
            .command;
        let out = text(&cmd, &v);
        assert!(!out.contains("PRIVATE") && !out.ends_with('\n'), "{out}");
        assert!(!out.chars().any(|c| c.is_control() && c != '\n'));
        out
    }

    #[test]
    fn status_does_not_turn_unobserved_dns_into_a_healthy_service() {
        let out = render(
            "status",
            json!({
                "version":"0.6", "uptime_seconds":72, "network":{"up_count":1,"interface_count":3},
                "dns":{"upstreams":["192.0.2.2:53"],"last_query":{"name":"PRIVATE"}},
                "components":[{"name":"DNS","state":"未知","reason":"no_query_observed"}]
            }),
        );
        assert!(out.contains("Loimi 0.6") && out.contains("1/3") && out.contains("192.0.2.2:53"));
        assert!(out.contains("no_query_observed"));
        let config = render(
            "config init",
            json!({"path":"private file.kdl", "status":"created", "token":"PRIVATE"}),
        );
        assert!(config.contains("private file.kdl") && config.contains("loimi config check"));
    }

    #[test]
    fn interface_list_distinguishes_empty_and_missing_and_keeps_prefixes() {
        let rows = render(
            "interface list",
            json!({"interfaces":[{
                "id":"if-lan", "name":"lan", "link_state":"down", "mtu":1500,
                "addresses":[{"address":"2001:db8::1", "prefixlen":64}, {"address":"192.0.2.1","prefixlen":24}]
            }]}),
        );
        assert!(rows.contains("if-lan") && rows.contains("down"));
        assert!(rows.contains("2001:db8::1/64, 192.0.2.1/24"));
        assert_eq!(
            render("interface list", json!({"interfaces":[]})),
            "No interfaces."
        );
        assert!(render("interface list", json!({"secret":"PRIVATE"})).contains("--output json"));
    }

    #[test]
    fn interface_plan_and_operation_expose_risk_and_preserve_phase() {
        let plan = render(
            "interface plan if-a admin-down --expected-revision net-3",
            json!({
                "plan_id":"plan-7", "expected_revision":"net-3", "self_lock":{"blocked":true},
                "impact":{"management_loss_risk":"management_loss"}, "steps":[{"irreversible":true,"title":"change link"}]
            }),
        );
        assert!(
            plan.contains("plan-7")
                && plan.contains("Blocked: yes")
                && plan.contains("management_loss")
        );
        let op = render(
            "interface operation --id op-9",
            json!({
                "id":"op-9","phase":"unknown", "idempotency_key":"PRIVATE", "cli_equivalent":"PRIVATE",
                "recovery":{"allowed_actions":["replan"]}, "error":{"kind":"ack_unknown", "message":"PRIVATE"}
            }),
        );
        assert!(
            op.contains("op-9")
                && op.contains("phase: unknown")
                && op.contains("ack_unknown")
                && op.contains("replan")
        );
        let report = render(
            "interface reconcile",
            json!({"operations":[], "failures":[{"interface_id":"if-a", "error":{"kind":"self_lock"}}]}),
        );
        assert!(report.contains("if-a") && report.contains("self_lock"));
    }

    #[test]
    fn closed_lease_book_hides_placeholder_counts_and_open_book_escapes_hostnames() {
        let mut v = json!({"opened":false, "summary":{"capacity":12,"free":0},
            "leases":[{"client":"aa:bb", "address":"192.0.2.9", "hostname":"lab\n\r\t\x1b[1m\u{009b}\u{202e}end"}]});
        let closed = render("lan leases", v.clone());
        assert!(closed.contains("closed") && closed.contains("12"));
        assert!(!closed.contains("free") && !closed.contains("192.0.2.9"));
        v["opened"] = json!(true);
        let open = render("lan leases", v);
        assert!(open.contains("192.0.2.9") && open.contains("lab") && !open.contains('\u{202e}'));
        assert_eq!(open.lines().count(), 3);
    }

    #[test]
    fn disabled_services_do_not_display_placeholder_counts() {
        let leases = render(
            "lan leases",
            json!({"enabled":false,"opened":false,"summary":{"capacity":0}}),
        );
        assert!(leases.contains("disabled") && !leases.contains("capacity"));
        let proxy = render("proxy status", json!({"running":false,"nodes":0}));
        assert!(proxy.contains("running: no") && !proxy.contains("Nodes"));
        let missing = error(&json!({"stage":"subscription_config","error":"missing proxy block"}));
        assert!(missing.contains("--config") && !missing.contains("loimi proxy subscription list"));
    }

    #[test]
    fn config_check_text_lists_warnings_but_stays_quiet_when_there_are_none() {
        let clean = render(
            "config check",
            json!({"status":"valid","listen":"127.0.0.1:8787","lan_enabled":false,"warnings":[]}),
        );
        assert!(clean.starts_with("Config valid"), "{clean}");
        assert!(!clean.contains("Warnings"), "{clean}");
        let warned = render(
            "config check",
            json!({
                "status":"valid","listen":"0.0.0.0:8787","lan_enabled":false,
                "warnings":[
                    {"code":"config_permissions","message":"loimi.kdl has mode 0644: use 0600"},
                    {"code":"tls_material_unreadable","message":"cert-file is not readable yet"}
                ]
            }),
        );
        assert!(warned.contains("Warnings: 2"), "{warned}");
        assert!(
            warned.contains("[config_permissions] loimi.kdl has mode 0644"),
            "{warned}"
        );
        assert!(warned.contains("[tls_material_unreadable]"), "{warned}");
        // A warning message that looks like a URL or credential is redacted by
        // the same terminal projection as every other user-visible string.
        let secret = render(
            "config check",
            json!({"status":"valid","listen":"127.0.0.1:1","lan_enabled":false,
                "warnings":[{"code":"x","message":"token: PRIVATE"}]}),
        );
        assert!(!secret.contains("PRIVATE"), "{secret}");
    }

    #[test]
    fn wan_distinguishes_selected_uplinks_and_local_observations() {
        let wan = render(
            "wan status",
            json!({"active_uplink_ids":["b"], "offline":false, "restart_required":true,
            "uplink_status":[{"id":"a", "selected":false,"reason":"standby"},{"id":"b", "selected":true,"reason":"active"}]}),
        );
        assert!(
            wan.contains("Selected: b")
                && wan.contains("standby")
                && wan.contains("restart required: yes")
        );
        let local = render(
            "wan inspect",
            json!({"uplinks":[{"id":"a", "observation":null, "error":"wan_dhcp"}]}),
        );
        assert!(local.contains("selection unknown") && local.contains("wan_dhcp"));
        let pppoe = render(
            "wan config",
            json!({"config":{"interface":"ppp0", "mode":"pppoe", "device":"eth1",
                "username":"account@isp", "ipv6":false},
                "uplinks":[], "active":null, "restart_required":false}),
        );
        assert!(pppoe.contains("device eth1") && pppoe.contains("username account@isp"));
    }

    #[test]
    fn proxy_distinguishes_local_config_runtime_and_queued_work() {
        let running = render(
            "proxy status",
            json!({"running":true,"paused":true,"subscriptions":[{"name":"节点", "state":"cached", "url":"PRIVATE", "account":{"id":"PRIVATE"}}]}),
        );
        assert!(
            running.contains("paused: yes")
                && running.contains("节点")
                && running.contains("cached")
        );
        let groups = render(
            "proxy group list",
            json!({"groups":[{"group":"Asia", "selected":"B", "revision":5, "members":["A", "B", "https://PRIVATE"]}]}),
        );
        assert!(
            groups.contains("Asia") && groups.contains("revision 5") && groups.contains("A, B")
        );
        let configured = render(
            "proxy subscription list",
            json!({"revision":"rev7", "subscriptions":["remote"]}),
        );
        assert!(configured.contains("rev7") && configured.contains("remote"));
        let refresh = render(
            "proxy subscription refresh remote",
            json!({"status":"queued"}),
        );
        assert!(refresh.contains("queued") && refresh.contains("loimi proxy status"));
    }

    #[test]
    fn quotas_keep_ids_units_and_unknowns() {
        let out = render(
            "quota list",
            json!({"at":123,"rows":[{"id":42,"scope":"sim","action":"unobserved","soft":200,"hard":300}]}),
        );
        assert!(
            out.contains("unobserved")
                && out.contains("42")
                && out.contains("SOFT (B)")
                && out.contains("300")
        );
        let add = "quota add sim 42 --soft 200 --hard 300";
        assert!(render(add, json!({"changed":true})).contains("sim 42  added"));
        assert!(render(add, json!({"changed":false})).contains("unchanged"));
        let show = render(
            "quota show sim 42",
            json!({"period_start":123,"up":0,"down":12,"action":"warn","crossed_period":true}),
        );
        assert!(
            show.contains("Period start 123")
                && show.contains("0 B")
                && show.contains("crossed period: yes")
        );
        let collected = render(
            "quota collect eth0 --sim 42 --outlet 2 --group 1",
            json!({"effective_bytes":12,"generation":5,"coverage_gap":true}),
        );
        assert!(
            collected.contains("eth0")
                && collected.contains("generation 5")
                && collected.contains("12 B")
                && collected.contains("gap: yes")
        );
    }

    #[test]
    fn exposure_and_reconciliation_preserve_measurement_limits() {
        let action = "quota exposure group 9 --rate-bps 100 --reaction-seconds 1";
        let unknown = render(
            action,
            json!({"unknown_reason":"coverage_gap","overshoot_bound":null}),
        );
        assert!(unknown.contains("unknown: coverage_gap") && !unknown.contains("overshoot 0 B"));
        let known = render(
            action,
            json!({"overshoot_bound":0,"additional_bytes_bound":20}),
        );
        assert!(known.contains("overshoot 0 B") && known.contains("all traffic stops"));
        let diff = render(
            "quota reconcile 2 --at 12 --period-start 0 --billed-bytes 4",
            json!({"sim":2,"period_start":0,"at":12,"local_bytes":3,"billed_bytes":4,"difference_bytes":1,"higher":"carrier","coverage_gap":true}),
        );
        assert!(
            diff.contains("Difference 1 B")
                && diff.contains("higher: carrier")
                && diff.contains("Coverage gap: yes")
        );
    }

    #[test]
    fn maintenance_reports_returned_ids_without_automatic_authorization() {
        assert!(
            render("maintenance status", json!({"windows":[]})).contains("No maintenance windows.")
        );
        let mut v = json!({"windows":[{"id":33,"line":2,"phase":"requested","cost_cents":40,"history":["PRIVATE"]}],"impact":"sessions may disconnect"});
        let request = render("maintenance request 2 --cost-cents 40", v.clone());
        assert!(
            request.contains("loimi maintenance confirm 33 --help")
                && request.contains("sessions may disconnect")
                && !request.contains("--yes")
        );
        v["windows"][0]["phase"] = json!("confirmed");
        let confirmed = render("maintenance confirm 33 --yes", v.clone());
        assert!(
            confirmed.contains("loimi maintenance complete 33 --help")
                && confirmed.contains("does not perform")
        );
        for (cmd, phase) in [
            ("maintenance cancel 33", "cancelled"),
            ("maintenance complete 33 failure", "failed"),
        ] {
            v["windows"][0]["phase"] = json!(phase);
            let out = render(cmd, v.clone());
            assert!(out.contains(phase) && !out.contains("confirm 33"));
        }
    }

    #[test]
    fn governance_errors_have_specific_next_steps() {
        for (stage, message, tip) in [
            (
                "maintenance",
                "line busy or maintenance limit reached",
                "loimi maintenance status",
            ),
            ("quota", "quota policy already exists", "cannot overwrite"),
            (
                "quota",
                "no quota observations",
                "loimi quota collect --help",
            ),
            ("governance_state", "directory unavailable", "0700"),
        ] {
            let out = error(&json!({"status":"failed","stage":stage,"error":message}));
            assert!(out.contains(tip), "{out}");
        }
    }

    #[test]
    fn unresolved_errors_name_the_read_and_keep_the_gateways_operator_action() {
        let out = error(
            &json!({"status":"unresolved", "stage":"lan_start", "kind":"lifecycle_busy",
            "retry":"query_status_first", "status_path":"/api/v1/lan/status",
            "operator_action":"restart_process", "operator_action_note":"only if the worker is stuck"}),
        );
        assert!(
            out.contains("unresolved")
                && out.contains("loimi lan status")
                && out.contains("restart_process")
                && out.contains("only if the worker is stuck")
        );
        let op = error(
            &json!({"status":"unresolved", "kind":"operation_needs_recovery", "operation_id":"op-8", "phase":"persisted"}),
        );
        assert!(
            op.contains("op-8")
                && op.contains("persisted")
                && op.contains("loimi interface operation")
        );
        let refused = error(
            &json!({"status":"failed", "stage":"lan_start", "operator_action":"repair_state_path", "error":"\x1b[31m\nError"}),
        );
        assert!(
            refused.contains("repair_state_path")
                && !refused.contains("restart_process")
                && !refused.contains('\x1b')
        );
    }

    #[test]
    fn errors_keep_config_coordinates_and_hide_credentials() {
        let err = error(
            &json!({"status":"failed", "stage":"config_parse", "error":"root at line 4, column 3: invalid KDL"}),
        );
        assert!(err.contains("line 4, column 3") && err.contains("loimi config check"));
        for msg in [
            "https://PRIVATE",
            "Bearer PRIVATE",
            "HTTP 400: password=PRIVATE",
            "HTTP 400: password = PRIVATE",
            "Bearer\tPRIVATE",
            r#"{"ToKen": "PRIVATE"}"#,
            "token: PRIVATE",
        ] {
            let out = error(&json!({"status":"failed", "stage":"proxy_refresh", "error":msg}));
            assert!(!out.contains("PRIVATE") && out.contains("loimi proxy status"));
        }
    }
}
