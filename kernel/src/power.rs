/* Firmware power controls shared by the interactive shell and recovery console. */
use spin::Once;

static FADT: Once<acpi::Fadt> = Once::new();

pub fn init(table: acpi::Fadt) {
	FADT.call_once(|| table);
}

pub enum Action {
	Shutdown,
	Reboot,
}

/* request - Issue one platform power transition. A working device never returns. */
pub fn request(action: Action) -> Result<(), &'static str> {
	let table = FADT.get().ok_or("ACPI power controls unavailable")?;
	match action {
		Action::Shutdown => {
			/* QEMU Q35 uses SLP_TYP 0 for S5. Other platforms require AML _S5. */
			if table.pm1a_control_block != 0x604 || table.pm1a_control_length != 2 {
				return Err("unsupported ACPI sleep control");
			}
			announce("Shutting down");
			unsafe {
				let control = hal::inw(0x604);
				hal::outw(0x604, (control & !(7 << 10)) | (1 << 13));
			}
		}
		Action::Reboot => {
			let (Some(reg), Some(value)) = (table.reset_register, table.reset_value) else {
				return Err("ACPI reset unavailable");
			};
			if reg.space_id != 1
				|| reg.bit_width != 8
				|| reg.bit_offset != 0
				|| !matches!(reg.access_size, 0 | 1)
				|| !(1..=65535).contains(&reg.address)
			{
				return Err("unsupported ACPI reset register");
			}
			announce("Rebooting");
			unsafe { hal::outb(reg.address as u16, value) };
		}
	}
	for _ in 0..100_000 {
		core::hint::spin_loop();
	}
	Err("power request failed")
}

fn announce(message: &str) {
	hal::serial_println!("[power] {}", message);
	graphics::kprintln!("{}", message);
}
