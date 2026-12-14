"""Version commands are exercised through their public CLI seam."""

import os
import shutil
import subprocess
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
TOOL = ROOT / "tools" / "version.py"


class VersionCliTests(unittest.TestCase):
    def run_version(self, root, *arguments):
        return subprocess.run(
            [sys.executable, str(TOOL), "--root", str(root), *arguments],
            cwd=ROOT, text=True, capture_output=True, check=False,
        )

    def write_release(self, root, version="1.2.3"):
        (root / "VERSION").write_text(version + "\n", encoding="utf-8")
        (root / "Cargo.toml").write_text(
            '[workspace]\nmembers = ["crates/demo"]\n\n'
            f'[workspace.package]\nversion = "{version}"\n', encoding="utf-8")
        (root / "crates" / "demo").mkdir(parents=True)
        (root / "crates" / "demo" / "Cargo.toml").write_text(
            '[package]\nname = "demo"\nversion.workspace = true\n', encoding="utf-8")
        (root / "Cargo.lock").write_text(
            'version = 4\n\n[[package]]\nname = "demo"\n'
            f'version = "{version}"\n\n[[package]]\nname = "external"\n'
            'version = "7.8.9"\n', encoding="utf-8")
        (root / "CHANGELOG.md").write_text(
            f"# Changelog\n\n## [{version}] - 2026-12-08\n\n### Added\n- Release.\n",
            encoding="utf-8")

    def write_probes(self, root, version="1.2.3"):
        (root / "probes" / "demo-probe").mkdir(parents=True)
        (root / "probes" / "Cargo.toml").write_text(
            '[workspace]\nmembers = ["demo-probe"]\n\n'
            f'[workspace.package]\nversion = "{version}"\n', encoding="utf-8")
        (root / "probes" / "demo-probe" / "Cargo.toml").write_text(
            '[package]\nname = "demo-probe"\nversion.workspace = true\n', encoding="utf-8")
        (root / "probes" / "Cargo.lock").write_text(
            'version = 4\n\n[[package]]\nname = "demo-probe"\n'
            f'version = "{version}"\n', encoding="utf-8")

    def add_workspace_dependencies(self, root, version):
        manifest = root / "Cargo.toml"
        manifest.write_text(
            manifest.read_text(encoding="utf-8")
            + '\n[workspace.dependencies]\n'
            + f'demo = {{ path = "crates/demo", version = "={version}" }}\n'
            + 'external = "=7.8.9"\n', encoding="utf-8")

    def test_bump_synchronizes_local_path_dependency_versions(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.write_release(root)
            self.add_workspace_dependencies(root, "1.2.3")
            result = self.run_version(root, "bump", "minor")
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            dependencies = tomllib.loads(
                (root / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]["dependencies"]
            self.assertEqual(dependencies["demo"]["version"], "=1.3.0")
            self.assertEqual(dependencies["demo"]["path"], "crates/demo")
            self.assertEqual(dependencies["external"], "=7.8.9")

    def test_check_reports_local_path_dependency_version_drift(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.write_release(root)
            self.add_workspace_dependencies(root, "1.2.3")
            manifest = root / "Cargo.toml"
            manifest.write_text(manifest.read_text(encoding="utf-8").replace(
                'version = "=1.2.3"', 'version = "=1.2.2"'), encoding="utf-8")
            result = self.run_version(root, "check")
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("Cargo.toml", result.stdout + result.stderr)
            self.assertIn("demo", result.stdout + result.stderr)

    def test_check_and_bump_include_the_probe_workspace(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.write_release(root)
            self.write_probes(root)
            checked = self.run_version(root, "check")
            self.assertEqual(checked.returncode, 0, checked.stdout + checked.stderr)
            bumped = self.run_version(root, "bump", "minor")
            self.assertEqual(bumped.returncode, 0, bumped.stdout + bumped.stderr)
            self.assertIn('version = "1.3.0"', (root / "probes/Cargo.toml").read_text(encoding="utf-8"))
            self.assertIn('name = "demo-probe"\nversion = "1.3.0"',
                          (root / "probes/Cargo.lock").read_text(encoding="utf-8"))
            checked = self.run_version(root, "check")
            self.assertEqual(checked.returncode, 0, checked.stdout + checked.stderr)

    def test_check_reports_probe_workspace_and_lock_drift(self):
        mutations = (
            ("probes/Cargo.toml", 'version = "1.2.3"', 'version = "9.9.9"'),
            ("probes/demo-probe/Cargo.toml", "version.workspace = true", 'version = "9.9.9"'),
            ("probes/Cargo.lock", 'version = "1.2.3"', 'version = "9.9.9"'),
        )
        for path, old, new in mutations:
            with self.subTest(path=path), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                self.write_release(root)
                self.write_probes(root)
                target = root / path
                target.write_text(target.read_text(encoding="utf-8").replace(old, new, 1),
                                  encoding="utf-8")
                result = self.run_version(root, "check")
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(path, result.stdout + result.stderr)

    def test_check_accepts_matching_release_files(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.write_release(root)
            result = self.run_version(root, "check")
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertIn("1.2.3", result.stdout)

    def test_check_reports_each_inconsistent_release_source(self):
        mutations = (
            ("Cargo.toml", 'version = "1.2.3"', 'version = "9.9.9"'),
            ("crates/demo/Cargo.toml", "version.workspace = true", 'version = "9.9.9"'),
            ("Cargo.lock", 'version = "1.2.3"', 'version = "9.9.9"'),
            ("CHANGELOG.md", "## [1.2.3]", "## [9.9.9]"),
        )
        for path, old, new in mutations:
            with self.subTest(path=path), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                self.write_release(root)
                target = root / path
                target.write_text(target.read_text(encoding="utf-8").replace(old, new, 1),
                                  encoding="utf-8")
                result = self.run_version(root, "check")
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(path, result.stdout + result.stderr)

    def test_check_validates_lock_even_for_explicit_member_version(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.write_release(root)
            manifest = root / "crates" / "demo" / "Cargo.toml"
            manifest.write_text(manifest.read_text(encoding="utf-8").replace(
                "version.workspace = true", 'version = "1.2.3"'), encoding="utf-8")
            lock = root / "Cargo.lock"
            lock.write_text(lock.read_text(encoding="utf-8").replace(
                'version = "1.2.3"', 'version = "1.2.2"'), encoding="utf-8")
            result = self.run_version(root, "check")
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("Cargo.lock", result.stdout + result.stderr)

    def test_bump_advances_semver_and_adds_changelog_release(self):
        cases = (("patch", "1.2.4"), ("minor", "1.3.0"), ("major", "2.0.0"))
        for part, expected in cases:
            with self.subTest(part=part), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                self.write_release(root)
                result = self.run_version(root, "bump", part)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertEqual((root / "VERSION").read_text(encoding="utf-8"), expected + "\n")
                changelog = (root / "CHANGELOG.md").read_text(encoding="utf-8")
                self.assertIn(f"## [{expected}] - ", changelog)
                self.assertIn("## [1.2.3] - 2026-12-08", changelog)
                self.assertIn(f'version = "{expected}"', (root / "Cargo.toml").read_text(encoding="utf-8"))
                lock = (root / "Cargo.lock").read_text(encoding="utf-8")
                self.assertIn(f'name = "demo"\nversion = "{expected}"', lock)
                self.assertIn('name = "external"\nversion = "7.8.9"', lock)
                checked = self.run_version(root, "check")
                self.assertEqual(checked.returncode, 0, checked.stdout + checked.stderr)
                self.assertEqual(result.stdout, expected + "\n")

    def test_bump_no_cargo_leaves_cargo_files_unchanged(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.write_release(root)
            manifest = (root / "Cargo.toml").read_bytes()
            lock = (root / "Cargo.lock").read_bytes()
            result = self.run_version(root, "bump", "patch", "--no-cargo")
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertEqual((root / "VERSION").read_text(encoding="utf-8"), "1.2.4\n")
            self.assertIn("## [1.2.4] - ", (root / "CHANGELOG.md").read_text(encoding="utf-8"))
            self.assertEqual((root / "Cargo.toml").read_bytes(), manifest)
            self.assertEqual((root / "Cargo.lock").read_bytes(), lock)
            checked = self.run_version(root, "check")
            self.assertNotEqual(checked.returncode, 0)
            self.assertIn("Cargo.toml", checked.stdout + checked.stderr)

    def test_bump_failure_leaves_all_release_files_unchanged(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.write_release(root)
            (root / "Cargo.toml").write_text(
                '[workspace]\nmembers = ["crates/demo"]\n'
                'package = { version = "1.2.3" }\n', encoding="utf-8")
            paths = ("VERSION", "CHANGELOG.md", "Cargo.toml", "Cargo.lock")
            before = {path: (root / path).read_bytes() for path in paths}
            checked = self.run_version(root, "check")
            self.assertEqual(checked.returncode, 0, checked.stdout + checked.stderr)
            result = self.run_version(root, "bump", "patch")
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual({path: (root / path).read_bytes() for path in paths}, before)
            self.assertEqual(list(root.glob(".*.Cargo.*")), [])

    def test_bump_no_cargo_leaves_probe_workspace_unchanged(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.write_release(root)
            self.write_probes(root)
            paths = ("probes/Cargo.toml", "probes/Cargo.lock")
            before = {path: (root / path).read_bytes() for path in paths}
            result = self.run_version(root, "bump", "patch", "--no-cargo")
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertEqual({path: (root / path).read_bytes() for path in paths}, before)
            checked = self.run_version(root, "check")
            self.assertNotEqual(checked.returncode, 0)
            self.assertIn("probes/Cargo.toml", checked.stdout + checked.stderr)

    def test_bump_rejects_unknown_or_prerelease_versions(self):
        for version, part in (("1.2.3", "tiny"), ("1.2.3-rc.1", "patch")):
            with self.subTest(version=version, part=part), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                self.write_release(root, version)
                before = (root / "VERSION").read_bytes()
                result = self.run_version(root, "bump", part)
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual((root / "VERSION").read_bytes(), before)

    def test_make_commits_and_signing_failure(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self.write_release(root, "0.4.1")
            self.write_probes(root, "0.4.1")
            (root / "tools").mkdir()
            shutil.copy(TOOL, root / "tools")
            shutil.copy(ROOT / "mk/release/version.mk", root / "Makefile")
            env = dict(os.environ, GIT_CONFIG_GLOBAL=os.devnull, MAKEFLAGS="")

            def run(*args, ok=True):
                p = subprocess.run(args, cwd=root, env=env, text=True, capture_output=True)
                self.assertEqual(p.returncode == 0, ok, p.stdout + p.stderr)
                return p.stdout.strip()

            run("git", "init")
            run("git", "config", "user.name", "Test")
            run("git", "config", "user.email", "test@example.invalid")
            run("git", "add", ".")
            run("git", "commit", "-m", "base")
            run("ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", "test-key")
            run("git", "config", "gpg.format", "ssh")
            run("git", "config", "user.signingkey", str(root / ".git/test-key"))
            for suffix in ("", ".pub"):
                (root / ("test-key" + suffix)).rename(root / ".git" / ("test-key" + suffix))
            for part, expected in (("dev", "0.4.2-dev.1"), ("dev", "0.4.2-dev.2"),
                                   ("patch", "0.4.2"), ("minor", "0.5.0"), ("major", "1.0.0")):
                run("make", part)
                self.assertEqual(run("git", "show", "HEAD:VERSION"), expected)
                self.assertEqual(run("git", "rev-parse", f"v{expected}^{{}}"), run("git", "rev-parse", "HEAD"))
                self.assertIn("BEGIN SSH SIGNATURE", run("git", "cat-file", "commit", "HEAD"))
                self.assertEqual(run("git", "status", "--porcelain"), "")
            head = run("git", "rev-parse", "HEAD")
            run("git", "config", "commit.gpgsign", "true")
            run("git", "config", "gpg.ssh.program", "false")
            run("make", "patch", ok=False)
            self.assertEqual(run("git", "tag", "-l", "v1.0.1"), "")
            self.assertEqual(run("git", "status", "--porcelain"), "")
            run("git", "config", "commit.gpgsign", "false")
            (root / "scratch").touch()
            run("make", "dev", ok=False)
            run("git", "add", "scratch")
            run("make", "dev", ok=False)
            self.assertEqual(run("git", "status", "--porcelain"), "A  scratch")
            self.assertEqual(run("git", "rev-parse", "HEAD"), head)

    def test_show_prints_the_version_file(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "VERSION").write_text("0.1.0\n", encoding="utf-8")
            result = self.run_version(root, "show")
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertEqual(result.stdout, "0.1.0\n")

    def test_show_rejects_invalid_semver(self):
        invalid = ("1.2", "v1.2.3", "01.2.3", "1.2.3-01", "1.2.3+", "1.2.3\n2.0.0")
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            for version in invalid:
                with self.subTest(version=version):
                    (root / "VERSION").write_text(version + "\n", encoding="utf-8")
                    result = self.run_version(root, "show")
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn("semver", result.stderr.lower())

    def test_show_accepts_semver_prerelease_and_build_metadata(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            for version in ("1.2.3-rc.1", "1.2.3-alpha+build.7"):
                with self.subTest(version=version):
                    (root / "VERSION").write_text(version + "\n", encoding="utf-8")
                    result = self.run_version(root, "show")
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertEqual(result.stdout, version + "\n")


if __name__ == "__main__":
    unittest.main()
