#![no_std]
#![no_main]
use netclient::vault;
use subtle::ConstantTimeEq;
use ulib::*;
use zeroize::{Zeroize, Zeroizing};
#[global_allocator]
static ALLOCATOR: heap::BumpAllocator = heap::BumpAllocator;
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
	exit(1)
}
entry!(main);

fn slot(slot: usize) -> CapabilityRef {
	CapabilityRef {
		slot,
		generation: 1,
	}
}

/* Consume a complete line without echo or allocation. */
fn credential(key: &[u8; 32], home: DirHandle, user: &str, save: bool) -> bool {
	print!("credential> ");
	let mut value = Zeroizing::new([0; vault::LIMIT]);
	let mut byte = [0];
	let mut n = 0usize;
	loop {
		if read(STDIN_CAP, &mut byte) != 1 {
			serix_yield();
			continue;
		}
		match byte[0] {
			b'\n' | b'\r' => break,
			8 | 127 => n = n.saturating_sub(1),
			c => {
				if n < value.len() {
					value[n] = c;
				}
				n = n.saturating_add(1);
			}
		}
	}
	byte.zeroize();
	println!();
	if n == 0 || n > value.len() {
		return false;
	}
	if save {
		vault::store(home, user, key, &value[..n]).is_ok()
	} else {
		vault::load(home, user, key).is_ok_and(|stored| {
			n == stored[0] as usize && bool::from(value[..n].ct_eq(&stored[1..=n]))
		})
	}
}

extern "C" fn main(rsp: usize) -> ! {
	unsafe {
		capture_args(rsp);
	}
	let name = core::str::from_utf8(arg(1).unwrap()).unwrap();
	let mut key = [0; 32];
	assert_eq!(read(slot(10), &mut key), 32);
	serix_close(slot(10));
	let home = DirHandle(Handle::result(((1u64 << 32) | 8) as isize).unwrap());
	println!("Logged in as {}", name);
	loop {
		print!("home> ");
		let Some(command) = io::read_line() else {
			exit(0)
		};
		let (op, rest) = command.split_once(' ').unwrap_or((&command, ""));
		match op {
			"logout" => {
				key.zeroize();
				exit(0)
			}
			"store" | "verify" => {
				let ok = credential(&key, home, name, op == "store");
				println!(
					"{}",
					if ok {
						"Credential OK"
					} else {
						"Credential denied"
					}
				);
			}
			"whoami" => println!("{}", name),
			"put" => {
				let Some((file, text)) = rest.split_once(' ') else {
					continue;
				};
				if let Ok(h) = open_output(home, file, false) {
					let ok = write(h.cap(), text.as_bytes()) == text.len() as isize
						&& serix_fsync(h.cap()) == 0;
					h.close();
					println!("{}", if ok { "Saved" } else { "Write failed" });
				} else {
					println!("Denied");
				}
			}
			"cat" => {
				if let Ok(h) = Handle::result(serix_open(ROOT_CAP, rest)) {
					let mut buf = [0; 256];
					let n = read(h.cap(), &mut buf);
					h.close();
					if n <= buf.len() {
						write(STDOUT_CAP, &buf[..n]);
						println!();
					}
				} else {
					println!("Denied");
				}
			}
			_ => println!("whoami put cat store verify logout"),
		}
	}
}
