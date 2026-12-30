/* Bounded shallow clone of a flat, loose-object Git repository over dumb HTTPS.
 * Verify the commit, tree and blob IDs before publishing a new directory. */
extern crate alloc;
use alloc::format;
use core::str::from_utf8;
use sha1::{Digest, Sha1};
use ulib::{
	CapabilityRef, DirHandle, open_output, opendir, serix_fsync, serix_mkdir, serix_rename, write,
};

#[derive(Debug)]
pub enum Error {
	Transport,
	Format,
	Storage,
}
use Error::*;
type Result<T> = core::result::Result<T, Error>;

pub struct Remote<'a> {
	pub cap: CapabilityRef,
	pub ip: [u8; 4],
	pub port: u16,
	pub hostname: &'a str,
	pub path: &'a str,
	pub ca: &'a [u8],
}

struct Dir(DirHandle);
impl Drop for Dir {
	fn drop(&mut self) {
		self.0.0.close();
	}
}

/* Clean only a newly created, unpublished checkout. Reopen after each batch
 * because removal can change directory offsets. The deepest path is
 * .git/objects/xx or .git/refs/heads. */
fn discard(parent: DirHandle, name: &str, depth: usize) -> Result<()> {
	if depth > 3 {
		return Err(Storage);
	}
	loop {
		let dir = Dir(opendir(parent.0.cap(), name).map_err(|_| Storage)?);
		let mut buf = [0; 512];
		let mut removed = false;
		while !removed {
			let n = ulib::readdir(dir.0, &mut buf);
			if n < 0 {
				return Err(Storage);
			}
			if n == 0 {
				drop(dir);
				return if ulib::serix_rmdir(parent.0.cap(), name) == 0 {
					Ok(())
				} else {
					Err(Storage)
				};
			}
			let mut rest = &buf[..n as usize];
			while !rest.is_empty() {
				if rest.len() < 20 {
					return Err(Storage);
				}
				let len = u16::from_le_bytes([rest[16], rest[17]]) as usize;
				if !(20..=rest.len()).contains(&len) {
					return Err(Storage);
				}
				let kind = rest[18];
				let raw = rest[19..len].split(|b| *b == 0).next().unwrap_or_default();
				let child = from_utf8(raw).map_err(|_| Storage)?;
				rest = &rest[len..];
				if matches!(child, "." | "..") {
					continue;
				}
				if child.is_empty() || child.contains('/') {
					return Err(Storage);
				}
				if kind == 4 {
					discard(dir.0, child, depth + 1)?;
				} else if ulib::serix_unlink(dir.0.0.cap(), child) != 0 {
					return Err(Storage);
				}
				removed = true;
			}
		}
	}
}

struct Stage<'a> {
	home: DirHandle,
	name: &'a str,
	published: bool,
}

impl Drop for Stage<'_> {
	fn drop(&mut self) {
		if !self.published {
			let _ = discard(self.home, self.name, 0);
		}
	}
}

fn mkdir(parent: DirHandle, name: &str) -> Result<Dir> {
	if serix_mkdir(parent.0.cap(), name) != 0 {
		return Err(Storage);
	}
	opendir(parent.0.cap(), name).map(Dir).map_err(|_| Storage)
}

fn save(parent: DirHandle, name: &str, data: &[u8]) -> Result<()> {
	let file = open_output(parent, name, false).map_err(|_| Storage)?;
	let ok = write(file.cap(), data) == data.len() as isize && serix_fsync(file.cap()) == 0;
	file.close();
	if ok { Ok(()) } else { Err(Storage) }
}

fn oid(hex: &str) -> Result<[u8; 20]> {
	if hex.len() != 40 || !hex.is_ascii() {
		return Err(Format);
	}
	let mut id = [0; 20];
	for (i, b) in id.iter_mut().enumerate() {
		*b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).map_err(|_| Format)?;
	}
	Ok(id)
}

