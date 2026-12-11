//! Geometry megabuffer (single vertex + index buffer with coalescing free-list allocation) and
//! bindless texture/material descriptor table for GPU-driven indirect rendering.

use std::sync::{Arc, Weak};

use bytemuck::{Pod, Zeroable};
use foldhash::HashMap;
use parking_lot::Mutex;

use super::geometry::{CpuMesh, Vertex};
use super::gpu::Gpu;
use super::resources::{GpuMesh, GpuTexture};

/// Fixed bindless texture slots for the renderer's default fallback textures.
pub const SLOT_WHITE: u32 = 0;
pub const SLOT_NORMAL: u32 = 1;
pub const SLOT_BLACK: u32 = 2;
const FIRST_DYNAMIC_TEXTURE_SLOT: u32 = 3;

/// Initial megabuffer capacity in elements (vertices and u32 indices); grows dynamically by 2x.
const INITIAL_VERTEX_CAPACITY: u32 = 32_768;
const INITIAL_INDEX_CAPACITY: u32 = 131_072;

/// Coalescing sorted free-list allocator over a contiguous `[0, capacity)` range of elements.
#[derive(Clone, Debug)]
pub struct RangeAllocator {
	capacity: u32,
	/// Sorted, disjoint, non-adjacent `(start, len)` free intervals.
	free: Vec<(u32, u32)>,
	used: u32,
}

impl RangeAllocator {
	pub fn new(capacity: u32) -> Self {
		let free = if capacity > 0 { vec![(0, capacity)] } else { Vec::new() };
		Self { capacity, free, used: 0 }
	}

	pub fn capacity(&self) -> u32 {
		self.capacity
	}

	#[allow(dead_code)]
	pub fn used(&self) -> u32 {
		self.used
	}

	#[cfg(test)]
	pub fn free_blocks(&self) -> usize {
		self.free.len()
	}

	/// Allocates a contiguous range of `len` elements (best-fit to keep fragmentation low).
	pub fn alloc(&mut self, len: u32) -> Option<u32> {
		if len == 0 {
			return Some(0);
		}
		let mut best: Option<(usize, u32)> = None;
		for (index, &(_, block_len)) in self.free.iter().enumerate() {
			if block_len >= len && best.is_none_or(|(_, best_len)| block_len < best_len) {
				best = Some((index, block_len));
				if block_len == len {
					break;
				}
			}
		}
		let (index, block_len) = best?;
		let start = self.free[index].0;
		if block_len == len {
			self.free.remove(index);
		} else {
			self.free[index] = (start + len, block_len - len);
		}
		self.used += len;
		Some(start)
	}

	/// Frees a previously allocated `[start, start + len)` range, coalescing with neighbours.
	pub fn free(&mut self, start: u32, len: u32) {
		if len == 0 {
			return;
		}
		debug_assert!(start.checked_add(len).is_some_and(|end| end <= self.capacity));
		debug_assert!(self.used >= len);
		self.used -= len;
		let end = start + len;
		let pos = self.free.partition_point(|&(s, _)| s < start);
		let merge_prev = pos > 0 && self.free[pos - 1].0 + self.free[pos - 1].1 == start;
		let merge_next = pos < self.free.len() && end == self.free[pos].0;
		match (merge_prev, merge_next) {
			(true, true) => {
				let next_len = self.free.remove(pos).1;
				self.free[pos - 1].1 += len + next_len;
			}
			(true, false) => {
				self.free[pos - 1].1 += len;
			}
			(false, true) => {
				self.free[pos].0 = start;
				self.free[pos].1 += len;
			}
			(false, false) => {
				self.free.insert(pos, (start, len));
			}
		}
	}

	/// Extends capacity to `new_capacity` (`>= self.capacity`), adding the new tail to the free list.
	pub fn grow(&mut self, new_capacity: u32) {
		debug_assert!(new_capacity >= self.capacity);
		let added = new_capacity - self.capacity;
		if added == 0 {
			return;
		}
		let old_cap = self.capacity;
		self.capacity = new_capacity;
		if let Some(last) = self.free.last_mut()
			&& last.0 + last.1 == old_cap
		{
			last.1 += added;
		} else {
			self.free.push((old_cap, added));
		}
	}
}

