/* Account images never fall through to a global shell on an authentication error. */
use super::*;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use zeroize::Zeroize;

fn input(buf: &mut [u8]) -> usize {
	let mut n = 0usize;
	let mut byte = [0];
	loop {
		if read(STDIN_CAP, &mut byte) != 1 {
			serix_yield();
			continue;
		}
		match byte[0] {
			b'\r' | b'\n' => {
				println!();
				return n;
			}
			8 | 127 => n = n.saturating_sub(1),
			c => {
				if n < buf.len() {
					buf[n] = c;
				}
				n = n.saturating_add(1);
			}
		}
	}
}

/* Records contain a NUL-padded name and a digest of a random 128-bit login key.
 * Only a separate domain-derived vault key crosses the private session pipe. */
fn authenticate(records: &[u8], name: &str, key: &[u8]) -> Option<[u8; 32]> {
	if name.is_empty()
		|| name.len() > 16
		|| !name.bytes().all(|b| b.is_ascii_lowercase())
		|| key.len() != 32
		|| !key.iter().all(u8::is_ascii_hexdigit)
	{
		return None;
	}
	let mut padded = [0; 16];
	padded[..name.len()].copy_from_slice(name.as_bytes());
	let derive = |domain: &[u8]| {
		Sha256::new()
			.chain_update(domain)
			.chain_update(padded)
			.chain_update(key)
			.finalize()
	};
	let expected = derive(b"serix-login-v1");
	let record = records.chunks_exact(48).find(|r| r[..16] == padded)?;
	if !bool::from(record[16..].ct_eq(&expected)) {
		return None;
	}
	Some(derive(b"serix-vault-v1").into())
}

fn session(name: &str, key: &[u8; 32]) {
	const HOME: u32 = 1 | (1 << 3) | (1 << 5) | (1 << 6) | (1 << 20);
	let path = "/system/services/session";
	if !ensure_dir("/mnt/users", name) {
		println!("Home unavailable");
		return;
	}
	let users = opendir(ROOT_CAP, "/mnt/users").unwrap();
	let home = opendir(users.0.cap(), name).unwrap();
	users.0.close();
	let mut ends = [0; 2];
	assert_eq!(serix_pipe(ROOT_CAP, &mut ends, &mut [0; 2]), 0);
	let [reader, writer] = ends.map(|n| Handle::result(n as isize).unwrap());
	assert_eq!(write(writer.cap(), key), 32);
	writer.close();
	let trust = Handle::result(serix_open(ROOT_CAP, "/etc/serix/ca.der")).ok();
	let mut files = [
		InheritFile::new(home.0.cap(), 8, HOME),
		InheritFile::new(ROOT_CAP, 9, net::NETWORK),
		InheritFile::new(reader.cap(), 10, 1),
		InheritFile::new(reader.cap(), 11, 1),
	];
	let n = if let Some(file) = trust {
		files[3] = InheritFile::new(file.cap(), 11, 1);
		4
	} else {
		3
	};
	let pid = spawn_at_with_files(ROOT_CAP, path, &[path, name], &[], [None; 3], &files[..n]);
	if let Some(file) = trust {
		file.close();
	}
	home.0.close();
	reader.close();
	if pid <= 0 || serix_wait(pid) != (pid, 0) {
		println!("Session failed");
	}
}

pub fn supervise(has_data: bool) -> ! {
	/* A configured trusted LAN time source is optional for offline sessions. */
	if let Some(peer) =
		option_env!("SERIX_TIME_PEER").and_then(|s| s.parse::<core::net::SocketAddrV4>().ok())
	{
		let start = serix_clock_ticks();
		while net::serix_ipv4(ROOT_CAP) == net::AGAIN && serix_clock_ticks() - start < 3500 {
			serix_sleep_ticks(1);
		}
		if let Ok(ms) = net::sntp(ROOT_CAP, peer.ip().octets(), peer.port(), 1500) {
			serix_set_wall_ms(ROOT_CAP, ms);
		}
	}
	let mut records = [0; 48 * 16 + 1];
	let mut n = 0;
	if has_data
		&& ensure_dir("/mnt", "users")
		&& let Ok(file) = Handle::result(serix_open(ROOT_CAP, "/etc/serix/accounts"))
	{
		while n < records.len() {
			let count = read(file.cap(), &mut records[n..]);
			if count == 0 || count > records.len() - n {
				break;
			}
			n += count;
		}
		file.close();
	}
	if n == 0 || n % 48 != 0 {
		println!("Login unavailable");
		loop {
			serix_sleep_ticks(100);
		}
	}
	loop {
		print!("login> ");
		let mut user = [0; 16];
		let size = input(&mut user);
		let name = core::str::from_utf8(user.get(..size).unwrap_or_default()).unwrap_or("");
		print!("access key> ");
		let mut secret = [0; 32];
		let len = input(&mut secret);
		let auth = authenticate(&records[..n], name, secret.get(..len).unwrap_or_default());
		secret.zeroize();
		if let Some(mut key) = auth {
			session(name, &key);
			key.zeroize();
		} else {
			println!("Login denied");
			serix_sleep_ticks(200);
		}
	}
}
