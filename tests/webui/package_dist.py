"""Package only the public Trunk assets and verify the archive before publication."""
import base64
import gzip
import hashlib
import io
from html.parser import HTMLParser
from pathlib import Path
import re
import sys
import tarfile


class IntegrityLinks(HTMLParser):
    def __init__(self, html):
        super().__init__()
        self.links = set()
        self.feed(html)
        self.close()

    def handle_starttag(self, tag, attrs):
        if tag == 'link' and len(dict(attrs)) == len(attrs):
            attrs = dict(attrs)
            self.links.add((attrs.get('href'), attrs.get('integrity')))


def assets(dist):
    files = {}
    links = set()
    for pattern in ("index.html", "design-tokens-*.css", "style-*.css",
                    "loimi-webui-*.js", "loimi-webui-*_bg.wasm"):
        matches = list(dist.glob(pattern))
        if len(matches) != 1:
            raise ValueError(f"expected exactly one {pattern}")
        path = matches[0]
        if path.is_symlink() or not path.is_file():
            raise ValueError(f"expected regular file: {path}")
        data = path.read_bytes()
        if not data or re.search(rb"-----BEGIN [A-Z ]*PRIVATE KEY-----|Bearer [A-Za-z0-9._~-]{16,}", data):
            raise ValueError(f"empty asset or potential credential: {path}")
        if pattern == "index.html":
            links = IntegrityLinks(data.decode()).links
        else:
            # Trunk emits unpadded hexadecimal u64 names. Integrity comes from SHA-384 below.
            name_pattern = "[a-f0-9]{1,16}".join(map(re.escape, pattern.split("*")))
            if not re.fullmatch(name_pattern, path.name):
                raise ValueError(f"unexpected asset name: {path}")
            digest = base64.b64encode(hashlib.sha384(data).digest()).decode()
            if (f"/{path.name}", f"sha384-{digest}") not in links:
                raise ValueError(f"missing or incorrect integrity link: {path}")
        files[path.name] = data
    return files


def package(dist, output):
    files = assets(dist)
    buffer = io.BytesIO()
    with gzip.GzipFile(fileobj=buffer, mode="wb", mtime=0) as stream:
        with tarfile.open(fileobj=stream, mode="w") as archive:
            for name in sorted(files):
                info = tarfile.TarInfo(name)
                info.size = len(files[name])
                archive.addfile(info, io.BytesIO(files[name]))
    buffer.seek(0)
    with tarfile.open(fileobj=buffer, mode="r:gz") as archive:
        if archive.getnames() != sorted(files):
            raise ValueError("unexpected archive members")
        for member in archive.getmembers():
            if not member.isfile() or archive.extractfile(member).read() != files[member.name]:
                raise ValueError(f"archive mismatch: {member.name}")
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_bytes(buffer.getvalue())
    print(hashlib.sha256(output.read_bytes()).hexdigest(), output)


if __name__ == "__main__":
    package(Path(sys.argv[1]), Path(sys.argv[2]))
