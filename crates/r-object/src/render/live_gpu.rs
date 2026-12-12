//! Persistent live-frame GPU scene fast path (`LiveGpuCache`), O(dirty) transform-only part
//! patching, incremental bit-exact framing bounds, zero-alloc effect signature check, and
//! conservative frustum pre-filtering for particle simulation.
//!
//! Gated by `gpu_scene::enabled()` (`R_OBJECT_GPU_SCENE=0` restores full per-frame `prepare_geometry`).

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Result, anyhow};
use bytemuck::Zeroable;
use glam::{Affine3A, Mat4, Vec3, Vec3A};
use parking_lot::Mutex;

use super::culling::{Bounds, Frustum, hollow_in};
use super::gpu_scene::{self, GpuScene, InstanceSlot, SlotBounds};
use super::highlights::PreparedHighlights;
use super::ids::IdPipelines;
use super::{
	ClipKept, DrawItem, EffectBindings, GPU_FULL, InstanceData, LightData, MaterialKey, ORGANIC_NOISE, PartContext, PartInput, PartMaterial, PartMesh, Renderer,
	TEX_DECAL, TEX_DECAL_FACE_ONLY, TEX_DECAL_MESH_UV, TEX_DECAL_TILED, TEX_ORGANIC, TextureUse, ViewRequest, grid_sun_for, light_grid_enabled, lightgrid, names_local_file,
	particles, prepared, residency, resources, reuse, sort_point, surface_groups, transcode, transformed_bounds,
};
use crate::scene::particles::ParticleEmitter;
use crate::scene::{Highlight, Part, Scene};
use super::RenderStats;

/// Per-clip cache of [`PreparedHighlights`] so unchanged Highlights do not allocate a new GPU id
/// buffer and bind group every frame.
pub(super) struct CachedHighlights {
	styles: Vec<Highlight>,
	part_draws: Vec<Option<(u32, usize)>>,
	instance_count: usize,
	prepared: Option<Arc<PreparedHighlights>>,
}

impl CachedHighlights {
	pub(super) fn get_or_build(
		slot: &mut Option<Self>,
		device: &wgpu::Device,
		pipelines: &IdPipelines,
		highlights: &[Highlight],
		part_draws: &[Option<(u32, usize)>],
		instance_count: usize,
	) -> Option<Arc<PreparedHighlights>> {
		let capped = &highlights[..highlights.len().min(255)];
		if let Some(cached) = slot.as_ref()
			&& cached.instance_count == instance_count
			&& cached.styles == capped
		{
			let mut cursor = 0usize;
			let mut draws_match = true;
			'outer: for h in capped {
				for &part in &h.parts {
					let current = part_draws.get(part).copied().flatten();
					if cached.part_draws.get(cursor).copied().flatten() != current {
						draws_match = false;
						break 'outer;
					}
					cursor += 1;
				}
			}
			if draws_match && cursor == cached.part_draws.len() {
				return cached.prepared.clone();
			}
		}
		let mut sig = Vec::new();
		for h in capped {
			for &part in &h.parts {
				sig.push(part_draws.get(part).copied().flatten());
			}
		}
		let prepared = PreparedHighlights::new(device, pipelines, highlights, part_draws, instance_count).map(Arc::new);
		*slot = Some(Self { styles: capped.to_vec(), part_draws: sig, instance_count, prepared: prepared.clone() });
		prepared
	}
}

/// Hold window for permanent/stand-in asset failures on live views (matches `resources::FAILURE_TTL`).
const LIVE_RETRY_WINDOW: std::time::Duration = std::time::Duration::from_secs(30);

/// The groups of the emitters that read one texture, by their detail's and warp's textures.
type ParticleGroupEntries = Vec<(Option<String>, Option<String>, particles::ParticleGroup)>;
/// An emitter's textures (its own, its detail's, its warp's) and its `first_pack`.
type ParticleKey = (Option<String>, Option<String>, Option<String>, bool);
type BeamGroupEntry = (Option<Arc<wgpu::BindGroup>>, Option<String>);

fn particle_key(emitter: &ParticleEmitter) -> ParticleKey {
	let (detail, warp) = emitter.layer_textures();
	(emitter.texture.clone(), detail.map(str::to_string), warp.map(str::to_string), emitter.first_pack)
}

fn same_particle_key(emitter: &ParticleEmitter, key: &ParticleKey) -> bool {
	let (detail, warp) = emitter.layer_textures();
	emitter.first_pack == key.3 && emitter.texture.as_deref() == key.0.as_deref() && detail == key.1.as_deref() && warp == key.2.as_deref()
}

/// Whether one of an emitter's textures is a local file (whose stamp only the full `effect_hash` checks).
fn particle_reads_local_file(emitter: &ParticleEmitter) -> bool {
	let (detail, warp) = emitter.layer_textures();
	[emitter.texture.as_deref(), detail, warp].into_iter().flatten().any(|uri| !is_remote_uri_fast(uri) && names_local_file(uri))
}

/// Zero-alloc fast check + per-URI bind-group cache for `ClipKept::effects_fast` when no effect
/// references a local file.
pub(super) struct FastEffectBindings {
	pub sig: (u64, u64, usize, usize, usize),
	pub levels_version: u64,
	pub all_base_zero: bool,
	pub offline_view: bool,
	pub live_retry: Option<(Instant, u64)>,
	pub bindings: Arc<EffectBindings>,
	particle_keys: Vec<ParticleKey>,
	beam_keys: Vec<Option<String>>,
	trail_keys: Vec<Option<String>>,
	particle_missing: Vec<bool>,
	beam_missing: Vec<bool>,
	trail_missing: Vec<bool>,
	particle_none: [ParticleGroupEntries; 2],
	particle_uri: [HashMap<String, ParticleGroupEntries>; 2],
	beam_none: Option<BeamGroupEntry>,
	beam_uri: HashMap<String, BeamGroupEntry>,
	trail_none: Option<BeamGroupEntry>,
	trail_uri: HashMap<String, BeamGroupEntry>,
	held: Vec<(Arc<resources::GpuTexture>, wgpu::TextureView)>,
}

impl FastEffectBindings {
	/// The cached group of an emitter with these textures and `first_pack`.
	fn particle_entry(&self, emitter: &ParticleEmitter) -> Option<&particles::ParticleGroup> {
		let pack = usize::from(emitter.first_pack);
		let entries = match emitter.texture.as_deref() {
			None => &self.particle_none[pack],
			Some(uri) => self.particle_uri[pack].get(uri)?,
		};
		let (detail, warp) = emitter.layer_textures();
		entries.iter().find(|(d, w, _)| d.as_deref() == detail && w.as_deref() == warp).map(|(_, _, entry)| entry)
	}

	fn retry_holds(&self, now: Instant, dropped: u64) -> bool {
		let retry_ok = self.bindings.retry.is_none_or(|retry| retry.holds(now, dropped));
		let live_ok = self.live_retry.is_none_or(|(until, was_dropped)| now < until && dropped == was_dropped);
		retry_ok && live_ok
	}

	/// O(effects) zero-hash, zero-alloc incremental reuse: returns cached `EffectBindings` directly
	/// when all effect URIs match, patches ONLY changed indices in place via `Arc::make_mut` when
	/// lengths match and all changed URIs are cached (zero `HashSet`/vec allocations), or assembles
	/// from cached per-URI bind groups when lengths change. Returns `None` if any URI is a local
	/// file or unseen in the per-URI cache.
	pub(super) fn try_reuse_fast(
		&mut self,
		scene: &Scene,
		levels_now: u64,
		offline_view: bool,
		now: Instant,
		dropped: u64,
	) -> Option<Arc<EffectBindings>> {
		// Once every held effect texture is at base level 0 (`load_whole_in`), its `TextureView`
		// is permanently immutable, so unrelated material textures bumping global `levels_version`
		// never invalidate these effect bind groups.
		if (!self.all_base_zero && self.levels_version != levels_now)
			|| self.offline_view != offline_view
			|| (self.bindings.offline_only && !offline_view)
			|| !self.retry_holds(now, dropped)
		{
			return None;
		}
		// Super-fast in-place path when counts match: zero hashing/allocations even if other unchanged
		// effects have missing-texture warnings, as long as changed slots neither had nor add warnings.
		if scene.particles.len() == self.particle_keys.len()
			&& scene.beams.len() == self.beam_keys.len()
			&& scene.trails.len() == self.trail_keys.len()
		{
			let mut changed_p: Vec<(usize, particles::ParticleGroup)> = Vec::new();
			let mut changed_b: Vec<(usize, Option<Arc<wgpu::BindGroup>>)> = Vec::new();
			let mut changed_t: Vec<(usize, Option<Arc<wgpu::BindGroup>>)> = Vec::new();
			let mut fell_back_missing = false;

			for (i, (emitter, key)) in scene.particles.iter().zip(&self.particle_keys).enumerate() {
				if same_particle_key(emitter, key) {
					continue;
				}
				if particle_reads_local_file(emitter) {
					return None;
				}
				let entry = self.particle_entry(emitter)?;
				if self.particle_missing[i] || !entry.reasons.is_empty() {
					fell_back_missing = true;
					break;
				}
				changed_p.push((i, entry.clone()));
			}
			if !fell_back_missing {
				for (i, (beam, prev_uri)) in scene.beams.iter().zip(&self.beam_keys).enumerate() {
					if beam.texture.as_deref() == prev_uri.as_deref() {
						continue;
					}
					if let Some(uri) = beam.texture.as_deref()
						&& !is_remote_uri_fast(uri)
						&& names_local_file(uri)
					{
						return None;
					}
					let entry = match beam.texture.as_deref() {
						None => self.beam_none.as_ref()?,
						Some(uri) => self.beam_uri.get(uri)?,
					};
					if self.beam_missing[i] || entry.1.is_some() {
						fell_back_missing = true;
						break;
					}
					changed_b.push((i, entry.0.clone()));
				}
			}
			if !fell_back_missing {
				for (i, (trail, prev_uri)) in scene.trails.iter().zip(&self.trail_keys).enumerate() {
					if trail.texture.as_deref() == prev_uri.as_deref() {
						continue;
					}
					if let Some(uri) = trail.texture.as_deref()
						&& !is_remote_uri_fast(uri)
						&& names_local_file(uri)
					{
						return None;
					}
					let entry = match trail.texture.as_deref() {
						None => self.trail_none.as_ref()?,
						Some(uri) => self.trail_uri.get(uri)?,
					};
					if self.trail_missing[i] || entry.1.is_some() {
						fell_back_missing = true;
						break;
					}
					changed_t.push((i, entry.0.clone()));
				}
			}
			if !fell_back_missing {
				if changed_p.is_empty() && changed_b.is_empty() && changed_t.is_empty() {
					return Some(self.bindings.clone());
				}
				let bindings = Arc::make_mut(&mut self.bindings);
				bindings.hash = 0;
				bindings.held.clear();
				self.sig = (0, 0, usize::MAX, usize::MAX, usize::MAX);
				for (i, val) in changed_p {
					bindings.particles[i] = val;
					self.particle_keys[i] = particle_key(&scene.particles[i]);
				}
				for (i, val) in changed_b {
					bindings.beams[i] = val;
					self.beam_keys[i] = scene.beams[i].texture.clone();
				}
				for (i, val) in changed_t {
					bindings.trails[i] = val;
					self.trail_keys[i] = scene.trails[i].texture.clone();
				}
				return Some(self.bindings.clone());
			}
		}

		// Length changed or missing-asset entries present: verify no local files and assemble from cached maps.
		let sig = effect_fast_signature(scene)?;
		if self.sig == sig
			&& scene.particles.len() == self.particle_keys.len()
			&& scene.beams.len() == self.beam_keys.len()
			&& scene.trails.len() == self.trail_keys.len()
		{
			return Some(self.bindings.clone());
		}
		let mut particles = Vec::with_capacity(scene.particles.len());
		let mut beams = Vec::with_capacity(scene.beams.len());
		let mut trails = Vec::with_capacity(scene.trails.len());
		let mut missing = Vec::new();
		// each texture's reason once, however many emitters and groups share it, as a fresh render reports it
		let mut reported_p: std::collections::HashSet<&particles::LoadedAs> = std::collections::HashSet::new();
		let mut reported_b: std::collections::HashSet<Option<&str>> = std::collections::HashSet::new();
		let mut reported_t: std::collections::HashSet<Option<&str>> = std::collections::HashSet::new();

		let mut particle_missing = Vec::with_capacity(scene.particles.len());
		let mut beam_missing = Vec::with_capacity(scene.beams.len());
		let mut trail_missing = Vec::with_capacity(scene.trails.len());
		for emitter in &scene.particles {
			let entry = self.particle_entry(emitter)?;
			particle_missing.push(!entry.reasons.is_empty());
			for (_, why) in entry.reasons.iter().filter(|(loaded_as, _)| reported_p.insert(loaded_as)) {
				missing.push(format!("{}: {why}", emitter.path));
			}
			particles.push(entry.clone());
		}
		for beam in &scene.beams {
			let entry = match beam.texture.as_deref() {
				None => self.beam_none.as_ref()?,
				Some(uri) => self.beam_uri.get(uri)?,
			};
			beam_missing.push(entry.1.is_some());
			if let Some(why) = &entry.1
				&& reported_b.insert(beam.texture.as_deref())
			{
				missing.push(format!("{}: {why}", beam.path));
			}
			beams.push(entry.0.clone());
		}
		for trail in &scene.trails {
			let entry = match trail.texture.as_deref() {
				None => self.trail_none.as_ref()?,
				Some(uri) => self.trail_uri.get(uri)?,
			};
			trail_missing.push(entry.1.is_some());
			if let Some(why) = &entry.1
				&& reported_t.insert(trail.texture.as_deref())
			{
				missing.push(format!("{}: {why}", trail.path));
			}
			trails.push(entry.0.clone());
		}

		let made = Arc::new(EffectBindings {
			hash: 0,
			held: Vec::new(),
			particles,
			beams,
			trails,
			missing,
			retry: self.bindings.retry,
			offline_only: self.bindings.offline_only,
		});
		self.sig = sig;
		self.particle_keys = scene.particles.iter().map(particle_key).collect();
		self.beam_keys = scene.beams.iter().map(|b| b.texture.clone()).collect();
		self.trail_keys = scene.trails.iter().map(|t| t.texture.clone()).collect();
		self.particle_missing = particle_missing;
		self.beam_missing = beam_missing;
		self.trail_missing = trail_missing;
		self.bindings = made.clone();
		Some(made)
	}

