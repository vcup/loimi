"""Visualization logic and viz-surface contract for the v0.8.0 redesign.

Two layers, no browser and no third-party packages:

* the pure Rust geometry in `webui/src/viz/{mod,scale,series,layout}.rs` is
  compiled and unit-tested from the real sources by a temporary harness crate
  that copies the workspace lockfile and runs offline with the system cargo; a
  small contract module inside the harness pins the behaviours the views rely
  on (gap segmentation without zero fill, spike-preserving downsampling,
  domain/ticks/time ticks/band/log scales, layered topology positions, dropped
  edges to missing nodes, time fraction, path layout);
* the visualization source and CSS contracts: `webui/css/40-viz.css` uses
  design tokens only (no raw colours or literal font sizes), reduced motion is
  handled in `webui/css/99-responsive.css`, the shared `.viz*` selectors
  exist, and every chart component renders a labelled canvas with an
  equivalent data table.

Run: `python3 -m unittest tests.webui.test_charts` or `make webui-test`.
"""
from __future__ import annotations

import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
WEBUI = ROOT / "webui"
SRC = WEBUI / "src"
VIZ = SRC / "viz"
VIZ_FILES = ("mod.rs", "scale.rs", "series.rs", "layout.rs")
VIZ_CSS = WEBUI / "css" / "40-viz.css"
RESPONSIVE_CSS = WEBUI / "css" / "99-responsive.css"
TOKENS_CSS = WEBUI / "design-tokens.css"
COMPONENTS = SRC / "components" / "viz"
CHART_COMPONENTS = ("bars", "heatmap", "raster", "series", "timeline", "topology")
SPARKLINE = "sparkline"
NON_CHART = {"mod.rs", "webgl.rs"}
ALLOWED_FONT_SIZES = {24, 22, 15, 13, 12}
REQUIRED_SELECTORS = (".viz", ".viz-canvas-wrap", ".viz-legend", ".viz-readout",
                      ".viz-data", ".viz-empty")
REQUIRED_CONTRACT_TESTS = (
    "contract::contract_gaps_break_segments_without_zero_fill",
    "contract::contract_downsampling_keeps_spikes_and_never_fills_gaps",
    "contract::contract_scale_domains_ticks_band_and_log_are_truthful",
    "contract::contract_topology_layers_place_only_given_nodes_and_drop_missing_edges",
    "contract::contract_time_fraction_path_layout_and_ribbon_are_bounded",
)

