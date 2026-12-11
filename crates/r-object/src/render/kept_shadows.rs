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
//!
//! With the static casters kept apart ([`SplitLight`], on unless `R_OBJECT_STATIC_SHADOW_SPLIT=0`) a light's face is not
//! drawn again whole when a part it shadows moves: only the texels that part covered and covers, from the face's
//! static casters' depth and its moving ones.

use std::collections::HashSet;
use std::sync::{Arc, Weak};

use glam::{Affine3A, Mat4, Vec3, Vec4};
use parking_lot::Mutex;

use super::prepared::{PreparedGeometry, PreparedPart};
use super::resources::{GpuMesh, GpuTexture};
use super::{DrawItem, ShadowLight, SunCascade, SunPlace, culling};

#[derive(Default)]
pub(super) struct KeptShadows {
	state: Mutex<State>,
	/// Its lights' faces keep their static casters apart ([`SplitLight`])
	split: bool,
}

/// Shadow-relevant signature of a [`PreparedPart`]: two parts with the same signature cast identical depth in every
/// sun cascade and local-light face, even if colour, material, reflectance, decals, or non-cutout transparency changed.
#[derive(Clone)]
enum ShadowSig {
	/// No non-decal draw of the part casts a sun or local-light shadow.
	None,
	/// One non-cutout, non-skinned shadow draw whose depth depends solely on its mesh, index range, local draw slot,
	/// casting/sidedness flags, and exact world matrix.
	Single {
		mesh: Weak<GpuMesh>,
		indices: (u32, u32),
		draw_local: u32,
		flags: u8,
		model: [[u32; 4]; 4],
	},
	/// Any cutout, skinned, multi-run, or multi-shadow-draw part: conservatively tracked by `PreparedPart::id`.
	Id(u64),
}

impl ShadowSig {
	fn of(part: &PreparedPart) -> Self {
		let mut found: Option<(u32, &DrawItem)> = None;
		for (local, draw) in part.draws.iter().enumerate() {
			if draw.decal || !(draw.casts_shadow || draw.casts_light_shadow) {
				continue;
			}
			if found.is_some() {
				return Self::Id(part.id);
			}
			found = Some((local as u32, draw));
		}
		let Some((draw_local, draw)) = found else {
			return Self::None;
		};
		if draw.shadow_cutout || draw.runs.is_some() || draw.mesh.bind.is_some() {
			return Self::Id(part.id);
		}
		let Some(inst) = part.instances.get(draw.instance as usize) else {
			return Self::Id(part.id);
		};
		let flags = u8::from(draw.double_sided) | (u8::from(draw.casts_shadow) << 1) | (u8::from(draw.casts_light_shadow) << 2);
		Self::Single {
			mesh: Arc::downgrade(&draw.mesh),
			indices: (draw.indices.start, draw.indices.end),
			draw_local,
			flags,
			model: inst.model.map(|col| col.map(f32::to_bits)),
		}
	}

	fn same(&self, prev: &Self) -> bool {
		match (self, prev) {
			(Self::None, Self::None) => true,
			(
				Self::Single { mesh: a_m, indices: a_i, draw_local: a_d, flags: a_f, model: a_mat },
				Self::Single { mesh: b_m, indices: b_i, draw_local: b_d, flags: b_f, model: b_mat },
			) => a_i == b_i && a_d == b_d && a_f == b_f && a_mat == b_mat && b_m.strong_count() > 0 && Weak::ptr_eq(a_m, b_m),
			(Self::Id(a), Self::Id(b)) => a == b,
			_ => false,
		}
	}
}

#[derive(Default)]
struct State {
	/// The parts the maps below were drawn from, by id, in their frame's order
	parts: Vec<u64>,
	/// Effective shadow ids (retained across shadow-identical part changes so `KeptLight::casters` stays valid)
	shadow_ids: Vec<u64>,
	/// Shadow-relevant signature of each part in `parts`
	shadow_sigs: Vec<ShadowSig>,
	/// Each of those parts' frames unchanged (by its place among them)
	ages: Vec<u32>,
	/// Their draws' parts (by draw): the lights' faces kept apart name their casters by draw while it holds
	draw_parts: Vec<u32>,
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
	/// The static casters' depth and what each light's faces hold, with the static casters kept apart
	statics: Option<wgpu::Texture>,
	split: Vec<SplitLight>,
	/// What drew them, with the static casters kept apart: the lights drawn whole, the faces drawn again in part, the
	/// draws, the texels those faces drew again of all theirs ([`Frame::split_done`]; what the tests read of a frame's
	/// R_OBJECT_PROFILE note)
	#[cfg(test)]
	counts: [usize; 5],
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
	/// Its casters' parts, by their places (a bit each)
	casters: Vec<u64>,
	cuts: Vec<(Arc<GpuTexture>, Option<u32>)>,
}

