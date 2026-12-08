#!/bin/sh
# gateway role: static addressing + run loimi (the gateway management/DNS slice),
# then hold for the scene lifetime. Cross-VM evidence markers are printed by the
# client; this guest prints only its own local readiness so evidence attribution
# stays unambiguous per serial log.
set -eu

echo "gateway: loading network driver and bringing up eth0"
modprobe /e1000.ko.zst || insmod /e1000.ko.zst || true
count=0
until ip link show eth0 >/dev/null 2>&1; do
    count=$((count + 1)); [ "$count" -gt 150 ] && { echo "gateway: eth0 never appeared"; exit 1; }
    sleep 0.2
done
ip addr add 10.13.0.1/24 dev eth0 2>/dev/null || true
ip link set eth0 up
ip link set lo up
echo "LOIMI_PRODUCT_GATEWAY_IFACE_UP=True"

echo "gateway: starting loimi serve"
loimi serve --config /roles/loimi.toml &
loimi_pid=$!

echo "gateway: waiting for local management API healthz"
count=0
until python3 /roles/wait_http.py 127.0.0.1:8443 /healthz; do
    count=$((count + 1)); [ "$count" -gt 150 ] && { echo "gateway: loimi healthz never ready"; exit 1; }
    sleep 0.2
done
echo "LOIMI_PRODUCT_GATEWAY_HEALTHZ=True"

echo "gateway: scene holding until orchestrator tears the guest down"
# Hold loimi alive for the scene. The orchestrator destroys the domain at the end.
wait "$loimi_pid" || true
exit 0
