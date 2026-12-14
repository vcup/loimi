#!/usr/bin/env python3
"""Show and validate the Loimi release version."""

import argparse
import os
import re
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
SEMVER = re.compile(
    r"^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)"
    r"(?:-((?:0|[1-9][0-9]*|[0-9]*[A-Za-z-][0-9A-Za-z-]*)"
    r"(?:\.(?:0|[1-9][0-9]*|[0-9]*[A-Za-z-][0-9A-Za-z-]*))*))?"
    r"(?:\+([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?$"
)


def read_version(root):
    version = (root / "VERSION").read_text(encoding="utf-8").strip()
    if not SEMVER.fullmatch(version):
        raise ValueError(f"VERSION is not valid semver: {version!r}")
    return version


def check_workspace_release(root, version, errors):
    manifest = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]
    cargo_version = manifest["package"]["version"]
    if cargo_version != version:
        errors.append(f"Cargo.toml: workspace.package.version is {cargo_version}, expected {version}")
    for name, dependency_version in local_path_dependency_versions(manifest).items():
        if dependency_version != f"={version}":
            errors.append(
                f"Cargo.toml: workspace.dependencies.{name}.version is "
                f"{dependency_version}, expected ={version}")
    lock = tomllib.loads((root / "Cargo.lock").read_text(encoding="utf-8"))
    locked = {item["name"]: item.get("version") for item in lock.get("package", [])}
    for member in manifest.get("members", []):
        path = root / member / "Cargo.toml"
        package = tomllib.loads(path.read_text(encoding="utf-8")).get("package", {})
        name = package.get("name", member)
        member_version = package.get("version")
        if member_version not in (None, {"workspace": True}) and member_version != version:
            errors.append(f"{path.relative_to(root)}: package.version is {member_version}, expected {version}")
        if locked.get(name) != version:
            errors.append(f"Cargo.lock: {name} is {locked.get(name)}, expected {version}")


def check_release(root):
    version = read_version(root)
    errors = []
    try:
        check_workspace_release(root, version, errors)
    except (OSError, KeyError, TypeError, ValueError, tomllib.TOMLDecodeError) as error:
        errors.append(f"Cargo metadata: {error}")
    changelog = (root / "CHANGELOG.md").read_text(encoding="utf-8")
    if not re.search(rf"^## \[{re.escape(version)}\](?:\s|$)", changelog, re.MULTILINE):
        errors.append(f"CHANGELOG.md: missing release heading ## [{version}]")
    return version, errors


def next_version(version, part):
    base, marker, dev = version.partition("-dev.")
    if not SEMVER.fullmatch(version) or "-" in base or "+" in base or (marker and not dev.isdecimal()):
        raise ValueError("expected a stable version or a -dev.N prerelease")
    major, minor, patch = map(int, base.split("."))
    if part == "dev":
        return f"{base}-dev.{int(dev) + 1}" if dev else f"{major}.{minor}.{patch + 1}-dev.1"
    if part == "patch" and dev:
        return base
    if part == "major":
        return f"{major + 1}.0.0"
    if part == "minor":
        return f"{major}.{minor + 1}.0"
    if part == "patch":
        return f"{major}.{minor}.{patch + 1}"
    raise ValueError(f"unknown bump part: {part}")


def local_path_dependency_versions(workspace):
    return {
        name: dependency["version"]
        for name, dependency in workspace.get("dependencies", {}).items()
        if isinstance(dependency, dict) and "path" in dependency and "version" in dependency
    }


def update_local_path_dependency_versions(section, names, version):
    for name in names:
        key = rf'(?:{re.escape(name)}|"{re.escape(name)}"|\'{re.escape(name)}\')'
        pattern = re.compile(
            rf'(?ms)^(?P<prefix>[ \t]*{key}[ \t]*=[ \t]*\{{.*?\bversion[ \t]*=[ \t]*)'
            r'(?P<quote>["\'])[^"\']*(?P=quote)')
        section, count = pattern.subn(
            lambda match: f"{match.group('prefix')}{match.group('quote')}={version}{match.group('quote')}",
            section, count=1)
        if count != 1:
            raise ValueError(f"failed to update workspace.dependencies.{name}.version")
    return section


