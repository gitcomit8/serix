/*
 * process.rs - User Process Creation
 *
 * Provides spawn_user_process() which loads an ELF from the VFS,
 * creates a new address space, and enqueues the task for scheduling.
 *
 * Ring 3 entry is performed by user_entry_trampoline, a naked function
 * that context_switch ret's into on the task's first time slice.
 */

extern crate alloc;

use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use core::arch::naked_asm;
use loader::LoadableSegment;
use spin::Mutex;
use x86_64::VirtAddr;
use x86_64::structures::paging::{
	FrameAllocator, Mapper, Page, PageTableFlags, PhysFrame, Size4KiB, Translate,
};

/* User stack size; the argument block must fit inside it (see build_arg_block) */
const USER_STACK_SIZE: u64 = 16384;
const USER_STACK_TOP: u64 = 0x0000_7FFF_FFFF_F000;
const PROCESS_KSTACK_SIZE: usize = 1024 * 1024;

/* Children of exited parents are reaped by the local CPU after exit. */
static ORPHANS: Mutex<alloc::collections::BTreeSet<u64>> =
	Mutex::new(alloc::collections::BTreeSet::new());

pub fn orphan_children(children: &[u64]) {
	ORPHANS.lock().extend(children.iter().copied());
}

/* Kernel adoption makes a dead parent's PID invisible to orphaned children. */
pub fn parent_id(task_id: u64, original_parent: u64) -> u64 {
	if ORPHANS.lock().contains(&task_id) { 0 } else { original_parent }
}

pub fn reap_exited() {
	x86_64::instructions::interrupts::without_interrupts(|| {
		loop {
			let mut orphans = ORPHANS.lock();
			let Some(zombie) = task::scheduler::take_orphan_zombie(|t| {
				t.parent_id == 0 || orphans.contains(&t.id.0)
			}) else {
				break;
			};
			let mut dead = zombie.lock();
			orphans.remove(&dead.id.0);
			drop(orphans);
			reclaim_process(&mut dead);
		}
		/* Parents may defer wait indefinitely. Keep the status record but
		 * release the inactive image, stack and capability state promptly. */
		while let Some(zombie) = task::scheduler::zombie_with_resources() {
			reclaim_process(&mut zombie.lock());
		}
	});
}

/* Exercise remote acknowledgements before returning a private image to the pool.
 * Test builds only. Production user images still execute on their original CPU. */
fn check_remote_cpus() {
	use apic::ipi;
	static ONCE: spin::Once<()> = spin::Once::new();
	ONCE.call_once(crate::smp_check::run);
	let mut peers = 0;
	for cpu in 0..task::MAX_CPUS {
		if cpu == task::scheduler::current_cpu_id() as usize
			|| task::scheduler::global_or_none(cpu as u8).is_none()
		{
			continue;
		}
		ipi::scheduler_kick(cpu).expect("remote kick");
		for _ in 0..20_000_000 {
			if !ipi::kick_pending(cpu) {
				break;
			}
			core::hint::spin_loop();
		}
		assert!(!ipi::kick_pending(cpu), "missed remote kick");
		ipi::shootdown(&[cpu], None, 20_000_000).expect("remote flush before reclaim");
		peers += 1;
	}
	hal::serial_println!("[smp] kicks and flushes acknowledged={}", peers);
}

/* reclaim_process - Release the resources of a task that can never run again. */
pub fn reclaim_process(task: &mut task::TaskCB) {
	crate::net::cleanup(task.id.0);
	let removed = ipc::IPC_GLOBAL.remove_owned_ports(task.id.0);
	crate::fd::cleanup(task.id.0);
	let mut space = task.cspace.lock();
	let store = capability::global_cap_store().lock();
	for slot in 0..space.len() {
		if let Some((id, _)) = space.get(slot) {
			store.remove(id);
			space.remove(slot);
		}
	}
	drop(store);
	drop(space);
	task.children.clear();
	if let Some(space) = task.address_space.take() {
		space.unregister_stack(task.id.0);
		let root = Arc::into_inner(space).map(|space| space.root);
		if root.is_some() && option_env!("SERIX_TEST_SMP").is_some() {
			check_remote_cpus();
		}
		let mut allocator = memory::PAGE_ALLOC.get().unwrap().lock();
		if let Some(root) = root {
			unsafe { memory::destroy_user_page_table(root, &mut allocator.frame_alloc) };
		}
		let free = allocator.frame_alloc.free_count();
		drop(allocator);
		unsafe { memory::kstack::recycle_kernel_stack(task.kstack, PROCESS_KSTACK_SIZE) };
		task.kstack = VirtAddr::zero();
		let (reserved, cached) = memory::kstack::stack_usage();
		let handles = crate::fd::open_count();
		hal::serial_println!(
			"[reap] pid={} free_frames={} stack_va={} cached={} fds={} io={} last={} ports_removed={}",
			task.id.0, free, reserved, cached, handles, drivers::outstanding_commands(),
			root.is_some() as u8, removed
		);
	}
}

