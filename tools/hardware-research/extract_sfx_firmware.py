"""Extract firmware members from a standard 7-Zip SFX without running its stub."""

import argparse
import mmap
import shutil
import struct
import subprocess
import tempfile
import zlib
from pathlib import Path


SIGNATURE = b"7z\xbc\xaf\x27\x1c"
FIRMWARE_EXTENSIONS = {".bin", ".cap", ".fd", ".rom"}


def archive_bounds(image):
    offset = image.find(SIGNATURE)
    while 0 <= offset <= len(image) - 32:
        header = image[offset + 8:offset + 32]
        crc, next_offset, next_size, next_crc = struct.unpack("<IQQI", header)
        next_start = offset + 32 + next_offset
        end = next_start + next_size
        if next_size and end <= len(image) and zlib.crc32(header[4:]) == crc:
            with memoryview(image) as view:
                if zlib.crc32(view[next_start:end]) == next_crc:
                    return offset, end
        offset = image.find(SIGNATURE, offset + 1)
    return None


def extract(source: Path, output: Path) -> list[Path]:
    if not source.stat().st_size:
        return []
    tar = shutil.which("tar.exe") or shutil.which("bsdtar")
    if not tar:
        raise RuntimeError("Windows tar.exe or bsdtar is needed for offline 7-Zip extraction.")
    with source.open("rb") as stream, mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as image:
        bounds = archive_bounds(image)
        if bounds is None:
            return []
        with tempfile.TemporaryDirectory() as temporary:
            archive = Path(temporary) / "firmware.7z"
            with archive.open("wb") as destination:
                offset, end = bounds
                for position in range(offset, end, 1024 * 1024):
                    destination.write(image[position:min(position + 1024 * 1024, end)])
            listing = subprocess.run([tar, "-tf", str(archive)], check=True, capture_output=True)
            extracted = []
            for index, name in enumerate(listing.stdout.decode("utf-8").splitlines()):
                member = Path(name)
                if (member.suffix.lower() not in FIRMWARE_EXTENSIONS or member.is_absolute()
                        or ".." in member.parts or name.startswith("-") or ":" in name):
                    continue
                output.mkdir(parents=True, exist_ok=True)
                target = output / f"{index}-{member.name}"
                partial = Path(temporary) / "member"
                with partial.open("wb") as file:
                    subprocess.run([tar, "-xOf", str(archive), "--", name], check=True, stdout=file)
                if partial.stat().st_size:
                    shutil.copyfile(partial, target)
                    extracted.append(target)
            return extracted


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    for path in extract(args.source, args.output):
        print(path.name)
