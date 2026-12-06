"""Cross-language parity tests for standalone Probe definitions and HardwareDefinitions.json."""

from __future__ import annotations

import json
import unittest
from pathlib import Path

import analyze_ec_batch
from probe_definitions import load_probe_definitions, parse_hex_int


class SharedDefinitionsParityTests(unittest.TestCase):
    def test_probe_definitions_matches_canonical_core_json(self) -> None:
        research_dir = Path(__file__).resolve().parent
        core_json_path = research_dir.parent.parent / "PreySense.Core" / "Resources" / "HardwareDefinitions.json"
        probe_json_path = research_dir / "probe-definitions.json"
        self.assertTrue(core_json_path.is_file(), f"Missing canonical JSON: {core_json_path}")
        self.assertTrue(probe_json_path.is_file(), f"Missing probe JSON: {probe_json_path}")

        core_data = json.loads(core_json_path.read_text(encoding="utf-8"))
        probe_data = load_probe_definitions()
        self.assertEqual(core_data, probe_data)

    def test_analyze_ec_batch_quanta_registers_match_probe_definitions(self) -> None:
        defs = load_probe_definitions()
        xram = defs["registers"]["xram"]
        dptr_map = {name: addr for addr, name in analyze_ec_batch.QUANTA_DPTR_REGISTERS}

        expected_pairs = {
            "loaded_slot": xram["loadedSlot"],
            "efn1_cpu_pct": xram["efn1CpuPct"],
            "efn2_gpu_pct": xram["efn2GpuPct"],
            "esid_vgaf_edts": xram["variantSelector"],
            "fanm": xram["fanm"],
            "max_ovr_odst": xram["maxOverrideOdst"],
            "custom_flags_usbc": xram["customFlagsUsbc"],
            "actp": xram["actp"],
            "charger_staging": xram["chargerStaging"],
            "cached_mode": xram["cachedMode"],
            "eubc_inlet": xram["eubcInlet"],
        }
        for key, hex_addr in expected_pairs.items():
            self.assertEqual(parse_hex_int(hex_addr), dptr_map[key], f"Mismatch for {key}")

    def test_ec_families_and_pci_smbios_definitions_are_complete(self) -> None:
        defs = load_probe_definitions()
        self.assertEqual({"ZBJ-KQ", "Macan_ARX", "ZGRJ", "ZPC", "ZGRB-E"}, set(defs["ecFamilies"].keys()))
        self.assertEqual(0x8086, defs["pci"]["intelVendorId"])
        self.assertEqual("VEN_10DE", defs["pci"]["nvidiaVendorToken"])
        self.assertEqual(172, defs["smbiosAndLighting"]["smbiosType"])


if __name__ == "__main__":
    unittest.main()
