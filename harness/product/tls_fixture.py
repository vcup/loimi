#!/usr/bin/env python3
"""Deterministic dev-only management TLS fixture for the 3-VM product scene.

This is a synthetic test fixture, not a product default and never deployed.
The scene's management listener is non-loopback (10.13.0.1:8443), and the
product refuses a non-loopback management listener without `management.tls`
(remote management is TLS-only). The gateway and client images must agree on
a trust anchor and a verification name, so this module pins both:

  * fixed dev-only RSA private keys (committed on purpose so rebuilds are
    reproducible);
  * certificates signed with openssl at initramfs build time using fixed
    serials, fixed validity (2025-01-01 .. 2045-01-01 UTC) and a SAN covering
    the fixture server name and the gateway management address.

The generated CA is the only trust anchor the client installs; nothing here
weakens certificate or hostname verification, and no plaintext fallback is
ever offered to the gateway management port.
"""
from __future__ import annotations

import re
import shutil
import subprocess
import tempfile
from pathlib import Path

# Dev-only fixture keys: no production component reads these files.
CA_KEY_PEM = """\
-----BEGIN PRIVATE KEY-----
MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC1cMlbom8djhhY
44PbGpI6mKne/NLP7wqFhNA85wdmTN5soXWB9xZzdNAWAbwSaMDGaYyN/DSGy+5h
HlFpfmTwFvLdtYwZ76HjWyhkPIO5FIH4HBzxx8uRy79105USAC9Lc8S0QOzNLrzJ
fZ1Kh3zN7PHCpxYjVLFf0BqXeT+L/u/KstBncHZST+X4/ic3udmCZhGGN/4M38uv
x969vTNywpbi7hNvhsnv+94KVnaMCOjdQNI6keWMdVJ8mbHSfQGIRGcGG5CiCmey
b2jlsRspfR5PIxX6p6GJXVnUsrNPVXLG9UhMclpc+5vnf0nlqXFTSnAYrWP7eEnb
S/zeSeurAgMBAAECggEAS7tEaImPnIPzWKK6JglcsLWI7ciUS3MobpuFeW4q0gHS
sv/fdrxF9DH1KsJVmE996zMiFh+HYx4apRHNBF3bzrSdcXn1/NtfNHEXlmMFzgon
x4IgeLCeoP+srgb+yTEnjHRJTb1tuaTA6s8SCIotxxwXutoX7O5MTMQlXUUgB5PP
Vwv3yZnUbrOFfqYwnV8jFxYx1IuZB7/xqqselB52rPBpxirF8HMwB9b8Gxk/78l0
jp+TZ+6KoDzA+cWHlGDTkpWQe1yQXPB3fwg0Zgo8SfT0jDLeiW/Mb8qg0rw6+Czz
HRNO3QOwx6Hvyy0dOkzlSL77x7CAhZhQ33ANaBnkEQKBgQD1uJtkgQowRM1NpyB6
tHIAC9qG35X+6mi4tPYLUAnpGYtUbF3mvfaUUcH/9y92QNO0c1G6V1kWYcw6kdvi
cXwdN9tgDAnzf58C18sWKM5ZKUAZU2LPqPnSdKj2m//ZLjdY/ahek1g6iHQn36Kp
/wuLvPUSv1dL4r4TEAYdHTEJ+wKBgQC9B87k0miOjIaME78WZUBPvCuiqH28afN6
l6+YL7HLgyCm47xN2VwPDQ4haycVxX0HYSPq7cPOsjPMzfaz0sgYTU+wLl5zVsEi
KPPsaJY9ICm3oN7UDWLUNWOTL4Rw2cEYzHusgC64SckmvwxMWkm6umm+JemtaFaA
yRVvcxcmEQKBgQCyRimXlXeK5Z/+Qs7xt5EuL2twhy8QL4mi2MfaFUvbbskDi0vl
aNVJbrfNuc0ZgpcWSMR26YCdGH9Pzxs1AxkFKc1jtdhSbbk0GtQhU6HCVodG2JTM
DNCTvEgKA8xwCXPmgMJzO3u7m9yKQVqG85+w1nsICwKO8AbvVaTZ4p/9mQKBgE94
1enr8BtmRzbjImZnASfEo8/J6LrrDHtRBHkGLEi0g2jGvCc6p/KH+ZXhN9h2Y/9T
PseJWNYwo4iKWxr1FjzpXARlKj5xjdcvwoV03x0pxYA3OReL3S38mDWMN7E+S2mC
psg6R+og01nf3mrHVtITh1tzExBdmmigoctuZqARAoGAbDqm6DTCFBOdT60ltDet
F0Amcu4S5PgkQALao/QAj+8Zjl5YG24D3UPNsW6Psz6OBV5dmI0S9wlT5UFQMb3Y
zhZggE6ajMRosie+1H7NACIP5gwsSaB3p0MSQDvFWqDRF3jfzRhlyYCz/GEgvJEI
/cYxr1UoKknjZDBqLX949FA=
-----END PRIVATE KEY-----
"""
SERVER_KEY_PEM = """\
-----BEGIN PRIVATE KEY-----
MIIEvgIBADANBgkqhkiG9w0BAQEFAASCBKgwggSkAgEAAoIBAQCwsErFaNByU/np
1Ew3/sBsWp0iFxee21eRWsZM/4XIvqUEwFR5C73E/xnZkGs6uxX4PffJpPJvoHwS
u0HLavuxRxxy9uUL1S8X6UpnhHLQNfaZS72v5qN2OYlm2D1Bu/OJETfBZ/4y2kK5
ijcng9ILXGJwAosArm8M/vGIfl8KLwskm6JK8gqmOZi2QCmdZeSO0MNPjhRQcKoE
QfuwfGoa3Z6wdb0Z1Bji7QycXifNh79Zu8TciEpzhFE7VLTlwYJM8FGlRII9Mhhy
jwqp1Gm0eOLpuRCOexuEkcOjmlHaCVYXwKMy1JSDUEzOsmuI9Av71NTalpfdADr5
tuA1EBMFAgMBAAECggEAA/b3Z+MbIaRJ7GniX55J4JSO8pZ3O04Q3WGJUhh+FBwC
YBnVu2qcnUNGfU03jsI8cw0m69bVnCoge/DI6uuGuXq5mXMkqXA6ReHVqil8xGMg
RQkqo5Fmvm7Plb0em29AKXr3V+cWuzrjuj3u+2YX7D/W3fcR+e0Fb71NG62O7I+f
QyDTmtjq+z269MkWeqEhFzaloM3mmFqAVy+MhRGG2XjQWIUKY5fnHdspNkIe/ScR
w25TeXHmj6F1ymv/YQ+Cn2ovnO+ST8a5clnpr8+yEkLJgcAm9UvmI92wKraVJ34S
Sh/8BVRIlGVO/S8jcpKT5JoRWMX+sQ5lNDmVQpQwyQKBgQDosfA9T3Kt/miVF0p3
Q+TgRw4nRR3m4kwR9aqcGAVPdq3rjaFQKjipElrveDIUQshsPnkdYXE5ux2MAP0O
sBcT4F7iDw/TposKgt4HocHdcTIycEMwOo62enNsWwTTWss7ALgko3bkSbjJib37
tyViLyMQz335XRN7Wai/oaK2bQKBgQDCYmgSXYtf0b9eX0g5DNidDIRUrRyI5PNe
L6gmouMxgRDvCMQ5EM5GeBMyfqaOmSvg5SJ+q3Z13sSdEJmSyh4iTk+3Mx8u+Gvq
TyQdswpBiCKX85gEi6dw2Gtdq01gE/DO99M3AHcibyQeDqm7ubjDnop2J8n7/JDc
eP8k+OVP+QKBgQC3m6/0sLvMjvH2smoPsYLndSm10tPFWsqrYS09/bYy/XI+a4Ld
vnL29YTLcAwT8J40yxbGGB0/cGXgEuear1eGV4SG21uhpcgQgzKu0vQlxyvUoMBj
TdFOK1DoLumf3ASAihDC2Dj36TPl0soV1G2rC4afvRmpqce1jQmaK/A4AQKBgGzQ
h6/YO+BM21LqBdUh8tSfoCiCq9maSP5tsTTHtGUO+jrFbor/dGmQaDa5HWXwKtb/
jfrY4zyCkw/VrhK1IH9V1VwZuxghKtAEs5QImPIsUik7zNqmjvolvJy3+12QbBqA
MvW0Rfy5uL82uB+FjP+87YfNKE3uie1Rsoqw5jWJAoGBAOfMetJQlRt7eVPxBrse
8YAqkQu/hcNKdnzrfqNSzQLgUtRQYmmKvHsD1w6/JnogfG8CML3hraYOZxtcBRG1
YA3xdYHDDDzai1FUbdnf5j11AR+b+eFQRGXaYLZUnDUnDnCdWL16o3wG6VoZV9H8
vh5jvUXQTBFU/jS619F4YT91
-----END PRIVATE KEY-----
"""

