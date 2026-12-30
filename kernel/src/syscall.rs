/*
 * System Call Handler
 *
 * Implements fast system calls using SYSCALL/SYSRET instructions.
 * Handles system call entry, register marshaling, and return to userspace.
 */

use alloc::string::String;
use alloc::sync::Arc;
pub use capability::dispatch::*;
use core::arch::naked_asm;
use hal::serial_println;
use x86_64::VirtAddr;
use x86_64::registers::model_specific::{Efer, EferFlags, LStar, SFMask, Star};
use x86_64::registers::rflags::RFlags;
use x86_64::structures::paging::mapper::TranslateResult;
use x86_64::structures::paging::{Page, PageTableFlags, Size4KiB, Translate};

/* Mount flags */
pub const MOUNT_FLAG_READ_ONLY: u64 = 1;
pub const MOUNT_FLAG_BIND: u64 = 2;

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

/* SpawnFdRequest - One explicit child descriptor mapping or close entry. */
#[repr(C)]
#[derive(Clone, Copy)]
pub struct SpawnFdRequest {
	pub parent_token: u64,
	pub child_slot: u64,
	pub rights: u64,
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
pub(crate) fn copy_from_user(src: u64, dst: &mut [u8]) -> Result<(), u64> {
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

/* Validate every mapped page before an operation consumes data or changes state. */
fn validate_user_range(address: u64, len: usize, write: bool) -> Result<(), u64> {
	if len == 0 { return Ok(()); }
	if !is_user_accessible(address as *const u8, len) { return Err(ERRNO_EFAULT); }
	let mapper = unsafe { memory::init_offset_page_table(memory::hhdm_offset()) };
	let mut required = PageTableFlags::USER_ACCESSIBLE;
	if write { required |= PageTableFlags::WRITABLE; }
	let mut done = 0;
	while done < len {
		let va = address + done as u64;
		if !matches!(mapper.translate(VirtAddr::new(va)), TranslateResult::Mapped { flags, .. } if flags.contains(required)) {
			return Err(ERRNO_EFAULT);
		}
		done += (4096 - va as usize % 4096).min(len - done);
	}
	Ok(())
}

/* Copy from a kernel-owned buffer without borrowing userspace across a yield. */
pub(crate) fn copy_to_user(address: u64, src: &[u8]) -> Result<(), u64> {
	validate_user_range(address, src.len(), true)?;
	let mapper = unsafe { memory::init_offset_page_table(memory::hhdm_offset()) };
	let mut done = 0;
	while done < src.len() {
		let va = address + done as u64;
		let chunk = (4096 - va as usize % 4096).min(src.len() - done);
		let TranslateResult::Mapped { frame, offset, .. } = mapper.translate(VirtAddr::new(va)) else { return Err(ERRNO_EFAULT); };
		let target = (memory::hhdm_offset() + (frame.start_address() + offset).as_u64()).as_mut_ptr::<u8>();
		unsafe { core::ptr::copy_nonoverlapping(src[done..].as_ptr(), target, chunk); }
		done += chunk;
	}
	Ok(())
}

/* Decode an explicit selection of attenuated inode grants for fork or clone. */
fn copy_process_grants(ptr: u64, count: u64) -> Result<alloc::vec::Vec<(capability::CapabilityRef, capability::Rights)>, u64> {
	use capability::Rights;
	if count > 16 { return Err(ERRNO_EINVAL); }
	let mut raw = [[0u64; 2]; 16];
	if count != 0 {
		let bytes = unsafe { core::slice::from_raw_parts_mut(raw.as_mut_ptr().cast(), count as usize * 16) };
		copy_from_user(ptr, bytes)?;
	}
	let allowed = Rights::READ | Rights::WRITE | Rights::SEEK | Rights::DUP | Rights::LOOKUP
		| Rights::CREATE_OUTPUT | Rights::SPAWN | Rights::WAIT | Rights::PIPE | Rights::MMAP | Rights::MUNMAP;
	let mut grants = alloc::vec::Vec::new();
	for &[token, mask] in &raw[..count as usize] {
		if mask == 0 || mask > u32::MAX as u64 || !allowed.contains(Rights(mask as u32)) { return Err(ERRNO_EINVAL); }
		grants.push((capability::CapabilityRef::from_syscall(token as u32 as usize, (token >> 32) as u32), Rights(mask as u32)));
	}
	Ok(grants)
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
fn copy_user_nul_string(ptr: u64, max_len: usize) -> Result<String, u64> {
	let mut bytes = alloc::vec![0u8; max_len + 1];
	for i in 0..=max_len {
		copy_from_user(ptr.checked_add(i as u64).ok_or(ERRNO_EFAULT)?, &mut bytes[i..i + 1])?;
		if bytes[i] == 0 {
			return String::from_utf8(bytes[..i].to_vec()).map_err(|_| ERRNO_EINVAL);
		}
	}
	Err(ERRNO_EINVAL)
}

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
pub const ERRNO_EBUSY: u64 = u64::MAX - 15; /* Device or resource busy (errno 16) */
pub const ERRNO_EROFS: u64 = u64::MAX - 31; /* Read-only filesystem (errno 30) */

/* Userspace memory validation constants */
const USER_SPACE_START: u64 = 0x0000_0000_0000_0000;
const USER_SPACE_END: u64 = 0x0000_8000_0000_0000; /* 128 TiB - typical userspace limit */

fn valid_leaf(name: &str) -> bool {
	!matches!(name, "" | "." | "..") && name.len() <= 112 && !name.contains('/')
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
		syscall_dispatcher(SYS_EXIT, code as u64, 0, 0, 0, 0, core::ptr::null());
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

		/* Pass the saved user register frame as the seventh dispatcher argument. */
		"sub rsp, 16",
		"lea rax, [rsp + 16]",
		"mov [rsp], rax",
		"call {syscall_handler}",
		"add rsp, 16",
		"jmp {return_to_user}",
		syscall_handler = sym syscall_dispatcher,
		return_to_user = sym syscall_return,
	);
}

/* Restore the syscall frame, also used by a newly forked process. */
#[unsafe(naked)]
unsafe extern "C" fn syscall_return() {
	naked_asm!(
		/* Deliver pending termination on the safe user-return boundary. */
		"mov rdi, rax",
		"call {check_signal}",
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
		check_signal = sym check_signal_return,
	);
}

extern "C" fn check_signal_return(result: u64) -> u64 {
	let pending = task::scheduler::take_current_signal();
	let interrupted = crate::terminal::interrupted(task::scheduler::current_task_id());
	if let Some(signal) = pending.or(interrupted.then_some(2)) {
		syscall_dispatcher(SYS_EXIT, (128 + signal) as u64, 0, 0, 0, 0, core::ptr::null());
		unreachable!();
	}
	result
}

/* A fork child returns from the same userspace syscall with zero. */
#[unsafe(naked)]
pub unsafe extern "C" fn fork_return() -> ! {
	naked_asm!("xor eax, eax", "jmp {return_to_user}", return_to_user = sym syscall_return);
}

/* Exact word count for the register frame pushed by syscall_entry. */
pub type SyscallFrame = [u64; 16];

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
	frame: *const SyscallFrame,
) -> u64 {
	use capability::Rights;
	crate::process::reap_exited();
	let descriptor = authorization_for(nr);
	let deny = |errno| {
		hal::serial_println!(
			"[deny] task={} nr={} {:?} errno={}",
			task::scheduler::current_task_id(),
			nr,
			descriptor,
			errno as i64
		);
		errno
	};
	let mut authorized = None;
	let mut opened = None;
	let mut port = None;
	match descriptor {
		SyscallAuthorization::Unknown => return (-38i64) as u64,
		SyscallAuthorization::Unprotected => (),
		_ => {
			if arg2 > u32::MAX as u64 {
				return deny(ERRNO_EBADF);
			}
			let Some(task) = task::scheduler::current_task_arc() else {
				return deny(ERRNO_EPERM);
			};
			let space = task.lock().cspace.clone();
			let tid = task::scheduler::current_task_id();
			let reference = capability::CapabilityRef::from_syscall(arg1 as usize, arg2 as u32);
			let record = match {
				let space = space.lock();
				let store = capability::global_cap_store().lock();
				authorize(
					&store,
					&space,
					tid,
					reference,
					descriptor,
					apic::timer::ticks(),
				)
			} {
				Ok(record) => record,
				Err(e) => return deny(e),
			};
			use capability::CapabilityType;
			match record.cap_type {
				CapabilityType::Inode { ptr } => {
					let Some(file) = crate::fd::get(tid, arg1) else {
						return deny(ERRNO_EBADF);
					};
					if file.cap_id != Some(record.id)
						|| Arc::as_ptr(&file.inode) as *const () as u64 != ptr
					{
						return deny(ERRNO_EBADF);
					}
					authorized = Some((file.inode.clone(), record.rights, record.id));
					opened = Some(file);
				}
				CapabilityType::IpcPort { port_id, .. }
				| CapabilityType::AsyncNotification { port_id } => port = Some(port_id),
				_ => return deny(ERRNO_EPERM),
			}
		}
	}
	match nr {
		SYS_WALL_MS => hal::acpi_time::wall_ms().unwrap_or((-11i64) as u64),
		SYS_SET_WALL_MS => {
			if hal::acpi_time::set_wall_ms(arg3) { 0 } else { ERRNO_EINVAL }
		}
		SYS_SOCKET => crate::net::call(arg3, arg4, arg5),
		SYS_READ => {
			let len = arg4 as usize;
			if len == 0 { return 0; }
			if let Err(error) = validate_user_range(arg3, len, true) { return error; }
			let file = opened.unwrap();
			if file.inode.is_keyboard() {
				if !crate::terminal::can_read(task::scheduler::current_task_id()) {
					return ERRNO_EAGAIN;
				}
				return keyboard::pop_key().map_or(ERRNO_EAGAIN, |key| {
					copy_to_user(arg3, &[key]).map_or_else(|error| error, |_| 1)
				});
			}
			let mut buf = [0u8; 4096];
			if file.inode.is_pipe() {
				let chunk = len.min(buf.len());
				let n = file.inode.read(0, &mut buf[..chunk]);
				if n > chunk { return ERRNO_EINVAL; }
				return copy_to_user(arg3, &buf[..n]).map_or_else(|error| error, |_| n as u64);
			}
			let mut offset = file.lock_offset();
			let mut done = 0usize;
			while done < len {
				let chunk = (len - done).min(buf.len());
				let n = file.inode.read(*offset, &mut buf[..chunk]);
				if n > chunk { return ERRNO_EINVAL; }
				if let Err(error) = copy_to_user(arg3 + done as u64, &buf[..n]) {
					return if done == 0 { error } else { done as u64 };
				}
				*offset += n;
				done += n;
				if n < chunk { break; }
			}
			done as u64
		}
		SYS_WRITE => {
			let len = arg4 as usize;
			if len == 0 { return 0; }
			if let Err(error) = validate_user_range(arg3, len, false) { return error; }
			let file = opened.unwrap();
			if file.inode.is_read_only() { return ERRNO_EROFS; }
			let mut buf = [0u8; 4096];
			let pipe = file.inode.is_pipe();
			let mut offset = if pipe { None } else { Some(file.lock_offset()) };
			let mut done = 0usize;
			while done < len {
				let chunk = (len - done).min(buf.len());
				if let Err(error) = copy_from_user(arg3 + done as u64, &mut buf[..chunk]) {
					return if done == 0 { error } else { done as u64 };
				}
				let n = file.inode.write(offset.as_deref().copied().unwrap_or(0), &buf[..chunk]);
				if pipe && n == usize::MAX { return if done == 0 { ERRNO_EPIPE } else { done as u64 }; }
				if n > chunk { return ERRNO_EINVAL; }
				if let Some(offset) = &mut offset { **offset += n; }
				done += n;
				if n < chunk { break; }
			}
			done as u64
		}

		SYS_EXIT => {
			/*
			 * Exit — terminate the calling task.
			 * Marks the task Zombie, closes all fds, wakes any waiting parent,
			 * then context-switches away. Never returns to the caller.
			 */
			let status = arg1 as i32;
			crate::terminal::release(task::scheduler::current_task_id());
			task::scheduler::resume_children(task::scheduler::current_task_id());
			crate::process::cancel_pending(task::scheduler::current_task_id());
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
					crate::process::orphan_children(&t.children);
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
					/* The dead context is saved on its own stack and never resumed. */
					let mut dummy_ctx = task::CPUContext::default();
					drop(new_arc); /* Run queue owns the new context. */
					unsafe {
						task::context_switch::context_switch(&mut dummy_ctx, new_ctx);
					}
				}
			});
			loop {
				hal::cpu::halt();
			}
		}

		SYS_CLOCK_TICKS => apic::timer::monotonic_ticks(),

		SYS_SLEEP_TICKS => {
			let Some(deadline) = apic::timer::monotonic_ticks().checked_add(arg1) else {
				return ERRNO_EINVAL;
			};
			while apic::timer::monotonic_ticks() < deadline && !task::scheduler::current_has_signal() {
				match task::scheduler::sleep_current_until(deadline) {
					Ok(true) => (),
					Ok(false) => {
						/* Every other local task is blocked. Keep this task
						 * current and let hardware interrupts advance time. */
						x86_64::instructions::interrupts::enable_and_hlt();
						x86_64::instructions::interrupts::disable();
					}
					Err(_) => return (-12i64) as u64,
				}
			}
			0
		}

		/* One opaque word per task. The kernel never interprets it as a pointer. */
		SYS_THREAD_WORD => {
			let current = task::scheduler::current_task_arc().expect("thread without task");
			let mut task = current.lock();
			match arg1 {
				0 => task.thread_word,
				1 => core::mem::replace(&mut task.thread_word, arg2),
				_ => ERRNO_EINVAL,
			}
		}

		SYS_GETPID => task::scheduler::current_task_id(),

		SYS_GETPPID => {
			let id = task::scheduler::current_task_id();
			if let Some(arc) = task::scheduler::current_task_arc() {
				let parent = arc.lock().parent_id;
				crate::process::parent_id(id, parent)
			} else {
				0
			}
		}

		SYS_WAIT => {
			/*
			 * Wait for a child process to exit.
			 * arg3: pid (-1 = any child)
			 * arg4: pointer to i32 for exit status (may be null)
			 * arg5: options (WNOHANG = 1)
			 */
			let pid = arg3 as i64;
			let status_ptr = arg4 as *mut i32;
			if pid != -1 && pid <= 0 || arg5 > 1 {
				return ERRNO_EINVAL;
			}
			if !status_ptr.is_null()
				&& (!status_ptr.is_aligned() || !is_user_accessible(status_ptr.cast(), 4)
					|| !matches!(unsafe { memory::init_offset_page_table(memory::hhdm_offset()) }.translate(VirtAddr::new(arg4)),
						TranslateResult::Mapped { flags, .. } if flags.contains(PageTableFlags::USER_ACCESSIBLE | PageTableFlags::WRITABLE)))
			{
				return ERRNO_EFAULT;
			}
			let wnohang = arg5 & 1 != 0;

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
						let mut t = zombie.lock();
						let result = (t.id.0, t.exit_status.unwrap_or(0));
						crate::process::reclaim_process(&mut t);
						result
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

				if crate::terminal::poll(task_id, pid) {
					task::task_yield();
					continue;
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

		SYS_FOREGROUND => {
			if arg4 > crate::terminal::LIMIT as u64 { return ERRNO_EINVAL; }
			let mut ids = [0u64; crate::terminal::LIMIT];
			let count = arg4 as usize;
			if count != 0 {
				let bytes = unsafe {
					core::slice::from_raw_parts_mut(ids.as_mut_ptr().cast(), count * 8)
				};
				if let Err(error) = copy_from_user(arg3, bytes) { return error; }
			}
			crate::terminal::assign(&ids[..count])
		}

		SYS_SIGNAL => {
			if !matches!(arg4, 9 | 15 | 18 | 19) || arg3 == 0 { return ERRNO_EINVAL; }
			let parent = task::scheduler::current_task_id();
			let child = task::scheduler::current_task_arc().is_some_and(|task| task.lock().children.contains(&arg3));
			if !child { return ERRNO_ECHILD; }
			if task::scheduler::signal_child(parent, arg3, arg4 as u8) { 0 } else { ERRNO_EBUSY }
		}

		SYS_GRANT => {
			let (inode, _, id) = authorized.unwrap();
			if arg4 > u32::MAX as u64 {
				return ERRNO_EINVAL;
			}
			crate::process::grant_child(arg3, inode, id, Rights(arg4 as u32)).unwrap_or_else(deny)
		}
		SYS_FORK => {
			let (dir, rights, _) = authorized.unwrap();
			if rights.contains(Rights::PLATFORM_ADMIN) || dir.metadata() != vfs::FileType::Directory {
				return deny(ERRNO_EPERM);
			}
			if frame.is_null() || arg4 > 16 { return ERRNO_EINVAL; }
			/* Only an explicitly selected image page below the mmap arena.
			 * This excludes the initial stack and independently unmappable VMAs. */
			let shared = if arg5 == 0 {
				None
			} else {
				if arg5 >= memory::vma::MMAP_START || arg5 % 4096 != 0 {
					return ERRNO_EINVAL;
				}
				if let Err(e) = validate_user_range(arg5, 4096, true) { return e; }
				let mapper = unsafe { memory::init_offset_page_table(memory::hhdm_offset()) };
				use x86_64::structures::paging::mapper::MappedFrame;
				match mapper.translate(VirtAddr::new(arg5)) {
					TranslateResult::Mapped {
						frame: MappedFrame::Size4KiB(frame), flags, ..
					} if flags.contains(PageTableFlags::NO_EXECUTE) => Some(frame),
					_ => return ERRNO_EINVAL,
				}
			};
			let grants = match copy_process_grants(arg3, arg4) { Ok(grants) => grants, Err(error) => return deny(error) };

			match crate::process::fork_current(unsafe { &*frame }, shared, &grants) {
				Ok(pid) => pid,
				Err(reason) => { hal::serial_println!("[FORK] failed: {}", reason); ERRNO_EINVAL }
			}
		}

		SYS_CLONE => {
			let (dir, rights, _) = authorized.unwrap();
			if rights.contains(Rights::PLATFORM_ADMIN) || dir.metadata() != vfs::FileType::Directory { return deny(ERRNO_EPERM); }
			let mut request = [0u64; 6];
			if arg4 as usize != core::mem::size_of_val(&request) { return ERRNO_EINVAL; }
			let bytes = unsafe { core::slice::from_raw_parts_mut(request.as_mut_ptr().cast(), core::mem::size_of_val(&request)) };
			if let Err(error) = copy_from_user(arg3, bytes) { return error; }
			let [entry, arg, base, len, grant_ptr, count] = request;
			let Some(top) = base.checked_add(len) else { return ERRNO_EINVAL; };
			if len < 4096 || base % 16 != 0 || top % 16 != 0 || entry == 0 || entry >= USER_SPACE_END { return ERRNO_EINVAL; }
			if let Err(error) = validate_user_range(base, len as usize, true) { return error; }
			let mapper = unsafe { memory::init_offset_page_table(memory::hhdm_offset()) };
			if !matches!(mapper.translate(VirtAddr::new(entry)), TranslateResult::Mapped { flags, .. } if flags.contains(PageTableFlags::USER_ACCESSIBLE) && !flags.contains(PageTableFlags::NO_EXECUTE)) { return ERRNO_EFAULT; }
			let grants = match copy_process_grants(grant_ptr, count) { Ok(grants) => grants, Err(error) => return deny(error) };
			match crate::process::clone_current(VirtAddr::new(entry), arg, base..top, &grants) {
				Ok(pid) => pid,
				Err(reason) => { hal::serial_println!("[CLONE] failed: {}", reason); ERRNO_EINVAL }
			}
		}

		SYS_SPAWN | SYS_EXEC => {
			let (dir, rights, _) = authorized.unwrap();
			let mut req = [0u64; 12];
			if !matches!(arg4, 48 | 72 | 88 | 96) || (nr == SYS_EXEC && arg4 != 48) {
				return ERRNO_EINVAL;
			}
			let bytes =
				unsafe { core::slice::from_raw_parts_mut(req.as_mut_ptr().cast(), arg4 as usize) };
			if let Err(e) = copy_from_user(arg3, bytes) {
				return e;
			}
			let [
				ptr,
				len,
				av,
				ac,
				ev,
				ec,
				stdin,
				stdout,
				stderr,
				files_ptr,
				files_len,
				result_ptr,
			] = req;
			let path = match copy_user_string(ptr, len as usize) {
				Ok(p) => p,
				Err(e) => return e,
			};
			let bootstrap = rights.contains(Rights::PLATFORM_ADMIN);
			if nr == SYS_EXEC && bootstrap { return deny(ERRNO_EPERM); }
			if bootstrap {
				if !matches!(
					path.as_str(),
					"/system/services/ext4d" | "/system/services/policyd" | "/usr/bin/rsh"
						| "/system/services/netcheck" | "/system/services/session"
				) {
					return deny(ERRNO_EPERM);
				}
			} else if !valid_leaf(&path) {
				return deny(ERRNO_EPERM);
			}
			let mut args = alloc::vec::Vec::new();
			let mut envs = alloc::vec::Vec::new();
			if let Err(e) = copy_user_args(av, ac as usize, &mut args)
				.and_then(|_| copy_user_args(ev, ec as usize, &mut envs))
			{
				return e;
			}
			if args.is_empty() {
				args.push(path.clone());
			} else {
				args[0] = path.clone();
			}
			if args.iter().chain(&envs).map(|s| s.len() + 1).sum::<usize>() > MAX_ARG_BYTES {
				return ERRNO_EINVAL;
			}
			if nr == SYS_EXEC {
				if task::scheduler::current_task_arc().is_some_and(|task| task.lock().address_space.as_ref().is_some_and(|space| Arc::strong_count(space) > 1)) { return ERRNO_EBUSY; }
				let Some(inode) = dir.lookup(&path) else { return ERRNO_ENOENT; };
				let argv: alloc::vec::Vec<_> = args.iter().map(String::as_str).collect();
				let envp: alloc::vec::Vec<_> = envs.iter().map(String::as_str).collect();
				let image = match crate::process::prepare_image(inode, &argv, &envp) {
					Ok(image) => image,
					Err(_) => return ERRNO_ENOENT,
				};
				drop(argv);
				drop(envp);
				drop(args);
				drop(envs);
				drop(path);
				drop(dir);
				drop(opened);
				crate::process::commit_exec(image);
			}
			let mut streams = [None, None, None];
			let tid = task::scheduler::current_task_id();
			let task = task::scheduler::current_task_arc().unwrap();
			let space = task.lock().cspace.clone();
			for (slot, token) in [stdin, stdout, stderr].into_iter().enumerate() {
				if token == 0 {
					continue;
				}
				let reference = capability::CapabilityRef::from_syscall(
					token as u32 as usize,
					(token >> 32) as u32,
				);
				let rights = if slot == 0 {
					Rights::READ
				} else {
					Rights::WRITE
				};
				let record = match {
					let space = space.lock();
					let store = capability::global_cap_store().lock();
					authorize(
						&store,
						&space,
						tid,
						reference,
						SyscallAuthorization::Capability { rights },
						apic::timer::ticks(),
					)
				} {
					Ok(record) => record,
					Err(error) => return deny(error),
				};
				let Some(file) = crate::fd::get(tid, token as u32 as u64) else {
					return deny(ERRNO_EBADF);
				};
				if file.cap_id != Some(record.id)
					|| !matches!(record.cap_type, capability::CapabilityType::Inode { ptr } if ptr == Arc::as_ptr(&file.inode) as *const () as u64)
				{
					return deny(ERRNO_EBADF);
				}
				streams[slot] = Some((file, record));
			}
			if files_len > 16 {
				return ERRNO_EINVAL;
			}
			/* The 88-byte ABI installs fixed-generation handles. The 96-byte
			 * ABI additionally supports close entries and returns child tokens. */
			let (map_ptr, map_count) = if arg4 == 96 { (files_ptr, files_len) } else { (0, 0) };
			let files_len = if arg4 == 88 { files_len } else { 0 };
			if let Err(error) = validate_user_range(result_ptr, map_count as usize * 8, true) {
				return error;
			}
			let mut map_entries = alloc::vec::Vec::new();
			if map_count > 0 {
				let map_bytes = map_count as usize * core::mem::size_of::<SpawnFdRequest>();
				if !is_user_accessible(map_ptr as *const u8, map_bytes) {
					return ERRNO_EFAULT;
				}
				map_entries.resize(map_count as usize, SpawnFdRequest { parent_token: 0, child_slot: 0, rights: 0 });
				let dst = unsafe {
					core::slice::from_raw_parts_mut(map_entries.as_mut_ptr() as *mut u8, map_bytes)
				};
				if let Err(e) = copy_from_user(map_ptr, dst) {
					return e;
				}
			}
			let mut files = alloc::vec::Vec::new();
			let allowed = Rights::READ
				| Rights::WRITE
				| Rights::SEEK
				| Rights::DUP
				| Rights::LOOKUP
				| Rights::CREATE_OUTPUT
				| Rights::NETWORK | Rights::SET_TIME;
			let allowed = if bootstrap && path == "/system/services/session" {
				allowed | Rights::METADATA
			} else {
				allowed
			};
			let mut mappings = [[0u64; 3]; 16];
			if files_len != 0 {
				let bytes = unsafe {
					core::slice::from_raw_parts_mut(
						mappings.as_mut_ptr().cast(),
						files_len as usize * 24,
					)
				};
				if let Err(error) = copy_from_user(files_ptr, bytes) {
					return error;
				}
			}
			for &[token, slot, mask] in &mappings[..files_len as usize] {
				if !(8..64).contains(&slot)
					|| mask == 0
					|| mask > u32::MAX as u64
					|| !allowed.contains(Rights(mask as u32))
					|| files
						.iter()
						.any(|f: &crate::fd::InheritedFile| f.slot == slot as usize)
				{
					return deny(ERRNO_EINVAL);
				}
				let requested = Rights(mask as u32);
				let reference = capability::CapabilityRef::from_syscall(
					token as u32 as usize,
					(token >> 32) as u32,
				);
				let record = {
					let space = space.lock();
					let store = capability::global_cap_store().lock();
					authorize(
						&store,
						&space,
						tid,
						reference,
						SyscallAuthorization::Capability {
							/* Init may attenuate network or clock rights without granting
							 * duplication of the platform administration handle. */
							rights: if bootstrap && (requested == Rights::NETWORK
								|| requested == Rights::SET_TIME) {
								requested
							} else {
								requested | Rights::DUP
							},
						},
						apic::timer::ticks(),
					)
				};
				let record = match record {
					Ok(record) => record,
					Err(error) => return deny(error),
				};
				let Some(file) = crate::fd::get(tid, token as u32 as u64) else {
					return deny(ERRNO_EBADF);
				};
				if file.cap_id != Some(record.id)
					|| !matches!(record.cap_type, capability::CapabilityType::Inode { ptr } if ptr == Arc::as_ptr(&file.inode) as *const () as u64)
				{
					return deny(ERRNO_EBADF);
				}
				files.push(crate::fd::InheritedFile {
					slot: slot as usize,
					file,
					record,
					rights: requested,
				});
			}

			let mut inherited_fds = alloc::vec::Vec::new();
			for entry in map_entries {
				let child_slot = entry.child_slot as usize;
				if entry.parent_token == 0 {
					if child_slot >= 1024 {
						return ERRNO_EINVAL;
					}
					inherited_fds.push(crate::fd::InheritedFd {
						child_slot,
						source: None,
						rights: Rights(0),
						parent_generation: 0,
					});
					continue;
				}
				if child_slot < 6 || child_slot >= 1024 || entry.rights == 0 || entry.rights > u32::MAX as u64 {
					return ERRNO_EINVAL;
				}
				let token = entry.parent_token;
				let reference = capability::CapabilityRef::from_syscall(token as u32 as usize, (token >> 32) as u32);
				let requested = Rights(entry.rights as u32);
				let record = match {
					let space_guard = space.lock();
					let store = capability::global_cap_store().lock();
					authorize(&store, &space_guard, tid, reference, SyscallAuthorization::Capability { rights: requested }, apic::timer::ticks())
				} {
					Ok(record) => record,
					Err(error) => return deny(error),
				};
				let Some(file) = crate::fd::get(tid, token as u32 as u64) else { return deny(ERRNO_EBADF); };
				if file.cap_id != Some(record.id) || !matches!(record.cap_type, capability::CapabilityType::Inode { ptr } if ptr == Arc::as_ptr(&file.inode) as *const () as u64) {
					return deny(ERRNO_EBADF);
				}
				inherited_fds.push(crate::fd::InheritedFd {
					child_slot,
					source: Some((file, record)),
					rights: requested,
					parent_generation: (token >> 32) as u32,
				});
			}
			drop(space);
			drop(task);
			let argv: alloc::vec::Vec<_> = args.iter().map(String::as_str).collect();
			let envp: alloc::vec::Vec<_> = envs.iter().map(String::as_str).collect();
			let inode = if bootstrap {
				vfs::lookup_path(&path)
			} else {
				dir.lookup(&path)
			};
			let Some(inode) = inode else {
				return ERRNO_ENOENT;
			};
			match crate::process::spawn_inode(
				inode,
				&path,
				task::scheduler::current_task_id(),
				&argv,
				&envp,
				&streams,
				&files,
				&inherited_fds,
			) {
				Ok(spawned) => {
					for (index, token) in spawned.fd_tokens.iter().enumerate() {
						if let Err(error) = copy_to_user(result_ptr + (index * 8) as u64, &token.to_ne_bytes()) {
							return error;
						}
					}
					spawned.pid
				}
				Err(msg) => {
					if msg != "spawn: path not found" {
						hal::serial_println!("[SPAWN] failed: {}", msg);
					}
					ERRNO_ENOENT
				}
			}
		}

		SYS_OPEN | SYS_OPENDIR => {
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

			let (parent, authority, _) = authorized.unwrap();
			let admin = authority.contains(Rights::PLATFORM_ADMIN);
			let path = match copy_user_string(arg3, path_len) {
				Ok(path) => path,
				Err(errno) => return errno,
			};
			if parent.metadata() != vfs::FileType::Directory {
				return ERRNO_ENOTDIR;
			}
			if path.is_empty() {
				return ERRNO_EINVAL;
			}
			let root = admin || vfs::lookup_path("/").is_some_and(|r| Arc::ptr_eq(&parent, &r));
			if !root && !valid_leaf(&path) {
				return deny(ERRNO_EPERM);
			}
			let mut parts = alloc::vec::Vec::new();
			for part in path.split('/') {
				match part {
					"" | "." => (),
					".." => {
						if parts.pop().is_none() {
							return deny(ERRNO_EPERM);
						}
					}
					name if name.len() <= 112 => parts.push(name),
					_ => return ERRNO_EINVAL,
				}
			}
			let child = if root {
				vfs::lookup_path(&alloc::format!("/{}", parts.join("/")))
			} else {
				parts
					.into_iter()
					.try_fold(parent, |dir, name| dir.lookup(name))
			};
			let Some(child) = child else {
				return ERRNO_ENOENT;
			};
			use capability::Rights;
			let rights = match child.metadata() {
				vfs::FileType::Device => return ERRNO_EPERM,
				vfs::FileType::Directory
					if admin && matches!(path.as_str(), "/ubin" | "/bin" | "/usr/bin") =>
				{
					Rights::LOOKUP | Rights::SPAWN | Rights::DELEGATE
				}
				vfs::FileType::Directory => {
					let rights = Rights::READ | Rights::LOOKUP | Rights::SEEK;
					if child.is_read_only() { rights } else if admin || authority.contains(Rights::METADATA) { rights | Rights::CREATE_OUTPUT | Rights::METADATA } else { rights | Rights::CREATE_OUTPUT }
				},
				_ if nr == SYS_OPENDIR || path.ends_with('/') => return ERRNO_ENOTDIR,
				_ => Rights::READ | Rights::WRITE | Rights::SEEK,
			};
			crate::fd::insert_inode(task::scheduler::current_task_id(), child, rights)
		}

		SYS_OPEN_OUTPUT => {
			let (parent, authority, _) = authorized.unwrap();
			let name = match copy_user_string(arg3, arg4 as usize) { Ok(name) if valid_leaf(&name) => name, _ => return ERRNO_EINVAL };
			if parent.is_read_only() { return ERRNO_EROFS; }
			if parent.metadata() != vfs::FileType::Directory || arg5 > 1 { return ERRNO_EINVAL; }
			let mut truncate = false;
			let inode = match parent.lookup(&name) {
				Some(node) if node.metadata() == vfs::FileType::File && !node.is_read_only() => {
					truncate = arg5 == 0;
					node
				}
				Some(_) => return ERRNO_EINVAL,
				None => match parent.create_file(&name) { Ok(node) => node, Err(_) => return ERRNO_EINVAL },
			};
			let offset = if arg5 == 1 { inode.size() } else { 0 };
			let tid = task::scheduler::current_task_id();
			let mut rights = Rights::WRITE | Rights::SEEK;
			if authority.contains(Rights::METADATA) {
				rights = rights | Rights::METADATA;
			}
			let token = crate::fd::insert_inode(tid, inode.clone(), rights);
			if (token as i64) < 0 { return token; }
			if truncate && inode.truncate().is_err() {
				crate::fd::close(tid, token as u32 as u64);
				return ERRNO_EINVAL;
			}
			crate::fd::seek(tid, token as u32 as u64, offset);
			token
		}

		SYS_FD_FLAGS => {
			let Some(current) = task::scheduler::current_task_arc() else {
				return ERRNO_EBADF;
			};
			let space = current.lock().cspace.clone();
			let mut space = space.lock();
			let reference = capability::CapabilityRef::from_syscall(arg1 as usize, arg2 as u32);
			match arg3 {
				0 => space.cloexec(arg1 as usize) as u64,
				1 if arg4 <= 1 => {
					if space.set_cloexec(reference, arg4 != 0) { 0 } else { ERRNO_EBADF }
				}
				_ => ERRNO_EINVAL,
			}
		}

		SYS_CLOSE => {
			/*
			 * Close system call: cap_slot, cap_gen
			 * Returns: 0 on success, EBADF if fd not found
			 */

			let task_id = task::scheduler::current_task_id();
			if crate::fd::close(task_id, arg1) {
				0
			} else {
				ERRNO_EBADF
			}
		}

		SYS_FSYNC => {
			let tid = task::scheduler::current_task_id();
			let Some(file) = crate::fd::get(tid, arg1) else { return ERRNO_EBADF; };
			let _cursor = file.lock_offset();
			if file.inode.sync().is_ok() { 0 } else { (-5i64) as u64 }
		}

		SYS_SEEK => {
			/*
			 * Seek system call: cap_slot, cap_gen, offset
			 * Returns: 0 on success, EBADF if fd not found
			 */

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
			let port_id = port.unwrap();
			let msg_type = arg3;
			let len = arg5 as usize;

			if len > ipc::MAX_MSG_SIZE {
				return ERRNO_EINVAL;
			}

			let mut data = [0u8; ipc::MAX_MSG_SIZE];
			if let Err(error) = copy_from_user(arg4, &mut data[..len]) { return error; }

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
			let port_id = port.unwrap();

			if let Err(error) = validate_user_range(arg3, ipc::MAX_MSG_SIZE, true) { return error; }
			if let Some(port) = ipc::IPC_GLOBAL.get_port(port_id) {
				if let Some(msg) = port.receive() {
					let len = msg.len as usize;
					if len > ipc::MAX_MSG_SIZE { return ERRNO_EINVAL; }
					if let Err(error) = copy_to_user(arg3, &msg.data[..len]) { return error; }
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
			let port_id = port.unwrap();
			let msg_size = core::mem::size_of::<ipc::Message>();

			let port = match ipc::IPC_GLOBAL.get_port(port_id) {
				Some(p) => p,
				None => return ERRNO_ENOENT,
			};

			if validate_user_range(arg3, msg_size, true).is_err() {
				return ERRNO_EFAULT;
			}

			let msg = port.receive_blocking();

			let bytes = unsafe { core::slice::from_raw_parts((&msg as *const ipc::Message).cast(), msg_size) };
			copy_to_user(arg3, bytes).map_or_else(|error| error, |_| 0)
		}
		SYS_CREATE_PORT | SYS_CREATE_NOTIFICATION_PORT => {
			/* Return the newly installed slot and generation, never the store key. */
			let output = arg3 as *mut u64;
			if validate_user_range(arg3, 16, true).is_err() || !output.is_aligned() {
				return ERRNO_EFAULT;
			}
			static NEXT: core::sync::atomic::AtomicU64 =
				core::sync::atomic::AtomicU64::new(ipc::IpcSpace::DYNAMIC_BASE);
			let id = NEXT.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
			let (_, handle) = if nr == SYS_CREATE_PORT {
				ipc::IPC_GLOBAL.create_port(id)
			} else {
				ipc::IPC_GLOBAL.create_notification_port(id, arg4)
			};
			let Some(task) = task::scheduler::current_task_arc() else {
				return ERRNO_EBADF;
			};
			let space = task.lock().cspace.clone();
			let space = space.lock();
			let store = capability::global_cap_store().lock();
			let Some(record) = store.lookup_by_handle(handle.as_bytes()) else {
				return ERRNO_EBADF;
			};
			let Some((slot, _, generation)) = space.iter().find(|(_, key, _)| *key == record.id)
			else {
				return ERRNO_EBADF;
			};
			unsafe {
				output.write(slot as u64);
				output.add(1).write(generation as u64);
			}
			id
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
			let port_id = port.unwrap();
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

			let pipefd_ptr = arg3 as *mut u64;
			let capfd_ptr = arg4 as *mut u64;
			if validate_user_range(arg3, 16, true).is_err() || !pipefd_ptr.is_aligned() {
				return ERRNO_EFAULT;
			}
			if validate_user_range(arg4, 16, true).is_err() || !capfd_ptr.is_aligned() {
				return ERRNO_EFAULT;
			}
			let task_id = task::scheduler::current_task_id();
			let (rfd, wfd) = match crate::pipe::create_pipe(task_id) {
				Ok(pair) => pair,
				Err(error) => return error,
			};

			unsafe {
				*pipefd_ptr = rfd;
				*pipefd_ptr.add(1) = wfd;
				*capfd_ptr = rfd;
				*capfd_ptr.add(1) = wfd;
			}
			0
		}

		SYS_GETDENTS | SYS_READDIR => {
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

			let buf_len = (arg4 as usize).min(4096);

			if buf_len == 0 || validate_user_range(arg3, buf_len, true).is_err() {
				return ERRNO_EFAULT;
			}

			let file = opened.unwrap();

			let entries = match file.inode.readdir() {
				Some(e) => e,
				None => return ERRNO_ENOTDIR,
			};

			let mut cursor = file.lock_offset();
			let start_index = *cursor;
			if start_index >= entries.len() {
				return 0; /* EOF */
			}

			let mut buf = [0u8; 4096];
			let mut written = 0usize;
			let mut index = start_index;

			while index < entries.len() {
				let (ref name, ref ft) = entries[index];
				let name_bytes = name.as_bytes();
				/* reclen = 8+8+2+1 + name + nul, aligned to 8 */
				let base = 20usize + name_bytes.len();
				let reclen = (base + 7) & !7;

				if written + reclen > buf_len {
					if written == 0 {
						return ERRNO_EINVAL;
					}
					break;
				}

				let d_type: u8 = match ft {
					vfs::FileType::Directory => 4,
					_ => 8,
				};

				let slot = &mut buf[written..written + reclen];
				slot.fill(0);

				/* d_ino (u64 at offset 0) */
				let ino = file
					.inode
					.lookup(name)
					.and_then(|n| n.ino())
					.map(u64::from)
					.unwrap_or(index as u64 + 1);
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

			if let Err(error) = copy_to_user(arg3, &buf[..written]) { return error; }
			*cursor = index;
			written as u64
		}

		SYS_MKDIR => {
			let name = match copy_user_string(arg3, arg4 as usize) {
				Ok(name) if valid_leaf(&name) => name,
				Ok(_) => return ERRNO_EINVAL,
				Err(e) => return e,
			};
			match authorized.unwrap().0.mkdir(&name) {
				Ok(()) => 0,
				Err("Read-only filesystem") => ERRNO_EROFS,
				Err(_) => ERRNO_EINVAL,
			}
		}

		SYS_RENAME => {
			let names = match copy_user_string(arg3, arg4 as usize) {
				Ok(names) => names,
				Err(e) => return e,
			};
			let Some((old, new)) = names.split_once('/') else { return ERRNO_EINVAL; };
			if !valid_leaf(old) || !valid_leaf(new) { return ERRNO_EINVAL; }
			if authorized.unwrap().0.rename(old, new).is_ok() { 0 } else { ERRNO_EINVAL }
		}
		SYS_UNLINK => {
			let name = match copy_user_string(arg3, arg4 as usize) {
				Ok(name) if valid_leaf(&name) => name,
				Ok(_) => return ERRNO_EINVAL,
				Err(e) => return e,
			};
			match authorized.unwrap().0.unlink(&name) {
				Ok(()) => 0,
				Err("Read-only filesystem") => ERRNO_EROFS,
				Err(_) => ERRNO_ENOENT,
			}
		}

		SYS_LINK => {
			/*
			 * Create a hardlink.
			 * arg1: source capability slot, arg2: source capability generation
			 * arg3: target directory capability slot, arg4: target directory generation
			 * arg5: pointer to a NUL-terminated target name
			 * The source capability is already resolved into `authorized` above
			 * (METADATA right); resolve the target directory the same way.
			 */
			let name = match copy_user_nul_string(arg5, 112) {
				Ok(name) if valid_leaf(&name) => name,
				Ok(_) => return ERRNO_EINVAL,
				Err(e) => return e,
			};
			let source = authorized.unwrap().0;
			if arg4 > u32::MAX as u64 {
				return deny(ERRNO_EBADF);
			}
			let Some(task) = task::scheduler::current_task_arc() else {
				return deny(ERRNO_EPERM);
			};
			let space = task.lock().cspace.clone();
			let tid = task::scheduler::current_task_id();
			let reference = capability::CapabilityRef::from_syscall(arg3 as usize, arg4 as u32);
			let record = match {
				let space = space.lock();
				let store = capability::global_cap_store().lock();
				authorize(
					&store,
					&space,
					tid,
					reference,
					descriptor,
					apic::timer::ticks(),
				)
			} {
				Ok(record) => record,
				Err(e) => return deny(e),
			};
			let capability::CapabilityType::Inode { ptr } = record.cap_type else {
				return deny(ERRNO_EPERM);
			};
			let Some(file) = crate::fd::get(tid, arg3) else {
				return deny(ERRNO_EBADF);
			};
			if file.cap_id != Some(record.id)
				|| Arc::as_ptr(&file.inode) as *const () as u64 != ptr
			{
				return deny(ERRNO_EBADF);
			}
			match source.link(&file.inode, &name) {
				Ok(()) => 0,
				Err("Read-only filesystem") | Err("read-only volume") => ERRNO_EROFS,
				Err(_) => ERRNO_EINVAL,
			}
		}

		SYS_RMDIR => {
			let name = match copy_user_string(arg3, arg4 as usize) {
				Ok(name) if valid_leaf(&name) => name,
				Ok(_) => return ERRNO_EINVAL,
				Err(e) => return e,
			};
			match authorized.unwrap().0.rmdir(&name) {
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

			let dev_path = match copy_user_string(arg3, arg4 as usize) { Ok(path) => path, Err(error) => return error };

			let block_size = arg5 as usize;

			/* Look up the block device by path */
			let block_dev = match fs::lookup_block_device(&dev_path) {
				Some(dev) => dev,
				None => return ERRNO_ENOTBLK,
			};

			/* Derive counts from device capacity */
			let sector_count = block_dev.sector_count();
			let inode_count = (sector_count * 512 / 4096) as u32;
			let block_count = sector_count as u32;

			/* Call format_device */
			match fs::ext4::format::format_device(&*block_dev, block_size, inode_count, block_count)
			{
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
			let inode = authorized.unwrap().0;
			let flags = arg3;
			let offset = arg4;
			let length = arg5 as usize;
			let cap_ptr = Arc::as_ptr(&inode) as *const () as usize;

			if length == 0 || offset.checked_add(length as u64).is_none() {
				return ERRNO_EINVAL;
			}

			/* Determine mapping type */
			let mapping_type = if flags & 1 != 0 {
				memory::vma::MappingType::Private /* MAP_PRIVATE */
			} else {
				memory::vma::MappingType::Shared /* MAP_SHARED */
			};

			/* Clone the per-task VMA manager before I/O that can block. */
			let task = match task::scheduler::current_task_arc() {
				Some(t) => t,
				None => return ERRNO_EPERM,
			};
			let vma_mgr = {
				let task = task.lock();
				let Some(space) = task.address_space.as_ref() else { return ERRNO_EPERM; };
				if Arc::strong_count(space) > 1 { return ERRNO_EBUSY; }
				space.vmas.clone()
			};

			let start = match memory::vma::allocate_vma_region(&vma_mgr, length) {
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
				for i in 0..n_pages {
					let page_addr = start.as_u64() + (i as u64 * memory::PAGE_SIZE as u64);
					let page_vaddr = x86_64::VirtAddr::new(page_addr);
					let file_off = offset + (i as u64 * memory::PAGE_SIZE as u64);

					/* Read page from file */
					let mut page_data = [0u8; memory::PAGE_SIZE];
					let n = inode.read(file_off as usize, &mut page_data);
					if n == 0 {
						/* EOF or read error: unwind */
						if let Some(vma) = vma_mgr.remove_vma(start.as_u64()) {
							memory::vma::unmap_region(&vma);
						}
						return ERRNO_EINVAL;
					}

					if let Err(_) = memory::vma::map_file_page(page_vaddr, &page_data, perms) {
						/* Partial mapping: remove VMA on failure */
						if let Some(vma) = vma_mgr.remove_vma(start.as_u64()) {
							memory::vma::unmap_region(&vma);
						}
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

			let cap_ptr = Arc::as_ptr(&authorized.unwrap().0) as *const () as usize;

			let task = match task::scheduler::current_task_arc() {
				Some(t) => t,
				None => return ERRNO_EINVAL,
			};
			let vma_mgr = {
				let task = task.lock();
				let Some(space) = task.address_space.as_ref() else { return ERRNO_EPERM; };
				if Arc::strong_count(space) > 1 { return ERRNO_EBUSY; }
				space.vmas.clone()
			};

			let Ok(addr) = x86_64::VirtAddr::try_new(arg3) else {
				return ERRNO_EINVAL;
			};
			if let Some(vma) = vma_mgr.find_vma(addr) {
				if vma.cap_ptr == cap_ptr {
					memory::vma::unmap_region(&vma);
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
			/* The legacy path cannot select a different inode. */
			let inode = authorized.unwrap().0;
			if copy_user_string(arg3, arg4 as usize).as_deref() != Ok("/etc/serix/policy.toml") {
				return deny(ERRNO_EPERM);
			}
			const CAPACITY: usize = 4096;
			if validate_user_range(arg5, CAPACITY, true).is_err() {
				return ERRNO_EFAULT;
			}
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
				if let Err(error) = copy_to_user(arg5 + offset as u64, &chunk[..n]) { return error; }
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

			if arg4 as usize != core::mem::size_of::<MountRequest>() { return ERRNO_EINVAL; }
			let mut raw = [0u64; 5];
			let bytes = unsafe { core::slice::from_raw_parts_mut(raw.as_mut_ptr().cast(), core::mem::size_of_val(&raw)) };
			if let Err(error) = copy_from_user(arg3, bytes) { return error; }
			let [dev_ptr, dev_len, target_ptr, target_len, flags] = raw;
			let dev_path = match copy_user_string(dev_ptr, dev_len as usize) { Ok(path) => path, Err(error) => return error };
			let target = match copy_user_string(target_ptr, target_len as usize) { Ok(path) => path, Err(error) => return error };

			/* Mount points are absolute; a relative target would be ambiguous
			 * because the kernel has no cwd. */
			if !target.starts_with('/') {
				return ERRNO_EINVAL;
			}

			if flags & !(MOUNT_FLAG_READ_ONLY | MOUNT_FLAG_BIND) != 0 {
				return ERRNO_EINVAL;
			}
			let bind = flags & MOUNT_FLAG_BIND != 0;
			let root = if bind {
				if !dev_path.starts_with('/') || dev_path.contains('\0') {
					return ERRNO_EINVAL;
				}
				let Some(root) = vfs::lookup_path(&dev_path) else { return ERRNO_ENOENT; };
				if root.metadata() != vfs::FileType::Directory {
					return ERRNO_ENOTDIR;
				}
				root
			} else {
				let Some(block_dev) = fs::lookup_block_device(&dev_path) else { return ERRNO_ENOTBLK; };
				let Some(root) = fs::probe_and_mount(block_dev) else {
					hal::serial_println!("[SYS_MOUNT] {}: no filesystem detected", dev_path);
					return ERRNO_EINVAL;
				};
				root
			};
			let read_only = flags & MOUNT_FLAG_READ_ONLY != 0 || root.is_read_only();
			vfs::mount_with_flags(&target, root, read_only);
			hal::serial_println!(
				"[SYS_MOUNT] {} -> {}{}",
				dev_path,
				target,
				if read_only { " (read-only)" } else { "" }
			);
			0
		}

		SYS_POWER => {
			use crate::power::{Action, request};
			let action = match arg3 {
				0 => Action::Shutdown,
				1 => Action::Reboot,
				_ => return ERRNO_EINVAL,
			};
			if let Err(reason) = request(action) {
				hal::serial_println!("[power] {}", reason);
				return (-5i64) as u64;
			}
			0
		}
		SYS_UMOUNT => {
			/*
			 * Remove a mount point.
			 * arg1: cap_slot, arg2: cap_gen (PLATFORM_ADMIN right required)
			 * arg3: mount point pointer, arg4: mount point length
			 * Returns: 0 on success, errno on failure
			 */

			let target = match copy_user_string(arg3, arg4 as usize) { Ok(path) => path, Err(error) => return error };

			/* Unmounting the root would leave the process table without a
			 * filesystem; replacement is the supported way to change it. */
			if target == "/" {
				return ERRNO_EBUSY;
			}

			match vfs::umount(&target) {
				Ok(()) => {
					hal::serial_println!("[SYS_UMOUNT] {}", target);
					0
				}
				Err(_) => ERRNO_ENOENT,
			}
		}

		SYS_POLICY_RELOAD => {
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
			let path_str = match copy_user_string(arg3, arg4 as usize) { Ok(path) => path, Err(error) => return error };

			/* Read and parse the config file */
			let inode = match vfs::lookup_path(&path_str) {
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
static CHILD_WAITERS: spin::Mutex<
	alloc::collections::BTreeMap<u64, Arc<spin::Mutex<task::TaskCB>>>,
> = spin::Mutex::new(alloc::collections::BTreeMap::new());
