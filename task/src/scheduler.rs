/*
 * scheduler.rs - Per-CPU Run Queue and Scheduler Infrastructure
 *
 * Each logical processor maintains its own run queue, eliminating
 * cross-core lock contention and enabling true SMP scheduling.
 * The per-CPU data area is pointed to by the GS_BASE MSR.
 */

use super::{CURRENT_TASKS, MAX_CPUS, SchedClass, TaskCB, TaskState};
use alloc::collections::{BTreeMap, VecDeque};
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicUsize, Ordering};
use spin::{Mutex, Once};

/*
 * TIME_SLICE_TICKS - Number of timer ticks per scheduling quantum
 *
 * At ~625 Hz timer frequency (100_000 initial count / 16 divider),
 * 10 ticks = 16 ms per time slice.
 */
pub const TIME_SLICE_TICKS: u64 = 10;

/*
 * struct RunQueue - Per-CPU run queue for ready tasks
 * @cpu_id: ID of the CPU that owns this queue
 * @queue: Deque of tasks ready to run (front = next to run)
 * @current: Currently running task on this CPU
 * @zombies: Tasks that have exited but not yet reaped by wait4
 *
 * Holds Arc<Mutex<TaskCB>> so tasks have stable heap addresses
 * regardless of queue reordering. The Mutex allows state mutation
 * (Ready <-> Running) under the run queue lock.
 */
pub struct RunQueue {
	queue: VecDeque<Arc<Mutex<TaskCB>>>,
	pub current: Option<Arc<Mutex<TaskCB>>>,
	pub zombies: Vec<Arc<Mutex<TaskCB>>>,
	sleepers: Vec<(u64, Arc<Mutex<TaskCB>>)>,
	stopped: Vec<(Option<u64>, Arc<Mutex<TaskCB>>)>,
}

impl RunQueue {
	/*
	 * new - Create an empty run queue
	 *
	 * Return: New RunQueue instance
	 */
	fn new() -> Self {
		RunQueue {
			queue: VecDeque::new(),
			current: None,
			zombies: Vec::new(),
			sleepers: Vec::new(),
			stopped: Vec::new(),
		}
	}

	/*
	 * enqueue - Add a task to the back of run queue
	 * @task: Arc-wrapped task to enqueue
	 *
	 * Sets task state to Ready before inserting. The task will be
	 * selected by dequeue() in FIFO order.
	 *
	 * Safety: Caller must hold RunQueue lock
	 */
	pub fn enqueue(&mut self, task: Arc<Mutex<TaskCB>>) {
		task.lock().set_state(TaskState::Ready);
		self.queue.push_back(task);
	}

	/*
	 * dequeue - Remove and return the next runnable task
	 *
	 * Pops from the front of the queue. Caller is responsible for
	 * transitioning the returned task to Running state.
	 *
	 * Return: Some(task) if queue is non-empty, None otherwise
	 *
	 * Safety: Caller must hold the RunQueue lock.
	 */
	pub fn dequeue(&mut self) -> Option<Arc<Mutex<TaskCB>>> {
		self.queue.pop_front()
	}

	fn dequeue_scheduled(&mut self) -> Option<Arc<Mutex<TaskCB>>> {
		let tasks: Vec<_> = self.queue.iter().cloned().collect();
		let selected = crate::wfq::pick_next(&tasks)?;
		let index = self.queue.iter().position(|task| Arc::ptr_eq(task, &selected))?;
		self.queue.remove(index)
	}

	/*
	 * peek - Inspect the next task without removing it
	 *
	 * Return: Some(task) reference if queue is non-empty, None otherwise
	 *
	 * Safety: Caller must hold the RunQueue lock
	 */
	pub fn peek(&self) -> Option<&Arc<Mutex<TaskCB>>> {
		self.queue.front()
	}

	/*
	 * is_empty - Check whether the run queue has no tasks
	 *
	 * Return: true if no tasks are queued
	 */
	pub fn is_empty(&self) -> bool {
		self.queue.is_empty()
	}

	/*
	 * len - Number of tasks waiting in the run queue
	 *
	 * Return: Count of queued (not yet running) tasks
	 */
	pub fn len(&self) -> usize {
		self.queue.len()
	}
}

