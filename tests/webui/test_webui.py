"""Static WebUI gates for the v0.8.0 full redesign.

These checks bind the build entry points, the single-binary embedding seam, the
distribution package and the browser report contract, then guard the new design
at the source level. No browser, no network and no third-party Python packages:
standard library plus read-only invocations of `make -n` and `cargo metadata`.
"""
from __future__ import annotations

import ast
import base64
import fnmatch
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
HERE = Path(__file__).resolve().parent
WEBUI = ROOT / "webui"
SRC = WEBUI / "src"
INDEX = WEBUI / "index.html"
VIEWS_JSON = WEBUI / "views.json"
BUILD_RS = ROOT / "crates/loimi/build.rs"
EMBEDDED_UI = ROOT / "crates/loimi/src/embedded_ui.rs"
PACKAGE_DIST = HERE / "package_dist.py"
REPORT = HERE / "report.py"
REQUIREMENTS = HERE / "requirements.txt"

PACKAGE_PATTERNS = ("index.html", "design-tokens-*.css", "style-*.css",
                    "loimi-webui-*.js", "loimi-webui-*_bg.wasm")
CHART_COMPONENTS = ("bars", "heatmap", "raster", "series", "timeline", "topology")
SPARKLINE = "sparkline"
REMOVED_MODULES = ("ui", "lan_ui", "charts", "maintenance_ui", "proxy_ui",
                   "wan_form", "wan_ui", "write_ui", "write")
REMOVED_FILES = ("ui.rs", "lan_ui.rs", "charts.rs", "charts.css",
                 "observability_ui.rs", "topology_ui.rs", "maintenance_ui.rs",
                 "proxy_ui.rs", "wan_form.rs", "wan_ui.rs", "write_ui.rs", "write.rs")


def load_module(path: Path, name: str):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def clean_env() -> dict:
    # Running from inside a parallel `make webui-test` must not leak the
    # parent jobserver or flags into the dry-run recipes under test.
    env = dict(os.environ)
    for key in ("MAKEFLAGS", "MFLAGS", "MAKELEVEL"):
        env.pop(key, None)
    return env


def make(*args: str) -> subprocess.CompletedProcess:
    return subprocess.run(["make", *args], cwd=ROOT, text=True,
                          capture_output=True, check=False, env=clean_env())


def dry_run(*args: str) -> str:
    result = make("-n", *args)
    if result.returncode != 0:
        raise AssertionError(f"make -n {' '.join(args)} failed: {result.stderr}")
    return result.stdout


def cargo() -> str:
    installed = Path("/usr/bin/cargo")
    if installed.is_file():
        return str(installed)
    return shutil.which("cargo") or "cargo"


def spa_routes() -> list[str]:
    source = EMBEDDED_UI.read_text(encoding="utf-8")
    block = source.split("const SPA_ROUTES: &[&str] = &[", 1)[1].split("];", 1)[0]
    return re.findall(r'"([^"]+)"', block)


def expected_routes() -> set[str]:
    views = json.loads(VIEWS_JSON.read_text(encoding="utf-8"))
    routes = {"/"}
    for domain in views["domains"]:
        routes.add(domain["root"])
        routes.add(domain["route"])
    for view in views["views"]:
        routes.add(view["route"])
        routes.update(view.get("extra_routes", []))
    routes.update({"/runtime/capabilities/{id}", "/runtime/operations/{id}", "/maintenance"})
    return routes


