/*
 * System Call Handler
 *
 * Implements fast system calls using SYSCALL/SYSRET instructions.
 * Handles system call entry, register marshaling, and return to userspace.
 */

use alloc::string::String;
use alloc::sync::Arc;
use core::arch::naked_asm;
use hal::serial_println;
use x86_64::registers::model_specific::{Efer, EferFlags, LStar, SFMask, Star};
use x86_64::registers::rflags::RFlags;
use x86_64::structures::paging::mapper::TranslateResult;
use x86_64::structures::paging::{Page, PageTableFlags, Size4KiB, Translate};
use x86_64::VirtAddr;
/*
 * Serix System Call Numbers
 *
 * Grouped by subsystem. These are Serix-native numbers — not Linux-compatible.
 * Both this table and ulib/src/lib.rs must be kept in sync.
 *
 * Process group (0–9):
 *   0  EXIT        Terminate the calling process
 *   1  YIELD       Voluntarily yield the CPU to the scheduler
 *   2  GETPID      Return the calling task's ID
 *   3  GETPPID     Return the parent task's ID
 *   4  SPAWN       Create a new process from an ELF path on the VFS
 *   5  WAIT        Wait for a child process to exit
 *
 * File I/O group (10–19):
 *   10 OPEN        Open a VFS path, return an fd
 *   11 CLOSE       Close an fd
 *   12 READ        Read bytes from an fd into a user buffer
 *   13 WRITE       Write bytes from a user buffer to an fd
 *   14 SEEK        Set the file offset for an fd
 *   15 DUP         Duplicate an fd to the next available descriptor
 *   16 DUP2        Duplicate an fd to a specific descriptor number
 *   17 PIPE        Create a unidirectional pipe, return [read_fd, write_fd]
 *   18 GETDENTS    Read directory entries in dirent64 format
 *
 * Filesystem group (20–29):
 *   20 MKDIR       Create a directory at the given VFS path
 *   21 UNLINK      Delete a file at the given VFS path
 *
 * IPC group (30–39):
 *   30 SEND        Send a message to an IPC port
 *   31 RECV        Receive a message from an IPC port (non-blocking)
 *   32 RECV_BLOCK  Receive a message from an IPC port (blocking)
 */
pub const SYS_EXIT: u64 = 0;
pub const SYS_YIELD: u64 = 1;
pub const SYS_GETPID: u64 = 2;
pub const SYS_GETPPID: u64 = 3;
pub const SYS_SPAWN: u64 = 4;
pub const SYS_WAIT: u64 = 5;

pub const SYS_OPEN: u64 = 10;
pub const SYS_CLOSE: u64 = 11;
pub const SYS_READ: u64 = 12;
pub const SYS_WRITE: u64 = 13;
pub const SYS_SEEK: u64 = 14;
pub const SYS_DUP: u64 = 15;
pub const SYS_DUP2: u64 = 16;
pub const SYS_PIPE: u64 = 17;
pub const SYS_GETDENTS: u64 = 18;

pub const SYS_MKDIR: u64 = 20;
pub const SYS_UNLINK: u64 = 21;
pub const SYS_RMDIR: u64 = 22;
pub const SYS_FORMAT: u64 = 23;

/* Memory management group (90-99): */
pub const SYS_MMAP: u64 = 90;
pub const SYS_MUNMAP: u64 = 91;

/* File utility group (92): */
pub const SYS_FILE_READ: u64 = 92;

/* Policy management group (93-94): */
pub const SYS_POLICY_RELOAD: u64 = 93;

/* Mount group (94-95): */
pub const SYS_MOUNT: u64 = 94;
pub const SYS_UMOUNT: u64 = 95;

/* Mount flags */
pub const MOUNT_FLAG_READ_ONLY: u64 = 1;

/*
 * UserArg - One argument or environment string
 *
 * Arrays of these are passed to SYS_SPAWN so a program receives arguments
 * without the kernel assuming C strings.
 */
#[repr(C)]
#[derive(Clone, Copy)]
pub struct UserArg {
	pub ptr: u64,
	pub len: u64,
}

/* Argument-vector limits; each string and the total are capped so a caller
 * cannot make the kernel walk unbounded user memory. */
const MAX_ARG_COUNT: usize = 64;
const MAX_ARG_BYTES: usize = 8192;

/*
 * copy_from_user - Copy a user range into a kernel-owned buffer
 * @src: User virtual address
 * @dst: Kernel destination; also the number of bytes to copy
 *
 * Walks the calling task's page tables from CR3 and reads the frames
 * through the HHDM instead of dereferencing @src in Ring 0, so an unmapped
 * or supervisor-only page returns EFAULT rather than faulting the kernel.
 * Returns an errno on failure.
 */
fn copy_from_user(src: u64, dst: &mut [u8]) -> Result<(), u64> {
	if dst.is_empty() {
		return Ok(());
	}
	if !is_user_accessible(src as *const u8, dst.len()) {
		return Err(ERRNO_EFAULT);
	}
	/* CR3 still holds the caller's address space: syscalls run with the task's
	 * page table loaded, and every user PML4 copies the kernel half. */
	let mapper = unsafe { memory::init_offset_page_table(memory::hhdm_offset()) };
	let mut done = 0usize;
	while done < dst.len() {
		let va = VirtAddr::new(src + done as u64);
		let page = Page::<Size4KiB>::containing_address(va);
		let in_page = (va.as_u64() - page.start_address().as_u64()) as usize;
		let chunk = core::cmp::min(4096 - in_page, dst.len() - done);
		match mapper.translate(va) {
			TranslateResult::Mapped {
				frame,
				offset,
				flags,
			} => {
				if !flags.contains(PageTableFlags::USER_ACCESSIBLE) {
					return Err(ERRNO_EFAULT);
				}
				let phys = frame.start_address() + offset;
				let src_ptr = (memory::hhdm_offset() + phys.as_u64()).as_ptr::<u8>();
				unsafe {
					core::ptr::copy_nonoverlapping(src_ptr, dst[done..].as_mut_ptr(), chunk);
				}
			}
			_ => return Err(ERRNO_EFAULT),
		}
		done += chunk;
	}
	Ok(())
}

/*
 * copy_user_string - Copy one user string into a kernel-owned String
 * @ptr:  User virtual address of the bytes
 * @len:  Byte count; zero is allowed and yields an empty string
 *
 * The bytes are copied first and validated on the kernel copy, never on the
 * user mapping, so the check cannot race a concurrent unmap. Interior NULs
 * are rejected: the child receives NUL-terminated strings on its stack, so an
 * embedded NUL would silently truncate the argument.
 */
fn copy_user_string(ptr: u64, len: usize) -> Result<String, u64> {
	if len > MAX_ARG_BYTES {
		return Err(ERRNO_EINVAL);
	}
	let mut bytes = alloc::vec![0u8; len];
	copy_from_user(ptr, &mut bytes)?;
	if bytes.contains(&0) {
		return Err(ERRNO_EINVAL);
	}
	String::from_utf8(bytes).map_err(|_| ERRNO_EINVAL)
}

/*
 * copy_user_args - Copy a user argument vector into kernel-owned strings
 * @ptr:    Pointer to an array of UserArg
 * @count:  Number of entries
 * @out:    Destination vector of owned strings
 *
 * Returns an errno on failure. The descriptor array is copied in first, so
 * nothing in this function dereferences user memory directly; each string is
 * then range-checked, copied, and validated as UTF-8 on the kernel copy.
 */
fn copy_user_args(ptr: u64, count: usize, out: &mut alloc::vec::Vec<String>) -> Result<(), u64> {
	if count > MAX_ARG_COUNT {
		return Err(ERRNO_EINVAL);
	}
	if count == 0 {
		return Ok(());
	}

	/* UserArg is repr(C) over two u64 fields, so the descriptor array can be
	 * copied through a byte view of the destination buffer. */
	let mut raw = alloc::vec![UserArg { ptr: 0, len: 0 }; count];
	let array_bytes = count * core::mem::size_of::<UserArg>();
	unsafe {
		let dst = core::slice::from_raw_parts_mut(raw.as_mut_ptr() as *mut u8, array_bytes);
		copy_from_user(ptr, dst)?;
	}

	let mut total = 0usize;
	for arg in raw {
		let len = arg.len as usize;
		total += len;
		if total > MAX_ARG_BYTES {
			return Err(ERRNO_EINVAL);
		}
		out.push(copy_user_string(arg.ptr, len)?);
	}
	Ok(())
}

/*
 * MountRequest - User-supplied mount arguments
 *
 * Passed by pointer because a mount needs two strings plus a flag, which
 * does not fit in the remaining argument registers.
 */