/* Per-CPU run queue array, one entry per CPU (max 16) */
static PER_CPU_RUN_QUEUES: Once<[Once<Mutex<RunQueue>>; MAX_CPUS]> = Once::new();

/* Per-CPU data area (set by kernel during init) */
static mut PER_CPU_DATA_BASE: usize = 0;

/*
 * init - Initialize per-CPU scheduling infrastructure
 * @per_cpu_data_base: Virtual address of the per-CPU data array
 * @cpu_id: ID of the current CPU (0 = BSP)
 *
 * Sets up the per-CPU run queue and records the PerCpuData base
 * address so context switch code can find it via GS_BASE.
 */
pub fn init(per_cpu_data_base: usize, cpu_id: u8) {
	PER_CPU_RUN_QUEUES.call_once(|| {
		let mut arr = [const { Once::new() }; MAX_CPUS];
		arr
	});
	/* Each CPU initializes its own run queue slot */
	PER_CPU_RUN_QUEUES.get().unwrap()[cpu_id as usize].call_once(|| Mutex::new(RunQueue::new()));
	unsafe {
		if cpu_id == 0 {
			PER_CPU_DATA_BASE = per_cpu_data_base;
		}
		// Point PerCpuData.run_queue (offset 40) at the per-CPU Mutex<RunQueue>
		let queues_arr = PER_CPU_RUN_QUEUES.get().unwrap();
		let rq_ptr = &*queues_arr[cpu_id as usize].get().unwrap() as *const Mutex<RunQueue> as usize;
		core::ptr::write_volatile((per_cpu_data_base + 40) as *mut usize, rq_ptr);
	}
}

/*
 * per_cpu_data_base - Read the per-CPU data area base address
 *
 * Return: Virtual address of PerCpuData, or 0 if not initialized
 */
pub fn per_cpu_data_base() -> usize {
	unsafe { PER_CPU_DATA_BASE }
}

/*
 * get_per_cpu_run_queue - Get reference to per-CPU run queue
 * @cpu_id: CPU ID
 *
 * Panics if init_per_cpu() has not been called for this CPU.
 *
 * Return: Reference to the per-CPU Mutex<RunQueue>
 */
pub fn get_per_cpu_run_queue(cpu_id: u8) -> &'static Mutex<RunQueue> {
	let once_ref = PER_CPU_RUN_QUEUES
		.get()
		.expect("Per-CPU run queues not initialized — call init_per_cpu() first");
	let once_inner = &once_ref[cpu_id as usize];
	once_inner.get().expect("Per-CPU run queue not initialized — call init_per_cpu() for CPU")
}

/*
 * enqueue_task - Enqueue a task into the current CPU's run queue
 * @task: Arc-wrapped task to enqueue
 *
 * Convenience wrapper around get_per_cpu_run_queue().lock().enqueue().
 */
pub fn enqueue_task(task: Arc<Mutex<TaskCB>>) {
	get_per_cpu_run_queue(super::scheduler::current_cpu_id())
		.lock()
		.enqueue(task);
}

/*
 * wake_task - Wake a blocked task by setting it Ready and enqueuing it
 * @task: Arc-wrapped task to wake
 *
 * Used by subsystems (IPC, timers) to unblock a waiting task.
 * The task's state is set to Ready by enqueue().
 *
 * Safety: Acquires RunQueue lock. Must not be called while RunQueue
 *         lock is already held.
 */
pub fn wake_task(task: Arc<Mutex<TaskCB>>) {
	get_per_cpu_run_queue(super::scheduler::current_cpu_id())
		.lock()
		.enqueue(task);
}

/* Queue the current task for a local timer wakeup. Interrupts must be disabled. */
pub fn sleep_current_until(deadline: u64) -> Result<bool, &'static str> {
	let mut rq = get_per_cpu_run_queue(current_cpu_id()).lock();
	/* Without a runnable successor, keep this task current and let the
	 * caller halt until the next interrupt. */
	if rq.is_empty() {
		return Ok(false);
	}
	let current = rq.current.clone().ok_or("no running task")?;
	rq.sleepers.try_reserve(1).map_err(|_| "sleep queue full")?;
	rq.sleepers.push((deadline, current));
	drop(rq);
	crate::block_current_and_switch();
	Ok(true)
}

