#!/bin/sh
# upstream role: synthetic authoritative DNS server (UDP 53) + HTTP fixture
# (TCP 8080). These are the "real services" the client reaches through the
# gateway's DNS resolver and — under the forwarding profile — through the
# gateway's routed path.
#
# The return route is what makes "forwarding, not NAT" observable:
#
#  * `none` (default) — nothing rewrites the client's source address, so the
#    fixture answers packets whose source is `10.14.0.100`, a prefix this guest
#    does not share. It is single-homed on the management plane, so without a
#    route back through the gateway the SYN-ACK is dropped (no route to host)
#    and the HTTP check would fail for a reason that has nothing to do with the
#    gateway. The scene therefore installs exactly the route the profile names
#    (`10.14.0.0/24 via 10.13.0.1`), baked from `constants.UPSTREAM_RETURN_ROUTE`.
#  * `netfilter` — masquerade makes the reply address the gateway's own
#    management address, which is on-link here; a static route would only hide a
#    broken NAT, so the profile has no route and this script must not invent one.
#
# Fail-closed: a configured route that cannot be installed leaves the HTTP check
# failing with a misleading symptom, so it exits instead.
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

if [ -n "${LOIMI_UPSTREAM_RETURN_PREFIX:-}" ]; then
    if ! ip route replace "$LOIMI_UPSTREAM_RETURN_PREFIX" via "$LOIMI_UPSTREAM_RETURN_NEXTHOP"; then
        echo "upstream: FAIL return_route_failed"
        echo "upstream: could not install $LOIMI_UPSTREAM_RETURN_PREFIX via $LOIMI_UPSTREAM_RETURN_NEXTHOP"
        exit 1
    fi
    if ! ip route show "$LOIMI_UPSTREAM_RETURN_PREFIX" | grep -q "via $LOIMI_UPSTREAM_RETURN_NEXTHOP"; then
        echo "upstream: FAIL return_route_missing"
        echo "upstream: return route is not installed after replace"
        ip route show table all || true
        exit 1
    fi
    echo "upstream: return route $LOIMI_UPSTREAM_RETURN_PREFIX via $LOIMI_UPSTREAM_RETURN_NEXTHOP installed"
else
    echo "upstream: nat backend '$LOIMI_NAT_BACKEND' rewrites the source; no return route needed"
fi

# The injection route. Distinct from the return route above and installed under
# **both** profiles: a raw send needs a next hop to resolve L2 against, and
# without one the kernel ARPs for the target on the management plane, never gets
# an answer, and silently transmits nothing while `sendto` returns success
# (measured). It is the *single target host*, not the LAN prefix, so it cannot
# repair the reply path under the escape hatch and mask a broken masquerade —
# which is why the escape hatched profile still has no prefix route.
if [ -n "${LOIMI_FORGE_PREFIX:-}" ]; then
    if ! ip route replace "$LOIMI_FORGE_PREFIX" via "$LOIMI_FORGE_NEXTHOP"; then
        echo "upstream: FAIL forge_route_failed"
        echo "upstream: could not install $LOIMI_FORGE_PREFIX via $LOIMI_FORGE_NEXTHOP; the source-validation probe would send nothing"
        exit 1
    fi
    if ! ip route show "$LOIMI_FORGE_PREFIX" | grep -q "via $LOIMI_FORGE_NEXTHOP"; then
        echo "upstream: FAIL forge_route_missing"
        echo "upstream: injection route is not installed after replace"
        ip route show table all || true
        exit 1
    fi
    echo "upstream: injection route $LOIMI_FORGE_PREFIX via $LOIMI_FORGE_NEXTHOP installed"
else
    echo "upstream: FAIL forge_route_unbaked"
    echo "upstream: the baked environment names no injection route; the source-validation probe cannot run"
    exit 1
fi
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
