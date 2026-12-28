#!/usr/bin/env python3
"""Linux internal journal interoperability. Run from the repo after make iso data."""
import os
from pathlib import Path
import runpy
import shutil
import socket
import struct
import subprocess
import sys
import tempfile

os.environ["LC_ALL"] = "C"
smoke = runpy.run_path("scripts/userland-smoke.py")


def run(*args, stdin=None, **kwargs):
    result = subprocess.run(args, input=stdin, stdout=subprocess.PIPE,
                            stderr=subprocess.STDOUT, **kwargs)
    if result.returncode:
        raise AssertionError((args, result.stdout[-1500:]))
    return result.stdout


def debug(image, command):
    return run("debugfs", "-R", command, image).split(b"\n", 1)[1]


def replay(copy, **env):
    result = run("cargo", "test", "-p", "fs", "--target", "x86_64-unknown-linux-gnu",
                 "--test", "journal", "--", "--ignored",
                 env=dict(os.environ, SERIX_COPY=str(copy), **env))
    assert b"1 passed" in result


def verify(image, expected):
    assert debug(image, "cat /test_file") == expected
    report = run("e2fsck", "-fn", image)
    assert b"Pass 5" in report and b"WARNING" not in report, report
    print(image.name, report.splitlines()[-1].decode(), flush=True)


def unsupported(work):
    for flags in ("64bit,metadata_csum", "^64bit,metadata_csum", "^64bit,^metadata_csum,fast_commit"):
        image = work / "unsupported"
        with image.open("wb") as f:
            f.truncate(62 << 20)
        run("mkfs.ext4", "-q", "-O", flags, image)
        before = image.read_bytes()
        replay(image, REJECT="1")
        assert image.read_bytes() == before
        print("PASS rejected", flags, flush=True)


def fixture(work, size):
    part = work / "original"
    part.unlink(missing_ok=True)
    with part.open("wb") as f:
        f.truncate(62 << 20)
    run("mkfs.ext4", "-q", "-b", str(size), "-O", "^64bit,^metadata_csum", part)
    old, new = work / "old", work / "new"
    old.write_bytes(b"old-data\n")
    new.write_bytes(b"replayed\n".ljust(size, b"\0"))
    commands = [f"write {old} /test_file", "mkdir /indexed"]
    for i in range(60):
        name = f"name_{i:02d}" + "x" * 68
        commands.append(f"write {old} /indexed/{name}")
    run("debugfs", "-w", "-f", "-", part, stdin=("\n".join(commands)+"\n").encode())
    run("e2fsck", "-fyD", part)
    assert b"Root node dump" in debug(part, "htree_dump /indexed")
    home = int(debug(part, "blocks /test_file").strip())
    journal = list(map(int, debug(part, "blocks <8>").split()))
    run("debugfs", "-w", "-f", "-", part, stdin=f"jo\njw -b {home} {new}\njc\n".encode())
    assert b"commit block" in debug(part, "logdump")
    return part, journal


def compare(work, part, expected):
    linux, ours = work / "linux", work / "serix"
    shutil.copyfile(part, linux)
    shutil.copyfile(part, ours)
    output = run("e2fsck", "-fy", "-E", "journal_only", linux)
    assert b"recovering journal" in output, output
    replay(ours)
    # Force a full repair-capable check only on a separate, unmounted copy.
    repair = work / "repair"
    shutil.copyfile(ours, repair)
    output = run("e2fsck", "-fy", repair)
    assert b"Pass 5" in output and b"MODIFIED" not in output and b"Fix?" not in output, output
    for image in (linux, ours):
        verify(image, expected)
    assert debug(linux, "ls -p /indexed") == debug(ours, "ls -p /indexed")


