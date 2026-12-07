#!/usr/bin/env python3
"""Rebuild bundled Twemoji atlas and scalable artwork; requires Pillow==11.3.0 and zstd."""

import argparse
import hashlib
import io
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tarfile
import urllib.request

from PIL import Image

COMMIT = "b6b55fef1e8636b540a6d016a4729ca8cdf2e60b"  # jdecked/twemoji v17.0.3
ARCHIVE_SHA256 = "705d79de1460e5e775f362f0d0f01fbe3ef8d65bf4648c490e4649704584f747"
COLUMNS, CELL, COUNT = 64, 32, 4009
MAX_ARCHIVE_BYTES = 16 * 1024 * 1024
MAX_SVG_BYTES = 65536
MAX_VECTORS_BYTES = 8 * 1024 * 1024
MAX_LICENSE_BYTES = 1024 * 1024
FORBIDDEN_SVG_MARKERS = (b"<image", b"<text", b"<use", b"href=", b"<filter")


def extract_bytes(archive, member, max_bytes):
    handle = archive.extractfile(member)
    if handle is None:
        raise ValueError(f"Missing archive member content: {member.name}")
    with handle:
        data = handle.read(max_bytes + 1)
    if len(data) > max_bytes:
        raise ValueError(f"{member.name} exceeds {max_bytes} bytes")
    return data


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archive", type=Path, help="use a previously downloaded pinned tar.gz")
    args = parser.parse_args()
    if not shutil.which("zstd"):
        raise RuntimeError("zstd executable not found on PATH")
    if args.archive:
        if args.archive.stat().st_size > MAX_ARCHIVE_BYTES:
            raise ValueError(f"Archive exceeds {MAX_ARCHIVE_BYTES} bytes")
        data = args.archive.read_bytes()
    else:
        url = f"https://codeload.github.com/jdecked/twemoji/tar.gz/{COMMIT}"
        with urllib.request.urlopen(url, timeout=60) as response:
            data = response.read(MAX_ARCHIVE_BYTES + 1)
        if len(data) > MAX_ARCHIVE_BYTES:
            raise ValueError(f"Downloaded archive exceeds {MAX_ARCHIVE_BYTES} bytes")
    if hashlib.sha256(data).hexdigest() != ARCHIVE_SHA256:
        raise ValueError("Twemoji archive SHA-256 mismatch")

    destination = Path(__file__).resolve().parents[1] / "assets" / "twemoji"
    destination.mkdir(parents=True, exist_ok=True)
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as archive:
        # Index regular archive members once for O(1) lookup instead of O(N^2) getmember() scans.
        members_by_name = {m.name: m for m in archive.getmembers() if m.isfile()}
        prefix = f"twemoji-{COMMIT}/assets/72x72/"
        entries = sorted(
            (
                ("".join(chr(int(cp, 16)) for cp in Path(m.name).stem.split("-")), m)
                for m in members_by_name.values()
                if m.name.startswith(prefix) and m.name.endswith(".png")
            ),
            key=lambda item: item[0],
        )
        if len(entries) != COUNT:
            raise ValueError(f"Expected {COUNT} emoji PNGs, found {len(entries)}")
        if len({text for text, _ in entries}) != COUNT:
            raise ValueError("Duplicate emoji codepoint sequences in archive")
        atlas = Image.new("RGBA", (COLUMNS * CELL, ((COUNT + COLUMNS - 1) // COLUMNS) * CELL))
        index = []
        vectors = bytearray()
        offsets = [0]
        for cell, (text, member) in enumerate(entries):
            png_handle = archive.extractfile(member)
            if png_handle is None:
                raise ValueError(f"Missing PNG member content: {member.name}")
            with png_handle, Image.open(png_handle) as original:
                if original.size != (72, 72):
                    raise ValueError(f"Unexpected PNG dimensions for {member.name}: {original.size}")
                glyph = original.convert("RGBA").resize((CELL - 2, CELL - 2), Image.Resampling.LANCZOS)
                atlas.paste(glyph, ((cell % COLUMNS) * CELL + 1, (cell // COLUMNS) * CELL + 1))
            svg_name = member.name.replace("/assets/72x72/", "/assets/svg/").removesuffix(".png") + ".svg"
            svg_member = members_by_name.get(svg_name)
            if svg_member is None:
                raise ValueError(f"Missing SVG member: {svg_name}")
            svg = extract_bytes(archive, svg_member, MAX_SVG_BYTES)
            if any(marker in svg for marker in FORBIDDEN_SVG_MARKERS):
                raise ValueError(f"Forbidden SVG element in {svg_name}")
            encoded = subprocess.run(
                ["zstd", "-q", "-19", "--zstd=wlog=16", f"--stream-size={len(svg)}", "-c"],
                input=svg,
                stdout=subprocess.PIPE,
                check=True,
            ).stdout
            vectors.extend(encoded)
            offsets.append(len(vectors))
            index.append((text.replace("\ufe0f", ""), cell))
        if len({text for text, _ in index}) != COUNT:
            raise ValueError("Duplicate normalized emoji entries")
        if len(vectors) > MAX_VECTORS_BYTES:
            raise ValueError(f"Encoded vectors exceed {MAX_VECTORS_BYTES} bytes")
        (destination / "vectors.bin").write_bytes(struct.pack(f"<{COUNT + 1}I", *offsets) + vectors)
        atlas_png = destination / "atlas.png"
        atlas.save(atlas_png, optimize=True)
        # Lossless; ~13% smaller than Pillow's best zlib output. Install with `cargo install oxipng`.
        if shutil.which("oxipng"):
            subprocess.run(["oxipng", "-o", "max", "--strip", "all", "-q", str(atlas_png)], check=True)
        else:
            print("oxipng not found; atlas.png left at Pillow compression", file=sys.stderr)
        (destination / "index.tsv").write_text(
            "".join(f"{text}\t{cell}\n" for text, cell in sorted(index)), encoding="utf-8"
        )
        license_name = f"twemoji-{COMMIT}/LICENSE-GRAPHICS"
        license_member = members_by_name.get(license_name)
        if license_member is None:
            raise ValueError(f"Missing license member: {license_name}")
        (destination / "LICENSE-GRAPHICS").write_bytes(
            extract_bytes(archive, license_member, MAX_LICENSE_BYTES)
        )
    print(f"{COUNT} emoji; {atlas.width}x{atlas.height}; {atlas.width * atlas.height * 4} decoded RGBA bytes")


if __name__ == "__main__":
    main()
