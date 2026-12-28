use super::*;

/* Validate all descendants before freeing the first block. Bound traversal by
 * the physical volume and use one bit per block to catch aliases and cycles. */
struct Tree<'a> {
	state: &'a State<'a>,
	seen: alloc::vec::Vec<u8>,
	count: u32,
}

impl Tree<'_> {
	fn claim(&mut self, block: u32) -> Option<()> {
		let sb = &self.state.sb;
		if block <= sb.first_data_block || block >= sb.blocks_count_lo { return None; }
		let mask = 1 << (block % 8);
		let byte = self.seen.get_mut(block as usize / 8)?;
		if *byte & mask != 0 { return None; }
		*byte |= mask;
		self.count += 1;
		Some(())
	}

	fn visit(&mut self, node: &[u8], depth: u16, lower: u64, upper: u64) -> Option<()> {
		let word = |i| u16::from_le_bytes([node[i], node[i + 1]]);
		let entries = word(2) as usize;
		let capacity = word(4) as usize;
		if word(0) != 0xF30A || word(6) != depth || depth > 5 || entries > capacity ||
			capacity > (node.len() - 12) / 12 || (entries == 0 && (depth != 0 || node.len() != 60)) {
			return None;
		}
		let mut next = lower;
		for i in 0..entries {
			let pos = 12 + i * 12;
			let field = |off| u32::from_le_bytes(node[pos + off..pos + off + 4].try_into().unwrap());
			let logical = field(0) as u64;
			if logical < next || logical >= upper { return None; }
			if depth == 0 {
				let length = word(pos + 4) as u32;
				let length = if length > 32768 { length - 32768 } else { length };
				if word(pos + 6) != 0 || length == 0 { return None; }
				next = logical + length as u64;
				if next > upper { return None; }
				let start = field(8);
				for block in start..start.checked_add(length)? { self.claim(block)?; }
			} else {
				if word(pos + 8) != 0 { return None; }
				let child = field(4);
				self.claim(child)?;
				let end = if i + 1 < entries { field(12) as u64 } else { upper };
				if end <= logical || end > upper { return None; }
				let sb = &self.state.sb;
				let checkpoint = HEAP_POS.load(Ordering::Relaxed);
				{
					let mut bytes = alloc::vec![0; sb.block_size()];
					let sector = sb.block_to_sector(child as u64);
					for (i, chunk) in bytes.chunks_exact_mut(512).enumerate() {
						if !self.state.dev.read_block(sector + i as u64, chunk.try_into().ok()?) {
							return None;
						}
					}
					self.visit(&bytes, depth - 1, logical, end)?;
				}
				HEAP_POS.store(checkpoint, Ordering::Relaxed);
				next = end;
			}
		}
		Some(())
	}
}

pub fn release(state: &mut State, inode: &mut Inode) -> Option<()> {
	if !inode.is_file() || inode.flags & fs::ext4::inode::EXT4_EXTENTS_FL == 0 { return None; }
	let mut raw = [0; 60];
	for (chunk, word) in raw.chunks_exact_mut(4).zip(inode.block) {
		chunk.copy_from_slice(&word.to_le_bytes());
	}
	let blocks = state.sb.blocks_count_lo;
	if blocks > 65536 { return None; }
	let mut tree = Tree {
		state,
		seen: alloc::vec![0; (blocks as usize).div_ceil(8)],
		count: 0,
	};
	tree.visit(&raw, u16::from_le_bytes([raw[6], raw[7]]), 0, 1 << 32)?;
	if tree.count * state.sb.sectors_per_block() as u32 != inode.blocks { return None; }
	let seen = tree.seen;
	let checkpoint = HEAP_POS.load(Ordering::Relaxed);
	for (index, flags) in seen.into_iter().enumerate() {
		for bit in 0..8 {
			if flags & (1 << bit) == 0 { continue; }
			let block = (index * 8 + bit) as u32;
			let before = state.sb.free_blocks_lo;
			bitmap_alloc::free_block(state.dev, &mut state.sb, &mut state.bgdt, block);
			HEAP_POS.store(checkpoint, Ordering::Relaxed);
			if state.sb.free_blocks_lo != before.checked_add(1)? { return None; }
		}
	}
	inode.size = 0;
	inode.blocks = 0;
	inode.block = [0; 15];
	inode.block[0] = 0xF30A;
	inode.block[1] = 4;
	Some(())
}