/* Wake expired sleepers on their owning CPU only. */
pub fn wake_sleepers(cpu: u8, now: u64) {
	let Some(queue) = global_or_none(cpu) else { return; };
	let mut rq = queue.lock();
	let mut index = 0;
	while index < rq.sleepers.len() {
		if rq.sleepers[index].0 <= now {
			let (_, task) = rq.sleepers.swap_remove(index);
			rq.enqueue(task);
		} else {
			index += 1;
		}
	}
}

/* Resume a stopped task without completing an outstanding sleep early. */
fn resume(rq: &mut RunQueue, index: usize, signal: Option<u8>) {
	let (deadline, task) = rq.stopped.swap_remove(index);
	task.lock().pending_signal = signal;
	if let Some(end) = deadline.filter(|_| signal.is_none()) {
		rq.sleepers.push((end, task));
	} else {
		rq.enqueue(task);
	}
}

/* Do not strand a stopped child when its supervising process goes away. */
pub fn resume_children(parent: u64) {
	let mut rq = get_per_cpu_run_queue(current_cpu_id()).lock();
	for i in (0..rq.stopped.len()).rev() {
		if rq.stopped[i].1.lock().parent_id == parent {
			resume(&mut rq, i, None);
		}
	}
	for task in &rq.queue {
		let mut task = task.lock();
		if task.parent_id == parent && task.pending_signal == Some(19) {
			task.pending_signal = None;
		}
	}
}

/* Only a direct child on the caller's CPU is eligible. */
pub fn signal_child(parent: u64, pid: u64, signal: u8) -> bool {
	let mut rq = get_per_cpu_run_queue(current_cpu_id()).lock();
	let matches_child = |task: &Arc<Mutex<TaskCB>>| {
		let task = task.lock();
		task.id.0 == pid && task.parent_id == parent && task.address_space.is_some()
	};
	if let Some(index) = rq.stopped.iter().position(|(_, task)| matches_child(task)) {
		if signal != 19 {
			resume(&mut rq, index, (signal != 18).then_some(signal));
		}
		return true;
	}
	if let Some(index) = rq.sleepers.iter().position(|(_, task)| matches_child(task)) {
		if signal != 18 {
			let (deadline, task) = rq.sleepers.swap_remove(index);
			if signal == 19 {
				rq.stopped.push((Some(deadline), task));
			} else {
				task.lock().pending_signal = Some(signal);
				rq.enqueue(task);
			}
		}
		return true;
	}
	if let Some(task) = rq.queue.iter().find(|task| matches_child(task)) {
		let mut task = task.lock();
		match signal {
			18 if task.pending_signal == Some(19) => task.pending_signal = None,
			18 => (),
			19 if task.pending_signal.is_some() => return false,
			_ => task.pending_signal = Some(signal),
		}
		return true;
	}
	false
}

/* Suspend only at a user-return boundary. No task or queue lock crosses the switch. */
pub fn take_current_signal() -> Option<u8> {
	let current = current_task_arc()?;
	loop {
		let signal = current.lock().pending_signal.take()?;
		if signal != 19 {
			return Some(signal);
		}
		let queue = get_per_cpu_run_queue(current_cpu_id());
		queue.lock().stopped.push((None, current.clone()));
		crate::block_current_and_switch();
		/* A second stop can arrive between resume and this task running. */
	}
}

pub fn current_has_signal() -> bool {
	current_task_arc().is_some_and(|task| task.lock().pending_signal.is_some())
}

static CPU_ID_READER: Once<fn() -> u8> = Once::new();

/* register_cpu_id_reader - Install the kernel's logical CPU lookup before enabling IRQs. */
pub fn register_cpu_id_reader(reader: fn() -> u8) {
	CPU_ID_READER.call_once(|| reader);
}