/// A frame of a kept view: what changed since the last one's maps, and what it draws into them.
pub(super) struct Frame<'a> {
	kept: &'a KeptShadows,
	/// The ids of the last frame's parts not in this one
	gone: HashSet<u64>,
	/// The draws of this frame's parts not in the last one (in the casters' geometry)
	fresh: Vec<usize>,
	/// Its parts' draws lie where the last frame's did (each draw's part the same place): what the faces kept apart
	/// hold by draw holds
	stable: bool,
	/// Its parts are as many as the last frame's: a part kept lies where it did (`fresh_parts` the places of those that
	/// are not)
	positional: bool,
	fresh_parts: Vec<u32>,
	/// The shadow casters' draws this frame (the shadows' command buffer is finished beside the frame's when there are
	/// many: render::Renderer::render_view)
	shadow_draws: std::sync::atomic::AtomicUsize,
	/// Each part's effective shadow id (matching `gone` and `KeptLight::casters`)
	shadow_ids: Vec<u64>,
	/// Each part's frames unchanged
	ages: Vec<u32>,
	split: bool,
	lights: Mutex<Option<Lights>>,
	sun: Mutex<Option<Sun>>,
	/// The lights drawn again of those shadowed, the cascades drawn again of the sun's, and with the casters kept apart
	/// the faces drawn again and their draws (R_OBJECT_PROFILE's note)
	drawn: Mutex<[usize; 8]>,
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
	/// `split`: its lights' faces keep their static casters apart ([`SplitLight`]).
	pub fn new(split: bool) -> Self {
		Self { state: Mutex::default(), split }
	}

	/// A frame begins for `geometry`'s parts (its casters'): what changed since the last frame's maps.
	pub fn frame(&self, geometry: &PreparedGeometry) -> Frame<'_> {
		let mut state = self.state.lock();
		if std::mem::replace(&mut state.open, true) {
			// (the last frame never committed: its maps may hold half of what it drew)
			state.lights = None;
			state.sun = None;
		}
		let ids: Vec<u64> = geometry.parts.iter().map(|part| part.id).collect();
		let mut shadow_ids = vec![0u64; ids.len()];
		let mut gone = HashSet::new();
		let mut fresh_parts = vec![false; ids.len()];
		let mut ages = vec![0; ids.len()];
		let kept = state.lights.is_some() || state.sun.is_some();
		if state.parts.len() == ids.len() {
			let State { parts, shadow_ids: prev_shadow_ids, shadow_sigs, ages: prev_ages, .. } = &mut *state;
			// a part by its place (as a clip's next frame lays its parts out: prepared::LastFrame::patched); one moved
			// to another place counts as gone from the one and fresh at the other
			for (place, (&id, &then)) in ids.iter().zip(parts.iter()).enumerate() {
				if id == then {
					ages[place] = prev_ages.get(place).map_or(0, |age| age.saturating_add(1));
					shadow_ids[place] = prev_shadow_ids[place];
				} else {
					let sig = ShadowSig::of(&geometry.parts[place]);
					if sig.same(&shadow_sigs[place]) {
						ages[place] = prev_ages.get(place).map_or(0, |age| age.saturating_add(1));
						shadow_ids[place] = prev_shadow_ids[place];
					} else {
						if kept {
							fresh_parts[place] = true;
							gone.insert(prev_shadow_ids[place]);
						}
						shadow_ids[place] = id;
					}
					shadow_sigs[place] = sig;
				}
			}
		} else {
			// (a part kept keeps its age and shadow id wherever it lies now)
			let then: std::collections::HashMap<u64, (u64, u32)> = state
				.parts
				.iter()
				.copied()
				.zip(state.shadow_ids.iter().copied().zip(state.ages.iter().copied().chain(std::iter::repeat(0))))
				.collect();
			for (place, &id) in ids.iter().enumerate() {
				match then.get(&id) {
					Some(&(sid, age)) => {
						shadow_ids[place] = sid;
						ages[place] = age.saturating_add(1);
					}
					None => {
						shadow_ids[place] = id;
						fresh_parts[place] = kept;
					}
				}
			}
			if kept {
				let now: HashSet<u64> = shadow_ids.iter().copied().collect();
				gone.extend(state.shadow_ids.iter().copied().filter(|id| !now.contains(id)));
			}
			state.shadow_sigs = geometry.parts.iter().map(|part| ShadowSig::of(part)).collect();
		}
		let stable = state.parts.len() == ids.len() && state.draw_parts == geometry.draw_parts;
		if !stable {
			state.draw_parts.clone_from(&geometry.draw_parts);
		}
		state.ages.clone_from(&ages);
		let fresh = geometry.draw_parts.iter().enumerate().filter(|&(_, &part)| fresh_parts.get(part as usize).copied().unwrap_or(true)).map(|(draw, _)| draw).collect();
		let positional = state.parts.len() == ids.len();
		let fresh_parts = fresh_parts.iter().enumerate().filter(|&(_, &fresh)| fresh).map(|(place, _)| place as u32).collect();
		state.parts = ids;
		state.shadow_ids.clone_from(&shadow_ids);
		Frame {
			kept: self,
			gone,
			fresh,
			stable,
			positional,
			fresh_parts,
			shadow_draws: Default::default(),
			shadow_ids,
			ages,
			split: self.split,
			lights: Mutex::new(None),
			sun: Mutex::new(None),
			drawn: Mutex::new([0; 8]),
		}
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
	/// The effective shadow ids of the parts whose draws `draws` (of `geometry`) are.
	pub fn ids<'a>(&self, geometry: &PreparedGeometry, draws: impl Iterator<Item = &'a DrawItem>) -> HashSet<u64> {
		draws.map(|draw| self.shadow_ids[geometry.draw_parts[draw_index(&geometry.draws, draw)] as usize]).collect()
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
	pub fn drew_light<'a>(&self, using: &mut LightsUse, index: usize, light: &ShadowLight, geometry: &PreparedGeometry, casters: impl Iterator<Item = &'a DrawItem> + Clone) {
		using.drew[index] = Some(KeptLight { light: light_bits(light), casters: self.ids(geometry, casters.clone()), cuts: cuts(casters), drawn: [false; 6] });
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
		*self.lights.lock() = Some(Lights {
			shape,
			kinds,
			depth,
			moments,
			points,
			kept,
			statics: None,
			split: Vec::new(),
			#[cfg(test)]
			counts: [0; 5],
		});
	}

	/// Whether its lights' faces keep their static casters apart ([`SplitLight`]).
	pub fn split(&self) -> bool {
		self.split
	}

	/// The local lights' maps as [`Frame::lights`] gives them, with the static casters' depth beside, and what each
	/// light's faces hold where they are kept as they were drawn: the parts' draws lying where they did, the light where
	/// it was and its cut-out casters' colour maps at the levels they held ([`SplitLight`]; else it is drawn whole).
	#[allow(clippy::too_many_arguments)]
	pub fn split_lights(&self, device: &wgpu::Device, lights: &[ShadowLight], size: u32, layers: u32, moments: (u32, wgpu::TextureFormat), points: (u32, u32), depth_format: wgpu::TextureFormat) -> SplitUse {
		let shape = [size, layers, moments.0, points.0, points.1];
		let kinds: Vec<u8> = lights.iter().map(|light| if light.face <= 0.0 { 0 } else if light.aim.w > 0.0 { 1 } else { 2 }).collect();
		let mut state = self.kept.state.lock();
		let kept = state.lights.take().filter(|kept| kept.shape == shape && kept.kinds == kinds && kept.statics.is_some());
		let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
		match kept {
			Some(kept) => {
				let mut split: Vec<Option<SplitLight>> = kept.split.into_iter().map(Some).collect();
				let held = lights
					.iter()
					.enumerate()
					.map(|(index, light)| split.get_mut(index).and_then(Option::take).filter(|held| self.stable && held.light == light_bits(light) && held.cuts_hold()))
					.collect();
				SplitUse { depth: kept.depth, statics: kept.statics.expect("kept apart"), moments: kept.moments, points: kept.points, held, shape, kinds }
			}
			None => SplitUse {
				depth: layered(device, "kept light shadow maps", size, layers, depth_format, usage | wgpu::TextureUsages::COPY_DST),
				statics: layered(device, "kept static light shadows", size, layers, depth_format, usage | wgpu::TextureUsages::COPY_SRC),
				moments: (moments.0 > 0).then(|| layered(device, "kept surface shadow moments", size, moments.0, moments.1, usage)),
				points: None,
				held: lights.iter().map(|_| None).collect(),
				shape,
				kinds,
			},
		}
	}

	/// The maps as this frame leaves them with the static casters kept apart, `lights` what each light's faces hold (kept
	/// once it is submitted: [`Frame::commit`]); `counts`: the lights drawn whole, the faces drawn again in part, the
	/// draws, and the texels those faces drew again of all theirs (R_OBJECT_PROFILE's note).
	pub fn split_done(&self, using: SplitUse, lights: Vec<SplitLight>, counts: [usize; 5]) {
		let SplitUse { depth, statics, moments, points, shape, kinds, .. } = using;
		{
			let mut drawn = self.drawn.lock();
			drawn[0] = counts[0];
			drawn[1] = lights.len();
			drawn[4] = counts[1];
			drawn[5] = counts[2];
			drawn[6] = counts[3];
			drawn[7] = counts[4];
		}
		*self.lights.lock() = Some(Lights {
			shape,
			kinds,
			depth,
			moments,
			points,
			kept: Vec::new(),
			statics: Some(statics),
			split: lights,
			#[cfg(test)]
			counts,
		});
	}

	/// Each part's frames unchanged, and the draws of the parts that changed (`ages` by part, `fresh` by draw).
	pub fn changes(&self) -> (&[u32], &[usize]) {
		(&self.ages, &self.fresh)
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
				// (a part gone from a place its caster held; where the parts are not as many, any)
				let gone = !self.positional || self.fresh_parts.iter().any(|&place| held.casters.get(place as usize / 64).is_some_and(|bits| bits & (1 << (place % 64)) != 0));
				held.cascade != cascade_bits(cascade, sun, whole)
					|| gone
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

	/// What drew cascade `index` again (its casters, of `geometry`, by draw).
	pub fn drew_cascade(using: &mut SunUse, index: usize, cascade: &SunCascade, sun: Vec3, whole: bool, geometry: &PreparedGeometry, casters: &[u32]) {
		let mut parts = vec![0u64; geometry.parts.len().div_ceil(64)];
		for &draw in casters {
			let place = geometry.draw_parts[draw as usize] as usize;
			parts[place / 64] |= 1 << (place % 64);
		}
		using.drew[index] = Some(KeptCascade { cascade: cascade_bits(cascade, sun, whole), casters: parts, cuts: cuts(casters.iter().map(|&draw| &geometry.draws[draw as usize])) });
	}

	/// `count` shadow casters drawn this frame.
	pub fn drew_shadows(&self, count: usize) {
		self.shadow_draws.fetch_add(count, std::sync::atomic::Ordering::Relaxed);
	}

	/// How many shadow casters this frame drew.
	pub fn shadow_draws(&self) -> usize {
		self.shadow_draws.load(std::sync::atomic::Ordering::Relaxed)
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

	/// How much of the maps this frame drew again (R_OBJECT_PROFILE's note).
	pub fn summary(&self) -> String {
		let [lights, of_lights, cascades, of_cascades, faces, draws, texels, of_texels] = *self.drawn.lock();
		let share = 100.0 * texels as f64 / of_texels.max(1) as f64;
		let split = if self.split { format!(" ({faces} faces drawn again in part over {share:.1}% of their texels, {draws} draws)") } else { String::new() };
		format!("{} of {} lights{split} and {} of {} cascades drawn again, {} parts gone, {} draws fresh", lights, of_lights, cascades, of_cascades, self.gone.len(), self.fresh.len())
	}

	/// The frame was submitted: its maps hold what it drew.
	pub fn commit(self) {
		let mut state = self.kept.state.lock();
		state.lights = self.lights.into_inner();
		state.sun = self.sun.into_inner();
		state.open = false;
	}
}

/// How many frames a part's draws hold unchanged before a kept light's faces take them as static, drawn once into
/// the faces' static depth ([`SplitLight`]): a part that changes every frame or every few (a rig animated at 30 Hz
/// in a 60 Hz view) stays dynamic, drawn again where it moves; one that stops is drawn into the static depth once.
const STATIC_AFTER: u32 = 8;

/// A rectangle of a face's texels, `x0..x1` by `y0..y1` (empty when either range is).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) struct Rect {
	pub x0: u32,
	pub y0: u32,
	pub x1: u32,
	pub y1: u32,
}

impl Rect {
	pub fn full(size: u32) -> Self {
		Rect { x0: 0, y0: 0, x1: size, y1: size }
	}

	pub fn is_empty(&self) -> bool {
		self.x0 >= self.x1 || self.y0 >= self.y1
	}

	pub fn union(self, other: Rect) -> Rect {
		if self.is_empty() {
			return other;
		}
		if other.is_empty() {
			return self;
		}
		Rect { x0: self.x0.min(other.x0), y0: self.y0.min(other.y0), x1: self.x1.max(other.x1), y1: self.y1.max(other.y1) }
	}

	pub fn area(&self) -> u64 {
		if self.is_empty() {
			return 0;
		}
		(self.x1 - self.x0) as u64 * (self.y1 - self.y0) as u64
	}

	pub fn overlaps(&self, other: &Rect) -> bool {
		!self.is_empty() && !other.is_empty() && self.x0 < other.x1 && other.x0 < self.x1 && self.y0 < other.y1 && other.y0 < self.y1
	}

	/// Grown by `x` and `y` texels on each side, within a face of `size`.
	pub fn grown(&self, x: u32, y: u32, size: u32) -> Rect {
		if self.is_empty() {
			return *self;
		}
		Rect { x0: self.x0.saturating_sub(x), y0: self.y0.saturating_sub(y), x1: (self.x1 + x).min(size), y1: (self.y1 + y).min(size) }
	}

	/// The texels of a face of `size` that `draw` can cover under `face` (its view-projection, world to clip, a
	/// perspective one with its near plane `near` from the eye): [`Rect::within`] of its drawn box, or the whole face
	/// when the box does not hold everything it draws.
	pub fn of(draw: &DrawItem, face: &Mat4, size: u32, near: f32) -> Rect {
		if !draw.bounded() {
			return Rect::full(size);
		}
		Rect::within(draw.drawn_bounds.corners(), face, size, near)
	}

	/// The texels of a face of `size` that what lies in the box of `corners` (bit 0 of a corner's place its x, bit 1
	/// its y, bit 2 its z) can cover under `face`, 2 texels wider each way for the arithmetic of the vertex shader
	/// (which may draw it about the light's origin). The rasteriser keeps only what lies past the near plane (clip z
	/// 0 and up, `near` and more from the eye), and a perspective projection keeps a convex shape in front of the eye
	/// within its corners' projections: so the box's part at half `near` and more (its corners there and where its
	/// edges cross that plane), projected. Nothing when no part of it lies there; the whole face when the projection
	/// is not finite.
	pub fn within(corners: [Vec3; 8], face: &Mat4, size: u32, near: f32) -> Rect {
		let clips = corners.map(|corner| *face * corner.extend(1.0));
		let plane = 0.5 * near;
		if plane.is_nan() || plane <= 0.0 || clips.iter().any(|clip| !clip.is_finite()) {
			return Rect::full(size);
		}
		let (mut low, mut high) = (glam::Vec2::splat(f32::INFINITY), glam::Vec2::splat(f32::NEG_INFINITY));
		let (mut any, mut finite) = (false, true);
		let mut take = |point: glam::Vec2| {
			any = true;
			finite &= point.is_finite();
			low = low.min(point);
			high = high.max(point);
		};
		for clip in clips {
			if clip.w >= plane {
				take(glam::Vec2::new(clip.x, clip.y) / clip.w);
			}
		}
		for bit in [1, 2, 4] {
			for from in (0..8).filter(|place| place & bit == 0) {
				let (a, b) = (clips[from], clips[from | bit]);
				if (a.w >= plane) != (b.w >= plane) {
					let crossing = a + (b - a) * ((plane - a.w) / (b.w - a.w));
					take(glam::Vec2::new(crossing.x, crossing.y) / plane);
				}
			}
		}
		if !any {
			return Rect { x0: 0, y0: 0, x1: 0, y1: 0 };
		}
		if !finite {
			return Rect::full(size);
		}
		let side = size as f32;
		// framebuffer y runs down
		let texel = |x: f32, y: f32| ((x * 0.5 + 0.5) * side, (0.5 - y * 0.5) * side);
		let (left, top) = texel(low.x, high.y);
		let (right, bottom) = texel(high.x, low.y);
		let clamp = |value: f32| value.clamp(0.0, side) as u32;
		Rect { x0: clamp(left.floor() - 2.0), y0: clamp(top.floor() - 2.0), x1: clamp(right.ceil() + 2.0), y1: clamp(bottom.ceil() + 2.0) }
	}
}

