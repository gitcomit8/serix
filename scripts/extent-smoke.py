"""Truncate a Linux-created sparse extent tree in a private QEMU image."""
import os
import re
import runpy
import socket
import subprocess
import tempfile
from pathlib import Path

smoke = runpy.run_path("scripts/userland-smoke.py")
with tempfile.TemporaryDirectory() as directory:
    work = Path(directory)
    disk = work / "data.img"
    subprocess.run(["make", "data", f"DATA_IMG={disk}"], check=True)
    part = work / "partition"
    with disk.open("rb") as stream:
        stream.seek(1 << 20)
        part.write_bytes(stream.read(63488 * 1024))
    sparse = work / "source"
    with sparse.open("wb") as stream:
        for index in range(420):
            stream.seek(index * 4096)
            stream.write(bytes([65 + index % 26]) * 1024)
    subprocess.run(["debugfs", "-w", "-R", f"write {sparse} /home/ayaan/tree", part], check=True)
    stat = subprocess.check_output(["debugfs", "-R", "stat /home/ayaan/tree", part])
    assert b"(ETB1)" in stat, stat
    leaf = int(re.search(rb"\(ETB1\):(\d+)", stat)[1]) * 1024
    clean = part.read_bytes()
    for offset, replacement in [
        (leaf + 6, b"\x05\x00"),           # Child depth disagrees with root.
        (leaf + 12 + 4, bytes(2)),         # Empty extent.
        (leaf + 24 + 8, clean[leaf + 20:leaf + 24]),  # Aliased physical block.
    ]:
        broken = bytearray(clean)
        broken[offset:offset + len(replacement)] = replacement
        with disk.open("r+b") as stream:
            stream.seek(1 << 20)
            stream.write(broken)
        with smoke["guest"](work, [disk], snapshot=False) as (expect, monitor):
            assert "/mnt/home -> /home" in expect("rsh> ")
            with socket.socket(socket.AF_UNIX) as mon:
                mon.connect(str(monitor))
                smoke["monitor_reply"](mon)
                smoke["keyboard"](mon, "echo short > /home/ayaan/tree")
                expect("rsh> ", 2)
        with disk.open("rb") as stream:
            stream.seek(1 << 20)
            assert stream.read(len(broken)) == broken
    # Damage the primary free-block count. Repair a separate copy and boot it.
    subprocess.run(["debugfs", "-w", "-R", "ssv free_blocks_count 0", part], check=True)
    damaged = part.read_bytes()
    assert b"Free blocks count wrong" in subprocess.run(
        ["e2fsck", "-fn", part], capture_output=True, env=dict(os.environ, LC_ALL="C")
    ).stdout
    repaired = work / "repaired"
    subprocess.run(["python3", "scripts/ext4-offline.py", "repair", part, repaired], check=True)
    assert part.read_bytes() == damaged
    part = repaired
    with disk.open("r+b") as stream:
        stream.seek(1 << 20)
        stream.write(part.read_bytes())
    for attempt in range(2):
        with smoke["guest"](work, [disk], snapshot=False) as (expect, monitor):
            assert "/mnt/home -> /home" in expect("rsh> ")
            with socket.socket(socket.AF_UNIX) as mon:
                mon.connect(str(monitor))
                smoke["monitor_reply"](mon)
                if attempt == 0:
                    smoke["keyboard"](mon, "echo short > /home/ayaan/tree")
                    expect("rsh> ", 2)
                smoke["keyboard"](mon, "cat /home/ayaan/tree")
                assert "\nshort\n" in expect("rsh> ", 3 - attempt)
        with disk.open("rb") as stream:
            stream.seek(1 << 20)
            part.write_bytes(stream.read(63488 * 1024))
        subprocess.run(["e2fsck", "-fn", part], check=True)
