#![no_std]

use core::arch::asm;

pub mod fmt;
pub mod heap;
pub mod io;
pub mod net;
pub mod paths;
pub mod posix;

/*
 * Serix System Call Numbers
 *
 * Must stay in sync with kernel/src/syscall.rs.
 * See that file for the full table and per-syscall documentation.
 */
const SYS_EXIT: usize = 0;
const SYS_YIELD: usize = 1;
const SYS_GETPID: usize = 2;
const SYS_GETPPID: usize = 3;
const SYS_SPAWN: usize = 4;
const SYS_WAIT: usize = 5;
const SYS_EXEC: usize = 6;
const SYS_CLOCK_TICKS: usize = 7;
const SYS_SLEEP_TICKS: usize = 8;
const SYS_FORK: usize = 9;

const SYS_OPEN: usize = 10;
const SYS_CLOSE: usize = 11;
const SYS_READ: usize = 12;
const SYS_WRITE: usize = 13;
const SYS_FSYNC: usize = 39;
const SYS_SEEK: usize = 14;
const SYS_DUP: usize = 15;
const SYS_DUP2: usize = 16;
const SYS_PIPE: usize = 17;
const SYS_OPENDIR: usize = 19;
const SYS_READDIR: usize = 24;
const SYS_OPEN_OUTPUT: usize = 25;
const SYS_GRANT: usize = 36;
const SYS_SIGNAL: usize = 37;
const SYS_CLONE: usize = 38;
const SYS_FD_FLAGS: usize = 41;
const SYS_THREAD_WORD: usize = 42;
const SYS_FOREGROUND: usize = 43;
const SYS_GETDENTS: usize = 18;

const SYS_MKDIR: usize = 20;
const SYS_UNLINK: usize = 21;
const SYS_RMDIR: usize = 22;
const SYS_FORMAT: usize = 23;
const SYS_LINK: usize = 26;

const SYS_MOUNT: usize = 94;
const SYS_UMOUNT: usize = 95;
const SYS_POWER: usize = 96;

#[repr(usize)]
#[derive(Clone, Copy)]
pub enum PowerAction {
	Shutdown = 0,
	Reboot = 1,
}

pub fn serix_power(cap: CapabilityRef, action: PowerAction) -> isize {
	unsafe { syscall3(SYS_POWER, cap.slot, cap.generation as usize, action as usize) as isize }
}

const SYS_MMAP: usize = 90;
const SYS_MUNMAP: usize = 91;
const SYS_FILE_READ: usize = 92;

const SYS_SEND: usize = 30;
const SYS_RECV: usize = 31;
const SYS_RECV_BLOCK: usize = 32;
const SYS_CREATE_PORT: usize = 33;
const SYS_CREATE_NOTIFICATION_PORT: usize = 34;
const SYS_NOTIFY: usize = 35;

pub const STDIN: usize = 0;
pub const STDOUT: usize = 1;
pub const STDERR: usize = 2;

/// Stdin capability — slot 0 in every process's C-space (minted by init_stdio).
pub const STDIN_CAP: CapabilityRef = CapabilityRef { slot: 0, generation: 1 };
/// Stdout capability — slot 1 in every process's C-space (minted by init_stdio).
pub const STDOUT_CAP: CapabilityRef = CapabilityRef { slot: 1, generation: 1 };
/// Stderr capability — slot 2 in every process's C-space (minted by init_stdio).
pub const STDERR_CAP: CapabilityRef = CapabilityRef { slot: 2, generation: 1 };

/*
 * syscall3 - Generic syscall wrapper for 3 arguments
 * @nr: System call number
 * @arg1: First argument (passed in rdi)
 * @arg2: Second argument (passed in rsi)
 * @arg3: Third argument (passed in rdx)
 *
 * Follows Linux x86_64 syscall ABI.
 *
 * Return: System call return value
 */
#[inline(always)]
unsafe fn syscall3(nr: usize, arg1: usize, arg2: usize, arg3: usize) -> usize {
	unsafe {
		let ret: usize;
		asm!(
		"syscall",
		in("rax") nr,
		in("rdi") arg1,
		in("rsi") arg2,
		in("rdx") arg3,
		lateout("rax") ret,
		// Syscalls clobber rcx and r11
		out("rcx") _,
		out("r11") _,
		);
		ret
	}
}

/*
 * syscall2 - Generic syscall wrapper for 2 arguments
 */
#[inline(always)]
unsafe fn syscall2(nr: usize, arg1: usize, arg2: usize) -> usize {
	unsafe {
		let ret: usize;
		asm!(
		"syscall",
		in("rax") nr,
		in("rdi") arg1,
		in("rsi") arg2,
		lateout("rax") ret,
		out("rcx") _,
		out("r11") _,
		);
		ret
	}
}

/*
 * syscall1 - Generic syscall wrapper for 1 argument
 * @nr: System call number
 * @arg1: First argument (passed in rdi)
 *
 * Return: System call return value
 */
#[inline(always)]
unsafe fn syscall1(nr: usize, arg1: usize) -> usize {
	unsafe {
		let ret: usize;
		asm!(
		"syscall",
		in("rax") nr,
		in("rdi") arg1,
		lateout("rax") ret,
		out("rcx") _,
		out("r11") _,
		);
		ret
	}
}

/*
 * syscall4 - Generic syscall wrapper for 4 arguments
 */
