#!/bin/sh
set -eu

test "$#" = 1
here=$(dirname "$0")
temp_root=$(realpath -e -- "${TMPDIR:-/tmp}")
stage=$(mktemp -d -- "$temp_root/loimi-install-test.XXXXXXXX")
case "$stage" in "$temp_root"/loimi-install-test.*) ;; *) exit 1 ;; esac
trap 'rm -rf -- "$stage"' EXIT
export DESTDIR=$stage
config=$stage/etc/loimi/loimi.toml
bin=$stage/usr/local/bin/loimi
unit=$stage/usr/local/lib/systemd/system/loimi.service
gateway=${unit%/*}/loimi-gateway.service

sh "$here/install.sh" "$1"
cmp "$here/loimi.service" "$unit"
cmp "$here/loimi-gateway.service" "$gateway"
test "$(stat -c %a "$gateway")" = 644
cmp "$1" "$bin"
test "$(find "$stage" -type f | wc -l)" -eq 4
test ! -d "$stage/etc/systemd"
test "$(stat -c %a "$config")" = 600
printf "\n# administrator edit\n" >> "$config"
before=$(sha256sum "$config" "$bin" "$unit" "$gateway")
sh "$here/install.sh" "$1"
test "$before" = "$(sha256sum "$config" "$bin" "$unit" "$gateway")"
if sh "$here/install.sh" /usr/bin/false; then
    echo "Invalid candidate unexpectedly installed" >&2
    exit 1
fi
test "$before" = "$(sha256sum "$config" "$bin" "$unit" "$gateway")"
"$bin" --config "$config" check-config

# Fail the last rename and require original inodes.
mkdir "$stage/shim"
printf '%s\n' '#!/bin/sh' 'case "$4" in */loimi-gateway.service) exit 42;; esac' 'exec /usr/bin/mv "$@"' > "$stage/shim/mv"
chmod +x "$stage/shim/mv"
inodes=$(stat -c %i "$bin" "$unit" "$gateway")
if PATH="$stage/shim:$PATH" sh "$here/install.sh" "$1"; then exit 1; else test "$?" = 42; fi
test "$inodes" = "$(stat -c %i "$bin" "$unit" "$gateway")"
test "$before" = "$(sha256sum "$config" "$bin" "$unit" "$gateway")"

cp "$config" "$stage/config.backup"
printf "version = []\n" > "$config"
invalid=$(sha256sum "$config" "$bin" "$unit" "$gateway")
if sh "$here/install.sh" "$1" >"$stage/preflight.log" 2>&1; then
    echo "Candidate accepted malformed existing configuration" >&2
    exit 1
fi
test "$invalid" = "$(sha256sum "$config" "$bin" "$unit" "$gateway")"
cp "$stage/config.backup" "$config"

mkdir "$stage/package-without-unit"
cp "$here/install.sh" "$here/loimi.service" "$stage/package-without-unit/"
if sh "$stage/package-without-unit/install.sh" "$1" >"$stage/missing-unit.log" 2>&1; then
    echo "Incomplete package unexpectedly installed" >&2
    exit 1
fi
test "$before" = "$(sha256sum "$config" "$bin" "$unit" "$gateway")"
