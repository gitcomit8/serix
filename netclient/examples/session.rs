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

fn slot(slot: usize) -> CapabilityRef {
	CapabilityRef {
		slot,
		generation: 1,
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
			"logout" => exit(0),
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
			_ => println!("whoami put cat logout"),
		}
	}
}
