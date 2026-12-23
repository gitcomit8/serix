# Serix documentation

Current release [v0.1.0](https://github.com/gitcomit8/serix/releases/tag/v0.1.0) · 2026-12-19 · Development on `dev`.

## Start here

- [README and build/run](../README.md) — requirements, portable ISO and interactive commands.
- [Architecture](ARCHITECTURE.md) — subsystem and privilege boundaries.
- [Boot process](BOOT_PROCESS.md) — firmware through init and recovery.
- [Memory layout](MEMORY_LAYOUT.md) — virtual regions, allocation and task cleanup.
- [Published application ABI](ABI.md) — experimental native `dev` ABI reference (42 syscalls, startup layout, handles and spawn).
- [Native kernel and user API](KERNEL_API.md) — capability arguments, 42 syscall numbers and return values.
- [Booted-ISO regression guide](ISO_TEST_GUIDE.md) — manual checks for development since v0.0.9.
- [Userland](USERLAND.md) — live disk layout, services, scope of the ABI and acceptance results.
- [Filesystem hierarchy design](FHS.md) — proposed installed system and shared application package layout.
- [Interrupt handling](INTERRUPT_HANDLING.md), [HAL API](HAL_API.md), [graphics API](GRAPHICS_API.md).
- [Roadmap](ROADMAP.md), [long-term roadmap](LINUX_REPLACEMENT_ROADMAP.md), [vision](../VISION.md), [v1.0 checklist](CHECKLIST_v1.md).
- [Contributing](../CONTRIBUTING.md), [agent guidance](../CLAUDE.md), [release changelog](../CHANGELOG.md).

## Workspace reference

| Package | Documentation |
|---|---|
| kernel | [Startup, syscalls, process and recovery](../kernel/README.md) |
| acpi | [ACPI parsing](../acpi/README.md) |
| apic | [APIC/timer/IPI](../apic/README.md) |
| capability | [C-space, authorization, audit](../capability/README.md) |
| drivers | [PCI and VirtIO](../drivers/README.md) |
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

The [payload build](../payload/README.md) is the disk image reference. [Phase 7 testing](PHASE_7_TESTING.md) documents platform discovery tests and [image capture](images/README.md) documents gathering framebuffer evidence.

## Historical designs and proposed features

- [Phase 3/4 plan](PHASE_3_4_PLAN.md), [Phase 6/7 plan](PHASE_6_7_PLAN.md) and [Phase 6 implementation proposal](../PHASE_6_IMPLEMENTATION.md) preserve the older plans and acceptance ideas. Use the current roadmap to determine completion.
- [Capability inheritance contracts](phase-6-inheritance.md) specify planned fork/clone/exec behavior. Current native spawn gives new standard streams; B9 is next.
- [Vision](../VISION.md) preserves the original design interview and feature study. The completed v0.1.0 gates are documented in USERLAND.md.

Keep implementation references aligned with code and indicate whether a feature has been implemented, tested, or remains proposed. Include reproducible commands and avoid treating historical diagrams as current behavior. Documentation follows the repository licensing notice in [LICENSE](../LICENSE).
