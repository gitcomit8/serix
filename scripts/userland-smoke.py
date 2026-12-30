#!/usr/bin/env python3
"""Run after make iso data. All disk mutations use private copies."""
import os
import re
import shutil
import socket
import sys
import subprocess
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path

PAYLOAD = Path("payload.img")
DATA = Path("data.img")


@contextmanager
def guest(work, disks, cpus=4, iso="serix.iso", *, power_cycle=False, usb_keyboard=False, uefi=False, snapshot=True, cpu_model="max", network=False):
    log = work / "serial"
    log.write_text("")
    monitor = work / "monitor"
    cmd = ["qemu-system-x86_64", "-machine", "q35,accel=tcg", "-cpu", cpu_model,
           "-m", "4G", "-smp", str(cpus), "-boot", "d" if iso else "c",
           "-device", "intel-iommu", "-no-reboot", "-display", "none",
           "-serial", f"file:{log}", "-monitor", f"unix:{monitor},server,nowait"]
    if iso:
        cmd += ["-cdrom", str(iso)]
    if network:
        cmd += ["-netdev", "user,id=n", "-device", "virtio-net-pci,disable-legacy=on,netdev=n"]
    if power_cycle:
        cmd.remove("-no-reboot")
    if usb_keyboard:
        cmd[2] += ",i8042=off"
        cmd += ["-device", "qemu-xhci,id=xhci", "-device", "usb-kbd,bus=xhci.0,id=kbd"]
    if uefi:
        code = Path(os.getenv("SERIX_OVMF_CODE", "/usr/share/OVMF/OVMF_CODE_4M.fd"))
        variables = Path(os.getenv("SERIX_OVMF_VARS", "/usr/share/OVMF/OVMF_VARS_4M.fd"))
        private_vars = work / "ovmf-vars.fd"
        shutil.copyfile(variables, private_vars)
        cmd += ["-drive", f"if=pflash,format=raw,readonly=on,file={code}",
                "-drive", f"if=pflash,format=raw,file={private_vars}"]
    for i, disk in enumerate(disks):
        cmd += ["-drive", f"file={disk},if=none,format=raw,id=d{i},snapshot={'on' if snapshot else 'off'}",
                "-device", f"virtio-blk-pci,drive=d{i},disable-legacy=on"]
    proc = subprocess.Popen(cmd)

    def expect(marker, count=1):
        deadline = time.monotonic() + 40
        while time.monotonic() < deadline:
            text = log.read_text(errors="replace")
            if proc.poll() is not None or re.search(r"panic|KERNEL OOPS|double fault", text, re.I):
                break
            if text.count(marker) >= count:
                return text
            time.sleep(.05)
        raise AssertionError(f"waiting for {marker!r} x{count}\n{text[-1600:]}")

    try:
        yield expect, monitor
        if power_cycle:
            assert proc.wait(timeout=10) == 0
            assert "[power] Shutting down" in log.read_text(errors="replace")
    finally:
        proc.terminate()
        proc.wait(timeout=10)


def monitor_reply(mon):
    mon.settimeout(10)
    reply = bytearray()
    while not reply.endswith(b"(qemu) "):
        chunk = mon.recv(4096)
        if not chunk:
            raise AssertionError("QEMU monitor closed before prompt")
        reply.extend(chunk)


def keyboard(mon, line):
    special = {":": "shift-semicolon", ".": "dot", "_": "shift-minus", " ": "spc", "/": "slash", "-": "minus", "\n": "ret",
               "$": "shift-4", "?": "shift-slash", "|": "shift-backslash", ">": "shift-dot",
               "<": "shift-comma", "&": "shift-7", ";": "semicolon"}
    for char in line + "\n":
        key = special.get(char, "shift-" + char.lower() if char.isupper() else char)
        mon.sendall(f"sendkey {key} 15\n".encode())
        monitor_reply(mon)
        time.sleep(.06)


def replace_file(work, path, replacement=None, root=False, data=False):
    start, length = (34816, 159744) if root else (2048, 32768)
    if data:
        start, length = 2048, 126976
    disk = work / ("data.img" if data else "modified.img")
    part = work / "part.img"
    shutil.copyfile(DATA if data else PAYLOAD, disk)
    with disk.open("r+b") as image:
        image.seek(start * 512)
        part.write_bytes(image.read(length * 512))
        commands = [f"rm {path}"]
        if replacement:
            commands.append(f"write {replacement} {path}")
        for command in commands:
            subprocess.run(["debugfs", "-w", "-R", command, part],
                           check=True, capture_output=True)
        image.seek(start * 512)
        image.write(part.read_bytes())
    return disk


