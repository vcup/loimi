#!/usr/bin/env python3
"""Client-side cross-VM evidence checks for the v0.2.0 dual-NIC scene.

Stdlib-only HTTP client. Reads the scene constants (gateway/upstream/LAN
addresses, token, fixture expectations) from environment variables baked by the
initramfs builder, so the same script works for any run. Every check prints a
fixed serial marker before its verdict and exits nonzero on the first failure.

Marker order matches the scene contract; each marker value is a Python bool
literal (True/False) so tests and the orchestrator can parse it unambiguously.

The v0.2 additions drive the loimi network-write seam end to end: the client
configures the gateway's addressless eth1 (10.14.0.1/24 up) through the
management API, exercises the expected_revision CAS guard, observes the
operation state machine, verifies LAN readback, and proves persistence across a
loimi process restart plus explicit reconcile recovery.

Operation contract: `ipv4_add`/`ipv4_replace` forbid `admin_up`, so management
state and address installation are two separate plan/apply round trips. The
scene sends both, plus one deliberately combined body to prove the gateway
rejects it. `reconcile` always carries `confirm_irreversible=true`.

Exit code: 0 = all checks passed, 1 = a check failed.
"""
import json
import os
import socket
import subprocess
import sys

GATEWAY = os.environ["LOIMI_GATEWAY"]
UPSTREAM = os.environ["LOIMI_UPSTREAM"]
TOKEN = os.environ["LOIMI_TOKEN"]
MGMT_PORT = int(os.environ["LOIMI_MGMT_PORT"])
HTTP_PORT = int(os.environ["LOIMI_HTTP_PORT"])
ZONE = os.environ["LOIMI_ZONE"]
ANSWER = os.environ["LOIMI_ANSWER"]
GATEWAY_LAN = os.environ["LOIMI_GATEWAY_LAN"]
CLIENT_LAN = os.environ["LOIMI_CLIENT_LAN"]
LAN_PREFIXLEN = int(os.environ["LOIMI_LAN_PREFIXLEN"])
CONTROL_PORT = int(os.environ["LOIMI_CONTROL_PORT"])

LAN_IFACE_ID = "if-eth1"
LAN_IFACE_NAME = "eth1"


def http(method: str, host: str, port: int, path: str, *, token: str | None, body: str | None = None):
    payload = (body or "").encode()
    headers = [
        f"{method} {path} HTTP/1.1",
        f"Host: {host}:{port}",
        "Connection: close",
    ]
    if token is not None:
        headers.append(f"Authorization: Bearer {token}")
    if method in ("POST", "PUT"):
        headers.append("Content-Type: application/json")
        headers.append(f"Content-Length: {len(payload)}")
    request = "\r\n".join(headers) + "\r\n\r\n" + (body or "")
    with socket.create_connection((host, port), timeout=5.0) as conn:
        conn.settimeout(5.0)
        conn.sendall(request.encode())
        chunks = []
        while True:
            chunk = conn.recv(65536)
            if not chunk:
                break
            chunks.append(chunk)
    raw = b"".join(chunks)
    head, _, body_bytes = raw.partition(b"\r\n\r\n")
    status_line = head.split(b"\r\n", 1)[0].decode("latin-1")
    status = int(status_line.split(" ")[1])
    return status, body_bytes.decode("utf-8", "replace")


def api(method: str, path: str, *, token: str | None = TOKEN, body: dict | None = None):
    """Call the gateway management API and return (status, parsed-JSON-or-None)."""
    status, raw = http(method, GATEWAY, MGMT_PORT, path, token=token,
                       body=json.dumps(body) if body is not None else None)
    try:
        parsed = json.loads(raw)
    except ValueError:
        parsed = None
    return status, parsed


def check(name: str, condition: bool, detail: str = "") -> None:
    print(f"LOIMI_PRODUCT_{name}={condition}", flush=True)
    if not condition:
        print(f"LOIMI_PRODUCT_FAILURE={name}:{detail}", flush=True)
        sys.exit(1)


