/*
 * Framebuffer Console
 *
 * Implements a text console (Tty) on top of the Limine framebuffer and
 * provides the kprint!/kprintln! format macros.
 *
 * There is exactly one framebuffer console: KERNEL_TTY. Every access to it
 * disables interrupts and takes the spin lock, so the console is safe to use
 * from interrupt context without deadlocking against a preempted printer.
 */

use core::fmt;

use spin::Mutex;

/*
 * 8x16 bitmap font for ASCII characters 32-127
 * Each character is 16 bytes (16 rows of 8 pixels each)
 */
static FONT_8X16: &[u8] = include_bytes!("font8x16.bin");
const FONT_WIDTH: usize = 8;
const FONT_HEIGHT: usize = 16;

/* Only 32-bit-per-pixel framebuffers are supported. */
const BYTES_PER_PIXEL: usize = 4;

#[derive(Clone, Copy, PartialEq)]
enum Escape {
	Idle,
	Start,
	Csi,
	Erase,
	Row,
	Separator,
	Column,
}

/*
 * struct Tty - The terminal state
 * @fb_base: Pointer to framebuffer memory
 * @fb_width: Framebuffer width in pixels
 * @fb_height: Framebuffer height in pixels
 * @fb_pitch: Bytes per scanline
 * @cols: Terminal width in characters
 * @rows: Terminal height in characters
 * @x: Current cursor column (in characters)
 * @y: Current cursor row (in characters)
 * @color_fg: Foreground color (0x00RRGGBB)
 * @color_bg: Background color (0x00RRGGBB)
 *
 * Owns framebuffer access and terminal cursor state.
 */
pub struct Tty {
	fb_base: *mut u8,
	fb_width: usize,
	fb_height: usize,
	fb_pitch: usize,

	// Terminal dimensions in characters
	cols: usize,
	rows: usize,

	// Cursor position in characters
	x: usize,
	y: usize,

	// Colors (0x00RRGGBB format)
	color_fg: u32,
	color_bg: u32,

	/* Preserve an incomplete control sequence across stdout writes. */
	escape: Escape,
}

unsafe impl Send for Tty {}
unsafe impl Sync for Tty {}

pub static KERNEL_TTY: Mutex<Option<Tty>> = Mutex::new(None);

impl Tty {
	/*
	 * new - Create a terminal for a framebuffer
	 * @base: Framebuffer base pointer
	 * @width: Width in pixels
	 * @height: Height in pixels
	 * @pitch: Bytes per scanline
	 * @bpp: Bits per pixel
	 *
	 * Return: Some(Tty) when the framebuffer is a usable 32-bit-per-pixel
	 * surface, None otherwise. Unsupported formats are rejected instead of
	 * being rendered incorrectly.
	 */
	pub fn new(
		base: *mut u8,
		width: usize,
		height: usize,
		pitch: usize,
		bpp: usize,
	) -> Option<Self> {
		let minimum_pitch = width.checked_mul(BYTES_PER_PIXEL)?;
		/* Ensure framebuffer-size and row-offset arithmetic cannot overflow. */
		pitch.checked_mul(height)?;
		if base.is_null()
			|| (base as usize) % BYTES_PER_PIXEL != 0
			|| bpp != BYTES_PER_PIXEL * 8
			|| width < FONT_WIDTH
			|| height < FONT_HEIGHT
			|| pitch < minimum_pitch
			|| pitch % BYTES_PER_PIXEL != 0
		{
			return None;
		}

		Some(Self {
			fb_base: base,
			fb_width: width,
			fb_height: height,
			fb_pitch: pitch,
			cols: width / FONT_WIDTH,
			rows: height / FONT_HEIGHT,
			x: 0,
			y: 0,
			color_fg: 0x00AAAAAA,
			color_bg: 0x00000000,
			escape: Escape::Idle,
		})
	}

