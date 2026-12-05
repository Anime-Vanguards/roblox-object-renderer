//! What a live view keeps of its last frame's shadow maps ([`super::ClipKept`]): a shadowed light's faces, or a sun
//! cascade, drawn by the same casters under the same projection hold the same texels, so a frame draws again only
//! the lights and cascades whose casters or projection changed, and blurs only their moments.
//!
//! A part kept from the last frame keeps its preparation, and with it its id (prepared::PreparedPart::id): its draws,
//! meshes and instances are the ones it drew with then. A part that moved, posed or changed in any way is prepared
//! anew, under a new id: a light or cascade one of its draws reached then (its id gone) or reaches now (a fresh
//! part's draw) is drawn again, as is one whose cut-out casters' colour maps hold other levels than they did.
//!
//! The maps live here between frames, not in the render targets' pool. What a frame drew into them is what they
//! hold once it is submitted ([`Frame::commit`]); a frame that never got there leaves nothing kept.

use std::collections::HashSet;
use std::sync::Arc;

use glam::Vec3;
use parking_lot::Mutex;

use super::prepared::PreparedGeometry;
use super::resources::GpuTexture;
use super::{DrawItem, ShadowLight, SunCascade, SunPlace, culling};

#[derive(Default)]
pub(super) struct KeptShadows {
	state: Mutex<State>,
}

#[derive(Default)]
struct State {
	/// The parts the maps below were drawn from, by id, in their frame's order
	parts: Vec<u64>,
	lights: Option<Lights>,
	sun: Option<Sun>,
	/// A frame began and did not commit: what is kept may not be what it holds
	open: bool,
}

/// The local lights' maps: their depth faces, SurfaceLights' moments and point and spot lights' moments.
struct Lights {
	/// The maps' sizes and layers, and each light's kind (its moments' layers follow the kinds before it)
	shape: [u32; 5],
	kinds: Vec<u8>,
	depth: wgpu::Texture,
	moments: Option<wgpu::Texture>,
	points: Option<wgpu::Texture>,
	/// By the light's place among the frame's shadowed lights
	kept: Vec<KeptLight>,
}

/// What drew a light's maps.
#[derive(Clone)]
pub(super) struct KeptLight {
	light: [u32; 11],
	casters: HashSet<u64>,
	cuts: Vec<(Arc<GpuTexture>, Option<u32>)>,
	pub drawn: [bool; 6],
}

/// The sun's moment atlas, where each cascade lies in it, and what drew each.
struct Sun {
	size: (u32, u32),
	places: Vec<SunPlace>,
	atlas: wgpu::Texture,
	kept: Vec<KeptCascade>,
}

#[derive(Clone)]
pub(super) struct KeptCascade {
	cascade: Vec<u32>,
	casters: HashSet<u64>,
	cuts: Vec<(Arc<GpuTexture>, Option<u32>)>,
}

/// A frame of a kept view: what changed since the last one's maps, and what it draws into them.
pub(super) struct Frame<'a> {
	kept: &'a KeptShadows,
	/// The ids of the last frame's parts not in this one
	gone: HashSet<u64>,
	/// The draws of this frame's parts not in the last one (in the casters' geometry)
	fresh: Vec<usize>,
	lights: Mutex<Option<Lights>>,
	sun: Mutex<Option<Sun>>,
	/// The lights drawn again of those shadowed, the cascades drawn again of the sun's (ROR_PROFILE's note)
	drawn: Mutex<[usize; 4]>,
}

/// The lights a frame draws again and the maps it draws them into ([`Frame::lights`]).
pub(super) struct LightsUse {
	/// By the light's place: whether it is drawn
	pub dirty: Vec<bool>,
	pub depth: wgpu::Texture,
	pub moments: Option<wgpu::Texture>,
	pub points: Option<wgpu::Texture>,
	/// The kept lights' faces that hold a caster ([`KeptLight::drawn`]; none for the dirty)
	pub drawn: Vec<[bool; 6]>,
	shape: [u32; 5],
	kinds: Vec<u8>,
	/// What drew the dirty lights, as they are drawn
	pub drew: Vec<Option<KeptLight>>,
	/// What drew the kept ones
	previous: Vec<KeptLight>,
}

