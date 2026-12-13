"""Offline Arch Linux KVM smoke with tcpdump for offline packet verification. Build target/debug/loimi first; run from repo root."""

import json
import platform
import re
import shutil
import subprocess
import tempfile
import time
from pathlib import Path

from systemd_smoke import populate
from wan_smoke import TOKEN

CONFIG = f"""version = 1
[management]
listen = "127.0.0.1:8443"
token = "{TOKEN}"
[wan]
mode = "dhcp"
interface = "wan0"
[lan]
masquerade = false
enabled = true
interface = "lo"
address = "10.77.0.1/24"
pool_start = "10.77.0.100"
pool_end = "10.77.0.120"
lease_path = "/tmp/leases.toml"
forwarding_state_path = "/tmp/forwarding.toml"
wan_interface = ["wan0"]
"""

CHECK = r"""set -eu
trap 'systemctl reboot --force --force' EXIT
insmod /e1000.ko.zst
ip link set eth0 name wan0
ip link set wan0 up
wait_carrier() {
    for i in {1..50}; do
        [[ $(</sys/class/net/wan0/carrier) == "$1" ]] && return 0
        sleep 0.1
    done
    ip link show wan0
    return 1
}
wait_carrier 1
check_empty() {
    local route addr
    route=$(ip -4 route show dev wan0)
    addr=$(ip -4 -o address show dev wan0)
    [[ -z $route && -z $addr ]]
}
check_empty
echo WAN_EMPTY
check_lease() {
    for i in {1..100}; do
        kill -0 "$pid"
        route=$(ip -4 route show default proto dhcp)
        [[ $route == "default via 10.0.2.2 dev wan0"* ]] && break
        sleep 0.1
    done
    echo "$route"
    addr=$(ip -4 -o address show dev wan0)
    echo "$addr"
    ip -4 -j address show dev wan0 dynamic
    [[ $route == "default via 10.0.2.2 dev wan0"* ]]
    [[ $addr == *"inet 10.0.2.15/24 "* ]]
    /loimi --config /wan.toml wan-status
}
check_management() {
    for endpoint in /healthz /api/v1/wan/status; do
        exec 3<>/dev/tcp/127.0.0.1/8443
        printf 'GET %s HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer %s\r\nConnection: close\r\n\r\n' "$endpoint" "$TOKEN" >&3
        IFS= read -r -t 3 status <&3 || { echo "No response from $endpoint"; exit 1; }
        exec 3>&-
        echo "$endpoint $status"
        [[ $status == "HTTP/1.1 200 "* ]]
    done
}
ip address add 10.77.0.1/24 dev lo
for attempt in 1 2; do
    /loimi --config /wan.toml serve --start-lan >/tmp/serve.log &
    pid=$!
    check_lease
    for i in {1..50}; do
        kill -0 "$pid"
        if /loimi --config /wan.toml lan status >/dev/null 2>&1; then break; fi
        sleep 0.1
    done
    test "$(</proc/sys/net/ipv4/ip_forward)" = 1
    /loimi --config /wan.toml lan status >/dev/null
    if [[ $attempt == 1 ]]; then
        check_management
        echo WAN_DISCONNECT
        wait_carrier 0
        echo "WAN_DOWN pid=$pid"
        for i in {1..50}; do
            kill -0 "$pid"
            check_empty && break
            sleep 0.1
        done
        ip -4 route show dev wan0
        ip -4 address show dev wan0
        check_empty
        check_management
        echo WAN_RECONNECT
        wait_carrier 1
        check_lease
        echo "WAN_RECOVERED pid=$pid"
    fi
    kill -TERM "$pid"
    wait "$pid"
    test "$(</proc/sys/net/ipv4/ip_forward)" = 0
    check_empty
    echo "WAN_CLEAN $attempt"
done
echo WAN_DHCP_OK
"""


def add_network(root):
    (root / "check").write_text(f"TOKEN={TOKEN}\n" + CHECK)
    (root / "wan.toml").write_text(CONFIG)
    module = subprocess.check_output(["modinfo", "-n", "e1000"], text=True).strip()
    shutil.copy(module, root / "e1000.ko.zst")
    source = "/usr/bin/insmod"
    shutil.copy(source, root / source[1:])
    libs = subprocess.check_output(["ldd", source], text=True)
    for lib in re.findall(r"(/\S+) \(", libs):
        shutil.copy(lib, root / lib[1:].replace("usr/lib64/", "usr/lib/"))