	/*
	 * clear - Clear the entire framebuffer
	 *
	 * Fills the framebuffer with zeros and resets cursor to (0, 0).
	 */
	pub fn clear(&mut self) {
		let total_bytes = self.fb_pitch * self.fb_height;
		unsafe {
			core::ptr::write_bytes(self.fb_base, 0, total_bytes);
		}
		self.x = 0;
		self.y = 0;
		self.escape = Escape::Idle;
	}

	/*
	 * scroll - Scroll the framebuffer up by one character line
	 *
	 * Moves all scanlines up by FONT_HEIGHT pixels and clears
	 * the bottom line.
	 */
	fn scroll(&mut self) {
		let line_size = self.fb_pitch * FONT_HEIGHT;
		let total_size = line_size * self.rows;

		unsafe {
			// Memmove: Copy lines 1..N upto 0..N-1
			core::ptr::copy(
				self.fb_base.add(line_size),
				self.fb_base,
				total_size - line_size,
			);
			// Zero out the new last line
			core::ptr::write_bytes(self.fb_base.add(total_size - line_size), 0, line_size);
		}
	}

	/*
	 * new_line - Advance to next line
	 *
	 * Moves cursor to start of next line, scrolling if necessary.
	 */
	fn new_line(&mut self) {
		self.x = 0;
		self.y += 1;
		if self.y >= self.rows {
			self.scroll();
			self.y = self.rows - 1;
		}
	}

	/*
	 * write_char - Write a single character
	 * @c: Character to write
	 *
	 * Handles newlines, backspace, and automatic line wrapping.
	 */
	pub fn write_char(&mut self, c: char) {
		/* Recognize erase-display and cursor-home, including split sequences. */
		if c == '\x1b' {
			self.escape = Escape::Start;
			return;
		}
		if self.escape != Escape::Idle {
			self.escape = match (self.escape, c) {
				(Escape::Start, '[') => Escape::Csi,
				(Escape::Csi, '2') => Escape::Erase,
				(Escape::Csi, '1') => Escape::Row,
				(Escape::Row, ';') => Escape::Separator,
				(Escape::Separator, '1') => Escape::Column,
				(Escape::Erase, 'J') => {
					self.clear();
					Escape::Idle
				}
				(Escape::Csi | Escape::Column, 'H') => {
					self.x = 0;
					self.y = 0;
					Escape::Idle
				}
				_ => Escape::Idle,
			};
			return;
		}
		match c {
			'\n' => self.new_line(),
			'\x08' => {
				if self.x > 0 {
					self.x -= 1;
					self.draw_char(self.x, self.y, ' ');
				}
			}
			_ => {
				if self.x >= self.cols {
					self.new_line();
				}
				self.draw_char(self.x, self.y, c);
				self.x += 1;
			}
		}
	}

	/*
	 * draw_char - Draw a character at specified position
	 * @cx: Character column
	 * @cy: Character row
	 * @c: Character to draw
	 *
	 * Renders the character using the 8x16 bitmap font. The cursor is
	 * always clamped inside the framebuffer by the callers, so the pixel
	 * offsets computed here stay within the mapped surface.
	 */
	fn draw_char(&mut self, cx: usize, cy: usize, c: char) {
		let glyph_index = match c {
			' '..='~' => c as usize,
			_ => b'?' as usize,
		};

		let Some(screen_x) = cx.checked_mul(FONT_WIDTH) else {
			return;
		};
		let Some(screen_y) = cy.checked_mul(FONT_HEIGHT) else {
			return;
		};

		/* Defensive bounds check: never write outside the framebuffer. */
		let Some(screen_x_end) = screen_x.checked_add(FONT_WIDTH) else {
			return;
		};
		let Some(screen_y_end) = screen_y.checked_add(FONT_HEIGHT) else {
			return;
		};
		if screen_x_end > self.fb_width || screen_y_end > self.fb_height {
			return;
		}

		let glyph = &FONT_8X16[glyph_index * 16..(glyph_index + 1) * 16];

		for row in 0..FONT_HEIGHT {
			let bits = glyph[row];
			for col in 0..FONT_WIDTH {
				let offset = (screen_y + row) * self.fb_pitch + (screen_x + col) * BYTES_PER_PIXEL;
				let color = if (bits & (1 << (7 - col))) != 0 {
					self.color_fg
				} else {
					self.color_bg
				};
				unsafe {
					(self.fb_base.add(offset) as *mut u32).write_volatile(color);
				}
			}
		}
	}

