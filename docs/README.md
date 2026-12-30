# Serix documentation

Current release [v0.1.0](https://github.com/gitcomit8/serix/releases/tag/v0.1.0) · 2026-12-19 · Development on `dev`.

## Start here

[Galaxy Book5 hardware test guide](HARDWARE_TEST_GUIDE.md) · [M1–M5 results sheet](HARDWARE_RESULTS.csv)

[Native ABI reference](ABI.md)

- [README and build/run](../README.md) — requirements, portable ISO and interactive commands.
- [Architecture](ARCHITECTURE.md) — subsystem and privilege boundaries.
- [Boot process](BOOT_PROCESS.md) — firmware through init and recovery.
- [Memory layout](MEMORY_LAYOUT.md) — virtual regions, allocation and task cleanup.
- [Native kernel and user API](KERNEL_API.md) — capability arguments, released and development syscall numbers and return values.
- [Userland](USERLAND.md) — live disk layout, services, scope of the ABI and acceptance results.
- [Filesystem hierarchy design](FHS.md) — proposed installed system and shared application package layout.
- [Interrupt handling](INTERRUPT_HANDLING.md), [HAL API](HAL_API.md), [graphics API](GRAPHICS_API.md).
- [Eight-milestone roadmap](ROADMAP.md) — current priorities, acceptance tests and evidence.
- [Contributing](../CONTRIBUTING.md), [release changelog](../CHANGELOG.md).

## Workspace reference

| Package | Documentation |
|---|---|
| kernel | [Startup, syscalls, process and recovery](../kernel/README.md) |
| acpi | [ACPI parsing](../acpi/README.md) |
| apic | [APIC/timer/IPI](../apic/README.md) |
| capability | [C-space, authorization, audit](../capability/README.md) |
| drivers | [PCI, VirtIO, NVMe and xHCI](../drivers/README.md) |
| ext4d | [Ext4 daemon](../ext4d/README.md) |
| fs | [Filesystems/block devices](../fs/README.md) |
| fs/user | [Userspace library feature split](../fs/user/README.md) |
| graphics | [Framebuffer TTY](../graphics/README.md) |
| hal | [Hardware abstraction](../hal/README.md) |
| idt | [Exception/IRQ registration](../idt/README.md) |
| ipc | [Port routing](../ipc/README.md) |
| ipc_types | [Message layout](../ipc_types/README.md) |
| keyboard | [PS/2 input](../keyboard/README.md) |
| loader | [ELF parser](../loader/README.md) |
| memory | [Page and frame management](../memory/README.md) |
| policyd | [Policy service](../policyd/README.md) |
| rsh | [Historical compatibility shell](../rsh/README.md); [external shell](https://github.com/gitcomit8/rsh) |
| task | [Scheduler and context switch](../task/README.md) |
| ulib | [Native user library](../ulib/README.md) |
| util | [Fatal and halt utilities](../util/README.md) |
| vfs | [INode, mount and cache abstraction](../vfs/README.md) |

The [payload build](../payload/README.md) is the disk image reference. [Platform testing](PLATFORM_TESTING.md) documents platform discovery tests and [image capture](images/README.md) documents gathering framebuffer evidence.

## Validation and design history

- [Storage recovery tests](../ext4d/README.md#recovery-on-the-optional-data-partition) cover Linux fixtures and repeated guest mounts.
- [Engineering checklist](CHECKLIST_v1.md) tracks individual engineering requirements.
- [Original vision](../VISION.md) provides historical context for the design.

Keep implementation references aligned with code and indicate whether a feature has been implemented, tested, or remains proposed. Include reproducible commands and avoid treating historical diagrams as current behavior. Documentation follows the repository licensing notice in [LICENSE](../LICENSE).
