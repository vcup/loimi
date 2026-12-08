#!/bin/sh
# upstream role: synthetic authoritative DNS server (UDP 53) + HTTP fixture
# (TCP 8080). These are the "real services" the client reaches through the
# gateway's DNS resolver and the shared virtual network.
set -eu

echo "upstream: loading network driver and bringing up eth0"
modprobe /e1000.ko.zst || insmod /e1000.ko.zst || true
count=0
until ip link show eth0 >/dev/null 2>&1; do
    count=$((count + 1)); [ "$count" -gt 150 ] && { echo "upstream: eth0 never appeared"; exit 1; }
    sleep 0.2
done
ip addr add 10.13.0.3/24 dev eth0 2>/dev/null || true
ip link set eth0 up
ip link set lo up
echo "LOIMI_PRODUCT_UPSTREAM_IFACE_UP=True"

echo "upstream: starting DNS fixture"
python3 /roles/dns_server.py &
dns_pid=$!

echo "upstream: starting HTTP fixture"
python3 /roles/http_server.py &
http_pid=$!

# Hold both services for the scene lifetime; orchestrator destroys the domain.
wait
