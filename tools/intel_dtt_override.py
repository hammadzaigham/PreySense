"""Reversible Intel DTT epo.config / dtt.config override generator for DriverData.

Reads the signed DriverStore .config containers (16-byte <HHHHII header + LZMA-Alone
UTF-8 JSON segments with 32-bit FNV-1a seed-0 checksum), applies targeted transformations,
and writes valid .config overrides under DriverData\\Intel\\DTT\\configuration\\ without
modifying any DriverStore binaries.
"""

from __future__ import annotations

import argparse
import copy
import json
import lzma
import pathlib
import struct
import sys

MAGIC = 0xD07F
HEADER_VERSION = 0
FLAGS_LZMA_ALONE = 1
HEADER_SIZE = 16
HEADER_STRUCT = struct.Struct("<HHHHII")

EPO_POLICY_GUID = "64BA264E-AEDE-E244-8796-95E7D0584890"
CONFLICTING_EPO_SETTINGS = (
    "FrequencyCapAtom",
    "FrequencyCapCore",
    "EnergyPerfPreferenceAtom",
    "EnergyPerfPreferenceCore",
)

DEFAULT_DTT_DRIVERSTORE_GLOB = (
    r"C:\Windows\System32\DriverStore\FileRepository\dtt_sw.inf_amd64_*"
)
DEFAULT_DRIVERDATA_CONFIG_DIR = (
    r"C:\Windows\System32\drivers\DriverData\Intel\DTT\configuration"
)


def fnv1a_32_seed0(data: bytes) -> int:
    """32-bit FNV-1a checksum with initial seed 0, matching Dptf.dll (0x18020c860)."""
    h = 0
    for b in data:
        h ^= b
        h = (h * 0x01000193) & 0xFFFFFFFF
    return h


def decode_config_segments(raw: bytes) -> list[str]:
    """Decode all concatenated segments from a DTT .config container."""
    segments: list[str] = []
    pos = 0
    while pos < len(raw):
        if pos + HEADER_SIZE > len(raw):
            raise ValueError(f"Truncated segment header at offset 0x{pos:x}.")
        magic, ver, flags, hdr_len, expected_crc, comp_len = HEADER_STRUCT.unpack_from(raw, pos)
        if magic != MAGIC:
            raise ValueError(f"Invalid segment magic 0x{magic:04x} at offset 0x{pos:x}.")
        if ver != HEADER_VERSION or hdr_len < HEADER_SIZE:
            raise ValueError(f"Unsupported header version={ver}, hdr_len={hdr_len} at 0x{pos:x}.")
        end = pos + hdr_len + comp_len
        if end > len(raw):
            raise ValueError(f"Truncated segment payload at offset 0x{pos:x}.")
        payload = raw[pos + hdr_len : end]
        actual_crc = fnv1a_32_seed0(payload)
        if actual_crc != expected_crc:
            raise ValueError(
                f"Checksum mismatch at 0x{pos:x}: expected 0x{expected_crc:08x}, got 0x{actual_crc:08x}."
            )
        if flags & FLAGS_LZMA_ALONE:
            text = lzma.decompress(payload, format=lzma.FORMAT_ALONE).decode("utf-8")
        else:
            text = payload.decode("utf-8")
        segments.append(text)
        pos = end
    return segments


def encode_config_segments(segments: list[str]) -> bytes:
    """Encode JSON/text segments back into a DTT .config container."""
    out = bytearray()
    for seg in segments:
        raw_text = seg.encode("utf-8")
        compressed = lzma.compress(raw_text, format=lzma.FORMAT_ALONE)
        crc = fnv1a_32_seed0(compressed)
        out.extend(HEADER_STRUCT.pack(MAGIC, HEADER_VERSION, FLAGS_LZMA_ALONE, HEADER_SIZE, crc, len(compressed)))
        out.extend(compressed)
    return bytes(out)


def strip_epo_processor_settings(
    segments: list[str],
    *,
    strip_from_windows_os_settings: bool = False,
    target_cpu_ids: set[str] | None = None,
) -> list[str]:
    """Remove FrequencyCap* and EnergyPerfPreference* from epo.config segments.

    Preserves all unrelated segments, Core Parking (CPMinCoresAtom, CPMaxCoresAtom,
    SoftParkLatency, ParkingPolicy), Gears, CLMT, and SocGear settings.
    """
    updated: list[str] = []
    for idx, seg_text in enumerate(segments):
        obj = json.loads(seg_text)
        modified = False

        if idx == 0 and strip_from_windows_os_settings:
            settings = (
                obj.get("CommonConfiguration", {})
                .get("WindowsOsSettings", {})
                .get("Settings")
            )
            if isinstance(settings, dict):
                for key in CONFLICTING_EPO_SETTINGS:
                    if key in settings:
                        del settings[key]
                        modified = True
            elif isinstance(settings, list):
                filtered = [
                    item
                    for item in settings
                    if not (isinstance(item, dict) and item.get("Name") in CONFLICTING_EPO_SETTINGS)
                ]
                if len(filtered) != len(settings):
                    obj["CommonConfiguration"]["WindowsOsSettings"]["Settings"] = filtered
                    modified = True

        env_ids = set(obj.get("ApplicableEnvironment", {}).get("PlatformCpuIds", []) or [])
        should_edit_ppm = target_cpu_ids is None or bool(env_ids & target_cpu_ids)
        ppm = obj.get("Configuration", {}).get("PPMSettings")
        if should_edit_ppm and isinstance(ppm, dict):
            for source_key in ("AC", "DC"):
                packages = ppm.get(source_key)
                if not isinstance(packages, list):
                    continue
                for pkg_entry in packages:
                    if not isinstance(pkg_entry, dict):
                        continue
                    for _, pkg_body in pkg_entry.items():
                        if not isinstance(pkg_body, dict):
                            continue
                        for key in CONFLICTING_EPO_SETTINGS:
                            if key in pkg_body:
                                del pkg_body[key]
                                modified = True

        updated.append(json.dumps(obj, indent="\t") if modified else seg_text)
    return updated


