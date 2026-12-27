# Serix Application Binary Interface (ABI)

> Status: **Experimental**, versioned with the matching kernel and `ulib` commit · Baseline: `dev` branch (43-syscall native ABI; post-v0.1.0) · Date: 2026-12-21

This document is the published ABI reference for building native Ring 3 applications for Serix on x86_64. Every contract below is grounded in the current repository documentation. Because the ABI is experimental and versioned with the kernel, build applications against the matching `ulib` crate and linker script (`user.ld`).

Authoritative implementation sources cited by the local docs:

- Syscall numbers and rights classification: [`capability/src/dispatch.rs`](../capability/src/dispatch.rs)
- Kernel dispatcher: [`kernel/src/syscall.rs`](../kernel/src/syscall.rs)
- Userspace wrappers and handles: [`ulib/src/lib.rs`](../ulib/src/lib.rs)
- User linker script: [`user.ld`](../user.ld)
- Related docs: [KERNEL_API.md](KERNEL_API.md), [USERLAND.md](USERLAND.md), [MEMORY_LAYOUT.md](MEMORY_LAYOUT.md), [GRAPHICS_API.md](GRAPHICS_API.md), [ARCHITECTURE.md](ARCHITECTURE.md)

---

## 1. Executable Format and Memory Layout

Applications must meet the following static-image requirements:

| Property | Contract |
|---|---|
| Architecture | x86_64 (`x86_64-unknown-none`) |
| Binary format | Static, non-PIE ELF linked with [`user.ld`](../user.ld) |
| Dynamic linking / TLS | None (no interpreter, no dynamic linker, no TLS) |
| Script / shebang execution | None |
| Filename convention | No extension (for example, `ls`, not `ls.elf`); case-sensitive |
| Entry point | ELF `e_entry` |
| Text base | `0x0020_0000` (must end at or below the mmap arena base) |
| mmap arena | `0x0000_4000_0000_0000` to `0x0000_7FFF_FFFF_B000` (exclusive end) |
| User stack | `0x0000_7FFF_FFFF_B000` to `0x0000_7FFF_FFFF_F000` (16 KiB, per-process) |

ELF `PT_LOAD` segment pages and user stack pages are zeroed before file data (including BSS) or startup arguments are copied. Overlapping segments reuse existing pages. There is no general stack guard-page implementation.

---

## 2. Process Startup Stack and Arguments

At entry (`e_entry`), `RSP` is 16-byte aligned and follows the System V layout:

```text
[rsp]      argc (u64)
[rsp + 8]  argv[0..argc] pointers
           NULL sentinel
           envp[...] pointers
           NULL sentinel
           terminated string storage
```

### Limits and validation

- Kernel limits: UTF-8 strings only, interior NUL bytes rejected, at most 64 entries per vector (`argv` and `envp`), and at most 8192 bytes total for terminated strings.
- `ulib::spawn_at` limit: up to 16 entries per vector.
- Scoped launch sets `argv[0]` to the invoked leaf name under the delegated executable directory.
- Programs using `ulib` invoke `entry!(main)` and call `unsafe { capture_args(rsp) }` at entry, then read arguments and environment entries with `argc()`, `arg(index)`, `env(index)`, or `getenv(name)`.
- `rsh` supplies `PWD` (a userspace path hint) plus explicitly exported variables to external launches and pipeline stages, leaving up to 15 exported variables within `ulib`'s 16-entry limit. Directory lookup still requires capability-checked handles.

### Minimal `ulib` program

From [`ulib/README.md`](../ulib/README.md):

```rust
#![no_std]
#![no_main]
use ulib::*;
entry!(main);
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! { exit(1) }
extern "C" fn main(rsp: usize) -> ! {
    unsafe { capture_args(rsp) };
    println!("hello argc={}", argc());
    exit(0)
}
```

---

## 3. System Call Calling Convention

Serix uses the x86_64 `SYSCALL` instruction with a Serix-native ABI (not Linux syscall numbers or errno values).

| Register | Role |
|---|---|
| `RAX` | Syscall number on entry; signed return value on exit (nonnegative = success, negative = error) |
| `RDI` | Argument 1 |
| `RSI` | Argument 2 |
| `RDX` | Argument 3 |
| `R10` | Argument 4 |
| `R8` | Argument 5 |
| `RCX`, `R11` | Clobbered by `SYSCALL` |

There are 36 defined syscall numbers in the `dev` ABI. The dispatcher does not accept a sixth argument; `SPAWN` and `MOUNT` pass pointers to fixed-size request blocks. Unsupported syscall numbers return `-38`.

### Capability arguments and handle encoding

