#!/usr/bin/env python3
"""Generate the shared WPF icon dictionary, keeping existing Lucide.* resource keys.

Download https://registry.npmjs.org/@icons-d2/svg/-/svg-0.1.0.tgz and run
uv run tools/generate_lucide_icons.py path/to/svg-0.1.0.tgz
The application builds offline from the checked-in XAML.
"""

from __future__ import annotations

import hashlib
import re
import sys
import tarfile
import xml.etree.ElementTree as ET
from pathlib import Path
from xml.sax.saxutils import escape

REPO_ROOT = Path(__file__).resolve().parent.parent
WPF_OUT = REPO_ROOT / "PreySense.Frontend" / "Styles" / "LucideIcons.xaml"
PACKAGE_SHA256 = "b37abd0bdede67442ed031fa9f9748b949fa15bcfa1dd92616628dacc44dc09b"
KEYS = [
    "Activity",
    "AlertTriangle",
    "Battery",
    "BatteryCharging",
    "BatteryWarning",
    "Bookmark",
    "Camera",
    "Check",
    "ChevronDown",
    "ChevronLeft",
    "ChevronRight",
    "ChevronUp",
    "CircleCheck",
    "CircleX",
    "CircuitBoard",
    "ClipboardPaste",
    "Copy",
    "Cpu",
    "Download",
    "Ellipsis",
    "EllipsisVertical",
    "Eraser",
    "Eye",
    "EyeOff",
    "Fan",
    "FileText",
    "FolderOpen",
    "Gamepad2",
    "Gauge",
    "Info",
    "Keyboard",
    "Laptop",
    "LayoutGrid",
    "Leaf",
    "Link",
    "LogOut",
    "Maximize",
    "Minus",
    "Monitor",
    "Music",
    "Paintbrush",
    "Palette",
    "Pause",
    "Pin",
    "Pipette",
    "Play",
    "Plus",
    "Power",
    "Redo2",
    "RefreshCw",
    "Rocket",
    "RotateCcw",
    "Save",
    "Scale",
    "Search",
    "Settings",
    "ShieldCheck",
    "SlidersHorizontal",
    "Sparkles",
    "Square",
    "Star",
    "Sun",
    "Thermometer",
    "Timer",
    "Trash2",
    "TriangleAlert",
    "Undo2",
    "Unlink",
    "WandSparkles",
    "Wind",
    "X",
    "Zap",
]

LUCIDE = {"Battery", "BatteryCharging", "BatteryWarning", "Cpu", "CircuitBoard", "Fan"}
ALIASES = {
    "AlertTriangle": "triangle-exclamation-point",
    "Music": "eighth-notes",
    "Trash2": "trash",
    "TriangleAlert": "triangle-exclamation-point",
    "Unlink": "link-broken",
}


def fmt_num(val: float) -> str:
    if abs(val - round(val)) < 1e-6:
        return str(round(val))
    return f"{val:.4f}".rstrip("0").rstrip(".")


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

    rx = min(float(rx_attr or ry_attr or "0"), w / 2.0)
    ry = min(float(ry_attr or rx_attr or "0"), h / 2.0)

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


def geometry_data(svg: bytes) -> str:
    root = ET.fromstring(svg)
    if root.get("viewBox") != "0 0 24 24":
        raise ValueError("Expected a 24x24 icon")
    parts = []
    for element in root.iter():
        tag = element.tag.split("}")[-1]
        if (
            tag not in ("svg", "g", "path", "circle", "rect")
            or "transform" in element.attrib
            or element.get("fill", "none") != "none"
        ):
            raise ValueError(f"Unsupported element or styling on {tag}")
        if tag == "path":
            parts.append(normalize_leading_moveto(element.attrib["d"].strip()))
        elif tag == "rect":
            parts.append(rect_to_path(element))
        elif tag == "circle":
            parts.append(circle_to_path(element))
    if not parts:
        raise ValueError("Missing icon paths")
    return " ".join(parts)


def icon_svg(archive: tarfile.TarFile, key: str) -> bytes:
    name = ALIASES.get(key) or re.sub(r"(?<=[a-z])(?=[A-Z0-9])", "-", key).lower()
    if key in LUCIDE:
        return (REPO_ROOT / "tools" / "lucide-svg" / f"{name}.svg").read_bytes()
    stream = archive.extractfile(f"package/vadivam/svg/{name}.svg")
    if stream is None:
        raise ValueError(f"Missing SVG for {key}")
    with stream:
        return stream.read()


def generate(package: Path) -> None:
    if hashlib.sha256(package.read_bytes()).hexdigest() != PACKAGE_SHA256:
        raise ValueError("Expected the @icons-d2/svg 0.1.0 archive")
    lines = [
        '<?xml version="1.0" encoding="utf-8"?>',
        "<!-- Generated by tools/generate_lucide_icons.py. See THIRD_PARTY_NOTICES.md. -->",
        "<!-- Vadivam by Praveen Juge (MIT) and Lucide (ISC). Lucide.* keys stay stable. -->",
        '<ResourceDictionary xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"',
        '                    xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml">',
    ]
    with tarfile.open(package, "r:gz") as archive:
        for key in KEYS:
            data = geometry_data(icon_svg(archive, key))
            lines.append(f'  <Geometry x:Key="Lucide.{key}">{escape(data)}</Geometry>')
    lines.append("</ResourceDictionary>")
    WPF_OUT.write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\r\n")


if __name__ == "__main__":
    generate(Path(sys.argv[1]))
