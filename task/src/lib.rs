/*
 * lib.rs - Task Scheduling and Management
 *
 * Implements cooperative multitasking with async/await support.
 * Provides task control blocks, scheduling, context switching, and an async executor.
 */

#![no_std]

extern crate alloc;
pub mod async_task;
pub mod context_switch;
pub mod executor;
pub mod scheduler;
pub mod waker;
pub mod wfq;
pub mod yield_now;

use crate::async_task::AsyncTask;
use crate::context_switch::context_switch;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use core::task::{Context, Poll};
pub use scheduler::{
	current_task_arc, lock_register, lock_unregister, wake_task, acquire_lock_with_pi,
	release_lock_with_pi, lock_find_holder, inject_direct_message, consume_direct_message,
};
pub use memory::vma::VmaManager;
use spin::{Mutex, Once};
use x86_64::VirtAddr;
use x86_64::structures::paging::PhysFrame;
/*
 * MAX_CPUS - Number of per-CPU scheduling slots
 *
 * Matches PER_CPU_RUN_QUEUES in scheduler.rs. The kernel supports up to
 * 16 online CPUs, and both tables are indexed by the same CPU id.
 */
pub const MAX_CPUS: usize = 16;

/*
 * CURRENT_TASKS - Per-CPU task ID of the task running on that CPU
 *
 * 0 means no task is running (idle / early boot).
 *
 * This has to be per-CPU: with four CPUs running four different tasks a
 * single global value is overwritten by whichever CPU scheduled last, and
 * every lookup that resolves authority by task (fd table, capability
 * space, parent/child bookkeeping) then acts on another task.
 *
 * Written by pick_next_task()/take_current() for the local CPU only, and
 * read with Acquire ordering by current_task_id().
 */
pub static CURRENT_TASKS: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];

pub static USER_FAULT_HOOK: Once<fn(i32) -> !> = Once::new();
pub static SWITCH_HOOK: Once<fn(VirtAddr)> = Once::new();

/* register_switch_hook - Set callback invoked before every context switch
 *
 * The kernel uses this to update TSS.RSP0 and PER_CPU_DATA.kernel_stack
 * so that syscall/interrupt entry always uses the correct kernel stack.
 * Must be registered before any user tasks are scheduled.
 */
pub fn register_switch_hook(f: fn(VirtAddr)) {
	SWITCH_HOOK.call_once(|| f);
}
/*
 * struct Executor - Round-robin async task executor
 * @tasks: Queue of pending tasks
 * @current_task_index: Index of currently executing task
 */
pub struct Executor {
	tasks: VecDeque<AsyncTask>,
	current_task_index: usize,
}

impl Executor {
	/*
	 * new - Create a new empty executor
	 *
	 * Return: New Executor instance
	 */
	pub fn new() -> Self {
		Executor {
			tasks: VecDeque::new(),
			current_task_index: 0,
		}
	}

	/*
	 * spawn - Add a new task to the executor
	 * @task: Task to add to the run queue
	 */
	pub fn spawn(&mut self, task: AsyncTask) {
		self.tasks.push_back(task);
	}

	/*
	 * poll_all - Poll all tasks once
	 *
	 * Makes one pass through all pending tasks, removing completed ones.
	 */
	pub fn poll_all(&mut self) {
		let waker = crate::waker::dummy_waker();
		let mut ctx = Context::from_waker(&waker);
		let len = self.tasks.len();

		for _ in 0..len {
			if let Some(mut task) = self.tasks.pop_front() {
				match task.poll(&mut ctx) {
					Poll::Ready(()) => {
						// Task finished, drop it
					}
					Poll::Pending => self.tasks.push_back(task),
				}
			}
		}
	}

	/*
	 * task_yield - Yield to next task
	 *
	 * Advances the task index without polling.
	 */
	pub fn task_yield(&mut self) {
		if !self.tasks.is_empty() {
			self.current_task_index = (self.current_task_index + 1) % self.tasks.len();
		}
	}
}

/*
 * struct TaskId - Unique task identifier
 */
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskId(pub u64);

