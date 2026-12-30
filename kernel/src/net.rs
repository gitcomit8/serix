/* Demand-driven IPv4. One bounded poll per syscall, no sleeping under the NIC lock. */
use alloc::{vec, vec::Vec};
use drivers::virtio::net::Ethernet;
use smoltcp::{
	iface::{Config, Interface, SocketHandle, SocketSet},
	phy::{Device, DeviceCapabilities, RxToken, TxToken},
	socket::{dhcpv4, tcp, udp},
	time::Instant,
	wire::{EthernetAddress, IpAddress, IpEndpoint, Ipv4Address},
};
use spin::Mutex;

const MTU: usize = 1514;
const AGAIN: i64 = -11;
const INVALID: i64 = -22;
static STACK: Mutex<Option<Stack>> = Mutex::new(None);

struct Link<'a>(&'a mut Ethernet);
struct Rx([u8; MTU], usize);
struct Tx<'a>(&'a mut Ethernet);

impl RxToken for Rx {
	fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
		f(&self.0[..self.1])
	}
}

impl TxToken for Tx<'_> {
	fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, f: F) -> R {
		let mut frame = [0; MTU];
		let result = f(&mut frame[..len]);
		/* Ethernet minimum without FCS. The device is exclusively held. */
		self.0.send(&frame[..len.max(60)]);
		result
	}
}

impl Device for Link<'_> {
	type RxToken<'a>
		= Rx
	where
		Self: 'a;
	type TxToken<'a>
		= Tx<'a>
	where
		Self: 'a;
	fn receive(&mut self, _: Instant) -> Option<(Rx, Tx<'_>)> {
		if !self.0.can_send() {
			return None;
		}
		let mut data = [0; MTU];
		let n = self.0.receive(&mut data)?;
		Some((Rx(data, n), Tx(self.0)))
	}
	fn transmit(&mut self, _: Instant) -> Option<Tx<'_>> {
		self.0.can_send().then_some(Tx(self.0))
	}
	fn capabilities(&self) -> DeviceCapabilities {
		let mut caps = DeviceCapabilities::default();
		caps.max_transmission_unit = MTU;
		caps.max_burst_size = Some(1);
		caps
	}
}

struct Entry {
	owner: u64,
	id: u64,
	handle: SocketHandle,
	peer: Option<IpEndpoint>,
	stream: bool,
	local: u16,
}

struct Stack {
	iface: Interface,
	sockets: SocketSet<'static>,
	dhcp: SocketHandle,
	dns: Option<Ipv4Address>,
	entries: Vec<Entry>,
	next: u64,
}

impl Stack {
	fn new(link: &mut Link, now: Instant) -> Self {
		let mut config = Config::new(EthernetAddress(link.0.mac).into());
		config.random_seed = now.total_micros() as u64;
		let iface = Interface::new(config, link, now);
		let mut sockets = SocketSet::new(Vec::new());
		let dhcp = sockets.add(dhcpv4::Socket::new());
		Self {
			iface,
			sockets,
			dhcp,
			dns: None,
			entries: Vec::new(),
			next: 1,
		}
	}

	/* Do not allow an unbounded RX stream to monopolize syscall execution. */
	fn poll(&mut self, link: &mut Link, now: Instant) {
		self.iface.poll_ingress_single(now, link, &mut self.sockets);
		if let Some(event) = self.sockets.get_mut::<dhcpv4::Socket>(self.dhcp).poll() {
			self.iface.routes_mut().remove_default_ipv4_route();
			self.iface.update_ip_addrs(|ips| ips.clear());
			self.dns = None;
			if let dhcpv4::Event::Configured(c) = event {
				self.dns = c.dns_servers.first().copied();
				self.iface.update_ip_addrs(|ips| {
					let _ = ips.push(c.address.into());
				});
				if let Some(gateway) = c.router {
					let _ = self.iface.routes_mut().add_default_ipv4_route(gateway);
				}
			}
		}
		self.iface.poll_egress(now, link, &mut self.sockets);
	}

	fn remove(&mut self, index: usize) {
		let entry = self.entries.swap_remove(index);
		self.sockets.remove(entry.handle);
	}

