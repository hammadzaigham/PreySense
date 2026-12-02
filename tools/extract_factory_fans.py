"""Offline decoder for verified Acer ZBJ-KQ and ZGRJ layouts.

Reads an Acer firmware package or extracted EC image. Never accesses hardware.
Unknown firmware layouts are rejected rather than interpreted as fan defaults.
"""
import argparse
import csv
import hashlib
import json
import mmap
import re
from pathlib import Path


MODES = ("Turbo", "Performance", "Balanced", "Quiet", "Eco")
TABLE_OFFSET = 0x10190
STAGES = 12
STRIDE = 11


COMPASS_EC_HASH = "266dca8621ac14f85efab40c01d38165237ae10f641f19df802d1510f9812c95"
COMPASS_CAPSULE_HASH = "5c1be17803e3c37e44d09701df9d41a215bb7d41c69ce0b2a6bd3b4788bd16c3"


def decode_compass(image, source_hash):
    base = 0 if source_hash == COMPASS_EC_HASH else 0x1E77B0
    ec = image[base:base + 0x27000]
    if hashlib.sha256(ec).hexdigest() != COMPASS_EC_HASH:
        raise ValueError("ZGRJ EC bytes do not match the verified factory reference.")
    profiles = []
    for fanm in range(5):
        offset = 0x1017C + fanm * 110
        stages = []
        for index in range(11):
            start = offset + index * 10
            raw = ec[start:start + 10]
            if len(raw) != 10 or raw[0] != index:
                raise ValueError(f"Invalid ZGRJ stage index at EC offset {start:#x}.")
            stages.append(dict(stage=index, transition_byte=raw[1],
                               threshold_bytes=raw[2:6].hex(),
                               cpu_target_word=int.from_bytes(raw[6:8], "big"),
                               gpu_target_word=int.from_bytes(raw[8:10], "big"),
                               raw_hex=raw.hex()))
        profiles.append(dict(mode=f"FANM {fanm}", ec_mode_code=fanm,
                             ec_image_offset=hex(offset), stages=stages))
    return dict(model="Predator PHN16-71", ec_version="1.05", ec_build="2023-04-25",
                source_sha256=source_hash, ec_payload_offset=hex(base),
                decoded_ec_prefix_sha256=COMPASS_EC_HASH,
                provenance="Verified bytes from the official BIOS V1.20 capsule.",
                semantics="FANM is the EC table index. WMI labels and thermal field semantics are unassigned.",
                profiles=profiles)


def decode(image: bytes | mmap.mmap) -> dict:
    source_hash = hashlib.sha256(image).hexdigest()
    if source_hash in (COMPASS_EC_HASH, COMPASS_CAPSULE_HASH):
        return decode_compass(image, source_hash)
    marker = b"ITE EC-V14.0    \x00QUANTA\x00"
    matches = []
    start = 0
    while (position := image.find(marker, start)) >= 0:
        base = position - 0x1000
        ec = image[base:base + 0x27000] if base >= 0 else b""
        if (ec.startswith(bytes.fromhex("0201000228002222"))
                and ec[0x1104B:0x11051] == bytes.fromhex("908190129594")
                and ec[0x11594:0x1159B] == bytes.fromhex("75f084ef127923")
                and b"ZBJ-KQ  $1.08 $2025/12/29$01$" in ec):
            matches.append((base, ec))
        start = position + len(marker)
    if len(matches) != 1:
        raise ValueError("Expected exactly one verified ZBJ-KQ EC 1.08 payload and table-loader signature.")
    base, ec = matches[0]
    profiles = []
    for variant in range(2):
        for mode_index, name in enumerate(MODES):
            offset = TABLE_OFFSET + (variant * 5 + mode_index) * STAGES * STRIDE
            stages = []
            for index in range(STAGES):
                raw = ec[offset + index * STRIDE:offset + (index + 1) * STRIDE]
                if len(raw) != STRIDE or raw[0] != index or raw[10] not in (0, 1):
                    raise ValueError(f"Invalid stage structure at EC offset {offset + index * STRIDE:#x}.")
                cpu_rpm = int.from_bytes(raw[6:8], "big")
                gpu_rpm = int.from_bytes(raw[8:10], "big")
                if max(raw[2:6]) > 127 or max(cpu_rpm, gpu_rpm) > 7000:
                    raise ValueError("Invalid temperature/RPM data; refusing unsupported layout.")
                stages.append(dict(stage=index, transition_counter_raw=raw[1],
                                   cpu_rise_c=raw[2], cpu_fall_c=raw[3],
                                   gpu_rise_c=raw[4], gpu_fall_c=raw[5],
                                   cpu_target_rpm=cpu_rpm, gpu_target_rpm=gpu_rpm,
                                   filter_flag_raw=raw[10], raw_hex=raw.hex()))
            profiles.append(dict(mode=name, ec_mode_code=mode_index, variant_bit=variant,
                                 ec_image_offset=hex(offset), stages=stages))
    return dict(model="Predator PHN16S-71", ec_version="1.08", ec_build="2025-12-29",
                source_sha256=source_hash,
                ec_payload_offset=hex(base), decoded_ec_prefix_sha256=hashlib.sha256(ec).hexdigest(),
                provenance="Offline firmware extraction; not a live private-EC-RAM capture.",
                variant_selection="EC XRAM 0x054E bit 0; 0 selects tables 0-4, 1 selects tables 5-9.",
                semantics="Each row is the current stage: rising thresholds advance to the next row; falling thresholds retreat. CPU/GPU conditions are coupled. 127 is retained as a firmware sentinel, not a recommended temperature.",
                profiles=profiles)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("firmware", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    with args.firmware.open("rb") as source, mmap.mmap(source.fileno(), 0, access=mmap.ACCESS_READ) as image:
        result = decode(image)
    args.output.mkdir(parents=True, exist_ok=True)
    (args.output / "factory-fan-tables.json").write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    columns = ["mode", "variant_bit", "stage", "cpu_rise_c", "cpu_fall_c", "gpu_rise_c",
               "gpu_fall_c", "cpu_target_rpm", "gpu_target_rpm", "transition_counter_raw",
               "filter_flag_raw", "raw_hex"]
    if result["model"] == "Predator PHN16-71":
        columns = ["mode", "stage", "transition_byte", "threshold_bytes",
                   "cpu_target_word", "gpu_target_word", "raw_hex"]
    with (args.output / "factory-fan-tables.csv").open("w", newline="", encoding="utf-8") as stream:
        writer = csv.DictWriter(stream, fieldnames=columns)
        writer.writeheader()
        for profile in result["profiles"]:
            for stage in profile["stages"]:
                row = dict(mode=profile["mode"], **stage)
                if "variant_bit" in profile:
                    row["variant_bit"] = profile["variant_bit"]
                writer.writerow(row)
    stage_count = sum(len(profile["stages"]) for profile in result["profiles"])
    print(f"Decoded {len(result['profiles'])} tables / {stage_count} stages from EC {result['ec_version']}.")


if __name__ == "__main__":
    main()
