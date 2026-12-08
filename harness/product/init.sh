#!/bin/sh
# Loimi product-scene guest role dispatcher. Role comes from the kernel command
# line `loimi.role=gateway|client|upstream` baked into the domain XML.
set -eu

role=""
for word in $(cat /proc/cmdline); do
    case "$word" in
        loimi.role=*) role="${word#loimi.role=}" ;;
    esac
done

case "$role" in
    gateway) exec /roles/gateway.sh ;;
    client)  exec /roles/client.sh ;;
    upstream) exec /roles/upstream.sh ;;
    *)
        echo "LOIMI_PRODUCT_ROLE_ERROR=missing-or-unknown-role:$role" >&2
        exit 1
        ;;
esac