def image_with_module(work, module, *, cmdline=None):
    iso = work / "test.iso"
    stage = work / "iso-root"
    if not stage.exists():
        shutil.copytree("iso_root", stage)
    config = Path("limine.conf").read_text()
    destination = stage / "boot/payload.img"
    if module is None:
        config = "\n".join(line for line in config.splitlines() if "module_path:" not in line)
        destination.unlink(missing_ok=True)
    else:
        shutil.copyfile(module, destination)
    if cmdline is not None:
        config = config.replace(
            "kernel_path: boot():/boot/kernel",
            f"kernel_path: boot():/boot/kernel\n    cmdline: {cmdline}",
        )
    (stage / "limine.conf").write_text(config.rstrip() + "\n")
    subprocess.run(["make", "pack-test-iso", f"TEST_STAGE={stage}", f"TEST_ISO={iso}"],
                   check=True, stdout=subprocess.DEVNULL)
    return iso


def test_console_power(work):
    with guest(work, [], power_cycle=True) as (expect, monitor):
        expect("rsh> ")
        with socket.socket(socket.AF_UNIX) as mon:
            mon.settimeout(10)
            mon.connect(str(monitor))
            monitor_reply(mon)
            keyboard(mon, "echo Ayaan")
            expect("rsh> ", 2)
            keyboard(mon, "clear")
            serial = expect("rsh> ", 3)
            assert re.search(r"\x1b\[2J\x1b\[(?:1;1)?Hrsh> ", serial)
            frame = work / "clear.ppm"
            mon.sendall(f"screendump {frame}\n".encode())
            monitor_reply(mon)
            fmt, size, depth, pixels = frame.read_bytes().split(b"\n", 3)
            width, height = map(int, size.split())
            assert fmt == b"P6" and depth == b"255" and len(pixels) == width * height * 3
            # Only the prompt may occupy the first 5 cells of the first 8x16 row.
            pitch = width * 3
            assert any(pixels[:16 * pitch]) and not any(pixels[16 * pitch:])
            for y in range(16):
                assert not any(pixels[y * pitch + 40 * 3:(y + 1) * pitch])
            keyboard(mon, "reboot")
            expect("[power] Rebooting")
            expect("[init] ext4d ready", 2)
            expect("rsh> ", 4)
            keyboard(mon, "shutdown")
    print("PASS serial and framebuffer clear, guest reboot and poweroff", flush=True)


def snapshots(text):
    pattern = (r"\[reap\] pid=(\d+) free_frames=(\d+) stack_va=(\d+) "
               r"cached=(\d+) fds=(\d+) io=(\d+) last=(\d+)")
    return {int(pid): tuple(map(int, values))
            for pid, *values in re.findall(pattern, text)}


def check_cleanup(rows):
    assert len(rows) >= 2, rows
    frames = [row[0] for row in rows]
    assert max(frames) - min(frames) <= 4, frames
    assert len({row[1:] for row in rows}) == 1, rows
    assert rows[0][2] > 0 and rows[0][-2:] == (0, 1), rows[0]


def test_reclamation(work, cpus):
    with guest(work, [], cpus) as (expect, monitor):
        expect("rsh> ")
        with socket.socket(socket.AF_UNIX) as mon:
            mon.connect(str(monitor))
            monitor_reply(mon)
            free_counts = []
            for n in range(2, 52):
                keyboard(mon, "run hello Ayaan")
                text = expect("rsh> ", n)
                assert "Hello, Ayaan! argc=2" in text.split("rsh> ")[-2]
                reclaimed = re.findall(r"\[reap\] pid=\d+ free_frames=(\d+)", text)
                assert len(reclaimed) == n - 1, text[-1000:]
                free_counts.append(int(reclaimed[-1]))
            rows = list(snapshots(text).values())
            assert len(rows) == 50 and "restarting" not in text
            check_cleanup(rows)
            print(f"post-reap {cpus} CPU (frames, stack VA, cache, fds, io, last) {rows[-1]}")
            print(f"PASS {cpus} CPU reclamation: 50 starts, free frames "
                  f"{min(free_counts)}..{max(free_counts)}", flush=True)


def test_background_jobs(work):
    with guest(work, [], 1) as (expect, monitor):
        boot = expect("rsh> ")
        if "rsh - Serix shell" not in boot:
            return
        with socket.socket(socket.AF_UNIX) as mon:
            mon.connect(str(monitor))
            monitor_reply(mon)
            keyboard(mon, "start cat")
            text = expect("rsh> ", 2)
            pid = int(re.search(r"started cat \(pid (\d+)\)", text).group(1))
            # A background reader receives EOF and is reaped while rsh is idle.
            expect(f"[reap] pid={pid}")
            keyboard(mon, "jobs")
            assert f"{pid} done 0 cat" in expect("rsh> ", 3)
            keyboard(mon, f"wait {pid}")
            assert f"{pid} exited 0" in expect("rsh> ", 4)
            keyboard(mon, f"wait {pid}")
            assert "unknown job" in expect("rsh> ", 5)
            keyboard(mon, "start false")
            expect("rsh> ", 6)
            keyboard(mon, "wait")
            assert "exited 1" in expect("rsh> ", 7)
            keyboard(mon, "echo $?")
            assert "\n1\n" in expect("rsh> ", 8).split("rsh> ")[-2]
            keyboard(mon, "start missing")
            assert "not found" in expect("rsh> ", 9)
            keyboard(mon, "jobs")
            assert "no jobs" in expect("rsh> ", 10).split("rsh> ")[-2]
    print("PASS background jobs, idle reaping, EOF and wait status", flush=True)