VALIDITY_START = "20250101000000Z"
VALIDITY_END = "20450101000000Z"
CA_SERIAL = "0x1001"
SERVER_SERIAL = "0x1002"
SERVER_NAME_PATTERN = re.compile(r"^[A-Za-z0-9](?:[A-Za-z0-9.-]*[A-Za-z0-9])?$")


class TlsFixtureError(RuntimeError):
    pass


def _openssl(*args, cwd: Path):
    executable = shutil.which("openssl")
    if executable is None:
        raise TlsFixtureError("openssl is required to generate the product-scene TLS fixture")
    result = subprocess.run([executable, *args], cwd=cwd, text=True, capture_output=True, check=False)
    if result.returncode != 0:
        raise TlsFixtureError(f"openssl {' '.join(args)} failed: {result.stderr.strip()}")
    return result


def validate_names(server_name: str, gateway_ip: str) -> None:
    if not SERVER_NAME_PATTERN.fullmatch(server_name or ""):
        raise TlsFixtureError(f"invalid TLS server name {server_name!r}")
    if any(ch.isspace() for ch in gateway_ip or ""):
        raise TlsFixtureError(f"invalid gateway address {gateway_ip!r}")


def generate(server_name: str, gateway_ip: str) -> dict[str, bytes]:
    """Generate the fixed fixture material (deterministic bytes per server name/IP)."""
    validate_names(server_name, gateway_ip)
    with tempfile.TemporaryDirectory(prefix="loimi-product-tls-") as temp:
        root = Path(temp)
        (root / "ca.key").write_text(CA_KEY_PEM, encoding="utf-8")
        (root / "server.key").write_text(SERVER_KEY_PEM, encoding="utf-8")
        _openssl(
            "req", "-x509", "-new", "-key", "ca.key",
            "-subj", "/CN=Loimi Product VM Test CA",
            "-set_serial", CA_SERIAL,
            "-not_before", VALIDITY_START, "-not_after", VALIDITY_END,
            "-addext", "basicConstraints=critical,CA:TRUE",
            "-addext", "keyUsage=critical,keyCertSign,cRLSign",
            "-addext", "subjectKeyIdentifier=hash",
            "-addext", "authorityKeyIdentifier=keyid:always,issuer",
            "-sha256", "-out", "ca.pem", cwd=root,
        )
        _openssl(
            "req", "-new", "-key", "server.key", "-subj", f"/CN={server_name}",
            "-out", "server.csr", cwd=root,
        )
        (root / "server.ext").write_text(
            "basicConstraints=critical,CA:FALSE\n"
            "keyUsage=critical,digitalSignature,keyEncipherment\n"
            "extendedKeyUsage=serverAuth\n"
            # Python's (OpenSSL 3+/4) strict chain verification requires the
            # leaf to name its issuing key; the client is stdlib ssl, so the
            # fixture must be a complete chain, not just a signature match.
            "subjectKeyIdentifier=hash\n"
            "authorityKeyIdentifier=keyid,issuer\n"
            f"subjectAltName=DNS:{server_name},IP:{gateway_ip}\n",
            encoding="utf-8",
        )
        _openssl(
            "x509", "-req", "-in", "server.csr", "-CA", "ca.pem", "-CAkey", "ca.key",
            "-set_serial", SERVER_SERIAL,
            "-not_before", VALIDITY_START, "-not_after", VALIDITY_END,
            "-extfile", "server.ext", "-sha256", "-out", "server.pem", cwd=root,
        )
        _openssl("verify", "-CAfile", "ca.pem", "server.pem", cwd=root)
        return {
            "ca.pem": (root / "ca.pem").read_bytes(),
            "server.pem": (root / "server.pem").read_bytes(),
            "server.key": (root / "server.key").read_bytes(),
        }


def materialize(directory: Path, role: str, server_name: str, gateway_ip: str) -> None:
    """Bake this role's TLS material: gateway gets cert/key/CA, client gets CA only."""
    if role not in ("gateway", "client", "upstream"):
        raise TlsFixtureError(f"unknown role {role!r}")
    if role == "upstream":
        return
    directory.mkdir(parents=True, exist_ok=True)
    directory.chmod(0o700)
    files = generate(server_name, gateway_ip)
    chosen = {"ca.pem": files["ca.pem"]}
    if role == "gateway":
        chosen["server.pem"] = files["server.pem"]
        chosen["server.key"] = files["server.key"]
    for name, content in chosen.items():
        path = directory / name
        path.write_bytes(content)
        path.chmod(0o600 if name.endswith(".key") else 0o644)


if __name__ == "__main__":
    import sys
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else Path("/tmp/loimi-product-tls")
    materialize(out, "gateway", "loimi-product.test", "10.13.0.1")
    print(f"wrote {out}")
