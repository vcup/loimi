"""Offline KVM native DHCP short leases. Build target/debug/loimi first."""
import platform
import shutil
import socket
import struct
import subprocess
import tempfile
import time
from pathlib import Path

from systemd_smoke import populate
from wan_dhcp_smoke import CHECK, add_network

GUEST = CHECK.split("for attempt in")[0] + r"""
echo nameserver 10.77.0.1 >/etc/resolv.conf
export RES_OPTIONS="attempts:1 timeout:1"
/loimi --config /wan.toml serve --start-lan &
pid=$!
check_lease
dns_ok=1
for server in 53 54 55 56; do
    if [[ $server == 56 ]]; then
        for i in {1..120}; do
            check_empty && break
            sleep 0.1
        done
        check_empty
        echo EXPIRED "$(</proc/uptime)"
        check_lease
    fi
    attempts=65
    [[ $server != 54 ]] || attempts=32
    for ((i=1; i<=attempts; i++)); do
        kill -0 "$pid"
        answer=$(getent ahostsv4 "probe-$server-$i.test" || true)
        [[ $answer == "192.0.2.$server "* ]] && break
        sleep 0.1
    done
    echo "$(</proc/uptime)" "$answer"
    [[ $answer == "192.0.2.$server "* ]] || dns_ok=0
    check_lease
done
kill -TERM "$pid"
wait "$pid"
check_empty
test "$dns_ok" = 1
echo LEASE_OK
"""

MAC = bytes.fromhex("020000000001")
SERVER = socket.inet_aton("10.0.2.2")
CLIENT = socket.inet_aton("10.0.2.15")
BROADCAST = bytes([255]) * 4


def udp(mac, src, dst, sport, dport, data):
    header = struct.pack("!BBHHHBBH4s4s", 69, 0, 28 + len(data), 1, 0, 64, 17, 0, src, dst)
    checksum = 65535 - sum(struct.unpack("!10H", header)) % 65535
    return (mac + MAC + b"\x08\x00" + header[:10] + struct.pack("!H", checksum)
            + header[12:] + struct.pack("!HHHH", sport, dport, len(data) + 8, 0) + data)


class Peer:
    stage = 0
    expired = False
    missed = False

    def reply(self, frame):
        mac = frame[6:12]
        if frame[12:14] == b"\x08\x06" and frame[20:22] == b"\x00\x01":
            if frame[38:42] == CLIENT:
                return
            return mac + MAC + frame[12:20] + b"\x00\x02" + MAC + frame[38:42] + frame[22:32]
        if frame[12:15] != b"\x08\x00\x45" or frame[23] != 17:
            return
        dst = frame[30:34]
        sport, port, length = struct.unpack("!HHH", frame[34:40])
        data = frame[42:34 + length]
        if port == 53 and dst[:3] == SERVER[:3]:
            end = data.index(0, 12) + 5
            response = (data[:2] + struct.pack("!5H", 0x8180, 1, 1, 0, 0) + data[12:end]
                        + struct.pack("!HHHIH", 0xc00c, 1, 1, 0, 4) + bytes([192, 0, 2, dst[-1]]))
            return udp(mac, dst, CLIENT, 53, sport, response)
        if port != 67:
            return
        kind = data[242]  # DHCP message type is the first option
        age = time.monotonic() - getattr(self, "bound", time.monotonic())
        print(f"stage={self.stage} age={age:.2f} DHCP={kind} xid={data[4:8].hex()} dst={socket.inet_ntoa(dst)}")
        if kind == 1:
            if self.stage == 3 and not self.expired:
                if age < 7.8:
                    raise RuntimeError(f"premature discovery after {age:.2f}s")
                self.expired = True
                return  # drop first rediscovery
            response = 2
        elif kind == 3:
            if self.stage in (1, 2, 3) and not self.expired:
                if data[12:16] != CLIENT or age < 1.8:
                    raise RuntimeError("invalid renewal")
                if self.stage == 1 and dst != SERVER:
                    raise RuntimeError("expected unicast T1")
                if self.stage == 2:
                    if dst == SERVER:
                        self.missed = True
                        return
                    if not self.missed or dst != BROADCAST or age < 4.8:
                        raise RuntimeError("expected broadcast T2 after failed T1")
                if self.stage == 3:
                    return
            self.stage += 1
            self.bound = time.monotonic()
            response = 5
        else:
            return
        dns = bytes([10, 0, 2, 56 if self.expired else 52 + max(self.stage, 1)])
        options = bytes([53, 1, response])
        for code, value in [(54, SERVER), (1, bytes([255, 255, 255, 0])), (3, SERVER),
                            (6, dns), (51, 8), (58, 2), (59, 5)]:
            options += bytes([code, 4]) + (value.to_bytes(4, "big") if isinstance(value, int) else value)
        packet = b"\x02" + data[1:16] + CLIENT + SERVER + data[24:240] + options + b"\xff"
        return udp(mac, SERVER, CLIENT if dst == SERVER else BROADCAST, 67, 68, packet.ljust(300, b"\0"))


def main():
    server = Peer()
    kernel = Path("/usr/lib/modules") / platform.release() / "vmlinuz"
    with tempfile.TemporaryDirectory(dir="target", prefix="loimi-systemd-") as tmp:
        root = Path(tmp) / "root"
        root.mkdir()
        populate(root)
        add_network(root)
        shutil.copy("/usr/bin/getent", root / "usr/bin/getent")
        (root / "check").write_text(GUEST)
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
                try:
                    while header := peer.recv(4, socket.MSG_WAITALL):
                        size = int.from_bytes(header, "big")
                        if packet := server.reply(peer.recv(size, socket.MSG_WAITALL)):
                            peer.sendall(struct.pack("!I", len(packet)) + packet)
                    vm.wait(timeout=5)
                finally:
                    vm.kill()
                    serial.seek(0)
                    output = serial.read()
                    print(output.decode(errors="replace"))
            if not server.expired or server.stage != 4 or vm.returncode or b"LEASE_OK" not in output.splitlines():
                raise SystemExit("Lease smoke failed")


if __name__ == "__main__":
    main()