class BuildSeamsTest(unittest.TestCase):
    """`make webui-*` entry points and the workspace they build."""

    def test_webui_build_runs_the_generators_and_the_trunk_bundle(self):
        recipe = dry_run("webui-build")
        for script in ("build_views.py --check", "build_tokens.py --check",
                       "build_css.py --check"):
            self.assertIn(script, recipe)
        self.assertIn("build --locked -p loimi-webui --target wasm32-unknown-unknown", recipe)
        self.assertIn("trunk build --release", recipe)

    def test_webui_help_lists_targets_and_browser_prerequisites(self):
        result = make("webui-help")
        self.assertEqual(result.returncode, 0, result.stderr)
        output = result.stdout
        for target in ("webui-build", "webui-package", "webui-test", "webui-fmt",
                       "webui-clippy", "webui-browser-test", "webui-verify"):
            self.assertIn(target, output)
        for prerequisite in ("Selenium", "geckodriver", "chromedriver",
                             "WEBUI_PYTHON", "WEBUI_BROWSER", "WEBUI_VENV"):
            self.assertIn(prerequisite, output)

    def test_clippy_gate_covers_the_host_workspace_and_the_wasm_target(self):
        # The host workspace never compiles the wasm-only modules and the wasm
        # build never compiles the host test harness; one gate must lint both.
        recipe = dry_run("webui-clippy")
        self.assertIn("clippy --locked --workspace --all-targets -- -D warnings", recipe)
        self.assertIn(
            "clippy --locked -p loimi-webui --target wasm32-unknown-unknown -- -D warnings",
            recipe)

    def test_fmt_gate_checks_the_whole_workspace(self):
        recipe = dry_run("webui-fmt")
        self.assertIn("fmt --all -- --check", recipe)

    def test_webui_verify_runs_fmt_clippy_static_suite_and_browser_gate(self):
        recipe = dry_run("webui-verify")
        self.assertIn("fmt --all -- --check", recipe)
        self.assertIn("clippy --locked --workspace --all-targets -- -D warnings", recipe)
        self.assertIn(
            "clippy --locked -p loimi-webui --target wasm32-unknown-unknown -- -D warnings",
            recipe)
        self.assertIn("tools/parallel_tests.py -s tests/webui", recipe)
        self.assertIn("tests/webui/browser_test.py", recipe)

    def test_webui_test_runs_the_static_suite_and_the_host_rust_tests(self):
        recipe = dry_run("webui-test")
        self.assertIn("tools/parallel_tests.py -s tests/webui", recipe)
        self.assertRegex(recipe, r"cargo test --locked -p loimi-webui")

    def test_cargo_workspace_contains_the_csr_crate(self):
        result = subprocess.run(
            [cargo(), "metadata", "--offline", "--no-deps", "--format-version", "1"],
            cwd=ROOT, text=True, capture_output=True, check=False)
        self.assertEqual(result.returncode, 0, result.stderr)
        manifest = json.loads(result.stdout)
        packages = {package["name"]: package for package in manifest["packages"]}
        self.assertIn("loimi-webui", packages)
        package = packages["loimi-webui"]
        self.assertEqual(Path(package["manifest_path"]).resolve(),
                         (WEBUI / "Cargo.toml").resolve())
        kinds = {kind for target in package["targets"] for kind in target["kind"]}
        self.assertIn("bin", kinds)


class EmbedContractTest(unittest.TestCase):
    """Single-binary embedding: flat dist assets, SPA routes and the shell."""

    def setUp(self):
        self.build_rs = BUILD_RS.read_text(encoding="utf-8")
        self.flat = re.sub(r"\s+", " ", self.build_rs)

    def test_build_script_embeds_only_flat_linked_assets(self):
        # Only the flat files index.html links via href="/..." may be published;
        # a nested or hidden path is rejected, an unknown extension panics, and
        # all three compiled asset classes must be present in the binary.
        self.assertIn(r'html.split("href=\"/")', self.flat)
        self.assertIn(
            r"assert!(!name.contains(['/', '\\']) && !name.starts_with('.'));",
            self.flat)
        self.assertIn(r'panic!("Unsupported WebUI asset {name}")', self.flat)
        self.assertIn(
            'for required in ["text/javascript", "text/css", "application/wasm"]',
            self.flat)
        self.assertIn("include_bytes!(", self.build_rs)
        self.assertIn("Run make loimi-single", self.flat)
        self.assertNotIn("read_dir", self.build_rs)
        self.assertNotIn("glob(", self.build_rs)

    def test_spa_routes_cover_every_view_domain_alias_and_detail_route(self):
        routes = spa_routes()
        expected = expected_routes()
        self.assertEqual(sorted(set(routes) ^ expected), [])
        self.assertEqual(len(routes), len(set(routes)), "duplicate SPA route")
        self.assertGreaterEqual(len(routes), 50)
        for anchor in ("/settings", "/maintenance", "/runtime/capabilities/{id}",
                       "/runtime/operations/{id}", "/overview", "/login"):
            self.assertIn(anchor, routes)
        for removed in ("/network/routes", "/wan", "/lan", "/dns/resolve",
                        "/proxy", "/operations"):
            self.assertNotIn(removed, routes, removed)

    def test_index_links_tokens_then_style_and_never_charts_css(self):
        html = INDEX.read_text(encoding="utf-8")
        self.assertIn('href="design-tokens.css"', html)
        self.assertIn('href="style.css"', html)
        self.assertLess(html.index('href="design-tokens.css"'),
                        html.index('href="style.css"'))
        self.assertNotIn("charts", html)
        self.assertFalse((WEBUI / "charts.css").exists())
        self.assertFalse((WEBUI / "src/style.css").exists())

    def test_index_sets_the_theme_before_first_paint_and_ships_no_static_main(self):
        html = INDEX.read_text(encoding="utf-8")
        head_end = html.index("</head>")
        script = html.index("<script")
        theme_key = html.index("loimi.theme")
        theme_set = html.index("document.documentElement.dataset.theme")
        self.assertLess(script, theme_key)
        self.assertLess(theme_set, head_end)
        self.assertLess(theme_key, head_end)
        # The CSR app mounts its own <main id="main">; a static one would leave
        # two main landmarks and an empty one before hydration.
        self.assertNotIn("<main", html)
        self.assertIn("<body", html)
        self.assertEqual(set(re.findall(r'localStorage\.(?:get|set)Item\(\s*"([^"]+)"', html)),
                         {"loimi.theme"})


