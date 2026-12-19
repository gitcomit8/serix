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
			write(STDOUT_CAP, name);
			println!();
			entries = &entries[len..];
		}
	}
}

extern "C" fn main(rsp: usize) -> ! {
	unsafe { capture_args(rsp) };
	let name = argument(0).unwrap().rsplit('/').next().unwrap();
	match name {
		"hello" => println!("Hello, {}! argc={}", argument(1).unwrap_or("world"), argc()),
		"echo" => {
			for i in 1..argc() {
				if i > 1 {
					print!(" ");
				}
				print!("{}", argument(i).unwrap());
			}
			println!();
		}
		"ls" | "cat" => {
			let show_ino = name == "ls" && argument(1) == Some("-i");
			let path = argument(if show_ino { 2 } else { 1 });
			let cap = if name == "cat" && path.is_none() {
				STDIN_CAP
			} else {
				let path = path.unwrap_or("/");
				let fd = serix_open(ROOT_CAP, path);
				if fd < 0 { println!("{}: not found", path); exit(1); }
				Handle::result(fd).unwrap().cap()
			};
			if name == "ls" {
				list(cap, show_ino);
			} else {
				let mut buf = [0; 512];
				loop {
					let n = read(cap, &mut buf);
					if n > buf.len() {
						exit(1);
					}
					if n == 0 {
						break;
					}
					write(STDOUT_CAP, &buf[..n]);
				}
			}
		}
		_ => println!("core: invoke as ls, cat or echo"),
	}
	exit(0)
}
