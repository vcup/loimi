"""Linux x86_64 VM observations via bpf(2), independent of the product loader."""
import ctypes as ct
import socket
import struct
import sys

libc = ct.CDLL(None, use_errno=True)
HOOK = {"ingress": 46, "egress": 47}


def call(cmd, attr):
    result = libc.syscall(321, cmd, attr, len(attr))
    if result < 0:
        raise OSError(ct.get_errno(), f"bpf command {cmd}")
    return result


def attachments(dev, direction):
    links = (ct.c_uint * 64)()
    ids = (ct.c_uint * 64)()
    # TCX also returns the 64-bit revision at offset 56, even for an empty hook.
    attr = ct.create_string_buffer(64)
    struct.pack_into("=IIIIQI", attr, 0, socket.if_nametoindex(dev),
                     HOOK[direction], 0, 0, ct.addressof(ids), len(ids))
    struct.pack_into("=Q", attr, 40, ct.addressof(links))
    call(16, attr)  # BPF_PROG_QUERY
    count = struct.unpack_from("=I", attr, 24)[0]
    return list(zip(ids[:count], links[:count]))


def programs(dev, direction):
    return [prog for prog, _ in attachments(dev, direction)]


def map_ids():
    mid = 0
    while True:
        attr = ct.create_string_buffer(struct.pack("=II", mid, 0))
        try:
            call(12, attr)  # BPF_MAP_GET_NEXT_ID
        except FileNotFoundError:
            return
        mid = struct.unpack_from("=I", attr, 4)[0]
        yield mid


def map_fd(mid):
    return call(14, struct.pack("=I", mid))


def map_info(fd):
    info = ct.create_string_buffer(256)
    call(15, struct.pack("=IIQ", fd, len(info), ct.addressof(info)))
    return info


def lookup(fd, key, value):
    if isinstance(key, bytes):
        key = ct.create_string_buffer(key)
    try:
        return call(1, struct.pack("=I4xQQ", fd, ct.addressof(key), ct.addressof(value)))
    except FileNotFoundError:
        return -1


def first_key(fd, key):
    return call(4, struct.pack("=I4xQQ", fd, 0, ct.addressof(key)))


if __name__ == "__main__":
    _, dev, direction, expected = sys.argv
    ids = programs(dev, direction)
    if len(ids) != int(expected):
        raise SystemExit(f"unexpected TCX programs {dev} {direction}: {ids}")
