#!/usr/bin/env python3
"""Disposable Q35 installer and independent UEFI boots. No host block devices."""
import hashlib
import os
from pathlib import Path
import secrets
import shutil
import socket
import struct
import subprocess
import tempfile
import time
import uuid

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

MIB = 1 << 20
ESP = 64 * MIB
SLOT = 192 * MIB
SIZE = 2 * MIB
KERNEL = Path("target/x86_64-unknown-none/release/kernel")


def run(*cmd, **kwargs):
    subprocess.run(cmd, check=True, **kwargs)


def prepare(root, key, name):
    stage = root / "stage"
    run("make", "iso", "data", f"ISO_ROOT={stage}", f"ISO={root}/base.iso",
        f"PAYLOAD_IMG={root}/payload.img", f"PAYLOAD_STAGE={root}/payload",
        f"DATA_IMG={root}/data", env=dict(os.environ, SERIX_BUILD_LABEL="A"))
    run("make", "kernel", env=dict(os.environ, SERIX_BUILD_LABEL="B"))
    shutil.copy(KERNEL, root / "kernel-b")
    pin = root / "pin"
    pin.write_bytes(key.public_key().public_bytes_raw())
    flags = '--cfg curve25519_dalek_backend="serial" --cfg sha2_backend="soft"'
    run("cargo", "build", "-Zbuild-std=core,alloc,compiler_builtins",
        "-Zbuild-std-features=compiler-builtins-mem", "--release", "-p", "kernel",
        "--features", "offline-update", env=dict(os.environ, SERIX_UPDATE_KEY=str(pin),
        SERIX_BUILD_LABEL="installer", SERIX_UPDATE_SLOT=name, RUSTFLAGS=flags))
    shutil.copy(KERNEL, root / "installer")
    with (root / "data").open("rb") as data:
        data.seek(MIB)
        (root / "ext4").write_bytes(data.read(62 * MIB))
    (root / "note").write_bytes(secrets.token_bytes(4096))
    run("debugfs", "-w", "-R", f"write {root}/note /home/ayaan/note", root / "ext4")


def disk_image(root, name, kernel):
    disk, fat, esp = root / "disk", root / "fat", root / "esp"
    guid = uuid.uuid4()
    with disk.open("wb") as f:
        f.truncate(SLOT + SIZE + MIB)
    layout = ("label: gpt\nstart=2048, size=126976, type=linux, name=serix-data\n"
              "start=131072, size=262144, type=uefi, name=serix-a\n"
              f"start=393216, size=4096, type=linux, uuid={guid}, name={name}\n")
    run("sfdisk", "--quiet", disk, input=layout.encode())
    for file, size in [(esp, 128 * MIB), (fat, SIZE)]:
        with file.open("wb") as f:
            f.truncate(size)
        run("mkfs.fat", file)
    run("mcopy", "-i", fat, kernel, "::kernel-b")
    cfg = root / "limine.conf"
    cfg.write_text(f"""timeout: 3

/Trial B
    protocol: limine
    kernel_path: guid({guid}):/kernel-b#{hashlib.blake2b(kernel.read_bytes()).hexdigest()}
    module_path: boot():/boot/payload.img

/Recovery A
    protocol: limine
    kernel_path: boot():/boot/kernel
    module_path: boot():/boot/payload.img
""")
    run("mcopy", "-i", esp, "-s", root / "stage/EFI", root / "stage/boot", cfg, "::")
    with disk.open("r+b") as f:
        f.seek(MIB)
        f.write((root / "ext4").read_bytes())
        f.seek(ESP)
        with esp.open("rb") as source:
            shutil.copyfileobj(source, f)
    return disk, fat.read_bytes()