/// The cascades a frame draws again and the atlas ([`Frame::sun`]).
pub(super) struct SunUse {
	pub dirty: Vec<bool>,
	/// Every cascade is drawn (the atlas is cleared as a frame drawn anew clears it)
	pub all: bool,
	pub atlas: wgpu::Texture,
	size: (u32, u32),
	places: Vec<SunPlace>,
	pub drew: Vec<Option<KeptCascade>>,
	previous: Vec<KeptCascade>,
}

impl KeptShadows {
	/// A frame begins for `geometry`'s parts (its casters'): what changed since the last frame's maps.
	pub fn frame(&self, geometry: &PreparedGeometry) -> Frame<'_> {
		let mut state = self.state.lock();
		if std::mem::replace(&mut state.open, true) {
			// (the last frame never committed: its maps may hold half of what it drew)
			state.lights = None;
			state.sun = None;
		}
		let ids: Vec<u64> = geometry.parts.iter().map(|part| part.id).collect();
		let mut gone = HashSet::new();
		let mut fresh_parts = vec![false; ids.len()];
		if state.lights.is_some() || state.sun.is_some() {
			if state.parts.len() == ids.len() && state.parts == ids {
				// (nothing changed)
			} else {
				let now: HashSet<u64> = ids.iter().copied().collect();
				let then: HashSet<u64> = state.parts.iter().copied().collect();
				gone.extend(state.parts.iter().copied().filter(|id| !now.contains(id)));
				for (fresh, id) in fresh_parts.iter_mut().zip(&ids) {
					*fresh = !then.contains(id);
				}
			}
		}
		state.parts = ids;
		let fresh = geometry.draw_parts.iter().enumerate().filter(|&(_, &part)| fresh_parts.get(part as usize).copied().unwrap_or(true)).map(|(draw, _)| draw).collect();
		Frame { kept: self, gone, fresh, lights: Mutex::new(None), sun: Mutex::new(None), drawn: Mutex::new([0; 4]) }
	}

	/// Nothing is kept (a frame of more views than one, or one drawn without these maps).
	pub fn forget(&self) {
		let mut state = self.state.lock();
		state.lights = None;
		state.sun = None;
		state.open = false;
	}
}

fn light_bits(light: &ShadowLight) -> [u32; 11] {
	[light.origin.x, light.origin.y, light.origin.z, light.reach, light.aim.x, light.aim.y, light.aim.z, light.aim.w, light.near, light.face, light.range].map(f32::to_bits)
}

fn cascade_bits(cascade: &SunCascade, sun: Vec3, whole: bool) -> Vec<u32> {
	let mut bits = vec![cascade.index as u32, cascade.texels, cascade.taps, u32::from(whole)];
	bits.extend([cascade.center.x, cascade.center.y, cascade.center.z, cascade.radius, cascade.far, cascade.reach, cascade.sigma, sun.x, sun.y, sun.z].map(f32::to_bits));
	bits.extend(cascade.view_proj.to_cols_array().map(f32::to_bits));
	bits
}

/// The colour maps of the cut-out casters among `draws`, with the level each holds from now.
fn cuts<'a>(draws: impl Iterator<Item = &'a DrawItem>) -> Vec<(Arc<GpuTexture>, Option<u32>)> {
	draws.filter(|draw| draw.shadow_cutout).filter_map(|draw| draw.material.maps[0].clone()).map(|map| {
		let base = map.held().map(|held| held.base);
		(map, base)
	}).collect()
}

fn cuts_hold(cuts: &[(Arc<GpuTexture>, Option<u32>)]) -> bool {
	cuts.iter().all(|(map, base)| map.held().map(|held| held.base) == *base)
}

/// The place of `draw` in `draws` (it is one of them).
fn draw_index(draws: &[DrawItem], draw: &DrawItem) -> usize {
	let index = (std::ptr::from_ref(draw) as usize).wrapping_sub(draws.as_ptr() as usize) / std::mem::size_of::<DrawItem>();
	assert!(draws.get(index).is_some_and(|found| std::ptr::eq(found, draw)), "a caster is one of its geometry's draws");
	index
}

