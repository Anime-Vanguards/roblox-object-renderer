//! Persistent GPU scene graph: dense per-instance GPU storage buffers (`InstanceSlot`, `SlotBounds`,
//! and full `InstanceData`), a generation-stamped free list, dirty-slot bitset with coalesced range
//! upload, and an incremental 128x64x128 cluster-box spatial index matching `culling::cluster_boxes`
//! bit-for-bit.
//!
//! Kill switch: `R_OBJECT_GPU_SCENE=0` disables persistent `GpuScene` patching and restores per-frame
//! `PreparedGeometry` layout and full-buffer upload.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::OnceLock;

use bytemuck::{Pod, Zeroable};
use glam::{IVec3, Mat4, Vec3};

use super::culling::CLUSTER_CELL;
use super::gpu::Gpu;
use super::{DrawItem, InstanceData};

/// `R_OBJECT_GPU_SCENE=0` restores per-frame `PreparedGeometry` upload.
pub fn enabled() -> bool {
	static ENABLED: OnceLock<bool> = OnceLock::new();
	*ENABLED.get_or_init(|| std::env::var("R_OBJECT_GPU_SCENE").ok().as_deref().map(str::trim) != Some("0"))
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

	/// Builds a compact 96-byte [`InstanceSlot`] from a full [`InstanceData`] and draw flags.
	pub(super) fn from_instance(data: &InstanceData, material_id: u32, mesh_id: u32, flags: u32, instance_data_idx: u32, bound_radius: f32) -> Self {
		Self::from_model_color(data.model, data.color, material_id, mesh_id, flags, instance_data_idx, bound_radius)
	}
}

