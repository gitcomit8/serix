# Shared IPC ABI types

> Current implementation: Serix v0.1.0 · 2026-12-19 · `dev`

`Message` is `#[repr(C)]`: `sender_id: u64`, `id: u64`, `len: u64`, `data: [u8; MAX_MSG_SIZE]`, with `MAX_MSG_SIZE=128`. The complete ABI occupies 152 bytes and is copied for blocking receive. The kernel sets sender identity from the current task. The nonblocking receive ABI copies only payload bytes and returns message ID. See [IPC](../ipc/README.md) and [native syscall API](../docs/KERNEL_API.md). This crate contains shared representations, not port routing or capability validation.