def workspace_package_names(root, workspace):
    names = set()
    for member in workspace.get("members", []):
        path = root / member / "Cargo.toml"
        package = tomllib.loads(path.read_text(encoding="utf-8")).get("package", {})
        if "name" in package:
            names.add(package["name"])
    return names


def replace_toml_version(text, version):
    pattern = re.compile(r"(?m)^(\s*version\s*=\s*)([\"'])[^\"']*\2")
    updated, count = pattern.subn(lambda match: f"{match.group(1)}{match.group(2)}{version}{match.group(2)}",
                                  text, count=1)
    if count != 1:
        raise ValueError("expected exactly one TOML package version")
    return updated


def cargo_updates(root, old_version, new_version):
    manifest_path = root / "Cargo.toml"
    manifest = manifest_path.read_text(encoding="utf-8")
    workspace = tomllib.loads(manifest)["workspace"]
    if workspace["package"]["version"] != old_version:
        raise ValueError("Cargo.toml workspace version changed before bump")
    section = re.search(r"(?ms)^\[workspace\.package\][^\n]*\n.*?(?=^\[|\Z)", manifest)
    if section is None:
        raise ValueError("Cargo.toml is missing [workspace.package]")
    updated_manifest = (manifest[:section.start()]
                        + replace_toml_version(section.group(0), new_version)
                        + manifest[section.end():])
    local_versions = local_path_dependency_versions(workspace)
    if local_versions:
        dependency_section = re.search(
            r"(?ms)^\[workspace\.dependencies\][^\n]*\n.*?(?=^\[|\Z)", updated_manifest)
        if dependency_section is None:
            raise ValueError("Cargo.toml is missing [workspace.dependencies]")
        updated_section = update_local_path_dependency_versions(
            dependency_section.group(0), local_versions, new_version)
        updated_manifest = (updated_manifest[:dependency_section.start()]
                            + updated_section + updated_manifest[dependency_section.end():])
    updated_workspace = tomllib.loads(updated_manifest)["workspace"]
    if updated_workspace["package"]["version"] != new_version:
        raise ValueError("failed to update Cargo.toml workspace version")
    if any(dependency_version != f"={new_version}"
           for dependency_version in local_path_dependency_versions(updated_workspace).values()):
        raise ValueError("failed to update Cargo.toml local path dependency versions")

    lock_path = root / "Cargo.lock"
    lock = lock_path.read_text(encoding="utf-8")
    names = workspace_package_names(root, workspace)
    found = set()

    def update_package(match):
        block = match.group(0)
        package = tomllib.loads(block)["package"][0]
        if package["name"] not in names:
            return block
        found.add(package["name"])
        return replace_toml_version(block, new_version)

    updated_lock = re.sub(r"(?ms)^\[\[package\]\][^\n]*\n.*?(?=^\[\[package\]\]|\Z)",
                          update_package, lock)
    missing = names - found
    if missing:
        raise ValueError(f"Cargo.lock is missing workspace packages: {', '.join(sorted(missing))}")
    locked = {item["name"]: item.get("version")
              for item in tomllib.loads(updated_lock).get("package", [])}
    if any(locked.get(name) != new_version for name in names):
        raise ValueError("failed to update Cargo.lock workspace package versions")
    return {manifest_path: updated_manifest, lock_path: updated_lock}


def stage_text(path, content):
    descriptor, name = tempfile.mkstemp(dir=path.parent, prefix=f".{path.name}.")
    temporary = Path(name)
    try:
        with os.fdopen(descriptor, "wb") as stream:
            stream.write(content)
            stream.flush()
            os.fsync(stream.fileno())
        temporary.chmod(path.stat().st_mode & 0o777)
    except BaseException:
        temporary.unlink(missing_ok=True)
        raise
    return temporary


