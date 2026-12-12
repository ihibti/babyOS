mod memory_debug;

use core::arch::asm;
use core::str;

use self::memory_debug::{
	hexdump,
	inspect_page,
	parse_usize,
	print_meminfo,
	run_memtest,
};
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
/// Use `help` inside the shell to list all available commands.
pub fn shell_loop() -> ! {
	let mut line_buf = [0u8; VGA_BUFFER_WIDTH];

	loop {
		// Sleep until the next interrupt wakes the CPU.
		unsafe { asm!("hlt") };

		let Some(len) = COMMAND_LINE.lock().take_ready(&mut line_buf) else {
			continue;
		};

		let Ok(line) = str::from_utf8(&line_buf[..len]) else {
			println!("Invalid UTF-8 command");
			continue;
		};

		let mut parts = line.split_whitespace();
		let Some(cmd) = parts.next() else {
			continue;
		};

		match cmd {
			"help" => print_help(),
			"stack" => dump_kernel_stack(),
			"meminfo" => print_meminfo(),
			"memtest" => run_memtest(),

			"page" => match parts.next().and_then(parse_usize) {
				Some(addr) => inspect_page(addr as u32),
				None => println!("Usage: page <addr> (e.g. page 0xb8000)"),
			},

			"hexdump" => {
				let Some(addr) = parts.next().and_then(parse_usize) else {
					println!("Usage: hexdump <addr> [len] (e.g. hexdump 0x100000 64)");
					continue;
				};
				let len = match parts.next() {
					Some(tok) => match parse_usize(tok) {
						Some(n) => Some(n),
						None => {
							println!("Invalid length: {tok}");
							continue;
						}
					},
					None => None,
				};
				hexdump(addr, len);
			}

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

			other => println!("Unknown command: {other} (type 'help')"),
		}
	}
}

fn print_help() {
	println!("Commands:");
	println!("  help                - show this help");
	println!("  meminfo             - show paging registers and mapped page counts");
	println!("  page <addr>         - translate virtual address and show page flags");
	println!("  hexdump <addr> [n]  - dump mapped memory (default 64, max 256 bytes)");
	println!("  memtest             - run live kernel heap allocation check");
	println!("  stack               - dump kernel stack frame");
	println!("  clear / halt / reboot");
}

/// Appends a character to the shared shell command buffer.
///
/// Handles backspaces and marks the line ready when `\n` is received.
pub fn add_char_to_command_buffer(c: u8) {
	COMMAND_LINE.lock().push_char(c);
}
