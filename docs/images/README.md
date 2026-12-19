# Graphics documentation images

Capture current Serix framebuffer evidence for the [graphics reference](../GRAPHICS_API.md) and [boot process](../BOOT_PROCESS.md). Screenshots should identify the ISO version, QEMU CPU count and whether BIOS or UEFI firmware was used. No example images are checked into this directory yet.

Suggested captures: normal `rsh>` prompt, `clear` before/after, bootstrap recovery console, and panic report from a deliberately faulting diagnostic image. Do not invent screenshots of a feature that is not present.

```sh
make run
```

Switch to the QEMU graphical monitor (typically Ctrl+Alt+2) and use `screendump framebuffer.ppm`. Convert to PNG with an installed image conversion utility. Keep diagnostic text legible and preserve full resolution for crash reports. The automated userland smoke suite also uses QEMU monitor screenshots to assert the framebuffer clear behavior.