def test_threads(work):
    for cpus in (1, 4):
        with guest(work, [], cpus) as (expect, monitor):
            expect("rsh> ")
            with socket.socket(socket.AF_UNIX) as mon:
                mon.connect(str(monitor))
                monitor_reply(mon)
                keyboard(mon, "threadcheck")
                result = expect("rsh> ", 2)
                assert "[thread] clone and join selftest complete" in result
                assert "[thread] orphan retained its shared address space" in result
                assert result.count("[thread] shared memory and selected read capability verified") == 2
                rows = snapshots(result)
                pairs = re.findall(r"\[CLONE\] parent=(\d+) child=(\d+)", result)
                assert len(pairs) == 3, pairs
                for _, child in pairs[:2]:
                    assert rows[int(child)][-1] == 0
                parent, child = map(int, pairs[-1])
                assert rows[parent][-1] == 0 and rows[child][-1] == 1
                assert rows[child][0] > rows[parent][0]
                assert result.count("clone stack overlaps a live task") == 2
                assert rows[int(pairs[0][1])] == rows[int(pairs[1][1])]
                keyboard(mon, "echo $?")
                assert "\n0\n" in expect("rsh> ", 3).split("rsh> ")[-2]
        print(f"PASS {cpus} CPU shared-address-space clone and join", flush=True)


def test_booted_diagnostics(work):
    with guest(work, []) as (expect, monitor):
        expect("rsh> ")
        with socket.socket(socket.AF_UNIX) as mon:
            mon.connect(str(monitor))
            monitor_reply(mon)
            keyboard(mon, "processcheck")
            result = expect("rsh> ", 2)
            assert "spawn descriptor cursor and process selftest complete" in result
            keyboard(mon, "cat /bin/core | cat > /tmp/serix-selftest-copy")
            expect("rsh> ", 3)
            keyboard(mon, "selftest")
            assert "[probe] selftest complete" in expect("rsh> ", 4)
    print("PASS booted ISO processcheck and selftest", flush=True)


def test_signals(work):
    spin = work / "spin"
    subprocess.run(["as", "--64", "-o", work / "spin.o"], check=True,
                   input=b".global _start\n_start: jmp _start\n")
    subprocess.run(["ld", "-Ttext=0x200000", "-o", spin, work / "spin.o"], check=True)
    iso = image_with_module(work, replace_file(work, "/usr/bin/spin", spin, root=True))
    for cpus in (1, 4):
        with guest(work, [], cpus, iso=iso) as (expect, monitor):
            expect("rsh> ")
            with socket.socket(socket.AF_UNIX) as mon:
                mon.connect(str(monitor))
                monitor_reply(mon)
                keyboard(mon, "run hello Ayaan")
                baseline = expect("rsh> ", 2)
                assert len(snapshots(baseline)) == 1
                count = 2
                for name, signal, status in [("sleep 10000", 15, 143), ("spin", 9, 137)]:
                    keyboard(mon, "start " + name)
                    count += 1
                    result = expect("rsh> ", count)
                    pid = re.findall(r"started \S+ \(pid (\d+)\)", result)[-1]
                    keyboard(mon, f"kill {pid} {signal}")
                    count += 1
                    expect("rsh> ", count)
                    keyboard(mon, f"wait {pid}")
                    count += 1
                    assert f"{pid} exited {status}" in expect("rsh> ", count).split("rsh> ")[-2]
                keyboard(mon, "run hello Ayaan")
                rows = list(snapshots(expect("rsh> ", count + 1)).values())
                assert len(rows) == 4, rows
                check_cleanup(rows)
                count += 1
                keyboard(mon, "kill 1 9")
                assert "kill failed" in expect("rsh> ", count + 1).split("rsh> ")[-2]
        print(f"PASS {cpus} CPU termination of timer-sleeping and CPU-bound children", flush=True)


