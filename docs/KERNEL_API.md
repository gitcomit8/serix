# Serix Kernel and Userspace API Reference

> Current implementation: Serix v0.1.0 · 2026-12-19 · `dev`

The API is experimental and versioned with the kernel. Build programs against the matching `ulib` crate. The canonical number and rights table is [`capability/src/dispatch.rs`](../capability/src/dispatch.rs), dispatcher [`kernel/src/syscall.rs`](../kernel/src/syscall.rs) and wrappers [`ulib/src/lib.rs`](../ulib/src/lib.rs). See the [userland contract](USERLAND.md) for program packaging and launch semantics.

## Register convention

`SYSCALL`: `RAX` number, `RDI`, `RSI`, `RDX`, `R10`, `R8` arguments 1–5. `RCX` and `R11` clobbered. Return value in `RAX` as signed negative error or nonnegative success. There are 51 defined numbers in the current development ABI. The kernel dispatcher does not accept a sixth argument; spawn and mount use fixed-size request blocks.

Except for numbers 0–3, 7, 8, 42 and 45, arguments 1 and 2 are the capability slot and generation. They identify authority in the calling task's C-space. An opaque file/directory token is `(generation << 32) | slot`, with the sign bit reserved for errors. `ulib::Handle` and `DirHandle` decode tokens and expose `cap()` for later calls. Standard streams occupy slots 0, 1 and 2 at generation 1. Slot 3 is task-specific; ordinary children hold root lookup, while service roles have different grants. Never invent generations for opened handles.

The dispatcher first classifies the call, validates capability membership, generation, expiry, revocation, object identity and requested rights, and then dispatches. Unsupported numbers return -38. Negative errors follow the current constants in code, including `EBADF=-9`, `EPERM=-2`, `ENOENT=-3`, `ECHILD=-10`, `EFAULT=-14`, and `EINVAL=-22`. Some errno values differ from Linux and some internal codes alias; callers should rely on this ABI and wrapper behavior.

## System call table

For protected calls the arguments listed below follow the two capability words. Unprotected calls list their complete argument sequence.

| Number | Call | Rights | Additional arguments and result |
|---:|---|---|---|
| 0 | EXIT | — | exit code; never returns |
| 1 | YIELD | — | yield, returns 0 |
| 2 | GETPID | — | current task ID |
| 3 | GETPPID | — | parent task ID |
| 4 | SPAWN | SPAWN | request pointer, 48-byte legacy, 72-byte stream 88-byte descriptor-mapping or 96-byte token-result size; child PID |
| 5 | WAIT | WAIT | PID (-1 for any), status pointer (or null), options (0/1); child PID or 0 |
| 6 | EXEC | SPAWN | 48-byte path/argv/envp request; replaces current image on success |
| 7 | CLOCK_TICKS | — | raw monotonic BSP tick count |
| 8 | SLEEP_TICKS | — | relative ticks in RDI; returns 0 after deadline |
| 9 | FORK | SPAWN | grant array pointer, count (max 16), optional shared image page address (zero for private fork), child PID or 0 in child |
| 10 | OPEN | LOOKUP | path pointer, length; token |
| 11 | CLOSE | live capability | close file slot, 0 |
| 12 | READ | READ | buffer pointer, length; bytes read |
| 13 | WRITE | WRITE | buffer pointer, length; bytes written |
| 14 | SEEK | SEEK | absolute offset; 0 |
| 15 | DUP | DUP | duplicate open file, returns token |
| 16 | DUP2 | DUP | destination slot; replacement token |
| 17 | PIPE | PIPE | two pointers to endpoint token pairs; anonymous pipe |
| 18 | GETDENTS | READ | buffer pointer, length; serialized directory bytes |
| 19 | OPENDIR | LOOKUP | path pointer, length; directory token |
| 20 | MKDIR | METADATA | child name pointer, length; 0 |
| 21 | UNLINK | METADATA | child name pointer, length; 0 |
| 22 | RMDIR | METADATA | child name pointer, length; 0 |
| 23 | FORMAT | PLATFORM_ADMIN | device path pointer, length, block size; filesystem format |
| 24 | READDIR | READ | buffer pointer, length; same format as GETDENTS |
| 25 | OPEN_OUTPUT | CREATE_OUTPUT | child name pointer, length, flags (0 truncate/create, 1 append/create); output handle |
| 26 | LINK | METADATA | Source file token, destination directory token and NUL-terminated leaf name. Both handles require metadata rights. |
| 30 | SEND | SEND (port) | message type, payload pointer, length (max 128); 0 |
| 31 | RECV | RECV (port) | payload buffer pointer; message ID or error |
| 32 | RECV_BLOCK | RECV (port) | full Message output pointer; 0 |
| 33 | CREATE_PORT | CONTROL | output pair pointer `[slot, generation]`; port ID |
| 34 | CREATE_NOTIFICATION_PORT | CONTROL | output pair pointer, mask; port ID |
| 35 | NOTIFY | NOTIFY (port) | event bitmask; 0 |
| 36 | GRANT | DELEGATE | child PID, reduced rights mask; child token |
| 37 | SIGNAL | SIGNAL | child PID and signal (9 kill, 15 terminate, 18 continue, 19 stop) |
| 40 | RENAME | METADATA on directory | Same-directory rename to an unused name on a transactional data volume. Wrapper accepts old and new leaf names. |
| 39 | FSYNC | WRITE | Wait for prior writes on a writable ext4 file, 0 on success or -5 on failure |
| 38 | CLONE | SPAWN | 48-byte entry/argument/stack/grant request; returns child task ID |
| 41 | FD_FLAGS | live inode descriptor | 0 to read, 1 plus flag value to set FD_CLOEXEC |
| 42 | THREAD_WORD | — | 0 to read, 1 plus new value to swap. Returns the previous raw word. |
| 43 | FOREGROUND | SIGNAL | pointer to direct child PIDs and count (0–16). Zero releases the console. |
| 44 | SOCKET | NETWORK | command, task-local socket ID and endpoint or buffer. See below. |
| 45 | WALL_MS | — | Unix milliseconds, -11 before clock synchronization. |
| 46 | SET_WALL_MS | SET_TIME | Unix milliseconds. Init can explicitly delegate bit 23. |
| 90 | MMAP | MMAP | flags, file offset, length; address (experimental) |
| 91 | MUNMAP | MUNMAP | address in VMA; 0 (experimental) |
| 92 | FILE_READ | READ | path pointer, length, output buffer (4096 bytes); policy file bytes |
| 93 | POLICY_RELOAD | PLATFORM_ADMIN | config path pointer, length; policy reload result |
| 94 | MOUNT | PLATFORM_ADMIN | MountRequest pointer, 40-byte size; 0 |
| 95 | UMOUNT | PLATFORM_ADMIN | mount path pointer, length; 0 |
| 96 | POWER | POWER | 0 shutdown, 1 reboot; error if unsupported |

