# Bare-metal keyboard qualification

Development branch: `dev`. The native xHCI driver powers root ports, enumerates
directly attached low/full/high-speed HID boot keyboards, and feeds their
interrupt-IN reports into the shared console input queue. The i8042 driver
supports compatible internal laptop keyboards, an ACPI IRQ1 route and polling
fallback. USB hubs, non-boot HID reports and I2C HID remain unsupported.

## Reproduce in QEMU

Build the normal ISO:

```sh
make iso data
scripts/boot-smoke.sh serix.iso boot-smoke.log 120
python3 scripts/userland-smoke.py
python3 scripts/userland-smoke.py --usb-keyboard-only
python3 scripts/userland-smoke.py --usb-uefi-only
```

The UEFI test uses OVMF's 4 MiB code and variable images under `/usr/share/OVMF`.
Override their paths with `SERIX_OVMF_CODE` and `SERIX_OVMF_VARS` if needed.
The writable variables are copied to a temporary file. USB-only tests disable
the PS/2 controller and exercise command execution, ring wraparound, hotplug
and recovery-shell input. To interactively test the same configuration:

```sh
qemu-system-x86_64 -machine q35,accel=tcg,i8042=off -cpu max -m 4G -smp 4 \
    -cdrom serix.iso -boot d -device qemu-xhci,id=xhci \
    -device usb-kbd,bus=xhci.0 -serial stdio -no-reboot
```

## Development validation (2026-12-21)

- BIOS and OVMF UEFI USB-only QEMU boots accepted typed commands in rsh.
- One- and four-CPU USB tests passed shift-modified input, transfer/event
  ring wraparound, unplug/reconnect and a shell pipeline.
- A USB keyboard executed shutdown from the recovery kshell in a no-payload
  fixture.
- With the emulated I/O APIC IRQ1 redirection entry explicitly masked via
  QEMU/GDB, the PS/2 polling fallback still executed a command. The ordinary
  PS/2 input and Caps Lock checks also passed.
- Six ACPI host tests passed, including FADT i8042 and PM timer fields. The full ordinary userland regression matrix passed, with zero free-frame drift over 50 launches on one and four CPUs.

## Physical acceptance

Record the exact ISO with `sha256sum serix.iso`, motherboard or laptop model,
keyboard model, BIOS/UEFI version and boot mode.

| Machine | Input path | Action | Result |
|---|---|---|---|
| Desktop | USB keyboard | Boot and keyboard input | Passed on some ports (maintainer report) |
| Desktop | Same keyboard, unplug and reconnect | Execute another command | Pending |
| Laptop | Built-in keyboard | Boot and keyboard input | Passed (maintainer report and boot transcription) |
| Laptop | External USB keyboard directly attached | Repeat boot and reconnect checks | Pending |

### Maintainer results (2026-12-21)

Ayaan reported that keyboard input worked perfectly on the laptop and worked
on some desktop USB ports. The desktop result is a verbal report. The laptop
evidence includes an AI-generated transcription of a photograph from the
development ISO boot, so individual transcribed register values have not been
independently verified. The exact ISO hash and hardware models were not supplied.

The laptop reached `rsh` with 14 logical CPUs and two xHCI controllers reporting
5/5 and 14/14 powered root ports. Its input summary reported two USB controllers,
zero USB keyboards, and PS/2 ready with IRQ1 and polling enabled. This is
consistent with the working built-in keyboard using the i8042 path. The
transcription also records a USB command failure, non-keyboard interfaces and
an unsupported SuperSpeed port. The desktop's working ports establish native
USB input usability, but the failing ports still require identification.
Physical disconnect/reconnect and external laptop USB checks remain pending.

The laptop's short boot heartbeat reported zero tick advancement and printed
a halt warning, yet the boot continued into init and the working shell. Treat
this as an unresolved diagnostic discrepancy and qualify timer behavior
separately.

At the `rsh>` prompt, type:

```text
echo KeyboardOK
ls /bin | cat
```

Check Shift/capital letters, digits, backspace, Enter, and that the next prompt
appears after each command. For USB testing, unplug/reconnect the keyboard and
type `echo Reconnected`. Try a direct rear motherboard port before testing
a hub or a dock.

If no input works, photograph the final screen and record the `[input]` line
near the bottom of the boot diagnostics. It reports the active xHCI controller
count, enumerated USB keyboards and the legacy PS/2 state. The earlier
`[xHCI]`, `[USB]` and `[PS/2]` checkpoints identify initialization, port power,
controller ownership, device enumeration and i8042 failures. The serial log,
when available, contains additional detail.

A passed boot means rsh is visible. Passed input means a real keystroke caused
a command to execute and return output. Record these as separate results.

## References

- [Intel xHCI specification, revision 1.2b](https://cdrdv2-public.intel.com/625472/625472_xHCI_Rev1_2b.pdf), sections 4–7.
- [USB HID class specification 1.11](https://www.usb.org/sites/default/files/hid1_11.pdf), Appendix B.
- [ACPI 6.4 specification](https://uefi.org/specs/ACPI/6.4_A/05_ACPI_Software_Programming_Model.html), FADT and MADT.