/*
 * user_entry_trampoline - Ring 0 → Ring 3 bridge for newly spawned tasks
 *
 * context_switch() ret's here on the task's first scheduled time slice.
 * At entry: kernel stack is valid, r12 = user entry point, r13 = user RSP.
 * Builds the iretq frame and switches to Ring 3.
 *
 * GS invariant (this kernel): GS_BASE is ALWAYS 0 in both Ring 0 and Ring 3
 * normal execution. KernelGsBase holds PER_CPU_DATA. swapgs only happens
 * inside syscall_entry/syscall_exit to temporarily make PER_CPU_DATA live.
 *
 * syscall_entry restores GS before dispatch, including blocking VFS calls.
 */
#[unsafe(naked)]
pub unsafe extern "C" fn user_entry_trampoline() -> ! {
	naked_asm!(
		"cli",
		"push 0x23",  /* SS  — user data RPL 3 */
		"push r13",   /* RSP — user stack pointer */
		"push 0x202", /* RFLAGS — IF=1, reserved=1 */
		"push 0x2B",  /* CS  — user code RPL 3 */
		"push r12",   /* RIP — user entry point */
		"xor eax, eax", "xor ebx, ebx", "xor ecx, ecx", "xor edx, edx",
		"xor esi, esi", "mov rdi, r14", "xor ebp, ebp",
		"xor r8d, r8d", "xor r9d, r9d", "xor r10d, r10d", "xor r11d, r11d",
		"xor r12d, r12d", "xor r13d, r13d", "xor r14d, r14d", "xor r15d, r15d",
		"iretq",
	)
}

/*
 * map_segment - Map one ELF PT_LOAD segment into a user address space
 * @mapper:     Mapper for the target PML4 (not necessarily the active one)
 * @allocator:  Physical frame allocator
 * @segment:    Segment descriptor from the loader
 * @phys_offset: HHDM offset used to access frame contents
 */
pub unsafe fn map_segment(
	mapper: &mut (impl Mapper<Size4KiB> + Translate),
	allocator: &mut memory::heap::StaticBootFrameAllocator,
	segment: &LoadableSegment,
	phys_offset: VirtAddr,
) -> Result<(), &'static str> {
	if segment.size == 0 {
		return Ok(());
	}
	let start = segment.virtual_address;
	let end = start + segment.size;
	let start_page = Page::<Size4KiB>::containing_address(start);
	let end_page = Page::<Size4KiB>::containing_address(end - 1u64);

	let mut flags = PageTableFlags::PRESENT | PageTableFlags::USER_ACCESSIBLE;
	if segment.flags.writable {
		flags |= PageTableFlags::WRITABLE;
	}
	if !segment.flags.executable {
		flags |= PageTableFlags::NO_EXECUTE;
	}

	for page in Page::range_inclusive(start_page, end_page) {
		let (frame, freshly_mapped) =
			if let Some(existing_phys) = mapper.translate_addr(page.start_address()) {
				let frame = PhysFrame::containing_address(existing_phys);
				/* Overlapping ELF segments may require adding permissions on an existing page. */
				mapper
					.update_flags(page, flags)
					.map_err(|_| "spawn: segment flag update failed")?
					.flush();
				(frame, false)
			} else {
				let new_frame = allocator.allocate_frame().ok_or("spawn: OOM segment")?;
				match mapper.map_to(page, new_frame, flags, allocator) {
					Ok(flush) => flush.flush(),
					Err(_) => {
						unsafe { allocator.free_frame(new_frame) };
						return Err("spawn: segment mapping failed");
					}
				}
				(new_frame, true)
			};

		let frame_virt = phys_offset + frame.start_address().as_u64();
		let ptr = frame_virt.as_mut_ptr::<u8>();
		if freshly_mapped {
			ptr.write_bytes(0, 4096);
		}

		let page_addr = page.start_address().as_u64();
		let seg_addr = start.as_u64();
		/* Fresh pages were cleared above. An overlapping segment can also
		 * place its zero-fill tail inside a previously populated page. */
		if !freshly_mapped {
			let first = page_addr.max(seg_addr + segment.data.len() as u64);
			let last = (page_addr + 4096).min(end.as_u64());
			if first < last {
				ptr.add((first - page_addr) as usize).write_bytes(0, (last - first) as usize);
			}
		}

		let data_start = if page_addr < seg_addr {
			0
		} else {
			page_addr - seg_addr
		};
		let data_end = core::cmp::min(
			segment.data.len() as u64,
			(page_addr + 4096).saturating_sub(seg_addr),
		);

		if data_start < data_end {
			let dest_offset = if page_addr < seg_addr {
				seg_addr - page_addr
			} else {
				0
			};
			core::ptr::copy_nonoverlapping(
				segment.data.as_ptr().add(data_start as usize),
				ptr.add(dest_offset as usize),
				(data_end - data_start) as usize,
			);
		}
	}
	Ok(())
}