## Process portability

- `serix_fd_flags` operates on one validated slot and generation. Only values 0 and
  1 are valid. Explicit fork grants preserve the flag. Duplicates start clear.
  Successful exec closes marked descriptors through normal close after image
  preparation, releasing pipe endpoints and rotating generations. A failed exec
  leaves the descriptor table and thread word intact.
- `serix_thread_word` and `serix_replace_thread_word` expose one opaque machine
  word per task. It starts at zero on spawn, fork, clone and successful exec.
  No address is dereferenced. All bit patterns are valid, including a set sign bit.
  Compiler-managed ELF TLS remains unsupported.
- `serix_fork_shared` accepts one 4 KiB aligned, writable, non-executable user
  image page below the mmap arena. Use a static `SharedPage` with atomic accesses.
  Ordinary fork copies the page. Selected sharing retains a frame reference per
  address space until teardown or rollback. This does not enable shared file VMAs.
- `serix_foreground` accepts a bounded array of 64-bit direct child IDs. During an
  owning parent's blocking wait for a member, Ctrl-C requests exit status 130
  across the group. Pipe peers observe the interrupt on syscall return. Empty
  assignment, owner exit or successful owner exec returns console access.
  Stop and continue apply to local runnable or timer-sleeping children. Stop takes
  effect at a user-return boundary or while asleep. Resume preserves sleep deadlines.
  Catchable signals and general cancellation of blocked IPC remain open.

## Spawn, wait and file operations

Spawn takes six `u64` fields: `name_ptr`, `name_len`, `argv_ptr`, `argc`, `envp_ptr`, `envc`. Each vector entry is a pointer and length. The kernel copies UTF-8 strings, disallows interior NULs, limits count to 64 per vector and total terminated strings to 8192 bytes. `ulib::spawn_at` allows up to 16 entries per vector. Programs call `ulib::capture_args(rsp)` at entry, then use `arg(index)`, `env(index)` or `getenv(name)` to read their argument and environment strings. The development shell sends `PWD` and explicitly exported variables to all external launches. PWD is a userspace path hint, and directory lookup still requires the existing capability. Scoped launch only accepts a single valid leaf under a delegated executable directory and sets `argv[0]` to that leaf. Init can launch three bootstrap service paths using its admin grant. The staged shell is scheduled only after its two executable grants are installed.

`WAIT` authorizes with a waiting capability, checks parent/child identity and encodes exit status with the low 8 bits of the exit code in bits 8–15. The option 1 is nonblocking and returns zero while a selected child is still running. `ulib::serix_wait_nohang(pid)` exposes this option; `serix_wait(pid)` remains blocking. On child reap the kernel frees that child's inactive user address space and recycles the kernel stack. Shell statuses 126 and 127 identify denied or invalid invocation and command not found, respectively.

The per-task C-space owns file handles. `kernel/src/fd.rs::OpenFile` holds an inode and shared cursor. Duplicating within a task shares the cursor. Replacement and close invalidate old generations. `open_at` and `opendir` accept single-child lookup from non-root directory capabilities. Root lookup normalizes paths across mounts. Directory entries are aligned to 8 bytes with `u64 ino`, `u64 off`, `u16 reclen`, `u8 type`, NUL-terminated name and padding; the offset tracks the next entry index. Rewind using seek(0). Shell cwd belongs to userspace.

