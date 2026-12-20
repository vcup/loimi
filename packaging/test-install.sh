#!/bin/sh
set -eu

test "$#" = 1
here=$(dirname "$0")
temp_root=$(realpath -e -- "${TMPDIR:-/tmp}")
stage=$(mktemp -d -- "$temp_root/loimi-install-test.XXXXXXXX")
case "$stage" in "$temp_root"/loimi-install-test.*) ;; *) exit 1 ;; esac
trap 'rm -rf -- "$stage"' EXIT
export DESTDIR=$stage
config=$stage/etc/loimi/loimi.kdl
bin=$stage/usr/local/bin/loimi
unit=$stage/usr/local/lib/systemd/system/loimi.service
gateway=${unit%/*}/loimi-gateway.service
share=$stage/usr/local/share
bash_file=$stage/usr/share/bash-completion/completions/loimi
zsh_file=$share/zsh/site-functions/_loimi
fish_file=$share/fish/vendor_completions.d/loimi.fish
nu_file=$share/nushell/vendor/autoload/loimi.nu
elvish_file=$share/elvish/lib/loimi.elv
ps_file=$share/loimi/completions/loimi.ps1

check_completion() {
    test -s "$2"
    test "$(stat -c %a "$2")" = 644
    test "$(stat -c %a "${2%/*}")" = 755
    "$bin" completion "$1" | cmp - "$2"
}

installed_files() {
    "$@" "$config" "$bin" "$unit" "$gateway" \
        "$bash_file" "$zsh_file" "$fish_file" "$nu_file" "$elvish_file" "$ps_file"
}

(umask 077; sh "$here/install.sh" "$1")
cmp "$here/loimi.service" "$unit"
cmp "$here/loimi-gateway.service" "$gateway"
test "$(stat -c %a "$gateway")" = 644
cmp "$1" "$bin"
check_completion bash "$bash_file"
check_completion zsh "$zsh_file"
check_completion fish "$fish_file"
check_completion nushell "$nu_file"
check_completion elvish "$elvish_file"
check_completion powershell "$ps_file"
test "$(find "$stage" -type f | wc -l)" -eq 10
test ! -d "$stage/etc/systemd"
test "$(stat -c %a "$config")" = 600
grep -F 'state-dir "/var/lib/loomi/management"' "$config" >/dev/null
grep -F 'state-path "/var/lib/loomi/network-state.toml"' "$config" >/dev/null
printf "\n// administrator edit\n" >> "$config"
before=$(installed_files sha256sum)
printf "stale completion\n" > "$nu_file"
sh "$here/install.sh" "$1"
test "$before" = "$(installed_files sha256sum)"
if sh "$here/install.sh" /usr/bin/false; then
    echo "Invalid candidate unexpectedly installed" >&2
    exit 1
fi
test "$before" = "$(installed_files sha256sum)"
"$bin" --config "$config" config check

# A candidate passing preflight must still generate every complete script.
inodes=$(installed_files stat -c %i)
cat > "$stage/candidate" <<'EOF'
#!/bin/sh
if [ "$1 $2" = "completion fish" ]; then
    if [ "$FAILURE" = empty ]; then exit 0; fi
    echo partial
    exit 43
fi
exec "$DESTDIR/usr/local/bin/loimi" "$@"
EOF
chmod +x "$stage/candidate"
for failure in partial empty; do
    if message=$(FAILURE=$failure sh "$here/install.sh" "$stage/candidate" 2>&1); then
        echo "Installed $failure completion" >&2
        exit 1
    fi
    case $message in *"Failed to generate fish completion"*) ;; *) echo "$message" >&2; exit 1 ;; esac
    test "$inodes" = "$(installed_files stat -c %i)"
    test "$before" = "$(installed_files sha256sum)"
done

# Fail the last rename and require original inodes.
mkdir "$stage/shim"
printf '%s\n' '#!/bin/sh' 'if [ "$4" = "$FAIL_AT" ]; then exit 42; fi' 'exec /usr/bin/mv "$@"' > "$stage/shim/mv"
chmod +x "$stage/shim/mv"
if PATH="$stage/shim:$PATH" FAIL_AT="$gateway" sh "$here/install.sh" "$1"; then exit 1; else test "$?" = 42; fi
test "$inodes" = "$(installed_files stat -c %i)"
test "$before" = "$(installed_files sha256sum)"
test "$(find "$stage/usr" "$stage/etc" -type f | wc -l)" -eq 10

# On a fresh install a failed completion rename must remove newly published files.
fresh=$stage/fresh
if DESTDIR="$fresh" PATH="$stage/shim:$PATH" FAIL_AT="$fresh${fish_file#"$stage"}" \
    sh "$here/install.sh" "$1"; then exit 1; else test "$?" = 42; fi
test "$(find "$fresh" -type f | wc -l)" -eq 0

# Never follow a completion symlink when generating shell code.
target=$fresh${bash_file#"$stage"}
ln -s "$config" "$target"
if DESTDIR="$fresh" sh "$here/install.sh" "$1" 2>"$stage/symlink.log"; then exit 1; fi
test -L "$target"
test "$(find "$fresh" -type f | wc -l)" -eq 0
test "$before" = "$(installed_files sha256sum)"

cp "$config" "$stage/config.backup"
printf "schema []\n" > "$config"
invalid=$(installed_files sha256sum)
if sh "$here/install.sh" "$1" >"$stage/preflight.log" 2>&1; then
    echo "Candidate accepted malformed existing configuration" >&2
    exit 1
fi
test "$invalid" = "$(installed_files sha256sum)"
cp "$stage/config.backup" "$config"

mkdir "$stage/package-without-unit"
cp "$here/install.sh" "$here/loimi.service" "$stage/package-without-unit/"
if sh "$stage/package-without-unit/install.sh" "$1" >"$stage/missing-unit.log" 2>&1; then
    echo "Incomplete package unexpectedly installed" >&2
    exit 1
fi
test "$before" = "$(installed_files sha256sum)"