/// Location of a mesh's vertices and indices inside the shared [`GeometryMegabuffer`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MeshSlice {
	pub vertex_offset: u32,
	pub vertex_count: u32,
	pub index_offset: u32,
	pub index_count: u32,
	/// Number of distinct LOD0 vertex positions (for MeshPart GPU effect occlusion eligibility).
	pub lod0_positions: u32,
}

impl MeshSlice {
	/// Base vertex and first index for a LOD index sub-range within this mesh.
	pub fn draw_args(self, lod_indices: &std::ops::Range<u32>) -> (u32, u32, i32) {
		let count = lod_indices.end.saturating_sub(lod_indices.start);
		let first = self.index_offset + lod_indices.start;
		(count, first, self.vertex_offset as i32)
	}
}

struct MegabufferInner {
	vertex_buffer: wgpu::Buffer,
	index_buffer: wgpu::Buffer,
	vertex_alloc: RangeAllocator,
	index_alloc: RangeAllocator,
	/// Keyed by `Arc::as_ptr(&gpu_mesh) as usize` with a `Weak` guard for automatic reclamation.
	slices: HashMap<usize, (Weak<GpuMesh>, MeshSlice)>,
	/// Unit cube (12 triangles, centered at 0, side 1) for box-based GPU effect occluders.
	occluder_cube: MeshSlice,
	inserts_since_prune: u32,
}

/// Shared vertex + index megabuffer holding all static meshes for GPU-driven indirect draws.
pub struct GeometryMegabuffer {
	inner: Mutex<Option<MegabufferInner>>,
}

impl Default for GeometryMegabuffer {
	fn default() -> Self {
		Self::new()
	}
}

impl GeometryMegabuffer {
	pub fn new() -> Self {
		Self { inner: Mutex::new(None) }
	}

