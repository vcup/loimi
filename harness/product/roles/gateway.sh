#!/bin/sh
# gateway role: static mgmt addressing + dual NIC, run loimi (the gateway
# management/DNS/network-write slice), then hold for the scene lifetime.
#
# eth0 = management plane (10.13.0.1/24); eth1 = LAN plane, brought up but
# left addressless — the client configures 10.14.0.1/24 on it at runtime via
# the loimi management API. Cross-VM evidence markers are printed by the client;
# this guest prints only its own local readiness so evidence attribution stays
# unambiguous per serial log.
set -eu

echo "gateway: loading network driver and bringing up eth0/eth1"
modprobe /e1000.ko.zst || insmod /e1000.ko.zst || true
count=0
until ip link show eth0 >/dev/null 2>&1 && ip link show eth1 >/dev/null 2>&1; do
    count=$((count + 1)); [ "$count" -gt 150 ] && { echo "gateway: eth0/eth1 never appeared"; exit 1; }
    sleep 0.2
done
ip addr add 10.13.0.1/24 dev eth0 2>/dev/null || true
ip link set eth0 up
ip link set eth1 up
ip link set lo up
echo "LOIMI_PRODUCT_GATEWAY_IFACE_UP=True"
echo "LOIMI_PRODUCT_GATEWAY_LAN_IFACE_UP=True"

echo "gateway: starting loimi under the harness-only supervisor"
mkdir -p /run/loimi
. /roles/gateway_env.sh
python3 /roles/gateway_supervisor.py &
sup_pid=$!

echo "gateway: waiting for local management API healthz"
count=0
until python3 /roles/wait_http.py 127.0.0.1:8443 /healthz; do
    count=$((count + 1)); [ "$count" -gt 150 ] && { echo "gateway: loimi healthz never ready"; exit 1; }
    sleep 0.2
done
echo "LOIMI_PRODUCT_GATEWAY_HEALTHZ=True"

echo "gateway: scene holding until orchestrator tears the guest down"
# The supervisor owns loimi's lifecycle (spawn/restart on control request).
wait "$sup_pid" || true
exit 0
