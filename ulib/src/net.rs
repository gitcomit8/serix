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