/*
 * allocate_user_stack - Map a 16 KiB user stack near the top of the lower half
 * @mapper:     Mapper for the target address space
 * @allocator:  Physical frame allocator
 * @phys_offset: HHDM offset
 *
 * Return: Virtual address of the stack top (initial user RSP)
 */
pub unsafe fn allocate_user_stack(
	mapper: &mut impl Mapper<Size4KiB>,
	allocator: &mut memory::heap::StaticBootFrameAllocator,
	phys_offset: VirtAddr,
) -> Result<VirtAddr, &'static str> {
	let stack_top = VirtAddr::new(USER_STACK_TOP);
	let stack_bottom = stack_top - USER_STACK_SIZE;

	let start_page = Page::<Size4KiB>::containing_address(stack_bottom);
	let end_page = Page::<Size4KiB>::containing_address(stack_top - 1u64);
	let flags =
		PageTableFlags::PRESENT | PageTableFlags::WRITABLE | PageTableFlags::USER_ACCESSIBLE;

	for page in Page::range_inclusive(start_page, end_page) {
		let frame = allocator.allocate_frame().ok_or("spawn: OOM user stack")?;
		match mapper.map_to(page, frame, flags, allocator) {
			Ok(flush) => flush.flush(),
			Err(_) => {
				unsafe { allocator.free_frame(frame) };
				return Err("spawn: stack mapping failed");
			}
		}
		let ptr = (phys_offset + frame.start_address().as_u64()).as_mut_ptr::<u8>();
		ptr.write_bytes(0, 4096);
	}
	Ok(stack_top)
}

/*
 * write_stack_bytes - Copy bytes into a freshly mapped user stack
 * @mapper:      Address space mapper
 * @phys_offset: HHDM offset
 * @start:       Virtual address the first byte lands at
 * @bytes:       Data to copy
 *
 * The stack pages were mapped moments ago, so each one translates to a
 * frame that is written through the HHDM. A page that fails to translate is
 * an error, not a skipped chunk: dropping bytes here would hand the child a
 * truncated argument block.
 */
unsafe fn write_stack_bytes(
	mapper: &impl Translate,
	phys_offset: VirtAddr,
	start: VirtAddr,
	bytes: &[u8],
) -> Result<(), &'static str> {
	let mut done = 0usize;
	while done < bytes.len() {
		let va = start + done as u64;
		let page = Page::<Size4KiB>::containing_address(va);
		let in_page = (va.as_u64() - page.start_address().as_u64()) as usize;
		let chunk = core::cmp::min(4096 - in_page, bytes.len() - done);
		let phys = mapper
			.translate_addr(va)
			.ok_or("spawn: argument block is not mapped")?;
		let dst = (phys_offset + phys.as_u64()).as_mut_ptr::<u8>();
		core::ptr::copy_nonoverlapping(bytes[done..].as_ptr(), dst, chunk);
		done += chunk;
	}
	Ok(())
}

/*
 * build_arg_block - Lay out argc, argv, envp, and their strings
 * @stack_top: Top of the user stack
 * @argv:      Arguments; argv[0] is the invoked name
 * @envp:      Environment strings
 *
 * Returns the stack pointer to start the program at, plus a buffer whose
 * first byte lives at that address. The layout is the one in
 * docs/USERLAND.md section 6: argc at [rsp], argv pointers above it, a NULL,
 * envp pointers, a NULL, then the strings. A block that cannot fit the stack
 * is an error rather than a silent write below the mapped pages.
 */
