/*
 * io.rs - Line-buffered stdin reader for userspace
 *
 * Provides read_line() which reads one newline-terminated line from
 * STDIN with character echo and backspace support.
 */

extern crate alloc;
use crate::{CapabilityRef, read, write as sys_write, STDIN_CAP, STDOUT_CAP};
use alloc::string::String;

/*
 * read_line - Read a line from stdin with echo
 *
 * Reads bytes one at a time from STDIN, echoing each printable byte back.
 * Handles backspace (0x08, 0x7F) by removing the last character.
 * Returns on CR or LF. Returns None if stdin yields zero bytes (EOF).
 */
pub fn read_line() -> Option<String> {
	read_line_with_idle(|| {})
}

/* Run bounded work when the terminal has no input, before yielding. */
pub fn read_line_with_idle(mut idle: impl FnMut()) -> Option<String> {
	let mut line = String::new();
	let mut buf = [0u8; 1];
	loop {
		let n = read(STDIN_CAP, &mut buf);
		if n > buf.len() {
			idle();
			crate::serix_yield();
			continue;
		}
		if n == 0 {
			return None;
		}
		match buf[0] {
			b'\r' | b'\n' => {
				sys_write(STDOUT_CAP, b"\n");
				return Some(line);
			}
			0x08 | 0x7F => {
				if !line.is_empty() {
					line.pop();
					sys_write(STDOUT_CAP, b"\x08 \x08");
				}
			}
			c => {
				if let Ok(ch) = core::str::from_utf8(&[c]) {
					line.push_str(ch);
				}
				sys_write(STDOUT_CAP, &buf[..1]);
			}
		}
	}
}
