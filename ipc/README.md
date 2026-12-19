# IPC crate

> Current implementation: Serix v0.1.0 · 2026-12-19 · `dev`

The IPC router implements named internal ports with queued messages and notification bitmasks. `ipc_types::Message` is a 152-byte C-layout value (sender ID, message type, payload length, 128 payload bytes). Port queues hold up to 32 messages. Ports are reference-counted and keep waiting tasks. A send can fail when the queue is full; a blocked receiver is woken when data becomes available. The implementation includes direct-message state for optimized transfer, but the user ABI promises message delivery semantics rather than zero-copy performance.

| Type/API | Role |
|---|---|
| `IPC_GLOBAL: IpcSpace` | Global port registry |
| `IpcSpace::create_port(id)` / `create_notification_port(id, mask)` | Create a port and associated capability |
| `IpcSpace::get_port(id)` | Internal lookup after authorization |
| `Port::send`, `send_kernel` | User-authorized or trusted kernel send |
| `Port::receive`, `receive_blocking` | Nonblocking or blocking receive |
| `Port::notify`, `check_notification` | Event mask aggregation and retrieval |

Userspace sends slot/generation to the native syscall gate, which checks port identity and SEND/RECV/NOTIFY rights independently of the numeric internal ID. Port creation requires CONTROL. Blocking receive copies the entire message; nonblocking receive returns message ID and copies payload. See [syscall table](../docs/KERNEL_API.md). Kernel boot binds ext4 and policy service ports before launching init; service-specific request/reply formats are in `fs/src/ext4/ipc.rs` and `kernel/src/les_bridge.rs`. The QEMU smoke checks capability denials and daemon failure, and optional `SERIX_TEST_GRANTS=1 make iso` enables additional grant probes.
