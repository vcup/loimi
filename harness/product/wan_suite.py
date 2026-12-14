"""Run independent WAN checks against the single release build."""
import argparse
from concurrent.futures import ThreadPoolExecutor, as_completed
import os
from pathlib import Path
import subprocess
import sys
import tempfile

CASES = (
    "tests/static_wan.py",
    "dns_smoke.py",
    "dns_server_smoke.py",
    "dns_lease_smoke.py",
    "wan_dhcp_smoke.py",
    "lease_smoke.py",
    "pppoe_smoke.py --managed",
    "pppoe_smoke.py --managed --reject-first",
    "pppoe_smoke.py --managed --ipv6 --reject-first",
    "ipv6_smoke.py",
    "multi_wan.py",
    "mixed_wan.py",
    "mixed_pppoe.py",
    "dual_pppoe.py",
    "triple_wan.py",
    "dual_pppoe_redial.py",
    "dual_pppoe_dns.py",
    "mixed_pppoe.py --auto-ingress",
    "health_wan.py",
    "active_wan.py",
    "same_subnet.py --auto-ingress",
    "same_subnet_health.py",
    "same_subnet_dns.py",
    "shared_dhcp.py",
    "shared_dhcp_server.py",
    "shared_dhcp_dns.py",
    "dual_dhcp.py",
    "dual_dhcp_health.py",
    "dual_dhcp_offline.py",
    "dual_dhcp_readdress.py",
    "dual_dhcp_dns.py",
    "renew_dns.py",
    "shared_renew_dns.py",
    "weighted_dns.py",
    "dual_dhcp_dns.py --lease-only",
    "dual_dhcp_dns.py --no-dns",
    "active_wan.py --auto-ingress",
    "active_wan.py --online-apply",
    "weighted_health.py",
    "prefer_clients.py",
    "prefer_dhcp.py",
    "prefer_pppoe.py",
    "weighted_carrier.py",
    "weighted_policy.py",
    "dual_pd.py",
    "views_smoke.py",
    "edns_privacy.py",
    "dns_ad.py",
    "tests/dns_anchor.py",
    "dnssec_smoke.py",
    "axfr_smoke.py",
    "serial_smoke.py",
    "wan_settings_smoke.py",
    "tests/multi_cli.py",
)


def run_case(case, kernel, log):
    script, *args = case.split()
    if not script.startswith("tests/"):
        script = f"harness/product/{script}"
        if case.split()[0] not in {"wan_dhcp_smoke.py", "lease_smoke.py", "pppoe_smoke.py"}:
            args.extend(["--binary", "target/release/loimi", "--kernel", kernel])
    with tempfile.TemporaryDirectory(dir=log.parent) as tmp, log.open("wb") as output:
        return subprocess.run([sys.executable, "-B", script, *args],
                              env=dict(os.environ, TMPDIR=str(Path(tmp).resolve())),
                              stdout=output, stderr=subprocess.STDOUT).returncode


def run(cases, jobs, kernel, directory):
    failed = 0
    with ThreadPoolExecutor(max_workers=jobs) as pool:
        pending = {}
        for index, case in enumerate(cases, 1):
            log = directory / f"{index:02}.log"
            pending[pool.submit(run_case, case, kernel, log)] = case, log
        for future in as_completed(pending):
            case, log = pending[future]
            try:
                status = future.result()
            except OSError as error:
                status = error
            failed += bool(status)
            result = f"FAIL ({status})" if status else "PASS"
            print(f"{result} {case} -> {log}", flush=True)
    print(f"WAN: {failed}/{len(cases)} failed")
    return int(bool(failed))


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--jobs", type=int, required=True)
    parser.add_argument("--kernel", required=True)
    options = parser.parse_args()
    if options.jobs < 1:
        parser.error("--jobs must be positive")
    logs = Path(tempfile.mkdtemp(prefix="wan-", dir="target"))
    sys.exit(run(CASES, options.jobs, options.kernel, logs))