	fn ensure_init<'a>(guard: &'a mut Option<MegabufferInner>, gpu: &Gpu) -> &'a mut MegabufferInner {
		guard.get_or_insert_with(|| {
			let vertex_bytes = INITIAL_VERTEX_CAPACITY as u64 * std::mem::size_of::<Vertex>() as u64;
			let index_bytes = INITIAL_INDEX_CAPACITY as u64 * std::mem::size_of::<u32>() as u64;
			let vertex_buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
				label: Some("megabuffer vertices"),
				size: vertex_bytes,
				usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
				mapped_at_creation: false,
			});
			let index_buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
				label: Some("megabuffer indices"),
				size: index_bytes,
				usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
				mapped_at_creation: false,
			});
			let mut inner = MegabufferInner {
				vertex_buffer,
				index_buffer,
				vertex_alloc: RangeAllocator::new(INITIAL_VERTEX_CAPACITY),
				index_alloc: RangeAllocator::new(INITIAL_INDEX_CAPACITY),
				slices: HashMap::default(),
				occluder_cube: MeshSlice { vertex_offset: 0, vertex_count: 0, index_offset: 0, index_count: 0, lod0_positions: 0 },
				inserts_since_prune: 0,
			};
			// Reserve the unit cube (matching cost::cull::block_triangles winding) at offset 0.
			let cube = occluder_unit_cube();
			inner.occluder_cube = Self::upload_raw(&mut inner, gpu, &cube.0, &cube.1, 0).expect("initial megabuffer holds unit cube");
			inner
		})
	}

	fn upload_raw(inner: &mut MegabufferInner, gpu: &Gpu, vertices: &[Vertex], indices: &[u32], lod0_positions: u32) -> Option<MeshSlice> {
		let v_count = u32::try_from(vertices.len()).ok()?;
		let i_count = u32::try_from(indices.len()).ok()?;
		if v_count == 0 || i_count == 0 {
			return None;
		}
		// Keep vertex offsets safely within i32::MAX for DrawIndexedIndirectArgs::base_vertex.
		let max_buffer = gpu.device.limits().max_buffer_size;
		let v_stride = std::mem::size_of::<Vertex>() as u64;
		let max_verts = ((max_buffer / v_stride).min(i32::MAX as u64)) as u32;
		let max_indices = ((max_buffer / 4).min(u32::MAX as u64)) as u32;

		let v_off = match inner.vertex_alloc.alloc(v_count) {
			Some(off) => off,
			None => {
				Self::prune_inner(inner);
				match inner.vertex_alloc.alloc(v_count) {
					Some(off) => off,
					None => {
						let needed = inner.vertex_alloc.capacity().saturating_add(v_count);
						let new_cap = needed.next_power_of_two().min(max_verts);
						if new_cap < needed {
							return None;
						}
						Self::grow_vertices(inner, gpu, new_cap);
						inner.vertex_alloc.alloc(v_count)?
					}
				}
			}
		};
		let i_off = match inner.index_alloc.alloc(i_count) {
			Some(off) => off,
			None => {
				Self::prune_inner(inner);
				match inner.index_alloc.alloc(i_count) {
					Some(off) => off,
					None => {
						let needed = inner.index_alloc.capacity().saturating_add(i_count);
						let new_cap = needed.next_power_of_two().min(max_indices);
						if new_cap < needed {
							inner.vertex_alloc.free(v_off, v_count);
							return None;
						}
						Self::grow_indices(inner, gpu, new_cap);
						match inner.index_alloc.alloc(i_count) {
							Some(off) => off,
							None => {
								inner.vertex_alloc.free(v_off, v_count);
								return None;
							}
						}
					}
				}
			}
		};
		let v_bytes = bytemuck::cast_slice(vertices);
		let i_bytes = bytemuck::cast_slice(indices);
		gpu.queue.write_buffer(&inner.vertex_buffer, v_off as u64 * v_stride, v_bytes);
		gpu.queue.write_buffer(&inner.index_buffer, i_off as u64 * 4, i_bytes);
		gpu.uploaded((v_bytes.len() + i_bytes.len()) as u64);
		Some(MeshSlice { vertex_offset: v_off, vertex_count: v_count, index_offset: i_off, index_count: i_count, lod0_positions })
	}

	fn grow_vertices(inner: &mut MegabufferInner, gpu: &Gpu, new_capacity: u32) {
		let stride = std::mem::size_of::<Vertex>() as u64;
		let old_bytes = inner.vertex_alloc.capacity() as u64 * stride;
		let new_buf = gpu.device.create_buffer(&wgpu::BufferDescriptor {
			label: Some("megabuffer vertices"),
			size: new_capacity as u64 * stride,
			usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
			mapped_at_creation: false,
		});
		let mut encoder = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("megabuffer grow vertices") });
		encoder.copy_buffer_to_buffer(&inner.vertex_buffer, 0, &new_buf, 0, old_bytes);
		gpu.submit([encoder.finish()]);
		inner.vertex_buffer = new_buf;
		inner.vertex_alloc.grow(new_capacity);
	}

	fn grow_indices(inner: &mut MegabufferInner, gpu: &Gpu, new_capacity: u32) {
		let old_bytes = inner.index_alloc.capacity() as u64 * 4;
		let new_buf = gpu.device.create_buffer(&wgpu::BufferDescriptor {
			label: Some("megabuffer indices"),
			size: new_capacity as u64 * 4,
			usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
			mapped_at_creation: false,
		});
		let mut encoder = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("megabuffer grow indices") });
		encoder.copy_buffer_to_buffer(&inner.index_buffer, 0, &new_buf, 0, old_bytes);
		gpu.submit([encoder.finish()]);
		inner.index_buffer = new_buf;
		inner.index_alloc.grow(new_capacity);
	}

	fn prune_inner(inner: &mut MegabufferInner) {
		inner.slices.retain(|_, (weak, slice)| {
			if weak.strong_count() > 0 {
				true
			} else {
				inner.vertex_alloc.free(slice.vertex_offset, slice.vertex_count);
				inner.index_alloc.free(slice.index_offset, slice.index_count);
				false
			}
		});
		inner.inserts_since_prune = 0;
	}

	/// Registers `mesh` into the megabuffer alongside its `GpuMesh` handle.
	/// `lod0_positions` is the distinct LOD0 vertex position count (0 for primitives / non-occluders).
	pub fn register(&self, gpu: &Gpu, handle: &Arc<GpuMesh>, cpu: &CpuMesh, lod0_positions: u32) -> Option<MeshSlice> {
		let key = Arc::as_ptr(handle) as usize;
		let mut guard = self.inner.lock();
		let inner = Self::ensure_init(&mut guard, gpu);
		if let Some((weak, slice)) = inner.slices.get(&key)
			&& weak.strong_count() > 0
		{
			return Some(*slice);
		}
		inner.inserts_since_prune += 1;
		if inner.inserts_since_prune >= 64 {
			Self::prune_inner(inner);
		}
		let slice = Self::upload_raw(inner, gpu, &cpu.vertices, &cpu.indices, lod0_positions)?;
		inner.slices.insert(key, (Arc::downgrade(handle), slice));
		Some(slice)
	}

	/// Looks up a registered mesh's megabuffer slice.
	pub fn get(&self, handle: &Arc<GpuMesh>) -> Option<MeshSlice> {
		let key = Arc::as_ptr(handle) as usize;
		let guard = self.inner.lock();
		let inner = guard.as_ref()?;
		let (weak, slice) = inner.slices.get(&key)?;
		(weak.strong_count() > 0).then_some(*slice)
	}

	/// Returns cloned handles to the current vertex buffer, index buffer, and occluder unit-cube slice.
	pub fn buffers(&self, gpu: &Gpu) -> (wgpu::Buffer, wgpu::Buffer, MeshSlice) {
		let mut guard = self.inner.lock();
		let inner = Self::ensure_init(&mut guard, gpu);
		(inner.vertex_buffer.clone(), inner.index_buffer.clone(), inner.occluder_cube)
	}

	/// Reclaims slices whose `GpuMesh` handles have been dropped.
	pub fn prune(&self) {
		let mut guard = self.inner.lock();
		if let Some(inner) = guard.as_mut() {
			Self::prune_inner(inner);
		}
	}

	/// Drops the GPU buffers when the renderer releases idle memory.
	#[allow(dead_code)]
	pub fn clear(&self) -> u64 {
		let mut guard = self.inner.lock();
		let Some(inner) = guard.take() else { return 0 };
		inner.vertex_buffer.size() + inner.index_buffer.size()
	}
}

