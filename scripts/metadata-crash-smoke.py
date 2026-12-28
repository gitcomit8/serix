"""Pass a grants-test ISO followed by a normal ISO. Replay real QEMU write prefixes."""
import runpy
import subprocess
import sys
import tempfile
from pathlib import Path

from nbd_fixture import WRITE, backend

smoke = runpy.run_path("scripts/userland-smoke.py")
start = 1 << 20
header = start + 62464 * 1024
with tempfile.TemporaryDirectory() as directory:
    work = Path(directory)
    disk = work / "disk"
    subprocess.run(["make", "data", f"DATA_IMG={disk}"], check=True)
    records = []
    pending = []
    previous = None

    def capture(cmd, offset, count):
        global previous, pending
        if cmd != WRITE:
            return False
        if offset == header:
            with disk.open("rb") as image:
                image.seek(header)
                committed = image.read(8) == b"COMMIT01"
            if committed:
                records.append((pending, disk.read_bytes()))
                pending = []
            else:
                previous = disk.read_bytes()
        elif previous is not None and offset < header:
            if not pending:
                pending.append(disk.read_bytes())
            elif len(pending) == 1:
                pending.append(disk.read_bytes())
        return False

    with backend(disk, capture) as server:
        with smoke["guest"](work, [server], snapshot=False, iso=sys.argv[1]) as (expect, _):
            assert "[init] hardlink verified" in expect("rsh> ")
    assert len(records) >= 9, len(records)
    for number, (prefixes, expected) in enumerate(records):
        for index, cut in enumerate(prefixes):
            disk.write_bytes(cut)
            for attempt in range(2):
                with smoke["guest"](work, [disk], snapshot=False, iso=sys.argv[2]) as (expect, _):
                    assert "/mnt/home -> /home" in expect("rsh> ")
                with disk.open("rb") as image:
                    image.seek(start)
                    contents = image.read(header - start)
                    assert image.read(512) == bytes(512)
                assert contents == expected[start:header], (number, index, attempt)
                part = work / "unmounted"
                part.write_bytes(contents)
                subprocess.run(["e2fsck", "-fn", part], check=True, capture_output=True)
        print("PASS transaction", number, "cuts", len(prefixes), flush=True)