/// Draw flags packed into [`InstanceSlot::material_mesh_flags`]`[2]`.
pub(super) fn draw_flags(item: &DrawItem, skinned: bool) -> u32 {
	let mut flags = SLOT_ALIVE;
	if item.transparent {
		flags |= SLOT_TRANSPARENT;
	}
	if item.double_sided {
		flags |= SLOT_DOUBLE_SIDED;
	}
	if item.casts_shadow {
		flags |= SLOT_CASTS_SHADOW;
	}
	if item.casts_light_shadow {
		flags |= SLOT_CASTS_LIGHT_SHADOW;
	}
	if item.shadow_cutout {
		flags |= SLOT_SHADOW_CUTOUT;
	}
	if item.decal {
		flags |= SLOT_DECAL;
	}
	if item.forcefield {
		flags |= SLOT_FORCEFIELD;
	}
	if item.write_depth {
		flags |= SLOT_WRITE_DEPTH;
	}
	if item.glass {
		flags |= SLOT_GLASS;
	}
	if item.highlight_only {
		flags |= SLOT_HIGHLIGHT_ONLY;
	}
	if item.occludes {
		flags |= SLOT_OCCLUDES;
	}
	if skinned {
		flags |= SLOT_SKINNED;
	}
	flags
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

/// Fallback world-spanning box when an instance's inverse is non-finite (matches `culling::cluster_boxes`).
const WORLD_BOX: (Vec3, Vec3) = (Vec3::splat(-1e30), Vec3::splat(1e30));

#[derive(Clone, Copy)]
struct ClusterEntry {
	cell: Option<IVec3>,
	low: Vec3,
	high: Vec3,
}

#[derive(Default)]
struct ClusterCell {
	members: Vec<u32>,
	low: Vec3,
	high: Vec3,
}

#[inline]
fn vec3_bits(v: Vec3) -> [u32; 3] {
	[v.x.to_bits(), v.y.to_bits(), v.z.to_bits()]
}

#[inline]
fn strictly_inside(entry: ClusterEntry, low: Vec3, high: Vec3) -> bool {
	entry.low.x > low.x && entry.low.y > low.y && entry.low.z > low.z && entry.high.x < high.x && entry.high.y < high.y && entry.high.z < high.z
}

#[inline]
fn within(entry: ClusterEntry, low: Vec3, high: Vec3) -> bool {
	entry.low.x >= low.x && entry.low.y >= low.y && entry.low.z >= low.z && entry.high.x <= high.x && entry.high.y <= high.y && entry.high.z <= high.z
}

/// Incremental 128x64x128 spatial cluster grid producing bit-identical `cluster_low`/`cluster_high`
/// values to `culling::cluster_boxes`, updating only cells touched by dirty instances.
#[derive(Default)]
pub struct ClusterGrid {
	entries: Vec<ClusterEntry>,
	cells: HashMap<IVec3, ClusterCell, foldhash::fast::RandomState>,
}

impl ClusterGrid {
	/// Computes `(cell, low, high)` for one `InstanceData` using the exact formula of `culling::cluster_boxes`.
	#[inline]
	fn box_of(instance: &InstanceData) -> ClusterEntry {
		let projection = Mat4::from_cols_array_2d(&instance.part_inverse).inverse();
		let center = projection.w_axis.truncate();
		let half = (projection.x_axis.truncate().abs() + projection.y_axis.truncate().abs() + projection.z_axis.truncate().abs()) * 0.5;
		let low = center - half;
		let high = center + half;
		if !center.is_finite() || !low.is_finite() || !high.is_finite() {
			return ClusterEntry { cell: None, low: WORLD_BOX.0, high: WORLD_BOX.1 };
		}
		let cell = (center / CLUSTER_CELL).floor().as_ivec3();
		ClusterEntry { cell: Some(cell), low, high }
	}

	/// Rebuilds the entire grid from `instances` and writes `cluster_low`/`cluster_high` into every instance.
	pub(super) fn rebuild(&mut self, instances: &mut [InstanceData]) {
		self.entries.clear();
		self.entries.reserve(instances.len());
		self.cells.clear();
		for (index, instance) in instances.iter().enumerate() {
			let entry = Self::box_of(instance);
			self.entries.push(entry);
			if let Some(cell) = entry.cell {
				self.cells
					.entry(cell)
					.and_modify(|bucket| {
						bucket.members.push(index as u32);
						bucket.low = bucket.low.min(entry.low);
						bucket.high = bucket.high.max(entry.high);
					})
					.or_insert_with(|| ClusterCell { members: vec![index as u32], low: entry.low, high: entry.high });
			}
		}
		for (instance, entry) in instances.iter_mut().zip(&self.entries) {
			let (low, high) = entry.cell.map_or(WORLD_BOX, |cell| {
				let bucket = &self.cells[&cell];
				(bucket.low, bucket.high)
			});
			instance.cluster_low = [low.x, low.y, low.z, 0.0];
			instance.cluster_high = [high.x, high.y, high.z, 0.0];
		}
	}

	/// Incrementally updates only `dirty` instance indices, updating `cluster_low`/`cluster_high`
	/// on affected instances and marking any extra cell peers whose cluster box changed in
	/// `dirty_bits`. Order-independent and bit-for-bit identical to `culling::cluster_boxes`.
	pub(super) fn update_dirty(&mut self, instances: &mut [InstanceData], dirty: &[usize], dirty_bits: &mut DirtyBitset) {
		if self.entries.len() != instances.len() {
			self.rebuild(instances);
			dirty_bits.mark_range(0..instances.len());
			return;
		}
		if dirty.is_empty() {
			return;
		}
		let mut recompute: Vec<IVec3> = Vec::new();
		for &index in dirty {
			let old = self.entries[index];
			let new = Self::box_of(&instances[index]);
			self.entries[index] = new;
			if old.cell == new.cell {
				if let Some(cell) = new.cell {
					let bucket = &self.cells[&cell];
					if (vec3_bits(old.low) == vec3_bits(new.low) && vec3_bits(old.high) == vec3_bits(new.high))
						|| (strictly_inside(old, bucket.low, bucket.high) && within(new, bucket.low, bucket.high))
					{
						instances[index].cluster_low = [bucket.low.x, bucket.low.y, bucket.low.z, 0.0];
						instances[index].cluster_high = [bucket.high.x, bucket.high.y, bucket.high.z, 0.0];
					} else {
						recompute.push(cell);
					}
				} else {
					instances[index].cluster_low = [WORLD_BOX.0.x, WORLD_BOX.0.y, WORLD_BOX.0.z, 0.0];
					instances[index].cluster_high = [WORLD_BOX.1.x, WORLD_BOX.1.y, WORLD_BOX.1.z, 0.0];
				}
			} else {
				if let Some(old_cell) = old.cell
					&& let Some(bucket) = self.cells.get_mut(&old_cell)
				{
					if let Some(pos) = bucket.members.iter().position(|&m| m == index as u32) {
						bucket.members.swap_remove(pos);
					}
					if bucket.members.is_empty() {
						self.cells.remove(&old_cell);
					} else if !strictly_inside(old, bucket.low, bucket.high) {
						recompute.push(old_cell);
					}
				}
				if let Some(new_cell) = new.cell {
					match self.cells.get_mut(&new_cell) {
						Some(bucket) => {
							bucket.members.push(index as u32);
							if within(new, bucket.low, bucket.high) {
								instances[index].cluster_low = [bucket.low.x, bucket.low.y, bucket.low.z, 0.0];
								instances[index].cluster_high = [bucket.high.x, bucket.high.y, bucket.high.z, 0.0];
							} else {
								recompute.push(new_cell);
							}
						}
						None => {
							self.cells.insert(new_cell, ClusterCell { members: vec![index as u32], low: new.low, high: new.high });
							instances[index].cluster_low = [new.low.x, new.low.y, new.low.z, 0.0];
							instances[index].cluster_high = [new.high.x, new.high.y, new.high.z, 0.0];
						}
					}
				} else {
					instances[index].cluster_low = [WORLD_BOX.0.x, WORLD_BOX.0.y, WORLD_BOX.0.z, 0.0];
					instances[index].cluster_high = [WORLD_BOX.1.x, WORLD_BOX.1.y, WORLD_BOX.1.z, 0.0];
				}
			}
		}
		if recompute.is_empty() {
			return;
		}
		recompute.sort_unstable_by_key(|c| (c.x, c.y, c.z));
		recompute.dedup();
		for cell in recompute {
			let Some(bucket) = self.cells.get_mut(&cell) else { continue };
			let old_low = bucket.low;
			let old_high = bucket.high;
			let mut iter = bucket.members.iter();
			let Some(&first) = iter.next() else { continue };
			let mut low = self.entries[first as usize].low;
			let mut high = self.entries[first as usize].high;
			for &member in iter {
				let e = self.entries[member as usize];
				low = low.min(e.low);
				high = high.max(e.high);
			}
			bucket.low = low;
			bucket.high = high;
			let changed = vec3_bits(old_low) != vec3_bits(low) || vec3_bits(old_high) != vec3_bits(high);
			let low_arr = [low.x, low.y, low.z, 0.0];
			let high_arr = [high.x, high.y, high.z, 0.0];
			if changed {
				for &member in &bucket.members {
					let idx = member as usize;
					instances[idx].cluster_low = low_arr;
					instances[idx].cluster_high = high_arr;
					dirty_bits.mark(idx);
				}
			} else {
				for &index in dirty {
					if self.entries[index].cell == Some(cell) {
						instances[index].cluster_low = low_arr;
						instances[index].cluster_high = high_arr;
					}
				}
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
	/// Incremental 128x64x128 cluster-box spatial index.
	pub clusters: ClusterGrid,
	/// Persistent GPU buffer holding [`InstanceSlot`] array (`STORAGE | COPY_DST`).
	slots_buffer: Option<wgpu::Buffer>,
	slots_capacity: usize,
	/// Persistent GPU buffer holding [`SlotBounds`] array (`STORAGE | COPY_DST`).
	bounds_buffer: Option<wgpu::Buffer>,
	bounds_capacity: usize,
	/// Persistent GPU buffer holding full [`InstanceData`] array (`STORAGE | COPY_DST`).
	instance_buffer: Option<wgpu::Buffer>,
	instance_capacity: usize,
	/// Reusable scratch buffer for coalesced dirty ranges.
	ranges_scratch: Vec<Range<usize>>,
}

/// Maximum clean gap (in slots) coalesced into one `queue.write_buffer` call.
/// Each `InstanceData` is 384 bytes, so a gap of 8 slots caps wasted staging copy at ~3 KB per range
/// instead of merging scattered moving parts across the entire 1.4+ MB scene buffer.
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

	/// Ensures the persistent `InstanceData` GPU buffer holds `instances` (uploading only dirty
	/// ranges when capacity holds, or reallocating at 2x capacity on growth) and returns a cheap
	/// `wgpu::Buffer` handle clone for the frame bind group.
	pub(super) fn sync_instances(&mut self, gpu: &Gpu, instances: &[InstanceData]) -> wgpu::Buffer {
		let count = instances.len().max(1);
		let stride = std::mem::size_of::<InstanceData>() as u64;
		let reallocated = self.instance_buffer.is_none() || count > self.instance_capacity;
		if reallocated {
			let cap = count.next_power_of_two().max(256);
			let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
				label: Some("gpu_scene instances"),
				size: cap as u64 * stride,
				usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
				mapped_at_creation: false,
			});
			self.instance_buffer = Some(buffer);
			self.instance_capacity = cap;
		}
		let buffer = self.instance_buffer.as_ref().expect("allocated above");
		if instances.is_empty() {
			let zero = InstanceData::zeroed();
			gpu.queue.write_buffer(buffer, 0, bytemuck::bytes_of(&zero));
			self.dirty_instances.clear();
			return buffer.clone();
		}
		if reallocated {
			gpu.queue.write_buffer(buffer, 0, bytemuck::cast_slice(instances));
		} else if !self.dirty_instances.is_empty() {
			self.dirty_instances.coalesced_ranges(instances.len(), COALESCE_GAP_SLOTS, &mut self.ranges_scratch);
			for range in &self.ranges_scratch {
				let offset = range.start as u64 * stride;
				gpu.queue.write_buffer(buffer, offset, bytemuck::cast_slice(&instances[range.clone()]));
			}
		}
		self.dirty_instances.clear();
		buffer.clone()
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

	/// Current persistent `InstanceData` GPU buffer (if synced).
	pub fn instance_buffer(&self) -> Option<&wgpu::Buffer> {
		self.instance_buffer.as_ref()
	}
}

#[cfg(test)]
mod tests {
	use glam::Affine3A;

	use super::*;
	use crate::render::cluster_boxes;

	#[test]
	fn instance_slot_and_bounds_abi_layout() {
		assert_eq!(std::mem::size_of::<InstanceSlot>(), 96);
		assert_eq!(std::mem::size_of::<SlotBounds>(), 32);
		let mut data = InstanceData::zeroed();
		let world = Affine3A::from_scale_rotation_translation(Vec3::new(2.0, 4.0, 8.0), glam::Quat::IDENTITY, Vec3::new(10.0, -5.0, 3.0));
		data.model = Mat4::from(world).to_cols_array_2d();
		data.color = [0.25, 0.5, 0.75, 1.0];
		let slot = InstanceSlot::from_instance(&data, 7, 42, SLOT_CASTS_SHADOW, 12, 5.5);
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

	/// Differential fuzz: incremental `ClusterGrid::update_dirty` matches full `cluster_boxes`
	/// bit-for-bit across random interior moves, boundary moves, cell crossings, and non-finite inputs.
	#[test]
	fn cluster_grid_matches_full_cluster_boxes_bit_for_bit() {
		let make_inst = |pos: Vec3, size: Vec3| {
			let mut inst = InstanceData::zeroed();
			let proj = Affine3A::from_translation(pos) * Affine3A::from_scale(size);
			inst.part_inverse = Mat4::from(proj).inverse().to_cols_array_2d();
			inst
		};
		let mut rng = 0x1234_5678_9abc_def0u64;
		fn next_u64(rng: &mut u64) -> u64 {
			*rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
			*rng
		}
		fn rand_f32(rng: &mut u64, lo: f32, hi: f32) -> f32 {
			let u = ((next_u64(rng) >> 40) as f32) / ((1u32 << 24) as f32);
			lo + (hi - lo) * u
		}

		let n = 120usize;
		let mut instances: Vec<InstanceData> = (0..n)
			.map(|_| {
				make_inst(
					Vec3::new(rand_f32(&mut rng, -260.0, 260.0), rand_f32(&mut rng, -100.0, 100.0), rand_f32(&mut rng, -260.0, 260.0)),
					Vec3::new(rand_f32(&mut rng, 1.0, 20.0), rand_f32(&mut rng, 1.0, 20.0), rand_f32(&mut rng, 1.0, 20.0)),
				)
			})
			.collect();
		let mut grid = ClusterGrid::default();
		grid.rebuild(&mut instances);

		let assert_matches = |instances: &[InstanceData], step: usize| {
			let mut reference = instances.to_vec();
			for inst in &mut reference {
				inst.cluster_low = [0.0; 4];
				inst.cluster_high = [0.0; 4];
			}
			cluster_boxes(&mut reference);
			for (i, (got, want)) in instances.iter().zip(&reference).enumerate() {
				assert_eq!(got.cluster_low.map(f32::to_bits), want.cluster_low.map(f32::to_bits), "step {step} slot {i} cluster_low");
				assert_eq!(got.cluster_high.map(f32::to_bits), want.cluster_high.map(f32::to_bits), "step {step} slot {i} cluster_high");
			}
		};
		assert_matches(&instances, 0);

		let mut dirty_bits = DirtyBitset::default();
		for step in 1..=200 {
			dirty_bits.clear();
			let count = 1 + (next_u64(&mut rng) as usize % 15);
			let mut dirty = Vec::with_capacity(count);
			for _ in 0..count {
				let idx = next_u64(&mut rng) as usize % n;
				if !dirty.contains(&idx) {
					dirty.push(idx);
				}
			}
			for &idx in &dirty {
				let kind = next_u64(&mut rng) % 10;
				instances[idx] = if kind == 0 {
					make_inst(Vec3::new(f32::NAN, 0.0, 0.0), Vec3::ONE)
				} else if kind == 1 {
					let p = Mat4::from_cols_array_2d(&instances[idx].part_inverse).inverse().w_axis.truncate();
					let base = if p.is_finite() { p } else { Vec3::ZERO };
					make_inst(base + Vec3::new(0.25, -0.1, 0.25), Vec3::splat(2.0))
				} else {
					make_inst(
						Vec3::new(rand_f32(&mut rng, -300.0, 300.0), rand_f32(&mut rng, -130.0, 130.0), rand_f32(&mut rng, -300.0, 300.0)),
						Vec3::new(rand_f32(&mut rng, 0.5, 40.0), rand_f32(&mut rng, 0.5, 40.0), rand_f32(&mut rng, 0.5, 40.0)),
					)
				};
				dirty_bits.mark(idx);
			}
			grid.update_dirty(&mut instances, &dirty, &mut dirty_bits);
			assert_matches(&instances, step);
		}
	}
}
