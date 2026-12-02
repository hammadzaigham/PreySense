import hashlib
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile
import unittest


POWERSHELL = shutil.which("pwsh") or shutil.which("powershell")
EXTRACTOR = Path(__file__).with_name("Extract-FirmwareInfo.ps1")


@unittest.skipUnless(POWERSHELL, "PowerShell is required for firmware inspection")
class FirmwareInspectionTests(unittest.TestCase):
    def test_streaming_scan_preserves_offsets_and_boundary_evidence(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / "source"
            source.mkdir()
            large = source / "large.bin"
            marker = b"ITE EC-V14.0    \x00QUANTA\x00"
            marker_offset = 129 * 1024**2 - 8
            with large.open("wb") as image:
                image.truncate(130 * 1024**2)
                image.seek(marker_offset)
                image.write(marker)

            (source / "partial.bin").write_bytes(bytes(4096) + marker + bytes(8192))
            iflash_payload = bytes(range(256)) * 16
            header = b"$_IFLASH_ECIMG".ljust(16, b"\0") + struct.pack("<I", len(iflash_payload)) + bytes(4)
            iflash_header_offset = 1024**2 - 8
            (source / "iflash.fd").write_bytes(bytes(iflash_header_offset) + header + iflash_payload)

            complete_header = b"$_IFLASH_EC_IMG_" + struct.pack("<II", len(iflash_payload) + 8, len(iflash_payload))
            certificate = b"$_IFLASH_BIOSCER" + struct.pack("<II", 12, 4) + bytes(12)
            (source / "complete.fd").write_bytes(complete_header + iflash_payload + bytes(8) + certificate)
            (source / "malformed.fd").write_bytes(complete_header + iflash_payload + b"badbytes" + certificate)

            output = root / "output"
            result = subprocess.run(
                [POWERSHELL, "-NoProfile", "-ExecutionPolicy", "Bypass",
                 "-File", str(EXTRACTOR), "-SearchPaths", str(source),
                 "-OutputDir", str(output), "-Quiet"],
                capture_output=True,
                text=True,
                env={key: value for key, value in os.environ.items() if key.casefold() != "psmodulepath"},
                timeout=60,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            manifest = json.loads((output / "firmware-manifest.json").read_text(encoding="utf-8-sig"))
            images = {entry["file_name"]: entry for entry in manifest["firmware_images"]}

            large_image = images["large.bin"]
            self.assertEqual(large_image["status"], "inspected")
            self.assertEqual(large_image["size_bytes"], 130 * 1024**2)
            self.assertEqual(len(large_image["extracted_ec_payloads"]), 1)
            large_payload = large_image["extracted_ec_payloads"][0]
            self.assertEqual(int(large_payload["payload_offset"], 16), marker_offset - 4096)
            self.assertEqual(large_payload["payload_size_bytes"], 0x27000)
            self.assertEqual(large_payload["extraction_status"], "unverified")
            expected_payload = (bytes(4096) + marker).ljust(0x27000, b"\0")
            self.assertEqual(large_payload["payload_sha256"], hashlib.sha256(expected_payload).hexdigest())

            partial_payload = images["partial.bin"]["extracted_ec_payloads"][0]
            self.assertEqual(partial_payload["extraction_status"], "partial")
            self.assertEqual(partial_payload["payload_size_bytes"], 4096 + len(marker) + 8192)

            iflash_image = images["iflash.fd"]
            self.assertEqual(iflash_image["iflash_marker_count"], 1)
            iflash_result = iflash_image["extracted_ec_payloads"][0]
            self.assertEqual(int(iflash_result["payload_offset"], 16), iflash_header_offset + len(header))
            self.assertEqual(iflash_result["payload_sha256"], hashlib.sha256(iflash_payload).hexdigest())
            self.assertEqual(iflash_result["extraction_status"], "unverified")
            complete_result = images["complete.fd"]["extracted_ec_payloads"][0]
            self.assertEqual(complete_result["payload_size_bytes"], len(iflash_payload))
            self.assertEqual(complete_result["payload_sha256"], hashlib.sha256(iflash_payload).hexdigest())
            self.assertEqual(complete_result["extraction_status"], "complete")
            self.assertEqual(images["malformed.fd"]["extracted_ec_payloads"], [])


if __name__ == "__main__":
    unittest.main()
