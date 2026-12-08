#!/usr/bin/env python3
"""Compile the single-source DTCG token file into CSS custom properties."""
from __future__ import annotations

import argparse
import json
import math
from pathlib import Path


def rgb(value: str) -> tuple[float, float, float]:
    value = value.lstrip("#")
    return tuple(int(value[i:i + 2], 16) / 255 for i in (0, 2, 4))


def luminance(value: str) -> float:
    def linear(channel: float) -> float:
        return channel / 12.92 if channel <= 0.04045 else ((channel + 0.055) / 1.055) ** 2.4
    return sum(weight * linear(channel) for weight, channel in zip((.2126, .7152, .0722), rgb(value)))


def contrast(left: str, right: str) -> float:
    a, b = sorted((luminance(left), luminance(right)), reverse=True)
    return (a + .05) / (b + .05)


def lab(value: str) -> tuple[float, float, float]:
    r, g, b = rgb(value)
    def linear(c):
        return c / 12.92 if c <= .04045 else ((c + .055) / 1.055) ** 2.4
    r, g, b = linear(r), linear(g), linear(b)
    x = (.4124564*r + .3575761*g + .1804375*b) / .95047
    y = .2126729*r + .7151522*g + .0721750*b
    z = (.0193339*r + .1191920*g + .9503041*b) / 1.08883
    def f(t):
        return t ** (1/3) if t > (6/29)**3 else t/(3*(6/29)**2) + 4/29
    return 116*f(y)-16, 500*(f(x)-f(y)), 200*(f(y)-f(z))


def delta_l(left: str, right: str) -> float:
    return abs(lab(left)[0] - lab(right)[0])


def resolve(document, reference):
    if not isinstance(reference, str) or not reference.startswith("{"):
        return reference
    def lookup(tokens, path):
        for key in sorted(tokens, key=len, reverse=True):
            if path == key:
                return tokens[key]["$value"]
            if path.startswith(key + "."):
                return lookup(tokens[key], path[len(key)+1:])
        raise KeyError(path)
    return resolve(document, lookup(document, reference[1:-1]))


def variable(name: str) -> str:
    return "--" + name.replace(".", "-")


def generate(source: str) -> str:
    document = json.loads(source)
    validate(document)
    lines = ["/* Generated from design-tokens.json; do not edit. */",
             ":root {", "  color-scheme: light dark;"]
    for layer in ("primitive", "semantic", "component"):
        for name, token in walk(document[layer]):
            value = resolve(document, token["$value"])
            if token["$type"] == "color":
                if layer == "primitive":
                    pass
                elif token["$value"].startswith("{"):
                    if layer == "component":
                        # Component aliases keep the semantic role (and its theme values).
                        value = f"var({variable(token['$value'][1:-1])})"
                    else:
                        light = token.get("$extensions", {}).get("loimi.mode", {}).get("light", token["$value"])
                        value = value if value == "none" else f"light-dark({resolve(document, light)}, {value})"
                else:
                    light = token.get("$extensions", {}).get("loimi.mode", {}).get("light", token["$value"])
                    value = value if value == "none" else f"light-dark({resolve(document, light)}, {value})"
            elif token["$type"] == "typography":
                value = " ".join(resolve(document, value[key]) for key in
                                 ("fontFamily", "fontSize", "fontWeight", "lineHeight"))
            lines.append(f"  {variable(layer + '.' + name)}: {value};")
    lines += ["}", ""]
    return "\n".join(lines)


def walk(tokens, prefix=""):
    for key, token in tokens.items():
        name = f"{prefix}.{key}" if prefix else key
        if "$value" in token:
            yield name, token
        else:
            yield from walk(token, name)


def validate(document) -> None:
    constraints = document["loimi"]["constraints"]
    primitive = document["primitive"]["color"]
    surfaces = {mode: [primitive[f"chrome.{mode}"]["$value"], primitive[f"canvas.{mode}"]["$value"],
                       primitive[f"card.{mode}"]["$value"], primitive[f"inset.{mode}"]["$value"]]
                for mode in ("light", "dark")}
    brightness = lambda color: sum(c*w for c, w in zip(rgb(color), (.2126, .7152, .0722)))*255
    for mode, values in surfaces.items():
        differences = [abs(brightness(b)-brightness(a)) for a, b in zip(values, values[1:])]
        if min(differences) < constraints["surfaceAdjacentLuminance"]["minAbsDelta"]:
            raise ValueError(f"{mode} adjacent surface contrast: {differences}")
    for mode in ("light", "dark"):
        for token in ("text-primary", "text-secondary", "text-tertiary"):
            for surface in ("chrome", "canvas", "card", "inset"):
                ratio = contrast(primitive[f"{token}.{mode}"]["$value"], primitive[f"{surface}.{mode}"]["$value"])
                minimum = 12 if token == "text-primary" else 4.5
                if ratio < minimum:
                    raise ValueError(f"{mode} {token}/{surface} contrast {ratio} < {minimum}")
        if contrast(primitive[f"line-strong.{mode}"]["$value"], primitive[f"inset.{mode}"]["$value"]) < 3:
            raise ValueError(f"{mode} interactive border contrast < 3")
        for status in ("success", "warn", "danger", "handoff", "info"):
            fg = primitive[f"status-{status}-fg.{mode}"]["$value"]
            bg = primitive[f"status-{status}-bg.{mode}"]["$value"]
            if contrast(fg, bg) < 4.5 or not 5 <= delta_l(bg, primitive[f"card.{mode}"]["$value"]) <= 7.5:
                raise ValueError(f"{mode} {status} contrast/delta-L invalid")
    for layer in ("semantic", "component"):
        for name, token in walk(document[layer]):
            if token["$type"] == "color" and token["$value"].startswith("#"):
                raise ValueError(f"raw color in {layer}.{name}")


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("source", type=Path, nargs="?", default=Path(__file__).with_name("design-tokens.json"))
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    content = generate(args.source.read_text())
    destination = args.source.with_suffix(".css")
    if args.check:
        if destination.read_text() != content:
            raise SystemExit(f"{destination} is stale; run build_tokens.py")
    else:
        destination.write_text(content)


if __name__ == "__main__":
    main()
