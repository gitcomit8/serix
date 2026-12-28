/*
 * ext4/kernel_stub.rs - VFS INode stubs that proxy to the ext4 daemon
 *
 * Every INode operation serialises a request into an ipc::Message, sends it
 * to EXT4_REQ_PORT, and blocks on a per-task reply port until the daemon
 * responds. The reply port ID is (EXT4_REPLY_BASE + kernel_task_id).
 *
 * Because kshell and other kernel tasks have no meaningful task_id visible
 * here, we use a fixed kernel reply port (EXT4_REPLY_BASE + 0) and serialise
 * all VFS calls through a single mutex. This is correct for single-threaded
 * shell usage; a real implementation would use per-task reply ports.
 */

extern crate alloc;
use super::ipc as proto;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use ipc::{IPC_GLOBAL, Message};
use spin::Mutex;
use vfs::{FileType, INode};

/* Expose request port value for mod.rs */
pub const EXT4_REQ_PORT_VAL: u64 = proto::EXT4_REQ_PORT;

/* One global lock so we don't interleave requests on the kernel reply port */
static STUB_LOCK: Mutex<()> = Mutex::new(());

const KERNEL_REPLY_PORT: u64 = proto::EXT4_REPLY_BASE; /* +0 for kernel tasks */

fn send_and_recv(req: Message) -> Message {
	let _g = loop {
		if let Some(guard) = STUB_LOCK.try_lock() {
			break guard;
		}
		task::task_yield();
	};
	/* Ensure kernel reply port exists */
	{
		if IPC_GLOBAL.get_port(KERNEL_REPLY_PORT).is_none() {
			let _ = IPC_GLOBAL.create_port(KERNEL_REPLY_PORT);
		}
	}
	/* Drain any stale reply messages */
	while let Some(p) = IPC_GLOBAL.get_port(KERNEL_REPLY_PORT) {
		if p.receive().is_none() {
			break;
		}
	}
	if let Some(port) = IPC_GLOBAL.get_port(proto::EXT4_REQ_PORT) {
		if port.send_kernel(req).is_err() {
			return Message::default();
		}
	} else {
		return Message::default();
	}
	IPC_GLOBAL
		.get_port(KERNEL_REPLY_PORT)
		.map(|p| p.receive_blocking())
		.unwrap_or_default()
}

fn mk_req(id: u64, ino: u32, data: &[u8]) -> Message {
	let mut msg = Message {
		id,
		..Default::default()
	};
	msg.data[0..4].copy_from_slice(&ino.to_le_bytes());
	let n = data.len().min(ipc::MAX_MSG_SIZE - 4);
	msg.data[4..4 + n].copy_from_slice(&data[..n]);
	msg.len = (4 + n) as u64;
	msg
}

/* ------------------------------------------------------------------ */

pub struct Ext4FileStub {
	pub ino: u32,
	pub volume: u64,
}
pub struct Ext4DirStub {
	pub ino: u32,
	pub volume: u64,
}