impl TaskId {
	/*
	 * new - Generate unique task ID
	 *
	 * Return: New unique TaskId
	 */
	pub fn new() -> Self {
		static NEXT_ID: AtomicU64 = AtomicU64::new(1);
		TaskId(NEXT_ID.fetch_add(1, Ordering::Relaxed))
	}

	/*
	 * as_u64 - Get task ID as u64
	 *
	 * Return: Numeric task ID
	 */
	pub fn as_u64(self) -> u64 {
		self.0
	}
}

/*
 * enum TaskState - Task execution states
 * @Ready:      Task is runnable, waiting for CPU time
 * @Running:    Task is currently executing on CPU
 * @Blocked:    Task is waiting for an event
 * @Sleeping:   Task is sleeping for a fixed duration
 * @Zombie:     Task has exited but resources not yet reaped
 * @Terminated: Task has fully cleaned up (resources freed)
 */
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskState {
	Ready,
	Running,
	Blocked,
	Sleeping,
	Zombie,
	Terminated,
}

/*
 * enum SchedClass - Scheduling class
 */
#[derive(Debug, Copy, Clone)]
pub enum SchedClass {
	Realtime(u8), // 0-99 RT FIFO
	Fair(u8),     // 100-139 CFS
	Batch,        // 140 Batch
	Iso,          // Isochronous
}

impl Default for SchedClass {
	fn default() -> Self {
		SchedClass::Fair(120) // Default normal priority
	}
}

/*
 * struct FxSaveArea - One task's x87/SSE state, in FXSAVE format
 *
 * The layout is the 512-byte region FXSAVE writes when CR4.OSFXSR is set:
 * x87 control/status/tag words and the eight 80-bit registers first, then
 * MXCSR and the sixteen XMM registers. It is 16-byte aligned because FXSAVE
 * and FXRSTOR raise #GP for a misaligned memory operand.
 *
 * A fresh task must not start from a zeroed image: an x87 control word of
 * zero leaves every floating-point exception unmasked, and MXCSR of zero
 * does the same for SIMD exceptions, so the first SSE instruction with a
 * denormal or an invalid operand would fault. `new` writes the architectural
 * defaults instead (FCW 0x037F, MXCSR 0x1F80).
 */
#[repr(C, align(16))]
#[derive(Clone, Copy)]
pub struct FxSaveArea {
	pub bytes: [u8; 512],
}

impl FxSaveArea {
	/*
	 * new - Build the architectural default FPU/SSE image
	 */
	pub const fn new() -> Self {
		let mut bytes = [0u8; 512];
		/* FCW at offset 0: round-to-nearest, all x87 exceptions masked. */
		bytes[0] = 0x7F;
		bytes[1] = 0x03;
		/* MXCSR at offset 24: all SIMD exceptions masked, round-to-nearest. */
		bytes[24] = 0x80;
		bytes[25] = 0x1F;
		/* MXCSR_MASK at offset 28: every MXCSR bit is implemented. */
		bytes[28] = 0xFF;
		bytes[29] = 0xFF;
		Self { bytes }
	}
}

impl Default for FxSaveArea {
	fn default() -> Self {
		Self::new()
	}
}

/*
 * Debug - Name the area without dumping 512 bytes into every log line
 */
impl core::fmt::Debug for FxSaveArea {
	fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
		f.write_str("FxSaveArea(512)")
	}
}