HARNESS_CONTRACT = r'''
use crate::viz::layout::{
    TimelineEvent, TimelineRow, TopoEdge, TopoNode, layered, path_layout, ribbon_control,
    time_fraction, timeline_span, valid_edges,
};
use crate::viz::scale::{Domain, band, log10_map, nice_step, ticks, time_ticks};
use crate::viz::series::{
    Gap, Sample, downsample, extrema, largest_gap, segments, time_span, unobserved_count,
    value_range,
};

fn sample(t_ms: i64, value: Option<f64>) -> Sample {
    Sample { t_ms, value }
}

fn gap(start_ms: i64, end_ms: i64) -> Gap {
    Gap {
        start_ms,
        end_ms,
        reason: "sampler_stopped".into(),
        missing: vec!["proxy.traffic_down_bytes".into()],
    }
}

fn node(id: &str, layer: usize) -> TopoNode {
    TopoNode {
        id: id.into(),
        label: id.into(),
        layer,
        kind: "interface".into(),
        state: None,
    }
}

fn edge(from: &str, to: &str) -> TopoEdge {
    TopoEdge {
        from: from.into(),
        to: to.into(),
        label: None,
    }
}

#[test]
fn contract_gaps_break_segments_without_zero_fill() {
    let observed = [
        sample(0, Some(1.0)),
        sample(1_000, Some(2.0)),
        sample(2_000, None),
        sample(3_000, Some(4.0)),
    ];
    let parts = segments(&observed, &[]);
    assert_eq!(parts.len(), 2, "a None reading ends the segment");
    assert_eq!(parts[0].points.len(), 2);
    assert_eq!(parts[1].points.len(), 1);
    assert!(
        parts
            .iter()
            .flat_map(|part| part.points.iter())
            .all(|point| point.value != Some(0.0)),
        "an unobserved reading must never become zero"
    );
    let continuous = [
        sample(0, Some(1.0)),
        sample(1_000, Some(2.0)),
        sample(2_000, Some(3.0)),
    ];
    let parts = segments(&continuous, &[gap(500, 1_500)]);
    assert_eq!(parts.len(), 2, "a declared gap splits points on both sides");
    assert_eq!(parts[0].points[0].t_ms, 0);
    assert_eq!(parts[1].points[0].t_ms, 2_000);
    assert!(segments(&[], &[]).is_empty());
}

#[test]
fn contract_downsampling_keeps_spikes_and_never_fills_gaps() {
    let mut samples: Vec<Sample> = (0..1000)
        .map(|index| {
            let value = if index == 500 { 99.0 } else { 1.0 };
            sample(index * 1_000, Some(value))
        })
        .collect();
    samples[100] = sample(100_000, None);
    let reduced = downsample(&samples, 100);
    assert!(reduced.len() <= 120, "{}", reduced.len());
    assert!(!reduced.is_empty());
    assert!(reduced.iter().all(|point| point.value.is_some()));
    assert!(reduced.iter().any(|point| point.value == Some(99.0)), "spike lost");
    assert!(reduced.windows(2).all(|pair| pair[0].t_ms <= pair[1].t_ms));
    assert_eq!(unobserved_count(&samples), 1);
    assert_eq!(value_range(&samples), Some((1.0, 99.0)));
    assert_eq!(value_range(&[sample(0, None)]), None);
    let (max, min) = extrema(&samples).expect("observed extrema");
    assert_eq!(max.value, Some(99.0));
    assert_eq!(min.value, Some(1.0));
    assert_eq!(time_span(&samples), Some((0, 999_000)));
    assert_eq!(largest_gap(&[gap(0, 1_000), gap(5_000, 9_000)]), 4_000);
    assert_eq!(largest_gap(&[]), 0);
}

#[test]
fn contract_scale_domains_ticks_band_and_log_are_truthful() {
    assert_eq!(Domain::from_values(&[]), None);
    assert_eq!(Domain::from_values(&[f64::NAN]), None);
    assert_eq!(
        Domain::from_values(&[3.0, 1.0, 2.0]),
        Some(Domain { min: 1.0, max: 3.0 })
    );
    let (nice, step) = Domain { min: 3.0, max: 97.0 }.nice(4);
    assert!(nice.min <= 3.0 && nice.max >= 97.0, "{nice:?}");
    assert!(step > 0.0);
    let (flat, _) = Domain { min: 5.0, max: 5.0 }.nice(4);
    assert!(flat.min < 5.0 && flat.max > 5.0);
    assert!(flat.map(5.0, 0.0, 100.0).is_finite());
    assert_eq!(Domain { min: 0.0, max: 10.0 }.map(5.0, 0.0, 100.0), 50.0);
    assert_eq!(
        ticks(Domain { min: 0.0, max: 1.0 }, 0.25),
        vec![0.0, 0.25, 0.5, 0.75, 1.0]
    );
    assert!(ticks(Domain { min: 0.0, max: 1.0 }, 0.0).is_empty());
    let time = time_ticks(0, 60_000, 6);
    assert!(!time.is_empty());
    assert!(time.iter().all(|value| (0..=60_000).contains(value)));
    assert!(time.windows(2).all(|pair| pair[1] > pair[0]));
    assert!(time_ticks(100, 100, 6).is_empty());
    assert_eq!(band(0, 4), (0.0, 0.25));
    assert_eq!(band(3, 4), (0.75, 0.25));
    assert_eq!(band(0, 0), (0.0, 0.0));
    assert_eq!(log10_map(0.0, 1.0, 100.0, 0.0, 1.0), None);
    assert_eq!(log10_map(10.0, 1.0, 100.0, 0.0, 1.0), Some(0.5));
    assert_eq!(log10_map(100.0, 1.0, 100.0, 0.0, 1.0), Some(1.0));
    assert!(nice_step(100.0, 4) > 0.0);
}

#[test]
fn contract_topology_layers_place_only_given_nodes_and_drop_missing_edges() {
    let nodes = vec![node("a", 0), node("b", 1), node("c", 1)];
    let placed = layered(&nodes);
    assert_eq!(placed.len(), nodes.len(), "layout never adds or drops a node");
    assert!(
        placed
            .iter()
            .all(|point| (0.0..=1.0).contains(&point.x) && (0.0..=1.0).contains(&point.y))
    );
    let layer0: Vec<_> = placed
        .iter()
        .filter(|point| point.node.layer == 0)
        .collect();
    let layer1: Vec<_> = placed
        .iter()
        .filter(|point| point.node.layer == 1)
        .collect();
    assert_eq!(layer0.len(), 1);
    assert_eq!(layer0[0].y, 0.0);
    assert_eq!(layer1.len(), 2);
    assert!(layer1.iter().all(|point| point.y == 1.0));
    assert_ne!(layer1[0].x, layer1[1].x);
    assert!(layered(&[]).is_empty());
    let edges = vec![edge("a", "b"), edge("a", "ghost"), edge("ghost", "b")];
    let valid = valid_edges(&nodes, &edges);
    assert_eq!(valid.len(), 1, "edges to missing nodes are dropped, not invented");
    assert_eq!(valid[0].to, "b");
}

#[test]
fn contract_time_fraction_path_layout_and_ribbon_are_bounded() {
    assert_eq!(time_fraction(5, 0, 10), Some(0.5));
    assert_eq!(time_fraction(20, 0, 10), Some(1.0));
    assert_eq!(time_fraction(-5, 0, 10), Some(0.0));
    assert_eq!(time_fraction(5, 10, 10), None);
    let rows = vec![
        TimelineRow {
            id: "a".into(),
            label: "A".into(),
            events: vec![TimelineEvent {
                t_ms: 100,
                label: "x".into(),
                state: None,
            }],
        },
        TimelineRow {
            id: "b".into(),
            label: "B".into(),
            events: vec![TimelineEvent {
                t_ms: 500,
                label: "y".into(),
                state: None,
            }],
        },
    ];
    assert_eq!(timeline_span(&rows), Some((100, 500)));
    assert_eq!(timeline_span(&[]), None);
    let points = path_layout(4);
    assert_eq!(points.len(), 4);
    assert!((points[0].0 - 0.125).abs() < 1e-12);
    assert!((points[3].0 - 0.875).abs() < 1e-12);
    assert!(points.iter().all(|(_, y)| *y == 0.5));
    assert!(path_layout(0).is_empty());
    let (x, y) = ribbon_control(0.2, 0.8);
    assert!((x - 0.5).abs() < 1e-9);
    assert_eq!(y, 0.5);
}
'''


