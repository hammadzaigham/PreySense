import copy
import json
import tempfile
import unittest
from analyze_reports import compass_mode_evidence, acpi_power_evidence
from pathlib import Path
from zipfile import ZipFile

from analyze_reports import ReportData, compare_compass_fan_snapshots, enforced_gpu_limits, extract_report_summary, load_report


class ReportCompatibilityTests(unittest.TestCase):
    def test_acpi_power_evidence_preserves_coherent_candidates_without_qualifying(self):
        profiles = bytearray([255] * 256)
        profiles[:8] = b"Predator"
        profiles[0xA8:0xAF] = bytes.fromhex("23 32 1c 50 0f 00 23")
        hex_dump = profiles.hex("-")
        capture = {
            "stableWmiMode": "0x01", "eramPowerCoherent": True,
            "eramPl1Pl2Hex": "30-02-80-02", "eramPl1Pl2SecondHex": "30-02-80-02",
            "erm4Coherent": True, "erm4Hex": hex_dump, "erm4SecondHex": hex_dump,
        }
        evidence = acpi_power_evidence({"acpiEcMemory": capture})
        self.assertEqual(evidence["status"], "unverified")
        self.assertEqual(evidence["eram_candidate_watts_at_1_8_w"],
                         {"big": [1536.25, 4096.25], "little": [70.0, 80.0]})
        self.assertEqual(evidence["erm4_candidate_records"]["Balanced"], "23 32 1C 50 0F 00 23")
        for changed in ({"eramPowerCoherent": False}, {"eramPl1Pl2SecondHex": "00-00-00-00"}):
            self.assertNotIn("eram_raw_hex", acpi_power_evidence({"acpiEcMemory": capture | changed}))
        for changed in ({"erm4Coherent": False}, {"erm4Hex": "<REDACTED_MAC>"},
                        {"erm4SecondHex": "FF-" * 255 + "FF"}):
            self.assertNotIn("erm4_candidate_records", acpi_power_evidence({"acpiEcMemory": capture | changed}))
        self.assertEqual(acpi_power_evidence({"acpiEcMemory": capture | {"stableWmiMode": None}}), {})
        report = ReportData("fixture", {"cpu.json": json.dumps({"acpiEcMemory": capture}).encode()})
        self.assertEqual(extract_report_summary(report)["wmi_and_tuning"]["acpi_power_evidence"], evidence)

    def test_summary_recognizes_current_collector_fields(self):
        files = {
            "fans.json": {
                "supportedFanModes": ["Auto", "Max", "Custom"],
                "maxFanMeasurement": {"peakCpuRpm": 6379, "peakGpuRpm": 6196},
            },
            "acer-wmi.json": {"discoveredClasses": [{"className": "AcerGamingFunction"}]},
            "capabilities.json": {"capabilities": [
                {"name": "CpuPowerLimitsMchbar", "status": "unverified"},
                {"name": "GpuMuxDds", "status": "supported"},
            ]},
        }
        report = ReportData("fixture", {name: json.dumps(value).encode() for name, value in files.items()})
        summary = extract_report_summary(report)
        cooling = summary["cooling_and_fans"]
        self.assertEqual(cooling["supported_modes"], ["Auto", "Max", "Custom"])
        self.assertEqual(cooling["measured_max_cpu_rpm"], 6379)
        self.assertEqual(cooling["measured_max_gpu_rpm"], 6196)
        tuning = summary["wmi_and_tuning"]
        self.assertEqual(tuning["acer_wmi_classes"], ["AcerGamingFunction"])
        self.assertEqual(tuning["cpu_tuning"], "unverified")
        self.assertEqual(tuning["mux_dds"], "supported")

    def test_gpu_enforced_limit_does_not_infer_values_from_other_fields(self):
        nvidia = {"data": ["RTX 4060, 95-07-26-00-26, 621.47, 80.00, 5.00, 140.00, P5"]}
        gpu = {"nvidiaSmi": nvidia}
        self.assertEqual(enforced_gpu_limits(gpu), {})
        nvidia["enforcedPowerLimit"] = {"status": "queried", "data": "0, 71.28"}
        self.assertEqual(enforced_gpu_limits(gpu), {0: 71.28})
        nvidia["enforcedPowerLimit"]["data"] = ["0, [N/A]", "1, 80.00", "malformed"]
        self.assertEqual(enforced_gpu_limits(gpu), {1: 80.0})

    def test_compass_mode_evidence_keeps_conflicts_and_omits_unpaired_captures(self):
        snapshots = [
            {"stable_wmi_mode": "0x04", "reported_fanm_mode": 0x12},
            {"stable_wmi_mode": "0x04", "reported_fanm_mode": 2},
            {"stable_wmi_mode": "0x04", "reported_fanm_mode": 3},
            {"stable_wmi_mode": "0x06", "reported_fanm_mode": 7},
            {"reported_fanm_mode": 0},
            {"stable_wmi_mode": "0x01", "reported_fanm_mode": -1},
        ]
        summaries = [{"cooling_and_fans": {"compass_live_snapshot": snapshot}}
                     for snapshot in snapshots]
        self.assertEqual(compass_mode_evidence(summaries),
                         {"0x00": [], "0x01": [], "0x04": [2, 3], "0x05": [], "0x06": [4]})

    def test_compass_snapshot_matches_a_payload_from_another_report(self):
        # Sanitized shape: eleven indexed records followed by XRAM padding.
        records = b"".join(bytes((stage, 255)) + bytes(8) for stage in range(11))
        system = {"model": "Predator PHN16-71", "baseBoard": {"product": "Compass_RTX"},
                  "ecVersion": "1.05"}
        live = {"raw0800Hex": (records + bytes(22)).hex(), "tableCoherent": True,
                "xram0554Fanm": 2, "stableWmiMode": "0x04"}
        reports = [
            ReportData("firmware", {"firmware/BIOS_1.13_ec_0.bin": b"prefix" + records}),
            ReportData("snapshot", {
                "hardware.json": json.dumps({"system": system}).encode(),
                "fans.json": json.dumps({"liveEcXram": live}).encode(),
            }),
        ]
        summaries = [extract_report_summary(report) for report in reports]
        compare_compass_fan_snapshots(reports, summaries)
        result = summaries[1]["cooling_and_fans"]["compass_live_snapshot"]
        self.assertEqual(result["record_stride_bytes"], 10)
        self.assertEqual(result["record_count"], 11)
        self.assertEqual(result["reported_fanm_mode"], 2)
        self.assertEqual(result["stable_wmi_mode"], "0x04")
        self.assertEqual(result["exact_ec_payload_matches"][0]["offset"], 6)
        self.assertEqual(result["exact_ec_payload_matches"][0]["matching_offsets"], [6])
        self.assertTrue(result["exact_ec_payload_matches"][0]["unique_in_payload"])
        self.assertEqual(summaries[1]["cooling_and_fans"]["decoded_factory_profiles"], 0)

        reports[0].files["firmware/BIOS_1.13_ec_0.bin"] = records + records
        summaries = [extract_report_summary(report) for report in reports]
        compare_compass_fan_snapshots(reports, summaries)
        matches = summaries[1]["cooling_and_fans"]["compass_live_snapshot"]["exact_ec_payload_matches"]
        self.assertEqual(matches[0]["matching_offsets"], [0, 110])
        self.assertFalse(matches[0]["unique_in_payload"])

        for changed in ({"tableCoherent": False}, {"raw0800Hex": "z" * 264},
                        {"raw0800Hex": (records + bytes(21) + b"\x01").hex()}):
            reports[1].files["fans.json"] = json.dumps({"liveEcXram": live | changed}).encode()
            summaries = [extract_report_summary(report) for report in reports]
            compare_compass_fan_snapshots(reports, summaries)
            self.assertNotIn("compass_live_snapshot", summaries[1]["cooling_and_fans"])

    def test_legacy_identity_fields_do_not_change_summary(self):
        hardware = {
            "system": {
                "computerSystem": {"model": "Predator PHN16S-71"},
                "product": {"name": "Predator PHN16S-71"},
                "baseBoard": {"product": "ZBJ-KQ"},
                "bios": {"smbiosBiosVersion": "V1.28"},
                "ecVersion": "1.08",
            }
        }
        legacy = copy.deepcopy(hardware)
        legacy["system"]["computerSystem"]["systemSkuNumber"] = "legacy-system-id"
        legacy["system"]["product"]["skuNumber"] = "legacy-product-id"

        with tempfile.TemporaryDirectory() as temporary:
            archive = Path(temporary) / "report.zip"
            for report in (legacy, hardware):
                with ZipFile(archive, "w") as output:
                    output.writestr("report/hardware.json", json.dumps(report))
                summary = extract_report_summary(load_report(archive))
                self.assertEqual(summary["system"]["model"], "Predator PHN16S-71")
                self.assertEqual(summary["system"]["motherboard"], "ZBJ-KQ")
                self.assertEqual(summary["system"]["bios_version"], "V1.28")
                self.assertEqual(summary["system"]["ec_version"], "1.08")
                self.assertNotIn("sku", summary["system"])


if __name__ == "__main__":
    unittest.main()
