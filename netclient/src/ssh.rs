/* Host pin verification and SSH authentication over an already connected stream. */
use super::Stream;
use embedded_io::{Read, Write};
use sunset::{CliEvent, Event, PubKey, Runner};

#[derive(Debug, PartialEq)]
pub enum Error {
	HostKey,
	Protocol,
	Io,
	Timeout,
}

impl From<sunset::Error> for Error {
	fn from(_: sunset::Error) -> Self {
		Self::Protocol
	}
}

/* Accept no credential request before the host key matches. The caller supplies
 * pinned key bytes independently of the server and owns the protocol buffers. */
pub fn authenticate(
	stream: &mut Stream,
	user: &str,
	pin: &[u8; 32],
	password: Option<&str>,
	rx: &mut [u8],
	tx: &mut [u8],
) -> Result<(), Error> {
	let start = ulib::serix_clock_ticks();
	let mut client = Runner::new_client(rx, tx);
	let mut verified = false;
	let mut password = password;
	let mut data = [0; 1400];
	let (mut pos, mut end) = (0, 0);
	while ulib::serix_clock_ticks().wrapping_sub(start) < 12000 {
		let idle = match client.progress()? {
			Event::Cli(CliEvent::Hostkey(check)) => {
				if !matches!(check.hostkey()?,PubKey::Ed25519(key) if key.key.0==*pin) {
					let _ = check.reject();
					return Err(Error::HostKey);
				}
				check.accept()?;
				verified = true;
				false
			}
			Event::Cli(CliEvent::Username(r)) if verified => {
				r.username(user)?;
				false
			}
			Event::Cli(CliEvent::Password(r)) if verified => {
				r.password(password.take().ok_or(Error::Protocol)?)?;
				false
			}
			Event::Cli(CliEvent::Pubkey(r)) if verified => {
				r.skip()?;
				false
			}
			Event::Cli(CliEvent::Authenticated) if verified => return Ok(()),
			Event::Cli(CliEvent::Banner(_) | CliEvent::PollAgain) | Event::Progressed => false,
			Event::None => true,
			_ => return Err(Error::Protocol),
		};
		while client.is_output_pending() {
			let n = stream.write(client.output_buf()).map_err(|_| Error::Io)?;
			if n == 0 {
				return Err(Error::Io);
			}
			client.consume_output(n);
		}
		if idle && client.is_input_ready() {
			if pos == end {
				pos = 0;
				end = stream.read(&mut data).map_err(|_| Error::Io)?;
				if end == 0 {
					return Err(Error::Io);
				}
			}
			pos += client.input(&data[pos..end])?;
		}
	}
	Err(Error::Timeout)
}
