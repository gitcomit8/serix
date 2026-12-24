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
	journal::Journal, superblock::Superblock,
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

struct FdBlockDev {
	cap: ulib::CapabilityRef,
}

impl fs::BlockDev for FdBlockDev {
	fn read_block(&self, sector: u64, buf: &mut [u8; 512]) -> bool {
		let offset = (sector * 512) as usize;
		ulib::seek(self.cap, offset);
		read(self.cap, buf) == 512
	}

	fn write_block(&self, sector: u64, buf: &[u8; 512]) -> bool {
		let offset = (sector * 512) as usize;
		ulib::seek(self.cap, offset);
		write(self.cap, buf) == 512isize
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
	journal: Journal,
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

	match req.id {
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
			/* Begin journal transaction */
			state.journal.begin_transaction(state.dev);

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
			let phys = extent::get_block(state.dev, &state.sb, &inode.block, blk_idx)
				.unwrap_or_else(|| {
					let p = bitmap_alloc::alloc_block(state.dev, &mut state.sb, &mut state.bgdt)
						.unwrap_or(0);
					let zeros = alloc::vec![0u8; bsz];
					let spb = state.sb.sectors_per_block();
					let sec = state.sb.block_to_sector(p as u64);
					let mut o = 0usize;
					for s in 0..spb as usize {
						let mut sb = [0u8; 512];
						sb.copy_from_slice(&zeros[o..o + 512]);
						state.dev.write_block(sec + s as u64, &sb);
						o += 512;
					}
					extent::set_block(
						state.dev,
						&mut state.sb,
						&mut state.bgdt,
						&mut inode.block,
						blk_idx,
						p,
					);
					inode.blocks += state.sb.sectors_per_block() as u32;
					p
				});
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
			/* Buffer inode metadata for journaling */
			let mut inode_buf = alloc::vec![0u8; bsz];
			inode.serialize(&mut inode_buf);
			state.journal.journal_write(ino, inode_buf);
			inode.write(state.dev, &state.sb, &state.bgdt);
			/* Commit journal transaction */
			state.journal.commit_transaction(state.dev);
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
			inode.write(state.dev, &state.sb, &state.bgdt);
			for range in ranges {
				for block in range { bitmap_alloc::free_block(state.dev, &mut state.sb, &mut state.bgdt, block); }
			}
			reply.data[0] = 0;
		}

		proto::MSG_LINK => {
			/* Request: [0..4]=src_parent_ino, [4]=src_nlen, [5..]=src_name,
			 *          then tgt_parent_ino, tgt_nlen, tgt_name
			 * Reply:   [0]=status (0=success, 1=failure)
			 */
			reply.data[0] = 1; /* failure by default */

			let src_parent_ino = u32::from_le_bytes(d[..4].try_into().unwrap());
			let src_nlen = d[4] as usize;
			if src_nlen > 112 { reply.len = 1; return; }
			let src_name = match core::str::from_utf8(&d[5..5 + src_nlen]) {
				Ok(s) => s,
				Err(_) => { reply.len = 1; return; }
			};

			let off_after_src = 5 + src_nlen;
			if off_after_src + 5 > d.len() { reply.len = 1; return; }
			let tgt_parent_ino = u32::from_le_bytes(d[off_after_src..off_after_src + 4].try_into().unwrap());
			let tgt_nlen = d[off_after_src + 4] as usize;
			if tgt_nlen > 112 { reply.len = 1; return; }
			let tgt_name = match core::str::from_utf8(&d[off_after_src + 5..off_after_src + 5 + tgt_nlen]) {
				Ok(s) => s,
				Err(_) => { reply.len = 1; return; }
			};

			/* Read source inode */
			let src_inode = match Inode::read(state.dev, &state.sb, &state.bgdt, src_parent_ino) {
				Some(i) => i,
				None => { reply.len = 1; return; }
			};

			/* Look up source name in source parent directory */
			let src_ino = match dir::lookup_in_dir(state.dev, &state.sb, &state.bgdt, &src_inode, src_name) {
				Some(ino) => ino,
				None => { reply.len = 1; return; }
			};

			/* Read the target inode (the file being linked to) */
			let mut target_inode = match Inode::read(state.dev, &state.sb, &state.bgdt, src_ino) {
				Some(i) => i,
				None => { reply.len = 1; return; }
			};

			/* Validate: must be a regular file, not a directory */
			if !target_inode.is_file() { reply.len = 1; return; }

			/* Read target parent directory */
			let mut tgt_parent = match Inode::read(state.dev, &state.sb, &state.bgdt, tgt_parent_ino) {
				Some(i) => i,
				None => { reply.len = 1; return; }
			};

			/* Validate: target parent must be a directory */
			if !tgt_parent.is_dir() { reply.len = 1; return; }

			/* Check: target name must not already exist */
			if dir::lookup_in_dir(state.dev, &state.sb, &state.bgdt, &tgt_parent, tgt_name).is_some() {
				reply.len = 1; return;
			}

			/* Check: links_count below limit */
			if target_inode.links_count >= 65000 { reply.len = 1; return; }

			/* Create new directory entry in target parent */
			dir::add_entry(state.dev, &mut state.sb, &mut state.bgdt, &mut tgt_parent, tgt_name, src_ino, 1);

			/* Increment links_count and write inode */
			target_inode.links_count += 1;
			target_inode.write(state.dev, &state.sb, &state.bgdt);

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
			let all = dir::readdir(state.dev, &state.sb, &state.bgdt, &inode);
			let slice = if skip < all.len() { &all[skip..] } else { &[] };
			let mut out_off = 1usize;
			let mut count = 0u8;
			for (name, ftype) in slice {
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

		proto::MSG_MKDIR => {
			/* Begin journal transaction */
			state.journal.begin_transaction(state.dev);

			let parent_ino = u32::from_le_bytes([d[0], d[1], d[2], d[3]]);
			let nlen = d[4] as usize;
			let nlen_clamped = nlen.min(112);
			let name = core::str::from_utf8(&d[5..5 + nlen_clamped]).unwrap_or("");
			let child_ino =
				match bitmap_alloc::alloc_inode(state.dev, &mut state.sb, &mut state.bgdt) {
					Some(i) => i,
					None => {
						reply.data[0..4].copy_from_slice(&0u32.to_le_bytes());
						return;
					}
				};
			let blk = match bitmap_alloc::alloc_block(state.dev, &mut state.sb, &mut state.bgdt) {
				Some(b) => b,
				None => {
					reply.data[0..4].copy_from_slice(&0u32.to_le_bytes());
					return;
				}
			};
			let bsz = state.sb.block_size();
			let spb = state.sb.sectors_per_block();
			let mut dir_blk = alloc::vec![0u8; bsz];
			dir_blk[0..4].copy_from_slice(&child_ino.to_le_bytes());
			dir_blk[4..6].copy_from_slice(&12u16.to_le_bytes());
			dir_blk[6] = 1;
			dir_blk[7] = dir::EXT4_FT_DIR;
			dir_blk[8] = b'.';
			let rem = (bsz - 12) as u16;
			dir_blk[12..16].copy_from_slice(&parent_ino.to_le_bytes());
			dir_blk[16..18].copy_from_slice(&rem.to_le_bytes());
			dir_blk[18] = 2;
			dir_blk[19] = dir::EXT4_FT_DIR;
			dir_blk[20] = b'.';
			dir_blk[21] = b'.';
			let sec = state.sb.block_to_sector(blk as u64);
			let mut o = 0usize;
			for s in 0..spb as usize {
				let mut sb = [0u8; 512];
				sb.copy_from_slice(&dir_blk[o..o + 512]);
				state.dev.write_block(sec + s as u64, &sb);
				o += 512;
			}
			let child_block = [0u32; 15];
			use fs::ext4::inode::{EXT4_EXTENTS_FL, EXT4_S_IFDIR};
			let mut child = Inode {
				mode: EXT4_S_IFDIR | 0o755,
				links_count: 2,
				size: bsz as u32,
				blocks: spb as u32,
				flags: EXT4_EXTENTS_FL,
				block: child_block,
				ino: child_ino,
			};
			extent::set_block(
				state.dev,
				&mut state.sb,
				&mut state.bgdt,
				&mut child.block,
				0,
				blk,
			);
			child.write(state.dev, &state.sb, &state.bgdt);

			/* Create HTree index for the new directory */
			let mut child_for_htree =
				Inode::read(state.dev, &state.sb, &state.bgdt, child_ino).unwrap();
			let _ = fs::ext4::htree::create_htree_index(
				state.dev,
				&mut state.sb,
				&mut state.bgdt,
				&mut child_for_htree,
			);
			child_for_htree.write(state.dev, &state.sb, &state.bgdt);

			let mut parent = match Inode::read(state.dev, &state.sb, &state.bgdt, parent_ino) {
				Some(i) => i,
				None => {
					reply.data[0..4].copy_from_slice(&0u32.to_le_bytes());
					return;
				}
			};
			dir::add_entry(
				state.dev,
				&mut state.sb,
				&mut state.bgdt,
				&mut parent,
				name,
				child_ino,
				dir::EXT4_FT_DIR,
			);
			let g = state.sb.inode_block_group(parent_ino) as usize;
			state.bgdt.get_mut(g).used_dirs += 1;
			state.bgdt.write_entry(state.dev, &state.sb, g);

			/* Buffer modified inodes for journaling */
			let mut child_buf = alloc::vec![0u8; bsz];
			child_for_htree.serialize(&mut child_buf);
			state.journal.journal_write(child_ino, child_buf);
			let mut parent_buf = alloc::vec![0u8; bsz];
			parent.serialize(&mut parent_buf);
			state.journal.journal_write(parent_ino, parent_buf);
			state.bgdt.write_entry(state.dev, &state.sb, g);
			child.write(state.dev, &state.sb, &state.bgdt);
			parent.write(state.dev, &state.sb, &state.bgdt);

			/* Commit journal transaction */
			state.journal.commit_transaction(state.dev);
			reply.data[0..4].copy_from_slice(&child_ino.to_le_bytes());
		}

		proto::MSG_CREATE => {
			/* Begin journal transaction */
			state.journal.begin_transaction(state.dev);

			let parent_ino = u32::from_le_bytes([d[0], d[1], d[2], d[3]]);
			let nlen = d[4] as usize;
			let nlen_clamped = nlen.min(112);
			let name = core::str::from_utf8(&d[5..5 + nlen_clamped]).unwrap_or("");
			let child_ino =
				match bitmap_alloc::alloc_inode(state.dev, &mut state.sb, &mut state.bgdt) {
					Some(i) => i,
					None => {
						reply.data[0..4].copy_from_slice(&0u32.to_le_bytes());
						return;
					}
				};
			use fs::ext4::inode::{EXT4_EXTENTS_FL, EXT4_S_IFREG};
			let child = Inode {
				mode: EXT4_S_IFREG | 0o644,
				links_count: 1,
				size: 0,
				blocks: 0,
				flags: EXT4_EXTENTS_FL,
				block: [0u32; 15],
				ino: child_ino,
			};
			child.write(state.dev, &state.sb, &state.bgdt);
			let mut parent = match Inode::read(state.dev, &state.sb, &state.bgdt, parent_ino) {
				Some(i) => i,
				None => {
					reply.data[0..4].copy_from_slice(&0u32.to_le_bytes());
					return;
				}
			};
			dir::add_entry(
				state.dev,
				&mut state.sb,
				&mut state.bgdt,
				&mut parent,
				name,
				child_ino,
				dir::EXT4_FT_REG_FILE,
			);

			/* Buffer modified inodes for journaling */
			let bsz = state.sb.block_size();
			let mut child_buf = alloc::vec![0u8; bsz];
			child.serialize(&mut child_buf);
			state.journal.journal_write(child_ino, child_buf);
			let mut parent_buf = alloc::vec![0u8; bsz];
			parent.serialize(&mut parent_buf);
			state.journal.journal_write(parent_ino, parent_buf);

			/* Commit journal transaction */
			state.journal.commit_transaction(state.dev);
			reply.data[0..4].copy_from_slice(&child_ino.to_le_bytes());
		}

		proto::MSG_UNLINK => {
			/* Begin journal transaction */
			state.journal.begin_transaction(state.dev);

			let parent_ino = u32::from_le_bytes([d[0], d[1], d[2], d[3]]);
			let nlen = d[4] as usize;
			let nlen_clamped = nlen.min(112);
			let name = core::str::from_utf8(&d[5..5 + nlen_clamped]).unwrap_or("");
			let parent = match Inode::read(state.dev, &state.sb, &state.bgdt, parent_ino) {
				Some(i) => i,
				None => {
					reply.data[0] = 1;
					return;
				}
			};
			let child_ino =
				match dir::lookup_in_dir(state.dev, &state.sb, &state.bgdt, &parent, name) {
					Some(i) => i,
					None => {
						reply.data[0] = 1;
						return;
					}
				};
			let mut child = match Inode::read(state.dev, &state.sb, &state.bgdt, child_ino) {
				Some(i) => i,
				None => {
					reply.data[0] = 1;
					return;
				}
			};

			/* Link-count check: refuse to unlink if links_count is already 0 */
			if child.links_count == 0 {
				reply.data[0] = 1;
				return;
			}

			let bsz = state.sb.block_size();
			let last_link = child.links_count == 1;
			if last_link {
				let n_blks = (child.size() + bsz - 1) / bsz;
				for b in 0..n_blks as u32 {
					if let Some(phys) = extent::get_block(state.dev, &state.sb, &child.block, b) {
						bitmap_alloc::free_block(state.dev, &mut state.sb, &mut state.bgdt, phys);
					}
				}
				child.links_count = 0;
				child.size = 0;
				child.blocks = 0;
				child.block = [0u32; 15];
			} else {
				/* Keep the inode and data while another link remains. */
				child.links_count -= 1;
			}
			child.write(state.dev, &state.sb, &state.bgdt);
			if last_link {
				bitmap_alloc::free_inode(state.dev, &mut state.sb, &mut state.bgdt, child_ino);
			}
			let mut parent2 =
				Inode::read(state.dev, &state.sb, &state.bgdt, parent_ino).unwrap();
			dir::remove_entry(state.dev, &state.sb, &state.bgdt, &parent2, name);

			/* Buffer modified inodes for journaling */
			let mut child_buf = alloc::vec![0u8; bsz];
			child.serialize(&mut child_buf);
			state.journal.journal_write(child_ino, child_buf);
			let mut parent2_buf = alloc::vec![0u8; bsz];
			parent2.serialize(&mut parent2_buf);
			state.journal.journal_write(parent_ino, parent2_buf);

			/* Commit journal transaction */
			state.journal.commit_transaction(state.dev);
			reply.data[0] = 0;
		}

		proto::MSG_RMDIR => {
			/* Begin journal transaction */
			state.journal.begin_transaction(state.dev);

			let parent_ino = u32::from_le_bytes([d[0], d[1], d[2], d[3]]);
			let nlen = d[4] as usize;
			let nlen_clamped = nlen.min(112);
			let name = core::str::from_utf8(&d[5..5 + nlen_clamped]).unwrap_or("");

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

			/* Buffer modified parent inode for journaling */
			let bsz = state.sb.block_size();
			let mut parent_buf = alloc::vec![0u8; bsz];
			parent.serialize(&mut parent_buf);
			state.journal.journal_write(parent_ino, parent_buf);

			/* Commit journal transaction */
			state.journal.commit_transaction(state.dev);
		}

		_ => {
			reply.data[0] = 0xFF;
		} /* unknown request */
	}
}

/* ------------------------------------------------------------------ */
/*  Entry point                                                        */
/* ------------------------------------------------------------------ */

ulib::entry!(main);

/* volume - Keep journal-free live volumes independent. */
fn volume(dev: &FdBlockDev) -> Option<State<'_>> {
	let sb = Superblock::read(dev)?;
	if !sb.supports_live_mount() {
		return None;
	}
	let bgdt = BgDescTable::read(dev, &sb);
	let journal = Journal::new(sb.block_size() as u32, 0, 0);
	Some(State { dev, sb, bgdt, journal })
}

extern "C" fn main(rsp: usize) -> ! {
	unsafe { ulib::capture_args(rsp) };
	let dev = FdBlockDev { cap: EXT4_DEVICE_CAP };
	let mut state = volume(&dev).unwrap_or_else(|| ulib::exit(2));
	let data_dev = FdBlockDev { cap: ulib::CapabilityRef { slot: 6, generation: 1 } };
	let mut data = if ulib::argc() > 2 { volume(&data_dev) } else { None };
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
				handle(volume, &req, &mut resp);
			}
		} else {
			match req.id {
				proto::MSG_PING => {
					resp.id = proto::MSG_PONG;
					resp.data[0] = u8::from(data.is_some());
				}
				proto::MSG_LOOKUP | proto::MSG_READ | proto::MSG_STAT |
				proto::MSG_SIZE | proto::MSG_READDIR => handle(&mut state, &req, &mut resp),
				_ => resp.id = u64::MAX,
			}
		}
		resp.len = resp.len.max(1);
		send_ipc(EXT4_REPLY_CAP, &resp);
		HEAP_POS.store(scratch, Ordering::Relaxed);
	}
}
