#!/usr/bin/env python3
"""Compile webui/views.json + webui/capabilities.json into Rust metadata and design docs.

Single source of truth for: the 39 view routes, each view's 3-5 operator questions,
the first-screen answer keys, the 62 capability ledger and the generated docs.

Run `python3 webui/build_views.py` after editing the JSON; `--check` verifies the
generated files are current (make webui-build runs it first).
"""
from __future__ import annotations

import argparse
import json
import re
import shutil
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
WEBUI = ROOT / "webui"
SRC = WEBUI / "src"
DOCS = ROOT / "docs" / "ui"
MATRIX = ROOT / "docs" / "capability-matrix.md"

KINDS = ("implemented", "partial", "gap")
COVERAGE = ("已实现", "部分实现", "设计未实现", "尚未核查", "不支持")
MODEL_KEYS = ("network", "dns", "egress", "protocols", "tls", "http", "applications",
              "extensions", "resources", "management", "diagnostics", "assistance")
REQUIRED_STATES = {"implemented": {"loading", "error", "ready"},
                   "partial": {"loading", "error", "ready"},
                   "gap": {"loading", "error", "gap"}}
ALLOWED_STATES = {"loading", "error", "empty", "ready", "stale", "gap"}
CAPABILITY_ID = re.compile(r"^([LDAP]-[A-Z0-9]+-\d{2})\s+")
ROUTE = re.compile(r"^/(?:[a-z0-9-]+(?:/[a-z0-9-]+)*)?$")


def matrix_ids() -> list[str]:
    """Extract the 62 fixed capability IDs from the capability matrix table rows."""
    ids = []
    for line in MATRIX.read_text(encoding="utf-8").splitlines():
        if not line.startswith("|"):
            continue
        cells = line[1:-1].split("|")
        if not cells:
            continue
        match = CAPABILITY_ID.match(cells[0].strip())
        if match:
            ids.append(match.group(1))
    return ids


