#!/usr/bin/env python3
"""Verify learned PPP resolvers from the LAN across session replacement."""
import dual_pppoe_redial as redial
from dual_pppoe_redial import dual, replace_once


QUERY = """
import socket, sys
label, expected = sys.argv[1:]
question = bytes([len(label)]) + label.encode() + bytes.fromhex("04746573740000010001")
with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as client:
    client.settimeout(6)
    client.connect(("10.14.0.1", 53))
    client.send(bytes.fromhex("abcd01000001000000000000") + question)
    reply = client.recv(4096)
    assert reply[:2] == bytes.fromhex("abcd") and reply[3] & 15 == 0 and reply[6:8] == bytes.fromhex("0001"), reply
    assert reply.endswith(socket.inet_aton(expected)), (expected, reply)
    print("VERIFIED DNS", label, expected)
"""


def enable_dns(program, resolver):
    program = replace_once(program, 'ip[16:20] != socket.inet_aton("10.13.0.200")',
                           f'ip[16:20] not in (socket.inet_aton("10.13.0.200"), socket.inet_aton("{resolver}"))')
    program = replace_once(program, "service != 9000", "service not in (53, 9000)")
    return replace_once(program, "    udp = struct.pack", f"""    if service == 53:
        if dst != socket.inet_aton("{resolver}"):
            return None
        question = payload[12:payload.index(bytes(1), 12) + 5]
        data = (payload[:2] + bytes.fromhex("81800001000100000000") + question
                + bytes.fromhex("c00c000100010000000a0004") + dst)
    udp = struct.pack""")


def main():
    dual.CONFIG = replace_once(dual.CONFIG, 'dns_upstreams = ["10.13.0.200:53"]', '')
    pack = dual.pack

    def pack_dns(root, image):
        (root / "query.py").write_text(QUERY)
        for i in range(2):
            path = root / f"ac{i}.py"
            program = enable_dns(path.read_text(), f"192.0.{2+i}.53")
            path.write_text(program)
            if i == 0:
                changed = replace_once(program, "8106c0000235", "8106c0000236")
                (root / "new.py").write_text(changed.replace("192.0.2.53", "192.0.2.54"))
        init = root / "init.sh"
        script = replace_once(init.read_text(), "python3 -u /ac0.py", "python3 -u /new.py")
        for port, name, address in [(25000, "initial", "192.0.2.53"),
                                    (26000, "single", "192.0.3.53"),
                                    (27000, "redial", "192.0.2.54")]:
            anchor = f"/probe.py {port}"
            script = replace_once(script, anchor, anchor + f"\nip netns exec client python3 /query.py {name} {address}")
        init.write_text(script)
        pack(root, image)

    dual.pack = pack_dns
    redial.main()


if __name__ == "__main__":
    main()
