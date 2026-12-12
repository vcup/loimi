#!/bin/sh
# gateway role: management-plane addressing, the LAN NIC's boot-time address, the
# LAN slice's profile prerequisites (netfilter only under the escape hatch),
# loimi, and hold for the scene lifetime.
#
# eth0 = management plane (10.13.0.1/24): the out-of-band control path the
#        harness and the client's evidence channel use. It stays static on
#        purpose — stopping the LAN slice must not take the API down with it.
# eth1 = LAN plane (10.14.0.1/24): installed here, at boot, because it is a
#        *configuration prerequisite* of the LAN slice, not a service artifact:
#        `LanService::start` binds its DNS socket to that address specifically,
#        so the resolver is never exposed on the management plane. What
#        `POST /api/v1/lan/start` adds is NAT ownership and the 67/53 binds, and
#        what `stop` removes is exactly those — the address deliberately stays,
#        which is why the client's LAN_STOP_DENIES check can attribute the
#        failure to "the gateway stopped serving" rather than "the address moved".
#
# Every prerequisite below fails closed: under the escape-hatch profile the LAN
# slice cannot own its nftables table without the netfilter module closure, and
# under either profile it cannot answer a DHCP DISCOVER without a route for the
# limited broadcast address. Warning about either and continuing would surface
# the defect later, inside the slice or as a client-side timeout, where the
# symptom points away from the cause.
#
# Cross-VM evidence markers are printed by the client; this guest prints only
# its own local readiness so evidence attribution stays unambiguous per serial.
set -eu

echo "gateway: loading network driver and bringing up eth0/eth1"
modprobe /e1000.ko.zst || insmod /e1000.ko.zst || true
count=0
until ip link show eth0 >/dev/null 2>&1 && ip link show eth1 >/dev/null 2>&1; do
    count=$((count + 1)); [ "$count" -gt 150 ] && { echo "gateway: eth0/eth1 never appeared"; exit 1; }
    sleep 0.2
done
# The baked scene environment is sourced before any prerequisite work: the
# netfilter module closure and the LAN address both come from the same single
# source of truth the initramfs manifest binds, so this script cannot disagree
# with the manifest about what must be loaded.
. /roles/gateway_env.sh
ip addr add 10.13.0.1/24 dev eth0 2>/dev/null || true
ip link set eth0 up
ip link set eth1 up
ip link set lo up

# The LAN address is a *configuration prerequisite*, not something the LAN
# service installs: `LanService::start` owns NAT ownership and the 67/53 socket
# binds, and the network-config slice (v0.2) owns writing interface addresses.
# The LAN DNS socket binds to the gateway address specifically (so the resolver
# is never exposed on the management plane), which makes the address required
# before `start` can succeed. It is provisioned here — statically, at boot —
# and stopping the LAN slice deliberately leaves it in place: what `stop`
# removes is the DHCP/DNS/forwarding service, and that is exactly what the
# client's LAN_STOP_DENIES check must observe.
ip addr add 10.14.0.1/24 dev eth1
if ! ip -4 addr show dev eth1 | grep -q "inet 10.14.0.1/24"; then
    echo "gateway: FAIL lan_address_missing"
    echo "gateway: could not install 10.14.0.1/24 on eth1; the LAN slice cannot bind"
    exit 1
fi
echo "LOIMI_PRODUCT_GATEWAY_IFACE_UP=True"
echo "LOIMI_PRODUCT_GATEWAY_LAN_IFACE_UP=True"

# The LAN slice runs nftables only under the escape-hatch profile. The default
# profile's binary contains no NAT implementation (it forwards without rewriting
# addresses), so there is no nftables table to own, no `nft` binary in the image
# and no netfilter module set to load. The closure is profile data
# (`LOIMI_NETFILTER_MODULES` is empty for that profile), so this script must key
# on the *baked set*, not on a build name: a non-empty set means "this image
# claims the escape hatch, so every module must load".
#
# Fail-closed when the set is non-empty: a module that is neither already loaded
# nor loadable here means the LAN slice cannot own its table, so the guest
# reports a named failure and exits instead of carrying on to a "started" API
# call that must fail later (`nft` would fail on the first command, after the
# scene had already marked readiness). An already-loaded module (the kernel may
# have autoloaded it for another consumer) is the only benign duplicate.
if [ -n "${LOIMI_NETFILTER_MODULES:-}" ]; then
    echo "gateway: loading netfilter prerequisites for the LAN slice"
    for name in $LOIMI_NETFILTER_MODULES; do
        module="/$name"
        if [ ! -e "$module" ]; then
            echo "gateway: FAIL netfilter_module_missing"
            echo "gateway: required netfilter module $name is not in the image"
            exit 1
        fi
        if ! insmod "$module" 2>/dev/null; then
            stem=$(basename "$name" | cut -d. -f1)
            if ! grep -q "^${stem} " /proc/modules; then
                echo "gateway: FAIL netfilter_module_failed"
                echo "gateway: netfilter module $name did not load and is not already loaded"
                exit 1
            fi
        fi
    done
    if ! nft --version >/dev/null 2>&1; then
        echo "gateway: FAIL nft_unusable"
        echo "gateway: nft is unusable; the LAN slice cannot start"
        exit 1
    fi
    echo "gateway: netfilter prerequisites ready ($(nft --version))"