def validate(views_doc: dict, capabilities_doc: dict) -> None:
    errors: list[str] = []

    def fail(message: str) -> None:
        errors.append(message)

    views = views_doc.get("views", [])
    domains = views_doc.get("domains", [])
    domain_keys = [domain["key"] for domain in domains]
    if len(domain_keys) != len(set(domain_keys)):
        fail("duplicate domain key")
    if len(views) != 39:
        fail(f"expected 39 views, found {len(views)}")

    ids = [view["id"] for view in views]
    if ids != [f"V-{index:02d}" for index in range(1, 40)]:
        fail("view ids must be V-01..V-39 in order")
    routes = [view["route"] for view in views]
    if len(routes) != len(set(routes)):
        fail("duplicate view route")
    for route in routes:
        if not ROUTE.match(route):
            fail(f"invalid route {route!r}")

    capabilities = capabilities_doc.get("capabilities", [])
    matrix = matrix_ids()
    if len(matrix) != 62 or len(set(matrix)) != 62:
        fail(f"capability-matrix.md yields {len(matrix)} ids ({len(set(matrix))} unique), expected 62")
    ledger_ids = [entry["id"] for entry in capabilities]
    if ledger_ids != matrix:
        fail("capability ledger ids/order must match docs/capability-matrix.md")
    models = capabilities_doc.get("models", {})
    if sorted(models) != sorted(MODEL_KEYS):
        fail(f"capability models must be the 12 model keys, found {sorted(models)}")

    seen_caps: set[str] = set()
    for entry in capabilities:
        if entry["model"] not in models:
            fail(f"{entry['id']}: unknown model {entry['model']}")
        if entry["coverage"] not in COVERAGE:
            fail(f"{entry['id']}: bad coverage {entry['coverage']}")
        if not entry["views"]:
            fail(f"{entry['id']}: no view placement")
        if not entry["name"].strip() or not entry["note"].strip():
            fail(f"{entry['id']}: empty name/note")
        if not entry["source"].startswith("docs/"):
            fail(f"{entry['id']}: source must be a docs path")
        for view_id in entry["views"]:
            if view_id not in ids:
                fail(f"{entry['id']}: unknown view {view_id}")
        if entry["coverage"] in ("已实现", "部分实现") and not entry["backend"]:
            fail(f"{entry['id']}: implemented capability without backend endpoint")
        for endpoint in entry["backend"]:
            if not (endpoint.startswith("/api/") or endpoint == "/healthz"):
                fail(f"{entry['id']}: bad endpoint {endpoint}")
        seen_caps.add(entry["id"])
    if len(seen_caps) != len(capabilities):
        fail("duplicate capability id")
    if seen_caps != set(matrix):
        fail("capability ledger does not cover every matrix id")

    placed: set[str] = set()
    for view in views:
        vid = view["id"]
        if view["domain"] not in domain_keys:
            fail(f"{vid}: unknown domain {view['domain']}")
        if view["kind"] not in KINDS:
            fail(f"{vid}: bad kind {view['kind']}")
        questions = view.get("questions", [])
        if not 3 <= len(questions) <= 5:
            fail(f"{vid}: needs 3-5 questions, has {len(questions)}")
        keys = [question["key"] for question in questions]
        if len(keys) != len(set(keys)):
            fail(f"{vid}: duplicate question key")
        for question in questions:
            if not question["key"] or not question["q"].strip():
                fail(f"{vid}: empty question")
            if not question["q"].rstrip().endswith(("？", "?")):
                fail(f"{vid}: question must end with a question mark: {question['q']!r}")
        if view["first_screen"] != keys:
            fail(f"{vid}: first_screen must list the question keys in order")
        states = view.get("states", [])
        if not states or not set(states) <= ALLOWED_STATES:
            fail(f"{vid}: bad states {states}")
        missing = REQUIRED_STATES[view["kind"]] - set(states)
        if missing:
            fail(f"{vid}: missing required states {sorted(missing)}")
        for endpoint in view["backend"]:
            if not (endpoint.startswith("/api/") or endpoint == "/healthz"):
                fail(f"{vid}: bad endpoint {endpoint}")
        if view["kind"] == "gap" and view["backend"]:
            fail(f"{vid}: a gap view must not claim backend endpoints")
        if view["kind"] in ("implemented", "partial") and not view["backend"]:
            fail(f"{vid}: {view['kind']} view needs backend endpoints")
        if view["kind"] == "gap" and not view["gap_note"].strip():
            fail(f"{vid}: gap view needs gap_note")
        for capability_id in view["capabilities"]:
            if capability_id not in seen_caps:
                fail(f"{vid}: unknown capability {capability_id}")
            placed.add(capability_id)
        if not view["capabilities"]:
            fail(f"{vid}: no capability placement")
    if placed != seen_caps:
        fail(f"capabilities without a view placement: {sorted(seen_caps - placed)}")

    for domain in domains:
        if domain["route"] not in routes:
            fail(f"domain {domain['key']} redirects to unknown route {domain['route']}")
        if not domain["root"].startswith("/"):
            fail(f"domain {domain['key']} has an invalid root")
        if domain["key"] == "gate":
            continue
        if not any(view["domain"] == domain["key"] for view in views):
            fail(f"domain {domain['key']} has no views")
        if not any(view["route"] == domain["route"] for view in views):
            fail(f"domain {domain['key']} route {domain['route']} is not a view route")
    for view in views:
        for extra in view.get("extra_routes", []):
            if extra in routes:
                fail(f"{view['id']}: extra route {extra} duplicates a canonical route")
    if errors:
        raise SystemExit("views/capabilities invalid:\n  " + "\n  ".join(errors))


def rust_string(value: str) -> str:
    return json.dumps(value, ensure_ascii=False)


def rust_list(values: list[str]) -> str:
    return "&[" + ", ".join(rust_string(value) for value in values) + "]"


