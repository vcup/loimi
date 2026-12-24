#!/usr/bin/env python3
"""Harness-only gateway control + loimi process supervisor (dev fixture).

This is NOT a production restart path: the production loimi binary is what
persists network-write state to /run/loimi/state.toml and re-applies it on
startup. This fixture only gives the client a way to actually stop and respawn
the `loimi serve` process inside the guest so the scene can prove that
persistence-across-restart works end to end.

Protocol (plain text, one command per line, newline-terminated):
    ping     -> "pong\\n"
    restart  -> SIGTERM loimi, wait, respawn `loimi serve --config /roles/loimi.kdl`,
                wait until local /healthz answers, then "restarted\\n"
    drift    -> `ip addr del 10.14.0.1/24 dev eth1` then "drifted\\n". NOTE: the
                v0.3.0 scene no longer uses this verb. In v0.2.0 it drove the
                reconcile path because the client configured eth1 through the
                API; in v0.3.0 the address is a boot-time prerequisite of the
                LAN slice and removing it would test address provisioning, not
                DHCP/DNS/NAT. It is kept so the control protocol is unchanged
                and a future scene can still inject drift.
    quit     -> "bye\\n" then exit the supervisor (kills loimi first)

Listens on 0.0.0.0:CONTROL_PORT (dev-only fixture port; no auth, clearly
labelled). Uses only the Python standard library.
"""
import os
import signal
import socket
import ssl
import subprocess
import sys
import time

HOST = "0.0.0.0"
PORT = int(os.environ.get("LOIMI_CONTROL_PORT", "8999"))
HEALTHZ_PORT = int(os.environ.get("LOIMI_MGMT_PORT", "8443"))
TLS_CA = os.environ.get("LOIMI_TLS_CA", "/roles/tls/ca.pem")
TLS_SERVER_NAME = os.environ.get("LOIMI_TLS_SERVER_NAME", "loimi-product.test")
LOIMI_CMD = ["loimi", "serve", "--config", "/roles/loimi.kdl"]
DRIFT_IFACE = "eth1"
DRIFT_ADDRESS = os.environ.get("LOIMI_GATEWAY_LAN", "10.14.0.1") + "/" + os.environ.get("LOIMI_LAN_PREFIXLEN", "24")


def healthz_ready(timeout=30.0):
    """Probe the TLS-only management listener with the baked fixture CA.

    The listener is non-loopback (0.0.0.0:8443), so production refuses it
    without `management.tls`. The readiness check therefore speaks HTTPS and
    verifies the configured server name against the fixture CA; a plaintext
    probe would only ever fail (or, worse, mask a broken TLS setup).
    """
    context = ssl.create_default_context(cafile=TLS_CA)
    context.check_hostname = True
    context.verify_mode = ssl.CERT_REQUIRED
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        try:
            with socket.create_connection(("127.0.0.1", HEALTHZ_PORT), timeout=0.5) as raw:
                raw.settimeout(0.5)
                with context.wrap_socket(raw, server_hostname=TLS_SERVER_NAME) as conn:
                    conn.sendall(
                        f"GET /healthz HTTP/1.1\r\nHost: {TLS_SERVER_NAME}:{HEALTHZ_PORT}\r\n"
                        "Connection: close\r\n\r\n".encode()
                    )
                    if conn.recv(64).startswith(b"HTTP/"):
                        return True
        except (OSError, ssl.SSLError):
            pass
        time.sleep(0.1)
    return False


def terminate(proc):
    if proc is None or proc.poll() is not None:
        return
    try:
        proc.terminate()
        proc.wait(timeout=10)
    except subprocess.TimeoutExpired:
        proc.kill()
        proc.wait(timeout=10)


def spawn_loimi():
    return subprocess.Popen(LOIMI_CMD, stdout=sys.stdout, stderr=sys.stderr)


def handle_restart(proc):
    terminate(proc)
    new_proc = spawn_loimi()
    if not healthz_ready():
        return None, "unhealthy\n"
    return new_proc, "restarted\n"


def handle_drift():
    """Remove the LAN address from the kernel, simulating external drift."""
    result = subprocess.run(
        ["ip", "addr", "del", DRIFT_ADDRESS, "dev", DRIFT_IFACE],
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
    )
    if result.returncode != 0:
        return f"drift_failed: {result.stdout.strip()}\n"
    return "drifted\n"


def main() -> int:
    server = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    server.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    server.bind((HOST, PORT))
    server.listen(4)
    print(f"gateway_supervisor: listening on {HOST}:{PORT}", flush=True)

    proc = spawn_loimi()
    if not healthz_ready():
        print("gateway_supervisor: loimi never became healthy", flush=True)
        terminate(proc)
        return 1

    try:
        while True:
            conn, _ = server.accept()
            with conn:
                conn.settimeout(10.0)
                try:
                    data = conn.recv(1024).decode("latin-1")
                except OSError:
                    continue
                command = data.strip()
                if command == "ping":
                    conn.sendall(b"pong\n")
                elif command == "ownct":
                    probe = subprocess.run([sys.executable, "/roles/ownct_probe.py"])
                    conn.sendall(b"matched\n" if probe.returncode == 0 else b"missing\n")
                elif command == "clean":
                    import tcx
                    filters = [tcx.programs("eth0", d) for d in tcx.HOOK]
                    conn.sendall(b"dirty\n" if any(filters) else b"clean\n")
                elif command == "restart":
                    proc, reply = handle_restart(proc)
                    conn.sendall(reply.encode())
                    if proc is None:
                        return 1
                elif command == "drift":
                    conn.sendall(handle_drift().encode())
                elif command == "quit":
                    conn.sendall(b"bye\n")
                    terminate(proc)
                    return 0
                else:
                    conn.sendall(b"unknown\n")
    finally:
        terminate(proc)
        server.close()
    return 0


if __name__ == "__main__":
    sys.exit(main())