def css_without_comments(text: str) -> str:
    return re.sub(r"/\*.*?\*/", "", text, flags=re.S)


def production(text: str) -> str:
    return text.split("#[cfg(test)]", 1)[0]


def cargo_binary() -> str | None:
    installed = Path("/usr/bin/cargo")
    if installed.is_file():
        return str(installed)
    return shutil.which("cargo")


def system_rustc(name: str) -> str:
    installed = Path("/usr/bin") / name
    if installed.is_file():
        return str(installed)
    return shutil.which(name) or name


class VizModuleSourceTest(unittest.TestCase):
    """The pure geometry modules stay pure, hand-written and explicit."""

    def test_pure_modules_import_only_std_or_each_other(self):
        for name in VIZ_FILES:
            source = production((VIZ / name).read_text(encoding="utf-8"))
            self.assertTrue(source.strip(), f"{name} must have production code")
            for path in re.findall(r"(?m)^\s*use\s+([^;]+);", source):
                root = path.strip().split("::", 1)[0].split(" as ", 1)[0].strip()
                self.assertIn(root, {"std", "core", "alloc", "super", "self", "crate"},
                              f"{name} imports external crate {path!r}")
                if root == "crate":
                    self.assertTrue(path.strip().startswith("crate::viz"),
                                    f"{name} imports outside viz: {path!r}")
            self.assertNotRegex(source, r"\b(?:serde|leptos|web_sys|wasm_bindgen|gloo_net)\b",
                                f"{name} must stay host-only and dependency-free")

    def test_pure_modules_expose_the_required_functions(self):
        expected = {
            "mod.rs": ("pub mod layout;", "pub mod scale;", "pub mod series;"),
            "scale.rs": ("pub struct Domain", "pub fn nice_step(", "pub fn ticks(",
                         "pub fn time_ticks(", "pub fn band(", "pub fn log10_map("),
            "series.rs": ("pub fn segments(", "pub fn value_range(", "pub fn extrema(",
                          "pub fn time_span(", "pub fn downsample(",
                          "pub fn unobserved_count(", "pub fn largest_gap("),
            "layout.rs": ("pub fn layered(", "pub fn valid_edges(",
                          "pub fn time_fraction(", "pub fn timeline_span(",
                          "pub fn path_layout("),
        }
        for name, needles in expected.items():
            text = (VIZ / name).read_text(encoding="utf-8")
            for needle in needles:
                self.assertIn(needle, text, f"{name} must define {needle}")

    def test_series_never_zero_fills_or_interpolates(self):
        source = production((VIZ / "series.rs").read_text(encoding="utf-8"))
        code = re.sub(r"//[^\n]*", "", source)
        self.assertNotIn("Some(0.0)", code)
        self.assertNotIn("unwrap_or(0.0)", code)
        self.assertNotRegex(code, r"value[^\n]*\.unwrap_or\(\s*0(?:\.0)?\s*\)")
        for forbidden in ("connectNulls", "interpolate", "fill_missing", "zero_fill"):
            self.assertNotIn(forbidden, code)
        self.assertIn("sample.value.is_none()", source)
        self.assertIn("sample.value.is_some()", source)
        self.assertIn("filter_map(|sample| sample.value)", source)

    def test_layout_drops_edges_without_a_matching_node_endpoint(self):
        layout = production((VIZ / "layout.rs").read_text(encoding="utf-8"))
        self.assertIn("node.id == edge.from", layout)
        self.assertIn("node.id == edge.to", layout)
        self.assertIn("PlacedNode {", layout)


