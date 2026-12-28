/*
 * ext4d/src/main.rs - ext4 Filesystem Daemon (Ring 3)
 *
 * Runs as a userspace process. Uses the delegated payload partition, parses the ext4 filesystem,
 * and serves VFS operations forwarded by the kernel stub via IPC.
 *
 * Port topology:
 *   Listens on:  EXT4_REQ_PORT  (0x4E00)
 *   Replies to:  EXT4_REPLY_BASE (shared kernel reply port)
 */

#![no_std]
#![no_main]
extern crate alloc;
extern crate ulib;

/* ------------------------------------------------------------------ */
/*  Userspace bump allocator (64 KiB)                                  */
/* ------------------------------------------------------------------ */

use core::alloc::{GlobalAlloc, Layout};
use core::sync::atomic::{AtomicUsize, Ordering};

const HEAP_SIZE: usize = 65536;

#[repr(align(16))]
struct HeapStorage([u8; HEAP_SIZE]);

static mut HEAP: HeapStorage = HeapStorage([0u8; HEAP_SIZE]);
static HEAP_POS: AtomicUsize = AtomicUsize::new(0);

struct BumpAllocator;

unsafe impl GlobalAlloc for BumpAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        loop {
            let pos = HEAP_POS.load(Ordering::Relaxed);
            let aligned = (pos + layout.align() - 1) & !(layout.align() - 1);
            let new_pos = aligned + layout.size();
            if new_pos > HEAP_SIZE {
                return core::ptr::null_mut();
            }
            if HEAP_POS
                .compare_exchange(pos, new_pos, Ordering::SeqCst, Ordering::Relaxed)
                .is_ok()
            {
                return unsafe { core::ptr::addr_of_mut!(HEAP).cast::<u8>().add(aligned) };
            }
        }
    }

    unsafe fn dealloc(&self, _ptr: *mut u8, _layout: Layout) {
        /* bump allocator: dealloc is a no-op */
    }
}

#[global_allocator]
static ALLOCATOR: BumpAllocator = BumpAllocator;

use fs::ext4::{
	bgdt::BgDescTable, bitmap_alloc, dir, extent, inode::Inode, ipc as proto,
	journal, superblock::Superblock,
};
#[allow(unused_imports)]
use fs::BlockDev;
use ulib::{ read, recv_ipc_blocking, send_ipc, write, IpcMsg, IPC_MAX_DATA, EXT4_REPLY_CAP, EXT4_REQUEST_CAP, EXT4_DEVICE_CAP};

use core::panic::PanicInfo;

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
	ulib::exit(-1);
}

/* ------------------------------------------------------------------ */
/*  Block device adapter: fd + cap → BlockDev                          */
/* ------------------------------------------------------------------ */

mod redo;

struct FdBlockDev {
	log: Option<&'static redo::Redo>,
	cap: ulib::CapabilityRef,
}

impl FdBlockDev {
	fn raw_read(&self, sector: u64, buf: &mut [u8; 512]) -> bool {
		let offset = (sector * 512) as usize;
		if ulib::seek(self.cap, offset) != 0 { return false; }
		read(self.cap, buf) == 512
	}

	fn raw_write(&self, sector: u64, buf: &[u8; 512]) -> bool {
		let offset = (sector * 512) as usize;
		if ulib::seek(self.cap, offset) != 0 { return false; }
		write(self.cap, buf) == 512isize
	}

}

impl fs::BlockDev for FdBlockDev {
	fn read_block(&self, sector: u64, buf: &mut [u8; 512]) -> bool {
		if let Some(log) = self.log {
			if log.read(sector, buf) { return true; }
			if !self.raw_read(sector, buf) {
				log.failed.set(true);
				return false;
			}
			return true;
		}
		self.raw_read(sector, buf)
	}

	fn write_block(&self, sector: u64, buf: &[u8; 512]) -> bool {
		if let Some(log) = self.log.filter(|log| log.enabled()) {
			return log.stage(sector, buf);
		}
		self.raw_write(sector, buf)
	}

