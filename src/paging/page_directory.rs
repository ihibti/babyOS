use core::arch::asm;
use core::ops::{
	Index,
	IndexMut,
};

use modular_bitfield::specifiers::{
	B2,
	B4,
	B20,
};
use modular_bitfield::{
	Specifier,
	bitfield,
};

use crate::idt::interrupts::without_interrupts;
use crate::paging::layout::{
	IDENTITY_MAP_END,
	MemoryRights,
	RECURSIVE_PAGE_DIRECTORY_ADDR,
	RECURSIVE_PAGE_TABLES_ADDR,
	align_page_down,
	is_page_aligned,
	is_recursive_address,
	is_user_address,
};
use crate::paging::pmm::{
	FRAME_SIZE,
	kfree,
	kmalloc,
};

pub const PAGE_TABLES_ADDRESS: usize = RECURSIVE_PAGE_TABLES_ADDR as usize;

/// Snapshot of a mapped 4 KiB virtual page and its hardware flags.
#[derive(Debug, Clone, Copy)]
pub struct PageInfo {
	/// Page-aligned virtual address.
	pub virtual_addr: u32,
	/// Page-aligned physical frame address.
	pub physical_addr: u32,
	/// Hardware page table entry flags.
	pub flags: PageEntryFlags,
}

impl PageInfo {
	/// Returns `true` if the page is present in physical memory.
	pub fn is_present(self) -> bool {
		self.flags.is_present()
	}

	/// Returns `true` if the page is writable.
	pub fn is_writable(self) -> bool {
		self.flags.is_writable()
	}

	/// Returns `true` if Ring 3 user space may access this page.
	pub fn is_user_space(self) -> bool {
		self.flags.is_user_space()
	}
}

/// Enables paging
///
/// # Safety
///  - physical/virtual memory must have been well initialized (good luck ^^)
pub unsafe fn enable_paging(directory_phys_addr: u32) {
	unsafe {
		// Put the PageDirectory in the CR3 register
		// this is the only purpose of this register
		asm!(
			"mov cr3, {0}",
			in(reg) directory_phys_addr
		);

		// read cr0
		// this register holds many flags to switch on and off CPU features
		// bit 31 is the one for paging
		let mut cr0: u32;
		asm!("mov {0}, cr0", out(reg) cr0);

		// set bit 31 to 1
		cr0 |= 1 << 31;

		asm!(
			"mov cr0, {0}",
			in(reg) cr0,
		);
	}
}

/// Contains 1023 pointers to [PageTable]s
/// The 1024-th pointer is a pointer to a [PageDirectory] (backdoor)
/// (cf. [PageDirectory::setup_directory_backdoor] documentation)
#[repr(C, align(4096))]
pub struct PageDirectory {
	/// Array of [PageTable] pointers
	pub table_pointers: [PagePointer; 1023],

	/// Created only for type safety,
	/// it really just is the last pointer of the array
	pub backdoor: PagePointer,
}

impl PageDirectory {
	pub const fn zeroed() -> Self {
		PageDirectory {
			table_pointers: [PagePointer::zeroed(); 1023],
			backdoor: PagePointer::zeroed(),
		}
	}

	/// Connects a virtual address to a physical address
	///
	/// This function assumes that paging is enabled and `self.backdoor` is initialized.
	///  
	/// # Safety:
	///  - Paging must be turned on
	///  - `setup_directory_backdoor` must have been called
	///  - `physical_addr` must point to a valid, allocated physical address
	pub(crate) unsafe fn map_page(
		virtual_addr: u32,
		physical_addr: u32,
		is_user_space: bool,
		is_writable: bool,
	) {
		without_interrupts(|| {
			// Split the 32-bit virtual address: 10-bit directory | 10-bit table | 12-bit offset
			let dir_offset = (virtual_addr >> 22) as usize;
			let table_offset = ((virtual_addr >> 12) & 0x3ff) as usize;
			debug_assert!(dir_offset < 1023, "cannot map inside recursive page directory window");

			let directory = unsafe { Self::backdoor_directory() };

			if !directory[dir_offset].flags().is_present() {
				unsafe { directory.allocate_table_at(dir_offset) };
			}

			let backdoor_table = unsafe { directory.get_page_table(dir_offset) };

			let flags = PageEntryFlags::new()
				.with_is_present(true)
				.with_is_user_space(is_user_space)
				.with_is_writable(is_writable);

			backdoor_table[table_offset].set(physical_addr, flags);

			unsafe {
				asm!("invlpg [{}]", in(reg) virtual_addr);
			}
		});
	}

