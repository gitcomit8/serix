"""Boot private copies with corrupted redo records and check refusal is read-only."""
import runpy
import subprocess
import tempfile
from pathlib import Path

smoke = runpy.run_path("scripts/userland-smoke.py")
with tempfile.TemporaryDirectory() as directory:
    work = Path(directory)
    disk = work / "disk"
    subprocess.run(["make", "data", f"DATA_IMG={disk}"], check=True)
    original = disk.read_bytes()
    for label, count, targets in [
        ("excess count", 57, []), ("invalid checksum", 1, [12]),
        ("reserved sector", 1, [0]), ("out of range", 1, [124928]),
        ("duplicate sector", 2, [120, 120]), ("invalid geometry", 0, []),
    ]:
        record = bytearray(512)
        record[:8] = b"COMMIT01"
        record[8] = count
        for index, target in enumerate(targets):
            off = 16 + 8 * index
            record[off:off + 8] = target.to_bytes(8, "little")
        disk.write_bytes(original)
        with disk.open("r+b") as image:
            image.seek((1 << 20) + 62464 * 1024)
            image.write(record)
            if label == "invalid geometry":
                image.seek((1 << 20) + 1024 + 24)
                image.write(bytes([255]) * 4)
        before = disk.read_bytes()
        for _ in range(2):
            with smoke["guest"](work, [disk], snapshot=False) as (expect, _):
                boot = expect("rsh> ")
                assert "/mnt/home -> /home" not in boot and "no data disk" in boot
            assert disk.read_bytes() == before
        print("PASS", label, flush=True)
