/* Offline, one-shot upgrade from a trusted recovery image to an empty GPT slot.
 * Only the dedicated installer build includes the public key and target name. */
use alloc::{string::String, sync::Arc};
use ed25519_dalek::{Signature, VerifyingKey};
use fs::BlockDev;

const PUBLIC: &[u8; 32] = include_bytes!(env!("SERIX_UPDATE_KEY"));
const SLOT: &str = env!("SERIX_UPDATE_SLOT");
const MAGIC: &[u8; 16] = b"SERIX-X64-FAT-V1";
const INSTALLED: u64 = 1;

fn verify(package: &[u8]) -> Result<(u64, &[u8]), &'static str> {
	if package.len() < 1024 || package.len() % 512 != 0 {
		return Err("length");
	}
	let signature = Signature::from_bytes(package[..64].try_into().unwrap());
	let key = VerifyingKey::from_bytes(PUBLIC).map_err(|_| "key")?;
	key.verify_strict(&package[64..], &signature)
		.map_err(|_| "signature")?;
	if &package[64..80] != MAGIC || package[96..512].iter().any(|v| *v != 0) {
		return Err("target");
	}
	let version = u64::from_le_bytes(package[80..88].try_into().unwrap());
	if version <= INSTALLED {
		return Err("version");
	}
	let size = u64::from_le_bytes(package[88..96].try_into().unwrap());
	if size != package.len() as u64 - 512 {
		return Err("length");
	}
	Ok((version, &package[512..]))
}

/* Reject duplicate destinations, nonempty partitions and mismatched sizes.
 * Write the FAT boot sector last. The recovery entry lives on a different volume. */
pub fn install(package: &[u8], disks: &[(String, Arc<dyn BlockDev>)]) -> Result<u64, &'static str> {
	let (version, image) = verify(package)?;
	if !SLOT.starts_with("serix-b-") || SLOT.len() != 32 {
		return Err("slot name");
	}
	let mut target = None;
	for (_, disk) in disks {
		let Ok(parts) = fs::gpt::read_gpt(&**disk, disk.sector_count()) else {
			continue;
		};
		for part in parts {
			if !part.has_name(SLOT) {
				continue;
			}
			if target.is_some() {
				return Err("ambiguous slot");
			}
			if part.sector_count != image.len() as u64 / 512 {
				return Err("slot length");
			}
			target = Some(fs::PartitionDev::new(
				disk.clone(),
				part.start_lba,
				part.sector_count,
			));
		}
	}
	let slot = target.ok_or("missing slot")?;
	let mut scratch = [0; 512];
	for lba in 0..slot.sector_count() {
		if !slot.read_block(lba, &mut scratch) || scratch != [0; 512] {
			return Err("not blank");
		}
	}
	for lba in (0..slot.sector_count()).rev() {
		let at = lba as usize * 512;
		let bytes: &[u8; 512] = image[at..at + 512].try_into().unwrap();
		if !slot.write_block(lba, bytes) || !slot.read_block(lba, &mut scratch) || &scratch != bytes
		{
			return Err("slot I/O");
		}
	}
	Ok(version)
}