/// A few rectangles of a face's texels, apart from each other, that cover every texel of each rectangle added: one
/// added that overlaps any held joins them, and one more than [`Rects::MOST`] joins the one whose box grows least.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) struct Rects {
	held: [Rect; Rects::MOST],
	count: u8,
}

impl Rects {
	pub const MOST: usize = 8;

	pub fn iter(&self) -> impl Iterator<Item = &Rect> {
		self.held[..self.count as usize].iter()
	}

	pub fn is_empty(&self) -> bool {
		self.count == 0
	}

	/// Their box.
	pub fn bounds(&self) -> Rect {
		self.iter().fold(Rect::default(), |bounds, rect| bounds.union(*rect))
	}

	/// The texels they cover.
	pub fn area(&self) -> u64 {
		self.iter().map(|rect| rect.area()).sum()
	}

	fn take(&mut self, at: usize) -> Rect {
		let rect = self.held[at];
		self.count -= 1;
		self.held[at] = self.held[self.count as usize];
		rect
	}

	pub fn add(&mut self, mut rect: Rect) {
		if rect.is_empty() {
			return;
		}
		loop {
			while let Some(at) = self.held[..self.count as usize].iter().position(|held| held.overlaps(&rect)) {
				rect = rect.union(self.take(at));
			}
			if (self.count as usize) < Self::MOST {
				self.held[self.count as usize] = rect;
				self.count += 1;
				return;
			}
			let at = (0..self.count as usize).min_by_key(|&at| self.held[at].union(rect).area() - self.held[at].area()).expect("rects held");
			rect = rect.union(self.take(at));
		}
	}
}

/// One of a kept face's casters: its draw (in the casters' geometry) and the texels it can cover.
#[derive(Clone, Copy, Debug)]
pub(super) struct Member {
	pub draw: u32,
	pub rect: Rect,
}

/// A kept light's face: its casters, those in its static depth (by draw) and the others, drawn over that.
#[derive(Clone, Default, Debug)]
pub(super) struct Face {
	pub statics: Vec<Member>,
	pub dynamics: Vec<Member>,
}

impl Face {
	pub fn drawn(&self) -> bool {
		!self.statics.is_empty() || !self.dynamics.is_empty()
	}
}

/// What a light's faces hold in a live view whose kept light shadows keep each face's static casters' depth apart
/// (`R_OBJECT_STATIC_SHADOW_SPLIT`, on unless 0): its static casters' depth in one layer, and the face's own (static and
/// dynamic casters') in the maps the shaders read. A frame whose parts changed draws again only the faces they
/// reached then or reach now, and of each only the texels they can cover there: the face's depth put back from the
/// static depth there, the dynamic casters drawn over it there, and its moments made again where those texels reach
/// through the blur. A depth pass keeps each texel's nearest fragment whatever their order, so the texels hold what
/// drawing every caster at once would. A static caster that changes is taken out of the static depth the same way
/// (its texels cleared there and the static casters drawn again there).
pub(super) struct SplitLight {
	light: [u32; 11],
	pub faces: [Face; 6],
	/// By draw: the faces it is a caster of (bits 0-5) and whether it is static (bit 7)
	masks: Vec<u8>,
	/// The cut-out casters' colour maps with their levels, by draw
	cuts: Vec<(u32, Arc<GpuTexture>, Option<u32>)>,
}

const STATIC: u8 = 1 << 7;

impl SplitLight {
	/// A light drawn whole, its casters `members` by face (each static by its part's age, `ages` by draw).
	pub fn new(light: &ShadowLight, faces: [Face; 6], draws: usize, geometry: &PreparedGeometry) -> Self {
		let mut masks = vec![0u8; draws];
		let mut cuts = Vec::new();
		for (index, face) in faces.iter().enumerate() {
			for member in face.statics.iter() {
				masks[member.draw as usize] |= (1 << index) | STATIC;
			}
			for member in face.dynamics.iter() {
				masks[member.draw as usize] |= 1 << index;
			}
		}
		for (draw, &mask) in masks.iter().enumerate() {
			if mask != 0 {
				push_cut(&mut cuts, draw as u32, &geometry.draws[draw]);
			}
		}
		Self { light: light_bits(light), faces, masks, cuts }
	}
}

fn push_cut(cuts: &mut Vec<(u32, Arc<GpuTexture>, Option<u32>)>, index: u32, draw: &DrawItem) {
	if draw.shadow_cutout
		&& let Some(map) = draw.material.maps[0].clone()
	{
		let base = map.held().map(|held| held.base);
		cuts.push((index, map, base));
	}
}

/// What changed in a kept light's face this frame ([`SplitLight::update`]) and what to draw again.
#[derive(Default)]
pub(super) struct FaceChange {
	/// Texels of the static depth to clear and draw again from the static casters (a static caster changed there)
	pub statics: Rect,
	/// Casters taken into the static depth (drawn into it whole)
	pub promoted: Vec<u32>,
	/// Texels of the face's depth to put back from the static depth and draw the dynamic casters over
	pub dynamics: Rects,
	/// The face held no caster and holds one now (a point or spot light's: its depth is drawn anew, cleared)
	pub became_drawn: bool,
	/// The face held a caster and holds none now (a point or spot light's then takes the empty moments)
	pub became_empty: bool,
}

impl SplitLight {
	/// The faces' changes for a frame whose parts at `fresh` (by draw) changed, `ages` each draw's part's frames
	/// unchanged; `face_of` says which faces a draw is a caster of now with the texels it can cover (None: not a
	/// caster of the light). Updates the faces' casters to this frame's.
	pub fn update(&mut self, fresh: &[usize], draw_parts: &[u32], ages: &[u32], geometry: &PreparedGeometry, mut face_of: impl FnMut(usize, &DrawItem) -> Option<[Option<Rect>; 6]>) -> [FaceChange; 6] {
		let mut changes: [FaceChange; 6] = Default::default();
		let was_drawn: [bool; 6] = std::array::from_fn(|face| self.faces[face].drawn());
		for &draw in fresh {
			let index = draw as u32;
			// gone: its last frame's draw here
			let mask = std::mem::take(&mut self.masks[draw]);
			if mask != 0 {
				self.cuts.retain(|(cut, _, _)| *cut != index);
				for (face, change) in changes.iter_mut().enumerate() {
					if mask & (1 << face) == 0 {
						continue;
					}
					let kept = &mut self.faces[face];
					if mask & STATIC != 0 {
						if let Ok(at) = kept.statics.binary_search_by_key(&index, |member| member.draw) {
							change.statics = change.statics.union(kept.statics.remove(at).rect);
						}
					} else if let Some(at) = kept.dynamics.iter().position(|member| member.draw == index) {
						change.dynamics.add(kept.dynamics.swap_remove(at).rect);
					}
				}
			}
			// fresh: this frame's
			let item = &geometry.draws[draw];
			if let Some(rects) = face_of(draw, item) {
				let mut mask = 0u8;
				for (face, rect) in rects.iter().enumerate() {
					if let Some(rect) = rect {
						mask |= 1 << face;
						self.faces[face].dynamics.push(Member { draw: index, rect: *rect });
						changes[face].dynamics.add(*rect);
					}
				}
				self.masks[draw] = mask;
				if mask != 0 {
					push_cut(&mut self.cuts, index, item);
				}
			}
		}
		// dynamic casters unchanged long enough go into the static depth
		for (face, change) in changes.iter_mut().enumerate() {
			let kept = &mut self.faces[face];
			let mut at = 0;
			while at < kept.dynamics.len() {
				let member = kept.dynamics[at];
				if ages[draw_parts[member.draw as usize] as usize] >= STATIC_AFTER {
					kept.dynamics.swap_remove(at);
					let place = kept.statics.binary_search_by_key(&member.draw, |held| held.draw).unwrap_or_else(|place| place);
					kept.statics.insert(place, member);
					self.masks[member.draw as usize] |= STATIC;
					change.promoted.push(member.draw);
				} else {
					at += 1;
				}
			}
			// what the static depth lost there, the face's depth loses too
			change.dynamics.add(change.statics);
			change.became_drawn = !was_drawn[face] && kept.drawn();
			change.became_empty = was_drawn[face] && !kept.drawn();
		}
		changes
	}

	/// Whether the cut-out casters' colour maps hold the levels they held when drawn.
	fn cuts_hold(&self) -> bool {
		self.cuts.iter().all(|(_, map, base)| map.held().map(|held| held.base) == *base)
	}
}

/// The local lights' maps of a live view that keeps static casters apart ([`Frame::split_lights`]).
pub(super) struct SplitUse {
	pub depth: wgpu::Texture,
	pub statics: wgpu::Texture,
	pub moments: Option<wgpu::Texture>,
	pub points: Option<wgpu::Texture>,
	/// By the light's place: what its faces hold, when they are kept as they are (else it is drawn whole)
	pub held: Vec<Option<SplitLight>>,
	shape: [u32; 5],
	kinds: Vec<u8>,
}

/// What a light's face takes again of its moments this frame ([`super::Renderer::render_split_light_shadows`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum FaceMoments {
	/// Nothing: they are as the frame before left them
	Kept,
	/// All of them (a point or spot light's face that holds no caster takes the empty moments)
	Whole,
	/// Those its depth's changed texels reach through the blur
	Texels(Rects),
}

