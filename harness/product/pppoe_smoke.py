"""Offline Arch KVM PPPoE check. Build target/debug/loimi and run from repo root."""

import argparse
import json
import os
import platform
import select
import time
import re
import shutil
import socket
import struct
import subprocess
import tempfile
from pathlib import Path

from systemd_smoke import populate
from wan_smoke import HARNESS, TOKEN

ACCOUNT = "pap-smoke-user"
PASSWORD = "pap-smoke-secret"
REJECT_SID = 99

CHECK = r"""set -eu
finish() {
    if [[ $? != 0 && -f /tmp/serve.log ]]; then
        sleep 1
        while IFS= read -r line; do echo "$line"; done < /tmp/serve.log
    fi
    systemctl reboot --force --force
}
trap finish EXIT
for module in e1000 slhc ppp_generic pppox pppoe; do insmod /$module.ko.zst; done
ip link set eth0 name eth1
ip link set eth1 up
[[ ! -e /sys/class/net/ppp0 && -z $(ip -4 route show default) ]]
# loimi owns the connection identity; no peer or secrets file may exist.
for path in /etc/ppp/peers /etc/ppp/peers/loimi-wan /etc/ppp/pap-secrets /etc/ppp/chap-secrets /etc/ppp/options /etc/ppp/resolv.conf; do
    [[ ! -e $path ]]
done
if [[ -e /managed ]]; then
    ip link set lo up
    for module in veth; do insmod /$module.ko.zst; done
    ip netns add client
    ip link add lan0 type veth peer name eth1 netns client
    ip addr add 10.77.0.1/24 dev lan0
    ip link set lan0 up
    ip route add 255.255.255.255/32 dev lan0
    ip -n client link set eth1 address 02:00:00:00:14:64 up
    # An external default route at a backup metric is configuration to
    # preserve, not a reason for managed PPPoE to refuse startup.
    ip route add default dev lan0 metric 100
    [[ $(ip -4 route show default dev lan0) == default* ]]
    python3 /tcx.py lan0 ingress 0
    if [[ -e /reject-first ]]; then
        ip -color=never -4 monitor route &
        monitor=$!
    fi
    /loimi --config /wan.kdl serve --start-lan >/tmp/serve.log 2>&1 &
else
    # Test peer: explicit options and a private two-line +ua file, no peer file.
    # /root persists across systemd's /run tmpfs mount; the file is 0600 root.
    # pppd 2.5.5 only accepts tty options before the plugin's nic-<dev>.
    pppd nocrtscts nolock local plugin pppoe.so nic-eth1 ifname ppp0 \
        +ua /root/loimi-external-ppp/credentials \
        nodetach logfd 1 noipdefault defaultroute usepeerdns hide-password noresolvconf \
        noauth noproxyarp mtu 1492 mru 1492 \
        lcp-echo-interval 20 lcp-echo-failure 3 &
fi
pid=$!
check_managed_state() {
    python3 - <<'PY'
import glob, os, stat

dirs = glob.glob("/run/loimi-ppp-*")
assert len(dirs) == 1, dirs
directory = dirs[0]
info = os.stat(directory)
assert stat.S_ISDIR(info.st_mode) and stat.S_IMODE(info.st_mode) == 0o700 and info.st_uid == 0, (directory, oct(info.st_mode), info.st_uid)
expected = open("/expected-credentials").read()
assert expected.endswith("\n") and expected.count("\n") == 2, "unexpected expected-credentials shape"
path = os.path.join(directory, "credentials")
info = os.stat(path)
assert stat.S_ISREG(info.st_mode) and stat.S_IMODE(info.st_mode) == 0o600 and info.st_uid == 0, (path, oct(info.st_mode), info.st_uid)
assert open(path).read() == expected, "managed PPP credentials do not match the configured account"
# The ip-up hook runs just after IPCP; wait for its private record file.
import time
for _ in range(100):
    if os.path.exists(os.path.join(directory, "dns")):
        break
    time.sleep(0.05)
else:
    raise AssertionError(("missing dns hook record", os.listdir(directory)))
PY
}
check_session() {
    for i in {1..250}; do
        kill -0 "$pid"
        route=$(ip -4 route show default dev ppp0 2>/dev/null || true)
        [[ -n $route ]] && break
        sleep 0.1
    done
    echo "$route"
    [[ $route == default* ]]
    addr=$(ip -4 -o addr show dev ppp0)
    echo "$addr"
    [[ $addr == *"inet 192.0.2.$1 peer 192.0.2.1/32"* ]]
    [[ $(ip link show ppp0) == *"mtu 1492 "* ]]
    [[ ! -e /etc/ppp/resolv.conf ]]
    if [[ -e /managed ]]; then
        check_managed_state
        # loimi's own default identity: dev, proto static, prefsrc, no gateway,
        # metric 0. The external lan0 default must still coexist.
        ip -j -4 route show table main default dev ppp0 | python3 -c 'import json, sys; r = json.load(sys.stdin); assert len(r) == 1, r; r = r[0]; assert r["dst"] == "default" and r["protocol"] == "static" and r.get("prefsrc") == sys.argv[1] and r.get("metric", 0) == 0 and r.get("gateway") is None, r' "192.0.2.$1"
        [[ $(ip -4 route show default dev lan0) == default* ]]
    fi
    if [[ -e /ipv6 ]]; then
        for i in {1..100}; do
            report=$(/loimi --config /wan.kdl wan inspect -o json)
            if python3 -c 'import json, sys; s=json.loads(sys.argv[1])["ipv6"]; assert s["reason"] == "negotiated" and s["peer"] == "fe80::" + sys.argv[2], s' "$report" "$1"; then break; fi
            sleep 0.2
        done
        [[ $i != 100 ]]
        echo "IPV6CP_OK $1"
    fi
}
if [[ -e /managed ]]; then
    if [[ -e /reject-first ]]; then check_session 2; fi
    ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
    probe() {
        ip netns exec client python3 - "$1" <<'PY'
import socket, sys
with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
    sock.settimeout(0.25)
    sock.connect(("198.51.100.9", 9000))
    payload = b"ppp-session-" + sys.argv[1].encode()
    for attempt in range(24):
        sock.send(payload)
        try:
            response = sock.recv(256)
        except TimeoutError:
            continue
        assert response == b"reply:" + payload
        break
    else:
        raise TimeoutError(payload)
    local = sock.getsockname()
    print("LAN_UDP_OK", local, payload)

# Inspect the live binding only after the client receives its reply.
import ctypes as ct
import struct
from socket import inet_aton

import tcx
maps = {}
for mid in tcx.map_ids():
    fd = tcx.map_fd(mid)
    info = tcx.map_info(fd)
    name = info.raw[24:40].rstrip(b"\0")
    if name in (b"forward", b"reverse"):
        assert struct.unpack_from("=II", info.raw, 8) == (16, 2 if name == b"forward" else 24)
        maps.setdefault(name, []).append(fd)

def unique_binding(name, key, size):
    # IPv6 policy installation may transiently expose another object with
    # empty IPv4 maps. Require exactly one hit for this live client flow.
    hits = []
    for fd in maps[name]:
        value = ct.create_string_buffer(size)
        if tcx.lookup(fd, key, value) == 0:
            hits.append(value)
    assert len(hits) == 1, (name, len(maps[name]), len(hits))
    return hits[0]

client, port = local
key = inet_aton(client) + inet_aton("198.51.100.9") + struct.pack("!HH", port, 9000) + struct.pack("=I", 17)
translated = unique_binding(b"forward", key, 2)
wan = f"192.0.2.{int(sys.argv[1]) + 1}"
wire = inet_aton(wan) + key[4:8] + translated.raw + key[10:]
binding = unique_binding(b"reverse", wire, 24)
assert binding.raw[:16] == key
print("OWNCT_UDP_OK", wan, int.from_bytes(translated.raw, "big"))
PY
    }
    probe6() {
        [[ -e /ipv6 ]] || return 0
        ip netns exec client python3 - "$1" <<'PY'
import ipaddress, json, socket, subprocess, sys, time
sid = int(sys.argv[1])
prefix = ipaddress.ip_network(f'2001:db8:100:{sid}::/64')
remote = ('2001:db8:feed::9', 9000)
for _ in range(100):
    links = json.loads(subprocess.check_output(['ip', '-j', '-6', 'addr', 'show', 'dev', 'eth1']))
    candidates = [a['local'] for a in links[0]['addr_info']
                  if not a.get('tentative') and ipaddress.ip_address(a['local']) in prefix]
    if candidates:
        break
    time.sleep(.1)
else:
    raise RuntimeError(f'No LAN SLAAC address in {prefix}')
with socket.socket(socket.AF_INET6, socket.SOCK_DGRAM) as sock:
    sock.bind((candidates[0], 0))
    sock.settimeout(.25)
    request = f'ppp-v6-session-{sid}'.encode()
    for _ in range(24):
        sock.sendto(request, remote)
        try:
            reply, peer = sock.recvfrom(256)
        except TimeoutError:
            continue
        assert peer[:2] == remote and reply == b'reply:' + request, (peer, reply)
        print('LAN_IPV6_UDP_OK', sid, candidates[0])
        break
    else:
        raise TimeoutError(request)
PY
    }
    check_session 2
    if [[ -e /reject-first ]]; then kill "$monitor"; fi
    [[ $(ip -4 route show default dev ppp0) == default* ]]
    [[ $(ip -4 route show default dev lan0) == default* ]]
    probe 1
    probe6 1
else
    check_session 2
fi
if [[ -e /wan.kdl ]]; then /loimi --config /wan.kdl wan inspect -o json; fi
if [[ -e /managed ]]; then
    base=http://127.0.0.1:8443
    report_wan() {
        status=$(curl -fsS --max-time 3 -H "Authorization: Bearer @TOKEN@" "$base/api/v1/wan/status")
        echo "WAN_API $status"
    }
    report_wan
    echo SEND_PADT
    for i in {1..100}; do
        kill -0 "$pid"
        [[ -z $(ip -4 route show default dev ppp0) ]] && break
        sleep 0.1
    done
    [[ -z $(ip -4 route show default dev ppp0) ]]
    # Withdrawing loimi's own default must leave the external default intact.
    [[ $(ip -4 route show default dev lan0) == default* ]]
    if [[ -e /ipv6 ]]; then
        [[ -z $(ip -6 -o addr show dev ppp0 scope link 2>/dev/null || true) ]]
        [[ -z $(ip -6 route show default dev ppp0 2>/dev/null || true) ]]
        for i in {1..40}; do
            [[ -z $(ip -6 -o addr show dev lan0 scope global) ]] && break
            sleep 0.1
        done
        [[ -z $(ip -6 -o addr show dev lan0 scope global) ]]
        echo IPV6CP_WITHDRAWN
    fi
    curl -fsS --max-time 3 "$base/healthz" >/dev/null
    echo HEALTH_DURING_PADT_OK
    echo ROUTE_WITHDRAWN
    check_session 3
    [[ $(ip -4 route show default dev ppp0) == default* ]]
    [[ $(ip -4 route show default dev lan0) == default* ]]
    probe 2
    probe6 2
    report_wan
    echo REDIAL_OK
    kill -TERM "$pid"
    wait "$pid"
    python3 - <<'PY'
from pathlib import Path

password = Path("/expected-credentials").read_text().splitlines()[1]
assert password not in Path("/tmp/serve.log").read_text(), "PPP password leaked into the serve log"
PY
    while IFS= read -r line; do echo "$line"; done < /tmp/serve.log
    [[ ! -e /sys/class/net/ppp0 ]]
    [[ -z $(ip -4 route show default dev ppp0) ]]
    [[ $(ip -4 route show default dev lan0) == default* ]]
    [[ ! -e /ipv6 || -z $(ip -6 -o addr show dev lan0 scope global) ]]
    for direction in ingress egress; do
        python3 /tcx.py lan0 "$direction" 0
    done
    python3 -c 'import glob; assert not glob.glob("/run/loimi-ppp-*")'
    for path in /etc/ppp/peers /etc/ppp/peers/loimi-wan /etc/ppp/pap-secrets /etc/ppp/chap-secrets /etc/ppp/resolv.conf; do
        [[ ! -e $path ]]
    done
    echo MANAGED_STOP_OK
fi
for path in /etc/ppp/peers/loimi-wan /etc/ppp/pap-secrets /etc/ppp/chap-secrets /etc/ppp/resolv.conf; do
    [[ ! -e $path ]]
done
echo PPPOE_OK
"""


