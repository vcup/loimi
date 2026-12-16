#!/usr/bin/env python3
"""KVM: local proxy fragments affect revisions and switch routes only on valid reload."""
import manage_subscriptions as management
import reload_proxy as fixture
import wan_smoke as wan

CONFIG = wan.CONFIG + '''proxy {
    manage-subscriptions #true
    include "nodes.kdl"
}
'''
INIT = fixture.INIT.replace("loimi serve", """cat >/nodes.kdl <<'KDL'
node "edge" { protocol "http"; host "192.0.2.1"; port 3128; }
default "node:edge"
KDL
chmod 600 /nodes.kdl
loimi serve""")

PROBE = fixture.PROBE.split('config = Path("/wan.kdl")')[0]
PROBE += management.PROBE.split("def denied(")[0] + r"""
nodes = Path("/nodes.kdl")
main = config.read_bytes()
original = nodes.read_text()
direct = original.replace('default "node:edge"', 'default "direct"')
with client() as held:
    echo(held, b"baseline")
    initial = call("subscriptions")
    nodes.write_text(direct)
    changed = call("subscriptions")
    assert changed["revision"] != initial["revision"]
    assert changed["subscriptions"] == initial["subscriptions"] == []
    for action in ("put", "delete"):
        edit(action, changed["revision"], 403)
        assert config.read_bytes() == main and nodes.read_text() == direct
    assert call("subscriptions") == changed
    with client() as fresh:
        echo(fresh, b"before reload")
    print("INCLUDE_READ_ONLY_OK", flush=True)

    nodes.write_text(direct + original.splitlines()[0] + "\n")
    api("reload", 409)
    assert api("status") == (1, False)
    echo(held, b"after failed reload")
    with client() as fresh:
        echo(fresh, b"last good route")
    assert api("status") == (1, False)
    print("INCLUDE_ROLLBACK_OK", flush=True)

    nodes.write_text(direct)
    assert api("reload") == (2, False)
    with client() as fresh:
        fresh.sendall(b"control\n")
        assert fresh.makefile("rb").readline() == b"direct path\n"
    echo(held, b"still proxied")
    assert config.read_bytes() == main
    print("INCLUDE_SWITCH_OK", flush=True)
"""


if __name__ == "__main__":
    lines = wan.run_vm(CONFIG, INIT, fixture.PEER, PROBE)
    required = {"INCLUDE_READ_ONLY_OK", "INCLUDE_ROLLBACK_OK", "INCLUDE_SWITCH_OK", "LOIMI_VM_RESULT=0"}
    if required.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("\n".join(line for line in lines if line in required))