class VizCssContractTest(unittest.TestCase):
    """`40-viz.css` obeys the token-only visualization style contract."""

    def setUp(self):
        self.css = VIZ_CSS.read_text(encoding="utf-8")
        self.body = css_without_comments(self.css)

    def test_viz_css_uses_tokens_only_and_no_raw_colours(self):
        self.assertNotRegex(self.body, r"#[0-9a-fA-F]{3,8}\b", "40-viz.css must not contain hex colours")
        self.assertNotRegex(self.body, r"\b(?:rgba?|hsla?)\(", "40-viz.css must not contain colour functions")
        for word in ("white", "black", "red", "green", "blue", "gray", "grey",
                     "orange", "yellow", "purple"):
            self.assertNotRegex(
                self.body,
                rf"(?<![\w-]){word}(?![\w-])",
                f"40-viz.css must not use the named colour {word!r}",
            )
        self.assertNotRegex(self.body, r"url\(\s*['\"]?https?://", "no third-party URL")
        self.assertNotIn("@import", self.body)
        token_names = set(re.findall(r"(--[a-z0-9-]+)\s*:", TOKENS_CSS.read_text(encoding="utf-8")))
        used = set(re.findall(r"var\(\s*(--[a-z0-9-]+)", self.body))
        self.assertTrue(used, "40-viz.css must consume design tokens")
        self.assertEqual(sorted(used - token_names), [],
                         "40-viz.css references undefined tokens")

    def test_font_sizes_are_token_references_within_the_allowed_scale(self):
        token_css = TOKENS_CSS.read_text(encoding="utf-8")
        primitive_sizes = {
            name: int(px) for name, px in
            re.findall(r"(--primitive-font-size-[a-z0-9-]+):\s*(\d+)px;", token_css)
        }
        typography = {
            name: value for name, value in
            re.findall(r"(--semantic-typography-[a-z0-9-]+):\s*([^;]+);", token_css)
        }
        font_sizes = [value.strip() for value in
                      re.findall(r"font-size\s*:\s*([^;]+);", self.body)]
        self.assertTrue(font_sizes, "40-viz.css should set the meta font size")
        for value in font_sizes:
            self.assertRegex(value, r"^var\(--primitive-font-size-[a-z0-9-]+\)$",
                             f"font-size must be a token reference: {value}")
            name = re.search(r"var\((--[a-z0-9-]+)\)", value).group(1)
            self.assertIn(name, primitive_sizes, f"undefined font size token {name}")
            self.assertIn(primitive_sizes[name], ALLOWED_FONT_SIZES,
                          f"font size token {name}={primitive_sizes[name]}px is outside the scale")
        shorthands = [value.strip() for value in
                      re.findall(r"(?<![-\w])font\s*:\s*([^;]+);", self.body)]
        self.assertTrue(shorthands, "40-viz.css should use typography tokens")
        for value in shorthands:
            self.assertRegex(value, r"^var\(--semantic-typography-[a-z0-9-]+\)$",
                             f"font shorthand must be a token reference: {value}")
            name = re.search(r"var\((--[a-z0-9-]+)\)", value).group(1)
            self.assertIn(name, typography, f"undefined typography token {name}")
            for px in re.findall(r"(\d+(?:\.\d+)?)px", typography[name]):
                self.assertIn(int(float(px)), ALLOWED_FONT_SIZES,
                              f"{name} uses {px}px outside the allowed font sizes")
        for value in font_sizes + shorthands:
            self.assertNotRegex(value, r"\d+(?:\.\d+)?px",
                               f"literal font size in {value!r}")

    def test_required_viz_selectors_exist(self):
        self.assertIn("@layer viz", self.body)
        for selector in REQUIRED_SELECTORS:
            self.assertRegex(
                self.body,
                rf"{re.escape(selector)}\s*\{{",
                f"40-viz.css must style {selector}",
            )

    def test_viz_css_is_static_and_reduced_motion_is_handled_in_responsive(self):
        self.assertNotIn("@keyframes", self.body)
        self.assertNotRegex(self.body, r"\banimation\s*:")
        self.assertNotRegex(self.body, r"\btransition\s*:")
        responsive = css_without_comments(RESPONSIVE_CSS.read_text(encoding="utf-8"))
        match = re.search(r"@media\s*\(\s*prefers-reduced-motion\s*:\s*reduce\s*\)", responsive)
        self.assertIsNotNone(match, "99-responsive.css must handle prefers-reduced-motion")
        block = responsive[match.end():]
        self.assertIn("animation: none", block)
        self.assertIn("transition: none", block)


