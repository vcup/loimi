"""Style and token contract for the v0.8.0 redesign.

Checks the single source of truth (webui/design-tokens.json), the generated CSS,
the composed stylesheet (webui/style.css built from webui/css/*.css) and the
quality limits the design fixes: surface luminance gaps, text/non-text contrast,
status block delta-L, chart palette contrast, font scale, font stacks, no raw
colours, no hard-coded font sizes, reduced motion and the declared breakpoints.
"""
from __future__ import annotations

import importlib.util
import json
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[2]
WEBUI = ROOT / "webui"
TOKENS = WEBUI / "design-tokens.json"
TOKENS_CSS = WEBUI / "design-tokens.css"
CSS_DIR = WEBUI / "css"
STYLE_CSS = WEBUI / "style.css"
TOKEN_GENERATOR = WEBUI / "build_tokens.py"
CSS_GENERATOR = WEBUI / "build_css.py"
INDEX = WEBUI / "index.html"
SRC = WEBUI / "src"

ALLOWED_FONT_SIZES = {24, 22, 15, 13, 12}
ALLOWED_BREAKPOINTS = {1279, 1023, 767, 479}


def load(path: Path, name: str):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def document():
    return json.loads(TOKENS.read_text(encoding="utf-8"))


def css_sources() -> dict[str, str]:
    return {path.name: path.read_text(encoding="utf-8") for path in sorted(CSS_DIR.glob("*.css"))}


class TokenSourceTest(unittest.TestCase):
    def test_generated_tokens_css_is_current_and_deterministic(self):
        module = load(TOKEN_GENERATOR, "webui_tokens_v080")
        first = module.generate(TOKENS.read_text())
        self.assertEqual(first, module.generate(TOKENS.read_text()))
        self.assertEqual(TOKENS_CSS.read_text(), first)
        self.assertIn("light-dark(#F4F7FB, #0D131B)", first)
        self.assertIn("--semantic-color-surface-card: light-dark(#FFFFFF, #151D28)", first)

    def test_token_constraints_validate(self):
        module = load(TOKEN_GENERATOR, "webui_tokens_v080")
        module.validate(document())

    def test_typography_scale_is_the_declared_five_steps(self):
        constraints = document()["loimi"]["constraints"]
        self.assertEqual(constraints["typography"]["allowedFontSizesPx"], [24, 22, 15, 13, 12])
        self.assertEqual(constraints["typography"]["minFontSizePx"], 12)

    def test_font_stacks_name_the_installed_cjk_faces(self):
        primitive = document()["primitive"]["font"]["family"]
        self.assertIn("Noto Sans CJK SC", primitive["ui"]["$value"])
        self.assertIn("Noto Sans Mono CJK SC", primitive["mono"]["$value"])
        self.assertIn("system-ui", primitive["ui"]["$value"])
        self.assertIn("monospace", primitive["mono"]["$value"])

    def test_typography_shorthand_puts_weight_size_line_height_then_family(self):
        module = load(TOKEN_GENERATOR, "webui_tokens_v080")
        css = module.generate(TOKENS.read_text())
        for line in css.splitlines():
            if "--semantic-typography-" in line and "/" in line:
                value = line.split(":", 1)[1].strip().rstrip(";")
                self.assertRegex(value, r"^[0-9]{3} [0-9]+px/[0-9.]+ .+", line)

    def test_every_token_layer_uses_no_raw_colour_outside_primitives(self):
        doc = document()
        for layer in ("semantic", "component"):
            def walk(tokens, prefix=""):
                for key, token in tokens.items():
                    name = f"{prefix}.{key}" if prefix else key
                    if "$value" in token:
                        yield name, token
                    else:
                        yield from walk(token, name)
            for name, token in walk(doc[layer]):
                if token.get("$type") == "color":
                    self.assertFalse(str(token["$value"]).startswith("#"), f"{layer}.{name}")


