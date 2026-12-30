/*
 * APIC Timer Driver
 *
 * Implements Local APIC timer for periodic interrupts and timekeeping.
 */
use crate::{lapic_write, send_eoi};
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use task;
use task::scheduler::TIME_SLICE_TICKS;
use x86_64::structures::idt::InterruptStackFrame;

/* Timer configuration constants */
pub const TIMER_VECTOR: u8 = 0x31;
pub const TIMER_DIVIDE_CONFIG: u32 = 0x3; /* Divide by 16 */
pub const TIMER_INITIAL_COUNT: u32 = 100_000; /* Timer interval */

/* Global tick counter */
static mut TICKS: u64 = 0;

/*
   TICK_COUNT - Monotonic tick counter incremented on every timer interrupt

   Each CPU accounts for its own scheduling quantum separately.
   Wrapping add is intentional - overflow is harmless here
*/
static TICK_COUNT: AtomicU64 = AtomicU64::new(0);
/* Native monotonic clock uses BSP interrupts only, regardless of CPU count. */
static LOCAL_TICKS: [AtomicU64; task::MAX_CPUS] = [const { AtomicU64::new(0) }; task::MAX_CPUS];

/*
 * DIAGNOSTICS_PAUSE_SCHED - Suppresses task::schedule() in the timer handler.
 *
 * Set by boot diagnostics to prevent context switches from interrupting
 * the heartbeat check. The timer still fires (incrementing TICK_COUNT),
 * but no task switch occurs until the flag is cleared.
 */
static DIAGNOSTICS_PAUSE_SCHED: AtomicBool = AtomicBool::new(false);

/*
 * pause_scheduling - Suppress context switches in the timer handler.
 *
 * Call before boot diagnostics; call resume_scheduling() when done.
 */
pub fn pause_scheduling() {
	DIAGNOSTICS_PAUSE_SCHED.store(true, Ordering::Relaxed);
}

/*
 * resume_scheduling - Re-enable context switches in the timer handler.
 */
pub fn resume_scheduling() {
	DIAGNOSTICS_PAUSE_SCHED.store(false, Ordering::Relaxed);
}

/*
 * timer_interrupt - Timer interrupt handler
 * @_stack_frame: Interrupt stack frame (unused)
 *
 * Increments the global tick counter and sends EOI to LAPIC.
 */
extern "x86-interrupt" fn timer_interrupt(_stack_frame: InterruptStackFrame) {
	unsafe {
		TICKS += 1;
		/* Signal end of interrupt to LAPIC */
		send_eoi();
	}
	task::schedule();
}

/*
 * timer_interrupt_handler - Timer interrupt handler with task preemption
 * @_stack_frame: Interrupt stack frame (unused)
 *
 * Preempts the current task and sends EOI to LAPIC.
 * Updates virtual runtime of the preempted task before scheduling.
 */

pub extern "x86-interrupt" fn timer_interrupt_handler(
	stack_frame: InterruptStackFrame
) {
	TICK_COUNT.fetch_add(1, Ordering::Relaxed);
	let cpu = task::scheduler::current_cpu_id();
	if cpu == 0 {
		hal::acpi_time::sample_bsp();
	}
	let ticks = LOCAL_TICKS[cpu as usize].fetch_add(1, Ordering::Relaxed).wrapping_add(1);
	let scheduling = !DIAGNOSTICS_PAUSE_SCHED.load(Ordering::Relaxed);
	if scheduling {
		task::scheduler::wake_sleepers(cpu, monotonic_ticks());
	}
	let should_schedule = ticks % TIME_SLICE_TICKS == 0 && scheduling;

	if should_schedule {
		/* Update virtual runtime before switching tasks. */
		if let Some(arc) = task::scheduler::current_task_arc() {
			task::wfq::update_virtual_runtime(&mut *arc.lock());
		}
	}

	/*
     * Complete the LAPIC interrupt BEFORE context_switch().
     *
     * task::schedule() can suspend this interrupt handler for an
     * arbitrary amount of time. Never defer EOI across a task switch.
     */
	unsafe {
		send_eoi();
	}

	/* Never terminate a task while its kernel continuation may hold resources. */
	if scheduling && stack_frame.code_segment.rpl() == x86_64::PrivilegeLevel::Ring3 {
		if let Some(signal) = task::scheduler::take_current_signal() {
			if let Some(exit) = task::USER_FAULT_HOOK.get() { exit(128 + signal as i32); }
		}
	}

	if should_schedule {
		task::schedule();
	}
}

/*
 * register_handler - Register timer interrupt handler
 *
 * Must be called before IDT is loaded.
 */
pub unsafe fn register_handler() {
	idt::register_interrupt_handler(TIMER_VECTOR, timer_interrupt_handler);
}

/*
 * init_hardware - Initialize APIC timer hardware
 *
 * Configures the Local APIC timer in periodic mode.
 * Must be called after IDT is loaded and interrupts can be enabled.
 */
pub unsafe fn init_hardware() {
	/* Configure timer divider */
	lapic_write(0x3E0, TIMER_DIVIDE_CONFIG);

	/* Set timer vector and enable periodic mode (bit 17) */
	lapic_write(0x320, (TIMER_VECTOR as u32) | 0x20000);

	/* Set initial count to start timer */
	lapic_write(0x380, TIMER_INITIAL_COUNT);

	/* Enable interrupts */
	hal::cpu::enable_interrupts();
}

/*
 * mask_timer - Mask the APIC timer interrupt
 *
 * Sets bit 16 in the LVT timer register to disable timer interrupts.
 * Used on APs before init to prevent premature timer interrupts.
 */
pub unsafe fn mask_timer() {
	/* LVT Timer lives at 0x320 (0x350 is the LVT Performance Counter).
	 * Setting bit 16 masks the timer interrupt. */
	lapic_write(0x320, 0x10000);
}

/*
 * unmask_timer - Unmask the APIC timer interrupt
 *
 * Clears bit 16 in the LVT timer register to enable timer interrupts.
 */
pub unsafe fn unmask_timer() {
	/* Restore vector + periodic mode and clear the mask bit on the LVT Timer
	 * register (0x320). */
	lapic_write(0x320, TIMER_VECTOR as u32 | 0x20000);
}

/*
 * ticks - Get current tick count
 *
 * Returns the number of timer ticks since boot.
 * Reads TICK_COUNT (the atomic incremented by the active handler).
 */
pub fn ticks() -> u64 {
	TICK_COUNT.load(Ordering::Relaxed)
}

/* Raw monotonic BSP timer ticks; frequency is not calibrated. */
pub fn monotonic_ticks() -> u64 {
	LOCAL_TICKS[0].load(Ordering::Relaxed)
}
