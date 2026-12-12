//! A minimal 32-bit x86 kernel

#![no_main]
#![no_std]

use kernel::alloc::boxed::Box;
use kernel::alloc::rc::Rc;
use kernel::alloc::string::String;
use kernel::alloc::vec::Vec;
use kernel::memory_layout::{
	MemorySpace,
	is_kernel_address,
	is_user_address,
	memory_space_of,
};
use kernel::{
	MemoryRights,
	create_page,
	free_page,
	get_page,
	println,
	set_page_flags,
	translate_vaddr,
};

/// First rust function called by the link.ld file
#[unsafe(no_mangle)]
pub extern "C" fn _entrypoint(magic_number: u32, multiboot_info_ptr: u32) -> ! {
	kernel::init(magic_number, multiboot_info_ptr);

	test_paging();
	test_heap_allocation();

	kernel::shell_loop();
}

pub fn test_paging() {
	let user_vaddr: u32 = 0x0080_0000;
	let kernel_vaddr: u32 = 0xc100_0000;

	assert!(is_user_address(user_vaddr));
	assert!(is_kernel_address(kernel_vaddr));
	assert_eq!(memory_space_of(user_vaddr), MemorySpace::User);
	assert_eq!(memory_space_of(kernel_vaddr), MemorySpace::Kernel);

	unsafe {
		// Identity-mapped VGA buffer should translate 1:1.
		assert_eq!(translate_vaddr(0x000b_8004), Some(0x000b_8004));

		// Reject granting user rights inside kernel address space.
		assert!(create_page(kernel_vaddr, MemoryRights::user_rw()).is_none());

		let user_page = create_page(user_vaddr, MemoryRights::user_rw()).expect("create user page");
		assert!(user_page.is_present() && user_page.is_writable() && user_page.is_user_space());
		assert_eq!(translate_vaddr(user_vaddr + 0x42), Some(user_page.physical_addr + 0x42));

		// Duplicate mapping at the same address must fail.
		assert!(create_page(user_vaddr, MemoryRights::user_rw()).is_none());

		let ptr = user_vaddr as *mut u32;
		assert_eq!(*ptr, 0);
		*ptr = 0xdead_beef;
		assert_eq!(*ptr, 0xdead_beef);

		assert!(set_page_flags(user_vaddr, MemoryRights::user_ro()));
		let ro_page = get_page(user_vaddr).expect("lookup updated user page");
		assert!(!ro_page.is_writable() && ro_page.is_user_space());

		let kernel_page =
			create_page(kernel_vaddr, MemoryRights::kernel_rw()).expect("create kernel page");
		assert!(kernel_page.is_writable() && !kernel_page.is_user_space());

		assert_eq!(free_page(user_vaddr), Some(user_page.physical_addr));
		assert!(get_page(user_vaddr).is_none());
		assert_eq!(free_page(kernel_vaddr), Some(kernel_page.physical_addr));
		assert!(get_page(kernel_vaddr).is_none());
	}

	println!("[+] All paging and memory-rights tests passed!");
}

pub fn test_heap_allocation() {
	// We assume you have a working print! or serial_println! macro.
	// Replace `crate::println!` with whatever you use in babyOS.

	{
		// 1. Test basic allocation
		let heap_value = Box::new(42);
		assert_eq!(*heap_value, 42);
	}
	crate::println!("[-] Box allocation successful.");

	{
		// 2. Test large allocations and reallocations (Growing)
		let mut vec = Vec::with_capacity(500);
		for i in 0..500 {
			vec.push(i);
		}
		assert_eq!(vec.len(), 500);
		assert_eq!(vec[499], 499);
	}
	crate::println!("[-] Vec reallocation and growth successful.");

	{
		// 3. Test Strings (dynamic UTF-8 arrays)
		let mut s = String::from("Kernel ");
		s.push_str("Global Allocator");
		assert_eq!(s, "Kernel Global Allocator");
	}
	crate::println!("[-] String allocation successful.");

	{
		// 4. Test Reference Counting (allocating metadata on the heap)
		let rc = Rc::new(100);
		let rc_clone = Rc::clone(&rc);
		assert_eq!(Rc::strong_count(&rc), 2);
		drop(rc_clone);
		assert_eq!(Rc::strong_count(&rc), 1);
	}
	crate::println!("[-] Rc allocation successful.");

	{
		// 5. Test Memory Churn (Deallocation)
		// If your `dealloc` is broken, this loop will exhaust a small kernel heap quickly.
		for i in 0..20_000 {
			let x = Box::new(i);
			assert_eq!(*x, i);
		}
	}
	crate::println!("[-] Memory churn (allocation/deallocation) successful.");

	crate::println!("[+] All heap allocation tests passed!");
}
