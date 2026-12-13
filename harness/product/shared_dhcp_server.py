#!/usr/bin/env python3
"""KVM: both links renew with 192.0.2.67 while routing via 192.0.2.1."""
import shared_dhcp as scenario
from same_subnet import substitute

# A wildcard listener receives discovery broadcasts. The address-bound socket
# receives unicast renewals and sources every reply from the option 54 address.
SOCKETS = """import select
sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
sock.bind(("", 67))
listener = sock
server = ip("192.0.2.67")
reply = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
reply.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
reply.setsockopt(socket.SOL_SOCKET, socket.SO_BROADCAST, 1)
reply.setsockopt(socket.SOL_SOCKET, socket.SO_BINDTODEVICE, b"edge")
reply.bind(("192.0.2.67", 67))
while True:
    sock = select.select([listener, reply], [], [])[0][0]"""


def main():
    scenario.__doc__ = __doc__
    scenario.SETUP = '    ip -n "$ns" addr add 192.0.2.67/32 dev edge\n' + scenario.SETUP
    dhcp = substitute(scenario.DHCP, 'sock.bind(("", 67))\nserver = ip("192.0.2.1")\nwhile True:', SOCKETS)
    dhcp = substitute(dhcp, "3, 4]) + server", '3, 4]) + ip("192.0.2.1")')
    scenario.DHCP = substitute(dhcp, "sock.sendto(", "reply.sendto(")
    scenario.main()


if __name__ == "__main__":
    main()
