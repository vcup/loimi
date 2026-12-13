"""Read the first LAN HTTP flow from both kernel maps without modifying them."""
import ctypes as ct
import struct
from socket import inet_aton

if not __debug__:
    raise RuntimeError("ownct evidence requires assertions enabled")

bpf = ct.CDLL("libbpf.so.1")
address = "10.13.0.3"
peer = "10.13.0.1"
maps = {}
mid = ct.c_uint()
while bpf.bpf_map_get_next_id(mid, ct.byref(mid)) == 0:
    fd = bpf.bpf_map_get_fd_by_id(mid)
    info = ct.create_string_buffer(256)
    size = ct.c_uint(len(info))
    assert bpf.bpf_obj_get_info_by_fd(fd, info, ct.byref(size)) == 0
    name = info.raw[24:40].rstrip(b"\0")
    if name in (b"forward", b"reverse"):
        assert struct.unpack_from("=II", info.raw, 8) == (16, 2 if name == b"forward" else 24)
        if name in maps:
            raise RuntimeError(f"ambiguous ownct map: {name!r}")
        maps[name] = fd

# ownct tuple stores addresses and ports in network order and protocol as u32.
inside = ct.create_string_buffer(16)
assert bpf.bpf_map_get_next_key(maps[b"forward"], None, inside) == 0
key = inside.raw
assert key[:8] == inet_aton("10.14.0.100") + inet_aton(address)
assert key[10:] == struct.pack("!H", 8080) + struct.pack("=I", 6)
port = ct.create_string_buffer(2)
assert bpf.bpf_map_lookup_elem(maps[b"forward"], inside, port) == 0
wire = inet_aton(peer) + key[4:8] + port.raw + key[10:]
binding = ct.create_string_buffer(24)
assert bpf.bpf_map_lookup_elem(maps[b"reverse"], wire, binding) == 0
assert binding.raw[:16] == key
print("ownct forward/reverse", key.hex(), wire.hex(), flush=True)