/*
 * struct CPUContext - CPU context for task switching
 *
 * Callee-saved registers (SYS-V ABI): rsp, rbp, rbx, r12-r15
 * Execution context: rip, rflags
 * Segments: cs, ss, fs, gs, ds, es
 * MSRs/CR: fs_base, gs_base, cr3
 * Extended state: fx (FXSAVE image of the x87/SSE state)
 *
 * IPC register-mediated transfer (sender → receiver):
 *   ipc_msg_ptr: non-zero = sender passed IPC msg, ptr → msg.data
 *   ipc_msg_valid: true = ipc_msg_ptr is valid (set during context switch)
 *
 * Context switch loads these into rbx/r12/r13 (arg1/arg2/arg3 registers)
 * so the receiver sees IPC data in SysV calling convention registers.
 *
 * The field offsets are hand-written in context_switch.rs, so the layout is
 * asserted below rather than assumed.
 */
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct CPUContext {
	// Callee-saved registers (SYS-V ABI)
	pub rsp: u64,
	pub rbp: u64,
	pub rbx: u64,
	pub r12: u64,
	pub r13: u64,
	pub r14: u64,
	pub r15: u64,

	// Execution context
	pub rip: u64,
	pub rflags: u64,

	// Segment selectors
	pub cs: u64,
	pub ss: u64,

	// Optional: FS/GS base MSRs, CR3 for paging
	pub fs: u64,
	pub gs: u64,
	pub ds: u64,
	pub es: u64,
	pub fs_base: u64,
	pub gs_base: u64,
	pub cr3: u64,

	/* IPC register-mediated transfer fields.
	 * Set by context_switch() when the sender has a direct_msg_pending
	 * flag. Loaded into rbx/r12/r13 before restoring normal registers. */
	pub ipc_msg_ptr: u64,
	pub ipc_msg_valid: bool,

	/* FPU/SSE state, saved and restored on every context switch. */
	pub fx: FxSaveArea,
}

/*
 * The assembly in context_switch.rs addresses these fields by literal
 * offset. Fail the build if a field moves instead of corrupting a task's
 * floating-point state at runtime.
 */
const _: () = {
	assert!(core::mem::offset_of!(CPUContext, cr3) == 136);
	assert!(core::mem::offset_of!(CPUContext, fx) == 160);
	assert!(core::mem::align_of::<CPUContext>() == 16);
};

impl Default for CPUContext {
	fn default() -> Self {
		Self {
			rsp: 0,
			rbp: 0,
			rbx: 0,
			r12: 0,
			r13: 0,
			r14: 0,
			r15: 0,
			rip: 0,
			rflags: 0x202, // Interrupt flag set and Reserved bit
			cs: 0x8,       // Typical kernel code segment selector
			fs: 0,
			gs: 0,
			ss: 0x10, // Typical kernel stack segment selector
			ds: 0,
			es: 0,
			fs_base: 0,
			gs_base: 0,
			cr3: 0,
			ipc_msg_ptr: 0,
			ipc_msg_valid: false,
			fx: FxSaveArea::new(),
		}
	}
}

/* One user address space can have several local scheduler tasks. Each task
 * owns its kernel stack and capability namespace independently. */
pub struct UserAddressSpace {
	pub root: PhysFrame,
	pub vmas: VmaManager,
	stacks: Mutex<BTreeMap<u64, core::ops::Range<u64>>>,
}

impl UserAddressSpace {
	pub fn new(root: PhysFrame, tid: u64, stack: core::ops::Range<u64>) -> Self {
		let mut stacks = BTreeMap::new();
		stacks.insert(tid, stack);
		Self { root, vmas: VmaManager::new(), stacks: Mutex::new(stacks) }
	}

	pub fn stack(&self, tid: u64) -> Option<core::ops::Range<u64>> {
		self.stacks.lock().get(&tid).cloned()
	}

	pub fn register_stack(&self, tid: u64, range: core::ops::Range<u64>) -> bool {
		let mut stacks = self.stacks.lock();
		if stacks.values().any(|stack| range.start < stack.end && stack.start < range.end) {
			return false;
		}
		stacks.insert(tid, range);
		true
	}

	pub fn unregister_stack(&self, tid: u64) {
		self.stacks.lock().remove(&tid);
	}
}

/*
 * struct TaskCB - Task Control Block
 * @id: Unique task identifier
 * @state: Current task state
 * @sched_class: Scheduling class/priority
 * @context: Saved CPU context
 * @kstack: Kernel stack pointer
 * @ustack: Optional user stack pointer
 * @name: Task name (static string)
 * @parent_id: ID of creating task (0 = kernel/boot task)
 * @exit_status: Exit code set by SYS_EXIT; None while alive
 * @address_space: Reference-counted user address space (None for kernel tasks)
 * @children: Task IDs of spawned child processes
 * @waiting_for_child: True when task is blocked in SYS_WAIT4
 * @cspace: Per-task capability space (slot → CapabilityId + generation)
 */