fn build_arg_block(
	stack_top: VirtAddr,
	argv: &[&str],
	envp: &[&str],
) -> Result<(VirtAddr, Vec<u8>), &'static str> {
	let slots = 1 + argv.len() + 1 + envp.len() + 1;
	let header = slots * 8;
	let strings: usize = argv.iter().chain(envp.iter()).map(|s| s.len() + 1).sum();
	let total = header + strings;

	/* rsp is rounded down to 16 bytes, so the block plus that padding must fit
	 * inside the mapped stack. */
	if total as u64 + 16 > USER_STACK_SIZE {
		return Err("spawn: argument block exceeds the user stack");
	}

	let rsp = VirtAddr::new((stack_top.as_u64() - total as u64) & !0xF);
	let base = rsp.as_u64();
	let mut buf = vec![0u8; total];

	fn put(buf: &mut [u8], at: usize, value: u64) {
		buf[at..at + 8].copy_from_slice(&value.to_le_bytes());
	}

	put(&mut buf, 0, argv.len() as u64);

	let mut string_va = base + header as u64;
	let mut slot = 8usize;
	for arg in argv {
		put(&mut buf, slot, string_va);
		let at = (string_va - base) as usize;
		buf[at..at + arg.len()].copy_from_slice(arg.as_bytes());
		string_va += arg.len() as u64 + 1;
		slot += 8;
	}
	slot += 8; /* argv terminator */
	for env in envp {
		put(&mut buf, slot, string_va);
		let at = (string_va - base) as usize;
		buf[at..at + env.len()].copy_from_slice(env.as_bytes());
		string_va += env.len() as u64 + 1;
		slot += 8;
	}

	Ok((rsp, buf))
}

/*
 * spawn_user_process - Create and enqueue a new user-mode process
 * @path:      VFS path to the ELF binary
 * @parent_id: Task ID of the spawning task (0 = kernel)
 *
 * Return: child task ID on success, Err string on failure
 *
 * Allocates a new PML4, maps ELF segments, sets up a user stack and
 * kernel stack, initialises stdio fds, and enqueues on the RunQueue.
 */
pub fn spawn_user_process(path: &str, parent_id: u64) -> Result<u64, &'static str> {
	spawn_user_process_args(path, parent_id, &[path], &[])
}

/*
 * spawn_user_process_args - Create a user process with arguments
 * @path:      VFS path to the ELF binary
 * @parent_id: Task ID of the spawning task (0 = kernel)
 * @argv:      Arguments laid out for the child; argv[0] is the invoked name
 * @envp:      Environment strings, empty for now
 */
pub struct Spawned {
	pub pid: u64,
	pub fd_tokens: Vec<u64>,
}

pub fn spawn_user_process_args(
	path: &str,
	parent_id: u64,
	argv: &[&str],
	envp: &[&str],
) -> Result<u64, &'static str> {
	/* 1. Read ELF from VFS */
	let inode = vfs::lookup_path(path).ok_or("spawn: path not found")?;
	spawn_inode(inode, path, parent_id, argv, envp, &[None, None, None], &[], &[])
		.map(|spawned| spawned.pid)
}

/* Keep the shell off the run queue until init installs both search directories. */
static STARTING: Mutex<Option<Arc<Mutex<task::TaskCB>>>> = Mutex::new(None);

pub fn cancel_pending(parent: u64) {
	let mut pending = STARTING.lock();
	if pending
		.as_ref()
		.is_some_and(|t| t.lock().parent_id == parent)
	{
		let task = pending.take().unwrap();
		let mut task = task.lock();
		if let Some(parent) = task::scheduler::current_task_arc() {
			parent.lock().children.retain(|&id| id != task.id.0);
		}
		reclaim_process(&mut task);
	}
}

/* grant_child - Attenuate a live grant and install it before publishing the child. */
pub fn grant_child(
	pid: u64,
	inode: Arc<dyn vfs::INode>,
	source: capability::types::CapabilityId,
	rights: capability::Rights,
) -> Result<u64, u64> {
	use crate::syscall::{ERRNO_ENOMEM, ERRNO_EPERM};
	let parent = task::scheduler::current_task_id();
	let pending = STARTING.lock().clone().filter(|t| t.lock().id.0 == pid);
	let target = pending
		.clone()
		.or_else(|| task::scheduler::find_task_by_id(pid))
		.ok_or(ERRNO_EPERM)?;
	let child = target.lock();
	if child.parent_id != parent || child.state == task::TaskState::Zombie {
		return Err(ERRNO_EPERM);
	}
	let mut space = child.cspace.lock();
	let store = capability::global_cap_store().lock();
	let record = store
		.delegate_checked(source, rights, 0, apic::timer::ticks())
		.map_err(|_| ERRNO_EPERM)?;
	let slot = if pending.is_some() {
		space.insert_with_generation(record.id, false, 1)
	} else {
		space.insert(record.id, false)
	}
	.ok_or_else(|| {
		store.remove(record.id);
		ERRNO_ENOMEM
	})?;
	let generation = space.get(slot).unwrap().1;
	crate::fd::bind_grant(pid, slot, inode, record.id);
	drop(store);
	drop(space);
	drop(child);
	if pending.is_some() && slot == 5 {
		STARTING.lock().take();
		task::scheduler::enqueue_task(target);
	}
	Ok((generation as u64) << 32 | slot as u64)
}