/// The tiles (`tile` moment texels a side, by their place in the grid of them) of a point or spot light's moments of
/// `moment_size` whose box `width` depth texels wide (point_shadow_moments.wgsl) reaches a texel of `rect` of a face
/// of `size`: a moment texel's box lies about its centre scaled to the face, and each tile's texels are the same
/// arithmetic whichever tiles a dispatch takes.
pub(super) fn moment_tiles(rect: Rect, size: u32, moment_size: u32, width: f32, (tile_x, tile_y): (u32, u32)) -> Vec<(u32, u32)> {
	if rect.is_empty() {
		return Vec::new();
	}
	let scale = size as f32 / moment_size as f32;
	let half = 0.5 * width;
	// (a texel more each way than the box can reach)
	let low = |from: u32| (((from as f32 - half - 1.0) / scale - 0.5).floor().max(0.0) as u32).min(moment_size);
	let high = |to: u32| ((((to as f32 + half + 1.0) / scale).ceil().max(0.0)) as u32).min(moment_size);
	let (x0, x1, y0, y1) = (low(rect.x0), high(rect.x1), low(rect.y0), high(rect.y1));
	if x0 >= x1 || y0 >= y1 {
		return Vec::new();
	}
	let mut tiles = Vec::new();
	for y in y0 / tile_y..=(y1 - 1) / tile_y {
		for x in x0 / tile_x..=(x1 - 1) / tile_x {
			tiles.push((x, y));
		}
	}
	tiles
}

/// How a light's casters draw into its faces: about its origin (a point or spot light's), clipped behind a
/// SurfaceLight's face, or plain (render::Renderer::render_light_shadow_maps).
#[derive(Clone, Copy)]
struct CasterPasses {
	point: bool,
	clipped: bool,
}