def prepare(root, wan_status, managed, ipv6):
    populate(root)
    if ipv6:
        (root / "ipv6").touch()
    if managed:
        (root / "managed").touch()
        shutil.copy(HARNESS / "roles/tcx.py", root)
        shutil.copy(HARNESS / "roles/dhcp_client.py", root)
        stdlib = Path(os.__file__).parent
        shutil.copytree(stdlib, root / "usr/lib" / stdlib.name,
                        ignore=shutil.ignore_patterns("site-packages", "test", "__pycache__"))
    if wan_status or managed:
        (root / "wan.kdl").write_text(f"""schema 1
management {{
listen "127.0.0.1:8443"
token "{TOKEN}"
}}
dns {{
upstream "192.0.2.53:53"
}}
wan {{
mode "pppoe"
interface "ppp0"
device "eth1"
username "{ACCOUNT}"
password "{PASSWORD}"
ipv6 #{str(ipv6).lower()}
}}
lan {{
masquerade #{str(managed).lower()}
enabled #true
interface "{'lan0' if managed else 'lo'}"
address "10.77.0.1/24"
pool-start "10.77.0.100"
pool-end "10.77.0.120"
lease-path "/tmp/leases.toml"
forwarding-state-path "/tmp/forwarding.toml"
wan-interface "ppp0"
}}
""")
    (root / "check").write_text(CHECK.replace("@TOKEN@", TOKEN))
    (root / "usr/sbin").symlink_to("bin")
    # An empty /etc/ppp makes the negative peers/secrets/resolv.conf checks
    # meaningful: pppd would create resolv.conf here if noresolvconf were lost.
    ppp = root / "etc/ppp"
    ppp.mkdir(mode=0o700)
    ppp.chmod(0o700)
    if managed:
        expected = root / "expected-credentials"
        expected.write_text(f"{ACCOUNT}\n{PASSWORD}\n")
        expected.chmod(0o600)
    else:
        # systemd mounts a fresh tmpfs on /run in this guest, so the external
        # pppd's +ua file lives under /root instead of the initramfs /run.
        external = root / "root/loimi-external-ppp"
        external.mkdir(mode=0o700)
        external.chmod(0o700)
        credentials = external / "credentials"
        credentials.write_text(f"{ACCOUNT}\n{PASSWORD}\n")
        credentials.chmod(0o600)
    (root / "var/run").symlink_to("../run")
    modules = "e1000 slhc ppp_generic pppox pppoe"
    if managed:
        modules += " veth"
    for name in modules.split():
        module = subprocess.check_output(["modinfo", "-n", name], text=True).strip()
        shutil.copy(module, root / f"{name}.ko.zst")
    plugin, = Path("/usr/lib/pppd").glob("*/pppoe.so")
    extras = ["/usr/bin/python3", "/usr/lib/libffi.so.8"] if managed else []
    for source in (*extras, "/usr/bin/curl", "/usr/bin/insmod", "/usr/bin/pppd", "/usr/lib/ossl-modules/legacy.so", str(plugin)):
        libs = subprocess.check_output(["ldd", source], text=True)
        for path in [source, *re.findall(r"(/[^ ]+) [(]", libs)]:
            dest = root / path[1:].replace("usr/lib64/", "usr/lib/")
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(path, dest)