/* prepare_image - Load and validate a new private address space before publication. */
pub fn prepare_image(
	inode: Arc<dyn vfs::INode>,
	argv: &[&str],
	envp: &[&str],
) -> Result<(PhysFrame, VirtAddr, VirtAddr), &'static str> {
	let size = inode.size();
	if size == 0 {
		return Err("spawn: ELF is empty");
	}
	let mut data = Vec::new();
	data.try_reserve_exact(size)
		.map_err(|_| "spawn: ELF too large")?;
	data.resize(size, 0);
	let mut off = 0usize;
	while off < size {
		let n = inode.read(off, &mut data[off..]);
		if n == 0 {
			return Err("spawn: short ELF read");
		}
		off += n;
	}

	/* 2. Parse ELF segments */
	let image = loader::load_elf(&data)?;
	let image_end = memory::vma::MMAP_START;
	if image.segments.iter().any(|seg| {
		seg.virtual_address
			.as_u64()
			.checked_add(seg.size)
			.is_none_or(|end| end > image_end)
	}) {
		return Err("spawn: segment outside user image range");
	}

	/* 3-6. Build address space under PAGE_ALLOC lock */
	let phys_offset = memory::hhdm_offset();

	let (pml4_frame, user_stack_top) = {
		let mut alloc_guard = memory::PAGE_ALLOC
			.get()
			.ok_or("spawn: PAGE_ALLOC not ready")?
			.lock();

		let pml4 = unsafe {
			memory::create_user_page_table(&mut alloc_guard.frame_alloc, phys_offset)
				.ok_or("spawn: OOM creating PML4")?
		};

		let user_rsp = (|| {
			let mut user_mapper = unsafe { memory::create_mapper(pml4, phys_offset) };
			for seg in &image.segments {
				unsafe {
					map_segment(
						&mut user_mapper,
						&mut alloc_guard.frame_alloc,
						seg,
						phys_offset,
					)?;
				}
			}
			let ust = unsafe {
				allocate_user_stack(&mut user_mapper, &mut alloc_guard.frame_alloc, phys_offset)?
			};
			let (user_rsp, arg_block) = build_arg_block(ust, argv, envp)?;
			unsafe { write_stack_bytes(&user_mapper, phys_offset, user_rsp, &arg_block)? };
			Ok(user_rsp)
		})();
		let user_rsp = match user_rsp {
			Ok(rsp) => rsp,
			Err(error) => {
				unsafe { memory::destroy_user_page_table(pml4, &mut alloc_guard.frame_alloc) };
				return Err(error);
			}
		};
		drop(alloc_guard);

		(pml4, user_rsp)
	};
	Ok((pml4_frame, image.entry_point, user_stack_top))
}

/* Build the initial Ring 0 context used by the user entry trampoline. */
fn initial_context(pml4_frame: PhysFrame, entry: VirtAddr, stack: VirtAddr, kstack: VirtAddr) -> task::CPUContext {
	let mut ctx = task::CPUContext::default();
	ctx.rsp = kstack.as_u64();
	ctx.rip = user_entry_trampoline as u64;
	ctx.r12 = entry.as_u64(); /* user entry point, read by trampoline */
	ctx.r13 = stack.as_u64(); /* user RSP, read by trampoline */
	ctx.cr3 = pml4_frame.start_address().as_u64();
	ctx.cs = 0x08; /* kernel CS — trampoline is Ring 0 code */
	ctx.ss = 0x10;
	ctx.rflags = 0x202;

	ctx
}

/* commit_exec - Replace only the current task's private image and restart it. */
pub fn commit_exec(image: (PhysFrame, VirtAddr, VirtAddr)) -> ! {
	use x86_64::registers::control::{Cr3, Cr3Flags};
	let (root, entry, stack) = image;
	crate::terminal::release(task::scheduler::current_task_id());
	crate::net::cleanup(task::scheduler::current_task_id());
	crate::fd::close_on_exec();
	let current = task::scheduler::current_task_arc().expect("exec current task");
	let (old, ctx, pid) = {
		let mut task = current.lock();
		let new = Arc::new(task::UserAddressSpace::new(root, task.id.0, USER_STACK_TOP - USER_STACK_SIZE..USER_STACK_TOP));
		task.thread_word = 0;
		let old = task.address_space.replace(new).expect("exec user address space");
		task.ustack = Some(stack);
		task.context = initial_context(root, entry, stack, task.kstack);
		(old, &task.context as *const task::CPUContext, task.id.0)
	};
	/* The executing stack and kernel mappings remain shared. Reclaim the old
	 * image only after switching away from its page table. */
	unsafe { Cr3::write(root, Cr3Flags::empty()) };
	let old_root = Arc::try_unwrap(old).ok().expect("exec requires exclusive address space").root;
	let mut allocator = memory::PAGE_ALLOC.get().unwrap().lock();
	unsafe { memory::destroy_user_page_table(old_root, &mut allocator.frame_alloc) };
	drop(allocator);
	drop(current);
	hal::serial_println!("[EXEC] pid={} entry={:#x}", pid, entry.as_u64());
	let mut discarded = task::CPUContext::default();
	unsafe { task::context_switch::context_switch(&mut discarded, ctx) };
	unreachable!()
}