def generate_view_meta(views_doc: dict) -> str:
    lines = [
        "// Generated by webui/build_views.py from webui/views.json; do not edit.",
        "//! View and domain metadata: the 39 views, their operator questions and first-screen keys.",
        "",
        "#[derive(Clone, Copy, Debug, PartialEq, Eq)]",
        "pub struct DomainMeta {",
        "    pub key: &'static str,",
        "    pub title: &'static str,",
        "    /// The domain root path (/network), which redirects to the first view.",
        "    pub root: &'static str,",
        "    /// The first view route the root redirects to.",
        "    pub route: &'static str,",
        "    pub icon: &'static str,",
        "    pub rail: bool,",
        "}",
        "",
        "#[derive(Clone, Copy, Debug, PartialEq, Eq)]",
        "pub struct Question {",
        "    pub key: &'static str,",
        "    pub q: &'static str,",
        "}",
        "",
        "#[derive(Clone, Copy, Debug, PartialEq, Eq)]",
        "pub struct ViewMeta {",
        "    pub id: &'static str,",
        "    pub route: &'static str,",
        "    pub title: &'static str,",
        "    pub short: &'static str,",
        "    pub domain: &'static str,",
        "    pub kind: &'static str,",
        "    pub questions: &'static [Question],",
        "    pub first_screen: &'static [&'static str],",
        "    pub states: &'static [&'static str],",
        "    pub backend: &'static [&'static str],",
        "    pub capabilities: &'static [&'static str],",
        "    pub gap_note: &'static str,",
        "    pub extra_routes: &'static [&'static str],",
        "}",
        "",
        "pub const DOMAINS: &[DomainMeta] = &[",
    ]
    for domain in views_doc["domains"]:
        lines.append(
            "    DomainMeta { key: %s, title: %s, root: %s, route: %s, icon: %s, rail: %s },"
            % (rust_string(domain["key"]), rust_string(domain["title"]),
               rust_string(domain["root"]), rust_string(domain["route"]),
               rust_string(domain["icon"]),
               "true" if domain.get("rail", True) else "false"))
    lines += ["];", "", "pub const VIEWS: &[ViewMeta] = &["]
    for view in views_doc["views"]:
        lines.append("    ViewMeta {")
        for field in ("id", "route", "title", "short", "domain", "kind"):
            lines.append(f"        {field}: {rust_string(view[field])},")
        lines.append("        questions: &[")
        for question in view["questions"]:
            lines.append("            Question { key: %s, q: %s }," % (
                rust_string(question["key"]), rust_string(question["q"])))
        lines.append("        ],")
        lines.append(f"        first_screen: {rust_list(view['first_screen'])},")
        lines.append(f"        states: {rust_list(view['states'])},")
        lines.append(f"        backend: {rust_list(view['backend'])},")
        lines.append(f"        capabilities: {rust_list(view['capabilities'])},")
        lines.append(f"        gap_note: {rust_string(view['gap_note'])},")
        lines.append(f"        extra_routes: {rust_list(view.get('extra_routes', []))},")
        lines.append("    },")
    lines += [
        "];",
        "",
        "/// The view with this stable id (V-05), if it exists.",
        "pub fn view(id: &str) -> Option<&'static ViewMeta> {",
        "    VIEWS.iter().find(|view| view.id == id)",
        "}",
        "",
        "/// The view whose canonical route is exactly this path.",
        "pub fn view_by_route(route: &str) -> Option<&'static ViewMeta> {",
        "    VIEWS.iter().find(|view| view.route == route)",
        "}",
        "",
        "/// The view reachable at an extra (alias) route such as /settings.",
        "pub fn view_by_extra_route(route: &str) -> Option<&'static ViewMeta> {",
        "    VIEWS.iter().find(|view| view.extra_routes.contains(&route))",
        "}",
        "",
        "pub fn domain(key: &str) -> Option<&'static DomainMeta> {",
        "    DOMAINS.iter().find(|domain| domain.key == key)",
        "}",
        "",
        "/// Every canonical route plus every alias route a page may be deep-linked to.",
        "pub fn all_routes() -> Vec<&'static str> {",
        "    let mut routes: Vec<&'static str> = VIEWS.iter().map(|view| view.route).collect();",
        "    routes.extend(DOMAINS.iter().map(|domain| domain.root));",
        "    routes.extend(VIEWS.iter().flat_map(|view| view.extra_routes.iter().copied()));",
        "    routes",
        "}",
        "",
        "#[cfg(test)]",
        "mod tests {",
        "    use super::*;",
        "",
        "    #[test]",
        "    fn there_are_thirty_nine_views_in_twelve_plus_gate_domains() {",
        "        assert_eq!(VIEWS.len(), 39);",
        "        assert_eq!(DOMAINS.len(), 13);",
        "        assert_eq!(DOMAINS.iter().filter(|domain| domain.rail).count(), 12);",
        "    }",
        "",
        "    #[test]",
        "    fn every_view_has_three_to_five_questions_and_matching_first_screen_keys() {",
        "        for view in VIEWS {",
        "            assert!((3..=5).contains(&view.questions.len()), \"{}\", view.id);",
        "            let keys: Vec<&str> = view.questions.iter().map(|question| question.key).collect();",
        "            assert_eq!(keys, view.first_screen, \"{}\", view.id);",
        "        }",
        "    }",
        "",
        "    #[test]",
        "    fn routes_are_unique_and_resolvable() {",
        "        let mut routes = std::collections::BTreeSet::new();",
        "        for entry in VIEWS {",
        "            assert!(routes.insert(entry.route), \"duplicate {}\", entry.route);",
        "            assert_eq!(view_by_route(entry.route).map(|found| found.id), Some(entry.id));",
        "            assert_eq!(view(entry.id).map(|found| found.route), Some(entry.route));",
        "        }",
        "        for route in all_routes() {",
        "            assert!(route.starts_with('/'), \"{route}\");",
        "        }",
        "    }",
        "",
        "    #[test]",
        "    fn gap_views_declare_a_note_and_no_backend() {",
        "        for entry in VIEWS.iter().filter(|entry| entry.kind == \"gap\") {",
        "            assert!(!entry.gap_note.is_empty(), \"{}\", entry.id);",
        "            assert!(entry.backend.is_empty(), \"{}\", entry.id);",
        "            assert!(entry.states.contains(&\"gap\"), \"{}\", entry.id);",
        "        }",
        "    }",
        "",
        "    #[test]",
        "    fn every_domain_has_a_view_except_the_gate() {",
        "        for domain in DOMAINS.iter().filter(|domain| domain.key != \"gate\") {",
        "            assert!(VIEWS.iter().any(|view| view.domain == domain.key), \"{}\", domain.key);",
        "        }",
        "    }",
        "}",
        "",
    ]
    return "\n".join(lines)