else
    # `none` profile: forwarding only. There is nothing to load and nothing to
    # prove — but silence would hide a profile mismatch where the image *should*
    # have carried the closure. State the absence with its reason instead.
    echo "gateway: nat backend '$LOIMI_NAT_BACKEND' forwards without rewriting; no netfilter modules to load"
fi

# The DHCP responder answers a client that has no address yet, so RFC 2131 §4.1
# requires the reply to be broadcast to 255.255.255.255:68. This guest holds two
# interface-scoped routes and no default route, so the kernel has no route for
# the limited broadcast address and `sendto` fails with ENETUNREACH (measured:
# it works only after an explicit route exists). Pinning the limited broadcast
# address to the LAN interface is the minimal fix and is exactly the interface
# DHCP belongs on; every other destination keeps its normal route.
#
# Fail-closed: without this route every DHCP reply is dropped with ENETUNREACH,
# and the failure would surface later as a client-side lease timeout that looks
# like a DHCP bug. Removing a deliberate `|| echo` is the point of this branch:
# a prerequisite that is only warned about is not a prerequisite.
if ! ip route replace 255.255.255.255/32 dev eth1; then
    echo "gateway: FAIL broadcast_route_failed"
    echo "gateway: could not pin 255.255.255.255/32 to eth1; DHCP replies would fail"
    exit 1
fi
if ! ip route show 255.255.255.255/32 | grep -q "dev eth1"; then
    echo "gateway: FAIL broadcast_route_missing"
    echo "gateway: broadcast route is not installed on eth1 after replace"
    ip route show table all | grep 255.255.255.255 || true
    exit 1
fi

# The namespace's reverse-path baseline, read *before* loimi runs. The sync
# slice refuses to start when `conf.all.rp_filter` is loose (`2`), because the
# kernel's effective value is `max(conf.<if>, conf.all)` and a per-interface
# `1` under a namespace-wide `2` is not strict. `2` is the kernel default for
# `conf.default`, and a direct-boot guest copies it to each new interface, so
# this value is a *host fact the scene must state* rather than one to inherit
# silently: it is printed on the gateway's own serial, and a value that would
# make the policy impossible is reported here with the operator action instead
# of surfacing later as a `source_validation_override` refusal inside `start`.
if [ -n "${LOIMI_SOURCE_VALIDATION_INGRESS:-}" ]; then
    all_rp=$(cat /proc/sys/net/ipv4/conf/all/rp_filter)
    ingress_rp=$(cat "/proc/sys/net/ipv4/conf/$LOIMI_SOURCE_VALIDATION_INGRESS/rp_filter")
    lan_rp=$(cat "/proc/sys/net/ipv4/conf/${LOIMI_SOURCE_VALIDATION_LAN_INGRESS:-eth1}/rp_filter" 2>/dev/null || echo missing)
    echo "gateway: reverse-path baseline all=$all_rp $LOIMI_SOURCE_VALIDATION_INGRESS=$ingress_rp eth1=$lan_rp (policy $LOIMI_SOURCE_VALIDATION_POLICY)"
    if [ "$all_rp" = "2" ]; then
        echo "gateway: FAIL source_validation_override"
        echo "gateway: conf.all.rp_filter is 2, so a per-interface strict value cannot take effect; loimi will refuse to start the slice rather than report a protection it does not have (lower conf.all to 0 or 1)"
        exit 1
    fi
fi

echo "gateway: starting loimi under the harness-only supervisor"
mkdir -p /run/loimi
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
