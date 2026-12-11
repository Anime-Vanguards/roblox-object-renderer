//! CPU skinning: a MeshPart whose Bones pose its skinned mesh away from the bind pose draws a
//! deformed copy of the mesh (notes/mesh.md "Skinning in Studio").
//!
//! Studio skins in the part's space, after the mesh is scaled to the part (skin-pose "nonuniform":
//! a raised arm keeps the shape the scale gave it at rest). A mesh bone's bind CFrame, in the part,
//! sits at Size / InitialSize · (bind position - mesh centre) with the bind rotation; the scope's
//! Bone of the same name gives its CFrame relative to the part, and M = pose · bind⁻¹. A vertex
//! blends its four bones' matrices by weight (linear blend skinning, skin-pose "pose": the forearm
//! twist matches). A bone without a Bone moves with its nearest ancestor that has one ("missing-hand").
//! A Roblox client blends the bones' matrices in world space as stored, so a vertex without any weight
//! lands on the world origin (a client: a skinned mesh with 1,500 vertices' weights zeroed, doctor-unw),
//! posed or not. The result is stored back in mesh space, so the part's mesh transform (and the
//! shader) stay as for the bind mesh.
//!
//! Saved models mostly keep their Bones at the bind pose (the importer and Model:ScaleTo put them
//! there): those draw the cached bind mesh at no cost. Other poses are skinned once per (mesh, part
//! scale, pose) and cached; the copy shares the bind mesh's index buffer. A live scene's parts
//! (`Scene::live`) each keep one buffer instead, written over when their pose changes.
//!
//! A dynamic head's FaceControls ([`crate::scene::bones::face_controls`]) poses the face bones of its
//! mesh's FACS data first, in mesh space ([`facs`]), and its Bones' pose applies over that.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Result, anyhow};
use glam::{Affine3A, Mat3A, Vec3, Vec3A};
use parking_lot::Mutex;
use rayon::prelude::*;
use wgpu::util::DeviceExt;

use super::Renderer;
use super::geometry::{self, Vertex};
use super::resources::{Cache, GpuMesh, LoadError, LoadOutcome, PooledVertexBuffer, StampProof, Weighed};
use crate::scene::{Geometry, Part, Skeleton};

mod facs;

/// Pool of reusable `VERTEX | COPY_DST` buffers for single-use posed skinned meshes (avoids
/// per-frame `create_buffer_init` allocations during clip rendering; `queue.write_buffer` is
/// ordered after already-submitted draws and before the next submit).
pub(super) struct VertexBufferPool {
	buffers: Mutex<Vec<wgpu::Buffer>>,
	bytes: AtomicU64,
	max_bytes: u64,
}

impl VertexBufferPool {
	fn new(max_bytes: u64) -> Self {
		Self { buffers: Mutex::default(), bytes: AtomicU64::new(0), max_bytes }
	}

	fn take(&self, device: &wgpu::Device, min_bytes: u64) -> wgpu::Buffer {
		let size = min_bytes.max(4096).next_power_of_two();
		let mut buffers = self.buffers.lock();
		if let Some(index) = buffers.iter().position(|buffer| buffer.size() == size) {
			let buffer = buffers.swap_remove(index);
			self.bytes.fetch_sub(size, Ordering::Relaxed);
			return buffer;
		}
		drop(buffers);
		device.create_buffer(&wgpu::BufferDescriptor {
			label: Some("skinned mesh pool"),
			size,
			usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
			mapped_at_creation: false,
		})
	}

	pub(super) fn give_back(&self, buffer: wgpu::Buffer) {
		let size = buffer.size();
		if size > self.max_bytes {
			return;
		}
		let mut buffers = self.buffers.lock();
		let current = self.bytes.load(Ordering::Relaxed);
		if current + size <= self.max_bytes {
			buffers.push(buffer);
			self.bytes.store(current + size, Ordering::Relaxed);
		}
	}

	fn clear(&self) -> u64 {
		let mut buffers = self.buffers.lock();
		buffers.clear();
		self.bytes.swap(0, Ordering::Relaxed)
	}
}

/// A pose closer than this to the bind pose (matrix entries; studs for the translation) draws the
/// bind mesh: saved Bones sit within 1e-4 studs of it.
const BIND_TOLERANCE: f32 = 1e-3;

/// A mesh bone as skinning needs it.
struct SkinBone {
	name: String,
	/// Its bind CFrame (mesh space).
	bind: Affine3A,
	/// Precomputed inverse of `bind.matrix3` (bit-identical to `Affine3A::inverse().matrix3`).
	bind_rot_inv: Mat3A,
	parent: Option<usize>,
}

/// Result of skinning a live cached skinned part directly into a scratch vertex slice.
pub(super) enum SkinLiveOutcome {
	/// Pose is at bind pose (or mesh has no bones / non-diagonal local transform): draw bind mesh.
	BindPose,
	/// Pose hash matches the already-uploaded GPU buffer: skip vertex copy and GPU upload.
	Unchanged,
	/// Vertices written into `out`; caller uploads to GPU vertex buffer.
	Updated { pose: u64, drawn: Option<(Vec3, Vec3)>, skin_ns: u64 },
}

/// A skinned mesh's bind-pose vertices (as `geometry::from_mesh` uploads them) and skinning data.
pub struct SkinSource {
	vertices: Vec<Vertex>,
	joints: Vec<[u16; 4]>,
	weights: Vec<[f32; 4]>,
	bones: Vec<SkinBone>,
	/// The vertices LOD0 draws (the only ones skinned).
	used: Vec<u32>,
	/// Bitmask over `vertices` when `used.len() < vertices.len()` (empty when every vertex is used).
	used_bits: Vec<u64>,
	/// Whether any of them has no weight (it lands on the world origin, even in the bind pose).
	unweighted: bool,
	/// The mesh's FACS data (a dynamic head), when it has some this reads.
	facs: Option<facs::Facs>,
	bytes: u64,
	pub(super) proof: StampProof,
}

impl SkinSource {
	pub(super) fn vertex_count(&self) -> usize {
		self.vertices.len()
	}

	pub(super) fn used_vertex_count(&self) -> usize {
		self.used.len()
	}

	/// Exclusive upper vertex index covering every LOD0 `used` vertex (`0..upload_vertex_end()`),
	/// so live GPU uploads skip trailing unused LOD vertices.
	pub(super) fn upload_vertex_end(&self) -> usize {
		self.used.last().map_or(0, |&max| max as usize + 1).min(self.vertices.len())
	}

	pub(super) fn bind_vertices(&self) -> &[Vertex] {
		&self.vertices
	}
}

impl Weighed for SkinSource {
	fn bytes(&self) -> u64 {
		self.bytes
	}
}

/// Live scenes' skinned parts kept at once (enough for animated foliage and characters
/// without per-frame buffer thrashing; more empties them all).
const LIVE_KEPT: usize = 512;

/// A live scene's skinned part (`Scene::live`): the pose last written and the buffer it is in.
struct LivePart {
	pose: u64,
	mesh: Arc<GpuMesh>,
}

/// Poses met once that [`Skins::posed`] remembers, to keep the next copy of one: past this many it
/// forgets them all.
const SEEN_POSES: usize = 1 << 16;

/// Skinning data per mesh and skinned copies per (mesh, scale, pose).
pub struct Skins {
	pub(super) sources: Cache<String, SkinSource>,
	/// Posed copies drawn more than once: a still's pose drawn again, a clip's character standing still.
	/// An animation's poses are each a frame's own (a clip of a unit's idle filled the cache's 1 GB
	/// of GPU memory with copies never drawn again; 2,484 of them in an aged service, hit 39 % of the
	/// time): the first copy of a pose is drawn and let go, the second kept.
	posed: Cache<String, GpuMesh>,
	seen: Mutex<std::collections::HashSet<String>>,
	/// Weak references to single-use posed copies currently alive on a frame (e.g. a skinned model
	/// shared by the main scene and a ViewportFrame on the same frame): lets the second consumer reuse
	/// the live GPU vertex buffer without re-skinning or promoting one-frame poses into `posed`.
	in_flight: Mutex<HashMap<String, std::sync::Weak<GpuMesh>>>,
	/// By mesh and part index.
	live: Mutex<HashMap<(String, usize), LivePart>>,
	/// Reusable vertex buffers for single-use posed copies.
	scratch: Arc<VertexBufferPool>,
	/// Since the start: meshes skinned, their CPU skinning and vertex upload (ns), the bytes uploaded
	/// (RenderStats takes each render's share).
	pub(super) totals: [AtomicU64; 4],
}

