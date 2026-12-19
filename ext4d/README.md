# Ring 3 ext4 service

> Current implementation: Serix v0.1.0 · 2026-12-19 · `dev`

`ext4d` runs as a statically linked userspace service and handles filesystem requests from the kernel ext4 proxy over queued IPC. `make ext4d` builds the binary; the ext2 bootstrap partition carries it so init can start the service before mounting ext4.

Init supplies the payload partition and at most one optional compatible data partition. Bootstrap grants pin the service request/reply ports and block-device inodes (service slots 3–6). Payload is read-only; optional data is writable. Readiness is reported to init before the root replacement. The daemon shares filesystem parsing and operations with `fs/user`. The IPC protocol is in `fs/src/ext4/ipc.rs`; kernel delegation and device selection are in `kernel/src/process.rs`.

The live images disable the journal. General ext4 crash recovery, full writable hardlink accounting and wider Linux ext4 feature compatibility remain unfinished. A startup failure makes init enter recovery; an ext4d exit after readiness also leads to init failure/recovery. See [filesystem](../fs/README.md), [payload](../payload/README.md) and [userland B5](../docs/USERLAND.md#b5--init-orchestration-switch-root-respawn).