	/// Unmaps `virtual_addr` and reclaims its [PageTable] frame if the table becomes empty.
	///
	/// # Safety
	///  - Paging must be turned on
	///  - `setup_directory_backdoor` must have been called
	pub(crate) unsafe fn unmap_page(virtual_addr: u32) -> Option<u32> {
		without_interrupts(|| {
			let dir_offset = (virtual_addr >> 22) as usize;
			let table_offset = ((virtual_addr >> 12) & 0x3ff) as usize;

			if dir_offset >= 1023 {
				return None;
			}

			let directory = unsafe { Self::backdoor_directory() };

			if !directory[dir_offset].flags().is_present() {
				return None;
			}

			let backdoor_table = unsafe { directory.get_page_table(dir_offset) };
			if !backdoor_table[table_offset].flags().is_present() {
				return None;
			}

			let physical_addr = backdoor_table[table_offset].physical_addr();
			backdoor_table[table_offset].clear();

			unsafe { asm!("invlpg [{}]", in(reg) virtual_addr) };

			// Reclaim empty non-identity page tables so unmapping does not leak frames.
			if dir_offset != 0 && backdoor_table.is_empty() {
				let table_phys = directory[dir_offset].physical_addr();
				directory[dir_offset].clear();

				let table_vaddr = PAGE_TABLES_ADDRESS + (dir_offset * FRAME_SIZE);
				unsafe { asm!("invlpg [{}]", in(reg) table_vaddr) };

				kfree(table_phys);
			}

			Some(physical_addr)
		})
	}

	/// Returns the [PageInfo] describing the mapping for `virtual_addr`, if present.
	///
	/// # Safety
	///  - Paging must be turned on
	///  - `setup_directory_backdoor` must have been called
	pub unsafe fn get_page(virtual_addr: u32) -> Option<PageInfo> {
		let page_vaddr = align_page_down(virtual_addr);
		let dir_offset = (page_vaddr >> 22) as usize;
		let table_offset = ((page_vaddr >> 12) & 0x3ff) as usize;

		if dir_offset >= 1023 {
			return None;
		}

		without_interrupts(|| {
			let directory = unsafe { Self::backdoor_directory() };
			if !directory[dir_offset].flags().is_present() {
				return None;
			}

			let table = unsafe { directory.get_page_table(dir_offset) };
			let entry = table[table_offset];
			if !entry.flags().is_present() {
				return None;
			}

			Some(PageInfo {
				virtual_addr: page_vaddr,
				physical_addr: entry.physical_addr(),
				flags: entry.flags(),
			})
		})
	}

	/// Translates a mapped `virtual_addr` to its physical address, preserving the page offset.
	///
	/// # Safety
	///  - Paging must be turned on
	///  - `setup_directory_backdoor` must have been called
	pub unsafe fn translate(virtual_addr: u32) -> Option<u32> {
		let info = unsafe { Self::get_page(virtual_addr)? };
		Some(info.physical_addr + (virtual_addr & 0xfff))
	}

	/// Allocates a zeroed 4 KiB physical frame and maps it at `virtual_addr` with `rights`.
	///
	/// Returns `None` if `virtual_addr` is not page-aligned, targets the identity-mapped or
	/// recursive window, requests user rights in kernel space, is already mapped, or if physical
	/// memory is exhausted.
	///
	/// # Safety
	///  - Paging must be turned on
	///  - `setup_directory_backdoor` must have been called
	pub unsafe fn create_page(virtual_addr: u32, rights: MemoryRights) -> Option<PageInfo> {
		if !is_page_aligned(virtual_addr)
			|| virtual_addr < IDENTITY_MAP_END
			|| is_recursive_address(virtual_addr)
		{
			return None;
		}

		if rights.user_accessible && !is_user_address(virtual_addr) {
			return None;
		}

		without_interrupts(|| {
			if unsafe { Self::get_page(virtual_addr) }.is_some() {
				return None;
			}

			let phys_addr = kmalloc()?;

			// Map writable while zeroing so initialization remains safe if CR0.WP is enabled.
			unsafe {
				Self::map_page(virtual_addr, phys_addr, rights.user_accessible, true);
				core::ptr::write_bytes(virtual_addr as *mut u8, 0, FRAME_SIZE);
			}

			if !rights.writable {
				unsafe { Self::set_page_flags(virtual_addr, rights) };
			}

			unsafe { Self::get_page(virtual_addr) }
		})
	}

