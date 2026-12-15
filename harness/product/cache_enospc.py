#!/usr/bin/env python3
"""KVM only: an incomplete write on a small tmpfs must not replace the old snapshot."""
import cache_failure as fixture
import wan_smoke as wan

INIT = fixture.INIT.replace("loimi serve", """
python3 -c 'import os; os.mkdir("/tmp/network.toml.subscriptions", 0o700)'
mount -t tmpfs -o size=128k,mode=0700 tmpfs /tmp/network.toml.subscriptions
loimi serve""")
PEER = fixture.PEER.replace("conn.sendall(", "if count == 2: body += b' ' * 16384\n        conn.sendall(")
PROBE = fixture.PROBE.split("os.chmod(directory")[0] + r"""
import errno
from pathlib import Path
root = Path(directory)
ballast = root / "ballast"
info = os.statvfs(root)
assert info.f_blocks * info.f_frsize == 128 * 1024
with ballast.open("wb", buffering=0) as f:
    os.posix_fallocate(f.fileno(), 0, (info.f_bavail - 1) * info.f_frsize)
assert os.statvfs(root).f_bavail == 1
def fill():
    with (root / "check").open("wb", buffering=0) as f:
        assert f.write(bytes(info.f_frsize)) == info.f_frsize
        try:
            f.write(b"x")
        except OSError as exc:
            assert exc.errno == errno.ENOSPC
        else:
            raise AssertionError("missing ENOSPC")
fill()
(root / "check").unlink()
Path("/tmp/updated").touch()
expect(2, False)
assert Path(snapshot).read_bytes() == original
assert not list(root.glob(".tmp-*")) and os.statvfs(root).f_bavail == 1
print("ENOSPC_PRESERVED", flush=True)
ballast.unlink()
expect(2, True)
assert len(Path(snapshot).read_bytes()) > 16384
print("ENOSPC_RECOVERED", flush=True)
"""

if __name__ == "__main__":
    lines = wan.run_vm(fixture.CONFIG, INIT, PEER, PROBE)
    expected = {"ENOSPC_PRESERVED", "ENOSPC_RECOVERED", "LOIMI_VM_RESULT=0"}
    if expected.difference(lines):
        raise SystemExit("\n".join(lines[-35:]))
    print("\n".join(line for line in lines if line in expected))