def replace_files(updates):
    """Commit staged UTF-8 files together, restoring originals on replacement failure."""
    originals = {path: path.read_bytes() for path in updates}
    staged = {}
    replaced = []
    try:
        for path, text in updates.items():
            staged[path] = stage_text(path, text.encode("utf-8"))
        for path in updates:
            os.replace(staged[path], path)
            replaced.append(path)
    except BaseException as error:
        rollback_errors = []
        for path in reversed(replaced):
            try:
                restore = stage_text(path, originals[path])
                os.replace(restore, path)
            except BaseException as rollback_error:
                rollback_errors.append(f"{path}: {rollback_error}")
        if rollback_errors:
            raise RuntimeError(f"{error}; rollback failed: {'; '.join(rollback_errors)}") from error
        raise
    finally:
        for temporary in staged.values():
            temporary.unlink(missing_ok=True)


def commit_release(root, updates, bumped):
    def git(*args):
        return subprocess.check_output(["git", *args], cwd=root, text=True).strip()

    head = git("rev-parse", "HEAD")
    tag = f"v{bumped}"
    if git("tag", "--list", tag):
        raise ValueError(f"Tag {tag} already exists")
    if git("status", "--porcelain", "--untracked-files=all", "--ignore-submodules=none"):
        raise ValueError("version commit requires a clean working tree and index")
    paths = [str(path.relative_to(root)) for path in updates]
    git("ls-files", "--error-unmatch", "--", *paths)
    originals = {path: path.read_bytes() for path in updates}
    replace_files(updates)
    try:
        _, errors = check_release(root)
        if errors:
            raise ValueError("; ".join(errors))
        subprocess.run(["git", "commit", "-S", "--only", "-m", f"chore(release): {tag}", "--", *paths],
                       cwd=root, check=True)
        commit = git("rev-parse", "HEAD")
        if git("show", f"{commit}:VERSION") != bumped:
            raise ValueError("Version commit changed before tagging")
        try:
            subprocess.run(["git", "tag", "-a", tag, commit, "-m", f"Loimi {tag}"],
                           cwd=root, check=True)
        except subprocess.CalledProcessError as error:
            raise ValueError(f"已提交 {commit}，标签 {tag} 创建失败。请核对后补建附注标签，勿重复升版。") from error
    except BaseException:
        # Preserve edits by hooks and never undo a commit that already landed.
        if git("rev-parse", "HEAD") == head:
            for path, text in updates.items():
                if path.is_file() and path.read_bytes() == text.encode("utf-8"):
                    os.replace(stage_text(path, originals[path]), path)
        raise


def bump_release(root, part, include_cargo=True, commit=False):
    version, errors = check_release(root)
    if errors:
        raise ValueError("; ".join(errors))
    bumped = next_version(version, part)
    # Render the prospective release commit before publishing any files.
    changelog = subprocess.check_output(
        [os.environ.get("GIT_CLIFF", "git-cliff"), "--config", "cliff.toml",
         "--with-commit", f"chore(release): v{bumped}"],
        cwd=root, encoding="utf-8", env=dict(os.environ, LOIMI_NEXT_VERSION=bumped))
    if changelog.splitlines().count(f"## [{bumped}]") != 1:
        raise ValueError(f"git-cliff did not produce one release for {bumped}")
    updates = {root / "VERSION": bumped + "\n", root / "CHANGELOG.md": changelog}
    if include_cargo:
        updates.update(cargo_updates(root, version, bumped))
    if commit:
        print(f"本地签名升版 {version} → {bumped}，目标标签 v{bumped}", flush=True)
        commit_release(root, updates, bumped)
    else:
        replace_files(updates)
    return bumped


PARTS = ("patch", "dev", "minor", "major")


def version_choices(version):
    return "  ".join(f"{part} → {next_version(version, part)}" for part in PARTS)


