#!/usr/bin/env python3
"""Capture durable sector prefixes from a private QEMU disk and reboot each cut."""
import runpy
import socket
import subprocess
import tempfile
from pathlib import Path

from nbd_fixture import backend, WRITE

smoke = runpy.run_path("scripts/userland-smoke.py")
start = 1 << 20
commit = start + 62464 * 1024


def boot(work, disk, command):
    with smoke["guest"](work, [disk], snapshot=False) as (expect, monitor):
        assert "/mnt/home -> /home" in expect("rsh> ")
        with socket.socket(socket.AF_UNIX) as mon:
            mon.connect(str(monitor))
            smoke["monitor_reply"](mon)
            smoke["keyboard"](mon, command)
            return expect("rsh> ", 2).split("rsh> ")[-2]


def check(work, disk):
    part = work / "unmounted"
    with disk.open("rb") as image:
        image.seek(start)
        part.write_bytes(image.read(63488 * 1024))
    subprocess.run(["e2fsck", "-fn", part], check=True)
    return subprocess.run(["debugfs", "-R", "cat /home/ayaan/probe", part],
                          capture_output=True, check=True).stdout


with tempfile.TemporaryDirectory() as directory:
    work = Path(directory)
    disk = work / "data.img"
    subprocess.run(["make", "data", f"DATA_IMG={disk}"], check=True)
    boot(work, disk, "echo old > /home/ayaan/probe")
    assert check(work, disk) == b"old\n"
    cuts = []

    def capture(command, offset, count):
        if command == WRITE and offset == commit:
            cuts.append(disk.read_bytes())
        return False

    with backend(disk, capture) as server:
        boot(work, server, "echo new > /home/ayaan/probe")
    assert check(work, disk) == b"new\n"
    assert len(cuts) >= 4 and len(cuts) % 2 == 0, len(cuts)
    for index, image in enumerate(cuts):
        if index % 2:
            # Restore the committed record over the previous home sectors, simulating
            # power loss immediately after the commit reaches stable storage.
            before = cuts[index - 1]
            image = before[:commit] + image[commit:commit + 512] + before[commit + 512:]
        disk.write_bytes(image)
        for attempt in range(2):
            boot(work, disk, "cat /home/ayaan/probe")
            actual = check(work, disk)
            if index == 0:
                assert actual == b"old\n"
            else:
                assert b"new\n".startswith(actual)
            if attempt:
                assert actual == first
            first = actual
        print("PASS", index, actual, flush=True)