impl Default for Skins {
	fn default() -> Self {
		Self {
			sources: Cache::new(512 << 20),
			posed: Cache::new(1 << 30),
			seen: Mutex::default(),
			in_flight: Mutex::default(),
			live: Mutex::default(),
			scratch: Arc::new(VertexBufferPool::new(64 << 20)),
			totals: Default::default(),
		}
	}
}

impl Skins {
	/// [`Skins::totals`] now.
	pub(super) fn totals(&self) -> [u64; 4] {
		self.totals.each_ref().map(|total| total.load(Ordering::Relaxed))
	}

	/// Lets go of every posed copy; returns their bytes.
	pub(super) fn release_posed(&self) -> u64 {
		self.seen.lock().clear();
		self.in_flight.lock().clear();
		self.posed.shrink_to(0) + self.scratch.clear()
	}

	pub fn stats(&self) -> serde_json::Value {
		serde_json::json!({
			"sources": {"entries": self.sources.len(), "bytes": self.sources.bytes()},
			"posed": {"entries": self.posed.len(), "bytes": self.posed.bytes(), "hits": self.posed.hits.load(Ordering::Relaxed), "misses": self.posed.misses.load(Ordering::Relaxed)},
		})
	}
}

/// A mesh bone's bind CFrame (mesh space): columns right, up, back (notes/mesh.md "Bones").
fn bind_cframe(bone: &r_object_mesh::Bone) -> Affine3A {
	let r = bone.rotation;
	let matrix = Mat3A::from_cols(Vec3A::new(r[0][0], r[1][0], r[2][0]), Vec3A::new(r[0][1], r[1][1], r[2][1]), Vec3A::new(r[0][2], r[1][2], r[2][2]));
	Affine3A::from_mat3_translation(matrix.into(), Vec3::from(bone.position))
}

fn is_identity(matrix: &Affine3A) -> bool {
	let rotation = matrix.matrix3 - Mat3A::IDENTITY;
	let largest = rotation.x_axis.abs().max(rotation.y_axis.abs()).max(rotation.z_axis.abs()).max(matrix.translation.abs()).max_element();
	largest < BIND_TOLERANCE
}

fn hash_values(hash: &mut u64, values: impl IntoIterator<Item = f32>) {
	for value in values {
		// 1/65536 resolution: finer than any visible difference
		for byte in ((value as f64 * 65536.0).round() as i64).to_le_bytes() {
			*hash ^= byte as u64;
			*hash = hash.wrapping_mul(0x100000001b3);
		}
	}
}

#[inline]
fn hash_values_fast(hash: &mut u64, values: impl IntoIterator<Item = f32>) {
	for value in values {
		// Exact 1/65536 quantization matching `hash_values`, mixing 64 bits per float.
		let q = ((value as f64 * 65536.0).round() as i64) as u64;
		*hash = hash.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ q;
		*hash ^= *hash >> 33;
	}
}

/// How a MeshPart maps its mesh into the part: scale per axis about the mesh's centre.
#[derive(Clone, Copy)]
struct MeshScale {
	scale: Vec3A,
	centre: Vec3A,
}

impl MeshScale {
	/// From `part_mesh`'s transform (`scale(Size / InitialSize) · translate(-centre)`); `None` for
	/// anything else.
	fn of(local: &Affine3A) -> Option<Self> {
		let m = local.matrix3;
		let scale = Vec3A::new(m.x_axis.x, m.y_axis.y, m.z_axis.z);
		let off_diagonal = Vec3A::new(m.x_axis.y, m.x_axis.z, m.y_axis.x).abs().max(Vec3A::new(m.y_axis.z, m.z_axis.x, m.z_axis.y).abs()).max_element();
		if off_diagonal > 1e-6 || scale.abs().min_element() < 1e-9 || !scale.is_finite() {
			return None;
		}
		Some(Self { scale, centre: -local.translation / scale })
	}
}

/// Each mesh bone's skinning matrix in the part's space: the pose of the skeleton's Bone of its name
/// (relative to the part) times the inverse of its bind CFrame in the part. A bone without a Bone
/// moves with its nearest ancestor that has one; a root without one keeps its bind pose (skin-pose
/// "missing-hand").
/// Fills `out` with each mesh bone's skinning matrix in the part's space, reusing caller-provided
/// scratch buffers (`found`, `out`) to avoid per-part heap allocations.
fn fill_bone_matrices(bones: &[SkinBone], skeleton: &Skeleton, part: &Affine3A, mesh_scale: MeshScale, found: &mut Vec<Option<Affine3A>>, out: &mut Vec<Affine3A>) {
	let to_part = part.inverse();
	found.clear();
	found.reserve(bones.len());
	for bone in bones {
		let m = skeleton.bones.get(bone.name.as_str()).map(|world| {
			// the bind CFrame in the part: scaled position, bind rotation; inverse via precomputed R^-1
			let position = mesh_scale.scale * (bone.bind.translation - mesh_scale.centre);
			let bind_inv = Affine3A { matrix3: bone.bind_rot_inv, translation: -(bone.bind_rot_inv * position) };
			to_part * *world * bind_inv
		});
		found.push(m);
	}
	out.clear();
	out.reserve(bones.len());
	for index in 0..bones.len() {
		let mut current = Some(index);
		let mut resolved = Affine3A::IDENTITY;
		// bounded: a malformed parent cycle ends in the bind pose
		for _ in 0..=bones.len() {
			let Some(bone) = current else {
				break;
			};
			if let Some(matrix) = found[bone] {
				resolved = matrix;
				break;
			}
			current = bones[bone].parent;
		}
		out.push(resolved);
	}
}

fn bone_matrices(bones: &[SkinBone], skeleton: &Skeleton, part: &Affine3A, mesh_scale: MeshScale) -> Vec<Affine3A> {
	let mut found = Vec::with_capacity(bones.len());
	let mut out = Vec::with_capacity(bones.len());
	fill_bone_matrices(bones, skeleton, part, mesh_scale, &mut found, &mut out);
	out
}

/// Computes pose hash and (when changed) skins `source`'s LOD0 vertices directly from
/// `source.vertices` into `out` in a single pass (caller initializes `out` once from
/// `source.bind_vertices()` so unused LOD vertices keep their bind pose without per-frame copies).
pub(super) fn skin_live_pose_into(
	source: &SkinSource,
	skeleton: &Skeleton,
	part_cframe: &Affine3A,
	local: &Affine3A,
	prev_pose: Option<u64>,
	allow_par_verts: bool,
	out: &mut [Vertex],
) -> SkinLiveOutcome {
	type BoneScratch = (Vec<Option<Affine3A>>, Vec<Affine3A>, Vec<Affine3A>);
	thread_local! {
		static SCRATCH: std::cell::RefCell<BoneScratch> =
			const { std::cell::RefCell::new((Vec::new(), Vec::new(), Vec::new())) };
	}
	let Some(mesh_scale) = MeshScale::of(local).filter(|_| !source.bones.is_empty()) else {
		return SkinLiveOutcome::BindPose;
	};
	SCRATCH.with(|cell| {
		let (found, matrices, folded) = &mut *cell.borrow_mut();
		fill_bone_matrices(&source.bones, skeleton, part_cframe, mesh_scale, found, matrices);
		if let (Some(facs), Some(face)) = (&source.facs, &skeleton.face) {
			face_matrices(matrices, facs, face, &source.bones, mesh_scale);
		}
		if matrices.iter().all(is_identity) && !source.unweighted {
			return SkinLiveOutcome::BindPose;
		}
		let origin = part_cframe.inverse().translation;
		let mut hash = 0xcbf29ce484222325u64;
		hash_values_fast(&mut hash, mesh_scale.scale.to_array().into_iter().chain(mesh_scale.centre.to_array()));
		if source.unweighted {
			hash_values_fast(&mut hash, origin.to_array());
		}
		for matrix in matrices.iter() {
			hash_values_fast(&mut hash, matrix.to_cols_array());
		}
		if prev_pose == Some(hash) {
			return SkinLiveOutcome::Unchanged;
		}
		let start = std::time::Instant::now();
		let drawn = skin_slice_from_bind_with_bounds(source, matrices, mesh_scale, origin, allow_par_verts, folded, out);
		let skin_ns = start.elapsed().as_nanos() as u64;
		SkinLiveOutcome::Updated { pose: hash, drawn, skin_ns }
	})
}