	/// Updates the read/write and privilege flags of an existing mapped page.
	///
	/// Returns `false` if the page is not mapped or if `rights` requests user access on a kernel
	/// address.
	///
	/// # Safety
	///  - Paging must be turned on
	///  - `setup_directory_backdoor` must have been called
	pub unsafe fn set_page_flags(virtual_addr: u32, rights: MemoryRights) -> bool {
		let page_vaddr = align_page_down(virtual_addr);
		if is_recursive_address(page_vaddr)
			|| (rights.user_accessible && !is_user_address(page_vaddr))
		{
			return false;
		}

		let dir_offset = (page_vaddr >> 22) as usize;
		let table_offset = ((page_vaddr >> 12) & 0x3ff) as usize;

		without_interrupts(|| {
			let directory = unsafe { Self::backdoor_directory() };
			if !directory[dir_offset].flags().is_present() {
				return false;
			}

			let table = unsafe { directory.get_page_table(dir_offset) };
			if !table[table_offset].flags().is_present() {
				return false;
			}

			let phys_addr = table[table_offset].physical_addr();
			let flags = PageEntryFlags::new()
				.with_is_present(true)
				.with_is_writable(rights.writable)
				.with_is_user_space(rights.user_accessible);

			table[table_offset].set(phys_addr, flags);
			unsafe { asm!("invlpg [{}]", in(reg) page_vaddr) };
			true
		})
	}

	/// Unmaps `virtual_addr` and returns its physical frame to the physical memory manager.
	///
	/// Refuses unaligned, identity-mapped, or recursive addresses.
	///
	/// # Safety
	///  - Paging must be turned on
	///  - `setup_directory_backdoor` must have been called
	///  - Callers must ensure no live references point into the freed page
	pub unsafe fn free_page(virtual_addr: u32) -> Option<u32> {
		if !is_page_aligned(virtual_addr)
			|| virtual_addr < IDENTITY_MAP_END
			|| is_recursive_address(virtual_addr)
		{
			return None;
		}

		without_interrupts(|| {
			let phys_addr = unsafe { Self::unmap_page(virtual_addr)? };
			kfree(phys_addr);
			Some(phys_addr)
		})
	}

	/// Allocate a [PageTable] and set a pointer to it at `backdoor_directory()[dir_index]`
	///
	/// # Safety:
	///  - Paging must be turned on
	///  - [PageDirectory::setup_directory_backdoor] must have been called
	///  - `self` must have been created using [PageDirectory::backdoor_directory]
	unsafe fn allocate_table_at(&mut self, dir_index: usize) {
		let table_physical_address = kmalloc().expect("Out of memory");

		let flags = PageEntryFlags::new()
			.with_is_present(true)
			.with_is_writable(true)
			// Since this page entry points to a PageTable, we can set it as user space since the
			// CPU will also check for the actual physical page frame privilege ring before a
			// read/write
			.with_is_user_space(true);

		self.table_pointers[dir_index].set(table_physical_address, flags);

		// We can't directly use `table_physical_address` to clear the memory,
		// as the CPU treats every address as a virtual addresses.
		// So we're using a backdoor trick to get its virtual address (cf. `get_page_table()` doc)
		let backdoored_table = unsafe { self.get_page_table(dir_index) };
		unsafe {
			asm!("invlpg [{}]", in(reg) backdoored_table as *const PageTable);
			core::ptr::write_bytes(backdoored_table as *mut PageTable, 0, 1);
		};
	}