/* current_cpu_id - Return the logical index assigned during boot. */
pub fn current_cpu_id() -> u8 {
	CPU_ID_READER.get().expect("CPU ID reader not initialized")()
}

/*
 * current_task_slot - Per-CPU storage for this CPU's current task id
 * @cpu_id: Logical CPU index
 *
 * Return: The atomic holding this CPU's current task id
 */
fn current_task_slot(cpu_id: u8) -> &'static core::sync::atomic::AtomicU64 {
	&CURRENT_TASKS[cpu_id as usize]
}

/*
 * current_task_id - Get the task ID of the task running on this CPU
 *
 * Return: TaskId value, or 0 if no task is running
 */
pub fn current_task_id() -> u64 {
	current_task_slot(current_cpu_id()).load(Ordering::Acquire)
}

/*
 * set_current_task_id - Record which task is running on this CPU
 * @id: Task ID, or 0 when this CPU has no current task
 *
 * Used by the blocking paths that put a task back as current without
 * going through pick_next_task().
 */
pub fn set_current_task_id(id: u64) {
	current_task_slot(current_cpu_id()).store(id, Ordering::Release);
}

/*
 * current_task_arc - Get Arc reference to the currently running task
 *
 * Return: Some(Arc<Mutex<TaskCB>>) if a task is running, None otherwise
 *
 * Safety: Acquires RunQueue lock briefly. Must not be called while
 *         RunQueue lock is already held.
 */
pub fn current_task_arc() -> Option<Arc<Mutex<TaskCB>>> {
	get_per_cpu_run_queue(current_cpu_id()).lock().current.clone()
}

/*
 * take_current - Remove the current task without re-enqueuing
 *
 * Unlike reschedule_current(), this removes the current task from the
 * RunQueue entirely. The caller is responsible for holding onto the
 * returned Arc (e.g., placing it on a wait queue).
 *
 * Return: Some(Arc<Mutex<TaskCB>>) if a task was running, None otherwise
 *
 * Safety: Must be called with interrupts disabled.
 *         Caller must ensure the task is eventually re-enqueued or destroyed.
 */
pub fn take_current() -> Option<Arc<Mutex<TaskCB>>> {
	let cpu_id = current_cpu_id();
	let taken = get_per_cpu_run_queue(cpu_id).lock().current.take();
	if taken.is_some() {
		/* No task is running here until pick_next_task() names one. */
		current_task_slot(cpu_id).store(0, Ordering::Release);
	}
	taken
}

/*
 * pick_next_task() - Select the next task to run from the per-CPU run queue
 *
 * Dequeues the front task and transitions it to Running state.
 * Updates this CPU's CURRENT_TASKS slot with the selected task's ID.
 *
 * Return: Some(task) if a runnable task exists, None if queue is empty
 *
 * Called with interrupts disabled (inside timer interrupt handler)
 * Safety: Must not be called concurrently - single-CPU invariant
 */
pub fn pick_next_task() -> Option<Arc<Mutex<TaskCB>>> {
	let cpu_id = current_cpu_id();
	let mut rq = get_per_cpu_run_queue(cpu_id).lock();
	let next = rq.dequeue_scheduled()?;
	{
		let mut task = next.lock();
		task.set_state(TaskState::Running);
		current_task_slot(cpu_id).store(task.id.0, Ordering::Release);
	}
	rq.current = Some(Arc::clone(&next));
	Some(next)
}

/*
 * reschedule_current - Re-enqueue the current task at the back of the queue
 *
 * Moves the running task back to Ready state and places it at the tail
 * of the per-CPU run queue, implementing round-robin fairness.
 *
 * Called before pick_next_task() to yield the current time slice.
 *
 * Safety: Must not be called if no task is currently running.
 *         Must be called with interrupts disabled.
 */
pub fn reschedule_current() {
	let cpu_id = current_cpu_id();
	let mut rq = get_per_cpu_run_queue(cpu_id).lock();
	if let Some(task) = rq.current.take() {
		crate::wfq::update_virtual_runtime(&mut task.lock());
		/* Skip re-enqueue for the boot placeholder (kstack == 0) */
		let dominated = task.lock().kstack.as_u64() == 0;
		if !dominated {
			rq.enqueue(task);
		}
	}
}

