#!/bin/sh
# DESTDIR must be a trusted absolute staging directory, or explicitly / on target.
set -eu
case ${DESTDIR-} in
    /*) ;;
    *) echo "Set DESTDIR to an absolute path" >&2; exit 2 ;;
esac
[ "$#" -eq 1 ] && [ -f "$1" ] && [ -x "$1" ] || {
    echo "usage: DESTDIR=/path sh $0 /path/to/loimi" >&2; exit 2
}
root=${DESTDIR%/}
dir=$root/etc/loimi
config=$dir/loimi.kdl
unit_source=$(dirname "$0")/loimi.service
gateway_source=$(dirname "$0")/loimi-gateway.service
for source in "$unit_source" "$gateway_source"; do
    [ -f "$source" ] && [ -r "$source" ] && continue
    echo "Missing Loimi systemd unit" >&2; exit 1
done
config_tmp= binary_tmp= unit_tmp= gateway_tmp=
publishing=no
backup() {
    if [ -L "$1" ] || { [ -e "$1" ] && [ ! -f "$1" ]; }; then
        echo "Expected regular install destination: $1" >&2; exit 1
    fi
    if [ -f "$1" ]; then ln -T "$1" "$2.old"; fi
}
restore() {
    # A successful rename consumed the temporary file.
    if [ ! -e "$2" ]; then
        if [ -e "$2.old" ]; then mv -fT "$2.old" "$1"; else unlink "$1"; fi
    fi
}
cleanup() {
    trap "" HUP INT TERM
    if [ "$publishing" = yes ]; then
        restore "$unit_dir/loimi-gateway.service" "$gateway_tmp"
        restore "$unit_dir/loimi.service" "$unit_tmp"
        restore "$bin_dir/loimi" "$binary_tmp"
        if [ -n "$config_tmp" ] && [ "$config_tmp" -ef "$config" ]; then unlink "$config"; fi
    fi
    for file in "$config_tmp" "$binary_tmp" "$unit_tmp" "$gateway_tmp"; do
        if [ -n "$file" ] && [ -e "$file.old" ]; then unlink "$file.old"; fi
        if [ -n "$file" ] && [ -e "$file" ]; then unlink "$file"; fi
    done
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM
mkdir -p "$root/etc"
if [ ! -d "$dir" ]; then mkdir -m 700 "$dir"; fi

if [ -L "$config" ] || [ -L "$dir" ]; then
    echo "Refusing symlinked configuration" >&2; exit 1
elif [ -e "$config" ]; then
    [ -f "$config" ] && [ "$(stat -c %a "$config")" = 600 ] || {
        echo "Expected regular mode 0600 configuration" >&2; exit 1
    }
else
    # Publish only a complete file, without replacing concurrent edits.
    config_tmp=$(mktemp "$dir/.config.XXXXXXXX")
    {
        printf 'schema 1\n\nmanagement {\n    listen "127.0.0.1:8787"\n    token "'
        bytes=$(od -An -N32 -tx1 -v /dev/urandom)
        token=$(printf %s "$bytes" | tr -d '[:space:]')
        [ "${#token}" -eq 64 ] || exit 1
        printf '%s"\n}\n' "$token"
        printf '\ndns {\n    upstream "1.1.1.1:53"\n}\n'
        printf '\nnetwork {\n    state-path "/var/lib/loimi/network-state.toml"\n}\n'
    } > "$config_tmp"
fi
bin_dir=$root/usr/local/bin
unit_dir=$root/usr/local/lib/systemd/system
mkdir -p "$bin_dir" "$unit_dir"
binary_tmp=$(mktemp "$bin_dir/.loimi.XXXXXXXX")
unit_tmp=$(mktemp "$unit_dir/.loimi.XXXXXXXX")
gateway_tmp=$(mktemp "$unit_dir/.loimi.XXXXXXXX")
install -m644 -- "$gateway_source" "$gateway_tmp"
install -m755 -- "$1" "$binary_tmp"
install -m644 -- "$unit_source" "$unit_tmp"
"$binary_tmp" --config "${config_tmp:-$config}" check-config >/dev/null
backup "$bin_dir/loimi" "$binary_tmp"
backup "$unit_dir/loimi.service" "$unit_tmp"
backup "$unit_dir/loimi-gateway.service" "$gateway_tmp"
publishing=yes
if [ -n "$config_tmp" ]; then ln -T "$config_tmp" "$config"; fi
mv -fT -- "$binary_tmp" "$bin_dir/loimi"
mv -fT -- "$unit_tmp" "$unit_dir/loimi.service"
mv -fT -- "$gateway_tmp" "$unit_dir/loimi-gateway.service"
publishing=no