impl super::Renderer {
	/// [`super::Renderer::render_light_shadow_maps`] for a live view whose lights keep their static casters apart
	/// ([`SplitLight`]): each light drawn whole where nothing of it is kept, else only its faces' changed texels, then the
	/// moments those reach.
	#[allow(clippy::too_many_arguments)]
	pub(super) fn render_split_light_shadows(
		&self,
		prepared: &super::Prepared,
		lights: &[ShadowLight],
		size: u32,
		groups: &super::residency::ViewGroups,
		lease: &super::reuse::Lease,
		profile: &super::profile::Profile,
		encoder: &mut wgpu::CommandEncoder,
		frame: &Frame<'_>,
	) -> super::LightShadowMaps {
		let device = &self.gpu.device;
		let geometry = prepared.casters();
		let matrices: Vec<Mat4> = lights.iter().flat_map(super::light_shadow_matrices_at).collect();
		// (as render_light_shadow_maps lays them out)
		let most = device.limits().max_texture_array_layers / 6 * 6;
		let layers = (6 * lights.len().next_power_of_two() as u32).min(most);
		let moment_layers: u32 = lights.iter().filter(|shadow| shadow.face > 0.0).map(|shadow| if shadow.aim.w > 0.0 { 1 } else { 6 }).sum();
		let point_shape = (6 * (lights.iter().filter(|light| light.face <= 0.0).count() as u32).next_power_of_two(), (size / 2).max(1));
		let mut using = frame.split_lights(device, lights, size, layers, (moment_layers, super::SUN_MOMENTS_FORMAT), point_shape, super::SHADOW_FORMAT);
		let array = |texture: &wgpu::Texture, label: &str| texture.create_view(&wgpu::TextureViewDescriptor { label: Some(label), dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() });
		let layer_view = |texture: &wgpu::Texture, layer: u32| {
			texture.create_view(&wgpu::TextureViewDescriptor { label: Some("light shadow face"), dimension: Some(wgpu::TextureViewDimension::D2), base_array_layer: layer, array_layer_count: Some(1), ..Default::default() })
		};
		let depth_array = array(&using.depth, "light shadow maps");
		let statics_array = array(&using.statics, "static light shadows");
		let restore_buffer = lease.buffer("kept light depth", wgpu::BufferUsages::UNIFORM, bytemuck::bytes_of(&<super::SunBlurUniform as bytemuck::Zeroable>::zeroed()));
		let restore_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
			label: Some("kept light depth"),
			layout: &self.pipelines.surface_shadow_rows_layout,
			entries: &[wgpu::BindGroupEntry { binding: 0, resource: restore_buffer.as_entire_binding() }, wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&statics_array) }],
		});
		let [restore, clear] = self.pipelines.kept_light_depth(device);
		let no_lights = self.no_light_bindings(prepared);
		let cone = super::light_face_cone();
		let (ages, fresh) = frame.changes();
		let mut drawn = vec![false; lights.len() * 6];
		let mut moments = vec![FaceMoments::Kept; lights.len() * 6];
		let mut done = Vec::with_capacity(lights.len());
		// the lights drawn whole, the faces drawn again in part, the draws
		let mut counts = [0usize; 5];
		for (light_index, (shadow, face_matrices)) in lights.iter().zip(matrices.chunks(6)).enumerate() {
			let (origin, reach, aimed) = (shadow.origin, shadow.reach, shadow.aim.w > 0.0);
			let point = shadow.face <= 0.0;
			let clip_plane = shadow.clip_plane();
			let passes = CasterPasses { point, clipped: clip_plane.is_some() };
			// an aimed light's one face (the shader reads no other)
			let face_count = if aimed { 1 } else { 6 };
			let frustums: Vec<culling::Frustum> = face_matrices[..face_count].iter().map(|matrix| culling::Frustum::new(*matrix)).collect();
			let farthest = face_matrices[..face_count].iter().map(|matrix| farthest_kept(matrix, origin)).fold(0.0f32, f32::max);
			let farthest_sq = (farthest as f64) * (farthest as f64);
			// a caster of the light's faces as render_light_shadow_maps takes them, with the texels it can cover in each
			let face_of = |draw_idx: usize, draw: &DrawItem| -> Option<[Option<Rect>; 6]> {
				if !(draw.casts_light_shadow && !draw.decal && draw.bound.0.distance(origin) <= reach + draw.bound.1 * 2.0) {
					return None;
				}
				// one whose triangles all lie past the farthest any face keeps (a shell round the light) draws nothing
				// there: whatever it does it changes no texel
				let (middle, radius) = draw.hollow;
				if radius > 0.0 && middle.distance(origin) + farthest < radius {
					return None;
				}
				let mut face_active = [false; 6];
				let mut any_active = false;
				for (face, frustum) in frustums.iter().enumerate() {
					if draw.in_frustum(frustum) && super::light_face_holds(origin, aimed, super::LIGHT_FACE_AXES[face], cone, draw) {
						face_active[face] = true;
						any_active = true;
					}
				}
				if !any_active {
					return None;
				}
				// for large meshes or meshes enclosing the light, refine per spatial triangle cluster so distant shells,
				// off-center domes, or rings drop out cleanly and partial overlaps bound only the nearby triangles
				if !draw.mesh.shadow_clusters.is_empty()
					&& draw.bounded()
					&& draw.mesh.bind.is_none()
					&& (draw.drawn_bounds.contains(origin) || draw.bound.1 > reach * 0.5)
					&& let Some(world) = draw_world(geometry, draw_idx, draw)
				{
					let mut rects = [None; 6];
					let mut any = false;
					for &(cmin, cmax) in draw.mesh.shadow_clusters.iter() {
						let cb = culling::OrientedBounds::new((cmin, cmax), world);
						if (cb.distance_squared_to(origin) as f64) > farthest_sq {
							continue;
						}
						for (face, frustum) in frustums.iter().enumerate() {
							if !face_active[face] || !frustum.intersects_oriented(cb) {
								continue;
							}
							let rect = Rect::within(cb.corners(), &face_matrices[face], size, shadow.near);
							if !rect.is_empty() {
								rects[face] = Some(rects[face].map_or(rect, |prev: Rect| prev.union(rect)));
								any = true;
							}
						}
					}
					return any.then_some(rects);
				}
				let mut rects = [None; 6];
				for face in 0..frustums.len() {
					if face_active[face] {
						rects[face] = Some(Rect::of(draw, &face_matrices[face], size, shadow.near));
					}
				}
				Some(rects)
			};
			let (light, changes) = match using.held[light_index].take() {
				Some(mut held) => {
					let changes = held.update(fresh, &geometry.draw_parts, ages, geometry, face_of);
					(held, Some(changes))
				}
				None => {
					counts[0] += 1;
					let mut faces: [Face; 6] = Default::default();
					for (index, draw) in geometry.draws.iter().enumerate() {
						let Some(rects) = face_of(index, draw) else { continue };
						let settled = ages[geometry.draw_parts[index] as usize] >= STATIC_AFTER;
						for (face, rect) in rects.iter().enumerate() {
							if let Some(rect) = rect {
								let member = Member { draw: index as u32, rect: *rect };
								if settled {
									faces[face].statics.push(member);
								} else {
									faces[face].dynamics.push(member);
								}
							}
						}
					}
					(SplitLight::new(shadow, faces, geometry.draws.len(), geometry), None)
				}
			};
			// the bind group a face's casters draw with: its projection (a point or spot light's about its origin, as
			// mesh.wgsl vs_point_shadow draws them; a SurfaceLight's plane behind which nothing casts)
			let origin_matrices = point.then(|| super::light_shadow_matrices_at(&ShadowLight { origin: Vec3::ZERO, ..*shadow }));
			let face_group = |face: usize| {
				let mut uniform = self.frame_uniform(None, 1, 1, 0);
				uniform.shadow_view_proj = face_matrices[face].to_cols_array_2d();
				if let Some(plane) = clip_plane {
					uniform.camera_position = plane.into();
				}
				if let Some(origin_matrices) = &origin_matrices {
					uniform.shadow_view_proj = origin_matrices[face].to_cols_array_2d();
					uniform.camera_position = [origin.x, origin.y, origin.z, 1.0];
				}
				let buffer = lease.buffer("light shadow frame", wgpu::BufferUsages::UNIFORM, bytemuck::bytes_of(&uniform));
				self.frame_bind_group(prepared, &buffer, &no_lights, self.plain_frame_views())
			};
			for face in 0..face_count {
				let layer = (light_index * 6 + face) as u32;
				let held = &light.faces[face];
				drawn[layer as usize] = held.drawn();
				let change = changes.as_ref().map(|changes| &changes[face]);
				// a point or spot light's face that holds no caster takes the empty moments, its depth not drawn
				if point && !held.drawn() {
					if change.is_none_or(|change| change.became_empty) {
						moments[layer as usize] = FaceMoments::Whole;
					}
					continue;
				}
				match change {
					// drawn whole: the static casters' depth, the face's from it and the dynamic casters over it
					None => {
						let group = face_group(face);
						self.split_pass(encoder, &layer_view(&using.statics, layer), wgpu::LoadOp::Clear(1.0), profile, |pass| {
							counts[2] += self.draw_split_casters(pass, geometry, held.statics.iter().map(|member| member.draw), passes, groups, &group);
						});
						if !held.statics.is_empty() {
							let origin = wgpu::Origin3d { x: 0, y: 0, z: layer };
							encoder.copy_texture_to_texture(
								wgpu::TexelCopyTextureInfo { texture: &using.statics, mip_level: 0, origin, aspect: wgpu::TextureAspect::DepthOnly },
								wgpu::TexelCopyTextureInfo { texture: &using.depth, mip_level: 0, origin, aspect: wgpu::TextureAspect::DepthOnly },
								wgpu::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
							);
						}
						if held.statics.is_empty() || !held.dynamics.is_empty() {
							let load = if held.statics.is_empty() { wgpu::LoadOp::Clear(1.0) } else { wgpu::LoadOp::Load };
							self.split_pass(encoder, &layer_view(&using.depth, layer), load, profile, |pass| {
								counts[2] += self.draw_split_casters(pass, geometry, sorted(&held.dynamics), passes, groups, &group);
							});
						}
						moments[layer as usize] = FaceMoments::Whole;
					}
					// a point or spot light's face that held no caster: drawn anew (it holds no static caster yet)
					Some(change) if point && change.became_drawn => {
						counts[1] += 1;
						let group = face_group(face);
						self.split_pass(encoder, &layer_view(&using.statics, layer), wgpu::LoadOp::Clear(1.0), profile, |pass| {
							counts[2] += self.draw_split_casters(pass, geometry, held.statics.iter().map(|member| member.draw), passes, groups, &group);
						});
						self.split_pass(encoder, &layer_view(&using.depth, layer), wgpu::LoadOp::Load, profile, |pass| {
							// (the face's depth put back from the static casters' whole: nothing kept is there)
							pass.set_pipeline(restore);
							pass.set_bind_group(0, &restore_group, &[]);
							pass.draw(0..3, layer..layer + 1);
							counts[2] += self.draw_split_casters(pass, geometry, sorted(&held.dynamics), passes, groups, &group);
						});
						moments[layer as usize] = FaceMoments::Whole;
					}
					Some(change) => {
						if change.statics.is_empty() && change.promoted.is_empty() && change.dynamics.is_empty() {
							continue;
						}
						counts[1] += 1;
						let group = face_group(face);
						if !change.statics.is_empty() || !change.promoted.is_empty() {
							self.split_pass(encoder, &layer_view(&using.statics, layer), wgpu::LoadOp::Load, profile, |pass| {
								// a static caster that changed: its texels cleared and the static casters there drawn again
								if !change.statics.is_empty() {
									let Rect { x0, y0, x1, y1 } = change.statics;
									pass.set_scissor_rect(x0, y0, x1 - x0, y1 - y0);
									pass.set_pipeline(clear);
									pass.draw(0..3, layer..layer + 1);
									let there = held.statics.iter().filter(|member| member.rect.overlaps(&change.statics)).map(|member| member.draw);
									counts[2] += self.draw_split_casters(pass, geometry, there, passes, groups, &group);
									pass.set_scissor_rect(0, 0, size, size);
								}
								// casters that settled, drawn into it whole (the face's depth holds them already)
								let mut promoted = change.promoted.clone();
								promoted.sort_unstable();
								counts[2] += self.draw_split_casters(pass, geometry, promoted.into_iter(), passes, groups, &group);
							});
						}
						if !change.dynamics.is_empty() {
							// each changed rectangle put back and its dynamic casters drawn over it there: a texel the
							// last rectangle holding it put back has every caster that can cover it drawn there after
							self.split_pass(encoder, &layer_view(&using.depth, layer), wgpu::LoadOp::Load, profile, |pass| {
								for rect in change.dynamics.iter() {
									let Rect { x0, y0, x1, y1 } = *rect;
									pass.set_scissor_rect(x0, y0, x1 - x0, y1 - y0);
									pass.set_pipeline(restore);
									pass.set_bind_group(0, &restore_group, &[]);
									pass.draw(0..3, layer..layer + 1);
									let mut there: Vec<u32> = held.dynamics.iter().filter(|member| member.rect.overlaps(rect)).map(|member| member.draw).collect();
									there.sort_unstable();
									counts[2] += self.draw_split_casters(pass, geometry, there.into_iter(), passes, groups, &group);
								}
							});
							counts[3] += change.dynamics.area() as usize;
							counts[4] += (size * size) as usize;
							moments[layer as usize] = FaceMoments::Texels(change.dynamics);
						}
					}
				}
			}
			// a spot light's other faces, which the shader never reads, take the empty moments as render_light_shadow_maps
			// gives them
			if point && changes.is_none() {
				for face in face_count..6 {
					moments[light_index * 6 + face] = FaceMoments::Whole;
				}
			}
			done.push(light);
		}
		// the moments: a SurfaceLight's faces' own, the point and spot lights' together
		let surface_moments = (moment_layers > 0).then(|| self.split_surface_moments(lights, &depth_array, using.moments.as_ref().expect("surface moments kept"), &moments, size, lease, profile, encoder));
		let (point_view, _, _) = self.point_light_moments(lights, &drawn, &depth_array, size, false, lease, profile, encoder, Some((&vec![true; lights.len()], &mut using.points)), Some(&moments));
		frame.drew_shadows(counts[2]);
		frame.split_done(using, done, counts);
		super::LightShadowMaps { depth: depth_array, moments: surface_moments, point_moments: point_view }
	}

	/// A depth pass into one face's layer `view` (`load`: kept or cleared), its draws `draw`'s.
	fn split_pass(&self, encoder: &mut wgpu::CommandEncoder, view: &wgpu::TextureView, load: wgpu::LoadOp<f32>, profile: &super::profile::Profile, draw: impl FnOnce(&mut wgpu::RenderPass<'_>)) {
		let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
			label: Some("light shadow"),
			color_attachments: &[],
			depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view, depth_ops: Some(wgpu::Operations { load, store: wgpu::StoreOp::Store }), stencil_ops: None }),
			timestamp_writes: profile.pass("light shadow"),
			occlusion_query_set: None,
		});
		draw(&mut pass);
	}

	/// The casters `draws` (by draw, in order) into a face with its bind group `group`, through the pipelines
	/// render_light_shadow_maps draws them with; returns how many.
	fn draw_split_casters(&self, pass: &mut wgpu::RenderPass<'_>, geometry: &PreparedGeometry, draws: impl Iterator<Item = u32>, passes: CasterPasses, groups: &super::residency::ViewGroups, group: &wgpu::BindGroup) -> usize {
		let mut sides: [Vec<&DrawItem>; 2] = [Vec::new(), Vec::new()];
		let mut cut: [Vec<(&DrawItem, wgpu::BindGroup)>; 2] = [Vec::new(), Vec::new()];
		for index in draws {
			let draw = &geometry.draws[index as usize];
			if draw.shadow_cutout {
				cut[draw.double_sided as usize].push((draw, groups.get(&draw.material).cloned().unwrap_or_else(|| self.material_group(&draw.material))));
			} else {
				sides[draw.double_sided as usize].push(draw);
			}
		}
		let count = sides.iter().map(Vec::len).sum::<usize>() + cut.iter().map(Vec::len).sum::<usize>();
		if count == 0 {
			return 0;
		}
		let device = &self.gpu.device;
		for (double_sided, sided) in sides.iter().enumerate() {
			if sided.is_empty() {
				continue;
			}
			pass.set_pipeline(if passes.point {
				&self.pipelines.point_shadow(device)[double_sided]
			} else if passes.clipped {
				self.pipelines.light_shadow_clip(device)[double_sided]
			} else {
				self.pipelines.get(if double_sided == 1 { super::Key::Shadow } else { super::Key::LightShadow })
			});
			pass.set_bind_group(0, group, &[]);
			let mut runs = super::runs::Runs::new(1);
			for draw in sided {
				runs.draw(pass, &draw.mesh.vertex_buffer, &draw.mesh.index_buffer, draw.indices.clone(), draw.instance, None);
			}
			runs.finish(pass);
		}
		let pipelines = if passes.point { &self.pipelines.point_shadow(device)[..] } else { &self.pipelines.shadow_cutout(device)[..] };
		for (double_sided, list) in cut.iter().enumerate() {
			if list.is_empty() {
				continue;
			}
			pass.set_pipeline(&pipelines[2 + double_sided]);
			pass.set_bind_group(0, group, &[]);
			let mut runs = super::runs::Runs::new(1);
			for (draw, material) in list {
				runs.draw(pass, &draw.mesh.vertex_buffer, &draw.mesh.index_buffer, draw.indices.clone(), draw.instance, Some(material));
			}
			runs.finish(pass);
		}
		count
	}

	/// SurfaceLights' moments (render_light_shadow_maps' rows and columns) into the kept `target`, of each face only
	/// what `moments` (by layer) says: a face's changed texels reach the moments within the box's reach of them each way.
	#[allow(clippy::too_many_arguments)]
	fn split_surface_moments(&self, lights: &[ShadowLight], depth: &wgpu::TextureView, target: &wgpu::Texture, moments: &[FaceMoments], size: u32, lease: &super::reuse::Lease, profile: &super::profile::Profile, encoder: &mut wgpu::CommandEncoder) -> wgpu::TextureView {
		let device = &self.gpu.device;
		let reach = (4.0 * size as f32 / 1024.0).round().max(1.0);
		let reach_texels = reach as u32;
		let mut rows: Option<wgpu::TextureView> = None;
		let mut next_moment_layer = 0u32;
		for (light_index, shadow) in lights.iter().enumerate() {
			if shadow.face <= 0.0 {
				continue;
			}
			let aimed = shadow.aim.w > 0.0;
			let near = shadow.near;
			let far = shadow.reach.max(near + 0.1);
			for face in 0..if aimed { 1 } else { 6 } {
				let layer = (light_index * 6 + face) as u32;
				let moment_layer = next_moment_layer;
				next_moment_layer += 1;
				// the moments taken again, and the rows those read
				let (texels, row_texels) = match moments[layer as usize] {
					FaceMoments::Kept => continue,
					FaceMoments::Whole => (Rect::full(size), Rect::full(size)),
					FaceMoments::Texels(rects) => {
						let texels = rects.bounds().grown(reach_texels, reach_texels, size);
						(texels, texels.grown(0, reach_texels, size))
					}
				};
				let rows_view = rows.get_or_insert_with(|| {
					lease
						.scratch(&wgpu::TextureDescriptor {
							label: Some("surface shadow rows"),
							size: wgpu::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
							mip_level_count: 1,
							sample_count: 1,
							dimension: wgpu::TextureDimension::D2,
							format: super::SUN_MOMENTS_FORMAT,
							usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
							view_formats: &[],
						})
						.create_view(&Default::default())
				});
				let uniform = super::SunBlurUniform { params: [near, far, reach, layer as f32], depth: [0.0; 4], region: [size as f32, 0.0, 0.0, 0.0], place: [0.0; 4] };
				let uniform_buffer = lease.buffer("surface shadow blur", wgpu::BufferUsages::UNIFORM, bytemuck::bytes_of(&uniform));
				let rows_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
					label: Some("surface shadow rows"),
					layout: &self.pipelines.surface_shadow_rows_layout,
					entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform_buffer.as_entire_binding() }, wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(depth) }],
				});
				let cols_target = target.create_view(&wgpu::TextureViewDescriptor {
					label: Some("surface shadow moments layer"),
					dimension: Some(wgpu::TextureViewDimension::D2),
					base_array_layer: moment_layer,
					array_layer_count: Some(1),
					..Default::default()
				});
				let cols_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
					label: Some("surface shadow cols"),
					layout: &self.pipelines.sun_blur_layout,
					entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform_buffer.as_entire_binding() }, wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(rows_view) }],
				});
				for (label, view, group, key, rect, load) in [
					("surface shadow rows", &*rows_view, &rows_group, super::Key::SurfaceShadowRows, row_texels, wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)),
					("surface shadow cols", &cols_target, &cols_group, super::Key::SurfaceShadowCols, texels, wgpu::LoadOp::Load),
				] {
					let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
						label: Some(label),
						color_attachments: &[Some(wgpu::RenderPassColorAttachment { view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load, store: wgpu::StoreOp::Store } })],
						depth_stencil_attachment: None,
						timestamp_writes: profile.pass(label),
						occlusion_query_set: None,
					});
					pass.set_scissor_rect(rect.x0, rect.y0, rect.x1 - rect.x0, rect.y1 - rect.y0);
					pass.set_pipeline(self.pipelines.get(key));
					pass.set_bind_group(0, group, &[]);
					pass.draw(0..3, 0..1);
				}
			}
		}
		target.create_view(&wgpu::TextureViewDescriptor { label: Some("surface shadow moments"), dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() })
	}
}