class PackageDistTest(unittest.TestCase):
    """`webui-package` ships exactly the five Flat Trunk artifacts."""

    def setUp(self):
        self.module = load_module(PACKAGE_DIST, "webui_package_dist_contract")

    def patterns(self) -> tuple[str, ...]:
        tree = ast.parse(PACKAGE_DIST.read_text(encoding="utf-8"))
        for node in ast.walk(tree):
            if not (isinstance(node, ast.FunctionDef) and node.name == "assets"):
                continue
            for sub in ast.walk(node):
                if isinstance(sub, ast.For) and isinstance(sub.iter, ast.Tuple):
                    values = ast.literal_eval(sub.iter)
                    if "index.html" in values:
                        return tuple(values)
        raise AssertionError("package_dist.assets must iterate its asset patterns")

    def test_package_patterns_are_the_redesigned_flat_assets_only(self):
        patterns = self.patterns()
        self.assertEqual(patterns, PACKAGE_PATTERNS)
        self.assertFalse(any("charts" in pattern for pattern in patterns))

    def test_package_target_packages_dist_with_package_dist(self):
        recipe = dry_run("webui-package")
        self.assertIn(
            "tests/webui/package_dist.py webui/dist target/loimi-webui.tar.gz",
            recipe)

    def test_package_accepts_a_hashed_redesign_dist_and_packs_five_members(self):
        with tempfile.TemporaryDirectory() as temporary:
            dist = synthetic_dist(Path(temporary) / "dist")
            files = self.module.assets(dist)
            self.assertEqual(len(files), len(PACKAGE_PATTERNS))
            self.assertIn("index.html", files)
            output = Path(temporary) / "out" / "loimi-webui.tar.gz"
            self.module.package(dist, output)
            with tarfile.open(output, "r:gz") as archive:
                self.assertEqual(archive.getnames(), sorted(files))

    def test_package_requires_the_hashed_asset_names(self):
        with tempfile.TemporaryDirectory() as temporary:
            dist = synthetic_dist(Path(temporary) / "dist")
            hashed = next(dist.glob("style-*.css"))
            hashed.rename(dist / "styles.css")
            with self.assertRaisesRegex(ValueError, r"expected exactly one style-\*\.css"):
                self.module.assets(dist)

    def test_built_dist_matches_the_package_patterns(self):
        dist = WEBUI / "dist"
        if not (dist / "index.html").is_file():
            self.skipTest("webui/dist has not been built in this checkout")
        patterns = self.patterns()
        shipped = sorted(path.name for path in dist.iterdir()
                         if path.is_file() and path.name not in (".trunk-lock",))
        for name in shipped:
            self.assertTrue(any(fnmatch.fnmatchcase(name, pattern) for pattern in patterns),
                            f"{name} is not one of the packaged patterns")
        files = self.module.assets(dist)
        self.assertEqual(len(files), len(PACKAGE_PATTERNS))
        self.assertNotIn(".trunk-lock", files)

    def test_package_dist_binds_integrity_and_rejects_credentials(self):
        source = PACKAGE_DIST.read_text(encoding="utf-8")
        self.assertIn("sha384-", source)
        self.assertIn("-----BEGIN [A-Z ]*PRIVATE KEY-----", source)
        self.assertIn("Bearer [A-Za-z0-9._~-]{16,}", source)
        with tempfile.TemporaryDirectory() as temporary:
            dist = synthetic_dist(Path(temporary) / "dist")
            # Put a Bearer-shaped secret into one shipped asset and keep its
            # integrity link correct, so the credential scanner is what refuses.
            victim = dist / "style-fedcba9876543210.css"
            data = b".x { color: var(--x); }\n/* Bearer abcdefghijklmnopqrst */"
            victim.write_bytes(data)
            digest = base64.b64encode(hashlib.sha384(data).digest()).decode()
            index = dist / "index.html"
            index.write_text(
                re.sub(r'<link[^>]*href="/style-[^"]*"[^>]*>',
                       f'<link rel="stylesheet" href="/{victim.name}" '
                       f'integrity="sha384-{digest}">',
                       index.read_text(encoding="utf-8")),
                encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "potential credential"):
                self.module.assets(dist)


