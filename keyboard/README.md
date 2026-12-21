# Keyboard input

Ring 0 translates PS/2 Set-1 scancodes and USB HID boot keyboard reports into a fixed-size shared input queue. Ring 3 standard input and recovery kshell both consume `pop_key()`.

The i8042 driver checks ACPI presence, disables scanning while selecting Set 2 with controller translation, consumes command ACKs, and enables IRQ1 when the firmware-described route can target the BSP. The IRQ handler and polling fallback share a controller lock. An absent or unresponsive controller is diagnosed without blocking boot.

The xHCI driver in `drivers/src/xhci/` enumerates directly attached USB boot keyboards, issues interrupt-IN transfers, and polls events from the input path. USB report translation handles US QWERTY, modifiers, Caps Lock, Enter and Backspace. USB hubs, arbitrary HID report layouts, LED output and I2C HID are remaining work.
