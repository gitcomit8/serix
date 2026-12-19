
/*
 * ap_init_callback - Limine callback for each AP
 *
 * Called by Limine when an AP is booted. Each AP reads its CPU index
 * from the Cpu.extra field (set by BSP during registration), initializes
 * per-CPU data, allocates a kernel stack, sets up the scheduler, and
 * enters the idle loop.
 *
 * Uses AP_READY flag for synchronization: APs spin-wait until the BSP
 * signals that kernel initialization is complete.
 *
 * NOTE: This function must NEVER RETURN.
 */
use x86_64::structures::idt::InterruptStackFrame;
use hal::serial_println;
use crate::gdt::{init_per_cpu, set_kernel_stack};
use crate::smp;

#[unsafe(no_mangle)]
pub extern "C" fn ap_init_callback(cpu: &limine::mp::Cpu) -> ! {
    use core::arch::asm;
    use crate::gdt::{init_per_cpu, set_kernel_stack, PER_CPU_DATA};
    use task::scheduler;

    /* CPU index set by BSP in Cpu.extra */
    let cpu_id = cpu.extra.load(core::sync::atomic::Ordering::Relaxed) as usize;

	/* Select the BSP's APIC mode on this CPU before any APIC register access. */
	if !unsafe { apic::enable_current_cpu() } {
		hal::serial_println!("AP startup stopped: local APIC mode mismatch");
		x86_64::instructions::interrupts::disable();
		loop { x86_64::instructions::hlt(); }
	}

	/*
	 * Enable x87/SSE on this CPU (CR0.MP, CR4.OSFXSR, CR4.OSXMMEXCPT).
	 * The BSP does the same in _start(); FXSAVE and FXRSTOR raise #UD
	 * without CR4.OSFXSR, so a task that migrates here must find the
	 * same state the context switch assumes.
	 */
    hal::cpu::enable_sse();

	/* Mask timer interrupt — prevent premature timer IRQ before init complete */
    unsafe { apic::timer::mask_timer() };

    /* Wait for BSP to signal kernel init is complete */
    while !unsafe { smp::AP_READY_PTR.load(core::sync::atomic::Ordering::Acquire) } {
        core::hint::spin_loop();
    }

    /* Initialize per-CPU data */
    unsafe {
        init_per_cpu(cpu_id);
    }

    /* Allocate a kernel stack for this AP */
    let stack_top = memory::kstack::alloc_kernel_stack(4096)
        .expect("Failed to allocate AP kernel stack");

    /* Set kernel stack and TSS.RSP0 */
    set_kernel_stack(stack_top);

    /* Initialize scheduler for this CPU */
    unsafe {
        scheduler::init(core::ptr::addr_of!(PER_CPU_DATA) as usize, cpu_id as u8);
    }
	let core_info = hal::topology::get_core_type_info();
	serial_println!(
		"[CPU] logical={} apic={} core_type={:?} leaf_1a={} raw={:#04x}",
		cpu_id,
		cpu.lapic_id,
		core_info.kind,
		core_info.leaf_supported,
		core_info.raw_type
	);

    /* Enable interrupts for this AP */
    x86_64::instructions::interrupts::enable();
	let _ = apic::ipi::set_cpu_online(cpu_id);

    /* Unmask timer interrupt — now safe to receive timer IRQs */
    unsafe { apic::timer::unmask_timer() };

    /* Mark this AP as ready in the SMP module */
    unsafe { smp::set_ap_ready(cpu_id as u8) };

    serial_println!("AP {} initialized, entering idle loop", cpu_id);

    /* Enter idle loop — timer interrupts drive preemptive scheduling */
    loop {
        crate::process::reap_orphans();
        x86_64::instructions::hlt();
    }
}



/*
 * keyboard_interrupt_handler - Handle keyboard interrupts (IRQ 1, vector 33)
 * @_stack_frame: Interrupt stack frame (unused)
 *
 * Reads scancode from keyboard controller and sends EOI to APIC.
 * Defined here (not in idt module) to avoid circular dependency with apic.
 */
pub extern "x86-interrupt" fn keyboard_interrupt_handler(_stack_frame: InterruptStackFrame) {
    use x86_64::instructions::port::Port;

    /* Read scancode from keyboard data port (0x60) */
    let mut port = Port::new(0x60);
    let scancode: u8 = unsafe { port.read() };

    /* Process the scancode via keyboard module */
    keyboard::handle_scancode(scancode);

    /* Send End of Interrupt to Local APIC */
    unsafe {
        apic::send_eoi();
    }
}


/*
 * init_ps2_keyboard - Initialize PS/2 keyboard controller
 *
 * Enables the PS/2 keyboard and clears any stale data in the buffer.
 * Required for keyboard interrupts to function properly.
 */
