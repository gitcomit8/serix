#!/usr/bin/env python3
"""After make iso and cargo build -p rsh --release. Mutate private ISO copies only."""
from pathlib import Path
import re
import runpy
import socket
import tempfile
import time

smoke = runpy.run_path(str(Path(__file__).with_name("userland-smoke.py")))
guest = smoke["guest"]
keyboard = smoke["keyboard"]
monitor_reply = smoke["monitor_reply"]
RELEASE = Path("target/x86_64-unknown-none/release")


def shell_image(work, binary):
    disk = smoke["replace_file"](work, "/usr/bin/rsh", RELEASE / binary, root=True)
    return smoke["image_with_module"](work, disk)


def processes(work):
    iso = shell_image(work, "examples/portability")
    for cpus in (1, 4):
        with guest(work, [], cpus, iso=iso) as (expect, _):
            # Two successful iterations exercise teardown and slot reuse after respawn.
            text = expect("rsh exited 0, restarting", 2)
            for marker in ("[CLONE] failed: fork rights", "two thread words",
                           "shared page survived child exit", "exec closed only marked descriptor",
                           "file and process checks passed"):
                assert text.count(marker) >= 2, text[-1600:]
            assert "[portable] failure" not in text
            rows = smoke["snapshots"](text)
            shells = re.findall(r"\[CLONE\] parent=(\d+) child=", text)
            smoke["check_cleanup"]([rows[int(pid)] for pid in shells[:4:2]])
        print(f"PASS {cpus} CPU fork, shared page, TLS, exec and file descriptors", flush=True)


def jobs(work):
    iso = shell_image(work, "rsh")
    for cpus in (1, 4):
        with guest(work, [], cpus, iso=iso, usb_keyboard=cpus == 4) as (expect, monitor):
            expect("rsh> ")
            with socket.socket(socket.AF_UNIX) as mon:
                mon.connect(str(monitor))
                monitor_reply(mon)

                def run(command, prompt, marker):
                    keyboard(mon, command)
                    text = expect("rsh> ", prompt)
                    assert marker in text.split("rsh> ")[-2], text[-1200:]
                    return text

                result = run("start sleep 3000", 2, "started sleep")
                pid = re.findall(r"started sleep \(pid (\d+)\)", result)[-1]
                run(f"stop {pid}", 3, f"{pid} stopped")
                run(f"stop {pid}", 4, f"{pid} stopped")
                run("echo stillalive", 5, "\nstillalive\n")
                run("jobs", 6, f"{pid} stopped sleep")
                run(f"wait {pid}", 7, "resume the stopped job")
                run(f"cont {pid}", 8, f"{pid} continued")
                result = run(f"wait {pid}", 9, f"{pid} exited 0")
                keyboard(mon, "sleep 50000 | cat")
                expect("[SPAWN]", result.count("[SPAWN]") + 2)
                time.sleep(.25)
                mon.sendall(b"sendkey ctrl-c 100\n")
                monitor_reply(mon)
                text = expect("rsh> ", 10).split("rsh> ")[-2]
                assert text.count("SYS_EXIT status=130") == 2, text
                assert text.count("[reap]") == 2, text
                run("echo $?", 11, "\n130\n")
                run("echo hello | cat > /tmp/result", 12, "[reap]")
                run("cat /tmp/result", 13, "\nhello\n")
        print(f"PASS {cpus} CPU workspace shell stop/continue, Ctrl-C and redirection", flush=True)


def editor(work):
    for cpus in (1, 4):
        with guest(work, [], cpus) as (expect, monitor):
            expect("rsh> ")
            with socket.socket(socket.AF_UNIX) as mon:
                mon.connect(str(monitor))
                monitor_reply(mon)
                for n, line in enumerate(["edit /tmp/demo.rs", "a old", "a fn main", "d 1",
                                          "q", "w"], 1):
                    keyboard(mon, line)
                    text = expect("edit> ", n)
                assert "unsaved changes" in text and "wrote 8 bytes" in text, text[-1200:]
                keyboard(mon, "q")
                expect("rsh> ", 2)
                keyboard(mon, "edit /tmp/demo.rs")
                expect("edit> ", 7)
                keyboard(mon, "p")
                assert "\n1 fn main\n" in expect("edit> ", 8)
                keyboard(mon, "q")
                expect("rsh> ", 3)
                keyboard(mon, "cat /tmp/demo.rs")
                assert "\nfn main\n" in expect("rsh> ", 4).split("rsh> ")[-2]
                keyboard(mon, "edit /bin/core")
                assert "expected a readable UTF-8 file" in expect("rsh> ", 5)
        print(f"PASS {cpus} CPU editor save, reopen and binary refusal", flush=True)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        work = Path(directory)
        processes(work)
        editor(work)
        jobs(work)
