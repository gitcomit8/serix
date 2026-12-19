#![no_std]
#![no_main]

extern crate alloc;
use alloc::format;
use ulib::*;

#[global_allocator]
static ALLOCATOR: heap::BumpAllocator = heap::BumpAllocator;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
	exit(1)
}

entry!(main);

/* ready - Require a reply from the daemon after its filesystem probe. */
fn ready() -> Option<bool> {
	let request = CapabilityRef {
		slot: 4,
		generation: 1,
	};
	let ping = IpcMsg {
		id: 11,
		len: 1,
		..Default::default()
	};
	if send_ipc(request, &ping) != 0 {
		return None;
	}
	wait_reply(5, 12).map(|reply| reply[0] != 0)
}

/* wait_reply - Bound startup even if a daemon exits before answering. */
fn wait_reply(slot: usize, expected: i64) -> Option<[u8; IPC_MAX_DATA]> {
	let reply = CapabilityRef {
		slot,
		generation: 1,
	};
	let mut data = [0; IPC_MAX_DATA];
	for _ in 0..1024 {
		serix_yield();
		if try_recv(reply, &mut data) == expected {
			return Some(data);
		}
	}
	None
}

/* main - Switch roots, apply policy and supervise the interactive shell. */
extern "C" fn main(rsp: usize) -> ! {
	unsafe { capture_args(rsp) };
	let disk = core::str::from_utf8(arg(1).unwrap()).unwrap();
	let root = format!("{}2", disk);
	println!("[init] payload {}", disk);
	let data = if argc() > 2 {
		arg(2)
			.and_then(|raw| core::str::from_utf8(raw).ok())
			.filter(|path| {
				path.starts_with("/dev/")
					&& !path.starts_with("/dev/live")
					&& *path != root
					&& *path != disk
			})
	} else {
		None
	};
	let args = ["/sbin/ext4d", &root, data.unwrap_or("")];
	let ext = serix_spawn_args(args[0], &args[..if data.is_some() { 3 } else { 2 }]);
	let Some(has_data) = (ext > 0).then(ready).flatten() else {
		println!("[init] ext4d unavailable or readiness timed out");
		exit(1);
	};
	println!("[init] ext4d ready");
	if serix_mount(ROOT_CAP, &root, "/", MOUNT_RDONLY) != 0 {
		println!("[init] cannot mount {}", root);
		exit(1);
	}
	let policy = serix_spawn("/sbin/policyd");
	if policy < 0 || serix_policy_reload(ROOT_CAP, "/etc/serix/policy.toml") != 0 {
		println!("[init] policy setup failed");
		exit(1);
	}
	/* SYS_POLICY_RELOAD also sends MSG_RELOAD to policyd. Require a
	 * successful reply with a nonempty rule set before starting the shell. */
	let rules = wait_reply(7, 0x8000_0004)
		.filter(|reply| reply[0] == 0)
		.map(|reply| u16::from_le_bytes([reply[3], reply[4]]))
		.unwrap_or(0);
	if rules == 0 {
		println!("[init] policyd did not confirm policy");
		exit(1);
	}
	println!("[init] policy applied ({} rules)", rules);
	if !has_data || !data.is_some_and(|path| serix_mount(ROOT_CAP, path, "/mnt", 0) == 0) {
		println!("[init] no data disk, continuing");
	}
	if option_env!("SERIX_TEST_GRANTS").is_some() {
		let mut pair = [0; 2];
		assert!(serix_create_port(&mut pair) > 0);
		let port = CapabilityRef {
			slot: pair[0] as usize,
			generation: pair[1] as u32,
		};
		assert!(serix_notify(port, 1) < 0);
		assert!(serix_create_notification_port(&mut pair, 0) > 0);
		assert_eq!(
			serix_notify(
				CapabilityRef {
					slot: pair[0] as usize,
					generation: pair[1] as u32
				},
				1
			),
			0
		);
		println!("[init] IPC grants verified");
	}
	let bin = opendir(ROOT_CAP, "/bin").unwrap();
	let usr = opendir(ROOT_CAP, "/usr/bin").unwrap();
	if option_env!("SERIX_TEST_FDS").is_some() {
		let tmp = opendir(ROOT_CAP, "/tmp").unwrap();
		let out = open_output(tmp, "fdcheck.txt", false).unwrap();
		let out_cap = out.cap();
		let pid = spawn_at_with_stdio(
			bin.0.cap(),
			"echo",
			&["echo", "childline"],
			&[],
			[None, Some(out_cap), None],
		);
		if pid > 0 {
			serix_wait(pid);
		}
		write(out_cap, b"parentline\n");
		let mut shared_ok = false;
		let fd = serix_open(ROOT_CAP, "/tmp/fdcheck.txt");
		if fd >= 0 {
			if let Ok(handle) = Handle::result(fd) {
				let mut buf = [0u8; 64];
				let mut total = 0usize;
				loop {
					let n = read(handle.cap(), &mut buf[total..]);
					total += n;
					if n == 0 || total >= buf.len() {
						break;
					}
				}
				let text = core::str::from_utf8(&buf[..total]).unwrap_or("");
				shared_ok = text.contains("childline") && text.contains("parentline");
				handle.close();
			}
		}
		println!("[init] fds shared-cursor {}", if shared_ok { "ok" } else { "FAILED" });
		let fd1 = serix_open(ROOT_CAP, "/tmp/fdcheck.txt");
		let h1 = Handle::result(fd1).unwrap();
		let parent_gen = h1.cap().generation;
		let parent_slot = h1.cap().slot;
		let spec = [fd_inherit(h1.cap(), 7, 1 | 8)];
		let (pid, tokens) = spawn_at_with_stdio_fds(
			usr.0.cap(),
			"hello",
			&["hello"],
			&[],
			[None; 3],
			&spec,
		);
		if pid > 0 {
			serix_wait(pid);
		}
		let tok = tokens[0];
		let child_slot = (tok as u32) as usize;
		let child_gen = (tok >> 32) as u32;
		println!(
			"[init] fds inheritance {}",
			if pid > 0 && child_slot == 7 && child_gen != parent_gen { "ok" } else { "FAILED" }
		);
		h1.close();
		let fd2 = serix_open(ROOT_CAP, "/tmp/fdcheck.txt");
		let h2 = Handle::result(fd2).unwrap();
		let (bad_pid, _) = spawn_at_with_stdio_fds(
			usr.0.cap(),
			"hello",
			&["hello"],
			&[],
			[None; 3],
			&[fd_inherit(h2.cap(), 3, 1 | 8)],
		);
		let mut one = [0u8; 1];
		let still_open = read(h2.cap(), &mut one) == 1;
		println!(
			"[init] fds rollback {}",
			if bad_pid <= 0 && still_open { "ok" } else { "FAILED" }
		);
		h2.close();
		let (pid2, tokens2) = spawn_at_with_stdio_fds(
			usr.0.cap(),
			"hello",
			&["hello"],
			&[],
			[None; 3],
			&[fd_close(9)],
		);
		if pid2 > 0 {
			serix_wait(pid2);
		}
		println!(
			"[init] fds close {}",
			if pid2 > 0 && tokens2[0] == 0 { "ok" } else { "FAILED" }
		);
		let fd3 = serix_open(ROOT_CAP, "/tmp/fdcheck.txt");
		let h3 = Handle::result(fd3).unwrap();
		let (pid3, tokens3) = spawn_at_with_stdio_fds(
			usr.0.cap(),
			"hello",
			&["hello"],
			&[],
			[None; 3],
			&[fd_inherit(h3.cap(), 7, 1 | 8)],
		);
		if pid3 > 0 {
			serix_wait(pid3);
		}
		let gen2 = (tokens3[0] >> 32) as u32;
		let reused_slot = h3.cap().slot == parent_slot;
		let fresh_parent_gen = h3.cap().generation != parent_gen;
		println!(
			"[init] fds generation-reuse {}",
			if pid3 > 0 && gen2 != h3.cap().generation && reused_slot && fresh_parent_gen {
				"ok"
			} else {
				"FAILED"
			}
		);
		h3.close();
		let _ = tmp;
	}
	loop {
		let shell = serix_spawn("/usr/bin/rsh");
		if option_env!("SERIX_TEST_GRANTS").is_some() {
			assert_eq!(grant(bin, shell, EXEC_RIGHTS | (1 << 16)), -2);
			assert_eq!(grant(bin, 1, EXEC_RIGHTS), -2);
			assert_eq!(serix_wait(1).0, -10);
		}
		if shell < 0 || grant(bin, shell, EXEC_RIGHTS) < 0 || grant(usr, shell, EXEC_RIGHTS) < 0 {
			println!("[init] cannot start /usr/bin/rsh");
			exit(1);
		}
		loop {
			let (pid, status) = serix_wait(-1);
			let code = status >> 8;
			if pid == shell {
				println!("[init] rsh exited {}, restarting", code);
				break;
			}
			if pid == ext || pid < 0 {
				println!("[init] ext4d lost or wait failed ({})", code);
				exit(1);
			}
			println!("[init] policyd exited {}", code);
		}
	}
}
