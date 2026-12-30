/* Small, per-login encrypted credential record. The plaintext never enters argv. */
use aes_gcm::{Aes256Gcm, KeyInit, Nonce, Tag, aead::AeadInPlace};
use ulib::{DirHandle, open_at, open_output, read, serix_fsync, write};
use zeroize::Zeroizing;

const FILE: &str = ".credential";
pub const LIMIT: usize = 128;

pub fn store(home: DirHandle, user: &str, key: &[u8; 32], secret: &[u8]) -> Result<(), ()> {
	if secret.is_empty() || secret.len() > LIMIT {
		return Err(());
	}
	let mut record = [0; 12 + LIMIT + 16];
	let (nonce, rest) = record.split_at_mut(12);
	rdrand::RdRand::new()
		.map_err(|_| ())?
		.try_fill_bytes(nonce)
		.map_err(|_| ())?;
	let (body, tail) = rest.split_at_mut(secret.len());
	body.copy_from_slice(secret);
	let cipher = Aes256Gcm::new(key.into());
	let tag = cipher
		.encrypt_in_place_detached(Nonce::from_slice(nonce), user.as_bytes(), body)
		.map_err(|_| ())?;
	tail[..16].copy_from_slice(&tag);
	let file = open_output(home, FILE, false).map_err(|_| ())?;
	let n = 28 + secret.len();
	let ok = write(file.cap(), &record[..n]) == n as isize && serix_fsync(file.cap()) == 0;
	file.close();
	ok.then_some(()).ok_or(())
}

pub fn load(home: DirHandle, user: &str, key: &[u8; 32]) -> Result<Zeroizing<[u8; LIMIT + 1]>, ()> {
	let mut record = Zeroizing::new([0; 12 + LIMIT + 16 + 1]);
	let file = open_at(home, FILE).map_err(|_| ())?;
	let n = read(file.cap(), &mut record[..]);
	file.close();
	if !(29..=28 + LIMIT).contains(&n) {
		return Err(());
	}
	let (nonce, rest) = record[..n].split_at_mut(12);
	let (body, tag) = rest.split_at_mut(n - 28);
	Aes256Gcm::new(key.into())
		.decrypt_in_place_detached(
			Nonce::from_slice(nonce),
			user.as_bytes(),
			body,
			Tag::from_slice(tag),
		)
		.map_err(|_| ())?;
	let mut result = Zeroizing::new([0; LIMIT + 1]);
	result[0] = body.len() as u8;
	result[1..=body.len()].copy_from_slice(body);
	Ok(result)
}