/// Unit cube `[-0.5, 0.5]^3` with the exact same 12 triangles and outward CCW winding as
/// `crate::cost::cull::block_triangles`.
fn occluder_unit_cube() -> (Vec<Vertex>, Vec<u32>) {
	let corners: [[f32; 3]; 8] = std::array::from_fn(|corner| {
		[
			if corner & 1 == 0 { -0.5 } else { 0.5 },
			if corner & 2 == 0 { -0.5 } else { 0.5 },
			if corner & 4 == 0 { -0.5 } else { 0.5 },
		]
	});
	const FACES: [[u32; 4]; 6] = [[1, 3, 7, 5], [0, 4, 6, 2], [2, 6, 7, 3], [0, 1, 5, 4], [4, 5, 7, 6], [0, 2, 3, 1]];
	let vertices: Vec<Vertex> = corners.iter().map(|&position| Vertex { position, normal: [0.0, 1.0, 0.0], uv: [0.0; 2], tangent: [1.0, 0.0, 0.0, 1.0], color: [255; 4] }).collect();
	let mut indices = Vec::with_capacity(36);
	for face in FACES {
		indices.extend_from_slice(&[face[0], face[1], face[2], face[0], face[2], face[3]]);
	}
	(vertices, indices)
}

/// GPU storage-buffer representation of one material for bindless shading (`mesh.wgsl`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable, PartialEq, Eq)]
pub struct BindlessMaterial {
	/// Texture array indices: color, normal, metalness, roughness.
	pub tex0: [u32; 4],
	/// x: emissive texture array index, y: clamped sampler (0 repeat, 1 clamp), z/w: unused.
	pub tex1: [u32; 4],
	/// Full map dimensions as f32 bits: xy color, zw normal; xy metalness, zw roughness; xy emissive.
	pub sizes: [[u32; 4]; 3],
	/// Residency feedback slots: color, normal, metalness, roughness; emissive.
	pub ids: [[u32; 4]; 2],
}