def remove_epo_from_dtt_config(segments: list[str]) -> list[str]:
    """Remove EPO policy GUID from DefaultPolicies in dtt.config while preserving APO and others."""
    updated: list[str] = []
    for seg_text in segments:
        obj = json.loads(seg_text)
        default_policies = obj.get("Configuration", {}).get("DefaultPolicies")
        if isinstance(default_policies, list):
            filtered = [
                copy.deepcopy(entry)
                for entry in default_policies
                if not (
                    isinstance(entry, dict)
                    and any(
                        str(v).upper() == EPO_POLICY_GUID
                        or str(k).upper() == "EPO"
                        for k, v in entry.items()
                    )
                )
            ]
            if len(filtered) != len(default_policies):
                obj["Configuration"]["DefaultPolicies"] = filtered
                updated.append(json.dumps(obj, indent="\t"))
                continue
        updated.append(seg_text)
    return updated


def find_driverstore_config(filename: str) -> pathlib.Path:
    """Locate the active DriverStore dtt_sw.inf configuration file."""
    base = pathlib.Path(r"C:\Windows\System32\DriverStore\FileRepository")
    candidates = sorted(
        base.glob(f"dtt_sw.inf_amd64_*/configuration/{filename}"),
        key=lambda p: p.stat().st_mtime,
        reverse=True,
    )
    if not candidates:
        raise FileNotFoundError(f"Could not locate {filename} in DriverStore.")
    return candidates[0]


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Generate or remove reversible Intel DTT DriverData overrides.")
    parser.add_argument(
        "--mode",
        choices=("strip-epo-proc", "disable-epo", "restore"),
        required=True,
        help="strip-epo-proc: strip freq/EPP from epo.config; disable-epo: remove EPO from dtt.config; restore: delete overrides.",
    )
    parser.add_argument(
        "--strip-os-map",
        action="store_true",
        help="Also remove FrequencyCap*/EnergyPerfPreference* from Segment 0 WindowsOsSettings.",
    )
    parser.add_argument(
        "--cpu-id",
        action="append",
        default=None,
        help="Optional PlatformCpuId filter (e.g. 0xC066). Default: all matching segments.",
    )
    parser.add_argument(
        "--source-dir",
        type=pathlib.Path,
        default=None,
        help="Optional directory containing source epo.config / dtt.config (defaults to DriverStore).",
    )
    parser.add_argument(
        "--output-dir",
        type=pathlib.Path,
        default=pathlib.Path(DEFAULT_DRIVERDATA_CONFIG_DIR),
        help="Target DriverData configuration directory.",
    )
    args = parser.parse_args(argv)

    if args.mode == "restore":
        for name in ("epo.config", "dtt.config"):
            target = args.output_dir / name
            if target.exists():
                target.unlink()
                print(f"Removed {target}")
        return 0

    filename = "epo.config" if args.mode == "strip-epo-proc" else "dtt.config"
    src_path = (args.source_dir / filename) if args.source_dir else find_driverstore_config(filename)
    segments = decode_config_segments(src_path.read_bytes())

    if args.mode == "strip-epo-proc":
        cpu_ids = set(args.cpu_id) if args.cpu_id else None
        transformed = strip_epo_processor_settings(
            segments,
            strip_from_windows_os_settings=args.strip_os_map,
            target_cpu_ids=cpu_ids,
        )
    else:
        transformed = remove_epo_from_dtt_config(segments)

    encoded = encode_config_segments(transformed)
    # Round-trip verify before writing.
    verified = decode_config_segments(encoded)
    if len(verified) != len(segments):
        raise RuntimeError("Segment count mismatch after encoding.")

    args.output_dir.mkdir(parents=True, exist_ok=True)
    dst_path = args.output_dir / filename
    dst_path.write_bytes(encoded)
    print(f"Wrote {dst_path} ({len(encoded)} bytes, {len(verified)} segments verified)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
