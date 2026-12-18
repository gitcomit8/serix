#![no_std]
#![no_main]

extern crate alloc;
use alloc::vec::Vec;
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
		/* No command allocations survive an iteration. */
		heap::HEAP_POS.store(0, core::sync::atomic::Ordering::Relaxed);
		print!("rsh> ");
		let Some(line) = io::read_line() else { exit(0) };
		let mut words = line.split_whitespace();
		let Some(cmd) = words.next() else { continue };
		match cmd {
			"exit" => exit(words.next().and_then(|s| s.parse().ok()).unwrap_or(0)),
			"echo" if words.clone().next() == Some("$?") => {
				println!("{}", status);
				status = 0;
			}
			"clear" => {
				print!("\x1b[2J\x1b[H");
				status = 0;
			}
			"shutdown" | "reboot" => {
				let action = if cmd == "shutdown" {
					PowerAction::Shutdown
				} else {
					PowerAction::Reboot
				};
				if words.next().is_some() || serix_power(ROOT_CAP, action) < 0 {
					println!("{} failed", cmd);
					status = 1;
				}
			}
			"help" => println!(
				"clear, shutdown, reboot, ls, cat, echo, run PROGRAM [args], exit [status]"
			),
			_ => {
				let command = if cmd == "run" {
					words.next().unwrap_or("")
				} else {
					cmd
				};
				status = run(command, words.collect());
			}
		}
	}
}

/* run - Resolve a single program name and decode its wait status. */
fn run(command: &str, args: Vec<&str>) -> i32 {
	if !command.is_empty() && !command.contains('/') && args.len() < 16 {
		for dir in SEARCH_DIRS {
			let mut argv = alloc::vec![command];
			argv.extend(args.iter().copied());
			let pid = spawn_at(dir, command, &argv, &[]);
			if pid > 0 {
				let (_, status) = serix_wait(pid);
				return status >> 8;
			}
		}
	}
	println!("not found");
	127
}