/*
 * schedule - Yield current task and switch to the next runnable task
 *
 * This is the main scheduling entry point. It re-enqueues the current
 * task at the back of the per-CPU run queue, then selects the next task.
 * If no other task is available, the current task continues.
 *
 * NOTE: Context switch is NOT performed here - that is wired later.
 *       This function establishes the task selection logic only.
 *
 * Return: Some(next_task) selected for execution, None if queue was empty
 *         before re-enqueue
 *
 * Safety: Must be called with interrupts disabled (timer IRQ handler context)
 */
pub fn schedule() -> Option<Arc<Mutex<TaskCB>>> {
	reschedule_current();
	pick_next_task()
}

/*
 * global_or_none - Get per-CPU RunQueue reference without panicking
 *
 * Return: Some(&Mutex<RunQueue>) if initialized for this CPU, None otherwise
 */
pub fn global_or_none(cpu_id: u8) -> Option<&'static Mutex<RunQueue>> {
	let arr = PER_CPU_RUN_QUEUES.get()?;
	let once_ref = arr.get(cpu_id as usize)?;
	once_ref.get()
}

/*
 * push_zombie - Move a task to the zombie list after exit
 * @task: Arc to the exited task
 */
pub fn push_zombie(task: Arc<Mutex<TaskCB>>) {
	get_per_cpu_run_queue(current_cpu_id()).lock().zombies.push(task);
}

/*
 * find_task_by_id - Look up any live task by numeric ID
 * @id: TaskId value to find
 *
 * Search running tasks across CPUs, then local ready and sleeping tasks.
 * Does not search zombies.
 * Return: Some(Arc) if found, None otherwise.
 */
pub fn find_task_by_id(id: u64) -> Option<Arc<Mutex<TaskCB>>> {
	if id == 0 {
		return None;
	}
	for (cpu, slot) in CURRENT_TASKS.iter().enumerate() {
		if slot.load(Ordering::Acquire) != id {
			continue;
		}
		if let Some(queue) = global_or_none(cpu as u8) {
			let rq = queue.lock();
			if slot.load(Ordering::Acquire) == id {
				/* Between reschedule_current and pick_next_task the outgoing
				 * task can already be queued while its CPU slot still names it. */
				if let Some(current) = &rq.current {
					return Some(current.clone());
				}
				if let Some(task) = rq.queue.iter().find(|t| t.lock().id.0 == id) {
					return Some(task.clone());
				}
			}
		}
	}
	let rq = get_per_cpu_run_queue(current_cpu_id()).lock();
	for task in rq.current.iter().chain(&rq.queue)
		.chain(rq.sleepers.iter().map(|s| &s.1))
		.chain(rq.stopped.iter().map(|s| &s.1))
	{
		if task.lock().id.0 == id {
			return Some(Arc::clone(task));
		}
	}
	None
}

/*
 * find_zombie_child - Find and remove a zombie child of the given parent
 * @parent_id: Task ID of the parent
 * @child_pid: Specific child to wait for (-1 = any child)
 *
 * Return: Some(Arc) of the zombie TaskCB if found and removed, None otherwise.
 */
pub fn find_zombie_child(parent_id: u64, child_pid: i64) -> Option<Arc<Mutex<TaskCB>>> {
	let cpu_id = current_cpu_id();
	let mut rq = get_per_cpu_run_queue(cpu_id).lock();
	let pos = rq
		.zombies
		.iter()
		.position(|z| {
			let task = z.lock();
			task.parent_id == parent_id
				&& (child_pid == -1 || task.id.0 == child_pid as u64)
		})?;
	Some(rq.zombies.remove(pos))
}

/* Find an inactive local zombie that still owns its user image. */
pub fn zombie_with_resources() -> Option<Arc<Mutex<TaskCB>>> {
	let rq = get_per_cpu_run_queue(current_cpu_id()).lock();
	rq.zombies.iter().find(|task| task.lock().address_space.is_some()).cloned()
}

/* take_orphan_zombie - Remove a dead task whose parent no longer waits.
 * Only the local CPU's zombies are eligible: this CPU must already have
 * switched off the task's stack and address space.
 */
