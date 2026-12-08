"""Entry contracts for the browser gate: environment target, help, dependency pins.

Nothing here starts a browser or a network client. `make -n` prints the recipes a
gate would run, so these checks bind what the entry points promise: an opt-in
`webui-browser-env` that reproduces the Selenium environment, help text that
names every prerequisite, and a requirements file that covers what the browser
test imports.
"""
from __future__ import annotations

from pathlib import Path
import re
import subprocess
import sys
import unittest

ROOT = Path(__file__).resolve().parents[2]
HERE = Path(__file__).resolve().parent
BROWSER_TEST = HERE / "browser_test.py"
REQUIREMENTS = HERE / "requirements.txt"


def dry_run(*args: str) -> str:
    result = subprocess.run(["make", "-n", *args], cwd=ROOT, text=True,
                            capture_output=True, check=False)
    if result.returncode != 0:
        raise AssertionError(f"make -n {' '.join(args)} failed: {result.stderr}")
    return result.stdout


class BrowserEnvTargetTest(unittest.TestCase):
    """`webui-browser-env` must reproduce the Selenium environment on demand."""

    def test_env_target_creates_a_venv_and_installs_the_requirements(self):
        recipe = dry_run("webui-browser-env")
        self.assertRegex(recipe, r"(?m)^\S+ -m venv \S+")
        self.assertIn("-m pip install -r tests/webui/requirements.txt", recipe)

    def test_env_target_honours_webui_python_and_venv_overrides(self):
        recipe = dry_run("webui-browser-env", "WEBUI_PYTHON=/opt/py312", "WEBUI_VENV=build/wv")
        self.assertIn("/opt/py312 -m venv build/wv", recipe)
        self.assertIn("build/wv/bin/python -m pip install -r tests/webui/requirements.txt", recipe)

    def test_env_target_touches_no_ui_source(self):
        recipe = dry_run("webui-browser-env")
        for forbidden in ("build_tokens.py", "trunk", "cargo", "webui/dist"):
            self.assertNotIn(forbidden, recipe)

    def test_no_gate_depends_on_the_env_target(self):
        # Opt-in means opt-in: building the environment is never implied by a gate.
        for gate in ("webui-test", "webui-browser-test", "webui-verify"):
            recipe = dry_run(gate)
            self.assertNotIn("-m venv", recipe, gate)
            self.assertNotIn("pip install", recipe, gate)


class GateEntryTest(unittest.TestCase):
    """The browser gate must be entered through WEBUI_PYTHON and WEBUI_BROWSER."""

    def test_browser_test_runs_under_webui_python_with_the_selected_browser(self):
        recipe = dry_run("webui-browser-test", "WEBUI_PYTHON=/opt/py312", "WEBUI_BROWSER=chrome")
        self.assertIn("LOIMI_WEBUI_BROWSER_KIND=chrome /opt/py312 tests/webui/browser_test.py", recipe)

    def test_empty_webui_browser_asks_the_gate_to_auto_detect(self):
        recipe = dry_run("webui-browser-test", "WEBUI_BROWSER=")
        self.assertIn("LOIMI_WEBUI_BROWSER_KIND= ", recipe)


class HelpContractTest(unittest.TestCase):
    """`make webui-help` is the only place the prerequisites are written down."""

    def setUp(self):
        result = subprocess.run(["make", "webui-help"], cwd=ROOT, text=True,
                                capture_output=True, check=False)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.help = result.stdout

    def test_help_lists_the_env_target_as_optional(self):
        line = next(line for line in self.help.splitlines() if "webui-browser-env" in line)
        self.assertIn("optional", line.lower())
        self.assertIn("tests/webui/requirements.txt", self.help)

    def test_help_states_the_variables_that_select_the_environment(self):
        for name in ("WEBUI_PYTHON", "WEBUI_BROWSER", "WEBUI_VENV"):
            self.assertIn(name, self.help)

    def test_help_states_the_driver_prerequisites(self):
        for name in ("geckodriver", "chromedriver", "Selenium"):
            self.assertIn(name, self.help)


class RequirementsContractTest(unittest.TestCase):
    """A reproducible environment needs every third-party import pinned."""

    def third_party_imports(self) -> set[str]:
        source = BROWSER_TEST.read_text()
        names = set(re.findall(r"(?m)^\s*import\s+([A-Za-z_][\w]*)", source))
        names |= set(re.findall(r"(?m)^\s*from\s+([A-Za-z_][\w]*)\s+import", source))
        local = {path.stem for path in HERE.glob("*.py")}
        return {name for name in names
                if name not in sys.stdlib_module_names and name not in local}

    def test_every_third_party_import_is_pinned(self):
        pinned = {line.split("==")[0].strip()
                  for line in REQUIREMENTS.read_text().splitlines()
                  if line.strip() and not line.startswith("#")}
        imports = self.third_party_imports()
        self.assertIn("selenium", imports, "browser_test.py must still depend on Selenium")
        self.assertLessEqual(imports, pinned, "add the missing import to tests/webui/requirements.txt")

    def test_requirements_are_exact_pins(self):
        for line in REQUIREMENTS.read_text().splitlines():
            if line.strip() and not line.startswith("#"):
                self.assertRegex(line, r"^[A-Za-z0-9_.-]+==[0-9][\w.]*$")


if __name__ == "__main__":
    unittest.main()
