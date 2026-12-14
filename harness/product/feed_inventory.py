"""Read one HTTPS feed URL on stdin. Report counts only. Requires PyYAML."""
import base64
from collections import Counter
import json
import sys
from urllib.parse import parse_qsl, urlencode, urlsplit
from urllib.request import HTTPRedirectHandler, ProxyHandler, Request, build_opener

import yaml

TARGETS = "shadowrocket clashmeta quantumultx stash openclash raw".split()
KEYS = set("""mixed-port allow-lan mode log-level external-controller unified-delay
keep-alive-interval cfw-bypass dns proxies hosts proxy-groups rule-providers rules
enable listen default-nameserver enhanced-mode fake-ip-range use-hosts use-system-hosts
nameserver nameserver-policy fake-ip-filter proxy-server-nameserver name type server port
password cipher plugin plugin-opts udp tfo host include-all-proxies behavior interval path
url format method obfs obfs-host fast-open udp-relay tag shadowsocks upload download total
expire date content-type transfer-encoding connection nel vary cache-control age last-modified
cf-cache-status report-to cf-ray alt-svc content-disposition profile-update-interval
subscription-userinfo content-length etag content-encoding""".split())
ENUM = set("""ss aes-128-gcm http select url-test fallback load-balance classical domain
ipcidr text yaml mrs obfs simple-obfs obfs-local DOMAIN-SUFFIX IP-CIDR DOMAIN DOMAIN-KEYWORD
PROCESS-NAME IP-CIDR6 DST-PORT GEOIP MATCH RULE-SET fake-ip redir-host""".split())


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, *args):
        return None


def inventory(headers, body, target):
    counts = Counter()
    remaining = 100000

    def visit(key, value, depth=0):
        nonlocal remaining
        if depth > 12 or remaining <= 0:
            raise ValueError
        remaining -= 1
        if key:
            counts[f"{key} {type(value).__name__}"] += 1
        if isinstance(value, dict):
            for k, v in value.items():
                field = k if k in KEYS and key not in ("hosts", "rule-providers", "dns.nameserver-policy") else "*"
                visit((key + "." + field).lstrip("."), v, depth + 1)
        elif isinstance(value, list):
            for v in value:
                visit(key + "[]", v, depth + 1)
        elif isinstance(value, bool):
            counts[f"{key}={value}"] += 1
        elif key in ("proxies[].fast-open", "proxies[].udp-relay") and value in ("true", "false"):
            counts[f"{key}={value}"] += 1
        elif key.endswith((".type", ".cipher", ".plugin", ".mode", ".method", ".behavior", ".format", ".obfs", "rules[]", "dns.enhanced-mode")):
            label = str(value).split(",", 1)[0]
            counts[key + "=" + (label if label in ENUM else "other")] += 1

    for name, value in headers.items():
        name = name.lower()
        counts["header." + (name if name in KEYS else "*")] += 1
        if name == "subscription-userinfo":
            for item in value.split(";"):
                k, _, v = item.strip().partition("=")
                visit("account." + (k if k in KEYS else "*"), int(v) if v.isdecimal() else v)
    if target in ("clashmeta", "stash", "openclash"):
        visit("", yaml.safe_load(body))
    else:
        for line in base64.b64decode(b"".join(body.split()), validate=True).decode().splitlines():
            if line.startswith("STATUS="):
                counts["STATUS str"] += 1
                for marker in ("↑:", "↓:", "TOT:", "Expires:"):
                    if marker in line:
                        counts["STATUS." + marker[:-1]] += 1
            elif line.startswith("ss://"):
                uri = urlsplit(line)
                auth = base64.urlsafe_b64decode(uri.username + "===").decode()
                method, password = auth.split(":", 1)
                node = dict(method=method, password=password, server=uri.hostname, port=uri.port, name=uri.fragment)
                for k, v in parse_qsl(uri.query):
                    if k == "plugin":
                        plugin, *options = v.split(";")
                        node[k] = plugin
                        node["plugin-opts"] = dict(x.split("=", 1) for x in options)
                    else:
                        node["*"] = v
                visit("proxies[]", node)
            elif line.startswith("shadowsocks="):
                visit("proxies[]", dict(x.strip().split("=", 1) for x in line.split(",")))
            elif line.strip():
                raise ValueError
    return counts


def main():
    if sys.stdin.isatty():
        raise ValueError
    source = urlsplit(sys.stdin.readline().strip())
    if source.scheme != "https" or not source.hostname or source.username is not None:
        raise ValueError
    query = parse_qsl(source.query, keep_blank_values=True)
    if sum(k == "target" for k, _ in query) != 1:
        raise ValueError
    client = build_opener(ProxyHandler({}), NoRedirect())
    reports = {}
    for target in TARGETS:
        args = urlencode([(k, target if k == "target" else v) for k, v in query])
        url = source._replace(query=args).geturl()
        with client.open(Request(url, headers={"User-Agent": "Loimi/0.6.0"}), timeout=15) as response:
            body = response.read(1048577)
            if response.status != 200 or len(body) > 1048576:
                raise ValueError
            reports[target] = inventory(response.headers, body, target)
    print(json.dumps(reports, sort_keys=True, indent=2))


if __name__ == "__main__":
    try:
        main()
    except Exception:
        sys.exit("Feed inventory failed. Details withheld to protect credentials.")
