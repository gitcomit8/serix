/*
 * Interrupt Descriptor Table (IDT) Setup
 *
 * Configures CPU exception handlers and device interrupt handlers.
 * Provides a global IDT for handling faults, traps, and interrupts.
 */

#![feature(abi_x86_interrupt)]
#![no_std]

use core::cell::UnsafeCell;
use hal::serial_println;
use lazy_static::lazy_static;
use util::panic::oops;
use x86_64::structures::idt::{InterruptDescriptorTable, InterruptStackFrame, PageFaultErrorCode};

/*
 * struct IdtWrapper - Thread-safe IDT wrapper
 * @idt: The actual interrupt descriptor table
 * @loaded: Flag indicating whether IDT has been loaded into CPU
 *
 * Wraps IDT in UnsafeCell to allow mutable access from static context.
 */
struct IdtWrapper {
	idt: UnsafeCell<InterruptDescriptorTable>,
	loaded: UnsafeCell<bool>,
}

unsafe impl Sync for IdtWrapper {}

/* Global IDT instance with default exception handlers */
lazy_static! {
	static ref IDT: IdtWrapper = {
		let mut idt = InterruptDescriptorTable::new();
		idt.invalid_opcode.set_handler_fn(invalid_opcode_handler);
		idt.divide_error.set_handler_fn(divide_by_zero_handler);
		idt.page_fault.set_handler_fn(page_fault_handler);
		idt.double_fault.set_handler_fn(double_fault_handler);
		idt.general_protection_fault.set_handler_fn(gpf_handler);
		idt.invalid_tss.set_handler_fn(invalid_tss_handler);
		idt.segment_not_present.set_handler_fn(segment_not_present_handler);
		idt.stack_segment_fault.set_handler_fn(stack_segment_fault_handler);
		/* Keyboard handler (IRQ 1, vector 33) is registered by kernel module */
		IdtWrapper {
			idt: UnsafeCell::new(idt),
			loaded: UnsafeCell::new(false),
		}
	};
}

/* user_fault - Terminate a faulting user task, preserving kernel diagnostics. */
fn user_fault(stack: &InterruptStackFrame, status: i32) {
	if stack.code_segment.rpl() == x86_64::PrivilegeLevel::Ring3 {
		if let Some(exit) = task::USER_FAULT_HOOK.get() {
			serial_println!("[fault] user task {} at {:?}", task::scheduler::current_task_id(),
				stack.instruction_pointer);
			exit(status);
		}
	}
}

extern "x86-interrupt" fn invalid_opcode_handler(stack: InterruptStackFrame) {
	user_fault(&stack, 132);
	oops("Invalid opcode");
}

/*
 * divide_by_zero_handler - Handle division by zero exception
 * @_stack: Interrupt stack frame (unused)
 */
extern "x86-interrupt" fn divide_by_zero_handler(_stack: InterruptStackFrame) {
	user_fault(&_stack, 136);
	oops("Divide by Zero exception");
}

/*
 * page_fault_handler - Handle page fault exception
 * @stack: Interrupt stack frame with fault information
 * @err: Page fault error code
 *
 * Checks if the faulting address is in a VMA. If so, delegates to
 * memory::vma::handle_page_fault for demand paging or CoW.
 * Otherwise, prints diagnostic information and halts.
 */
extern "x86-interrupt" fn page_fault_handler(stack: InterruptStackFrame, err: PageFaultErrorCode) {
	/* Read CR2 to get faulting address */
	let cr2: u64;
	unsafe {
		core::arch::asm!("mov {}, cr2", out(reg) cr2);
	}
	let fault_addr = x86_64::VirtAddr::new(cr2);
	let write = err.contains(PageFaultErrorCode::CAUSED_BY_WRITE);

	/* Try to handle as a VMA page fault (demand paging / CoW) */
	if let Some(task_arc) = task::scheduler::current_task_arc() {
		let vmas = task_arc.lock().address_space.as_ref().map(|space| space.vmas.clone());
		if let Some(vmas) = vmas {
			if memory::vma::handle_page_fault(&vmas, fault_addr, write).is_ok() { return; }
		}
	}

	user_fault(&stack, 139);
	serial_println!(
		"Page fault at instruction pointer: {:#x}",
		stack.instruction_pointer.as_u64()
	);
	serial_println!("Page fault address: {:#x}", cr2);
	serial_println!("Error Code: {:?}", err);

	oops("Page fault exception");
}

