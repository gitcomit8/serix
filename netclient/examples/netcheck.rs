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
/* Keep TLS record buffers and call frames off the small initial argument stack. */
#[repr(align(16))]
struct Workspace([u8; 131072]);
static mut WORK: Workspace = Workspace([0; 131072]);

#[unsafe(naked)]
#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
	core::arch::naked_asm!("mov rdi, rsp","lea rsp, [rip + {} + 131072]","call {}",sym WORK,sym main);
}

fn check_ssh() {
	let file = Handle::result(serix_open(ROOT_CAP, "/etc/serix/host.pub")).unwrap();
	let mut pin = [0; 32];
	assert_eq!(read(file.cap(), &mut pin), 32);
	file.close();
	let mut rx = [0; 16384];
	let mut tx = [0; 16384];
	for expected in [Ok(()), Err(netclient::ssh::Error::HostKey)] {
		let mut stream = netclient::Stream::connect(CAP, HOST, 24532).unwrap();
		let result =
			netclient::ssh::authenticate(&mut stream, "fixture", &pin, None, &mut rx, &mut tx);
		assert_eq!(result, expected);
	}
	println!("[netcheck] SSH passed");
}

fn check_tls() {
	let mut ca = [0; 1024];
	let file = Handle::result(serix_open(ROOT_CAP, "/etc/serix/test-ca.der")).unwrap();
	let mut n = 0;
	while n < ca.len() {
		let count = read(file.cap(), &mut ca[n..]);
		if count == 0 {
			break;
		}
		assert!(count <= ca.len() - n);
		n += count;
	}
	assert_eq!(n, 4 + u16::from_be_bytes([ca[2], ca[3]]) as usize);
	assert!(n > 0 && n < ca.len());
	file.close();
	let mut rx = [0; 16640];
	let mut tx = [0; 4096];
	for (i, host) in ["serix.test", "wrong.test", "serix.test", "serix.test"]
		.into_iter()
		.enumerate()
	{
		let stream = netclient::Stream::connect(CAP, HOST, 24532).unwrap();
		match netclient::tls(stream, host, &ca[..n], &mut rx, &mut tx) {
			Ok(mut tls) => {
				assert_eq!(i, 0);
				assert_eq!(tls.write(b"hello").unwrap(), 5);
				tls.flush().unwrap();
				let mut buf = [0; 5];
				assert_eq!(tls.read(&mut buf).unwrap(), 5);
				assert_eq!(&buf, b"world");
			}
			Err(embedded_tls::TlsError::InvalidCertificate) if i != 0 => (),
			Err(e) => panic!("TLS {} {:?}", host, e),
		}
	}
	println!("[netcheck] TLS passed");
}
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
	/* The loader must clear the file-free start of this large BSS segment. */
	assert_eq!(unsafe { core::ptr::read_volatile(&raw const WORK.0[0]) }, 0);
	assert!(serix_udp(ROOT_CAP) < 0);
	if arg(1) == Some(b"deny") {
		assert!(serix_udp(CAP) < 0);
		println!("[netcheck] denied");
		exit(0)
	}
	let inventory = Handle::result(serix_open(ROOT_CAP, "/proc/serix/network")).unwrap();
	let mut info = [0; 256];
	let count = read(inventory.cap(), &mut info);
	assert!(count > 0);
	assert!(
		info[..count as usize]
			.windows(12)
			.any(|w| w == b"id=1af4:1041")
	);
	inventory.close();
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
	check_tls();
	check_ssh();
	let stale = serix_udp(CAP);
	assert!(stale > 0);
	println!("[netcheck] disconnect");
	assert_eq!(retry(|| if serix_ipv4(CAP) == -100 { 0 } else { AGAIN }), 0);
	println!("[netcheck] reconnect");
	assert_eq!(
		retry(|| match serix_ipv4(CAP) {
			-100 => AGAIN,
			n => n,
		}),
		0x0a00020f
	);
	let id = serix_udp(CAP);
	assert!(id > stale);
	assert_eq!(serix_socket_close(CAP, stale), -9);
	assert_eq!(serix_connect(CAP, id, HOST, 24531), 0);
	assert_eq!(serix_send(CAP, id, b"Serix UDP"), 9);
	buf.fill(0);
	assert_eq!(retry(|| serix_recv(CAP, id, &mut buf)), 9);
	assert_eq!(&buf[..9], b"UDP reply");
	assert_eq!(serix_socket_close(CAP, id), 0);
	exit(0)
}