	fn request(
		&mut self,
		owner: u64,
		op: u32,
		id: u64,
		arg: u64,
		data: &mut [u8],
	) -> Result<i64, i64> {
		if op == 6 {
			return self.dns.map(|ip| u32::from(ip) as i64).ok_or(AGAIN);
		}
		if op == 0 {
			return self
				.iface
				.ipv4_addr()
				.map(|a| u32::from(a) as i64)
				.ok_or(AGAIN);
		}
		if matches!(op, 1 | 7) {
			if self.entries.len() >= 8 || self.next > i64::MAX as u64 {
				return Err(-24);
			}
			let id = self.next;
			self.next += 1;
			let local = (0..=8)
				.map(|n| 49152 + ((id + n) % 16384) as u16)
				.find(|p| !self.entries.iter().any(|e| e.local == *p))
				.ok_or(-24i64)?;
			let stream = op == 7;
			let handle = if stream {
				let buffer = || tcp::SocketBuffer::new(vec![0; 4096]);
				let mut socket = tcp::Socket::new(buffer(), buffer());
				socket.set_timeout(Some(smoltcp::time::Duration::from_secs(15)));
				self.sockets.add(socket)
			} else {
				let buffer =
					|| udp::PacketBuffer::new(vec![udp::PacketMetadata::EMPTY; 2], vec![0; 3000]);
				let mut socket = udp::Socket::new(buffer(), buffer());
				socket.bind(local).map_err(|_| INVALID)?;
				self.sockets.add(socket)
			};
			self.entries.push(Entry {
				owner,
				id,
				handle,
				peer: None,
				stream,
				local,
			});
			return Ok(id as i64);
		}
		let index = self
			.entries
			.iter()
			.position(|e| e.owner == owner && e.id == id)
			.ok_or(-9i64)?;
		if op == 2 {
			self.remove(index);
			return Ok(0);
		}
		let e = &mut self.entries[index];
		if op == 3 {
			let ip = Ipv4Address::from(arg as u32);
			let port = (arg >> 32) as u16;
			if ip.is_unspecified()
				|| ip.is_multicast()
				|| ip.is_broadcast()
				|| port == 0
				|| arg >> 48 != 0
			{
				return Err(INVALID);
			}
			let peer = IpEndpoint::new(IpAddress::Ipv4(ip), port);
			if e.stream {
				if e.peer.is_some() {
					return Err(-106);
				}
				self.sockets
					.get_mut::<tcp::Socket>(e.handle)
					.connect(self.iface.context(), peer, e.local)
					.map_err(|_| -101i64)?;
			}
			e.peer = Some(peer);
			return Ok(0);
		}
		let peer = e.peer.ok_or(-107i64)?;
		if e.stream {
			let socket = self.sockets.get_mut::<tcp::Socket>(e.handle);
			if socket.state() == tcp::State::SynSent {
				return Err(AGAIN);
			}
			return match op {
				4 if !socket.may_send() => Err(-32),
				4 if !socket.can_send() => Err(AGAIN),
				4 => socket.send_slice(data).map(|n| n as i64).map_err(|_| -32),
				5 if socket.can_recv() => {
					socket.recv_slice(data).map(|n| n as i64).map_err(|_| -104)
				}
				5 if socket.may_recv() => Err(AGAIN),
				5 if socket.state() == tcp::State::Closed => Err(-104),
				5 => Ok(0),
				8 => {
					socket.close();
					Ok(0)
				}
				_ => Err(INVALID),
			};
		}
		let socket = self.sockets.get_mut::<udp::Socket>(e.handle);
		match op {
			4 => {
				socket.send_slice(&*data, peer).map_err(|_| AGAIN)?;
				Ok(data.len() as i64)
			}
			5 => {
				let (bytes, meta) = socket.recv().map_err(|_| AGAIN)?;
				if meta.endpoint != peer {
					return Err(AGAIN);
				}
				if bytes.len() > data.len() {
					return Err(-90);
				}
				data[..bytes.len()].copy_from_slice(bytes);
				Ok(bytes.len() as i64)
			}
			_ => Err(INVALID),
		}
	}
}

/* Revoke all process-local tokens on exit and successful image replacement. */
pub fn cleanup(owner: u64) {
	x86_64::instructions::interrupts::without_interrupts(|| {
		if let Some(stack) = STACK.lock().as_mut() {
			for i in (0..stack.entries.len()).rev() {
				if stack.entries[i].owner == owner {
					stack.remove(i);
				}
			}
		}
	})
}

/* Copy through validated user pages outside the network locks. */
pub fn call(command: u64, id: u64, arg: u64) -> u64 {
	let Some(nic) = drivers::virtio::net::device() else {
		return (-19i64) as u64;
	};
	let Some(ms) = hal::acpi_time::milliseconds() else {
		return (-19i64) as u64;
	};
	let op = command as u32;
	let len = (command >> 32) as usize;
	let mut buf = [0; 1472];
	if len > buf.len() {
		return (-90i64) as u64;
	}
	let data = &mut buf[..len];
	if op == 4
		&& let Err(err) = crate::syscall::copy_from_user(arg, data)
	{
		return err;
	}
	let owner = task::scheduler::current_task_id();
	let result = x86_64::instructions::interrupts::without_interrupts(|| {
		let mut stack = STACK.lock();
		let mut nic = nic.lock();
		let mut link = Link(&mut nic);
		let now = Instant::from_millis(ms as i64);
		let stack = stack.get_or_insert_with(|| Stack::new(&mut link, now));
		/* Drop endpoints and restart DHCP without recycling socket IDs. */
		if !link.0.link_up() {
			while !stack.entries.is_empty() {
				stack.remove(0);
			}
			stack.sockets.get_mut::<dhcpv4::Socket>(stack.dhcp).reset();
			return Err(-100);
		}
		stack.poll(&mut link, now);
		let result = stack.request(owner, op, id, arg, data);
		stack.iface.poll_egress(now, &mut link, &mut stack.sockets);
		result
	});
	match result {
		Ok(n) if op == 5 => {
			crate::syscall::copy_to_user(arg, &data[..n as usize]).map_or_else(|e| e, |_| n as u64)
		}
		Ok(n) | Err(n) => n as u64,
	}
}
