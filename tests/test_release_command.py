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
                return p.stdout.strip() if ok else p.stderr.strip()

            run("git", "init", "-b", "master")
            run("git", "config", "user.name", "Test")
            run("git", "config", "user.email", "test@example.invalid")
            run("git", "init", "--bare", "../remote")
            run("git", "remote", "add", "origin", "../remote")
            source = Path(__file__).resolve().parents[1]
            (root / "tools").mkdir()
            for name in ("release.py", "version.py"):
                shutil.copy(source / "tools" / name, root / "tools")
            (root / "Makefile").write_text(
                "version-check product-single-test verify-all:\n"
                "\t@echo $@ >> ../steps\n"
                "\t@test ! -f ../fail-$@\n"
                "\t@if test $@ = product-single-test && test -f ../retag; then git tag -fa v0.4.1 -m replaced; fi\n")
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
            steps = root.parent / "steps"
            fail = root.parent / "fail-verify-all"
            fail.touch()
            self.assertIn("retry make release", run(*cmd, "--publish", ok=False))
            self.assertEqual(run("git", "ls-remote", "origin"), "")
            fail.unlink()
            retag = root.parent / "retag"
            retag.touch()
            self.assertIn("Candidate changed", run(*cmd, "--publish", ok=False))
            self.assertEqual(run("git", "ls-remote", "origin"), "")
            retag.unlink()
            reject = root.parent / "remote/hooks/pre-receive"
            reject.write_text("#!/bin/sh\nexit 1\n")
            reject.chmod(0o755)
            self.assertIn("retry make release without bumping", run(*cmd, "--publish", ok=False))
            self.assertEqual(run("git", "ls-remote", "origin"), "")
            reject.unlink()
            steps.write_text("")
            run(*cmd, "--publish")
            self.assertEqual(steps.read_text().splitlines(), ["version-check", "product-single-test", "verify-all"])
            refs = run("git", "ls-remote", "origin")
            self.assertIn(commit + "\trefs/heads/master", refs)
            self.assertIn(commit + "\trefs/tags/v0.4.1^{}", refs)
            steps.write_text("")
            hook = root / ".git/hooks/pre-push"
            hook.write_text("#!/bin/sh\ntouch ../pushed\nexit 1\n")
            hook.chmod(0o755)
            self.assertIn("Already published", run(*cmd, "--publish"))
            self.assertEqual(steps.read_text().splitlines(), ["version-check"])
            self.assertFalse((root.parent / "pushed").exists())
            run("git", "--git-dir=../remote", "update-ref", "refs/heads/master", commit + "^")
            self.assertIn("conflicts", run(*cmd, "--publish", ok=False))
            run("git", "--git-dir=../remote", "update-ref", "refs/heads/master", commit)
            run("git", "tag", "-fa", "v0.4.1", "-m", "different annotation")
            self.assertIn("conflicts", run(*cmd, "--publish", ok=False))
            self.assertFalse((root.parent / "pushed").exists())
            version.write_text("0.4.2-dev.1\n")
            run("git", "commit", "-am", "dev")
            run("git", "tag", "-a", "v0.4.2-dev.1", "-m", "dev")
            self.assertIn("v0.4.2-dev.1", run(*cmd))
            tree = run("git", "rev-parse", "HEAD^{tree}")
            divergent = run("git", "commit-tree", tree, "-m", "unrelated")
            run("git", "push", "--no-verify", "origin", f"{divergent}:refs/heads/alternate")
            run("git", "--git-dir=../remote", "update-ref", "refs/heads/master", divergent)
            self.assertIn("fast-forward", run(*cmd, "--publish", ok=False))
            self.assertFalse((root.parent / "pushed").exists())
            run("git", "--git-dir=../remote", "update-ref", "refs/heads/master", commit)
            run("git", "commit", "--amend", "-m", "rewritten")
            run(*cmd, ok=False)
