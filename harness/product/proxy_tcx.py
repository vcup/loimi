#!/usr/bin/env python3
"""KVM: the LAN proxy places its TCX link and leaves foreign links intact."""
import wan_smoke as wan

CONFIG = wan.CONFIG + 'proxy { default "reject"; }\n'
INIT = wan.INIT.split("ip netns exec router python3")[0] + """
python3 /probe.py
python3 /tcx.py lan0 ingress 0
echo PROXY_TCX_CLEAN
"""

PROBE = wan.MANAGEMENT.split("mime, html")[0] + r"""
import json
import ctypes as ct
import os, signal, socket, struct, subprocess, time
import tcx

def chain():
    return tcx.attachments("lan0", "ingress")

def wait_for(predicate):
    deadline = time.monotonic() + 8
    while True:
        current = chain()
        if predicate(current):
            return current
        assert time.monotonic() < deadline, current
        time.sleep(.05)

# Enable BPF_STATS_RUN_TIME in this guest only, for the life of the FD.
stats = tcx.call(32, struct.pack("=I", 0))

def count(prog):
    fd = tcx.call(13, struct.pack("=I", prog))  # BPF_PROG_GET_FD_BY_ID
    try:
        info = ct.create_string_buffer(208)
        tcx.call(15, struct.pack("=IIQ", fd, len(info), ct.addressof(info)))
        assert struct.unpack_from("=I", info, 4)[0] == prog
        return struct.unpack_from("=Q", info, 200)[0]  # bpf_prog_info.run_cnt
    finally:
        os.close(fd)

def exercise(phase):
    # Send experimental Ethernet frames across the client veth. Neither
    # proxy policy nor the IP stack should consume these before TCX_NEXT.
    with open("/proc/self/ns/net") as gateway, open("/var/run/netns/client") as client:
        os.setns(client.fileno())
        try:
            with socket.socket(socket.AF_PACKET, socket.SOCK_RAW) as sender:
                sender.bind(("eth1", 0))
                frame = bytes.fromhex("ffffffffffff02000000146488b5") + bytes(46)
                before = [count(prog) for prog, _ in foreign]
                for _ in range(32):
                    assert sender.send(frame) == len(frame)
        finally:
            os.setns(gateway.fileno())
    deadline = time.monotonic() + 2
    while True:
        delta = [count(prog) - start for (prog, _), start in zip(foreign, before)]
        if min(delta) >= 32:
            break
        assert time.monotonic() < deadline, (phase, delta)
        time.sleep(.02)
    print("COUNTS", phase, delta, flush=True)

# Two distinct SCHED_CLS programs return TCX_NEXT (-1). Keep their link FDs
# open in this process only; neither is owned by the child gateway.
code = ct.create_string_buffer(struct.pack("=BBhiBBhi", 0xb7, 0, 0, -1, 0x95, 0, 0, 0))
license_buf = ct.create_string_buffer(b"GPL")
hook = tcx.HOOK["ingress"]
links = []
assert not chain()
for name in (b"outside_a", b"outside_b"):
    attr = struct.pack("=IIQQ24x16s4xI", 3, 2, ct.addressof(code), ct.addressof(license_buf), name, hook)
    fd = tcx.call(5, attr)
    links.append(tcx.call(28, struct.pack("=IIII", fd, socket.if_nametoindex("lan0"), hook, 0)))
    os.close(fd)
foreign = chain()
assert len(foreign) == 2 and all(map(all, foreign)), foreign
assert all(len(set(ids)) == 2 for ids in zip(*foreign)), foreign
print("EXTERNAL", foreign, flush=True)
with subprocess.Popen(["loimi", "serve", "--config", "/wan.kdl", "--start-lan"]) as proc:
    try:
        active = wait_for(lambda row: len(row) >= 3 or proc.poll() is not None)
        assert proc.poll() is None and len(active) == 3, active
        assert (active[1:] if first else active[:2]) == foreign, active
        assert all(map(all, active)) and all(len(set(ids)) == 3 for ids in zip(*active)), active
        print("PROXY_FIRST" if first else "PROXY_LAST", active, flush=True)
        _, raw = get("/api/v1/proxy/status", 200, True)
        assert json.loads(raw)["tcx_order"] == ("first" if first else "last")
        exercise("active")
        assert chain() == active
        proc.send_signal(stop)
        assert proc.wait(timeout=10) == (0 if stop == signal.SIGTERM else -signal.SIGKILL)
        remaining = wait_for(lambda row: row == foreign)
        exercise("stopped")
        assert chain() == foreign
        print("PRESERVED", signal.Signals(stop).name, remaining, flush=True)
    finally:
        if proc.poll() is None:
            proc.kill()
os.close(stats)
for link in links:
    os.close(link)
wait_for(lambda row: not row)
"""

if __name__ == "__main__":
    from itertools import product

    for first, mode in product((False, True), ("SIGTERM", "SIGKILL")):
        config = CONFIG.replace('proxy {', 'proxy { tcx-order "first";') if first else CONFIG
        probe = f"import signal\nfirst = {first}\nstop = signal.{mode}\n" + PROBE
        lines = wan.run_vm(config, INIT, "", probe)
        prefixes = ("COUNTS active ", "COUNTS stopped ", "EXTERNAL ", "PROXY_FIRST " if first else "PROXY_LAST ", f"PRESERVED {mode} ", "PROXY_TCX_CLEAN", "LOIMI_VM_RESULT=0")
        if not all(any(line.startswith(prefix) for line in lines) for prefix in prefixes):
            raise SystemExit("\n".join(lines[-40:]))
        print("\n".join(line for line in lines if line.startswith(prefixes)))