def test_fork(work):
    for cpus in (1, 4):
        with guest(work, [], cpus) as (expect, monitor):
            expect("rsh> ")
            with socket.socket(socket.AF_UNIX) as mon:
                mon.connect(str(monitor))
                monitor_reply(mon)
                commands = [
                    ("fork hello Ayaan", "Hello, Ayaan! argc=2"), ("echo $?", "\n0\n"),
                    ("fork false", "[reap]"), ("echo $?", "\n1\n"),
                    ("fork missing", "not found"), ("echo $?", "\n127\n"),
                    ("echo alive", "\nalive\n"),
                ]
                for n, (command, marker) in enumerate(commands, 2):
                    keyboard(mon, command)
                    result = expect("rsh> ", n)
                    assert marker in result.split("rsh> ")[-2]
                children = re.findall(r"\[FORK\] parent=(\d+) child=(\d+)", result)
                assert len(children) == 3 and len({parent for parent, _ in children}) == 1
                for _, pid in children:
                    assert f"[reap] pid={pid}" in result
        print(f"PASS {cpus} CPU fork, child exec, independent parent and wait status", flush=True)


def test_zombie_resources(work):
    for cpus in (1, 4):
        with guest(work, [], cpus) as (expect, monitor):
            boot = expect("rsh> ")
            shell = int(re.findall(r"\[SPAWN\] pid=(\d+)", boot)[-1])
            with socket.socket(socket.AF_UNIX) as mon:
                mon.connect(str(monitor))
                monitor_reply(mon)
                keyboard(mon, "start sleep 2500")
                result = expect("rsh> ", 2)
                child = int(re.search(r"started sleep \(pid (\d+)\)", result)[1])
                keyboard(mon, "exec sleep 5000")
                result = expect(f"[reap] pid={child}")
                assert f"[EXEC] pid={shell}" in result and f"[reap] pid={shell}" not in result
                result = expect("rsh> ", 3)
                assert f"[reap] pid={shell}" in result and "rsh exited 0, restarting" in result
        print(f"PASS {cpus} CPU early zombie resource reclamation with retained parent status", flush=True)


def test_timers(work):
    for cpus in (1, 4):
        with guest(work, [], cpus) as (expect, monitor):
            expect("rsh> ")
            with socket.socket(socket.AF_UNIX) as mon:
                mon.connect(str(monitor))
                monitor_reply(mon)
                commands = [
                    ("sleep 0", "[reap]"), ("echo $?", "\n0\n"),
                    ("start sleep 3000", "started sleep"), ("jobs", "running"),
                    ("echo awake", "\nawake\n"), ("wait", "[reap]"),
                    ("echo $?", "\n0\n"), ("sleep 100", "[reap]"),
                    ("echo $?", "\n0\n"), ("ticks", "[reap]"),
                ]
                for n, (command, marker) in enumerate(commands, 2):
                    keyboard(mon, command)
                    assert marker in expect("rsh> ", n).split("rsh> ")[-2]
        print(f"PASS {cpus} CPU clock, foreground and background timer sleep", flush=True)


def test_exec(work):
    for cpus in (1, 4):
        with guest(work, [], cpus) as (expect, monitor):
            boot = expect("rsh> ")
            shell = int(re.findall(r"\[SPAWN\] pid=(\d+)", boot)[-1])
            with socket.socket(socket.AF_UNIX) as mon:
                mon.connect(str(monitor))
                monitor_reply(mon)
                commands = [
                    ("exec missing", "not found"), ("echo $?", "\n127\n"),
                    ("exec /system/services/policyd", "permission denied"),
                    ("echo $?", "\n126\n"),
                    ("exec hello Ayaan", "Hello, Ayaan! argc=2"),
                ]
                for n, (command, marker) in enumerate(commands, 2):
                    keyboard(mon, command)
                    result = expect("rsh> ", n)
                    assert marker in result.split("rsh> ")[-2]
                assert f"[EXEC] pid={shell}" in result and f"[reap] pid={shell}" in result
                assert "rsh exited 0, restarting" in result
                keyboard(mon, "exec false")
                result = expect("rsh> ", 7)
                assert "rsh exited 1, restarting" in result
                check_cleanup(list(snapshots(result).values()))
        print(f"PASS {cpus} CPU native exec, PID preservation, failure rollback and respawn", flush=True)


