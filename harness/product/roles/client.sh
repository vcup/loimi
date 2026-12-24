#!/bin/sh
# client role: management-plane addressing, then run the cross-VM evidence checks.
# eth0 = management plane (10.13.0.2/24, static); eth1 = LAN plane, **addressless
# at boot**: the only address this guest ever holds on the LAN plane is the one
# DHCP hands out later in client_checks.py. Installing a static LAN address here
# (the v0.2.0 behaviour) would make the DHCP lease evidence unprovable: a client
# that already had a working LAN address could pass every LAN check without ever
# completing a DISCOVER/OFFER/REQUEST/ACK exchange.
set -eu

echo "client: loading network driver and bringing up eth0/eth1"
modprobe /e1000.ko.zst || insmod /e1000.ko.zst || true
count=0
until ip link show eth0 >/dev/null 2>&1 && ip link show eth1 >/dev/null 2>&1; do
    count=$((count + 1)); [ "$count" -gt 150 ] && { echo "client: eth0/eth1 never appeared"; exit 1; }
    sleep 0.2
done
ip addr add 10.13.0.2/24 dev eth0 2>/dev/null || true
ip link set eth0 up
# eth1: link up, no address. DHCP needs the link to be administratively up in
# order to transmit, but holding an address here would make the lease evidence
# vacuous: every later LAN check (DNS, NAT, stop-denies) would already work
# without the gateway answering a single DISCOVER.
ip link set eth1 up
ip link set lo up

# Fail closed on a stale premise: if eth1 already carries an IPv4 address at
# boot, this guest cannot prove it obtained one from the gateway's DHCPv4
# responder. Checked after `ip link set up` so the assertion describes the
# state the DHCP client actually starts from.
if ip -4 addr show dev eth1 | grep -q "inet "; then
    echo "client: eth1 already holds an IPv4 address at boot; the DHCP lease evidence would be vacuous"
    ip -4 addr show dev eth1
    exit 1
fi
echo "LOIMI_PRODUCT_CLIENT_IFACE_UP=True"
# Attestation, not a serial marker (the marker grammar is LOIMI_PRODUCT_*): the
# evidence gate requires exactly one of these in the client serial, so a client
# image that skipped this premise cannot be used as DHCP evidence even if every
# marker it prints is True.
echo "LOIMI_CLIENT_LAN_ADDRESSLESS=True"

echo "client: waiting for gateway l2 reachability"
count=0
until ping -4 -c1 -W1 10.13.0.1 >/dev/null 2>&1; do
    count=$((count + 1)); [ "$count" -gt 150 ] && { echo "client: gateway 10.13.0.1 never reachable"; exit 1; }
    sleep 0.2
done
echo "LOIMI_PRODUCT_L2_GATEWAY=True"

echo "client: waiting for upstream l2 reachability"
count=0
until ping -4 -c1 -W1 10.13.0.3 >/dev/null 2>&1; do
    count=$((count + 1)); [ "$count" -gt 150 ] && { echo "client: upstream 10.13.0.3 never reachable"; exit 1; }
    sleep 0.2
done
echo "LOIMI_PRODUCT_L2_UPSTREAM=True"

echo "client: waiting for upstream HTTP fixture to accept connections"
count=0
until python3 /roles/wait_http.py 10.13.0.3:8080 /hello; do
    count=$((count + 1)); [ "$count" -gt 150 ] && { echo "client: upstream http never ready"; exit 1; }
    sleep 0.2
done

. /roles/client_env.sh

# The gateway management listener is non-loopback (0.0.0.0:8443), and the
# product refuses that without `management.tls`: remote management is
# TLS-only.  Readiness therefore speaks HTTPS and verifies the gateway
# certificate against the baked fixture CA with the configured server name.
# There is no plaintext fallback for this port.
echo "client: waiting for gateway management API healthz (HTTPS, pinned CA)"
count=0
until python3 /roles/wait_https.py "$LOIMI_GATEWAY:$LOIMI_MGMT_PORT" /healthz "$LOIMI_TLS_CA" "$LOIMI_TLS_SERVER_NAME"; do
    count=$((count + 1)); [ "$count" -gt 150 ] && { echo "client: gateway api never ready"; exit 1; }
    sleep 0.2
done

# The DHCP lease is obtained *inside* client_checks.py, after it has started
# the gateway's LAN slice through the management API. Ordering is the contract:
# a stopped slice serves no DHCP, so trying to acquire a lease before
# `POST /api/v1/lan/start` could only time out — and a scene that "passed" DHCP
# while the slice was stopped would be proving nothing.
echo "client: running management API / HTTP / DHCP / DNS / NAT checks"
exec python3 /roles/client_checks.py