/// Bindless texture descriptor array + material table, cached across frames when unchanged.
pub struct BindlessTable {
	pub capacity: u32,
	pub partially_bound: bool,
	color_only: bool,
	inner: Mutex<BindlessInner>,
}

struct BindlessInner {
	/// Slot 0..3 are white/normal/black fallbacks; dynamic slots hold active TextureViews.
	views: Vec<wgpu::TextureView>,
	/// Map from `Arc::as_ptr(tex) as usize` to `(slot, base)` so mip promotions update in place.
	tex_slots: HashMap<usize, (u32, u32)>,
	/// Weak guards for dynamic texture slots (`slot - FIRST_DYNAMIC_TEXTURE_SLOT`).
	tex_guards: Vec<Option<(Weak<GpuTexture>, usize)>>,
	free_tex_slots: Vec<u32>,
	/// Material descriptors indexed by `material_id`.
	materials: Vec<BindlessMaterial>,
	/// Map from `Arc::as_ptr(material) as usize` to `(Weak<MaterialBinding>, material_id, [base; 5])`.
	mat_slots: HashMap<usize, (Weak<super::MaterialBinding>, u32, [u32; 5])>,
	free_mat_slots: Vec<u32>,
	materials_buffer: Option<wgpu::Buffer>,
	materials_capacity: usize,
	materials_dirty: bool,
	views_dirty: bool,
	cached_group: Option<(u64, wgpu::Buffer, wgpu::Buffer, wgpu::BindGroup)>,
	version: u64,
}

impl BindlessTable {
	pub fn new(capacity: u32, partially_bound: bool, color_only: bool, white: wgpu::TextureView, normal: wgpu::TextureView, black: wgpu::TextureView) -> Self {
		let views = vec![white, normal, black];
		Self {
			capacity: capacity.max(FIRST_DYNAMIC_TEXTURE_SLOT + 1),
			partially_bound,
			color_only,
			inner: Mutex::new(BindlessInner {
				views,
				tex_slots: HashMap::default(),
				tex_guards: Vec::new(),
				free_tex_slots: Vec::new(),
				materials: Vec::new(),
				mat_slots: HashMap::default(),
				free_mat_slots: Vec::new(),
				materials_buffer: None,
				materials_capacity: 0,
				materials_dirty: true,
				views_dirty: true,
				cached_group: None,
				version: 0,
			}),
		}
	}

