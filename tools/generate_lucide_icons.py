#!/usr/bin/env python3
"""
Convert downloaded official Lucide SVG icons in tools/lucide-svg/ into:
  1. PreySense.Frontend/Styles/LucideIcons.xaml  (WPF ResourceDictionary of Geometry)
  2. tools/LucideIcons.uwp.xaml                   (UWP ResourceDictionary of x:String path data)

Usage:
  python tools/generate_lucide_icons.py
"""

from __future__ import annotations

import re
import xml.etree.ElementTree as ET
from pathlib import Path
from xml.sax.saxutils import escape

REPO_ROOT = Path(__file__).resolve().parent.parent
SVG_DIR = REPO_ROOT / "tools" / "lucide-svg"
WPF_OUT = REPO_ROOT / "PreySense.Frontend" / "Styles" / "LucideIcons.xaml"
UWP_OUT = REPO_ROOT / "tools" / "LucideIcons.uwp.xaml"


def to_pascal_case(kebab_name: str) -> str:
    return "".join(part.capitalize() for part in kebab_name.split("-"))


def fmt_num(val: float) -> str:
    if abs(val - round(val)) < 1e-6:
        return str(int(round(val)))
    return f"{val:.4f}".rstrip("0").rstrip(".")


def parse_points(points_str: str) -> list[tuple[float, float]]:
    nums = [float(n) for n in re.findall(r"[-+]?(?:\d*\.\d+|\d+)", points_str)]
    return [(nums[i], nums[i + 1]) for i in range(0, len(nums) - 1, 2)]


def circle_to_path(el: ET.Element) -> str:
    cx = float(el.attrib.get("cx", "0"))
    cy = float(el.attrib.get("cy", "0"))
    r = float(el.attrib.get("r", "0"))
    if r <= 0:
        return ""
    x_left = fmt_num(cx - r)
    x_right = fmt_num(cx + r)
    cy_s = fmt_num(cy)
    r_s = fmt_num(r)
    return f"M{x_left},{cy_s} A{r_s},{r_s} 0 1 0 {x_right},{cy_s} A{r_s},{r_s} 0 1 0 {x_left},{cy_s} Z"


def rect_to_path(el: ET.Element) -> str:
    x = float(el.attrib.get("x", "0"))
    y = float(el.attrib.get("y", "0"))
    w = float(el.attrib.get("width", "0"))
    h = float(el.attrib.get("height", "0"))
    rx_attr = el.attrib.get("rx")
    ry_attr = el.attrib.get("ry")

    if rx_attr is None and ry_attr is None:
        rx = ry = 0.0
    elif rx_attr is not None and ry_attr is None:
        rx = ry = float(rx_attr)
    elif ry_attr is not None and rx_attr is None:
        rx = ry = float(ry_attr)
    else:
        rx = float(rx_attr)
        ry = float(ry_attr)

    rx = min(rx, w / 2.0)
    ry = min(ry, h / 2.0)

    if rx <= 0 and ry <= 0:
        return f"M{fmt_num(x)},{fmt_num(y)} H{fmt_num(x + w)} V{fmt_num(y + h)} H{fmt_num(x)} Z"

    rx_s = fmt_num(rx)
    ry_s = fmt_num(ry)
    return (
        f"M{fmt_num(x + rx)},{fmt_num(y)} "
        f"H{fmt_num(x + w - rx)} "
        f"A{rx_s},{ry_s} 0 0 1 {fmt_num(x + w)},{fmt_num(y + ry)} "
        f"V{fmt_num(y + h - ry)} "
        f"A{rx_s},{ry_s} 0 0 1 {fmt_num(x + w - rx)},{fmt_num(y + h)} "
        f"H{fmt_num(x + rx)} "
        f"A{rx_s},{ry_s} 0 0 1 {fmt_num(x)},{fmt_num(y + h - ry)} "
        f"V{fmt_num(y + ry)} "
        f"A{rx_s},{ry_s} 0 0 1 {fmt_num(x + rx)},{fmt_num(y)} Z"
    )


def line_to_path(el: ET.Element) -> str:
    x1 = fmt_num(float(el.attrib.get("x1", "0")))
    y1 = fmt_num(float(el.attrib.get("y1", "0")))
    x2 = fmt_num(float(el.attrib.get("x2", "0")))
    y2 = fmt_num(float(el.attrib.get("y2", "0")))
    return f"M{x1},{y1} L{x2},{y2}"


