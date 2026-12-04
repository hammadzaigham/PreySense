"""Batch EC payload extractor, SHA-256 deduplicator, and layout/register analyzer.

Reads offline Acer BIOS/EC capsules (.fd/.bin) without executing installers or
touching hardware. Supports Quanta ITE EC-V (ZBJ-KQ, ZPC, ZGRJ, legacy Covini),
Compal 8051 ($_IFLASH_EC_IMG_), and ENE Haru 8051 ($_IFLASH_EC_IMG_).
"""

from __future__ import annotations

import argparse
import csv
import hashlib
import json
import re
import struct
from collections import Counter
from pathlib import Path

MODES = ("Turbo", "Performance", "Balanced", "Quiet", "Eco")

QUANTA_DPTR_REGISTERS: tuple[tuple[int, str], ...] = (
    (0x016F, "loaded_slot"),
    (0x0549, "efn1_cpu_pct"),
    (0x054A, "efn2_gpu_pct"),
    (0x054E, "esid_vgaf_edts"),
    (0x0554, "fanm"),
    (0x0558, "ctmp"),
    (0x0559, "gtmp"),
    (0x055C, "cpuf"),
    (0x056A, "gpuf"),
    (0x0563, "max_ovr_odst"),
    (0x0564, "custom_flags_usbc"),
    (0x056D, "actp"),
    (0x05DE, "charger_staging"),
    (0x0A07, "odm_0a07"),
    (0x0AF0, "cached_mode"),
    (0x0B4D, "eubc_inlet"),
)

COMPAL_DPTR_REGISTERS: tuple[tuple[int, str], ...] = (
    (0x1028, "compal_lpc_1028"),
    (0x102B, "compal_ec_102b"),
    (0x102D, "compal_ec_102d"),
    (0x1427, "compal_fan_1427"),
    (0x1429, "compal_fan_1429"),
    (0xF201, "compal_xram_f201"),
    (0xF63C, "compal_xram_f63c"),
    (0xF6C1, "ene_xram_f6c1"),
)


def extract_ec_payload(image: bytes) -> dict | None:
    """Extract an embedded EC payload from a BIOS capsule or raw EC image."""
    iflash = image.find(b"$_IFLASH_EC_IMG_")
    if iflash >= 0 and iflash + 24 <= len(image):
        total_size, img_size = struct.unpack("<II", image[iflash + 16 : iflash + 24])
        payload = image[iflash + 24 : iflash + 24 + img_size]
        family = "ENE-Haru-8051" if b"ENE Haru" in payload else "Compal-8051"
        return {
            "container": "$_IFLASH_EC_IMG_",
            "family": family,
            "offset": iflash + 24,
            "declared_total_size": total_size,
            "declared_image_size": img_size,
            "payload": payload,
        }

    ite = image.find(b"ITE EC-V")
    if ite >= 0:
        base = ite - 0x1000
        if base >= 0 and image[base : base + 16] == b"\xff" * 16:
            # Legacy Covini capsules place reset vectors 0x50 bytes before ITE EC-V.
            alt = ite - 0x50
            if alt >= 0 and image[alt : alt + 1] == b"\x02":
                base = alt
        if base >= 0:
            size = min(159744, len(image) - base)
            return {
                "container": "ITE-EC-V",
                "family": "Quanta-ITE-IT5570",
                "offset": base,
                "declared_total_size": size,
                "declared_image_size": size,
                "payload": image[base : base + size],
            }
    return None


def count_8051_dptrs(ec: bytes, registers: tuple[tuple[int, str], ...]) -> dict[str, int]:
    """Count 8051 MOV DPTR, #imm16 (0x90 HI LO) occurrences for known XRAM registers."""
    counts: dict[str, int] = {}
    for addr, name in registers:
        pat = bytes([0x90, (addr >> 8) & 0xFF, addr & 0xFF])
        counts[f"0x{addr:04x}_{name}"] = ec.count(pat)
    return counts