	fn sector_count(&self) -> u64 {
		u64::MAX
	}
}

/* ------------------------------------------------------------------ */
/*  Request handler                                                    */
/* ------------------------------------------------------------------ */

struct State<'a> {
	dev: &'a FdBlockDev,
	sb: Superblock,
	bgdt: BgDescTable,
	read_only: bool,
}

/*
 * handle - Dispatch one IPC request and fill the reply message
 * @state: mutable filesystem state
 * @req:   incoming request message
 * @reply: reply message to populate
 */
fn handle(state: &mut State, req: &IpcMsg, reply: &mut IpcMsg) {
	reply.id = req.id | 0x8000_0000;
	reply.len = 4;
	let d = &req.data;

	if state.read_only && !matches!(req.id, proto::MSG_LOOKUP | proto::MSG_READ |
		proto::MSG_STAT | proto::MSG_SIZE | proto::MSG_READDIR) {
		reply.id = u64::MAX;
		/* Writes and creates return a count or inode. Other mutations return status. */
		reply.data[0] = u8::from(!matches!(req.id,
			proto::MSG_WRITE | proto::MSG_CREATE | proto::MSG_MKDIR));
		return;
	}
	match req.id {
		/* Serialized requests and write-through block devices make this a barrier. */
		proto::MSG_SYNC => reply.data[0] = 0,
		proto::MSG_LOOKUP => {
			reply.len = 5;
			let parent_ino = u32::from_le_bytes([d[0], d[1], d[2], d[3]]);
			let nlen = d[4] as usize;
			/* name starts at d[5] (mk_req: [0..4]=ino, [4]=nlen, [5..]=name) */
			let nlen_clamped = nlen.min(112);
			let name = core::str::from_utf8(&d[5..5 + nlen_clamped]).unwrap_or("");
			let parent = match Inode::read(state.dev, &state.sb, &state.bgdt, parent_ino) {
				Some(i) => i,
				None => {
					reply.data[4] = 0;
					return;
				}
			};
			match dir::lookup_in_dir(state.dev, &state.sb, &state.bgdt, &parent, name) {
				Some(child_ino) => {
					reply.data[0..4].copy_from_slice(&child_ino.to_le_bytes());
					let child = Inode::read(state.dev, &state.sb, &state.bgdt, child_ino);
					reply.data[4] = child
						.map(|i| if i.is_dir() { 2u8 } else { 1u8 })
						.unwrap_or(0);
				}
				None => {
					reply.data[0..4].copy_from_slice(&0u32.to_le_bytes());
					reply.data[4] = 0;
				}
			}
		}

		proto::MSG_STAT => {
			let ino = u32::from_le_bytes([d[0], d[1], d[2], d[3]]);
			if let Some(inode) = Inode::read(state.dev, &state.sb, &state.bgdt, ino) {
				let sz = inode.size() as u64;
				reply.data[0..8].copy_from_slice(&sz.to_le_bytes());
				reply.data[8] = if inode.is_dir() { 1 } else { 0 };
				reply.len = 9;
			}
		}

		proto::MSG_SIZE => {
			let ino = u32::from_le_bytes([d[0], d[1], d[2], d[3]]);
			let sz = Inode::read(state.dev, &state.sb, &state.bgdt, ino)
				.map(|i| i.size() as u32)
				.unwrap_or(0);
			reply.data[0..4].copy_from_slice(&sz.to_le_bytes());
		}

		proto::MSG_READ => {
			let ino = u32::from_le_bytes([d[0], d[1], d[2], d[3]]);
			let offset = u32::from_le_bytes([d[4], d[5], d[6], d[7]]) as usize;
			let max_len = u16::from_le_bytes([d[8], d[9]]) as usize;
			let max_len = max_len.min(proto::MAX_DATA);
			let inode = match Inode::read(state.dev, &state.sb, &state.bgdt, ino) {
				Some(i) => i,
				None => {
					reply.data[0..2].copy_from_slice(&0u16.to_le_bytes());
					return;
				}
			};
			let file_size = inode.size();
			if offset >= file_size {
				reply.data[0..2].copy_from_slice(&0u16.to_le_bytes());
				return;
			}
			let bsz = state.sb.block_size();
			let to_read = max_len.min(file_size - offset);
			let blk_idx = (offset / bsz) as u32;
			let blk_off = offset % bsz;
			let phys = match extent::get_block(state.dev, &state.sb, &inode.block, blk_idx) {
				Some(p) => p,
				None => {
					/* Sparse extent inside the file. */
					let n = (bsz - blk_off).min(to_read);
					reply.data[..2].copy_from_slice(&(n as u16).to_le_bytes());
					reply.len = (2 + n) as u64;
					return;
				}
			};
			/* Read the full block, copy the requested slice */
			let mut blk_buf = alloc::vec![0u8; bsz];
			let spb = state.sb.sectors_per_block();
			let sec = state.sb.block_to_sector(phys as u64);
			let mut off2 = 0usize;
			for s in 0..spb as usize {
				let mut sec_buf = [0u8; 512];
				state.dev.read_block(sec + s as u64, &mut sec_buf);
				blk_buf[off2..off2 + 512].copy_from_slice(&sec_buf);
				off2 += 512;
			}
			let avail = (bsz - blk_off).min(to_read);
			reply.data[2..2 + avail].copy_from_slice(&blk_buf[blk_off..blk_off + avail]);
			reply.data[0..2].copy_from_slice(&(avail as u16).to_le_bytes());
			reply.len = (2 + avail) as u64;
		}

		proto::MSG_WRITE => {

			let ino = u32::from_le_bytes([d[0], d[1], d[2], d[3]]);
			let offset = u32::from_le_bytes([d[4], d[5], d[6], d[7]]) as usize;
			let len = u16::from_le_bytes([d[8], d[9]]) as usize;
			let len = len.min(proto::MAX_DATA);
			let src = &d[10..10 + len];
			let mut inode = match Inode::read(state.dev, &state.sb, &state.bgdt, ino) {
				Some(i) => i,
				None => {
					reply.data[0..4].copy_from_slice(&0u32.to_le_bytes());
					return;
				}
			};
			let bsz = state.sb.block_size();
			let blk_idx = (offset / bsz) as u32;
			let blk_off = offset % bsz;
			let phys = match extent::get_block(state.dev, &state.sb, &inode.block, blk_idx) {
				Some(block) => block,
				None => {
					let Some(block) = bitmap_alloc::alloc_block(state.dev, &mut state.sb, &mut state.bgdt) else { return; };
					let sec = state.sb.block_to_sector(block as u64);
					for sector in 0..state.sb.sectors_per_block() as u64 {
						if !state.dev.write_block(sec + sector, &[0; 512]) {
							bitmap_alloc::free_block(state.dev, &mut state.sb, &mut state.bgdt, block);
							return;
						}
					}
					if !extent::set_block(state.dev, &mut state.sb, &mut state.bgdt, &mut inode.block, blk_idx, block) {
						bitmap_alloc::free_block(state.dev, &mut state.sb, &mut state.bgdt, block);
						return;
					}
					inode.blocks += state.sb.sectors_per_block() as u32;
					block
				}
			};
			/* Read-modify-write the target block */
			let mut blk_buf = alloc::vec![0u8; bsz];
			let spb = state.sb.sectors_per_block();
			let sec = state.sb.block_to_sector(phys as u64);
			let mut o = 0usize;
			for s in 0..spb as usize {
				let mut sb = [0u8; 512];
				state.dev.read_block(sec + s as u64, &mut sb);
				blk_buf[o..o + 512].copy_from_slice(&sb);
				o += 512;
			}
			let avail = (bsz - blk_off).min(len);
			blk_buf[blk_off..blk_off + avail].copy_from_slice(&src[..avail]);
			let mut o = 0usize;
			for s in 0..spb as usize {
				let mut sb = [0u8; 512];
				sb.copy_from_slice(&blk_buf[o..o + 512]);
				state.dev.write_block(sec + s as u64, &sb);
				o += 512;
			}
			let new_end = offset + avail;
			if new_end > inode.size() {
				inode.size = new_end as u32;
			}
			if !inode.write(state.dev, &state.sb, &state.bgdt) { return; }
			reply.data[0..4].copy_from_slice(&(avail as u32).to_le_bytes());
		}

		proto::MSG_TRUNCATE => {
			reply.data[0] = 1;
			let ino = u32::from_le_bytes(d[..4].try_into().unwrap());
			let Some(mut inode) = Inode::read(state.dev, &state.sb, &state.bgdt, ino) else { return; };
			if !inode.is_file() || inode.flags & fs::ext4::inode::EXT4_EXTENTS_FL == 0 { return; }
			/* Only inline, initialized extents are currently supported for destructive truncation. */
			let mut raw = [0u8; 60];
			for (chunk, word) in raw.chunks_exact_mut(4).zip(inode.block) { chunk.copy_from_slice(&word.to_le_bytes()); }
			let entries = u16::from_le_bytes([raw[2], raw[3]]) as usize;
			let magic = u16::from_le_bytes([raw[0], raw[1]]);
			let depth = u16::from_le_bytes([raw[6], raw[7]]);
			if inode.size() != 0 && magic != 0xF30A || depth != 0 || entries > 4 { return; }
			let mut ranges: alloc::vec::Vec<core::ops::Range<u32>> = alloc::vec::Vec::new();
			let mut count = 0u32;
			for entry in raw[12..12 + entries * 12].chunks_exact(12) {
				let len = u16::from_le_bytes([entry[4], entry[5]]) as u32;
				let first = u32::from_le_bytes(entry[8..12].try_into().unwrap());
				if len == 0 || len > 32768 || entry[6..8] != [0, 0] || first < state.sb.first_data_block || first.checked_add(len).is_none_or(|end| end > state.sb.blocks_count_lo) { return; }
				if ranges.iter().any(|range| first < range.end && range.start < first + len) { return; }
				count += len;
				ranges.push(first..first + len);
			}
			if count * state.sb.sectors_per_block() as u32 != inode.blocks { return; }
			inode.size = 0;
			inode.blocks = 0;
			inode.block = [0; 15];
			/* Keep a valid empty extent root (magic 0xF30A, zero entries)
			 * so e2fsck sees a well-formed truncated inode. */
			inode.block[0] = u32::from_le_bytes([0x0A, 0xF3, 0, 0]);
			inode.block[1] = 4;
			if !inode.write(state.dev, &state.sb, &state.bgdt) { reply.data[0] = 1; return; }
			for range in ranges {
				for block in range { bitmap_alloc::free_block(state.dev, &mut state.sb, &mut state.bgdt, block); }
			}
			reply.data[0] = 0;
		}

		proto::MSG_LINK => {
			/* Request: [0..4]=src_ino, [4..8]=tgt_dir_ino, [8]=tgt_nlen, [9..]=tgt_name
			 * Reply:   [0]=status (0=success, 1=failure)
			 */
			reply.data[0] = 1; /* failure by default */

			if req.len < 9 {
				reply.len = 1;
				return;
			}
			let src_ino = u32::from_le_bytes(d[..4].try_into().unwrap());
			let tgt_dir_ino = u32::from_le_bytes(d[4..8].try_into().unwrap());
			let tgt_nlen = d[8] as usize;
			if tgt_nlen == 0 || tgt_nlen > 112 || 9 + tgt_nlen > req.len as usize || 9 + tgt_nlen > d.len() {
				reply.len = 1;
				return;
			}
			let tgt_name = match core::str::from_utf8(&d[9..9 + tgt_nlen]) {
				Ok(s) => s,
				Err(_) => {
					reply.len = 1;
					return;
				}
			};

			/* Read the source inode (the file being linked to) */
			let mut target_inode = match Inode::read(state.dev, &state.sb, &state.bgdt, src_ino) {
				Some(i) => i,
				None => {
					reply.len = 1;
					return;
				}
			};

			/* Validate: must be a regular file, not a directory */
			if !target_inode.is_file() || target_inode.links_count == 0 {
				reply.len = 1;
				return;
			}

			/* Read target directory */
			let mut tgt_dir = match Inode::read(state.dev, &state.sb, &state.bgdt, tgt_dir_ino) {
				Some(i) => i,
				None => {
					reply.len = 1;
					return;
				}
			};

			/* Validate: target must be a directory */
			if !tgt_dir.is_dir() {
				reply.len = 1;
				return;
			}

			/* Check: target name must not already exist */
			if dir::lookup_in_dir(state.dev, &state.sb, &state.bgdt, &tgt_dir, tgt_name).is_some() {
				reply.len = 1;
				return;
			}

			/* Check: links_count below limit */
			if target_inode.links_count >= 65000 {
				reply.len = 1;
				return;
			}

			/* Create new directory entry in target directory */
			target_inode.links_count += 1;
			if !target_inode.write(state.dev, &state.sb, &state.bgdt) { return; }
			if !dir::add_entry(state.dev, &mut state.sb, &mut state.bgdt, &mut tgt_dir,
				tgt_name, src_ino, dir::EXT4_FT_REG_FILE)
			{
				target_inode.links_count -= 1;
				target_inode.write(state.dev, &state.sb, &state.bgdt);
				return;
			}

			reply.data[0] = 0; /* success */
			reply.len = 1;
		}

		proto::MSG_READDIR => {
			let ino = u32::from_le_bytes([d[0], d[1], d[2], d[3]]);
			let skip = u16::from_le_bytes([d[4], d[5]]) as usize;
			let inode = match Inode::read(state.dev, &state.sb, &state.bgdt, ino) {
				Some(i) => i,
				None => {
					reply.data[0] = 0;
					return;
				}
			};
			/* Paged read: only one page's worth of entries is ever built,
			 * so the bump heap survives a listing of a large directory. */
			const PAGE_LIMIT: usize = 8;
			let page = dir::readdir_page(
				state.dev,
				&state.sb,
				&state.bgdt,
				&inode,
				skip as u16,
				PAGE_LIMIT,
			);
			let mut out_off = 1usize;
			let mut count = 0u8;
			for (name, ftype) in &page {
				let nb = name.as_bytes();
				let nlen = nb.len();
				if out_off + 6 + nlen > IPC_MAX_DATA {
					break;
				}
				/* ino (unused in response) */
				reply.data[out_off..out_off + 4].copy_from_slice(&0u32.to_le_bytes());
				reply.data[out_off + 4] = if *ftype == vfs::FileType::Directory {
					2
				} else {
					1
				};
				reply.data[out_off + 5] = nlen as u8;
				reply.data[out_off + 6..out_off + 6 + nlen].copy_from_slice(nb);
				out_off += 6 + nlen;
				count += 1;
			}
			reply.data[0] = count;
			reply.len = out_off as u64;
		}

		proto::MSG_MKDIR | proto::MSG_CREATE => {
			let directory = req.id == proto::MSG_MKDIR;
			let parent_ino = u32::from_le_bytes(d[..4].try_into().unwrap());
			let nlen = d[4] as usize;
			if nlen == 0 || nlen > 112 || req.len < (5 + nlen) as u64 { return; }
			let Ok(name) = core::str::from_utf8(&d[5..5 + nlen]) else { return; };
			if matches!(name, "." | "..") || name.contains(['/', '\0']) { return; }
			let Some(mut parent) = Inode::read(state.dev, &state.sb, &state.bgdt, parent_ino) else { return; };
			if !parent.is_dir() || (directory && parent.links_count == u16::MAX)
				|| dir::lookup_in_dir(state.dev, &state.sb, &state.bgdt, &parent, name).is_some()
			{ return; }
			let Some(child_ino) = bitmap_alloc::alloc_inode(state.dev, &mut state.sb, &mut state.bgdt) else { return; };
			let mut child = Inode {
				mode: if directory { fs::ext4::inode::EXT4_S_IFDIR | 0o755 } else { fs::ext4::inode::EXT4_S_IFREG | 0o644 },
				links_count: if directory { 2 } else { 1 },
				size: 0, blocks: 0, flags: fs::ext4::inode::EXT4_EXTENTS_FL,
				/* Valid empty extent root: magic 0xF30A, zero entries. */
				block: [0x0000_F30A, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
				ino: child_ino,
			};
			let mut allocated_block = None;
			if directory {
				let Some(block) = bitmap_alloc::alloc_block(state.dev, &mut state.sb, &mut state.bgdt) else {
					bitmap_alloc::free_inode(state.dev, &mut state.sb, &mut state.bgdt, child_ino);
					return;
				};
				allocated_block = Some(block);
				let bsz = state.sb.block_size();
				let spb = state.sb.sectors_per_block();
				let mut data = alloc::vec![0u8; bsz];
				data[..4].copy_from_slice(&child_ino.to_le_bytes());
				data[4..6].copy_from_slice(&12u16.to_le_bytes());
				data[6] = 1; data[7] = dir::EXT4_FT_DIR; data[8] = b'.';
				data[12..16].copy_from_slice(&parent_ino.to_le_bytes());
				data[16..18].copy_from_slice(&((bsz - 12) as u16).to_le_bytes());
				data[18] = 2; data[19] = dir::EXT4_FT_DIR; data[20..22].copy_from_slice(b"..");
				let sector = state.sb.block_to_sector(block as u64);
				let written = data.chunks_exact(512).enumerate().all(|(i, bytes)| state.dev.write_block(sector + i as u64, bytes.try_into().unwrap()));
				if !written || !extent::set_block(state.dev, &mut state.sb, &mut state.bgdt, &mut child.block, 0, block) {
					bitmap_alloc::free_block(state.dev, &mut state.sb, &mut state.bgdt, block);
					bitmap_alloc::free_inode(state.dev, &mut state.sb, &mut state.bgdt, child_ino);
					return;
				}
				child.size = bsz as u32;
				child.blocks = spb as u32;
			}
			let file_type = if directory { dir::EXT4_FT_DIR } else { dir::EXT4_FT_REG_FILE };
			if !child.write(state.dev, &state.sb, &state.bgdt)
				|| !dir::add_entry(state.dev, &mut state.sb, &mut state.bgdt, &mut parent, name, child_ino, file_type)
			{
				child.links_count = 0;
				child.write(state.dev, &state.sb, &state.bgdt);
				if let Some(block) = allocated_block { bitmap_alloc::free_block(state.dev, &mut state.sb, &mut state.bgdt, block); }
				bitmap_alloc::free_inode(state.dev, &mut state.sb, &mut state.bgdt, child_ino);
				return;
			}
			if directory {
				parent.links_count += 1;
				if !parent.write(state.dev, &state.sb, &state.bgdt) {
					/* Undo the link so a failed parent write cannot leave
					 * a linked orphan behind. */
					let _ = dir::remove_entry(state.dev, &state.sb, &state.bgdt, &parent, name);
					if let Some(block) = allocated_block {
						bitmap_alloc::free_block(state.dev, &mut state.sb, &mut state.bgdt, block);
					}
					bitmap_alloc::free_inode(state.dev, &mut state.sb, &mut state.bgdt, child_ino);
					return;
				}
				let group = state.sb.inode_block_group(child_ino) as usize;
				state.bgdt.get_mut(group).used_dirs += 1;
				state.bgdt.write_entry(state.dev, &state.sb, group);
			}
			reply.data[..4].copy_from_slice(&child_ino.to_le_bytes());
		}

		proto::MSG_UNLINK => {
			/* Default to failure; only an explicit removal sets success. */
			reply.data[0] = 1;
			let parent_ino = u32::from_le_bytes(d[..4].try_into().unwrap());
			let nlen = d[4] as usize;
			if nlen == 0 || nlen > 112 || req.len < (5 + nlen) as u64 { return; }
			let Ok(name) = core::str::from_utf8(&d[5..5 + nlen]) else { return; };
			let Some(parent) = Inode::read(state.dev, &state.sb, &state.bgdt, parent_ino) else { return; };
			let Some(child_ino) = dir::lookup_in_dir(state.dev, &state.sb, &state.bgdt, &parent, name) else {
				reply.data[0] = 1;
				return;
			};
			let Some(mut child) = Inode::read(state.dev, &state.sb, &state.bgdt, child_ino) else {
				reply.data[0] = 1;
				return;
			};
			/* Directories need rmdir; stale or reserved inodes are refused. */
			if child.is_dir() || child.links_count == 0 {
				reply.data[0] = 1;
				return;
			}
			if child.links_count > 1 {
				/* Hardlinked: drop only this link, keep data and inode. */
				if !dir::remove_entry(state.dev, &state.sb, &state.bgdt, &parent, name) {
					reply.data[0] = 1;
					return;
				}
				child.links_count -= 1;
				if !child.write(state.dev, &state.sb, &state.bgdt) { reply.data[0] = 1; return; }
				reply.data[0] = 0;
				return;
			}
			/* Final link: unlink the entry first so a failed removal
			 * cannot leave freed blocks still referenced. */
			if !dir::remove_entry(state.dev, &state.sb, &state.bgdt, &parent, name) {
				reply.data[0] = 1;
				return;
			}
			let bsz = state.sb.block_size();
			let n_blks = (child.size() + bsz - 1) / bsz;
			for b in 0..n_blks as u32 {
				if let Some(phys) = extent::get_block(state.dev, &state.sb, &child.block, b) {
					bitmap_alloc::free_block(state.dev, &mut state.sb, &mut state.bgdt, phys);
				}
			}
			bitmap_alloc::free_inode(state.dev, &mut state.sb, &mut state.bgdt, child_ino);
			reply.data[0] = 0;
		}

		proto::MSG_RMDIR => {
			/* Default to failure; only a successful removal sets success. */
			reply.data[0] = 1;

			let parent_ino = u32::from_le_bytes(d[..4].try_into().unwrap());
			let nlen = d[4] as usize;
			if nlen == 0 || nlen > 112 || req.len < (5 + nlen) as u64 { return; }
			let Ok(name) = core::str::from_utf8(&d[5..5 + nlen]) else { return; };

			/* Read and mutate parent inode */
			let mut parent = match Inode::read(state.dev, &state.sb, &state.bgdt, parent_ino) {
				Some(i) => i,
				None => {
					reply.data[0] = 1;
					return;
				}
			};

			match dir::rmdir(state.dev, &mut state.sb, &mut state.bgdt, &mut parent, name) {
				Ok(()) => reply.data[0] = 0,
				Err(_) => {
					reply.data[0] = 1;
					return;
				}
			}

		}

		_ => {
			reply.data[0] = 0xFF;
		} /* unknown request */
	}
}

/* ------------------------------------------------------------------ */
/*  Entry point                                                        */
/* ------------------------------------------------------------------ */

fn transaction(state: &mut State, req: &IpcMsg, reply: &mut IpcMsg) {
	let log = state.dev.log.unwrap();
	let count_result = matches!(req.id, proto::MSG_CREATE | proto::MSG_MKDIR | proto::MSG_WRITE);
	let mutation = count_result || matches!(req.id, proto::MSG_LINK | proto::MSG_UNLINK |
		proto::MSG_TRUNCATE | proto::MSG_RMDIR);
	if !log.failed.get() {
		handle(state, req, reply);
		if !log.failed.get() && (!mutation || !log.enabled()) { return; }
		let success = if count_result { reply.data[..4] != [0; 4] } else { reply.data[0] == 0 };
		if !log.failed.get() && success && log.commit(state.dev) {
			log.discard();
			return;
		}
		log.discard();
		if !success && !log.failed.get() {
			/* Discard speculative allocation counters along with staged sectors. */
			if let Some(sb) = Superblock::read(state.dev) {
				if let Some(table) = BgDescTable::read_checked(state.dev, &sb) {
					state.sb = sb;
					state.bgdt.entries.clone_from_slice(&table.entries);
					return;
				}
			}
		}
		log.failed.set(true);
	}
	reply.id = u64::MAX;
	reply.data[..4].fill(0);
	reply.data[0] = u8::from(!count_result);
}

ulib::entry!(main);

/* volume - Keep journal-free live volumes independent. */
fn volume(dev: &FdBlockDev, data: bool) -> Option<State<'_>> {
	let mut sb = Superblock::read(dev)?;
	if let Some(log) = dev.log {
		if !log.recover(dev, &sb) { return None; }
		sb = Superblock::read(dev)?;
	}
	let read_only = !sb.supports_live_mount();
	let checkpoint = HEAP_POS.load(Ordering::Relaxed);
	let sb = if read_only {
		if !data { return None; }
		let outcome = journal::recover(dev, sb);
		/* All journal scratch allocations expired before resetting the bump heap. */
		HEAP_POS.store(checkpoint, Ordering::Relaxed);
		outcome?;
		Superblock::read(dev)?
	} else {
		sb
	};
	/* Bound permanent descriptor allocations before serving any requests. */
	if sb.num_block_groups() > 64 { return None; }
	let bgdt = BgDescTable::read_checked(dev, &sb)?;
	Some(State {
		dev,
		sb,
		bgdt,
		read_only,
	})
}

