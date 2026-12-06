//! Persistent GPU scene graph ABI: dense per-instance GPU storage buffers (`InstanceSlot` and
//! `SlotBounds`), a generation-stamped free list, and a dirty-slot bitset with coalesced range
//! upload.
//!
//! Kill switch: `ROR_GPU_SCENE=0` disables persistent `GpuScene` patching and restores per-frame
//! `PreparedGeometry` layout and full-buffer upload.

use std::ops::Range;
use std::sync::OnceLock;

use bytemuck::{Pod, Zeroable};
use glam::Vec3;

use super::gpu::Gpu;

/// `ROR_GPU_SCENE=0` restores per-frame `PreparedGeometry` upload.
pub fn enabled() -> bool {
	static ENABLED: OnceLock<bool> = OnceLock::new();
	*ENABLED.get_or_init(|| std::env::var("ROR_GPU_SCENE").ok().as_deref().map(str::trim) != Some("0"))
}

// `InstanceSlot::material_mesh_flags[2]` bitflags for GPU culling and indirect draws.
pub const SLOT_ALIVE: u32 = 1 << 0;
pub const SLOT_TRANSPARENT: u32 = 1 << 1;
pub const SLOT_DOUBLE_SIDED: u32 = 1 << 2;
pub const SLOT_CASTS_SHADOW: u32 = 1 << 3;
pub const SLOT_CASTS_LIGHT_SHADOW: u32 = 1 << 4;
pub const SLOT_SHADOW_CUTOUT: u32 = 1 << 5;
pub const SLOT_DECAL: u32 = 1 << 6;
pub const SLOT_FORCEFIELD: u32 = 1 << 7;
pub const SLOT_WRITE_DEPTH: u32 = 1 << 8;
pub const SLOT_GLASS: u32 = 1 << 9;
pub const SLOT_HIGHLIGHT_ONLY: u32 = 1 << 10;
pub const SLOT_OCCLUDES: u32 = 1 << 11;
pub const SLOT_SKINNED: u32 = 1 << 12;

/// Fixed 96-byte GPU instance slot for persistent delta updates, GPU frustum/occlusion culling, and
/// indirect rendering.
///
/// Every field is 16-byte aligned (`vec4<f32>` / `vec4<u32>`) so the layout matches across Rust,
/// WGSL, SPIR-V and Metal with zero implicit padding.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct InstanceSlot {
	/// Row-major 3x4 world transform: rows 0, 1, 2 (`[m00, m01, m02, tx]`, ...).
	pub model_mat3x4: [[f32; 4]; 3],
	/// `[inv_scale_x, inv_scale_y, inv_scale_z, bound_radius]`.
	pub inv_scale_pad: [f32; 4],
	/// Linear RGB albedo and opacity `[r, g, b, alpha]`.
	pub color_alpha: [f32; 4],
	/// `[material_id, mesh_id, flags, instance_data_idx]`.
	pub material_mesh_flags: [u32; 4],
}

const _: () = assert!(std::mem::size_of::<InstanceSlot>() == 96);

/// Fixed 32-byte world-space AABB and bounding sphere matching `culling::Bounds` for GPU culling.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct SlotBounds {
	/// World-space AABB center `(x, y, z)` and bounding sphere radius `w`.
	pub center_radius: [f32; 4],
	/// World-space AABB half-extent `(ex, ey, ez)` and padding `0.0`.
	pub extent_pad: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<SlotBounds>() == 32);

/// Generation-stamped handle to a slot in [`GpuScene`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SlotHandle {
	pub index: u32,
	pub generation: u32,
}

impl SlotBounds {
	#[inline]
	pub fn from_center_extent(center: Vec3, extent: Vec3) -> Self {
		Self {
			center_radius: [center.x, center.y, center.z, extent.length()],
			extent_pad: [extent.x, extent.y, extent.z, 0.0],
		}
	}
}