#[repr(C)]
pub struct MountRequest {
	pub dev_ptr: u64,
	pub dev_len: u64,
	pub target_ptr: u64,
	pub target_len: u64,
	pub flags: u64,
}

pub const SYS_SEND: u64 = 30;
pub const SYS_RECV: u64 = 31;
pub const SYS_RECV_BLOCK: u64 = 32;
pub const SYS_CREATE_PORT: u64 = 33;
pub const SYS_CREATE_NOTIFICATION_PORT: u64 = 34;
pub const SYS_NOTIFY: u64 = 35;

/* Error codes (negative errno values represented as u64) */
pub const ERRNO_EBADF: u64 = u64::MAX - 8; /* Bad file descriptor (errno 9) */
pub const ERRNO_ECHILD: u64 = u64::MAX - 9; /* No child processes (errno 10) */
pub const ERRNO_EAGAIN: u64 = u64::MAX - 11; /* Resource temporarily unavailable */
pub const ERRNO_ENOMEM: u64 = u64::MAX - 11; /* Out of memory (errno 12) */
pub const ERRNO_EFAULT: u64 = u64::MAX - 13; /* Bad address (errno 14) */
pub const ERRNO_ENOENT: u64 = u64::MAX - 2; /* No such file or entry */
pub const ERRNO_EINVAL: u64 = u64::MAX - 21; /* Invalid argument (errno 22) */
pub const ERRNO_ENOTDIR: u64 = u64::MAX - 19; /* Not a directory (errno 20) */
pub const ERRNO_EPIPE: u64 = u64::MAX - 31; /* Broken pipe (errno 32) */
pub const ERRNO_EPERM: u64 = u64::MAX - 1; /* Operation not permitted (errno 1) */
pub const ERRNO_ENOTBLK: u64 = u64::MAX - 15; /* Not a block device (errno 16) */
pub const ERRNO_EBUSY: u64 = u64::MAX - 17; /* Device or resource busy (errno 16) */
pub const ERRNO_EROFS: u64 = u64::MAX - 31; /* Read-only filesystem (errno 30) */

/* ------------------------------------------------------------------ */
/*  Capability authorization metadata                                  */
/* ------------------------------------------------------------------ */

/// The object class a protected syscall must derive from validated
/// authority. This table is intentionally exhaustive: adding a dispatcher
/// arm requires deciding whether it is unprotected or which authority it
/// consumes before implementation can proceed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyscallAuthorization {
	Unprotected,
	Capability { rights: capability::Rights },
}

/// authorization_for - The mandatory authorization class for a syscall.
///
/// Object identity is supplied by the validated capability record, never by
/// a raw syscall object identifier.  The ABI migration consumes this table
/// incrementally; keeping it central prevents new raw-authority paths.
pub const fn authorization_for(nr: u64) -> SyscallAuthorization {
	use capability::Rights;
	match nr {
		SYS_EXIT | SYS_YIELD | SYS_GETPID | SYS_GETPPID => SyscallAuthorization::Unprotected,
		SYS_SPAWN => SyscallAuthorization::Capability { rights: Rights::SPAWN },
		SYS_WAIT => SyscallAuthorization::Capability { rights: Rights::WAIT },
		SYS_OPEN => SyscallAuthorization::Capability { rights: Rights::LOOKUP },
		SYS_CLOSE => SyscallAuthorization::Capability { rights: Rights::WRITE },
		SYS_READ | SYS_GETDENTS => SyscallAuthorization::Capability { rights: Rights::READ },
		SYS_WRITE => SyscallAuthorization::Capability { rights: Rights::WRITE },
		SYS_SEEK => SyscallAuthorization::Capability { rights: Rights::SEEK },
		SYS_DUP | SYS_DUP2 => SyscallAuthorization::Capability { rights: Rights::DUP },
		SYS_PIPE => SyscallAuthorization::Capability { rights: Rights::CONTROL },
		SYS_MKDIR | SYS_UNLINK | SYS_RMDIR => SyscallAuthorization::Capability { rights: Rights::METADATA },
		SYS_FORMAT => SyscallAuthorization::Capability { rights: Rights::PLATFORM_ADMIN },
		SYS_MOUNT | SYS_UMOUNT => SyscallAuthorization::Capability { rights: Rights::PLATFORM_ADMIN },
		SYS_MMAP => SyscallAuthorization::Capability { rights: Rights::MMAP },
		SYS_MUNMAP => SyscallAuthorization::Capability { rights: Rights::MUNMAP },
		SYS_FILE_READ => SyscallAuthorization::Capability { rights: Rights::READ },
		SYS_POLICY_RELOAD => SyscallAuthorization::Capability { rights: Rights::PLATFORM_ADMIN },
		SYS_SEND => SyscallAuthorization::Capability { rights: Rights::SEND },
		SYS_RECV | SYS_RECV_BLOCK => SyscallAuthorization::Capability { rights: Rights::RECV },
		SYS_CREATE_PORT | SYS_CREATE_NOTIFICATION_PORT => SyscallAuthorization::Capability { rights: Rights::CONTROL },
		SYS_NOTIFY => SyscallAuthorization::Capability { rights: Rights::NOTIFY },
		_ => SyscallAuthorization::Unprotected,
	}
}

/* Userspace memory validation constants */
const USER_SPACE_START: u64 = 0x0000_0000_0000_0000;
const USER_SPACE_END: u64 = 0x0000_8000_0000_0000; /* 128 TiB - typical userspace limit */

/* authorize_current_ipc - Resolve an IPC object only through the caller's
 * slot-generation reference. The port number is derived after validation and
 * never accepted as syscall authority. */
fn authorize_current_ipc(slot: u64, generation: u64, rights: capability::Rights) -> Result<u64, u64> {
	let reference = capability::CapabilityRef::from_syscall(slot as usize, generation as u32);
	let task = task::scheduler::current_task_arc().ok_or(ERRNO_EPERM)?;
	let cspace = task.lock().cspace.clone();
	let cspace = cspace.lock();
	let store = capability::global_cap_store().lock();

	/* Resolve slot → CapabilityId (rejects stale generations) */
	let id = cspace.resolve(reference).map_err(capability::syscall::capability_error_to_errno)?;
	let record = store.lookup(id).ok_or(ERRNO_ENOENT)?;

	/* Extract port_id from capability type */
	let port_id = match record.cap_type {
		capability::CapabilityType::IpcPort { port_id, .. }
		| capability::CapabilityType::AsyncNotification { port_id } => port_id,
		_ => return Err(ERRNO_EPERM),
	};

	/* Centralized authorization gate */
	let request = capability::CapabilityRequest {
		object: capability::ObjectId(port_id),
		required_rights: rights,
		operation: "ipc",
		caller: task::scheduler::current_task_id(),
		expected_type: None,
		expected_rights: None,
	};
	let _slot = capability::syscall::authorize_syscall(
		&store, &cspace, task::scheduler::current_task_id(),
		reference, request, 0,
	)?;

	Ok(port_id)
}

/* authorize_current_inode - Resolve an inode object only through the caller's
 * slot-generation reference. Returns the Arc<dyn INode> after validating
 * authority via authorize_syscall(). The pointer is derived after validation
 * and never accepted as syscall authority. */
fn authorize_current_inode(slot: usize, generation: u32, rights: capability::Rights) -> Result<Arc<dyn vfs::INode>, u64> {
	let reference = capability::CapabilityRef::from_syscall(slot, generation);
	let task = task::scheduler::current_task_arc().ok_or(ERRNO_EPERM)?;
	let cspace = task.lock().cspace.clone();
	let cspace = cspace.lock();
	let store = capability::global_cap_store().lock();

	/* Resolve slot → CapabilityId (rejects stale generations) */
	let id = cspace.resolve(reference).map_err(capability::syscall::capability_error_to_errno)?;

	/* Look up record in store */
	let record = store.lookup(id).ok_or(ERRNO_ENOENT)?;

	/* Extract inode pointer from CapabilityType::Inode */
	let ptr = match record.cap_type {
		capability::CapabilityType::Inode { ptr } => ptr,
		_ => return Err(ERRNO_EPERM),
	};

	/* Centralized authorization gate */
	let request = capability::CapabilityRequest {
		object: capability::ObjectId(ptr),
		required_rights: rights,
		operation: "inode",
		caller: task::scheduler::current_task_id(),
		expected_type: Some(capability::CapabilityType::Inode { ptr }),
		expected_rights: Some(rights),
	};
	let slot_idx = capability::syscall::authorize_syscall(
		&store, &cspace, task::scheduler::current_task_id(),
		reference, request, 0,
	)?;

	/* Look up the Arc in the FD table by validated slot index */
	let file = crate::fd::get(task::scheduler::current_task_id(), slot_idx as u64)
		.ok_or(ERRNO_EBADF)?;

	Ok(file.inode.clone())
}

