#!/bin/bash
# Prepare an isolated, version-bound rust-src tree; never installs into the host sysroot.
set -euo pipefail
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
toolchain=${PROBE_TOOLCHAIN_DIR:-"$root/artifacts/probe-toolchain"}
offline=${PROBE_OFFLINE:-0}
case "$offline" in
    0|1) ;;
    *) echo "PROBE_OFFLINE must be 0 or 1" >&2; exit 1 ;;
esac
source_root="$toolchain/sysroot/lib/rustlib/src/rust/library"
version_file="$toolchain/.rustc-version"
version=$(rustc --version | awk '{print $2}')
linker_version=$(bpf-linker --version)
[[ "$linker_version" == "bpf-linker 0.13.0" ]] || {
    echo "bpf-linker must be exactly 0.13.0, got: $linker_version" >&2
    exit 1
}

mkdir -p "$toolchain"
exec 9>"$toolchain/.prepare.lock"
flock 9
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
archive="$toolchain/rust-src-$version.tar.xz"
checksum="$archive.sha256"
extract=$(mktemp -d "$toolchain/extract.XXXXXX")
trap 'rm -rf -- "$extract"' EXIT
download() {
    curl --fail --silent --show-error --location --proto "=https" --proto-redir "=https" \
        --retry 5 --retry-all-errors \
        "https://static.rust-lang.org/dist/$1" --output "$2"
}
read_checksum() {
    local digest
    digest=$(awk 'NR == 1 {print $1}' "$1")
    [[ "$digest" =~ ^[a-fA-F0-9]{64}$ ]] || { echo "invalid rust-src sha256: $1" >&2; return 1; }
    printf '%s\n' "${digest,,}"
}
if [[ -s "$checksum" ]]; then
    expected=$(read_checksum "$checksum")
else
    if [[ "$offline" == 1 ]]; then
        echo "offline: missing rust-src checksum $checksum" >&2
        exit 1
    fi
    download "${checksum##*/}" "$extract/checksum"
    expected=$(read_checksum "$extract/checksum")
    mv -- "$extract/checksum" "$checksum"
fi
verify_archive() {
    [[ -s "$1" ]] && [[ "$(sha256sum "$1" | awk '{print $1}')" == "$expected" ]]
}
if ! verify_archive "$archive"; then
    if [[ "$offline" == 1 ]]; then
        echo "offline: rust-src archive missing or sha256 mismatch: $archive" >&2
        exit 1
    fi
    download "${archive##*/}" "$extract/archive"
    verify_archive "$extract/archive" || { echo "rust-src sha256 mismatch" >&2; exit 1; }
    mv -- "$extract/archive" "$archive"
fi
# The official archive prefixes library/ with rust-src-VERSION/rust-src/lib/rustlib/src/rust/.
tar -xJf "$archive" -C "$extract" --strip-components=6
[[ -f "$extract/library/Cargo.lock" ]] || { echo "rust-src archive has no library/Cargo.lock" >&2; exit 1; }
mkdir -p "${source_root%/*}"
printf '%s\n' "$version" > "$extract/version"
mv -- "$extract/version" "$version_file"
mv -T -- "$extract/library" "$source_root"
printf '%s\n' "$source_root"
