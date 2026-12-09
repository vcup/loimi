#!/usr/bin/env python3
"""Show and validate the Loimi release version."""

import argparse
import os
import re
import sys
import tempfile
import tomllib
from datetime import datetime, timezone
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


def check_workspace_release(root, prefix, version, errors):
    base = root / prefix
    manifest = tomllib.loads((base / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]
    cargo_version = manifest["package"]["version"]
    if cargo_version != version:
        errors.append(f"{prefix}Cargo.toml: workspace.package.version is {cargo_version}, expected {version}")
    for name, dependency_version in local_path_dependency_versions(manifest).items():
        if dependency_version != f"={version}":
            errors.append(
                f"{prefix}Cargo.toml: workspace.dependencies.{name}.version is "
                f"{dependency_version}, expected ={version}")
    lock = tomllib.loads((base / "Cargo.lock").read_text(encoding="utf-8"))
    locked = {item["name"]: item.get("version") for item in lock.get("package", [])}
    for member in manifest.get("members", []):
        path = base / member / "Cargo.toml"
        package = tomllib.loads(path.read_text(encoding="utf-8")).get("package", {})
        name = package.get("name", member)
        member_version = package.get("version")
        if member_version not in (None, {"workspace": True}) and member_version != version:
            errors.append(f"{path.relative_to(root)}: package.version is {member_version}, expected {version}")
        if locked.get(name) != version:
            errors.append(f"{prefix}Cargo.lock: {name} is {locked.get(name)}, expected {version}")


def check_release(root):
    version = read_version(root)
    errors = []
    try:
        check_workspace_release(root, "", version, errors)
        if (root / "probes/Cargo.toml").is_file():
            check_workspace_release(root, "probes/", version, errors)
    except (OSError, KeyError, TypeError, ValueError, tomllib.TOMLDecodeError) as error:
        errors.append(f"Cargo metadata: {error}")
    changelog = (root / "CHANGELOG.md").read_text(encoding="utf-8")
    if not re.search(rf"^## \[{re.escape(version)}\](?:\s|$)", changelog, re.MULTILINE):
        errors.append(f"CHANGELOG.md: missing release heading ## [{version}]")
    return version, errors


def next_version(version, part):
    if "-" in version or "+" in version:
        raise ValueError("bump requires a stable version without prerelease or build metadata")
    major, minor, patch = map(int, version.split("."))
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


def cargo_updates(root, old_version, new_version, prefix=""):
    base = root / prefix
    manifest_path = base / "Cargo.toml"
    manifest = manifest_path.read_text(encoding="utf-8")
    workspace = tomllib.loads(manifest)["workspace"]
    if workspace["package"]["version"] != old_version:
        raise ValueError(f"{prefix}Cargo.toml workspace version changed before bump")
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

    lock_path = base / "Cargo.lock"
    lock = lock_path.read_text(encoding="utf-8")
    names = workspace_package_names(base, workspace)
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


def bump_release(root, part, include_cargo=True):
    version, errors = check_release(root)
    if errors:
        raise ValueError("; ".join(errors))
    bumped = next_version(version, part)
    changelog_path = root / "CHANGELOG.md"
    changelog = changelog_path.read_text(encoding="utf-8")
    if re.search(rf"^## \[{re.escape(bumped)}\](?:\s|$)", changelog, re.MULTILINE):
        raise ValueError(f"CHANGELOG.md already contains release {bumped}")
    release = (f"## [{bumped}] - {datetime.now(timezone.utc).date().isoformat()}\n\n"
               f"### Changed\n\n- Bump version to {bumped}.\n\n")
    heading = re.search(r"^## \[", changelog, re.MULTILINE)
    if heading:
        changelog = changelog[:heading.start()] + release + changelog[heading.start():]
    else:
        changelog = changelog.rstrip() + "\n\n" + release
    updates = {root / "VERSION": bumped + "\n", changelog_path: changelog}
    if include_cargo:
        updates.update(cargo_updates(root, version, bumped))
        if (root / "probes/Cargo.toml").is_file():
            updates.update(cargo_updates(root, version, bumped, prefix="probes/"))
    replace_files(updates)
    return bumped


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("show", help="print VERSION")
    commands.add_parser("check", help="check VERSION, Cargo metadata and CHANGELOG agree")
    bump = commands.add_parser("bump", help="bump release files and synchronize Cargo metadata")
    bump.add_argument("part", choices=("major", "minor", "patch"))
    bump.add_argument("--no-cargo", action="store_true",
                      help="leave Cargo.toml and Cargo.lock unchanged")
    args = parser.parse_args(argv)
    try:
        if args.command == "check":
            version, errors = check_release(args.root)
        elif args.command == "bump":
            version, errors = bump_release(args.root, args.part, include_cargo=not args.no_cargo), []
        else:
            version, errors = read_version(args.root), []
    except (OSError, ValueError) as error:
        parser.error(str(error))
    if errors:
        for error in errors:
            print(error, file=sys.stderr)
        return 1
    print(f"Release version {version}: consistent" if args.command == "check" else version)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