class ChartComponentContractTest(unittest.TestCase):
    """Every chart renders a labelled canvas and an equivalent data table."""

    def chart_files(self) -> list[Path]:
        return sorted(path for path in COMPONENTS.glob("*.rs")
                      if path.name not in NON_CHART and path.stem != SPARKLINE)

    def test_shared_viz_module_provides_table_readout_and_resize_host(self):
        module = (COMPONENTS / "mod.rs").read_text(encoding="utf-8")
        for needle in ('data-viz-table', "ResizeObserver", "data-viz-readout",
                       "pub fn VizDataTable(", "pub fn VizFrame(",
                       "pub fn observe_resize(", "data_table"):
            self.assertIn(needle, module, f"viz/mod.rs must provide {needle}")

    def test_every_chart_component_renders_a_labelled_canvas_and_data_table(self):
        files = self.chart_files()
        self.assertTrue(files, "no chart components found")
        self.assertLessEqual(set(CHART_COMPONENTS), {path.stem for path in files})
        for path in files:
            with self.subTest(component=path.name):
                text = path.read_text(encoding="utf-8")
                for needle in ('role="img"', "aria-label", "<canvas",
                               "observe_resize", "<VizFrame", "<VizDataTable",
                               "data_table"):
                    self.assertIn(needle, text,
                                  f"{path.name} must render {needle}")

    def test_sparkline_is_a_bare_labelled_kpi_canvas(self):
        # Sparkline is a 20px inline KPI helper: the KPI value beside it is the
        # precise value, so it has no frame and no data table of its own.
        text = (COMPONENTS / f"{SPARKLINE}.rs").read_text(encoding="utf-8")
        self.assertIn('role="img"', text)
        self.assertIn("aria-label", text)
        self.assertIn("<canvas", text)
        self.assertIn("observe_resize", text)
        self.assertNotIn("innerHTML", text)


