#!/usr/bin/env python3
"""Focused debug: run only the data-write/hardlink guest with a persistent
work dir so the probe serial output can be inspected. Not part of CI."""
import importlib.util
import pathlib
import sys

spec = importlib.util.spec_from_file_location("us", "scripts/userland-smoke.py")
us = importlib.util.module_from_spec(spec)
spec.loader.exec_module(us)

work = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else "/tmp/serix-link-debug")
work.mkdir(parents=True, exist_ok=True)
print(f"work dir: {work}", flush=True)

# Replicate just the data-write guest from us.test() so we can read the log.
import shutil
import socket
import subprocess

probe = "target/x86_64-unknown-none/release/examples/volumetest"
test_data = us.replace_file(work, "/probe", "payload/bootstrap/SERIX.MRK", data=True)
test_payload = us.replace_file(work, "/usr/bin/probe", probe, root=True)
iso = us.image_with_module(work, test_payload, cmdline="serix.data=/dev/sda1")

log = work / "serial-debug"
log.write_text("")
monitor = work / "monitor-debug"
cmd = ["qemu-system-x86_64", "-machine", "q35,accel=tcg", "-cpu", "max",
       "-m", "4G", "-smp", "4", "-boot", "d", "-cdrom", str(iso),
       "-device", "intel-iommu", "-no-reboot", "-display", "none",
       "-serial", f"file:{log}", "-monitor", f"unix:{monitor},server,nowait",
       "-drive", f"file={test_data},if=none,format=raw,id=d0,snapshot=on",
       "-device", "virtio-blk-pci,drive=d0,disable-legacy=on"]
proc = subprocess.Popen(cmd)

import time
import re
deadline = time.monotonic() + 60
while time.monotonic() < deadline:
    text = log.read_text(errors="replace")
    if "hardlink verified" in text or "volume test failed" in text:
        break
    if proc.poll() is not None:
        break
    time.sleep(0.2)

# Drive the shell: wait for boot, run the probe, capture everything.
def send(line):
    with socket.socket(socket.AF_UNIX) as mon:
        mon.connect(str(monitor))
        mon.settimeout(10)
        us.keyboard(mon, line)

# wait for rsh prompt
deadline = time.monotonic() + 40
while time.monotonic() < deadline:
    if "rsh> " in log.read_text(errors="replace"):
        break
    time.sleep(0.2)
# The probe reads /tmp/copy (volumetest.rs line 78); userland-smoke creates it
# with this pipeline command before "run probe". Replicate so the probe survives.
send("cat /bin/core | cat > /tmp/copy")
deadline = time.monotonic() + 20
while time.monotonic() < deadline:
    if log.read_text(errors="replace").rstrip().endswith("rsh> "):
        break
    time.sleep(0.2)
send("run probe")

deadline = time.monotonic() + 40
while time.monotonic() < deadline:
    text = log.read_text(errors="replace")
    if "hardlink verified" in text or "volume test failed" in text:
        break
    time.sleep(0.2)

proc.terminate()
proc.wait(timeout=10)
print("=== serial tail ===", flush=True)
print(log.read_text(errors="replace")[-3000:], flush=True)