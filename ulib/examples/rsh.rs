#![no_std]
#![no_main]

use ulib::*;

#[global_allocator]
static ALLOCATOR: heap::BumpAllocator = heap::BumpAllocator;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
	exit(1)
}

entry!(main);

/* main - Small live shell for builds without the external rsh checkout. */
extern "C" fn main(_: usize) -> ! {
	let mut status = 0;
	loop {
		print!("rsh> ");
		let Some(line) = io::read_line() else { exit(0) };
		let mut words = line.split_whitespace();
		match words.next() {
			None => continue,
			Some("exit") => exit(words.next().and_then(|s| s.parse().ok()).unwrap_or(0)),
			Some("echo") => {
				let text = line.trim().strip_prefix("echo").unwrap().trim();
				if text == "$?" { println!("{}", status); } else { println!("{}", text); }
				status = 0;
			}
			Some("help") => println!("echo, exit [status], help"),
			_ => {
				println!("not found");
				status = 127;
			}
		}
	}
}