impl INode for Ext4FileStub {
	fn sync(&self) -> Result<(), &'static str> {
		if self.volume != proto::DATA_VOLUME { return Err("read-only volume"); }
		let reply = send_and_recv(mk_req(self.volume | proto::MSG_SYNC, self.ino, &[]));
		if reply.id == (proto::MSG_SYNC | 0x8000_0000) && reply.data[0] == 0 {
			Ok(())
		} else {
			Err("sync failed")
		}
	}
	fn truncate(&self) -> Result<(), &'static str> {
		if self.volume != proto::DATA_VOLUME { return Err("read-only volume"); }
		let reply = send_and_recv(mk_req(self.volume | proto::MSG_TRUNCATE, self.ino, &[]));
		if reply.id == (proto::MSG_TRUNCATE | 0x8000_0000) && reply.data[0] == 0 { Ok(()) } else { Err("truncate failed") }
	}
	fn read(&self, offset: usize, buf: &mut [u8]) -> usize {
		let mut done = 0usize;
		while done < buf.len() {
			let Some(position) = offset.checked_add(done).and_then(|n| u32::try_from(n).ok()) else {
				break;
			};
			let max = (buf.len() - done).min(proto::MAX_DATA) as u16;
			let mut d = [0u8; 8];
			d[0..4].copy_from_slice(&position.to_le_bytes());
			d[4..6].copy_from_slice(&max.to_le_bytes());
			let resp = send_and_recv(mk_req(self.volume | proto::MSG_READ, self.ino, &d));
			let actual = u16::from_le_bytes([resp.data[0], resp.data[1]]) as usize;
			if resp.id != proto::MSG_READ | 0x8000_0000
				|| actual == 0 || actual > max as usize || resp.len < (2 + actual) as u64
			{
				break;
			}
			buf[done..done + actual].copy_from_slice(&resp.data[2..2 + actual]);
			done += actual;
		}
		done
	}

	fn write(&self, offset: usize, buf: &[u8]) -> usize {
		let mut done = 0usize;
		while done < buf.len() {
			let Some(position) = offset.checked_add(done).and_then(|n| u32::try_from(n).ok()) else {
				break;
			};
			let chunk = (buf.len() - done).min(proto::MAX_DATA).min((u32::MAX - position) as usize);
			if chunk == 0 {
				break;
			}
			let mut d = [0u8; 6 + proto::MAX_DATA];
			d[0..4].copy_from_slice(&position.to_le_bytes());
			d[4..6].copy_from_slice(&(chunk as u16).to_le_bytes());
			d[6..6 + chunk].copy_from_slice(&buf[done..done + chunk]);
			let resp = send_and_recv(mk_req(self.volume | proto::MSG_WRITE, self.ino, &d));
			let written =
				u32::from_le_bytes([resp.data[0], resp.data[1], resp.data[2], resp.data[3]])
					as usize;
			if resp.id != proto::MSG_WRITE | 0x8000_0000 || resp.len < 4
				|| written == 0 || written > chunk
			{
				break;
			}
			done += written;
		}
		done
	}

	fn metadata(&self) -> FileType {
		FileType::File
	}

	fn size(&self) -> usize {
		let resp = send_and_recv(mk_req(self.volume | proto::MSG_SIZE, self.ino, &[]));
		u32::from_le_bytes([resp.data[0], resp.data[1], resp.data[2], resp.data[3]]) as usize
	}

		fn ino(&self) -> Option<u32> {
			Some(self.ino)
		}

	fn link(&self, target_dir: &Arc<dyn INode>, target_name: &str) -> Result<(), &'static str> {
		if self.volume != proto::DATA_VOLUME {
			return Err("read-only volume");
		}
		/* mk_req writes src_ino at data[0..4]; d carries the rest:
		 * [tgt_dir_ino(4)][tgt_nlen(1)][tgt_name]. Final wire layout:
		 * [src_ino(4)][tgt_dir_ino(4)][tgt_nlen(1)][tgt_name] */
		let tgt_ino = match target_dir.ino() {
			Some(ino) => ino,
			None => return Err("target not ext4"),
		};
		let nb = target_name.as_bytes();
		let nlen = nb.len();
		if nlen == 0 || nlen > 112 || nlen + 9 > ipc::MAX_MSG_SIZE {
			return Err("invalid link name length");
		}
		let mut d = [0u8; 4 + 1 + 112];
		d[0..4].copy_from_slice(&tgt_ino.to_le_bytes());
		d[4] = nlen as u8;
		d[5..5 + nlen].copy_from_slice(&nb[..nlen]);
		let resp = send_and_recv(mk_req(self.volume | proto::MSG_LINK, self.ino, &d));
		if resp.id == proto::MSG_LINK | 0x8000_0000 && resp.len == 1 && resp.data[0] == 0 {
			Ok(())
		} else {
			Err("link failed")
		}
	}
}

impl INode for Ext4DirStub {
	fn read(&self, _: usize, _: &mut [u8]) -> usize {
		0
	}
	fn write(&self, _: usize, _: &[u8]) -> usize {
		0
	}
	fn metadata(&self) -> FileType {
		FileType::Directory
	}

		fn ino(&self) -> Option<u32> {
			Some(self.ino)
		}

	fn lookup(&self, name: &str) -> Option<Arc<dyn INode>> {
		let nb = name.as_bytes();
		let nlen = nb.len().min(112);
		let mut d = [0u8; 1 + 112];
		d[0] = nlen as u8;
		d[1..1 + nlen].copy_from_slice(&nb[..nlen]);
		let resp = send_and_recv(mk_req(self.volume | proto::MSG_LOOKUP, self.ino, &d));
		let child_ino =
			u32::from_le_bytes([resp.data[0], resp.data[1], resp.data[2], resp.data[3]]);
		let ftype = resp.data[4];
		if child_ino == 0 {
			return None;
		}
		if ftype == 2 {
			Some(Arc::new(Ext4DirStub { ino: child_ino, volume: self.volume }))
		} else {
			Some(Arc::new(Ext4FileStub { ino: child_ino, volume: self.volume }))
		}
	}

