import struct
import unittest
import zlib

from extract_sfx_firmware import SIGNATURE, archive_bounds


class SfxFirmwareTests(unittest.TestCase):
    def test_archive_requires_valid_crc_and_preserves_declared_end(self):
        next_header = b"header"
        data = b"data"
        descriptor = struct.pack("<QQI", len(data), len(next_header), zlib.crc32(next_header))
        archive = (
            SIGNATURE + b"\x00\x04" + struct.pack("<I", zlib.crc32(descriptor))
            + descriptor + data + next_header
        )
        stub = b"MZ fake " + SIGNATURE + bytes(32)
        self.assertEqual(archive_bounds(stub + archive + b"signature footer"),
                         (len(stub), len(stub) + len(archive)))
        self.assertIsNone(archive_bounds(archive[:-1]))
        self.assertIsNone(archive_bounds(archive[:-1] + b"!"))
        self.assertIsNone(archive_bounds(archive[:8] + b"\x00" + archive[9:]))
