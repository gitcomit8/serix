/*
 * Serix Kernel Main Entry Point
 *
 * This file contains the kernel initialization sequence and main loop.
 * It sets up the GDT, IDT, APIC, memory management, and task execution.
 * All subsystem initialization is delegated to init::* modules.
 */

#![feature(abi_x86_interrupt)]
#![no_std]
#![no_main]

extern crate alloc;
pub mod fd;
mod gdt;
mod kshell;
mod net;
#[cfg(feature = "offline-update")]
mod update;
mod power;
pub mod les_bridge;
pub mod pipe;
pub mod process;
mod smp_check;
mod terminal;
pub mod smp;
pub mod stdio;
pub mod procfs;
mod ramfs;
mod syscall;
mod init;

use core::panic::PanicInfo;
use hal::serial_println;
use limine::request::MemoryMapRequest;
use task::init_executor;
use util::panic::halt_loop;
use x86_64::instructions::hlt;

/* Single source of truth for the kernel version shown at boot. */
pub const VERSION: &str = "0.1.0";

/* Limine protocol requests */
static MMAP_REQ: MemoryMapRequest = MemoryMapRequest::new();

/*
 * panic - Kernel panic handler (verbose framebuffer version)
 * @info: Panic information containing location and message
 *
 * Renders a full-screen crash report directly to the framebuffer.
 * Works even if the console mutex is already held at crash time by
 * falling back to a mutex-free raw framebuffer writer.
 */
#[panic_handler]
pub fn panic(info: &PanicInfo) -> ! {
	/* Disable interrupts to prevent timer IRQ interference during rendering. */
	x86_64::instructions::interrupts::disable();

	/* Build the panic message. */
	let loc_str = match info.location() {
		Some(loc) => alloc::format!("{}:{}:{}", loc.file(), loc.line(), loc.column()),
		None => alloc::string::String::from("unknown location"),
	};
	let msg = alloc::format!("{}", info.message());

	/* Serial output (best-effort, may not work on modern hardware). */
	serial_println!("[KERNEL PANIC] {}", msg);
	serial_println!("[KERNEL PANIC] Location: {}", loc_str);

	/* Try the normal console first (preserves scrollback context). */
	let mut rendered_via_tty = false;
	if let Some(mut console) = graphics::console::KERNEL_TTY.try_lock() {
		if let Some(tty) = console.as_mut() {
			use core::fmt::Write;
			let _ = writeln!(tty, "\n{}\n", ascii_banner());
			let _ = writeln!(tty, "  Message: {}", msg);
			let _ = writeln!(tty, "  Location: {}", loc_str);
			let _ = writeln!(tty, "  Interrupts: DISABLED");
			let _ = writeln!(tty, "\n{}\n", ascii_footer());
			rendered_via_tty = true;
		}
	}

	/* Fallback: mutex-free raw framebuffer render. */
	if !rendered_via_tty {
		let report = alloc::format!(
			"KERNEL PANIC\n\n  Message: {}\n  Location: {}\n  Interrupts: DISABLED",
			msg, loc_str
		);
		graphics::panic_render(&report);
	}

	halt_loop();
}

/* Simple banner for panic display. */
fn ascii_banner() -> &'static str {
	"=========================================="
}

fn ascii_footer() -> &'static str {
	"==  NO FURTHER OUTPUT WILL BE PRODUCED  =="
}

/*
 * _start - Kernel entry point
 *
 * This is the main kernel initialization function called by the bootloader.
 * It initializes all subsystems and enters the main execution loop.
 */
