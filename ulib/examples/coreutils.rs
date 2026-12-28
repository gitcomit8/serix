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

fn argument(i: usize) -> Option<&'static str> {
	core::str::from_utf8(arg(i)?).ok()
}

/* list - Decode the kernel's aligned dirent64 records. */
fn list(cap: CapabilityRef, show_ino: bool) {
	let mut buf = [0; 1024];
	loop {
		let n = serix_getdents(cap, &mut buf);
		if n < 0 {
			exit(1);
		}
		if n == 0 {
			return;
		}
		let mut entries = &buf[..n as usize];
		while !entries.is_empty() {
			let len = u16::from_le_bytes(entries[16..18].try_into().unwrap()) as usize;
			let name = entries[19..len].split(|b| *b == 0).next().unwrap();
			if show_ino {
				print!("{} ", u64::from_le_bytes(entries[..8].try_into().unwrap()));
			}
			output(name);
			println!();
			entries = &entries[len..];
		}
	}
}

/* Open a file relative to the caller's working-directory hint. */
fn open_input(path: Option<&str>) -> CapabilityRef {
	let Some(path) = path else { return STDIN_CAP };
	let Some(full) = paths::normalize(getenv("PWD").unwrap_or("/"), path) else {
		println!("{}: invalid path", path);
		exit(1);
	};
	match Handle::result(serix_open(ROOT_CAP, &full)) {
		Ok(handle) => handle.cap(),
		Err(_) => {
			println!("{}: not found", path);
			exit(1);
		}
	}
}

fn output(mut bytes: &[u8]) {
	while !bytes.is_empty() {
		let written = write(STDOUT_CAP, bytes);
		if written <= 0 || written as usize > bytes.len() {
			exit(1);
		}
		bytes = &bytes[written as usize..];
	}
}

/* Process a byte stream in bounded chunks, keeping word state across blocks. */
fn stream(cap: CapabilityRef, count: bool) {
	let mut buf = [0; 512];
	let (mut lines, mut words, mut bytes) = (0u64, 0u64, 0u64);
	let mut in_word = false;
	loop {
		let n = read(cap, &mut buf);
		if n > buf.len() {
			exit(1);
		}
		if n == 0 {
			break;
		}
		if count {
			bytes += n as u64;
			for &byte in &buf[..n] {
				lines += (byte == b'\n') as u64;
				if byte.is_ascii_whitespace() {
					in_word = false;
				} else if !in_word {
					words += 1;
					in_word = true;
				}
			}
		} else {
			output(&buf[..n]);
		}
	}
	if count {
		println!("{} {} {}", lines, words, bytes);
	}
}

extern "C" fn main(rsp: usize) -> ! {
	unsafe { capture_args(rsp) };
	let name = argument(0).unwrap().rsplit('/').next().unwrap();
	match name {
		"hello" => println!("Hello, {}! argc={}", argument(1).unwrap_or("world"), argc()),
		"sync" => {
			if serix_fsync(STDOUT_CAP) != 0 { exit(1); }
			println!("synced");
		}
		"echo" => {
			for i in 1..argc() {
				if i > 1 {
					output(b" ");
				}
				output(argument(i).unwrap().as_bytes());
			}
			output(b"\n");
		}
		"env" => {
			for index in 0..64 {
				let Some(entry) = env(index) else { break };
				output(entry);
				output(b"\n");
			}
		}
		"ticks" => println!("{}", serix_clock_ticks()),
		"sleep" => {
			let Some(ticks) = argument(1).and_then(|value| value.parse::<u64>().ok()) else {
				println!("usage: sleep TICKS");
				exit(2);
			};
			let start = serix_clock_ticks();
			if argc() != 2 || serix_sleep_ticks(ticks) != 0
				|| serix_clock_ticks().saturating_sub(start) < ticks { exit(1); }
		}
		"true" => exit(0),
		"false" => exit(1),
		"ls" => {
			let show_ino = argument(1) == Some("-i");
			let path = argument(if show_ino { 2 } else { 1 }).unwrap_or(".");
			list(open_input(Some(path)), show_ino);
		}
		"cat" | "wc" => {
			if argc() > 2 {
				println!("usage: {} [FILE]", name);
				exit(2);
			}
			stream(open_input(argument(1)), name == "wc");
		}
		_ => {
			println!("core: invoke as ls, cat, echo, env, wc, ticks, sleep, true or false");
			exit(2);
		}
	}
	exit(0)
}
