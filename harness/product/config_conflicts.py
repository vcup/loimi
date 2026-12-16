#!/usr/bin/env python3
"""KVM: rejected local proxy edits preserve live and fresh WAN traffic."""
import reload_proxy as fixture
import wan_smoke as wan

# Reuse the LAN client, traffic accounting and authenticated management API.
PROBE = fixture.PROBE.split('config = Path("/wan.kdl")')[0] + r"""
config = Path("/wan.kdl")
original = config.read_text()
default = 'default "node:edge"'
assert original.count(default) == 1
cases = {
    "duplicate_node": 'node "edge" { protocol "http"; host "192.0.2.1"; port 3129; }',
    "missing_member": 'group "pool" { strategy "round-robin"; member "edge"; member "absent"; }',
    "missing_hop": 'chain "path" { hop "edge"; hop "absent"; }',
}
direct = original.replace(default, 'default "direct"')
with client() as held:
    echo(held, b"baseline")
    assert api("status") == (1, False)
    for name, fragment in cases.items():
        # If any part of the candidate takes effect, fresh connections go direct.
        config.write_text(direct.replace('default "direct"', fragment + '\n    default "direct"'))
        api("reload", 409)
        assert api("status") == (1, False), name
        echo(held, name.encode())
        with client() as fresh:
            echo(fresh, name.encode())
        assert api("status") == (1, False), name
        print("CONFLICT_OK", name, flush=True)
    config.write_text(direct)
    assert api("reload") == (2, False)
    with client() as fresh:
        fresh.sendall(b"control\n")
        assert fresh.makefile("rb").readline() == b"direct path\n"
    echo(held, b"still proxied")
    print("DIRECT_CONTROL_OK", flush=True)
"""


if __name__ == "__main__":
    lines = wan.run_vm(fixture.CONFIG, fixture.INIT, fixture.PEER, PROBE)
    required = {"CONFLICT_OK duplicate_node", "CONFLICT_OK missing_member",
                "CONFLICT_OK missing_hop", "DIRECT_CONTROL_OK", "LOIMI_VM_RESULT=0"}
    if required.difference(lines):
        raise SystemExit("\n".join(lines[-30:]))
    print("\n".join(line for line in lines if line in required))
