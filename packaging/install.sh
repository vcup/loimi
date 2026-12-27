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
    echo "Missing loimi systemd unit" >&2; exit 1
done
config_tmp= staged=
publishing=no
stage_file() {
    target=$root$1
    mkdir -p "${target%/*}"
    tmp=$(mktemp "${target%/*}/.loimi.XXXXXXXX")
    # Only fixed paths and mktemp basenames go into this list, never DESTDIR.
    staged="$staged $1:${tmp##*/}"
}
file_paths() {
    target=$root${1%:*}
    tmp=${target%/*}/${1#*:}
}
stage_completion() {
    stage_file "$2"
    if ! "$binary_tmp" completion "$1" > "$tmp" || [ ! -s "$tmp" ]; then
        echo "Failed to generate $1 completion" >&2; exit 1
    fi
    chmod 644 "$tmp"
}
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
    for entry in $staged; do
        file_paths "$entry"
        if [ "$publishing" = yes ]; then restore "$target" "$tmp"; fi
        if [ -e "$tmp.old" ]; then unlink "$tmp.old"; fi
        if [ -e "$tmp" ]; then unlink "$tmp"; fi
    done
    if [ -n "$config_tmp" ]; then
        if [ "$publishing" = yes ] && [ "$config_tmp" -ef "$config" ]; then unlink "$config"; fi
        unlink "$config_tmp"
    fi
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
        printf '%s"\n' "$token"
        # Writable management state (accounts, sessions, TLS material,
        # bootstrap token) lives under StateDirectory=loimi, never in the
        # read-only credential copy or /etc/loimi.
        printf '    state-dir "/var/lib/loimi/management"\n}\n'
        printf '\ndns {\n    upstream "1.1.1.1:53"\n}\n'
        printf '\nnetwork {\n    state-path "/var/lib/loimi/network-state.toml"\n}\n'
    } > "$config_tmp"
    # mktemp creates 0600; state it explicitly so the generated file's mode is
    # this script's contract (it carries the management token), not an artefact
    # of the temporary file API.
    chmod 600 "$config_tmp"
fi
umask 022
stage_file /usr/local/bin/loimi
binary_tmp=$tmp
install -m755 -- "$1" "$binary_tmp"
"$binary_tmp" --config "${config_tmp:-$config}" config check >/dev/null

# bash-completion releases before 2.12 may not search /usr/local/share.
stage_completion bash /usr/share/bash-completion/completions/loimi
stage_completion zsh /usr/local/share/zsh/site-functions/_loimi
stage_completion fish /usr/local/share/fish/vendor_completions.d/loimi.fish
stage_completion nushell /usr/local/share/nushell/vendor/autoload/loimi.nu
stage_completion elvish /usr/local/share/elvish/lib/loimi.elv
stage_completion powershell /usr/local/share/loimi/completions/loimi.ps1

stage_file /usr/local/lib/systemd/system/loimi.service
install -m644 -- "$unit_source" "$tmp"
stage_file /usr/local/lib/systemd/system/loimi-gateway.service
install -m644 -- "$gateway_source" "$tmp"
for entry in $staged; do
    file_paths "$entry"
    backup "$target" "$tmp"
done
publishing=yes
if [ -n "$config_tmp" ]; then ln -T "$config_tmp" "$config"; fi
for entry in $staged; do
    file_paths "$entry"
    mv -fT -- "$tmp" "$target"
done
publishing=no
