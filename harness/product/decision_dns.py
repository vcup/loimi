#!/usr/bin/env python3
import shared_dns as base
import wan_smoke as wan

MARK = '        print("SHARED", label.decode(), flush=True)'
PROBE = base.PROBE.replace(MARK, MARK + r"""
        os.setns(gateway.fileno())
        from contextlib import closing
        with closing(http.client.HTTPConnection("127.0.0.1", 8443, timeout=5)) as conn:
            conn.request("GET", "/api/v1/proxy/status", headers={"Authorization": "Bearer " + TOKEN})
            row = json.loads(conn.getresponse().read())["recent_decisions"][0]
            expected = {b"ambiguous": "ambiguous", b"cleared": "none"}.get(label, "dns")
            assert row["domain_source"] == expected, row
        os.setns(lan.fileno())
        print("SOURCE_OK", expected, flush=True)
""")

if __name__ == "__main__":
    lines = wan.run_vm(base.CONFIG, base.INIT, base.PEER, PROBE)
    sources = [line.split()[1] for line in lines if line.startswith("SOURCE_OK ")]
    if sources != ["dns", "ambiguous", "dns", "none", "dns"] or "LOIMI_VM_RESULT=0" not in lines:
        raise SystemExit("\n".join(lines[-35:]))
    print("DOMAIN_SOURCE_OK", *sources)
