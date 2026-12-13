#!/usr/bin/env python3
"""Check repository file links; classify external absolute paths separately."""

import argparse
import json
import re
from pathlib import Path
from urllib.parse import unquote, urlsplit

ROOT = Path(__file__).resolve().parents[1]
REPO_PREFIX = "/home/vcup/projects/loimi"
INLINE = re.compile(r"!?\[[^\]]*\]\(\s*(<[^>\n]+>|[^\s)]+)(?:\s+[\"'][^\"']*[\"'])?\s*\)")
DEFINITION = re.compile(r"^\s{0,3}\[([^\]]+)\]:\s*(<[^>]+>|\S+)", re.MULTILINE)
REFERENCE = re.compile(r"!?\[[^\]]+\]\[([^\]]*)\]")
HTML = re.compile(r"(?:href|src)=[\"']([^\"']+)[\"']", re.IGNORECASE)
AUTOLINK = re.compile(r"<((?:/|\.{1,2}/)[^<>\s]+)>")


def documents(root):
    paths = [root / "README.md", root / "ROADMAP.md", *sorted(root.glob("GLOSSARY*.md")),
             *sorted((root / "docs").rglob("*.md")), *sorted((root / "harness").rglob("README.md"))]
    return [path for path in paths if path.is_file()]


def links(path):
    text = path.read_text(encoding="utf-8")
    # Code samples are documentation data, not live hyperlinks.
    text = re.sub(r"```.*?```", lambda match: "\n" * match.group(0).count("\n"), text, flags=re.DOTALL)
    text = re.sub(r"(?<!`)`[^`\n]*`(?!`)", lambda match: " " * len(match.group(0)), text)
    targets = [match.group(1).strip("<>") for match in INLINE.finditer(text)]
    targets.extend(match.group(2).strip("<>") for match in DEFINITION.finditer(text))
    definitions = {match.group(1).lower(): match.group(2).strip("<>") for match in DEFINITION.finditer(text)}
    for match in REFERENCE.finditer(text):
        key = match.group(1) or match.group(0).split("]")[0][1:]
        if key.lower() in definitions:
            targets.append(definitions[key.lower()])
    targets.extend(HTML.findall(text))
    targets.extend(AUTOLINK.findall(text))
    return list(dict.fromkeys(targets))


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT)
    args = parser.parse_args(argv)
    root = args.root.resolve()
    broken = []
    checked = 0
    external_absolute = 0
    for path in documents(root):
        for target in links(path):
            parsed = urlsplit(target)
            if parsed.scheme or parsed.netloc or not parsed.path:
                continue
            link_path = Path(unquote(parsed.path))
            if link_path.is_absolute():
                if link_path.is_relative_to(root):
                    destination = link_path.resolve()
                elif str(link_path) == REPO_PREFIX or str(link_path).startswith(REPO_PREFIX + "/"):
                    destination = (root / str(link_path.relative_to(REPO_PREFIX))).resolve()
                else:
                    destination = link_path.resolve()
                    try:
                        destination.relative_to(root)
                    except ValueError:
                        external_absolute += 1
                        continue
            else:
                destination = (path.parent / link_path).resolve()
            checked += 1
            if not destination.exists():
                broken.append({"source": str(path.relative_to(root)), "target": target,
                               "line": next((number for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1)
                                             if target in line), None)})
    report = {"status": "failed" if broken else "passed", "scope": "documentation_file_links",
              "documents": len(documents(root)), "checked": checked,
              "external_absolute": external_absolute, "broken": broken}
    print(json.dumps(report, indent=2, ensure_ascii=False))
    return 1 if broken else 0


if __name__ == "__main__":
    raise SystemExit(main())