pub unsafe fn init_ps2_keyboard() {
    use core::arch::x86_64::_mm_pause;

    /* Small spin delay to let PS/2 controller process commands. */
    fn delay_ps2() {
        for _ in 0..100 {
            _mm_pause();
        }
    }

    /* Read from an I/O port using inline assembly. */
    #[inline]
    unsafe fn io_in(port: u16) -> u8 {
        let val: u8;
        core::arch::asm!(
            "in al, dx",
            in("dx") port,
            out("al") val,
            options(preserves_flags, nostack),
        );
        val
    }

    /* Write to an I/O port using inline assembly. */
    #[inline]
    unsafe fn io_out(port: u16, val: u8) {
        core::arch::asm!(
            "out dx, al",
            in("dx") port,
            in("al") val,
            options(preserves_flags, nostack),
        );
    }

    /* Wait for command buffer to be empty (bit 2 = 0). */
    fn wait_cmd_ready() {
        for _ in 0..10_000 {
            let status: u8 = unsafe { io_in(0x64) };
            if status & 0x02 == 0 {
                return;
            }
            _mm_pause();
        }
    }

    /* Wait for output buffer to have data (bit 0 = 1). */
    fn wait_output_ready() {
        for _ in 0..10_000 {
            let status: u8 = unsafe { io_in(0x64) };
            if status & 0x01 != 0 {
                return;
            }
            _mm_pause();
        }
    }

    /* Drain any pending output */
    for _ in 0..1000 {
        let status: u8 = unsafe { io_in(0x64) };
        if status & 0x01 != 0 {
            let _ = unsafe { io_in(0x60) };
            break;
        }
        _mm_pause();
    }

    /* Controller self-test (0xAA) → expect 0x55 */
    wait_cmd_ready();
    unsafe { io_out(0x64, 0xAA) };
    delay_ps2();
    wait_output_ready();
    let st_result: u8 = unsafe { io_in(0x60) };
    if st_result != 0x55 {
        serial_println!("[PS/2] Self-test failed: {:#04x}", st_result);
        graphics::kprintln!("[PS/2] Self-test FAILED ({:#04x}) — no keyboard on this hardware", st_result);
    } else {
        graphics::kprintln!("[PS/2] Controller self-test OK");
    }

    /* Disable keyboard (0xAD) */
    wait_cmd_ready();
    unsafe { io_out(0x64, 0xAD) };
    delay_ps2();

    /* Enable keyboard interface (0xAE) */
    wait_cmd_ready();
    unsafe { io_out(0x64, 0xAE) };
    delay_ps2();

    /* Read the 8042 configuration byte (0x20). Bit 0 enables IRQ1;
     * bit 4 disables the first-port clock when set. */
    wait_cmd_ready();
    unsafe { io_out(0x64, 0x20) };
    delay_ps2();
    wait_output_ready();
    let config: u8 = unsafe { io_in(0x60) };
    let configured = (config | 0x01) & !0x10;

    /* Explicitly enable IRQ1 and the keyboard clock in the controller. */
    wait_cmd_ready();
    unsafe { io_out(0x64, 0x60) };
    delay_ps2();
    wait_cmd_ready();
    unsafe { io_out(0x60, configured) };
    delay_ps2();
    wait_cmd_ready();
    unsafe { io_out(0x64, 0x20) };
    delay_ps2();
    wait_output_ready();
    let verified: u8 = unsafe { io_in(0x60) };
    if verified & 0x01 == 0 || verified & 0x10 != 0 {
        serial_println!(
            "[PS/2] IRQ1/clock configuration not applied: {:#04x}",
            verified
        );
    }

    /* Tell the keyboard device to start scanning and verify its ACK.
     * The controller's 0xAE command enables the port, but is not the
     * keyboard's Enable Scanning command. */
    wait_cmd_ready();
    unsafe { io_out(0x60, 0xF4) };
    let mut ack = None;
    for _ in 0..100_000 {
        let status: u8 = unsafe { io_in(0x64) };
        if status & 0x01 != 0 {
            ack = Some(unsafe { io_in(0x60) });
            break;
        }
        _mm_pause();
    }
    match ack {
        Some(0xFA) => {
            graphics::kprintln!("[PS/2] Keyboard ACK (0xFA) — input should work");
        }
        Some(byte) => {
            serial_println!("[PS/2] Enable scanning failed: {:#04x}", byte);
            graphics::kprintln!("[PS/2] Enable scanning FAILED ({:#04x})", byte);
        }
        None => {
            serial_println!("[PS/2] Enable scanning timed out (no response)");
            graphics::kprintln!("[PS/2] No keyboard response — PS/2 absent on this hardware");
        }
    }
}