def test_persistent_namespaces(work):
    disk = work / "fhs-data.img"
    subprocess.run(["make", "data", f"DATA_IMG={disk}"], check=True)
    # Seed stale volatile state, including a nested directory, for the boot purge.
    part = work / "fhs-part.img"
    with disk.open("rb") as image:
        image.seek(2048 * 512)
        part.write_bytes(image.read(126976 * 512))
    seed = work / "stale-inner"
    seed.write_text("stale\n")
    script = work / "seed.fs"
    script.write_text(f"mkdir /tmp/stale-dir\nwrite {seed} /tmp/stale-dir/inner\n")
    subprocess.run(["debugfs", "-w", "-f", str(script), str(part)], check=True, capture_output=True)
    ls = subprocess.run(["debugfs", "-R", "ls -l /tmp", str(part)], capture_output=True, text=True).stdout
    assert "stale-dir" in ls, f"seed failed: {ls!r}"
    with disk.open("r+b") as image:
        image.seek(2048 * 512)
        image.write(part.read_bytes())
    with guest(work, [disk], power_cycle=True, snapshot=False) as (expect, monitor):
        boot = expect("rsh> ")
        assert "/mnt/home -> /home" in boot and "/mnt/tmp -> /tmp" in boot
        assert "[init] purged 2 stale /tmp entries" in boot, boot[-2000:]
        with socket.socket(socket.AF_UNIX) as mon:
            mon.connect(str(monitor))
            monitor_reply(mon)
            commands = [
                ("ls /home", "\nayaan\n"),
                ("ls /home/config", "\nayaan\n"),
                ("echo persisted > /home/ayaan/probe", "[reap]"),
                ("sync >> /home/ayaan/probe", "[reap]"),
                ("cat /mnt/home/ayaan/probe", "\npersisted\nsynced\n"),
                ("echo disk > /tmp/probe", "[reap]"),
                ("cat /mnt/tmp/probe", "\ndisk\n"),
            ]
            for n, (command, marker) in enumerate(commands, 2):
                keyboard(mon, command)
                assert marker in expect("rsh> ", n).split("rsh> ")[-2]
            keyboard(mon, "reboot")
            expect("rsh> ", 9)
            keyboard(mon, "cat /home/ayaan/probe")
            assert "\npersisted\nsynced\n" in expect("rsh> ", 10).split("rsh> ")[-2]
            keyboard(mon, "ls /tmp")
            assert "probe" not in expect("rsh> ", 11).split("rsh> ")[-2]
            keyboard(mon, "shutdown")
    with disk.open("rb") as image:
        image.seek(2048 * 512)
        part.write_bytes(image.read(126976 * 512))
    result = subprocess.run(["e2fsck", "-fn", str(part)], capture_output=True, text=True)
    assert result.returncode == 0, (result.stdout + result.stderr)[-500:]
    print("PASS persistent home across reboot, disk-backed tmp purged recursively, e2fsck clean", flush=True)


def test_data_provisioning(work):
    disk = work / "prov-data.img"
    subprocess.run(["bash", "-c",
        f'truncate -s 64M "{disk}" && '
        'printf \'label: gpt\\nstart=2048, size=126976, type=linux, name="serix-data"\\n\' '
        f'| sfdisk --quiet "{disk}" && '
        'mke2fs -q -F -t ext4 -b 1024 -O ^has_journal,^64bit,^metadata_csum,^dir_index '
        f'-E offset=1048576 "{disk}" 63488'], check=True)
    with guest(work, [disk], snapshot=False, power_cycle=True) as (expect, monitor):
        boot = expect("rsh> ")
        for marker in ("/dev/sda1 -> /mnt", "/mnt/home -> /home", "/mnt/tmp -> /tmp"):
            assert marker in boot, boot[-2000:]
        with socket.socket(socket.AF_UNIX) as mon:
            mon.connect(str(monitor))
            monitor_reply(mon)
            for n, (command, marker) in enumerate([
                ("ls /home", "ayaan"),
                ("ls /home/bin", "ayaan"),
                ("ls /home/config", "ayaan"),
                ("ls /home/cache", "ayaan"),
                ("ls /home/data", "ayaan"),
            ], 2):
                keyboard(mon, command)
                assert marker in expect("rsh> ", n).split("rsh> ")[-2], command
            keyboard(mon, "reboot")
            expect("rsh> ", 7)
            keyboard(mon, "ls /home")
            out = expect("rsh> ", 8).split("rsh> ")[-2]
            assert out.count("ayaan") == 1, out
            keyboard(mon, "shutdown")
    part = work / "prov-part.img"
    with disk.open("rb") as image:
        image.seek(2048 * 512)
        part.write_bytes(image.read(126976 * 512))
    result = subprocess.run(["e2fsck", "-fn", str(part)], capture_output=True, text=True)
    assert result.returncode == 0, (result.stdout + result.stderr)[-500:]
    print("PASS empty named data volume provisioned idempotently, e2fsck clean", flush=True)