def preview_changes(root, *, strict=False):
    try:
        # Bound the preview by version, even when adjacent tags share a timestamp.
        tag = f"v{read_version(root)}"
        tagged = subprocess.check_output(["git", "tag", "--list", tag], cwd=root)
        scope = f"refs/tags/{tag}..HEAD" if tagged else "--unreleased"
        preview = subprocess.check_output(
            [os.environ.get("GIT_CLIFF", "git-cliff"), "--config", "cliff.toml",
             scope, "--strip", "all"], cwd=root, encoding="utf-8", stderr=None if strict else subprocess.PIPE)
    except FileNotFoundError:
        if strict:
            raise
        return "未找到 git-cliff，请运行 make changelog-install。"
    except (OSError, subprocess.CalledProcessError):
        if strict:
            raise
        return "预览失败，请运行 make changelog-preview 查看详情。"
    return preview.strip().removeprefix("## [Unreleased]").strip() or "暂无未发布记录。"


def show_status(root):
    def git(*args):
        return subprocess.check_output(["git", "--no-optional-locks", *args], cwd=root, text=True).strip()

    version = read_version(root)
    branch = git("branch", "--show-current")
    dirty = git("status", "--porcelain", "--untracked-files=all", "--ignore-submodules=none")
    head = git("rev-parse", "HEAD")
    tag = f"v{version}"
    ref = f"refs/tags/{tag}"
    tagged = bool(git("tag", "--list", tag))
    matches = tagged and git("rev-parse", f"{ref}^{{}}") == head
    annotated = matches and git("cat-file", "-t", ref) == "tag"
    if matches:
        state = "指向 HEAD" if annotated else "指向 HEAD，但缺少附注"
    else:
        state = "未指向 HEAD" if tagged else "本地不存在"
    print(f"VERSION {version}    {branch or '分离 HEAD'} @ {head[:12]}")
    print(f"工作树 {'有未提交改动' if dirty else '干净'}    本地标签 {tag} {state}")
    print(f"可选版本  {version_choices(version)}")
    print(f"\n未发布变更（仅已提交）\n{preview_changes(root)}")
    if dirty:
        step = "先处理未提交改动，再运行 make version。"
    elif branch != "master":
        step = "请在 master 上确认待发布提交。"
    elif annotated:
        step = "当前标签已就绪。评审获批后运行 make release。"
    elif matches or git("log", "-1", "--format=%s") == f"chore(release): {tag}":
        step = "核对当前升版提交和附注标签，勿重复升版。"
    else:
        step = "选择 make major、make minor、make patch 或 make dev。"
    print(f"\n下一步  {step}")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("preview")
    commands.add_parser("status", help="inspect local release state and pending changes")
    commands.add_parser("show", help="print VERSION")
    commands.add_parser("check", help="check VERSION, Cargo metadata and CHANGELOG agree")
    bump = commands.add_parser("bump", help="bump release files and synchronize Cargo metadata")
    bump.add_argument("part", choices=PARTS)
    bump.add_argument("--commit", action="store_true")
    bump.add_argument("--no-cargo", action="store_true",
                      help="leave Cargo.toml and Cargo.lock unchanged")
    args = parser.parse_args(argv)
    try:
        if args.command == "preview":
            print(preview_changes(args.root, strict=True))
            return 0
        if args.command == "status":
            show_status(args.root)
            return 0
        if args.command == "check":
            version, errors = check_release(args.root)
        elif args.command == "bump":
            version = bump_release(args.root, args.part, include_cargo=not args.no_cargo, commit=args.commit)
            if args.commit:
                print(f"已在本地签名提交并创建标签 v{version}，尚未推送。")
            else:
                print(version)
            return 0
        else:
            version, errors = read_version(args.root), []
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.error(str(error))
    if errors:
        for error in errors:
            print(error, file=sys.stderr)
        return 1
    print(f"Release version {version}: consistent" if args.command == "check" else version)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
