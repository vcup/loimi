"""Offline Arch Linux KVM smoke. Run from repo root with optional LOIMI_TEST_BINARY."""

import hashlib
import os
import platform
import re
import shutil
import subprocess
import tempfile
from pathlib import Path


CHECK = r"""set -eu
trap 'echo SMOKE_FAILED; systemctl reboot --force --force' EXIT
binary=/usr/local/bin/loimi
unit=/usr/local/lib/systemd/system/loimi.service
gateway=${unit%/*}/loimi-gateway.service
config=/etc/loimi/loimi.toml

check_service() {
    for i in {1..50}; do
        if "$binary" --config "$config" status; then
            systemctl is-active loimi
            pid=$(systemctl show loimi --property=MainPID --value)
            uid=$(stat -c %u "/proc/$pid")
            test "$uid" -gt 0
            echo "Service UID: $uid"
            return
        fi
        sleep 0.1
    done
    return 1
}

DESTDIR=/ sh /install.sh /loimi
test ! -e /usr/lib/loimi
systemctl daemon-reload
systemctl start loimi
check_service
install -m600 "$config" /original-config

# Pass installer preflight but fail serve. Disable retries for a stable failure.
mkdir /upgrade
install /install.sh /upgrade/install.sh
install /loimi-gateway.service /upgrade/loimi-gateway.service
printf "\n# upgrade\n" >> /upgrade/loimi-gateway.service
install /loimi.service /upgrade/loimi.service
printf '\n[Service]\nRestart=no\n' >> /upgrade/loimi.service
printf '%s\n' '#!/bin/sh' 'if [ "$3" = serve ]; then exit 42; fi' 'exec /loimi "$@"' > /candidate
install -m755 /candidate /upgrade/loimi
DESTDIR=/ sh /upgrade/install.sh /upgrade/loimi
cmp /upgrade/loimi.service "$unit"
cmp /upgrade/loimi-gateway.service "$gateway"
cmp /upgrade/loimi "$binary"
systemctl daemon-reload
systemctl restart loimi || true
for i in {1..50}; do
    if systemctl is-failed --quiet loimi; then break; fi
    sleep 0.1
done
systemctl is-failed loimi
test "$(systemctl show loimi --property=ExecMainStatus --value)" = 42
echo UPGRADE_FAILED_AS_EXPECTED

# Reinstall the retained original package, not just its executable.
DESTDIR=/ sh /install.sh /loimi
test ! -e /usr/lib/loimi
cmp /loimi "$binary"
cmp /loimi.service "$unit"
cmp /loimi-gateway.service "$gateway"
cmp "$config" /original-config
systemctl daemon-reload
systemctl reset-failed loimi
systemctl start loimi
check_service
echo ROLLBACK_PASSED
systemctl stop loimi
ip address add 10.77.0.1/24 dev lo
printf '%s\n' '
[lan]
enabled = true
interface = "lo"
address = "10.77.0.1/24"
pool_start = "10.77.0.100"
pool_end = "10.77.0.120"
lease_path = "/var/lib/loimi/leases.toml"
dns_listen = "10.77.0.1:53"
dns_upstreams = ["10.78.0.1:53"]
' >> "$config"
forward=/proc/sys/net/ipv4/ip_forward
test "$(<"$forward")" = 0
systemctl start loimi-gateway
for i in {1..50}; do
    if status=$("$binary" --config "$config" lan status); then break; fi
    sleep 0.1
done
echo "$status"
[[ $status == *'"reason": "lan_running"'* ]]
[[ $status == *'"dhcp": {'* && $status == *'"dns": {'* ]]
systemctl is-active loimi-gateway
pid=$(systemctl show loimi-gateway --property=MainPID --value)
while read -r field value; do
    if [[ $field == CapEff: ]]; then caps=$((16#$value)); fi
done < "/proc/$pid/status"
(( (caps & (1 << 39)) && (caps & (1 << 12)) )) # CAP_BPF and CAP_NET_ADMIN
echo OWNCT_PACKAGE_PASSED
test "$(<"$forward")" = 1
systemctl stop loimi-gateway
test "$(<"$forward")" = 0
echo GATEWAY_ROLLBACK_PASSED
systemctl start loimi
check_service
test "$(<"$forward")" = 0
echo SMOKE_PASSED
trap - EXIT
systemctl reboot --force --force
"""

UNIT = """[Unit]
DefaultDependencies=no
[Service]
Type=oneshot
ExecStart=/bin/bash /check
StandardOutput=tty
StandardError=inherit
"""