The 72-byte spawn request appends three 64-bit parent tokens for stdin/stdout/stderr. Child streams have fixed slots/generation 1 and independent attenuated capabilities sharing the underlying cursor. Zero keeps fresh stdio; legacy 48-byte requests keep the old behavior. The ulib wrapper defaults to inheriting parent streams. The 88-byte request appends two 64-bit words: pointer to the explicit file mapping array and entry count (at most 16). Each entry holds three 64-bit words: the source token, a unique child slot in 8–63, and a nonzero rights mask. The source must be a live inode descriptor with DUP and all requested rights. Allowed mapping rights are READ, WRITE, SEEK, DUP, LOOKUP and CREATE_OUTPUT. The child receives generation 1 at the selected startup slot, an independent attenuated capability and a shared inode and cursor. Closing either handle leaves the other usable, and subsequent reuse of the child slot rotates its generation. Explicit mappings reserve slots 0–7 for stdio and bootstrap grants. Invalid mappings fail spawn without publishing a child. Use `ulib::spawn_at_with_files` and `InheritFile` to request mappings. Only the selected handles are inherited; unused pipe endpoints can close normally. OPEN_OUTPUT creates a new file or appends; truncation works on RAM and supported inline-extent ext4 files, and unsupported truncation fails. Use matching wrappers and verify capability rights instead of assuming POSIX file APIs.

The 96-byte SPAWN request adds a writable child-token array pointer to the 88-byte layout.
Use `spawn_at_with_stdio_fds` with up to 16 `fd_inherit` or `fd_close` entries.
Inherited handles share the open cursor and can request fewer rights. Read the returned
tokens before addressing the mapped slots.

## IPC and mount ABI

`ipc_types::Message` is `#[repr(C)]` with three `u64` fields (`sender_id`, `id`, `len`) followed by 128 data bytes. Blocking receive copies the full structure (152 bytes). Nonblocking receive copies the payload and returns the message ID. Send enqueues or returns a queue-full error; it does not wait for the receiver to process the message. Kernel-only IPC paths are trusted internal operations. Port creation uses CONTROL authority. Notification ports aggregate event masks. Kernel `ext4d` and policy messages have their own operation layouts in `fs/src/ext4/ipc.rs` and `kernel/src/les_bridge.rs`.

`MountRequest` contains five aligned `u64` fields: `dev_ptr`, `dev_len`, `target_ptr`, `target_len`, `flags`. `MS_RDONLY=1` selects a read-only mount. `MOUNT_BIND=2` selects an existing directory as the source, retaining any read-only restriction on the source. Mount returns 0 on success using existing admin authority; a new mount-capability return ABI is pending. Init uses this to replace `/` and preserve independent RAM mounts.

Power requires a separate POWER right. Shutdown currently implements QEMU Q35 S5 only. Reset uses a compatible byte I/O FADT reset register. Read-only mounts, scoped grants and rejection of ordinary children attempting admin calls are covered by the smoke probe.

## Internal interfaces

| Area | Reference |
|---|---|
| Paging, frame reuse, kernel stack lifecycle | [memory](MEMORY_LAYOUT.md) |
| Scheduler, task state, context switching | [task crate](../task/README.md) |
| Interrupt registration and timing | [interrupts](INTERRUPT_HANDLING.md) |
| Port I/O and serial | [HAL](HAL_API.md) |
| VFS mount and inode operations | [VFS crate](../vfs/README.md) |
| Driver and filesystem interfaces | [drivers](../drivers/README.md), [filesystems](../fs/README.md) |
| IPC and message operations | [IPC crate](../ipc/README.md) |
| Framebuffer TTY and diagnostics | [graphics](GRAPHICS_API.md) |

## IPv4 socket operations on dev

SOCKET (44) requires NETWORK (bit 22) on every call. Init may map that bit alone
into a child via an explicit file grant. Socket IDs are positive, process-local,
monotonically assigned and discarded at close, exec or exit. They convey no authority
without the grant. Command bits 32–63 carry the data length (at most 1472).
The low word selects the operation. The last argument encodes a peer as
`(port << 32) | IPv4` with the first address octet in bits 24–31.

| Operation | Result |
| --- | --- |
| 0 | IPv4 lease address or -11 while configuring |
| 1 | New UDP socket ID |
| 2 | Release ID |
| 3 | Set remote endpoint |
| 4 | Send bytes from user buffer |
| 5 | Receive into user buffer |
| 6 | First DHCP nameserver address or -11 |
| 7 | New TCP socket ID. Operation 3 starts connection, 4 and 5 support partial I/O. |
| 8 | TCP half-close. Drain to EOF before releasing the socket. |

The stack polls on calls, with one ingress frame per call. Retry -11 under a
deadline. There are eight sockets system-wide. A missing NIC or PM timer returns -19.
When VirtIO reports carrier loss, the next call returns -100 and invalidates all
socket IDs. After the carrier returns, poll operation 0 for a new DHCP lease and
open fresh sockets. Devices without status negotiation cannot signal link loss.