def decode_quanta_11byte_tables(ec: bytes, table_offset: int, stages_per_table: int, model: str, ec_version: str) -> dict:
    """Decode 10 contiguous 11-byte-stride Quanta fan tables (ZBJ-KQ 12x11 or ZPC 11x11)."""
    profiles = []
    for variant in range(2):
        for mode_index, name in enumerate(MODES):
            offset = table_offset + (variant * 5 + mode_index) * stages_per_table * 11
            stages = []
            for index in range(stages_per_table):
                raw = ec[offset + index * 11 : offset + (index + 1) * 11]
                if len(raw) != 11 or raw[0] != index or raw[10] not in (0, 1):
                    raise ValueError(f"Invalid 11-byte stage at {offset + index * 11:#x}")
                cpu_rpm = int.from_bytes(raw[6:8], "big")
                gpu_rpm = int.from_bytes(raw[8:10], "big")
                if max(raw[2:6]) > 127 or max(cpu_rpm, gpu_rpm) > 7000:
                    raise ValueError(f"Out-of-range threshold/RPM at {offset + index * 11:#x}")
                stages.append(
                    {
                        "stage": index,
                        "transition_counter_raw": raw[1],
                        "cpu_rise_c": raw[2],
                        "cpu_fall_c": raw[3],
                        "gpu_rise_c": raw[4],
                        "gpu_fall_c": raw[5],
                        "cpu_target_rpm": cpu_rpm,
                        "gpu_target_rpm": gpu_rpm,
                        "filter_flag_raw": raw[10],
                        "raw_hex": raw.hex(),
                    }
                )
            profiles.append(
                {
                    "mode": name,
                    "ec_mode_code": mode_index,
                    "variant_bit": variant,
                    "ec_image_offset": hex(offset),
                    "stages": stages,
                }
            )
    return {
        "model": model,
        "ec_version": ec_version,
        "layout": f"{stages_per_table}x11",
        "ec_sha256": hashlib.sha256(ec).hexdigest(),
        "profiles": profiles,
    }


def decode_quanta_zgrj_tables(ec: bytes, model: str = "Predator PHN16-71", ec_version: str = "1.05") -> dict:
    """Decode 5 contiguous 11x10-byte ZGRJ fan tables starting at 0x1017C."""
    profiles = []
    for fanm in range(5):
        offset = 0x1017C + fanm * 110
        stages = []
        for index in range(11):
            raw = ec[offset + index * 10 : offset + (index + 1) * 10]
            if len(raw) != 10 or raw[0] != index:
                raise ValueError(f"Invalid ZGRJ stage at {offset + index * 10:#x}")
            stages.append(
                {
                    "stage": index,
                    "transition_byte": raw[1],
                    "threshold_bytes": raw[2:6].hex(),
                    "cpu_target_rpm": int.from_bytes(raw[6:8], "big"),
                    "gpu_target_rpm": int.from_bytes(raw[8:10], "big"),
                    "raw_hex": raw.hex(),
                }
            )
        profiles.append(
            {
                "mode": f"FANM {fanm}",
                "ec_mode_code": fanm,
                "ec_image_offset": hex(offset),
                "stages": stages,
            }
        )
    return {
        "model": model,
        "ec_version": ec_version,
        "layout": "11x10",
        "ec_sha256": hashlib.sha256(ec).hexdigest(),
        "profiles": profiles,
    }


def try_decode_known_tables(ec: bytes) -> dict | None:
    """Detect and decode verified Quanta fan-table layouts from an EC payload."""
    if b"ZBJ-KQ  $1.08" in ec:
        return decode_quanta_11byte_tables(ec, 0x10190, 12, "Predator PHN16S-71", "1.08")
    if b"ZPC     $1.05" in ec:
        return decode_quanta_11byte_tables(ec, 0x10148, 11, "Predator PH16-73", "1.05")
    if b"ZGRJ    $1.05" in ec:
        return decode_quanta_zgrj_tables(ec, "Predator PHN16-71", "1.05")
    return None