class ContrastTest(unittest.TestCase):
    def setUp(self):
        module = load(TOKEN_GENERATOR, "webui_tokens_v080")
        self.module = module
        self.doc = document()
        self.primitive = self.doc["primitive"]["color"]

    def color(self, name: str, mode: str) -> str:
        return self.primitive[f"{name}.{mode}"]["$value"]

    def test_adjacent_surfaces_differ_by_at_least_eight_luminance(self):
        brightness = lambda c: sum(w * v for w, v in zip((.2126, .7152, .0722), self.module.rgb(c))) * 255
        for mode in ("dark", "light"):
            values = [self.color(role, mode) for role in ("chrome", "canvas", "card", "inset")]
            differences = [abs(brightness(b) - brightness(a)) for a, b in zip(values, values[1:])]
            self.assertGreaterEqual(min(differences), 8.0, (mode, differences))

    def test_text_contrast_meets_the_primary_twelve_and_other_four_point_five(self):
        for mode in ("dark", "light"):
            for token in ("text-primary", "text-secondary", "text-tertiary"):
                for surface in ("chrome", "canvas", "card", "inset"):
                    ratio = self.module.contrast(self.color(token, mode), self.color(surface, mode))
                    minimum = 12 if token == "text-primary" else 4.5
                    self.assertGreaterEqual(ratio, minimum, (mode, token, surface, ratio))

    def test_interactive_line_focus_and_accent_clear_three_to_one(self):
        for mode in ("dark", "light"):
            for surface in ("chrome", "canvas", "card", "inset"):
                line = self.module.contrast(self.color("line-strong", mode), self.color(surface, mode))
                self.assertGreaterEqual(line, 3.0, (mode, surface, line))
                for token in ("focus", "accent"):
                    ratio = self.module.contrast(self.color(token, mode), self.color(surface, mode))
                    self.assertGreaterEqual(ratio, 4.5, (mode, token, surface, ratio))

    def test_primary_button_text_clears_four_point_five(self):
        for mode in ("dark", "light"):
            ratio = self.module.contrast(self.color("accent-solid", mode), self.color("on-accent", mode))
            self.assertGreaterEqual(ratio, 4.5, (mode, ratio))

    def test_status_blocks_have_contrast_and_delta_l_in_range(self):
        for mode in ("dark", "light"):
            card = self.color("card", mode)
            for status in ("success", "warn", "danger", "handoff", "info"):
                fg = self.color(f"status-{status}-fg", mode)
                bg = self.color(f"status-{status}-bg", mode)
                self.assertGreaterEqual(self.module.contrast(fg, bg), 4.5, (mode, status))
                delta = self.module.delta_l(bg, card)
                self.assertGreaterEqual(delta, 5.0, (mode, status, delta))
                self.assertLessEqual(delta, 7.5, (mode, status, delta))

    def test_chart_palette_clears_four_point_five_on_every_surface(self):
        for mode in ("dark", "light"):
            for index in range(1, 9):
                chart = self.color(f"chart-{index}", mode)
                for surface in ("canvas", "card", "inset"):
                    ratio = self.module.contrast(chart, self.color(surface, mode))
                    self.assertGreaterEqual(ratio, 4.5, (mode, index, surface, ratio))


class StylesheetTest(unittest.TestCase):
    def setUp(self):
        self.sources = css_sources()
        self.style = STYLE_CSS.read_text(encoding="utf-8")

    def test_style_css_is_the_composition_of_the_css_directory(self):
        module = load(CSS_GENERATOR, "webui_build_css_v080")
        self.assertEqual(module.generate(), self.style)
        result = __import__("subprocess").run(
            ["python3", str(CSS_GENERATOR), "--check"], cwd=ROOT, text=True,
            capture_output=True, check=False)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_no_source_stylesheet_uses_a_raw_colour_or_third_party_url(self):
        for name, css in self.sources.items():
            body = re.sub(r"/\*.*?\*/", "", css, flags=re.S)
            self.assertNotRegex(body, r"#[0-9a-fA-F]{3,8}\b", name)
            self.assertNotRegex(body, r"\b(?:rgba?|hsla?)\(", name)
            self.assertNotRegex(body, r"url\(\s*['\"]?https?://", name)
            self.assertNotRegex(body, r"@import", name)

    def test_font_sizes_are_token_references_only(self):
        for name, css in self.sources.items():
            body = re.sub(r"/\*.*?\*/", "", css, flags=re.S)
            literal = re.findall(r"font-size:\s*([0-9.]+)px", body)
            self.assertEqual(literal, [], f"{name} hard-codes font sizes: {literal}")
            for match in re.finditer(r"font:\s*([^;]+);", body):
                value = match.group(1)
                sizes = [float(number) for number in re.findall(r"([0-9.]+)px", value)]
                for size in sizes:
                    self.assertIn(int(size), ALLOWED_FONT_SIZES, f"{name}: {value}")

    def test_breakpoints_include_the_declared_degraded_and_narrow_ones(self):
        breakpoints = set()
        for css in self.sources.values():
            breakpoints.update(int(value) for value in re.findall(r"max-width:\s*([0-9]+)px", css))
        self.assertIn(1023, breakpoints)
        self.assertIn(767, breakpoints)
        # No breakpoint may exceed the 1440 judge viewport; every width is one of
        # the declared device classes (or a finer step inside one).
        self.assertLessEqual(max(breakpoints), 1439)
        self.assertLessEqual(breakpoints, {1279, 1023, 767, 479, 420, 375, 360, 320})

    def test_reduced_motion_is_handled_and_the_layer_order_is_declared_once(self):
        base = self.sources["00-base.css"]
        self.assertIn("@layer reset, base, shell, components, data, viz, views, responsive;", base)
        self.assertIn("prefers-reduced-motion", self.sources["99-responsive.css"])
        declarations = [name for name, css in self.sources.items() if "reset, base, shell" in css]
        self.assertEqual(declarations, ["00-base.css"])
        # Any @layer block a file declares is one of the declared names; view
        # stylesheets may also be plain (unlayered) and are then ordered last.
        declared = {"reset", "base", "shell", "components", "data", "viz", "views", "responsive"}
        for name, css in self.sources.items():
            for layer in re.findall(r"^@layer ([a-z, ]+) \{", css, flags=re.M):
                self.assertIn(layer.strip(), declared, f"{name}: {layer}")

    def test_index_links_tokens_then_style_and_no_charts_css(self):
        html = INDEX.read_text(encoding="utf-8")
        self.assertIn('href="design-tokens.css"', html)
        self.assertIn('href="style.css"', html)
        self.assertLess(html.index('href="design-tokens.css"'), html.index('href="style.css"'))
        self.assertNotIn("charts.css", html)
        self.assertFalse((WEBUI / "charts.css").exists())

    def test_index_sets_the_theme_before_first_paint(self):
        html = INDEX.read_text(encoding="utf-8")
        self.assertIn("loimi.theme", html)
        self.assertIn("document.documentElement.dataset.theme", html)
        self.assertLess(html.index("dataset.theme"), html.index("</head>"))
        self.assertNotIn("<main", html)

    def test_visual_language_uses_no_old_table_first_class(self):
        self.assertFalse((WEBUI / "src/style.css").exists())
        self.assertFalse((WEBUI / "src/ui.rs").exists())
        self.assertFalse((WEBUI / "src/lan_ui.rs").exists())