def installer(root, key, image, version=2, corrupt=False, magic=b"SERIX-X64-FAT-V1"):
    body = struct.pack("<16sQQ", magic, version, len(image)).ljust(448, b"\0") + image
    package = bytearray(key.sign(body) + body)
    if corrupt:
        package[-1] ^= 1
    stage = root / "recovery"
    if not stage.exists():
        shutil.copytree(root / "stage", stage)
        shutil.copy(root / "installer", stage / "boot/kernel")
        (stage / "limine.conf").write_text("""timeout: 0

/Install
    protocol: limine
    kernel_path: boot():/boot/kernel
    module_path: boot():/boot/payload.img
    module_path: boot():/boot/update.bin
""")
    (stage / "boot/update.bin").write_bytes(package)
    iso = root / "installer.iso"
    run("make", "pack-test-iso", f"TEST_STAGE={stage}", f"TEST_ISO={iso}")
    return iso


def boot(root, disk, marker, iso=None, recover=False, cpus=4, prompt="rsh>"):
    log, monitor = root / "serial", root / "monitor"
    log.write_bytes(b"")
    monitor.unlink(missing_ok=True)
    cmd = ["qemu-system-x86_64", "-machine", "q35,accel=tcg", "-cpu", "max",
           "-smp", str(cpus), "-m", "4G", "-display", "none", "-no-reboot", "-nic", "none",
           "-monitor", f"unix:{monitor},server,nowait", "-serial", f"file:{log}",
           "-drive", f"if=none,id=d,format=raw,file={disk}",
           "-device", "virtio-blk-pci,drive=d,disable-legacy=on"]
    if iso:
        cmd += ["-cdrom", str(iso), "-boot", "d"]
    else:
        cmd += ["-drive", "if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd"]
    proc = subprocess.Popen(cmd)
    try:
        if recover:
            time.sleep(12)
            assert "Serix Kernel" not in log.read_text(errors="replace")
            with socket.socket(socket.AF_UNIX) as mon:
                mon.connect(str(monitor))
                for key in ("esc", "end", "ret"):
                    mon.sendall(f"sendkey {key} 100\n".encode())
                    time.sleep(.5)
        end = time.monotonic() + 60
        while proc.poll() is None and time.monotonic() < end:
            text = log.read_text(errors="replace")
            if prompt in text or "panic" in text.lower():
                break
            time.sleep(.15)
        text = log.read_text(errors="replace")
        assert marker in text and prompt in text and "panic" not in text.lower(), text[-1600:]
        print("PASS", marker, flush=True)
    finally:
        proc.kill()
        proc.wait()


def check_data(root, disk):
    with disk.open("rb") as f:
        f.seek(MIB)
        (root / "check").write_bytes(f.read(62 * MIB))
    run("e2fsck", "-fn", root / "check")
    run("debugfs", "-R", f"dump /home/ayaan/note {root}/after", root / "check")
    assert (root / "after").read_bytes() == (root / "note").read_bytes()
    print("PASS home bytes and offline filesystem check", flush=True)


def digest_slots(disk):
    with disk.open("rb") as f:
        f.seek(ESP)
        return hashlib.file_digest(f, "sha256").digest()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        key = Ed25519PrivateKey.generate()
        name = "serix-b-" + secrets.token_hex(12)
        prepare(root, key, name)
        disk, image = disk_image(root, name, root / "kernel-b")
        for signer, opts, reason in [(key, dict(corrupt=True), "signature"),
                                     (Ed25519PrivateKey.generate(), {}, "signature"),
                                     (key, dict(version=1), "version"),
                                     (key, dict(magic=b"OTHER"), "target")]:
            before = digest_slots(disk)
            iso = installer(root, signer, image, **opts)
            boot(root, disk, "[update] rejected " + reason, iso, cpus=1)
            assert digest_slots(disk) == before
        iso = installer(root, key, image)
        boot(root, disk, "[update] verified and installed version 2", iso)
        with disk.open("rb") as f:
            f.seek(SLOT)
            assert f.read(SIZE) == image
        boot(root, disk, "[boot] image B")
        check_data(root, disk)
        broken = root / "broken"
        broken.write_bytes(b"unbootable" * 4096)
        disk, bad = disk_image(root, name, broken)
        iso = installer(root, key, bad, version=3)
        boot(root, disk, "[update] verified and installed version 3", iso)
        boot(root, disk, "[boot] image A", recover=True)
        check_data(root, disk)
