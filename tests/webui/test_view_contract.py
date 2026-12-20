"""View contract: 39 views, 62 capabilities, generated metadata and docs stay in sync.

These checks bind the single source of truth (webui/views.json + webui/capabilities.json)
to the generated Rust metadata, the generated design docs, the embedded SPA route
table and the capability matrix. No browser or gateway is needed.
"""
from __future__ import annotations

import importlib.util
import json
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[2]
WEBUI = ROOT / "webui"
VIEWS_JSON = WEBUI / "views.json"
CAPS_JSON = WEBUI / "capabilities.json"
GENERATOR = WEBUI / "build_views.py"
MATRIX = ROOT / "docs/capability-matrix.md"
EMBEDDED = ROOT / "crates/loimi/src/embedded_ui.rs"
VIEW_DESIGN = ROOT / "docs/ui/view-design.md"
LEDGER = ROOT / "docs/ui/capability-ledger.md"
VIEW_META = WEBUI / "src/view_meta.rs"
CATALOG = WEBUI / "src/catalog.rs"
KINDS = {"implemented", "partial", "gap"}
STATES = {"loading", "error", "empty", "ready", "stale", "gap"}


def load_generator():
    spec = importlib.util.spec_from_file_location("webui_build_views", GENERATOR)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def load():
    return (json.loads(VIEWS_JSON.read_text(encoding="utf-8")),
            json.loads(CAPS_JSON.read_text(encoding="utf-8")))


def spa_routes() -> list[str]:
    source = EMBEDDED.read_text(encoding="utf-8")
    block = source.split("const SPA_ROUTES: &[&str] = &[", 1)[1].split("];", 1)[0]
    return re.findall(r'"([^"]+)"', block)


class GeneratorTest(unittest.TestCase):
    def test_generated_files_are_current(self):
        result = __import__("subprocess").run(
            ["python3", str(GENERATOR), "--check"], cwd=ROOT, text=True,
            capture_output=True, check=False)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_validation_accepts_the_committed_metadata(self):
        module = load_generator()
        views, caps = load()
        module.validate(views, caps)

    def test_validation_rejects_a_gap_view_with_backend_or_few_questions(self):
        module = load_generator()
        views, caps = load()
        broken = json.loads(json.dumps(views))
        gap = next(view for view in broken["views"] if view["kind"] == "gap")
        gap["backend"] = ["/api/v1/status"]
        gap["questions"] = gap["questions"][:2]
        gap["first_screen"] = [question["key"] for question in gap["questions"]]
        with self.assertRaises(SystemExit) as raised:
            module.validate(broken, caps)
        message = str(raised.exception)
        self.assertIn("gap view must not claim backend endpoints", message)
        self.assertIn("needs 3-5 questions", message)


class ViewInventoryTest(unittest.TestCase):
    def setUp(self):
        self.views_doc, self.caps_doc = load()
        self.views = self.views_doc["views"]

    def test_there_are_thirty_nine_views_numbered_v01_to_v39(self):
        self.assertEqual(len(self.views), 39)
        self.assertEqual([view["id"] for view in self.views],
                         [f"V-{index:02d}" for index in range(1, 40)])

    def test_every_view_has_three_to_five_questions_with_question_marks(self):
        for view in self.views:
            with self.subTest(view=view["id"]):
                self.assertTrue(3 <= len(view["questions"]) <= 5, view["id"])
                for question in view["questions"]:
                    self.assertTrue(question["q"].rstrip().endswith(("？", "?")), question["q"])
                self.assertEqual(view["first_screen"],
                                 [question["key"] for question in view["questions"]])

    def test_every_view_declares_required_states(self):
        required = {"implemented": {"loading", "error", "ready"},
                    "partial": {"loading", "error", "ready"},
                    "gap": {"loading", "error", "gap"}}
        for view in self.views:
            with self.subTest(view=view["id"]):
                self.assertTrue(set(view["states"]) <= STATES)
                self.assertLessEqual(required[view["kind"]], set(view["states"]))

    def test_routes_are_unique_and_gap_views_have_no_backend(self):
        routes = [view["route"] for view in self.views]
        self.assertEqual(len(routes), len(set(routes)))
        for view in self.views:
            if view["kind"] == "gap":
                self.assertEqual(view["backend"], [], view["id"])
                self.assertTrue(view["gap_note"].strip(), view["id"])
            else:
                self.assertTrue(view["backend"], view["id"])

    def test_domains_cover_every_view_and_roots_redirect_to_a_view(self):
        keys = {domain["key"] for domain in self.views_doc["domains"]}
        self.assertEqual(len(keys), 13)
        routes = {view["route"] for view in self.views}
        for domain in self.views_doc["domains"]:
            with self.subTest(domain=domain["key"]):
                self.assertIn(domain["route"], routes)
                self.assertTrue(domain["root"].startswith("/"))
        for view in self.views:
            self.assertIn(view["domain"], keys)

    def test_first_screen_keys_are_unique_within_a_view(self):
        for view in self.views:
            keys = [question["key"] for question in view["questions"]]
            self.assertEqual(len(keys), len(set(keys)), view["id"])