def poly_to_path(el: ET.Element, closed: bool) -> str:
    pts = parse_points(el.attrib.get("points", ""))
    if not pts:
        return ""
    segs = [f"M{fmt_num(pts[0][0])},{fmt_num(pts[0][1])}"]
    for px, py in pts[1:]:
        segs.append(f"L{fmt_num(px)},{fmt_num(py)}")
    if closed:
        segs.append("Z")
    return " ".join(segs)


def normalize_leading_moveto(d: str) -> str:
    """Per SVG spec, a leading lowercase 'm' at the start of a path is absolute,
    while any implicit subsequent coordinate pairs are relative lineto ('l').
    Convert leading 'm x y ...' to 'M x y l ...' before concatenating paths."""
    if not d.startswith("m"):
        return d
    # Match 'm' followed by first two numbers (x, y)
    num_re = r"[-+]?(?:\d*\.\d+|\d+)(?:[eE][-+]?\d+)?"
    m = re.match(rf"^m\s*({num_re})[\s,]*({num_re})(.*)$", d)
    if not m:
        return "M" + d[1:]
    x, y, rest = m.group(1), m.group(2), m.group(3).lstrip(" ,")
    if not rest:
        return f"M{x} {y}"
    # If rest starts with a number (or sign/dot), it's an implicit relative lineto
    if re.match(r"^[-+.\d]", rest):
        return f"M{x} {y} l{rest}"
    return f"M{x} {y} {rest}"


def svg_to_geometry_data(svg_path: Path) -> str:
    tree = ET.parse(svg_path)
    root = tree.getroot()
    parts: list[str] = []

    for el in root:
        tag = el.tag.split("}")[-1]
        if tag == "path":
            d = re.sub(r"\s+", " ", el.attrib.get("d", "").strip())
            if d:
                parts.append(normalize_leading_moveto(d))
        elif tag == "circle":
            d = circle_to_path(el)
            if d:
                parts.append(d)
        elif tag == "rect":
            d = rect_to_path(el)
            if d:
                parts.append(d)
        elif tag == "line":
            parts.append(line_to_path(el))
        elif tag == "polyline":
            d = poly_to_path(el, closed=False)
            if d:
                parts.append(d)
        elif tag == "polygon":
            d = poly_to_path(el, closed=True)
            if d:
                parts.append(d)
        else:
            raise ValueError(f"Unsupported SVG element <{tag}> in {svg_path.name}")

    return " ".join(parts)


def generate() -> None:
    svg_files = sorted(SVG_DIR.glob("*.svg"))
    if not svg_files:
        raise SystemExit(f"No SVG files found in {SVG_DIR}")

    entries: list[tuple[str, str, str]] = []
    for svg_file in svg_files:
        name = svg_file.stem
        key = f"Lucide.{to_pascal_case(name)}"
        data = svg_to_geometry_data(svg_file)
        entries.append((name, key, data))

    wpf_lines = [
        '<?xml version="1.0" encoding="utf-8"?>',
        "<!-- Auto-generated by tools/generate_lucide_icons.py from official Lucide SVGs (ISC License). -->",
        "<!-- All geometries target a 24x24 viewBox with 1.85px stroke, round line caps, and round line joins. -->",
        '<ResourceDictionary xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"',
        '                    xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml">',
    ]
    for _, key, data in entries:
        wpf_lines.append(f'  <Geometry x:Key="{escape(key)}">{escape(data)}</Geometry>')
    wpf_lines.append("</ResourceDictionary>")
    WPF_OUT.write_text("\n".join(wpf_lines) + "\n", encoding="utf-8")

    uwp_lines = [
        '<?xml version="1.0" encoding="utf-8"?>',
        "<!-- Auto-generated by tools/generate_lucide_icons.py from official Lucide SVGs (ISC License). -->",
        "<!-- UWP ResourceDictionary: 24x24 viewBox path data strings. Render with Path (Stroke, StrokeThickness=1.85, Round caps/joins). -->",
        '<ResourceDictionary xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"',
        '                    xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml">',
    ]
    for _, key, data in entries:
        uwp_lines.append(f'  <x:String x:Key="{escape(key)}">{escape(data)}</x:String>')
    uwp_lines.append("</ResourceDictionary>")
    UWP_OUT.write_text("\n".join(uwp_lines) + "\n", encoding="utf-8")

    print(f"Generated {len(entries)} Lucide icons -> {WPF_OUT.relative_to(REPO_ROOT)} and {UWP_OUT.relative_to(REPO_ROOT)}")


if __name__ == "__main__":
    generate()