- Unprotected calls (`0`–`3`) take their arguments directly starting at `RDI`.
- All other calls are protected: `RDI` is the capability **slot** and `RSI` is the capability **generation** in the calling task's C-space. Remaining arguments start at `RDX`.
- Before dispatch, the kernel classifies the call and validates capability membership, generation, expiry, revocation, object identity, and requested rights.
- Open file and directory handles are returned as a single opaque 64-bit token encoded as:

  ```text
  token = (generation << 32) | slot
  ```

  The sign bit is reserved for errors. Never invent generations for dynamically opened handles; use `ulib::Handle` / `DirHandle` and `cap()` to pass validated `(slot, generation)` pairs.
- Replacement (`DUP2`) and `CLOSE` invalidate old generations. Slot reuse rotates the slot's generation.

### Error codes

Serix errno constants are not guaranteed to match Linux, and some internal codes alias. Documented negative error values in the local docs are:

| Name | Value |
|---|---:|
| `EPERM` | `-2` |
| `ENOENT` | `-3` |
| `EBADF` | `-9` |
| `ECHILD` | `-10` |
| `EFAULT` | `-14` |
| `EINVAL` | `-22` |
| Unsupported syscall | `-38` |

---

## 4. Startup Capability Slots

At process startup, generation `1` is reserved for bootstrap/startup grants.

| Slot | Role |
|---:|---|
| `0` | Standard input (keyboard) |
| `1` | Standard output (framebuffer console and serial) |
| `2` | Standard error (serial) |
| `3` | Task-specific grant (root lookup for ordinary children) |

Startup authority beyond stdio by process role (from [USERLAND.md](USERLAND.md)):

| Process | Startup authority beyond stdio |
|---|---|
| `init` | Slot 3: root lookup, spawn, wait, control, and platform administration. Slots 4–7: service ports. |
| `ext4d` | Slots 3–4: request and reply ports. Slot 5: read-only payload partition. Slot 6: optional writable partition. |
| `policyd` | Slots 3–4: request and reply ports. Slot 5: read access to the pinned policy file. |
| `rsh` | Slot 3: root lookup, wait, and power control. Slots 4–5: lookup and spawn for `/ubin` (or legacy `/bin`) and `/usr/bin`. |
| Ordinary child | Slot 3: root lookup only. No spawn, wait, delegation, or administration. |

Explicit descriptor mappings on extended spawn use unique child slots `8`–`63`; slots `0`–`7` are reserved for stdio and bootstrap grants.

---

## 5. System Call Table

For protected calls, the arguments listed in the rightmost column **follow** `slot` (`RDI`) and `generation` (`RSI`), starting at `RDX`. For unprotected calls (`0`–`3`), the full argument sequence is listed.

