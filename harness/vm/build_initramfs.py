#!/usr/bin/env python3
"""Build the minimal loimi guest initramfs (rootfs -> cpio.gz).

Copy only what the guest needs to run `make verify-static|integration|build`:
python3 + stdlib (no site-packages), make, bash, coreutils, git, and a repo
snapshot (working tree + .git, excluding .scratch/.agents/artifacts/pycache).

The guest init is compiled from harness/vm/init.c (gcc -static).  Run from the
repository root; the script derives ROOT from its own location so the working
directory does not matter.  Default output is artifacts/vm/initramfs.img.
"""
import argparse
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

# harness/vm/build_initramfs.py -> ROOT = repo root (two levels up).
ROOT = Path(__file__).resolve().parents[2]
DEFAULT_OUTPUT = ROOT / "artifacts" / "vm" / "initramfs.img"
DEFAULT_INIT_C = ROOT / "harness" / "vm" / "init.c"

BINARIES = [
    "/usr/bin/python3.14", "/usr/bin/make", "/usr/bin/bash", "/usr/bin/git", "/usr/bin/rsync",
    # coreutils / common tools
    "/usr/bin/cat", "/usr/bin/echo", "/usr/bin/mkdir", "/usr/bin/rm",
    "/usr/bin/cp", "/usr/bin/mv", "/usr/bin/ls", "/usr/bin/ln",
    "/usr/bin/chmod", "/usr/bin/printf", "/usr/bin/find", "/usr/bin/grep",
    "/usr/bin/head", "/usr/bin/tail", "/usr/bin/sort", "/usr/bin/uniq",
    "/usr/bin/tr", "/usr/bin/cut", "/usr/bin/env", "/usr/bin/test",
    "/usr/bin/[", "/usr/bin/true", "/usr/bin/false", "/usr/bin/sleep",
    "/usr/bin/date", "/usr/bin/pwd", "/usr/bin/dirname", "/usr/bin/basename",
    "/usr/bin/readlink", "/usr/bin/uname", "/usr/bin/hostname", "/usr/bin/id",
    "/usr/bin/mktemp", "/usr/bin/dd", "/usr/bin/sync", "/usr/bin/tee",
    "/usr/bin/mountpoint", "/usr/bin/wc", "/usr/bin/xargs", "/usr/bin/sed",
    "/usr/bin/tar", "/usr/bin/xz",
    "/usr/bin/flock", "/usr/bin/git-upload-pack", "/usr/bin/git-receive-pack", "/usr/bin/sha256sum",
    "/usr/bin/awk", "/usr/bin/nproc", "/usr/bin/ssh-keygen",
    # `make changelog-check` compares the committed CHANGELOG with git-cliff's
    # output using diff; the release tests exercise that target in the guest.
    "/usr/bin/diff",
]

# Tools the guest's static verification needs when the host has them. The
# release tests in tests/test_version.py run `version.py bump` and
# `make changelog-preview`, which require git-cliff. It is installed into
# target/release-tools by `make changelog-install`, which the repo snapshot
# excludes, so the binary and its shared libraries travel with the image.
OPTIONAL_BINARIES = [
    ("target/release-tools/bin/git-cliff", "git-cliff"),
]

# `git init --bare` copies hooks and other metadata from the system template
# directory. Without it, tests that install a pre-receive hook (release push
# verification) fail because the hooks directory does not exist in the guest.
GIT_TEMPLATES = Path("/usr/share/git-core/templates")


def optional_binaries(root):
    """Existing optional host binaries as (source, guest name) pairs."""
    return [
        (root / relative, name)
        for relative, name in OPTIONAL_BINARIES
        if (root / relative).is_file()
    ]

# Directories excluded from the repo snapshot (must stay reproducible from a
# clean checkout; .scratch/.agents are developer-local, artifacts is generated).
# `artifacts` contents are excluded but an empty `artifacts/` directory is
# recreated because tests/test_clean_evidence.py and tests/test_verify.py
# create TemporaryDirectory(dir=ROOT/"artifacts").
REPO_EXCLUDES = [".scratch", ".agents", "artifacts", "target", "__pycache__", "*.pyc", "*.pyo"]


def sh(*args):
    result = subprocess.run(args, text=True, capture_output=True)
    if result.returncode != 0:
        print("FAILED:", " ".join(args), file=sys.stderr)
        print(result.stderr, file=sys.stderr)
        sys.exit(1)
    return result.stdout


def rsync(src, dst, excludes):
    dst.mkdir(parents=True, exist_ok=True)
    argv = ["rsync", "-a", "--no-owner", "--no-group", "--no-devices",
            "--no-specials"]
    for pattern in excludes:
        argv += ["--exclude", pattern]
    argv += [str(src) + "/", str(dst) + "/"]
    sh(*argv)