impl InstanceSlot {
	/// Builds a compact 96-byte [`InstanceSlot`] from a column-major 4x4 model matrix, linear RGBA
	/// color, material/mesh IDs, draw flags, instance-data index and bounding sphere radius.
	pub fn from_model_color(model: [[f32; 4]; 4], color: [f32; 4], material_id: u32, mesh_id: u32, flags: u32, instance_data_idx: u32, bound_radius: f32) -> Self {
		let model_mat3x4 = [
			[model[0][0], model[1][0], model[2][0], model[3][0]],
			[model[0][1], model[1][1], model[2][1], model[3][1]],
			[model[0][2], model[1][2], model[2][2], model[3][2]],
		];
		let inv_len = |col: [f32; 4]| {
			let len_sq = col[0] * col[0] + col[1] * col[1] + col[2] * col[2];
			if len_sq > 1e-12 { len_sq.sqrt().recip() } else { 0.0 }
		};
		Self {
			model_mat3x4,
			inv_scale_pad: [inv_len(model[0]), inv_len(model[1]), inv_len(model[2]), bound_radius],
			color_alpha: color,
			material_mesh_flags: [material_id, mesh_id, flags | SLOT_ALIVE, instance_data_idx],
		}
	}
}

/// Dense bitset tracking dirty GPU slots and coalescing them into contiguous upload ranges.
#[derive(Clone, Debug, Default)]
pub struct DirtyBitset {
	words: Vec<u64>,
	any: bool,
}

impl DirtyBitset {
	pub fn is_empty(&self) -> bool {
		!self.any
	}

	pub fn clear(&mut self) {
		if self.any {
			self.words.fill(0);
			self.any = false;
		}
	}

	pub fn resize(&mut self, bits: usize) {
		let needed = bits.div_ceil(64);
		if needed > self.words.len() {
			self.words.resize(needed, 0);
		} else if needed < self.words.len() {
			self.words.truncate(needed);
		}
		if let Some(last) = self.words.last_mut() {
			let rem = bits & 63;
			if rem != 0 {
				*last &= (1u64 << rem) - 1;
			}
		}
		self.any = self.words.iter().any(|&w| w != 0);
	}

	#[inline]
	pub fn mark(&mut self, index: usize) {
		let word = index >> 6;
		if word >= self.words.len() {
			self.words.resize(word + 1, 0);
		}
		self.words[word] |= 1u64 << (index & 63);
		self.any = true;
	}

	pub fn mark_range(&mut self, range: Range<usize>) {
		if range.is_empty() {
			return;
		}
		let last_word = (range.end - 1) >> 6;
		if last_word >= self.words.len() {
			self.words.resize(last_word + 1, 0);
		}
		let start_word = range.start >> 6;
		let start_bit = range.start & 63;
		let end_bit = range.end & 63;
		if start_word == last_word {
			let hi_mask = if end_bit == 0 { u64::MAX } else { (1u64 << end_bit) - 1 };
			self.words[start_word] |= hi_mask & (u64::MAX << start_bit);
		} else {
			self.words[start_word] |= u64::MAX << start_bit;
			for word in &mut self.words[(start_word + 1)..last_word] {
				*word = u64::MAX;
			}
			self.words[last_word] |= if end_bit == 0 { u64::MAX } else { (1u64 << end_bit) - 1 };
		}
		self.any = true;
	}

	/// Emits contiguous dirty index ranges within `0..len`, merging ranges separated by at most
	/// `max_gap` clean slots to minimize `queue.write_buffer` overhead.
	pub fn coalesced_ranges(&self, len: usize, max_gap: usize, out: &mut Vec<Range<usize>>) {
		out.clear();
		if !self.any || len == 0 {
			return;
		}
		let max_word = len.div_ceil(64).min(self.words.len());
		for (w_idx, &word_raw) in self.words.iter().enumerate().take(max_word) {
			let mut word = word_raw;
			if word == 0 {
				continue;
			}
			let base = w_idx << 6;
			while word != 0 {
				let tz = word.trailing_zeros() as usize;
				let start = base + tz;
				if start >= len {
					return;
				}
				let shifted = word >> tz;
				let run = shifted.trailing_ones() as usize;
				let end = (start + run).min(len);
				if let Some(prev) = out.last_mut()
					&& start <= prev.end.saturating_add(max_gap)
				{
					prev.end = end;
				} else {
					out.push(start..end);
				}
				if tz + run >= 64 {
					break;
				}
				word &= !(((1u64 << run) - 1) << tz);
			}
		}
	}
}

