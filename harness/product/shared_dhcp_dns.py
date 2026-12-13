#!/usr/bin/env python3
"""Check per-device DNS fallback after two leases renew on overlapping links."""
from textwrap import indent

import shared_dhcp as fixture
from same_subnet import substitute
from same_subnet_dns import CHECK, SERVERS


if __name__ == "__main__":
    fixture.CONFIG = substitute(fixture.CONFIG, 'dns_upstreams = ["10.13.0.200:53"]', '')
    fixture.SETUP = fixture.SETUP.splitlines(keepends=True)[0] + SERVERS
    before, query = fixture.PROBE.split("with socket.socket", 1)
    query, after = query.split('if sys.argv[1] == "control":', 1)
    fixture.PROBE = before + CHECK + indent("with socket.socket" + query, "    ") + 'if sys.argv[1] == "control":' + after
    fixture.main()