def ldd_closure(binaries):
    """Return {soname_path: realpath} for every transitive dependency."""
    links = {}
    seeds = {os.path.realpath(b) for b in binaries}
    queue = list(seeds)
    seen = set()
    while queue:
        item = queue.pop()
        real = os.path.realpath(item)
        if real in seen:
            continue
        seen.add(real)
        out = subprocess.run(["ldd", real], text=True, capture_output=True).stdout
        for line in out.splitlines():
            line = line.strip()
            if "=>" not in line:
                continue
            name, _, rest = line.partition("=>")
            name = name.strip()
            rest = rest.strip()
            if "not found" in rest:
                print(f"MISSING LIB for {real}: {name}", file=sys.stderr)
                sys.exit(1)
            soname = rest.split(" ")[0]
            resolved = os.path.realpath(soname)
            links.setdefault(soname, resolved)
            if resolved not in seen and resolved not in seeds:
                queue.append(resolved)
    return links


def compile_init(init_c, workdir):
    """Compile harness/vm/init.c to a static init binary; return its path."""
    output = workdir / "init"
    cc = shutil.which("gcc") or shutil.which("cc")
    if cc is None:
        print("no C compiler (gcc/cc) available", file=sys.stderr)
        sys.exit(1)
    subprocess.run([cc, "-static", "-O2", "-o", str(output), str(init_c)],
                   check=True)
    return output