def write_decoded_table_files(decoded: dict, out_dir: Path, slug: str) -> None:
    """Write JSON and CSV decoded fan-table artifacts without raw binaries."""
    out_dir.mkdir(parents=True, exist_ok=True)
    (out_dir / f"{slug}.json").write_text(json.dumps(decoded, indent=2) + "\n", encoding="utf-8")
    if decoded["layout"] == "11x10":
        columns = ["mode", "stage", "transition_byte", "threshold_bytes", "cpu_target_rpm", "gpu_target_rpm", "raw_hex"]
    else:
        columns = [
            "mode",
            "variant_bit",
            "stage",
            "cpu_rise_c",
            "cpu_fall_c",
            "gpu_rise_c",
            "gpu_fall_c",
            "cpu_target_rpm",
            "gpu_target_rpm",
            "transition_counter_raw",
            "filter_flag_raw",
            "raw_hex",
        ]
    with (out_dir / f"{slug}.csv").open("w", newline="", encoding="utf-8") as stream:
        writer = csv.DictWriter(stream, fieldnames=columns)
        writer.writeheader()
        for profile in decoded["profiles"]:
            for stage in profile["stages"]:
                row = {"mode": profile["mode"], **stage}
                if "variant_bit" in profile:
                    row["variant_bit"] = profile["variant_bit"]
                writer.writerow(row)


def analyze_paths(inputs: list[tuple[str, Path]], decoded_dir: Path | None = None) -> dict:
    """Extract, deduplicate by SHA-256, and summarize EC payloads across input capsules."""
    unique: dict[str, dict] = {}
    for label, path in inputs:
        extracted = extract_ec_payload(path.read_bytes())
        if extracted is None:
            continue
        ec = extracted["payload"]
        digest = hashlib.sha256(ec).hexdigest()
        entry = unique.get(digest)
        if entry is None:
            markers = [
                m.decode("ascii", "ignore")
                for m in re.findall(rb"(?:ZBJ-KQ|ZPC|ZGRJ|JH63T|JH83T|JH6FH|GH53G|GH73G|GH57G|ENE Haru|Acer Covini)[^\x00]{0,24}", ec)
            ]
            decoded = try_decode_known_tables(ec)
            if decoded is not None and decoded_dir is not None:
                slug = f"{label.lower().replace(' ', '-')}-{decoded['ec_version']}"
                write_decoded_table_files(decoded, decoded_dir, slug)
            entry = {
                "ec_sha256": digest,
                "family": extracted["family"],
                "container": extracted["container"],
                "size_bytes": len(ec),
                "head_hex": ec[:16].hex(),
                "markers": sorted(set(markers))[:6],
                "decoded_layout": decoded["layout"] if decoded else None,
                "quanta_dptr_counts": count_8051_dptrs(ec, QUANTA_DPTR_REGISTERS) if extracted["family"] == "Quanta-ITE-IT5570" else {},
                "compal_dptr_counts": count_8051_dptrs(ec, COMPAL_DPTR_REGISTERS) if extracted["family"] != "Quanta-ITE-IT5570" else {},
                "sources": [],
            }
            unique[digest] = entry
        entry["sources"].append({"label": label, "file": path.name, "offset": hex(extracted["offset"])})
    return {
        "total_inputs": len(inputs),
        "unique_ec_count": len(unique),
        "ec_images": list(unique.values()),
    }


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--decoded-dir", type=Path, default=None)
    parser.add_argument("--summary-out", type=Path, default=None)
    parser.add_argument("items", nargs="+", help="Pairs of label=path")
    args = parser.parse_args()
    inputs = []
    for item in args.items:
        label, path_str = item.split("=", 1)
        inputs.append((label, Path(path_str)))
    report = analyze_paths(inputs, args.decoded_dir)
    text = json.dumps(report, indent=2) + "\n"
    if args.summary_out:
        args.summary_out.parent.mkdir(parents=True, exist_ok=True)
        args.summary_out.write_text(text, encoding="utf-8")
    print(f"Analyzed {report['total_inputs']} inputs -> {report['unique_ec_count']} unique EC images.")


if __name__ == "__main__":
    main()