/// Folds the face a FaceControls asks for into the bones' `matrices` ([`bone_matrices`]): the mesh's
/// skeleton in the part's space, as its Bones pose it (each bind position scaled to the part, its
/// rotation kept), each face bone moved by its FACS pose ([`facs::deformations`]), the pose's move
/// scaled to the part per axis and its turn kept. A face bone takes that pose alone: its Bones (its
/// own, and those above it) no longer move it; a bone the FACS data does not name keeps its Bones'
/// pose over the face's. A Roblox client (0.747, E18): a head 3 times its size opens its mouth 3
/// times as far; on one stretched 1.6, 1, 1.3 a lip corner keeps the curl it has unstretched; a jaw
/// Bone moved and turned 18 degrees, or a DynamicHead Bone moved, changes nothing while JawDrop is 1
/// (and moves the jaw while every value is 0).
fn face_matrices(matrices: &mut [Affine3A], facs: &facs::Facs, face: &[f32; crate::scene::bones::FACE_CONTROLS.len()], bones: &[SkinBone], mesh_scale: MeshScale) {
	let mut poses = facs.poses(face, bones.len());
	for pose in poses.iter_mut().flatten() {
		pose.translation *= mesh_scale.scale;
	}
	let binds: Vec<Affine3A> = bones.iter().map(|bone| Affine3A::from_mat3_translation(bone.bind.matrix3.into(), (mesh_scale.scale * (bone.bind.translation - mesh_scale.centre)).into())).collect();
	let parents: Vec<Option<usize>> = bones.iter().map(|bone| bone.parent).collect();
	for (index, (matrix, deformation)) in matrices.iter_mut().zip(facs::deformations(&binds, &parents, &poses)).enumerate() {
		if facs.names(index) {
			*matrix = deformation;
		} else if deformation != Affine3A::IDENTITY {
			*matrix *= deformation;
		}
	}
}

impl Renderer {
	/// The mesh to draw for a part (`drawn` from `part_mesh`): a posed copy when its Bones deform its
	/// skinned mesh, else `drawn` unchanged. `live`: the part's index in a live scene (`Scene::live`).
	pub(super) fn skinned(&self, part: &Part, drawn: (Arc<GpuMesh>, Affine3A, bool), live: Option<usize>) -> (Arc<GpuMesh>, Affine3A, bool) {
		self.skinned_checked(part, drawn, live).0
	}

	/// Loads (or returns cached) [`SkinSource`] for a remote URI (caller verified `!names_local_file`).
	pub(super) fn skin_source_remote(&self, uri: &str) -> Result<Arc<SkinSource>> {
		let key = super::content_key(uri);
		self.skins.sources.get_or_load_checked(&key, self.assets.is_offline_view(), || self.skin_source(uri, None, &key))
	}

	pub(super) fn record_live_skin_stats(&self, skin_ns: u64, upload_ns: u64, bytes: u64) {
		let totals = &self.skins.totals;
		totals[0].fetch_add(1, Ordering::Relaxed);
		totals[1].fetch_add(skin_ns, Ordering::Relaxed);
		totals[2].fetch_add(upload_ns, Ordering::Relaxed);
		totals[3].fetch_add(bytes, Ordering::Relaxed);
	}

	/// Like [`Renderer::skinned`], also returning `false` when a local skin source moved while
	/// being read (even if the resulting bone matrices were identity or the mesh had no bones).
	pub(super) fn skinned_checked(&self, part: &Part, drawn: (Arc<GpuMesh>, Affine3A, bool), live: Option<usize>) -> ((Arc<GpuMesh>, Affine3A, bool), bool) {
		let (Some(skeleton), Geometry::MeshPart { mesh: uri, .. }) = (&part.skeleton, &part.geometry) else {
			return (drawn, true);
		};
		match self.posed_mesh(uri, skeleton, part, &drawn.0, &drawn.1, live) {
			Ok((Some(mesh), stable)) => ((mesh, drawn.1, drawn.2), stable),
			Ok((None, stable)) => (drawn, stable),
			Err(_) => (drawn, !super::names_local_file(uri)),
		}
	}

