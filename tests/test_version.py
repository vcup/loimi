"""Version commands are exercised through their public CLI seam."""

import json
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
LOCAL_CLIFF = ROOT / "target/release-tools/bin/git-cliff"
CLIFF = os.environ.get("GIT_CLIFF", str(LOCAL_CLIFF) if LOCAL_CLIFF.exists() else "git-cliff")


class VersionCliTests(unittest.TestCase):
    def run_version(self, root, *arguments):
        return subprocess.run(
            [sys.executable, str(TOOL), "--root", str(root), *arguments],
            cwd=ROOT, text=True, capture_output=True, check=False,
            env=dict(os.environ, GIT_CLIFF=CLIFF),
        )

    def write_release(self, root, version="1.2.3"):
        shutil.copy(ROOT / "cliff.toml", root)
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

    def seed_history(self, root):
        def git(*args):
            subprocess.run(["git", "-c", "user.name=Test", "-c", "user.email=test@example.invalid",
                            "-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false", *args],
                           cwd=root, check=True, capture_output=True)
        git("init")
        git("add", ".")
        git("commit", "-m", "feat: historical entry")
        git("tag", "v1.2.3")
        git("commit", "--allow-empty", "-m", "fix: retain DNS settings")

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
            self.seed_history(root)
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
                self.seed_history(root)
                result = self.run_version(root, "bump", part)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertEqual((root / "VERSION").read_text(encoding="utf-8"), expected + "\n")
                changelog = (root / "CHANGELOG.md").read_text(encoding="utf-8")
                self.assertIn(f"## [{expected}]", changelog)
                self.assertIn("retain dns settings", changelog.lower())
                self.assertEqual(changelog.lower().count("historical entry"), 1)
                self.assertIn("## [1.2.3]", changelog)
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
            self.seed_history(root)
            manifest = (root / "Cargo.toml").read_bytes()
            lock = (root / "Cargo.lock").read_bytes()
            result = self.run_version(root, "bump", "patch", "--no-cargo")
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertEqual((root / "VERSION").read_text(encoding="utf-8"), "1.2.4\n")
            self.assertIn("## [1.2.4]", (root / "CHANGELOG.md").read_text(encoding="utf-8"))
            self.assertEqual((root / "Cargo.toml").read_bytes(), manifest)
            self.assertEqual((root / "Cargo.lock").read_bytes(), lock)
            checked = self.run_version(root, "check")
            self.assertNotEqual(checked.returncode, 0)
            self.assertIn("Cargo.toml", checked.stdout + checked.stderr)

    def test_bump_failure_leaves_all_release_files_unchanged(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.write_release(root)
            self.seed_history(root)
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

    def test_bump_rejects_unknown_or_prerelease_versions(self):
        for version, part in (("1.2.3", "tiny"), ("1.2.3-rc.1", "patch")):
            with self.subTest(version=version, part=part), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                self.write_release(root, version)
                before = (root / "VERSION").read_bytes()
                result = self.run_version(root, "bump", part)
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual((root / "VERSION").read_bytes(), before)

    def test_status_is_read_only_and_works_without_git_cliff(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self.write_release(root, "1.2.4-dev.2")
            self.seed_history(root)
            before = (root / ".git/index").read_bytes()
            result = self.run_version(root, "status")
            self.assertEqual(result.returncode, 0, result.stderr)
            for text in ("1.2.4-dev.2", "patch → 1.2.4", "dev → 1.2.4-dev.3",
                         "minor → 1.3.0", "major → 2.0.0", "retain DNS settings", "干净"):
                self.assertIn(text, result.stdout)
            (root / "scratch").touch()
            result = subprocess.run([sys.executable, str(TOOL), "--root", str(root), "status"], cwd=root,
                                    env=dict(os.environ, GIT_CLIFF=str(root / "missing")),
                                    capture_output=True, text=True, check=True)
            self.assertIn("git-cliff", result.stdout)
            self.assertIn("未提交改动", result.stdout)
            self.assertEqual(before, (root / ".git/index").read_bytes())

    def test_make_commits_and_signing_failure(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self.write_release(root, "0.4.1")
            (root / "tools").mkdir()
            (root / ".gitignore").write_text("artifacts/\n__pycache__/\n", encoding="utf-8")
            for script in (TOOL, ROOT / "tools/review_candidate.py", ROOT / "tools/verify.py"):
                shutil.copy(script, root / "tools")
            shutil.copy(ROOT / "mk/release/version.mk", root / "Makefile")
            env = dict(os.environ, GIT_CONFIG_GLOBAL=os.devnull, MAKEFLAGS="", GIT_CLIFF=CLIFF)

            def run(*args, ok=True):
                p = subprocess.run(args, cwd=root, env=env, text=True, capture_output=True)
                self.assertEqual(p.returncode == 0, ok, p.stdout + p.stderr)
                return p.stdout.strip()

            run("git", "init")
            run("git", "config", "user.name", "Test")
            run("git", "config", "user.email", "test@example.invalid")
            run("git", "add", ".")
            run("git", "commit", "-m", "base")
            run("git", "tag", "v0.4.1")
            run("ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", "test-key")
            run("git", "config", "gpg.format", "ssh")
            run("git", "config", "user.signingkey", str(root / ".git/test-key"))
            for suffix in ("", ".pub"):
                (root / ("test-key" + suffix)).rename(root / ".git" / ("test-key" + suffix))
            for part, expected in (("dev", "0.4.2-dev.1"), ("dev", "0.4.2-dev.2"),
                                   ("patch", "0.4.2"), ("minor", "0.5.0"), ("major", "1.0.0")):
                # Exercise consecutive tags with identical timestamps.
                env["GIT_COMMITTER_DATE"] = "1900000000 +0000"
                run("git", "commit", "--allow-empty", "-m", f"feat: deliver {expected}")
                preview = run("make", "changelog-preview")
                self.assertIn(f"deliver {expected}", preview)
                self.assertEqual(preview.count("deliver "), 1)
                run("make", part)
                receipt = json.loads((root / "artifacts/review/candidate.json").read_text())
                self.assertEqual(receipt["commit"], run("git", "rev-parse", "HEAD"))
                self.assertIn(f"v{expected} 指向 HEAD", run("make", "version"))
                run("make", "changelog-check")
                self.assertNotIn("deliver ", run("make", "changelog-preview"))
                self.assertEqual(run("git", "show", "HEAD:VERSION"), expected)
                self.assertEqual(run("git", "rev-parse", f"v{expected}^{{}}"), run("git", "rev-parse", "HEAD"))
                self.assertIn("BEGIN SSH SIGNATURE", run("git", "cat-file", "commit", "HEAD"))
                self.assertEqual(run("git", "status", "--porcelain"), "")
            history = root / "CHANGELOG.md"
            original = history.read_bytes()
            run("make", "changelog", "GIT_CLIFF=false", ok=False)
            self.assertEqual(history.read_bytes(), original)
            history.write_text("drift\n", encoding="utf-8")
            run("make", "changelog-check", ok=False)
            run("make", "changelog")
            self.assertEqual(history.read_bytes(), original)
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