def synthetic_dist(directory: Path) -> Path:
    directory.mkdir(parents=True, exist_ok=True)
    assets = {
        "design-tokens-0123456789abcdef.css": b":root { --x: 1; }\n",
        "style-fedcba9876543210.css": b".x { color: var(--x); }\n",
        "loimi-webui-0123456789abcdef.js": b"export const x = 1;\n",
        "loimi-webui-fedcba9876543210_bg.wasm": b"\0asm",
    }
    links = []
    for name, data in assets.items():
        (directory / name).write_bytes(data)
        digest = base64.b64encode(hashlib.sha384(data).digest()).decode()
        links.append(f'<link rel="stylesheet" href="/{name}" integrity="sha384-{digest}">')
    html = ("<!doctype html><html><head>" + "".join(links)
            + "</head><body></body></html>").encode()
    (directory / "index.html").write_bytes(html)
    (directory / ".trunk-lock").write_bytes(b"")
    return directory


class ReportContractTest(unittest.TestCase):
    """The browser report must bind a run to its time, toolchain and bundle."""

    def setUp(self):
        self.report = load_module(REPORT, "webui_report_contract")
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.dist = self.root / "dist"
        self.dist.mkdir()
        (self.dist / "index.html").write_text("<!doctype html>")
        (self.dist / "app.js").write_text("console.log(1)")
        (self.dist / "app_bg.wasm").write_bytes(b"\x00asm")
        (self.dist / ".trunk-lock").write_text("ignored")
        self.shot = self.root / "shot.png"
        self.shot.write_bytes(b"\x89PNG")

    def build(self, **overrides):
        fields = {
            "run_id": "20261209T013000Z-1a2b3c4d",
            "started_at": "2026-12-09T01:30:00+00:00",
            "finished_at": "2026-12-09T01:32:10+00:00",
            "browser": {"name": "firefox", "version": "164.0a1",
                        "binary": "/opt/firefox-nightly/firefox",
                        "driver": "/usr/bin/geckodriver"},
            "selenium_version": "4.54.0",
            "dist": self.dist,
            "checks": ["unauthenticated route shows credential gate"],
            "screenshots": [self.shot],
        }
        fields.update(overrides)
        return self.report.build_report(root=self.root, **fields)

    def test_fresh_report_validates_and_binds_the_current_bundle(self):
        evidence = self.build()
        self.assertEqual(self.report.validate_report(evidence, self.dist, self.root), [])
        self.assertEqual(evidence["dist"], self.report.dist_binding(self.dist))
        self.assertNotIn(".trunk-lock", evidence["dist"]["files"])
        self.assertEqual(evidence["screenshots"], ["shot.png"])

    def test_the_build_lock_is_the_only_name_excluded_by_name(self):
        self.assertEqual(tuple(self.report.BUILD_LOCKS), (".trunk-lock",))

    def test_other_hidden_files_still_bind_because_they_are_shipped_bytes(self):
        (self.dist / ".hidden-artifact").write_text("shipped")
        self.assertIn(".hidden-artifact", self.report.dist_binding(self.dist)["files"])

    def test_a_build_lock_that_changed_or_appeared_does_not_invalidate_the_bundle(self):
        evidence = self.build()
        (self.dist / ".trunk-lock").write_text("relocked")
        (self.dist / ".trunk-lock").unlink()
        (self.dist / ".trunk-lock").write_bytes(b"")
        self.assertEqual(self.report.validate_report(evidence, self.dist, self.root), [])

    def test_a_nested_file_named_like_the_lock_still_binds(self):
        nested = self.dist / "nested"
        nested.mkdir()
        (nested / ".trunk-lock").write_text("not the bundler's lock")
        files = self.report.dist_binding(self.dist)["files"]
        self.assertIn("nested/.trunk-lock", files)
        self.assertNotIn(".trunk-lock", files)

    def test_report_rejects_a_bundle_that_changed_after_the_run(self):
        evidence = self.build()
        (self.dist / "app.js").write_text("console.log(2)")
        problems = self.report.validate_report(evidence, self.dist, self.root)
        self.assertTrue(any("dist" in problem for problem in problems), problems)

    def test_report_requires_run_identity_and_toolchain_versions(self):
        for field, value in (("run_id", ""), ("run_id", "run-1"),
                             ("selenium_version", ""),
                             ("started_at", ""), ("finished_at", "not-a-time")):
            evidence = self.build(**{field: value})
            problems = self.report.validate_report(evidence, self.dist, self.root)
            self.assertTrue(problems, f"{field}={value!r} must be rejected")
        evidence = self.build(browser={"name": "firefox", "version": "",
                                        "binary": "/opt/firefox-nightly/firefox"})
        self.assertTrue(self.report.validate_report(evidence, self.dist, self.root))

    def test_report_rejects_missing_screenshots_and_unordered_time(self):
        self.shot.unlink()
        self.assertTrue(self.report.validate_report(self.build(), self.dist, self.root))
        evidence = self.build(started_at="2026-12-09T01:32:10+00:00",
                              finished_at="2026-12-09T01:30:00+00:00")
        self.assertTrue(self.report.validate_report(evidence, self.dist, self.root))

    def test_report_accepts_the_driven_browser_and_rejects_others(self):
        for name in ("firefox", "chrome"):
            evidence = self.build(browser={"name": name, "version": "157.0.8103.78",
                                           "binary": f"/usr/bin/{name}",
                                           "driver": f"/usr/bin/{name}driver"})
            self.assertEqual(self.report.validate_report(evidence, self.dist, self.root), [],
                             name)
        for name in ("safari", "", None):
            evidence = self.build(browser={"name": name, "version": "1.0",
                                           "binary": "/usr/bin/other",
                                           "driver": "/usr/bin/otherdriver"})
            self.assertTrue(self.report.validate_report(evidence, self.dist, self.root), name)

    def test_report_requires_the_driver_that_ran_the_browser(self):
        for driver in ("", None):
            evidence = self.build(browser={"name": "chrome", "version": "157.0.8103.78",
                                           "binary": "/usr/bin/chrome", "driver": driver})
            problems = self.report.validate_report(evidence, self.dist, self.root)
            self.assertTrue(any("driver" in problem for problem in problems), problems)

    def test_failed_run_never_leaves_a_valid_report(self):
        failure = self.report.build_failure_report(
            root=self.root, run_id="20261209T013000Z-1a2b3c4d",
            started_at="2026-12-09T01:30:00+00:00",
            finished_at="2026-12-09T01:31:00+00:00",
            browser={"name": "chrome", "version": "157.0.8103.78",
                     "binary": "/usr/bin/chrome", "driver": "/usr/bin/chromedriver"},
            selenium_version="4.54.0", dist=self.dist, checks=["partial"],
            screenshots=[self.shot], error="AssertionError: overview never rendered")
        self.assertEqual(failure["status"], "failed")
        self.assertIn("overview never rendered", failure["error"])
        problems = self.report.validate_report(failure, self.dist, self.root)
        self.assertTrue(any("failed" in problem for problem in problems), problems)

    def test_report_requires_recorded_checks(self):
        self.assertTrue(self.report.validate_report(self.build(checks=[]),
                                                     self.dist, self.root))

    def test_dist_binding_is_content_addressed(self):
        first = self.report.dist_binding(self.dist)
        (self.dist / "app.js").write_text("console.log(1)")
        self.assertEqual(first, self.report.dist_binding(self.dist))
        (self.dist / "app.js").write_text("console.log(3)")
        self.assertNotEqual(first["sha256"], self.report.dist_binding(self.dist)["sha256"])