#[inline(always)]
unsafe fn syscall4(nr: usize, arg1: usize, arg2: usize, arg3: usize, arg4: usize) -> usize {
	unsafe {
		let ret: usize;
		asm!(
		"syscall",
		in("rax") nr,
		in("rdi") arg1,
		in("rsi") arg2,
		in("rdx") arg3,
		in("r10") arg4,
		lateout("rax") ret,
		out("rcx") _,
		out("r11") _,
		);
		ret
	}
}

#[inline(always)]
unsafe fn syscall5(nr: usize, arg1: usize, arg2: usize, arg3: usize, arg4: usize, arg5: usize) -> usize {
	let ret: usize;
	asm!("syscall", in("rax") nr, in("rdi") arg1, in("rsi") arg2, in("rdx") arg3,
		in("r10") arg4, in("r8") arg5, lateout("rax") ret, out("rcx") _, out("r11") _);
	ret
}

#[inline(always)]
unsafe fn syscall6(nr: usize, arg1: usize, arg2: usize, arg3: usize, arg4: usize, arg5: usize, arg6: usize) -> usize {
	let ret: usize;
	asm!("syscall", in("rax") nr, in("rdi") arg1, in("rsi") arg2, in("rdx") arg3,
		in("r10") arg4, in("r8") arg5, in("r9") arg6, lateout("rax") ret,
		out("rcx") _, out("r11") _);
	ret
}

/// Ordinary protected syscall authority. A port/FD/PID is never authority by
/// itself; callers retain the slot generation returned by the grant source.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CapabilityRef { pub slot: usize, pub generation: u32 }

/// Root lookup for init, shell and ordinary programs.
/// Used to open files relative to / (e.g., /hello.txt).
/// Daemons instead receive IPC and specific device/configuration grants.
pub const ROOT_CAP: CapabilityRef = CapabilityRef { slot: 3, generation: 1 };

pub const EXT4_REQUEST_CAP: CapabilityRef = CapabilityRef { slot: 3, generation: 1 };
pub const EXT4_REPLY_CAP: CapabilityRef = CapabilityRef { slot: 4, generation: 1 };

/// Read-only partition descriptor delegated to ext4d.
pub const EXT4_DEVICE_CAP: CapabilityRef = CapabilityRef { slot: 5, generation: 1 };

/*
 * syscall0 - Generic syscall wrapper for 0 arguments
 */
#[inline(always)]
unsafe fn syscall0(nr: usize) -> usize {
	unsafe {
		let ret: usize;
		asm!(
		"syscall",
		in("rax") nr,
		lateout("rax") ret,
		out("rcx") _,
		out("r11") _,
		);
		ret
	}
}

/*
 * write - Write data to a file capability
 * @cap: File capability reference (slot=fd, generation from open)
 * @buf: Buffer containing data to write
 *
 * Return: Number of bytes written, or negative errno on error
 */
pub fn serix_fsync(cap: CapabilityRef) -> isize {
	unsafe { syscall2(SYS_FSYNC, cap.slot, cap.generation as usize) as isize }
}

pub fn write(cap: CapabilityRef, buf: &[u8]) -> isize {
	unsafe { syscall4(SYS_WRITE, cap.slot, cap.generation as usize, buf.as_ptr() as usize, buf.len()) as isize }
}

/*
 * read - Read data from a file capability
 * @cap: File capability reference (slot=fd, generation from open)
 * @buf: Buffer to read data into
 *
 * Return: Number of bytes read
 */
pub fn read(cap: CapabilityRef, buf: &mut [u8]) -> usize {
	unsafe { syscall4(SYS_READ, cap.slot, cap.generation as usize, buf.as_mut_ptr() as usize, buf.len()) as usize }
}

/*
 * exit - Terminate the current process
 * @code: Exit status code
 *
 * Does not return.
 */
/*
 * serix_open - Open a file by path
 * @parent_cap: Capability reference to the parent directory
 * @path: Absolute path string (filename relative to parent)
 *
 * Return: fd (>= 3) on success, or negative errno
 */
pub fn serix_open(parent_cap: CapabilityRef, path: &str) -> isize {
	unsafe { syscall4(SYS_OPEN, parent_cap.slot, parent_cap.generation as usize, path.as_ptr() as usize, path.len()) as isize }
}

/*
 * serix_close - Close a file capability
 * @cap: File capability reference (slot=fd, generation from open)
 *
 * Return: 0 on success, negative errno on error
 */
pub fn serix_close(cap: CapabilityRef) -> isize {
	unsafe { syscall2(SYS_CLOSE, cap.slot, cap.generation as usize) as isize }
}

/*
 * serix_seek - Set file offset
 * @cap: File capability reference
 * @offset: New byte offset
 *
 * Return: 0 on success, negative errno on error
 */
pub fn serix_seek(cap: CapabilityRef, offset: usize) -> isize {
	unsafe { syscall3(SYS_SEEK, cap.slot, cap.generation as usize, offset) as isize }
}

/*
 * exit - Terminate the current process
 * @code: Exit status code
 *
 * Does not return.
 */
/*
 * serix_mkdir - Create a directory
 * @parent_cap: Capability reference to the parent directory
 * @path: Name of directory to create (relative to parent)
 *
 * Return: 0 on success, negative errno on error
 */
pub fn serix_mkdir(parent_cap: CapabilityRef, path: &str) -> isize {
	unsafe { syscall4(SYS_MKDIR, parent_cap.slot, parent_cap.generation as usize, path.as_ptr() as usize, path.len()) as isize }
}