/// The farthest from `origin` a point the face `matrix` keeps can lie (past its near plane, before its far one and
/// within its sides, as its rasteriser clips): a corner of that frustum, a little over for rounding; infinite where the
/// matrix has no inverse. A caster whose triangles all lie farther away (a shell round the light: [`DrawItem`]'s
/// `hollow`) draws nothing in the face.
fn farthest_kept(matrix: &Mat4, origin: Vec3) -> f32 {
	let inverse = matrix.inverse();
	let mut farthest = 0.0f32;
	for corner in 0..8 {
		let clip = Vec3::new(if corner & 1 == 0 { -1.0 } else { 1.0 }, if corner & 2 == 0 { -1.0 } else { 1.0 }, if corner & 4 == 0 { 0.0 } else { 1.0 });
		let distance = inverse.project_point3(clip).distance(origin);
		if !distance.is_finite() {
			return f32::INFINITY;
		}
		farthest = farthest.max(distance);
	}
	farthest * 1.001 + 1e-3
}

/// Exact world transform of `draw_idx` when it is its part's main non-decal draw.
fn draw_world(geometry: &PreparedGeometry, draw_idx: usize, draw: &DrawItem) -> Option<Affine3A> {
	let part = geometry.parts.get(*geometry.draw_parts.get(draw_idx)? as usize)?;
	let (local_inst, local_draw) = part.main?;
	let main_draw = part.draws.get(local_draw)?;
	if !Arc::ptr_eq(&main_draw.mesh, &draw.mesh) || main_draw.indices != draw.indices || main_draw.decal {
		return None;
	}
	let inst = part.instances.get(local_inst as usize)?;
	let mat = Mat4::from_cols_array_2d(&inst.model);
	if mat.row(3) != Vec4::W {
		return None;
	}
	Some(Affine3A::from_mat4(mat))
}

/// The members' draws in order.
fn sorted(members: &[Member]) -> std::vec::IntoIter<u32> {
	let mut draws: Vec<u32> = members.iter().map(|member| member.draw).collect();
	draws.sort_unstable();
	draws.into_iter()
}

#[cfg(test)]
mod tests {
	use glam::{Affine3A, Quat, Vec3};
	use rbx_dom_weak::types::Enum;

	use super::super::camera::CameraSpec;
	use super::super::{Background, ClipKept, Renderer, ViewRequest};
	use super::KeptShadows;
	use crate::scene::build::{ModelBuilder, PartSpec};

	/// A dim room under the sun (its cascades' shadows) and two shadowed PointLights, a SpotLight and a SurfaceLight, frame
	/// `frame` of its parts moving: blocks circling under each light and through the point lights' faces, one still from
	/// frame 4 to 18 (long enough to settle into the static depth, then taken out of it) and from 40 on, one turning in
	/// place, and from frame 22 one more part (the parts' draws laid out anew).
	fn room(frame: usize) -> crate::scene::Scene {
		room_in(frame, None)
	}

	/// [`room`] in a ball 400 studs across round it all, turned by `shell` radians about Y.
	fn room_in(frame: usize, shell: Option<f32>) -> crate::scene::Scene {
		let t = frame as f32;
		let mut model = ModelBuilder::new("KeptShadows");
		let part = |name: &str, cframe: Affine3A, size: Vec3| PartSpec { name: name.into(), cframe, size, color: [255; 3], material: 272, ..Default::default() };
		model.part(&part("Floor", Affine3A::from_translation(Vec3::new(0.0, -0.5, 0.0)), Vec3::new(140.0, 1.0, 140.0)));
		for (index, (x, z)) in [(-12.0, 9.0), (10.0, -14.0), (34.0, 8.0), (-34.0, -6.0), (4.0, 20.0)].into_iter().enumerate() {
			model.part(&part(&format!("Block{index}"), Affine3A::from_translation(Vec3::new(x, 2.0, z)), Vec3::new(3.0, 4.0, 2.0)));
		}
		let lamp = |model: &mut ModelBuilder, name: &str, at: Vec3, size: Vec3| model.part(&PartSpec { name: name.into(), cframe: Affine3A::from_translation(at), size, transparency: 1.0, cast_shadow: false, ..Default::default() });
		let point = lamp(&mut model, "PointLamp", Vec3::new(0.0, 9.0, 0.0), Vec3::ONE);
		model.child(point, rbx_dom_weak::InstanceBuilder::new("PointLight").with_property("Shadows", true).with_property("Range", 50.0f32).with_property("Brightness", 4.0f32));
		let second = lamp(&mut model, "PointLamp2", Vec3::new(20.0, 7.0, 24.0), Vec3::ONE);
		model.child(second, rbx_dom_weak::InstanceBuilder::new("PointLight").with_property("Shadows", true).with_property("Range", 30.0f32).with_property("Brightness", 4.0f32));
		let spot = lamp(&mut model, "SpotLamp", Vec3::new(34.0, 12.0, 0.0), Vec3::ONE);
		model.child(spot, rbx_dom_weak::InstanceBuilder::new("SpotLight").with_property("Shadows", true).with_property("Range", 40.0f32).with_property("Angle", 80.0f32).with_property("Face", Enum::from_u32(4)).with_property("Brightness", 4.0f32));
		let surface = lamp(&mut model, "SurfaceLamp", Vec3::new(-34.0, 8.0, 0.0), Vec3::new(4.0, 1.0, 4.0));
		model.child(surface, rbx_dom_weak::InstanceBuilder::new("SurfaceLight").with_property("Shadows", true).with_property("Range", 30.0f32).with_property("Angle", 100.0f32).with_property("Face", Enum::from_u32(4)).with_property("Brightness", 4.0f32));
		let around = |centre: Vec3, radius: f32, speed: f32| centre + Vec3::new(radius * (t * speed).cos(), 0.0, radius * (t * speed).sin());
		model.part(&part("Circling", Affine3A::from_translation(around(Vec3::new(0.0, 2.0, 0.0), 11.0, 0.35)), Vec3::new(2.0, 4.0, 2.0)));
		model.part(&part("Above", Affine3A::from_translation(around(Vec3::new(0.0, 9.0, 0.0), 4.0, 0.5)), Vec3::splat(1.5)));
		model.part(&part("UnderSpot", Affine3A::from_translation(around(Vec3::new(34.0, 2.0, 0.0), 6.0, 0.45)), Vec3::new(2.0, 3.0, 2.0)));
		model.part(&part("UnderSurface", Affine3A::from_translation(around(Vec3::new(-34.0, 2.0, 0.0), 5.0, 0.4)), Vec3::new(2.0, 3.0, 2.0)));
		model.part(&part("UnderSecond", Affine3A::from_translation(around(Vec3::new(20.0, 1.5, 24.0), 5.0, 0.55)), Vec3::new(1.5, 3.0, 1.5)));
		// still from frame 4 to 18, and from 40 on
		let held = if (4..18).contains(&frame) { 4.0 } else { t.min(40.0) };
		model.part(&part("Pausing", Affine3A::from_translation(Vec3::new(-6.0 + 0.6 * held, 1.5, -6.0)), Vec3::splat(3.0)));
		model.part(&part("Turning", Affine3A::from_rotation_translation(Quat::from_rotation_y(t * 0.3), Vec3::new(6.0, 3.0, 4.0)), Vec3::new(6.0, 0.5, 1.0)));
		if frame >= 22 {
			model.part(&part("Late", Affine3A::from_translation(Vec3::new(-3.0, 1.0, 12.0)), Vec3::splat(2.0)));
		}
		if let Some(turn) = shell {
			model.part(&PartSpec { shape: Some(0), ..part("Shell", Affine3A::from_rotation_translation(Quat::from_rotation_y(turn), Vec3::new(0.0, 4.0, 0.0)), Vec3::splat(400.0)) });
		}
		let mut scene = crate::scene::extract::extract(&model.into_document());
		let environment = &mut scene.environment;
		(environment.ambient, environment.outdoor_ambient, environment.environment_diffuse_scale, environment.environment_specular_scale, environment.brightness) = (Vec3::ZERO, Vec3::ZERO, 0.0, 0.0, 0.4);
		(environment.clock_time, environment.global_shadows, environment.sun_shadow_maps) = (15.0, true, true);
		scene
	}