/// Persistent GPU scene storage buffers and dirty-slot tracker owned by a live `ClipKept`.
#[derive(Default)]
pub struct GpuScene {
	/// Compact 96-byte slots for GPU culling and indirect draw dispatch.
	pub slots: Vec<InstanceSlot>,
	/// World-space AABB and bounding sphere per slot.
	pub bounds: Vec<SlotBounds>,
	/// Generation counter per slot for free-list reuse.
	generations: Vec<u32>,
	free: Vec<u32>,
	/// Dirty bits for `slots` / `bounds`.
	pub dirty_slots: DirtyBitset,
	/// Dirty bits for full `InstanceData` buffer.
	pub dirty_instances: DirtyBitset,
	/// Persistent GPU buffer holding [`InstanceSlot`] array (`STORAGE | COPY_DST`).
	slots_buffer: Option<wgpu::Buffer>,
	slots_capacity: usize,
	/// Persistent GPU buffer holding [`SlotBounds`] array (`STORAGE | COPY_DST`).
	bounds_buffer: Option<wgpu::Buffer>,
	bounds_capacity: usize,
	/// Reusable scratch buffer for coalesced dirty ranges.
	ranges_scratch: Vec<Range<usize>>,
}

/// Maximum clean gap (in slots) coalesced into one `queue.write_buffer` call.
const COALESCE_GAP_SLOTS: usize = 8;

impl GpuScene {
	pub fn new() -> Self {
		Self::default()
	}

	/// Number of allocated slots currently tracked.
	pub fn slot_count(&self) -> u32 {
		self.slots.len() as u32
	}

	/// Allocates a new slot handle (reusing a freed index with bumped generation if available).
	pub fn alloc_slot(&mut self) -> SlotHandle {
		if let Some(index) = self.free.pop() {
			let generation = self.generations[index as usize];
			SlotHandle { index, generation }
		} else {
			let index = self.slots.len() as u32;
			self.slots.push(InstanceSlot::zeroed());
			self.bounds.push(SlotBounds::zeroed());
			self.generations.push(1);
			SlotHandle { index, generation: 1 }
		}
	}

	/// Frees a slot handle, clearing its `SLOT_ALIVE` flag and pushing it to the free list.
	pub fn free_slot(&mut self, handle: SlotHandle) {
		let idx = handle.index as usize;
		if idx < self.slots.len() && self.generations[idx] == handle.generation {
			self.slots[idx].material_mesh_flags[2] = 0;
			self.bounds[idx] = SlotBounds::zeroed();
			self.dirty_slots.mark(idx);
			self.generations[idx] = self.generations[idx].wrapping_add(1).max(1);
			self.free.push(handle.index);
		}
	}

	/// Writes an [`InstanceSlot`] and [`SlotBounds`] at `index` and marks the slot dirty.
	pub fn write_slot(&mut self, index: usize, slot: InstanceSlot, bounds: SlotBounds) {
		if index >= self.slots.len() {
			self.slots.resize(index + 1, InstanceSlot::zeroed());
			self.bounds.resize(index + 1, SlotBounds::zeroed());
			self.generations.resize(index + 1, 1);
		}
		self.slots[index] = slot;
		self.bounds[index] = bounds;
		self.dirty_slots.mark(index);
	}

	/// Truncates slots past `len` and clears any stale free-list entries above `len`.
	pub fn truncate_slots(&mut self, len: usize) {
		if len < self.slots.len() {
			self.slots.truncate(len);
			self.bounds.truncate(len);
			self.generations.truncate(len);
			self.free.retain(|&idx| (idx as usize) < len);
			self.dirty_slots.resize(len);
		}
	}