	fn posed_mesh(&self, uri: &str, skeleton: &Skeleton, part: &Part, bind: &Arc<GpuMesh>, local: &Affine3A, live: Option<usize>) -> Result<(Option<Arc<GpuMesh>>, bool)> {
		let local_snap = super::local_snapshot_for(uri);
		let stamped = match &local_snap {
			Some((_, snap)) => snap.stamp.stamp_uri(uri),
			None => super::content_key(uri),
		};
		let source = self.skins.sources.get_or_load_checked(&stamped, self.assets.is_offline_view(), || self.skin_source(uri, local_snap.as_ref(), &stamped))?;
		// Only cache a posed/live mesh when both the skin source and bind mesh are proven to match
		// the same local-file stamp (or are both remote).
		let proof = match (&source.proof, &bind.proof) {
			(StampProof::Remote, StampProof::Remote) => StampProof::Remote,
			(StampProof::Proven(a), StampProof::Proven(b)) if a == b && *a == stamped => StampProof::Proven(stamped.clone()),
			_ => StampProof::Moved,
		};
		let stable = !matches!(proof, StampProof::Moved);
		let Some(mesh_scale) = MeshScale::of(local).filter(|_| !source.bones.is_empty()) else {
			return Ok((None, stable));
		};
		let mut matrices = bone_matrices(&source.bones, skeleton, &part.cframe, mesh_scale);
		if let (Some(facs), Some(face)) = (&source.facs, &skeleton.face) {
			face_matrices(&mut matrices, facs, face, &source.bones, mesh_scale);
		}
		if matrices.iter().all(is_identity) && !source.unweighted {
			return Ok((None, stable));
		}
		// where the world origin is in the part (unweighted vertices land there)
		let origin = part.cframe.inverse().translation;
		let mut hash = 0xcbf29ce484222325u64;
		hash_values(&mut hash, mesh_scale.scale.to_array().into_iter().chain(mesh_scale.centre.to_array()));
		if source.unweighted {
			hash_values(&mut hash, origin.to_array());
		}
		for matrix in &matrices {
			hash_values(&mut hash, matrix.to_cols_array());
		}
		if let Some(index) = live {
			return Ok((Some(self.live_mesh(&stamped, index, hash, &source, &matrices, mesh_scale, origin, bind, proof)), stable));
		}
		let key = format!("{stamped}#{hash:016x}");
		let pose = |pooled: bool| {
			let start = std::time::Instant::now();
			let (vertices, drawn) = skin_with_bounds(&source, &matrices, mesh_scale, origin);
			let skinned = start.elapsed();
			let bytes: &[u8] = bytemuck::cast_slice(&vertices);
			let (vertex_buffer, guard) = if pooled {
				let buffer = self.skins.scratch.take(&self.gpu.device, bytes.len() as u64);
				self.gpu.queue.write_buffer(&buffer, 0, bytes);
				let guard = PooledVertexBuffer::new(self.skins.scratch.clone(), buffer.clone());
				(buffer, Some(guard))
			} else {
				let buffer = self.gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
					label: Some("skinned mesh"),
					contents: bytes,
					usage: wgpu::BufferUsages::VERTEX,
				});
				(buffer, None)
			};
			let totals = &self.skins.totals;
			totals[0].fetch_add(1, Ordering::Relaxed);
			totals[1].fetch_add(skinned.as_nanos() as u64, Ordering::Relaxed);
			totals[2].fetch_add((start.elapsed() - skinned).as_nanos() as u64, Ordering::Relaxed);
			totals[3].fetch_add(bytes.len() as u64, Ordering::Relaxed);
			Ok(GpuMesh {
				vertex_buffer,
				index_buffer: bind.index_buffer.clone(),
				lods: bind.lods.clone(),
				high_quality: bind.high_quality,
				// the bind pose's bounds: the part's mesh transform stays the bind mesh's
				bounds: bind.bounds,
				drawn: drawn.unwrap_or(bind.drawn),
				hollow: (Vec3::ZERO, 0.0),
				shadow_clusters: Arc::from([]),
				bind: Some(bind.vertex_buffer.clone()),
				decal_faces: None,
				vertex_alpha: bind.vertex_alpha,
				own_tangents: bind.own_tangents,
				bytes: bytes.len() as u64,
				proof: proof.clone(),
				_pooled: guard,
			})
		};
		if !stable {
			self.skins.posed.misses.fetch_add(1, Ordering::Relaxed);
			return Ok((Some(Arc::new(pose(true)?)), false));
		}
		if let Some(mesh) = self.skins.posed.get(&key) {
			return Ok((Some(mesh), true));
		}
		if let Some(mesh) = self.skins.in_flight.lock().get(&key).and_then(std::sync::Weak::upgrade) {
			self.skins.posed.hits.fetch_add(1, Ordering::Relaxed);
			return Ok((Some(mesh), true));
		}
		let first = {
			let mut seen = self.skins.seen.lock();
			if seen.len() >= SEEN_POSES {
				seen.clear();
			}
			seen.insert(key.clone())
		};
		let mesh = if first {
			self.skins.posed.misses.fetch_add(1, Ordering::Relaxed);
			let mesh = Arc::new(pose(true)?);
			let mut in_flight = self.skins.in_flight.lock();
			if in_flight.len() >= 256 {
				in_flight.retain(|_, weak| weak.strong_count() > 0);
			}
			in_flight.insert(key, Arc::downgrade(&mesh));
			mesh
		} else {
			self.skins.posed.get_or_load(&key, || pose(false))?
		};
		Ok((Some(mesh), true))
	}

	/// A live scene's skinned part: its one buffer, written over when the pose is not the one in it.
	/// A new buffer is allocated and uploaded through a staging copy at the next submit: for one character
	/// (Ruler) scrubbing its idle (two skinned parts, 1.17 MB a pose) the submit took 1.40 ms a frame
	/// against 0.34 with the camera turning; written over, the vertices are the only upload.
	#[allow(clippy::too_many_arguments)]
	fn live_mesh(&self, uri: &str, index: usize, pose: u64, source: &SkinSource, matrices: &[Affine3A], mesh_scale: MeshScale, origin: Vec3A, bind: &Arc<GpuMesh>, proof: StampProof) -> Arc<GpuMesh> {
		let stable = !matches!(proof, StampProof::Moved);
		let slot = (uri.to_string(), index);
		if stable
			&& let Some(part) = self.skins.live.lock().get(&slot)
			&& part.pose == pose
		{
			return part.mesh.clone();
		}
		let start = std::time::Instant::now();
		let (vertices, drawn) = skin_with_bounds(source, matrices, mesh_scale, origin);
		let skinned = start.elapsed();
		let bytes: &[u8] = bytemuck::cast_slice(&vertices);
		let existing = stable
			.then(|| {
				self.skins
					.live
					.lock()
					.get(&slot)
					.filter(|part| part.mesh.vertex_buffer.size() == bytes.len() as u64)
					.map(|part| part.mesh.vertex_buffer.clone())
			})
			.flatten();
		let vertex_buffer = match existing {
			Some(buffer) => buffer,
			None => self.gpu.device.create_buffer(&wgpu::BufferDescriptor { label: Some("live skinned mesh"), size: bytes.len() as u64, usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false }),
		};
		// ordered after the draws already submitted with it, before the next submit's
		self.gpu.queue.write_buffer(&vertex_buffer, 0, bytes);
		// the part's one buffer, with this pose's box
		let mesh = Arc::new(GpuMesh {
			vertex_buffer,
			index_buffer: bind.index_buffer.clone(),
			lods: bind.lods.clone(),
			high_quality: bind.high_quality,
			bounds: bind.bounds,
			drawn: drawn.unwrap_or(bind.drawn),
			hollow: (Vec3::ZERO, 0.0),
			shadow_clusters: Arc::from([]),
			bind: Some(bind.vertex_buffer.clone()),
			decal_faces: None,
			vertex_alpha: bind.vertex_alpha,
			own_tangents: bind.own_tangents,
			bytes: bytes.len() as u64,
			proof,
			_pooled: None,
		});
		if stable {
			let mut live = self.skins.live.lock();
			if live.len() >= LIVE_KEPT && !live.contains_key(&slot) {
				live.clear();
			}
			live.insert(slot, LivePart { pose, mesh: mesh.clone() });
		}
		let totals = &self.skins.totals;
		totals[0].fetch_add(1, Ordering::Relaxed);
		totals[1].fetch_add(skinned.as_nanos() as u64, Ordering::Relaxed);
		totals[2].fetch_add((start.elapsed() - skinned).as_nanos() as u64, Ordering::Relaxed);
		totals[3].fetch_add(bytes.len() as u64, Ordering::Relaxed);
		mesh
	}

	fn skin_source(&self, uri: &str, local_snap: Option<&(std::path::PathBuf, r_object_assets::FileSnapshot)>, stamped: &str) -> std::result::Result<LoadOutcome<SkinSource>, LoadError> {
		let (fetched, proof, keep) = match local_snap {
			Some((path, snap)) => {
				super::run_test_read_hook(path);
				match self.assets.fetch_local_with_snapshot(uri, path, *snap) {
					Ok((fetched, verified)) => (fetched, if verified { StampProof::Proven(stamped.to_string()) } else { StampProof::Moved }, verified),
					Err(error) => {
						return Err(if snap.still_unchanged(path) { LoadError::Cached(anyhow!("{error}")) } else { LoadError::Uncached(anyhow!("{error}")) });
					}
				}
			}
			// the file Renderer::load_mesh draws, whose vertices these weights follow
			None => match self.assets.fetch_mesh(uri) {
				Ok(fetched) => (fetched, StampProof::Remote, true),
				Err(error) => return Err(LoadError::Cached(anyhow!("{error}"))),
			},
		};
		let mesh = match r_object_mesh::decode_mesh(&fetched.bytes) {
			Ok(mesh) => mesh,
			Err(error) => {
				let err = anyhow!("{uri}: {error}");
				return Err(if keep { LoadError::Cached(err) } else { LoadError::Uncached(err) });
			}
		};
		let Some(skinning) = mesh.skinning.as_ref().filter(|skinning| !skinning.bones.is_empty() && skinning.joints.len() == mesh.vertex_count()) else {
			return Ok(LoadOutcome {
				value: SkinSource { vertices: Vec::new(), joints: Vec::new(), weights: Vec::new(), bones: Vec::new(), used: Vec::new(), used_bits: Vec::new(), unweighted: false, facs: None, bytes: 64, proof },
				keep,
				offline_fallback: false,
			});
		};
		let cpu = geometry::from_mesh(&mesh);
		let lod0 = cpu.lods.first().cloned().unwrap_or(0..cpu.indices.len() as u32);
		let mut used: Vec<u32> = cpu.indices[lod0.start as usize..lod0.end as usize].to_vec();
		used.sort_unstable();
		used.dedup();
		let used_bits = if used.len() == cpu.vertices.len() {
			Vec::new()
		} else {
			let mut bits = vec![0u64; cpu.vertices.len().div_ceil(64)];
			for &index in &used {
				let idx = index as usize;
				bits[idx >> 6] |= 1u64 << (idx & 63);
			}
			bits
		};
		let count = skinning.bones.len();
		let bones: Vec<SkinBone> = skinning
			.bones
			.iter()
			.map(|bone| {
				let bind = bind_cframe(bone);
				SkinBone { name: bone.name.clone(), bind, bind_rot_inv: bind.matrix3.inverse(), parent: bone.parent.map(usize::from).filter(|&parent| parent < count) }
			})
			.collect();
		let facs = mesh.facs.as_deref().and_then(|blob| facs::Facs::parse(blob, bones.iter().map(|bone| bone.name.as_str())));
		let bytes = (std::mem::size_of_val(cpu.vertices.as_slice()) + skinning.joints.len() * 24 + used.len() * 4 + used_bits.len() * 8) as u64 + facs.as_ref().map_or(0, facs::Facs::bytes);
		let unweighted = used.iter().any(|&index| skinning.weights.get(index as usize).is_some_and(|weights| weights.iter().sum::<f32>() <= 0.0));
		Ok(LoadOutcome {
			value: SkinSource { vertices: cpu.vertices, joints: skinning.joints.clone(), weights: skinning.weights.clone(), bones, used, used_bits, unweighted, facs, bytes, proof },
			keep,
			offline_fallback: false,
		})
	}
}