/*
 * serix_unlink - Delete a file
 * @parent_cap: Capability reference to the parent directory
 * @path: Name of file to delete (relative to parent)
 *
 * Return: 0 on success, negative errno on error
 */
pub fn serix_rename(parent: CapabilityRef, old: &str, new: &str) -> isize {
	if old.contains('/') || new.contains('/') || old.len() + new.len() > 112 { return -22; }
	let mut names = [0u8; 113];
	names[..old.len()].copy_from_slice(old.as_bytes());
	names[old.len()] = b'/';
	let len = old.len() + new.len() + 1;
	names[old.len()+1..len].copy_from_slice(new.as_bytes());
	unsafe { syscall4(40, parent.slot, parent.generation as usize, names.as_ptr() as usize, len) as isize }
}

pub fn serix_unlink(parent_cap: CapabilityRef, path: &str) -> isize {
	unsafe { syscall4(SYS_UNLINK, parent_cap.slot, parent_cap.generation as usize, path.as_ptr() as usize, path.len()) as isize }
}

/*
 * serix_rmdir - Remove an empty directory
 * @parent_cap: Capability reference to the parent directory
 * @path: Name of directory to remove (relative to parent)
 *
 * Return: 0 on success, negative errno on error
 */
pub fn serix_rmdir(parent_cap: CapabilityRef, path: &str) -> isize {
	unsafe { syscall4(SYS_RMDIR, parent_cap.slot, parent_cap.generation as usize, path.as_ptr() as usize, path.len()) as isize }
}

/*
 * serix_link - Create a hardlink to an existing file
 * @src_cap: Capability reference to the source file
 * @tgt_dir_cap: Capability reference to the target directory
 * @name: New name for the link (relative to target directory)
 *
 * The kernel takes only a pointer (no length), so the name is copied into a
 * stack buffer that is explicitly NUL-terminated; a Rust &str is not. Names
 * longer than 112 bytes or containing NUL are rejected.
 * Return: 0 on success, negative errno on error
 */
pub fn serix_link(src_cap: CapabilityRef, tgt_dir_cap: CapabilityRef, name: &str) -> isize {
	let mut buf = [0u8; 113];
	if name.len() > 112 || name.as_bytes().contains(&0) {
		return -22;
	}
	buf[..name.len()].copy_from_slice(name.as_bytes());
	unsafe { syscall5(SYS_LINK, src_cap.slot, src_cap.generation as usize, tgt_dir_cap.slot, tgt_dir_cap.generation as usize, buf.as_ptr() as usize) as isize }
}

/*
 * serix_mmap - Memory-map a file
 * @file_cap: Capability reference to the backing file
 * @offset: Mapping offset (page-aligned)
 * @length: Mapping length
 *
 * Return: virtual address on success, negative errno on error
 */
pub fn serix_mmap(file_cap: CapabilityRef, offset: usize, length: usize) -> isize {
	unsafe { syscall4(SYS_MMAP, file_cap.slot, file_cap.generation as usize, offset, length) as isize }
}

/*
 * serix_munmap - Unmap a VMA region.
 * @file_cap: Capability reference to the original mmap backing file.
 * @addr: Start address of mapping.
 * @length: Length of mapping.
 *
 * The caller must hold a MUNMAP-capable reference to the original file
 * capability used in the mmap call.
 *
 * Return: 0 on success, negative errno on error
 */
pub fn serix_munmap(file_cap: CapabilityRef, addr: usize, _length: usize) -> isize {
	unsafe { syscall3(SYS_MUNMAP, file_cap.slot, file_cap.generation as usize, addr) as isize }
}

pub fn exit(code: i32) -> ! {
	unsafe {
		syscall1(SYS_EXIT, code as usize);
		loop {
			asm!("hlt");
		}
	}
}

/*
 * IPC message layout (must match ipc::Message in the kernel):
 *   sender_id: u64
 *   id:        u64
 *   len:       u64
 *   data:      [u8; 128]
 * Total: 152 bytes
 */
pub const IPC_MSG_SIZE: usize = 152;
pub const IPC_MAX_DATA: usize = 128;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct IpcMsg {
	pub sender_id: u64,
	pub id: u64,
	pub len: u64,
	pub data: [u8; IPC_MAX_DATA],
}

impl Default for IpcMsg {
	fn default() -> Self {
		Self {
			sender_id: 0,
			id: 0,
			len: 0,
			data: [0; IPC_MAX_DATA],
		}
	}
}

/*
 * send_ipc - Send a message to an IPC port (SYS_SEND = 30)
 * @port: destination port ID
 * @msg:  pointer to IpcMsg
 *
 * Adapts to kernel SYS_SEND ABI: (port, msg_id, data_ptr, data_len).
 * Returns 0 on success, non-zero on error.
 */
pub fn send_ipc(cap: CapabilityRef, msg: &IpcMsg) -> usize {
	unsafe {
		syscall5(
			SYS_SEND,
			cap.slot,
			cap.generation as usize,
			msg.id as usize,
			msg.data.as_ptr() as usize,
			msg.len as usize,
		)
	}
}

/*
 * recv_ipc_blocking - Block until a message arrives on port (SYS_RECV_BLOCK = 32)
 * @cap:  capability reference for the receive port
 * @msg:  output buffer — receives the full IpcMsg struct
 */
pub fn recv_ipc_blocking(cap: CapabilityRef, msg: &mut IpcMsg) {
	unsafe {
		syscall3(SYS_RECV_BLOCK, cap.slot, cap.generation as usize, msg as *mut IpcMsg as usize);
	}
}