	/// A live view's light shadows drawn with the static casters kept apart (each face drawn again only where a changed
	/// part covered or covers it, from its static casters' depth) are the bytes of the frames drawing every shadow map
	/// whole (the kept maps of whole lights, and a render keeping nothing), frame after frame of the room's parts moving,
	/// settling, moving again and being added to; and the frames did draw from kept faces.
	/// The texels a box can cover in a point light's face ([`super::Rect::within`]) hold every point of it the face's
	/// rasteriser keeps (past the near plane, within the face): boxes about a light at random places and sizes, beside
	/// it, around it and behind its faces' eyes, each point of a 9 x 9 x 9 grid through each box projected into each
	/// face. A rod beside the light through two faces' eye planes covers a strip of each (where a box reaching behind a
	/// face's eye took the whole face), and a box wholly behind a face's eye covers none of it.
	#[test]
	fn a_casters_texels_hold_all_it_can_cover() {
		use super::super::{ShadowLight, light_shadow_matrices_at};
		use super::Rect;
		let size = 512u32;
		let light = ShadowLight { origin: Vec3::new(3.0, 7.0, -2.0), reach: 40.0, aim: glam::Vec4::ZERO, near: 0.05, face: 0.0, range: 40.0 };
		let faces = light_shadow_matrices_at(&light);
		let mut seed = 0x9e37_79b9u32;
		let mut next = move || {
			seed ^= seed << 13;
			seed ^= seed >> 17;
			seed ^= seed << 5;
			seed as f32 / u32::MAX as f32
		};
		let corners = |centre: Vec3, extent: Vec3| std::array::from_fn::<Vec3, 8, _>(|index| centre + extent * Vec3::new(if index & 1 == 0 { -1.0 } else { 1.0 }, if index & 2 == 0 { -1.0 } else { 1.0 }, if index & 4 == 0 { -1.0 } else { 1.0 }));
		let mut kept = 0usize;
		for case in 0..400 {
			let reach = if case % 4 == 0 { 2.0 } else { 15.0 };
			let centre = light.origin + Vec3::new(next() * 2.0 - 1.0, next() * 2.0 - 1.0, next() * 2.0 - 1.0) * reach;
			let extent = Vec3::new(0.05 + next() * 3.0, 0.05 + next() * 3.0, 0.05 + next() * 3.0);
			let box_corners = corners(centre, extent);
			for face in &faces {
				let rect = Rect::within(box_corners, face, size, light.near);
				for (i, j, k) in (0..729).map(|n| (n % 9, n / 9 % 9, n / 81)) {
					let point = centre + extent * (Vec3::new(i as f32, j as f32, k as f32) / 4.0 - 1.0);
					let clip = *face * point.extend(1.0);
					if clip.z < 0.0 || clip.x.abs() > clip.w || clip.y.abs() > clip.w {
						continue;
					}
					let (x, y) = ((clip.x / clip.w * 0.5 + 0.5) * size as f32, (0.5 - clip.y / clip.w * 0.5) * size as f32);
					kept += 1;
					assert!(x >= rect.x0 as f32 && x <= rect.x1 as f32 && y >= rect.y0 as f32 && y <= rect.y1 as f32, "case {case}: {point} at ({x}, {y}) outside {rect:?}");
				}
			}
		}
		assert!(kept > 100_000, "{kept} points kept");
		// a rod 1.5 studs beside the light along x, through the +x and -x faces' eye planes (x = the light's) and seen in
		// both: each takes the strip along its edge nearest the rod
		let rod = corners(light.origin + Vec3::new(0.0, 0.0, 1.5), Vec3::new(1.5, 0.3, 0.3));
		for face in &faces[..2] {
			let rect = Rect::within(rod, face, size, light.near);
			assert!(rod.iter().any(|corner| (*face * corner.extend(1.0)).w < 0.0), "the rod reaches behind the face's eye");
			assert!(!rect.is_empty() && rect.x1 - rect.x0 < size / 4, "{rect:?}: not a strip of the face");
		}
		// wholly behind the +x face's eye
		let behind = corners(light.origin - Vec3::new(5.0, 0.0, 0.0), Vec3::splat(1.0));
		assert!(Rect::within(behind, &faces[0], size, light.near).is_empty());
	}

	/// No point a light's face keeps lies farther from the light than [`super::farthest_kept`]: points about point and
	/// spot lights at random, those each face keeps (past its near plane, before its far one, within its sides), and some
	/// of them past four fifths of it.
	#[test]
	fn a_face_keeps_nothing_past_its_farthest() {
		use super::super::{ShadowLight, light_shadow_matrices_at};
		let mut seed = 0x51ed_270bu32;
		let mut next = move || {
			seed ^= seed << 13;
			seed ^= seed >> 17;
			seed ^= seed << 5;
			seed as f32 / u32::MAX as f32
		};
		let lights = [
			ShadowLight { origin: Vec3::new(3.0, 7.0, -2.0), reach: 40.0, aim: glam::Vec4::ZERO, near: 0.05, face: 0.0, range: 40.0 },
			ShadowLight { origin: Vec3::new(-50.0, 12.0, 8.0), reach: 25.0, aim: glam::Vec4::new(0.0, -1.0, 0.0, 40f32.to_radians().tan()), near: 0.05, face: 0.0, range: 25.0 },
			ShadowLight { origin: Vec3::new(0.0, 3.0, 90.0), reach: 12.0, aim: glam::Vec4::new(0.6, -0.8, 0.0, 1.2), near: 0.3, face: 0.0, range: 12.0 },
		];
		for light in &lights {
			let faces = light_shadow_matrices_at(light);
			let count = if light.aim.w > 0.0 { 1 } else { 6 };
			for face in &faces[..count] {
				let farthest = super::farthest_kept(face, light.origin);
				let mut most = 0.0f32;
				for _ in 0..40_000 {
					let point = light.origin + (Vec3::new(next(), next(), next()) * 2.0 - 1.0) * light.reach * 2.0;
					let clip = *face * point.extend(1.0);
					if clip.z < 0.0 || clip.z > clip.w || clip.x.abs() > clip.w || clip.y.abs() > clip.w {
						continue;
					}
					let distance = point.distance(light.origin);
					assert!(distance <= farthest, "{point} kept {distance} from the light, past {farthest}");
					most = most.max(distance);
				}
				assert!(most > farthest * 0.8, "the farthest kept {most} of {farthest}");
			}
		}
	}