pub fn take_orphan_zombie(is_orphan: impl Fn(&TaskCB) -> bool) -> Option<Arc<Mutex<TaskCB>>> {
	let mut rq = get_per_cpu_run_queue(current_cpu_id()).lock();
	let pos = rq.zombies.iter().position(|z| is_orphan(&z.lock()))?;
	Some(rq.zombies.remove(pos))
}

/*
 * Lock Registry — tracks which task holds which lock for priority inheritance.
 *
 * Keys are the raw pointer address of the lock (as usize).
 * Values are Arc<Mutex<TaskCB>> of the task currently holding the lock.
 *
 * This is a global registry because locks can be shared across CPUs and tasks.
 * All access must be done with interrupts disabled (timer IRQ context).
 */
static LOCK_REGISTRY: Once<Mutex<BTreeMap<usize, Arc<Mutex<TaskCB>>>>> = Once::new();

/*
 * lock_registry - Get the global lock registry
 *
 * Return: Reference to the lock registry
 */
fn lock_registry() -> &'static Mutex<BTreeMap<usize, Arc<Mutex<TaskCB>>>> {
	LOCK_REGISTRY.call_once(|| Mutex::new(BTreeMap::new()))
}

/*
 * lock_register - Register a lock holder in the registry
 * @lock_ptr: Raw pointer address of the lock
 * @holder: Task that acquired the lock
 *
 * Safety: Caller must ensure lock_ptr is valid and points to a real lock.
 */
pub fn lock_register(lock_ptr: usize, holder: Arc<Mutex<TaskCB>>) {
	let reg = lock_registry();
	reg.lock().insert(lock_ptr, holder);
}

/*
 * lock_unregister - Remove a lock from the registry
 * @lock_ptr: Raw pointer address of the lock
 *
 * Returns the holder task if it was registered, None otherwise.
 */
pub fn lock_unregister(lock_ptr: usize) -> Option<Arc<Mutex<TaskCB>>> {
	lock_registry().lock().remove(&lock_ptr)
}

/*
 * lock_find_holder - Find the task holding a given lock
 * @lock_ptr: Raw pointer address of the lock
 *
 * Return: Some(Arc<Mutex<TaskCB>>) of the holder, None if no one holds it.
 */
pub fn lock_find_holder(lock_ptr: usize) -> Option<Arc<Mutex<TaskCB>>> {
	lock_registry().lock().get(&lock_ptr).cloned()
}

/*
 * acquire_lock_with_pi - Acquire a lock with priority inheritance
 * @lock_ptr: Raw pointer address of the lock being acquired
 * @task: The task acquiring the lock
 *
 * If the lock is already held by a lower-priority task, boost that task's
 * priority to match the acquiring task's priority. This prevents priority
 * inversion where a high-priority task blocks on a low-priority task that
 * holds a shared resource.
 *
 * The caller is responsible for actually acquiring the lock (e.g., via
 * spin::Mutex::lock()). This function only handles the priority boost.
 *
 * After acquiring the lock, call lock_register() to record ownership.
 */
pub fn acquire_lock_with_pi(lock_ptr: usize, task: &Arc<Mutex<TaskCB>>) {
	let task_priority = task.lock().priority();

	/* Check if any task currently holds this lock */
	if let Some(holder) = lock_find_holder(lock_ptr) {
		let holder_priority = holder.lock().priority();

		/* If holder has lower priority (higher number), boost it */
		if holder_priority > task_priority {
			boost_priority(&holder, task_priority);
		}
	}
}

/*
 * release_lock_with_pi - Release a lock and restore holder's original priority
 * @task: The task releasing the lock
 *
 * Restores the holder's original priority if it was boosted by priority inheritance.
 * The caller must call lock_unregister() to remove the lock from the registry.
 */
pub fn release_lock_with_pi(task: &Arc<Mutex<TaskCB>>) {
	let mut task_guard = task.lock();

	/* Restore original priority if it was boosted */
	if let Some(orig_priority) = task_guard.inherited_priority {
		task_guard.sched_class = SchedClass::Fair(orig_priority);
		task_guard.inherited_priority = None;
	}
}