	fn alloc_texture_slot(inner: &mut BindlessInner, capacity: u32, tex: &Arc<GpuTexture>, base: u32, view: wgpu::TextureView) -> Option<u32> {
		let ptr = Arc::as_ptr(tex) as usize;
		if let Some(&(slot, old_base)) = inner.tex_slots.get(&ptr) {
			let dyn_idx = (slot - FIRST_DYNAMIC_TEXTURE_SLOT) as usize;
			let alive = inner.tex_guards.get(dyn_idx).and_then(|g| g.as_ref()).is_some_and(|(w, _)| w.strong_count() > 0 && w.as_ptr() == Arc::as_ptr(tex));
			if alive {
				if old_base != base {
					inner.views[slot as usize] = view;
					inner.tex_slots.insert(ptr, (slot, base));
					inner.views_dirty = true;
				}
				return Some(slot);
			}
			// Stale pointer reuse: overwrite slot in place.
			inner.views[slot as usize] = view;
			inner.tex_guards[dyn_idx] = Some((Arc::downgrade(tex), ptr));
			inner.tex_slots.insert(ptr, (slot, base));
			inner.views_dirty = true;
			return Some(slot);
		}
		if let Some(slot) = inner.free_tex_slots.pop() {
			let dyn_idx = (slot - FIRST_DYNAMIC_TEXTURE_SLOT) as usize;
			inner.views[slot as usize] = view;
			inner.tex_guards[dyn_idx] = Some((Arc::downgrade(tex), ptr));
			inner.tex_slots.insert(ptr, (slot, base));
			inner.views_dirty = true;
			return Some(slot);
		}
		if (inner.views.len() as u32) < capacity {
			let slot = inner.views.len() as u32;
			inner.views.push(view);
			inner.tex_guards.push(Some((Arc::downgrade(tex), ptr)));
			inner.tex_slots.insert(ptr, (slot, base));
			inner.views_dirty = true;
			return Some(slot);
		}
		// Reclaim dead texture slots before giving up.
		let fallback = inner.views[SLOT_WHITE as usize].clone();
		for (dyn_idx, guard) in inner.tex_guards.iter_mut().enumerate() {
			if let Some((weak, old_ptr)) = guard.as_ref()
				&& weak.strong_count() == 0
			{
				let slot = FIRST_DYNAMIC_TEXTURE_SLOT + dyn_idx as u32;
				inner.tex_slots.remove(old_ptr);
				inner.views[slot as usize] = fallback.clone();
				*guard = None;
				inner.free_tex_slots.push(slot);
			}
		}
		let slot = inner.free_tex_slots.pop()?;
		let dyn_idx = (slot - FIRST_DYNAMIC_TEXTURE_SLOT) as usize;
		inner.views[slot as usize] = view;
		inner.tex_guards[dyn_idx] = Some((Arc::downgrade(tex), ptr));
		inner.tex_slots.insert(ptr, (slot, base));
		inner.views_dirty = true;
		Some(slot)
	}

	/// Registers or updates a material's textures and info, returning its `material_id` in `bindless_materials`.
	pub fn register_material(
		&self,
		material: &Arc<super::MaterialBinding>,
	) -> Option<u32> {
		let material_ptr = Arc::as_ptr(material) as usize;
		let maps = &material.maps;
		let clamped = material.clamped;
		let fallbacks = [SLOT_WHITE, SLOT_NORMAL, SLOT_BLACK, SLOT_WHITE, SLOT_BLACK];
		let map_limit = if self.color_only { 1 } else { 5 };
		let held: [Option<super::resources::Held>; 5] = std::array::from_fn(|i| if i < map_limit { maps[i].as_ref().and_then(|m| m.held()) } else { None });
		let bases = held.each_ref().map(|h| h.as_ref().map_or(u32::MAX, |h| h.base));
		let mut inner = self.inner.lock();
		if let Some((weak, id, prev_bases)) = inner.mat_slots.get(&material_ptr)
			&& weak.strong_count() > 0
			&& *prev_bases == bases
		{
			return Some(*id);
		}
		let mut tex_indices = fallbacks;
		for i in 0..map_limit {
			tex_indices[i] = match (&maps[i], &held[i]) {
				(Some(tex), Some(h)) => Self::alloc_texture_slot(&mut inner, self.capacity, tex, h.base, h.view.clone())?,
				_ => fallbacks[i],
			};
		}
		let mut sizes = [[0u32; 4]; 3];
		let mut ids = [[0u32; 4]; 2];
		for (i, map) in maps.iter().enumerate() {
			let (w, h, id) = map.as_ref().map_or((1.0f32, 1.0f32, 0), |m| (m.width as f32, m.height as f32, m.id));
			let word = i * 2;
			sizes[word / 4][word % 4] = w.to_bits();
			sizes[(word + 1) / 4][(word + 1) % 4] = h.to_bits();
			ids[i / 4][i % 4] = id;
		}
		let desc = BindlessMaterial {
			tex0: [tex_indices[0], tex_indices[1], tex_indices[2], tex_indices[3]],
			tex1: [tex_indices[4], u32::from(clamped), 0, 0],
			sizes,
			ids,
		};
		let id = if let Some((weak, id, prev_bases)) = inner.mat_slots.get_mut(&material_ptr) {
			*weak = Arc::downgrade(material);
			*prev_bases = bases;
			let id = *id;
			inner.materials[id as usize] = desc;
			id
		} else {
			if inner.mat_slots.len() > 2048 && inner.free_mat_slots.is_empty() {
				let mut dead = Vec::new();
				inner.mat_slots.retain(|_, (weak, slot, _)| {
					if weak.strong_count() > 0 {
						true
					} else {
						dead.push(*slot);
						false
					}
				});
				inner.free_mat_slots.extend(dead);
			}
			let id = if let Some(reused) = inner.free_mat_slots.pop() {
				inner.materials[reused as usize] = desc;
				reused
			} else {
				let id = inner.materials.len() as u32;
				inner.materials.push(desc);
				id
			};
			inner.mat_slots.insert(material_ptr, (Arc::downgrade(material), id, bases));
			id
		};
		inner.materials_dirty = true;
		Some(id)
	}