| Number | Call | Required right | Arguments and return value |
|---:|---|---|---|
| 0 | `EXIT` | — | exit code; never returns |
| 1 | `YIELD` | — | yield CPU; returns `0` |
| 2 | `GETPID` | — | returns current task ID |
| 3 | `GETPPID` | — | returns parent task ID |
| 4 | `SPAWN` | `SPAWN` | request pointer, request size (`48`, `72`, `88`, or `96`); returns child PID |
| 5 | `WAIT` | `WAIT` | PID (`-1` for any), status pointer (or null), options (`0` blocking, `1` nonblocking); returns child PID or `0` |
| 6 | `EXEC` | `SPAWN` | 48-byte path/argv/envp request; replaces the caller image on success |
| 7 | `CLOCK_TICKS` | — | returns raw monotonic BSP timer ticks |
| 8 | `SLEEP_TICKS` | — | relative ticks in RDI; returns `0` after the deadline |
| 9 | `FORK` | `SPAWN` | pointer to grant array, count (max 16), flags zero; returns child PID in parent and 0 in child |
| 10 | `OPEN` | `LOOKUP` | path pointer, length; returns handle token |
| 11 | `CLOSE` | live capability | closes slot; returns `0` |
| 12 | `READ` | `READ` | buffer pointer, length; returns bytes read |
| 13 | `WRITE` | `WRITE` | buffer pointer, length; returns bytes written |
| 14 | `SEEK` | `SEEK` | absolute offset; returns `0` |
| 15 | `DUP` | `DUP` | duplicates open file; returns token |
| 16 | `DUP2` | `DUP` | destination slot; returns replacement token |
| 17 | `PIPE` | `PIPE` | two pointers to endpoint token pairs; anonymous pipe |
| 18 | `GETDENTS` | `READ` | buffer pointer, length; serialized directory bytes |
| 19 | `OPENDIR` | `LOOKUP` | path pointer, length; returns directory token |
| 20 | `MKDIR` | `METADATA` | child name pointer, length; returns `0` |
| 21 | `UNLINK` | `METADATA` | child name pointer, length; returns `0` |
| 22 | `RMDIR` | `METADATA` | child name pointer, length; returns `0` |
| 23 | `FORMAT` | `PLATFORM_ADMIN` | device path pointer, length, block size; formats filesystem |
| 24 | `READDIR` | `READ` | buffer pointer, length; same format as `GETDENTS` |
| 25 | `OPEN_OUTPUT` | `CREATE_OUTPUT` | child name pointer, length, flags (`0` truncate/create, `1` append/create); returns output handle token |
| 26 | LINK | METADATA | Source file token, destination directory token and NUL-terminated leaf name. Both handles require metadata rights. OPEN_OUTPUT propagates this right only from an authorized directory. |
| 30 | `SEND` | `SEND` (port) | message type, payload pointer, length (max `128`); returns `0` |
| 31 | `RECV` | `RECV` (port) | payload buffer pointer; returns message ID or error |
| 32 | `RECV_BLOCK` | `RECV` (port) | full `Message` output pointer (`152` bytes); returns `0` |
| 33 | `CREATE_PORT` | `CONTROL` | output pair pointer `[slot, generation]`; returns port ID |
| 34 | `CREATE_NOTIFICATION_PORT` | `CONTROL` | output pair pointer, mask; returns port ID |
| 35 | `NOTIFY` | `NOTIFY` (port) | event bitmask; returns `0` |
| 36 | `GRANT` | `DELEGATE` | child PID, reduced rights mask; returns child token |
| 37 | `SIGNAL` | `SIGNAL` | child PID, signal number (9 or 15); returns 0 on accepted request |
| 38 | `CLONE` | `SPAWN` | 48-byte entry/argument/stack/grant request; returns child task ID |
| 90 | `MMAP` | `MMAP` | flags, file offset, length; returns address (experimental) |
| 91 | `MUNMAP` | `MUNMAP` | address in VMA; returns `0` (experimental) |
| 92 | `FILE_READ` | `READ` | path pointer, length, output buffer (`4096` bytes); policy file bytes |
| 93 | `POLICY_RELOAD` | `PLATFORM_ADMIN` | config path pointer, length; policy reload result |
| 94 | `MOUNT` | `PLATFORM_ADMIN` | `MountRequest` pointer, size (`40`); returns `0` |
| 95 | `UMOUNT` | `PLATFORM_ADMIN` | mount path pointer, length; returns `0` |
| 96 | `POWER` | `POWER` | `0` shutdown, `1` reboot; error if unsupported |

Numeric bit values for rights masks are not tabulated in the local docs; consult [`capability/src/dispatch.rs`](../capability/src/dispatch.rs) and [`ulib/src/lib.rs`](../ulib/src/lib.rs) when constructing masks.

---

## 6. Spawn, Wait, and Exit

### Spawn request layouts

`SYS_SPAWN` accepts three request sizes (all fields are 64-bit):

1. **Legacy (48 bytes)** — six `u64` fields:
   - `name_ptr`, `name_len`
   - `argv_ptr`, `argc`
   - `envp_ptr`, `envc`

   Each `argv` / `envp` vector entry is a `(ptr, len)` pair. Legacy 48-byte requests give the child fresh standard streams.

2. **Stream-inheriting (72 bytes)** — the 48-byte header followed by three `u64` parent tokens for child `stdin`, `stdout`, and `stderr` (slots `0`, `1`, `2` at generation `1`). Passing `0` keeps a fresh standard stream for that slot. Inherited streams carry independent attenuated capabilities sharing the underlying cursor. `ulib`'s wrapper defaults to inheriting parent streams.

3. **Descriptor-mapping (88 bytes)** — the 72-byte header followed by two `u64` words:
   - pointer to an explicit file mapping array
   - entry count (at most `16`)

   Each mapping entry holds three `u64` words:
   - source token (must be a live inode descriptor with `DUP` and all requested rights)
   - unique child slot in `8`–`63`
   - nonzero rights mask (allowed rights: `READ`, `WRITE`, `SEEK`, `DUP`, `LOOKUP`, `CREATE_OUTPUT`)

   The child receives generation `1` at the chosen slot with an independent attenuated capability sharing the inode and cursor. Closing either handle leaves the other usable, and later slot reuse rotates the child's generation. Any invalid mapping fails `SPAWN` without scheduling a child. Use `ulib::spawn_at_with_files` and `InheritFile`.

