"""Unit tests for tools/intel_dtt_override.py."""

from __future__ import annotations

import json
import pathlib
import struct
import sys
import tempfile
import unittest

TOOLS_DIR = pathlib.Path(__file__).resolve().parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

import intel_dtt_override as ido  # noqa: E402

EPO_GUID = "64BA264E-AEDE-E244-8796-95E7D0584890"
APO_GUID = "3BD73919-B7E7-4ACB-BA23-72C39B9BC3BD"
REMOVED_PPM_KEYS = (
    "FrequencyCapAtom",
    "FrequencyCapCore",
    "EnergyPerfPreferenceAtom",
    "EnergyPerfPreferenceCore",
)
PRESERVED_PPM_KEYS = (
    "CPMinCoresAtom",
    "CPMaxCoresAtom",
    "SoftParkLatency",
    "ParkingPolicy",
)


class IntelDttOverrideTests(unittest.TestCase):
    def test_fnv1a_32_seed0_known_vectors(self) -> None:
        self.assertEqual(ido.fnv1a_32_seed0(b""), 0)
        # Seed 0: first byte 'a' (0x61) -> (0 ^ 0x61) * 0x01000193 & 0xFFFFFFFF = 0x610098B3
        self.assertEqual(ido.fnv1a_32_seed0(b"a"), 0x610098B3)

    def test_driverstore_roundtrip_and_headers(self) -> None:
        for filename in ("epo.config", "dtt.config"):
            path = ido.find_driverstore_config(filename)
            raw = path.read_bytes()
            segments = ido.decode_config_segments(raw)
            self.assertGreater(len(segments), 0, f"{filename} should have segments")

            reencoded = ido.encode_config_segments(segments)
            redecoded = ido.decode_config_segments(reencoded)
            self.assertEqual(redecoded, segments, f"{filename} round-trip mismatch")

            offset = 0
            seg_count = 0
            while offset < len(reencoded):
                magic, ver, flags, hdr_len, checksum, payload_len = struct.unpack_from(
                    "<HHHHII", reencoded, offset
                )
                self.assertEqual(magic, 0xD07F)
                self.assertEqual(ver, 0)
                self.assertEqual(flags, 1)
                self.assertEqual(hdr_len, 16)
                payload = reencoded[offset + hdr_len : offset + hdr_len + payload_len]
                self.assertEqual(len(payload), payload_len)
                self.assertEqual(ido.fnv1a_32_seed0(payload), checksum)
                offset += hdr_len + payload_len
                seg_count += 1
            self.assertEqual(offset, len(reencoded))
            self.assertEqual(seg_count, len(segments))

    def test_strip_epo_processor_settings_preserves_other_settings_and_segments(self) -> None:
        epo_path = ido.find_driverstore_config("epo.config")
        segments = ido.decode_config_segments(epo_path.read_bytes())

        stripped = ido.strip_epo_processor_settings(
            segments, strip_from_windows_os_settings=False, target_cpu_ids={"0xC066"}
        )
        self.assertEqual(len(stripped), len(segments))

        found_c066 = False
        untouched_other = 0
        for orig_text, new_text in zip(segments, stripped):
            orig_obj = json.loads(orig_text)
            new_obj = json.loads(new_text)
            env_ids = set(new_obj.get("ApplicableEnvironment", {}).get("PlatformCpuIds", []) or [])
            if "0xC066" in env_ids:
                found_c066 = True
                ppm = new_obj["Configuration"]["PPMSettings"]
                for source_key in ("AC", "DC"):
                    packages = ppm.get(source_key, [])
                    for pkg_entry in packages:
                        for _, pkg_body in pkg_entry.items():
                            for key in REMOVED_PPM_KEYS:
                                self.assertNotIn(
                                    key,
                                    pkg_body,
                                    f"{key} should be removed in 0xC066 {source_key}",
                                )
                            for key in PRESERVED_PPM_KEYS:
                                self.assertIn(
                                    key,
                                    pkg_body,
                                    f"{key} should be preserved in 0xC066 {source_key}",
                                )
                for section in ("CLMT", "SocGear"):
                    if section in orig_obj.get("Configuration", {}):
                        self.assertEqual(
                            new_obj["Configuration"][section],
                            orig_obj["Configuration"][section],
                        )
            else:
                self.assertEqual(new_text, orig_text)
                untouched_other += 1

        self.assertTrue(found_c066, "Expected 0xC066 segment in epo.config")
        self.assertGreater(untouched_other, 0)

        seg0_kept = json.loads(stripped[0])
        seg0_names = {
            item["Name"]
            for item in seg0_kept["CommonConfiguration"]["WindowsOsSettings"]["Settings"]
        }
        for key in REMOVED_PPM_KEYS:
            self.assertIn(key, seg0_names)

        stripped_os = ido.strip_epo_processor_settings(
            segments, strip_from_windows_os_settings=True, target_cpu_ids={"0xC066"}
        )
        seg0_stripped = json.loads(stripped_os[0])
        seg0_stripped_names = {
            item["Name"]
            for item in seg0_stripped["CommonConfiguration"]["WindowsOsSettings"]["Settings"]
        }
        for key in REMOVED_PPM_KEYS:
            self.assertNotIn(key, seg0_stripped_names)
        for key in PRESERVED_PPM_KEYS:
            self.assertIn(key, seg0_stripped_names)

    def test_remove_epo_from_dtt_config_preserves_apo_and_other_policies(self) -> None:
        dtt_path = ido.find_driverstore_config("dtt.config")
        segments = ido.decode_config_segments(dtt_path.read_bytes())

        modified = ido.remove_epo_from_dtt_config(segments)
        self.assertEqual(len(modified), len(segments))

        joined_orig = "\n".join(segments).upper()
        joined_mod = "\n".join(modified).upper()
        self.assertIn(APO_GUID, joined_orig)
        self.assertIn(APO_GUID, joined_mod)
        self.assertNotIn(EPO_GUID, joined_mod)

    def test_cli_modes_in_isolated_output_dir(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            out_dir = pathlib.Path(tmp)
            rc = ido.main(["--mode", "strip-epo-proc", "--output-dir", str(out_dir)])
            self.assertEqual(rc, 0)
            epo_out = out_dir / "epo.config"
            self.assertTrue(epo_out.is_file())
            decoded_epo = ido.decode_config_segments(epo_out.read_bytes())
            self.assertGreater(len(decoded_epo), 0)

            rc = ido.main(["--mode", "disable-epo", "--output-dir", str(out_dir)])
            self.assertEqual(rc, 0)
            dtt_out = out_dir / "dtt.config"
            self.assertTrue(dtt_out.is_file())
            decoded_dtt = ido.decode_config_segments(dtt_out.read_bytes())
            self.assertNotIn(EPO_GUID, "\n".join(decoded_dtt).upper())

            rc = ido.main(["--mode", "restore", "--output-dir", str(out_dir)])
            self.assertEqual(rc, 0)
            self.assertFalse(epo_out.exists())
            self.assertFalse(dtt_out.exists())


if __name__ == "__main__":
    unittest.main()