/*
 * double_fault_handler - Handle double fault exception
 * @_stack: Interrupt stack frame
 * @_err: Error code
 *
 * Double faults are critical errors that occur when handling another exception.
 */
extern "x86-interrupt" fn double_fault_handler(_stack: InterruptStackFrame, _err: u64) -> ! {
	serial_println!(
		"Double fault at instruction pointer: {:#x}",
		_stack.instruction_pointer.as_u64()
	);
	panic!("Double fault exception");
}

/*
 * gpf_handler - Handle general protection fault
 * @stack: Interrupt stack frame
 * @err: Error code (selector index or 0 for invalid opcode)
 *
 * GPF often occurs during ring 3 entry with bad segment selectors.
 */
extern "x86-interrupt" fn gpf_handler(stack: InterruptStackFrame, err: u64) {
	user_fault(&stack, 139);
	serial_println!(
		"General Protection Fault at instruction pointer: {:#x}",
		stack.instruction_pointer.as_u64()
	);
	serial_println!("Error code: {:#x}", err);
	serial_println!("RSP: {:#x}, RBP: {:#x}", stack.stack_pointer.as_u64(), 0u64);

	/* Read segment registers */
	let cs: u64;
	let ss: u64;
	unsafe {
		core::arch::asm!("mov {}, cs", out(reg) cs);
		core::arch::asm!("mov {}, ss", out(reg) ss);
	}
	serial_println!("CS: {:#x}, SS: {:#x}", cs, ss);

	oops("General Protection Fault");
}

/*
 * invalid_tss_handler - Handle invalid TSS fault
 * @stack: Interrupt stack frame
 * @err: Error code
 */
extern "x86-interrupt" fn invalid_tss_handler(stack: InterruptStackFrame, err: u64) {
	serial_println!(
		"Invalid TSS at instruction pointer: {:#x}",
		stack.instruction_pointer.as_u64()
	);
	serial_println!("Error code: {:#x}", err);
	oops("Invalid TSS");
}

/*
 * segment_not_present_handler - Handle segment not present fault
 * @stack: Interrupt stack frame
 * @err: Error code
 */
extern "x86-interrupt" fn segment_not_present_handler(stack: InterruptStackFrame, err: u64) {
	serial_println!(
		"Segment Not Present at instruction pointer: {:#x}",
		stack.instruction_pointer.as_u64()
	);
	serial_println!("Error code: {:#x}", err);
	oops("Segment Not Present");
}

/*
 * stack_segment_fault_handler - Handle stack segment fault
 * @stack: Interrupt stack frame
 * @err: Error code
 */
extern "x86-interrupt" fn stack_segment_fault_handler(stack: InterruptStackFrame, err: u64) {
	serial_println!(
		"Stack Segment Fault at instruction pointer: {:#x}",
		stack.instruction_pointer.as_u64()
	);
	serial_println!("Error code: {:#x}", err);
	oops("Stack Segment Fault");
}

/*
 * init_idt - Initialize and load the IDT
 *
 * Loads the IDT into the CPU and marks it as loaded.
 */
pub fn init_idt() {
	load_current_cpu();
	unsafe {
		*IDT.loaded.get() = true;
	}
}

/* Load the BSP-configured table without rewriting its shared initialization flag. */
pub fn load_current_cpu() {
	unsafe { (*IDT.idt.get()).load() };
}

/*
 * register_interrupt_handler - Register a custom interrupt handler
 * @vector: Interrupt vector number (0-255)
 * @handler: Handler function to register
 *
 * Dynamically registers an interrupt handler for the specified vector.
 * Reloads the IDT if it was already loaded.
 */
pub fn register_interrupt_handler(
	vector: u8,
	handler: extern "x86-interrupt" fn(InterruptStackFrame),
) {
	unsafe {
		let idt = &mut *IDT.idt.get();
		idt[vector].set_handler_fn(handler);

		/* Reload IDT if already loaded */
		if *IDT.loaded.get() {
			idt.load();
		}
	}
}