def checksum(data):
    data += bytes(len(data) % 2)
    total = sum(struct.unpack(f"!{len(data) // 2}H", data))
    while total >> 16:
        total = (total & 65535) + (total >> 16)
    return ~total & 65535


def udp_reply(ip, sid, observed):
    if ip[12:15] == bytes([10, 77, 0]):
        raise ValueError(f"LAN source leaked on PPP session {sid}: {socket.inet_ntoa(ip[12:16])}")
    if len(ip) < 28 or ip[9] != 17 or ip[16:20] != socket.inet_aton("198.51.100.9"):
        return None
    src, dst = ip[12:16], ip[16:20]
    port, service, length, check = struct.unpack_from("!HHHH", ip, 20)
    payload = ip[28:]
    print(f"PPP_UDP sid={sid} source={socket.inet_ntoa(src)}:{port} payload={payload!r}")
    if src != socket.inet_aton(f"192.0.2.{sid + 1}") or service != 9000 or payload != f"ppp-session-{sid}".encode():
        raise ValueError("unexpected PPPoE UDP source or probe")
    pseudo = src + dst + struct.pack("!HH", 17, length)
    if checksum(ip[:20]) or length != len(ip) - 20 or (check and checksum(pseudo + ip[20:])):
        raise ValueError("invalid outbound UDP or IPv4 checksum/length")
    observed.add(sid)
    data = b"reply:" + payload
    udp = struct.pack("!HHHH", service, port, len(data) + 8, 0) + data
    check = checksum(dst + src + struct.pack("!HH", 17, len(udp)) + udp) or 0xffff
    udp = udp[:6] + struct.pack("!H", check) + data
    header = struct.pack("!BBHHHBBH", 0x45, 0, 20 + len(udp), sid, 0, 64, 17, 0) + dst + src
    return header[:10] + struct.pack("!H", checksum(header)) + header[12:] + udp


