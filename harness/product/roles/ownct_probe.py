"""Read the first LAN HTTP flow from both kernel maps without modifying them."""
import ctypes as ct
import struct
from socket import inet_aton

if not __debug__:
    raise RuntimeError("ownct evidence requires assertions enabled")

import tcx
address = "10.13.0.3"
peer = "10.13.0.1"
maps = {}
for mid in tcx.map_ids():
    fd = tcx.map_fd(mid)
    info = tcx.map_info(fd)
    name = info.raw[24:40].rstrip(b"\0")
    if name in (b"forward", b"reverse"):
        assert struct.unpack_from("=II", info.raw, 8) == (16, 2 if name == b"forward" else 24)
        if name in maps:
            raise RuntimeError(f"ambiguous ownct map: {name!r}")
        maps[name] = fd

# ownct tuple stores addresses and ports in network order and protocol as u32.
inside = ct.create_string_buffer(16)
assert tcx.first_key(maps[b"forward"], inside) == 0
key = inside.raw
assert key[:8] == inet_aton("10.14.0.100") + inet_aton(address)
assert key[10:] == struct.pack("!H", 8080) + struct.pack("=I", 6)
port = ct.create_string_buffer(2)
assert tcx.lookup(maps[b"forward"], inside, port) == 0
wire = inet_aton(peer) + key[4:8] + port.raw + key[10:]
binding = ct.create_string_buffer(24)
assert tcx.lookup(maps[b"reverse"], wire, binding) == 0
assert binding.raw[:16] == key
print("ownct forward/reverse", key.hex(), wire.hex(), flush=True)