def generate_catalog(capabilities_doc: dict) -> str:
    lines = [
        "// Generated by webui/build_views.py from webui/capabilities.json; do not edit.",
        "//! The 62 fixed capability ids: owner model, UI placement and delivery coverage.",
        "",
        "#[derive(Clone, Copy, Debug, PartialEq, Eq)]",
        "pub struct Capability {",
        "    pub id: &'static str,",
        "    pub name: &'static str,",
        "    pub model: &'static str,",
        "    pub views: &'static [&'static str],",
        "    pub coverage: &'static str,",
        "    pub backend: &'static [&'static str],",
        "    pub note: &'static str,",
        "    pub source: &'static str,",
        "}",
        "",
        "pub const MODELS: &[(&str, &str)] = &[",
    ]
    for key, label in capabilities_doc["models"].items():
        lines.append(f"    ({rust_string(key)}, {rust_string(label)}),")
    lines += ["];", "", "pub const CAPABILITIES: &[Capability] = &["]
    for entry in capabilities_doc["capabilities"]:
        lines.append("    Capability {")
        for field in ("id", "name", "model", "coverage", "note", "source"):
            lines.append(f"        {field}: {rust_string(entry[field])},")
        lines.append(f"        views: {rust_list(entry['views'])},")
        lines.append(f"        backend: {rust_list(entry['backend'])},")
        lines.append("    },")
    lines += [
        "];",
        "",
        "pub fn capability(id: &str) -> Option<&'static Capability> {",
        "    CAPABILITIES.iter().find(|capability| capability.id == id)",
        "}",
        "",
        "/// Capabilities placed on this view id, in ledger order.",
        "pub fn capabilities_for_view(view: &str) -> Vec<&'static Capability> {",
        "    CAPABILITIES",
        "        .iter()",
        "        .filter(|capability| capability.views.contains(&view))",
        "        .collect()",
        "}",
        "",
        "pub fn model_label(key: &str) -> &'static str {",
        "    MODELS",
        "        .iter()",
        "        .find(|(model, _)| *model == key)",
        "        .map(|(_, label)| *label)",
        "        .unwrap_or(\"未归类\")",
        "}",
        "",
        "#[cfg(test)]",
        "mod tests {",
        "    use super::*;",
        "",
        "    #[test]",
        "    fn there_are_sixty_two_capabilities_in_twelve_models() {",
        "        assert_eq!(CAPABILITIES.len(), 62);",
        "        assert_eq!(MODELS.len(), 12);",
        "        for entry in CAPABILITIES {",
        "            assert!(MODELS.iter().any(|(key, _)| *key == entry.model), \"{}\", entry.id);",
        "            assert!(!entry.views.is_empty(), \"{}\", entry.id);",
        "        }",
        "    }",
        "",
        "    #[test]",
        "    fn ids_are_unique_and_lookup_round_trips() {",
        "        let mut ids = std::collections::BTreeSet::new();",
        "        for entry in CAPABILITIES {",
        "            assert!(ids.insert(entry.id), \"duplicate {}\", entry.id);",
        "            assert_eq!(capability(entry.id).map(|found| found.name), Some(entry.name));",
        "        }",
        "    }",
        "",
        "    #[test]",
        "    fn every_view_has_at_least_one_capability() {",
        "        for entry in crate::view_meta::VIEWS {",
        "            assert!(!capabilities_for_view(entry.id).is_empty(), \"{}\", entry.id);",
        "        }",
        "    }",
        "",
        "    #[test]",
        "    fn implemented_capabilities_name_an_endpoint_and_gaps_do_not() {",
        "        for entry in CAPABILITIES {",
        "            let implemented = matches!(entry.coverage, \"已实现\" | \"部分实现\");",
        "            assert_eq!(implemented, !entry.backend.is_empty(), \"{}\", entry.id);",
        "        }",
        "    }",
        "}",
        "",
    ]
    return "\n".join(lines)


