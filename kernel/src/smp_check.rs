/* Opt-in QEMU exercise. Only a dedicated kernel task may move, and only
 * between otherwise idle APs after the previous CPU has saved its context. */
use alloc::sync::Arc;
use core::sync::atomic::{AtomicPtr, AtomicUsize, Ordering};
use spin::Mutex;
use task::{CPUContext, TaskCB, scheduler};
use x86_64::instructions::interrupts;

static TARGET: AtomicUsize = AtomicUsize::new(0);
static STEP: AtomicUsize = AtomicUsize::new(0);
static RELEASE: AtomicUsize = AtomicUsize::new(0);
static IDLE: AtomicPtr<CPUContext> = AtomicPtr::new(core::ptr::null_mut());
static SAVED: AtomicPtr<CPUContext> = AtomicPtr::new(core::ptr::null_mut());
static JOB: Mutex<Option<Arc<Mutex<TaskCB>>>> = Mutex::new(None);
const STEPS: usize = 64;

/* The loop counter and previous CPU live on the migrating execution context. */
extern "C" fn worker() -> ! {
	let mut previous = 0;
	for step in 1..=STEPS {
		/* Require the timer to account this task before handing it off. */
		let current = scheduler::current_task_arc().unwrap();
		let runtime = current.lock().virtual_runtime;
		unsafe { apic::timer::init_hardware() };
		while interrupts::without_interrupts(|| current.lock().virtual_runtime == runtime) {
			core::hint::spin_loop();
		}
		drop(current);
		let cpu = scheduler::current_cpu_id();
		assert_ne!(cpu, previous);
		previous = cpu;
		STEP.store(step, Ordering::Release);
		while RELEASE.load(Ordering::Acquire) != step {
			core::hint::spin_loop();
		}
		interrupts::disable();
		unsafe { apic::timer::mask_timer() };
		/* Both pointers belong to this iteration of run_on_idle_cpu. */
		unsafe {
			task::context_switch::context_switch(
				SAVED.load(Ordering::Acquire),
				IDLE.load(Ordering::Acquire),
			);
		}
	}
	unreachable!()
}

/* Executed from an AP idle loop. No stack is published while still active. */
pub fn run_on_idle_cpu(cpu: usize) {
	if TARGET.load(Ordering::Acquire) != cpu {
		return;
	}
	interrupts::without_interrupts(|| {
		let job = JOB.lock().take().unwrap();
		assert!(scheduler::current_task_arc().is_none());
		scheduler::enqueue_task(job.clone());
		assert!(Arc::ptr_eq(&scheduler::pick_next_task().unwrap(), &job));
		let mut idle = CPUContext::default();
		let mut saved = job.lock().context;
		IDLE.store(&raw mut idle, Ordering::Release);
		SAVED.store(&raw mut saved, Ordering::Release);
		unsafe { task::context_switch::context_switch(&raw mut idle, &raw const saved) };
		assert!(Arc::ptr_eq(&scheduler::take_current().unwrap(), &job));
		job.lock().context = saved;
		*JOB.lock() = Some(job);
		TARGET.store(0, Ordering::Release);
	});
}

/* Bound each handoff independently so a lost wakeup fails the guest. */
fn wait_for(value: &AtomicUsize, expected: usize) {
	for _ in 0..50_000_000 {
		if value.load(Ordering::Acquire) == expected {
			return;
		}
		core::hint::spin_loop();
	}
	panic!("SMP handoff timed out at {}", expected);
}

/* Drive one workload across two APs, looking it up from the BSP at each stop. */
pub fn run() {
	if !apic::smp::ap_ready(1) || !apic::smp::ap_ready(2) {
		return;
	}
	const SIZE: usize = 64 * 1024;
	let stack = memory::kstack::alloc_kernel_stack(SIZE).unwrap();
	let mut task = TaskCB::new("migration", worker, stack, Default::default());
	task.context.rsp -= 8;
	let pid = task.id.0;
	let job = Arc::new(Mutex::new(task));
	*JOB.lock() = Some(job.clone());
	for step in 1..=STEPS {
		let cpu = 1 + (step - 1) % 2;
		TARGET.store(cpu, Ordering::Release);
		apic::ipi::scheduler_kick(cpu).unwrap();
		wait_for(&STEP, step);
		assert!(Arc::ptr_eq(&scheduler::find_task_by_id(pid).unwrap(), &job));
		RELEASE.store(step, Ordering::Release);
		wait_for(&TARGET, 0);
	}
	JOB.lock().take();
	assert!(scheduler::find_task_by_id(pid).is_none());
	drop(job);
	unsafe { memory::kstack::recycle_kernel_stack(stack, SIZE) };
	hal::serial_println!(
		"[smp] kernel workload handoffs={} lookup and exit passed",
		STEPS
	);
}
