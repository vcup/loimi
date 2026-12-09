#!/bin/sh
# client role: dual-NIC static addressing, then run the cross-VM evidence checks.
# eth0 = management plane (10.13.0.2/24); eth1 = LAN plane (10.14.0.2/24, static).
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
ip addr add 10.14.0.2/24 dev eth1 2>/dev/null || true
ip link set eth1 up
ip link set lo up
echo "LOIMI_PRODUCT_CLIENT_IFACE_UP=True"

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

echo "client: waiting for gateway management API healthz"
count=0
until python3 /roles/wait_http.py 10.13.0.1:8443 /healthz; do
    count=$((count + 1)); [ "$count" -gt 150 ] && { echo "client: gateway api never ready"; exit 1; }
    sleep 0.2
done

echo "client: running management API / HTTP / DNS / dual-NIC write-config checks"
. /roles/client_env.sh
exec python3 /roles/client_checks.py
