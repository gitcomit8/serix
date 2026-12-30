#![no_std]
#![no_main]
use ulib::{net::*, *};

#[global_allocator]
static ALLOCATOR: heap::BumpAllocator = heap::BumpAllocator;

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
	println!("[netcheck] failure {}", info);
	exit(1)
}
entry!(main);
const CAP: CapabilityRef = CapabilityRef {
	slot: 8,
	generation: 1,
};
const HOST: [u8; 4] = [10, 0, 2, 2];

/* Upper bound even if the interface never acquires a lease. */
fn retry(mut f: impl FnMut() -> i64) -> i64 {
	let start = serix_clock_ticks();
	loop {
		let n = f();
		if n != AGAIN {
			return n;
		}
		if serix_clock_ticks().wrapping_sub(start) > 6000 {
			return -110;
		}
		serix_sleep_ticks(1);
	}
}

/* Check each byte across arbitrary segment boundaries, including early EOF. */
fn transfer(interrupt: bool) {
	let id = serix_tcp(CAP);
	assert!(id > 0);
	assert_eq!(serix_connect(CAP, id, HOST, 24532), 0);
	let request = if interrupt { b"cut" } else { b"get" };
	assert_eq!(retry(|| serix_send(CAP, id, request)), 3);
	let mut total = 0usize;
	let mut buf = [0; 733];
	loop {
		let n = retry(|| serix_recv(CAP, id, &mut buf));
		if n == 0 || n == -104 {
			break;
		}
		assert!(n > 0);
		for byte in &buf[..n as usize] {
			assert_eq!(*byte, (total % 251) as u8);
			total += 1;
		}
	}
	assert_eq!(total, if interrupt { 2051 } else { 16384 });
	assert_eq!(serix_shutdown(CAP, id), 0);
	assert_eq!(serix_socket_close(CAP, id), 0);
}

extern "C" fn main(rsp: usize) -> ! {
	unsafe { capture_args(rsp) };
	assert!(serix_udp(ROOT_CAP) < 0);
	if arg(1) == Some(b"deny") {
		assert!(serix_udp(CAP) < 0);
		println!("[netcheck] denied");
		exit(0)
	}
	let old = serix_udp(CAP);
	assert!(old > 0);
	assert_eq!(serix_socket_close(CAP, old), 0);
	let id = serix_udp(CAP);
	assert!(id > 0 && id != old);
	assert_eq!(serix_socket_close(CAP, old), -9);
	println!("[netcheck] grant and stale handle passed");
	assert_eq!(retry(|| serix_ipv4(CAP)), 0x0a00020f);
	println!("[netcheck] DHCP lease 10.0.2.15");
	assert_eq!(serix_connect(CAP, id, HOST, 24531), 0);
	assert_eq!(serix_send(CAP, id, b"Serix UDP"), 9);
	let mut buf = [0; 64];
	assert_eq!(retry(|| serix_recv(CAP, id, &mut buf)), 9);
	assert_eq!(&buf[..9], b"UDP reply");
	assert_eq!(serix_socket_close(CAP, id), 0);
	println!("[netcheck] UDP passed");
	assert_eq!(serix_nameserver(CAP), 0x0a000203);
	for name in ["serix.test", "silent.test", "serix.test"] {
		let ip = resolve_at(CAP, HOST, 24531, name, 400);
		if name == "silent.test" {
			assert_eq!(ip, Err(-110));
		} else {
			assert_eq!(ip, Ok(HOST));
		}
	}
	println!("[netcheck] DNS passed");
	transfer(true);
	transfer(false);
	println!("[netcheck] TCP passed");
	assert!(serix_set_wall_ms(CAP, 1) < 0);
	assert_eq!(serix_wall_ms(), -11);
	let sample = sntp(CAP, HOST, 24531, 1000).unwrap();
	let clock = CapabilityRef {
		slot: 9,
		generation: 1,
	};
	let start = serix_clock_ticks();
	assert_eq!(serix_set_wall_ms(clock, sample), 0);
	serix_sleep_ticks(8);
	let wall = serix_wall_ms();
	assert!(wall > sample as i64 && wall - (sample as i64) < 1000);
	assert!(serix_clock_ticks() >= start + 8);
	println!("[netcheck] wall {}", wall);
	exit(0)
}