Scoped launch accepts only a single valid leaf under a delegated executable directory. Only `init` can launch the three bootstrap service paths using its admin grant.

### Exit and wait status

- `EXIT(code)` closes the task's descriptors, records a zombie, and never returns. Exit codes are in `0..255`.
- `WAIT` checks parent/child identity and encodes the low 8 bits of the child exit code in bits `8`–`15` of the wait status.
- `options = 1` is nonblocking and returns `0` while a selected child is still running (`ulib::serix_wait_nohang(pid)`). `options = 0` (`ulib::serix_wait(pid)`) blocks.
- Reaping a child frees its inactive user address space and recycles its kernel stack.
- Shell exit conventions: `126` for denied or invalid invocation, `127` for command not found.

---

The 96-byte SPAWN request adds a writable child-token array pointer to the 88-byte layout.
Use `spawn_at_with_stdio_fds` with up to 16 `fd_inherit` or `fd_close` entries.
Inherited handles share the open cursor and can request fewer rights. Read the returned
tokens before addressing the mapped slots.

## 7. Files, Directories, and Current Working Directory

- **No kernel cwd:** The kernel has no per-process current working directory. `rsh` tracks a directory handle and display path in userspace and passes `PWD` as a hint.
- **Root vs. non-root lookup:**
  - Root lookup normalizes paths across mounts and rejects traversal above `/`.
  - Non-root directory capabilities (`OPEN`, `OPENDIR`) accept a single UTF-8 child component up to `112` bytes. Empty names, NUL, `/`, `.`, and `..` are rejected.
- **Shared offsets:** `OpenFile` holds an inode and shared cursor. Duplicating (`DUP` / `DUP2`) or explicitly inheriting a descriptor shares the cursor.
- **Directory entries:** Both `GETDENTS` (18) and `READDIR` (24) serialize entries aligned to 8 bytes:
  - `ino: u64`
  - `off: u64` (next entry index)
  - `reclen: u16`
  - `type: u8`
  - NUL-terminated name and padding

  Rewind a directory handle with `SEEK(0)`.
- **Output files:** `OPEN_OUTPUT` (25) creates a new file or appends. Truncation works on RAM filesystems and supported inline-extent ext4 files; unsupported truncation fails.
- **Standard streams and console:**
  - `stdin` (0) reads keyboard input (PS/2 and supported native USB HID boot keyboards).
  - `stdout` (1) writes to both the framebuffer TTY and serial.
  - `stderr` (2) writes to serial.
  - The framebuffer TTY parses `ESC[2J` (erase) and `ESC[H` (home) across writes; it is not a full ANSI terminal. There is no GPU acceleration, compositor, or graphics userspace API.

---

## 8. IPC and Mount Structures

### IPC `Message` (152 bytes)

`ipc_types::Message` is `#[repr(C)]`:

| Field | Type | Notes |
|---|---|---|
| `sender_id` | `u64` | Sender identifier |
| `id` | `u64` | Message ID |
| `len` | `u64` | Payload length (max `128`) |
| `data` | `[u8; 128]` | Payload bytes |

- `RECV_BLOCK` (32) copies the full 152-byte struct.
- `RECV` (31) copies the payload and returns the message ID or error.
- `SEND` (30) enqueues or returns a queue-full error; it does not block waiting for the receiver.
- Port IDs returned by `CREATE_PORT` / `CREATE_NOTIFICATION_PORT` are not authorization on their own; port operations require the capability slot and generation.
- `ext4d` and `policyd` internal message layouts are defined in [`fs/src/ext4/ipc.rs`](../fs/src/ext4/ipc.rs) and [`kernel/src/les_bridge.rs`](../kernel/src/les_bridge.rs).

### `MountRequest` (40 bytes)

Five aligned `u64` fields:

- `dev_ptr`, `dev_len`
- `target_ptr`, `target_len`
- `flags` (`MS_RDONLY = 1` selects a read-only mount, `MOUNT_BIND = 2` mounts an existing directory and preserves its read-only restriction)

`MOUNT` requires `PLATFORM_ADMIN` and returns `0` on success.

---

## 9. Runtime Environment and Current Limitations

### Executable search order (current `dev` live payload)

- Primary search order: `/ubin`, then `/usr/bin` (falling back to `/bin` when booting an older payload without `/ubin`).
- Writable locations on the live image: `/tmp`, `/root`, `/ramfs`, and optional persistent ext4 `/mnt` and `/home`. Provisioned data disks back `/tmp` with ext4. The live system payload is mounted read-only.
- See [FHS.md](FHS.md) for the proposed installed filesystem hierarchy (`/ubin`, `/system/lib`, `/apps/<application>`, `/home/config/$USER/`, `/home/cache/$USER/`, `/home/data/$USER/`).