fn layered(device: &wgpu::Device, label: &str, size: u32, layers: u32, format: wgpu::TextureFormat, usage: wgpu::TextureUsages) -> wgpu::Texture {
	device.create_texture(&wgpu::TextureDescriptor {
		label: Some(label),
		size: wgpu::Extent3d { width: size, height: size, depth_or_array_layers: layers },
		mip_level_count: 1,
		sample_count: 1,
		dimension: wgpu::TextureDimension::D2,
		format,
		usage,
		view_formats: &[],
	})
}

impl Frame<'_> {
	/// The ids of the parts whose draws `draws` (of `geometry`) are.
	pub fn ids<'a>(geometry: &PreparedGeometry, draws: impl Iterator<Item = &'a DrawItem>) -> HashSet<u64> {
		draws.map(|draw| geometry.parts[geometry.draw_parts[draw_index(&geometry.draws, draw)] as usize].id).collect()
	}

	/// The local lights' maps for `lights` (the frame's shadowed lights in their order) at `size` texels in `layers`
	/// depth layers and `moments` SurfaceLight moment layers (made here when none are kept), the point and spot lights'
	/// moments kept (`points`: their layers and size; made where they are drawn when none are), and which lights
	/// are drawn again: those the last frame's maps do not hold as these casters would draw them.
	#[allow(clippy::too_many_arguments)]
	pub fn lights(&self, device: &wgpu::Device, geometry: &PreparedGeometry, lights: &[ShadowLight], size: u32, layers: u32, moments: (u32, wgpu::TextureFormat), points: (u32, u32), depth_format: wgpu::TextureFormat) -> LightsUse {
		let shape = [size, layers, moments.0, points.0, points.1];
		// (a point or spot light's moments, six layers, and a SurfaceLight's, one aimed or six, each after those of its kind
		// before it)
		let kinds: Vec<u8> = lights.iter().map(|light| if light.face <= 0.0 { 0 } else if light.aim.w > 0.0 { 1 } else { 2 }).collect();
		let mut state = self.kept.state.lock();
		let kept = state.lights.take().filter(|kept| kept.shape == shape && kept.kinds == kinds);
		let reaches = |light: &ShadowLight, draw: &DrawItem| draw.casts_light_shadow && !draw.decal && draw.bound.0.distance(light.origin) <= light.reach + draw.bound.1 * 2.0;
		let dirty: Vec<bool> = lights
			.iter()
			.enumerate()
			.map(|(index, light)| {
				let Some(held) = kept.as_ref().and_then(|kept| kept.kept.get(index)) else {
					return true;
				};
				held.light != light_bits(light) || self.gone.iter().any(|id| held.casters.contains(id)) || self.fresh.iter().any(|&draw| reaches(light, &geometry.draws[draw])) || !cuts_hold(&held.cuts)
			})
			.collect();
		let drawn = lights.iter().enumerate().map(|(index, _)| kept.as_ref().and_then(|kept| kept.kept.get(index)).map_or([false; 6], |held| held.drawn)).collect();
		let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
		let (depth, moment_maps, point_maps, previous) = match kept {
			Some(kept) => (kept.depth, kept.moments, kept.points, kept.kept),
			None => (
				layered(device, "kept light shadow maps", size, layers, depth_format, usage),
				(moments.0 > 0).then(|| layered(device, "kept surface shadow moments", size, moments.0, moments.1, usage)),
				None,
				Vec::new(),
			),
		};
		LightsUse { drew: vec![None; lights.len()], dirty, depth, moments: moment_maps, points: point_maps, drawn, shape, kinds, previous }
	}

	/// What drew light `index` again: its casters (`casters`, of `geometry`) and its faces' that hold one.
	pub fn drew_light<'a>(using: &mut LightsUse, index: usize, light: &ShadowLight, geometry: &PreparedGeometry, casters: impl Iterator<Item = &'a DrawItem> + Clone) {
		using.drew[index] = Some(KeptLight { light: light_bits(light), casters: Self::ids(geometry, casters.clone()), cuts: cuts(casters), drawn: [false; 6] });
	}

	/// The lights' maps as this frame leaves them (kept once it is submitted: [`Frame::commit`]); `drawn` by face.
	pub fn lights_done(&self, using: LightsUse, drawn: &[bool]) {
		let LightsUse { depth, moments, points, shape, kinds, drew, previous, .. } = using;
		{
			let mut counts = self.drawn.lock();
			counts[0] = drew.iter().filter(|drew| drew.is_some()).count();
			counts[1] = drew.len();
		}
		let mut kept: Vec<KeptLight> = Vec::with_capacity(drew.len());
		for (index, drew) in drew.into_iter().enumerate() {
			let mut light = match drew {
				Some(light) => light,
				None => match previous.get(index) {
					Some(light) => light.clone(),
					// (a light neither drawn nor kept: nothing of it is kept)
					None => return,
				},
			};
			light.drawn.copy_from_slice(&drawn[index * 6..index * 6 + 6]);
			kept.push(light);
		}
		*self.lights.lock() = Some(Lights { shape, kinds, depth, moments, points, kept });
	}

	/// The sun's atlas for `cascades` laid out at `places` in an atlas of `size`, and which cascades are drawn again.
	#[allow(clippy::too_many_arguments)]
	pub fn sun(&self, device: &wgpu::Device, geometry: &PreparedGeometry, cascades: &[SunCascade], places: &[SunPlace], size: (u32, u32), sun: Vec3, whole: bool, format: wgpu::TextureFormat) -> SunUse {
		let mut state = self.kept.state.lock();
		let kept = state.sun.take().filter(|kept| kept.size == size && kept.places == places);
		let dirty: Vec<bool> = cascades
			.iter()
			.enumerate()
			.map(|(index, cascade)| {
				let Some(held) = kept.as_ref().and_then(|kept| kept.kept.get(index)) else {
					return true;
				};
				let frustum = culling::Frustum::new(cascade.view_proj);
				held.cascade != cascade_bits(cascade, sun, whole)
					|| self.gone.iter().any(|id| held.casters.contains(id))
					|| self.fresh.iter().map(|&draw| &geometry.draws[draw]).any(|draw| draw.casts_shadow && !draw.decal && cascade.reaches(draw, sun) && draw.in_frustum(&frustum))
					|| !cuts_hold(&held.cuts)
			})
			.collect();
		let all = dirty.iter().all(|&dirty| dirty);
		let (atlas, previous) = match kept {
			Some(kept) => (kept.atlas, kept.kept),
			None => (device.create_texture(&wgpu::TextureDescriptor {
				label: Some("kept sun moments"),
				size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
				mip_level_count: 1,
				sample_count: 1,
				dimension: wgpu::TextureDimension::D2,
				format,
				usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
				view_formats: &[],
			}), Vec::new()),
		};
		SunUse { drew: vec![None; cascades.len()], dirty, all, atlas, size, places: places.to_vec(), previous }
	}

	/// What drew cascade `index` again (its casters, of `geometry`).
	pub fn drew_cascade<'a>(using: &mut SunUse, index: usize, cascade: &SunCascade, sun: Vec3, whole: bool, geometry: &PreparedGeometry, casters: impl Iterator<Item = &'a DrawItem> + Clone) {
		using.drew[index] = Some(KeptCascade { cascade: cascade_bits(cascade, sun, whole), casters: Self::ids(geometry, casters.clone()), cuts: cuts(casters) });
	}

	/// The atlas as this frame leaves it (kept once it is submitted).
	pub fn sun_done(&self, using: SunUse) {
		let SunUse { atlas, size, places, drew, previous, .. } = using;
		{
			let mut counts = self.drawn.lock();
			counts[2] = drew.iter().filter(|drew| drew.is_some()).count();
			counts[3] = drew.len();
		}
		let mut kept = Vec::with_capacity(drew.len());
		for (index, drew) in drew.into_iter().enumerate() {
			match drew.or_else(|| previous.get(index).cloned()) {
				Some(cascade) => kept.push(cascade),
				None => return,
			}
		}
		*self.sun.lock() = Some(Sun { size, places, atlas, kept });
	}

	/// How much of the maps this frame drew again (ROR_PROFILE's note).
	pub fn summary(&self) -> String {
		let [lights, of_lights, cascades, of_cascades] = *self.drawn.lock();
		format!("{} of {} lights and {} of {} cascades drawn again, {} parts gone, {} draws fresh", lights, of_lights, cascades, of_cascades, self.gone.len(), self.fresh.len())
	}

	/// The frame was submitted: its maps hold what it drew.
	pub fn commit(self) {
		let mut state = self.kept.state.lock();
		state.lights = self.lights.into_inner();
		state.sun = self.sun.into_inner();
		state.open = false;
	}
}