/* Fork an independent address space, preserving only explicitly selected file grants. */
pub fn fork_current(
	frame: &crate::syscall::SyscallFrame,
	shared: Option<PhysFrame>,
	grants: &[(capability::CapabilityRef, capability::Rights)],
) -> Result<u64, &'static str> {
	let parent = task::scheduler::current_task_arc().ok_or("no parent")?;
	let parent = &mut *parent.lock();
	let source = parent.address_space.as_ref().ok_or("no user image")?;
	if Arc::strong_count(source) != 1 || source.vmas.maps.lock().values().any(|vma| vma.mapping_type == memory::vma::MappingType::Shared) {
		return Err("shared mappings not supported by fork");
	}
	let mut allocator = memory::PAGE_ALLOC.get().unwrap().lock();
	let root = unsafe {
		memory::clone_user_page_table(source.root, shared, &mut allocator.frame_alloc)
	}.ok_or("fork OOM")?;
	drop(allocator);
	let Some(kstack) = memory::kstack::alloc_kernel_stack(PROCESS_KSTACK_SIZE) else {
		let mut allocator = memory::PAGE_ALLOC.get().unwrap().lock();
		unsafe { memory::destroy_user_page_table(root, &mut allocator.frame_alloc) };
		return Err("fork kernel stack OOM");
	};
	let mut child = task::TaskCB::new("user_proc", crate::syscall::fork_return, kstack, parent.sched_class);
	let space = task::UserAddressSpace::new(root, child.id.0, source.stack(parent.id.0).expect("fork user stack"));
	*space.vmas.maps.lock() = source.vmas.maps.lock().clone();
	child.address_space = Some(Arc::new(space));
	child.parent_id = parent.id.0;
	child.virtual_runtime = parent.virtual_runtime;
	child.ustack = parent.ustack;
	child.context.cr3 = root.start_address().as_u64();
	child.context.rsp = kstack.as_u64() - core::mem::size_of_val(frame) as u64;
	unsafe { core::ptr::copy_nonoverlapping(frame.as_ptr(), child.context.rsp as *mut u64, frame.len()) };
	unsafe { core::arch::asm!("fxsave64 [{}]", in(reg) &mut child.context.fx, options(nostack)) };
	*child.cspace.lock() = parent.cspace.lock().fork_empty();
	for &(reference, rights) in grants {
		if let Err(error) = crate::fd::inherit_fork_file(parent, &child, reference, rights) {
			reclaim_process(&mut child);
			return Err(error);
		}
	}
	let pid = child.id.0;
	parent.children.push(pid);
	hal::serial_println!("[FORK] parent={} child={}", parent.id.0, pid);
	task::scheduler::enqueue_task(Arc::new(Mutex::new(child)));
	Ok(pid)
}

/* Start a local task sharing the parent's user image, with its own stack and grants. */
pub fn clone_current(entry: VirtAddr, arg: u64, stack: core::ops::Range<u64>, grants: &[(capability::CapabilityRef, capability::Rights)]) -> Result<u64, &'static str> {
	let parent = task::scheduler::current_task_arc().ok_or("no parent")?;
	let parent = &mut *parent.lock();
	let space = parent.address_space.as_ref().ok_or("no user image")?;
	/* Demand-paged mappings and mutable VMAs cannot yet be shared safely. */
	if space.vmas.count() != 0 { return Err("clone requires a stable user image"); }
	let kstack = memory::kstack::alloc_kernel_stack(PROCESS_KSTACK_SIZE).ok_or("clone kernel stack OOM")?;
	let mut child = task::TaskCB::new("user_thread", user_entry_trampoline, kstack, parent.sched_class);
	let pid = child.id.0;
	child.address_space = Some(space.clone());
	child.parent_id = parent.id.0;
	child.virtual_runtime = parent.virtual_runtime;
	let rsp = VirtAddr::new(stack.end - 8);
	child.ustack = Some(rsp);
	child.context = initial_context(space.root, entry, rsp, kstack);
	child.context.r14 = arg;
	*child.cspace.lock() = parent.cspace.lock().fork_empty();
	if !space.register_stack(pid, stack) {
		reclaim_process(&mut child);
		return Err("clone stack overlaps a live task");
	}
	for &(reference, rights) in grants {
		if let Err(error) = crate::fd::inherit_fork_file(parent, &child, reference, rights) {
			reclaim_process(&mut child);
			return Err(error);
		}
	}
	let mapper = unsafe { memory::create_mapper(space.root, memory::hhdm_offset()) };
	if let Err(error) = unsafe { write_stack_bytes(&mapper, memory::hhdm_offset(), rsp, &[0; 8]) } {
		reclaim_process(&mut child);
		return Err(error);
	}
	parent.children.push(pid);
	hal::serial_println!("[CLONE] parent={} child={} cr3={:#x}", parent.id.0, pid, space.root.start_address().as_u64());
	task::scheduler::enqueue_task(Arc::new(Mutex::new(child)));
	Ok(pid)
}

