//! Interactive memory inspection and dumping helpers for the kernel mini-shell.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::arch::asm;

use crate::idt::interrupts::without_interrupts;
use crate::paging::page_directory::PAGE_TABLES_ADDRESS;
use crate::paging::pmm::FRAME_SIZE;
use crate::{
	print,
	println,
};

const RECURSIVE_DIR_ADDR: usize = 0xffff_f000;
const PTE_PRESENT: u32 = 1 << 0;
const PTE_WRITABLE: u32 = 1 << 1;
const PTE_USER: u32 = 1 << 2;
const PTE_ACCESSED: u32 = 1 << 5;
const PTE_DIRTY: u32 = 1 << 6;
const PTE_ADDR_MASK: u32 = 0xffff_f000;

const DEFAULT_DUMP_LEN: usize = 64;
const MAX_DUMP_LEN: usize = 256;

/// Parses a `0x`-prefixed hexadecimal or base-10 unsigned integer.
pub fn parse_usize(token: &str) -> Option<usize> {
	if let Some(hex) = token.strip_prefix("0x").or_else(|| token.strip_prefix("0X")) {
		usize::from_str_radix(hex, 16).ok()
	} else {
		token.parse::<usize>().ok()
	}
}

/// Walks the active recursive page tables and returns the raw PTE for `vaddr`, if present.
pub fn lookup_pte(vaddr: u32) -> Option<u32> {
	let dir_idx = (vaddr >> 22) as usize;
	let table_idx = ((vaddr >> 12) & 0x3ff) as usize;

	without_interrupts(|| unsafe {
		let dir_ptr = RECURSIVE_DIR_ADDR as *const u32;
		let pde = *dir_ptr.add(dir_idx);
		if (pde & PTE_PRESENT) == 0 {
			return None;
		}

		if dir_idx == 1023 {
			if table_idx == 1023 {
				return Some(pde);
			}
			let target_pde = *dir_ptr.add(table_idx);
			return ((target_pde & PTE_PRESENT) != 0).then_some(target_pde);
		}

		let table_ptr = (PAGE_TABLES_ADDRESS + dir_idx * FRAME_SIZE) as *const u32;
		let pte = *table_ptr.add(table_idx);
		((pte & PTE_PRESENT) != 0).then_some(pte)
	})
}

/// Prints active paging registers and the count of mapped 4 KiB pages.
pub fn print_meminfo() {
	let (cr0, cr3, esp) = read_memory_registers();
	let (present_tables, mapped_pages) = count_mapped_pages();
	let paging_on = (cr0 & (1 << 31)) != 0;

	println!("=== MEMORY INFO ===");
	println!(
		"Paging: {}  CR0: {cr0:#010x}  CR3: {cr3:#010x}",
		if paging_on { "ON" } else { "OFF" }
	);
	println!("Kernel ESP: {esp:#010x}");
	println!(
		"Mapped: {present_tables} page tables, {mapped_pages} pages ({} KiB)",
		mapped_pages * (FRAME_SIZE / 1024)
	);
}

/// Displays the physical translation and hardware flags for a single virtual address.
pub fn inspect_page(vaddr: u32) {
	let Some(pte) = lookup_pte(vaddr) else {
		println!("Page {vaddr:#010x} is not mapped");
		return;
	};

	let phys_addr = (pte & PTE_ADDR_MASK) + (vaddr & 0xfff);
	let rw = if (pte & PTE_WRITABLE) != 0 { "RW" } else { "RO" };
	let ring = if (pte & PTE_USER) != 0 { "USER" } else { "KERNEL" };
	let accessed = if (pte & PTE_ACCESSED) != 0 { "A" } else { "-" };
	let dirty = if (pte & PTE_DIRTY) != 0 { "D" } else { "-" };

	println!("{vaddr:#010x} -> phys {phys_addr:#010x} [P {rw} {ring} {accessed}{dirty}]");
}

/// Dumps mapped memory in 16-byte hex + ASCII rows, validating page presence beforehand.
pub fn hexdump(start_addr: usize, requested_len: Option<usize>) {
	let len = requested_len.unwrap_or(DEFAULT_DUMP_LEN).min(MAX_DUMP_LEN);
	if len == 0 {
		return;
	}

	let Some(end_addr) = start_addr.checked_add(len) else {
		println!("Address range overflow");
		return;
	};

	let first_page = start_addr & !(FRAME_SIZE - 1);
	let last_page = (end_addr - 1) & !(FRAME_SIZE - 1);
	let mut page = first_page;
	loop {
		if lookup_pte(page as u32).is_none() {
			println!("Unmapped page at {page:#010x} (aborting hexdump)");
			return;
		}
		if page == last_page {
			break;
		}
		page += FRAME_SIZE;
	}

	for offset in (0..len).step_by(16) {
		let row_addr = start_addr + offset;
		let row_len = (len - offset).min(16);

		print!("{row_addr:#010x}: ");
		for i in 0..16 {
			if i < row_len {
				let byte = unsafe { *((row_addr + i) as *const u8) };
				print!("{byte:02x} ");
			} else {
				print!("   ");
			}
		}

		print!("|");
		for i in 0..row_len {
			let byte = unsafe { *((row_addr + i) as *const u8) };
			let ch = if (0x20..=0x7e).contains(&byte) { byte as char } else { '.' };
			print!("{ch}");
		}
		println!("|");
	}
}

/// Runs a quick live allocation stress check from the interactive shell.
pub fn run_memtest() {
	let boxed = Box::new(0x4242_u32);
	assert_eq!(*boxed, 0x4242);

	let mut vec = Vec::with_capacity(128);
	for i in 0..256_u32 {
		vec.push(i);
	}
	assert_eq!(vec[255], 255);

	let mut s = String::from("babyOS ");
	s.push_str("shell memtest");
	assert_eq!(s, "babyOS shell memtest");

	for i in 0..1_000_u32 {
		let item = Box::new(i);
		assert_eq!(*item, i);
	}

	println!("[+] Interactive memory test passed!");
}

fn read_memory_registers() -> (u32, u32, u32) {
	let cr0: u32;
	let cr3: u32;
	let esp: u32;
	unsafe {
		asm!("mov {}, cr0", out(reg) cr0, options(nomem, nostack, preserves_flags));
		asm!("mov {}, cr3", out(reg) cr3, options(nomem, nostack, preserves_flags));
		asm!("mov {}, esp", out(reg) esp, options(nomem, nostack, preserves_flags));
	}
	(cr0, cr3, esp)
}

fn count_mapped_pages() -> (usize, usize) {
	without_interrupts(|| unsafe {
		let dir_ptr = RECURSIVE_DIR_ADDR as *const u32;
		let mut present_tables = 0;
		let mut mapped_pages = 0;

		for dir_idx in 0..1023 {
			let pde = *dir_ptr.add(dir_idx);
			if (pde & PTE_PRESENT) == 0 {
				continue;
			}
			present_tables += 1;

			let table_ptr = (PAGE_TABLES_ADDRESS + dir_idx * FRAME_SIZE) as *const u32;
			for table_idx in 0..1024 {
				if (*table_ptr.add(table_idx) & PTE_PRESENT) != 0 {
					mapped_pages += 1;
				}
			}
		}

		(present_tables, mapped_pages)
	})
}