class PureVizLogicTest(unittest.TestCase):
    """Compile and run the pure viz modules through a temporary offline crate."""

    @classmethod
    def setUpClass(cls):
        cls.error = None
        cls.result = None
        cls.names: list[str] = []
        cls.result_lines: list[tuple[str, int, int, int]] = []
        cls.lock_copied = False
        cls.tempdir = Path(tempfile.mkdtemp(prefix="loimi-viz-logic-"))
        cargo = cargo_binary()
        if cargo is None:
            cls.error = "cargo is not installed; the visualization logic harness cannot run"
            return
        crate = cls.tempdir / "harness"
        (crate / "src").mkdir(parents=True)
        # No dependencies: the pure modules use std only. The workspace lockfile
        # is copied so cargo resolves offline against the exact workspace state.
        (crate / "Cargo.toml").write_text(
            "\n".join([
                "[package]",
                'name = "loimi-viz-contract"',
                'version = "0.0.0"',
                'edition = "2024"',
                "publish = false",
                "",
                "[dependencies]",
                "",
                "[workspace]",
                "",
            ]),
            encoding="utf-8",
        )
        lockfile = ROOT / "Cargo.lock"
        if lockfile.is_file():
            shutil.copyfile(lockfile, crate / "Cargo.lock")
            cls.lock_copied = True
        viz_mod = (VIZ / "mod.rs").resolve().as_posix()
        (crate / "src" / "main.rs").write_text(
            "\n".join([
                f'#[path = "{viz_mod}"]',
                "mod viz;",
                "",
                "#[cfg(test)]",
                "mod contract;",
                "",
                "fn main() {}",
                "",
            ]),
            encoding="utf-8",
        )
        (crate / "src" / "contract.rs").write_text(HARNESS_CONTRACT, encoding="utf-8")
        env = dict(os.environ)
        for key in ("RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS"):
            env.pop(key, None)
        env.update({
            "CARGO_HOME": os.environ.get("CARGO_HOME") or str(Path.home() / ".cargo"),
            "CARGO_TARGET_DIR": str(crate / "target"),
            "CARGO_NET_OFFLINE": "true",
            "RUSTC": system_rustc("rustc"),
            "RUSTDOC": system_rustc("rustdoc"),
        })
        try:
            cls.result = subprocess.run(
                [cargo, "test", "--offline", "--color", "never"],
                cwd=crate, env=env, text=True, capture_output=True,
                check=False, timeout=180,
            )
        except (OSError, subprocess.TimeoutExpired) as error:
            cls.error = f"viz logic harness failed to run: {error}"
            return
        output = cls.result.stdout + cls.result.stderr
        cls.names = re.findall(r"^test (\S+) \.\.\. ok$", output, re.M)
        cls.result_lines = re.findall(
            r"test result: (ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored",
            output,
        )

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tempdir, ignore_errors=True)

    def test_pure_logic_compiles_and_its_unit_tests_pass(self):
        self.assertIsNone(self.error, self.error)
        stdout = self.result.stdout
        stderr = self.result.stderr
        self.assertEqual(
            self.result.returncode, 0,
            f"pure visualization logic failed:\nSTDOUT:\n{stdout}\nSTDERR:\n{stderr}",
        )
        self.assertTrue(self.result_lines, f"no test result line:\n{stdout}\n{stderr}")
        passed = sum(int(line[1]) for line in self.result_lines)
        failed = sum(int(line[2]) for line in self.result_lines)
        ignored = sum(int(line[3]) for line in self.result_lines)
        self.assertGreater(passed, 0, "the harness ran no tests")
        self.assertEqual(failed, 0, f"{failed} visualization logic test(s) failed")
        self.assertEqual(ignored, 0, f"{ignored} visualization logic test(s) ignored")
        self.assertTrue(self.names, f"no named tests in output:\n{stdout}")
        self.assertGreaterEqual(passed, 25, "the pure logic unit test list shrank")
        for module in ("viz::scale::tests::", "viz::series::tests::",
                       "viz::layout::tests::"):
            self.assertTrue(any(name.startswith(module) for name in self.names),
                            f"no unit tests ran for {module}")

    def test_contract_cases_cover_gaps_scaling_and_layout(self):
        self.assertIsNone(self.error, self.error)
        self.assertEqual(self.result.returncode, 0, self.result.stdout + self.result.stderr)
        for name in REQUIRED_CONTRACT_TESTS:
            self.assertIn(name, self.names, f"missing contract case {name}")

    def test_harness_reuses_the_workspace_lockfile_offline(self):
        self.assertIsNone(self.error, self.error)
        self.assertTrue(self.lock_copied, "workspace Cargo.lock must be copied into the harness")
        self.assertEqual(self.result.returncode, 0, self.result.stderr)
        self.assertTrue(self.result_lines)
        # No dependencies: the harness compiles only the copied pure sources.
        self.assertNotIn("Compiling serde", self.result.stderr)
        self.assertNotIn("Compiling leptos", self.result.stderr)


if __name__ == "__main__":
    unittest.main()