pub struct TaskCB {
	pub id: TaskId,
	pub state: TaskState,
	pub sched_class: SchedClass,
	pub context: CPUContext,
	pub kstack: VirtAddr,
	pub ustack: Option<VirtAddr>,
	pub name: &'static str,
	pub parent_id: u64,
	pub exit_status: Option<i32>,
	pub pending_signal: Option<u8>,
	pub thread_word: u64,
	pub address_space: Option<Arc<UserAddressSpace>>,
	pub children: Vec<u64>,
	pub waiting_for_child: bool,
	pub cspace: Arc<spin::Mutex<capability::cspace::CapabilitySpace>>,
	/* virtual_runtime: Accumulated virtual CPU time (ns) for WFQ */
	pub virtual_runtime: u64,
	/* inherited_priority: Temporarily boosted priority from priority inheritance */
	pub inherited_priority: Option<u8>,
	/* blocked_on: Task we're blocked on (for priority inheritance) */
	pub blocked_on: Option<Arc<Mutex<TaskCB>>>,
	/* direct_msg_ptr: Atomic raw pointer to an Arc<Message> for lock-free IPC fastpath.
	 * 0 means no message pending. Non-zero = cast to *const ipc_types::Message.
	 * Stored via forget(Arc) to keep the message alive without any lock. */
	pub direct_msg_ptr: AtomicUsize,
	/* direct_msg_valid: Atomic flag — set when direct_msg_ptr is non-zero.
	 * Read with Acquire, written with Release. */
	pub direct_msg_valid: AtomicBool,
}

/*
 * task_trampoline - Trampoline function called via context switch
 * @entry_point: Function to execute
 *
 * Wrapper that calls the task entry point and halts on return.
 */
extern "C" fn task_trampoline(entry_point: extern "C" fn() -> !) -> ! {
	entry_point();
	loop {
		x86_64::instructions::hlt();
	}
}

impl TaskCB {
	/*
	 * new - Create new kernel task
	 * @name: Task name
	 * @entry_point: Entry point function
	 * @stack: Stack top address
	 * @sched_class: Scheduling class
	 *
	 * Return: New TaskCB instance
	 */
	pub fn new(
		name: &'static str,
		entry_point: unsafe extern "C" fn() -> !,
		stack: VirtAddr,
		sched_class: SchedClass,
	) -> Self {
		let mut context = CPUContext::default();
		// Align the stack pointer down to 16-byte boundary (required ABI)
		let rsp = stack.as_u64() & !0xF;

		// Setup context registers
		context.rsp = rsp;
		context.rbp = 0;
		context.rip = entry_point as u64; // Jump directly to entry point
		context.rflags = 0x202; // IF=1, reserved bit set
		context.cs = 0x8; // Kernel code segment
		context.ss = 0x10; // Kernel stack segment
		context.ds = 0x10; // Kernel data segment
		context.es = 0x10; // Kernel data segment
		context.fs = 0;
		context.gs = 0;

		context.cr3 = memory::kernel_root().start_address().as_u64();

		Self {
			id: TaskId::new(),
			state: TaskState::Ready,
			sched_class,
			context,
			kstack: stack,
			ustack: None,
			name,
			parent_id: 0,
			exit_status: None,
			pending_signal: None,
			thread_word: 0,
			address_space: None,
			children: Vec::new(),
			waiting_for_child: false,
			cspace: Arc::new(spin::Mutex::new(capability::cspace::CapabilitySpace::new())),
			virtual_runtime: 0,
			inherited_priority: None,
			blocked_on: None,
			direct_msg_ptr: AtomicUsize::new(0),
			direct_msg_valid: AtomicBool::new(false),
		}
	}

	/*
	 * running_task - Create a placeholder for the currently running task
	 *
	 * Return: TaskCB for the current kernel main task
	 */
	pub fn running_task() -> Self {
		Self {
			id: TaskId::new(),
			state: TaskState::Running,
			sched_class: SchedClass::default(),
			context: CPUContext::default(),
			kstack: VirtAddr::zero(),
			ustack: None,
			name: "kernel_main",
			parent_id: 0,
			exit_status: None,
			pending_signal: None,
			thread_word: 0,
			address_space: None,
			children: Vec::new(),
			waiting_for_child: false,
			cspace: Arc::new(spin::Mutex::new(capability::cspace::CapabilitySpace::new())),
			virtual_runtime: 0,
			inherited_priority: None,
			blocked_on: None,
			direct_msg_ptr: AtomicUsize::new(0),
			direct_msg_valid: AtomicBool::new(false),
		}
	}

