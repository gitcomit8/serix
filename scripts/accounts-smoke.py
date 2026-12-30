#!/usr/bin/env python3
"""Build a two-account image and exercise private homes on a disposable disk."""
import hashlib
import os
import runpy
import secrets
import socket
import subprocess
import tempfile
from pathlib import Path

harness = runpy.run_path("scripts/userland-smoke.py")
keyboard = harness["keyboard"]


def enrollment(root, accounts):
    records = bytearray()
    for name, key in accounts.items():
        user = name.encode().ljust(16, b"\0")
        records += user + hashlib.sha256(b"serix-login-v1" + user + key.encode()).digest()
    manifest = root / "accounts"
    manifest.write_bytes(records)
    return manifest


def image(root, accounts):
    manifest = enrollment(root, accounts)
    iso, disk = root / "accounts.iso", root / "data.img"
    subprocess.run(["make", "iso", "data", f"DATA_IMG={disk}", f"ISO={iso}",
                    f"ISO_ROOT={root}/stage"], env=dict(os.environ, SERIX_ACCOUNTS=str(manifest)),
                   check=True)
    return iso, disk


def exercise(root, iso, disk, cpus, accounts, vault):
    with harness["guest"](root, [disk], cpus, iso=iso, snapshot=False,
                          uefi=iso is None, cpu_model="max,family=25") as (expect, monitor):
        expect("login> ")
        with socket.socket(socket.AF_UNIX) as mon:
            mon.connect(str(monitor))
            harness["monitor_reply"](mon)
            prompt = 0
            logins = 1
            prompts = 0

            def credential(op, secret, expected):
                nonlocal prompt, prompts
                keyboard(mon, op)
                prompts += 1
                expect("credential> ", prompts)
                keyboard(mon, secret)
                prompt += 1
                text = expect("home> ", prompt).split("home> ")[-2]
                assert expected in text and secret not in text

            def command(line, result):
                nonlocal prompt
                keyboard(mon, line)
                prompt += 1
                text = expect("home> ", prompt).split("home> ")[-2]
                assert result in text, text[-300:]

            keyboard(mon, "alice")
            expect("access key> ")
            keyboard(mon, accounts["bob"])
            expect("Login denied")
            logins += 1
            expect("login> ", logins)
            for name, other in [("alice", "bob"), ("bob", "alice"), ("alice", "bob")]:
                keyboard(mon, name)
                expect("access key> ", logins)
                keyboard(mon, accounts[name])
                prompt += 1
                text = expect("home> ", prompt)
                assert f"Logged in as {name}" in text.split("login> ")[-1]
                if cpus == 1:
                    command(f"put note {name}only", "Saved")
                    credential("store", vault[name], "Credential OK")
                credential("verify", vault[name], "Credential OK")
                credential("verify", vault[other], "Credential denied")
                command(f"cat ../{other}/.credential", "Denied")
                command("cat note", f"{name}only")
                command(f"cat ../{other}/note", "Denied")
                command(f"cat /mnt/users/{other}/note", "Denied")
                command(f"put ../{other}/note bad", "Denied")
                keyboard(mon, "logout")
                logins += 1
                text = expect("login> ", logins)
                assert all(key not in text for key in accounts.values())
                assert "Session failed" not in text
    print(f"PASS {cpus} CPU login, logout home and credential isolation", flush=True)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as work:
        root = Path(work)
        accounts = {user: secrets.token_hex(16) for user in ("alice", "bob")}
        vault = {name: secrets.token_hex(8) for name in accounts}
        iso, disk = image(root, accounts)
        for cpus in (1, 4):
            exercise(root, iso, disk, cpus, accounts, vault)
            raw = disk.read_bytes()
            assert all(secret.encode() not in raw for secret in vault.values())