def generate_view_design(views_doc: dict, capabilities_doc: dict) -> str:
    lines = [
        "# WebUI 视图设计：39 个视图的操作者问题与首屏答案",
        "",
        "状态：**v0.8.0 重构设计基线（机器生成，与 `webui/views.json` 同源）**。",
        "本文是每个视图的设计说明：操作者问题、判定视口 1440×900 下首屏不滚动必须回答的问题键、",
        "必需状态、后端实际端点、能力落点与缺口。实现必须与本文逐项一致；`webui/build_views.py --check` 与",
        "`tests/webui/test_view_contract.py` 守护一致性。",
        "",
        "约定：`kind` 取 `implemented`（按后端实际能力完整交付）、`partial`（有真实端点但部分能力无后端）、",
        "`gap`（无后端，按设计态显式呈现，不显示任何伪造运行数据）。`states` 是每个视图必须实现的状态：",
        "`loading`（骨架）、`error`（具名 kind/stage + 重试 + 下一步）、`empty`（真实空/未观察）、`ready`、",
        "`stale`（数据带 captured_at 时）、`gap`（设计未实现）。",
        "",
        "文案预算：页面级说明 ≤1 句（`gap_note` 与安全/状态/证据/错误/无障碍文本豁免）；信息块内默认 0 句。",
        "图形优先：结构、趋势、分布、关系、异常用图表/Canvas/WebGL 呈现；只有逐行逐列精确查值或字段对比才用表格；",
        "精确值一步可达（数据表/抽屉/浮层）。",
        "",
        "## 导航域与路由",
        "",
        "| 域 key | 标题 | 根路由（重定向） | 首视图 | 图标 | 侧栏 |",
        "| --- | --- | --- | --- | --- | --- |",
    ]
    for domain in views_doc["domains"]:
        lines.append(f"| `{domain['key']}` | {domain['title']} | `{domain['root']}` | `{domain['route']}` | `{domain['icon']}` | {'是' if domain.get('rail', True) else '否'} |")
    lines += [
        "",
        "## 视图总表",
        "",
        "| 视图 | 路由 | 标题 | 域 | 类型 | 能力 | 首屏问题键 | 必需状态 |",
        "| --- | --- | --- | --- | --- | --- | --- | --- |",
    ]
    for view in views_doc["views"]:
        lines.append("| {id} | `{route}` | {title} | {domain} | {kind} | {caps} | {keys} | {states} |".format(
            id=view["id"], route=view["route"], title=view["title"], domain=view["domain"],
            kind=view["kind"], caps=" ".join("`" + cap + "`" for cap in view["capabilities"]),
            keys=" ".join("`" + key + "`" for key in view["first_screen"]),
            states=" ".join("`" + state + "`" for state in view["states"])))
    lines += ["", "## 逐视图设计", ""]
    for view in views_doc["views"]:
        lines += [
            f"### {view['id']} {view['title']}",
            "",
            f"- 路由：`{view['route']}`" + (f"（别名：{'、'.join('`' + r + '`' for r in view['extra_routes'])}）" if view.get("extra_routes") else ""),
            f"- 域：`{view['domain']}`；类型：`{view['kind']}`",
            f"- 能力：{'、'.join('`' + c + '`' for c in view['capabilities'])}",
            f"- 必需状态：{'、'.join('`' + s + '`' for s in view['states'])}",
            f"- 后端端点：{'、'.join('`' + e + '`' for e in view['backend']) if view['backend'] else '无（设计态）'}",
            "",
            "操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：",
            "",
            "| 问题键 | 操作者问题 |",
            "| --- | --- |",
        ]
        for question in view["questions"]:
            lines.append(f"| `{question['key']}` | {question['q']} |")
        lines += [""]
        if view["gap_note"]:
            lines += [f"缺口与实现边界：{view['gap_note']}", ""]
    lines += [
        "## 能力落点",
        "",
        "62 个固定能力 ID 的完整落点、覆盖状态与后端证据见 [`capability-ledger.md`](./capability-ledger.md)。",
        "",
    ]
    return "\n".join(lines)


