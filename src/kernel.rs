//! A minimal 32-bit x86 kernel

#![no_main]
#![no_std]

use kernel::alloc::boxed::Box;
use kernel::alloc::rc::Rc;
use kernel::alloc::string::String;
use kernel::alloc::vec::Vec;
use kernel::{
	kbrk,
	kfree,
	kmalloc,
	ksize,
	physical_memory_stats,
	println,
};

/// First rust function called by the link.ld file
#[unsafe(no_mangle)]
pub extern "C" fn _entrypoint(magic_number: u32, multiboot_info_ptr: u32) -> ! {
	kernel::init(magic_number, multiboot_info_ptr);

	test_physical_allocator();
	test_heap_allocation();

	kernel::shell_loop();
}

pub fn test_physical_allocator() {
	let initial = physical_memory_stats();
	assert!(initial.usable_frames > 0 && initial.free_frames > 16);

	assert!(kmalloc(0).is_none());

	let small = kmalloc(100).expect("kmalloc(100) failed");
	let multi = kmalloc(10_000).expect("kmalloc(10_000) failed");
	assert_ne!(small, multi);
	assert_eq!(ksize(small), Some(100));
	assert_eq!(ksize(multi), Some(10_000));
	assert_eq!(ksize(small + 1), None);

	// 1 frame for 100 bytes + 3 frames for 10_000 bytes = 4 frames consumed.
	assert_eq!(physical_memory_stats().free_frames, initial.free_frames - 4);

	assert!(kfree(small));
	assert!(!kfree(small));
	assert_eq!(ksize(small), None);
	assert!(kfree(multi));
	assert_eq!(physical_memory_stats().free_frames, initial.free_frames);

	let brk0 = kbrk(0).expect("kbrk(0) failed");
	assert_eq!(kbrk(8192), Some(brk0));
	assert_eq!(kbrk(0), Some(brk0 + 8192));
	assert_eq!(physical_memory_stats().free_frames, initial.free_frames - 2);

	assert_eq!(kbrk(-8192), Some(brk0 + 8192));
	assert_eq!(kbrk(0), Some(brk0));
	assert!(kbrk(-1).is_none());
	assert_eq!(physical_memory_stats().free_frames, initial.free_frames);

	println!("[+] All physical allocator tests passed!");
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
