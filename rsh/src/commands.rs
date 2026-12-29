use crate::{paths::normalize, state::ShellState};
use alloc::{string::String, vec::Vec};
use ulib::*;

/* execute - Keep the previous cwd alive until the new directory opens. */
pub fn execute(command: &str, args: &[String], state: &mut ShellState) -> i32 {
	match command {
		"start" => start(args, state),
		"jobs" if args.is_empty() => {
			state.jobs.list();
			0
		}
		"wait" => state.jobs.wait(args),
		"kill" => kill(args),
		"stop" => state.jobs.control(args, true),
		"cont" => state.jobs.control(args, false),
		"processcheck" if args.is_empty() => { crate::processcheck(); 0 }
		"threadcheck" if args.is_empty() => { crate::threadcheck(); 0 }
		"jobs" => {
			println!("usage: jobs");
			2
		}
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
				state.set_variable("PWD".into(), state.path.clone());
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
			run("cat", &[path], state)
		}
		"run" if !args.is_empty() => run(&args[0], &args[1..], state),
		"exec" => exec(args, state),
		"fork" => fork(args, state),
		"export" | "unset" => {
			if args.is_empty() && command == "export" {
				for entry in state.environment() {
					println!("{}", entry);
				}
				return 0;
			}
			if args.len() != 1 {
				println!("usage: {} NAME", command);
				return 2;
			}
			let name = &args[0];
			let valid = name
				.as_bytes()
				.first()
				.is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_');
			if !valid
				|| !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
				|| name == "PWD"
			{
				println!("invalid variable name");
				return 2;
			}
			if command == "unset" {
				state.exported.remove(name);
				state.variables.remove(name);
			} else if !state.variables.contains_key(name) {
				println!("variable not set");
				return 1;
			} else if !state.exported.contains(name) && state.exported.len() >= 15 {
				println!("environment full");
				return 1;
			} else {
				state.exported.insert(name.clone());
			}
			0
		}
		_ => run(command, args, state),
	}
}

/* Search only the executable directories delegated by init. */
fn launch(
	name: &str,
	args: &[String],
	state: &ShellState,
	streams: [Option<CapabilityRef>; 3],
) -> Result<i64, i32> {
	let mut argv = alloc::vec![name];
	argv.extend(args.iter().map(String::as_str));
	let environment = state.environment();
	let envp: Vec<&str> = environment.iter().map(String::as_str).collect();
	for dir in SEARCH_DIRS {
		let pid = spawn_at_with_stdio(dir, name, &argv, &envp, streams);
		if pid > 0 {
			return Ok(pid);
		}
		if pid != -3 {
			println!("permission denied or invalid arguments");
			return Err(126);
		}
	}
	println!("not found");
	Err(127)
}

/* Signal a child using the shell's explicit process authority. */
fn kill(args: &[String]) -> i32 {
	let Some(pid) = args.first().and_then(|value| value.parse::<u64>().ok()) else {
		println!("usage: kill PID [9|15]"); return 2;
	};
	let signal = match args.get(1).map(String::as_str) {
		None | Some("15") => 15,
		Some("9") => 9,
		_ => { println!("usage: kill PID [9|15]"); return 2; }
	};
	if args.len() > 2 { return 2; }
	let result = serix_signal(ROOT_CAP, pid, signal);
	if result != 0 { println!("kill failed ({})", result); return 1; }
	0
}

/* Fork a private image with only the grants required for a subsequent exec. */
fn fork(args: &[String], state: &ShellState) -> i32 {
	if args.is_empty() { println!("usage: fork PROGRAM [ARGS]"); return 2; }
	let grants = [
		ForkGrant::new(STDIN_CAP, 1), ForkGrant::new(STDOUT_CAP, 2), ForkGrant::new(STDERR_CAP, 2),
		ForkGrant::new(ROOT_CAP, 1 << 6), ForkGrant::new(SEARCH_DIRS[0], EXEC_RIGHTS),
		ForkGrant::new(SEARCH_DIRS[1], EXEC_RIGHTS),
	];
	let pid = serix_fork(SEARCH_DIRS[0], &grants);
	if pid == 0 { exit(exec(args, state)); }
	if pid < 0 { println!("fork failed ({})", pid); return 1; }
	let owned = serix_foreground(ROOT_CAP, &[pid]) == 0;
	let (child, status) = serix_wait(pid);
	if owned { serix_foreground(ROOT_CAP, &[]); }
	if child == pid { status >> 8 } else { 1 }
}

/* Replace the shell image on successful native exec. */
fn exec(args: &[String], state: &ShellState) -> i32 {
	let Some(name) = args.first() else {
		println!("usage: exec PROGRAM [ARGS]");
		return 2;
	};
	let argv: Vec<&str> = args.iter().map(String::as_str).collect();
	let environment = state.environment();
	let envp: Vec<&str> = environment.iter().map(String::as_str).collect();
	for dir in SEARCH_DIRS {
		if exec_at(dir, name, &argv, &envp) != -3 {
			println!("permission denied or invalid arguments");
			return 126;
		}
	}
	println!("not found");
	127
}

fn run(name: &str, args: &[String], state: &ShellState) -> i32 {
	let pid = match launch(name, args, state, [None; 3]) {
		Ok(pid) => pid,
		Err(status) => return status,
	};
	let owned = serix_foreground(ROOT_CAP, &[pid]) == 0;
	let (child, status) = serix_wait(pid);
	if owned { serix_foreground(ROOT_CAP, &[]); }
	if child == pid { status >> 8 } else { 1 }
}