def test(work):
    test_threads(work)
    test_booted_diagnostics(work)
    test_signals(work)
    test_fork(work)
    test_zombie_resources(work)
    test_timers(work)
    test_exec(work)
    test_persistent_namespaces(work)
    test_data_provisioning(work)
    test_background_jobs(work)
    test_console_power(work)
    for cpus in (1, 4):
        test_reclamation(work, cpus)
    with guest(work, []) as (expect, monitor):
        boot = expect("rsh> ")
        assert boot.count("[SPAWN]") == 4 and "kshell" not in boot
        assert "/dev/live2 -> / (read-only)" in boot and "no data disk" in boot
        assert boot.index("ext4d ready") < boot.index("policy applied")
        commands = [
            ("ls -i /bin", " core"), ("ls -i /ubin", " hello"),
            ("ls -i /system/bin", " core"), ("ls /usr/bin", "\nrsh\n"),
            ("ls /", "\nsystem\n"), ("ls /system/services", "\npolicyd\n"), ("ls /tmp", "ls /tmp"), ("echo $?", "\n0\n"),
            ("ls /root", "ls /root"), ("echo $?", "\n0\n"),
            ("ls /mnt", "ls /mnt"), ("run hello Ayaan", "Hello, Ayaan! argc=2"),
            ("run hello Ayaan again", "Hello, Ayaan! argc=3"),
            ("run missing", "not found"), ("echo $?", "\n127\n"),
            ("exit 7", "rsh exited 7, restarting"),
        ]
        if "rsh - Serix shell" in boot:
            commands[:0] = [
                ("pwd", "\n/\n"), ("cd bin", "cd bin"), ("pwd", "\n/bin\n"),
                ("ls", "\ncore\n"), ("ls", "\ncore\n"), ("cd ../usr/bin", "cd ../usr/bin"),
                ("pwd", "\n/usr/bin\n"), ("ls", "\nhello\n"), ("run ls /bin", "\ncore\n"),
                ("cd ../../..", "outside root"), ("pwd", "\n/usr/bin\n"),
                ("run /system/services/policyd", "permission denied"), ("echo $?", "\n126\n"),
                ("run ../hello", "permission denied"), ("cd /", "cd /"),
                ("set name Ayaan", "set name"), ("echo $name", "\nAyaan\n"),
                ("env | wc", "\n1 1 6\n"),
                ("export name", "export name"),
                ("env | cat", "\nname=Ayaan\n"),
                ("set name second", "set name"),
                ("env", "\nname=second\n"),
                ("unset name", "unset name"),
                ("env | wc", "\n1 1 6\n"),
                ("false", "[reap]"), ("echo $?", "\n1\n"),
                ("true", "[reap]"), ("echo $?", "\n0\n"),
                ("echo hello world > /tmp/words", "[reap]"),
                ("cd /tmp", "cd /tmp"),
                ("run env", "\nPWD=/tmp\n"),
                ("wc words", "\n1 2 12\n"),
                ("cat words | wc", "\n1 2 12\n"),
                ("cd /", "cd /"),
                ("run hello Ayaan | cat", "Hello, Ayaan! argc=2"),
                ("ls /bin > /tmp/list", "[reap]"), ("cat /tmp/list", "\ncore\n"),
                ("echo hi >> /tmp/list", "[reap]"), ("cat /tmp/list", "\nhi\n"),
                ("echo no > /bin/core", "redirection failed"),
                ("echo hi | | cat", "empty pipeline stage"),
                ("echo hi >", "expected redirection file"),
                ("echo hi | missing", "[reap]"),
                ("echo $?", "\n127\n"),
                ("echo ready | cat | cat", "\nready\n"),
                ("false || echo recovery", "\nrecovery\n"),
                ("false && echo skipped; echo $?", "\n1\n"),
                ("set name fresh; echo $name", "\nfresh\n"),
                ("cat < /tmp/words | wc", "\n1 2 12\n"),
                ("echo ok 2> /tmp/stderr", "\nok\n"),
                ("wc /tmp/stderr", "\n0 0 0\n"),
                ("cat | missing", "not found"), ("echo $?", "\n127\n"),
            ]
        commands += [("exit", "rsh exited 0, restarting")] * int(os.getenv("RESPAWNS", "0"))
        with socket.socket(socket.AF_UNIX) as mon:
            mon.connect(str(monitor))
            monitor_reply(mon)
            core_inode = None
            for n, (command, result) in enumerate(commands, 2):
                keyboard(mon, command)
                output = expect("rsh> ", n).split("rsh> ")[-2]
                # Kernel process diagnostics may interrupt a userspace write, even
                # between a word and its newline. Check the full output as well
                # as the text with only complete process diagnostic records removed.
                shell_output = re.sub(
                    r"\[(?:SPAWN|reap)\] pid=\d+ [^\n]*\n|\[SYSCALL\] SYS_EXIT status=-?\d+\n",
                    "", output,
                )
                assert result in output or result in shell_output, output
                if command == "ls -i /bin":
                    inos = re.findall(r"^(\d+) (?:ls|cat|echo|core)$", output, re.M)
                    assert len(inos) == 4 and len(set(inos)) == 1, output
                    core_inode = inos[0]
                if command == "ls -i /ubin":
                    inos = re.findall(r"^(\d+) (?:core|ls|cat|echo|env|wc|true|false|hello|sleep|ticks)$", output, re.M)
                    assert len(inos) == 11 and set(inos) == {core_inode}, output
                if command == "ls -i /system/bin":
                    assert re.findall(r"^(\d+) core$", output, re.M) == [core_inode], output
    print("PASS normal boot, shell commands and respawn", flush=True)
    for disks, check in [([], "no data disk"), ([DATA], "/dev/sda1 -> /mnt")]:
        with guest(work, disks, 1) as (expect, _):
            boot = expect("rsh> ")
            assert "/dev/live2 -> / (read-only)" in boot and check in boot
        print("PASS", check, flush=True)
    for path, replacement, reason in [
        (None, None, "no ext2 partition"), ("/SERIX.MRK", None, "no ext2 partition"),
        ("/system/services/init", "payload/bootstrap/SERIX.MRK", "invalid /system/services/init"),
        ("/system/services/ext4d", None, "invalid /system/services/ext4d"),
    ]:
        module = replace_file(work, path, replacement) if path else None
        with guest(work, [DATA, PAYLOAD], iso=image_with_module(work, module)) as (expect, _):
            boot = expect("recovery kshell ready")
            assert boot.count(reason) == 3 and "[SPAWN]" not in boot
        print("PASS recovery", path or "without payload", flush=True)
    probe = "target/x86_64-unknown-none/release/examples/volumetest"
    test_data = replace_file(work, "/probe", "payload/bootstrap/SERIX.MRK", data=True)
    test_payload = replace_file(work, "/usr/bin/probe", probe, root=True)
    with guest(work, [test_data], iso=image_with_module(work, test_payload)) as (expect, monitor):
        expect("rsh> ")
        with socket.socket(socket.AF_UNIX) as mon:
            mon.connect(str(monitor))
            monitor_reply(mon)
            for n, (command, marker) in enumerate([
                ("echo hi > /mnt/streamtest", "[reap]"),
                ("cat /mnt/streamtest", "\nhi\n"),
                ("echo again >> /mnt/streamtest", "[reap]"),
                ("cat /mnt/streamtest", "\nhi\nagain\n"),
                ("echo short > /mnt/streamtest", "[reap]"),
                ("cat /mnt/streamtest", "\nshort\n"),
                ("cat /bin/core | cat > /tmp/copy", "[reap]"),
            ], 2):
                keyboard(mon, command)
                assert marker in expect("rsh> ", n).split("rsh> ")[-2]
            keyboard(mon, "run probe")
            result = expect("rsh> ", 9)
            assert "native executable lookup cannot grant spawn" in result
            assert "bounded ramfs growth, zero fill and truncation verified" in result
            assert "syscall gate verified" in result and "directory and duplicate handles verified" in result
            assert "unauthorized hardlink denied" in result, result[-800:]
            assert "restricted admin verified" in result and "pipeline bytes verified" in result, result[-800:]
    print("PASS mount isolation and data write", flush=True)
    # Exercise an actual user exception via a test ELF, not a production shell command.
    crash = work / "crash"
    subprocess.run(["as", "--64", "-o", work / "crash.o"], check=True,
                   input=b".global _start\n_start: ud2\n")
    subprocess.run(["ld", "-Ttext=0x200000", "-o", crash, work / "crash.o"], check=True)
    with guest(work, [], iso=image_with_module(work, replace_file(work, "/usr/bin/rsh", crash, root=True))) as (expect, _):
        text = expect("rsh exited 132, restarting", 3)
        counts = [int(n) for n in re.findall(r"\[reap\] pid=\d+ free_frames=(\d+)", text)]
        assert len(counts) >= 3 and max(counts) - min(counts) <= 4, counts
    print("PASS user fault and respawn", flush=True)
    with guest(work, [], iso=image_with_module(work, replace_file(work, "/system/services/ext4d", crash))) as (expect, _):
        assert "ext4d unavailable" in expect("recovery kshell ready")
        expect("[reap]", 2)
    print("PASS daemon failure before readiness", flush=True)