/// Bone matrix pre-folded into mesh space (`L_pos = S^-1 * L * S`, `t_pos = S^-1 * (t - L * (S * c))`)
/// so the per-vertex skinning loop needs zero divisions by `scale` and handles uniform-scale normals
/// and tangents with the exact same blended matrix.
#[inline(always)]
fn fold_bone(matrix: &Affine3A, scale: Vec3A, inv_scale: Vec3A, scaled_centre: Vec3A) -> Affine3A {
	let l = matrix.matrix3;
	let linear = Mat3A::from_cols(
		l.x_axis * scale.x * inv_scale,
		l.y_axis * scale.y * inv_scale,
		l.z_axis * scale.z * inv_scale,
	);
	let translation = (matrix.translation - l * scaled_centre) * inv_scale;
	Affine3A { matrix3: linear, translation }
}

#[inline(always)]
fn apply_skin(vertex: &mut Vertex, linear: Mat3A, translation: Vec3A, centre: Vec3A, uniform_scale: bool, scale2: Vec3A, inv_scale2: Vec3A) {
	vertex.position = (linear * Vec3A::from(vertex.position) + translation + centre).to_array();
	let n = Vec3A::from(vertex.normal);
	let normal = if uniform_scale { linear * n } else { scale2 * (linear * (n * inv_scale2)) };
	vertex.normal = normal.normalize_or_zero().to_array();
	let tangent = (linear * Vec3A::new(vertex.tangent[0], vertex.tangent[1], vertex.tangent[2])).normalize_or_zero();
	vertex.tangent = [tangent.x, tangent.y, tangent.z, vertex.tangent[3]];
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn skin_vertex(vertex: &mut Vertex, weights: [f32; 4], joints: [u16; 4], folded: &[Affine3A], centre: Vec3A, unweighted_pos: [f32; 3], uniform_scale: bool, scale2: Vec3A, inv_scale2: Vec3A) {
	let w0 = weights[0];
	let w1 = weights[1];
	let w2 = weights[2];
	let w3 = weights[3];
	// Fast path for rigid single-bone vertices (very common on armor/claws/scales): skip scaling & summing.
	if w0 == 1.0 && w1 == 0.0 && w2 == 0.0 && w3 == 0.0 {
		let m = &folded[joints[0] as usize];
		apply_skin(vertex, m.matrix3, m.translation, centre, uniform_scale, scale2, inv_scale2);
		return;
	}
	// Fast path for 2-bone blend vertices (very common on swaying foliage and limbs).
	if w2 == 0.0 && w3 == 0.0 && w0 > 0.0 && w1 > 0.0 {
		let m0 = &folded[joints[0] as usize];
		let m1 = &folded[joints[1] as usize];
		let linear = m0.matrix3 * w0 + m1.matrix3 * w1;
		let translation = m0.translation * w0 + m1.translation * w1;
		apply_skin(vertex, linear, translation, centre, uniform_scale, scale2, inv_scale2);
		return;
	}
	let mut linear = Mat3A::ZERO;
	let mut translation = Vec3A::ZERO;
	let mut total = 0.0;
	for slot in 0..4 {
		let weight = weights[slot];
		if weight > 0.0 {
			let matrix = &folded[joints[slot] as usize];
			linear += matrix.matrix3 * weight;
			translation += matrix.translation * weight;
			total += weight;
		}
	}
	// unweighted: a client blends in world space, so nothing moves the vertex off the world origin
	if total <= 0.0 {
		vertex.position = unweighted_pos;
		return;
	}
	apply_skin(vertex, linear, translation, centre, uniform_scale, scale2, inv_scale2);
}

/// Linear blend skinning in place on `vertices`, returning the posed LOD0 bounds.
fn skin_slice_with_bounds(
	source: &SkinSource,
	matrices: &[Affine3A],
	mesh_scale: MeshScale,
	origin: Vec3A,
	allow_par: bool,
	folded: &mut Vec<Affine3A>,
	vertices: &mut [Vertex],
) -> Option<(Vec3, Vec3)> {
	let MeshScale { scale, centre } = mesh_scale;
	let inv_scale = Vec3A::ONE / scale;
	let scaled_centre = scale * centre;
	let uniform_scale = (scale.x - scale.y).abs() <= 1e-6 && (scale.y - scale.z).abs() <= 1e-6;
	let scale2 = scale * scale;
	let inv_scale2 = inv_scale * inv_scale;
	let unweighted_pos = (origin * inv_scale + centre).to_array();
	folded.clear();
	folded.extend(matrices.iter().map(|m| fold_bone(m, scale, inv_scale, scaled_centre)));
	let folded_slice = folded.as_slice();
	let all_used = source.used_bits.is_empty();
	let (low, high) = if allow_par && source.used.len() >= 4096 {
		vertices
			.par_chunks_mut(1024)
			.enumerate()
			.map(|(chunk, slice)| {
				let base = chunk * 1024;
				let (mut low, mut high) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
				for (offset, vertex) in slice.iter_mut().enumerate() {
					let index = base + offset;
					if all_used || ((source.used_bits[index >> 6] >> (index & 63)) & 1) != 0 {
						skin_vertex(vertex, source.weights[index], source.joints[index], folded_slice, centre, unweighted_pos, uniform_scale, scale2, inv_scale2);
						let pos = Vec3::from(vertex.position);
						low = low.min(pos);
						high = high.max(pos);
					}
				}
				(low, high)
			})
			.reduce(|| (Vec3::INFINITY, Vec3::NEG_INFINITY), |(a_l, a_h), (b_l, b_h)| (a_l.min(b_l), a_h.max(b_h)))
	} else if all_used {
		let (mut low, mut high) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
		for ((vertex, &weights), &joints) in vertices.iter_mut().zip(&source.weights).zip(&source.joints) {
			skin_vertex(vertex, weights, joints, folded_slice, centre, unweighted_pos, uniform_scale, scale2, inv_scale2);
			let pos = Vec3::from(vertex.position);
			low = low.min(pos);
			high = high.max(pos);
		}
		(low, high)
	} else {
		let (mut low, mut high) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
		for &index in &source.used {
			let index = index as usize;
			let vertex = &mut vertices[index];
			skin_vertex(vertex, source.weights[index], source.joints[index], folded_slice, centre, unweighted_pos, uniform_scale, scale2, inv_scale2);
			let pos = Vec3::from(vertex.position);
			low = low.min(pos);
			high = high.max(pos);
		}
		(low, high)
	};
	(low.x <= high.x).then_some((low, high))
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn apply_skin_from(src: &Vertex, dst: &mut Vertex, linear: Mat3A, translation: Vec3A, centre: Vec3A, uniform_scale: bool, scale2: Vec3A, inv_scale2: Vec3A) {
	dst.position = (linear * Vec3A::from(src.position) + translation + centre).to_array();
	let n = Vec3A::from(src.normal);
	let normal = if uniform_scale { linear * n } else { scale2 * (linear * (n * inv_scale2)) };
	dst.normal = normal.normalize_or_zero().to_array();
	dst.uv = src.uv;
	let tangent = (linear * Vec3A::new(src.tangent[0], src.tangent[1], src.tangent[2])).normalize_or_zero();
	dst.tangent = [tangent.x, tangent.y, tangent.z, src.tangent[3]];
	dst.color = src.color;
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn skin_vertex_from(src: &Vertex, dst: &mut Vertex, weights: [f32; 4], joints: [u16; 4], folded: &[Affine3A], centre: Vec3A, unweighted_pos: [f32; 3], uniform_scale: bool, scale2: Vec3A, inv_scale2: Vec3A) {
	let w0 = weights[0];
	let w1 = weights[1];
	let w2 = weights[2];
	let w3 = weights[3];
	if w0 == 1.0 && w1 == 0.0 && w2 == 0.0 && w3 == 0.0 {
		let m = &folded[joints[0] as usize];
		apply_skin_from(src, dst, m.matrix3, m.translation, centre, uniform_scale, scale2, inv_scale2);
		return;
	}
	if w2 == 0.0 && w3 == 0.0 && w0 > 0.0 && w1 > 0.0 {
		let m0 = &folded[joints[0] as usize];
		let m1 = &folded[joints[1] as usize];
		let linear = m0.matrix3 * w0 + m1.matrix3 * w1;
		let translation = m0.translation * w0 + m1.translation * w1;
		apply_skin_from(src, dst, linear, translation, centre, uniform_scale, scale2, inv_scale2);
		return;
	}
	let mut linear = Mat3A::ZERO;
	let mut translation = Vec3A::ZERO;
	let mut total = 0.0;
	for slot in 0..4 {
		let weight = weights[slot];
		if weight > 0.0 {
			let matrix = &folded[joints[slot] as usize];
			linear += matrix.matrix3 * weight;
			translation += matrix.translation * weight;
			total += weight;
		}
	}
	if total <= 0.0 {
		*dst = *src;
		dst.position = unweighted_pos;
		return;
	}
	apply_skin_from(src, dst, linear, translation, centre, uniform_scale, scale2, inv_scale2);
}

/// Single-pass linear blend skinning directly from `source.vertices` into `vertices` (which keeps
/// unused LOD vertices permanently at bind pose), returning the posed LOD0 bounds.
fn skin_slice_from_bind_with_bounds(
	source: &SkinSource,
	matrices: &[Affine3A],
	mesh_scale: MeshScale,
	origin: Vec3A,
	allow_par: bool,
	folded: &mut Vec<Affine3A>,
	vertices: &mut [Vertex],
) -> Option<(Vec3, Vec3)> {
	let MeshScale { scale, centre } = mesh_scale;
	let inv_scale = Vec3A::ONE / scale;
	let scaled_centre = scale * centre;
	let uniform_scale = (scale.x - scale.y).abs() <= 1e-6 && (scale.y - scale.z).abs() <= 1e-6;
	let scale2 = scale * scale;
	let inv_scale2 = inv_scale * inv_scale;
	let unweighted_pos = (origin * inv_scale + centre).to_array();
	folded.clear();
	folded.extend(matrices.iter().map(|m| fold_bone(m, scale, inv_scale, scaled_centre)));
	let folded_slice = folded.as_slice();
	let all_used = source.used_bits.is_empty();
	let (low, high) = if allow_par && source.used.len() >= 4096 {
		vertices
			.par_chunks_mut(1024)
			.enumerate()
			.map(|(chunk, slice)| {
				let base = chunk * 1024;
				let (mut low, mut high) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
				for (offset, dst) in slice.iter_mut().enumerate() {
					let index = base + offset;
					if all_used || ((source.used_bits[index >> 6] >> (index & 63)) & 1) != 0 {
						skin_vertex_from(&source.vertices[index], dst, source.weights[index], source.joints[index], folded_slice, centre, unweighted_pos, uniform_scale, scale2, inv_scale2);
						let pos = Vec3::from(dst.position);
						low = low.min(pos);
						high = high.max(pos);
					}
				}
				(low, high)
			})
			.reduce(|| (Vec3::INFINITY, Vec3::NEG_INFINITY), |(a_l, a_h), (b_l, b_h)| (a_l.min(b_l), a_h.max(b_h)))
	} else if all_used {
		let (mut low, mut high) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
		for (((src, dst), &weights), &joints) in source.vertices.iter().zip(vertices.iter_mut()).zip(&source.weights).zip(&source.joints) {
			skin_vertex_from(src, dst, weights, joints, folded_slice, centre, unweighted_pos, uniform_scale, scale2, inv_scale2);
			let pos = Vec3::from(dst.position);
			low = low.min(pos);
			high = high.max(pos);
		}
		(low, high)
	} else {
		let (mut low, mut high) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
		for &index in &source.used {
			let index = index as usize;
			let dst = &mut vertices[index];
			skin_vertex_from(&source.vertices[index], dst, source.weights[index], source.joints[index], folded_slice, centre, unweighted_pos, uniform_scale, scale2, inv_scale2);
			let pos = Vec3::from(dst.position);
			low = low.min(pos);
			high = high.max(pos);
		}
		(low, high)
	};
	(low.x <= high.x).then_some((low, high))
}

/// Linear blend skinning in the part's space of the vertices LOD0 draws (the rest keep their bind
/// pose), stored back in mesh space, computing the posed LOD0 bounds in the same pass (avoiding a
/// second scan over the vertex buffer).
fn skin_with_bounds(source: &SkinSource, matrices: &[Affine3A], mesh_scale: MeshScale, origin: Vec3A) -> (Vec<Vertex>, Option<(Vec3, Vec3)>) {
	let mut vertices = source.vertices.clone();
	let mut folded = Vec::with_capacity(matrices.len());
	let drawn = skin_slice_with_bounds(source, matrices, mesh_scale, origin, true, &mut folded, &mut vertices);
	(vertices, drawn)
}

#[cfg(test)]
fn skin(source: &SkinSource, matrices: &[Affine3A], mesh_scale: MeshScale, origin: Vec3A) -> Vec<Vertex> {
	skin_with_bounds(source, matrices, mesh_scale, origin).0
}

#[cfg(test)]
mod tests {
	use glam::{Affine3A, Quat, Vec3, Vec3A};

	use super::{MeshScale, SkinBone, SkinSource, Vertex, bone_matrices, face_matrices, facs, is_identity, skin};
	use crate::scene::Skeleton;
	use crate::scene::bones::FACE_CONTROLS;

	fn vertex(position: [f32; 3], normal: [f32; 3]) -> Vertex {
		Vertex { position, normal, uv: [0.0; 2], tangent: [1.0, 0.0, 0.0, 1.0], color: [255; 4] }
	}

	/// A two-bone chain up +Y in mesh space (a root at the origin, a tip at y = 1) and vertices on
	/// the root, on the tip, half on each, and on none.
	fn chain(vertices: Vec<Vertex>, joints: Vec<[u16; 4]>, weights: Vec<[f32; 4]>) -> SkinSource {
		let used = (0..vertices.len() as u32).collect();
		SkinSource {
			vertices,
			joints,
			weights,
			bones: vec![
				SkinBone { name: "Root".into(), bind: Affine3A::IDENTITY, bind_rot_inv: glam::Mat3A::IDENTITY, parent: None },
				SkinBone { name: "Tip".into(), bind: Affine3A::from_translation(Vec3::Y), bind_rot_inv: glam::Mat3A::IDENTITY, parent: Some(0) },
			],
			used,
			used_bits: Vec::new(),
			unweighted: false,
			facs: None,
			bytes: 0,
			proof: super::StampProof::Remote,
		}
	}

	fn skeleton(bones: &[(&str, Affine3A)]) -> Skeleton {
		Skeleton { bones: bones.iter().map(|(name, world)| (std::sync::Arc::from(*name), *world)).collect(), face: None }
	}

	fn close(a: [f32; 3], b: [f32; 3]) -> bool {
		(Vec3::from(a) - Vec3::from(b)).length() < 1e-5
	}

	const UNSCALED: MeshScale = MeshScale { scale: Vec3A::ONE, centre: Vec3A::ZERO };

	/// [`chain`] whose Tip is a face bone: JawDrop moves it 0.5 down, Pucker turns it a quarter about Z.
	fn face_chain(vertices: Vec<Vertex>) -> SkinSource {
		let count = vertices.len();
		let mut source = chain(vertices, vec![[1, 0, 0, 0]; count], vec![[1.0, 0.0, 0.0, 0.0]; count]);
		let values = [[0.0, -0.5, 0.0, 0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 0.0, 0.0, 90.0]];
		source.facs = facs::Facs::parse(&facs::blob(&["Tip"], &["c_JD", "c_PK"], &[], &[], &values, true), ["Root", "Tip"].into_iter());
		source
	}

	fn face(name: &str) -> [f32; FACE_CONTROLS.len()] {
		let mut face = [0.0; FACE_CONTROLS.len()];
		face[FACE_CONTROLS.iter().position(|(known, _)| *known == name).unwrap()] = 1.0;
		face
	}

	/// A FaceControls poses its mesh's face bones in the part's space, the move scaled with the mesh (a
	/// client: a head 3 times its size opens its mouth 3 times as far), and a face bone takes that pose
	/// alone: its Bone, moved, no longer moves it (a client: a jaw Bone moved and turned changes nothing
	/// under JawDrop 1); a bone the face does not name keeps its Bone's pose.
	#[test]
	fn a_face_poses_its_face_bones_and_not_their_bones() {
		let part = Affine3A::from_translation(Vec3::new(5.0, 0.0, 0.0));
		let scale = MeshScale { scale: Vec3A::splat(2.0), centre: Vec3A::ZERO };
		let mut source = face_chain(vec![vertex([0.0, 2.0, 0.0], [1.0, 0.0, 0.0]), vertex([0.0, 0.5, 0.0], [1.0, 0.0, 0.0])]);
		source.joints[1] = [0, 0, 0, 0];
		// the Root's Bone raised 1 stud, the Tip's moved 3 studs along X
		let bones = skeleton(&[("Root", part * Affine3A::from_translation(Vec3::Y)), ("Tip", part * Affine3A::from_translation(Vec3::new(3.0, 2.0, 0.0)))]);
		let mut matrices = bone_matrices(&source.bones, &bones, &part, scale);
		face_matrices(&mut matrices, source.facs.as_ref().unwrap(), &face("JawDrop"), &source.bones, scale);
		let skinned = skin(&source, &matrices, scale, Vec3A::ZERO);
		// the tip's vertex: 4 studs up in the part, 1 down (0.5 scaled by 2); stored back in mesh space
		assert!(close(skinned[0].position, [0.0, 1.5, 0.0]), "{:?}", skinned[0].position);
		// the root's vertex goes with the root's Bone: 1 stud up in the part
		assert!(close(skinned[1].position, [0.0, 1.0, 0.0]), "{:?}", skinned[1].position);
	}

	/// On a mesh stretched to its part the face's turns stay turns, as its Bones' do (a client: a head
	/// stretched 1.6, 1, 1.3 keeps a lip corner's curl).
	#[test]
	fn a_stretched_face_keeps_its_turns() {
		let part = Affine3A::IDENTITY;
		let scale = MeshScale { scale: Vec3A::new(2.0, 1.0, 1.0), centre: Vec3A::ZERO };
		let source = face_chain(vec![vertex([1.0, 1.0, 0.0], [1.0, 0.0, 0.0])]);
		let mut matrices = bone_matrices(&source.bones, &skeleton(&[]), &part, scale);
		face_matrices(&mut matrices, source.facs.as_ref().unwrap(), &face("Pucker"), &source.bones, scale);
		let skinned = skin(&source, &matrices, scale, Vec3A::ZERO);
		// 2 studs right of the tip in the part, turned a quarter: 2 studs above it (stretched with the
		// mesh it would be 1)
		assert!(close(skinned[0].position, [0.0, 3.0, 0.0]), "{:?}", skinned[0].position);
	}

	#[test]
	fn bind_pose_is_identity() {
		let part = Affine3A::from_rotation_translation(Quat::from_rotation_y(0.7), Vec3::new(10.0, 2.0, -3.0));
		let source = chain(Vec::new(), Vec::new(), Vec::new());
		let bones = skeleton(&[("Root", part), ("Tip", part * Affine3A::from_translation(Vec3::Y))]);
		assert!(bone_matrices(&source.bones, &bones, &part, UNSCALED).iter().all(is_identity));
	}

	#[test]
	fn rotated_tip_bends_its_vertices_about_the_joint() {
		let part = Affine3A::from_translation(Vec3::new(5.0, 0.0, 0.0));
		let source = chain(
			vec![vertex([0.0, 0.5, 0.0], [1.0, 0.0, 0.0]), vertex([0.0, 2.0, 0.0], [1.0, 0.0, 0.0]), vertex([0.0, 1.0, 0.0], [1.0, 0.0, 0.0]), vertex([1.0, 1.0, 0.0], [0.0, 0.0, 1.0])],
			vec![[0, 0, 0, 0], [1, 0, 0, 0], [0, 1, 0, 0], [0; 4]],
			vec![[1.0, 0.0, 0.0, 0.0], [1.0, 0.0, 0.0, 0.0], [0.5, 0.5, 0.0, 0.0], [0.0; 4]],
		);
		let tip = part * Affine3A::from_translation(Vec3::Y) * Affine3A::from_rotation_z(std::f32::consts::FRAC_PI_2);
		let matrices = bone_matrices(&source.bones, &skeleton(&[("Root", part), ("Tip", tip)]), &part, UNSCALED);
		let skinned = skin(&source, &matrices, UNSCALED, Vec3A::new(-5.0, 0.0, 0.0));
		assert!(close(skinned[0].position, [0.0, 0.5, 0.0]));
		// one stud above the joint, turned a quarter about Z
		assert!(close(skinned[1].position, [-1.0, 1.0, 0.0]));
		assert!(close(skinned[1].normal, [0.0, 1.0, 0.0]));
		// the joint itself stays put whatever the blend
		assert!(close(skinned[2].position, [0.0, 1.0, 0.0]));
		// unweighted: on the world origin (doctor-unw), five studs left of the part
		assert!(close(skinned[3].position, [-5.0, 0.0, 0.0]));
	}

	#[test]
	fn missing_bone_follows_its_parent() {
		let part = Affine3A::IDENTITY;
		let source = chain(vec![vertex([0.0, 2.0, 0.0], [1.0, 0.0, 0.0])], vec![[1, 0, 0, 0]], vec![[1.0, 0.0, 0.0, 0.0]]);
		let root = Affine3A::from_rotation_z(std::f32::consts::FRAC_PI_2);
		let matrices = bone_matrices(&source.bones, &skeleton(&[("Root", root)]), &part, UNSCALED);
		assert!(close(skin(&source, &matrices, UNSCALED, Vec3A::ZERO)[0].position, [-2.0, 0.0, 0.0]));
		// nothing found: the bind pose
		assert!(bone_matrices(&source.bones, &skeleton(&[]), &part, UNSCALED).iter().all(is_identity));
	}

	#[test]
	fn skins_after_a_non_uniform_scale() {
		// Size / InitialSize (2, 1, 1): the tip's bind sits at (0, 1, 0) in the part, and a vertex one
		// mesh unit to its right two studs to its right; a quarter turn puts it two studs above
		let scale = MeshScale { scale: Vec3A::new(2.0, 1.0, 1.0), centre: Vec3A::ZERO };
		let part = Affine3A::IDENTITY;
		let source = chain(vec![vertex([1.0, 1.0, 0.0], [1.0, 0.0, 0.0])], vec![[1, 0, 0, 0]], vec![[1.0, 0.0, 0.0, 0.0]]);
		let tip = Affine3A::from_translation(Vec3::Y) * Affine3A::from_rotation_z(std::f32::consts::FRAC_PI_2);
		let matrices = bone_matrices(&source.bones, &skeleton(&[("Root", part), ("Tip", tip)]), &part, scale);
		let skinned = skin(&source, &matrices, scale, Vec3A::ZERO);
		// part space (0, 3, 0), stored in mesh space
		assert!(close(skinned[0].position, [0.0, 3.0, 0.0]));
		// the part's normal (1, 0, 0) turned to +Y; in mesh space a normal scales by S (still +Y)
		assert!(close(skinned[0].normal, [0.0, 1.0, 0.0]));
	}

	/// Guards stamping the local mesh URI in `Renderer::posed_mesh` (`self.skins.sources`): rewriting a
	/// local skinned `.mesh` file under the same path must reload its `SkinSource` instead of reusing
	/// the cached bind vertices / bone weights from the earlier version.
	#[test]
	fn rewriting_local_skinned_mesh_reloads_skin_source() {
		use std::sync::Arc;
		use super::Renderer;
		use crate::scene::Geometry;

		fn skinned_v4(tip_x: f32) -> Vec<u8> {
			let mut b = Vec::new();
			let u16 = |b: &mut Vec<u8>, v: u16| b.extend_from_slice(&v.to_le_bytes());
			let u32 = |b: &mut Vec<u8>, v: u32| b.extend_from_slice(&v.to_le_bytes());
			let f32 = |b: &mut Vec<u8>, v: f32| b.extend_from_slice(&v.to_le_bytes());
			let vec3 = |b: &mut Vec<u8>, v: [f32; 3]| {
				f32(b, v[0]);
				f32(b, v[1]);
				f32(b, v[2]);
			};
			let names = b"Root\0Child\0";
			b.extend_from_slice(b"version 4.01\n");
			u16(&mut b, 24);
			u16(&mut b, 3);
			u32(&mut b, 4); // num_verts
			u32(&mut b, 2); // num_faces
			u16(&mut b, 0); // num_lods
			u16(&mut b, 2); // num_bones
			u32(&mut b, names.len() as u32);
			u16(&mut b, 1); // num_subsets
			b.push(1); // num_hq_lods
			b.push(0); // unused
			// 4 vertices (40 bytes each: pos[3], norm[3], uv[2], tangent[4], color[4])
			let verts = [[0.0, 0.0, 0.0], [tip_x, 1.0, 0.0], [tip_x, 2.0, 0.0], [0.0, 2.0, 0.0]];
			for pos in verts {
				vec3(&mut b, pos);
				vec3(&mut b, [0.0, 0.0, 1.0]);
				f32(&mut b, 0.0);
				f32(&mut b, 0.0);
				b.extend_from_slice(&[254, 127, 127, 254]);
				b.extend_from_slice(&[255, 255, 255, 255]);
			}
			// 4 envelopes (8 bytes each: 4 bone slots, 4 weights): all weighted 100% to subset slot 0 (bone 1 = Child)
			for _ in 0..4 {
				b.extend_from_slice(&[0, 0, 0, 0, 255, 0, 0, 0]);
			}
			// 2 faces
			for [i0, i1, i2] in [[0u32, 1, 2], [0, 2, 3]] {
				u32(&mut b, i0);
				u32(&mut b, i1);
				u32(&mut b, i2);
			}
			// 2 bones: Root (parent 0xFFFF, pos 0), Child (parent 0, pos (0,1,0)), identity rotation
			for (name_off, parent, pos) in [(0u32, 0xFFFFu16, [0.0, 0.0, 0.0]), (5, 0, [0.0, 1.0, 0.0])] {
				u32(&mut b, name_off);
				u16(&mut b, parent);
				u16(&mut b, 0xFFFF);
				f32(&mut b, 2.0);
				vec3(&mut b, [1.0, 0.0, 0.0]);
				vec3(&mut b, [0.0, 1.0, 0.0]);
				vec3(&mut b, [0.0, 0.0, 1.0]);
				vec3(&mut b, pos);
			}
			b.extend_from_slice(names);
			// 1 subset: faces_begin=0, faces_len=2, verts_begin=0, verts_len=4, num_bones=2, table=[1, 0, 0xFFFF..]
			u32(&mut b, 0);
			u32(&mut b, 2);
			u32(&mut b, 0);
			u32(&mut b, 4);
			u32(&mut b, 2);
			let mut table = [0xFFFFu16; 26];
			table[0] = 1;
			table[1] = 0;
			for entry in table {
				u16(&mut b, entry);
			}
			b
		}

		let state = std::env::temp_dir().join(format!("r-object-skin-source-stamp-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&state);
		std::fs::create_dir_all(&state).unwrap();
		let mesh_path = state.join("rig.mesh");
		let uri = format!("file:///{}", mesh_path.display().to_string().replace('\\', "/").replace(' ', "%20"));

		let gpu = crate::render::test_gpu();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(&state) });
		let renderer = Renderer::new(gpu, assets).expect("renderer");

		let mut model = crate::scene::build::ModelBuilder::new("Rig");
		model.part(&crate::scene::build::PartSpec { name: "Body".into(), class: "MeshPart", size: Vec3::splat(2.0), ..Default::default() });
		let mut scene = crate::scene::extract::extract(&model.into_document());
		let part = Arc::make_mut(&mut scene.parts[0]);
		part.geometry = Geometry::MeshPart { mesh: uri.clone(), initial_size: Vec3::splat(2.0), fidelity: 0 };
		// Rotate Child bone 90 degrees about Z (moves vertex (tip_x, 1, 0) to (0, 1 + tip_x, 0)).
		part.skeleton = Some(Arc::new(skeleton(&[
			("Root", Affine3A::IDENTITY),
			("Child", Affine3A::from_translation(Vec3::Y) * Affine3A::from_rotation_z(std::f32::consts::FRAC_PI_2)),
		])));

		std::fs::write(&mesh_path, skinned_v4(1.0)).unwrap();
		let bind_a = renderer.load_mesh(&uri).unwrap();
		let (posed_a, _, _) = renderer.skinned(part, (bind_a, Affine3A::IDENTITY, false), None);

		std::fs::write(&mesh_path, skinned_v4(5.0)).unwrap();
		let bind_b = renderer.load_mesh(&uri).unwrap();
		let (posed_b, _, _) = renderer.skinned(part, (bind_b, Affine3A::IDENTITY, false), None);

		assert!(
			(posed_b.drawn.1.y - posed_a.drawn.1.y).abs() > 2.0,
			"rewriting local skinned mesh must reload SkinSource (drawn_a={:?}, drawn_b={:?})",
			posed_a.drawn,
			posed_b.drawn
		);
		drop(renderer);
		let _ = std::fs::remove_dir_all(&state);
	}

	#[test]
	fn skin_live_pose_into_matches_skin_with_bounds_and_skips_unchanged() {
		let part = Affine3A::from_rotation_translation(Quat::from_rotation_y(0.45), Vec3::new(3.0, -2.0, 5.0));
		let local = Affine3A::from_scale_rotation_translation(Vec3::new(2.0, 1.5, 0.75), Quat::IDENTITY, Vec3::new(0.2, -0.3, 0.1));
		let mesh_scale = MeshScale::of(&local).expect("diagonal local");
		let source = chain(
			vec![
				vertex([0.0, 0.5, 0.0], [1.0, 0.0, 0.0]),
				vertex([0.5, 2.0, 0.25], [0.0, 1.0, 0.0]),
				vertex([0.25, 1.0, -0.5], [0.0, 0.0, 1.0]),
				vertex([1.0, 1.0, 0.0], [1.0, 0.0, 0.0]),
			],
			vec![[0, 0, 0, 0], [1, 0, 0, 0], [0, 1, 0, 0], [0; 4]],
			vec![[1.0, 0.0, 0.0, 0.0], [0.25, 0.75, 0.0, 0.0], [0.6, 0.4, 0.0, 0.0], [0.0; 4]],
		);
		let tip = part * Affine3A::from_translation(Vec3::Y) * Affine3A::from_rotation_z(0.6);
		let skel = skeleton(&[("Root", part), ("Tip", tip)]);
		let matrices = bone_matrices(&source.bones, &skel, &part, mesh_scale);
		let origin = part.inverse().translation;
		let (expected_verts, expected_drawn) = super::skin_with_bounds(&source, &matrices, mesh_scale, origin);

		let mut out = vec![bytemuck::Zeroable::zeroed(); source.vertices.len()];
		let first = super::skin_live_pose_into(&source, &skel, &part, &local, None, false, &mut out);
		let pose = match first {
			super::SkinLiveOutcome::Updated { pose, drawn, .. } => {
				assert_eq!(drawn, expected_drawn);
				assert_eq!(bytemuck::cast_slice::<_, u8>(&out), bytemuck::cast_slice::<_, u8>(&expected_verts));
				pose
			}
			_ => panic!("expected Updated"),
		};
		// Same pose hash -> must return Unchanged without touching `out`.
		let second = super::skin_live_pose_into(&source, &skel, &part, &local, Some(pose), false, &mut out);
		assert!(matches!(second, super::SkinLiveOutcome::Unchanged));

		// Empty skeleton (bind pose) -> must return BindPose.
		let empty_skel = skeleton(&[]);
		let third = super::skin_live_pose_into(&source, &empty_skel, &part, &local, Some(pose), false, &mut out);
		assert!(matches!(third, super::SkinLiveOutcome::BindPose));
	}
}