#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
	hal::init_serial();
	serial_println!("Serix Kernel v{} Starting...", VERSION);
	if let Some(label) = option_env!("SERIX_BUILD_LABEL") {
		serial_println!("[boot] image {}", label);
	}

	/* Initialize Global Descriptor Table */
	gdt::init(0);
	task::register_switch_hook(|kstack| {
		gdt::set_kernel_stack(kstack);
		gdt::set_syscall_stack(kstack);
	});

	unsafe {
		gdt::init_per_cpu(0); /* BSP is CPU 0 */
		hal::cpu::enable_sse();
		/* Enable APIC and disable legacy PIC */
		apic::enable();
		apic::ipi::configure_cpu(0, apic::smp::read_apic_id()).expect("BSP logical CPU slot");
		task::scheduler::register_cpu_id_reader(|| {
			apic::ipi::current_logical_id().expect("CPU missing from logical CPU map")
		});
		/* I/O APIC initialization moved to after virtual address remapping */
		/* Register interrupt handlers before IDT is loaded */
		apic::timer::register_handler();
		apic::ipi::register_handlers();
		/* Register keyboard handler (defined in init/cpu to avoid circular deps) */
		idt::register_interrupt_handler(33, init::cpu::keyboard_interrupt_handler);
	}

	/* Setup CPU exception handlers and load IDT */
	idt::init_idt();

	/* Enable interrupts globally */
	x86_64::instructions::interrupts::enable();

	init_executor();

	/* ------------------------------------------------------------------ */
	/* Phase 1: Memory initialization                                       */
	/* ------------------------------------------------------------------ */
	serial_println!("Phase 1: init_memory...");
	let mut mem = unsafe { init::memory::init_memory(&MMAP_REQ) };
	let platform_topology = unsafe {
		init::acpi::discover(&MMAP_REQ, mem.phys_mem_offset.as_u64())
	};
	let ps2_present = init::acpi::legacy_keyboard_present();
	let ps2_irq = ps2_present != Some(false) && unsafe {
		init::memory::route_ps2_keyboard(&mut mem, platform_topology.as_ref())
	};
	serial_println!("Phase 1 complete");

	/* Initialize global audit ring (before any capability operations).
	 * AuditRing::new() creates a ~6KB local array — must fit on boot stack. */
	capability::init_audit();

	/* ------------------------------------------------------------------ */
	/* Phase 2: Graphics initialization                                     */
	/* ------------------------------------------------------------------ */
	unsafe {
		init::graphics::init_graphics(MMAP_REQ.get_response().unwrap().entries());
	}

	/* ------------------------------------------------------------------ */
	/* Phase 3: Driver initialization                                       */
	/* ------------------------------------------------------------------ */
	unsafe {
		init::drivers::driver_init(
			mem.phys_mem_offset,
			mem.mapper,
			mem.frame_alloc,
		);
	}

	/* ------------------------------------------------------------------ */
	/* Phase 4: Filesystem initialization                                   */
	/* ------------------------------------------------------------------ */
	init::filesystem::init_filesystem();

	/* ------------------------------------------------------------------ */
	/* Phase 5: Scheduler initialization                                    */
	/* ------------------------------------------------------------------ */
	let core_info = hal::topology::get_core_type_info();
	let bsp_apic_id = unsafe { apic::smp::read_apic_id() };
	serial_println!(
		"[CPU] logical=0 apic={} core_type={:?} leaf_1a={} raw={:#04x}",
		bsp_apic_id,
		core_info.kind,
		core_info.leaf_supported,
		core_info.raw_type
	);
	init::scheduler::init_scheduler();

	/* ------------------------------------------------------------------ */
	/* Phase 6: SMP / Timer initialization                                  */
	/* ------------------------------------------------------------------ */
	unsafe {
		init::smp::init_smp();
	}

	drivers::xhci::start();
	if ps2_present == Some(false) {
		hal::serial_println!("[PS/2] ACPI reports no legacy keyboard controller");
		graphics::kprintln!("[PS/2] ACPI reports no legacy keyboard controller");
	} else {
		match keyboard::ps2::initialize(ps2_irq) {
			Ok(()) => {
				hal::serial_println!("[PS/2] Keyboard ready (IRQ1={}, polling enabled)", ps2_irq);
				graphics::kprintln!("[PS/2] Keyboard ready (IRQ1={}, polling enabled)", ps2_irq);
			}
			Err(error) => {
				hal::serial_println!("[PS/2] {}", error);
				graphics::kprintln!("[PS/2] {}", error);
			}
		}
	}
	keyboard::register_poller(|| {
		keyboard::ps2::poll();
		drivers::xhci::poll();
	});

	graphics::kprintln!("Timer: LAPIC ~625 Hz started");
	graphics::kprintln!("");
	graphics::kprintln!("Serix OS v{} ready.", VERSION);

	/* ------------------------------------------------------------------ */
	/* Boot diagnostics: verify timer and scheduler on real hardware       */
	/* ------------------------------------------------------------------ */
	unsafe {
		boot_diagnostics();
	}
	let (usb_controllers, usb_keyboards) = drivers::xhci::keyboard_status();
	let ps2 = if keyboard::ps2::is_ready() {
		"ready"
	} else if ps2_present == Some(false) {
		"absent"
	} else {
		"unavailable"
	};
	serial_println!(
		"[input] xHCI controllers={}, USB keyboards={}, PS/2={}",
		usb_controllers, usb_keyboards, ps2
	);
	graphics::kprintln!(
		"[input] USB controllers={} keyboards={} PS/2={}",
		usb_controllers, usb_keyboards, ps2
	);

	/* Diagnostics complete — install the runnable idle context before scheduling. */
	init::scheduler::spawn_idle();
	apic::timer::resume_scheduling();

	/* Idle loop — timer interrupts drive preemptive scheduling */
	loop {
		process::reap_exited();
		hlt();
	}
}