/* resolve_path_capability - Parse a path and validate authority on the parent directory.
 * @cap_slot/cap_gen: Capability reference to the parent directory
 * @path_ptr/path_len: The full path being operated on
 * @rights: Required rights on the parent directory
 *
 * Returns the parent Arc<dyn INode> after validating capability authority.
 * The path is parsed to extract the filename from the parent directory.
 */
fn resolve_path_capability(
	cap_slot: usize,
	cap_gen: u32,
	path_ptr: *const u8,
	path_len: usize,
	rights: capability::Rights,
) -> Result<Arc<dyn vfs::INode>, u64> {
	let path = unsafe { core::slice::from_raw_parts(path_ptr, path_len) };
	let path_str = core::str::from_utf8(path).map_err(|_| ERRNO_EINVAL)?;

	/* Parse parent directory path and filename */
	let parent_path = match path_str.rfind('/') {
		Some(0) => "/",
		Some(pos) => &path_str[..pos],
		None => "/",
	};

	/* Validate capability on parent directory */
	let parent_ino = authorize_current_inode(cap_slot, cap_gen, rights)?;

	/* Verify the capability actually points to the parent directory.
	 * Compare Arc pointers (same kernel object) rather than content. */
	let resolved = vfs::lookup_path(parent_path);
	let cap_ptr = Arc::as_ptr(&parent_ino) as *const () as usize;
	let resolved_ptr = resolved.as_ref().map(|a| Arc::as_ptr(a) as *const () as usize);
	if Some(cap_ptr) != resolved_ptr {
		return Err(ERRNO_EPERM);
	}

	Ok(parent_ino)
}

/*
 * init_syscalls - Initialize system call support
 *
 * Configures MSRs for SYSCALL/SYSRET instructions:
 * - Enables System Call Extensions in EFER
 * - Sets LSTAR to point to syscall entry handler
 * - Configures STAR with kernel and user segment selectors
 * - Sets SFMASK to mask interrupts during syscall entry
 */
pub fn init_syscalls() {
	task::USER_FAULT_HOOK.call_once(|| |code| {
		syscall_dispatcher(SYS_EXIT, code as u64, 0, 0, 0, 0);
		unreachable!()
	});
	/* Enable System Call Extensions (SCE) in EFER */
	unsafe {
		let mut efer = Efer::read();
		efer |= EferFlags::SYSTEM_CALL_EXTENSIONS;
		Efer::write(efer);
	}

	/* Setup LSTAR (Target RIP for syscall) */
	let syscall_addr = syscall_entry as usize as u64;
	LStar::write(VirtAddr::new(syscall_addr));

	/*
	 * Setup STAR (Segment Selectors)
	 *
	 * The GDT (gdt.rs) puts user data at index 4 (0x23) and user code at
	 * index 5 (0x2b); the Ring 3 trampoline in process.rs loads the same
	 * pair. Star::write expects the SYSRET code selector, and stores
	 * (code - 16) in STAR[63:48], from which hardware derives
	 *   SYSRET CS = STAR[63:48] + 16 = user code (0x2b)
	 *   SYSRET SS = STAR[63:48] + 8  = user data (0x23)
	 * Passing user data as the code selector instead makes SYSRET return
	 * with CS pointing at the data descriptor, and any later iretq to that
	 * frame faults with #GP(0x20).
	 */
	Star::write(
		x86_64::structures::gdt::SegmentSelector::new(5, x86_64::PrivilegeLevel::Ring3),
		x86_64::structures::gdt::SegmentSelector::new(4, x86_64::PrivilegeLevel::Ring3),
		x86_64::structures::gdt::SegmentSelector::new(1, x86_64::PrivilegeLevel::Ring0),
		x86_64::structures::gdt::SegmentSelector::new(2, x86_64::PrivilegeLevel::Ring0),
	)
	.unwrap();

	/* Setup SFMASK to mask interrupts and traps on entry */
	SFMask::write(RFlags::INTERRUPT_FLAG | RFlags::TRAP_FLAG);
}

/*
 * is_user_accessible - Validate userspace pointer range
 * @ptr: Pointer to validate
 * @len: Length of memory region
 *
 * Returns true if the entire memory range [ptr, ptr+len) is in valid userspace.
 */
#[inline]
fn is_user_accessible(ptr: *const u8, len: usize) -> bool {
	let addr = ptr as u64;
	let end_addr = addr.saturating_add(len as u64);

	/* Check for overflow and valid userspace range */
	addr >= USER_SPACE_START && end_addr <= USER_SPACE_END && end_addr > addr && !ptr.is_null()
}

/*
 * syscall_entry - Low-level syscall entry point
 *
 * Naked assembly function that handles the transition from user to kernel mode.
 * Saves user context, switches to kernel stack, and calls the dispatcher.
 */
/*
 * syscall_entry - Low-level syscall entry point
 *
 * Naked assembly function that handles the transition from user to kernel mode.
 * Saves ALL user context, switches to kernel stack, calls dispatcher,
 * and restores context exactly as it was (except RAX).
 */
#[unsafe(naked)]
unsafe extern "C" fn syscall_entry() {
	naked_asm!(
		/* 1. Swap to kernel GS and save user stack */
		"swapgs",
		"mov gs:[16], rsp",      /* Save user stack pointer */
		"mov rsp, gs:[8]",       /* Load kernel stack pointer */

		/* 2. Align stack to 16 bytes */
		"and rsp, ~0xF",
		/* Preserve user RSP on this task's stack across blocking dispatch.
		 * The next syscall on this CPU overwrites the per-CPU scratch slot. */
		"push qword ptr gs:[16]",
		"swapgs",

		/* 3. Save User Context (The "Trap Frame") */
		/* We must save registers that we clobber or that the ABI expects preserved */
		"push r11",              /* User RFLAGS (clobbered by syscall) */
		"push rcx",              /* User RIP (clobbered by syscall) */

		/* Save arguments & callee-saved registers */
		"push r9",
		"push r8",
		"push r10",
		"push rdx",
		"push rsi",
		"push rdi",
		"push rax",              /* Save original RAX (syscall nr) just in case */

		"push rbp",
		"push rbx",
		"push r12",
		"push r13",
		"push r14",
		"push r15",

		/* 4. Prepare Arguments for syscall_dispatcher (System V ABI) */
		/*
		 * Kernel Function: fn(nr, arg1, arg2, arg3, arg4, arg5)
		 * Mapping:
		 * RDI <- RAX (nr)
		 * RSI <- RDI (arg1)
		 * RDX <- RSI (arg2)
		 * RCX <- RDX (arg3)
		 * R8  <- R10 (arg4 - syscall puts it here)
		 * R9  <- R8  (arg5)
		 */
		"mov r9, r8",            /* arg5 */
		"mov r8, r10",           /* arg4 */
		"mov rcx, rdx",          /* arg3 */
		"mov rdx, rsi",          /* arg2 */
		"mov rsi, rdi",          /* arg1 */
		"mov rdi, rax",          /* syscall number */

		/* 5. Call Dispatcher */
		"call {syscall_handler}",

		/* RAX now holds the return value. We must NOT overwrite it when restoring. */

		/* 6. Restore Context */
		"pop r15",
		"pop r14",
		"pop r13",
		"pop r12",
		"pop rbx",
		"pop rbp",

		/* Skip RAX on stack (we want to keep the new return value in real RAX) */
		"add rsp, 8",

		"pop rdi",
		"pop rsi",
		"pop rdx",
		"pop r10",
		"pop r8",
		"pop r9",

		"pop rcx",               /* User RIP */
		"pop r11",               /* User RFLAGS */

		/* 7. Return to Userspace */
		"pop rsp",
		"sysretq",
		syscall_handler = sym syscall_dispatcher,
	);
}

/*
 * syscall_dispatcher - High-level syscall handler
 * @nr: System call number
 * @arg1: First argument
 * @arg2: Second argument
 * @arg3: Third argument
 * @arg4: Fourth argument (optional, for future use)
 * @arg5: Fifth argument (optional, for future use)
 *
 * Dispatches system calls to appropriate handlers based on the syscall number.
 * Returns the syscall result in RAX (0 or positive on success, negative errno on error).
 */