def ping(host: str) -> bool:
    result = subprocess.run(["ping", "-4", "-c1", "-W1", host],
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    return result.returncode == 0


def gateway_control(command: str) -> str:
    with socket.create_connection((GATEWAY, CONTROL_PORT), timeout=5.0) as conn:
        conn.settimeout(5.0)
        conn.sendall((command + "\n").encode())
        chunks = []
        while True:
            chunk = conn.recv(4096)
            if not chunk:
                break
            chunks.append(chunk)
    return b"".join(chunks).decode("latin-1").strip()


# --- operation request bodies (the frozen v0.2 contract) ---------------------
# Every change object carries all four keys; the backend denies unknown fields
# and validates consistency, so omitted-vs-null matters.
def admin_change(up: bool) -> dict:
    """Administrative-state change: `admin_up`/`admin_down` only."""
    return {
        "action": "admin_up" if up else "admin_down",
        "admin_up": up,
        "ipv4": None,
        "replace_target": None,
    }


def ipv4_add_change(address: str, prefixlen: int) -> dict:
    """Address installation: `ipv4_add` forbids `admin_up` (must be null)."""
    return {
        "action": "ipv4_add",
        "admin_up": None,
        "ipv4": {"address": address, "prefixlen": prefixlen},
        "replace_target": None,
    }


def combined_ipv4_add_change(address: str, prefixlen: int) -> dict:
    """Deliberately invalid: legacy `ipv4_add` + `admin_up`, must be rejected."""
    return {
        "action": "ipv4_add",
        "admin_up": True,
        "ipv4": {"address": address, "prefixlen": prefixlen},
        "replace_target": None,
    }


def plan_body(interface_id: str, expected_revision: str, change: dict) -> dict:
    return {
        "interface_id": interface_id,
        "expected_revision": expected_revision,
        "change": change,
    }


def apply_body(plan: dict, idempotency_key: str) -> dict:
    """Apply a stored plan; confirm irreversible points only when present."""
    body = {
        "plan_id": plan.get("plan_id"),
        "expected_revision": plan.get("expected_revision"),
        "idempotency_key": idempotency_key,
    }
    if plan.get("irreversible_points"):
        body["confirm_irreversible"] = True
    return body


def reconcile_body() -> dict:
    """Explicit convergence needs an explicit irreversible confirmation."""
    return {"confirm_irreversible": True}


def plan_and_apply(interface_id: str, expected_revision: str, change: dict,
                   idempotency_key: str):
    """Run one plan->apply round trip and return (plan, plan_status,
    apply_status, operation). Returns a tuple even on failure so the caller can
    print a complete verdict."""
    plan_status, plan = api("POST", f"/api/v1/network/interfaces/{interface_id}/plan",
                             body=plan_body(interface_id, expected_revision, change))
    if plan_status not in (200, 201) or not plan or not plan.get("plan_id"):
        return plan, plan_status, None, None
    apply_status, operation = api(
        "POST", f"/api/v1/network/interfaces/{interface_id}/apply",
        body=apply_body(plan, idempotency_key))
    return plan, plan_status, apply_status, operation


def is_applied(plan: dict | None, plan_status, apply_status, operation: dict | None) -> bool:
    """A plan/apply round trip succeeded: bound plan, applied operation, readback."""
    return bool(plan_status in (200, 201) and plan and plan.get("plan_id")
                and plan.get("plan_hash")
                and apply_status in (200, 201) and operation is not None
                and operation.get("phase") == "applied"
                and bool(operation.get("id"))
                and (operation.get("effects") or {}).get("actual", {}).get("status") == "completed")


def main() -> int:
    # 1. upstream HTTP fixture is reachable directly from the client (shared mgmt L2).
    status, body = http("GET", UPSTREAM, HTTP_PORT, "/hello", token=None)
    check("HTTP_UPSTREAM", status == 200 and json.loads(body).get("ok") is True,
          f"status={status} body={body}")

    # 2. loimi management API healthz is unauthenticated.
    status, _ = http("GET", GATEWAY, MGMT_PORT, "/healthz", token=None)
    check("API_HEALTHZ", status == 200, f"status={status}")

    # 3. management API rejects requests without a Bearer token.
    status, body = http("GET", GATEWAY, MGMT_PORT, "/api/v1/status", token=None)
    check("API_STATUS_NOAUTH", status == 401, f"status={status}")

    # 4. authenticated status returns the service snapshot with the v0.1
    #    contract: schema_version, captured_at, source_revision, components.
    status, body = http("GET", GATEWAY, MGMT_PORT, "/api/v1/status", token=TOKEN)
    doc = json.loads(body)
    component_ids = {item.get("id") for item in doc.get("components", [])}
    check("API_STATUS",
          status == 200 and doc.get("schema_version") == 1
          and bool(doc.get("captured_at")) and doc.get("source_revision", "").startswith("loimi-")
          and {"gateway", "network", "dns"} <= component_ids
          and doc.get("network", {}).get("interface_count", 0) > 0,
          f"status={status} body={body}")

    # 5. authenticated interface inventory includes gateway eth0/eth1 and lo,
    #    each carrying the v0.1 fields id/kind/mtu; eth1 (the LAN NIC) must be
    #    present but addressless before configuration.
    status, body = http("GET", GATEWAY, MGMT_PORT, "/api/v1/network/interfaces", token=TOKEN)
    inventory = json.loads(body)
    by_name = {item.get("name"): item for item in inventory.get("interfaces", [])}
    eth0 = by_name.get("eth0", {})
    eth1 = by_name.get(LAN_IFACE_NAME, {})
    lo = by_name.get("lo", {})
    check("API_INTERFACES",
          status == 200 and bool(inventory.get("captured_at"))
          and inventory.get("source_revision", "").startswith("loimi-")
          and {"eth0", LAN_IFACE_NAME, "lo"} <= set(by_name)
          and eth0.get("id") == "if-eth0" and isinstance(eth0.get("mtu"), int) and eth0.get("mtu", 0) > 0
          and lo.get("id") == "if-lo" and lo.get("kind") == "loopback"
          and eth1.get("id") == LAN_IFACE_ID and eth1.get("kind") in ("ethernet", "other"),
          f"status={status} body={body}")

    # 6. DNS resolution through loimi (gateway forwards to the upstream fixture).
    status, body = http("POST", GATEWAY, MGMT_PORT, "/api/v1/dns/resolve",
                        token=TOKEN, body=json.dumps({"name": ZONE, "record_type": "A"}))
    doc = json.loads(body)
    answers = {answer.get("address") for answer in doc.get("answers", [])}
    check("API_RESOLVE",
          status == 200 and ANSWER in answers and doc.get("upstream") == f"{UPSTREAM}:53"
          and bool(doc.get("captured_at")) and doc.get("source_revision", "").startswith("loimi-"),
          f"status={status} body={body}")

    # ===== v0.2 dual-NIC network-write scene =================================

    # 7. Configure gateway eth1 (10.14.0.1/24 up) through the management API.
    #    One marker covers the whole GET->PUT->revision-bump round trip. The
    #    PUT only persists desired (no kernel write); the operation that follows
    #    performs the kernel mutation.
    status, cfg = api("GET", f"/api/v1/network/interfaces/{LAN_IFACE_ID}/config")
    config_get_ok = status == 200 and cfg is not None and cfg.get("config_revision", "").startswith("net-")
    initial_revision = cfg.get("config_revision") if config_get_ok else None
    put_status = None
    put = None
    applied_revision = None
    if config_get_ok:
        put_status, put = api("PUT", f"/api/v1/network/interfaces/{LAN_IFACE_ID}/config", body={
            "expected_revision": initial_revision,
            "admin_up": True,
            "ipv4": {"address": GATEWAY_LAN, "prefixlen": LAN_PREFIXLEN},
        })
        if put_status in (200, 201) and put and put.get("config_revision", "").startswith("net-"):
            applied_revision = put.get("config_revision")
    check("LAN_API_CONFIG",
          config_get_ok and put_status in (200, 201)
          and applied_revision is not None and applied_revision != initial_revision,
          f"GET status={status} cfg={cfg} PUT status={put_status} put={put}")

    # 8. Operation state machine, split into the two operations the frozen
    #    contract requires. `ipv4_add` forbids `admin_up`, so management state
    #    and address installation are two separate plan/apply round trips, each
    #    with its own plan_id/plan_hash and idempotency key. Both must land on
    #    phase=applied. A third, deliberately combined body (`ipv4_add` +
    #    `admin_up`) proves the gateway rejects the legacy shape with
    #    kind=invalid_input and zero side effect instead of silently accepting
    #    it — that rejection is the negative control for this marker.
    def current_revision():
        status, cfg = api("GET", f"/api/v1/network/interfaces/{LAN_IFACE_ID}/config")
        revision = (cfg or {}).get("config_revision")
        if status == 200 and isinstance(revision, str) and revision.startswith("net-"):
            return revision
        return None

    admin_plan, admin_plan_status, admin_apply_status, admin_operation = plan_and_apply(
        LAN_IFACE_ID, applied_revision, admin_change(True), "loimi-v020-lan-admin-1")
    admin_ok = is_applied(admin_plan, admin_plan_status, admin_apply_status, admin_operation)
    revision_after_admin = current_revision() if admin_ok else None

    add_plan = add_plan_status = add_apply_status = add_operation = None
    if revision_after_admin is not None:
        add_plan, add_plan_status, add_apply_status, add_operation = plan_and_apply(
            LAN_IFACE_ID, revision_after_admin,
            ipv4_add_change(GATEWAY_LAN, LAN_PREFIXLEN), "loimi-v020-lan-ipv4-1")
    add_ok = is_applied(add_plan, add_plan_status, add_apply_status, add_operation)

    # The negative control reuses the post-apply revision so the only possible
    # rejection reason is the combined change body, not a stale revision.
    revision_after_add = current_revision() if add_ok else None
    combined_status, combined_plan = api(
        "POST", f"/api/v1/network/interfaces/{LAN_IFACE_ID}/plan",
        body=plan_body(LAN_IFACE_ID, revision_after_add,
                       combined_ipv4_add_change(GATEWAY_LAN, LAN_PREFIXLEN)))
    combined_ok = (revision_after_add is not None
                   and combined_status == 400 and combined_plan is not None
                   and combined_plan.get("kind") == "invalid_input")
    check("LAN_API_OPERATION",
          admin_ok and add_ok and combined_ok,
          f"admin plan status={admin_plan_status} apply status={admin_apply_status} "
          f"plan={admin_plan} op={admin_operation} | "
          f"ipv4 plan status={add_plan_status} apply status={add_apply_status} "
          f"plan={add_plan} op={add_operation} | "
          f"combined status={combined_status} body={combined_plan}")

    # 9. CAS conflict: a stale expected_revision must be rejected with 409 and
    #    kind=revision_conflict, and must not change current desired.
    status, conflict = api("PUT", f"/api/v1/network/interfaces/{LAN_IFACE_ID}/config", body={
        "expected_revision": initial_revision,  # now stale
        "admin_up": True,
        "ipv4": {"address": GATEWAY_LAN, "prefixlen": LAN_PREFIXLEN},
    })
    check("LAN_API_CAS",
          status == 409 and conflict is not None and conflict.get("kind") == "revision_conflict",
          f"CAS status={status} body={conflict}")

    # 10. LAN readback: the API now reports eth1 with the configured address and
    #     the client can reach 10.14.0.1 across the LAN plane.
    status, body = http("GET", GATEWAY, MGMT_PORT, "/api/v1/network/interfaces", token=TOKEN)
    inventory = json.loads(body)
    eth1 = {item.get("name"): item for item in inventory.get("interfaces", [])}.get(LAN_IFACE_NAME, {})
    addresses = {addr.get("address") for addr in eth1.get("addresses", [])}
    check("LAN_READBACK",
          status == 200 and GATEWAY_LAN in addresses and ping(GATEWAY_LAN),
          f"readback status={status} eth1={eth1}")

    # 10b. Capture the pre-restart revision and desired (no marker). The apply
    #      operation bumps the revision, so this is the stable value a restart
    #      must preserve unchanged.
    pre_status, pre_cfg = api("GET", f"/api/v1/network/interfaces/{LAN_IFACE_ID}/config")
    pre_restart_revision = pre_cfg.get("config_revision") if pre_cfg else None
    pre_restart_desired = {(a.get("address")) for a in (pre_cfg.get("desired") or {}).get("addresses", [])} if pre_cfg else set()
    pre_restart_ok = (pre_status == 200 and pre_restart_revision is not None
                      and pre_restart_revision.startswith("net-")
                      and GATEWAY_LAN in pre_restart_desired)

    # 11. Persistence across restart: the harness-only supervisor stops and
    #     respawns `loimi serve` on request; the production binary persists its
    #     desired state to TOML and reloads it on startup.
    check("LAN_API_RESTART", pre_restart_ok and gateway_control("restart") == "restarted",
          f"pre-restart GET status={pre_status} cfg={pre_cfg} control did not report restarted")

    # 12. Recovery: after the restart the desired config must survive (revision
    #     unchanged, desired.addresses still carries 10.14.0.1). We then inject
    #     external drift (remove the LAN address from the kernel) so an explicit
    #     reconcile has real recovery work, and verify it re-applies 10.14.0.1/24
    #     with a readback still reachable across the LAN plane. One marker covers
    #     the whole post-restart GET -> drift -> reconcile -> readback round trip.
    status, cfg = api("GET", f"/api/v1/network/interfaces/{LAN_IFACE_ID}/config")
    desired_addresses = {(item.get("address")) for item in (cfg.get("desired") or {}).get("addresses", [])} if cfg else set()
    recovery_desired_ok = (status == 200 and cfg is not None
                           and cfg.get("config_revision") == pre_restart_revision
                           and GATEWAY_LAN in desired_addresses)
    drift_ok = recovery_desired_ok and gateway_control("drift") == "drifted"
    reconcile_status = None
    reconcile = None
    if drift_ok:
        reconcile_status, reconcile = api("POST", "/api/v1/network/reconcile",
                                          body=reconcile_body())
    reconcile_operations = reconcile.get("operations", []) if reconcile else []
    reconcile_ok = reconcile_status in (200, 201) and any(
        op.get("phase") == "applied" for op in reconcile_operations)
    readback_ok = False
    if reconcile_ok:
        status, body = http("GET", GATEWAY, MGMT_PORT, "/api/v1/network/interfaces", token=TOKEN)
        inventory = json.loads(body)
        eth1 = {item.get("name"): item for item in inventory.get("interfaces", [])}.get(LAN_IFACE_NAME, {})
        addresses = {addr.get("address") for addr in eth1.get("addresses", [])}
        readback_ok = GATEWAY_LAN in addresses and ping(GATEWAY_LAN)
    check("LAN_API_RECOVERY",
          recovery_desired_ok and drift_ok and reconcile_ok and readback_ok,
          f"post-restart GET status={status} cfg={cfg} drift={drift_ok} "
          f"reconcile status={reconcile_status} reconcile={reconcile} eth1={eth1}")

    print("LOIMI_PRODUCT_ALL_CHECKS_PASSED=True", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
