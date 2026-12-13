#!/usr/bin/env python3
"""Drop one PPPoE access concentrator and verify independent recovery in KVM."""
import dual_pppoe as dual


REDIAL = """
first=$(cat /sys/class/net/ppp0/ifindex)
other=$(cat /sys/class/net/ppp1/ifindex)
check_other() {
    kill -0 "$pid"
    test "$(cat /sys/class/net/ppp1/ifindex)" = "$other"
}
kill "$ac0"
ip link set wan0 down
python3 /wait.py single
check_other
ip netns exec client python3 /probe.py 26000
check_other
ip netns exec router0 python3 -u /ac0.py &
ip link set wan0 up
python3 /wait.py dual
ip -j route show default | python3 /status.py
second=$(cat /sys/class/net/ppp0/ifindex)
test "$first" != "$second"
ip netns exec client python3 /probe.py 27000
check_other
echo VERIFIED ppp0=$first-$second ppp1=$other pid=$pid
"""

WAIT = """
import json, subprocess, sys, time
from pathlib import Path
import http.client

single = sys.argv[1] == "single"
expected = ["link1"] if single else ["link0", "link1"]
deadline = time.monotonic() + 18
while True:
    routes = json.loads(subprocess.check_output(["ip", "-j", "route", "show", "default"]))
    conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=4)
    try:
        conn.request("GET", "/api/v1/wan/status", headers={"Authorization": "Bearer @TOKEN@"})
        response = conn.getresponse()
    except OSError as error:
        sys.exit(f"management failure {sys.argv[1]} {routes}: {error}")
    assert response.status == 200, response.status
    state = json.load(response)
    active = sorted(state["active_uplink_ids"])
    route = routes[0] if len(routes) == 1 else {}
    ready = route.get("dev") == "ppp1" if single else len(route.get("nexthops", [])) == 2
    if ready and active == expected and state["offline"] is False and Path("/sys/class/net/ppp0").exists() != single:
        print("ONLINE", active, routes)
        break
    assert time.monotonic() < deadline, (routes, active, state["offline"])
    time.sleep(0.2)
"""


def replace_once(template, anchor, replacement):
    if template.count(anchor) != 1:
        raise ValueError(f"Expected one dual PPPoE fixture anchor: {anchor}")
    return template.replace(anchor, replacement)


def main():
    dual.INIT = replace_once(dual.INIT, "/ac$i.py &", "/ac$i.py &\n    if [ $i = 0 ]; then ac0=$!; fi")
    dual.INIT = replace_once(dual.INIT, "/probe.py active", "/probe.py 25000\n" + REDIAL)
    dual.PROBE = replace_once(dual.PROBE, "range(25000, 25064)", "range(int(sys.argv[1]), int(sys.argv[1])+64)")
    dual.PROBE = replace_once(dual.PROBE, "assert all(counts)", 'assert (counts == [0, 64] if sys.argv[1] == "26000" else all(counts))')
    prepare = dual.prepare_ppp

    def prepare_redial(root):
        prepare(root)
        (root / "wait.py").write_text(WAIT.replace("@TOKEN@", dual.TOKEN))

    dual.prepare_ppp = prepare_redial
    dual.main()


if __name__ == "__main__":
    main()