	/// A ball round the room's four lights, turning every frame, is none of their casters: no face reaches its triangles
	/// (each light's farthest kept point lies inside its hollow), so the lights draw again just what they draw with it
	/// still, and the frames are the bytes of a render keeping nothing (which draws it into every face).
	#[test]
	fn a_shell_round_the_lights_casts_into_none_of_their_faces() {
		let state = std::env::temp_dir().join(format!("r-object-kept-shell-test-{}", std::process::id()));
		std::fs::create_dir_all(&state).unwrap();
		let gpu = crate::render::test_gpu();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(&state) });
		let renderer = Renderer::new(gpu, assets).expect("a renderer");
		let views = [ViewRequest { width: 192, height: 192, camera: CameraSpec::LookAt { eye: [0.0, 60.0, 0.01], target: [0.0, 0.0, 0.0], fov: 80.0 }, background: Background::Color([0.0; 3]), bloom: false, ..Default::default() }];
		let (turning, still) = (ClipKept::live(), ClipKept::live());
		for frame in 0..26 {
			let (from_turning, _) = renderer.render_kept(&room_in(frame, Some(frame as f32 * 0.4)), &views, &turning).unwrap();
			renderer.render_kept(&room_in(frame, Some(0.0)), &views, &still).unwrap();
			let (fresh, _) = renderer.render(&room_in(frame, Some(frame as f32 * 0.4)), &views).unwrap();
			let lit = from_turning[0].rgba.chunks(4).filter(|pixel| pixel[0] > 8).count();
			assert!(lit > 1000, "frame {frame}: the lights reach the floor ({lit} pixels lit)");
			let differing = from_turning[0].rgba.chunks(4).zip(fresh[0].rgba.chunks(4)).filter(|(a, b)| a != b).count();
			assert_eq!(differing, 0, "frame {frame}: the kept faces differ from a render keeping nothing");
			let counts = |kept: &ClipKept| kept.shadows.state.lock().lights.as_ref().expect("the lights' maps kept").counts;
			assert_eq!(counts(&turning), counts(&still), "frame {frame}: the turning shell drew faces again (lights drawn whole, faces in part, draws, texels)");
		}
		drop(renderer);
		let _ = std::fs::remove_dir_all(&state);
	}

	/// A face's changed rectangles ([`super::Rects`]) each hold whole every rectangle added, lie apart and are at most
	/// `Rects::MOST`: 2,000 rectangles added at random places and sizes, 40 to a set, each set checked after each one.
	#[test]
	fn changed_rects_cover_what_was_added() {
		use super::{Rect, Rects};
		let mut seed = 0x2545_f491u32;
		let mut next = move |most: u32| {
			seed ^= seed << 13;
			seed ^= seed >> 17;
			seed ^= seed << 5;
			seed % most
		};
		for _ in 0..50 {
			let (mut rects, mut added) = (Rects::default(), Vec::new());
			for _ in 0..40 {
				let (x0, y0) = (next(1000), next(1000));
				let wide = if next(4) == 0 { 400 } else { 40 };
				let rect = Rect { x0, y0, x1: x0 + 1 + next(wide), y1: y0 + 1 + next(40) };
				rects.add(rect);
				added.push(rect);
				let held: Vec<Rect> = rects.iter().copied().collect();
				assert!(held.len() <= Rects::MOST);
				for (index, a) in held.iter().enumerate() {
					assert!(held[index + 1..].iter().all(|b| !a.overlaps(b)), "{held:?} overlap");
				}
				for rect in &added {
					assert!(held.iter().any(|held| held.x0 <= rect.x0 && rect.x1 <= held.x1 && held.y0 <= rect.y0 && rect.y1 <= held.y1), "{rect:?} not within one of {held:?}");
				}
			}
		}
	}

	#[test]
	fn static_dynamic_shadows_match_whole_frame_bit_for_bit() {
		let state = std::env::temp_dir().join(format!("r-object-kept-split-test-{}", std::process::id()));
		std::fs::create_dir_all(&state).unwrap();
		let gpu = crate::render::test_gpu();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(&state) });
		let renderer = Renderer::new(gpu, assets).expect("a renderer");
		// still for 30 frames (the sun's cascades kept), then a dolly (drawn again every frame)
		let views = |frame: usize| {
			let along = frame.saturating_sub(30) as f32;
			let eye = [0.8 * along, 60.0 - 0.5 * along, 0.01 + 0.6 * along];
			[ViewRequest { width: 192, height: 192, camera: CameraSpec::LookAt { eye, target: [0.3 * along, 0.0, 0.0], fov: 80.0 }, background: Background::Color([0.0; 3]), bloom: false, ..Default::default() }]
		};
		let split = ClipKept::live();
		assert!(split.shadows.split, "a live view keeps static casters apart unless R_OBJECT_STATIC_SHADOW_SPLIT=0");
		let whole = ClipKept { shadows: KeptShadows::new(false), ..ClipKept::live() };
		let mut kept_faces = 0;
		// frames whose lights all held what they drew, and the faces they drew again in part
		let (mut kept_frames, mut part_faces) = (0, 0);
		for frame in 0..60 {
			let scene = room(frame);
			let views = views(frame);
			let (from_split, _) = renderer.render_kept(&scene, &views, &split).unwrap();
			let (from_whole, _) = renderer.render_kept(&scene, &views, &whole).unwrap();
			let (fresh, _) = renderer.render(&scene, &views).unwrap();
			let lit = from_split[0].rgba.chunks(4).filter(|pixel| pixel[0] > 8).count();
			assert!(lit > 1000, "frame {frame}: the lights reach the floor ({lit} pixels lit)");
			let differing = |other: &[u8]| from_split[0].rgba.chunks(4).zip(other.chunks(4)).filter(|(a, b)| a != b).count();
			assert_eq!(differing(&from_whole[0].rgba), 0, "frame {frame}: the split faces differ from the kept whole lights");
			assert_eq!(differing(&fresh[0].rgba), 0, "frame {frame}: the split faces differ from a render keeping nothing");
			let kept = split.shadows.state.lock();
			let lights = kept.lights.as_ref().expect("the lights' maps kept");
			assert_eq!(lights.split.len(), 4, "frame {frame}: four shadowed lights");
			kept_faces += lights.split.iter().flat_map(|light| light.faces.iter()).filter(|face| !face.statics.is_empty()).count();
			kept_frames += (lights.counts[0] == 0) as usize;
			part_faces += lights.counts[1];
		}
		assert!(kept_faces > 0, "faces took static casters");
		// (all but the first frame and the one a part joins draw only what changed)
		assert!(kept_frames >= 50 && part_faces > 0, "the lights kept what they drew: {kept_frames} frames, {part_faces} faces drawn in part");
		drop(renderer);
		let _ = std::fs::remove_dir_all(&state);
	}

	/// A caster whose colour or material changes while its mesh, transform, and cast settings stay put (and a moving
	/// non-shadow-casting part) leaves kept local-light and sun shadows untouched, matching a fresh render bit for bit;
	/// once the caster actually moves, shadows update and still match bit for bit.
	#[test]
	fn color_only_change_keeps_local_and_sun_shadows() {
		let state = std::env::temp_dir().join(format!("r-object-kept-color-test-{}", std::process::id()));
		std::fs::create_dir_all(&state).unwrap();
		let gpu = crate::render::test_gpu();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(&state) });
		let renderer = Renderer::new(gpu, assets).expect("a renderer");
		let views = [ViewRequest { width: 192, height: 192, camera: CameraSpec::LookAt { eye: [0.0, 40.0, 0.01], target: [0.0, 0.0, 0.0], fov: 80.0 }, background: Background::Color([0.0; 3]), bloom: false, ..Default::default() }];
		let make_scene = |frame: usize| {
			let mut model = ModelBuilder::new("ColorOnlyShadow");
			model.part(&PartSpec { name: "Floor".into(), cframe: Affine3A::from_translation(Vec3::new(0.0, -0.5, 0.0)), size: Vec3::new(100.0, 1.0, 100.0), color: [255; 3], material: 272, ..Default::default() });
			let lamp = model.part(&PartSpec { name: "Lamp".into(), cframe: Affine3A::from_translation(Vec3::new(0.0, 10.0, 0.0)), size: Vec3::ONE, transparency: 1.0, cast_shadow: false, ..Default::default() });
			model.child(lamp, rbx_dom_weak::InstanceBuilder::new("PointLight").with_property("Shadows", true).with_property("Range", 50.0f32).with_property("Brightness", 4.0f32));
			let caster_x = if frame >= 12 { 10.0 } else { 6.0 };
			let r = ((frame * 29) % 255) as u8;
			let g = ((frame * 53 + 80) % 255) as u8;
			let material = if frame.is_multiple_of(2) { 272 } else { 256 };
			model.part(&PartSpec { name: "ColorAnimCaster".into(), cframe: Affine3A::from_translation(Vec3::new(caster_x, 2.0, 4.0)), size: Vec3::new(3.0, 4.0, 3.0), color: [r, g, 200], material, ..Default::default() });
			model.part(&PartSpec { name: "MovingNonCaster".into(), cframe: Affine3A::from_translation(Vec3::new(-8.0 + frame as f32 * 0.5, 2.0, -4.0)), size: Vec3::splat(2.0), color: [200, 100, 50], material: 272, cast_shadow: false, ..Default::default() });
			let mut scene = crate::scene::extract::extract(&model.into_document());
			let environment = &mut scene.environment;
			(environment.ambient, environment.outdoor_ambient, environment.environment_diffuse_scale, environment.environment_specular_scale, environment.brightness) = (Vec3::ZERO, Vec3::ZERO, 0.0, 0.0, 0.4);
			(environment.clock_time, environment.global_shadows, environment.sun_shadow_maps) = (15.0, true, true);
			scene
		};
		let split = ClipKept::live();
		let whole = ClipKept { shadows: KeptShadows::new(false), ..ClipKept::live() };
		for frame in 0..15 {
			let scene = make_scene(frame);
			let (from_split, _) = renderer.render_kept(&scene, &views, &split).unwrap();
			let (from_whole, _) = renderer.render_kept(&scene, &views, &whole).unwrap();
			let (fresh, _) = renderer.render(&scene, &views).unwrap();
			let diff = |other: &[u8]| from_split[0].rgba.chunks(4).zip(other.chunks(4)).filter(|(a, b)| a != b).count();
			assert_eq!(diff(&from_whole[0].rgba), 0, "frame {frame}: split differs from whole");
			assert_eq!(diff(&fresh[0].rgba), 0, "frame {frame}: split differs from fresh");
			let counts = split.shadows.state.lock().lights.as_ref().expect("kept lights").counts;
			if (1..12).contains(&frame) {
				assert_eq!(counts[0], 0, "frame {frame}: color-only change redrew whole light");
				// after static promotion completes (frame 8), zero partial faces and zero shadow draws
				if frame >= 10 {
					assert_eq!((counts[1], counts[2]), (0, 0), "frame {frame}: color-only change redrew faces/draws {counts:?}");
				}
			} else if frame == 12 {
				assert!(counts[1] > 0, "frame {frame}: moving the caster must redraw affected faces");
			}
		}
		drop(renderer);
		let _ = std::fs::remove_dir_all(&state);
	}

	/// A large cylinder enclosing an off-center light (where the box-centered hollow ball is smaller than the light's
	/// distance plus reach) still redraws zero faces as it turns every frame because every spatial triangle cluster
	/// lies past the light's farthest kept point, matching a fresh render bit for bit.
	#[test]
	fn moving_off_center_shell_around_light_redraws_no_faces() {
		let state = std::env::temp_dir().join(format!("r-object-kept-cluster-test-{}", std::process::id()));
		std::fs::create_dir_all(&state).unwrap();
		let gpu = crate::render::test_gpu();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(&state) });
		let renderer = Renderer::new(gpu, assets).expect("a renderer");
		let views = [ViewRequest { width: 192, height: 192, camera: CameraSpec::LookAt { eye: [100.0, 45.0, 0.01], target: [100.0, 0.0, 0.0], fov: 80.0 }, background: Background::Color([0.0; 3]), bloom: false, ..Default::default() }];
		let make_scene = |turn: f32| {
			let mut model = ModelBuilder::new("OffCenterShell");
			model.part(&PartSpec { name: "Floor".into(), cframe: Affine3A::from_translation(Vec3::new(100.0, -0.5, 0.0)), size: Vec3::new(60.0, 1.0, 60.0), color: [255; 3], material: 272, ..Default::default() });
			model.part(&PartSpec { name: "Pillar".into(), cframe: Affine3A::from_translation(Vec3::new(106.0, 2.0, 3.0)), size: Vec3::new(2.0, 4.0, 2.0), color: [220; 3], material: 272, ..Default::default() });
			let lamp = model.part(&PartSpec { name: "OffCenterLamp".into(), cframe: Affine3A::from_translation(Vec3::new(100.0, 4.0, 0.0)), size: Vec3::ONE, transparency: 1.0, cast_shadow: false, ..Default::default() });
			model.child(lamp, rbx_dom_weak::InstanceBuilder::new("PointLight").with_property("Shadows", true).with_property("Range", 28.0f32).with_property("Brightness", 4.0f32));
			// Cylinder along X: length 400 (x in [-200, 200]), radius 80 around y/z -> box-centered hollow radius ~80,
			// so hollow fails at offset 100 + farthest ~48.5 = 148.5 > 80, while every wall/cap cluster is >= 78 away.
			model.part(&PartSpec {
				name: "CylinderShell".into(),
				shape: Some(2),
				cframe: Affine3A::from_rotation_translation(Quat::from_rotation_x(turn), Vec3::new(0.0, 4.0, 0.0)),
				size: Vec3::new(400.0, 160.0, 160.0),
				color: [180; 3],
				material: 272,
				..Default::default()
			});
			let mut scene = crate::scene::extract::extract(&model.into_document());
			let environment = &mut scene.environment;
			(environment.ambient, environment.outdoor_ambient, environment.environment_diffuse_scale, environment.environment_specular_scale, environment.brightness) = (Vec3::ZERO, Vec3::ZERO, 0.0, 0.0, 0.4);
			(environment.clock_time, environment.global_shadows, environment.sun_shadow_maps) = (15.0, true, true);
			scene
		};
		let kept = ClipKept::live();
		for frame in 0..14 {
			let scene = make_scene(frame as f32 * 0.35);
			let (from_kept, _) = renderer.render_kept(&scene, &views, &kept).unwrap();
			let (fresh, _) = renderer.render(&scene, &views).unwrap();
			let diff = from_kept[0].rgba.chunks(4).zip(fresh[0].rgba.chunks(4)).filter(|(a, b)| a != b).count();
			assert_eq!(diff, 0, "frame {frame}: off-center cylinder shell differs from fresh render");
			let counts = kept.shadows.state.lock().lights.as_ref().expect("kept lights").counts;
			if frame >= 10 {
				assert_eq!((counts[0], counts[1], counts[2]), (0, 0, 0), "frame {frame}: distant rotating shell redrew faces {counts:?}");
			}
		}
		drop(renderer);
		let _ = std::fs::remove_dir_all(&state);
	}
}
