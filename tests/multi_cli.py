"""Read-only CLI diagnostics; no gateway or network setup required."""
import json
import os
import subprocess
import tempfile
from pathlib import Path

BINARY = Path(os.environ.get("LOIMI_TEST_BINARY", Path(__file__).resolve().parents[1] / "target/release/loimi"))
SECRETS = ("private-peer", "private-user", "private-password", "01234567890123456789012345678901")


def status(config):
    result = subprocess.run([BINARY, "wan", "inspect", "--config", config],
                            capture_output=True, text=True)
    for secret in SECRETS:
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
        device "missing-dev"
        username "private-user"
        password "private-password"
    }}
}}
''')
    report = status(config)
    assert report["running"] is None and report["active"] is None
    primary, backup = report["uplinks"]
    assert primary["id"] == "primary" and primary["error"]
    assert backup["id"] == "backup" and backup["mode"] == "pppoe"
    assert backup["observation"]["reason"] == "interface_missing"
    override = Path(tmp) / "ledger.uplinks.json"
    override.touch(mode=0o600)
    links = [
        {"id": "primary", "priority": 10, "wan": {"interface": "missing-cli0", "mode": "dhcp"}},
        {"id": "backup", "priority": 20, "wan": {"interface": "missing-cli1", "mode": "pppoe",
                                                  "device": "missing-dev", "username": "private-user",
                                                  "password": "private-password"}},
    ]
    links[0]["priority"] = 15
    override.write_text(json.dumps(links))
    report = status(config)
    assert report["uplinks"][0]["priority"] == 15
    assert report["uplinks"][1]["mode"] == "pppoe"
    assert report["uplinks"][1]["observation"]["reason"] == "interface_missing"

    # The removed peer field is rejected by the private override, and the
    # rejected request never echoes the credential values.
    links[1]["wan"]["peer"] = "private-peer"
    override.write_text(json.dumps(links))
    rejected = subprocess.run([BINARY, "wan", "inspect", "--config", config],
                              capture_output=True, text=True)
    for secret in SECRETS:
        assert secret not in rejected.stdout + rejected.stderr
    assert rejected.returncode != 0
    assert "wan_override" in rejected.stderr
