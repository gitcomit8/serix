#!/usr/bin/env python3
"""Copy an offline raw ext4 partition image to a new file. Repair only the copy."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("action", choices=["backup", "restore", "repair"])
parser.add_argument("source", type=Path)
parser.add_argument("destination", type=Path)
args = parser.parse_args()
if not args.source.is_file():
    parser.error("expected an unmounted regular partition image")
with tempfile.TemporaryDirectory(dir=args.destination.parent) as directory:
    image = Path(directory) / "partition"
    shutil.copyfile(args.source, image)
    with image.open("rb") as source:
        if source.read(8) == b"SERIXTX1":
            source.seek(62464 * 1024)
            if source.read(512) != bytes(512):
                parser.error("boot a private copy in Serix to replay the pending transaction first")
    if args.action == "repair":
        result = subprocess.run(["e2fsck", "-fy", image])
        if result.returncode not in (0, 1):
            raise SystemExit(result.returncode)
    subprocess.run(["e2fsck", "-fn", image], check=True)
    with image.open("rb") as stream:
        os.fsync(stream.fileno())
    os.link(image, args.destination)
    with_directory = os.open(args.destination.parent, os.O_DIRECTORY)
    try:
        os.fsync(with_directory)
    finally:
        os.close(with_directory)
