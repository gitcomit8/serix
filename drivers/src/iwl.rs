/* Intel BZ identification only. Register offsets from Intel iwlwifi/iwl-csr.h.
 * PCI revision and subsystem alone do not select a firmware image. */
const HW_REV: usize = 0x028;
const HW_RF_ID: usize = 0x09c;

pub fn reference_device(id: (u16, u16), subsystem: (u16, u16), rev: u8) -> bool {
	id == (0x8086, 0x7740) && subsystem == (0x8086, 0x6074) && rev == 0
}

/* Only read a firmware-assigned, already enabled BAR. No power or DMA changes.
 * Caller supplies the physical base of memory BAR0 and a read-only CSR accessor. */
pub fn identify(
	command: u16,
	base: u64,
	mut read: impl FnMut(usize) -> u32,
) -> Result<(u32, u32), &'static str> {
	if command & 2 == 0 {
		return Err("PCI memory decoding disabled");
	}
	if base == 0 || base & 0xfff != 0 || base >= 1 << 52 {
		return Err("invalid BAR0");
	}
	let rev = read(HW_REV);
	if matches!(rev, 0 | u32::MAX) {
		return Err("hardware revision unavailable");
	}
	let rf = read(HW_RF_ID);
	if matches!(rf, 0 | u32::MAX) {
		return Err("radio ID unavailable");
	}
	Ok((rev, rf))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn windows_subsystem_order() {
		let id = (0x8086, 0x7740);
		let sub = (0x8086, 0x6074);
		assert!(reference_device(id, sub, 0));
		assert!(!reference_device(id, (sub.1, sub.0), 0));
		assert!(!reference_device(id, sub, 1));
		assert!(!reference_device((0x8086, 0xa0f0), sub, 0));
	}

	#[test]
	fn invalid_mapping_never_reads() {
		for (cmd, base) in [(4, 4096), (2, 0), (2, 4097), (2, 1 << 52)] {
			assert!(identify(cmd, base, |_| panic!()).is_err());
		}
	}

	#[test]
	fn csr_offsets_and_absent_device() {
		let read = |off| match off {
			0x28 => 123,
			0x9c => 456,
			_ => panic!(),
		};
		assert_eq!(identify(2, 4096, read), Ok((123, 456)));
		for bad in [0, u32::MAX] {
			assert!(
				identify(2, 4096, |off| {
					assert_eq!(off, 0x28);
					bad
				})
				.is_err()
			);
			assert!(identify(2, 4096, |off| if off == 0x28 { 123 } else { bad }).is_err());
		}
	}
}