/*
 * boost_priority - Temporarily boost a task's priority for PI
 * @task: Task to boost
 * @new_priority: Priority to boost to (lower number = higher priority)
 *
 * Saves the original priority and sets the new one.
 */
pub fn boost_priority(task: &Arc<Mutex<TaskCB>>, new_priority: u8) {
	let mut task_guard = task.lock();
	if task_guard.inherited_priority.is_none() {
		match task_guard.sched_class {
			SchedClass::Fair(p) => task_guard.inherited_priority = Some(p),
			SchedClass::Realtime(p) => task_guard.inherited_priority = Some(p),
			SchedClass::Batch => task_guard.inherited_priority = Some(140),
			SchedClass::Iso => task_guard.inherited_priority = Some(50),
		}
	}
	task_guard.sched_class = SchedClass::Fair(new_priority);
}

/*
 * restore_priority - Restore a task's original priority
 * @task: Task to restore
 *
 * Restores the task's original priority if it was temporarily boosted.
 */
pub fn restore_priority(task: &Arc<Mutex<TaskCB>>) {
	let mut task_guard = task.lock();
	if let Some(orig_priority) = task_guard.inherited_priority {
		task_guard.sched_class = SchedClass::Fair(orig_priority);
		task_guard.inherited_priority = None;
	}
}

/*
 * inject_direct_message - Inject a message directly into a task's TaskCB
 * @receiver: The task that will receive the message
 * @msg: The message to inject
 *
 * Delivers the message via register-mediated IPC: the message pointer
 * is stored in the receiver's CPUContext.ipc_msg_ptr and flagged as
 * valid. When context_switch runs, it loads this into rbx/r12/r13
 * (SysV calling-convention argument registers) so the receiver sees
 * IPC data in the registers it would use for function arguments.
 *
 * The Arc is forgotten so the pointer keeps the Message alive without
 * acquiring the receiver's Mutex — the consumer reconstructs the Arc
 * to drop it after reading.
 */
pub fn inject_direct_message(receiver: &Arc<Mutex<TaskCB>>, msg: Arc<ipc_types::Message>) {
	/* Store message pointer in receiver's CPUContext for register transfer */
	let msg_ptr = Arc::into_raw(msg) as u64;
	let mut task = receiver.lock();
	task.context.ipc_msg_ptr = msg_ptr;
	task.context.ipc_msg_valid = true;
	drop(task);
}

/*
 * consume_direct_message - Check and consume a direct message from the current task
 *
 * Checks the register-mediated IPC path first: reads the message pointer
 * from the current task's CPUContext.ipc_msg_ptr (set by context_switch
 * into rbx/r12/r13). If valid, reconstructs the Arc to drop it.
 *
 * Also checks the atomic fallback (direct_msg_ptr/direct_msg_valid) for
 * compatibility with non-register-mediated paths.
 *
 * Returns Some(msg) if a direct message was pending, None otherwise.
 */
pub fn consume_direct_message() -> Option<ipc_types::Message> {
	let current = current_task_arc()?;
	let mut task = current.lock();

	/* Check register-mediated IPC path first (CPUContext fields) */
	if task.context.ipc_msg_valid {
		let ptr = task.context.ipc_msg_ptr as usize;
		task.context.ipc_msg_valid = false;
		task.context.ipc_msg_ptr = 0;
		drop(task);
		let arc = unsafe { Arc::from_raw(ptr as *const ipc_types::Message) };
		return Some((*arc).clone());
	}

	/* Atomic fallback */
	let ptr = task.direct_msg_ptr.load(Ordering::Acquire);
	if ptr == 0 {
		return None;
	}
	/* Atomically clear the pointer and flag */
	task.direct_msg_ptr.store(0, Ordering::Release);
	task.direct_msg_valid.store(false, Ordering::Release);
	drop(task);
	/* Reconstruct the Arc to drop it; this frees the boxed Message */
	let arc = unsafe { Arc::from_raw(ptr as *const ipc_types::Message) };
	Some((*arc).clone())
}