/*
 * open - Open a file by path (byte-slice form, for no_std callers)
 * @parent_cap: Capability reference to the parent directory
 * @path:   null-terminated or length-implicit byte slice
 * @_flags: flags (currently unused)
 *
 * Return: fd on success, large value on error
 */
pub fn open(parent_cap: CapabilityRef, path: &[u8], _flags: usize) -> usize {
	/* Strip trailing null if present, kernel uses ptr+len */
	let len = path.iter().position(|&b| b == 0).unwrap_or(path.len());
	unsafe {
		syscall4(SYS_OPEN, parent_cap.slot, parent_cap.generation as usize, path.as_ptr() as usize, len)
	}
}

/*
 * seek - Set file offset
 * @cap:    file capability reference
 * @offset: new byte offset
 *
 * Return: 0 on success, non-zero on error
 */
pub fn seek(cap: CapabilityRef, offset: usize) -> usize {
	unsafe { syscall3(SYS_SEEK, cap.slot, cap.generation as usize, offset) }
}

/*
 * getpid - Return the calling task's ID
 */
pub fn getpid() -> usize {
	unsafe { syscall0(SYS_GETPID) }
}

/*
 * serix_yield - Voluntarily yield the CPU to the scheduler
 */
pub fn serix_yield() {
	unsafe {
		syscall0(SYS_YIELD);
	}
}

/*
 * file_read - Read an entire file into a buffer
 * @parent_cap: Capability reference to the parent directory
 * @path: File path to read
 * @buf: Output buffer
 *
 * Opens the file, reads all contents into buf (capped at buf.len()),
 * and returns the number of bytes read.
 *
 * Return: Bytes read on success, -1 on error (errno encoded)
 */
pub fn file_read(parent_cap: CapabilityRef, path: &str, buf: &mut [u8]) -> isize {
	if buf.len() < 4096 {
		return -22;
	}
	let ret = unsafe {
		syscall6(SYS_FILE_READ, parent_cap.slot, parent_cap.generation as usize,
			path.as_ptr() as usize, path.len(),
			buf.as_mut_ptr() as usize, buf.len())
	};
	ret as isize
}

/* serix_getpid - Return the calling task's ID */
/* Give a direct child group the console. An empty slice restores normal access. */
pub fn serix_foreground(cap: CapabilityRef, children: &[i64]) -> i64 {
	unsafe {
		syscall4(
			SYS_FOREGROUND, cap.slot, cap.generation as usize,
			children.as_ptr() as usize, children.len(),
		) as i64
	}
}

/* Signal a direct child. */
pub fn serix_signal(cap: CapabilityRef, pid: u64, signal: u8) -> i64 {
	unsafe { syscall4(SYS_SIGNAL, cap.slot, cap.generation as usize, pid as usize, signal as usize) as i64 }
}

pub fn serix_clock_ticks() -> u64 {
	unsafe { syscall0(SYS_CLOCK_TICKS) as u64 }
}

/* Sleep for at least the requested number of uncalibrated BSP ticks. */
pub fn serix_sleep_ticks(ticks: u64) -> i64 {
	unsafe { syscall1(SYS_SLEEP_TICKS, ticks as usize) as i64 }
}

pub fn serix_getpid() -> u64 {
	unsafe { syscall0(SYS_GETPID) as u64 }
}

/* serix_getppid - Return the parent task's ID */
pub fn serix_getppid() -> u64 {
	unsafe { syscall0(SYS_GETPPID) as u64 }
}

/*
 * serix_spawn - Create a new user process from an ELF on the VFS.
 * @path: Absolute path to the ELF binary
 *
 * Return: child pid (> 0) on success, negative errno on failure
 */
pub fn serix_spawn(path: &str) -> i64 {
	serix_spawn_args(path, &[path])
}

/* Mount flags accepted by serix_mount() */
pub const MOUNT_RDONLY: u64 = 1;
pub const MOUNT_BIND: u64 = 2;

/*
 * MountRequest - Arguments passed by pointer to SYS_MOUNT
 *
 * Must match the kernel's MountRequest layout exactly.
 */
#[repr(C)]
pub struct MountRequest {
	pub dev_ptr: u64,
	pub dev_len: u64,
	pub target_ptr: u64,
	pub target_len: u64,
	pub flags: u64,
}

/*
 * serix_mount - Mount the filesystem on a block device at a mount point
 * @cap:     Capability carrying PLATFORM_ADMIN
 * @dev:     Device path, or existing directory for MOUNT_BIND
 * @target:  Absolute mount point, e.g. "/mnt"
 * @flags:   MOUNT_RDONLY, MOUNT_BIND, or 0
 *
 * Return: 0 on success, negative errno on failure
 */
pub fn serix_mount(cap: CapabilityRef, dev: &str, target: &str, flags: u64) -> i64 {
	let req = MountRequest {
		dev_ptr: dev.as_ptr() as u64,
		dev_len: dev.len() as u64,
		target_ptr: target.as_ptr() as u64,
		target_len: target.len() as u64,
		flags,
	};
	unsafe {
		syscall4(
			SYS_MOUNT,
			cap.slot,
			cap.generation as usize,
			&req as *const MountRequest as usize,
			core::mem::size_of::<MountRequest>(),
		) as i64
	}
}

/*
 * serix_umount - Remove a mount point
 * @cap:    Capability carrying PLATFORM_ADMIN
 * @target: Mount point to remove; "/" is refused with EBUSY
 *
 * Return: 0 on success, negative errno on failure
 */
