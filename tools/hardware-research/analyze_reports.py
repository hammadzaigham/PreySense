#!/usr/bin/env python3
"""Compare one or more PreySense-HardwareReport directories or ZIP archives.

Generates a structured Markdown and/or JSON compatibility matrix comparing:
- System models, BIOS & EC firmware versions, EC architectures, board IDs
- Factory fan tables, cooling variants, supported fan modes, CoolBoost, measured max RPM
- Acer WMI capabilities and query statuses
- ACPI table differences
- CPU/GPU tuning mechanisms, MUX/DDS, keyboard lighting, and PreySenseDriver status
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
import zipfile
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any


MAX_ZIP_ENTRIES = 256
MAX_ZIP_UNCOMPRESSED_BYTES = 50 * 1024 * 1024
MAX_FILE_BYTES = 10 * 1024 * 1024


@dataclass
class ReportData:
    source_name: str
    files: dict[str, bytes] = field(default_factory=dict)

    def read_json(self, *candidate_paths: str) -> Any:
        for candidate in candidate_paths:
            norm = candidate.replace("\\", "/").lstrip("/")
            if norm in self.files:
                try:
                    return json.loads(self.files[norm].decode("utf-8-sig"))
                except (UnicodeDecodeError, json.JSONDecodeError):
                    return None
        # Fallback suffix match
        for key, raw in self.files.items():
            for candidate in candidate_paths:
                norm = candidate.replace("\\", "/").lstrip("/")
                if key.endswith("/" + norm) or key == norm:
                    try:
                        return json.loads(raw.decode("utf-8-sig"))
                    except (UnicodeDecodeError, json.JSONDecodeError):
                        return None
        return None

    def find_json_matching(self, filename: str) -> list[tuple[str, Any]]:
        matches: list[tuple[str, Any]] = []
        for key, raw in sorted(self.files.items()):
            if key == filename or key.endswith("/" + filename):
                try:
                    matches.append((key, json.loads(raw.decode("utf-8-sig"))))
                except (UnicodeDecodeError, json.JSONDecodeError):
                    continue
        return matches

    def list_prefix(self, prefix: str) -> list[tuple[str, int]]:
        norm = prefix.replace("\\", "/").strip("/")
        results: list[tuple[str, int]] = []
        for key, raw in sorted(self.files.items()):
            if key.startswith(norm + "/") or ("/" + norm + "/") in key:
                results.append((key.split("/")[-1], len(raw)))
        return results


def is_analysis_member(name: str) -> bool:
    path = Path(name.replace("\\", "/"))
    return (
        path.suffix.lower() == ".json"
        or "acpi" in path.parts
        or ("firmware" in path.parts and path.suffix == ".bin" and "_ec_" in path.stem)
    )


def load_report(path: Path) -> ReportData:
    if not path.exists():
        raise FileNotFoundError(f"Report path not found: {path}")

    report = ReportData(source_name=path.name)
    if path.is_dir():
        for file_path in path.rglob("*"):
            if file_path.is_file():
                rel = file_path.relative_to(path).as_posix()
                if is_analysis_member(rel) and file_path.stat().st_size <= MAX_FILE_BYTES:
                    report.files[rel] = file_path.read_bytes()
        return report

    if path.is_file() and path.suffix.lower() == ".zip":
        with zipfile.ZipFile(path, "r") as zf:
            infos = [info for info in zf.infolist() if not info.is_dir()]
            if len(infos) > MAX_ZIP_ENTRIES:
                raise ValueError(f"Archive exceeds maximum entry limit ({len(infos)} > {MAX_ZIP_ENTRIES}).")
            total_uncompressed = sum(
                info.file_size for info in infos
                if info.file_size <= MAX_FILE_BYTES and is_analysis_member(info.filename)
            )
            if total_uncompressed > MAX_ZIP_UNCOMPRESSED_BYTES:
                raise ValueError(f"Archive exceeds maximum uncompressed size ({total_uncompressed} > {MAX_ZIP_UNCOMPRESSED_BYTES}).")
            names = [info.filename for info in infos]
            # Strip common single top-level directory if present
            top_prefixes = {n.split("/", 1)[0] for n in names if "/" in n}
            strip_prefix = ""
            if len(top_prefixes) == 1 and all("/" in n for n in names):
                strip_prefix = next(iter(top_prefixes)) + "/"
            for info in infos:
                rel = info.filename.replace("\\", "/")
                if rel.startswith("/") or ".." in Path(rel).parts:
                    continue
                if info.file_size > MAX_FILE_BYTES or not is_analysis_member(rel):
                    continue
                if strip_prefix and rel.startswith(strip_prefix):
                    rel = rel[len(strip_prefix):]
                raw = zf.read(info.filename)
                if len(raw) <= MAX_FILE_BYTES:
                    report.files[rel] = raw
        return report

    raise ValueError(f"Unsupported report input (expected directory or .zip): {path}")


def pick(obj: Any, *keys: str, default: Any = None) -> Any:
    """Safely navigate nested dicts with case-insensitive key fallback."""
    cur = obj
    for key in keys:
        if not isinstance(cur, dict):
            return default
        if key in cur:
            cur = cur[key]
            continue
        lower_map = {str(k).lower(): v for k, v in cur.items()}
        if key.lower() in lower_map:
            cur = lower_map[key.lower()]
        else:
            return default
    return cur if cur is not None else default


def first_non_empty(*values: Any, default: Any = None) -> Any:
    for val in values:
        if val is not None and val != "" and val != [] and val != {}:
            return val
    return default


def summarize_status_value(val: Any) -> str:
    if val is None:
        return "unknown"
    if isinstance(val, dict):
        status = first_non_empty(val.get("status"), val.get("Status"), val.get("state"), val.get("State"))
        if status is not None:
            return str(status)
        if "supported" in val:
            return "supported" if val["supported"] else "unsupported"
        return "present"
    if isinstance(val, bool):
        return "supported" if val else "unsupported"
    return str(val)


def capabilities_map(capabilities: Any) -> dict[str, str]:
    cap_list = pick(capabilities, "capabilities", default=[])
    result: dict[str, str] = {}
    if isinstance(cap_list, list):
        for item in cap_list:
            if isinstance(item, dict) and item.get("name"):
                result[str(item["name"]).lower()] = str(item.get("status", "unknown"))
    return result


def enforced_gpu_limits(gpu: Any) -> dict[int, float]:
    reading = pick(gpu, "nvidiaSmi", "enforcedPowerLimit", default={})
    if pick(reading, "status") != "queried":
        return {}
    rows = pick(reading, "data", default=[])
    # PowerShell may serialize a single GPU row as a scalar.
    if isinstance(rows, str):
        rows = [rows]
    if not isinstance(rows, list):
        return {}
    limits = {}
    for row in rows:
        match = re.fullmatch(r"\s*([0-9]{1,3})\s*,\s*([0-9]{1,5}(?:\.[0-9]{1,6})?)\s*", row) if isinstance(row, str) else None
        if match:
            limits[int(match[1])] = float(match[2])
    return limits


def compare_compass_fan_snapshots(
    reports: list[ReportData], summaries: list[dict[str, Any]]
) -> None:
    """Corroborate the indexed Compass records against supplied EC payloads."""
    payloads = {}
    for report in reports:
        for name, data in report.files.items():
            path = Path(name)
            if "firmware" in path.parts and path.suffix == ".bin" and "_ec_" in path.stem:
                payloads.setdefault(hashlib.sha256(data).hexdigest(), data)

    for report, summary in zip(reports, summaries, strict=True):
        if (
            str(summary["system"]["model"]).lower() not in {"predator phn16-71", "phn16-71"}
            or str(summary["system"]["motherboard"]).lower() not in {"compass_rtx", "rpl compass_rtx"}
            or summary["system"]["ec_version"] != "1.05"
        ):
            continue

        live = pick(report.read_json("fans.json"), "liveEcXram", default={})
        raw = pick(live, "raw0800Hex")
        if pick(live, "tableCoherent") is not True or not isinstance(raw, str) or len(raw) != 264:
            continue
        try:
            snapshot = bytes.fromhex(raw)
        except ValueError:
            continue
        if len(snapshot) != 132 or snapshot[1] != 0xFF or any(snapshot[110:]):
            continue
        if snapshot[:110:10] != bytes(range(11)):
            continue

        records = snapshot[:110]
        matches = []
        for digest, payload in payloads.items():
            offsets = []
            offset = payload.find(records)
            while offset >= 0:
                offsets.append(offset)
                offset = payload.find(records, offset + 1)
            if offsets:
                matches.append({
                    "payload_sha256": digest,
                    "offset": offsets[0],
                    "matching_offsets": offsets,
                    "unique_in_payload": len(offsets) == 1,
                })

        summary["cooling_and_fans"]["compass_live_snapshot"] = {
            "record_stride_bytes": 10,
            "record_count": 11,
            "reported_fanm_mode": pick(live, "xram0554Fanm"),
            "stable_wmi_mode": pick(live, "stableWmiMode"),
            "exact_ec_payload_matches": matches,
        }


def acpi_power_evidence(cpu: dict[str, Any]) -> dict[str, Any]:
    """Expose coherent raw observations, never qualify hardware or choose byte order."""
    capture = cpu.get("acpiEcMemory")
    if not isinstance(capture, dict):
        return {}
    mode = capture.get("stableWmiMode")
    if mode not in ("0x00", "0x01", "0x04", "0x05", "0x06"):
        return {}

    def coherent(first: str, second: str, flag: str, length: int) -> bytes | None:
        if capture.get(flag) is not True:
            return None
        def decode(key: str) -> bytes | None:
            raw = capture.get(key)
            if not isinstance(raw, str) or not re.fullmatch(r"[0-9a-fA-F]{2}(?:-[0-9a-fA-F]{2}){" + str(length - 1) + r"}", raw):
                return None
            return bytes.fromhex(raw.replace("-", " "))
        a, b = decode(first), decode(second)
        return a if a is not None and a == b else None

    evidence: dict[str, Any] = {}
    power = coherent("eramPl1Pl2Hex", "eramPl1Pl2SecondHex", "eramPowerCoherent", 4)
    if power is not None:
        evidence["eram_raw_hex"] = power.hex(" ").upper()
        evidence["eram_candidate_watts_at_1_8_w"] = {
            order: [int.from_bytes(power[i:i+2], order) / 8 for i in (0, 2)]
            for order in ("big", "little")
        }
    profiles = coherent("erm4Hex", "erm4SecondHex", "erm4Coherent", 256)
    if profiles is not None and profiles.startswith(b"Predator"):
        evidence["erm4_candidate_records"] = {
            name: profiles[offset:offset+7].hex(" ").upper()
            for name, offset in (("Quiet", 0xA0), ("Balanced", 0xA8),
                                 ("Performance", 0xB0), ("Turbo", 0xB8), ("Eco", 0xC0))
        }
    return {"stable_wmi_mode": mode, "status": "unverified", **evidence} if evidence else {}


def extract_report_summary(report: ReportData) -> dict[str, Any]:
    hardware = report.read_json("hardware.json") or {}
    capabilities = report.read_json("capabilities.json") or {}
    cap_map = capabilities_map(capabilities)
    acer_wmi = report.read_json("acer-wmi.json") or {}
    fans = report.read_json("fans.json") or {}
    cpu = report.read_json("cpu.json") or {}
    gpu = report.read_json("gpu.json") or {}
    display = report.read_json("display.json") or {}
    fw_manifest = report.read_json("firmware/firmware-manifest.json", "firmware-manifest.json") or {}
    fan_table_matches = report.find_json_matching("factory-fan-tables.json")

    # System & Firmware
    model = first_non_empty(
        pick(hardware, "system", "computerSystem", "model"),
        pick(hardware, "system", "model"),
        pick(hardware, "System", "Model"),
        pick(fw_manifest, "system_reference", "model"),
        report.source_name,
    )
    motherboard = first_non_empty(
        pick(hardware, "system", "baseboard", "product"),
        pick(hardware, "system", "motherboard"),
        pick(hardware, "system", "baseboard"),
        pick(hardware, "Baseboard", "Product"),
    )
    bios_version = first_non_empty(
        pick(hardware, "system", "bios", "smbiosBiosVersion"),
        pick(hardware, "bios", "version"),
        pick(hardware, "system", "bios_version"),
        pick(hardware, "BIOS", "Version"),
        pick(fw_manifest, "system_reference", "bios_version"),
    )
    ec_version = first_non_empty(
        pick(hardware, "system", "ecVersion"),
        pick(hardware, "bios", "ec_version"),
        pick(hardware, "system", "ec_version"),
        pick(hardware, "EC", "Version"),
        pick(fw_manifest, "system_reference", "ec_version"),
    )

    # Firmware manifest EC payload details
    fw_images = pick(fw_manifest, "firmware_images", default=[]) or []
    ec_architectures: list[str] = []
    board_ids: list[str] = []
    ec_payload_hashes: list[str] = []
    ec_ver_strings: list[str] = []
    for img in fw_images:
        if not isinstance(img, dict):
            continue
        arch = img.get("ec_architecture")
        if arch and arch != "Unknown" and arch not in ec_architectures:
            ec_architectures.append(str(arch))
        for bid in img.get("board_ids") or []:
            if bid not in board_ids:
                board_ids.append(str(bid))
        for ver in img.get("ec_version_strings") or []:
            if ver not in ec_ver_strings:
                ec_ver_strings.append(str(ver))
        for payload in img.get("extracted_ec_payloads") or []:
            if isinstance(payload, dict) and payload.get("payload_sha256"):
                ec_payload_hashes.append(str(payload["payload_sha256"])[:12])

    # Fans & Cooling
    fan_modes = first_non_empty(
        pick(fans, "supportedFanModes"),
        pick(fans, "supported_modes"),
        pick(fans, "SupportedModes"),
        pick(capabilities, "fans", "supported_modes"),
        default=[],
    )
    coolboost = first_non_empty(
        pick(fans, "coolboost"),
        pick(fans, "CoolBoost"),
        pick(capabilities, "fans", "coolboost"),
    )
    native_fan_table = first_non_empty(
        pick(fans, "native_fan_table"),
        pick(fans, "NativeFanTable"),
        pick(capabilities, "fans", "native_fan_table"),
    )
    measured_max_cpu = first_non_empty(
        pick(fans, "maxFanMeasurement", "peakCpuRpm"),
        pick(fans, "measured_max", "cpu_rpm"),
        pick(fans, "MeasuredMax", "CpuRpm"),
        pick(fans, "measured_max_cpu_rpm"),
    )
    measured_max_gpu = first_non_empty(
        pick(fans, "maxFanMeasurement", "peakGpuRpm"),
        pick(fans, "measured_max", "gpu_rpm"),
        pick(fans, "MeasuredMax", "GpuRpm"),
        pick(fans, "measured_max_gpu_rpm"),
    )

    cooling_variants: list[str] = []
    decoded_fan_profiles = 0
    for _, ft in fan_table_matches:
        if isinstance(ft, dict):
            profiles = ft.get("profiles") or []
            decoded_fan_profiles += len(profiles)
            variants = sorted({str(p.get("variant_bit")) for p in profiles if isinstance(p, dict) and "variant_bit" in p})
            cooling_variants.extend(variants)

    # WMI & Capabilities
    wmi_classes = first_non_empty(
        pick(acer_wmi, "discoveredClasses"),
        pick(acer_wmi, "classes"),
        pick(acer_wmi, "Classes"),
        default=[],
    )
    wmi_class_names: list[str] = []
    if isinstance(wmi_classes, list):
        for item in wmi_classes:
            if isinstance(item, dict):
                name = first_non_empty(pick(item, "name"), pick(item, "className"), pick(item, "class_name"))
                if name:
                    wmi_class_names.append(str(name))
            elif isinstance(item, str):
                wmi_class_names.append(item)
    elif isinstance(wmi_classes, dict):
        wmi_class_names = [str(k) for k in wmi_classes.keys()]

    # Tuning mechanisms
    cpu_tuning = first_non_empty(
        cap_map.get("cpupowerlimitsmchbar"),
        cap_map.get("cpumchbarandpower"),
        cap_map.get("cpupowerlimits"),
        pick(cpu, "tuning_interfaces"),
        pick(cpu, "power_limits"),
        pick(capabilities, "cpu_power_limits"),
    )
    gpu_tuning = first_non_empty(
        cap_map.get("gpupoweranddynamicboost"),
        cap_map.get("gpupowerandvbios"),
        cap_map.get("gpupowerlimits"),
        pick(gpu, "tuning"),
        pick(gpu, "power_limits"),
        pick(capabilities, "gpu_power_limits"),
    )
    mux_dds = first_non_empty(
        cap_map.get("gpumuxdds"),
        cap_map.get("gpumuxanddds"),
        pick(gpu, "muxDds"),
        pick(gpu, "mux_dds"),
        pick(gpu, "dds"),
        pick(capabilities, "gpu_mux_dds"),
    )
    driver_status = first_non_empty(
        cap_map.get("preysensedriver"),
        pick(capabilities, "preysense_driver"),
        pick(capabilities, "PreySenseDriver"),
        pick(hardware, "preysense_driver"),
    )
    keyboard_rgb = first_non_empty(
        cap_map.get("keyboardlighting"),
        pick(capabilities, "keyboard_lighting"),
        pick(capabilities, "lighting"),
        pick(hardware, "keyboard_lighting"),
    )
    refresh_rates = first_non_empty(
        pick(display, "refresh_rates"),
        pick(display, "RefreshRates"),
    )

    # ACPI tables
    acpi_files = report.list_prefix("acpi")
    acpi_index = report.read_json("acpi/acpi-index.json", "acpi/acpi-summary.json", "acpi/tables.json")
    acpi_tables: dict[str, int] = {}
    if isinstance(acpi_index, list):
        for entry in acpi_index:
            if isinstance(entry, dict):
                sig = first_non_empty(entry.get("signature"), entry.get("file"))
                length = entry.get("length")
                if sig and isinstance(length, (int, float)):
                    acpi_tables[str(sig)] = int(length)
    elif isinstance(acpi_index, dict):
        for k, v in acpi_index.items():
            if isinstance(v, (int, float)):
                acpi_tables[str(k)] = int(v)
    if not acpi_tables:
        for fname, size in acpi_files:
            if fname.lower().endswith((".bin", ".dat", ".aml")):
                acpi_tables[fname] = size

    return {
        "source": report.source_name,
        "system": {
            "model": model,
            "motherboard": motherboard,
            "bios_version": bios_version,
            "ec_version": ec_version,
        },
        "firmware": {
            "local_images_found": pick(fw_manifest, "local_images_found", default=len(fw_images)),
            "ec_architectures": ec_architectures,
            "board_ids": board_ids,
            "ec_version_strings": ec_ver_strings,
            "ec_payload_sha256_prefixes": ec_payload_hashes,
        },
        "cooling_and_fans": {
            "supported_modes": fan_modes,
            "coolboost": summarize_status_value(coolboost),
            "native_fan_table": summarize_status_value(native_fan_table),
            "decoded_factory_profiles": decoded_fan_profiles,
            "cooling_variants": sorted(set(cooling_variants)),
            "measured_max_cpu_rpm": measured_max_cpu,
            "measured_max_gpu_rpm": measured_max_gpu,
        },
        "wmi_and_tuning": {
            "acer_wmi_classes": sorted(set(wmi_class_names)),
            "cpu_tuning": summarize_status_value(cpu_tuning),
            "acpi_power_evidence": acpi_power_evidence(cpu),
            "gpu_tuning": summarize_status_value(gpu_tuning),
            "gpu_enforced_limits_watts": enforced_gpu_limits(gpu),
            "mux_dds": summarize_status_value(mux_dds),
            "keyboard_rgb": summarize_status_value(keyboard_rgb),
            "preysense_driver": summarize_status_value(driver_status),
            "display_refresh_rates": refresh_rates,
        },
        "acpi": {
            "table_count": len(acpi_tables),
            "tables": acpi_tables,
        },
    }


def fmt_cell(val: Any) -> str:
    if val is None or val == "" or val == []:
        return "—"
    if isinstance(val, list):
        return ", ".join(str(x) for x in val)
    return str(val).replace("|", "\\|")


def render_markdown(summaries: list[dict[str, Any]]) -> str:
    lines: list[str] = []
    lines.append("# PreySense Hardware Compatibility Matrix")
    lines.append("")
    lines.append(f"Reports analyzed: **{len(summaries)}**")
    lines.append("")

    # 1. System & Firmware
    lines.append("## 1. System & EC Firmware")
    lines.append("")
    lines.append("| Report | Model | Motherboard | BIOS | EC Version | EC Arch | Board ID | EC SHA-256 (prefix) |")
    lines.append("| --- | --- | --- | --- | --- | --- | --- | --- |")
    for s in summaries:
        sys_info = s["system"]
        fw = s["firmware"]
        lines.append(
            "| {src} | {model} | {mb} | {bios} | {ec} | {arch} | {bid} | {sha} |".format(
                src=fmt_cell(s["source"]),
                model=fmt_cell(sys_info["model"]),
                mb=fmt_cell(sys_info["motherboard"]),
                bios=fmt_cell(sys_info["bios_version"]),
                ec=fmt_cell(first_non_empty(sys_info["ec_version"], fw["ec_version_strings"])),
                arch=fmt_cell(fw["ec_architectures"]),
                bid=fmt_cell(fw["board_ids"]),
                sha=fmt_cell(fw["ec_payload_sha256_prefixes"]),
            )
        )
    lines.append("")

    # 2. Cooling & Fan Capabilities
    lines.append("## 2. Cooling Variants & Fan Capabilities")
    lines.append("")
    lines.append("| Report | Model | Supported Modes | CoolBoost | Native Fan Table | Factory Profiles | Variants | Max CPU RPM | Max GPU RPM |")
    lines.append("| --- | --- | --- | --- | --- | --- | --- | --- | --- |")
    for s in summaries:
        cf = s["cooling_and_fans"]
        lines.append(
            "| {src} | {model} | {modes} | {cb} | {nft} | {fp} | {var} | {cpu_rpm} | {gpu_rpm} |".format(
                src=fmt_cell(s["source"]),
                model=fmt_cell(s["system"]["model"]),
                modes=fmt_cell(cf["supported_modes"]),
                cb=fmt_cell(cf["coolboost"]),
                nft=fmt_cell(cf["native_fan_table"]),
                fp=fmt_cell(cf["decoded_factory_profiles"] if cf["decoded_factory_profiles"] else None),
                var=fmt_cell(cf["cooling_variants"]),
                cpu_rpm=fmt_cell(cf["measured_max_cpu_rpm"]),
                gpu_rpm=fmt_cell(cf["measured_max_gpu_rpm"]),
            )
        )
    lines.append("")

    # 3. WMI & Tuning Mechanisms
    lines.append("## 3. WMI Capabilities & Tuning Mechanisms")
    lines.append("")
    lines.append("| Report | Model | Acer WMI Classes | CPU Tuning | GPU Tuning | GPU Enforced Limit | MUX / DDS | Keyboard RGB | PreySenseDriver |")
    lines.append("| --- | --- | --- | --- | --- | --- | --- | --- | --- |")
    for s in summaries:
        wt = s["wmi_and_tuning"]
        lines.append(
            "| {src} | {model} | {wmi} | {cpu} | {gpu} | {enforced} | {mux} | {rgb} | {drv} |".format(
                src=fmt_cell(s["source"]),
                model=fmt_cell(s["system"]["model"]),
                wmi=fmt_cell(wt["acer_wmi_classes"]),
                cpu=fmt_cell(wt["cpu_tuning"]),
                gpu=fmt_cell(wt["gpu_tuning"]),
                enforced=fmt_cell([
                    f"GPU {index}: {watts:g} W"
                    for index, watts in sorted(wt["gpu_enforced_limits_watts"].items())
                ]),
                mux=fmt_cell(wt["mux_dds"]),
                rgb=fmt_cell(wt["keyboard_rgb"]),
                drv=fmt_cell(wt["preysense_driver"]),
            )
        )
    lines.append("")

    # 4. ACPI Differences
    lines.append("## 4. ACPI Table Comparison")
    lines.append("")
    all_tables = sorted({tbl for s in summaries for tbl in s["acpi"]["tables"].keys()})
    if not all_tables:
        lines.append("No ACPI table payloads or summaries were present in the supplied reports.")
    else:
        header = "| ACPI Table | " + " | ".join(fmt_cell(s["system"]["model"]) for s in summaries) + " |"
        sep = "| --- | " + " | ".join("---" for _ in summaries) + " |"
        lines.append(header)
        lines.append(sep)
        for tbl in all_tables:
            row_cells = []
            for s in summaries:
                size = s["acpi"]["tables"].get(tbl)
                row_cells.append(f"{size} B" if size is not None else "—")
            lines.append(f"| `{tbl}` | " + " | ".join(row_cells) + " |")
    lines.append("")
    return "\n".join(lines)


def compass_mode_evidence(summaries: list[dict[str, Any]]) -> dict[str, list[int]]:
    """Summarize observed slots, retaining conflicting captures for review."""
    modes = {mode: set() for mode in ("0x00", "0x01", "0x04", "0x05", "0x06")}
    for summary in summaries:
        snapshot = summary["cooling_and_fans"].get("compass_live_snapshot", {})
        mode = snapshot.get("stable_wmi_mode")
        raw_selector = snapshot.get("reported_fanm_mode")
        if (isinstance(mode, str) and mode in modes
                and type(raw_selector) is int and 0 <= raw_selector <= 255):
            modes[mode].add(min(raw_selector & 0x0F, 4))
    return {mode: sorted(slots) for mode, slots in modes.items()}


def build_json_matrix(summaries: list[dict[str, Any]]) -> dict[str, Any]:
    all_tables = sorted({tbl for s in summaries for tbl in s["acpi"]["tables"].keys()})
    common_tables = [
        tbl for tbl in all_tables if all(tbl in s["acpi"]["tables"] for s in summaries)
    ]
    return {
        "schema_version": "1.0",
        "report_count": len(summaries),
        "reports": summaries,
        "compass_observed_fanm_slots_by_wmi_mode": compass_mode_evidence(summaries),
        "acpi_comparison": {
            "all_tables": all_tables,
            "common_tables": common_tables,
        },
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Analyze and compare one or more PreySense-HardwareReport directories or ZIP archives."
    )
    parser.add_argument(
        "reports",
        nargs="+",
        type=Path,
        help="One or more PreySense-HardwareReport directories or .zip archives.",
    )
    parser.add_argument(
        "--markdown",
        "-m",
        type=Path,
        default=None,
        help="Optional output path for the Markdown compatibility matrix.",
    )
    parser.add_argument(
        "--json",
        "-j",
        type=Path,
        default=None,
        help="Optional output path for the JSON compatibility matrix.",
    )
    args = parser.parse_args(argv)

    reports = [load_report(path) for path in args.reports]
    summaries = [extract_report_summary(report) for report in reports]
    compare_compass_fan_snapshots(reports, summaries)

    markdown_text = render_markdown(summaries)
    json_payload = build_json_matrix(summaries)

    if args.markdown is not None:
        args.markdown.parent.mkdir(parents=True, exist_ok=True)
        args.markdown.write_text(markdown_text, encoding="utf-8")

    if args.json is not None:
        args.json.parent.mkdir(parents=True, exist_ok=True)
        args.json.write_text(json.dumps(json_payload, indent=2) + "\n", encoding="utf-8")

    if args.markdown is None and args.json is None:
        print(markdown_text)
    else:
        print(f"Analyzed {len(summaries)} hardware report(s).")
        if args.markdown is not None:
            print(f"Markdown matrix written to: {args.markdown}")
        if args.json is not None:
            print(f"JSON matrix written to: {args.json}")

    return 0


if __name__ == "__main__":
    sys.exit(main())
