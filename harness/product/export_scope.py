#!/usr/bin/env python3
"""Verify authenticated redacted diagnostics after successful and rejected refreshes."""
import secret_scope as secret
import wan_smoke as wan


CHECK = r"""
        fields = {"generation", "running", "decisions_evicted", "recent_decisions", "endpoint_cache"}
        for expected in (200, 401):
            headers = {"Authorization": "Bearer " + token} if expected == 200 else {}
            conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=2)
            conn.request("GET", "/api/v1/proxy/diagnostics", headers=headers)
            response = conn.getresponse()
            raw = response.read().decode()
            conn.close()
            assert response.status == expected, (state, expected, response.status)
            forbidden = (*markers, token, "fixture", "192.0.2.1", "relay", "feed")
            assert not any(m in raw for m in forbidden), "secret in diagnostics response"
            if expected == 401:
                assert not any(key in raw for key in fields), "anonymous diagnostics"
                continue
            assert response.headers.get_content_type() == "application/json"
            report = json.loads(raw)
            import subprocess
            output = subprocess.check_output(["loimi", "proxy", "diagnostics", "--config", "/wan.kdl"], timeout=5)
            assert json.loads(output) == report, "CLI differs from API"
            assert not any(m in str(report) for m in forbidden), "secret in diagnostics JSON"
            assert set(report) == fields | {"schema_version", "redacted"}
            assert type(report["schema_version"]) is int and report["schema_version"] == 1
            assert report["redacted"] is True
            assert type(report["running"]) is bool
            for key in ("generation", "decisions_evicted"):
                assert type(report[key]) is int and report[key] >= 0
            assert isinstance(report["recent_decisions"], list)
            assert isinstance(report["endpoint_cache"], dict)
            assert all(report[key] == status[key] for key in fields), "diagnostics differ from status"
        print("EXPORT", state, attempt, flush=True)
"""


if __name__ == "__main__":
    # Insert only after secret_scope has verified the observed refresh outcome.
    before, anchor, after = secret.PROBE.partition('        print("CLEAN", state')
    assert anchor
    lines = wan.run_vm(secret.CONFIG, secret.INIT, secret.PEER, before + CHECK + anchor + after)
    if any(marker in line for line in lines for marker in secret.MARKERS):
        raise SystemExit("secret in guest console")
    if not {"EXPORT ready 1", "EXPORT stale 2", "EXPORT stale 3", "LOIMI_VM_RESULT=0"}.issubset(lines):
        raise SystemExit("\n".join(lines[-20:]))
    print("EXPORT_SCOPE_OK ready stale schema=1 redacted=true anonymous=401")
