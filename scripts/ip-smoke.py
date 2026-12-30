#!/usr/bin/env python3
"""Run with SERIX_TEST_IP=1 make iso. Peers bind only to loopback."""
import argparse
import socket
import re
import subprocess
import tempfile
import time
from pathlib import Path


def transfer(listener, path, mode):
    conn, _ = listener.accept()
    with conn:
        conn.settimeout(3)
        if conn.recv(3, socket.MSG_WAITALL) != mode:
            raise RuntimeError("wrong transfer request")
        conn.sendall(path.read_bytes()[:2051 if mode == b"cut" else 16384])
        conn.shutdown(socket.SHUT_WR)


def run(args, cpu):
    with tempfile.TemporaryDirectory() as tmp, socket.socket(type=socket.SOCK_DGRAM) as udp, socket.socket() as tcp:
        log = Path(tmp) / "serial"
        log.touch()
        path = Path(tmp) / "fixture.bin"
        path.write_bytes(bytes(i % 251 for i in range(16384)))
        tcp.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        tcp.bind(("127.0.0.1", 24532))
        tcp.listen()
        tcp.settimeout(8)
        udp.bind(("127.0.0.1", 24531))
        udp.settimeout(.1)
        cmd = ["qemu-system-x86_64", "-machine", "q35,accel=tcg", "-cpu", "max",
               "-m", "4G", "-smp", str(cpu), "-display", "none", "-no-reboot",
               "-serial", f"file:{log}", "-cdrom", args.iso, "-netdev", "user,id=n",
               "-device", "virtio-net-pci,disable-legacy=on,netdev=n"]
        if args.ovmf:
            cmd += ["-drive", f"if=pflash,format=raw,readonly=on,file={args.ovmf}"]
        proc = subprocess.Popen(cmd)
        try:
            end = time.monotonic() + 75
            sample = 0
            seen = False
            names = []
            while time.monotonic() < end and proc.poll() is None:
                text = log.read_text(errors="replace")
                if "panic" in text.lower() or "[netcheck] failure" in text:
                    break
                if "rsh>" in text:
                    if seen and names == ["serix", "silent", "silent", "serix"] and "[init] network checks passed" in text and "[netcheck] denied" in text:
                        stamp = re.search(r"\[netcheck\] wall (\d+)", text)
                        if not stamp or not 0 <= int(stamp[1]) - sample < 1000:
                            raise RuntimeError("wall time outside tolerance")
                        print(f"PASS {cpu} CPU socket access, DHCP, UDP, DNS, TCP and SNTP", flush=True)
                        return
                    break
                try:
                    data, peer = udp.recvfrom(2048)
                except TimeoutError:
                    continue
                if len(data) == 48 and data[0] == 0x23:
                    sample = time.time_ns() // 1000000
                    stamp = ((sample << 32) // 1000 + (2208988800 << 32)) % (1 << 64)
                    reply = bytearray(48)
                    reply[:2] = b"\x24\x02"
                    reply[40:] = stamp.to_bytes(8, "big")
                    udp.sendto(reply, peer)
                    reply[24:32] = data[40:]
                    udp.sendto(reply, peer)
                    continue
                if data[12:] in (b"\x05serix\x04test\0\0\1\0\1", b"\x06silent\x04test\0\0\1\0\1"):
                    name = data[13:13 + data[12]].decode()
                    names.append(name)
                    if name == "serix":
                        reply = data[:2] + bytes.fromhex("8180 0001 0001 0000 0000") + data[12:]
                        reply += bytes.fromhex("c00c 0001 0001 0000003c 0004 0a000202")
                        udp.sendto(reply, peer)
                        if len(names) == 4:
                            transfer(tcp, path, b"cut")
                            transfer(tcp, path, b"get")
                    continue
                if data != b"Serix UDP":
                    raise RuntimeError("incorrect UDP data")
                udp.sendto(b"UDP reply", peer)
                seen = True
            raise RuntimeError(log.read_text(errors="replace")[-1500:])
        finally:
            proc.kill()
            proc.wait()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--iso", default="serix.iso")
    parser.add_argument("--ovmf")
    args = parser.parse_args()
    for cpu in (1, 4):
        run(args, cpu)