	/// Re-checks live registered materials when residency promotes texture mip levels.
	/// Returns `false` only if texture slots overflow `self.capacity`.
	pub fn refresh_materials(&self) -> bool {
		let mut inner = self.inner.lock();
		let fallbacks = [SLOT_WHITE, SLOT_NORMAL, SLOT_BLACK, SLOT_WHITE, SLOT_BLACK];
		let live: Vec<(usize, Arc<super::MaterialBinding>, u32, [u32; 5])> = inner
			.mat_slots
			.iter()
			.filter_map(|(&ptr, (weak, id, bases))| weak.upgrade().map(|m| (ptr, m, *id, *bases)))
			.collect();
		let map_limit = if self.color_only { 1 } else { 5 };
		for (ptr, mat, id, prev_bases) in live {
			let held: [Option<super::resources::Held>; 5] = std::array::from_fn(|i| if i < map_limit { mat.maps[i].as_ref().and_then(|m| m.held()) } else { None });
			let bases = held.each_ref().map(|h| h.as_ref().map_or(u32::MAX, |h| h.base));
			if bases == prev_bases {
				continue;
			}
			let mut tex_indices = fallbacks;
			for i in 0..map_limit {
				tex_indices[i] = match (&mat.maps[i], &held[i]) {
					(Some(tex), Some(h)) => match Self::alloc_texture_slot(&mut inner, self.capacity, tex, h.base, h.view.clone()) {
						Some(slot) => slot,
						None => return false,
					},
					_ => fallbacks[i],
				};
			}
			inner.materials[id as usize].tex0 = [tex_indices[0], tex_indices[1], tex_indices[2], tex_indices[3]];
			inner.materials[id as usize].tex1[0] = tex_indices[4];
			if let Some((_, _, slot_bases)) = inner.mat_slots.get_mut(&ptr) {
				*slot_bases = bases;
			}
			inner.materials_dirty = true;
		}
		true
	}

