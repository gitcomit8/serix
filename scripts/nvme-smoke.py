#!/usr/bin/env python3
"""Run after make iso. A private test kernel drives two QEMU NVMe controllers."""
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import time

from nbd_fixture import backend, READ, WRITE, FLUSH

TARGET = 256 * 512
CASES = ("control", "late", "retry", "exhausted", "write", "flush", "clean-reboot")


def build(work):
    stage = work / "stage"
    iso = work / "nvme.iso"
    shutil.copytree("iso_root", stage)
    subprocess.run(["make", "kernel"], env=dict(os.environ, SERIX_NVME_TEST="1"), check=True)
    shutil.copyfile("target/x86_64-unknown-none/release/kernel", stage / "boot/kernel")
    subprocess.run(["make", "pack-test-iso", f"TEST_STAGE={stage}", f"TEST_ISO={iso}"],
                   check=True)
    return iso


class Fault:
    def __init__(self, case, log):
        self.finished = False
        self.case = case
        self.log = log
        self.reads = self.writes = self.flushes = 0

    def __call__(self, command, offset, count):
        if self.finished:
            return False
        if command == FLUSH and self.writes:
            self.flushes += 1
            return self.case == "flush"
        if offset != TARGET:
            return False
        if command == WRITE:
            self.writes += 1
            return self.case == "write"
        if command == READ:
            self.reads += 1
            if self.case == "late":
                deadline = time.monotonic() + 10
                while "release held read" not in self.log.read_text(errors="replace"):
                    if time.monotonic() >= deadline:
                        raise TimeoutError("guest failed to quarantine the pending read")
                    time.sleep(.01)
            return self.case == "exhausted" or (self.case == "retry" and self.reads == 1)
        return False

    def verify(self, serial, size):
        if "isolation passed" not in serial or f"lba_size={size}" not in serial:
            raise AssertionError(self.log)
        success = self.case in ("control", "clean-reboot", "retry")
        if ("controller quarantined" in serial) == success:
            raise AssertionError(self.log)
        expected = {
            "late": (2, 0, 0),
            "retry": (2 + (size == 4096), 1, 1),
            "exhausted": (2, 0, 0),
            "write": (int(size == 4096), 1, 0),
            "flush": (int(size == 4096), 1, 1),
        }.get(self.case, (1 + (size == 4096), 1, 1))
        actual = (self.reads, self.writes, self.flushes)
        if expected != actual:
            raise AssertionError((self.log, expected, actual))
        if self.case == "late":
            match = re.search(r"timeout queue=1 op=2 cid=(\d+).*elapsed_us=Some\((\d+)\)", serial)
            if "late read queue reused" not in serial or not match or int(match[2]) < 2_000_000 or (
                    f"late cid={match[1]} status=0 DMA verified" not in serial):
                raise AssertionError(self.log)


def boot(iso, primary, peer, size, case, log):
    fault = Fault(case, log)
    args = ["qemu-system-x86_64", "-machine", "q35,accel=tcg", "-cpu", "max", "-m", "4G",
            "-smp", "4", "-boot", "d", "-cdrom", str(iso), "-display", "none",
            "-serial", f"file:{log}", "-no-reboot", "-monitor", "none"]
    with backend(primary, fault) as server:
        for index, disk in enumerate((server, peer)):
            args += [
                "-drive", f"file={disk},format=raw,cache=writeback,if=none,id=d{index}",
                "-device", f"nvme,drive=d{index},serial=test{index},"
                f"logical_block_size={size},physical_block_size={size}",
            ]
        log.touch()
        proc = subprocess.Popen(args)
        try:
            deadline = time.monotonic() + 40
            while time.monotonic() < deadline and proc.poll() is None:
                serial = log.read_text(errors="replace")
                if "isolation passed" in serial or "panic" in serial.lower():
                    break
                time.sleep(.025)
        finally:
            fault.finished = True
            if proc.poll() is None:
                proc.terminate()
            proc.wait(timeout=10)
    fault.verify(log.read_text(errors="replace"), size)


def main():
    logs = Path(tempfile.mkdtemp(prefix="serix-nvme-"))
    print(logs, flush=True)
    with tempfile.TemporaryDirectory() as directory:
        work = Path(directory)
        iso = build(work)
        primary, peer = work / "primary", work / "peer"
        for size in (512, 4096):
            original = b"SERIX-PEER".ljust(1 << 20, b"*")
            peer.write_bytes(original)
            for case in CASES:
                pattern = (b"SERIX-TEST" + (b"r" if case == "clean-reboot" else case[:1].encode())).ljust(1 << 20, b"\x11")
                primary.write_bytes(pattern)
                log = logs / f"{case}-{size}.log"
                boot(iso, primary, peer, size, case, log)
                if case == "control":
                    original = original[:TARGET] + bytes([73]) * 512 + original[TARGET + 512:]
                if peer.read_bytes() != original or primary.read_bytes() != pattern:
                    raise AssertionError(f"data changed during {log}")
                print("PASS", log, flush=True)


if __name__ == "__main__":
    main()
