import copy
import json
import tempfile
import unittest
from pathlib import Path
from zipfile import ZipFile

from analyze_reports import extract_report_summary, load_report


class ReportCompatibilityTests(unittest.TestCase):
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
