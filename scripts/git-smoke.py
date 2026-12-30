#!/usr/bin/env python3
"""Compare two HTTPS checkouts on a private disk with native host Git."""
import http.server
import os
from pathlib import Path
import runpy
import secrets
import socket
import subprocess
import tempfile
import threading
import time

accounts = runpy.run_path("scripts/accounts-smoke.py")
harness = accounts["harness"]
keyboard = harness["keyboard"]
certificates = runpy.run_path("scripts/ip-smoke.py")["certificates"]


def git(path, *args):
    return subprocess.check_output(["git", "-C", path, *args]).strip()


def repo(root):
    work = root / "work"
    work.mkdir()
    git(work, "init", "-q", "--initial-branch=dev")
    (work / "note.txt").write_text("Serix HTTPS test\n")
    (work / "file.bin").write_bytes(os.urandom(4500))
    git(work, "add", "note.txt", "file.bin")
    git(work, "-c", "user.email=fixture@example.invalid", "-c", "user.name=Fixture",
        "-c", "commit.gpgsign=false", "commit", "-qm", "test: create fixture")
    return work


class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        relative = self.path.removeprefix("/repo/")
        path = (self.server.src / relative).resolve()
        if not path.is_relative_to(self.server.src) or not path.is_file():
            self.send_error(404)
            return
        body = path.read_bytes()
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        if self.server.cut and relative.startswith("objects/"):
            self.server.cut = False
            body = body[:len(body) // 2]
        self.wfile.write(body)


def sessions(root, iso, disk, keys, server):
    with socket.socket(type=socket.SOCK_DGRAM) as clock:
        clock.bind(("127.0.0.1", 24531))
        clock.settimeout(40)
        with harness["guest"](root, [disk], 4, iso=iso, snapshot=False,
                              cpu_model="max,family=25", network=True, uefi=iso is None) as (expect, monitor):
            data, addr = clock.recvfrom(128)
            reply = bytearray(48)
            reply[:2] = b"\x24\x02"
            reply[24:32] = data[40:]
            reply[40:] = (int(time.time() + 2208988800) << 32).to_bytes(8, "big")
            clock.sendto(reply, addr)
            expect("login> ")
            with socket.socket(socket.AF_UNIX) as mon:
                mon.connect(str(monitor))
                harness["monitor_reply"](mon)
                for i, (user, key) in enumerate(keys.items()):
                    keyboard(mon, user)
                    expect("access key> ", i + 1)
                    keyboard(mon, key)
                    expect("home> ", i * 3 + 1)
                    server.cut = True
                    for j, result in enumerate(("Clone failed Transport", "Clone complete")):
                        keyboard(mon, "clone 10.0.2.2:24532 serix.test repo work")
                        text = expect("home> ", i * 3 + j + 2)
                        assert result in text.split("home> ")[-2], text[-700:]
                        assert not server.cut
                    keyboard(mon, "logout")
                    expect("login> ", i + 2)


def verify(root, work, disk, keys):
    part = root / "data.ext4"
    with disk.open("rb") as image:
        image.seek(2048 * 512)
        part.write_bytes(image.read(126976 * 512))
    subprocess.run(["e2fsck", "-fn", part], check=True)
    for name in keys:
        dest = root / name
        dest.mkdir()
        result = subprocess.run(["debugfs", "-R", f"rdump /users/{name}/work {dest}", part],
                                check=True, capture_output=True, text=True)
        for line in result.stderr.splitlines():
            if not line.startswith("debugfs ") and "while changing ownership" not in line:
                raise RuntimeError(line)
        listing = subprocess.check_output(
            ["debugfs", "-R", f"ls -p /users/{name}", part], text=True)
        assert ".clone-" not in listing, listing
        target = dest / "work"
        assert git(work, "rev-parse", "HEAD") == git(target, "rev-parse", "HEAD")
        git(target, "fsck", "--full")
        assert git(target, "status", "--porcelain") == b""
        for file in ("note.txt", "file.bin"):
            assert (work / file).read_bytes() == (target / file).read_bytes()
        print(f"PASS {name} interrupted HTTPS clone, retry, HEAD, fsck and clean checkout")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        work = repo(root)
        ctx = certificates(root)[0]
        keys = {name: secrets.token_hex(16) for name in ("alice", "bob")}
        os.environ.update(SERIX_TIME_PEER="10.0.2.2:24531", SERIX_ACCOUNT_CA=str(root / "ca.der"))
        iso, disk = accounts["image"](root, keys)
        with http.server.HTTPServer(("127.0.0.1", 24532), Handler) as server:
            server.src = work / ".git"
            server.socket = ctx.wrap_socket(server.socket, server_side=True)
            threading.Thread(target=server.serve_forever, daemon=True).start()
            try:
                sessions(root, iso, disk, keys, server)
            finally:
                server.shutdown()
        verify(root, work, disk, keys)