	/// Merges a freshly built [`EffectBindings`] into the per-clip fast cache, retaining previously
	/// seen per-URI bind groups while `levels_version` and `offline_view` hold.
	#[allow(clippy::too_many_arguments)]
	pub(super) fn merge_into(
		slot: &mut Option<Self>,
		scene: &Scene,
		sig: (u64, u64, usize, usize, usize),
		levels_version: u64,
		offline_view: bool,
		live_retry: Option<(Instant, u64)>,
		bindings: Arc<EffectBindings>,
		loaded_by_uri: Option<&HashMap<String, Arc<resources::GpuTexture>>>,
	) {
		let bindings_base_zero = bindings.held.iter().all(|(tex, _)| tex.held().is_some_and(|h| h.base == 0));
		let reuse_maps = slot.as_ref().is_some_and(|prev| prev.offline_view == offline_view && (prev.all_base_zero || prev.levels_version == levels_version));
		let particle_keys: Vec<ParticleKey> = scene.particles.iter().map(particle_key).collect();
		let beam_keys: Vec<Option<String>> = scene.beams.iter().map(|b| b.texture.clone()).collect();
		let trail_keys: Vec<Option<String>> = scene.trails.iter().map(|t| t.texture.clone()).collect();
		let fast = if reuse_maps {
			let fast = slot.as_mut().expect("checked above");
			fast.sig = sig;
			fast.levels_version = levels_version;
			fast.all_base_zero &= bindings_base_zero;
			fast.live_retry = live_retry;
			fast.bindings = bindings.clone();
			fast.particle_keys = particle_keys;
			fast.beam_keys = beam_keys;
			fast.trail_keys = trail_keys;
			fast.particle_missing.clear();
			fast.beam_missing.clear();
			fast.trail_missing.clear();
			fast
		} else {
			*slot = Some(Self {
				sig,
				levels_version,
				all_base_zero: bindings_base_zero,
				offline_view,
				live_retry,
				bindings: bindings.clone(),
				particle_keys,
				beam_keys,
				trail_keys,
				particle_missing: Vec::with_capacity(scene.particles.len()),
				beam_missing: Vec::with_capacity(scene.beams.len()),
				trail_missing: Vec::with_capacity(scene.trails.len()),
				particle_none: [Vec::new(), Vec::new()],
				particle_uri: [HashMap::new(), HashMap::new()],
				beam_none: None,
				beam_uri: HashMap::new(),
				trail_none: None,
				trail_uri: HashMap::new(),
				held: Vec::new(),
			});
			slot.as_mut().expect("just inserted")
		};

		// Keep any newly held textures alive for the clip so cached BindGroups stay backed.
		for (tex, view) in &bindings.held {
			if !fast.held.iter().any(|(existing, _)| existing.id == tex.id) {
				fast.held.push((tex.clone(), view.clone()));
			}
		}

		let find_reason = |path: &str, fallback: &str| -> String {
			let prefix = format!("{path}: ");
			bindings
				.missing
				.iter()
				.find_map(|line| line.strip_prefix(&prefix).map(str::to_string))
				.unwrap_or_else(|| fallback.to_string())
		};

		for (emitter, group) in scene.particles.iter().zip(&bindings.particles) {
			let pack = usize::from(emitter.first_pack);
			fast.particle_missing.push(!group.reasons.is_empty());
			let (detail, warp) = emitter.layer_textures();
			let entries = match emitter.texture.as_deref() {
				None => &mut fast.particle_none[pack],
				Some(uri) => fast.particle_uri[pack].entry(uri.to_string()).or_default(),
			};
			match entries.iter_mut().find(|(d, w, _)| d.as_deref() == detail && w.as_deref() == warp) {
				Some(slot) => slot.2 = group.clone(),
				None => entries.push((detail.map(str::to_string), warp.map(str::to_string), group.clone())),
			}
		}
		for (beam, group) in scene.beams.iter().zip(&bindings.beams) {
			let reason = if group.is_none() {
				beam.texture.as_ref().map(|_| find_reason(&beam.path, "missing beam texture (not drawn)"))
			} else if let Some(loaded_map) = loaded_by_uri {
				beam.texture.as_deref().map(transcode::image_key).and_then(|key| loaded_map.get(&key)).and_then(|t| t.stand_in.as_deref().map(str::to_string))
			} else {
				None
			};
			fast.beam_missing.push(reason.is_some());
			let entry = (group.clone(), reason);
			match beam.texture.as_deref() {
				None => fast.beam_none = Some(entry),
				Some(uri) => {
					fast.beam_uri.insert(uri.to_string(), entry);
				}
			}
		}
		for (trail, group) in scene.trails.iter().zip(&bindings.trails) {
			let reason = if group.is_none() {
				trail.texture.as_ref().map(|_| find_reason(&trail.path, "missing trail texture (not drawn)"))
			} else if let Some(loaded_map) = loaded_by_uri {
				trail.texture.as_deref().map(transcode::image_key).and_then(|key| loaded_map.get(&key)).and_then(|t| t.stand_in.as_deref().map(str::to_string))
			} else {
				None
			};
			fast.trail_missing.push(reason.is_some());
			let entry = (group.clone(), reason);
			match trail.texture.as_deref() {
				None => fast.trail_none = Some(entry),
				Some(uri) => {
					fast.trail_uri.insert(uri.to_string(), entry);
				}
			}
		}
	}
}

#[inline]
fn is_remote_uri_fast(uri: &str) -> bool {
	uri.is_empty()
		|| uri.starts_with("rbxassetid://")
		|| uri.starts_with("rbxasset://")
		|| uri.starts_with("http://")
		|| uri.starts_with("https://")
		|| uri.bytes().all(|b| b.is_ascii_digit())
}

/// Computes a zero-allocation 128-bit signature of every effect's texture URI (an emitter's detail's
/// and warp's too) and `first_pack` flag in order, returning `None` if any effect names a local file
/// (so local files always run full stamp-checked `effect_hash`).
pub(super) fn effect_fast_signature(scene: &Scene) -> Option<(u64, u64, usize, usize, usize)> {
	let mut h1 = foldhash::quality::FixedState::with_seed(0x9e37_79b9_7f4a_7c15).build_hasher();
	let mut h2 = foldhash::quality::FixedState::with_seed(0xd1b5_4a32_d192_ed03).build_hasher();
	let mut feed = |uri: Option<&str>, tag: u8| -> bool {
		tag.hash(&mut h1);
		tag.hash(&mut h2);
		match uri {
			None => {
				false.hash(&mut h1);
				false.hash(&mut h2);
				true
			}
			Some(uri) => {
				if !is_remote_uri_fast(uri) && names_local_file(uri) {
					return false;
				}
				true.hash(&mut h1);
				true.hash(&mut h2);
				uri.hash(&mut h1);
				uri.hash(&mut h2);
				true
			}
		}
	};
	for emitter in &scene.particles {
		let (detail, warp) = emitter.layer_textures();
		if !feed(emitter.texture.as_deref(), 1 + u8::from(emitter.first_pack)) || !feed(detail, 5) || !feed(warp, 6) {
			return None;
		}
	}
	for beam in &scene.beams {
		if !feed(beam.texture.as_deref(), 3) {
			return None;
		}
	}
	for trail in &scene.trails {
		if !feed(trail.texture.as_deref(), 4) {
			return None;
		}
	}
	Some((h1.finish(), h2.finish(), scene.particles.len(), scene.beams.len(), scene.trails.len()))
}

use std::hash::BuildHasher;

/// Incremental cache of `Scene::framing_bounds_drawn` that updates in O(dirty) when moving parts
/// stay on the same side of the median / 90th-percentile distance quantiles and do not shrink an
/// extreme boundary, matching `Scene::framing_bounds_drawn` bit-for-bit.
pub(super) struct BoundsCache {
	middle: Vec3,
	p90_dist: f32,
	limit: f32,
	bounds: Option<(Vec3, Vec3)>,
	centers: Vec<Vec3>,
	boxes: Vec<(Vec3, Vec3)>,
}

#[inline]
fn part_world_box(part: &Part, drawn: Option<(Vec3, Vec3)>) -> (Vec3, Vec3) {
	let half = part.size * 0.5;
	let (low, high) = drawn.unwrap_or((-half, half));
	let center = Vec3::from(part.cframe.transform_point3a(Vec3A::from((low + high) * 0.5)));
	let extent = Vec3::from(part.cframe.matrix3.abs() * Vec3A::from((high - low) * 0.5));
	(center - extent, center + extent)
}

#[inline]
fn strictly_same_side(old: f32, new: f32, pivot: f32) -> bool {
	(old < pivot && new < pivot) || (old > pivot && new > pivot)
}

#[inline]
fn box_strictly_inside(inner: (Vec3, Vec3), outer: (Vec3, Vec3)) -> bool {
	inner.0.x > outer.0.x && inner.0.y > outer.0.y && inner.0.z > outer.0.z && inner.1.x < outer.1.x && inner.1.y < outer.1.y && inner.1.z < outer.1.z
}

impl BoundsCache {
	pub fn from_scene(scene: &Scene, drawn: &[Option<(Vec3, Vec3)>]) -> Self {
		let centers: Vec<Vec3> = scene.parts.iter().map(|part| Vec3::from(part.cframe.translation)).collect();
		let boxes: Vec<(Vec3, Vec3)> = scene.parts.iter().enumerate().map(|(i, part)| part_world_box(part, drawn.get(i).copied().flatten())).collect();
		if scene.parts.len() <= 8 {
			let bounds = scene.framing_bounds_drawn(drawn);
			return Self { middle: Vec3::ZERO, p90_dist: 0.0, limit: 0.0, bounds, centers, boxes };
		}
		let median = |axis: usize| {
			let mut values: Vec<f32> = centers.iter().map(|center| center[axis]).collect();
			let middle = values.len() / 2;
			*values.select_nth_unstable_by(middle, f32::total_cmp).1
		};
		let middle = Vec3::new(median(0), median(1), median(2));
		let mut distances: Vec<f32> = centers.iter().map(|center| center.distance(middle)).collect();
		let tenth = distances.len() * 9 / 10;
		let p90_dist = *distances.select_nth_unstable_by(tenth, f32::total_cmp).1;
		let limit = (p90_dist * 10.0).max(50.0);
		let mut min = Vec3::splat(f32::INFINITY);
		let mut max = Vec3::splat(f32::NEG_INFINITY);
		for (i, &(low, high)) in boxes.iter().enumerate() {
			if centers[i].distance(middle) <= limit {
				min = min.min(low);
				max = max.max(high);
			}
		}
		let bounds = if min.x <= max.x {
			Some((min, max))
		} else {
			let mut all_min = Vec3::splat(f32::INFINITY);
			let mut all_max = Vec3::splat(f32::NEG_INFINITY);
			for &(low, high) in &boxes {
				all_min = all_min.min(low);
				all_max = all_max.max(high);
			}
			(all_min.x <= all_max.x).then_some((all_min, all_max))
		};
		Self { middle, p90_dist, limit, bounds, centers, boxes }
	}

	pub fn update_dirty(&mut self, scene: &Scene, drawn: &[Option<(Vec3, Vec3)>], dirty: &[usize]) -> Option<(Vec3, Vec3)> {
		if scene.parts.len() <= 8 || scene.parts.len() != self.centers.len() || self.bounds.is_none() {
			*self = Self::from_scene(scene, drawn);
			return self.bounds;
		}
		if dirty.is_empty() {
			return self.bounds;
		}
		let (mut cur_min, mut cur_max) = self.bounds.expect("checked above");
		let mut need_rebuild = false;
		let mut updates: Vec<(usize, Vec3, (Vec3, Vec3), bool)> = Vec::with_capacity(dirty.len());
		for &pos in dirty {
			let old_center = self.centers[pos];
			let new_center = Vec3::from(scene.parts[pos].cframe.translation);
			let old_box = self.boxes[pos];
			let new_box = part_world_box(&scene.parts[pos], drawn.get(pos).copied().flatten());
			if !new_center.is_finite() || !new_box.0.is_finite() || !new_box.1.is_finite() {
				need_rebuild = true;
				break;
			}
			// Check median invariance on all 3 axes (or unchanged coordinate)
			let center_same = old_center.x.to_bits() == new_center.x.to_bits()
				&& old_center.y.to_bits() == new_center.y.to_bits()
				&& old_center.z.to_bits() == new_center.z.to_bits();
			if !center_same {
				let axis_ok = (old_center.x.to_bits() == new_center.x.to_bits() || strictly_same_side(old_center.x, new_center.x, self.middle.x))
					&& (old_center.y.to_bits() == new_center.y.to_bits() || strictly_same_side(old_center.y, new_center.y, self.middle.y))
					&& (old_center.z.to_bits() == new_center.z.to_bits() || strictly_same_side(old_center.z, new_center.z, self.middle.z));
				if !axis_ok {
					need_rebuild = true;
					break;
				}
			}
			let old_dist = old_center.distance(self.middle);
			let new_dist = new_center.distance(self.middle);
			if old_dist.to_bits() != new_dist.to_bits() && !strictly_same_side(old_dist, new_dist, self.p90_dist) {
				need_rebuild = true;
				break;
			}
			let was_in = old_dist <= self.limit;
			let now_in = new_dist <= self.limit;
			if was_in != now_in {
				need_rebuild = true;
				break;
			}
			if was_in && !box_strictly_inside(old_box, (cur_min, cur_max)) {
				// Boundary part moved: could shrink overall min/max if new_box moved inward
				if new_box.0.x > old_box.0.x
					|| new_box.0.y > old_box.0.y
					|| new_box.0.z > old_box.0.z
					|| new_box.1.x < old_box.1.x
					|| new_box.1.y < old_box.1.y
					|| new_box.1.z < old_box.1.z
				{
					need_rebuild = true;
					break;
				}
			}
			updates.push((pos, new_center, new_box, now_in));
		}
		if need_rebuild {
			*self = Self::from_scene(scene, drawn);
			return self.bounds;
		}
		for (pos, new_center, new_box, now_in) in updates {
			self.centers[pos] = new_center;
			self.boxes[pos] = new_box;
			if now_in {
				cur_min = cur_min.min(new_box.0);
				cur_max = cur_max.max(new_box.1);
			}
		}
		self.bounds = Some((cur_min, cur_max));
		self.bounds
	}
}

#[inline]
fn cframe_bits_eq(a: Affine3A, b: Affine3A) -> bool {
	let cols_eq = |u: Vec3A, v: Vec3A| u.x.to_bits() == v.x.to_bits() && u.y.to_bits() == v.y.to_bits() && u.z.to_bits() == v.z.to_bits();
	cols_eq(a.matrix3.x_axis, b.matrix3.x_axis)
		&& cols_eq(a.matrix3.y_axis, b.matrix3.y_axis)
		&& cols_eq(a.matrix3.z_axis, b.matrix3.z_axis)
		&& cols_eq(a.translation, b.translation)
}

#[inline]
fn decals_same_except_tiling(a: &[crate::scene::Decal], b: &[crate::scene::Decal]) -> bool {
	if a.len() != b.len() {
		return false;
	}
	a.iter().zip(b).all(|(x, y)| {
		x.face == y.face
			&& x.texture == y.texture
			&& x.color == y.color
			&& x.transparency.to_bits() == y.transparency.to_bits()
			&& x.z_index == y.z_index
			&& x.tiling.is_some() == y.tiling.is_some()
			&& x.uv_offset[0].to_bits() == y.uv_offset[0].to_bits()
			&& x.uv_offset[1].to_bits() == y.uv_offset[1].to_bits()
			&& x.uv_scale[0].to_bits() == y.uv_scale[0].to_bits()
			&& x.uv_scale[1].to_bits() == y.uv_scale[1].to_bits()
	})
}

#[inline]
pub(crate) fn part_lightgrid_same(a: &Part, b: &Part) -> bool {
	a.cast_shadow == b.cast_shadow
		&& a.transparency.to_bits() == b.transparency.to_bits()
		&& a.size == b.size
		&& cframe_bits_eq(a.cframe, b.cframe)
		&& a.geometry == b.geometry
}

#[inline]
pub(crate) fn part_local_filler_same(a: &Part, b: &Part) -> bool {
	part_lightgrid_same(a, b) && a.collision == b.collision
}

#[inline]
fn can_fast_patch_transparency_from_old(old_transparency: f32, new: &Part, prev: &prepared::PreparedPart, viewport: bool, flag: u8) -> bool {
	if flag & 2 != 0
		|| new.shadow_only
		|| !new.decals.is_empty()
		|| new.surface_appearance.is_some()
		|| prev.instances.len() != 1
		|| prev.draws.len() != 1
		|| prev.draws[0].shadow_cutout
	{
		return false;
	}
	let opaque = if viewport { 0.0 } else { crate::scene::opaque_transparency(new) };
	old_transparency > opaque
		&& old_transparency < 1.0
		&& new.transparency > opaque
		&& new.transparency < 1.0
		&& crate::scene::casts_shadow(old_transparency) == crate::scene::casts_shadow(new.transparency)
}