def main():
    kernel = Path("/usr/lib/modules") / platform.release() / "vmlinuz"
    with tempfile.TemporaryDirectory(dir="target", prefix="loimi-systemd-") as tmp:
        root = Path(tmp) / "root"
        root.mkdir()
        populate(root)
        add_network(root)
        image = Path(tmp) / "guest.cpio"
        names = sorted(str(p.relative_to(root)) for p in root.rglob("*"))
        with image.open("wb") as out:
            subprocess.run(["cpio", "-oH", "newc", "--owner=0:0"], cwd=root,
                           input="\n".join(names).encode() + b"\n", stdout=out, check=True)
        # Slirp suppresses the router option with restrict=on. Isolate QEMU
        # in an empty network namespace instead.
        command = [
            "unshare", "-Urn", "qemu-system-x86_64", "-enable-kvm", "-cpu", "host", "-m", "1024",
            "-name", Path(tmp).name, "-nodefaults", "-netdev", "user,id=wan,ipv6=off",
            "-device", "e1000,netdev=wan,id=nic",
            "-object", f"filter-dump,id=trace,netdev=wan,file={tmp}/wan.pcap", "-display", "none",
            "-monitor", "stdio", "-serial", f"file:{tmp}/serial", "-no-reboot", "-kernel", kernel, "-initrd", image,
            "-append", "net.ifnames=0 console=ttyS0 quiet panic=1 systemd.unit=check.service systemd.log_target=console",
        ]
        serial = Path(tmp) / "serial"
        serial.touch()
        with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL) as vm:
            deadline = time.monotonic() + 45
            try:
                for marker, state in [(b"WAN_DISCONNECT", "off"), (b"WAN_RECONNECT", "on")]:
                    while marker not in serial.read_bytes().splitlines():
                        if vm.poll() is not None or time.monotonic() >= deadline:
                            raise SystemExit(f"Missing guest marker {marker!r}")
                        time.sleep(0.05)
                    vm.stdin.write(f"set_link nic {state}\n".encode())
                    vm.stdin.flush()
                if vm.wait(timeout=deadline - time.monotonic()):
                    raise SystemExit("QEMU failed")
            finally:
                if vm.poll() is None:
                    vm.kill()
                    vm.wait()
                output = serial.read_bytes()
                print(output.decode(errors="replace"))

        trace = subprocess.check_output(
            ["tcpdump", "-nnvvr", Path(tmp) / "wan.pcap", "udp port 67"], text=True
        )
        messages = re.findall(r"(?:Option 53|DHCP-Message \(53\)), length 1: (\w+)", trace)
        print("DHCP:", messages)
        if b"WAN_DHCP_OK" not in output.splitlines():
            raise SystemExit(f"WAN DHCP smoke failed\n{trace}")
        dora = ["Discover", "Offer", "Request", "ACK"]
        if messages != dora + (dora + ["Release"]) * 2:
            raise SystemExit(f"Unexpected DHCP exchange:\n{trace}")
        leases = [json.loads(line)[0]["addr_info"][0] for line in output.splitlines()
                  if line.startswith(b'[{"ifindex"')]
        if len(leases) != 3 or any(
            not (lease["local"] == "10.0.2.15" and lease["dynamic"]
                 and 86390 <= lease["preferred_life_time"] <= lease["valid_life_time"] <= 86400)
            for lease in leases
        ):
            raise SystemExit(f"Unexpected dynamic leases: {leases}")
        expected = {"mode": "dhcp", "interface": "wan0", "reason": "configured",
                    "address": "10.0.2.15", "prefix_len": 24, "gateway": "10.0.2.2"}
        reports = [json.loads(line) for line in output.splitlines() if line.startswith(b"{")]
        if len(reports) != 3 or any(not expected.items() <= actual.items() for actual in reports):
            raise SystemExit(f"Unexpected wan-status: {reports}")


if __name__ == "__main__":
    main()