def sha256_file(path):
    digest = hashlib.sha256()
    with open(path, "rb") as stream:
        for chunk in iter(lambda: stream.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def tool_version(argv, fallback="unavailable"):
    try:
        result = subprocess.run(argv, text=True, capture_output=True, check=False)
        if result.returncode == 0:
            return (result.stdout or result.stderr).strip().splitlines()[0]
    except OSError:
        pass
    return fallback


def git_info(root):
    info = {"head": None, "dirty": None}
    executable = shutil.which("git")
    if executable is None:
        return info
    try:
        head = subprocess.run([executable, "-C", str(root), "rev-parse", "HEAD"],
                              text=True, capture_output=True, check=False)
        status = subprocess.run([executable, "-C", str(root), "status", "--porcelain"],
                                text=True, capture_output=True, check=False)
    except OSError:
        return info
    if head.returncode == 0:
        info["head"] = head.stdout.strip()
    if status.returncode == 0:
        info["dirty"] = bool(status.stdout.strip())
    return info


def write_manifest(output, init_c, build_script, root, build_command):
    """Write <output>.manifest.json next to the initramfs image."""
    document = {
        "schema_version": 1,
        "output": str(output),
        "sha256": sha256_file(output),
        "bytes": output.stat().st_size,
        "build_command": build_command,
        "toolchain": {
            "python": tool_version([sys.executable, "--version"]),
            "gcc": tool_version([shutil.which("gcc") or shutil.which("cc") or "gcc", "--version"]),
            "make": tool_version(["make", "--version"]),
        },
        "sources": {
            "init.c": sha256_file(init_c),
            "build_initramfs.py": sha256_file(build_script),
        },
        "repository": git_info(root),
        "bitwise_deterministic": False,
        "bitwise_note": "gzip embeds a timestamp; rebuilds of identical sources may differ bytewise.",
    }
    manifest_path = Path(str(output) + ".manifest.json")
    with open(manifest_path, "w", encoding="utf-8") as stream:
        json.dump(document, stream, indent=2, sort_keys=True)
        stream.write("\n")
    return manifest_path


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT,
                        help="repository root (default: derived from script location)")
    parser.add_argument("--output", type=Path, default=None,
                        help="output initramfs image (default: artifacts/vm/initramfs.img)")
    parser.add_argument("--init-c", type=Path, default=DEFAULT_INIT_C,
                        help="guest init C source (default: harness/vm/init.c)")
    parser.add_argument("--keep-rootfs", action="store_true",
                        help="do not delete the intermediate rootfs directory")
    args = parser.parse_args(argv)

    root = args.root.resolve()
    output = (args.output or (root / "artifacts" / "vm" / "initramfs.img")).resolve()
    init_c = args.init_c.resolve()
    build_script = Path(__file__).resolve()
    if not init_c.is_file():
        print(f"init source not found: {init_c}", file=sys.stderr)
        sys.exit(1)

    build_command = [sys.executable, str(build_script)]
    if args.output:
        build_command += ["--output", str(output)]
    if args.root != ROOT:
        build_command += ["--root", str(root)]

    rootfs = output.parent / "rootfs"
    workdir = Path(tempfile.mkdtemp(prefix="loimi-init-"))

    try:
        init_bin = compile_init(init_c, workdir)

        if rootfs.exists():
            shutil.rmtree(rootfs)
        rootfs.mkdir(parents=True)

        # 1. binaries
        bindir = rootfs / "usr" / "bin"
        bindir.mkdir(parents=True, exist_ok=True)
        for binary in BINARIES:
            real = os.path.realpath(binary)
            shutil.copy2(real, bindir / Path(binary).name)
        optional = optional_binaries(root)
        for source, name in optional:
            shutil.copy2(source, bindir / name)

        # 2. shared libraries: closure of binaries + python extension modules
        skip_ext = ("_tkinter", "_test", "xxlimited", "_curses", "_curses_panel")
        extensions = [
            p for p in Path("/usr/lib/python3.14/lib-dynload").glob("*.so")
            if not any(p.name.startswith(s) for s in skip_ext)
        ]
        links = ldd_closure(
            [os.path.realpath(b) for b in BINARIES]
            + [os.path.realpath(str(source)) for source, _ in optional]
            + extensions
        )
        libdir = rootfs / "usr" / "lib"
        libdir.mkdir(parents=True, exist_ok=True)
        for soname, resolved in sorted(links.items()):
            target = libdir / Path(resolved).name
            if not target.exists():
                shutil.copy2(resolved, target)
            if Path(soname).name != Path(resolved).name:
                link = libdir / Path(soname).name
                if not link.exists() and not link.is_symlink():
                    link.symlink_to(Path(resolved).name)

        # 3. python stdlib (no site-packages / pycache / build config / big extras)
        py_src = Path("/usr/lib/python3.14")
        py_dst = rootfs / "usr" / "lib" / "python3.14"
        rsync(py_src, py_dst, [
            "site-packages", "__pycache__", "*.pyc", "*.pyo",
            "config-3.14-x86_64-linux-gnu", "idlelib", "tkinter", "turtledemo",
            "ensurepip", "pydoc_data", "venv", "Tools", "test",
            "lib-dynload/_tkinter*.so", "lib-dynload/_curses*.so",
            "lib-dynload/_test*.so", "lib-dynload/xxlimited*.so",
        ])

        # 4. repo snapshot (working tree + .git)
        rsync(root, rootfs / "repo", REPO_EXCLUDES)
        # recreate the empty artifacts/ directory the tests rely on
        (rootfs / "repo" / "artifacts").mkdir(parents=True, exist_ok=True)

        # 5. symlinks (Arch merged-/usr layout + interpreter + python aliases)
        for link, target in [
            ("bin", "usr/bin"), ("sbin", "usr/bin"), ("lib", "usr/lib"),
            ("lib64", "usr/lib"), ("usr/sbin", "bin"), ("usr/lib64", "lib"),
        ]:
            dst = rootfs / link
            if dst.exists() or dst.is_symlink():
                continue
            dst.symlink_to(target)
        (rootfs / "usr" / "bin" / "python3").symlink_to("python3.14")
        (rootfs / "usr" / "bin" / "python").symlink_to("python3")
        (rootfs / "usr" / "bin" / "sh").symlink_to("bash")

        # 6. minimal /etc
        etc = rootfs / "etc"
        etc.mkdir(exist_ok=True)
        (etc / "passwd").write_text("root:x:0:0:root:/root:/bin/bash\n", encoding="utf-8")
        (etc / "group").write_text("root:x:0:\n", encoding="utf-8")
        (etc / "hostname").write_text("loimi-guest\n", encoding="utf-8")

        # 6b. git templates: `git init --bare` copies hooks from here, and the
        # release push tests install a pre-receive hook in the bare remote.
        if GIT_TEMPLATES.is_dir():
            rsync(GIT_TEMPLATES, rootfs / "usr" / "share" / "git-core" / "templates", [])

        # 7. init binary
        shutil.copy2(init_bin, rootfs / "init")

        # 8. pack cpio.gz
        output.parent.mkdir(parents=True, exist_ok=True)
        if output.exists():
            output.unlink()
        with open(output, "wb") as out:
            find = subprocess.Popen(
                ["find", ".", "-print0"], cwd=rootfs, stdout=subprocess.PIPE)
            cpio = subprocess.Popen(
                ["cpio", "--null", "-o", "--owner", "0:0", "--format=newc"],
                cwd=rootfs, stdin=find.stdout, stdout=subprocess.PIPE)
            gzip = subprocess.Popen(["gzip", "-9"], stdin=cpio.stdout, stdout=out)
            find.stdout.close()
            cpio.stdout.close()
            find.wait()
            if cpio.wait() != 0:
                sys.exit(1)
            if gzip.wait() != 0:
                sys.exit(1)

        print("wrote", output, output.stat().st_size, "bytes")
        manifest_path = write_manifest(output, init_c, build_script, root, build_command)
        print("wrote", manifest_path)
    finally:
        shutil.rmtree(workdir, ignore_errors=True)
        if not args.keep_rootfs and rootfs.exists():
            shutil.rmtree(rootfs, ignore_errors=True)


if __name__ == "__main__":
    main()