	/*
	 * set_state - Set the task state
	 * @state: New state
	 */
	pub fn set_state(&mut self, state: TaskState) {
		self.state = state;
	}

	/*
	 * priority - Get task priority
	 *
	 * Return: Numeric priority (lower is higher priority)
	 */
	pub fn priority(&self) -> u8 {
		match self.sched_class {
			SchedClass::Realtime(p) => p,
			SchedClass::Fair(p) => p,
			SchedClass::Batch => 140,
			SchedClass::Iso => 50,
		}
	}

	/*
	 * is_runable - Check if task can be selected for execution
	 *
	 * Return: true if task is in Ready state
	 *
	 * Only Ready tasks may be dequeued and switched to by the scheduler.
	 * Running, Blocked, Sleeping, and Zombie tasks are not eligible.
	 */
	pub fn is_runable(&self) -> bool {
		self.state == TaskState::Ready
	}
}

/*
 * struct TaskBuilder - Task creation parameters
 * @name: Task name
 * @sched_class: Scheduling class
 * @stack_size: Stack size in bytes
 */
pub struct TaskBuilder {
	name: &'static str,
	sched_class: SchedClass,
	stack_size: usize,
}

impl TaskBuilder {
	/*
	 * new - Create a new task builder
	 * @name: Task name
	 *
	 * Return: New TaskBuilder with default parameters
	 */
	pub fn new(name: &'static str) -> Self {
		Self {
			name,
			sched_class: SchedClass::default(),
			stack_size: 8192,
		}
	}

	/*
	 * sched_class - Set scheduling class
	 * @sched_class: Scheduling class
	 *
	 * Return: Self for method chaining
	 */
	pub fn sched_class(mut self, sched_class: SchedClass) -> Self {
		self.sched_class = sched_class;
		self
	}

	/*
	 * stack_size - Set stack size
	 * @size: Stack size in bytes
	 *
	 * Return: Self for method chaining
	 */
	pub fn stack_size(mut self, size: usize) -> Self {
		self.stack_size = size;
		self
	}

	/*
	 * build_kernel_task - Build a kernel task
	 * @entry_point: Task entry point
	 *
	 * Return: TaskCB for the new task
	 */
	pub fn build_kernel_task(self, entry_point: unsafe extern "C" fn() -> !) -> TaskCB {
		// TODO: Allocate stack memory properly
		let stack_base = VirtAddr::new(0xFFFF_FF80_0000_0000);
		let stack_top = stack_base + self.stack_size as u64;

		TaskCB::new(self.name, entry_point, stack_top, self.sched_class)
	}
}

/*
 * struct Scheduler - Performs actual context switching and task management
 * @tasks: List of all tasks
 * @current: Index of currently running task
 */
pub struct Scheduler {
	tasks: Vec<TaskCB>,
	current: usize,
}

// Global scheduler instance
static GLOBAL_SCHEDULER: spin::Once<spin::Mutex<Scheduler>> = spin::Once::new();

impl Scheduler {
	/*
	 * new - Create a new scheduler
	 *
	 * Return: New Scheduler instance
	 */
	pub fn new() -> Self {
		Self {
			tasks: Vec::new(),
			current: 0,
		}
	}

	/*
	 * init_global - Initialize the global scheduler
	 */
	pub fn init_global() {
		GLOBAL_SCHEDULER.call_once(|| spin::Mutex::new(Scheduler::new()));
	}