impl Remote<'_> {
	fn get<'a>(&self, path: &str, buf: &'a mut [u8]) -> Result<&'a [u8]> {
		let mut rx = [0; 16640];
		let mut tx = [0; 4096];
		let stream = super::Stream::connect(self.cap, self.ip, self.port).map_err(|_| Transport)?;
		let mut tls =
			super::tls(stream, self.hostname, self.ca, &mut rx, &mut tx).map_err(|_| Transport)?;
		let request = format!(
			"GET /{}/{} HTTP/1.0\r\nHost: {}:{}\r\nConnection: close\r\n\r\n",
			self.path, path, self.hostname, self.port
		);
		let mut remaining = request.as_bytes();
		while !remaining.is_empty() {
			let n = tls.write(remaining).map_err(|_| Transport)?;
			if n == 0 {
				return Err(Transport);
			}
			remaining = &remaining[n..];
		}
		tls.flush().map_err(|_| Transport)?;
		let mut n = 0;
		while n < buf.len() {
			let chunk = tls.read(&mut buf[n..]).map_err(|_| Transport)?;
			if chunk == 0 {
				return Err(Transport);
			}
			n += chunk;
			if let Some(at) = buf[..n].windows(4).position(|w| w == b"\r\n\r\n") {
				let mut lines = from_utf8(&buf[..at]).map_err(|_| Format)?.lines();
				if lines.next().and_then(|line| line.split_whitespace().nth(1)) != Some("200") {
					return Err(Transport);
				}
				let len = lines
					.find_map(|l| {
						let (name, value) = l.split_once(':')?;
						if name.eq_ignore_ascii_case("content-length") {
							value.trim().parse::<usize>().ok()
						} else {
							None
						}
					})
					.ok_or(Format)?;
				if len > buf.len() - at - 4 {
					return Err(Format);
				}
				if n >= at + 4 + len {
					return Ok(&buf[at + 4..at + 4 + len]);
				}
			}
		}
		Err(Format)
	}

	fn object<'a>(
		&self,
		objects: DirHandle,
		id: [u8; 20],
		kind: &str,
		out: &'a mut [u8],
	) -> Result<&'a [u8]> {
		const HEX: &[u8] = b"0123456789abcdef";
		let mut bytes = [0; 40];
		for (i, b) in id.iter().enumerate() {
			bytes[i * 2] = HEX[(b >> 4) as usize];
			bytes[i * 2 + 1] = HEX[(b & 15) as usize];
		}
		let hex = from_utf8(&bytes).map_err(|_| Format)?;
		let (prefix, name) = hex.split_at(2);
		let path = format!("objects/{}/{}", prefix, name);
		let mut wire = [0; 18432];
		let compressed = self.get(&path, &mut wire)?;
		let n = miniz_oxide::inflate::decompress_slice_iter_to_slice(
			out,
			core::iter::once(compressed),
			true,
			false,
		)
		.map_err(|_| Format)?;
		let raw = &out[..n];
		if Sha1::digest(raw)[..] != id {
			return Err(Format);
		}
		let at = raw.iter().position(|&c| c == 0).ok_or(Format)?;
		let body = &raw[at + 1..];
		if raw[..at] != *format!("{} {}", kind, body.len()).as_bytes() {
			return Err(Format);
		}
		let dir = match opendir(objects.0.cap(), prefix) {
			Ok(h) => Dir(h),
			Err(-3) => mkdir(objects, prefix)?,
			_ => return Err(Storage),
		};
		save(dir.0, name, compressed)?;
		Ok(body)
	}

	/* Stage under a unique name. An interrupted attempt cannot replace a checkout. */
	pub fn clone_into(&self, home: DirHandle, dest: &str) -> Result<()> {
		if !self
			.hostname
			.bytes()
			.all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
			|| !self
				.path
				.bytes()
				.all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(&b))
			|| !leaf(dest)
		{
			return Err(Format);
		}
		if let Ok(h) = ulib::open_at(home, dest) {
			h.close();
			return Err(Storage);
		}
		let mut buf = [0; 16384];
		let head = from_utf8(self.get("HEAD", &mut buf)?)
			.map_err(|_| Format)?
			.trim();
		let branch = head
			.strip_prefix("ref: refs/heads/")
			.filter(|s| leaf(s))
			.ok_or(Format)?;
		let mut headbuf = [0; 2048];
		let reference = format!("refs/heads/{}", branch);
		let hash = from_utf8(self.get(&reference, &mut headbuf)?)
			.map_err(|_| Format)?
			.trim();
		let commit = oid(hash)?;
		let mut inflated = [0; 16384];
		let mut stage_name = [0; 8];
		rdrand::RdRand::new()
			.map_err(|_| Storage)?
			.try_fill_bytes(&mut stage_name)
			.map_err(|_| Storage)?;
		let stage_name = format!(".clone-{:016x}", u64::from_le_bytes(stage_name));
		if serix_mkdir(home.0.cap(), &stage_name) != 0 {
			return Err(Storage);
		}
		let mut pending = Stage {
			home,
			name: &stage_name,
			published: false,
		};
		let stage = Dir(opendir(home.0.cap(), &stage_name).map_err(|_| Storage)?);
		let git = mkdir(stage.0, ".git")?;
		let objects = mkdir(git.0, "objects")?;
		let refs = mkdir(git.0, "refs")?;
		let heads = mkdir(refs.0, "heads")?;
		mkdir(refs.0, "tags")?;
		let body = self.object(objects.0, commit, "commit", &mut inflated)?;
		let tree = oid(from_utf8(body.get(..45).ok_or(Format)?)
			.map_err(|_| Format)?
			.strip_prefix("tree ")
			.ok_or(Format)?)?;
		let mut entries = self.object(objects.0, tree, "tree", &mut inflated)?;
		let mut index = [0u8; 4096];
		index[..8].copy_from_slice(b"DIRC\0\0\0\x02");
		let mut pos = 12;
		let mut count = 0u32;
		let mut blob = [0; 16384];
		let mut previous = "";
		while !entries.is_empty() {
			let at = entries.iter().position(|&b| b == 0).ok_or(Format)?;
			let name = from_utf8(&entries[..at])
				.map_err(|_| Format)?
				.strip_prefix("100644 ")
				.ok_or(Format)?;
			if !leaf(name) || name <= previous || pos + 62 + name.len() + 8 + 20 > index.len() {
				return Err(Format);
			}
			previous = name;
			let id = entries
				.get(at + 1..at + 21)
				.ok_or(Format)?
				.try_into()
				.unwrap();
			entries = &entries[at + 21..];
			let data = self.object(objects.0, id, "blob", &mut blob)?;
			save(stage.0, name, data)?;
			index[pos + 24..pos + 28].copy_from_slice(&0o100644u32.to_be_bytes());
			index[pos + 36..pos + 40].copy_from_slice(&(data.len() as u32).to_be_bytes());
			index[pos + 40..pos + 60].copy_from_slice(&id);
			index[pos + 60..pos + 62].copy_from_slice(&(name.len() as u16).to_be_bytes());
			index[pos + 62..pos + 62 + name.len()].copy_from_slice(name.as_bytes());
			pos += (63 + name.len()).next_multiple_of(8);
			count += 1;
		}
		index[8..12].copy_from_slice(&count.to_be_bytes());
		let digest = Sha1::digest(&index[..pos]);
		index[pos..pos + 20].copy_from_slice(&digest);
		save(git.0, "index", &index[..pos + 20])?;
		save(git.0, "HEAD", format!("{}\n", head).as_bytes())?;
		let tip = format!("{}\n", hash);
		save(heads.0, branch, tip.as_bytes())?;
		save(git.0, "shallow", tip.as_bytes())?;
		if serix_rename(home.0.cap(), &stage_name, dest) != 0 {
			return Err(Storage);
		}
		pending.published = true;
		Ok(())
	}
}

fn leaf(s: &str) -> bool {
	!s.is_empty()
		&& s.len() <= 100
		&& !s.starts_with('.')
		&& !s.ends_with('.')
		&& !s.contains("..")
		&& s.bytes()
			.all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}
