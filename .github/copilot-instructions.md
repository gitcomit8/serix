# Copilot instructions for Serix

Follow the current branch policy and code conventions in [CLAUDE.md](../CLAUDE.md). Until further notice the maintainer's working branch is `dev`; remain on it and do not promote code or publish tags without explicit direction.

Serix v0.1.0 boots a portable Limine BIOS/UEFI ISO into Ring 3 init and rsh. The workspace has 22 no-std Rust members. The native syscall ABI has 35 numbers and uses capability slot/generation on protected calls. The kernel uses local WFQ queues, per-task address spaces and eager x87/SSE. User frames and page tables are freed after switch-away; process kernel stacks are pooled. The active heap is at `0xFFFF_C000_0000_0000` and HHDM is read from Limine.

Use the actual source and [technical documentation index](../docs/README.md). In particular:

- [Boot ordering and scheduler diagnostics](../docs/BOOT_PROCESS.md)
- [Syscall arguments and rights](../docs/KERNEL_API.md)
- [Memory and ownership](../docs/MEMORY_LAYOUT.md)
- [Userland grants, payload, and validation](../docs/USERLAND.md)
- [Current priorities](../docs/ROADMAP.md)

Build with `make iso data`, run `scripts/boot-smoke.sh` and `python3 scripts/userland-smoke.py`, and use `make run-gdb` for a debug ISO. Host tests use the host target outside the workspace. Before changing architectural bitfields, follow the hardware-reference workflow in CLAUDE.md. Keep hard tabs, 100-column formatting and conventional commits. Update relevant docs and record actual release evidence in CHANGELOG.md.