### Features not present in the current ABI

- No Linux/POSIX syscall compatibility layer, catchable signals, TLS or general SMP thread migration. Native `CLONE` supports local shared-address-space tasks. Default termination signals 9 and 15 are available for local runnable and timer-sleeping children. Private native `FORK` is available. Native `EXEC` replaces an image using a delegated executable directory.
- No dynamic linker, shared libraries, or TLS.
- No multi-user accounts or POSIX permission bits; read-only is a mount property and native access control is capability-based.
- No graphics or windowing userspace API.
- `MMAP` (90) and `MUNMAP` (91) are experimental (no full shared-map writeback or CoW/fork semantics).
- `POWER` (96) shutdown currently implements QEMU Q35 S5 (PM1a port `0x604`) only; reboot uses a compatible byte I/O ACPI FADT reset register.
- Filesystem access is additionally mediated by LES policy; unmatched snapshot rules currently default to allow, and the policy/audit infrastructure is experimental.

### Native image replacement

`EXEC` uses the first six aligned `u64` fields of the spawn request. The
authority must carry `SPAWN` for a directory and the executable name must be
a single leaf. The platform-admin bootstrap path is refused. The replacement
retains PID, parent, children, capability slots and open-file descriptions,
while rebuilding the user image and argument stack and resetting registers,
x87/SSE state and VMA metadata. On failure the previous image continues.
`ulib::exec_at` returns a negative errno on failure and never returns on success.

`CLOCK_TICKS` counts BSP timer interrupts independently of the number of APs.
`SLEEP_TICKS` blocks the caller until that counter reaches its deadline.
The tick duration is currently uncalibrated, so these calls expose ticks
rather than seconds or nanoseconds.

Exited children release their image and descriptor resources after switching
away, while retaining waitable child status. `GETPPID` returns zero after
kernel adoption of an orphan, and `WAIT` rejects an unmapped or read-only
status destination before collecting the child.

### Private native fork

`FORK` requires an executable-directory SPAWN capability and copies user
pages eagerly, including the stack. Shared VMAs are rejected. The child
returns zero at the original syscall instruction boundary; the parent receives
the child PID. The child has a separate capability namespace and receives
only explicitly listed inode grants, preserving each selected slot and
generation and sharing its open-file cursor with the parent. Each 16-byte
`ForkGrant` contains a packed source token and attenuated rights mask.
Administrative, power and IPC rights are not accepted. `ulib::serix_fork`
implements the request. `rsh fork PROGRAM [ARGS]` forks and execs in the child.

### Child termination signals

`SIGNAL` requires explicit SIGNAL authority and a direct child PID. A
runnable child is terminated at its next safe userspace return or timer
interrupt; a timer sleeper is woken first. The native wait status contains
`128 + signal` in the exit-code byte. IPC/pipe-blocked children currently
return EBUSY, since their kernel wait continuations cannot yet be cancelled.
Signal handlers, masks and cross-CPU signal delivery remain pending.

The kernel validates mapped, user-accessible pages before consuming I/O and
checks write permission for destinations. Read/write, directory enumeration
and IPC copies use bounded kernel buffers so a blocked syscall does not retain
a userspace slice. Shared descriptor cursors yield to the owning task while
waiting for filesystem I/O. QEMU verified invalid mapped-buffer rejection,
shared cursor inheritance, pipeline bytes and ext4 I/O on one and four CPUs.

### Native shared-address-space tasks

`CLONE` starts a local child task using the caller's stable user address
space, with a separate kernel stack, explicitly supplied writable user stack,
and independent capability namespace. The 48-byte request is six `u64`
words: executable entry, argument in RDI, aligned stack base, stack length
(at least 4096 bytes), grant array pointer, grant count (max 16). Grant records
use the same format as `FORK`. The user entry is an `extern "C" fn(usize) -> !`
which must terminate using `EXIT`; its stack is owned by the caller until
`WAIT` collects the task. The API refuses overlapping live stack ranges,
non-executable entry pages and non-writable stack mappings.

`GETPID` returns the scheduler task ID, and `WAIT` joins the direct child.
Clone tasks run in the same trust domain because their user memory is shared.
They have independent explicitly granted handles, including shared open-file
cursors when selected. The final task releases the address space after
switching away. Clone currently requires no existing VMAs and rejects
`EXEC`, `FORK`, `MMAP` and `MUNMAP` while other tasks share the root. TLS,
thread-group identity/exit and concurrent VM mutation remain pending.