#[unsafe(no_mangle)]
extern "C" fn syscall_dispatcher(
	nr: u64,
	arg1: u64,
	arg2: u64,
	arg3: u64,
	arg4: u64,
	arg5: u64,
) -> u64 {
	match nr {
		SYS_READ => {
			/* Read system call: cap_slot, cap_gen, buffer pointer, length */
			let _inode = match authorize_current_inode(arg1 as usize, arg2 as u32, capability::Rights::READ) {
				Ok(ino) => ino,
				Err(errno) => return errno,
			};
			let fd = arg1;
			let ptr = arg3 as *mut u8;
			let len = arg4 as usize;

			if len == 0 {
				return 0;
			}
			if !is_user_accessible(ptr, len) {
				return ERRNO_EFAULT;
			}

			/* fd 0: direct keyboard read (PS/2 fallback, works even without init_stdio) */
			if fd == 0 {
				if let Some(k) = keyboard::pop_key() {
					unsafe { *ptr = k };
					return 1;
				}
				return ERRNO_EAGAIN;
			}

			let task_id = task::scheduler::current_task_id();
			if let Some(file) = crate::fd::get(task_id, fd) {
				let mut off = file.offset.lock();
				let buf = unsafe { core::slice::from_raw_parts_mut(ptr, len) };
				let n = file.inode.read(*off, buf);
				*off += n;
				n as u64
			} else {
				ERRNO_EBADF
			}
		}
		SYS_WRITE => {
			/* Write system call: cap_slot, cap_gen, buffer pointer, length */
			match authorize_current_inode(arg1 as usize, arg2 as u32, capability::Rights::WRITE) {
				Ok(_) => {},
				Err(errno) => return errno,
			};
			let ptr = arg3 as *const u8;
			let len = arg4 as usize;

			if !is_user_accessible(ptr, len) {
				return ERRNO_EFAULT;
			}

			let task_id = task::scheduler::current_task_id();
			if let Some(file) = crate::fd::get(task_id, arg1) {
				/* A node from a read-only mount refuses writes; answer EROFS
				 * rather than reporting a successful zero-byte write. */
				if file.inode.is_read_only() {
					return ERRNO_EROFS;
				}
				let mut off = file.offset.lock();
				let buf = unsafe { core::slice::from_raw_parts(ptr, len) };
				let n = file.inode.write(*off, buf);
				*off += n;
				n as u64
			} else {
				ERRNO_EBADF
			}
		}

		SYS_EXIT => {
			/*
			 * Exit — terminate the calling task.
			 * Marks the task Zombie, closes all fds, wakes any waiting parent,
			 * then context-switches away. Never returns to the caller.
			 */
			let status = arg1 as i32;
			if task::scheduler::current_task_arc().is_some_and(|t| t.lock().name == "init") {
				hal::serial_println!("[boot] init exited, starting recovery kshell");
				crate::kshell::spawn_kshell().expect("recovery shell");
			}
			hal::serial_println!("[SYSCALL] SYS_EXIT status={}", status);

			x86_64::instructions::interrupts::without_interrupts(|| {
				let old_arc = match task::scheduler::take_current() {
					Some(t) => t,
					None => loop {
						hal::cpu::halt();
					},
				};

				{
					let mut t = old_arc.lock();
					t.exit_status = Some(status);
					t.set_state(task::TaskState::Zombie);
				}

				let task_id = old_arc.lock().id.0;
				crate::fd::cleanup(task_id);

				/* Wake parent if it is blocked in SYS_WAIT4 */
				let parent_id = old_arc.lock().parent_id;
				if parent_id != 0 {
					if let Some(par) = CHILD_WAITERS.lock().remove(&parent_id) {
						let waiting = par.lock().waiting_for_child;
						if waiting {
							par.lock().waiting_for_child = false;
							task::scheduler::wake_task(par);
						}
					}
				}

				task::scheduler::push_zombie(old_arc);

				/* Switch to next task */
				if let Some(new_arc) = task::scheduler::pick_next_task() {
					if let Some(hook) = task::SWITCH_HOOK.get() {
						let ks = new_arc.lock().kstack;
						if ks.as_u64() != 0 {
							hook(ks);
						}
					}
					let new_ctx = {
						let g = new_arc.lock();
						&g.context as *const task::CPUContext
					};
					/* Use a dummy old context (never resumed) */
					static mut DUMMY_CTX: task::CPUContext = task::CPUContext {
						rsp: 0,
						rbp: 0,
						rbx: 0,
						r12: 0,
						r13: 0,
						r14: 0,
						r15: 0,
						rip: 0,
						rflags: 0,
						cs: 0,
						ss: 0,
						fs: 0,
						gs: 0,
						ds: 0,
						es: 0,
						fs_base: 0,
						gs_base: 0,
						cr3: 0,
						ipc_msg_ptr: 0,
						ipc_msg_valid: false,
						fx: task::FxSaveArea::new(),
					};
					unsafe {
						task::context_switch::context_switch(
							core::ptr::addr_of_mut!(DUMMY_CTX),
							new_ctx,
						);
					}
				}
			});
			loop {
				hal::cpu::halt();
			}
		}

		SYS_GETPID => task::scheduler::current_task_id(),

		SYS_GETPPID => {
			let id = task::scheduler::current_task_id();
			if let Some(arc) = task::scheduler::current_task_arc() {
				arc.lock().parent_id
			} else {
				0
			}
		}

		SYS_WAIT => {
			/*
			 * Wait for a child process to exit.
			 * arg1: pid (-1 = any child)
			 * arg2: pointer to i32 for exit status (may be null)
			 * arg3: options (WNOHANG = 1)
			 */
			let pid = arg1 as i64;
			let status_ptr = arg2 as *mut i32;
			let wnohang = arg3 & 1 != 0;

			let task_id = task::scheduler::current_task_id();

			/* Check if the requested child is actually our child */
			if pid > 0 {
				let is_child = task::scheduler::current_task_arc()
					.map(|a| a.lock().children.contains(&(pid as u64)))
					.unwrap_or(false);
				if !is_child {
					return ERRNO_ECHILD;
				}
			} else {
				/* pid == -1: check we have at least one child */
				let has_children = task::scheduler::current_task_arc()
					.map(|a| !a.lock().children.is_empty())
					.unwrap_or(false);
				if !has_children {
					return ERRNO_ECHILD;
				}
			}

			loop {
				if let Some(zombie) = task::scheduler::find_zombie_child(task_id, pid) {
					let (child_pid, exit_status) = {
						let t = zombie.lock();
						(t.id.0, t.exit_status.unwrap_or(0))
					};

					/* Remove from parent's children list */
					if let Some(par) = task::scheduler::current_task_arc() {
						par.lock().children.retain(|&id| id != child_pid);
					}

					/* Write status to userspace if pointer is valid */
					if !status_ptr.is_null() && is_user_accessible(status_ptr as *const u8, 4) {
						unsafe {
							*status_ptr = (exit_status & 0xFF) << 8;
						}
					}

					return child_pid;
				}

				if wnohang {
					return 0;
				}

				/* No zombie yet — block until a child exits */
				x86_64::instructions::interrupts::without_interrupts(|| {
					if let Some(arc) = task::scheduler::current_task_arc() {
						arc.lock().waiting_for_child = true;
						CHILD_WAITERS.lock().insert(task_id, arc);
					}
					task::block_current_and_switch();

				});
			}
		}

		SYS_SPAWN => {
			/*
			 * Spawn a new user process from an ELF on the VFS.
			 * arg1: path pointer, arg2: path length
			 * Returns: child pid on success, errno on failure
			 */
			let len = arg2 as usize;
			if len == 0 || len > MAX_ARG_BYTES {
				return ERRNO_EINVAL;
			}
			/* The path is copied before it is validated, for the same reason the
			 * argument vectors are: the kernel must not read user pages. */
			let path = match copy_user_string(arg1, len) {
				Ok(path) => path,
				Err(errno) => return errno,
			};

			/* Optional argument vector: an array of (pointer, length) pairs. A
			 * zero array pointer keeps the legacy form, where argv is just the
			 * program path. */
			let mut args: alloc::vec::Vec<String> = alloc::vec::Vec::new();
			let mut envs: alloc::vec::Vec<String> = alloc::vec::Vec::new();
			if arg3 == 0 {
				args.push(path.clone());
			} else if let Err(errno) = copy_user_args(arg3, arg4 as usize, &mut args) {
				return errno;
			}
			/* envp is empty for now (docs/USERLAND.md section 6); the sixth
			 * argument register is not part of the dispatch signature. */
			let _ = arg5;

			let argv: alloc::vec::Vec<&str> = args.iter().map(|a| a.as_str()).collect();
			let envp: alloc::vec::Vec<&str> = envs.iter().map(|e| e.as_str()).collect();

			let parent_id = task::scheduler::current_task_id();
			if !task::scheduler::current_task_arc().is_some_and(|t| t.lock().name == "init") {
				let Some(name) = path.strip_prefix("/bin/").or_else(|| path.strip_prefix("/usr/bin/")) else {
					return ERRNO_EPERM;
				};
				if name.is_empty() || name.contains('/') || name == "." || name == ".." {
					return ERRNO_EPERM;
				}
			}
			match crate::process::spawn_user_process_args(&path, parent_id, &argv, &envp) {
				Ok(child_id) => child_id,
				Err(msg) => {
					if msg != "spawn: path not found" {
						hal::serial_println!("[SPAWN] failed: {}", msg);
					}
					ERRNO_ENOENT
				}
			}
		}

		SYS_OPEN => {
			/*
			 * Open system call: parent_cap_slot, parent_cap_gen, path_ptr, path_len
			 * Returns: fd on success, ENOENT if path not found
			 *
			 * Validates LOOKUP rights on the parent directory capability.
			 * The path is resolved relative to the parent directory.
			 */
			let path_ptr = arg3 as *const u8;
			let path_len = arg4 as usize;

			if !is_user_accessible(path_ptr, path_len) {
				return ERRNO_EFAULT;
			}

			let parent = match authorize_current_inode(arg1 as usize, arg2 as u32,
				capability::Rights::LOOKUP) {
				Ok(node) => node,
				Err(errno) => return errno,
			};
			let path = match copy_user_string(arg3, path_len) {
				Ok(path) => path,
				Err(errno) => return errno,
			};
			let node = if path.starts_with('/') {
				if !vfs::lookup_path("/").is_some_and(|root| Arc::ptr_eq(&parent, &root)) {
					return ERRNO_EPERM;
				}
				vfs::lookup_path(&path)
			} else if !path.contains('/') {
				parent.lookup(&path)
			} else {
				return ERRNO_EINVAL;
			};
			let Some(child) = node else { return ERRNO_ENOENT };
			/* Raw devices are delegated explicitly at service launch. */
			if child.metadata() == vfs::FileType::Device {
				return ERRNO_EPERM;
			}
			let rights = capability::Rights::READ | capability::Rights::WRITE | capability::Rights::SEEK;
			crate::fd::insert_inode(task::scheduler::current_task_id(), child, rights)
		}

		SYS_CLOSE => {
			/*
			 * Close system call: cap_slot, cap_gen
			 * Returns: 0 on success, EBADF if fd not found
			 */
			match authorize_current_inode(arg1 as usize, arg2 as u32, capability::Rights::WRITE) {
				Ok(_) => {},
				Err(errno) => return errno,
			};
			let task_id = task::scheduler::current_task_id();
			if crate::fd::close(task_id, arg1) {
				0
			} else {
				ERRNO_EBADF
			}
		}

		SYS_SEEK => {
			/*
			 * Seek system call: cap_slot, cap_gen, offset
			 * Returns: 0 on success, EBADF if fd not found
			 */
			match authorize_current_inode(arg1 as usize, arg2 as u32, capability::Rights::SEEK) {
				Ok(_) => {},
				Err(errno) => return errno,
			};
			let offset = arg3 as usize;
			let task_id = task::scheduler::current_task_id();
			if crate::fd::seek(task_id, arg1, offset) {
				0
			} else {
				ERRNO_EBADF
			}
		}

		SYS_YIELD => {
			/* Yield system call: voluntarily give up CPU */
			task::task_yield();
			0 /* Success */
		}
		SYS_SEND => {
			/*
			 * Send IPC Message
			 * arg1/arg2: capability slot/generation
			 * arg3: Message ID/Type, arg4: data pointer, arg5: data length
			 */
			let port_id = match authorize_current_ipc(arg1, arg2, capability::Rights::SEND) {
				Ok(port) => port,
				Err(errno) => return errno,
			};
			let msg_type = arg3;
			let ptr = arg4 as *const u8;
			let len = arg5 as usize;

			if len > ipc::MAX_MSG_SIZE {
				return ERRNO_EINVAL;
			}

			if !is_user_accessible(ptr, len) {
				return ERRNO_EFAULT;
			}

			let mut data = [0u8; ipc::MAX_MSG_SIZE];
			unsafe {
				core::ptr::copy_nonoverlapping(ptr, data.as_mut_ptr(), len);
			}

			let msg = ipc::Message {
				sender_id: task::scheduler::current_task_id(),
				id: msg_type,
				len: len as u64,
				data,
			};

			if let Some(port) = ipc::IPC_GLOBAL.get_port(port_id) {
				x86_64::instructions::interrupts::without_interrupts(|| match port.send(msg) {
					Ok(()) => 0,
					Err("Port not found") => ERRNO_ENOENT,
					Err("Permission denied") => ERRNO_EPERM,
					Err("Port queue full") => ERRNO_EAGAIN,
					Err(_) => ERRNO_EINVAL,
				})
			} else {
				ERRNO_ENOENT
			}
		}

		SYS_RECV => {
			/*
			 * Receive IPC Message (non-blocking)
			 * arg1/arg2: capability slot/generation
			 * arg3: Pointer to buffer to write data
			 * Returns: Message ID in RAX, or EAGAIN if empty
			 */
			let port_id = match authorize_current_ipc(arg1, arg2, capability::Rights::RECV) {
				Ok(port) => port,
				Err(errno) => return errno,
			};
			let out_ptr = arg3 as *mut u8;

			if let Some(port) = ipc::IPC_GLOBAL.get_port(port_id) {
				if let Some(msg) = port.receive() {
					let len = msg.len as usize;
					if !is_user_accessible(out_ptr, len) {
						return ERRNO_EFAULT;
					}
					unsafe {
						core::ptr::copy_nonoverlapping(msg.data.as_ptr(), out_ptr, len);
					}
					msg.id
				} else {
					ERRNO_EAGAIN
				}
			} else {
				ERRNO_ENOENT
			}
		}

		SYS_RECV_BLOCK => {
			/*
			 * Blocking Receive IPC Message
			 * arg1/arg2: capability slot/generation
			 * arg3: Pointer to IpcMsg buffer in userspace (receives full Message)
			 * Returns: 0 on success, errno on error
			 *
			 * Copies the entire ipc::Message struct (sender_id, id, len, data)
			 * into the user-supplied buffer. Blocks until a message arrives.
			 */
			let port_id = match authorize_current_ipc(arg1, arg2, capability::Rights::RECV) {
				Ok(port) => port,
				Err(errno) => return errno,
			};
			let out_ptr = arg3 as *mut u8;
			let msg_size = core::mem::size_of::<ipc::Message>();

			let port = match ipc::IPC_GLOBAL.get_port(port_id) {
				Some(p) => p,
				None => return ERRNO_ENOENT,
			};

			if !is_user_accessible(out_ptr, msg_size) {
				return ERRNO_EFAULT;
			}

			let msg = port.receive_blocking();

			unsafe {
				core::ptr::copy_nonoverlapping(
					&msg as *const ipc::Message as *const u8,
					out_ptr,
					msg_size,
				);
			}
			0
		}
		SYS_CREATE_PORT => {
			/*
			 * Create IPC Port
			 * arg1: Pointer to output buffer for capability handle (16 bytes = 2 u64)
			 * Returns: Port ID on success, errno on error
			 *
			 * Creates a new IPC port and grants the calling task a capability
			 * with both send and receive rights. The capability handle is written
			 * to the user-provided buffer.
			 */
			let cap_ptr = arg1 as *mut u64;

			if !is_user_accessible(cap_ptr as *const u8, 16) {
				return ERRNO_EFAULT;
			}

			let port_id = {
				static NEXT_PORT_ID: core::sync::atomic::AtomicU64 =
					core::sync::atomic::AtomicU64::new(1);
				NEXT_PORT_ID.fetch_add(1, core::sync::atomic::Ordering::Relaxed)
			};

			let (_port, cap_handle) = ipc::IPC_GLOBAL.create_port(port_id);

			/* create_port already adds to global cap store and current task's cspace */

			unsafe {
				*cap_ptr = u64::from_le_bytes(cap_handle.as_bytes()[..8].try_into().unwrap());
				*cap_ptr.add(1) =
					u64::from_le_bytes(cap_handle.as_bytes()[8..].try_into().unwrap());
			}

			port_id
		}
		SYS_CREATE_NOTIFICATION_PORT => {
			/*
			 * Create Async Notification Port
			 * arg1: Pointer to output buffer for capability handle (16 bytes)
			 * arg2: Initial event bitmask to listen for
			 * Returns: Port ID on success, errno on error
			 *
			 * Creates a port that supports async notifications via notify()/check_notification().
			 * The calling task receives a CapabilityType::AsyncNotification handle.
			 */
			let cap_ptr = arg1 as *mut u64;
			let bitmask = arg2;

			if !is_user_accessible(cap_ptr as *const u8, 16) {
				return ERRNO_EFAULT;
			}

			let port_id = {
				static NEXT_PORT_ID: core::sync::atomic::AtomicU64 =
					core::sync::atomic::AtomicU64::new(1000);
				NEXT_PORT_ID.fetch_add(1, core::sync::atomic::Ordering::Relaxed)
			};

			let (_port, cap_handle) = ipc::IPC_GLOBAL.create_notification_port(port_id, bitmask);

			unsafe {
				*cap_ptr = u64::from_le_bytes(cap_handle.as_bytes()[..8].try_into().unwrap());
				*cap_ptr.add(1) =
					u64::from_le_bytes(cap_handle.as_bytes()[8..].try_into().unwrap());
			}

			port_id
		}
		SYS_NOTIFY => {
			/*
			 * Send Async Notification
			 * arg1/arg2: capability slot/generation
			 * arg3: Event bitmask
			 * Returns: 0 on success, errno on error
			 *
			 * Sets the event bitmask on the target port and wakes any
			 * blocked receiver. The receiver will see the bitmask via
			 * check_notification() in receive_blocking().
			 */
			let port_id = match authorize_current_ipc(arg1, arg2, capability::Rights::NOTIFY) {
				Ok(port) => port,
				Err(errno) => return errno,
			};
			let event_mask = arg3;

			if let Some(port) = ipc::IPC_GLOBAL.get_port(port_id) {
				port.notify(event_mask);
				0
			} else {
				ERRNO_ENOENT
			}
		}
		SYS_DUP => {
			/*
			 * Duplicate fd: old_cap_slot, old_cap_gen
			 * Returns: new fd on success, EBADF if old fd not found
			 */
			match authorize_current_inode(arg1 as usize, arg2 as u32, capability::Rights::DUP) {
				Ok(_) => {},
				Err(errno) => return errno,
			};
			let task_id = task::scheduler::current_task_id();
			match crate::fd::dup(task_id, arg1) {
				Some(new_fd) => new_fd,
				None => ERRNO_EBADF,
			}
		}

		SYS_DUP2 => {
			/*
			 * Duplicate fd to specific fd: old_cap_slot, old_cap_gen, new_fd
			 * Returns: new_fd on success, EBADF if old fd not found
			 */
			match authorize_current_inode(arg1 as usize, arg2 as u32, capability::Rights::DUP) {
				Ok(_) => {},
				Err(errno) => return errno,
			};
			let task_id = task::scheduler::current_task_id();
			match crate::fd::dup2(task_id, arg1, arg3) {
				Some(new_fd) => new_fd,
				None => ERRNO_EBADF,
			}
		}

		SYS_PIPE => {
			/*
			 * Create a pipe.
			 * arg1: cap_slot, arg2: cap_gen
			 * arg3: pointer to [u64; 2] user buffer for [read_fd, write_fd]
			 * arg4: pointer to [u64; 2] user buffer for [cap_slot_r, cap_slot_w]
			 * Validates CONTROL rights on a directory capability (parent where
			 * the pipe is implicitly registered).
			 * Returns: 0 on success, errno on failure
			 */
			let parent_ino = match authorize_current_inode(arg1 as usize, arg2 as u32, capability::Rights::CONTROL) {
				Ok(ino) => ino,
				Err(errno) => return errno,
			};

			let pipefd_ptr = arg3 as *mut u64;
			let capfd_ptr = arg4 as *mut u64;
			if !is_user_accessible(pipefd_ptr as *const u8, 16) {
				return ERRNO_EFAULT;
			}
			if !is_user_accessible(capfd_ptr as *const u8, 16) {
				return ERRNO_EFAULT;
			}
			let task_id = task::scheduler::current_task_id();
			let (rfd, wfd) = crate::pipe::create_pipe(task_id);

			/* Mint new capability records for pipe ends and insert into caller's cspace */
			let cap_ptr_r = Arc::as_ptr(&parent_ino) as *const () as usize;
			let cap_ptr_w = cap_ptr_r;
			let store = capability::global_cap_store().lock();
			let rec_r = store.mint_root(
				capability::CapabilityHandle::generate(),
				capability::CapabilityType::Inode { ptr: cap_ptr_r as u64 },
				capability::Rights::READ | capability::Rights::SEEK,
				0, // no expiry
			);
			let rec_w = store.mint_root(
				capability::CapabilityHandle::generate(),
				capability::CapabilityType::Inode { ptr: cap_ptr_w as u64 },
				capability::Rights::WRITE | capability::Rights::SEEK,
				0,
			);
			drop(store);

			let task = match task::scheduler::current_task_arc() {
				Some(t) => t,
				None => return ERRNO_EPERM,
			};
			/* Clone Arc to release task lock while modifying cspace */
			let cspace_arc = task.lock().cspace.clone();
			let mut cspace = cspace_arc.lock();
			let r_slot = cspace.insert(rec_r.id, false).unwrap_or(0);
			let w_slot = cspace.insert(rec_w.id, false).unwrap_or(0);

			unsafe {
				*pipefd_ptr = rfd;
				*pipefd_ptr.add(1) = wfd;
				*capfd_ptr = r_slot as u64;
				*capfd_ptr.add(1) = w_slot as u64;
			}
			0
		}

		SYS_GETDENTS => {
			/*
			 * List directory entries into a user buffer.
			 * arg1: cap_slot, arg2: cap_gen
			 * arg3: user buffer pointer
			 * arg4: user buffer length
			 *
			 * Each entry is serialised as dirent64:
			 *   u64 d_ino, u64 d_off, u16 d_reclen, u8 d_type, char d_name[]
			 * Entries are null-terminated and padded to 8-byte alignment.
			 * The fd offset tracks the next entry index to emit.
			 * Returns total bytes written, or 0 when all entries have been read.
			 */
			match authorize_current_inode(arg1 as usize, arg2 as u32, capability::Rights::READ) {
				Ok(_) => {},
				Err(errno) => return errno,
			};
			let buf_ptr = arg3 as *mut u8;
			let buf_len = arg4 as usize;

			if buf_len == 0 || !is_user_accessible(buf_ptr, buf_len) {
				return ERRNO_EFAULT;
			}

			let task_id = task::scheduler::current_task_id();
			let file = match crate::fd::get(task_id, arg1) {
				Some(f) => f,
				None => return ERRNO_EBADF,
			};

			let entries = match file.inode.readdir() {
				Some(e) => e,
				None => return ERRNO_ENOTDIR,
			};

			let start_index = *file.offset.lock();
			if start_index >= entries.len() {
				return 0; /* EOF */
			}

			let buf = unsafe { core::slice::from_raw_parts_mut(buf_ptr, buf_len) };
			let mut written = 0usize;
			let mut index = start_index;

			while index < entries.len() {
				let (ref name, ref ft) = entries[index];
				let name_bytes = name.as_bytes();
				/* reclen = 8+8+2+1 + name + nul, aligned to 8 */
				let base = 20usize + name_bytes.len();
				let reclen = (base + 7) & !7;

				if written + reclen > buf_len {
					break;
				}

				let d_type: u8 = match ft {
					vfs::FileType::Directory => 4,
					_ => 8,
				};

				let slot = &mut buf[written..written + reclen];
				slot.fill(0);

				/* d_ino (u64 at offset 0) */
				let ino = file.inode.lookup(name).and_then(|n| n.ino())
					.map(u64::from).unwrap_or(index as u64 + 1);
				slot[0..8].copy_from_slice(&ino.to_le_bytes());
				/* d_off (u64 at offset 8) — offset to next entry */
				slot[8..16].copy_from_slice(&((index + 1) as u64).to_le_bytes());
				/* d_reclen (u16 at offset 16) */
				slot[16..18].copy_from_slice(&(reclen as u16).to_le_bytes());
				/* d_type (u8 at offset 18) */
				slot[18] = d_type;
				/* d_name starting at offset 19, nul-terminated */
				slot[19..19 + name_bytes.len()].copy_from_slice(name_bytes);

				written += reclen;
				index += 1;
			}

			*file.offset.lock() = index;
			written as u64
		}

		SYS_MKDIR => {
			let ptr = arg3 as *const u8;
			let len = arg4 as usize;

			if !is_user_accessible(ptr, len) {
				return ERRNO_EFAULT;
			}
			let path = match core::str::from_utf8(unsafe { core::slice::from_raw_parts(ptr, len) }) {
				Ok(s) => s,
				Err(_) => return ERRNO_EINVAL,
			};

			let (parent_path, name) = match path.rfind('/') {
				Some(0) => ("/", &path[1..]),
				Some(pos) => (&path[..pos], &path[pos + 1..]),
				None => ("/", path),
			};

			/* Validate METADATA rights on parent directory */
			let parent_ino = match resolve_path_capability(
				arg1 as usize, arg2 as u32,
				ptr, len,
				capability::Rights::METADATA,
			) {
				Ok(inode) => inode,
				Err(errno) => return errno,
			};

			match parent_ino.mkdir(name) {
				Ok(()) => 0,
				Err("Read-only filesystem") => ERRNO_EROFS,
				Err(_) => ERRNO_EINVAL,
			}
		}

		SYS_UNLINK => {
			let ptr = arg3 as *const u8;
			let len = arg4 as usize;

			if !is_user_accessible(ptr, len) {
				return ERRNO_EFAULT;
			}
			let path = match core::str::from_utf8(unsafe { core::slice::from_raw_parts(ptr, len) }) {
				Ok(s) => s,
				Err(_) => return ERRNO_EINVAL,
			};

			let (parent_path, name) = match path.rfind('/') {
				Some(0) => ("/", &path[1..]),
				Some(pos) => (&path[..pos], &path[pos + 1..]),
				None => ("/", path),
			};

			/* Validate METADATA rights on parent directory */
			let parent_ino = match resolve_path_capability(
				arg1 as usize, arg2 as u32,
				ptr, len,
				capability::Rights::METADATA,
			) {
				Ok(inode) => inode,
				Err(errno) => return errno,
			};

			match parent_ino.unlink(name) {
				Ok(()) => 0,
				Err("Read-only filesystem") => ERRNO_EROFS,
				Err(_) => ERRNO_ENOENT,
			}
		}

		SYS_RMDIR => {
			let ptr = arg3 as *const u8;
			let len = arg4 as usize;

			if !is_user_accessible(ptr, len) {
				return ERRNO_EFAULT;
			}
			let path = match core::str::from_utf8(unsafe { core::slice::from_raw_parts(ptr, len) }) {
				Ok(s) => s,
				Err(_) => return ERRNO_EINVAL,
			};

			let (parent_path, name) = match path.rfind('/') {
				Some(0) => ("/", &path[1..]),
				Some(pos) => (&path[..pos], &path[pos + 1..]),
				None => ("/", path),
			};

			/* Validate METADATA rights on parent directory */
			let parent_ino = match resolve_path_capability(
				arg1 as usize, arg2 as u32,
				ptr, len,
				capability::Rights::METADATA,
			) {
				Ok(inode) => inode,
				Err(errno) => return errno,
			};

			match parent_ino.rmdir(name) {
				Ok(()) => 0,
				Err("Read-only filesystem") => ERRNO_EROFS,
				Err(_) => ERRNO_ENOTDIR,
			}
		}

		SYS_FORMAT => {
			/*
			 * Format a block device with ext4 filesystem.
			 * arg1: cap_slot, arg2: cap_gen (PLATFORM_ADMIN right required)
			 * arg3: device path pointer
			 * arg4: device path length
			 * arg5: block_size (must be power of 2, 1024-65536)
			 * arg6: inode_count (must be >= 512)
			 * Returns: 0 on success, errno on failure
			 */
			let _ = match authorize_current_inode(arg1 as usize, arg2 as u32, capability::Rights::PLATFORM_ADMIN) {
				Ok(_) => {},
				Err(errno) => return errno,
			};

			let path_ptr = arg3 as *const u8;
			let path_len = arg4 as usize;

			if !is_user_accessible(path_ptr, path_len) {
				return ERRNO_EFAULT;
			}
			let path_slice = unsafe { core::slice::from_raw_parts(path_ptr, path_len) };
			let dev_path = match core::str::from_utf8(path_slice) {
				Ok(s) => s,
				Err(_) => return ERRNO_EINVAL,
			};

			let block_size = arg5 as usize;

			/* Look up the block device by path */
			let block_dev = match fs::lookup_block_device(dev_path) {
				Some(dev) => dev,
				None => return ERRNO_ENOTBLK,
			};

			/* Derive counts from device capacity */
			let sector_count = block_dev.sector_count();
			let inode_count = (sector_count * 512 / 4096) as u32;
			let block_count = sector_count as u32;

						/* Call format_device */
			match fs::ext4::format::format_device(&*block_dev, block_size, inode_count, block_count) {
				Ok(()) => 0,
				Err(e) => {
					hal::serial_println!("[SYS_FORMAT] Error: {}", e);
					ERRNO_EINVAL
				}
			}
		}

		SYS_MMAP => {
			/*
			 * Memory-map a file.
			 * arg1: cap_slot
			 * arg2: cap_gen
			 * arg3: flags (0 = MAP_SHARED, 1 = MAP_PRIVATE)
			 * arg4: mapping offset (page-aligned)
			 * arg5: mapping length
			 * Returns: virtual address on success, errno on failure
			 */
			let inode = match authorize_current_inode(arg1 as usize, arg2 as u32, capability::Rights::MMAP) {
				Ok(ino) => ino,
				Err(errno) => return errno,
			};
			let flags = arg3;
			let offset = arg4;
			let length = arg5 as usize;
			let cap_ptr = Arc::as_ptr(&inode) as *const () as usize;

			if length == 0 {
				return ERRNO_EINVAL;
			}

			/* Determine mapping type */
			let mapping_type = if flags & 1 != 0 {
				memory::vma::MappingType::Private  /* MAP_PRIVATE */
			} else {
				memory::vma::MappingType::Shared   /* MAP_SHARED */
			};

			/* Per-task VMA manager — hold lock for entire operation */
			let task = match task::scheduler::current_task_arc() {
				Some(t) => t,
				None => return ERRNO_EPERM,
			};
			let task_ref = task.lock();
			let vma_mgr = &task_ref.vma_manager;

			let start = match memory::vma::allocate_vma_region(vma_mgr, length) {
				Some(addr) => addr,
				None => return ERRNO_ENOMEM,
			};

			/* Create VMA with mapping type and backing inode */
			let perms = memory::vma::VmaPermissions::new(true, true, false);
			let vma = memory::vma::Vma::new(
				start,
				start + (length as u64),
				perms,
				mapping_type,
				offset as u64,
				cap_ptr,
				Some(Arc::clone(&inode)),
			);
			vma_mgr.add_vma(vma);

			/* MAP_PRIVATE (CoW): create VMA only, pages populated on fault */
			if mapping_type == memory::vma::MappingType::Private {
				start.as_u64()
			} else {
				/* MAP_SHARED: map pages upfront, read from file */
				let n_pages = (length + memory::PAGE_SIZE - 1) / memory::PAGE_SIZE;
				let mut success = true;
				for i in 0..n_pages {
					let page_addr = start.as_u64() + (i as u64 * memory::PAGE_SIZE as u64);
					let page_vaddr = x86_64::VirtAddr::new(page_addr);
					let file_off = offset + (i as u64 * memory::PAGE_SIZE as u64);

					/* Read page from file */
					let mut page_data = [0u8; memory::PAGE_SIZE];
					let n = inode.read(file_off as usize, &mut page_data);
					if n == 0 {
						/* EOF or read error: unwind */
						vma_mgr.remove_vma(start.as_u64());
						return ERRNO_EINVAL;
					}

					if let Err(_) = memory::vma::map_file_page(page_vaddr, &page_data, perms) {
						/* Partial mapping: remove VMA on failure */
						vma_mgr.remove_vma(start.as_u64());
						return ERRNO_ENOMEM;
					}
				}
				start.as_u64()
			}
		}

		SYS_MUNMAP => {
			/*
			 * Unmap a VMA region.
			 * arg1: cap_slot, arg2: cap_gen
			 * Validates MUNMAP rights on the original mmap capability
			 * and compares Arc pointer identity against the stored cap_ptr.
			 * Returns: 0 on success, errno on failure
			 */
			let _inode = match authorize_current_inode(arg1 as usize, arg2 as u32, capability::Rights::MUNMAP) {
				Ok(ino) => ino,
				Err(errno) => return errno,
			};
			let cap_ptr = Arc::as_ptr(&_inode) as *const () as usize;

			let task = match task::scheduler::current_task_arc() {
				Some(t) => t,
				None => return ERRNO_EINVAL,
			};
			let vma_mgr = &task.lock().vma_manager;

			if let Some(vma) = vma_mgr.find_vma(x86_64::VirtAddr::new(arg3)) {
				if vma.cap_ptr == cap_ptr {
					vma_mgr.remove_vma(vma.start.as_u64());
					0
				} else {
					ERRNO_EPERM
				}
			} else {
				ERRNO_EINVAL
			}
		}

		SYS_FILE_READ => {
			/*
			 * Read an entire file into a userspace buffer (up to 4KB).
			 * arg1: parent_cap_slot, arg2: parent_cap_gen
			 * arg3: file path pointer (userspace)
			 * arg4: file path length
			 * arg5: output buffer pointer (userspace)
			 *
			 * Opens the file via the parent capability, reads all contents
			 * (capped at 4096 bytes), and writes them to the output buffer.
			 * Returns bytes read, or errno on failure.
			 */
			let path_ptr = arg3 as *const u8;
			let path_len = arg4 as usize;
			let buf_ptr = arg5 as *mut u8;
			const CAPACITY: usize = 4096;

			if !is_user_accessible(path_ptr, path_len) || !is_user_accessible(buf_ptr, CAPACITY) {
				return ERRNO_EFAULT;
			}

			let path_str = match core::str::from_utf8(unsafe { core::slice::from_raw_parts(path_ptr, path_len) }) {
				Ok(s) => s,
				Err(_) => return ERRNO_EINVAL,
			};

			/* Look up the file in the VFS */
			let inode = match vfs::lookup_path(path_str) {
				Some(node) => node,
				None => return ERRNO_ENOENT,
			};

			/* Get file size */
			let size = inode.size();
			if size == 0 {
				return 0;
			}

			/* Read file contents into userspace buffer (capped at capacity) */
			let read_len = core::cmp::min(size, CAPACITY);
			let mut offset = 0usize;
			let mut chunk = [0u8; 512];
			while offset < read_len {
				let remaining = read_len - offset;
				let chunk_size = core::cmp::min(remaining, chunk.len());
				let n = inode.read(offset, &mut chunk[..chunk_size]);
				if n == 0 {
					break;
				}
				unsafe {
					core::ptr::copy_nonoverlapping(
						chunk.as_ptr(),
						buf_ptr.add(offset),
						n,
					);
				}
				offset += n;
			}

			offset as u64
		}

		SYS_MOUNT => {
			/*
			 * Mount a filesystem on a block device.
			 * arg1: cap_slot, arg2: cap_gen (PLATFORM_ADMIN right required)
			 * arg3: pointer to MountRequest
			 * arg4: size of MountRequest
			 * Returns: 0 on success, errno on failure
			 */
			match authorize_current_inode(
				arg1 as usize,
				arg2 as u32,
				capability::Rights::PLATFORM_ADMIN,
			) {
				Ok(_) => {},
				Err(errno) => return errno,
			}

			let req_ptr = arg3 as *const MountRequest;
			let req_len = arg4 as usize;
			if req_len != core::mem::size_of::<MountRequest>()
				|| !is_user_accessible(req_ptr as *const u8, req_len)
			{
				return ERRNO_EFAULT;
			}
			let req = unsafe { core::ptr::read(req_ptr) };

			if !is_user_accessible(req.dev_ptr as *const u8, req.dev_len as usize)
				|| !is_user_accessible(req.target_ptr as *const u8, req.target_len as usize)
			{
				return ERRNO_EFAULT;
			}

			let dev_path = match core::str::from_utf8(unsafe {
				core::slice::from_raw_parts(req.dev_ptr as *const u8, req.dev_len as usize)
			}) {
				Ok(s) => s,
				Err(_) => return ERRNO_EINVAL,
			};
			let target = match core::str::from_utf8(unsafe {
				core::slice::from_raw_parts(req.target_ptr as *const u8, req.target_len as usize)
			}) {
				Ok(s) => s,
				Err(_) => return ERRNO_EINVAL,
			};

			/* Mount points are absolute; a relative target would be ambiguous
			 * because the kernel has no cwd. */
			if !target.starts_with('/') {
				return ERRNO_EINVAL;
			}

			let block_dev = match fs::lookup_block_device(dev_path) {
				Some(dev) => dev,
				None => return ERRNO_ENOTBLK,
			};

			/* Probe the driver registry; a device the kernel cannot read is
			 * reported as invalid rather than mounted as an empty tree. */
			let root = match fs::probe_and_mount(block_dev) {
				Some(root) => root,
				None => {
					hal::serial_println!("[SYS_MOUNT] {}: no filesystem detected", dev_path);
					return ERRNO_EINVAL;
				}
			};

			let read_only = req.flags & MOUNT_FLAG_READ_ONLY != 0;
			vfs::mount_with_flags(target, root, read_only);
			hal::serial_println!(
				"[SYS_MOUNT] {} -> {}{}",
				dev_path,
				target,
				if read_only { " (read-only)" } else { "" }
			);
			0
		}

		SYS_UMOUNT => {
			/*
			 * Remove a mount point.
			 * arg1: cap_slot, arg2: cap_gen (PLATFORM_ADMIN right required)
			 * arg3: mount point pointer, arg4: mount point length
			 * Returns: 0 on success, errno on failure
			 */
			match authorize_current_inode(
				arg1 as usize,
				arg2 as u32,
				capability::Rights::PLATFORM_ADMIN,
			) {
				Ok(_) => {},
				Err(errno) => return errno,
			}

			let ptr = arg3 as *const u8;
			let len = arg4 as usize;
			if !is_user_accessible(ptr, len) {
				return ERRNO_EFAULT;
			}
			let target = match core::str::from_utf8(unsafe {
				core::slice::from_raw_parts(ptr, len)
			}) {
				Ok(s) => s,
				Err(_) => return ERRNO_EINVAL,
			};

			/* Unmounting the root would leave the process table without a
			 * filesystem; replacement is the supported way to change it. */
			if target == "/" {
				return ERRNO_EBUSY;
			}

			match vfs::umount(target) {
				Ok(()) => {
					hal::serial_println!("[SYS_UMOUNT] {}", target);
					0
				}
				Err(_) => ERRNO_ENOENT,
			}
		}

		SYS_POLICY_RELOAD => {
			if let Err(errno) = authorize_current_inode(arg1 as usize, arg2 as u32,
				capability::Rights::PLATFORM_ADMIN) {
				return errno;
			}
			/*
			 * Reload policy from config file.
			 * arg1: parent_cap_slot, arg2: parent_cap_gen
			 * arg3: config path pointer (userspace)
			 * arg4: config path length
			 *
			 * Reads the TOML config file, parses it, and updates the
			 * LES bridge's local policy snapshot atomically.
			 * Also triggers the policy daemon to reload by sending
			 * an IPC message to its request port.
			 *
			 * Returns: 0 on success, errno on failure
			 */
			let path_ptr = arg3 as *const u8;
			let path_len = arg4 as usize;

			if !is_user_accessible(path_ptr, path_len) {
				return ERRNO_EFAULT;
			}

			let path_str = match core::str::from_utf8(unsafe { core::slice::from_raw_parts(path_ptr, path_len) }) {
				Ok(s) => s,
				Err(_) => return ERRNO_EINVAL,
			};

			/* Read and parse the config file */
			let inode = match vfs::lookup_path(path_str) {
				Some(node) => node,
				None => return ERRNO_ENOENT,
			};

			let size = inode.size();
			if size == 0 {
				return ERRNO_EINVAL;
			}

			let mut data = alloc::vec::Vec::with_capacity(size.min(4096));
			let read_max = size.min(4096);
			let mut offset = 0usize;
			let mut chunk = [0u8; 512];
			while offset < read_max {
				let remaining = read_max - offset;
				let chunk_size = core::cmp::min(remaining, chunk.len());
				let n = inode.read(offset, &mut chunk[..chunk_size]);
				if n == 0 {
					break;
				}
				data.extend_from_slice(&chunk[..n]);
				offset += n;
			}

			let text = match core::str::from_utf8(&data) {
				Ok(s) => s,
				Err(_) => return ERRNO_EINVAL,
			};

			/* Parse rules using the policy engine */
			let rules = crate::les_bridge::parse_rules_from_toml(text);
			if rules.is_empty() {
				return ERRNO_EINVAL;
			}

			/* Atomically update the local policy snapshot */
			crate::les_bridge::set_policy(rules);

			/* Notify policyd to reload (async — don't block on IPC) */
			crate::les_bridge::notify_policyd();

			0
		}

		_ => {
			/* Unknown system call */
			hal::serial_println!("[SYSCALL] Unknown syscall: {}", nr);
			ERRNO_EINVAL
		}
	}
}


/* Blocked parents are absent from the runnable queue. */
static CHILD_WAITERS: spin::Mutex<alloc::collections::BTreeMap<u64, Arc<spin::Mutex<task::TaskCB>>>> =
	spin::Mutex::new(alloc::collections::BTreeMap::new());
