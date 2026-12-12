use core::arch::asm;
use core::str;

use crate::gdt::dump::dump_kernel_stack;
use crate::shared::{
	IrqMutex,
	outb,
};
use crate::vga::{
	GLOBAL_VGA_SCREEN,
	VGA_BUFFER_WIDTH,
};
use crate::{
	idt,
	println,
};

struct CommandLine {
	buffer: [u8; VGA_BUFFER_WIDTH],
	length: usize,
	ready: bool,
}

impl CommandLine {
	const fn new() -> Self {
		Self {
			buffer: [0; VGA_BUFFER_WIDTH],
			length: 0,
			ready: false,
		}
	}

	fn push_char(&mut self, c: u8) {
		match c {
			b'\x08' => {
				if self.length > 0 {
					self.length -= 1;
					self.buffer[self.length] = 0;
				}
			}
			b'\n' => self.ready = true,
			_ => {
				if self.length >= VGA_BUFFER_WIDTH {
					self.reset();
				}
				self.buffer[self.length] = c;
				self.length += 1;
			}
		}
	}

	/// Atomically copies a completed line into `out` and resets the shared buffer.
	fn take_ready(&mut self, out: &mut [u8; VGA_BUFFER_WIDTH]) -> Option<usize> {
		if !self.ready {
			return None;
		}
		let len = self.length;
		out[..len].copy_from_slice(&self.buffer[..len]);
		self.reset();
		Some(len)
	}

	fn reset(&mut self) {
		self.length = 0;
		self.ready = false;
	}
}

static COMMAND_LINE: IrqMutex<CommandLine> = IrqMutex::new(CommandLine::new());

/// Runs an interactive command interpreter loop.
///
/// Available commands are `stack`, `halt`, `reboot`, and `clear`.
pub fn shell_loop() -> ! {
	let mut line_buf = [0u8; VGA_BUFFER_WIDTH];

	loop {
		// Sleep until the next interrupt wakes the CPU.
		unsafe { asm!("hlt") };

		let Some(len) = COMMAND_LINE.lock().take_ready(&mut line_buf) else {
			continue;
		};

		let Ok(cmd) = str::from_utf8(&line_buf[..len]) else {
			println!("Invalid UTF-8 command");
			continue;
		};

		match cmd.trim() {
			"stack" => dump_kernel_stack(),

			"halt" => {
				println!("System halted");
				idt::interrupts::disable_hardware_interrupts();
				unsafe { asm!("hlt") };
			}

			"reboot" => {
				println!("Rebooting...");
				unsafe { outb(0x64, 0xfe) };
			}

			"clear" => GLOBAL_VGA_SCREEN.lock().clear(),

			"" => {}
			other => println!("Unknown command: {other}"),
		}
	}
}

/// Appends a character to the shared shell command buffer.
///
/// Handles backspaces and marks the line ready when `\n` is received.
pub fn add_char_to_command_buffer(c: u8) {
	COMMAND_LINE.lock().push_char(c);
}