def generate_capability_ledger(capabilities_doc: dict) -> str:
    lines = [
        "# WebUI 能力总账：62 个固定能力 ID 的落点与交付边界",
        "",
        "状态：**v0.8.0 重构设计基线（机器生成，与 `webui/capabilities.json` 同源）**。",
        "分母是 [`docs/capability-matrix.md`](../capability-matrix.md) 的 62 个固定能力 ID（L 31 / D 21 / P 2 / A 8）。",
        "覆盖状态只描述 **UI 按后端实际能力可交付的程度**，不声称逐能力实时运行状态——后端没有能力目录 API，",
        "运行态证据必须来自实际端点；无证据的能力显示为「尚未核查」，不编造。",
        "",
        "| 覆盖状态 | 含义 |",
        "| --- | --- |",
        "| 已实现 | 该能力对应的后端端点存在，UI 按真实数据完整交付 |",
        "| 部分实现 | 有真实端点，但该能力的一部分无后端；缺口在视图内显式标注 |",
        "| 设计未实现 | 无后端端点；视图以设计态呈现（不显示任何伪造运行数据） |",
        "| 尚未核查 | 有文档承诺但当前无法从任何端点确认 |",
        "| 不支持 | 明确不支持（登记理由） |",
        "",
        "## 总表",
        "",
        "| 能力 ID | 名称 | 模型 | 视图 | 覆盖 | 后端端点 |",
        "| --- | --- | --- | --- | --- | --- |",
    ]
    for entry in capabilities_doc["capabilities"]:
        lines.append("| `{id}` | {name} | {model} | {views} | {coverage} | {backend} |".format(
            id=entry["id"], name=entry["name"], model=entry["model"],
            views=" ".join("`" + view + "`" for view in entry["views"]),
            coverage=entry["coverage"],
            backend=" ".join("`" + endpoint + "`" for endpoint in entry["backend"]) or "—"))
    lines += ["", "## 逐能力说明", ""]
    for entry in capabilities_doc["capabilities"]:
        lines += [
            f"### {entry['id']} {entry['name']}",
            "",
            f"- 模型：{entry['model']}（`{entry['model']}`）；覆盖：**{entry['coverage']}**",
            f"- 视图：{'、'.join('`' + view + '`' for view in entry['views'])}",
            f"- 后端：{'、'.join('`' + endpoint + '`' for endpoint in entry['backend']) if entry['backend'] else '无'}",
            f"- 说明：{entry['note']}",
            f"- 来源：`{entry['source']}`",
            "",
        ]
    lines += [
        "## 统计",
        "",
        "| 覆盖状态 | 数量 |",
        "| --- | ---: |",
    ]
    for coverage in COVERAGE:
        count = sum(1 for entry in capabilities_doc["capabilities"] if entry["coverage"] == coverage)
        lines.append(f"| {coverage} | {count} |")
    lines += ["", f"合计 {len(capabilities_doc['capabilities'])} 条。", ""]
    return "\n".join(lines)