def test_usb_keyboard(work):
    for cpus in (1, 4):
        with guest(work, [], cpus, usb_keyboard=True) as (expect, monitor):
            boot = expect("rsh> ")
            assert "[xHCI] USB keyboard ready" in boot, boot[-2000:]
            assert "[input] xHCI controllers=1, USB keyboards=1, PS/2=absent" in boot, boot[-2000:]
            with socket.socket(socket.AF_UNIX) as mon:
                mon.connect(str(monitor))
                monitor_reply(mon)
                keyboard(mon, "echo Ayaan")
                assert "\nAyaan\n" in expect("rsh> ", 2).split("rsh> ")[-2]
                # Press/release events exercise transfer and event ring wraparound.
                payload = "abcdefghijklmnopqrstuvwxyz" * 5
                keyboard(mon, "echo " + payload)
                assert f"\n{payload}\n" in expect("rsh> ", 3).split("rsh> ")[-2]
                mon.sendall(b"device_del kbd\n")
                monitor_reply(mon)
                expect("keyboard disconnected")
                mon.sendall(b"device_add usb-kbd,bus=xhci.0,id=kbd2\n")
                monitor_reply(mon)
                expect("[xHCI] USB keyboard ready", 2)
                keyboard(mon, "echo USB | cat")
                assert "\nUSB\n" in expect("rsh> ", 4).split("rsh> ")[-2]
        print(f"PASS {cpus} CPU USB keyboard input, ring wrap and hotplug (PS/2 disabled)", flush=True)
    with guest(work, [], iso=image_with_module(work, None), usb_keyboard=True, power_cycle=True) as (expect, monitor):
        expect("recovery kshell ready")
        with socket.socket(socket.AF_UNIX) as mon:
            mon.connect(str(monitor))
            monitor_reply(mon)
            keyboard(mon, "shutdown")
    print("PASS USB keyboard controls recovery kshell (PS/2 disabled)", flush=True)


