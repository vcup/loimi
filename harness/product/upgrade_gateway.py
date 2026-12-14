"""Upgrade the default v0.3.0 build, validate WAN, then restore the old gateway."""
import hashlib
import shutil
import subprocess
import tempfile
from pathlib import Path
import wan_smoke as wan

OLD_TREE = "8a18e024d8b2455b13325b85a64e4bba8651fcd3"
LEGACY = wan.CONFIG.split("[wan]")[0] + "[lan]" + wan.CONFIG.split("[lan]")[1] + "masquerade=false\n"
CHECK = f"TOKEN = {wan.TOKEN!r}\n" + r'''
import http.client, time, sys
for attempt in range(60):
    try:
        conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=2)
        conn.request("GET", "/api/v1/status", headers={"Authorization": "Bearer " + TOKEN})
        response = conn.getresponse()
        assert response.status == 200, response.read()
        break
    except ConnectionRefusedError:
        time.sleep(.1)
else:
    raise RuntimeError("management unreachable")
conn.close()
conn = http.client.HTTPConnection("127.0.0.1", 8443, timeout=4)
conn.request("POST", "/api/v1/lan/" + sys.argv[1], body=b"{}", headers={"Authorization": "Bearer " + TOKEN, "Content-Type": "application/json"})
response = conn.getresponse()
assert response.status in (200, 202), response.read()
print("LEGACY_MANAGEMENT_OK")
'''
PHASE = r"""
/previous serve --config /legacy.toml &
old=$!
python3 /legacy.py start
ip netns exec client python3 /dhcp_client.py --interface eth1 --mac 02:00:00:00:14:64 --timeout 12 --apply
python3 /legacy.py stop
kill "$old"
wait "$old"
check_clean
"""


def main():
    with tempfile.TemporaryDirectory(dir=wan.ROOT / "target") as directory:
        work = Path(directory)
        revision = subprocess.check_output(["git", "rev-parse", "v0.3.0^{commit}"], text=True).strip()
        if subprocess.check_output(["git", "rev-parse", revision + "^{tree}"], text=True).strip() != OLD_TREE:
            raise SystemExit("v0.3.0 source tree mismatch")
        archive = work / "src.tar"
        subprocess.run(["git", "archive", "-o", archive, revision], check=True)
        subprocess.run(["tar", "xf", archive, "-C", work], check=True)
        subprocess.run(["cargo", "build", "--locked", "--release", "-p", "loimi", "--target-dir", wan.ROOT / "target/upgrade-v030-build"], cwd=work, check=True)
        old = wan.ROOT / "target/upgrade-v030-build/release/loimi"
        original = wan.pack
        def package(root, image):
            shutil.copy2(old, root / "previous")
            (root / "legacy.toml").write_text(LEGACY)
            (root / "legacy.py").write_text(CHECK)
            print("OLD", revision, hashlib.sha256(old.read_bytes()).hexdigest(), flush=True)
            original(root, image)
        wan.pack = package
        wan.INIT = wan.INIT.replace("check_clean\nloimi serve --config /control", "check_clean\n" + PHASE + "loimi serve --config /control") + PHASE + "echo ROLLBACK_OK\n"
        if wan.INIT.count("/previous serve") != 2:
            raise RuntimeError("upgrade must run the old service before and after the candidate")
        wan.main()
        print("UPGRADE_ROLLBACK_OK")


if __name__ == "__main__":
    main()
