"""Run from the repository root. Rebuild the normal ISO after fault testing."""

import os
from pathlib import Path
import subprocess
import tempfile
import time


def boot(disks, size, mode, number, logs):
    args = [
        "qemu-system-x86_64", "-machine", "q35,accel=tcg", "-cpu", "max",
        "-m", "4G", "-smp", "4", "-cdrom", "serix.iso", "-display", "none",
        "-serial", "stdio", "-no-reboot",
    ]
    for index, disk in enumerate(disks):
        args.extend([
            "-drive", f"file={disk},format=raw,if=none,id=d{index}",
            "-device", f"nvme,drive=d{index},serial=test{index},"
            f"logical_block_size={size},physical_block_size={size}",
        ])
    log = logs / f"{mode}-{size}-{number}.log"
    start = time.monotonic()
    with log.open("w") as out:
        proc = subprocess.Popen(args, stdout=out)
        try:
            proc.wait(timeout=18)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
    serial = log.read_text(errors="replace")
    if "isolation passed" not in serial or (f"late cid={2 if size == 512 else 3} status=0" in serial) != (mode == "late"):
        raise RuntimeError(f"unexpected completion sequence in {log}")
    for disk, value in zip(disks, (17, 42)):
        if disk.read_bytes() != bytes([value]) * 1048576:
            raise RuntimeError(f"disk {disk.name} changed during {log}")
    print(log, time.monotonic() - start, flush=True)


def main():
    logs = Path(tempfile.mkdtemp(prefix="serix-nvme-"))
    print(logs, flush=True)
    with tempfile.TemporaryDirectory() as directory:
        disks = [Path(directory) / str(i) for i in range(2)]
        try:
            for mode in ("control", "late"):
                subprocess.run(["make", "iso"], env=dict(os.environ, SERIX_NVME_TEST=mode),
                               check=True)
                for size in (512, 4096):
                    for disk, value in zip(disks, (17, 42)):
                        disk.write_bytes(bytes([value]) * 1048576)
                    for number in range(2):
                        boot(disks, size, mode, number, logs)
        finally:
            env = os.environ.copy()
            env.pop("SERIX_NVME_TEST", None)
            subprocess.run(["make", "iso"], env=env, check=True)


if __name__ == "__main__":
    main()