class CapabilityLedgerTest(unittest.TestCase):
    def setUp(self):
        self.views_doc, self.caps_doc = load()
        self.caps = self.caps_doc["capabilities"]

    def test_the_ledger_covers_exactly_the_sixty_two_matrix_ids(self):
        module = load_generator()
        self.assertEqual(len(self.caps), 62)
        self.assertEqual([entry["id"] for entry in self.caps], module.matrix_ids())

    def test_every_capability_has_a_view_and_a_model(self):
        view_ids = {view["id"] for view in self.views_doc["views"]}
        models = set(self.caps_doc["models"])
        for entry in self.caps:
            with self.subTest(capability=entry["id"]):
                self.assertIn(entry["model"], models)
                self.assertTrue(entry["views"])
                self.assertLessEqual(set(entry["views"]), view_ids)
                self.assertIn(entry["coverage"], {"已实现", "部分实现", "设计未实现", "尚未核查", "不支持"})

    def test_implemented_capabilities_name_endpoints_and_gaps_do_not(self):
        for entry in self.caps:
            implemented = entry["coverage"] in ("已实现", "部分实现")
            self.assertEqual(implemented, bool(entry["backend"]), entry["id"])

    def test_every_view_has_at_least_one_capability(self):
        placed = {view_id for entry in self.caps for view_id in entry["views"]}
        for view in self.views_doc["views"]:
            self.assertIn(view["id"], placed, view["id"])


class GeneratedArtifactTest(unittest.TestCase):
    def test_rust_metadata_matches_the_json_counts(self):
        views_doc, caps_doc = load()
        meta = VIEW_META.read_text(encoding="utf-8")
        catalog = CATALOG.read_text(encoding="utf-8")
        self.assertIn("pub const VIEWS: &[ViewMeta] = &[", meta)
        self.assertEqual(meta.count("    ViewMeta {"), len(views_doc["views"]))
        self.assertIn("pub const CAPABILITIES: &[Capability] = &[", catalog)
        self.assertEqual(catalog.count("    Capability {"), len(caps_doc["capabilities"]))

    def test_generated_docs_list_every_view_and_capability(self):
        views_doc, caps_doc = load()
        design = VIEW_DESIGN.read_text(encoding="utf-8")
        ledger = LEDGER.read_text(encoding="utf-8")
        for view in views_doc["views"]:
            self.assertIn(f"### {view['id']} {view['title']}", design)
            self.assertIn(f"`{view['route']}`", design)
        for entry in caps_doc["capabilities"]:
            self.assertIn(f"### {entry['id']} {entry['name']}", ledger)

    def test_every_view_question_appears_in_the_design_doc(self):
        views_doc, _ = load()
        design = VIEW_DESIGN.read_text(encoding="utf-8")
        for view in views_doc["views"]:
            for question in view["questions"]:
                self.assertIn(question["q"], design, f"{view['id']} {question['key']}")

    def test_design_docs_carry_the_redesign_status_and_revoked_limits(self):
        design = VIEW_DESIGN.read_text(encoding="utf-8")
        self.assertIn("v0.8.0", design)
        self.assertIn("图形优先", design)


class EmbeddedRouteTest(unittest.TestCase):
    def test_spa_routes_cover_every_view_domain_root_alias_and_detail_route(self):
        views_doc, _ = load()
        routes = set(spa_routes())
        expected = {"/"}
        for domain in views_doc["domains"]:
            expected.add(domain["root"])
            expected.add(domain["route"])
        for view in views_doc["views"]:
            expected.add(view["route"])
            expected.update(view.get("extra_routes", []))
        expected.update({"/runtime/capabilities/{id}", "/runtime/operations/{id}", "/maintenance"})
        self.assertEqual(sorted(expected - routes), [])
        self.assertNotIn("/", routes - {"/"})

    def test_no_spa_route_is_duplicated(self):
        routes = spa_routes()
        self.assertEqual(len(routes), len(set(routes)))

    def test_old_v070_routes_are_gone(self):
        routes = set(spa_routes())
        for old in ("/network/routes", "/wan", "/lan", "/dns/resolve", "/proxy", "/operations"):
            self.assertNotIn(old, routes, old)


if __name__ == "__main__":
    unittest.main()