pub fn spawn_inode(
	inode: Arc<dyn vfs::INode>,
	path: &str,
	parent_id: u64,
	argv: &[&str],
	envp: &[&str],
	streams: &[Option<(Arc<crate::fd::OpenFile>, capability::CapabilityRecord)>; 3],
	files: &[crate::fd::InheritedFile],
	fds: &[crate::fd::InheritedFd],
) -> Result<Spawned, &'static str> {
	if path == "/usr/bin/rsh" && STARTING.lock().is_some() {
		return Err("shell launch pending");
	}
	let (pml4_frame, entry, user_stack_top) = prepare_image(inode, argv, envp)?;
	let Some(kstack) = memory::kstack::alloc_kernel_stack(PROCESS_KSTACK_SIZE) else {
		let mut allocator = memory::PAGE_ALLOC.get().unwrap().lock();
		unsafe { memory::destroy_user_page_table(pml4_frame, &mut allocator.frame_alloc) };
		return Err("spawn: OOM kernel stack");
	};

	/* 7. Build CPUContext — trampoline runs in Ring 0, then iretq to Ring 3 */
	let ctx = initial_context(pml4_frame, entry, user_stack_top, kstack);

	/* 8. Allocate task ID and build TaskCB */
	let child_id_val = task::TaskId::new();
	let child_id = child_id_val.0;

	let mut tcb = task::TaskCB {
		id: child_id_val,
		state: task::TaskState::Ready,
		sched_class: task::SchedClass::Fair(120),
		context: ctx,
		kstack,
		ustack: Some(user_stack_top),
		name: "user_proc",
		parent_id,
		exit_status: None,
		pending_signal: None,
		thread_word: 0,
		address_space: Some(Arc::new(task::UserAddressSpace::new(pml4_frame, child_id, USER_STACK_TOP - USER_STACK_SIZE..USER_STACK_TOP))),
		children: alloc::vec::Vec::new(),
		waiting_for_child: false,
		cspace: alloc::sync::Arc::new(spin::Mutex::new(capability::cspace::CapabilitySpace::new())),
		virtual_runtime: 0,
		inherited_priority: None,
		blocked_on: None,
		direct_msg_ptr: core::sync::atomic::AtomicUsize::new(0),
		direct_msg_valid: core::sync::atomic::AtomicBool::new(false),
	};

	/* 9. Initialise stdio fds — must come before any capability grants
	 * so that stdin/stdout/stderr occupy the well-known slots 0/1/2
	 * in the task's C-space. This ensures ulib's hard-coded
	 * STDIN_CAP and STDOUT_CAP resolve correctly. */
	crate::fd::init_stdio(child_id, &tcb.cspace);

	let mut fd_tokens = Vec::new();
	let setup = (|| {
		crate::fd::inherit_stdio(&tcb, streams)?;
		fd_tokens = crate::fd::inherit_fds(&tcb, fds)?;
		/* Only kernel-launched init receives mount authority and delegable ports. */
		use capability::Rights;
		use fs::ext4::ipc::{EXT4_REPLY_BASE, EXT4_REQ_PORT};
		let init = parent_id == 0 && path == "/system/services/init";
		let mut rights = Rights::LOOKUP;
		let mut volumes = [None, None];
		let mut node = vfs::lookup_path("/").ok_or("no root")?;
		if init {
			tcb.name = "init";
			rights =
				rights | Rights::NETWORK | Rights::SET_TIME | Rights::PLATFORM_ADMIN | Rights::WAIT | Rights::SPAWN | Rights::CONTROL | Rights::PIPE | Rights::SIGNAL;
		} else if path == "/system/services/session" {
			/* Session slot 3 must never confer global lookup, even transiently. */
			let home = files.iter().find(|f| f.slot == 8).ok_or("missing session home")?;
			if !home.rights.contains(Rights::LOOKUP)
				|| home.file.inode.metadata() != vfs::FileType::Directory {
				return Err("invalid session home");
			}
			node = home.file.inode.clone();
		} else if path == "/usr/bin/rsh" {
			rights = rights | Rights::WAIT | Rights::POWER | Rights::PIPE | Rights::SIGNAL;
		} else if path == "/system/services/ext4d" {
			grant_bootstrap_ipc(&mut tcb, EXT4_REQ_PORT, Rights::RECV)?;
			grant_bootstrap_ipc(&mut tcb, EXT4_REPLY_BASE, Rights::SEND)?;
			/* Pin only the requested partition, read-only, in slot 5. */
			let dev = fs::lookup_block_device(argv.get(1).ok_or("missing ext4 device")?)
				.ok_or("unknown ext4 device")?;
			volumes[0] = Some(dev.clone());
			volumes[1] = argv.get(2).and_then(|path| fs::lookup_block_device(path));
			node = Arc::new(fs::BlockDevINode(dev));
			rights = Rights::READ | Rights::SEEK;
		} else if path == "/system/services/policyd" {
			node = vfs::lookup_path("/etc/serix/policy.toml").ok_or("missing policy")?;
			rights = Rights::READ;
			grant_bootstrap_ipc(&mut tcb, 0x5000, Rights::RECV)?;
			grant_bootstrap_ipc(&mut tcb, 0x5001, Rights::SEND)?;
		}
		crate::fd::grant_inode(&tcb, node, rights)?;
		if volumes[0].is_some() {
			if let Some(dev) = &volumes[1] {
				crate::fd::grant_inode(
					&tcb,
					Arc::new(fs::BlockDevINode(dev.clone())),
					Rights::READ | Rights::WRITE | Rights::SEEK,
				)?;
			}
		}
		if init {
			for port in [EXT4_REQ_PORT, EXT4_REPLY_BASE, 0x5000, 0x5001] {
				grant_bootstrap_ipc(&mut tcb, port, Rights::SEND | Rights::RECV)?;
			}
		}
		crate::fd::inherit_files(&tcb, files)?;
		if volumes[0].is_some() {
			*fs::ext4::DEVICES.lock() = volumes;
		}
		Ok(())
	})();
	if let Err(error) = setup {
		reclaim_process(&mut tcb);
		return Err(error);
	}

	/* 11. Register child in parent's children list */
	if parent_id != 0 {
		if let Some(parent_arc) = task::scheduler::find_task_by_id(parent_id) {
			let mut parent = parent_arc.lock();
			tcb.virtual_runtime = parent.virtual_runtime;
			parent.children.push(child_id);
		}
	}

	/* 12. Enqueue */
	let child = Arc::new(Mutex::new(tcb));
	if path == "/usr/bin/rsh" {
		*STARTING.lock() = Some(child);
	} else {
		task::scheduler::enqueue_task(child);
	}

	hal::serial_println!(
		"[SPAWN] pid={} entry={:#x} cr3={:#x}",
		child_id,
		entry.as_u64(),
		pml4_frame.start_address().as_u64()
	);

	Ok(Spawned {
		pid: child_id,
		fd_tokens,
	})
}