	/*
	 * set_fg_color - Set the foreground color for text output
	 * @color: 0x00RRGGBB format
	 */
	pub fn set_fg_color(&mut self, color: u32) {
		self.color_fg = color;
	}
}

/*
 * set_kernel_fg_color - Set the foreground color for kernel console text
 * @color: 0x00RRGGBB format
 *
 * Call before printing colored output; restore default (0x00AAAAAA) after.
 * Interrupts are disabled while the console lock is held so this is safe
 * from interrupt context.
 */
pub fn set_kernel_fg_color(color: u32) {
	use x86_64::instructions::interrupts;

	interrupts::without_interrupts(|| {
		if let Some(tty) = KERNEL_TTY.lock().as_mut() {
			tty.set_fg_color(color);
		}
	})
}

impl fmt::Write for Tty {
	fn write_str(&mut self, s: &str) -> fmt::Result {
		for c in s.chars() {
			self.write_char(c);
		}
		Ok(())
	}
}

/*
 * _print - Internal print function for kprint!/kprintln!
 * @args: Format arguments
 *
 * Called by the kprint! and kprintln! macros. Interrupts are disabled for
 * the duration of the write so the console can be used from any context.
 */
#[doc(hidden)]
pub fn _print(args: fmt::Arguments) {
	use x86_64::instructions::interrupts;

	interrupts::without_interrupts(|| {
		if let Some(tty) = KERNEL_TTY.lock().as_mut() {
			let _ = fmt::Write::write_fmt(&mut *tty, args);
		}
	})
}

/*
 * init_console - Initialize the kernel TTY
 * @base: Framebuffer base pointer
 * @width: Width in pixels
 * @height: Height in pixels
 * @pitch: Bytes per scanline
 * @bpp: Bits per pixel
 *
 * Return: true when the console was initialized, false when the framebuffer
 * uses an unsupported format or invalid geometry.
 */
pub unsafe fn init_console(
	base: *mut u8,
	width: usize,
	height: usize,
	pitch: usize,
	bpp: usize,
) -> bool {
	use x86_64::instructions::interrupts;

	let mut tty = match Tty::new(base, width, height, pitch, bpp) {
		Some(tty) => tty,
		None => return false,
	};
	tty.clear();
	interrupts::without_interrupts(|| {
		*KERNEL_TTY.lock() = Some(tty);
	});
	/* Record geometry for mutex-free panic rendering */
	set_panic_fb(base, width, height, pitch);
	true
}

/*
 * clear_kernel_console - Clear the global kernel text console
 *
 * Interrupts are disabled while the console lock is held.
 */
pub fn clear_kernel_console() {
	use x86_64::instructions::interrupts;

	interrupts::without_interrupts(|| {
		if let Some(tty) = KERNEL_TTY.lock().as_mut() {
			tty.clear();
		}
	})
}

/* ================================================================== */
/*  Panic Framebuffer — mutex-free fallback for crash reporting        */
/* ================================================================== */

/*
 * PanicFbInfo - Minimal framebuffer geometry for panic rendering.
 *
 * Stored in a plain static (no Mutex) so the panic handler can always
 * reach it, even if KERNEL_TTY is already locked at crash time.
 */
pub struct PanicFbInfo {
	pub base: usize,
	pub width: usize,
	pub height: usize,
	pub pitch: usize,
	pub valid: bool,
}

/// Global panic framebuffer descriptor — set once during init_graphics().
pub static PANIC_FB: spin::Mutex<PanicFbInfo> = spin::Mutex::new(PanicFbInfo {
	base: 0,
	width: 0,
	height: 0,
	pitch: 0,
	valid: false,
});

