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
/* File and TLS scratch buffers share a private stack in the application image. */
#[repr(align(16))]
struct Workspace([u8; 262144]);
static mut WORK: Workspace = Workspace([0; 262144]);
#[unsafe(naked)]
#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
	core::arch::naked_asm!("mov rdi, rsp","lea rsp, [rip + {} + 262144]","call {}",sym WORK,sym main);
}

fn clone_repo(home: DirHandle, command: &str, ca: &[u8]) {
	let mut args = command.split_whitespace();
	let (Some(peer), Some(hostname), Some(path), Some(dest), None) = (
		args.next(),
		args.next(),
		args.next(),
		args.next(),
		args.next(),
	) else {
		println!("clone IP-port hostname path destination");
		return;
	};
	let Ok(peer) = peer.parse::<core::net::SocketAddrV4>() else {
		return;
	};
	let remote = netclient::git::Remote {
		cap: slot(9),
		ip: peer.ip().octets(),
		port: peer.port(),
		hostname,
		path,
		ca,
	};
	match remote.clone_into(home, dest) {
		Ok(()) => println!("Clone complete"),
		Err(e) => println!("Clone failed {:?}", e),
	}
}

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
	let mut ca = [0; 2048];
	let n = read(slot(11), &mut ca);
	let trust = ca.get(..n).unwrap_or_default();
	if !trust.is_empty() {
		serix_close(slot(11));
	}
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
			"clone" => clone_repo(home, rest, trust),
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
			_ => println!("whoami put cat store verify clone logout"),
		}
	}
}
