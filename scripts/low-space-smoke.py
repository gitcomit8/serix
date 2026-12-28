"""Run with a SERIX_TEST_GRANTS ISO. All filesystem mutations use a private disk."""
import re
import runpy
import subprocess
import tempfile
from pathlib import Path

smoke = runpy.run_path("scripts/userland-smoke.py")
with tempfile.TemporaryDirectory() as directory:
    work = Path(directory)
    disk = work / "data.img"
    part = work / "partition"
    subprocess.run(["make", "data", f"DATA_IMG={disk}"], check=True)
    with disk.open("rb") as image:
        image.seek(1 << 20)
        part.write_bytes(image.read(63488 * 1024))

    def debug(command):
        return subprocess.check_output(["debugfs", "-w", "-R", command, part],
                                       stderr=subprocess.DEVNULL)

    def free():
        return int(re.search(rb"Free blocks:\s+(\d+)", debug("stats"))[1])

    debug("write /dev/null /filler")
    # Leave enough space for the extent index and a single new data block.
    debug(f"fallocate /filler 0 {free() - 5}")
    remaining = free()
    assert 1 <= remaining <= 5, remaining
    with disk.open("r+b") as image:
        image.seek(1 << 20)
        image.write(part.read_bytes())
    for attempt in range(2):
        with smoke["guest"](work, [disk], snapshot=False) as (expect, _):
            assert "[init] hardlink verified" in expect("rsh> ")
        with disk.open("rb") as image:
            image.seek(1 << 20)
            part.write_bytes(image.read(63488 * 1024))
        subprocess.run(["e2fsck", "-fn", part], check=True)
        assert free() == remaining
        print(f"PASS low-space metadata operations, {remaining} free blocks, boot {attempt+1}")