class RequirementsTest(unittest.TestCase):
    """The browser gate's Selenium dependency stays pinned."""

    def test_requirements_pin_selenium_for_the_browser_gate(self):
        entries = [line.strip() for line in REQUIREMENTS.read_text(encoding="utf-8").splitlines()
                   if line.strip() and not line.strip().startswith("#")]
        selenium = [entry for entry in entries if entry.startswith("selenium")]
        self.assertEqual(len(selenium), 1, f"exactly one selenium pin expected: {entries}")
        self.assertRegex(selenium[0], r"^selenium==4\.[0-9]+(\.[0-9]+)*$")
        for entry in entries:
            self.assertRegex(entry, r"^[A-Za-z0-9_.-]+==[0-9][\w.]*$", entry)


class RemovedModulesTest(unittest.TestCase):
    """The v0.7.0 WebUI modules are gone, not aliased behind the redesign."""

    def test_no_v070_module_or_stylesheet_survives(self):
        found = [name for name in REMOVED_FILES
                 if (SRC / name).exists() or (WEBUI / name).exists()]
        self.assertEqual(found, [])

    def test_main_declares_only_the_redesigned_module_set(self):
        source = (SRC / "main.rs").read_text(encoding="utf-8")
        code = re.sub(r"//[^\n]*", "", source)
        lines = [line.strip() for line in code.splitlines()]
        gating: dict[str, str] = {}
        for index, line in enumerate(lines):
            match = re.fullmatch(r"(?:pub\s+)?mod\s+([a-z_][a-z0-9_]*)\s*;", line)
            if match:
                gating[match.group(1)] = lines[index - 1] if index else ""
        host = {"catalog", "evidence", "fmt", "models", "router", "view_meta",
                "viz", "write_policy"}
        wasm = {"api", "components", "icons", "state", "theme", "views"}
        self.assertLessEqual(host | wasm, set(gating),
                             f"missing modules: {sorted((host | wasm) - set(gating))}")
        self.assertEqual(set(gating) & set(REMOVED_MODULES), set(),
                         "main.rs must not declare a removed v0.7.0 module")
        wasm_cfg = '#[cfg(all(target_arch = "wasm32", not(test)))]'
        for name in sorted(wasm):
            self.assertEqual(gating[name], wasm_cfg, f"{name} must stay wasm-only")
        for name in sorted(host):
            self.assertNotIn("wasm32", gating[name], f"{name} must compile on the host")

    def test_no_source_references_a_removed_module(self):
        pattern = re.compile(
            r"(?:crate|super|self)::(?:" + "|".join(REMOVED_MODULES) + r")\b")
        hits = []
        for path in sorted(SRC.rglob("*.rs")):
            for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
                if pattern.search(line):
                    hits.append(f"{path.relative_to(ROOT)}:{number}")
        self.assertEqual(hits, [])


