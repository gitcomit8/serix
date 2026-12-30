#!/usr/bin/env python3
"""Run after SERIX_TEST_NET=1 make iso. No TAP or external connectivity required."""
import argparse
import socket
import struct
import subprocess
import tempfile
import time
from pathlib import Path

GUEST = bytes.fromhex("525400123456")
PEER = bytes.fromhex("020000000001")
TYPE = bytes.fromhex("88b5")


def read_exact(sock, size):
    data = bytearray()
    while len(data) < size:
        chunk = sock.recv(size - len(data))
        if not chunk:
            raise EOFError("QEMU disconnected")
        data.extend(chunk)
    return data


def exchange(sock, mode):
    for seq in range(20):
        size = 1514 if seq % 2 else 60
        prefix = struct.pack(">I", size)
        payload = bytes([seq]) * (size - 14)
        # OVMF may emit discovery frames before handing control to Serix.
        for _ in range(32 if seq == 0 else 1):
            length, = struct.unpack(">I", read_exact(sock, 4))
            if not 14 <= length <= 65535:
                raise RuntimeError(f"invalid frame length {length}")
            frame = read_exact(sock, length)
            if frame[12:14] == TYPE:
                break
        if frame != PEER + GUEST + TYPE + payload:
            raise RuntimeError(f"unexpected guest frame {seq}")
        if mode == "silent":
            return
        reply = bytes([seq ^ 255]) + payload[1:] if mode == "echo" else payload
        sock.sendall(prefix + GUEST + PEER + TYPE + reply)
        if mode == "corrupt":
            return


def run(args, cpus, mode, directory):
    log = directory / "serial"
    log.write_bytes(b"")
    host, guest = socket.socketpair()
    with host, guest:
        cmd = ["qemu-system-x86_64", "-machine", "q35,accel=tcg", "-cpu", "max",
               "-smp", str(cpus), "-m", "4G", "-display", "none", "-no-reboot",
               "-cdrom", args.iso, "-serial", f"file:{log}"]
        if args.ovmf:
            cmd += ["-drive", f"if=pflash,format=raw,readonly=on,file={args.ovmf}"]
        if mode == "absent":
            cmd += ["-nic", "none"]
        else:
            cmd += ["-netdev", f"socket,id=test,fd={guest.fileno()}", "-device",
                    "virtio-net-pci,disable-legacy=on,netdev=test,mac=52:54:00:12:34:56"]
        # Confirm network discovery coexists with a real block queue.
        mixed = cpus == 4 and mode == "echo"
        if mixed:
            disk = directory / "blank.img"
            with disk.open("wb") as image:
                image.truncate(16 << 20)
            cmd += ["-drive", f"if=none,id=blank,format=raw,file={disk}",
                    "-device", "virtio-blk-pci,disable-legacy=on,drive=blank"]
        proc = subprocess.Popen(cmd, pass_fds=(guest.fileno(),))
        guest.close()
        try:
            deadline = time.monotonic() + 90
            if mode != "absent":
                host.settimeout(60)
                exchange(host, mode)
            while time.monotonic() < deadline and proc.poll() is None:
                text = log.read_text(errors="replace")
                if "rsh>" in text:
                    result = "Some(())" if mode == "echo" else "None"
                    valid = ("virtio-net:" not in text if mode == "absent" else
                             f"virtio-net: exchange {result}" in text)
                    inventory = ("No PCI network controllers detected" if mode == "absent"
                                 else "class=0200 id=1af4:1041 sub=")
                    valid = valid and inventory in text
                    count = int(mixed)
                    disks = f"VFS: {count} block device(s) detected ({count} VirtIO, 0 NVMe)"
                    if valid and "panic" not in text.lower() and disks in text:
                        print(f"PASS {cpus} vCPU {mode}", flush=True)
                        return
                    break
                time.sleep(0.1)
            raise RuntimeError("guest failed boot or network checks")
        except Exception:
            print(log.read_text(errors="replace")[-2000:])
            raise
        finally:
            proc.kill()
            proc.wait()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--iso", default="serix.iso")
    parser.add_argument("--ovmf", help="path to OVMF_CODE_4M.fd")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        for cpus, mode in [(1, "echo"), (4, "echo"), (4, "corrupt"), (4, "silent"), (4, "absent")]:
            run(args, cpus, mode, Path(tmp))