	/*
	 * global - Get reference to global scheduler
	 *
	 * Return: Reference to global scheduler
	 */
	pub fn global() -> &'static spin::Mutex<Scheduler> {
		GLOBAL_SCHEDULER.get().expect("Scheduler not initialized")
	}

	/*
	 * start - Start the scheduler
	 *
	 * Must be called without holding the lock. Does not return.
	 */
	pub unsafe fn start() -> ! {
		let mut scheduler = Self::global().lock();

		if scheduler.tasks.is_empty() {
			panic!("No tasks available to schedule");
		}

		// Do the first context switch to start task execution
		let current_idx = scheduler.current;
		let next_idx = (current_idx + 1) % scheduler.tasks.len();

		scheduler.tasks[current_idx].state = TaskState::Ready;
		scheduler.tasks[next_idx].state = TaskState::Running;
		scheduler.current = next_idx;

		// Get raw pointers
		let old_ctx = &mut scheduler.tasks[current_idx].context as *mut CPUContext;
		let new_ctx = &scheduler.tasks[next_idx].context as *const CPUContext;

		// Drop the lock before context switch
		drop(scheduler);

		// Context switch - will return when task yields
		context_switch::context_switch(old_ctx, new_ctx);

		// Should never reach here since tasks never yield back to kernel_boot task
		panic!("Returned to kernel boot task");
	}

	/*
	 * add_task - Add a task to the scheduler
	 * @task: Task to add
	 */
	pub fn add_task(&mut self, task: TaskCB) {
		self.tasks.push(task);
	}

	/*
	 * task_count - Get number of tasks
	 *
	 * Return: Number of tasks in scheduler
	 */
	pub fn task_count(&self) -> usize {
		self.tasks.len()
	}

	/*
	 * next_ready_task - Find next ready task
	 *
	 * Return: Index of next ready task, or None if none available
	 */
	fn next_ready_task(&mut self) -> Option<usize> {
		let count = self.tasks.len();
		for i in 1..=count {
			let idx = (self.current + i) % count;
			if self.tasks[idx].state == TaskState::Ready {
				return Some(idx);
			}
		}
		None
	}

	/*
	 * pick_next - Pick next task to run
	 *
	 * Return: Index of next task, or None if none available
	 */
	pub fn pick_next(&mut self) -> Option<usize> {
		// If current task is Running, mark it Ready so it can be picked again
		if self.tasks[self.current].state == TaskState::Running {
			self.tasks[self.current].state = TaskState::Ready;
		}

		if let Some(next_idx) = self.next_ready_task() {
			self.tasks[next_idx].state = TaskState::Running;
			Some(next_idx)
		} else {
			None
		}
	}
}

/*
   schedule - Preempt the current task and switch to the next runnable tak

   Called from the timer interrupt handler every TIME_SLICE_TICKS ticks

   Flow:
	   1. Ask scheduler to re-enqueue current task and pick next
	   2. If no next task, return early (only one task, continues running)
	   3. Extract raw pointers to both tasks' CPUContext
	   4. Keep both Arcs alive on the stack so heap addresses stay valid
	   5. Call context_switch - execution resumes here when task is rescheduled

   Safety:
	   - Must be called with interrupts disable (timer IRQ context)
	   - Single-CPU only: no concurrent RunQueue access possible
	   - Arc guarantees TaskCB heap stability; raw pointers remain valid
		 across the switch because no reallocation occurs between extraction
		 and use, and no other CPU can touch the queue
*/
pub fn schedule() {
	use crate::scheduler::{current_cpu_id, global_or_none, pick_next_task, reschedule_current};
	use alloc::sync::Arc;
	use spin::Mutex;

	let cpu_id = current_cpu_id();
	let rq_ref = match global_or_none(cpu_id) {
		Some(r) => r,
		None => return,
	};

	// Grab the old (current) task BEFORE re-enqueuing it
	let old_arc: Option<Arc<Mutex<TaskCB>>> = rq_ref.lock().current.clone();

	// Round-robin: re-enqueue current at tail, dequeue next from front
	reschedule_current();
	let new_arc = match pick_next_task() {
		Some(t) => t,
		None => return,
	};

	// If pick_next gave us back the same task, no switch needed
	if let Some(ref old) = old_arc {
		if Arc::ptr_eq(old, &new_arc) {
			return;
		}
	}

	// Extract raw pointers to CPUContext.
	// NOTE: Explicit guard scope + drop required — edition 2024 may extend
	// MutexGuard temporaries past the statement in match arms.
	let old_ctx_ptr: *mut CPUContext = match old_arc {
		Some(ref arc) => {
			let guard = arc.lock();
			let ptr = &guard.context as *const CPUContext as *mut CPUContext;
			drop(guard);
			ptr
		}
		None => return,
	};

	let new_ctx_ptr: *const CPUContext = {
		let guard = new_arc.lock();
		/* Update kernel stack pointers before switching to the new task */
		if let Some(hook) = SWITCH_HOOK.get() {
			let kstack = guard.kstack;
			if kstack.as_u64() != 0 {
				hook(kstack);
			}
		}
		let ptr = &guard.context as *const CPUContext;
		drop(guard);
		ptr
	};

	unsafe {
		context_switch(old_ctx_ptr, new_ctx_ptr);
	}

	// Execution resumes here when this task is next scheduled.
}

