/*
 * i8042 keyboard initialization and bounded polling. PS/2 keyboards send
 * Set 2 scancodes; controller translation supplies Set 1 to the console.
 */

use core::sync::atomic::{AtomicBool, Ordering};
use hal::io::{inb, outb};
use spin::Mutex;

const STATUS: u16 = 0x64;
const DATA: u16 = 0x60;
const OUTPUT_FULL: u8 = 1;
const INPUT_FULL: u8 = 2;
const AUX_OR_ERROR: u8 = 0xe0;
const IRQ1: u8 = 1;
const IRQ12: u8 = 2;
const FIRST_CLOCK_DISABLED: u8 = 1 << 4;
const SECOND_CLOCK_DISABLED: u8 = 1 << 5;
const TRANSLATION: u8 = 1 << 6;
const MAX_POLLS: usize = 2_000_000;

static READY: AtomicBool = AtomicBool::new(false);
static CONTROLLER: Mutex<()> = Mutex::new(());

fn wait_input() -> Result<(), &'static str> {
	for _ in 0..MAX_POLLS {
		let status = unsafe { inb(STATUS) };
		if status == 0xff {
			return Err("i8042 controller absent");
		}
		if status & INPUT_FULL == 0 {
			return Ok(());
		}
		core::hint::spin_loop();
	}
	Err("i8042 command timeout")
}

fn command(value: u8) -> Result<(), &'static str> {
	wait_input()?;
	unsafe { outb(STATUS, value) };
	Ok(())
}

fn data(value: u8) -> Result<(), &'static str> {
	wait_input()?;
	unsafe { outb(DATA, value) };
	Ok(())
}

/* Ignore auxiliary bytes and bytes with parity/timeout errors. */
fn response() -> Result<u8, &'static str> {
	for _ in 0..MAX_POLLS {
		let status = unsafe { inb(STATUS) };
		if status == 0xff {
			return Err("i8042 controller absent");
		}
		if status & OUTPUT_FULL != 0 {
			let byte = unsafe { inb(DATA) };
			if status & AUX_OR_ERROR == 0 {
				return Ok(byte);
			}
		}
		core::hint::spin_loop();
	}
	Err("i8042 response timeout")
}

fn drain() {
	for _ in 0..64 {
		let status = unsafe { inb(STATUS) };
		if status == 0xff || status & OUTPUT_FULL == 0 {
			break;
		}
		let _ = unsafe { inb(DATA) };
	}
}

fn config(value: u8) -> Result<(), &'static str> {
	command(0x60)?;
	data(value)
}

/* Device commands require an ACK; resend only when the device requests it. */
fn keyboard_command(value: u8) -> Result<(), &'static str> {
	for _ in 0..3 {
		data(value)?;
		match response()? {
			0xfa => return Ok(()),
			0xfe => continue,
			_ => return Err("keyboard rejected command"),
		}
	}
	Err("keyboard resend limit")
}

fn configure(irq: bool) -> Result<(), &'static str> {
	command(0xad)?;
	command(0xa7)?;
	drain();
	command(0x20)?;
	let original = response()?;
	let quiet = (original | SECOND_CLOCK_DISABLED) & !(IRQ1 | IRQ12 | TRANSLATION);
	config(quiet)?;
	command(0xae)?;

	keyboard_command(0xf5)?; // Disable scanning during configuration.
	keyboard_command(0xf0)?;
	keyboard_command(2)?; // Set 2; the controller translates to Set 1.
	let translated = (quiet | TRANSLATION) & !FIRST_CLOCK_DISABLED;
	config(translated)?;
	keyboard_command(0xf4)?; // Enable scanning and consume its ACK before enabling IRQ.
	config(translated | if irq { IRQ1 } else { 0 })?;
	Ok(())
}

/* Initialize only when the firmware advertises i8042 or its presence is unknown. */
pub fn initialize(irq: bool) -> Result<(), &'static str> {
	x86_64::instructions::interrupts::without_interrupts(|| {
		let _controller = CONTROLLER.lock();
		let result = configure(irq);
		if result.is_ok() {
			READY.store(true, Ordering::Release);
		} else {
			let _ = command(0xad);
		}
		result
	})
}

pub fn is_ready() -> bool {
	READY.load(Ordering::Acquire)
}

/* Both IRQ1 and console polling drain the same controller without racing. */
pub fn poll() {
	if !READY.load(Ordering::Acquire) {
		return;
	}
	x86_64::instructions::interrupts::without_interrupts(|| {
		let Some(_controller) = CONTROLLER.try_lock() else {
			return;
		};
		for _ in 0..32 {
			let status = unsafe { inb(STATUS) };
			if status == 0xff || status & OUTPUT_FULL == 0 {
				break;
			}
			let byte = unsafe { inb(DATA) };
			if status & AUX_OR_ERROR == 0 {
				super::handle_scancode(byte);
			}
		}
	});
}