def test_usb_uefi(work):
    with guest(work, [], usb_keyboard=True, uefi=True) as (expect, monitor):
        boot = expect("rsh> ")
        assert "[input] xHCI controllers=1, USB keyboards=1, PS/2=absent" in boot, boot[-2000:]
        with socket.socket(socket.AF_UNIX) as mon:
            mon.connect(str(monitor))
            monitor_reply(mon)
            keyboard(mon, "echo UEFI")
            assert "\nUEFI\n" in expect("rsh> ", 2).split("rsh> ")[-2]
    print("PASS OVMF UEFI USB keyboard (PS/2 disabled)", flush=True)


def test_inheritance(work):
    # This mode requires an ISO built with SERIX_TEST_GRANTS=1.
    disk = work / "hardlink.img"
    subprocess.run(["make", "data", f"DATA_IMG={disk}"], check=True)
    with guest(work, [disk]) as (expect, monitor):
        boot = expect("rsh> ")
        assert "[init] hardlink verified" in boot, boot[-1000:]
        assert "[rsh] inherited descriptor verified" in boot
        with socket.socket(socket.AF_UNIX) as mon:
            mon.connect(str(monitor))
            monitor_reply(mon)
            keyboard(mon, "exit")
            text = expect("rsh> ", 2)
            assert "[init] inherited descriptor cursor verified" in text
            assert text.count("[rsh] inherited descriptor verified") == 2
    print("PASS explicit descriptor inheritance, rights, stale tokens and shared cursor", flush=True)


def test_policy_recovery(work, iso):
    for cpus in (1, 4):
        with guest(work, [], cpus, iso=iso) as (expect, monitor):
            boot = expect("rsh> ")
            markers = ["stalled policy request timed out after 1024 polls",
                       "policyd exited 42 during reload", "policy slot=7 drained=1",
                       "restarting policyd count=1", "policy applied", "rsh> "]
            positions = [boot.index(marker) for marker in markers]
            assert sorted(positions) == positions
            if cpus == 4:
                assert "handoffs=64 lookup and exit passed" in boot
            with socket.socket(socket.AF_UNIX) as mon:
                mon.connect(str(monitor))
                monitor_reply(mon)
                for n in range(2, 6):
                    keyboard(mon, "run hello Ayaan")
                    text = expect("rsh> ", n)
                    assert "Hello, Ayaan!" in text.split("rsh> ")[-2]
                assert text.count("restarting policyd") == 1
                assert text.count(f"kicks and flushes acknowledged={cpus - 1}") == 5
                check_cleanup(list(snapshots(text).values())[1:])
        print(f"PASS {cpus} CPU policy timeout, restart and remote acknowledgements", flush=True)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        if sys.argv[1:] == ["--reliability"]:
            for cpus in (1, 4):
                test_reclamation(Path(tmp), cpus)
            test_threads(Path(tmp))
            test_exec(Path(tmp))
            test_signals(Path(tmp))
        elif len(sys.argv) == 3 and sys.argv[1] == "--policy-recovery":
            test_policy_recovery(Path(tmp), sys.argv[2])
        elif sys.argv[1:] == ["--inheritance-only"]:
            test_inheritance(Path(tmp))
        elif sys.argv[1:] == ["--provision-only"]:
            test_data_provisioning(Path(tmp))
        elif sys.argv[1:] == ["--usb-keyboard-only"]:
            test_usb_keyboard(Path(tmp))
        elif sys.argv[1:] == ["--usb-uefi-only"]:
            test_usb_uefi(Path(tmp))
        elif not sys.argv[1:]:
            test(Path(tmp))
        else:
            raise SystemExit("usage: userland-smoke.py [--reliability|--policy-recovery ISO|"
                             "--inheritance-only|--provision-only|--usb-keyboard-only|"
                             "--usb-uefi-only]")
