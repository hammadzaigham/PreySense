"""Standalone loader for PreySense Probe hardware definitions (zero PreySense runtime dependency)."""

from __future__ import annotations

import json
from functools import lru_cache
from pathlib import Path
from typing import Any


@lru_cache(maxsize=1)
def load_probe_definitions() -> dict[str, Any]:
    path = Path(__file__).with_name("probe-definitions.json")
    return json.loads(path.read_text(encoding="utf-8"))


def parse_hex_int(value: str | int) -> int:
    return value if isinstance(value, int) else int(value, 16)