pub fn serix_umount(cap: CapabilityRef, target: &str) -> i64 {
	unsafe {
		syscall4(SYS_UMOUNT, cap.slot, cap.generation as usize, target.as_ptr() as usize, target.len()) as i64
	}
}

/*
 * Initial stack pointer, captured by a program's entry point.
 *
 * The kernel lays out argc, argv, envp, and their strings on the stack
 * (docs/USERLAND.md section 6). A program that wants them calls
 * capture_args(rsp) as its first instruction, before the prologue moves
 * the stack pointer.
 */
static ARGS_RSP: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

/*
 * capture_args - Record the stack pointer a program was entered with
 * @rsp: Value of RSP at entry to the program's _start
 */
pub unsafe fn capture_args(rsp: usize) {
	ARGS_RSP.store(rsp, core::sync::atomic::Ordering::Relaxed);
}

/*
 * argc - Number of arguments the program was started with
 */
pub fn argc() -> usize {
	let rsp = ARGS_RSP.load(core::sync::atomic::Ordering::Relaxed);
	if rsp == 0 {
		return 0;
	}
	unsafe { *((rsp) as *const u64) as usize }
}

/*
 * arg - Borrow argument @index as bytes
 *
 * Return: Some(bytes) if the argument exists, None otherwise. The slice
 * points into the program's own stack and lives as long as it does.
 */
pub fn arg(index: usize) -> Option<&'static [u8]> {
	let rsp = ARGS_RSP.load(core::sync::atomic::Ordering::Relaxed);
	if rsp == 0 || index >= argc() {
		return None;
	}
	unsafe { startup_string(*((rsp + 8 + index * 8) as *const usize)) }
}

/* Borrow a NUL-terminated string from the kernel's bounded startup block. */
unsafe fn startup_string(address: usize) -> Option<&'static [u8]> {
	if address == 0 {
		return None;
	}
	let ptr = address as *const u8;
	for len in 0..8192 {
		if unsafe { *ptr.add(len) } == 0 {
			return Some(unsafe { core::slice::from_raw_parts(ptr, len) });
		}
	}
	None
}

/* env - Read one environment entry from the initial stack. */
pub fn env(index: usize) -> Option<&'static [u8]> {
	let rsp = ARGS_RSP.load(core::sync::atomic::Ordering::Relaxed);
	if rsp == 0 || index >= 64 {
		return None;
	}
	let entries = (rsp as *const usize).wrapping_add(argc() + 2);
	for i in 0..=index {
		let address = unsafe { *entries.add(i) };
		if address == 0 {
			return None;
		}
		if i == index {
			return unsafe { startup_string(address) };
		}
	}
	None
}

/* getenv - Read a named value from the initial environment. */
pub fn getenv(name: &str) -> Option<&'static str> {
	for index in 0..64 {
		let entry = core::str::from_utf8(env(index)?).ok()?;
		if let Some((key, value)) = entry.split_once('=') {
			if key == name {
				return Some(value);
			}
		}
	}
	None
}

/*
 * serix_spawn_args - Start a program with an argument vector
 * @path: Path to the ELF
 * @argv: Arguments; argv[0] becomes the name the program sees
 *
 * Return: child pid on success, negative errno on failure
 */
pub fn serix_spawn_args(path: &str, argv: &[&str]) -> i64 {
	spawn_at(ROOT_CAP, path, argv, &[])
}

pub const SEARCH_DIRS: [CapabilityRef; 2] = [
	CapabilityRef {
		slot: 4,
		generation: 1,
	},
	CapabilityRef {
		slot: 5,
		generation: 1,
	},
];
pub const EXEC_RIGHTS: u32 = (1 << 6) | (1 << 13);
pub fn grant(dir: DirHandle, pid: i64, rights: u32) -> i64 {
	let cap = dir.0.cap();
	unsafe {
		syscall4(
			SYS_GRANT,
			cap.slot,
			cap.generation as usize,
			pid as usize,
			rights as usize,
		) as i64
	}
}

pub fn spawn_at(dir: CapabilityRef, path: &str, argv: &[&str], envp: &[&str]) -> i64 {
	spawn_at_with_stdio(dir, path, argv, envp, [None; 3])
}

