# Capability security crate

> Current implementation: Serix v0.1.0 · 2026-12-19 · `dev`

The native syscall ABI resolves capability references through a task's C-space. A capability is an object record with rights and internal identity; userspace supplies only its local slot and generation to protected calls.

| Source | Responsibility |
|---|---|
| `types.rs` | `CapabilityId`, `CapabilityHandle`, `CapabilityType`, `Rights`, `CapabilityRecord` |
| `cspace.rs` | `CapabilityRef`, `CapabilitySpace`, generation-aware insertion, validation, replacement, removal and close-on-exec bookkeeping |
| `store.rs` | Mint, lookup, duplicate, delegation, revocation and expiry metadata |
| `validate.rs` | Capability record validation and handle helpers |
| `dispatch.rs` | Exhaustive classification and mandatory authorization for 35 syscall numbers |
| `audit.rs` | Bounded audit ring, denial suppression and readback |

`global_cap_store` provides the global record store; `init_audit` initializes the audit ring before protected operations. The kernel dispatcher binds authorized inode/port identities to concrete objects. Delegation limits rights, requires a direct child in the spawn grant path and returns a child token; the staged shell requires two grants before scheduling. `SYS_WAIT` additionally verifies child identity. FD close and replacement invalidate stale generations. On exit/reap the kernel closes descriptor records and removes remaining task capability records. The LES path policy is a separate authorization layer in `fs/src/policy.rs` and `kernel/src/les_bridge.rs`. The audit file is `/proc/serix/cap-audit`.

The [native API](../docs/KERNEL_API.md) and [userland authority table](../docs/USERLAND.md#b10--syscall-authorization-and-delegation) are the source of public call semantics. Generation checks, expiry/revocation, object classes and denial suppression have host tests; QEMU exercises stale tokens, scoped launch restrictions and denied administration. Extended spawn maps explicitly selected descriptors with independent capability generations and shared cursors. Process cloning and close-on-exec policy belong to [application portability](../docs/ROADMAP.md#4-make-applications-portable). The system is experimental and should not be treated as an independently audited security boundary.
