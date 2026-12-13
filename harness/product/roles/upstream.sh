#!/bin/sh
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
. /roles/upstream_env.sh


ip route show table all
if route_error=$(LC_ALL=C ip route get "$LOIMI_CLIENT_LAN" 2>&1); then exit 1; fi
echo "$route_error"
test "$route_error" = "RTNETLINK answers: Network is unreachable"
echo "LOIMI_PRODUCT_UPSTREAM_IFACE_UP=True"

echo "upstream: starting DNS fixture"
python3 /roles/dns_server.py &
dns_pid=$!

echo "upstream: starting HTTP fixture"
python3 /roles/http_server.py &
http_pid=$!

# Source-forgery injector: raw IP_HDRINCL sends at the client's LAN address, on
# request, so the client can be listening before anything is sent. Fails closed
# on a missing route/environment instead of starting a fixture that would answer
# every request with "sent nothing" and thereby prove nothing.
echo "upstream: starting source-forgery injector"
python3 /roles/forge_probe.py &
forge_pid=$!

# Hold both services for the scene lifetime; orchestrator destroys the domain.
wait