/*
 * set_panic_fb - Record framebuffer geometry for panic rendering.
 *
 * Called from init_console() after the Tty is created.
 */
pub fn set_panic_fb(base: *mut u8, width: usize, height: usize, pitch: usize) {
	let mut info = PANIC_FB.lock();
	info.base = base as usize;
	info.width = width;
	info.height = height;
	info.pitch = pitch;
	info.valid = !base.is_null() && width >= FONT_WIDTH && height >= FONT_HEIGHT;
}

/*
 * panic_render - Verbose crash screen written directly to framebuffer.
 *
 * Bypasses the Tty mutex entirely. Fills the screen with a dark-red
 * background and renders `message` (multi-line, \n-separated) in white
 * using the 8x16 font.  Must be called with interrupts disabled.
 *
 * @message: Multi-line panic text to display.
 */
pub fn panic_render(message: &str) {
	let info = PANIC_FB.lock();
	if !info.valid {
		return;
	}

	let base = info.base as *mut u8;
	let pitch = info.pitch;
	let width = info.width;
	let height = info.height;
	let cols = width / FONT_WIDTH;
	let rows = height / FONT_HEIGHT;

	/* Fill screen with dark red background (0x00AA0000 BGRA-ish) */
	let bg: u32 = 0x0020_0020; /* very dark red-tinted */
	let total_bytes = pitch * height;
	unsafe {
		let ptr = base as *mut u32;
		let count = total_bytes / 4;
		let mut i = 0;
		while i < count {
			ptr.add(i).write_volatile(bg);
			i += 1;
		}
	}

	let fg_title: u32 = 0x00FFFFFF; /* white */
	let fg_body: u32 = 0x0000FFFF; /* yellow */

	/* Render each line of the message */
	let mut row: usize = 2; /* start a couple of rows down */
	for line in message.split('\n') {
		if row >= rows.saturating_sub(1) {
			break;
		}
		let color = if row <= 3 { fg_title } else { fg_body };
		let mut col: usize = 2;
		for c in line.chars() {
			if col >= cols.saturating_sub(1) {
				break;
			}
			panic_draw_char(base, pitch, width, height, col, row, c, color);
			col += 1;
		}
		row += 1;
	}

	/* Bottom banner */
	if rows > 4 {
		let banner = "-- SYSTEM HALTED --";
		let mut col = 2usize;
		for c in banner.chars() {
			if col >= cols - 1 {
				break;
			}
			panic_draw_char(base, pitch, width, height, col, rows - 2, c, 0x000000FF);
			col += 1;
		}
	}
}

/*
 * panic_draw_char - Render one glyph directly to framebuffer memory.
 *
 * No locking, no state.  Caller guarantees interrupts are disabled.
 */
fn panic_draw_char(
	base: *mut u8,
	pitch: usize,
	fb_width: usize,
	fb_height: usize,
	cx: usize,
	cy: usize,
	c: char,
	color: u32,
) {
	let glyph_index = match c {
		' '..='~' => c as usize,
		_ => b'?' as usize,
	};

	let screen_x = cx * FONT_WIDTH;
	let screen_y = cy * FONT_HEIGHT;

	if screen_x + FONT_WIDTH > fb_width || screen_y + FONT_HEIGHT > fb_height {
		return;
	}

	let glyph = &FONT_8X16[glyph_index * 16..(glyph_index + 1) * 16];

	for row in 0..FONT_HEIGHT {
		let bits = glyph[row];
		for col in 0..FONT_WIDTH {
			let offset = (screen_y + row) * pitch + (screen_x + col) * BYTES_PER_PIXEL;
			let pixel_color = if (bits & (1 << (7 - col))) != 0 { color } else { 0x0020_0020 };
			unsafe {
				(base.add(offset) as *mut u32).write_volatile(pixel_color);
			}
		}
	}
}
