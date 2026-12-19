use crate::{paths::normalize, state::ShellState};
use alloc::string::String;
use ulib::*;

/* execute - Keep the previous cwd alive until the new directory opens. */
pub fn execute(command: &str, args: &[String], state: &mut ShellState) -> i32 {
	match command {
		"shutdown" | "reboot" => {
			if !args.is_empty() {
				println!("usage: {}", command);
				return 2;
			}
			let action = if command == "shutdown" {
				PowerAction::Shutdown
			} else {
				PowerAction::Reboot
			};
			let result = serix_power(ROOT_CAP, action);
			println!("{} failed ({})", command, result);
			1
		}
		"pwd" => {
			println!("{}", state.path);
			0
		}
		"cd" | "ls" => {
			let ino = command == "ls" && args.first().is_some_and(|s| s == "-i");
			let path = args
				.get(ino as usize)
				.map(String::as_str)
				.unwrap_or(if command == "cd" { "/" } else { "." });
			let Some(full) = normalize(&state.path, path) else {
				println!("outside root");
				return 1;
			};
			if command == "ls" && path == "." {
				serix_seek(state.cwd.0.cap(), 0);
				return list(state.cwd, ino);
			}
			let opened = if !path.contains('/') && !matches!(path, "." | "..") {
				opendir(state.cwd.0.cap(), path)
			} else {
				opendir(ROOT_CAP, &full)
			};
			let Ok(dir) = opened else {
				println!("directory not found");
				return 1;
			};
			if command == "cd" {
				state.cwd.0.close();
				state.cwd = dir;
				state.path = full;
				0
			} else {
				let result = list(dir, ino);
				dir.0.close();
				result
			}
		}
		"cat" if args.len() == 1 => {
			let Some(path) = normalize(&state.path, &args[0]) else {
				return 1;
			};
			run("cat", &[path])
		}
		"run" if !args.is_empty() => run(&args[0], &args[1..]),
		_ => run(command, args),
	}
}

/* run - Search only init's two delegated directories. */
fn run(name: &str, args: &[String]) -> i32 {
	let mut argv = alloc::vec![name];
	argv.extend(args.iter().map(String::as_str));
	for dir in SEARCH_DIRS {
		let pid = spawn_at(dir, name, &argv, &[]);
		if pid > 0 {
			let (child, status) = serix_wait(pid);
			return if child == pid { status >> 8 } else { 1 };
		}
		if pid != -3 {
			println!("permission denied or invalid arguments");
			return 126;
		}
	}
	println!("not found");
	127
}

fn list(dir: DirHandle, show_ino: bool) -> i32 {
	let mut buf = [0; 1024];
	loop {
		let n = readdir(dir, &mut buf);
		if n <= 0 {
			return (n < 0) as i32;
		}
		let mut entries = &buf[..n as usize];
		while !entries.is_empty() {
			if entries.len() < 20 {
				return 1;
			}
			let len = u16::from_le_bytes(entries[16..18].try_into().unwrap()) as usize;
			if !(20..=entries.len()).contains(&len) {
				return 1;
			}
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