def ipv6_packet(src, dst, protocol, data, hop=64):
    pseudo = src + dst + struct.pack('!I3xB', len(data), protocol)
    offset = 6 if protocol == 17 else 2
    data = data[:offset] + struct.pack('!H', checksum(pseudo + data) or 65535) + data[offset + 2:]
    return struct.pack('!IHBB', 6 << 28, len(data), protocol, hop) + src + dst + data


def ipv6_reply(ip, sid, observed):
    if len(ip) < 40:
        return []
    source, destination = ip[8:24], ip[24:40]
    peer = socket.inet_pton(socket.AF_INET6, f'fe80::{sid + 1}')
    all_nodes = socket.inet_pton(socket.AF_INET6, 'ff02::1')
    router_ad = ipv6_packet(peer, all_nodes, 58, struct.pack('!BBHBBHII', 134, 0, 0, 64, 0, 60, 0, 0), hop=255)
    if ip[6] == 58 and ip[40:41] == bytes([133]):
        return [router_ad]
    if ip[6] != 17 or len(ip) < 52:
        return []
    port, service = struct.unpack_from('!HH', ip, 40)
    data = ip[48:]
    prefix = socket.inet_pton(socket.AF_INET6, f'2001:db8:100:{sid}::')

    def udp(src, dst, sport, dport, data):
        return ipv6_packet(src, dst, 17, struct.pack('!HHH2x', sport, dport, len(data) + 8) + data)

    if (port, service) == (546, 547) and data[0] in (1, 3, 5, 6):
        def option(code, data):
            return struct.pack('!HH', code, len(data)) + data
        options = {}
        i = 4
        while i < len(data):
            code, length = struct.unpack_from('!HH', data, i)
            i += 4
            assert i + length <= len(data)
            options[code] = data[i:i + length]
            i += length
        delegation = option(26, struct.pack('!IIB', 60, 90, 64) + prefix)
        msg = (bytes([2 if data[0] == 1 else 7]) + data[1:4] + option(1, options[1])
               + option(2, bytes.fromhex('000200000001') + b'pppoe-smoke')
               + option(25, options[25][:4] + struct.pack('!II', 30, 45) + delegation))
        return [router_ad, udp(peer, source, 547, 546, msg)]
    remote = socket.inet_pton(socket.AF_INET6, '2001:db8:feed::9')
    if destination == remote:
        assert source[:8] == prefix[:8] and service == 9000 and data == f'ppp-v6-session-{sid}'.encode()
        print(f'PPP_IPV6_UDP sid={sid} source={socket.inet_ntop(socket.AF_INET6, source)}:{port}')
        observed.add(sid)
        return [udp(remote, source, service, port, b'reply:' + data)]
    return []


