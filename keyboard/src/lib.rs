/*
 * lib.rs - PS/2 Keyboard Driver
 *
 * Handles keyboard input via PS/2 controller and scancode translation.
 * Uses a fixed-size ring buffer to be interrupt-safe (no heap allocations).
 */

#![no_std]

use spin::{Mutex, Once};

pub mod ps2;
pub mod usb;

use core::sync::atomic::{AtomicBool, Ordering};
static INTERRUPT: AtomicBool = AtomicBool::new(false);

pub fn clear_interrupt() {
	INTERRUPT.store(false, Ordering::Release);
}

pub fn take_interrupt() -> bool {
	if let Some(poll) = POLLER.get() {
		poll();
	}
	INTERRUPT.swap(false, Ordering::AcqRel)
}

static POLLER: Once<fn()> = Once::new();

/* Register the native host-controller poller once during boot. */
pub fn register_poller(poll: fn()) {
	POLLER.call_once(|| poll);
}

/*
 * US QWERTY scancode Set 1 to ASCII mapping table
 */
const SCANDCODE_TO_ASCII: [u8; 128] = [
	0, 27, b'1', b'2', b'3', b'4', b'5', b'6', b'7', b'8', b'9', b'0', b'-', b'=', 8, b'\t', b'q',
	b'w', b'e', b'r', b't', b'y', b'u', b'i', b'o', b'p', b'[', b']', b'\n', 0, b'a', b's', b'd',
	b'f', b'g', b'h', b'j', b'k', b'l', b';', b'\'', b'`', 0, b'\\', b'z', b'x', b'c', b'v', b'b',
	b'n', b'm', b',', b'.', b'/', 0, b'*', 0, b' ', 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
	0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
	0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];

/*
 * Ring Buffer Implementation
 * Fixed size, no allocation, interrupt safe with Mutex.
 */
const BUF_SIZE: usize = 128;

/*
 * struct RingBuffer - Fixed-size circular buffer
 * @data: Buffer array
 * @head: Write index
 * @tail: Read index
 */
pub struct RingBuffer {
	data: [u8; BUF_SIZE],
	head: usize,
	tail: usize,
}

impl RingBuffer {
	/*
	 * new - Create an empty ring buffer
	 *
	 * Return: New RingBuffer instance
	 */
	const fn new() -> Self {
		Self {
			data: [0; BUF_SIZE],
			head: 0,
			tail: 0,
		}
	}

	/*
	 * push - Add a byte to the buffer
	 * @val: Byte to add
	 *
	 * Drops the value if buffer is full.
	 */
	fn push(&mut self, val: u8) {
		let next = (self.head + 1) % BUF_SIZE;
		if next != self.tail {
			self.data[self.head] = val;
			self.head = next;
		}
	}

	/*
	 * pop - Remove and return a byte from the buffer
	 *
	 * Return: Some(byte) if buffer not empty, None otherwise
	 */
	fn pop(&mut self) -> Option<u8> {
		if self.head == self.tail {
			None
		} else {
			let val = self.data[self.tail];
			self.tail = (self.tail + 1) % BUF_SIZE;
			Some(val)
		}
	}
}

// Global static instance
static INPUT_BUF: Mutex<RingBuffer> = Mutex::new(RingBuffer::new());

/*
 * handle_scancode - Process keyboard scancode
 * @scancode: Raw scancode from keyboard controller
 *
 * Translates scancode to ASCII and buffers printable characters.
 * Ignores break codes (key release events).
 */
pub fn handle_scancode(scancode: u8) {
	use core::sync::atomic::{AtomicU8, Ordering};
	static SHIFT: AtomicU8 = AtomicU8::new(0);
	static CAPS: AtomicU8 = AtomicU8::new(0);
	static CAPS_DOWN: AtomicU8 = AtomicU8::new(0);
	static EXTENDED: AtomicU8 = AtomicU8::new(0);
	static CONTROL: AtomicU8 = AtomicU8::new(0);
	let remaining = EXTENDED.load(Ordering::Relaxed);
	if scancode & 0x7f == 0x1d && remaining <= 1 {
		let bit = 1 << remaining;
		if scancode == 0x1d {
			CONTROL.fetch_or(bit, Ordering::Relaxed);
		} else {
			CONTROL.fetch_and(!bit, Ordering::Relaxed);
		}
		EXTENDED.store(0, Ordering::Relaxed);
		return;
	}
	if remaining != 0 {
		EXTENDED.store(remaining - 1, Ordering::Relaxed);
		if remaining == 1 && scancode == 0x1c {
			push_key(b'\n');
		}
		return;
	}
	if scancode == 0xe0 || scancode == 0xe1 {
		EXTENDED.store(if scancode == 0xe0 { 1 } else { 5 }, Ordering::Relaxed);
		return;
	}
	if scancode == 0x3a {
		if CAPS_DOWN.swap(1, Ordering::Relaxed) == 0 {
			CAPS.fetch_xor(1, Ordering::Relaxed);
		}
		return;
	}
	if scancode == 0xba {
		CAPS_DOWN.store(0, Ordering::Relaxed);
		return;
	}
	let key = scancode & 0x7f;
	if key == 0x2a || key == 0x36 {
		let bit = if key == 0x2a { 1 } else { 2 };
		if scancode == key {
			SHIFT.fetch_or(bit, Ordering::Relaxed);
		} else {
			SHIFT.fetch_and(!bit, Ordering::Relaxed);
		}
		return;
	}
	if scancode & 0x80 != 0 {
		return;
	}

	if key == 0x2e && CONTROL.load(Ordering::Relaxed) != 0 {
		push_key(3);
		return;
	}

	// Translate and buffer printable characters
	if let Some(&ascii) = SCANDCODE_TO_ASCII.get(scancode as usize) {
		let shift = SHIFT.load(Ordering::Relaxed) != 0;
		let ascii = if ascii.is_ascii_lowercase() {
			if shift ^ (CAPS.load(Ordering::Relaxed) != 0) {
				ascii.to_ascii_uppercase()
			} else {
				ascii
			}
		} else if !shift {
			ascii
		} else {
			match scancode {
				2..=13 => b"!@#$%^&*()_+"[(scancode - 2) as usize],
				26 => b'{',
				27 => b'}',
				39 => b':',
				40 => b'"',
				41 => b'~',
				43 => b'|',
				51 => b'<',
				52 => b'>',
				53 => b'?',
				_ => ascii.to_ascii_uppercase(),
			}
		};
		if ascii != 0 {
			// Push to ring buffer (interrupt safe)
			push_key(ascii);
		}
	}
}

fn push_key(key: u8) {
	if key == 3 {
		INTERRUPT.store(true, Ordering::Release);
		return;
	}
	x86_64::instructions::interrupts::without_interrupts(|| INPUT_BUF.lock().push(key));
}

/*
 * pop_key - Retrieve the next key from the buffer
 *
 * Return: Some(character) if available, None if buffer empty
 */
pub fn pop_key() -> Option<u8> {
	if let Some(poll) = POLLER.get() {
		poll();
	}
	x86_64::instructions::interrupts::without_interrupts(|| INPUT_BUF.lock().pop())
}

/*
 * enable_keyboard_interrupt - Enable keyboard interrupt on legacy PIC
 *
 * Unmasks IRQ 1 on the master PIC. Used for legacy PIC mode only.
 */
pub fn enable_keyboard_interrupt() {
	unsafe {
		let mut port = x86_64::instructions::port::Port::new(0x21);
		let mask: u8 = port.read();
		port.write(mask & !0x02);
	}
}