def cases(work, part, journal, size):
    source = part.read_bytes()
    test = work / "case"

    def patch(*changes):
        data = bytearray(source)
        for index, offset, value in changes:
            start = journal[index] * size + offset
            data[start:start+len(value)] = value
        test.write_bytes(data)

    patch((3, 0, bytes(12)))
    compare(work, test, b"old-data\n")
    if "--guest" in sys.argv:
        guest_check(work, test, b"old-data\n", attempts=1)
    # Append a Linux-format revoke transaction to the debugfs descriptor.
    word = struct.Struct(">I")
    home = source[journal[1]*size+12:journal[1]*size+16]
    header = struct.Struct(">III")
    magic = 0xc03b3998
    revoke = header.pack(magic, 5, 2) + word.pack(20) + home
    revoked = [(0, 40, word.pack(1)), (4, 0, revoke), (5, 0, header.pack(magic, 2, 2))]
    patch(*revoked)
    compare(work, test, b"old-data\n")
    if "--guest" in sys.argv:
        guest_check(work, test, b"old-data\n", attempts=1)
    patch(*revoked[:-1])
    compare(work, test, b"replayed\n")
    descriptor = source[journal[1]*size:journal[1]*size+40]
    patch(*revoked, (6, 0, descriptor), (6, 8, word.pack(3)),
          (7, 0, b"rewrite!\n"), (8, 0, header.pack(magic, 2, 3)))
    compare(work, test, b"rewrite!\n")
    print("PASS committed and incomplete revokes, later rewrite", flush=True)
    # CRC32C is seeded with the UUID for control blocks and UUID+sequence for data.
    def crc(seed, data):
        for byte in data:
            seed ^= byte
            for _ in range(8):
                seed = (seed >> 1) ^ (0x82f63b78 if seed & 1 else 0)
        return seed

    def block(i):
        return bytearray(source[journal[i]*size:(journal[i]+1)*size])

    for version in (2, 3):
        js, desc, data, commit = map(block, range(4))
        js[40:44] = word.pack(8 if version == 2 else 16)
        js[80] = 4
        js[252:256] = bytes(4)
        js[252:256] = word.pack(crc(0xffffffff, js))
        seed = crc(0xffffffff, js[48:64])
        tag = crc(crc(seed, word.pack(1)), data)
        desc[16:52] = bytes(36)
        if version == 2:
            desc[16:20] = word.pack((tag & 0xffff) << 16 | 8)
            desc[22:38] = js[48:64]
        else:
            desc[16:20] = word.pack(8)
            desc[24:28] = word.pack(tag)
            desc[28:44] = js[48:64]
        desc[-4:] = word.pack(crc(seed, desc))
        commit[12:20] = bytes(8)
        commit[16:20] = word.pack(crc(seed, commit))
        changes = [(0, 0, js), (1, 0, desc), (3, 0, commit)]
        patch(*changes)
        compare(work, test, b"replayed\n")
        for i in range(4):
            patch(*changes, (i, 100, b"x"))
            replay(test, REJECT="1")
        print(f"PASS v{version} and bad superblock/descriptor/data/commit checksums", flush=True)
    # The descriptor can be the last block, with payload and commit after wrap.
    patch((0, 28, word.pack(len(journal)-1)), (len(journal)-1, 0, descriptor),
          (1, 0, block(2)), (2, 0, block(3)), (3, 0, bytes(size)))
    compare(work, test, b"replayed\n")
    patch((1, 16, word.pack(9)), (2, 0, bytes(4)))
    compare(work, test, word.pack(magic) + b"ayed\n")
    print("PASS log wrap and escaped magic", flush=True)
    for change in [(1, 0, bytes(4)), (0, 40, struct.pack(">I", 32)), (1, 12, bytes.fromhex("ffffffff")),
                   (1, 12, struct.pack(">I", journal[0])), (1, 16, struct.pack(">I", 32)),
                   (3, 4, struct.pack(">I", 17))]:
        patch(change)
        before = test.read_bytes()
        replay(test, REJECT="1")
        assert test.read_bytes() == before
    if "--guest" in sys.argv:
        # A malformed optional partition must not keep the live root from booting.
        disk = work / "corrupt"
        shutil.copyfile(smoke["DATA"], disk)
        with disk.open("r+b") as f:
            f.seek(1 << 20)
            f.write(test.read_bytes())
        iso = smoke["image_with_module"](work, smoke["PAYLOAD"], cmdline="serix.data=/dev/sda1")
        with smoke["guest"](work, [disk], iso=iso, snapshot=False) as (expect, _):
            boot = expect("rsh> ")
            assert "no data disk" in boot and "/dev/sda1 -> /mnt" not in boot
        with disk.open("rb") as f:
            f.seek(1 << 20)
            assert f.read(len(before)) == before
        print("PASS QEMU corrupt data volume refused, image unchanged", flush=True)
    for fail in (0, size // 512, size // 512 + 1):
        shutil.copyfile(part, test)
        replay(test, FAIL_AT=str(fail), REJECT="1")
        replay(test)
        verify(test, b"replayed\n")
    print("PASS incomplete, malformed, unsupported and interrupted recovery", flush=True)


def guest_check(work, part, expected=b"replayed\n", attempts=2):
    disk = work / "disk"
    shutil.copyfile(smoke["DATA"], disk)
    with disk.open("r+b") as f:
        f.seek(1 << 20)
        f.write(part.read_bytes())
    iso = smoke["image_with_module"](work, smoke["PAYLOAD"], cmdline="serix.data=/dev/sda1")
    for attempt in range(attempts):
        with smoke["guest"](work, [disk], iso=iso, snapshot=False) as (expect, monitor):
            assert "/dev/sda1 -> /mnt" in expect("rsh> ")
            with socket.socket(socket.AF_UNIX) as mon:
                mon.connect(str(monitor))
                smoke["monitor_reply"](mon)
                smoke["keyboard"](mon, "cat /mnt/test_file")
                assert "\n" + expected.decode() in expect("rsh> ", 2)
                smoke["keyboard"](mon, "echo bad > /mnt/test_file")
                expect("rsh> ", 3)
                smoke["keyboard"](mon, "ls /mnt/indexed")
                listing = expect("rsh> ", 4)
                for i in range(60):
                    assert listing.count(f"name_{i:02d}") == 1, listing[-500:]
        copy = work / "unmounted"
        with disk.open("rb") as f:
            f.seek(1 << 20)
            copy.write_bytes(f.read(part.stat().st_size))
        verify(copy, expected)
        assert b"needs_recovery" not in run("dumpe2fs", "-h", copy)
        if attempt == 0:
            backup = work / f"{copy.stat().st_size}-{copy.name}-backup"
            restored = work / "restored"
            restored.unlink(missing_ok=True)
            backup.unlink(missing_ok=True)
            for action, source, destination in (("backup", copy, backup), ("restore", backup, restored)):
                subprocess.run([sys.executable, "scripts/ext4-offline.py", action, source, destination], check=True)
            assert restored.read_bytes() == copy.read_bytes()
            with disk.open("r+b") as output:
                output.seek(1 << 20)
                output.write(restored.read_bytes())
        print("PASS QEMU", attempt+1, expected.strip(), "60/60", flush=True)


with tempfile.TemporaryDirectory() as directory:
    work = Path(directory)
    unsupported(work)
    for size in (1024, 2048, 4096):
        print("Testing", size, flush=True)
        part, journal = fixture(work, size)
        compare(work, part, b"replayed\n")
        if size == 1024:
            cases(work, part, journal, size)
        if "--guest" in sys.argv:
            guest_check(work, part)