def populate(root):
    for directory in "dev proc sys run tmp var/lib usr/bin usr/lib etc/systemd/system root home".split():
        (root / directory).mkdir(parents=True, exist_ok=True)
    for name, target in {"bin": "usr/bin", "lib": "usr/lib", "lib64": "usr/lib",
                         "init": "usr/lib/systemd/systemd"}.items():
        (root / name).symlink_to(target)
    files = {
        "check": CHECK,
        "etc/systemd/system/check.service": UNIT,
        "etc/passwd": "root:x:0:0:root:/root:/bin/bash\n",
        "etc/group": "root:x:0:\n",
        "etc/nsswitch.conf": "passwd: files systemd\ngroup: files systemd\n",
        "etc/os-release": "ID=arch\n",
    }
    for name, text in files.items():
        (root / name).write_text(text)
    for name in ("install.sh", "loimi.service", "loimi-gateway.service"):
        shutil.copyfile(Path("packaging") / name, root / name)
    for unit in "basic.target sysinit.target sockets.target paths.target slices.target timers.target network.target".split():
        shutil.copyfile(Path("/usr/lib/systemd/system") / unit, root / "etc/systemd/system" / unit)

    programs = "bash sh ip systemctl sleep dirname mkdir stat mktemp od tr install ln mv unlink cmp"
    sources = {f"usr/bin/{p}": f"/usr/bin/{p}" for p in programs.split()}
    for name in ["systemd/systemd", "systemd/systemd-executor", "libnss_systemd.so.2", "libmount.so.1", "libseccomp.so.2", "libcap.so.2"]:
        sources[f"usr/lib/{name}"] = f"/usr/lib/{name}"
    binary = Path(os.environ.get("LOIMI_TEST_BINARY", Path(__file__).resolve().parents[2] / "target/debug/loimi"))
    if not binary.is_absolute():
        raise SystemExit("LOIMI_TEST_BINARY must be an absolute path")
    sources["loimi"] = binary
    with binary.open("rb") as stream:
        expected = hashlib.file_digest(stream, "sha256").hexdigest()
    for source in list(sources.values()):
        libs = subprocess.check_output(["ldd", source], text=True)
        for lib in re.findall(r"(/\S+) \(", libs):
            sources[lib.lstrip("/").replace("usr/lib64/", "usr/lib/")] = lib
    for name, source in sources.items():
        dest = root / name
        dest.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy(source, dest)
    with (root / "loimi").open("rb") as stream:
        actual = hashlib.file_digest(stream, "sha256").hexdigest()
    print(f"LOIMI_GUEST_SHA256={actual} source={binary}", flush=True)
    if actual != expected:
        raise SystemExit(f"guest loimi SHA256 mismatch: expected {expected}")


def main():
    kernel = Path("/usr/lib/modules") / platform.release() / "vmlinuz"
    with tempfile.TemporaryDirectory(dir="target", prefix="loimi-systemd-") as tmp:
        root = Path(tmp) / "root"
        root.mkdir()
        populate(root)
        image = Path(tmp) / "guest.cpio"
        names = sorted(str(p.relative_to(root)) for p in root.rglob("*"))
        with image.open("wb") as out:
            subprocess.run(["cpio", "-oH", "newc", "--owner=0:0"], cwd=root,
                           input="\n".join(names).encode() + b"\n", stdout=out, check=True)
        command = [
            "qemu-system-x86_64", "-enable-kvm", "-cpu", "host", "-m", "1024",
            "-name", Path(tmp).name, "-nodefaults", "-nic", "none", "-display", "none",
            "-serial", "stdio", "-no-reboot", "-kernel", kernel, "-initrd", image,
            "-append", "console=ttyS0 quiet panic=1 systemd.unit=check.service systemd.log_target=console",
        ]
        with (Path(tmp) / "serial").open("w+b") as serial:
            try:
                subprocess.run(command, stdout=serial, timeout=30, check=True)
            finally:
                serial.seek(0)
                output = serial.read()
                print(output.decode(errors="replace"))
        initial, failed, restored = output.partition(b"UPGRADE_FAILED_AS_EXPECTED")
        if (not failed or b"management_api_serving" not in initial
                or b"management_api_serving" not in restored
                or b"ROLLBACK_PASSED" not in restored.splitlines()
                or b"OWNCT_PACKAGE_PASSED" not in restored.splitlines()
                or b"GATEWAY_ROLLBACK_PASSED" not in restored.splitlines()
                or b"SMOKE_PASSED" not in restored.splitlines()):
            raise SystemExit("systemd smoke failed")


if __name__ == "__main__":
    main()