	/// Ensures the GPU material buffer and texture-array bind group are up to date, returning the
	/// cached bind group (rebuilt only when texture slots, materials buffer, or `instance_materials` change).
	/// `samplers` holds `[material_repeat, material_clamped, own_repeat, own_clamped]`.
	pub fn bind_group(&self, gpu: &Gpu, layout: &wgpu::BindGroupLayout, instance_materials: &wgpu::Buffer, samplers: [&wgpu::Sampler; 4]) -> (wgpu::BindGroup, u64) {
		let mut inner = self.inner.lock();
		let needed = inner.materials.len().max(1);
		if inner.materials_buffer.is_none() || needed > inner.materials_capacity {
			let cap = needed.next_power_of_two().max(64);
			inner.materials_buffer = Some(gpu.device.create_buffer(&wgpu::BufferDescriptor {
				label: Some("bindless materials"),
				size: (cap * std::mem::size_of::<BindlessMaterial>()) as u64,
				usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
				mapped_at_creation: false,
			}));
			inner.materials_capacity = cap;
			inner.materials_dirty = true;
			inner.cached_group = None;
		}
		if inner.materials_dirty {
			let buf = inner.materials_buffer.as_ref().expect("materials buffer");
			if !inner.materials.is_empty() {
				gpu.queue.write_buffer(buf, 0, bytemuck::cast_slice(&inner.materials));
			}
			inner.materials_dirty = false;
		}
		if inner.views_dirty {
			inner.version += 1;
			inner.views_dirty = false;
			inner.cached_group = None;
		}
		let mats_buf = inner.materials_buffer.as_ref().expect("materials buffer");
		if let Some((ver, ref c_mats, ref c_inst, ref bg)) = inner.cached_group
			&& ver == inner.version
			&& c_mats == mats_buf
			&& c_inst == instance_materials
		{
			return (bg.clone(), ver);
		}
		let views_len = if self.partially_bound { inner.views.len() } else { self.capacity as usize };
		let mut refs: Vec<&wgpu::TextureView> = Vec::with_capacity(views_len);
		for v in &inner.views {
			refs.push(v);
		}
		while refs.len() < views_len {
			refs.push(&inner.views[SLOT_WHITE as usize]);
		}
		let bg = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
			label: Some("bindless material table"),
			layout,
			entries: &[
				wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureViewArray(&refs) },
				wgpu::BindGroupEntry { binding: 1, resource: mats_buf.as_entire_binding() },
				wgpu::BindGroupEntry { binding: 2, resource: instance_materials.as_entire_binding() },
				wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::Sampler(samplers[0]) },
				wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::Sampler(samplers[1]) },
				wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::Sampler(samplers[2]) },
				wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::Sampler(samplers[3]) },
			],
		});
		let ver = inner.version;
		let mats_clone = mats_buf.clone();
		inner.cached_group = Some((ver, mats_clone, instance_materials.clone(), bg.clone()));
		(bg, ver)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	/// 10,000 randomized alloc/free churn cycles verifying zero overlaps, coalescing, bounded
	/// fragmentation, and complete reclaim when everything is freed.
	#[test]
	fn range_allocator_10k_churn_cycles() {
		let mut alloc = RangeAllocator::new(65_536);
		let mut live: Vec<(u32, u32)> = Vec::new();
		let mut seed = 0x9E37_79B9_7F4A_7C15u64;
		let mut next = || {
			seed ^= seed << 13;
			seed ^= seed >> 7;
			seed ^= seed << 17;
			seed
		};
		let mut max_blocks = 0usize;
		let mut peak_used = 0u32;
		for _ in 0..10_000 {
			let do_alloc = live.is_empty() || (next() % 100 < 55 && alloc.used() < alloc.capacity() * 3 / 4);
			if do_alloc {
				let len = ((next() % 512) + 1) as u32;
				let off = match alloc.alloc(len) {
					Some(off) => off,
					None => {
						let new_cap = (alloc.capacity() + len).next_power_of_two();
						alloc.grow(new_cap);
						alloc.alloc(len).expect("fits after grow")
					}
				};
				// Verify no overlap with any live allocation.
				for &(ls, ll) in &live {
					assert!(off + len <= ls || ls + ll <= off, "overlap [{off}, {}) vs [{ls}, {})", off + len, ls + ll);
				}
				live.push((off, len));
				peak_used = peak_used.max(alloc.used());
			} else {
				let idx = (next() as usize) % live.len();
				let (off, len) = live.swap_remove(idx);
				alloc.free(off, len);
			}
			max_blocks = max_blocks.max(alloc.free_blocks());
		}
		// Free everything and confirm complete coalescing into a single free block.
		for (off, len) in live.drain(..) {
			alloc.free(off, len);
		}
		assert_eq!(alloc.used(), 0);
		assert_eq!(alloc.free_blocks(), 1);
		assert_eq!(alloc.free[0], (0, alloc.capacity()));
		assert!(peak_used > 10_000 && max_blocks < 2000, "peak_used={peak_used}, max_blocks={max_blocks}");
	}
}
