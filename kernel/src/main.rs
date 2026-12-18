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
mod power;
pub mod les_bridge;
pub mod pipe;
pub mod process;
pub mod smp;
pub mod stdio;
pub mod procfs;
mod syscall;
mod init;

use core::panic::PanicInfo;
use hal::serial_println;
use limine::request::MemoryMapRequest;
use task::init_executor;
use util::panic::halt_loop;
use x86_64::instructions::hlt;

/* Single source of truth for the kernel version shown at boot. */
pub const VERSION: &str = "0.0.8";

/* Limine protocol requests */
static MMAP_REQ: MemoryMapRequest = MemoryMapRequest::new();

/*
 * panic - Kernel panic handler
 * @info: Panic information containing location and message
 *
 * Handles kernel panics by printing diagnostic information and halting.
 */
#[panic_handler]
pub fn panic(info: &PanicInfo) -> ! {
	x86_64::instructions::interrupts::without_interrupts(|| {
		if let Some(mut console) = graphics::console::KERNEL_TTY.try_lock() {
			if let Some(tty) = console.as_mut() {
				use core::fmt::Write;
				let _ = writeln!(tty, "\n[KERNEL PANIC] {}", info);
			}
		}
	});
	serial_println!("[KERNEL PANIC]");
	if let Some(loc) = info.location() {
		serial_println!("Location: {}:{}", loc.file(), loc.line());
	} else {
		serial_println!("Failed to get location information");
	}

	halt_loop();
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

	/* Initialize Global Descriptor Table */
	gdt::init();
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

	/* Initialize PS/2 keyboard controller (must happen before interrupts) */
	serial_println!("Initializing PS/2 keyboard...");
	unsafe { init::cpu::init_ps2_keyboard(); }
	/* Enable interrupts globally */
	x86_64::instructions::interrupts::enable();

	init_executor();

	/* ------------------------------------------------------------------ */
	/* Phase 1: Memory initialization                                       */
	/* ------------------------------------------------------------------ */
	serial_println!("Phase 1: init_memory...");
	let mem = unsafe { init::memory::init_memory(&MMAP_REQ) };
	let _platform_topology = unsafe {
		init::acpi::discover(&MMAP_REQ, mem.phys_mem_offset.as_u64())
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

	graphics::kprintln!("Timer: LAPIC ~625 Hz started");
	graphics::kprintln!("");
	graphics::kprintln!("Serix OS v{} ready.", VERSION);

	/* Idle loop — timer interrupts drive preemptive scheduling */
	loop {
		hlt();
	}
}
