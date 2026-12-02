import hashlib
import sys
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import extract_factory_fans


class CompassFactoryFanTests(unittest.TestCase):
    def test_decodes_five_tables_from_known_payload_and_rejects_changed_bytes(self):
        image = bytearray(0x27000)
        for fanm in range(5):
            for stage in range(11):
                start = 0x1017C + fanm * 110 + stage * 10
                image[start:start + 10] = bytes((stage, fanm, 60, 50, 65, 55, 7, 8, 7, 58))
        digest = hashlib.sha256(image).hexdigest()
        with patch.object(extract_factory_fans, "COMPASS_EC_HASH", digest):
            profiles = extract_factory_fans.decode(bytes(image))["profiles"]
            self.assertEqual([p["ec_mode_code"] for p in profiles], list(range(5)))
            self.assertEqual([len(p["stages"]) for p in profiles], [11] * 5)
            self.assertEqual(profiles[2]["ec_image_offset"], "0x10258")
            self.assertEqual(profiles[2]["stages"][10]["cpu_target_word"], 1800)
            self.assertEqual(profiles[2]["stages"][10]["threshold_bytes"], "3c324137")
            image[-1] = 1
            with self.assertRaises(ValueError):
                extract_factory_fans.decode(bytes(image))
