//! Virtual address space layout and page access rights.

use crate::paging::pmm::FRAME_SIZE;

/// Start of the identity-mapped low memory region (BIOS, VGA, kernel image).
pub const IDENTITY_MAP_START: u32 = 0x0000_0000;

/// Exclusive end of the identity-mapped 4 MiB low memory region.
pub const IDENTITY_MAP_END: u32 = 0x0040_0000;

/// Start of the theoretical Ring 3 user virtual address space (4 MiB).
pub const USER_SPACE_START: u32 = IDENTITY_MAP_END;

/// Exclusive end of the Ring 3 user virtual address space (3 GiB).
pub const USER_SPACE_END: u32 = 0xc000_0000;

/// Start of the upper 1 GiB kernel virtual address space (3 GiB).
pub const KERNEL_SPACE_START: u32 = USER_SPACE_END;

/// Inclusive end of the 32-bit kernel virtual address space.
pub const KERNEL_SPACE_END: u32 = 0xffff_ffff;

/// Start of the kernel virtual heap region.
pub const KERNEL_HEAP_START: usize = 0xd000_0000;

/// Exclusive upper bound of the kernel virtual heap region (64 MiB).
pub const KERNEL_HEAP_MAX_END: usize = 0xd400_0000;

/// Virtual base address of the recursive page table window (directory entry 1023).
pub const RECURSIVE_PAGE_TABLES_ADDR: u32 = 0xffc0_0000;

/// Virtual address of the recursively mapped page directory itself.
pub const RECURSIVE_PAGE_DIRECTORY_ADDR: u32 = 0xffff_f000;

/// Privilege domain of a virtual address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemorySpace {
	/// Ring 0 kernel address space (identity-mapped low memory or `>= 0xc000_0000`).
	Kernel,
	/// Ring 3 user address space (`0x0040_0000..0xc000_0000`).
	User,
}

/// Access permissions applied when mapping or updating a virtual page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryRights {
	/// Allows writes to the page when `true`; read-only otherwise.
	pub writable: bool,
	/// Allows Ring 3 access when `true`; restricted to Ring 0 otherwise.
	pub user_accessible: bool,
}

impl MemoryRights {
	/// Creates a read-only kernel-space mapping policy.
	pub const fn kernel_ro() -> Self {
		Self {
			writable: false,
			user_accessible: false,
		}
	}

	/// Creates a read-write kernel-space mapping policy.
	pub const fn kernel_rw() -> Self {
		Self {
			writable: true,
			user_accessible: false,
		}
	}

	/// Creates a read-only user-space mapping policy.
	pub const fn user_ro() -> Self {
		Self {
			writable: false,
			user_accessible: true,
		}
	}

	/// Creates a read-write user-space mapping policy.
	pub const fn user_rw() -> Self {
		Self {
			writable: true,
			user_accessible: true,
		}
	}

	/// Returns the privilege domain associated with these rights.
	pub const fn space(self) -> MemorySpace {
		if self.user_accessible { MemorySpace::User } else { MemorySpace::Kernel }
	}
}

/// Returns `true` if `vaddr` lies within the Ring 3 user address range.
pub const fn is_user_address(vaddr: u32) -> bool {
	vaddr >= USER_SPACE_START && vaddr < USER_SPACE_END
}

/// Returns `true` if `vaddr` belongs to kernel space (identity map or upper 1 GiB).
pub const fn is_kernel_address(vaddr: u32) -> bool {
	!is_user_address(vaddr)
}

/// Returns `true` if `vaddr` falls inside the recursive page-table mapping window.
pub const fn is_recursive_address(vaddr: u32) -> bool {
	vaddr >= RECURSIVE_PAGE_TABLES_ADDR
}

/// Classifies `vaddr` into its [MemorySpace].
pub const fn memory_space_of(vaddr: u32) -> MemorySpace {
	if is_user_address(vaddr) { MemorySpace::User } else { MemorySpace::Kernel }
}

/// Returns `true` if `addr` is aligned to a 4 KiB page boundary.
pub const fn is_page_aligned(addr: u32) -> bool {
	(addr as usize).is_multiple_of(FRAME_SIZE)
}

/// Aligns `addr` down to the nearest 4 KiB page boundary.
pub const fn align_page_down(addr: u32) -> u32 {
	addr & !(FRAME_SIZE as u32 - 1)
}

/// Aligns `addr` up to the nearest 4 KiB page boundary, returning `None` on overflow.
pub const fn align_page_up(addr: u32) -> Option<u32> {
	let mask = FRAME_SIZE as u32 - 1;
	match addr.checked_add(mask) {
		Some(v) => Some(v & !mask),
		None => None,
	}
}