class ComponentStyleTest(unittest.TestCase):
    """The components the views rely on must have a rule in the composed sheet."""

    REQUIRED = (
        "[data-appbar]", "[data-rail]", "[data-tabs]", "nav[data-breadcrumb]", "[data-freshness]",
        ".page-header", ".status-mark", ".evidence-mark", ".kpi", ".notice", ".error-state",
        ".empty-state", ".gap-state", ".segmented", ".field", ".drawer", ".dialog", ".palette",
        ".toast", ".data-table", ".table-scroll", ".timeline-item", ".step-node", ".callout",
        ".matrix-cell", ".viz", ".viz-canvas-wrap", ".viz-legend", ".viz-readout", ".viz-data",
        ".viz-empty",
    )

    def test_required_selectors_exist(self):
        style = STYLE_CSS.read_text(encoding="utf-8")
        for selector in self.REQUIRED:
            self.assertIn(selector, style, selector)

    def test_component_sources_render_the_contract_attributes(self):
        primitives = (SRC / "components/primitives.rs").read_text(encoding="utf-8")
        shell = (SRC / "components/shell.rs").read_text(encoding="utf-8")
        viz = (SRC / "components/viz/mod.rs").read_text(encoding="utf-8")
        self.assertIn('data-l1=', primitives)
        self.assertIn('data-evidence=', primitives)
        self.assertIn("data-error-state", primitives)
        self.assertIn("data-gap=", primitives)
        self.assertIn("data-empty-state", primitives)
        self.assertIn("data-drawer", primitives)
        self.assertIn("data-dialog", primitives)
        self.assertIn("data-toast", primitives)
        self.assertIn("data-appbar", shell)
        self.assertIn("data-rail", shell)
        self.assertIn("data-tabs", shell)
        self.assertIn("data-breadcrumb", shell)
        self.assertIn("data-page-title", shell)
        self.assertIn("data-palette", shell)
        self.assertIn("data-viz-table", viz)
        chart_sources = "\n".join(path.read_text(encoding="utf-8")
                                  for path in (SRC / "components/viz").glob("*.rs"))
        self.assertIn('role="img"', chart_sources)
        self.assertIn("aria-label", chart_sources)
        self.assertIn("data-viz-readout", viz)

    def test_views_do_not_use_raw_colours_in_rust(self):
        for path in (SRC / "views").glob("*.rs"):
            source = path.read_text(encoding="utf-8")
            # The only hex literals allowed in Rust are fallbacks inside the shared
            # viz helpers; views must not carry colours of their own.
            if path.name == "mod.rs":
                continue
            self.assertNotRegex(source, r'style="[^"]*#[0-9a-fA-F]{3,8}', path.name)


if __name__ == "__main__":
    unittest.main()
