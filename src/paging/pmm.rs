use crate::shared::IrqMutex;

pub static PHYSICAL_ALLOCATOR: IrqMutex<FrameAllocator> =
	IrqMutex::new(FrameAllocator::new_with_every_frame_reserved());

pub(crate) const FRAME_SIZE: usize = 4096;
pub(crate) const TOTAL_FRAMES: usize = 1_048_576; // 4GB / 4096
const BITMAP_LENGTH: usize = TOTAL_FRAMES / 32; // 32,768 u32 blocks

/// Summary of usable, allocated, and free 4 KiB physical page frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhysicalMemoryStats {
	/// Total usable 4 KiB frames reported by the bootloader memory map.
	pub usable_frames: usize,
	/// Currently allocated or reserved frames within usable RAM.
	pub used_frames: usize,
	/// Currently free 4 KiB frames available for allocation.
	pub free_frames: usize,
	/// Size in bytes of a single physical frame.
	pub frame_size: usize,
}

impl PhysicalMemoryStats {
	/// Total usable physical memory in bytes.
	pub const fn usable_bytes(self) -> usize {
		self.usable_frames * self.frame_size
	}

	/// Allocated physical memory in bytes.
	pub const fn used_bytes(self) -> usize {
		self.used_frames * self.frame_size
	}

	/// Free physical memory in bytes.
	pub const fn free_bytes(self) -> usize {
		self.free_frames * self.frame_size
	}
}

/// Returns a snapshot of physical frame usage from [PHYSICAL_ALLOCATOR].
pub fn physical_memory_stats() -> PhysicalMemoryStats {
	PHYSICAL_ALLOCATOR.lock().stats()
}

/// Allocates a single raw 4 KiB physical page frame.
///
/// Returns `None` if physical memory is exhausted.
///
/// Note: locks [PHYSICAL_ALLOCATOR]; do not call while already holding the lock.
pub fn alloc_frame() -> Option<u32> {
	PHYSICAL_ALLOCATOR.lock().allocate_physical_frame()
}

/// Frees a single raw 4 KiB physical page frame previously returned by [alloc_frame].
///
/// Note: locks [PHYSICAL_ALLOCATOR]; do not call while already holding the lock.
pub fn free_frame(physical_address: u32) {
	PHYSICAL_ALLOCATOR.lock().deallocate_physical_frame(physical_address);
}

pub struct FrameAllocator {
	/// 0 = free, 1 = used.
	bitmap: [u32; BITMAP_LENGTH],
	usable_frames: usize,
}

impl FrameAllocator {
	/// Creates a [FrameAllocator] with every frame marked as used
	pub const fn new_with_every_frame_reserved() -> Self {
		// u32::MAX is 0xFFFFFFFF (every bits set to 1)
		Self {
			bitmap: [u32::MAX; BITMAP_LENGTH],
			usable_frames: 0,
		}
	}

	/// Records the total number of usable frames discovered from the bootloader memory map.
	pub(crate) fn record_usable_frames(&mut self) {
		self.usable_frames = self.count_free_frames();
	}

	/// Returns current physical frame usage statistics.
	pub fn stats(&self) -> PhysicalMemoryStats {
		let free_frames = self.count_free_frames();
		let used_frames = self.usable_frames.saturating_sub(free_frames);

		PhysicalMemoryStats {
			usable_frames: self.usable_frames,
			used_frames,
			free_frames,
			frame_size: FRAME_SIZE,
		}
	}

	/// Allocates a 4096 bytes frame
	///
	/// Returns None if there is no free memory available
	pub fn allocate_physical_frame(&mut self) -> Option<u32> {
		// find the first 32-bit block that isn't completely full of 1s
		for (index, &block) in self.bitmap.iter().enumerate() {
			if block != u32::MAX {
				// trick to find the index of the first '0' bit
				let bit_index = (!block).trailing_zeros();

				let frame_number = (index as u32 * 32) + bit_index;

				self.set_frame_used(frame_number);

				let physical_address = frame_number * FRAME_SIZE as u32;
				return Some(physical_address);
			}
		}

		None
	}

