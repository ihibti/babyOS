//! Fatal and non-fatal kernel panic handling.

use core::arch::asm;
use core::fmt::{
	self,
	Arguments,
};
use core::panic::PanicInfo;
use core::sync::atomic::{
	AtomicUsize,
	Ordering,
};

use crate::gdt::dump::dump_kernel_stack;
use crate::idt::interrupts::disable_hardware_interrupts;
use crate::println;
use crate::vga::GLOBAL_VGA_SCREEN;

static NON_FATAL_PANIC_COUNT: AtomicUsize = AtomicUsize::new(0);

/// Live x86 stack, segment, and control register state captured during a panic.
#[derive(Debug, Clone, Copy)]
pub struct CpuSnapshot {
	/// Stack pointer (`ESP`).
	pub esp: u32,
	/// Frame base pointer (`EBP`).
	pub ebp: u32,
	/// CPU status flags (`EFLAGS`).
	pub eflags: u32,
	/// Control register 0 (paging / protection bits).
	pub cr0: u32,
	/// Control register 2 (last page-fault linear address).
	pub cr2: u32,
	/// Control register 3 (physical address of the active page directory).
	pub cr3: u32,
	/// Code segment selector (`CS`).
	pub cs: u16,
	/// Data segment selector (`DS`).
	pub ds: u16,
	/// Stack segment selector (`SS`).
	pub ss: u16,
}

impl CpuSnapshot {
	/// Captures the current CPU stack, segment, and control registers.
	pub fn capture() -> Self {
		let esp: u32;
		let ebp: u32;
		let eflags: u32;
		let cr0: u32;
		let cr2: u32;
		let cr3: u32;
		let cs: u16;
		let ds: u16;
		let ss: u16;

		unsafe {
			asm!("mov {}, esp", out(reg) esp, options(nomem, nostack, preserves_flags));
			asm!("mov {}, ebp", out(reg) ebp, options(nomem, nostack, preserves_flags));
			asm!("pushfd", "pop {}", out(reg) eflags, options(preserves_flags));
			asm!("mov {}, cr0", out(reg) cr0, options(nomem, nostack, preserves_flags));
			asm!("mov {}, cr2", out(reg) cr2, options(nomem, nostack, preserves_flags));
			asm!("mov {}, cr3", out(reg) cr3, options(nomem, nostack, preserves_flags));
			asm!("mov {:x}, cs", out(reg) cs, options(nomem, nostack, preserves_flags));
			asm!("mov {:x}, ds", out(reg) ds, options(nomem, nostack, preserves_flags));
			asm!("mov {:x}, ss", out(reg) ss, options(nomem, nostack, preserves_flags));
		}

		Self {
			esp,
			ebp,
			eflags,
			cr0,
			cr2,
			cr3,
			cs,
			ds,
			ss,
		}
	}
}

impl fmt::Display for CpuSnapshot {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		writeln!(
			f,
			"ESP: {:#010x}  EBP: {:#010x}  EFLAGS: {:#010x}",
			self.esp, self.ebp, self.eflags
		)?;
		writeln!(
			f,
			"CR0: {:#010x}  CR2: {:#010x}  CR3:    {:#010x}",
			self.cr0, self.cr2, self.cr3
		)?;
		write!(f, "CS:  {:#06x}      DS:  {:#06x}      SS:     {:#06x}", self.cs, self.ds, self.ss)
	}
}

/// Returns how many non-fatal kernel panics (oops) have been recorded since boot.
pub fn non_fatal_panic_count() -> usize {
	NON_FATAL_PANIC_COUNT.load(Ordering::Relaxed)
}

/// Handles Rust's `#[panic_handler]` by treating panics as fatal kernel stops.
pub(crate) fn handle_rust_panic(info: &PanicInfo) -> ! {
	_fatal_panic(format_args!("{info}"))
}

/// Prints a fatal panic report with CPU state and stack dump, then halts the CPU forever.
#[doc(hidden)]
pub fn _fatal_panic(args: Arguments) -> ! {
	disable_hardware_interrupts();
	let snapshot = CpuSnapshot::capture();

	// Avoid deadlocking on VGA output if the panic occurred while holding the screen lock.
	// SAFETY: Interrupts are disabled and this core will never resume normal execution.
	unsafe {
		GLOBAL_VGA_SCREEN.force_unlock();
	}

	println!("\n=== KERNEL PANIC (FATAL) ===");
	println!("Reason: {args}");
	println!("{snapshot}");
	dump_kernel_stack();
	println!("System halted.");

	halt_forever()
}

/// Logs a non-fatal kernel oops without halting execution.
#[doc(hidden)]
pub fn _non_fatal_panic(args: Arguments) {
	let count = NON_FATAL_PANIC_COUNT.fetch_add(1, Ordering::Relaxed) + 1;
	println!("[KERNEL OOPS #{count} (NON-FATAL)] {args}");
}

fn halt_forever() -> ! {
	loop {
		disable_hardware_interrupts();
		unsafe {
			asm!("hlt");
		}
	}
}
