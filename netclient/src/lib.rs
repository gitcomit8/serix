#![no_std]
pub mod ssh;
pub mod git;
pub mod vault;

use embedded_io::{ErrorKind, ErrorType, Read, Write};
use embedded_tls::{blocking::*, pki::CertVerifier};
use ulib::{CapabilityRef, net::*, serix_clock_ticks, serix_sleep_ticks, serix_wall_ms};

pub struct Stream {
	cap: CapabilityRef,
	id: i64,
}

impl Stream {
	pub fn connect(cap: CapabilityRef, ip: [u8; 4], port: u16) -> Result<Self, i64> {
		let id = serix_tcp(cap);
		if id < 0 {
			return Err(id);
		}
		let stream = Self { cap, id };
		let result = serix_connect(cap, id, ip, port);
		if result < 0 {
			return Err(result);
		}
		Ok(stream)
	}

	fn wait(&self, mut f: impl FnMut() -> i64) -> Result<usize, ErrorKind> {
		let start = serix_clock_ticks();
		loop {
			match f() {
				AGAIN if serix_clock_ticks().wrapping_sub(start) < 6000 => {
					serix_sleep_ticks(1);
				}
				AGAIN => return Err(ErrorKind::TimedOut),
				n if n < 0 => return Err(ErrorKind::ConnectionReset),
				n => return Ok(n as usize),
			}
		}
	}
}

impl Drop for Stream {
	fn drop(&mut self) {
		serix_shutdown(self.cap, self.id);
		serix_socket_close(self.cap, self.id);
	}
}
impl ErrorType for Stream {
	type Error = ErrorKind;
}
impl Read for Stream {
	fn read(&mut self, buf: &mut [u8]) -> Result<usize, ErrorKind> {
		let n = buf.len().min(1472);
		self.wait(|| serix_recv(self.cap, self.id, &mut buf[..n]))
	}
}
impl Write for Stream {
	fn write(&mut self, buf: &[u8]) -> Result<usize, ErrorKind> {
		self.wait(|| serix_send(self.cap, self.id, &buf[..buf.len().min(1472)]))
	}
	fn flush(&mut self) -> Result<(), ErrorKind> {
		Ok(())
	}
}

struct Clock;
impl TlsClock for Clock {
	fn now() -> Option<u64> {
		u64::try_from(serix_wall_ms()).ok().map(|ms| ms / 1000)
	}
}

type Suite = Aes128GcmSha256;
struct Provider<'a> {
	rng: rdrand::RdRand,
	verifier: CertVerifier<'a, Suite, Clock, 4096>,
}
impl CryptoProvider for Provider<'_> {
	type CipherSuite = Suite;
	type Signature = &'static [u8];
	fn rng(&mut self) -> impl embedded_tls::CryptoRngCore {
		&mut self.rng
	}
	fn verifier(&mut self) -> Result<&mut impl TlsVerifier<Suite>, TlsError> {
		Ok(&mut self.verifier)
	}
}

/* Establish TLS only with synchronized time, explicit trust and a DNS name. */
pub fn tls<'a>(
	stream: Stream,
	host: &str,
	ca: &[u8],
	rx: &'a mut [u8],
	tx: &'a mut [u8],
) -> Result<TlsConnection<'a, Stream, Aes128GcmSha256>, TlsError> {
	if Clock::now().is_none() || host.is_empty() || ca.is_empty() {
		return Err(TlsError::InvalidCertificate);
	}
	let provider = Provider {
		rng: rdrand::RdRand::new().map_err(|_| TlsError::CryptoError)?,
		verifier: CertVerifier::new(Certificate::X509(ca)),
	};
	let config = TlsConfig::new().with_server_name(host);
	let mut session = TlsConnection::new(stream, rx, tx);
	session.open(TlsContext::new(&config, provider))?;
	Ok(session)
}
