/* USB HID boot keyboard reports, translated into the shared console input. */

pub struct BootKeyboard {
	previous: [u8; 6],
	caps_lock: bool,
}

impl BootKeyboard {
	pub const fn new() -> Self {
		Self {
			previous: [0; 6],
			caps_lock: false,
		}
	}

	/* A boot report consists of modifiers, one reserved byte and six usages. */
	pub fn report(&mut self, report: [u8; 8]) {
		let keys: [u8; 6] = report[2..].try_into().unwrap();
		/* ErrorRollOver, POSTFail and ErrorUndefined invalidate the entire report. */
		if keys.iter().any(|key| (1..=3).contains(key)) {
			return;
		}
		let shift = report[0] & 0x22 != 0;
		let control = report[0] & 0x11 != 0;
		for (index, &key) in keys.iter().enumerate() {
			if key == 0 || self.previous.contains(&key) || keys[..index].contains(&key) {
				continue;
			}
			if key == 0x39 {
				self.caps_lock = !self.caps_lock;
				continue;
			}
			if let Some(byte) = translate(key, shift, control, self.caps_lock) {
				super::push_key(byte);
			}
		}
		self.previous = keys;
	}
}

/* HID usage page 0x07, US keyboard layout. */
fn translate(key: u8, shift: bool, control: bool, caps: bool) -> Option<u8> {
	let value = match key {
		4..=29 if control => key - 3,
		4..=29 => {
			let letter = b'a' + key - 4;
			if shift ^ caps {
				letter.to_ascii_uppercase()
			} else {
				letter
			}
		}
		30..=39 => (if shift { b"!@#$%^&*()" } else { b"1234567890" })[(key - 30) as usize],
		40 | 88 => b'\n',
		41 => 27,
		42 => 8,
		43 => b'\t',
		44 => b' ',
		45..=56 => {
			let unshifted = b"-=[]\\#;'\x60,./";
			let shifted = b"_+{}|~:\"~<>?";
			(if shift { shifted } else { unshifted })[(key - 45) as usize]
		}
		84 => b'/',
		85 => b'*',
		86 => b'-',
		87 => b'+',
		89..=97 => b'1' + key - 89,
		98 => b'0',
		99 => b'.',
		_ => return None,
	};
	Some(value)
}
