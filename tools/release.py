"""Publish the version commit prepared by the maintainer."""
import argparse
import re
import subprocess

from version import ROOT, next_version, read_version


def git(*args):
    return subprocess.check_output(["git", *args], cwd=ROOT, text=True).strip()


def check_probe_lifetime(commit):
    def probes(ref):
        return set(git("ls-tree", "-d", "--name-only", ref, "probes/").splitlines())

    remaining = probes(commit)
    if not remaining:
        return
    tags = git("tag", "--merged", commit + "^", "--sort=-version:refname").splitlines()
    stable = [tag for tag in tags if re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", tag)]
    if len(stable) < 3:
        return
    for tag in stable[:3]:
        remaining.intersection_update(probes("refs/tags/" + tag))
    if remaining:
        raise SystemExit("Retire probes retained for three releases: " + ", ".join(sorted(remaining)))


def candidate():
    if git("branch", "--show-current") != "master" or git("status", "--porcelain"):
        raise SystemExit("Release requires a clean master checkout")
    commit = git("rev-parse", "HEAD")
    version = read_version(ROOT)
    previous = git("show", f"{commit}^:VERSION")
    allowed = {next_version(previous, part) for part in ("major", "minor", "patch", "dev")}
    if git("show", f"{commit}:VERSION") != version or version not in allowed:
        raise SystemExit("Create the version bump commit before publishing")
    if "-dev." not in version:
        check_probe_lifetime(commit)
    tag = f"v{version}"
    ref = f"refs/tags/{tag}"
    if not git("tag", "--list", tag) or git("cat-file", "-t", ref) != "tag":
        raise SystemExit(f"Missing annotated tag {tag}")
    if git("rev-parse", f"{ref}^{{commit}}") != commit:
        raise SystemExit(f"Conflicting local tag {tag}")
    if git("ls-remote", "--refs", "origin", ref):
        raise SystemExit(f"Already published: {tag}")
    return commit, tag


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--publish", action="store_true")
    args = parser.parse_args()
    subprocess.run(["make", "version-check"], cwd=ROOT, check=True)
    commit, tag = candidate()
    print(f"Release {tag} from {commit} to origin/master", flush=True)
    if not args.publish:
        return
    for target in ("product-single-test", "verify-all"):
        subprocess.run(["make", target], cwd=ROOT, check=True)
        if candidate() != (commit, tag):
            raise SystemExit("Candidate changed during verification")
    ref = f"refs/tags/{tag}"
    obj = git("rev-parse", ref)
    if git("cat-file", "-t", obj) != "tag" or git("rev-parse", f"{obj}^{{commit}}") != commit:
        raise SystemExit("Tag changed during verification")
    git("push", "--atomic", "origin", f"{commit}:refs/heads/master", f"{obj}:{ref}")
    remote = git("ls-remote", "origin", "refs/heads/master", ref, ref + "^{}")
    expected = {"refs/heads/master": commit, ref: obj, ref + "^{}": commit}
    if {name: oid for oid, name in map(str.split, remote.splitlines())} != expected:
        raise SystemExit(f"Push completed but remote refs differ from the candidate: {remote}")
    print(remote)


if __name__ == "__main__":
    main()