pub fn spawn_at_with_stdio(
	dir: CapabilityRef,
	path: &str,
	argv: &[&str],
	envp: &[&str],
	streams: [Option<CapabilityRef>; 3],
) -> i64 {
	spawn_at_with_files(dir, path, argv, envp, streams, &[])
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct InheritFile {
	pub source: u64,
	pub slot: u64,
	pub rights: u64,
}
impl InheritFile {
	pub fn new(cap: CapabilityRef, slot: u64, rights: u32) -> Self {
		Self {
			source: ((cap.generation as u64) << 32) | cap.slot as u64,
			slot,
			rights: rights as u64,
		}
	}
}

/* Thread-specific storage for a runtime value or a user-owned TLS block. */
pub fn serix_thread_word() -> usize {
	unsafe { syscall1(SYS_THREAD_WORD, 0) }
}

pub fn serix_replace_thread_word(value: usize) -> usize {
	unsafe { syscall2(SYS_THREAD_WORD, 1, value) }
}

/* Query or change FD_CLOEXEC on this descriptor alone. */
pub fn serix_fd_flags(cap: CapabilityRef, set: Option<bool>) -> isize {
	unsafe {
		syscall4(
			SYS_FD_FLAGS, cap.slot, cap.generation as usize,
			set.is_some() as usize, set.unwrap_or(false) as usize,
		) as isize
	}
}

/* Explicit fork grant: retain the source token with attenuated rights in the child. */
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ForkGrant { token: u64, rights: u64 }
impl ForkGrant {
	pub fn new(cap: CapabilityRef, rights: u32) -> Self {
		Self { token: ((cap.generation as u64) << 32) | cap.slot as u64, rights: rights as u64 }
	}
}

pub fn serix_fork(authority: CapabilityRef, grants: &[ForkGrant]) -> i64 {
	if grants.len() > 16 { return -22; }
	unsafe { syscall5(SYS_FORK, authority.slot, authority.generation as usize, grants.as_ptr() as usize, grants.len(), 0) as i64 }
}

/* Dedicated writable page for explicit, synchronized child communication. */
#[repr(C, align(4096))]
pub struct SharedPage(pub [core::sync::atomic::AtomicU64; 512]);

impl SharedPage {
	pub const fn zeroed() -> Self {
		Self([const { core::sync::atomic::AtomicU64::new(0) }; 512])
	}
}

/* The shared page must remain in static storage for the image lifetime. */
pub fn serix_fork_shared(
	authority: CapabilityRef,
	grants: &[ForkGrant],
	page: &'static SharedPage,
) -> i64 {
	if grants.len() > 16 { return -22; }
	unsafe {
		syscall5(
			SYS_FORK, authority.slot, authority.generation as usize,
			grants.as_ptr() as usize, grants.len(), page as *const _ as usize,
		) as i64
	}
}

/* Start a task in the caller's stable address space with explicit grants.
 * The caller owns the writable, 16-byte-aligned stack until the child is joined.
 * Entry must not return; use exit to terminate the calling task. */
pub unsafe fn serix_clone_thread(
	authority: CapabilityRef,
	entry: extern "C" fn(usize) -> !,
	arg: usize,
	stack_base: *mut u8,
	stack_len: usize,
	grants: &[ForkGrant],
) -> i64 {
	if grants.len() > 16 { return -22; }
	let request = [entry as usize, arg, stack_base as usize, stack_len, grants.as_ptr() as usize, grants.len()];
	unsafe { syscall4(SYS_CLONE, authority.slot, authority.generation as usize, request.as_ptr() as usize, core::mem::size_of_val(&request)) as i64 }
}

/* Replace this process with an executable from a delegated directory. */
pub fn exec_at(dir: CapabilityRef, path: &str, argv: &[&str], envp: &[&str]) -> i64 {
	if argv.len() > 16 || envp.len() > 16 { return -22; }
	let args = descriptors(argv);
	let env = descriptors(envp);
	let req = [path.as_ptr() as usize, path.len(), args.as_ptr() as usize, argv.len(), env.as_ptr() as usize, envp.len()];
	unsafe { syscall4(SYS_EXEC, dir.slot, dir.generation as usize, req.as_ptr() as usize, core::mem::size_of_val(&req)) as i64 }
}

fn descriptors(strings: &[&str]) -> [[usize; 2]; 16] {
	let mut out = [[0; 2]; 16];
	for (entry, s) in out.iter_mut().zip(strings) {
		*entry = [s.as_ptr() as usize, s.len()];
	}
	out
}

pub fn spawn_at_with_files(
	dir: CapabilityRef,
	path: &str,
	argv: &[&str],
	envp: &[&str],
	streams: [Option<CapabilityRef>; 3],
	files: &[InheritFile],
) -> i64 {
	if argv.len() > 16 || envp.len() > 16 || files.len() > 16 {
		return -22;
	}

	let args = descriptors(argv);
	let env = descriptors(envp);
	let token = |cap: CapabilityRef| ((cap.generation as usize) << 32) | cap.slot;
	let req = [
		path.as_ptr() as usize,
		path.len(),
		args.as_ptr() as usize,
		argv.len(),
		env.as_ptr() as usize,
		envp.len(),
		token(streams[0].unwrap_or(STDIN_CAP)),
		token(streams[1].unwrap_or(STDOUT_CAP)),
		token(streams[2].unwrap_or(STDERR_CAP)),
		files.as_ptr() as usize,
		files.len(),
	];
	unsafe {
		syscall4(
			SYS_SPAWN,
			dir.slot,
			dir.generation as usize,
			req.as_ptr() as usize,
			if files.is_empty() {
				72
			} else {
				core::mem::size_of_val(&req)
			},
		) as i64
	}
}

/*
 * FdSpec - Explicit non-stdio descriptor mapping for a new child.
 * parent_token == 0 is an explicit close entry.
 */
#[repr(C)]
#[derive(Clone, Copy)]
pub struct FdSpec {
	pub parent_token: u64,
	pub child_slot: u64,
	pub rights: u64,
}

pub fn fd_inherit(parent: CapabilityRef, child_slot: usize, rights: u32) -> FdSpec {
	FdSpec {
		parent_token: ((parent.generation as u64) << 32) | parent.slot as u64,
		child_slot: child_slot as u64,
		rights: rights as u64,
	}
}

pub fn fd_close(child_slot: usize) -> FdSpec {
	FdSpec {
		parent_token: 0,
		child_slot: child_slot as u64,
		rights: 0,
	}
}

/*
 * spawn_at_with_stdio_fds - Start a child with explicit non-stdio descriptors.
 * Returns (pid, child_tokens); child_tokens[i] is 0 for a close entry.
 */
pub fn spawn_at_with_stdio_fds(
	dir: CapabilityRef,
	path: &str,
	argv: &[&str],
	envp: &[&str],
	streams: [Option<CapabilityRef>; 3],
	fds: &[FdSpec],
) -> (i64, [u64; 16]) {
	let mut results = [0u64; 16];
	if argv.len() > 16 || envp.len() > 16 || fds.len() > 16 {
		return (-22, results);
	}
	fn descriptors(strings: &[&str]) -> [[usize; 2]; 16] {
		let mut out = [[0; 2]; 16];
		for (entry, s) in out.iter_mut().zip(strings) {
			*entry = [s.as_ptr() as usize, s.len()];
		}
		out
	}
	let args = descriptors(argv);
	let env = descriptors(envp);
	let token = |cap: CapabilityRef| ((cap.generation as usize) << 32) | cap.slot;
	let req = [
		path.as_ptr() as usize,
		path.len(),
		args.as_ptr() as usize,
		argv.len(),
		env.as_ptr() as usize,
		envp.len(),
		token(streams[0].unwrap_or(STDIN_CAP)),
		token(streams[1].unwrap_or(STDOUT_CAP)),
		token(streams[2].unwrap_or(STDERR_CAP)),
		fds.as_ptr() as usize,
		fds.len(),
		results.as_mut_ptr() as usize,
	];
	let pid = unsafe {
		syscall4(
			SYS_SPAWN,
			dir.slot,
			dir.generation as usize,
			req.as_ptr() as usize,
			core::mem::size_of_val(&req),
		) as i64
	};
	(pid, results)
}

/*
 * serix_wait - Wait for a child process to exit.
 * @pid: Child pid (-1 = any child)
 *
 * Return: (child_pid, exit_status) on success
 */
pub fn serix_wait(pid: i64) -> (i64, i32) {
	wait_with_options(pid, 0)
}

/* Poll a child: zero means it exists but has not exited, negative means error. */
pub fn serix_wait_nohang(pid: i64) -> (i64, i32) {
	wait_with_options(pid, 1)
}

fn wait_with_options(pid: i64, options: usize) -> (i64, i32) {
	let mut status: i32 = 0;
	let ret = unsafe {
		syscall5(
			SYS_WAIT, ROOT_CAP.slot, ROOT_CAP.generation as usize,
			pid as usize,
			&mut status as *mut i32 as usize,
			options,
		) as i64
	};
	(ret, status)
}

/*
 * serix_getdents - Read directory entries into a buffer.
 * @cap: File capability reference (must be open on a directory)
 * @buf: Buffer to write dirent64 records into
 *
 * Return: bytes written, 0 at EOF, negative errno on error
 */
pub fn serix_getdents(cap: CapabilityRef, buf: &mut [u8]) -> isize {
	unsafe { syscall4(SYS_GETDENTS, cap.slot, cap.generation as usize, buf.as_mut_ptr() as usize, buf.len()) as isize }
}

/* serix_dup - Duplicate fd capability to the next available descriptor */
pub fn serix_dup(cap: CapabilityRef) -> isize {
	unsafe { syscall3(SYS_DUP, cap.slot, cap.generation as usize, 0) as isize }
}

/* serix_dup2 - Duplicate old_fd capability to new_fd */
pub fn serix_dup2(old_cap: CapabilityRef, new_fd: usize) -> isize {
	unsafe { syscall3(SYS_DUP2, old_cap.slot, old_cap.generation as usize, new_fd) as isize }
}

/*
 * serix_pipe - Create a pipe.
 * @parent_cap: Capability reference to a parent directory (CONTROL right).
 * @fds: [read_fd, write_fd] output array.
 * @cap_fds: [cap_slot_r, cap_slot_w] output array.
 *
 * Return: 0 on success, negative errno on error
 */
pub fn serix_pipe(
	parent_cap: CapabilityRef,
	fds: &mut [u64; 2],
	cap_fds: &mut [u64; 2],
) -> isize {
	unsafe {
		syscall4(
			SYS_PIPE,
			parent_cap.slot,
			parent_cap.generation as usize,
			fds.as_mut_ptr() as usize,
			cap_fds.as_mut_ptr() as usize,
		) as isize
	}
}

/*
 * serix_create_port - Create an IPC port
 * @cap_handle: Output buffer for capability handle (16 bytes / 2 u64)
 *
 * Creates a new IPC port and grants the calling task a capability
 * with both send and receive rights.
 *
 * Return: Port ID on success, negative errno on error
 */
pub fn serix_create_port(cap_handle: &mut [u64; 2]) -> i64 {
	unsafe {
		syscall3(
			SYS_CREATE_PORT,
			ROOT_CAP.slot,
			ROOT_CAP.generation as usize,
			cap_handle.as_mut_ptr() as usize,
		) as i64
	}
}

/*
 * serix_create_notification_port - Create an async notification port
 * @cap_handle: Output buffer for capability handle (16 bytes / 2 u64)
 * @bitmask: Initial event bitmask to listen for
 *
 * Creates a port that supports async notifications via notify()/check_notification().
 *
 * Return: Port ID on success, negative errno on error
 */
pub fn serix_create_notification_port(cap_handle: &mut [u64; 2], bitmask: u64) -> i64 {
	unsafe {
		syscall4(
			SYS_CREATE_NOTIFICATION_PORT,
			ROOT_CAP.slot,
			ROOT_CAP.generation as usize,
			cap_handle.as_mut_ptr() as usize,
			bitmask as usize,
		) as i64
	}
}

/*
 * serix_notify - Send an async notification to a port
 * @cap:  capability reference for the notification port
 * @event_mask: Event bitmask
 *
 * Sets the event bitmask on the target port and wakes any blocked receiver.
 *
 * Return: 0 on success, negative errno on error
 */
pub fn serix_notify(cap: CapabilityRef, event_mask: u64) -> i64 {
	unsafe { syscall3(SYS_NOTIFY, cap.slot, cap.generation as usize, event_mask as usize) as i64 }
}

/*
 * serix_format - Format a block device with ext4 filesystem.
 * @admin_cap: Capability reference with PLATFORM_ADMIN right.
 * @dev_path: Device path (e.g., "/dev/sda").
 *
 * The kernel derives block_size defaults and inode_count from the device capacity.
 *
 * Returns: 0 on success, negative errno on error
 */
pub fn serix_format(admin_cap: CapabilityRef, dev_path: &str) -> i64 {
	unsafe {
		syscall5(
			SYS_FORMAT,
			admin_cap.slot,
			admin_cap.generation as usize,
			dev_path.as_ptr() as usize,
			dev_path.len(),
			4096,
		) as i64
	}
}

/* entry - Pass the untouched initial stack pointer to a normal Rust function. */
#[macro_export]
macro_rules! entry {
	($main:path) => {
		#[unsafe(naked)]
		#[unsafe(no_mangle)]
		pub extern "C" fn _start() -> ! {
			core::arch::naked_asm!("mov rdi, rsp", "call {}", sym $main);
		}
	};
}

/* serix_policy_reload - Replace the policy snapshot from a VFS file. */
pub fn serix_policy_reload(cap: CapabilityRef, path: &str) -> i64 {
	unsafe { syscall4(93, cap.slot, cap.generation as usize, path.as_ptr() as usize, path.len()) as i64 }
}

/* try_recv - Return a message ID or a negative errno without blocking. */
pub fn try_recv(cap: CapabilityRef, data: &mut [u8; IPC_MAX_DATA]) -> i64 {
	unsafe { syscall3(SYS_RECV, cap.slot, cap.generation as usize, data.as_mut_ptr() as usize) as i64 }
}

/* Dynamic handles are opaque outside ulib. */
#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Handle(u64);
pub type Errno = isize;
impl Handle {
	pub fn result(value: isize) -> Result<Self, Errno> {
		if value < 0 {
			Err(value)
		} else {
			Ok(Self(value as u64))
		}
	}
	pub fn cap(self) -> CapabilityRef {
		CapabilityRef {
			slot: self.0 as u32 as usize,
			generation: (self.0 >> 32) as u32,
		}
	}
	pub fn close(self) -> isize {
		serix_close(self.cap())
	}
	pub fn dup(self) -> Result<Self, Errno> {
		Self::result(serix_dup(self.cap()))
	}
	pub fn dup_to(self, target: Self) -> Result<Self, Errno> {
		Self::result(serix_dup2(self.cap(), target.0 as usize))
	}
}
#[derive(Clone, Copy, Debug)]
pub struct DirHandle(pub Handle);
pub fn opendir(parent: CapabilityRef, path: &str) -> Result<DirHandle, Errno> {
	Handle::result(unsafe {
		syscall4(
			SYS_OPENDIR,
			parent.slot,
			parent.generation as usize,
			path.as_ptr() as usize,
			path.len(),
		) as isize
	})
	.map(DirHandle)
}
pub fn open_at(parent: DirHandle, name: &str) -> Result<Handle, Errno> {
	if name.len() > 112 || matches!(name, "" | "." | "..") || name.contains(['/', '\0']) {
		return Err(-22);
	}
	Handle::result(serix_open(parent.0.cap(), name))
}
pub fn readdir(dir: DirHandle, buf: &mut [u8]) -> isize {
	let cap = dir.0.cap();
	unsafe {
		syscall4(
			SYS_READDIR,
			cap.slot,
			cap.generation as usize,
			buf.as_mut_ptr() as usize,
			buf.len(),
		) as isize
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn handles_preserve_generation_and_errno() {
		let cap = Handle::result((42 << 32) | 6).unwrap().cap();
		assert_eq!(
			cap,
			CapabilityRef {
				slot: 6,
				generation: 42
			}
		);
		assert_eq!(Handle::result(-9), Err(-9));
	}
	#[test]
	fn relative_open_rejects_invalid_components() {
		let dir = DirHandle(Handle(0));
		for name in ["", ".", "..", "../a", "a/b", "a\0b", "/root"] {
			assert_eq!(open_at(dir, name), Err(-22));
		}
	}
}

/* Open a writable output file relative to a directory with output-creation authority. */
pub fn open_output(parent: DirHandle, name: &str, append: bool) -> Result<Handle, Errno> {
	let cap = parent.0.cap();
	let result = unsafe { syscall5(SYS_OPEN_OUTPUT, cap.slot, cap.generation as usize, name.as_ptr() as usize, name.len(), append as usize) as isize };
	Handle::result(result)
}

/* UTC milliseconds since the Unix epoch, or -11 before synchronization. */
pub fn serix_wall_ms() -> i64 {
	unsafe { syscall0(45) as i64 }
}

pub fn serix_set_wall_ms(cap: CapabilityRef, ms: u64) -> i64 {
	unsafe { syscall3(46, cap.slot, cap.generation as usize, ms as usize) as i64 }
}