	/// Creates a backdoor to the [PageDirectory] by making the last [PagePointer] of the
	/// [PageDirectory] points to the directory's own physical address.
	///
	/// When we turn paging on, the CPU can't access the [PageDirectory] by its physical address
	/// anymore, as it would treat this address as a virtual address, and thus translate it into a
	/// completely different physical address.
	///
	/// To solve this, before activating paging, we make the last [PagePointer] of the
	/// [PageDirectory] points to the directory's own physical address.
	/// We will then be able to access the [PageDirectory] using the `0xFFFFF000` virtual address.
	///
	/// When we access the `0xFFFFF000` virtual address, the CPU will access the [PageDirectory] by
	/// doing the following:
	///  - First 10 bits: 1023: goes to the physical address pointed by the last [PagePointer] of
	///    the [PageDirectory], which is the [PageDirectory] physical address.
	///  - Middle 10 bits: 1023: again, goes to the [PageDirectory] physical address.
	///  - Last 12 bits: 0: stays on the first byte of the [PageDirectory] physical address.
	///
	/// Voilà :) The CPU will return the original [PageDirectory], if we ask for the right amount
	/// of bytes.
	///
	/// You can read [https://wiki.osdev.org/X86_Paging] for a better understanding.
	///
	/// # Notes
	///  - I only created [PageDirectory::backdoor] for type safety, but, in memory, it's
	///    represented exactly as the 1024-th [PagePointer] of the pointer array
	pub(crate) fn setup_directory_backdoor(&mut self) {
		let self_addr = &raw const *self;
		let flags = PageEntryFlags::new().with_is_present(true).with_is_writable(true);

		self.backdoor.set(self_addr as u32, flags);
	}

	/// Creates a reference to the 'original' [PageDirectory]
	///
	/// When paging is turned on, we can't use self.tables[i] (address_of(self) + offset)
	/// from a normal [PageDirectory], as CPU will treat that address as a virtual address,
	/// thus mapping it to a completely different physical address.
	///
	/// To do this, we must use the 0xFFFFF000 virtual address,
	/// that would map to the 'original' [PageDirectory]'s physical address by doing the following:
	///  - First 10 bits: 1023: goes to the physical address pointed by the last [PagePointer] of
	///    the [PageDirectory], which is the [PageDirectory] itself.
	///  - Middle 10 bits: 1023: again, goes to the [PageDirectory] physical address.
	///  - Last 12 bits: 0: stays on the first byte of the [PageDirectory] physical address.
	///
	/// We then simply take size_of([PageDirectory]) (1024 * size_of([PagePointer])) from this
	/// address.
	///
	/// # Safety
	///  - Paging must be turned on
	///  - [PageDirectory::setup_directory_backdoor] must have been called
	const unsafe fn backdoor_directory() -> &'static mut PageDirectory {
		unsafe { &mut *(RECURSIVE_PAGE_DIRECTORY_ADDR as *mut PageDirectory) }
	}

	/// Creates a reference to a [PageTable] using a backdoor.
	///
	/// When paging is turned on, we cannot access a [PageTable] using the physical address
	/// stored in the [PageDirectory], as the CPU would treat it as a virtual address and crash.
	///
	/// To solve this, we use a backdoor starting at virtual address `0xFFC00000`:
	///
	/// When we access `0xFFC00000 + (index * 4096)`, the CPU maps it to the right [PageTable]
	/// physical address by doing the following:
	///  - First 10 bits: 1023: goes to the physical address pointed by the last [PagePointer] of
	///    the [PageDirectory], which is the [PageDirectory] itself.
	///  - Middle 10 bits: `index * 4096`: goes to the physical address pointed by the `index`-th
	///    [PagePointer] of the [PageDirectory], which points to the `index`-th [PageTable].
	///  - Last 12 bits: 0: stays on the first byte of that [PageTable].
	///
	/// # Safety
	///  - Paging must be turned on.
	///  - [PageDirectory::setup_directory_backdoor] must have been called
	///  - The `index`-th [PagePointer] in [PageDirectory] must be allocated and marked as present
	const unsafe fn get_page_table(&mut self, index: usize) -> &'static mut PageTable {
		let table_address = PAGE_TABLES_ADDRESS + (index * 4096);
		unsafe { &mut *(table_address as *mut PageTable) }
	}
}

impl Index<usize> for PageDirectory {
	type Output = PagePointer;

	fn index(&self, index: usize) -> &Self::Output {
		&self.table_pointers[index]
	}
}

impl IndexMut<usize> for PageDirectory {
	fn index_mut(&mut self, index: usize) -> &mut Self::Output {
		&mut self.table_pointers[index]
	}
}

#[repr(C, align(4096))]
pub struct PageTable {
	pub physical_page_pointers: [PagePointer; 1024],
}