def reply(frame, sid, observed, ipv6, observed_ipv6):
    """Echo discovery tags and negotiate PAP, IPCP and optional IPv6CP."""
    if frame[12:14] not in (bytes.fromhex("8863"), bytes.fromhex("8864")):
        return []
    header = frame[6:12] + bytes.fromhex("020000000001") + frame[12:15]
    payload = frame[20:20 + int.from_bytes(frame[18:20], "big")]

    def packet(code, session, data):
        return header + struct.pack("!BHH", code, session, len(data)) + data

    if frame[15] == 0x09:  # PADI -> PADO
        return [packet(7, 0, bytes.fromhex("01020002") + b"AC" + payload)]
    if frame[15] == 0x19:  # PADR -> PADS
        return [packet(0x65, sid, payload)]
    if int.from_bytes(frame[16:18], "big") != sid or frame[15] or len(payload) < 6:
        return []
    protocol, code, ident, length = struct.unpack_from("!HBBH", payload)
    if protocol == 0x0021:
        response = udp_reply(payload[2:], sid, observed)
        return [packet(0, sid, payload[:2] + response)] if response else []
    if protocol == 0x0057 and ipv6:
        return [packet(0, sid, payload[:2] + data) for data in ipv6_reply(payload[2:], sid, observed_ipv6)]
    options = payload[6:length + 2]

    def control(kind, seq, data):
        return packet(0, sid, struct.pack("!HBBH", protocol, kind, seq, len(data) + 4) + data)

    if protocol == 0xC021 and code == 5:  # Terminate-Ack after PAP rejection
        return [control(6, ident, b"")]
    if code != 1:
        return []
    if protocol == 0xC021:  # LCP Configure-Ack and request PAP
        return [control(2, ident, options), control(1, 1, bytes.fromhex("0304c023"))]
    if protocol == 0xC023:
        if options != b"".join(bytes([len(s)]) + s.encode() for s in (ACCOUNT, PASSWORD)):
            raise ValueError("Unexpected PAP credentials")
        return [control(3 if sid == REJECT_SID else 2, ident, bytes([0]))]
    if protocol == 0x8021:  # IPCP: NAK the initial address and offer ours
        local = bytes.fromhex("0306c00002") + bytes([sid + 1])
        if local not in options:
            return [control(3, ident, local), control(1, 2, bytes.fromhex("0306c0000201"))]
        return [control(2, ident, options)]
    if protocol == 0x8057 and ipv6:
        peer_id = bytes.fromhex("010a") + (sid + 1).to_bytes(8, "big")
        if len(options) != 10 or options[:2] != peer_id[:2] or options[2:] == bytes(8) or options == peer_id:
            raise ValueError(f"Invalid or conflicting IPv6CP identifier: {options.hex()}")
        return [control(2, ident, options), control(1, 3, peer_id)]
    return []


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--wan-status", action="store_true", help="also verify loimi reports configured PPPoE")
    parser.add_argument("--managed", action="store_true", help="start, redial and stop PPPoE via loimi serve --start-lan")
    parser.add_argument("--reject-first", action="store_true", help="require managed recovery after PAP rejection")
    parser.add_argument("--ipv6", action="store_true", help="verify IPv6CP identity, withdrawal and redial")
    args = parser.parse_args()
    if args.ipv6 and not args.managed:
        parser.error("--ipv6 requires --managed")
    if args.reject_first and not args.managed:
        parser.error("--reject-first requires --managed")
    kernel = Path("/usr/lib/modules") / platform.release() / "vmlinuz"
    with tempfile.TemporaryDirectory(dir="target", prefix="loimi-systemd-") as tmp:
        root = Path(tmp) / "root"
        root.mkdir()
        prepare(root, args.wan_status, args.managed, args.ipv6)
        if args.reject_first:
            (root / "reject-first").touch()
        image = Path(tmp) / "guest.cpio"
        names = sorted(str(p.relative_to(root)) for p in root.rglob("*"))
        with image.open("wb") as out:
            subprocess.run(["cpio", "-oH", "newc", "--owner=0:0"], cwd=root,
                           input="\n".join(names).encode() + b"\n", stdout=out, check=True)
        command = [
            "qemu-system-x86_64", "-enable-kvm", "-cpu", "host", "-m", "1024",
            "-name", Path(tmp).name, "-nodefaults",  "-display", "none",
            "-serial", "stdio", "-no-reboot", "-kernel", kernel, "-initrd", image,
            "-append", "net.ifnames=0 console=ttyS0 quiet panic=1 systemd.unit=check.service systemd.log_target=console",
        ]

        peer, nic = socket.socketpair()
        with peer, nic, tempfile.TemporaryFile() as serial:
            command += ["-nic", f"socket,model=e1000,fd={nic.fileno()}"]
            with subprocess.Popen(command, pass_fds=(nic.fileno(),), stdout=serial) as vm:
                nic.close()
                peer.settimeout(30)
                sid = REJECT_SID if args.reject_first else 1
                rejected = False
                authenticated = set()
                observed = set()
                observed_ipv6 = set()
                deadline = time.monotonic() + (65 if args.ipv6 else 45)
                try:
                    while time.monotonic() < deadline:
                        if args.managed and sid == 1 and 1 in authenticated:
                            # Read console progress without moving QEMU’s file offset.
                            if b"SEND_PADT" in os.pread(serial.fileno(), 1 << 20, 0).splitlines():
                                padt = client + bytes.fromhex("020000000001886311a700010000")
                                peer.sendall(struct.pack("!I", len(padt)) + padt)
                                sid = 2
                                print("Sent PADT for session 1")
                                # Hold the next discovery until the guest observes teardown.
                                while time.monotonic() < deadline and vm.poll() is None:
                                    if b"ROUTE_WITHDRAWN" in os.pread(serial.fileno(), 1 << 20, 0).splitlines():
                                        break
                                    time.sleep(0.05)
                                if vm.poll() is not None:
                                    break
                        if not select.select([peer], [], [], 0.05)[0]:
                            continue
                        header = peer.recv(4, socket.MSG_WAITALL)
                        if not header:
                            break
                        size = int.from_bytes(header, "big")
                        frame = peer.recv(size, socket.MSG_WAITALL)
                        if rejected and sid == REJECT_SID and frame[12:16] == bytes.fromhex("88631109"):
                            sid = 1  # Require fresh discovery before accepting PAP.
                        for packet in reply(frame, sid, observed, args.ipv6, observed_ipv6):
                            if packet[20:23] == bytes.fromhex("c02303"):
                                rejected = True
                                print("PAP_REJECTED")
                            if args.reject_first and not authenticated and packet[20:23] == bytes.fromhex("c02302"):
                                if re.search(rb"(?m)^default ", os.pread(serial.fileno(), 1 << 20, 0)):
                                    raise ValueError("Default route before successful PAP")
                            peer.sendall(struct.pack("!I", len(packet)) + packet)
                            if packet[20:23] == bytes.fromhex("c02302"):
                                client = frame[6:12]
                                authenticated.add(sid)
                    else:
                        raise TimeoutError("PPPoE guest timed out")
                    vm.wait(timeout=5)
                finally:
                    vm.kill()
                    serial.seek(0)
                    output = serial.read()
                    for line in output.splitlines():
                        if PASSWORD.encode() in line or TOKEN.encode() in line:
                            raise SystemExit("Credential exposed in guest output")
                        # The WAN API readback reports the configured PPPoE
                        # username, but never the password or token.
                        if ACCOUNT.encode() in line and not line.startswith(b"WAN_API "):
                            raise SystemExit("Credential exposed in guest output")
                    print(output.decode(errors="replace"))
            if args.reject_first and (not rejected or b"default dev ppp0" not in output):
                raise SystemExit("Missing rejection or route evidence")
            if args.managed and authenticated != {1, 2}:
                raise SystemExit(f"Expected two PAP sessions, got {authenticated}")
            if vm.returncode or b"PPPOE_OK" not in output.splitlines():
                raise SystemExit("PPPoE smoke failed")
            if args.ipv6 and not {b"IPV6CP_OK 2", b"IPV6CP_WITHDRAWN", b"IPV6CP_OK 3"} <= set(output.splitlines()):
                raise SystemExit("Missing IPv6CP lifecycle evidence")
            if args.ipv6 and observed_ipv6 != {1, 2}:
                raise SystemExit(f'Missing routed IPv6 UDP on PPP sessions: {observed_ipv6}')
            if args.managed:
                if observed != {1, 2}:
                    raise SystemExit(f"Missing PPPoE UDP probes, observed sessions {observed}")
                snapshots = [json.loads(line[8:]) for line in output.splitlines() if line.startswith(b"WAN_API ")]
                for api, address in zip(snapshots, ("192.0.2.2", "192.0.2.3"), strict=True):
                    for section in ("config", "active"):
                        identity = {"mode": "pppoe", "interface": "ppp0",
                                    "device": "eth1", "username": ACCOUNT}
                        if not identity.items() <= api[section].items() or "password" in api[section]:
                            raise SystemExit("WAN API exposed the wrong PPPoE identity")
                    active = {"mode": "pppoe", "interface": "ppp0", "address": address,
                              "carrier": True, "main_default_matches": True,
                              "foreign_defaults": 1, "reason": "default_shared"}
                    if not active.items() <= api["observation"].items():
                        raise SystemExit("WAN API did not report the expected PPP session")
                    interface = api["interface"]
                    ipv4 = [a["address"] for a in interface["addresses"] if a["family"] == "inet"]
                    if interface["name"] != "ppp0" or ipv4 != [active["address"]]:
                        raise SystemExit(f"Expected local PPP address in inventory, got {interface}")
            if args.wan_status or args.managed:
                # Managed: loimi's own default coexists with the external lan0
                # default. External pppd: its default is not loimi's identity.
                reason = "default_shared" if args.managed else "default_external"
                expected = {"mode": "pppoe", "interface": "ppp0",
                            "reason": reason, "foreign_defaults": 1}
                reports = [json.loads(line) for line in output.splitlines() if line.startswith(b"{")]
                if len(reports) != 1 or not expected.items() <= reports[0].items():
                    raise SystemExit(f"Unexpected wan inspect: {reports}")


if __name__ == "__main__":
    main()
