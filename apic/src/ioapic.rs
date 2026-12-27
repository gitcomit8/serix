/*
 * I/O APIC Driver
 *
 * Provides interrupt routing from external devices to Local APICs.
 */

/* I/O APIC base address in memory */
use core::sync::atomic::{AtomicU64, Ordering};

static IOAPIC_BASE: AtomicU64 = AtomicU64::new(0xFEC00000);
pub fn set_base(addr: u64) {
	IOAPIC_BASE.store(addr, Ordering::Relaxed);
}

/*
 * ioapic_reg - Get pointer to I/O APIC register
 * @offset: Register offset from base address
 *
 * Returns a pointer to the specified I/O APIC register.
 */
fn ioapic_reg(offset: u32) -> *mut u32 {
	(IOAPIC_BASE.load(Ordering::Relaxed) + offset as u64) as *mut u32
}

/*
 * ioapic_read - Read from I/O APIC register
 * @reg: Register number to read
 *
 * Returns the value of the specified register.
 */
unsafe fn ioapic_read(reg: u32) -> u32 {
	ioapic_reg(0x00).write_volatile(reg);
	ioapic_reg(0x10).read_volatile()
}

/*
 * ioapic_write - Write to I/O APIC register
 * @reg: Register number to write
 * @value: Value to write
 */
unsafe fn ioapic_write(reg: u32, value: u32) {
	ioapic_reg(0x00).write_volatile(reg);
	ioapic_reg(0x10).write_volatile(value);
}

/*
 * map_irq - Map IRQ line to interrupt vector
 * @irq: IRQ line number
 * @vector: Interrupt vector to map to
 *
 * Routes the specified IRQ to the given interrupt vector and unmasks it.
 * I/O APIC Redirection Entry format (lower 32 bits):
 * - Bits 0-7: Vector
 * - Bits 8-10: Delivery Mode (000 = Fixed)
 * - Bit 11: Destination Mode (0 = Physical)
 * - Bit 12: Delivery Status (read-only)
 * - Bit 13: Polarity (0 = Active High)
 * - Bit 14: Remote IRR (read-only)
 * - Bit 15: Trigger Mode (0 = Edge)
 * - Bit 16: Mask (0 = Enabled, 1 = Disabled)
 * - Bits 17-31: Reserved
 */
pub unsafe fn map_irq(irq: u8, vector: u8) {
	let reg = 0x10 + (irq as u32 * 2);
	/* Set vector; explicitly clear mask bit (bit 16 = 0 → unmasked) */
	let low = (vector as u32) & !(1 << 16);
	ioapic_write(reg, low);
	/* Upper 32 bits: destination (0 = BSP/CPU 0) */
	ioapic_write(reg + 1, 0);
}

/* Route a MADT-described ISA interrupt, respecting polarity, trigger and BSP APIC ID. */
pub unsafe fn route_isa_irq(base: u64, pin: u32, vector: u8, apic_id: u32, flags: u16) -> bool {
	if apic_id > 255 || pin > 119 || flags & 3 == 2 || (flags >> 2) & 3 == 2 {
		return false;
	}
	let select = base as *mut u32;
	let window = (base + 0x10) as *mut u32;
	select.write_volatile(1);
	let maximum = (window.read_volatile() >> 16) & 0xff;
	if pin > maximum {
		return false;
	}
	let register = 0x10 + pin * 2;
	let polarity = if flags & 3 == 3 { 1 << 13 } else { 0 };
	let trigger = if (flags >> 2) & 3 == 3 { 1 << 15 } else { 0 };
	let low = vector as u32 | polarity | trigger;
	select.write_volatile(register);
	window.write_volatile(low | (1 << 16));
	select.write_volatile(register + 1);
	window.write_volatile(apic_id << 24);
	select.write_volatile(register);
	window.write_volatile(low);
	true
}

/* Keep the keyboard route masked until ACPI and BSP destination are known. */
pub unsafe fn init_ioapic() {
	let old = ioapic_read(0x12);
	ioapic_write(0x12, old | (1 << 16));
	map_irq(0, 32);
}
