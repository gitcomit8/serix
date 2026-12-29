#![no_std]
#![no_main]

extern crate alloc;
use alloc::vec;
use ulib::*;

#[global_allocator]
static ALLOCATOR: heap::BumpAllocator = heap::BumpAllocator;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
	exit(1)
}

entry!(main);
const LIMIT: usize = 8192;

/* Read one complete command into reusable storage. Discard oversized commands. */
fn command(buf: &mut [u8]) -> Option<&str> {
	let mut used = 0;
	loop {
		let mut key = [0];
		match read(STDIN_CAP, &mut key) as isize {
			-12 => {
				serix_yield();
				continue;
			}
			1 => (),
			_ => return None,
		}
		match key[0] {
			b'\n' | b'\r' => {
				println!();
				return Some(
					buf.get(..used)
						.and_then(|s| core::str::from_utf8(s).ok())
						.unwrap_or("?"),
				);
			}
			8 | 127 if used > 0 => {
				used -= 1;
				write(STDOUT_CAP, b"\x08 \x08");
			}
			32..=126 | 9 => {
				if used < buf.len() {
					buf[used] = key[0];
				}
				used = used.saturating_add(1);
				write(STDOUT_CAP, &key);
			}
			_ => (),
		}
	}
}

/* Read one byte past the limit so the editor never silently truncates input. */
fn load(dir: DirHandle, name: &str, buf: &mut [u8]) -> Result<usize, ()> {
	let file = match open_at(dir, name) {
		Ok(file) => file,
		Err(-3) => return Ok(0),
		Err(_) => return Err(()),
	};
	let mut used = 0;
	while used < buf.len() {
		let n = read(file.cap(), &mut buf[used..]);
		if n == 0 {
			break;
		}
		if n > buf.len() - used {
			used = buf.len();
			break;
		}
		used += n;
	}
	file.close();
	if used > LIMIT || buf[..used].contains(&0) || core::str::from_utf8(&buf[..used]).is_err() {
		return Err(());
	}
	Ok(used)
}

/* Preserve dirty state if a partial write or close fails. */
fn save(dir: DirHandle, name: &str, mut text: &[u8]) -> bool {
	let Ok(file) = open_output(dir, name, false) else {
		return false;
	};
	while !text.is_empty() {
		let n = write(file.cap(), text);
		if n <= 0 || n as usize > text.len() {
			break;
		}
		text = &text[n as usize..];
	}
	file.close() == 0 && text.is_empty()
}

/* A small line editor for UTF-8 source files. */
extern "C" fn main(rsp: usize) -> ! {
	unsafe { capture_args(rsp) };
	let path = arg(1)
		.and_then(|s| core::str::from_utf8(s).ok())
		.filter(|s| argc() == 2 && !s.ends_with('/'))
		.and_then(|s| paths::normalize(getenv("PWD").unwrap_or("/"), s));
	let Some((parent, name)) = path.as_deref().and_then(|s| s.rsplit_once('/')) else {
		println!("usage: edit PATH");
		exit(2);
	};
	let Ok(dir) = opendir(ROOT_CAP, if parent.is_empty() { "/" } else { parent }) else {
		println!("edit: cannot open directory");
		exit(1);
	};
	let mut text = vec![0; LIMIT + 1];
	let Ok(mut used) = load(dir, name, &mut text) else {
		println!("edit: expected a readable UTF-8 file up to 8192 bytes");
		exit(1);
	};
	let mut dirty = false;
	let mut line = [0; 512];
	println!("{} bytes | a TEXT, d LINE, p, w, q, q!", used);
	loop {
		print!("edit> ");
		let Some(cmd) = command(&mut line) else {
			exit(dirty as i32);
		};
		match cmd {
			"q" if dirty => println!("unsaved changes, use w or q!"),
			"q" | "q!" => exit(0),
			"p" => {
				for (i, s) in core::str::from_utf8(&text[..used])
					.unwrap()
					.lines()
					.enumerate()
				{
					println!("{} {}", i + 1, s);
				}
			}
			"w" => {
				if save(dir, name, &text[..used]) {
					dirty = false;
					println!("wrote {} bytes", used);
				} else {
					println!("edit: save failed");
				}
			}
			_ if cmd == "a" || cmd.starts_with("a ") => {
				let bytes = cmd.strip_prefix("a ").unwrap_or("").as_bytes();
				let sep = used != 0 && text[used - 1] != b'\n';
				if used + sep as usize + bytes.len() + 1 > LIMIT {
					println!("edit: buffer full");
					continue;
				}
				if sep {
					text[used] = b'\n';
					used += 1;
				}
				text[used..used + bytes.len()].copy_from_slice(bytes);
				used += bytes.len();
				text[used] = b'\n';
				used += 1;
				dirty = true;
			}
			_ if cmd.starts_with("d ") => {
				let number = cmd[2..].parse::<usize>().unwrap_or(0);
				let mut start = 0;
				let mut found = false;
				for (i, bytes) in text[..used].split_inclusive(|b| *b == b'\n').enumerate() {
					let end = start + bytes.len();
					if i + 1 == number {
						text.copy_within(end..used, start);
						used -= end - start;
						dirty = true;
						found = true;
						break;
					}
					start = end;
				}
				if !found {
					println!("edit: no such line");
				}
			}
			_ => println!("unknown command"),
		}
	}
}
