import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import analyze_ec_batch


class AnalyzeEcBatchTests(unittest.TestCase):
    def test_extracts_and_deduplicates_iflash_and_quanta_images(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            # Synthetic Compal $_IFLASH_EC_IMG_ capsule
            ec_compal = b"\x02\x0f\x27" + b"\x90\xf6\x3c" * 3 + b"FAN_HEADJH6FH" + b"\x00" * 64
            hdr = b"$_IFLASH_EC_IMG_" + (len(ec_compal) + 8).to_bytes(4, "little") + len(ec_compal).to_bytes(4, "little")
            cap1 = root / "compal1.bin"
            cap2 = root / "compal2.bin"
            cap1.write_bytes(b"\xaa" * 32 + hdr + ec_compal)
            cap2.write_bytes(b"\xbb" * 64 + hdr + ec_compal)

            # Synthetic Quanta ITE EC-V capsule
            ec_quanta = bytearray(159744)
            ec_quanta[0x1000 : 0x1008] = b"ITE EC-V"
            ec_quanta[0x2000 : 0x2003] = b"\x90\x05\x49"
            cap3 = root / "quanta.fd"
            cap3.write_bytes(b"\xff" * 16 + bytes(ec_quanta))

            report = analyze_ec_batch.analyze_paths(
                [("ANV16-41", cap1), ("ANV16-41-dup", cap2), ("Quanta-Test", cap3)]
            )
            self.assertEqual(report["total_inputs"], 3)
            self.assertEqual(report["unique_ec_count"], 2)
            families = {img["family"]: img for img in report["ec_images"]}
            self.assertEqual(families["Compal-8051"]["compal_dptr_counts"]["0xf63c_compal_xram_f63c"], 3)
            self.assertEqual(families["Quanta-ITE-IT5570"]["quanta_dptr_counts"]["0x0549_efn1_cpu_pct"], 1)


if __name__ == "__main__":
    unittest.main()