#[inline]
fn can_fast_patch_transparency(old: &Part, new: &Part, prev: &prepared::PreparedPart, viewport: bool, flag: u8) -> bool {
	can_fast_patch_transparency_from_old(old.transparency, new, prev, viewport, flag)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PartDiff {
	Same,
	Fast { cframe: bool, tiling: bool, transparency: bool },
	SkinnedPose { cframe: bool },
	Full,
}

/// Single-pass exhaustive comparison of every `Part` field (except `collision` and `referent`, which
/// do not enter `prepare_part`), classifying the diff into exact equality, fast in-place patch,
/// skinned-pose-only patch, or full re-prepare without scanning fields multiple times.
pub(crate) fn classify_part_diff(a: &Part, b: &Part) -> PartDiff {
	let Part {
		path,
		class,
		cframe,
		size,
		geometry,
		color,
		material,
		material_variant,
		transparency,
		reflectance,
		cast_shadow,
		shadow_only,
		double_sided,
		texture,
		vertex_color,
		surface_appearance,
		decals,
		surfaces,
		skeleton,
		body_part,
		composite,
		in_character,
		seed,
		collision: _,
		referent: _,
	} = a;
	let Part {
		path: b_path,
		class: b_class,
		cframe: b_cframe,
		size: b_size,
		geometry: b_geometry,
		color: b_color,
		material: b_material,
		material_variant: b_material_variant,
		transparency: b_transparency,
		reflectance: b_reflectance,
		cast_shadow: b_cast_shadow,
		shadow_only: b_shadow_only,
		double_sided: b_double_sided,
		texture: b_texture,
		vertex_color: b_vertex_color,
		surface_appearance: b_surface_appearance,
		decals: b_decals,
		surfaces: b_surfaces,
		skeleton: b_skeleton,
		body_part: b_body_part,
		composite: b_composite,
		in_character: b_in_character,
		seed: b_seed,
		collision: _,
		referent: _,
	} = b;
	let core_same = *size == *b_size
		&& *material == *b_material
		&& *color == *b_color
		&& reflectance.to_bits() == b_reflectance.to_bits()
		&& *cast_shadow == *b_cast_shadow
		&& *shadow_only == *b_shadow_only
		&& *double_sided == *b_double_sided
		&& *in_character == *b_in_character
		&& *seed == *b_seed
		&& *surfaces == *b_surfaces
		&& *body_part == *b_body_part
		&& *class == *b_class
		&& *material_variant == *b_material_variant
		&& *vertex_color == *b_vertex_color
		&& *texture == *b_texture
		&& *geometry == *b_geometry
		&& *surface_appearance == *b_surface_appearance
		&& *composite == *b_composite
		&& *path == *b_path;
	if !core_same {
		return PartDiff::Full;
	}
	let cframe_changed = !cframe_bits_eq(*cframe, *b_cframe);
	let transparency_changed = transparency.to_bits() != b_transparency.to_bits();
	let decals_exact = *decals == *b_decals;
	if skeleton.is_some() || b_skeleton.is_some() {
		if transparency_changed || !decals_exact || skeleton.is_none() || b_skeleton.is_none() {
			return PartDiff::Full;
		}
		let skel_same = match (skeleton, b_skeleton) {
			(Some(sa), Some(sb)) => Arc::ptr_eq(sa, sb) || sa == sb,
			_ => false,
		};
		if !cframe_changed && skel_same {
			return PartDiff::Same;
		}
		return PartDiff::SkinnedPose { cframe: cframe_changed };
	}
	if !cframe_changed && !transparency_changed && decals_exact {
		return PartDiff::Same;
	}
	if decals_exact {
		return PartDiff::Fast { cframe: cframe_changed, tiling: false, transparency: transparency_changed };
	}
	if !transparency_changed && decals_same_except_tiling(decals, b_decals) {
		return PartDiff::Fast { cframe: cframe_changed, tiling: true, transparency: false };
	}
	PartDiff::Full
}

fn can_fast_patch_tiling(part: &Part, prev: &prepared::PreparedPart) -> bool {
	if part.shadow_only || !prev.missing.is_empty() {
		return false;
	}
	let mut decal_insts = prev.instances.iter().filter(|inst| inst.flags[1] & TEX_DECAL != 0);
	for decal in &part.decals {
		let Some(inst) = decal_insts.next() else {
			return false;
		};
		if decal.tiling.is_some() && (inst.flags[1] & TEX_DECAL_TILED == 0 || inst.flags[2] != decal.face.min(5)) {
			return false;
		}
	}
	decal_insts.next().is_none()
}

/// Per-part cached bind mesh, skin source, and persistent GPU vertex buffer for remote live
/// skinned parts (`SkinnedPose`), avoiding per-frame cache locks, string allocations, and
/// `wgpu::Buffer` reallocations.
pub(super) struct CachedSkin {
	uri: String,
	bind: Arc<super::GpuMesh>,
	local: Affine3A,
	source: Arc<super::skinning::SkinSource>,
	vertex_buffer: wgpu::Buffer,
	scratch_verts: Vec<super::geometry::Vertex>,
	pose: Option<u64>,
	mesh: Option<Arc<super::GpuMesh>>,
}

/// Persistent GPU scene state kept across live frames on [`ClipKept`].
pub(super) struct LiveGpuCache {
	pub gpu_scene: GpuScene,
	pub no_lights: wgpu::Buffer,
	pub prev_parts: Vec<Arc<Part>>,
	pub walk_id: Option<u64>,
	pub walk_generation: u64,
	pub prev_part_uids: Vec<u64>,
	pub any_non_reusable: bool,
	pub last_materials: crate::scene::Materials,
	pub last_neon_share: f32,
	pub last_viewport: bool,
	pub last_surface_maps: bool,
	pub last_play: bool,
	pub offline_view: bool,
	pub retry: Option<prepared::Retry>,
	pub live_retry: Option<(Instant, u64)>,
	pub prev_flags: Vec<u8>,
	pub has_flags: bool,
	pub prev_kept_glass: Vec<usize>,
	pub prev_highlight_parts: Vec<usize>,
	pub reusable: Vec<bool>,
	pub had_failures: Vec<bool>,
	pub skinned_cache: Vec<Option<CachedSkin>>,
	pub skin_deferred: Vec<bool>,
	pub any_skin_deferred: bool,
	pub geometry: Arc<prepared::PreparedGeometry>,
	pub instances: Vec<InstanceData>,
	pub drawn: Vec<Option<(Vec3, Vec3)>>,
	pub offsets: Vec<(u32, u32)>,
	pub bounds_cache: BoundsCache,
	pub maps_ready: bool,
	pub maps_levels_version: u64,
	pub(super) grid: Option<Box<super::LiveGrid>>,
	pub last_grid_sun: Option<Vec3>,
	pub last_global_shadows: bool,
	pub any_organic: bool,
	pub any_detail_lobe: bool,
	pub any_missing: bool,
}

#[inline]
fn slot_from_draw(draw: &DrawItem, inst: &InstanceData, skinned: bool) -> (InstanceSlot, SlotBounds) {
	let flags = gpu_scene::draw_flags(draw, skinned);
	let (center, extent) = draw.drawn_bounds.center_extent();
	let radius = extent.length();
	let mesh_id = (Arc::as_ptr(&draw.mesh) as usize >> 4) as u32;
	let material_id = (Arc::as_ptr(&draw.material) as usize >> 4) as u32;
	let slot = InstanceSlot::from_instance(inst, material_id, mesh_id, flags, draw.instance, radius);
	let bounds = SlotBounds {
		center_radius: [center.x, center.y, center.z, radius],
		extent_pad: [extent.x, extent.y, extent.z, 0.0],
	};
	(slot, bounds)
}

impl LiveGpuCache {
	/// Seeds a fresh [`LiveGpuCache`] from the result of a full `prepare_geometry` pass, replacing
	/// `geometry.instances` and `geometry.no_lights` with the persistent [`GpuScene`] buffers before
	/// wrapping `geometry` in an `Arc` so leased frame-0 buffers return cleanly to the lease pool.
	#[allow(clippy::too_many_arguments)]
	pub fn seed(
		gpu: &super::gpu::Gpu,
		scene: &Scene,
		mut geometry: prepared::PreparedGeometry,
		mut instances: Vec<InstanceData>,
		drawn: Vec<Option<(Vec3, Vec3)>>,
		offsets: Vec<(u32, u32)>,
		neon_share: f32,
		offline_view: bool,
		retry: Option<prepared::Retry>,
		dropped_failures: u64,
		flags: Vec<u8>,
		mut reusable: Vec<bool>,
		had_failures: Vec<bool>,
		maps_ready: bool,
		last_grid_sun: Option<Vec3>,
	) -> (Self, Arc<prepared::PreparedGeometry>) {
		// Within a single live clip's `LiveGpuCache`, stable live skinned parts whose slot index
		// has not shifted keep their posed vertex buffer valid until their pose changes.
		for (pos, part) in scene.parts.iter().enumerate() {
			if part.skeleton.is_some() && !had_failures[pos] {
				reusable[pos] = true;
			}
		}
		let mut gpu_scene = GpuScene::new();
		gpu_scene.clusters.rebuild(&mut instances);
		gpu_scene.dirty_instances.mark_range(0..instances.len());
		let instance_buffer = gpu_scene.sync_instances(gpu, &instances);
		for (draw_idx, draw) in geometry.draws.iter().enumerate() {
			let inst = &instances[draw.instance as usize];
			let part_idx = geometry.draw_parts[draw_idx] as usize;
			let skinned = scene.parts.get(part_idx).is_some_and(|p| p.skeleton.is_some());
			let (slot, bounds) = slot_from_draw(draw, inst, skinned);
			gpu_scene.write_slot(draw_idx, slot, bounds);
		}
		gpu_scene.truncate_slots(geometry.draws.len());
		let no_lights = gpu.device.create_buffer(&wgpu::BufferDescriptor {
			label: Some("gpu_scene no lights"),
			size: std::mem::size_of::<LightData>() as u64,
			usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
			mapped_at_creation: false,
		});
		gpu.queue.write_buffer(&no_lights, 0, bytemuck::bytes_of(&LightData::zeroed()));
		geometry.instances = instance_buffer;
		geometry.no_lights = no_lights.clone();
		let has_flags = flags.iter().any(|&f| f != 0);
		let any_organic = geometry.parts.iter().any(|p| p.organic);
		let any_detail_lobe = !scene.materials.use_2022 && instances.iter().any(|inst| inst.lobe[2] > 0.0);
		let any_missing = had_failures.iter().any(|&f| f);
		let live_retry = (any_missing && retry.is_none() && !offline_view).then(|| (Instant::now() + LIVE_RETRY_WINDOW, dropped_failures));
		let bounds_cache = BoundsCache::from_scene(scene, &drawn);
		let last_surface_maps = geometry.surface_maps.is_some();
		let geometry = Arc::new(geometry);
		let prev_highlight_parts: Vec<usize> = scene.highlights.iter().flat_map(|h| h.parts.iter().copied()).collect();
		let skinned_cache: Vec<Option<CachedSkin>> = (0..scene.parts.len()).map(|_| None).collect();
		let any_non_reusable = reusable.iter().any(|&r| !r);
		let (walk_id, walk_generation, prev_part_uids, prev_parts) = match scene.live_edits.0.as_ref() {
			Some(edits) if edits.part_uids.len() == scene.parts.len() => (Some(edits.walk_id), edits.generation, edits.part_uids.clone(), Vec::new()),
			_ => (None, 0, Vec::new(), scene.parts.clone()),
		};
		let cache = Self {
			gpu_scene,
			no_lights,
			prev_parts,
			walk_id,
			walk_generation,
			prev_part_uids,
			any_non_reusable,
			last_materials: scene.materials.clone(),
			last_neon_share: neon_share,
			last_viewport: scene.environment.viewport.is_some(),
			last_surface_maps,
			last_play: scene.play,
			offline_view,
			retry,
			live_retry,
			prev_flags: flags,
			has_flags,
			prev_kept_glass: scene.kept_glass.clone(),
			prev_highlight_parts,
			reusable,
			had_failures,
			skinned_cache,
			skin_deferred: vec![false; scene.parts.len()],
			any_skin_deferred: false,
			geometry: geometry.clone(),
			instances,
			drawn,
			offsets,
			bounds_cache,
			maps_ready,
			maps_levels_version: resources::levels_version(),
			grid: None,
			last_grid_sun,
			last_global_shadows: scene.environment.global_shadows,
			any_organic,
			any_detail_lobe,
			any_missing,
		};
		(cache, geometry)
	}
}

/// Applies an O(1) in-place transform, tiled-`Texture` offset, and/or in-bucket transparency patch
/// directly on `part_arc` via `Arc::make_mut` (zero heap allocations when uniquely owned).
/// Preserves `PreparedPart::id` when only decal tiling changed (so `KeptShadows` does not invalidate
/// static shadow maps), and bumps `PreparedPart::id` whenever `cframe` changed.
#[allow(clippy::too_many_arguments)]
fn patch_part_transform_in_place(
	part: &Part,
	part_arc: &mut Arc<prepared::PreparedPart>,
	instances: &mut [InstanceData],
	draws: &mut [DrawItem],
	first_inst: usize,
	first_draw: usize,
	cframe_changed: bool,
	tiling_changed: bool,
	transparency_changed: bool,
	gpu_scene: &mut GpuScene,
	dirty_inst_indices: &mut Vec<usize>,
) {
	let prev = Arc::make_mut(part_arc);
	if cframe_changed {
		prev.id = prepared::PreparedPart::next_id();
	}
	if prev.instances.is_empty() && prev.draws.is_empty() {
		return;
	}

	if cframe_changed {
		let world = part.cframe * prev.local;
		let projection_box = part.cframe * prev.box_local;
		let model = Mat4::from(world).to_cols_array_2d();
		let normal_matrix = Mat4::from_mat3(glam::Mat3::from(world.matrix3).inverse().transpose()).to_cols_array_2d();
		let part_inverse = Mat4::from(projection_box).inverse().to_cols_array_2d();
		let sort_center = sort_point(part);
		let (low, high) = prev.mesh_bounds;
		let scale = world.matrix3.x_axis.length().max(world.matrix3.y_axis.length()).max(world.matrix3.z_axis.length());
		let main_bound = (world.transform_point3((low + high) * 0.5), (high - low).length() * 0.5 * scale);
		let decal_bound = (Vec3::from(part.cframe.translation), 0.0);

		for (local_i, inst) in prev.instances.iter_mut().enumerate() {
			inst.model = model;
			inst.normal_matrix = normal_matrix;
			inst.part_inverse = part_inverse;
			let global_i = first_inst + local_i;
			instances[global_i].model = model;
			instances[global_i].normal_matrix = normal_matrix;
			instances[global_i].part_inverse = part_inverse;
			gpu_scene.dirty_instances.mark(global_i);
			dirty_inst_indices.push(global_i);
		}
		for (local_d, draw) in prev.draws.iter_mut().enumerate() {
			let drawn_bounds = Bounds::new(draw.mesh.drawn, world);
			let hollow = hollow_in(draw.mesh.hollow, world);
			let bound = if draw.decal { decal_bound } else { main_bound };
			draw.center = sort_center;
			draw.bound = bound;
			draw.drawn_bounds = drawn_bounds;
			draw.hollow = hollow;
			let global_d = first_draw + local_d;
			let gdraw = &mut draws[global_d];
			gdraw.center = sort_center;
			gdraw.bound = bound;
			gdraw.drawn_bounds = drawn_bounds;
			gdraw.hollow = hollow;
			let (slot, sbounds) = slot_from_draw(gdraw, &instances[gdraw.instance as usize], false);
			gpu_scene.write_slot(global_d, slot, sbounds);
		}
	}

	if tiling_changed {
		let mut decal_iter = part.decals.iter();
		for (local_i, inst) in prev.instances.iter_mut().enumerate() {
			if inst.flags[1] & TEX_DECAL == 0 {
				continue;
			}
			let Some(decal) = decal_iter.next() else {
				break;
			};
			if let Some(t) = &decal.tiling {
				let mesh_uv = (inst.flags[1] & TEX_DECAL_MESH_UV != 0) && (inst.flags[1] & TEX_DECAL_FACE_ONLY == 0);
				let head = if mesh_uv { glam::Vec2::new(part.size.x.min(part.size.z), part.size.y).max(glam::Vec2::splat(1e-4)) } else { glam::Vec2::ONE };
				let tiling = [t.studs_per_tile_u / head.x, t.studs_per_tile_v / head.y, t.offset_studs_u / head.x, t.offset_studs_v / head.y];
				inst.tiling = tiling;
				let global_i = first_inst + local_i;
				instances[global_i].tiling = tiling;
				gpu_scene.dirty_instances.mark(global_i);
			}
		}
	}

	if transparency_changed {
		let opacity = 1.0 - part.transparency;
		let inst = &mut prev.instances[0];
		inst.color[3] = opacity;
		inst.texture[2] = opacity;
		instances[first_inst].color[3] = opacity;
		instances[first_inst].texture[2] = opacity;
		gpu_scene.dirty_instances.mark(first_inst);
		if !cframe_changed {
			let (slot, sbounds) = slot_from_draw(&draws[first_draw], &instances[first_inst], false);
			gpu_scene.write_slot(first_draw, slot, sbounds);
		}
	}
}

/// Conservative frustum pre-filter for live particle simulation: returns `Some(ahead)` where
/// emitters whose conservative world bounding box lies completely outside every view's frustum
/// skip `particles::simulate` (`Vec::new()`), while all potentially visible emitters run the
/// exact cached simulation + precomputation in one parallel rayon pass. Produces 0 px diff.
pub(super) fn frustum_prepare_particles(
	scene: &Scene,
	groups: &[particles::ParticleGroup],
	views: &[ViewRequest],
	bounds: Option<(Vec3, Vec3)>,
	sim_cache: &Mutex<particles::LiveParticleSimCache>,
) -> Option<particles::PreparedParticles> {
	if views.is_empty() || scene.particles.is_empty() {
		return None;
	}
	let frustums: Vec<Frustum> = views
		.iter()
		.map(|view| {
			let camera = view.camera.place(bounds, view.width.max(1), view.height.max(1));
			let aspect = view.width.max(1) as f32 / view.height.max(1) as f32;
			Frustum::new(camera.view_projection(aspect))
		})
		.collect();
	let mut cache = sim_cache.lock();
	Some(cache.prepare_filtered(&scene.particles, groups, |_idx, emitter| {
		!emitter_strictly_outside_frustums(emitter, &frustums)
	}))
}

#[inline]
fn mat3a_bits_eq(a: glam::Mat3A, b: glam::Mat3A) -> bool {
	let col_eq = |u: Vec3A, v: Vec3A| u.x.to_bits() == v.x.to_bits() && u.y.to_bits() == v.y.to_bits() && u.z.to_bits() == v.z.to_bits();
	col_eq(a.x_axis, b.x_axis) && col_eq(a.y_axis, b.y_axis) && col_eq(a.z_axis, b.z_axis)
}

#[inline]
fn mat3a_near_orthonormal(m: glam::Mat3A) -> bool {
	(m.x_axis.length_squared() - 1.0).abs() <= 0.05
		&& (m.y_axis.length_squared() - 1.0).abs() <= 0.05
		&& (m.z_axis.length_squared() - 1.0).abs() <= 0.05
}

fn emitter_strictly_outside_frustums(emitter: &crate::scene::particles::ParticleEmitter, frustums: &[Frustum]) -> bool {
	// Never cull camera-following emitters, negative-drag emitters, non-finite transforms, or non-live steady emitters.
	if emitter.follow.is_some() || emitter.drag < 0.0 || !emitter.cframe.is_finite() {
		return false;
	}
	let Some(births) = &emitter.births else {
		return false;
	};
	if births.is_empty() {
		return true;
	}
	let max_size = emitter.size_keys.iter().map(|&(_, value, envelope)| value.abs() + envelope.abs()).fold(0.0f32, f32::max);
	if !emitter.size_keys.is_empty() && max_size == 0.0 {
		return true;
	}
	let max_squash = emitter.squash.iter().map(|&(_, value, envelope)| value.abs() + envelope.abs()).fold(0.0f32, f32::max);
	if !max_size.is_finite() || !max_squash.is_finite() || max_size > 200.0 || max_squash > 4.0 {
		return false;
	}
	let mut min_pos = Vec3A::splat(f32::INFINITY);
	let mut max_pos = Vec3A::splat(f32::NEG_INFINITY);
	let mut max_size_sq = 0.0f32;
	let mut max_age = 0.0f32;
	let mut last_bm: Option<glam::Mat3A> = None;
	let mut last_fm: Option<glam::Mat3A> = None;
	let mut last_origin: Option<Vec3A> = None;
	let mut last_size: Option<Vec3> = None;
	for birth in births.iter() {
		let age = emitter.age(birth);
		if age < 0.0 || !age.is_finite() {
			return false;
		}
		if age > max_age {
			max_age = age;
		}
		let bm = birth.cframe.matrix3;
		if !last_bm.is_some_and(|prev| mat3a_bits_eq(prev, bm)) {
			if !bm.is_finite() || !mat3a_near_orthonormal(bm) {
				return false;
			}
			last_bm = Some(bm);
		}
		let origin = if emitter.locked_to_part {
			let follow = birth.follow.unwrap_or(emitter.cframe);
			let fm = follow.matrix3;
			if !last_fm.is_some_and(|prev| mat3a_bits_eq(prev, fm)) {
				if !fm.is_finite() || !mat3a_near_orthonormal(fm) {
					return false;
				}
				last_fm = Some(fm);
			}
			follow.translation
		} else {
			birth.cframe.translation
		};
		if !last_origin.is_some_and(|prev| prev.x.to_bits() == origin.x.to_bits() && prev.y.to_bits() == origin.y.to_bits() && prev.z.to_bits() == origin.z.to_bits()) {
			if !origin.is_finite() {
				return false;
			}
			min_pos = min_pos.min(origin);
			max_pos = max_pos.max(origin);
			last_origin = Some(origin);
		}
		if !last_size.is_some_and(|prev| prev.x.to_bits() == birth.size.x.to_bits() && prev.y.to_bits() == birth.size.y.to_bits() && prev.z.to_bits() == birth.size.z.to_bits()) {
			if !birth.size.is_finite() {
				return false;
			}
			max_size_sq = max_size_sq.max(birth.size.length_squared());
			last_size = Some(birth.size);
		}
	}
	let max_half = max_size_sq.sqrt() * 0.5;
	let max_age = max_age.min(20.0);
	let max_speed = emitter.speed.0.abs().max(emitter.speed.1.abs());
	let wind = emitter.wind.length();
	let accel = emitter.acceleration.length();
	let shape_scale = (1.0 + emitter.shape_partial.abs()).max(1.5);
	let quad_pad = max_size * 2.0f32.powf(max_squash) * 2.5 + emitter.z_offset.abs();
	let dt = max_age.max(1.0 / 60.0);
	let travel = (max_speed + wind) * dt + 0.5 * accel * max_age * max_age;
	let pad = (max_half * shape_scale + travel) * 1.1 + quad_pad + 2.0;
	if !pad.is_finite() {
		return false;
	}
	let aabb = Bounds::new((Vec3::from(min_pos) - Vec3::splat(pad), Vec3::from(max_pos) + Vec3::splat(pad)), Affine3A::IDENTITY);
	!frustums.iter().any(|f| f.intersects(aabb))
}

impl Renderer {
	/// Fast O(dirty) live geometry preparation backed by [`LiveGpuCache`] and [`GpuScene`].
	/// Handles transform-only updates, tiled-`Texture` offset updates, full per-part re-preparation,
	/// and incremental part-count changes (spawn/despawn) without falling back to whole-scene
	/// preparation. Returns `Ok(None)` only on first frame, offline-mode flip, context change,
	/// new surface-map introduction, or `R_OBJECT_GPU_SCENE=0`.
	#[allow(clippy::too_many_arguments)]
	pub(super) fn prepare_live_fast(
		&self,
		scene: &Scene,
		stats: &mut RenderStats,
		neon_share: f32,
		lease: &reuse::Lease,
		views: &[ViewRequest],
		defer_maps: bool,
		clip: &ClipKept,
	) -> Result<Option<Arc<prepared::PreparedGeometry>>> {
		if !clip.live_gpu || !gpu_scene::enabled() {
			return Ok(None);
		}
		let Some(mut cache) = clip.live_cache.lock().take() else {
			return Ok(None);
		};
		static PROFILE_GEOM: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
		let profile = *PROFILE_GEOM.get_or_init(|| std::env::var_os("R_OBJECT_PROFILE_GEOMETRY").is_some());
		let started = Instant::now();
		let offline_view = self.assets.is_offline_view();
		if clip.maps.refresh() {
			for (pos, prepared) in cache.geometry.parts.iter().enumerate() {
				if prepared.streaming {
					cache.reusable[pos] = false;
					cache.any_non_reusable = true;
				}
			}
		}
		if cache.offline_view != offline_view {
			return Ok(None);
		}
		let viewport = scene.environment.viewport.is_some();
		let now = Instant::now();
		let dropped_now = self.dropped_failures(offline_view);
		let failures_hold = if !cache.any_missing {
			true
		} else if let Some(retry) = cache.retry {
			retry.holds(now, dropped_now)
		} else if let Some((until, was_dropped)) = cache.live_retry {
			now < until && dropped_now == was_dropped
		} else {
			offline_view
		};

		let live_edits = if let Some(wid) = cache.walk_id {
			let Some(edits) = scene.live_edits.0.as_ref().filter(|e| e.walk_id == wid) else {
				return Ok(None);
			};
			if edits.generation != cache.walk_generation && edits.generation != cache.walk_generation + 1 {
				return Ok(None);
			}
			Some(edits)
		} else {
			None
		};
		let prev_len = if live_edits.is_some() { cache.prev_part_uids.len() } else { cache.prev_parts.len() };
		let same_len = if let Some(edits) = live_edits {
			if edits.generation == cache.walk_generation {
				if prev_len != scene.parts.len() {
					return Ok(None);
				}
				true
			} else {
				!edits.resized && prev_len == scene.parts.len()
			}
		} else {
			prev_len == scene.parts.len()
		};

		// Fast flag check: skip allocating and scanning per-part flag masks when highlights and
		// kept_glass indices are identical to the previous frame.
		let has_flags_now = !scene.highlights.is_empty() || !scene.kept_glass.is_empty();
		let highlight_parts_match = |highlights: &[Highlight], prev: &[usize]| -> bool {
			let mut cursor = 0usize;
			for h in highlights {
				if prev.len().saturating_sub(cursor) < h.parts.len() || &prev[cursor..cursor + h.parts.len()] != h.parts.as_slice() {
					return false;
				}
				cursor += h.parts.len();
			}
			cursor == prev.len()
		};
		let flags_unchanged = same_len
			&& cache.prev_kept_glass == scene.kept_glass
			&& highlight_parts_match(&scene.highlights, &cache.prev_highlight_parts);
		let new_flags: Option<Vec<u8>> = if !flags_unchanged && has_flags_now {
			let mut flags = vec![0u8; scene.parts.len()];
			for highlight in &scene.highlights {
				for &pos in &highlight.parts {
					if let Some(slot) = flags.get_mut(pos) {
						*slot |= 1;
					}
				}
			}
			for &pos in &scene.kept_glass {
				if let Some(slot) = flags.get_mut(pos) {
					*slot |= 2;
				}
			}
			Some(flags)
		} else {
			None
		};
		let check_flags = !flags_unchanged && (has_flags_now || cache.has_flags);
		let flag_at = |prev_flags: &[u8], pos: usize| {
			if flags_unchanged {
				prev_flags[pos]
			} else {
				new_flags.as_ref().map_or(0u8, |f| f[pos])
			}
		};

		let surface_maps_present = cache.geometry.surface_maps.is_some();
		if cache.last_neon_share.to_bits() != neon_share.to_bits()
			|| cache.last_viewport != viewport
			|| cache.last_surface_maps != surface_maps_present
			|| cache.last_play != scene.play
			|| cache.last_materials != scene.materials
		{
			return Ok(None);
		}

		let mut dirty_parts: Vec<(usize, PartDiff, Option<crate::scene::LivePartEdit>)> = Vec::new();
		let mut bounds_dirty: Vec<usize> = Vec::new();
		let mut fast_patches: Vec<(usize, bool, bool, bool)> = Vec::new();
		let mut skinned_patches: Vec<(usize, bool)> = Vec::new();
		let mut full_reprepare: Vec<usize> = Vec::new();
		let mut any_new_surface = false;
		let mut filler_touched = false;
		let mut local_filler_touched = false;
		let mut layout_changed = !same_len;

		let mut deferred_skinned_count = 0usize;
		let explicit_frustums_cell: std::cell::OnceCell<Option<Vec<Frustum>>> = std::cell::OnceCell::new();
		let explicit_frustums = || -> Option<&[Frustum]> {
			explicit_frustums_cell
				.get_or_init(|| {
					if !views.is_empty()
						&& views.iter().all(|v| matches!(v.camera, super::camera::CameraSpec::LookAt { .. } | super::camera::CameraSpec::CFrame { .. }))
					{
						Some(
							views
								.iter()
								.map(|view| {
									let camera = view.camera.place(None, view.width.max(1), view.height.max(1));
									let aspect = view.width.max(1) as f32 / view.height.max(1) as f32;
									Frustum::new(camera.view_projection(aspect))
								})
								.collect(),
						)
					} else {
						None
					}
				})
				.as_deref()
		};
		let skinned_outside_frustums = |part: &Part, draw_bound: (Vec3, f32), frustums: &[Frustum], scene_bounds: Option<(Vec3, Vec3)>| -> bool {
			if (part.cast_shadow && crate::scene::casts_shadow(part.transparency)) || !part.cframe.is_finite() {
				return false;
			}
			let pad = draw_bound.1 * 2.5 + 4.0;
			let mut min_b = draw_bound.0 - Vec3::splat(pad);
			let mut max_b = draw_bound.0 + Vec3::splat(pad);
			if let Some(skel) = &part.skeleton {
				let bone_pad = Vec3::splat(draw_bound.1 * 2.0 + 4.0);
				for world in skel.bones.values() {
					let p = Vec3::from(world.translation);
					min_b = min_b.min(p - bone_pad);
					max_b = max_b.max(p + bone_pad);
				}
			}
			if !min_b.is_finite() || !max_b.is_finite() {
				return false;
			}
			if let Some(outer) = scene_bounds
				&& !box_strictly_inside((min_b, max_b), outer)
			{
				return false;
			}
			!frustums.iter().any(|f| f.intersects(Bounds::new((min_b, max_b), Affine3A::IDENTITY)))
		};

		if same_len {
			if let Some(edits) = live_edits {
				let edit_to_diff = |edit: crate::scene::LivePartEdit, new_part: &Part| -> PartDiff {
					if edit.full {
						PartDiff::Full
					} else if new_part.skeleton.is_some() {
						if edit.transparency || edit.tiling {
							PartDiff::Full
						} else if edit.skeleton || edit.cframe {
							PartDiff::SkinnedPose { cframe: edit.cframe }
						} else {
							PartDiff::Same
						}
					} else if edit.skeleton {
						PartDiff::Full
					} else if edit.cframe || edit.tiling || edit.transparency {
						PartDiff::Fast { cframe: edit.cframe, tiling: edit.tiling, transparency: edit.transparency }
					} else {
						PartDiff::Same
					}
				};
				if !check_flags && failures_hold && !cache.any_non_reusable {
					if edits.generation == cache.walk_generation + 1 {
						for &(pos, edit) in &edits.parts {
							let new_part = &scene.parts[pos];
							let diff = edit_to_diff(edit, new_part);
							cache.prev_part_uids[pos] = edit.new_uid;
							if diff != PartDiff::Same || edit.lightgrid_dirty || edit.local_filler_dirty {
								dirty_parts.push((pos, diff, Some(edit)));
								if surface_groups(new_part) != 0 {
									any_new_surface = true;
								}
							}
						}
					}
				} else {
					let mut edit_map: HashMap<usize, crate::scene::LivePartEdit, foldhash::fast::RandomState> = HashMap::default();
					if edits.generation == cache.walk_generation + 1 {
						edit_map.reserve(edits.parts.len());
						for &(pos, edit) in &edits.parts {
							cache.prev_part_uids[pos] = edit.new_uid;
							edit_map.insert(pos, edit);
						}
					}
					for pos in 0..scene.parts.len() {
						let edit = edit_map.get(&pos).copied();
						let new_part = &scene.parts[pos];
						let diff = edit.map_or(PartDiff::Same, |e| edit_to_diff(e, new_part));
						let flag_changed = check_flags && flag_at(&cache.prev_flags, pos) != cache.prev_flags[pos];
						let must_retry = !cache.reusable[pos] || (!failures_hold && cache.had_failures[pos]);
						if diff != PartDiff::Same || flag_changed || must_retry || edit.is_some_and(|e| e.lightgrid_dirty || e.local_filler_dirty) {
							dirty_parts.push((pos, diff, edit));
							if surface_groups(new_part) != 0 {
								any_new_surface = true;
							}
						}
					}
				}
			} else {
				// Find dirty part indices in one tight Arc::ptr_eq pass (falling back to single-pass
				// classify_part_diff when a caller rebuilt an unchanged Arc<Part>, preserving PreparedPart::id).
				for pos in 0..scene.parts.len() {
					let old_part = &cache.prev_parts[pos];
					let new_part = &scene.parts[pos];
					let diff = if Arc::ptr_eq(old_part, new_part) {
						PartDiff::Same
					} else {
						let d = classify_part_diff(old_part, new_part);
						if d == PartDiff::Same {
							cache.prev_parts[pos] = new_part.clone();
						}
						d
					};
					let flag_changed = check_flags && flag_at(&cache.prev_flags, pos) != cache.prev_flags[pos];
					let must_retry = !cache.reusable[pos] || (!failures_hold && cache.had_failures[pos]);
					if diff != PartDiff::Same || flag_changed || must_retry {
						dirty_parts.push((pos, diff, None));
						if surface_groups(new_part) != 0 {
							any_new_surface = true;
						}
					}
				}
			}
			if any_new_surface && !surface_maps_present {
				return Ok(None);
			}
			let looked_up = Instant::now();

			// Zero-dirty super fast path!
			stats.any_missing |= cache.any_missing;
			let sun = (scene.environment.global_shadows && light_grid_enabled()).then(|| grid_sun_for(scene, views, cache.geometry.bounds)).flatten();
			if dirty_parts.is_empty()
				&& !cache.any_skin_deferred
				&& cache.last_global_shadows == scene.environment.global_shadows
				&& cache.last_grid_sun == sun
				&& (defer_maps || cache.maps_ready)
			{
				if let Some(edits) = live_edits {
					cache.walk_generation = edits.generation;
				}
				let geometry = cache.geometry.clone();
				*clip.live_cache.lock() = Some(cache);
				if profile {
					let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0;
					eprintln!(
						"profile: geometry split lookup {:.2}, loads and parts 0.00, maps 0.00, buffers 0.00, grid 0.00, rest 0.00 (gpu_scene 0 dirty)",
						ms(looked_up - started)
					);
				}
				return Ok(Some(geometry));
			}

			// Partition dirty parts into transform/tiling/transparency fast patches, skinned-pose-only patches, or full-reprepare.
			for &(pos, diff, edit) in &dirty_parts {
				let new_part = &scene.parts[pos];
				if let Some(edit) = edit {
					filler_touched |= edit.lightgrid_dirty;
					local_filler_touched |= edit.local_filler_dirty;
				} else if live_edits.is_none() {
					let old_part = &cache.prev_parts[pos];
					if !filler_touched
						&& (lightgrid::is_filler(old_part) || lightgrid::is_filler(new_part))
						&& !part_lightgrid_same(old_part, new_part)
					{
						filler_touched = true;
					}
					if !local_filler_touched
						&& (lightgrid::is_local_filler(old_part) || lightgrid::is_local_filler(new_part))
						&& !part_local_filler_same(old_part, new_part)
					{
						local_filler_touched = true;
					}
				}
				let can_reuse = cache.reusable[pos]
					&& (failures_hold || !cache.had_failures[pos])
					&& (!check_flags || flag_at(&cache.prev_flags, pos) == cache.prev_flags[pos]);
				let prev_part = &cache.geometry.parts[pos];
				let trans_ok = || {
					if let Some(edit) = edit {
						edit.old_transparency.is_some_and(|old_t| can_fast_patch_transparency_from_old(old_t, new_part, prev_part, viewport, flag_at(&cache.prev_flags, pos)))
					} else if live_edits.is_none() {
						can_fast_patch_transparency(&cache.prev_parts[pos], new_part, prev_part, viewport, flag_at(&cache.prev_flags, pos))
					} else {
						false
					}
				};
				match diff {
					PartDiff::Same if can_reuse => {}
					PartDiff::Fast { cframe, tiling: false, transparency: false }
						if can_reuse && prev_part.transform_only_ok =>
					{
						fast_patches.push((pos, cframe, false, false));
						if cframe {
							bounds_dirty.push(pos);
						}
					}
					PartDiff::Fast { cframe, tiling: true, transparency: false }
						if can_reuse && prev_part.transform_only_ok && can_fast_patch_tiling(new_part, prev_part) =>
					{
						fast_patches.push((pos, cframe, true, false));
						if cframe {
							bounds_dirty.push(pos);
						}
					}
					PartDiff::Fast { cframe, tiling: false, transparency: true }
						if can_reuse && prev_part.transform_only_ok && trans_ok() =>
					{
						fast_patches.push((pos, cframe, false, true));
						if cframe {
							bounds_dirty.push(pos);
						}
					}
					PartDiff::SkinnedPose { cframe }
						if can_reuse
							&& prev_part.draws.len() == 1
							&& prev_part.instances.len() == 1
							&& !prev_part.draws[0].decal
							&& prev_part.missing.is_empty()
							&& prev_part.material_missing.is_empty() =>
					{
						if !cframe
							&& flag_at(&cache.prev_flags, pos) == 0
							&& let Some(frustums) = explicit_frustums()
							&& skinned_outside_frustums(new_part, prev_part.draws[0].bound, frustums, cache.bounds_cache.bounds)
						{
							cache.skin_deferred[pos] = true;
							cache.any_skin_deferred = true;
							if live_edits.is_none() {
								cache.prev_parts[pos] = new_part.clone();
							}
							deferred_skinned_count += 1;
						} else {
							cache.skin_deferred[pos] = false;
							skinned_patches.push((pos, cframe));
							bounds_dirty.push(pos);
						}
					}
					_ => {
						cache.skin_deferred[pos] = false;
						full_reprepare.push(pos);
						bounds_dirty.push(pos);
					}
				}
			}

			// Wake any previously deferred off-frustum skinned parts that entered a view frustum or became shadow casters.
			if cache.any_skin_deferred {
				let mut still_deferred = false;
				for pos in 0..cache.skin_deferred.len() {
					if !cache.skin_deferred[pos] {
						continue;
					}
					let part = &scene.parts[pos];
					let prev_part = &cache.geometry.parts[pos];
					let keep_deferred = flag_at(&cache.prev_flags, pos) == 0
						&& explicit_frustums()
							.is_some_and(|frustums| skinned_outside_frustums(part, prev_part.draws[0].bound, frustums, cache.bounds_cache.bounds));
					if keep_deferred {
						still_deferred = true;
					} else {
						cache.skin_deferred[pos] = false;
						skinned_patches.push((pos, false));
						bounds_dirty.push(pos);
					}
				}
				cache.any_skin_deferred = still_deferred;
			}
		}
		let looked_up = Instant::now();
		stats.any_missing |= cache.any_missing;

		// Take ownership of previous geometry vectors with ZERO clones when strong_count == 1.
		let prev_geom = match Arc::try_unwrap(cache.geometry) {
			Ok(geom) => geom,
			Err(arc) => prepared::PreparedGeometry {
				draws: arc.draws.clone(),
				instances: arc.instances.clone(),
				no_lights: arc.no_lights.clone(),
				light_grid: arc.light_grid.clone(),
				light_grid_texture: arc.light_grid_texture.clone(),
				bounds: arc.bounds,
				organic_noise: arc.organic_noise.clone(),
				surface_maps: arc.surface_maps.clone(),
				detail_maps: arc.detail_maps.clone(),
				part_draws: arc.part_draws.clone(),
				parts: arc.parts.clone(),
				draw_parts: arc.draw_parts.clone(),
				instance_count: arc.instance_count,
				bytes: arc.bytes,
				held: arc.held,
				missing: arc.missing.clone(),
				families: std::sync::OnceLock::new(),
				local_fillers: arc.local_fillers.clone(),
				frame_views: arc.frame_views.clone(),
			},
		};
		let mut draws = prev_geom.draws;
		let mut parts = prev_geom.parts;
		let mut part_draws = prev_geom.part_draws;
		let mut draw_parts = prev_geom.draw_parts;
		let prev_had_organic = prev_geom.organic_noise.is_some();
		let mut organic_noise = prev_geom.organic_noise;
		let surface_maps = prev_geom.surface_maps;
		let mut detail_maps = prev_geom.detail_maps;
		let mut light_grid = prev_geom.light_grid;
		let mut light_grid_texture = prev_geom.light_grid_texture;
		let prev_families = prev_geom.families;
		let prev_local_fillers = prev_geom.local_fillers;
		let prev_frame_views = prev_geom.frame_views;
		let mut dirty_inst_indices: Vec<usize> = Vec::with_capacity(fast_patches.len() * 2 + full_reprepare.len() * 2);

		// When part count changed (spawn/despawn), match unchanged parts by stable UID (or Arc pointer)
		// in O(N) so only truly new/changed parts run `prepare_part` instead of rebuilding all parts.
		let mut resized_parts: Option<Vec<Option<Arc<prepared::PreparedPart>>>> = None;
		if !same_len {
			let mut new_prepared: Vec<Option<Arc<prepared::PreparedPart>>> = vec![None; scene.parts.len()];
			let mut new_reusable = vec![false; scene.parts.len()];
			let mut new_had_failures = vec![false; scene.parts.len()];
			let mut new_flags_vec = vec![0u8; scene.parts.len()];
			let mut new_skinned_cache: Vec<Option<CachedSkin>> = (0..scene.parts.len()).map(|_| None).collect();
			let mut new_skin_deferred = vec![false; scene.parts.len()];
			if let Some(edits) = live_edits {
				if edits.part_uids.len() != scene.parts.len() {
					return Ok(None);
				}
				let mut old_by_uid: HashMap<u64, usize, foldhash::fast::RandomState> = HashMap::with_capacity_and_hasher(cache.prev_part_uids.len(), Default::default());
				for (old_i, &uid) in cache.prev_part_uids.iter().enumerate() {
					old_by_uid.insert(uid, old_i);
				}
				filler_touched |= edits.removed_filler;
				local_filler_touched |= edits.removed_local_filler;
				for new_pos in 0..scene.parts.len() {
					let new_part = &scene.parts[new_pos];
					let flag = flag_at(&cache.prev_flags, new_pos);
					new_flags_vec[new_pos] = flag;
					if let Some(&old_i) = old_by_uid.get(&edits.part_uids[new_pos])
						&& cache.reusable[old_i]
						&& !cache.skin_deferred[old_i]
						&& (new_part.skeleton.is_none() || old_i == new_pos || cache.skinned_cache[old_i].is_some())
						&& (failures_hold || !cache.had_failures[old_i])
						&& (!check_flags || flag == cache.prev_flags[old_i])
					{
						new_prepared[new_pos] = Some(parts[old_i].clone());
						new_reusable[new_pos] = true;
						new_had_failures[new_pos] = cache.had_failures[old_i];
						new_skinned_cache[new_pos] = cache.skinned_cache[old_i].take();
						new_skin_deferred[new_pos] = false;
					} else {
						full_reprepare.push(new_pos);
						if surface_groups(new_part) != 0 {
							any_new_surface = true;
						}
						if !filler_touched && lightgrid::is_filler(new_part) {
							filler_touched = true;
						}
						if !local_filler_touched && lightgrid::is_local_filler(new_part) {
							local_filler_touched = true;
						}
					}
				}
				if any_new_surface && !surface_maps_present {
					return Ok(None);
				}
				cache.prev_part_uids = edits.part_uids.clone();
			} else {
				let mut old_by_ptr: HashMap<usize, usize> = HashMap::with_capacity(cache.prev_parts.len());
				for (old_i, old_part) in cache.prev_parts.iter().enumerate() {
					old_by_ptr.insert(Arc::as_ptr(old_part) as usize, old_i);
				}
				let mut old_used = vec![false; cache.prev_parts.len()];
				for new_pos in 0..scene.parts.len() {
					let new_part = &scene.parts[new_pos];
					let flag = flag_at(&cache.prev_flags, new_pos);
					new_flags_vec[new_pos] = flag;
					if let Some(&old_i) = old_by_ptr.get(&(Arc::as_ptr(new_part) as usize))
						&& cache.reusable[old_i]
						&& !cache.skin_deferred[old_i]
						&& (new_part.skeleton.is_none() || old_i == new_pos || cache.skinned_cache[old_i].is_some())
						&& (failures_hold || !cache.had_failures[old_i])
						&& (!check_flags || flag == cache.prev_flags[old_i])
					{
						old_used[old_i] = true;
						new_prepared[new_pos] = Some(parts[old_i].clone());
						new_reusable[new_pos] = true;
						new_had_failures[new_pos] = cache.had_failures[old_i];
						new_skinned_cache[new_pos] = cache.skinned_cache[old_i].take();
						new_skin_deferred[new_pos] = false;
					} else {
						full_reprepare.push(new_pos);
						if surface_groups(new_part) != 0 {
							any_new_surface = true;
						}
						if !filler_touched && lightgrid::is_filler(new_part) {
							filler_touched = true;
						}
						if !local_filler_touched && lightgrid::is_local_filler(new_part) {
							local_filler_touched = true;
						}
					}
				}
				if any_new_surface && !surface_maps_present {
					return Ok(None);
				}
				for (old_i, &used) in old_used.iter().enumerate() {
					if !used {
						let old_part = &cache.prev_parts[old_i];
						if !filler_touched && lightgrid::is_filler(old_part) {
							filler_touched = true;
						}
						if !local_filler_touched && lightgrid::is_local_filler(old_part) {
							local_filler_touched = true;
						}
					}
				}
				cache.prev_parts = scene.parts.clone();
			}
			cache.prev_flags = new_flags_vec;
			cache.reusable = new_reusable;
			cache.had_failures = new_had_failures;
			cache.skinned_cache = new_skinned_cache;
			cache.skin_deferred = new_skin_deferred;
			cache.any_skin_deferred = false;
			resized_parts = Some(new_prepared);
		}

		// 1. Apply transform-only, decal-tiling, and in-bucket transparency fast patches in place in O(dirty).
		for &(pos, cframe_changed, tiling_changed, transparency_changed) in &fast_patches {
			let (first_inst, first_draw) = cache.offsets[pos];
			patch_part_transform_in_place(
				&scene.parts[pos],
				&mut parts[pos],
				&mut cache.instances,
				&mut draws,
				first_inst as usize,
				first_draw as usize,
				cframe_changed,
				tiling_changed,
				transparency_changed,
				&mut cache.gpu_scene,
				&mut dirty_inst_indices,
			);
			if live_edits.is_none() {
				cache.prev_parts[pos] = scene.parts[pos].clone();
			}
		}

		// 1b. Apply skinned-pose-only patches (e.g. animated foliage/characters) without re-running
		// material resolution, texture loading, or full prepare_part. Remote live parts use per-part
		// `CachedSkin` with persistent scratch buffers and trimmed LOD0 GPU uploads (zero cache locks,
		// zero heap allocs, zero cross-core scratch bouncing).
		let mut cached_skinned_count = 0usize;
		let mut fallback_skinned_count = 0usize;
		if !skinned_patches.is_empty() {
			let mut cached_jobs: Vec<(usize, bool)> = Vec::new();
			let mut fallback_jobs: Vec<(usize, bool)> = Vec::new();

			for &(pos, cframe_changed) in &skinned_patches {
				let part = &scene.parts[pos];
				let crate::scene::Geometry::MeshPart { mesh: uri, .. } = &part.geometry else {
					fallback_jobs.push((pos, cframe_changed));
					continue;
				};
				if !is_remote_uri_fast(uri) || part.skeleton.is_none() {
					fallback_jobs.push((pos, cframe_changed));
					continue;
				}
				let ready = cache.skinned_cache[pos]
					.as_ref()
					.is_some_and(|c| c.uri == *uri && c.local == parts[pos].local && c.bind.bounds == parts[pos].mesh_bounds);
				if !ready {
					let loaded = self.part_mesh(part).and_then(|(bind, local, _)| {
						let source = self.skin_source_remote(uri)?;
						Ok((bind, local, source))
					});
					match loaded {
						Ok((bind, local, source))
							if source.vertex_count() > 0
								&& local == parts[pos].local
								&& bind.bounds == parts[pos].mesh_bounds
								&& matches!(bind.proof, resources::StampProof::Remote)
								&& matches!(source.proof, resources::StampProof::Remote) =>
						{
							let bind_bytes: &[u8] = bytemuck::cast_slice(source.bind_vertices());
							let vertex_buffer = self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
								label: Some("live skinned mesh"),
								size: bind_bytes.len() as u64,
								usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
								mapped_at_creation: false,
							});
							self.gpu.queue.write_buffer(&vertex_buffer, 0, bind_bytes);
							let scratch_verts = source.bind_vertices().to_vec();
							cache.skinned_cache[pos] = Some(CachedSkin { uri: uri.clone(), bind, local, source, vertex_buffer, scratch_verts, pose: None, mesh: None });
						}
						_ => {
							cache.skinned_cache[pos] = None;
							fallback_jobs.push((pos, cframe_changed));
							continue;
						}
					}
				}
				cached_jobs.push((pos, cframe_changed));
			}
			cached_skinned_count = cached_jobs.len();
			fallback_skinned_count = fallback_jobs.len();

			// Helper to commit a posed mesh back onto `parts[pos]`, `draws[fd]`, and `cache.gpu_scene`.
			let keep_prev_parts = live_edits.is_none();
			let commit_skinned = |pos: usize,
			                      cframe_changed: bool,
			                      new_mesh: Arc<super::GpuMesh>,
			                      local: Affine3A,
			                      stable: bool,
			                      parts: &mut [Arc<prepared::PreparedPart>],
			                      draws: &mut [DrawItem],
			                      cache_offsets: &[(u32, u32)],
			                      cache_instances: &mut [InstanceData],
			                      cache_drawn: &mut [Option<(Vec3, Vec3)>],
			                      cache_gpu_scene: &mut GpuScene,
			                      cache_reusable: &mut [bool],
			                      cache_prev_parts: &mut [Arc<Part>],
			                      dirty_inst_indices: &mut Vec<usize>| {
				let (first_inst, first_draw) = cache_offsets[pos];
				let (fi, fd) = (first_inst as usize, first_draw as usize);
				let part = &scene.parts[pos];
				let world = part.cframe * local;
				let drawn_box = transformed_bounds(&local, new_mesh.drawn);
				let drawn_bounds = Bounds::new(new_mesh.drawn, world);
				let hollow = hollow_in(new_mesh.hollow, world);
				let sort_center = if new_mesh.bind.is_some() {
					world.transform_point3((new_mesh.drawn.0 + new_mesh.drawn.1) * 0.5)
				} else {
					sort_point(part)
				};
				let prep = Arc::make_mut(&mut parts[pos]);
				prep.id = prepared::PreparedPart::next_id();
				prep.drawn = Some(drawn_box);
				cache_drawn[pos] = Some(drawn_box);
				if cframe_changed {
					let projection_box = part.cframe * prep.box_local;
					let model = Mat4::from(world).to_cols_array_2d();
					let normal_matrix = Mat4::from_mat3(glam::Mat3::from(world.matrix3).inverse().transpose()).to_cols_array_2d();
					let part_inverse = Mat4::from(projection_box).inverse().to_cols_array_2d();
					let (low, high) = prep.mesh_bounds;
					let scale = world.matrix3.x_axis.length().max(world.matrix3.y_axis.length()).max(world.matrix3.z_axis.length());
					let bound = (world.transform_point3((low + high) * 0.5), (high - low).length() * 0.5 * scale);
					prep.instances[0].model = model;
					prep.instances[0].normal_matrix = normal_matrix;
					prep.instances[0].part_inverse = part_inverse;
					cache_instances[fi].model = model;
					cache_instances[fi].normal_matrix = normal_matrix;
					cache_instances[fi].part_inverse = part_inverse;
					cache_gpu_scene.dirty_instances.mark(fi);
					dirty_inst_indices.push(fi);
					prep.draws[0].bound = bound;
					draws[fd].bound = bound;
				}
				prep.draws[0].mesh = new_mesh.clone();
				prep.draws[0].center = sort_center;
				prep.draws[0].drawn_bounds = drawn_bounds;
				prep.draws[0].hollow = hollow;
				draws[fd].mesh = new_mesh;
				draws[fd].center = sort_center;
				draws[fd].drawn_bounds = drawn_bounds;
				draws[fd].hollow = hollow;
				let (slot, sbounds) = slot_from_draw(&draws[fd], &cache_instances[fi], true);
				cache_gpu_scene.write_slot(fd, slot, sbounds);
				cache_reusable[pos] = stable;
				if keep_prev_parts {
					cache_prev_parts[pos] = scene.parts[pos].clone();
				}
			};

			if !cached_jobs.is_empty() {
				// Pure-CPU skinning into each `CachedSkin`'s persistent `scratch_verts` (single-pass
				// write over LOD0 `used` vertices, zero unused-LOD copies), followed by serial
				// `queue.write_buffer` of ONLY `0..source.upload_vertex_end()` on the main thread.
				let mut total_used_verts = 0usize;
				let mut job_skins: Vec<(usize, bool, CachedSkin)> = Vec::with_capacity(cached_jobs.len());
				for &(pos, cframe_changed) in &cached_jobs {
					let cached = cache.skinned_cache[pos].take().expect("populated above");
					total_used_verts += cached.source.used_vertex_count();
					job_skins.push((pos, cframe_changed, cached));
				}
				let skin_job = |(pos, _cframe_changed, cached): &mut (usize, bool, CachedSkin)| {
					let part = &scene.parts[*pos];
					let skel = part.skeleton.as_ref().expect("checked above");
					super::skinning::skin_live_pose_into(&cached.source, skel, &part.cframe, &cached.local, cached.pose, false, &mut cached.scratch_verts)
				};
				let outcomes: Vec<super::skinning::SkinLiveOutcome> = if job_skins.len() >= 4 && total_used_verts >= 4_096 {
					use rayon::prelude::*;
					job_skins.par_iter_mut().map(skin_job).collect()
				} else {
					job_skins.iter_mut().map(skin_job).collect()
				};
				for ((pos, cframe_changed, mut cached), outcome) in job_skins.into_iter().zip(outcomes) {
					let local = cached.local;
					let new_mesh = match outcome {
						super::skinning::SkinLiveOutcome::BindPose => {
							cached.pose = None;
							Some(cached.bind.clone())
						}
						super::skinning::SkinLiveOutcome::Unchanged => match &cached.mesh {
							Some(existing) => Some(existing.clone()),
							None => {
								cached.pose = None;
								fallback_jobs.push((pos, cframe_changed));
								None
							}
						},
						super::skinning::SkinLiveOutcome::Updated { pose, drawn, skin_ns } => {
							let upload_end = cached.source.upload_vertex_end();
							let bytes: &[u8] = bytemuck::cast_slice(&cached.scratch_verts[..upload_end]);
							let bytes_len = bytes.len() as u64;
							let t_up = Instant::now();
							if !bytes.is_empty() {
								self.gpu.queue.write_buffer(&cached.vertex_buffer, 0, bytes);
							}
							let up_ns = t_up.elapsed().as_nanos() as u64;
							self.record_live_skin_stats(skin_ns, up_ns, bytes_len);
							let bind = &cached.bind;
							let mesh = Arc::new(super::GpuMesh {
								vertex_buffer: cached.vertex_buffer.clone(),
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
								bytes: (cached.scratch_verts.len() * std::mem::size_of::<super::geometry::Vertex>()) as u64,
								proof: resources::StampProof::Remote,
								_pooled: None,
							});
							cached.pose = Some(pose);
							cached.mesh = Some(mesh.clone());
							Some(mesh)
						}
					};
					cache.skinned_cache[pos] = Some(cached);
					if let Some(new_mesh) = new_mesh {
						commit_skinned(
							pos,
							cframe_changed,
							new_mesh,
							local,
							true,
							&mut parts,
							&mut draws,
							&cache.offsets,
							&mut cache.instances,
							&mut cache.drawn,
							&mut cache.gpu_scene,
							&mut cache.reusable,
							&mut cache.prev_parts,
							&mut dirty_inst_indices,
						);
					}
				}
			}

			if !fallback_jobs.is_empty() {
				let skin_one = |&(pos, cframe_changed): &(usize, bool)| {
					let res = self
						.part_mesh(&scene.parts[pos])
						.map(|drawn| self.skinned_checked(&scene.parts[pos], drawn, Some(pos)));
					(pos, cframe_changed, res)
				};
				let skinned_results: Vec<_> = if fallback_jobs.len() >= 16 {
					use rayon::prelude::*;
					fallback_jobs.par_iter().map(skin_one).collect()
				} else {
					fallback_jobs.iter().map(skin_one).collect()
				};
				for (pos, cframe_changed, res) in skinned_results {
					let Ok(((new_mesh, local, _), stable)) = res else {
						full_reprepare.push(pos);
						continue;
					};
					if local != parts[pos].local || new_mesh.bounds != parts[pos].mesh_bounds {
						full_reprepare.push(pos);
						continue;
					}
					commit_skinned(
						pos,
						cframe_changed,
						new_mesh,
						local,
						stable,
						&mut parts,
						&mut draws,
						&cache.offsets,
						&mut cache.instances,
						&mut cache.drawn,
						&mut cache.gpu_scene,
						&mut cache.reusable,
						&mut cache.prev_parts,
						&mut dirty_inst_indices,
					);
				}
			}
		}

		// 2. Apply full-reprepare ONLY on parts that changed beyond CFrame/tiling (or are skinned/new).
		let mut new_draw_indices: Vec<usize> = Vec::new();
		if !full_reprepare.is_empty() {
			let stand_ins = Some(&clip.stand_ins);
			let offline_errors_before = offline_view.then(|| self.offline_errors());
			let dropped_before = dropped_now;
			let context = PartContext { neon_share, viewport, surface_maps: surface_maps.is_some(), play: scene.play, stand_ins, local_keys: None };
			let preloaded: Mutex<Vec<Arc<resources::GpuTexture>>> = Mutex::default();
			let meshes: Vec<PartMesh> = if full_reprepare.len() >= 16 {
				use rayon::prelude::*;
				full_reprepare
					.par_iter()
					.map(|&index| self.part_mesh(&scene.parts[index]).map(|drawn| self.skinned_checked(&scene.parts[index], drawn, Some(index))))
					.collect()
			} else {
				full_reprepare
					.iter()
					.map(|&index| self.part_mesh(&scene.parts[index]).map(|drawn| self.skinned_checked(&scene.parts[index], drawn, Some(index))))
					.collect()
			};
			type ResolvedMaterial = (PartMaterial, Vec<String>, Option<(Part, String)>);
			let mut resolved: Vec<ResolvedMaterial> = full_reprepare
				.iter()
				.map(|&index| {
					let mut missing = Vec::new();
					let material = self.part_material(&scene.parts[index], &scene.materials, &mut missing, stand_ins, Some((&clip.maps, &preloaded)));
					(material, missing, None)
				})
				.collect();
			if scene.play {
				let mut unique_keys: Vec<&MaterialKey> = Vec::new();
				let mut key_index: HashMap<&MaterialKey, usize> = HashMap::new();
				let mut part_key: Vec<Option<usize>> = Vec::with_capacity(resolved.len());
				for (&pos, (material, ..)) in full_reprepare.iter().zip(&resolved) {
					if scene.parts[pos].surface_appearance.is_some() {
						let idx = *key_index.entry(&material.key).or_insert_with(|| {
							let idx = unique_keys.len();
							unique_keys.push(&material.key);
							idx
						});
						part_key.push(Some(idx));
					} else {
						part_key.push(None);
					}
				}
				if !unique_keys.is_empty() {
					let mut checked: HashMap<(String, TextureUse), Result<Arc<resources::GpuTexture>, String>> = HashMap::new();
					let key_errors: Vec<Option<String>> = unique_keys
						.iter()
						.map(|key| {
							key.textures().find_map(|(uri, usage)| {
								let k = (uri.to_string(), usage);
								if let Some(prev) = checked.get(&k) {
									return prev.as_ref().err().cloned();
								}
								let res = self.load_texture_in(uri, usage, stand_ins).map_err(|e| format!("{e:#}"));
								if let Ok(tex) = &res {
									preloaded.lock().push(tex.clone());
								}
								let err = res.as_ref().err().cloned();
								checked.insert(k, res);
								err
							})
						})
						.collect();
					for ((&pos, key_idx), (material, missing, without)) in full_reprepare.iter().zip(part_key).zip(&mut resolved) {
						if let Some(idx) = key_idx
							&& let Some(error) = &key_errors[idx]
						{
							let part = &scene.parts[pos];
							let appearance = part.surface_appearance.as_ref().expect("key_idx set only with surface_appearance");
							let (plain, reason) = Self::unplayable_part(part, appearance, error);
							*material = self.part_material(&plain, &scene.materials, missing, stand_ins, Some((&clip.maps, &preloaded)));
							*without = Some((plain, reason));
						}
					}
				}
			}
			let mut keys = Vec::with_capacity(resolved.len());
			let mut complete = Vec::with_capacity(resolved.len());
			let mut material_missing: Vec<Vec<String>> = Vec::with_capacity(resolved.len());
			let mut plain: Vec<Option<Part>> = Vec::with_capacity(resolved.len());
			for (material, mut missing, without) in resolved {
				complete.push(missing.is_empty());
				stats.missing.extend(missing.iter().cloned());
				keys.push(material);
				plain.push(without.map(|(part, reason)| {
					stats.missing.push(reason.clone());
					missing.push(reason);
					part
				}));
				material_missing.push(missing);
			}
			for material in &keys {
				for (uri, usage) in material.key.textures() {
					if let Ok(tex) = self.load_texture_in(uri, usage, stand_ins) {
						preloaded.lock().push(tex);
					}
				}
			}
			for &pos in &full_reprepare {
				let part = &scene.parts[pos];
				if !part.shadow_only {
					for decal in &part.decals {
						let uri = transcode::image_key(&decal.texture);
						if let Ok(tex) = self.load_texture_in(&uri, TextureUse::Color, stand_ins) {
							preloaded.lock().push(tex);
						}
					}
				}
			}
			if !cache.any_organic && keys.iter().any(|m| m.flags & TEX_ORGANIC != 0) {
				cache.any_organic = true;
				organic_noise = self.load_whole(ORGANIC_NOISE, TextureUse::Data).map_err(|error| stats.missing.push(format!("Organic pattern noise: {error:#}"))).ok();
			}
			let inputs: Vec<PartInput> = full_reprepare.iter().copied().zip(meshes).zip(keys).zip(material_missing).zip(plain).map(|((((pos, mesh), mat), mat_missing), plain)| (pos, mesh, mat, mat_missing, plain)).collect();
			let mut reported_guard = clip.reported_parts.lock();
			let offline_fallback = offline_errors_before.is_some_and(|before| self.offline_errors() > before);
			let mut any_new_failure = false;
			for ((pos, mesh, material, mat_missing, plain), comp) in inputs.into_iter().zip(complete) {
				let flag = flag_at(&cache.prev_flags, pos);
				let (part_prep, stable) = self.prepare_part(plain.as_ref().unwrap_or(&scene.parts[pos]), mesh, material, mat_missing, flag, &context);
				if !part_prep.material_missing.is_empty() || !part_prep.missing.is_empty() {
					stats.any_missing = true;
					reported_guard.insert(part_prep.id);
				}
				stats.missing.extend(part_prep.missing.iter().cloned());
				let new_part = Arc::new(part_prep);
				if !layout_changed {
					let old_part = &parts[pos];
					let same_counts = new_part.instances.len() == old_part.instances.len() && new_part.draws.len() == old_part.draws.len();
					if !same_counts {
						layout_changed = true;
					}
				}
				let material_offline_fallback = offline_fallback && !comp;
				cache.reusable[pos] = !material_offline_fallback && stable;
				cache.had_failures[pos] = !comp || !new_part.missing.is_empty() || !new_part.material_missing.is_empty() || offline_fallback;
				if cache.had_failures[pos] {
					cache.any_missing = true;
					any_new_failure = true;
				}
				if !layout_changed {
					let (first_inst, first_draw) = cache.offsets[pos];
					let (fi, fd) = (first_inst as usize, first_draw as usize);
					cache.instances[fi..fi + new_part.instances.len()].copy_from_slice(&new_part.instances);
					for local_i in 0..new_part.instances.len() {
						let gi = fi + local_i;
						cache.gpu_scene.dirty_instances.mark(gi);
						dirty_inst_indices.push(gi);
					}
					let skinned = scene.parts[pos].skeleton.is_some();
					for (local_d, item) in new_part.draws.iter().enumerate() {
						let mut placed_item = item.clone();
						placed_item.instance += first_inst;
						if placed_item.decal {
							placed_item.decal_order.0 += first_draw;
						}
						let gd = fd + local_d;
						let (slot, sbounds) = slot_from_draw(&placed_item, &cache.instances[placed_item.instance as usize], skinned);
						cache.gpu_scene.write_slot(gd, slot, sbounds);
						draws[gd] = placed_item;
						new_draw_indices.push(gd);
					}
					part_draws[pos] = new_part.main.map(|(main, idx)| (main + first_inst, idx + fd));
					cache.drawn[pos] = new_part.drawn;
				}
				if let Some(resized) = resized_parts.as_mut() {
					resized[pos] = Some(new_part);
				} else {
					parts[pos] = new_part;
					if live_edits.is_none() {
						cache.prev_parts[pos] = scene.parts[pos].clone();
					}
					cache.skinned_cache[pos] = None;
					if check_flags {
						cache.prev_flags[pos] = flag;
					}
				}
			}
			drop(reported_guard);
			drop(preloaded);
			if any_new_failure {
				let after = self.failures(offline_view);
				let before = prepared::Failures { retried: None, dropped: dropped_before };
				cache.retry = prepared::Retry::of(before, after);
				cache.live_retry = (cache.retry.is_none() && !offline_view).then(|| (Instant::now() + LIVE_RETRY_WINDOW, after.dropped));
			}
			// (a live frame draws what fit: ClipKept::live)
			if !clip.room_degrades
				&& let Some(full) = stats.missing.iter().find(|reason| reason.contains(GPU_FULL))
			{
				return Err(anyhow!("{} parts: {full}", scene.parts.len()));
			}
		}
		if let Some(resized) = resized_parts {
			parts = resized.into_iter().map(|part| part.expect("every part slot filled")).collect();
			cache.any_missing = cache.had_failures.iter().any(|&f| f);
		}
		if let Some(edits) = live_edits {
			cache.walk_generation = edits.generation;
		}
		if !full_reprepare.is_empty() || !same_len || !skinned_patches.is_empty() {
			cache.any_non_reusable = cache.reusable.iter().any(|&r| !r);
		}
		if !flags_unchanged {
			cache.prev_kept_glass.clear();
			cache.prev_kept_glass.extend_from_slice(&scene.kept_glass);
			cache.prev_highlight_parts.clear();
			for h in &scene.highlights {
				cache.prev_highlight_parts.extend_from_slice(&h.parts);
			}
		}
		cache.has_flags = has_flags_now;
		let parts_at = Instant::now();

		// 3. If part count or any draw/instance count changed, rebuild flat layout cleanly.
		if layout_changed {
			let laid = prepared::Layout::of(&parts);
			cache.instances = laid.instances;
			draws = laid.draws;
			part_draws = laid.part_draws;
			draw_parts = laid.draw_parts;
			cache.drawn = laid.drawn;
			cache.offsets = laid.offsets;
			cache.gpu_scene.clusters.rebuild(&mut cache.instances);
			cache.gpu_scene.dirty_instances.mark_range(0..cache.instances.len());
			for (draw_idx, draw) in draws.iter().enumerate() {
				let inst = &cache.instances[draw.instance as usize];
				let p_idx = draw_parts[draw_idx] as usize;
				let skinned = scene.parts.get(p_idx).is_some_and(|p| p.skeleton.is_some());
				let (slot, sbounds) = slot_from_draw(draw, inst, skinned);
				cache.gpu_scene.write_slot(draw_idx, slot, sbounds);
			}
			cache.gpu_scene.truncate_slots(draws.len());
			if cache.maps_ready {
				// Reused parts already have resident base-0 maps (immutable once held); only check newly prepared parts' draws.
				new_draw_indices.clear();
				for &pos in &full_reprepare {
					let first_draw = cache.offsets[pos].1 as usize;
					let count = parts[pos].draws.len();
					new_draw_indices.extend(first_draw..first_draw + count);
				}
			} else {
				cache.maps_ready = false;
			}
		} else if !dirty_inst_indices.is_empty() {
			cache.gpu_scene.clusters.update_dirty(&mut cache.instances, &dirty_inst_indices, &mut cache.gpu_scene.dirty_instances);
		}

		// 4. Detail normal maps check (only when pre-2022 materials).
		if !scene.materials.use_2022 && !cache.any_detail_lobe && (layout_changed || !full_reprepare.is_empty()) && cache.instances.iter().any(|inst| inst.lobe[2] > 0.0) {
			cache.any_detail_lobe = true;
			detail_maps = Some(self.detail_maps(&mut stats.missing));
		}

		// 5. Incremental bit-exact framing bounds + resident material maps check.
		let bounds = if !same_len {
			cache.bounds_cache = BoundsCache::from_scene(scene, &cache.drawn);
			cache.bounds_cache.bounds
		} else {
			cache.bounds_cache.update_dirty(scene, &cache.drawn, &bounds_dirty)
		};
		let bounds_at = Instant::now();
		if !defer_maps {
			if !cache.maps_ready {
				// `ClipKept::live()` (`whole_maps == true`) always loads textures whole and never uses
				// feedback residency, so skip the expensive `worth_feedback` scan and mark ready once loaded.
				let load_whole = clip.whole_maps
					|| !residency::worth_feedback(&draws, &cache.instances, views, bounds, self.residency_from.load(std::sync::atomic::Ordering::Relaxed));
				if load_whole {
					let mut seen = std::collections::HashSet::new();
					let whole: Vec<(&Arc<resources::GpuTexture>, u32)> = draws
						.iter()
						.flat_map(|draw| draw.material.maps.iter().flatten())
						.filter(|map| map.id != 0 && map.held().is_none_or(|held| held.base > 0) && seen.insert(map.id))
						.map(|map| (map, 0))
						.collect();
					// (a frame the GPU has no room for leaves them at the levels they hold, read again next frame)
					if whole.is_empty() || self.read_maps(&whole, scene, stats, clip.room_degrades)? {
						cache.maps_ready = true;
						cache.maps_levels_version = resources::levels_version();
					}
				}
			} else if !new_draw_indices.is_empty() {
				let mut seen = std::collections::HashSet::new();
				let whole: Vec<(&Arc<resources::GpuTexture>, u32)> = new_draw_indices
					.iter()
					.flat_map(|&idx| draws[idx].material.maps.iter().flatten())
					.filter(|map| map.id != 0 && map.held().is_none_or(|held| held.base > 0) && seen.insert(map.id))
					.map(|map| (map, 0))
					.collect();
				if !whole.is_empty() {
					if self.read_maps(&whole, scene, stats, clip.room_degrades)? {
						cache.maps_levels_version = resources::levels_version();
					} else {
						// (every map not whole read again next frame)
						cache.maps_ready = false;
					}
				}
			}
		}
		let maps_at = Instant::now();

		// 6. Sync dirty ranges to the persistent `InstanceData` GPU storage buffer.
		// Compact `InstanceSlot`/`SlotBounds` remain synchronized on CPU with dirty bits ready for
		// WP-X2 GPU culling (`GpuScene::sync_slots`), avoiding redundant GPU writes until consumed.
		let instance_buffer = cache.gpu_scene.sync_instances(&self.gpu, &cache.instances);
		let buffers_at = Instant::now();

		// 7. Light grid: skip completely when no dirty part is a lightgrid filler and sun/global_shadows unchanged.
		let light_grid_start = Instant::now();
		let grid_sun = (scene.environment.global_shadows && light_grid_enabled()).then(|| grid_sun_for(scene, views, bounds)).flatten();
		let need_grid = scene.environment.global_shadows != cache.last_global_shadows || grid_sun != cache.last_grid_sun || filler_touched;
		if need_grid {
			let grid = if !scene.environment.global_shadows || !light_grid_enabled() {
				cache.grid = None;
				None
			} else if super::resident_grid_enabled() {
				cache.grid = super::resident_grid(&self.gpu, lease, scene, grid_sun, cache.grid.take());
				cache.grid.as_ref().map(|grid| grid.drawn.clone())
			} else {
				self.light_grid(scene, lease, grid_sun, true)
			};
			light_grid = grid.as_ref().map(|g| (g.view.clone(), g.origin, g.size, g.sun));
			light_grid_texture = grid.as_ref().map(|g| g.texture.clone());
			if let Some(texture) = &light_grid_texture {
				lease.hand_out(texture);
			}
			cache.last_grid_sun = grid_sun;
			cache.last_global_shadows = scene.environment.global_shadows;
		}
		stats.light_grid_ms = light_grid_start.elapsed().as_secs_f64() * 1000.0;

		let instance_count = cache.instances.len().max(1);
		let no_lights = cache.no_lights.clone();
		let organic_changed = organic_noise.is_some() != prev_had_organic;
		let prepared_geom = Arc::new(prepared::PreparedGeometry {
			draws,
			instances: instance_buffer,
			no_lights,
			light_grid,
			light_grid_texture,
			bounds,
			organic_noise,
			surface_maps,
			detail_maps,
			part_draws,
			parts,
			draw_parts,
			instance_count,
			bytes: 0,
			held: 0,
			missing: Vec::new(),
			families: if full_reprepare.is_empty() && !layout_changed { prev_families } else { std::sync::OnceLock::new() },
			local_fillers: if local_filler_touched { Arc::new(std::sync::OnceLock::new()) } else { prev_local_fillers },
			frame_views: if organic_changed { Arc::new(std::sync::OnceLock::new()) } else { prev_frame_views },
		});
		cache.geometry = prepared_geom.clone();
		*clip.live_cache.lock() = Some(cache);
		if profile {
			let ms = |from: Instant, to: Instant| (to - from).as_secs_f64() * 1000.0;
			eprintln!(
				"profile: geometry split lookup {:.2}, loads and parts {:.2}, bounds {:.2}, maps {:.2}, buffers {:.2}, grid {:.2}, rest {:.2} (gpu_scene {} fast, {} skin_c/{} skin_def/{} skin_fb, {} full, len_chg={})",
				ms(started, looked_up),
				ms(looked_up, parts_at),
				ms(parts_at, bounds_at),
				ms(bounds_at, maps_at),
				ms(maps_at, buffers_at),
				stats.light_grid_ms,
				(Instant::now() - buffers_at).as_secs_f64() * 1000.0 - stats.light_grid_ms,
				fast_patches.len(),
				cached_skinned_count,
				deferred_skinned_count,
				fallback_skinned_count,
				full_reprepare.len(),
				!same_len,
			);
		}
		Ok(Some(prepared_geom))
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::scene::{Geometry, Part, Scene};

	#[test]
	fn bounds_cache_matches_framing_bounds_drawn_bit_for_bit() {
		let mut rng = 0xdead_beef_cafe_1234u64;
		fn next_u64(rng: &mut u64) -> u64 {
			*rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
			*rng
		}
		fn rand_f32(rng: &mut u64, lo: f32, hi: f32) -> f32 {
			let u = ((next_u64(rng) >> 40) as f32) / ((1u32 << 24) as f32);
			lo + (hi - lo) * u
		}
		let make_part = |pos: Vec3, size: Vec3| {
			Arc::new(Part {
				path: "P".into(),
				class: "Part".into(),
				cframe: Affine3A::from_translation(pos),
				size,
				geometry: Geometry::Block,
				color: Vec3::ONE,
				material: 256,
				material_variant: String::new(),
				transparency: 0.0,
				reflectance: 0.0,
				cast_shadow: true,
				shadow_only: false,
				double_sided: false,
				texture: None,
				vertex_color: Vec3::ONE,
				surface_appearance: None,
				decals: Vec::new(),
				surfaces: [0; 6],
				skeleton: None,
				body_part: None,
				composite: None,
				in_character: false,
				seed: 1,
				collision: None,
				referent: None,
			})
		};
		let n = 64usize;
		let mut scene = Scene::default();
		for _ in 0..n {
			scene.parts.push(make_part(
				Vec3::new(rand_f32(&mut rng, -100.0, 100.0), rand_f32(&mut rng, -50.0, 50.0), rand_f32(&mut rng, -100.0, 100.0)),
				Vec3::new(rand_f32(&mut rng, 1.0, 10.0), rand_f32(&mut rng, 1.0, 10.0), rand_f32(&mut rng, 1.0, 10.0)),
			));
		}
		let drawn = vec![None; n];
		let mut cache = BoundsCache::from_scene(&scene, &drawn);
		let assert_eq_bounds = |got: Option<(Vec3, Vec3)>, want: Option<(Vec3, Vec3)>, step: usize| {
			let (g, w) = (got.unwrap(), want.unwrap());
			assert_eq!([g.0.x.to_bits(), g.0.y.to_bits(), g.0.z.to_bits()], [w.0.x.to_bits(), w.0.y.to_bits(), w.0.z.to_bits()], "step {step} min");
			assert_eq!([g.1.x.to_bits(), g.1.y.to_bits(), g.1.z.to_bits()], [w.1.x.to_bits(), w.1.y.to_bits(), w.1.z.to_bits()], "step {step} max");
		};
		assert_eq_bounds(cache.bounds, scene.framing_bounds_drawn(&drawn), 0);
		for step in 1..=200 {
			let count = 1 + (next_u64(&mut rng) as usize % 8);
			let mut dirty = Vec::new();
			for _ in 0..count {
				let idx = next_u64(&mut rng) as usize % n;
				if !dirty.contains(&idx) {
					dirty.push(idx);
				}
			}
			for &idx in &dirty {
				let p = Arc::make_mut(&mut scene.parts[idx]);
				p.cframe = Affine3A::from_translation(Vec3::new(rand_f32(&mut rng, -120.0, 120.0), rand_f32(&mut rng, -60.0, 60.0), rand_f32(&mut rng, -120.0, 120.0)));
			}
			let got = cache.update_dirty(&scene, &drawn, &dirty);
			let want = scene.framing_bounds_drawn(&drawn);
			assert_eq_bounds(got, want, step);
		}
	}

	/// Multi-frame live GPU parity: `ClipKept::live()` (`LiveGpuCache` + `GpuScene` + fast effect
	/// bindings + conservative particle frustum filter) must match fresh `ClipKept::new()` pixel-for-pixel
	/// (0 differing bytes) across transform-only motion, material/transparency swaps, highlight changes,
	/// part spawn/despawn, local lights, both visible and off-frustum particle emitters, and a detail
	/// turned on under an emitter's unchanged texture, beside another emitter of that texture without one;
	/// and reports a detail or a particle texture that cannot be loaded as a fresh render does, once and under the
	/// emitter it names, however many emitters and groups share it, as they change and join.
	#[test]
	fn live_gpu_fast_path_matches_fresh_render_zero_pixel_diff() {
		use super::super::{CameraSpec, ClipKept, Renderer, ViewRequest, content_key, texture_files};
		use crate::scene::{Decal, Highlight, Light, LightKind, Tiling, particles::ParticleEmitter, playback::Birth};

		let state = std::env::temp_dir().join(format!("r-object-live-gpu-parity-{}", std::process::id()));
		let _ = std::fs::create_dir_all(&state);
		let gpu = crate::render::test_gpu();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(&state) });
		let renderer = Renderer::new(gpu, assets).expect("a renderer");

		// Pre-populate two remote-keyed textures for tiled-Texture scrolling and effect-URI reuse.
		let make_tex = |name: &str, uri: &str, hi: [u8; 4], lo: [u8; 4]| {
			let side = 32u32;
			let rgba: Vec<u8> = (0..side * side)
				.flat_map(|i| if ((i % side) / 8 + (i / side) / 8).is_multiple_of(2) { hi } else { lo })
				.collect();
			let mut img = r_object_image::Image::from_rgba8(side, side, rgba);
			r_object_image::generate_mips_with(&mut img, r_object_image::MipFilter::Triangle, true);
			let path = state.join(name);
			assert!(texture_files::write(&path, &img, TextureUse::Color));
			let key = transcode::image_key(uri);
			let _ = renderer
				.textures
				.get_or_load(&(content_key(&key), TextureUse::Color), || texture_files::open(&path, &key).ok_or_else(|| anyhow!("tex")));
		};
		let tile_uri = "rbxassetid://990011";
		let fx_uri_a = "rbxassetid://990022";
		let fx_uri_b = "rbxassetid://990033";
		make_tex("tile.tex", tile_uri, [240, 200, 40, 255], [30, 50, 180, 255]);
		make_tex("fx_a.tex", fx_uri_a, [255, 120, 80, 255], [255, 255, 255, 200]);
		make_tex("fx_b.tex", fx_uri_b, [80, 220, 255, 255], [200, 255, 255, 200]);

		let make_part = |name: &str, pos: Vec3, size: Vec3, color: Vec3, transparency: f32, material: u32| {
			Arc::new(Part {
				path: format!("Workspace.{name}"),
				class: "Part".into(),
				cframe: Affine3A::from_translation(pos),
				size,
				geometry: Geometry::Block,
				color,
				material,
				material_variant: String::new(),
				transparency,
				reflectance: 0.0,
				cast_shadow: true,
				shadow_only: false,
				double_sided: false,
				texture: None,
				vertex_color: Vec3::ONE,
				surface_appearance: None,
				decals: Vec::new(),
				surfaces: [0; 6],
				skeleton: None,
				body_part: None,
				composite: None,
				in_character: false,
				seed: 7,
				collision: None,
				referent: None,
			})
		};

		for scene_live in [false, true] {
			let mut scene = Scene { live: scene_live, play: true, ..Default::default() };
			scene.parts.push(make_part("Floor", Vec3::new(0.0, -1.0, 0.0), Vec3::new(40.0, 2.0, 40.0), Vec3::new(0.45, 0.48, 0.52), 0.0, 256));
			scene.parts.push(make_part("MoverA", Vec3::new(-4.0, 2.0, 0.0), Vec3::new(3.0, 3.0, 3.0), Vec3::new(0.85, 0.25, 0.2), 0.0, 256));
			scene.parts.push(make_part("MoverB", Vec3::new(4.0, 2.5, -1.0), Vec3::new(2.5, 4.0, 2.5), Vec3::new(0.2, 0.7, 0.9), 0.35, 1568));
			scene.parts.push(make_part("Swapper", Vec3::new(0.0, 1.5, 4.0), Vec3::new(3.0, 2.0, 3.0), Vec3::new(0.25, 0.85, 0.35), 0.0, 1088));
			// Attach a tiled Texture decal on Floor top face (tests fast decal-tiling patch!).
			Arc::make_mut(&mut scene.parts[0]).decals.push(Decal {
				face: 1,
				texture: tile_uri.into(),
				color: Vec3::ONE,
				transparency: 0.0,
				z_index: 1,
				tiling: Some(Tiling { studs_per_tile_u: 4.0, studs_per_tile_v: 4.0, offset_studs_u: 0.0, offset_studs_v: 0.0 }),
				uv_offset: [0.0; 2],
				uv_scale: [1.0; 2],
			});
			scene.lights.push(Light {
				path: "Workspace.Lamp".into(),
				kind: LightKind::Point,
				cframe: Affine3A::from_translation(Vec3::new(0.0, 8.0, 0.0)),
				part_size: Vec3::ZERO,
				color: Vec3::new(1.0, 0.92, 0.8),
				brightness: 2.0,
				range: 24.0,
				angle: 90.0,
				face: 0,
				shadows: true,
				placed: false,
			});

			let make_emitter = |path: &str, pos: Vec3, tex: Option<&str>| ParticleEmitter {
				path: path.into(),
				cframe: Affine3A::from_translation(pos),
				size: Vec3::splat(2.0),
				attachment: false,
				enabled: true,
				rate: 20.0,
				lifetime: (1.0, 1.0),
				speed: (2.0, 3.0),
				spread_angle: glam::Vec2::new(10.0, 10.0),
				acceleration: Vec3::ZERO,
				drag: 0.0,
				velocity_inheritance: 0.0,
				locked_to_part: false,
				emission_direction: 1,
				shape: 0,
				shape_in_out: 0,
				shape_style: 0,
				shape_partial: 1.0,
				rotation: (0.0, 0.0),
				rot_speed: (0.0, 0.0),
				size_keys: vec![(0.0, 1.0, 0.0), (1.0, 1.0, 0.0)],
				squash: vec![(0.0, 0.0, 0.0), (1.0, 0.0, 0.0)],
				transparency: vec![(0.0, 0.0, 0.0), (1.0, 1.0, 0.0)],
				color: vec![(0.0, Vec3::ONE), (1.0, Vec3::ONE)],
				light_emission: 0.0,
				light_influence: 1.0,
				brightness: 1.0,
				texture: tex.map(str::to_string),
				orientation: 0,
				z_offset: 0.0,
				time_scale: 1.0,
				flipbook_layout: 0,
				flipbook_mode: 0,
				flipbook_framerate: (1.0, 1.0),
				flipbook_start_random: false,
				flipbook_blend_frames: false,
				flipbook_size: (1, 1),
				bursts: Vec::new(),
				referent: None,
				births: Some(std::sync::Arc::new(std::collections::VecDeque::from([Birth {
					born: 0.0,
					spawned: 0.0,
					cframe: Affine3A::from_translation(pos),
					velocity: Vec3::ZERO,
					size: Vec3::splat(2.0),
					follow: None,
					stream: 1,
					index: 0,
				}]))),
				clocks: (0.25, 0.25),
				follow: None,
				seed: 42,
				emit_count: None,
				mount: None,
				cap: crate::scene::particles::EMISSION_CAP,
				linear: false,
				white_share: 0.0,
				size_seconds: None,
				alpha_ramp: (0.0, 0.0),
				spin_texture: false,
				first_pack: false,
				wind: Vec3::ZERO,
				layers: None,
			};
			// One visible textured emitter, one far behind the camera, and one visible Beam whose texture cycles.
			scene.particles.push(make_emitter("Workspace.VisibleFx", Vec3::new(0.0, 3.0, 0.0), Some(fx_uri_a)));
			scene.particles.push(make_emitter("Workspace.BehindFx", Vec3::new(0.0, 3.0, -500.0), Some(fx_uri_b)));
			scene.beams.push(crate::scene::beams::Beam {
				path: "Workspace.Ribbon".into(),
				referent: rbx_dom_weak::types::Ref::none(),
				attachment0: Affine3A::from_translation(Vec3::new(-3.0, 4.0, 0.0)),
				attachment1: Affine3A::from_translation(Vec3::new(3.0, 4.0, 0.0)),
				color: vec![(0.0, Vec3::ONE), (1.0, Vec3::ONE)],
				transparency: vec![(0.0, 0.0, 0.0), (1.0, 0.0, 0.0)],
				brightness: 1.0,
				light_emission: 0.0,
				light_influence: 0.0,
				texture: Some(fx_uri_a.to_string()),
				texture_length: 1.0,
				texture_mode: 0,
				texture_speed: 0.0,
				texture_offset: 0.0,
				width0: 1.5,
				width1: 1.5,
				curve_size0: 0.0,
				curve_size1: 0.0,
				segments: 4,
				face_camera: true,
				z_offset: 0.0,
			});

			let kept = ClipKept::live();
			let views = [ViewRequest {
				width: 160,
				height: 90,
				camera: CameraSpec::LookAt { eye: [14.0, 11.0, -14.0], target: [0.0, 1.5, 0.0], fov: 65.0 },
				..Default::default()
			}];

			let detail_of = |uri: &str| {
				let constant = |value: f32| vec![(0.0, value, 0.0), (1.0, value, 0.0)];
				Some(Box::new(crate::scene::particles::Layers {
					detail: Some(crate::scene::particles::Layer {
						texture: uri.to_string(),
						size: constant(0.5),
						squash: constant(0.0),
						scroll_x: constant(0.0),
						scroll_y: constant(0.0),
						rotation: (0.0, 0.0),
						rot_speed: (0.0, 0.0),
					}),
					warp: None,
					base_warp: constant(1.0),
					detail_warp: constant(1.0),
					erosion: constant(0.0),
				}))
			};
			let absent = "rbxassetid://990044";
			let (absent_x, absent_y) = ("rbxassetid://990045", "rbxassetid://990046");
			for frame in 0..24usize {
				match frame {
					0 => {}
					1..=3 => {
						let t = frame as f32;
						let a = Arc::make_mut(&mut scene.parts[1]);
						a.cframe = Affine3A::from_rotation_translation(glam::Quat::from_rotation_y(t * 0.4), Vec3::new(-4.0 + t * 1.2, 2.0 + t * 0.3, t * 0.5));
						let b = Arc::make_mut(&mut scene.parts[2]);
						b.cframe = Affine3A::from_translation(Vec3::new(4.0 - t * 0.6, 2.5, -1.0 + t * 0.7));
						// Pulse in-bucket transparency on MoverB (exercises fast transparency patch!).
						b.transparency = 0.2 + t * 0.15;
						// Scroll tiled texture without moving Floor (exercises tiling-only fast patch).
						if let Some(tiling) = &mut Arc::make_mut(&mut scene.parts[0]).decals[0].tiling {
							tiling.offset_studs_u = t * 0.75;
							tiling.offset_studs_v = -t * 0.5;
						}
					}
					4 => {}
					5 => {
						let a = Arc::make_mut(&mut scene.parts[1]);
						a.cframe = Affine3A::from_translation(Vec3::new(-1.0, 3.0, 1.5));
						let s = Arc::make_mut(&mut scene.parts[3]);
						s.color = Vec3::new(0.95, 0.8, 0.15);
						s.transparency = 0.4;
						s.material = 288;
					}
					6 => {
						scene.highlights.push(Highlight {
							parts: vec![1],
							fill_color: Vec3::new(1.0, 0.1, 0.1),
							fill_transparency: 0.5,
							outline_color: Vec3::ONE,
							outline_transparency: 0.0,
							depth_mode: 0,
						});
					}
					7 => {
						scene.highlights.clear();
						let a = Arc::make_mut(&mut scene.parts[1]);
						a.cframe = Affine3A::from_translation(Vec3::new(1.5, 2.2, -2.0));
					}
					8 => {
						scene.parts.push(make_part("Spawned", Vec3::new(-3.0, 2.0, -3.0), Vec3::new(2.0, 2.0, 2.0), Vec3::new(0.9, 0.3, 0.8), 0.0, 256));
					}
					9 => {
						let spawned = Arc::make_mut(&mut scene.parts[4]);
						spawned.cframe = Affine3A::from_translation(Vec3::new(-2.0, 3.0, -2.0));
					}
					10 => {
						// Despawn part (exercises incremental !same_len removal) + swap emitter & beam URIs to cached fx_uri_b.
						scene.parts.pop();
						scene.particles[0].texture = Some(fx_uri_b.to_string());
						scene.beams[0].texture = Some(fx_uri_b.to_string());
					}
					11 => {
						// Swap emitter & beam URIs back to cached fx_uri_a (exercises FastEffectBindings in-place Arc::make_mut reuse).
						scene.particles[0].texture = Some(fx_uri_a.to_string());
						scene.beams[0].texture = Some(fx_uri_a.to_string());
					}
					12 => {
						// Remove off-frustum emitter + move + scroll simultaneously.
						scene.particles.pop();
						if let Some(tiling) = &mut Arc::make_mut(&mut scene.parts[0]).decals[0].tiling {
							tiling.offset_studs_u = 3.25;
						}
					}
					13 => {
						// A detail turned on under the same texture (in place: its bind group binds the detail)
						scene.particles[0].layers = detail_of(fx_uri_b);
					}
					14 => {
						// A second emitter of the same texture without a detail (assembled: one group each)
						scene.particles.push(make_emitter("Workspace.PlainFx", Vec3::new(2.0, 3.0, 2.0), Some(fx_uri_a)));
					}
					15 => {
						// The two trade the detail (in place, both from the cache)
						scene.particles[0].layers = None;
						scene.particles[1].layers = detail_of(fx_uri_b);
					}
					16 => {
						// Both emitters of the texture under a detail that cannot be loaded (one group, two emitters)
						scene.particles[0].layers = detail_of(absent);
						scene.particles[1].layers = detail_of(absent);
					}
					17 => {
						// The first drops its detail: the second's failed one is still reported, from the entry they shared
						scene.particles[0].layers = None;
					}
					18 => {
						// The first takes it back, the second on another texture (two groups that share the failed detail)
						scene.particles[0].layers = detail_of(absent);
						scene.particles[1].texture = Some(fx_uri_b.to_string());
					}
					19 => {
						// A third joins without a layer (assembled from the cache: two groups share the failed detail)
						scene.particles.push(make_emitter("Workspace.ThirdFx", Vec3::new(-2.0, 3.0, 2.0), Some(fx_uri_a)));
					}
					20 => {
						// A texture that cannot be loaded under two groups: the second emitter's (with the failed detail) and the third's
						scene.particles[1].texture = Some(absent_x.to_string());
						scene.particles[2].texture = Some(absent_x.to_string());
					}
					21 => {
						// A fourth joins (assembled: the two groups share the failed texture)
						scene.particles.push(make_emitter("Workspace.FourthFx", Vec3::new(2.0, 3.0, -2.0), Some(fx_uri_a)));
					}
					22 => {
						// Another texture that cannot be loaded, the fourth's and a fifth's (one group of two emitters)
						scene.particles[3].texture = Some(absent_y.to_string());
						scene.particles.push(make_emitter("Workspace.FifthFx", Vec3::new(-2.0, 3.0, -2.0), Some(absent_y)));
					}
					23 => {
						// A sixth joins (assembled: two failed textures, each shared by two emitters)
						scene.particles.push(make_emitter("Workspace.SixthFx", Vec3::new(0.0, 3.0, 3.0), Some(fx_uri_b)));
					}
					_ => unreachable!(),
				}
				let (fast_imgs, fast_stats) = renderer.render_kept(&scene, &views, &kept).expect("fast render");
				let fresh = ClipKept::new();
				let (ref_imgs, ref_stats) = renderer.render_kept(&scene, &views, &fresh).expect("fresh render");
				if frame >= 16 {
					let reported = |missing: &[String]| missing.iter().filter(|line| line.contains(absent) && line.ends_with("(its layer is not drawn)")).cloned().collect::<Vec<_>>();
					assert_eq!(reported(&ref_stats.missing).len(), 1, "live={scene_live} frame {frame}: a fresh render reports the failed detail once: {:?}", ref_stats.missing);
					assert_eq!(reported(&fast_stats.missing), reported(&ref_stats.missing), "live={scene_live} frame {frame}: the fast path reports the failed detail as a fresh render does");
				}
				let not_drawn = |missing: &[String]| missing.iter().filter(|line| line.ends_with("(its layer is not drawn)") || line.ends_with("(its particles are not drawn)")).cloned().collect::<Vec<_>>();
				assert_eq!(not_drawn(&fast_stats.missing), not_drawn(&ref_stats.missing), "live={scene_live} frame {frame}: the fast path reports what is not drawn as a fresh render does");
				if frame >= 22 {
					assert!(ref_stats.missing.iter().any(|line| line.contains(absent_y)), "live={scene_live} frame {frame}: {:?}", ref_stats.missing);
				}
				assert!(kept.live_cache.lock().is_some(), "live={scene_live} frame {frame}: live_cache must stay seeded");
				let diff_pixels = fast_imgs[0]
					.rgba
					.chunks_exact(4)
					.zip(ref_imgs[0].rgba.chunks_exact(4))
					.filter(|(a, b)| a != b)
					.count();
				assert_eq!(diff_pixels, 0, "live={scene_live} frame {frame}: LiveGpuCache diverged by {diff_pixels} pixels vs fresh render");
			}
		}
		let _ = std::fs::remove_dir_all(&state);
	}

	/// A kept view whose parts move every frame keeps its GPU-driven draws' caches at what the scene draws: a part prepared
	/// again (a new id each frame it moves) forgets its old id's draw records and occluder. Kept (`R_OBJECT_KEEP_REPLACED_DRAWS=1`),
	/// they grow by every moving part's draws a frame, as they did without bound in a live session.
	#[test]
	fn moving_parts_leave_the_draw_caches_at_the_scenes_size() {
		use super::super::{CameraSpec, ClipKept, Renderer, ViewRequest};
		let state = std::env::temp_dir().join(format!("r-object-live-gpu-caches-{}", std::process::id()));
		let _ = std::fs::create_dir_all(&state);
		let gpu = crate::render::test_gpu();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(&state) });
		let renderer = Renderer::new(gpu, assets).expect("a renderer");
		// (the caches are the GPU-driven path's: a software adapter such as a CI runner's WARP, or R_OBJECT_GPU_DRIVEN=0, draws
		// on the legacy path, which keeps none)
		if !renderer.draws_gpu_driven() {
			eprintln!("skipped: this device draws on the legacy path ({}), which keeps no indirect draw caches", renderer.gpu.adapter_info.name);
			let _ = std::fs::remove_dir_all(&state);
			return;
		}
		let part = |name: String, pos: Vec3| {
			Arc::new(Part {
				path: format!("Workspace.{name}"),
				class: "Part".into(),
				cframe: Affine3A::from_translation(pos),
				size: Vec3::splat(2.0),
				geometry: Geometry::Block,
				color: Vec3::new(0.8, 0.3, 0.2),
				material: 256,
				material_variant: String::new(),
				transparency: 0.0,
				reflectance: 0.0,
				cast_shadow: true,
				shadow_only: false,
				double_sided: false,
				texture: None,
				vertex_color: Vec3::ONE,
				surface_appearance: None,
				decals: Vec::new(),
				surfaces: [0; 6],
				skeleton: None,
				body_part: None,
				composite: None,
				in_character: false,
				seed: 7,
				collision: None,
				referent: None,
			})
		};
		let views = [ViewRequest { width: 64, height: 36, camera: CameraSpec::LookAt { eye: [14.0, 11.0, -14.0], target: [0.0, 1.5, 0.0], fov: 65.0 }, ..Default::default() }];
		let movers = 8;
		let frames = 90;
		let run = |keep: bool| {
			super::super::keep_replaced_draws(keep);
			let mut scene = Scene { live: true, play: true, ..Default::default() };
			scene.parts.push(Arc::new(Part { size: Vec3::new(40.0, 2.0, 40.0), ..(*part("Floor".into(), Vec3::new(0.0, -1.0, 0.0))).clone() }));
			for i in 0..movers {
				scene.parts.push(part(format!("Mover{i}"), Vec3::new(i as f32 * 2.0 - 8.0, 2.0, 0.0)));
			}
			let kept = ClipKept::live();
			// (the most it held: a texture's residency changing, as other tests' loads do, clears the cache at any frame)
			let mut most = 0;
			for frame in 0..frames {
				for (i, mover) in scene.parts.iter_mut().enumerate().skip(1) {
					Arc::make_mut(mover).cframe = Affine3A::from_translation(Vec3::new(i as f32 * 2.0 - 8.0, 2.0 + frame as f32 * 0.05, 0.0));
				}
				renderer.render_kept(&scene, &views, &kept).expect("a frame");
				most = most.max(kept.indirect.cache_lens().0);
			}
			most
		};
		let kept = run(true);
		let forgotten = run(false);
		super::super::keep_replaced_draws(false);
		eprintln!("draw cache over {frames} frames of {movers} moving parts, at most: kept {kept} records, forgotten {forgotten}");
		assert!(forgotten <= (movers + 1) * 4, "the cache holds the scene's draws, not every frame's ({forgotten} records)");
		assert!(kept > forgotten * 4, "kept: the cache grows by the moving parts' draws each frame ({kept} records)");
		let _ = std::fs::remove_dir_all(&state);
	}
}
