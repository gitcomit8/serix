/* Test-only protocol with scripts/nvme-smoke.py and two disposable QEMU namespaces. */
use super::*;

const TARGET: u64 = 256;

/* The host holds the read reply until the driver has refused further work. */
fn late_completion(dev: &NvmeController) {
	let queue = &dev.io;
	let ptr = unsafe { queue.cq.as_ptr().add(queue.head as usize * 16 + 12) };
	let completion = || unsafe { read_volatile(ptr.cast::<u32>()) };
	let ready = |word: u32| (word >> 16) & 1 == queue.phase as u32;
	assert!(!ready(completion()));
	assert_eq!(unsafe { read_volatile(dev.io_buf.as_ptr()) }, 0);
	serial_println!("[NVMe] release held read");
	let deadline = Deadline::after_ms(3000).unwrap();
	while !ready(completion()) {
		assert!(!deadline.expired());
		core::hint::spin_loop();
	}
	let entry = completion();
	fence(Ordering::SeqCst);
	assert_eq!(entry as u16, queue.cid);
	assert_eq!(entry >> 17, 0);
	for i in 0..dev.lba_size as usize {
		assert_eq!(unsafe { read_volatile(dev.io_buf.as_ptr().add(i)) }, 17);
	}
	serial_println!("[NVMe] late cid={} status=0 DMA verified", queue.cid);
}

/* Both namespaces must carry the fixture signature before any writes are allowed. */
pub(super) fn run() {
	let mut a = nvme_at(0).unwrap().lock();
	let mut b = nvme_at(1).unwrap().lock();
	let mut buf = [0; 512];
	assert!(a.read_sector(0, &mut buf) && &buf[..10] == b"SERIX-TEST");
	let mode = buf[10];
	assert!(b.read_sector(0, &mut buf) && &buf[..10] == b"SERIX-PEER");
	let expected = if mode == b'c' { 42 } else { 73 };
	assert!(b.read_sector(TARGET, &mut buf) && buf == [expected; 512]);
	serial_println!("[NVMe] controller=0 test={} lba_size={}", mode, a.lba_size);
	match mode {
		b'c' | b'r' => {
			assert!(a.read_sector(TARGET, &mut buf) && buf == [17; 512]);
			assert!(a.write_sector(TARGET, &[17; 512]));
			assert!(a.is_usable());
		}
		b'l' | b'e' => assert!(!a.read_sector(TARGET, &mut buf)),
		b'f' | b'w' => assert!(!a.write_sector(TARGET, &[17; 512])),
		_ => panic!("unknown NVMe fixture"),
	}
	if !matches!(mode, b'c' | b'r') {
		assert!(!a.is_usable());
		let cid = a.io.cid;
		assert!(!a.write_sector(TARGET, &[99; 512]));
		assert!(!a.read_sector(TARGET, &mut buf));
		assert!(!a.flush());
		assert_eq!(a.io.cid, cid);
	}
	serial_println!("[NVMe] controller=1 checking peer");
	assert!(b.read_sector(TARGET, &mut buf) && buf == [expected; 512]);
	assert!(b.write_sector(TARGET, &[73; 512]));
	if mode == b'l' {
		assert_eq!(crate::outstanding_commands(), 1);
		late_completion(&a);
		assert!(!a.write_sector(TARGET, &[99; 512]));
	}
	if mode == b'l' {
		assert!(a.read_sector(TARGET, &mut buf) && buf == [17; 512]);
		assert!(a.is_usable());
		assert_eq!(crate::outstanding_commands(), 0);
		serial_println!("[NVMe] late read queue reused");
	}
	assert!(b.read_sector(TARGET, &mut buf) && buf == [73; 512]);
	serial_println!("[NVMe] isolation passed");
}