impl PageTable {
	pub fn zeroed() -> Self {
		Self {
			physical_page_pointers: [PagePointer::zeroed(); 1024],
		}
	}

	/// Returns `true` when no entry in this page table is marked present.
	pub fn is_empty(&self) -> bool {
		self.physical_page_pointers.iter().all(|entry| !entry.flags().is_present())
	}
}

impl Index<usize> for PageTable {
	type Output = PagePointer;

	fn index(&self, index: usize) -> &Self::Output {
		&self.physical_page_pointers[index]
	}
}

impl IndexMut<usize> for PageTable {
	fn index_mut(&mut self, index: usize) -> &mut Self::Output {
		&mut self.physical_page_pointers[index]
	}
}

/// Contains a pointer and some flags.
///
/// The pointer can point to diferrent things:
///  - When used in [PageTable]: all the pointers points to a physical page frame
///  - When used in [PageDirectory]:
/// 	 - First 1023 pointers: points to a [PageTable]
/// 	 - The 1024th pointer: points to a [PageDirectory]
#[repr(transparent)]
#[derive(Clone, Copy)]
pub struct PagePointer(RawPageEntry);

impl PagePointer {
	pub const fn zeroed() -> Self {
		Self(RawPageEntry::new())
	}

	/// SAFETY: `physical_address` must be 4KB aligned (divisible by 4096),
	/// so its bottom 12 bits are 0 (we will keep only the last 20 bits)
	pub unsafe fn new(flags: PageEntryFlags, physical_address: u32) -> Self {
		// TODO: We might have to handle the error without panicking
		debug_assert!(physical_address & 0xfff == 0, "physical_address must be 4KB aligned");

		// modular_bitfield will apply address << 12 (to keep only the first 20 bits)
		// so we apply address >> 12 to move the significant bits (last 20) to the first 20 bits
		let b20_physical_address = page_frame_address_to_b20(physical_address);

		Self(RawPageEntry::new().with_flags(flags).with_physical_address(b20_physical_address))
	}

	pub fn set(&mut self, physical_address: u32, flags: PageEntryFlags) {
		let b20_address = page_frame_address_to_b20(physical_address);

		let new_page_entry =
			RawPageEntry::new().with_flags(flags).with_physical_address(b20_address);

		self.0 = new_page_entry;
	}

	pub fn clear(&mut self) {
		self.0 = RawPageEntry::new()
	}

	fn flags(&self) -> PageEntryFlags {
		self.0.flags()
	}

	fn physical_addr(&self) -> u32 {
		b20_to_page_frame_address(self.0.physical_address())
	}
}

#[bitfield(bits = 32)]
#[derive(Clone, Copy)]
pub struct RawPageEntry {
	flags: PageEntryFlags,

	/// last 20 bits of the physical address
	physical_address: B20,
}

/// Hardware flag bits in a 32-bit x86 page directory or page table entry.
#[bitfield(bits = 12)]
#[derive(Specifier, Debug, Clone, Copy)]
pub struct PageEntryFlags {
	/// Must be 1 for the [PagePointer] to be valid
	pub is_present: bool,

	/// 1 if page is writable (it's always readable)
	pub is_writable: bool,

	/// True if user (ring 3) can access
	pub is_user_space: bool,

	// some cache control flags
	// not used for now
	#[skip]
	reserved_1: B2,

	/// CPU sets this when page is read/written
	pub is_accessed: bool,

	/// CPU sets this when page is written to (page tables only).
	pub is_dirty: bool,

	/// For [PagePointer] on [PageDirectory] only.
	/// 0 for 4KiB, 1 for 4MiB
	pub is_4_mb_pages: bool,

	#[skip]
	reserved_2: B4,
}

/// Takes a page frame address (4KB aligned), and moves the significant bits (last 20 bits)
/// to the first 20 bits so B20 doesn't erase them
///
/// We're returning u32 because B20 setters take u32
pub const fn page_frame_address_to_b20(addr: u32) -> u32 {
	addr >> 12
}

/// Takes a B20 and modifies it so the 20 significant bits (moved to the first 20 bits
/// by [page_frame_address_to_b20]) move back to the last 20 bits
///
/// We're taking u32 because B20 getters return u32
pub const fn b20_to_page_frame_address(b20: u32) -> u32 {
	b20 << 12
}