/* grant_bootstrap_ipc - Derive a service's initial IPC authority from the
 * boot task's root capability. This is a controlled kernel bootstrap action,
 * not a raw-ID authorization path. */
fn grant_bootstrap_ipc(
	child: &mut task::TaskCB,
	port_id: u64,
	rights: capability::Rights,
) -> Result<(), &'static str> {
	let boot = task::scheduler::current_task_arc().ok_or("bootstrap: no boot task")?;
	let source = {
		let cspace = boot.lock().cspace.clone();
		let cspace = cspace.lock();
		let store = capability::global_cap_store().lock();
		cspace.iter().find_map(|(_, id, _)| {
			let record = store.lookup(id)?;
			match record.cap_type {
				capability::CapabilityType::IpcPort { port_id: id, .. } if id == port_id => {
					Some(record)
				}
				_ => None,
			}
		})
	}
	.ok_or("bootstrap: IPC root capability missing")?;
	let child_record = capability::global_cap_store()
		.lock()
		.delegate_checked(source.id, rights, 0, apic::timer::ticks())
		.map_err(|_| "bootstrap: unable to delegate IPC capability")?;
	child
		.cspace
		.lock()
		.insert_with_generation(child_record.id, false, 1)
		.ok_or("bootstrap: C-space full")?;
	Ok(())
}