def rustfmt_text(content: str) -> str:
    """Format generated Rust with the workspace rustfmt so cargo fmt --check agrees.

    The generated files are checked in and rustfmt rewrites them; formatting here
    means --check compares formatted output with formatted output instead of
    reporting every run as stale.
    """
    rustfmt = shutil.which("rustfmt") or "/home/vcup/.cargo/bin/rustfmt"
    if not Path(rustfmt).exists():
        return content
    result = subprocess.run(
        [rustfmt, "--edition", "2024", "--emit", "stdout"],
        input=content, text=True, capture_output=True, check=False)
    if result.returncode != 0 or not result.stdout.strip():
        return content
    return result.stdout


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    views_doc = json.loads((WEBUI / "views.json").read_text(encoding="utf-8"))
    capabilities_doc = json.loads((WEBUI / "capabilities.json").read_text(encoding="utf-8"))
    validate(views_doc, capabilities_doc)
    outputs = {
        SRC / "view_meta.rs": rustfmt_text(generate_view_meta(views_doc)),
        SRC / "catalog.rs": rustfmt_text(generate_catalog(capabilities_doc)),
        DOCS / "view-design.md": generate_view_design(views_doc, capabilities_doc),
        DOCS / "capability-ledger.md": generate_capability_ledger(capabilities_doc),
    }
    if args.check:
        stale = [str(path.relative_to(ROOT)) for path, content in outputs.items()
                 if not path.exists() or path.read_text(encoding="utf-8") != content]
        if stale:
            raise SystemExit("generated files are stale; run webui/build_views.py: " + ", ".join(stale))
    else:
        for path, content in outputs.items():
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(content, encoding="utf-8")
    print(f"views={len(views_doc['views'])} capabilities={len(capabilities_doc['capabilities'])}")


if __name__ == "__main__":
    main()
