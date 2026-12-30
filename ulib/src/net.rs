/* Network authority is explicit. Socket IDs have meaning only in the calling task. */
use super::{CapabilityRef, syscall5};
pub const NETWORK: u32 = 1 << 22;
pub const AGAIN: i64 = -11;

fn call(cap: CapabilityRef, op: usize, id: i64, arg: usize, len: usize) -> i64 {
	unsafe {
		syscall5(
			44,
			cap.slot,
			cap.generation as usize,
			op | (len << 32),
			id as usize,
			arg,
		) as i64
	}
}

pub fn serix_ipv4(cap: CapabilityRef) -> i64 {
	call(cap, 0, 0, 0, 0)
}
pub fn serix_udp(cap: CapabilityRef) -> i64 {
	call(cap, 1, 0, 0, 0)
}
pub fn serix_socket_close(cap: CapabilityRef, id: i64) -> i64 {
	call(cap, 2, id, 0, 0)
}
pub fn serix_connect(cap: CapabilityRef, id: i64, ip: [u8; 4], port: u16) -> i64 {
	call(
		cap,
		3,
		id,
		u32::from_be_bytes(ip) as usize | ((port as usize) << 32),
		0,
	)
}
pub fn serix_send(cap: CapabilityRef, id: i64, data: &[u8]) -> i64 {
	call(cap, 4, id, data.as_ptr() as usize, data.len())
}
pub fn serix_recv(cap: CapabilityRef, id: i64, data: &mut [u8]) -> i64 {
	call(cap, 5, id, data.as_mut_ptr() as usize, data.len())
}

/* First DNS server from the current DHCP lease. */
pub fn serix_nameserver(cap: CapabilityRef) -> i64 {
	call(cap, 6, 0, 0, 0)
}

/* One IPv4 question. Accept direct A records for the exact question only. */
fn answer(packet: &[u8], query: &[u8]) -> Option<[u8; 4]> {
	let at = query.len();
	if packet.len() < at + 16
		|| packet[..2] != query[..2]
		|| packet[2] & 0xfa != 0x80
		|| packet[3] & 15 != 0
		|| packet[4..6] != [0, 1]
		|| packet[6..8] == [0, 0]
		|| packet[12..at] != query[12..]
	{
		return None;
	}
	let rr = &packet[at..];
	let skip = if rr.starts_with(&[0xc0, 12]) {
		2
	} else if rr.starts_with(&query[12..at - 4]) {
		at - 16
	} else {
		return None;
	};
	let record = rr.get(skip..skip + 14)?;
	if record[..4] != [0, 1, 0, 1] || record[8..10] != [0, 4] {
		return None;
	}
	record[10..].try_into().ok()
}

/* Resolve through an explicit IPv4 resolver with a bounded retry. */
pub fn resolve_at(
	cap: CapabilityRef,
	server: [u8; 4],
	port: u16,
	name: &str,
	timeout: u64,
) -> Result<[u8; 4], i64> {
	let mut query = [0u8; 272];
	let mut n = 12;
	if name.len() > 253 || timeout == 0 {
		return Err(-22);
	}
	for label in name.split('.') {
		if !(1..=63).contains(&label.len())
			|| !label
				.bytes()
				.all(|x| x.is_ascii_alphanumeric() || x == b'-')
		{
			return Err(-22);
		}
		query[n] = label.len() as u8;
		n += 1;
		query[n..n + label.len()].copy_from_slice(label.as_bytes());
		n += label.len();
	}
	query[n..n + 5].copy_from_slice(&[0, 0, 1, 0, 1]);
	n += 5;
	let id = serix_udp(cap);
	if id < 0 {
		return Err(id);
	}
	let result = (|| {
		let status = serix_connect(cap, id, server, port);
		if status < 0 {
			return Err(status);
		}
		let start = super::serix_clock_ticks();
		query[..2].copy_from_slice(&((start ^ id as u64) as u16).to_be_bytes());
		query[2] = 1;
		query[5] = 1;
		let mut reply = [0; 512];
		let mut next = 0;
		loop {
			let elapsed = super::serix_clock_ticks().wrapping_sub(start);
			if elapsed >= timeout {
				return Err(-110);
			}
			if elapsed >= next {
				let sent = serix_send(cap, id, &query[..n]);
				if sent < 0 && sent != AGAIN {
					return Err(sent);
				}
				if sent >= 0 {
					next = if next == 0 {
						timeout.div_ceil(2)
					} else {
						timeout
					};
				}
			}
			let size = serix_recv(cap, id, &mut reply);
			if size >= 0 {
				if let Some(ip) = answer(&reply[..size as usize], &query[..n]) {
					return Ok(ip);
				}
			} else if size != AGAIN {
				return Err(size);
			}
			super::serix_sleep_ticks(1);
		}
	})();
	serix_socket_close(cap, id);
	result
}

pub fn serix_tcp(cap: CapabilityRef) -> i64 {
	call(cap, 7, 0, 0, 0)
}

/* Queue a FIN after buffered data. Keep polling until EOF before releasing the ID. */
pub fn serix_shutdown(cap: CapabilityRef, id: i64) -> i64 {
	call(cap, 8, id, 0, 0)
}

/* SNTP bootstrap for trusted networks. Check the origin cookie and server state.
 * Interpret seconds in the NTP era spanning Unix years 1970 through 2106. */
pub fn sntp(cap: CapabilityRef, server: [u8; 4], port: u16, timeout: u64) -> Result<u64, i64> {
	let id = serix_udp(cap);
	if id < 0 {
		return Err(id);
	}
	let result = (|| {
		let status = serix_connect(cap, id, server, port);
		if status < 0 {
			return Err(status);
		}
		let mut req = [0; 48];
		req[0] = 0x23;
		let start = super::serix_clock_ticks();
		req[40..].copy_from_slice(&(start.rotate_left(32) ^ id as u64).to_be_bytes());
		let sent = serix_send(cap, id, &req);
		if sent < 0 {
			return Err(sent);
		}
		let mut reply = [0; 48];
		while super::serix_clock_ticks().wrapping_sub(start) < timeout {
			let n = serix_recv(cap, id, &mut reply);
			if n < 0 && n != AGAIN {
				return Err(n);
			}
			if n == 48
				&& reply[0] >> 6 != 3
				&& reply[0] & 63 == 0x24
				&& (1..=15).contains(&reply[1])
				&& reply[24..32] == req[40..]
				&& reply[40..] != [0; 8]
			{
				let seconds = u32::from_be_bytes(reply[40..44].try_into().unwrap());
				let fraction = u32::from_be_bytes(reply[44..].try_into().unwrap());
				return Ok(seconds.wrapping_sub(2_208_988_800) as u64 * 1000
					+ ((fraction as u64 * 1000) >> 32));
			}
			super::serix_sleep_ticks(1);
		}
		Err(-110)
	})();
	serix_socket_close(cap, id);
	result
}