	/// Ensures the persistent compact [`InstanceSlot`] and [`SlotBounds`] GPU buffers are up to
	/// date, uploading only coalesced dirty ranges.
	pub fn sync_slots(&mut self, gpu: &Gpu) -> (wgpu::Buffer, wgpu::Buffer) {
		let count = self.slots.len().max(1);
		let slot_stride = std::mem::size_of::<InstanceSlot>() as u64;
		let bound_stride = std::mem::size_of::<SlotBounds>() as u64;
		let reallocated = self.slots_buffer.is_none() || count > self.slots_capacity || count > self.bounds_capacity;
		if reallocated {
			let cap = count.next_power_of_two().max(256);
			self.slots_buffer = Some(gpu.device.create_buffer(&wgpu::BufferDescriptor {
				label: Some("gpu_scene slots"),
				size: cap as u64 * slot_stride,
				usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
				mapped_at_creation: false,
			}));
			self.bounds_buffer = Some(gpu.device.create_buffer(&wgpu::BufferDescriptor {
				label: Some("gpu_scene bounds"),
				size: cap as u64 * bound_stride,
				usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
				mapped_at_creation: false,
			}));
			self.slots_capacity = cap;
			self.bounds_capacity = cap;
		}
		let slots_buf = self.slots_buffer.as_ref().expect("allocated above");
		let bounds_buf = self.bounds_buffer.as_ref().expect("allocated above");
		if !self.slots.is_empty() {
			if reallocated {
				gpu.queue.write_buffer(slots_buf, 0, bytemuck::cast_slice(&self.slots));
				gpu.queue.write_buffer(bounds_buf, 0, bytemuck::cast_slice(&self.bounds));
			} else if !self.dirty_slots.is_empty() {
				self.dirty_slots.coalesced_ranges(self.slots.len(), COALESCE_GAP_SLOTS, &mut self.ranges_scratch);
				for range in &self.ranges_scratch {
					gpu.queue.write_buffer(slots_buf, range.start as u64 * slot_stride, bytemuck::cast_slice(&self.slots[range.clone()]));
					gpu.queue.write_buffer(bounds_buf, range.start as u64 * bound_stride, bytemuck::cast_slice(&self.bounds[range.clone()]));
				}
			}
		}
		self.dirty_slots.clear();
		(slots_buf.clone(), bounds_buf.clone())
	}

	/// Current persistent `InstanceSlot` GPU buffer (if synced).
	pub fn slots_buffer(&self) -> Option<&wgpu::Buffer> {
		self.slots_buffer.as_ref()
	}

	/// Current persistent `SlotBounds` GPU buffer (if synced).
	pub fn bounds_buffer(&self) -> Option<&wgpu::Buffer> {
		self.bounds_buffer.as_ref()
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use glam::{Affine3A, Mat4};

	#[test]
	fn instance_slot_and_bounds_abi_layout() {
		assert_eq!(std::mem::size_of::<InstanceSlot>(), 96);
		assert_eq!(std::mem::size_of::<SlotBounds>(), 32);
		let world = Affine3A::from_scale_rotation_translation(Vec3::new(2.0, 4.0, 8.0), glam::Quat::IDENTITY, Vec3::new(10.0, -5.0, 3.0));
		let model = Mat4::from(world).to_cols_array_2d();
		let color = [0.25, 0.5, 0.75, 1.0];
		let slot = InstanceSlot::from_model_color(model, color, 7, 42, SLOT_CASTS_SHADOW, 12, 5.5);
		assert_eq!(slot.model_mat3x4[0], [2.0, 0.0, 0.0, 10.0]);
		assert_eq!(slot.model_mat3x4[1], [0.0, 4.0, 0.0, -5.0]);
		assert_eq!(slot.model_mat3x4[2], [0.0, 0.0, 8.0, 3.0]);
		assert_eq!(slot.inv_scale_pad, [0.5, 0.25, 0.125, 5.5]);
		assert_eq!(slot.color_alpha, [0.25, 0.5, 0.75, 1.0]);
		assert_eq!(slot.material_mesh_flags, [7, 42, SLOT_CASTS_SHADOW | SLOT_ALIVE, 12]);
	}

	#[test]
	fn dirty_bitset_coalesces_nearby_ranges_and_splits_wide_gaps() {
		let mut bits = DirtyBitset::default();
		bits.mark(2);
		bits.mark(5);
		bits.mark(63);
		bits.mark(64);
		bits.mark(100);
		let mut ranges = Vec::new();
		bits.coalesced_ranges(200, 4, &mut ranges);
		assert_eq!(ranges, vec![2..6, 63..65, 100..101]);
		bits.clear();
		assert!(bits.is_empty());
		bits.mark_range(60..130);
		bits.coalesced_ranges(120, 0, &mut ranges);
		assert_eq!(ranges, vec![60..120]);
	}

	#[test]
	fn slot_allocator_reuses_freed_slots_with_bumped_generation() {
		let mut scene = GpuScene::new();
		let a = scene.alloc_slot();
		let b = scene.alloc_slot();
		assert_eq!((a.index, a.generation), (0, 1));
		assert_eq!((b.index, b.generation), (1, 1));
		scene.free_slot(a);
		scene.free_slot(a);
		let c = scene.alloc_slot();
		assert_eq!(c.index, 0);
		assert_eq!(c.generation, 2);
		assert_eq!(scene.slot_count(), 2);
	}
}