class SourceGuardsTest(unittest.TestCase):
    """Design-level invariants that keep the new client honest and offline."""

    def test_views_do_not_carry_raw_hex_colours(self):
        for path in sorted((SRC / "views").glob("*.rs")):
            self.assertNotRegex(path.read_text(encoding="utf-8"),
                                r"#[0-9a-fA-F]{3,8}\b", path.name)

    def test_viz_components_carry_the_required_accessibility_attributes(self):
        viz = SRC / "components/viz"
        module = (viz / "mod.rs").read_text(encoding="utf-8")
        self.assertIn("data-viz-table", module)
        self.assertIn("ResizeObserver", module)
        for name in (*CHART_COMPONENTS, SPARKLINE):
            with self.subTest(component=name):
                text = (viz / f"{name}.rs").read_text(encoding="utf-8")
                for needle in ('role="img"', "aria-label", "<canvas", "observe_resize"):
                    self.assertIn(needle, text, f"{name}.rs must contain {needle}")
        responsive = (WEBUI / "css/99-responsive.css").read_text(encoding="utf-8")
        self.assertIn("prefers-reduced-motion", responsive)

    def test_api_sends_only_cookie_and_csrf_never_a_bearer_token(self):
        api = (SRC / "api.rs").read_text(encoding="utf-8")
        state = (SRC / "state.rs").read_text(encoding="utf-8")
        for name, text in (("api.rs", api), ("state.rs", state)):
            self.assertNotRegex(text, r"(?i)authorization", name)
            self.assertNotIn("local_storage", text, name)
            self.assertNotIn("session_storage", text, name)
        self.assertNotIn("Bearer", state)
        self.assertNotRegex(api, r'"Bearer\s')
        self.assertNotRegex(api, r'format!\(\s*"Bearer')
        # The request builder sets exactly two headers: JSON content type and the
        # CSRF echo from the non-secret cookie. No Authorization header exists.
        self.assertEqual(set(re.findall(r'\.header\(\s*"([^"]+)"', api)), {"Content-Type"})
        self.assertEqual(set(re.findall(r'\.header\(\s*([A-Z_][A-Z0-9_]*)', api)),
                         {"CSRF_HEADER"})
        self.assertIn('CSRF_HEADER: &str = "X-loimi-CSRF"', api)
        self.assertIn('CSRF_COOKIE: &str = "loimi_csrf"', api)
        self.assertIn("RequestCredentials::Include", api)
        # `Bearer` may only appear in comments or in operator-facing text
        # that says the browser does not hold the management token, never in a
        # request header or a formatted credential value.
        for path in sorted(SRC.rglob("*.rs")):
            for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
                if "Bearer" not in line:
                    continue
                where = f"{path.relative_to(ROOT)}:{number}"
                self.assertNotIn(".header(", line, f"{where} puts Bearer in a header")
                self.assertNotIn(".bearer", line, f"{where} authenticates with Bearer")
                self.assertNotIn("format!", line, f"{where} builds a Bearer value")
                if not line.lstrip().startswith("//"):
                    self.assertRegex(line, r"CLI|不持有|浏览器端",
                                     f"{where} explains Bearer as a non-browser credential")

    def test_web_storage_is_limited_to_theme_and_unresolved_key_and_no_cookie_is_written(self):
        # Allow-list, not a prefix rule: the only non-secret preferences that may
        # live in web storage are the theme (localStorage, theme.rs) and the
        # unresolved idempotency key (sessionStorage, state.rs or a view). No
        # credential, token or any other key may be read or written anywhere.
        allowlist = {
            "loimi.theme": ({"theme.rs"}, "local_storage"),
            "loimi.unresolved_key": ({"state.rs"} | {
                f"views/{path.name}" for path in (SRC / "views").glob("*.rs")},
                "session_storage"),
        }
        keys = set()
        for path in sorted(SRC.rglob("*.rs")):
            text = path.read_text(encoding="utf-8")
            relative = path.relative_to(SRC).as_posix()
            self.assertNotRegex(text, r"document\.cookie\s*=|set_cookie\s*\(|\.set\(\s*\"cookie\"",
                                f"{relative} must not write a cookie")
            for operation, argument in re.findall(
                    r"((?:get|set|remove)_item)\(\s*([^,)]*)", text):
                literal = re.fullmatch(r'\s*"([^"]+)"\s*', argument)
                self.assertIsNotNone(
                    literal,
                    f"{relative}: {operation} must name a literal allow-listed key, got {argument!r}")
                key = literal.group(1)
                keys.add(key)
                self.assertIn(key, allowlist, f"{relative} persists non-allow-listed key {key!r}")
                allowed, storage = allowlist[key]
                self.assertIn(relative, allowed, f"{relative} may not persist {key!r}")
                self.assertRegex(text, re.escape(storage) + r"\s*\(",
                                 f"{relative} must use {storage} for {key!r}")
            for storage in ("local_storage", "session_storage"):
                if re.search(r"\b" + storage + r"\s*\(", text):
                    allowed = {path for files, handle in allowlist.values()
                               if handle == storage for path in files}
                    self.assertIn(relative, allowed,
                                  f"{relative} must not touch {storage}")
        self.assertLessEqual({"loimi.theme"}, keys,
                             "theme.rs must still persist the theme preference")
        self.assertLessEqual(keys, set(allowlist))

    def test_no_third_party_url_appears_in_the_shell_or_client_source(self):
        paths = [INDEX, *sorted(SRC.rglob("*.rs"))]
        for path in paths:
            text = path.read_text(encoding="utf-8")
            where = path.relative_to(ROOT).as_posix()
            self.assertNotRegex(text, r"https?://", where)
            if path == INDEX:
                self.assertNotRegex(text, r"""(?:src|href)\s*=\s*["']//""", where)


if __name__ == "__main__":
    unittest.main()