extern "C" fn main(rsp: usize) -> ! {
	unsafe { ulib::capture_args(rsp) };
	let dev = FdBlockDev {
		log: None,
		cap: EXT4_DEVICE_CAP,
	};
	let mut state = volume(&dev, false).unwrap_or_else(|| ulib::exit(2));
	/* The single service loop exclusively owns this buffer for its lifetime. */
	static LOG: redo::Redo = redo::Redo::new();
	let data_dev = FdBlockDev {
		log: Some(&LOG),
		cap: ulib::CapabilityRef {
			slot: 6,
			generation: 1,
		},
	};
	let mut data = if ulib::argc() > 2 {
		volume(&data_dev, true)
	} else {
		None
	};
	/* Requests borrow state and return inline bytes. Reuse their scratch
	 * allocations after each reply, retaining the superblock and BGDT. */
	let scratch = HEAP_POS.load(Ordering::Relaxed);

	/* Main service loop */
	loop {
		let mut req = IpcMsg::default();
		let mut resp = IpcMsg::default();
		recv_ipc_blocking(EXT4_REQUEST_CAP, &mut req);
		if req.id & proto::DATA_VOLUME != 0 {
			req.id &= !proto::DATA_VOLUME;
			if let Some(volume) = &mut data {
				transaction(volume, &req, &mut resp);
			}
		} else {
			match req.id {
				proto::MSG_PING => {
					resp.id = proto::MSG_PONG;
					resp.data[0] = u8::from(data.is_some());
				}
				proto::MSG_LOOKUP
				| proto::MSG_READ
				| proto::MSG_STAT
				| proto::MSG_SIZE
				| proto::MSG_READDIR => handle(&mut state, &req, &mut resp),
				_ => resp.id = u64::MAX,
			}
		}
		resp.len = resp.len.max(1);
		send_ipc(EXT4_REPLY_CAP, &resp);
		HEAP_POS.store(scratch, Ordering::Relaxed);
	}
}
