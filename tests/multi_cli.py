"""Read-only CLI diagnostics; no gateway or network setup required."""
import json
import subprocess
import tempfile
from pathlib import Path

BINARY = Path(__file__).resolve().parents[1] / "target/release/loimi"


def status(config):
    result = subprocess.run([BINARY, "wan", "inspect", "--config", config],
                            capture_output=True, text=True)
    for secret in ("private-peer", "01234567890123456789012345678901"):
        assert secret not in result.stdout + result.stderr
    assert result.returncode == 0, result.stderr
    return json.loads(result.stdout)


with tempfile.TemporaryDirectory() as tmp:
    config = Path(tmp) / "gateway.kdl"
    config.touch(mode=0o600)
    config.write_text(f'''schema 1
management {{
    listen "127.0.0.1:8080"
    token "01234567890123456789012345678901"
}}
dns {{
    upstream "192.0.2.1:53"
}}
network {{
    state-path "{tmp}/ledger"
}}
uplink "primary" {{
    priority 10
    wan {{
        interface "missing-cli0"
        mode "dhcp"
    }}
}}
uplink "backup" {{
    priority 20
    wan {{
        interface "missing-cli1"
        mode "pppoe"
        peer "private-peer"
    }}
}}
''')
    report = status(config)
    assert report["running"] is None and report["active"] is None
    primary, backup = report["uplinks"]
    assert primary["id"] == "primary" and primary["error"]
    assert backup["id"] == "backup" and backup["mode"] == "pppoe"
    override = Path(tmp) / "ledger.uplinks.json"
    override.touch(mode=0o600)
    links = [
        {"id": "primary", "priority": 10, "wan": {"interface": "missing-cli0", "mode": "dhcp"}},
        {"id": "backup", "priority": 20, "wan": {"interface": "missing-cli1", "mode": "pppoe", "peer": "private-peer"}},
    ]
    links[0]["priority"] = 15
    override.write_text(json.dumps(links))
    assert status(config)["uplinks"][0]["priority"] == 15