/* Start a noninteractive child with EOF on stdin so it cannot steal console input. */
fn start(args: &[String], state: &mut ShellState) -> i32 {
	let Some(name) = args.first() else {
		println!("usage: start PROGRAM [ARGS]");
		return 2;
	};
	state.jobs.poll();
	if state.jobs.is_full() {
		println!("job table full; wait for completed jobs");
		return 1;
	}
	let mut fds = [0; 2];
	let mut caps = [0; 2];
	if serix_pipe(ROOT_CAP, &mut fds, &mut caps) != 0 {
		println!("cannot create background stdin");
		return 1;
	}
	let reader = Handle::result(fds[0] as isize).unwrap();
	let writer = Handle::result(fds[1] as isize).unwrap();
	writer.close();
	let result = launch(name, &args[1..], state, [Some(reader.cap()), None, None]);
	reader.close();
	match result {
		Ok(pid) => {
			state.jobs.add(pid, name.clone());
			println!("started {} (pid {})", name, pid);
			0
		}
		Err(status) => status,
	}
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

/* execute_pipeline - Recognize unquoted operators without changing ordinary tokenization. */
pub fn execute_pipeline(input: &str, state: &mut ShellState) -> Option<i32> {
	let mut quoted = false;
	let mut escaped = false;
	let mut pieces = Vec::new();
	let mut start = 0;
	let mut output = None;
	let mut chars = input.char_indices().peekable();
	while let Some((i, ch)) = chars.next() {
		if escaped {
			escaped = false;
			continue;
		}
		if ch == '\\' {
			escaped = true;
			continue;
		}
		if ch == '"' {
			quoted = !quoted;
			continue;
		}
		if quoted {
			continue;
		}
		if ch == '|' || ch == '>' {
			if output.is_some() {
				println!("invalid pipeline");
				return Some(2);
			}
			pieces.push(&input[start..i]);
			start = i + 1;
			if ch == '>' {
				let append = chars.peek().is_some_and(|(_, next)| *next == '>');
				if append {
					chars.next();
					start += 1;
				}
				output = Some(append);
			}
		}
	}
	if pieces.is_empty() {
		return None;
	}
	if quoted || escaped {
		return Some(2);
	}
	let mut commands: Vec<Vec<String>> = pieces
		.iter()
		.map(|p| crate::tokenizer::tokenize(p.trim(), &state.variables))
		.collect();
	let last = crate::tokenizer::tokenize(input[start..].trim(), &state.variables);
	let destination = if let Some(append) = output {
		if last.len() != 1 {
			println!("expected output file");
			return Some(2);
		}
		Some((last[0].clone(), append))
	} else {
		commands.push(last);
		None
	};
	if commands
		.iter()
		.any(|c| c.is_empty() || (c[0] == "run" && c.len() == 1))
	{
		println!("empty pipeline stage");
		return Some(2);
	}
	let environment = state.environment();
	let envp: Vec<&str> = environment.iter().map(String::as_str).collect();
	let mut output_handle = None;
	if let Some((name, append)) = destination {
		let Some(path) = normalize(&state.path, &name) else {
			return Some(2);
		};
		let Some((parent, leaf)) = path.rsplit_once('/') else {
			return Some(2);
		};
		let Ok(dir) = opendir(ROOT_CAP, if parent.is_empty() { "/" } else { parent }) else {
			println!("output directory unavailable");
			return Some(1);
		};
		let opened = open_output(dir, leaf, append);
		dir.0.close();
		match opened {
			Ok(handle) => output_handle = Some(handle),
			Err(error) => {
				println!("output failed ({})", error);
				return Some(1);
			}
		}
	}
	let mut previous: Option<Handle> = None;
	let mut children = Vec::new();
	let mut launch_error = 0;
	for (index, command) in commands.iter().enumerate() {
		let mut pair = None;
		if index + 1 != commands.len() {
			let mut fds = [0; 2];
			let mut caps = [0; 2];
			if serix_pipe(ROOT_CAP, &mut fds, &mut caps) != 0 {
				launch_error = 1;
				break;
			}
			pair = Some((
				Handle::result(fds[0] as isize).unwrap(),
				Handle::result(fds[1] as isize).unwrap(),
			));
		}
		let cmd = if command[0] == "run" {
			&command[1..]
		} else {
			&command[..]
		};
		let streams = [
			previous.map(|h| h.cap()),
			pair.map(|(_, w)| w.cap())
				.or(output_handle.map(|h| h.cap())),
			None,
		];
		let argv: Vec<&str> = cmd.iter().map(String::as_str).collect();
		let mut pid = -3;
		for dir in SEARCH_DIRS {
			pid = spawn_at_with_stdio(dir, argv[0], &argv, &envp, streams);
			if pid != -3 {
				break;
			}
		}
		if let Some(handle) = previous.take() {
			handle.close();
		}
		if let Some((reader, writer)) = pair {
			writer.close();
			previous = Some(reader);
		}
		if pid <= 0 {
			launch_error = if pid == -3 { 127 } else { 126 };
			break;
		}
		children.push(pid);
	}
	if let Some(handle) = previous {
		handle.close();
	}
	if let Some(handle) = output_handle {
		handle.close();
	}
	let owned = !children.is_empty() && serix_foreground(ROOT_CAP, &children) == 0;
	if launch_error != 0 || !owned {
		for &pid in &children {
			serix_signal(ROOT_CAP, pid as u64, 15);
		}
	}
	let mut status = 0;
	for pid in children {
		let (child, code) = serix_wait(pid);
		status = if child == pid { code >> 8 } else { 1 };
	}
	if owned { serix_foreground(ROOT_CAP, &[]); }
	Some(if launch_error != 0 {
		launch_error
	} else {
		status
	})
}