	/// Allocates `frame_count` contiguous 4 KiB physical frames and returns the base address.
	pub fn allocate_contiguous_frames(&mut self, frame_count: usize) -> Option<u32> {
		if frame_count == 0 || frame_count > TOTAL_FRAMES {
			return None;
		}
		if frame_count == 1 {
			return self.allocate_physical_frame();
		}

		let mut run_start: usize = 0;
		let mut run_len: usize = 0;

		for (word_idx, &word) in self.bitmap.iter().enumerate() {
			if word == u32::MAX {
				run_len = 0;
				continue;
			}

			if word == 0 {
				if run_len == 0 {
					run_start = word_idx * 32;
				}
				run_len += 32;
				if run_len >= frame_count {
					for frame in run_start..(run_start + frame_count) {
						self.set_frame_used(frame as u32);
					}
					return Some((run_start * FRAME_SIZE) as u32);
				}
				continue;
			}

			for bit in 0..32 {
				let frame = word_idx * 32 + bit;
				if (word & (1 << bit)) == 0 {
					if run_len == 0 {
						run_start = frame;
					}
					run_len += 1;
					if run_len == frame_count {
						for f in run_start..(run_start + frame_count) {
							self.set_frame_used(f as u32);
						}
						return Some((run_start * FRAME_SIZE) as u32);
					}
				} else {
					run_len = 0;
				}
			}
		}

		None
	}

	/// Deallocates a frame
	///
	/// `physical_address` should be the first address of a frame
	pub fn deallocate_physical_frame(&mut self, physical_address: u32) {
		let frame_number = physical_address / FRAME_SIZE as u32;
		self.set_frame_free(frame_number);
	}

	/// Deallocates `frame_count` contiguous frames starting at `physical_address`.
	pub fn deallocate_contiguous_frames(&mut self, physical_address: u32, frame_count: usize) {
		let start_frame = physical_address / FRAME_SIZE as u32;
		for offset in 0..frame_count as u32 {
			self.set_frame_free(start_frame + offset);
		}
	}

	/// Calls [FrameAllocator::set_frame_used] as many times as needed on a region in memory
	pub fn reserve_region(&mut self, start_address: u32, end_address: u32) {
		// We round DOWN the start, and round UP the end to ensure we only reserve safe frames
		// e.g. if we receive 3000 and 10000, we reserve 0-12288 instead of 4096-8192
		let start_frame = start_address / FRAME_SIZE as u32;
		let end_frame = end_address.div_ceil(FRAME_SIZE as u32);

		for frame in start_frame..end_frame {
			self.set_frame_used(frame);
		}
	}

	/// Calls [FrameAllocator::set_frame_free] as many times as needed on a region in memory
	pub fn free_region(&mut self, start_address: u32, end_address: u32) {
		// We round UP the start, and round DOWN the end to ensure we only free safe frames
		// e.g. if we receive 3000 and 10000, we only free 4096-8192 instead of 0-12288
		let start_frame = start_address.div_ceil(FRAME_SIZE as u32);
		let end_frame = end_address / FRAME_SIZE as u32;

		for frame in start_frame..end_frame {
			self.set_frame_free(frame);
		}
	}

	/// Returns `true` if `frame_number` is currently marked as used or out of bounds.
	pub fn is_frame_used(&self, frame_number: u32) -> bool {
		let index = (frame_number / 32) as usize;
		if index >= BITMAP_LENGTH {
			return true;
		}
		let bit = frame_number % 32;
		(self.bitmap[index] & (1 << bit)) != 0
	}

	pub fn set_frame_used(&mut self, frame_number: u32) {
		let index = frame_number / 32;
		let bit = frame_number % 32;

		// Bitwise OR assigns 1 to the exact bit without changing the rest
		self.bitmap[index as usize] |= 1 << bit;
	}

	pub fn set_frame_free(&mut self, frame_number: u32) {
		let index = frame_number / 32;
		let bit = frame_number % 32;

		// Bitwise AND NOT assigns 0 to the exact bit without changing the rest
		self.bitmap[index as usize] &= !(1 << bit);
	}

	fn count_free_frames(&self) -> usize {
		self.bitmap.iter().map(|&word| (!word).count_ones() as usize).sum()
	}
}