/*
 * boot_diagnostics - Verify timer + scheduler are alive after boot.
 *
 * Runs once on the BSP immediately before the idle loop.  On real hardware
 * (no serial), all output goes to the framebuffer so the user can see
 * whether the system is truly stuck or just waiting for input.
 *
 * Each step prints a marker so the LAST visible line tells us exactly
 * where the hang occurs.
 */
unsafe fn boot_diagnostics() {
	graphics::kprintln!("[DIAG] --- Boot Verification ---");
	graphics::kprintln!("[DIAG] preemption held off since timer start");

	graphics::kprintln!("[DIAG] step1: reading ticks_before");
	let ticks_before = apic::timer::ticks();

	graphics::kprintln!(
		"[DIAG] step2: spinning (ticks_before={}, 2M iters)",
		ticks_before
	);
	{
		let mut i: u64 = 0;
		while i < 2_000_000 {
			core::hint::spin_loop();
			i += 1;
		}
	}

	graphics::kprintln!("[DIAG] step3: spin done, reading ticks_after");
	let ticks_after = apic::timer::ticks();
	let delta = ticks_after.wrapping_sub(ticks_before);

	graphics::kprintln!(
		"[DIAG] Timer: ticks {} -> {} (delta={})",
		ticks_before,
		ticks_after,
		delta
	);

	if delta == 0 {
		graphics::kprintln!("[DIAG] *** TIMER NOT FIRING ***");
		graphics::kprintln!("[DIAG] Dumping APIC state:");

		/* APIC register dump */
		let spurious = apic::lapic_read(0xF0);
		let lvt_timer = apic::lapic_read(0x320);
		let divide = apic::lapic_read(0x3E0);
		let initial_count = apic::lapic_read(0x380);
		let lvr = apic::lapic_read(0x30); /* Processor Priority */

		graphics::kprintln!("[DIAG]   x2APIC enabled: {}", apic::x2apic_enabled());
		graphics::kprintln!("[DIAG]   Spurious (0xF0): {:#010x}", spurious);
		graphics::kprintln!("[DIAG]     APIC Enabled (bit 8): {}", (spurious >> 8) & 1);
		graphics::kprintln!("[DIAG]   LVT Timer (0x320): {:#010x}", lvt_timer);
		graphics::kprintln!("[DIAG]     Vector: {:#04x}", lvt_timer & 0xFF);
		graphics::kprintln!("[DIAG]     Masked (bit 16): {}", (lvt_timer >> 16) & 1);
		graphics::kprintln!("[DIAG]     Periodic (bit 17): {}", (lvt_timer >> 17) & 1);
		graphics::kprintln!("[DIAG]   Divide Config (0x3E0): {:#010x}", divide);
		graphics::kprintln!("[DIAG]   Initial Count (0x380): {:#010x}", initial_count);
		graphics::kprintln!("[DIAG]   Processor Priority (0x30): {:#010x}", lvr);

		if (spurious >> 8) & 1 == 0 {
			graphics::kprintln!("[DIAG]   >> APIC IS DISABLED — root cause found");
		}
		if (lvt_timer >> 16) & 1 == 1 {
			graphics::kprintln!("[DIAG]   >> Timer LVT is MASKED — root cause found");
		}
		if initial_count == 0 {
			graphics::kprintln!("[DIAG]   >> Initial count is 0 — timer may not be running");
		}

		graphics::kprintln!("[DIAG] System will halt. Check APIC config above.");
	} else {
		graphics::kprintln!("[DIAG] Timer OK ({} ticks during spin)", delta);

		/* --- Scheduler probe --- */
		let rq = task::scheduler::get_per_cpu_run_queue(0);
		let queue = rq.lock();
		let queue_len = queue.len();
		let current_name: &str = queue
			.current
			.as_ref()
			.map(|t| t.lock().name)
			.unwrap_or("none");

		graphics::kprintln!(
			"[DIAG] Scheduler: queue_len={} current={}",
			queue_len,
			current_name
		);

		if queue_len == 0 {
			graphics::kprintln!("[DIAG] *** RUN QUEUE EMPTY — no task was spawned ***");
			graphics::kprintln!("[DIAG] Boot payload likely failed (no storage detected)");
		} else {
			graphics::kprintln!("[DIAG] {} task(s) queued — waiting for context switch", queue_len);
		}
	}

	graphics::kprintln!("[DIAG] --- Verification complete ---");
	graphics::kprintln!("");
}