/*
 * task_yield - Public API for tasks to yield CPU
 */
pub fn task_yield() {
	x86_64::instructions::interrupts::without_interrupts(|| {
		schedule();
	});
}

/*
 * block_current_and_switch - Block the current task and switch to next
 *
 * Removes the current task from the RunQueue (without re-enqueuing),
 * sets its state to Blocked, picks the next runnable task, and performs
 * a context switch. The caller must have already placed the task Arc
 * on a wait queue so it can be woken later.
 *
 * Must be called with interrupts disabled.
 *
 * Safety: Single-CPU only. If no next task is available, puts the task
 *         back as current and returns without switching.
 */
pub fn block_current_and_switch() {
	use crate::scheduler::{pick_next_task, take_current};

	/* Remove current task from RunQueue without re-enqueuing */
	let old_arc = match take_current() {
		Some(t) => t,
		None => return,
	};

	/* Mark task as blocked */
	old_arc.lock().set_state(TaskState::Blocked);

	/* Pick next runnable task */
	let new_arc = match pick_next_task() {
		Some(t) => t,
		None => {
			/* No other task — put ourselves back as current. take_current()
			 * cleared this CPU's current-task id, so restore it. */
			let cpu_id = crate::scheduler::current_cpu_id();
			let task_id = old_arc.lock().id.0;
			crate::scheduler::get_per_cpu_run_queue(cpu_id).lock().current = Some(old_arc);
			crate::scheduler::set_current_task_id(task_id);
			return;
		}
	};

	/* Extract raw CPUContext pointers (same pattern as schedule()) */
	let old_ctx_ptr: *mut CPUContext = {
		let guard = old_arc.lock();
		let ptr = &guard.context as *const CPUContext as *mut CPUContext;
		drop(guard);
		ptr
	};

	let new_ctx_ptr: *const CPUContext = {
		let guard = new_arc.lock();
		if let Some(hook) = SWITCH_HOOK.get() {
			let kstack = guard.kstack;
			if kstack.as_u64() != 0 {
				hook(kstack);
			}
		}
		let ptr = &guard.context as *const CPUContext;
		drop(guard);
		ptr
	};

	unsafe {
		context_switch(old_ctx_ptr, new_ctx_ptr);
	}

	/* Execution resumes here when the task is woken and rescheduled */
}

// Global executor instance
pub static EXECUTOR: Mutex<Option<Executor>> = Mutex::new(None);

/*
 * init_executor - Initialize the global executor
 */
pub fn init_executor() {
	EXECUTOR.lock().replace(Executor::new());
}

/*
 * spawn_task - Spawn a new async task
 * @future: Future to execute
 */
pub fn spawn_task<F>(future: F)
where
	F: core::future::Future<Output = ()> + Send + 'static,
{
	use crate::async_task::AsyncTask;
	let mut guard = EXECUTOR.lock();
	if let Some(executor) = guard.as_mut() {
		executor.spawn(AsyncTask::new(future));
	}
}

/*
 * poll_executor - Poll all tasks in the executor
 */
pub fn poll_executor() {
	let mut guard = EXECUTOR.lock();
	if let Some(executor) = guard.as_mut() {
		executor.poll_all();
	}
}

/*
 * preempt_executor - Preempt current task
 */
pub fn preempt_executor() {
	let mut guard = EXECUTOR.lock();
	if let Some(executor) = guard.as_mut() {
		executor.task_yield();
	}
}
