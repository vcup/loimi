"""Exercise the release command against a disposable Git remote."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


class ReleaseCommand(unittest.TestCase):
    def test_publish_user_commit(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "repo"
            root.mkdir()
            env = dict(os.environ, GIT_CONFIG_GLOBAL=os.devnull, PYTHONDONTWRITEBYTECODE="1")

            def run(*args, ok=True):
                p = subprocess.run(args, cwd=root, env=env, capture_output=True, text=True)
                self.assertEqual(p.returncode == 0, ok, p.stdout + p.stderr)
                return p.stdout.strip()

            run("git", "init", "-b", "master")
            run("git", "config", "user.name", "Test")
            run("git", "config", "user.email", "test@example.invalid")
            run("git", "init", "--bare", "../remote")
            run("git", "remote", "add", "origin", "../remote")
            source = Path(__file__).resolve().parents[1]
            (root / "tools").mkdir()
            for name in ("release.py", "version.py"):
                shutil.copy(source / "tools" / name, root / "tools")
            (root / "Makefile").write_text("version-check product-single-test verify-all:\n\t@test ! -f ../fail\n")
            version = root / "VERSION"
            probe = root / "probes/example/main.rs"
            probe.parent.mkdir(parents=True)
            probe.touch()
            run("git", "add", ".")
            for tag in ("v0.2.0", "v0.3.0-dev.1", "v0.3.0"):
                version.write_text(tag[1:] + "\n")
                run("git", "add", "VERSION")
                run("git", "commit", "-m", tag)
                run("git", "tag", tag)
            version.write_text("0.4.0\n")
            run("git", "add", ".")
            run("git", "commit", "-m", "base")
            run("git", "tag", "-a", "v0.4.0", "-m", "third")
            run("python3", "tools/release.py")
            version.write_text("0.3.0\n")
            run("git", "commit", "-am", "downgrade")
            run("python3", "tools/release.py", ok=False)
            version.write_text("0.4.1\n")
            run("git", "commit", "--amend", "-am", "release")
            run("git", "tag", "-a", "v0.4.1", "-m", "fourth")
            run("python3", "tools/release.py", ok=False)
            run("git", "tag", "-d", "v0.4.1")
            probe.unlink()
            run("git", "commit", "--amend", "-am", "retire probe")
            commit = run("git", "rev-parse", "HEAD")
            cmd = ("python3", "tools/release.py")
            run(*cmd, ok=False)
            run("git", "tag", "-a", "v0.4.1", "-m", "release")
            run(*cmd)
            fail = root.parent / "fail"
            fail.touch()
            run(*cmd, "--publish", ok=False)
            self.assertEqual(run("git", "ls-remote", "origin"), "")
            fail.unlink()
            run(*cmd, "--publish")
            refs = run("git", "ls-remote", "origin")
            self.assertIn(commit + "\trefs/heads/master", refs)
            self.assertIn(commit + "\trefs/tags/v0.4.1^{}", refs)
            run(*cmd, "--publish", ok=False)
            version.write_text("0.4.2-dev.1\n")
            run("git", "commit", "-am", "dev")
            run("git", "tag", "-a", "v0.4.2-dev.1", "-m", "dev")
            self.assertIn("v0.4.2-dev.1", run(*cmd))
            run("git", "commit", "--amend", "-m", "rewritten")
            run(*cmd, ok=False)
