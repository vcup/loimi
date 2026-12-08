#!/bin/bash
# Prepare an isolated, version-bound rust-src tree; never installs into the host sysroot.
set -euo pipefail
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
toolchain=${PROBE_TOOLCHAIN_DIR:-"$root/artifacts/probe-toolchain"}
source_root="$toolchain/sysroot/lib/rustlib/src/rust/library"
version_file="$toolchain/.rustc-version"
version=$(rustc --version | awk '{print $2}')
linker_version=$(bpf-linker --version)
[[ "$linker_version" == "bpf-linker 0.13.0" ]] || {
    echo "bpf-linker must be exactly 0.13.0, got: $linker_version" >&2
    exit 1
}

if [[ -f "$source_root/Cargo.lock" ]]; then
    [[ -f "$version_file" ]] || { echo "toolchain cache has no rustc version record; recreate $toolchain" >&2; exit 1; }
    IFS= read -r cached_version < "$version_file"
    [[ "$cached_version" == "$version" ]] || {
        echo "rustc version changed ($cached_version -> $version); recreate $toolchain" >&2
        exit 1
    }
    printf '%s\n' "$source_root"
    exit 0
fi
mkdir -p "$toolchain"
archive="$toolchain/rust-src-$version.tar.xz"
checksum="$archive.sha256"
[[ -s "$checksum" ]] || curl --fail --silent --show-error --location --retry 5 --retry-all-errors \
    "https://static.rust-lang.org/dist/rust-src-$version.tar.xz.sha256" --output "$checksum"
expected=$(awk '{print $1}' "$checksum")
if [[ ! -s "$archive" ]] || [[ "$(sha256sum "$archive" | awk '{print $1}')" != "$expected" ]]; then
    curl --fail --silent --show-error --location --retry 5 --retry-all-errors --continue-at - \
        "https://static.rust-lang.org/dist/rust-src-$version.tar.xz" --output "$archive"
fi
actual=$(sha256sum "$archive" | awk '{print $1}')
[[ "$actual" == "$expected" ]] || { echo "rust-src sha256 mismatch" >&2; exit 1; }
mkdir -p "$source_root"
extract=$(mktemp -d "$toolchain/extract.XXXXXX")
trap 'rm -rf -- "$extract"' EXIT
# The official archive prefixes library/ with rust-src-VERSION/rust-src/lib/rustlib/src/rust/.
tar -xJf "$archive" -C "$extract" --strip-components=6
cp -a "$extract/library/." "$source_root/"
printf '%s\n' "$version" > "$version_file"
printf '%s\n' "$source_root"
