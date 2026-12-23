"""Check root help and explicit quickstart in an empty private directory."""
import http.client
import os
import re
import stat
import subprocess
import sys
import tempfile
import time
from pathlib import Path

binary = Path(sys.argv[1] if len(sys.argv) > 1 else "target/debug/loimi").resolve()
env = os.environ.copy()
env.pop("LOIMI_CONFIG", None)


def launch(config):
    with subprocess.Popen([binary, "quickstart"], cwd=config.parent, env=env,
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT) as process:
        try:
            deadline = time.monotonic() + 10
            while process.poll() is None and time.monotonic() < deadline:
                connection = http.client.HTTPConnection("127.0.0.1", 8787, timeout=2)
                try:
                    connection.request("GET", "/")
                    response = connection.getresponse()
                    assert response.status == 200 and b"<html" in response.read().lower()
                    break
                except ConnectionRefusedError:
                    time.sleep(0.05)
                finally:
                    connection.close()
            else:
                raise AssertionError("local UI did not start")
        finally:
            process.terminate()
            output = process.communicate(timeout=5)[0]
    assert process.returncode == 0, "gateway did not shut down cleanly"
    assert stat.S_IMODE(config.stat().st_mode) == 0o600
    text = config.read_text()
    management = re.search(r'management\s*\{([^}]*)\}', text)[1]
    assert re.search(r'listen\s+"127\.0\.0\.1:8787"', management)
    token = re.search(r'token\s+"([^"]+)"', management)[1]
    assert re.fullmatch("[a-f0-9]{64}", token) and token.encode() not in output
    return token


with tempfile.TemporaryDirectory() as directory:
    config = Path(directory) / "loimi.kdl"
    help_result = subprocess.run([binary], cwd=directory, env=env, capture_output=True, timeout=5)
    assert help_result.returncode == 0 and not help_result.stderr
    assert b"quickstart" in help_result.stdout and b"completion" in help_result.stdout
    assert not any(config.parent.iterdir())
    token = launch(config)
    original = config.read_text()
    assert launch(config) == token and config.read_text() == original

    def refused():
        before = config.read_bytes()
        result = subprocess.run([binary, "quickstart"], cwd=directory, env=env,
                                capture_output=True, timeout=5)
        assert result.returncode > 0 and token.encode() not in result.stdout + result.stderr
        assert config.read_bytes() == before

    config.chmod(0o644)
    refused()
    config.chmod(0o600)
    config.write_text(original + "[invalid")
    refused()
    # quickstart only serves its untouched loopback file: pointing the listen
    # address at a non-loopback interface (here without TLS) is refused.
    config.write_text(original.replace("127.0.0.1:8787", "0.0.0.0:8787"))
    refused()
    config.write_text(original)
    saved = config.with_suffix(".saved")
    config.rename(saved)
    config.symlink_to(saved)
    refused()
    assert config.is_symlink()