	fn readdir(&self) -> Option<Vec<(String, FileType)>> {
		let mut entries = Vec::new();
		let mut skip: u16 = 0;
		loop {
			let mut d = [0u8; 2];
			d[0..2].copy_from_slice(&skip.to_le_bytes());
			let resp = send_and_recv(mk_req(self.volume | proto::MSG_READDIR, self.ino, &d));
			if resp.id != proto::MSG_READDIR | 0x8000_0000 || resp.len == 0
				|| resp.len > ipc::MAX_MSG_SIZE as u64
			{
				return None;
			}
			let count = resp.data[0] as usize;
			if count == 0 {
				break;
			}
			let mut off = 1usize;
			for _ in 0..count {
				if off + 6 > resp.len as usize {
					return None;
				}
				let _ino = u32::from_le_bytes([
					resp.data[off],
					resp.data[off + 1],
					resp.data[off + 2],
					resp.data[off + 3],
				]);
				let ft = resp.data[off + 4];
				let nlen = resp.data[off + 5] as usize;
				off += 6;
				if off + nlen > resp.len as usize {
					return None;
				}
				let name =
					String::from(core::str::from_utf8(&resp.data[off..off + nlen]).unwrap_or("?"));
				let ftype = if ft == 2 {
					FileType::Directory
				} else {
					FileType::File
				};
				entries.push((name, ftype));
				off += nlen;
				skip = skip.checked_add(1)?;
			}
		}
		Some(entries)
	}

	fn mkdir(&self, name: &str) -> Result<(), &'static str> {
		let nb = name.as_bytes();
		let nlen = nb.len().min(112);
		let mut d = [0u8; 1 + 112];
		d[0] = nlen as u8;
		d[1..1 + nlen].copy_from_slice(&nb[..nlen]);
		let resp = send_and_recv(mk_req(self.volume | proto::MSG_MKDIR, self.ino, &d));
		let child = u32::from_le_bytes([resp.data[0], resp.data[1], resp.data[2], resp.data[3]]);
		if child == 0 {
			Err("mkdir failed")
		} else {
			Ok(())
		}
	}

	fn create_file(&self, name: &str) -> Result<Arc<dyn INode>, &'static str> {
		let nb = name.as_bytes();
		let nlen = nb.len().min(112);
		let mut d = [0u8; 1 + 112];
		d[0] = nlen as u8;
		d[1..1 + nlen].copy_from_slice(&nb[..nlen]);
		let resp = send_and_recv(mk_req(self.volume | proto::MSG_CREATE, self.ino, &d));
		let child_ino =
			u32::from_le_bytes([resp.data[0], resp.data[1], resp.data[2], resp.data[3]]);
		if child_ino == 0 {
			return Err("create failed");
		}
		Ok(Arc::new(Ext4FileStub { ino: child_ino, volume: self.volume }))
	}

	fn rename(&self, old: &str, new: &str) -> Result<(), &'static str> {
		if self.volume != proto::DATA_VOLUME || old.len() + new.len() > 112 {
			return Err("unsupported rename");
		}
		let mut names = Vec::new();
		names.push(old.len() as u8);
		names.push(new.len() as u8);
		names.extend_from_slice(old.as_bytes());
		names.extend_from_slice(new.as_bytes());
		let reply = send_and_recv(mk_req(self.volume | proto::MSG_RENAME, self.ino, &names));
		if reply.id == proto::MSG_RENAME | 0x8000_0000 && reply.data[0] == 0 {
			Ok(())
		} else { Err("rename failed") }
	}
	fn unlink(&self, name: &str) -> Result<(), &'static str> {
		let nb = name.as_bytes();
		let nlen = nb.len().min(112);
		let mut d = [0u8; 1 + 112];
		d[0] = nlen as u8;
		d[1..1 + nlen].copy_from_slice(&nb[..nlen]);
		let resp = send_and_recv(mk_req(self.volume | proto::MSG_UNLINK, self.ino, &d));
		if resp.id == proto::MSG_UNLINK | 0x8000_0000 && resp.data[0] == 0 {
			Ok(())
		} else {
			Err("unlink failed")
		}
	}

	fn rmdir(&self, name: &str) -> Result<(), &'static str> {
		let nb = name.as_bytes();
		let nlen = nb.len().min(112);
		let mut d = [0u8; 1 + 112];
		d[0] = nlen as u8;
		d[1..1 + nlen].copy_from_slice(&nb[..nlen]);
		let resp = send_and_recv(mk_req(self.volume | proto::MSG_RMDIR, self.ino, &d));
		if resp.id == proto::MSG_RMDIR | 0x8000_0000 && resp.data[0] == 0 {
			Ok(())
		} else {
			Err("rmdir failed")
		}
		}

	fn insert(&self, _: &str, _: Arc<dyn INode>) -> Result<(), &'static str> {
		Err("use create_file or mkdir for ext4 directories")
	}
}
