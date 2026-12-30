#!/usr/bin/env python3
"""Exercise accounts, HTTPS clone and boot fallback on the same disposable disk."""
import http.server
import os
from pathlib import Path
import runpy
import secrets
import tempfile
import threading
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

update = runpy.run_path("scripts/update-smoke.py")
git = runpy.run_path("scripts/git-smoke.py")
accounts = git["accounts"]


def acceptance(root):
    work = git["repo"](root)
    ctx = git["certificates"](root)[0]
    users = {user: secrets.token_hex(16) for user in ("alice", "bob")}
    vault = {user: secrets.token_hex(8) for user in users}
    os.environ.update(SERIX_ACCOUNTS=str(accounts["enrollment"](root, users)),
                      SERIX_TIME_PEER="10.0.2.2:24531", SERIX_ACCOUNT_CA=str(root / "ca.der"))
    key = Ed25519PrivateKey.generate()
    name = "serix-b-" + secrets.token_hex(12)
    update["prepare"](root, key, name)
    disk, image = update["disk_image"](root, name, root / "kernel-b")
    baseline = update["digest_slots"](disk)
    bad = update["installer"](root, key, image, corrupt=True)
    update["boot"](root, disk, "[update] rejected signature", bad, prompt="login> ")
    assert update["digest_slots"](disk) == baseline
    good = update["installer"](root, key, image)
    update["boot"](root, disk, "[update] verified and installed version 2", good, prompt="login> ")
    accounts["exercise"](root, None, disk, 1, users, vault)
    assert "[boot] image B" in (root / "serial").read_text(errors="replace")
    with http.server.HTTPServer(("127.0.0.1", 24532), git["Handler"]) as server:
        server.src = work / ".git"
        server.socket = ctx.wrap_socket(server.socket, server_side=True)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            git["sessions"](root, None, disk, users, server)
        finally:
            server.shutdown()
    accounts["exercise"](root, None, disk, 4, users, vault)
    assert all(s.encode() not in disk.read_bytes() for s in vault.values())
    # Disable the test FAT slot on the private fixture after all guest writes finish.
    with disk.open("r+b") as f:
        f.seek(update["SLOT"])
        f.write(bytes(512))
    update["boot"](root, disk, "[boot] image A", recover=True, prompt="login> ")
    update["check_data"](root, disk)
    git["verify"](root, work, disk, users)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        acceptance(Path(tmp))
