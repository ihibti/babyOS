use core::arch::asm;

use modular_bitfield::bitfield;
use modular_bitfield::specifiers::B27;

use crate::idt::InterruptStackFrame;
use crate::idt::interrupts::disable_hardware_interrupts;
use crate::{
	kernel_oops,
	kernel_panic,
};

pub extern "x86-interrupt" fn page_fault_interrupt_handler(
	stack_frame: &mut InterruptStackFrame,
	error_code: u32,
) {
	// the virtual address that caused the page fault
	let faulting_address = read_cr2();

	let parsed_error = PageFaultErrorCode::from_bytes(error_code.to_le_bytes());

	if !parsed_error.is_user_mode() {
		kernel_panic!(
			"Page fault at {faulting_address:#010x}\n\
			Error Context: {parsed_error:#?}\n\
			Stack Frame: {stack_frame:#?}"
		);
	}

	kernel_oops!("User-mode segmentation fault at {faulting_address:#010x} ({parsed_error:?})");

	// Process termination is not implemented yet; halt instead of re-executing the faulting
	// instruction.
	loop {
		disable_hardware_interrupts();
		unsafe { core::arch::asm!("hlt") };
	}
}

/// Returns the virtual address that caused the page fault (from the CR2 register)
pub fn read_cr2() -> u32 {
	let value: u32;
	unsafe {
		asm!(
			"mov {}, cr2",
			out(reg) value,
		);
	}
	value
}

#[bitfield(bits = 32)]
#[derive(Debug, Clone, Copy)]
pub struct PageFaultErrorCode {
	/// Distinguishes a missing page from a permission violation (Intel SDM Vol. 3A, bit 0).
	///
	/// `false` = non-present page, `true` = page-level protection violation.
	pub is_protection_violation: bool,

	/// Was the instruction attempting to write memory ?
	///
	/// `false` = read access error, `true` = write access error.
	pub is_write: bool,

	/// Was the CPU executing in Ring 3 (user mode) when the fault happened ?
	///
	/// `false` = kernel mode (Ring 0), `true` = user mode (Ring 3).
	pub is_user_mode: bool,

	/*
	 *	The next fields are not used, as we can rely on the first three for now
	 */
	/// Has a CPU-reserved bit been modified ?
	pub is_reserved_write: bool,

	/// Has the page fault occurred while trying to fetch the next instruction ?
	pub is_instruction_fetch: bool,

	/*
	 *	The meaning of these two fields is too complex for now.
	 *	But we don't need to care about them, as specified above
	 */
	#[skip]
	reserved: B27,
}
