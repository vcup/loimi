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
        raise SystemExit("Release requires a clean master checkout. Run make version to inspect the checkout.")
    commit = git("rev-parse", "HEAD")
    version = read_version(ROOT)
    previous = git("show", f"{commit}^:VERSION")
    allowed = {next_version(previous, part) for part in ("major", "minor", "patch", "dev")}
    if git("show", f"{commit}:VERSION") != version or version not in allowed:
        raise SystemExit("Run make version, choose make major, minor, patch or dev, then obtain independent approvals before publishing.")
    if "-dev." not in version:
        check_probe_lifetime(commit)
    tag = f"v{version}"
    ref = f"refs/tags/{tag}"
    if not git("tag", "--list", tag) or git("cat-file", "-t", ref) != "tag":
        raise SystemExit(f"Missing annotated tag {tag}. Restore the local tag on the version commit before retrying make release.")
    obj = git("rev-parse", ref)
    if git("cat-file", "-t", obj) != "tag" or git("rev-parse", f"{obj}^{{commit}}") != commit:
        raise SystemExit(f"Conflicting local tag {tag}. Check HEAD and the approved commit before retrying.")
    return commit, tag, obj


def published(commit, tag, obj):
    ref = f"refs/tags/{tag}"
    expected = {"refs/heads/master": commit, ref: obj, ref + "^{}": commit}
    try:
        output = git("ls-remote", "origin", *expected)
    except subprocess.CalledProcessError:
        raise SystemExit("Cannot verify origin. Check connectivity and retry make release without bumping again.")
    remote = {name: oid for oid, name in map(str.split, output.splitlines())}
    if remote == expected:
        return True
    if ref in remote or ref + "^{}" in remote:
        raise SystemExit(f"Remote {tag} or origin/master conflicts with {commit}. Inspect origin before retrying.")
    master = remote.get("refs/heads/master")
    if master and subprocess.run(["git", "--no-lazy-fetch", "merge-base", "--is-ancestor", master, commit],
                                 cwd=ROOT, stderr=subprocess.DEVNULL).returncode:
        raise SystemExit("Cannot confirm a fast-forward from origin/master. Inspect remote history before retrying.")
    return False


def verify(target):
    try:
        subprocess.run(["make", target], cwd=ROOT, check=True)
    except subprocess.CalledProcessError:
        raise SystemExit(f"make {target} failed. Fix the reported issue and retry make release. "
                         "If HEAD changes, run make review-candidate again and renew approvals.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--publish", action="store_true")
    args = parser.parse_args()
    verify("version-check")
    initial = candidate()
    commit, tag, obj = initial
    if published(*initial):
        print(f"Already published {tag} at {commit} on origin/master. No push needed.")
        return
    print(f"Release {tag} from {commit} to origin/master", flush=True)
    if not args.publish:
        return
    for target in ("product-single-test", "verify-all"):
        verify(target)
        if candidate() != initial:
            raise SystemExit("Candidate changed during verification. Run make version and renew review before retrying.")
        if published(*initial):
            print(f"Already published {tag} at {commit} on origin/master. No push needed.")
            return
    try:
        git("push", "--atomic", "origin", f"{commit}:refs/heads/master", f"{obj}:refs/tags/{tag}")
    except subprocess.CalledProcessError:
        raise SystemExit("Atomic push failed or was interrupted. Check origin and retry make release without bumping again.")
    if not published(*initial):
        raise SystemExit(f"Cannot confirm {tag} on origin. Inspect remote refs and retry make release without bumping again.")
    print(f"Published {tag} at {commit} on origin/master.")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        raise SystemExit(f"Release preflight failed. Run make version to inspect the checkout. {error}")
