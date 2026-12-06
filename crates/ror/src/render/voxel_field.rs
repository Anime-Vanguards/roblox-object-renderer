//! The local lights' voxels baked once a view (notes/render.md "Local lights"): particles, beams and
//! trails with LightInfluence read Studio's voxels per pixel, 64 of them for each light in reach
//! (`voxel_light`), which made those effects the frame's whole cost where they pile up (one effect's
//! aura: 890 particles covering a 1650 px view 97 times over under 2 lights, 89 ms of its 90). The
//! voxels are a fixed field, so a compute pass writes it over the box the lit effects span, each voxel
//! its 27 neighbours' fade summed over the lights (shaders/voxel_field.wgsl) into a 3D texture, and a
//! pixel takes one trilinear sample of it, two voxels along each axis weighed as `voxel_light` weighs
//! them: the same sum whatever the lights (shaders/voxel_read.wgsl; 8 loads of a buffer instead cost
//! that effect 8-10 ms more).
//! A point outside the field, or a view whose lit effects span more than [`MOST_VOXELS`], reads the
//! lights' voxels as before. Under LightingStyle Soft every surface reads them too (64 voxels for each
//! light a pixel made a large place's opaque pass 2.3-5.9 ms slower than under Realistic): the field
//! then also covers the surfaces the view draws, out from the camera as far as it holds them
//! ([`view_extent`]), the farther ones reading the lights' voxels. Under Soft a shadowed Point- or SpotLight's voxels
//! also lose what the parts round it hold back ([`visibility`]).

use glam::{IVec3, Vec3};

use super::lightgrid::LocalFillers;
use super::profile::Profile;
use super::reuse::Lease;

/// The most voxels a view's field holds (8 MB): a box of 400 studs a side.
pub const MOST_VOXELS: u64 = 1 << 20;

/// The field's texels: the lights' sum (rgb).
pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// The field's sides are whole multiples of this many voxels: a view's field the size of the last
/// one's draws into the texture it gave back (render::reuse), as an effect turning with the camera
/// moves its box a voxel either way.
const ROUND: i32 = 8;

/// How far from the camera effects take the voxels' light (common.wgsl VOXEL_LIGHT_REACH), studs.
pub const LIGHT_REACH: f32 = 493.0;

/// How far towards the camera a particle reads the voxels (particle.wgsl), studs.
pub const PARTICLE_READ: f32 = 6.0;

/// Where in the field a view's effects read (the first voxel's index and how many along each axis).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Extent {
	pub origin: IVec3,
	pub size: IVec3,
}

impl Extent {
	/// The voxels a point in `lit` reads (two along each axis round it), within the lights' reach
	/// boxes (`lights`: each light's centre and how far its voxels reach round it, the face's half
	/// extents added for a SurfaceLight): None when no light reaches the effects or the box would
	/// hold more than [`MOST_VOXELS`].
	pub fn of(lit: (Vec3, Vec3), lights: impl Iterator<Item = (Vec3, f32)>) -> Option<Extent> {
		Extent::spanning(lit, lights)?.ok()
	}

	/// [`Extent::of`] telling apart a box no light reaches (None) and one too large (Some(Err)).
	fn spanning(lit: (Vec3, Vec3), lights: impl Iterator<Item = (Vec3, f32)>) -> Option<Result<Extent, ()>> {
		let reached = lights.fold(None, |reached: Option<(Vec3, Vec3)>, (centre, reach)| {
			let (low, high) = (centre - Vec3::splat(reach), centre + Vec3::splat(reach));
			Some(reached.map_or((low, high), |(min, max)| (min.min(low), max.max(high))))
		})?;
		let (low, high) = (lit.0.max(reached.0), lit.1.min(reached.1));
		if low.cmpgt(high).any() || !low.is_finite() || !high.is_finite() {
			return None;
		}
		let first = ((low - 2.0) * 0.25).floor();
		let last = ((high - 2.0) * 0.25).floor() + 1.0;
		let count = last - first + 1.0;
		if (count.x as f64) * (count.y as f64) * (count.z as f64) > MOST_VOXELS as f64 {
			return Some(Err(()));
		}
		let size = (count.as_ivec3() + (ROUND - 1)) / ROUND * ROUND;
		Some((size.x as u64 * size.y as u64 * size.z as u64 <= MOST_VOXELS).then_some(Extent { origin: first.as_ivec3(), size }).ok_or(()))
	}

	fn voxels(&self) -> u32 {
		(self.size.x * self.size.y * self.size.z) as u32
	}
}

/// Under LightingStyle Soft, what a shadowed Point- or SpotLight's voxels keep of it past the parts round it, before
/// they are blurred (notes/render.md "Lighting style"; fixtures/lighting-style.luau "visibility" in a Roblox client,
/// 2026-12-01): the light starts whole in the voxel holding it and the seven next to that one along +X, +Y and +Z (a
/// block in one of those shadows nothing, one on the other side of the light a long way), and every other voxel takes
/// it from its neighbours one voxel nearer to those along each axis it lies outside them on, each by how far the
/// voxel is from their middle along that axis, times what the voxel's parts let through ([`LocalFillers`]). Per light
/// a box of voxels round it, one byte each.
pub(super) struct Visibility {
	/// Per light: its box's first voxel and the first byte of its values in `bytes` (-1: the light keeps all of it),
	/// then its voxels along X, Y and Z.
	table: Vec<[i32; 8]>,
	bytes: Vec<u8>,
}

/// One light's visibility: its box's first voxel, its voxels along X, Y and Z, a byte each.
struct Seen {
	first: IVec3,
	size: IVec3,
	bytes: Vec<u8>,
}

/// The lights' visibilities kept between views and frames, by the fillers', the light's position's and its Range's
/// bits (a still's views, a clip's frames whose parts stand still); the latest used last, at most KEPT of them.
static KEPT_SEEN: std::sync::Mutex<Vec<(u64, std::sync::Arc<Seen>)>> = std::sync::Mutex::new(Vec::new());
const KEPT: usize = 64;

/// The visibility of each light that takes one (`lights`: its position and Range, None for one that keeps all of it),
/// None when no light does; the lights' own in parallel, those already worked out kept ([`KEPT_SEEN`]).
pub(super) fn visibility(fillers: &LocalFillers, lights: impl Iterator<Item = Option<(Vec3, f32)>>) -> Option<Visibility> {
	use rayon::prelude::*;
	struct LightQuery {
		key: u64,
		position: Vec3,
		range: f32,
		first: IVec3,
		size: IVec3,
		candidates: Vec<u32>,
	}
	let queries: Vec<Option<LightQuery>> = lights
		.map(|light| {
			light.filter(|_| !fillers.is_empty()).map(|(position, range)| {
				// the voxels the light's injection reaches (the bake's 1.007 R), and one round them
				let reach = 1.007 * range.max(0.0) + 4.0;
				let first = ((position - reach) * 0.25).floor().as_ivec3();
				let size = ((position + reach) * 0.25).floor().as_ivec3() - first + 1;
				let dims = [size.x as usize, size.y as usize, size.z as usize];
				let candidates = fillers.query(first.as_vec3() * 4.0, dims);
				let key = fillers.light_key(&candidates, position, range);
				LightQuery { key, position, range, first, size, candidates }
			})
		})
		.collect();
	let kept: Vec<Option<std::sync::Arc<Seen>>> = {
		let kept = KEPT_SEEN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
		queries.iter().map(|query| query.as_ref().and_then(|q| kept.iter().find(|(at, _)| *at == q.key).map(|(_, seen)| seen.clone()))).collect()
	};
	let misses = queries.iter().zip(&kept).filter(|(query, kept)| query.is_some() && kept.is_none()).count();
	let compute = |(query, kept): (&Option<LightQuery>, Option<std::sync::Arc<Seen>>)| {
		let q = query.as_ref()?;
		kept.or_else(|| {
			let dims = [q.size.x as usize, q.size.y as usize, q.size.z as usize];
			// (a voxel past the injection's reach takes no light, and the voxels nearer the light take nothing from it)
			let bytes = if q.candidates.is_empty() {
				vec![255u8; dims[0] * dims[1] * dims[2]]
			} else {
				let (through, any_blocked) = fillers.transmission_candidates(&q.candidates, q.first.as_vec3() * 4.0, dims, q.position, 1.007 * q.range.max(0.0) + 2.0 * 3f32.sqrt());
				if any_blocked {
					propagate(&through, q.first, dims, (q.position * 0.25).floor().as_ivec3())
				} else {
					vec![255u8; dims[0] * dims[1] * dims[2]]
				}
			};
			Some(std::sync::Arc::new(Seen { first: q.first, size: q.size, bytes }))
		})
	};
	let seen: Vec<Option<std::sync::Arc<Seen>>> = if misses == 0 {
		kept
	} else if misses <= 1 {
		queries.iter().zip(kept).map(compute).collect()
	} else {
		queries.par_iter().zip(kept).map(compute).collect()
	};
	{
		let mut kept = KEPT_SEEN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
		for (query, seen) in queries.iter().zip(&seen) {
			if let (Some(q), Some(seen)) = (query, seen) {
				kept.retain(|(at, _)| *at != q.key);
				kept.push((q.key, seen.clone()));
			}
		}
		let over = kept.len().saturating_sub(KEPT);
		kept.drain(..over);
	}
	let total_bytes: usize = seen.iter().flatten().map(|s| s.bytes.len()).sum();
	let mut table = Vec::with_capacity(seen.len());
	let mut bytes = Vec::with_capacity(total_bytes.next_multiple_of(4).max(4));
	for seen in &seen {
		match seen {
			Some(seen) => {
				table.push([seen.first.x, seen.first.y, seen.first.z, bytes.len() as i32, seen.size.x, seen.size.y, seen.size.z, 0]);
				bytes.extend_from_slice(&seen.bytes);
			}
			None => table.push([0, 0, 0, -1, 0, 0, 0, 0]),
		}
	}
	if !table.iter().any(|entry| entry[3] >= 0) {
		return None;
	}
	// Pad to a u32 word boundary (at least 4 bytes) so Baker::bake uploads `bytes` directly without copying.
	let padded = bytes.len().next_multiple_of(4).max(4);
	bytes.resize(padded, 0);
	Some(Visibility { table, bytes })
}

/// A light's visibility through the voxels from `first` (`dims` along X, Y, Z, index x + nx (z + nz y)) whose parts let
/// `through` of it pass, from the voxel at `source` and its seven neighbours along +X, +Y and +Z, in bytes.
fn propagate(through: &[f32], first: IVec3, [nx, ny, nz]: [usize; 3], source: IVec3) -> Vec<u8> {
	let middle = source.as_vec3() + 0.5;
	let count = nx * ny * nz;
	let mut seen = vec![1.0f32; count];
	let sx_lo = (source.x - first.x).clamp(0, nx as i32) as usize;
	let sx_hi = (source.x + 2 - first.x).clamp(0, nx as i32) as usize;
	let sy_lo = (source.y - first.y).clamp(0, ny as i32) as usize;
	let sy_hi = (source.y + 2 - first.y).clamp(0, ny as i32) as usize;
	let sz_lo = (source.z - first.z).clamp(0, nz as i32) as usize;
	let sz_hi = (source.z + 2 - first.z).clamp(0, nz as i32) as usize;
	// Every stepped neighbour must stay inside [0..n): holds whenever the 2x2x2 source box overlaps the grid.
	assert!(sx_lo < sx_hi && sy_lo < sy_hi && sz_lo < sz_hi, "source {source} outside grid {first}..+{nx},{ny},{nz}");
	let stride_z = nx;
	let stride_y = nx * nz;
	let wx: Vec<f32> = (0..nx).map(|x| ((first.x + x as i32) as f32 - middle.x).abs()).collect();
	let wz: Vec<f32> = (0..nz).map(|z| ((first.z + z as i32) as f32 - middle.z).abs()).collect();
	// Sweep outward from [s_lo..s_hi) along Y, Z and X so each voxel's nearer neighbours are already computed,
	// summing axes in exact X -> Y -> Z order with sequential memory access and no sort allocation.
	let y_bands: [(usize, usize, isize); 3] = [(sy_lo, sy_hi, 0), (sy_hi, ny, -1), (0, sy_lo, 1)];
	let z_bands: [(usize, usize, isize); 3] = [(sz_lo, sz_hi, 0), (sz_hi, nz, -1), (0, sz_lo, 1)];
	for (y_start, y_end, step_y) in y_bands {
		if y_start >= y_end {
			continue;
		}
		let y_len = y_end - y_start;
		for yi in 0..y_len {
			let y = if step_y > 0 { y_end - 1 - yi } else { y_start + yi };
			let wy = ((first.y + y as i32) as f32 - middle.y).abs();
			let y_off = y * stride_y;
			let y_near_off = (y as isize + step_y) as usize * stride_y;
			for (z_start, z_end, step_z) in z_bands {
				if z_start >= z_end {
					continue;
				}
				let z_len = z_end - z_start;
				for zi in 0..z_len {
					let z = if step_z > 0 { z_end - 1 - zi } else { z_start + zi };
					let wz_val = wz[z];
					let row_off = y_off + z * stride_z;
					let z_near_off = y_off + (z as isize + step_z) as usize * stride_z;
					let y_near_row = y_near_off + z * stride_z;
					if step_y != 0 || step_z != 0 {
						for x in sx_lo..sx_hi {
							let v = row_off + x;
							let (mut sum, mut total) = (0.0f32, 0.0f32);
							if step_y != 0 {
								sum += wy * seen[y_near_row + x];
								total += wy;
							}
							if step_z != 0 {
								sum += wz_val * seen[z_near_off + x];
								total += wz_val;
							}
							seen[v] = through[v] * sum / total;
						}
					}
					for x in sx_hi..nx {
						let v = row_off + x;
						let wx_val = wx[x];
						let mut sum = wx_val * seen[v - 1];
						let mut total = wx_val;
						if step_y != 0 {
							sum += wy * seen[y_near_row + x];
							total += wy;
						}
						if step_z != 0 {
							sum += wz_val * seen[z_near_off + x];
							total += wz_val;
						}
						seen[v] = through[v] * sum / total;
					}
					for x in (0..sx_lo).rev() {
						let v = row_off + x;
						let wx_val = wx[x];
						let mut sum = wx_val * seen[v + 1];
						let mut total = wx_val;
						if step_y != 0 {
							sum += wy * seen[y_near_row + x];
							total += wy;
						}
						if step_z != 0 {
							sum += wz_val * seen[z_near_off + x];
							total += wz_val;
						}
						seen[v] = through[v] * sum / total;
					}
				}
			}
		}
	}
	seen.iter().map(|value| (value.clamp(0.0, 1.0) * 255.0).round() as u8).collect()
}

/// The bake's pipeline.
pub(super) struct Baker {
	layout: wgpu::BindGroupLayout,
	pipeline: wgpu::ComputePipeline,
}

impl Baker {
	pub fn new(device: &wgpu::Device, cache: Option<&wgpu::PipelineCache>) -> Baker {
		let entry = |binding: u32, ty: wgpu::BindingType| wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::COMPUTE, ty, count: None };
		let buffer = |ty: wgpu::BufferBindingType| wgpu::BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None };
		let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
			label: Some("voxel field"),
			entries: &[
				entry(0, buffer(wgpu::BufferBindingType::Uniform)),
				entry(1, buffer(wgpu::BufferBindingType::Storage { read_only: true })),
				entry(2, wgpu::BindingType::StorageTexture { access: wgpu::StorageTextureAccess::WriteOnly, format: FORMAT, view_dimension: wgpu::TextureViewDimension::D3 }),
				entry(3, buffer(wgpu::BufferBindingType::Storage { read_only: true })),
				entry(4, buffer(wgpu::BufferBindingType::Storage { read_only: true })),
			],
		});
		let source = format!("{}\n{}", super::pipelines::shader_source("common.wgsl", super::pipelines::COMMON), super::pipelines::shader_source("voxel_field.wgsl", include_str!("../../shaders/voxel_field.wgsl")));
		let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("voxel field"), source: wgpu::ShaderSource::Wgsl(source.into()) });
		let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("voxel field"), bind_group_layouts: &[&layout], push_constant_ranges: &[] });
		let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: Some("voxel field"), layout: Some(&pipeline_layout), module: &module, entry_point: Some("bake"), compilation_options: Default::default(), cache });
		Baker { layout, pipeline }
	}

	/// Records the bake of `extent` from the view's `lights` (`count` of them; what of each its voxels keep:
	/// [`visibility`]; `soft`: LightingStyle Soft, a SurfaceLight's voxels end at its face) into a texture of this
	/// render's.
	#[allow(clippy::too_many_arguments)]
	pub fn bake(&self, encoder: &mut wgpu::CommandEncoder, lease: &Lease, lights: &wgpu::Buffer, count: u32, visibility: Option<&Visibility>, soft: bool, extent: Extent, profile: &Profile) -> wgpu::TextureView {
		let voxels = extent.voxels();
		let field = lease
			.texture(&wgpu::TextureDescriptor {
				label: Some("voxel field"),
				size: wgpu::Extent3d { width: extent.size.x as u32, height: extent.size.y as u32, depth_or_array_layers: extent.size.z as u32 },
				mip_level_count: 1,
				sample_count: 1,
				dimension: wgpu::TextureDimension::D3,
				format: FORMAT,
				usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
				view_formats: &[],
			})
			.create_view(&Default::default());
		let origin = extent.origin.to_array();
		let info: [u32; 8] = [origin[0] as u32, origin[1] as u32, origin[2] as u32, u32::from(visibility.is_some()) | u32::from(soft) << 1, extent.size.x as u32, extent.size.y as u32, extent.size.z as u32, count];
		let info = lease.buffer("voxel field info", wgpu::BufferUsages::UNIFORM, bytemuck::cast_slice(&info));
		// (a word at least either way: a binding is never empty; visibility.bytes is pre-padded to 4-byte alignment)
		let (table, bytes): (&[[i32; 8]], &[u8]) = visibility.map_or((&[[0, 0, 0, -1, 0, 0, 0, 0]], &[0u8; 4]), |seen| (&seen.table, &seen.bytes));
		let table = lease.buffer("voxel field visibility table", wgpu::BufferUsages::STORAGE, bytemuck::cast_slice(table));
		let words = lease.buffer("voxel field visibility", wgpu::BufferUsages::STORAGE, bytes);
		let group = lease.device().create_bind_group(&wgpu::BindGroupDescriptor {
			label: Some("voxel field"),
			layout: &self.layout,
			entries: &[
				wgpu::BindGroupEntry { binding: 0, resource: info.as_entire_binding() },
				wgpu::BindGroupEntry { binding: 1, resource: lights.as_entire_binding() },
				wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&field) },
				wgpu::BindGroupEntry { binding: 3, resource: table.as_entire_binding() },
				wgpu::BindGroupEntry { binding: 4, resource: words.as_entire_binding() },
			],
		});
		let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("voxel field"), timestamp_writes: profile.compute_pass("voxel field") });
		pass.set_pipeline(&self.pipeline);
		pass.set_bind_group(0, &group, &[]);
		pass.dispatch_workgroups(voxels.div_ceil(64), 1, 1);
		drop(pass);
		field
	}
}

/// How far out along its geometric normal a surface reads the voxels (mesh.wgsl `local_lights`), studs.
pub const SURFACE_READ: f32 = 6.0;

/// The box where surfaces read the voxels when every surface takes them (LightingStyle Soft), from the
/// spheres round what the view draws: grown by the read's offset, and within the distance where they
/// read the field ([`super::LOCAL_LIGHT_FAR_START`]: past it a light placed with a playback fades out of
/// their light, which the field doesn't tell apart) of the camera at `eye`. None without any.
pub(super) fn surfaces(spheres: impl Iterator<Item = (Vec3, f32)>, eye: Vec3) -> Option<(Vec3, Vec3)> {
	let (low, high) = spheres.fold(None, |spanned: Option<(Vec3, Vec3)>, (centre, radius)| {
		let (low, high) = (centre - Vec3::splat(radius), centre + Vec3::splat(radius));
		Some(spanned.map_or((low, high), |(min, max)| (min.min(low), max.max(high))))
	})?;
	let reach = Vec3::splat(super::LOCAL_LIGHT_FAR_START + SURFACE_READ);
	let (low, high) = ((low - SURFACE_READ).max(eye - reach), (high + SURFACE_READ).min(eye + reach));
	low.cmple(high).all().then_some((low, high))
}

/// What a view shows out to `depth` studs from its camera: the box round the eye and its frustum's
/// corners at that depth.
pub(super) fn frustum_box(camera: &super::camera::Camera, aspect: f32, depth: f32) -> (Vec3, Vec3) {
	let axes = camera.world.matrix3;
	let (right, up, forward) = (Vec3::from(axes.x_axis).normalize(), Vec3::from(axes.y_axis).normalize(), -Vec3::from(axes.z_axis).normalize());
	let tan = (camera.fov.to_radians() * 0.5).tan();
	[(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)].into_iter().fold((camera.eye, camera.eye), |(low, high), (x, y)| {
		let corner = camera.eye + (forward + right * (x * tan * aspect) + up * (y * tan)) * depth;
		(low.min(corner), high.max(corner))
	})
}

/// The view's field: the box where its effects read the voxels (`effects`), and when surfaces take
/// them too ([`surfaces`]) those the view shows (`visible`, boxed by `frustum` out to a distance) as far
/// from the camera as the one field still holds them, the farther ones reading the lights' voxels: a
/// wide view over lights hundreds of studs apart (a large place's) spans more voxels than
/// [`MOST_VOXELS`], and its near surfaces fill most of its pixels. None when no light reaches them.
pub(super) fn view_extent<I: Iterator<Item = (Vec3, f32)>>(effects: Option<(Vec3, Vec3)>, visible: Option<(Vec3, Vec3)>, frustum: impl Fn(f32) -> (Vec3, Vec3), lights: impl Fn() -> I) -> Option<Extent> {
	// effects spread too far for one field read the lights as before, the surfaces still get theirs
	let effects = effects.filter(|lit| visible.is_none() || !matches!(Extent::spanning(*lit, lights()), Some(Err(()))));
	let with = |depth: f32| {
		let shown = visible.and_then(|(low, high)| {
			let (near_low, near_high) = frustum(depth);
			let (low, high) = (low.max(near_low), high.min(near_high));
			low.cmple(high).all().then_some((low, high))
		});
		union(effects, shown).and_then(|lit| Extent::spanning(lit, lights()))
	};
	let effects_alone = || effects.and_then(|lit| Extent::of(lit, lights()));
	let deepest = super::LOCAL_LIGHT_FAR_START + SURFACE_READ;
	if visible.is_none() {
		return effects_alone();
	}
	match with(deepest) {
		Some(Ok(extent)) => return Some(extent),
		None => return None,
		Some(Err(())) => {}
	}
	// the deepest distance whose box fits, to a stud (nearer boxes no light reaches fit too)
	let (mut fits, mut over) = (0.0f32, deepest);
	while over - fits > 1.0 {
		let middle = (fits + over) * 0.5;
		if matches!(with(middle), Some(Err(()))) {
			over = middle;
		} else {
			fits = middle;
		}
	}
	with(fits).and_then(Result::ok).or_else(effects_alone)
}

/// The box `points` span, grown by `margin` (None without any).
pub(super) fn bounds(points: impl Iterator<Item = Vec3>, margin: f32) -> Option<(Vec3, Vec3)> {
	points.fold(None, |bounds: Option<(Vec3, Vec3)>, point| Some(bounds.map_or((point, point), |(low, high)| (low.min(point), high.max(point))))).map(|(low, high)| (low - Vec3::splat(margin), high + Vec3::splat(margin)))
}

/// Two boxes' union.
pub(super) fn union(a: Option<(Vec3, Vec3)>, b: Option<(Vec3, Vec3)>) -> Option<(Vec3, Vec3)> {
	match (a, b) {
		(Some(a), Some(b)) => Some((a.0.min(b.0), a.1.max(b.1))),
		(a, b) => a.or(b),
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn the_field_holds_both_voxels_round_every_lit_point() {
		assert_eq!(Extent::of((Vec3::ZERO, Vec3::splat(3.0)), [(Vec3::ZERO, 50.0)].into_iter()).expect("reached").size, IVec3::splat(ROUND));
		let extent = Extent::of((Vec3::new(-3.0, 0.5, 10.0), Vec3::new(5.0, 9.0, 13.9)), [(Vec3::ZERO, 50.0)].into_iter()).expect("reached");
		for point in [Vec3::new(-3.0, 0.5, 10.0), Vec3::new(5.0, 9.0, 13.9), Vec3::new(1.0, 4.0, 12.0)] {
			let base = ((point - 2.0) * 0.25).floor().as_ivec3() - extent.origin;
			assert!(base.cmpge(IVec3::ZERO).all() && (base + 1).cmplt(extent.size).all(), "{point}: {base} in {extent:?}");
		}
	}

	#[test]
	fn effects_no_light_reaches_need_none() {
		assert_eq!(Extent::of((Vec3::splat(100.0), Vec3::splat(110.0)), [(Vec3::ZERO, 20.0)].into_iter()), None);
		assert_eq!(Extent::of((Vec3::ZERO, Vec3::ONE), std::iter::empty()), None);
	}

	#[test]
	fn surfaces_read_the_field_within_the_near_distance() {
		let eye = Vec3::new(0.0, 10.0, 0.0);
		// a floor's sphere and a ball's: grown by the read's offset
		let (low, high) = surfaces([(Vec3::ZERO, 30.0), (Vec3::new(50.0, 2.0, 0.0), 2.0)].into_iter(), eye).expect("spanned");
		assert_eq!((low, high), (Vec3::splat(-36.0), Vec3::new(58.0, 36.0, 36.0)));
		// a huge baseplate stops at the distance where surfaces read the field
		let (low, high) = surfaces([(Vec3::ZERO, 5000.0)].into_iter(), eye).expect("spanned");
		assert_eq!((low, high), (eye - 586.0, eye + 586.0));
		// nothing drawn, or all of it out of reach
		assert_eq!(surfaces(std::iter::empty(), eye), None);
		assert_eq!(surfaces([(Vec3::splat(2000.0), 10.0)].into_iter(), eye), None);
	}

	#[test]
	fn a_wide_view_holds_its_near_surfaces() {
		// lights 1,000 studs apart over a floor the view sees out to its far end
		let lights = || [(Vec3::new(-500.0, 0.0, 0.0), 120.0), (Vec3::new(500.0, 0.0, 0.0), 120.0), (Vec3::ZERO, 120.0)].into_iter();
		let visible = Some((Vec3::new(-600.0, -10.0, -600.0), Vec3::new(600.0, 10.0, 600.0)));
		// a box from the camera at the origin out to `depth` along +X, as wide as deep
		let frustum = |depth: f32| (Vec3::new(0.0, -depth, -depth), Vec3::new(depth, depth, depth));
		let extent = view_extent(None, visible, frustum, lights).expect("the near part fits");
		let voxels = extent.size.x as u64 * extent.size.y as u64 * extent.size.z as u64;
		assert!(voxels <= MOST_VOXELS, "{extent:?}");
		// and holds the surfaces well out from the camera
		let far = (extent.origin.x + extent.size.x) * 4;
		assert!(far > 100, "{extent:?}");
		// effects alone, as before
		let effects = (Vec3::splat(-5.0), Vec3::splat(5.0));
		assert_eq!(view_extent(Some(effects), None, frustum, lights), Extent::of(effects, lights()));
		// effects spread over more than one field holds leave it to the surfaces
		let spread = Some((Vec3::splat(-600.0), Vec3::splat(600.0)));
		assert_eq!(view_extent(spread, None, frustum, lights), None);
		assert_eq!(view_extent(spread, visible, frustum, lights), Some(extent));
	}

	/// A shadowed light at the centre of the voxel (0..4, 8..12, 0..4) with one part round it (fixtures/lighting-style.luau
	/// "visibility" in a Roblox client): a block in the next voxel along -X takes the light off the voxels behind it, one
	/// along +X (with the light's voxel the light's source) nothing; a voxel stays as open as the parts covering less than
	/// half its cross-section leave it, a thin plate across it closes it, Transparency lets its share through.
	#[test]
	fn a_shadowed_lights_voxels_keep_what_the_parts_let_past() {
		use crate::scene::build::{ModelBuilder, PartSpec};
		let light = Vec3::new(2.0, 10.0, 2.0);
		// what the voxel at `at` keeps with one part of `size` centred at `centre`
		let kept = |centre: Vec3, size: Vec3, transparency: f32, at: IVec3| -> f32 {
			let mut model = ModelBuilder::new("Visibility");
			model.part(&PartSpec { cframe: glam::Affine3A::from_translation(centre), size, transparency, ..Default::default() });
			let scene = crate::scene::extract::extract(&model.into_document());
			let seen = visibility(&LocalFillers::new(&scene), std::iter::once(Some((light, 16.0)))).expect("one light");
			let [x, y, z, first, nx, _, nz, _] = seen.table[0];
			let p = at - IVec3::new(x, y, z);
			seen.bytes[first as usize + (p.x + nx * (p.z + nz * p.y)) as usize] as f32 / 255.0
		};
		let block = Vec3::splat(4.0);
		// the block level with the light along -X darkens the voxels behind it, along +X none
		assert!(kept(Vec3::new(-2.0, 10.0, 2.0), block, 0.0, IVec3::new(-2, 2, 0)) < 0.05);
		assert!(kept(Vec3::new(6.0, 10.0, 2.0), block, 0.0, IVec3::new(3, 2, 0)) > 0.99);
		// under it: the voxel below the block dark, one beside it lit in part
		let under = |at| kept(Vec3::new(2.0, 6.0, 2.0), block, 0.0, at);
		assert!(under(IVec3::new(0, 0, 0)) < 0.05);
		let beside = under(IVec3::new(-1, 0, 0));
		assert!(beside > 0.2 && beside < 0.8, "{beside}");
		// a plate 0.4 thick across the voxel closes it; a 1-stud cube leaves it open; Transparency 0.5 half of it
		assert!(kept(Vec3::new(2.0, 6.0, 2.0), Vec3::new(4.0, 0.4, 4.0), 0.0, IVec3::new(0, 0, 0)) < 0.05);
		assert!(kept(Vec3::new(2.0, 6.0, 2.0), Vec3::ONE, 0.0, IVec3::new(0, 0, 0)) > 0.99);
		let half = kept(Vec3::new(2.0, 6.0, 2.0), block, 0.5, IVec3::new(0, 0, 0));
		assert!((half - 0.5).abs() < 0.01, "{half}");
	}

	#[test]
	fn too_large_a_box_reads_the_lights() {
		assert_eq!(Extent::of((Vec3::splat(-2000.0), Vec3::splat(2000.0)), [(Vec3::ZERO, 5000.0)].into_iter()), None);
	}

	/// Outward band-ordered [`propagate`] must match the sorted-order reference byte-for-byte over varied box
	/// sizes, source placements (interior, corners, faces) and transmission edge cases.
	#[test]
	fn propagate_outward_matches_sorted_reference_exact() {
		fn reference_propagate(through: &[f32], first: IVec3, [nx, ny, nz]: [usize; 3], source: IVec3) -> Vec<u8> {
			let index = |p: IVec3| (p.x - first.x) as usize + nx * ((p.z - first.z) as usize + nz * (p.y - first.y) as usize);
			let middle = source.as_vec3() + 0.5;
			let outside = |p: IVec3| (source - p).max(IVec3::ZERO) + (p - source - 1).max(IVec3::ZERO);
			let mut order: Vec<(u32, u32)> = Vec::with_capacity(nx * ny * nz);
			for y in 0..ny {
				for z in 0..nz {
					for x in 0..nx {
						let p = first + IVec3::new(x as i32, y as i32, z as i32);
						let o = outside(p);
						order.push(((o.x + o.y + o.z) as u32, index(p) as u32));
					}
				}
			}
			order.sort_unstable();
			let mut seen = vec![1.0f32; nx * ny * nz];
			for &(steps, voxel) in &order {
				if steps == 0 {
					continue;
				}
				let voxel = voxel as usize;
				let p = first + IVec3::new((voxel % nx) as i32, (voxel / (nx * nz)) as i32, ((voxel / nx) % nz) as i32);
				let step = IVec3::select(p.cmpgt(source + 1), IVec3::splat(-1), IVec3::select(p.cmplt(source), IVec3::ONE, IVec3::ZERO));
				let (mut sum, mut total) = (0.0f32, 0.0f32);
				for axis in 0..3 {
					if step[axis] != 0 {
						let weight = (p[axis] as f32 - middle[axis]).abs();
						let mut nearer = p;
						nearer[axis] += step[axis];
						sum += weight * seen[index(nearer)];
						total += weight;
					}
				}
				seen[voxel] = through[voxel] * sum / total;
			}
			seen.iter().map(|value| (value.clamp(0.0, 1.0) * 255.0).round() as u8).collect()
		}

		let mut seed = 0x517c_c1b7u32;
		let mut rand = || {
			seed ^= seed << 13;
			seed ^= seed >> 17;
			seed ^= seed << 5;
			seed as f32 / u32::MAX as f32
		};
		for &(first, dims, source) in &[
			(IVec3::new(-6, -4, -5), [13, 11, 12], IVec3::new(0, 1, -1)),
			(IVec3::new(100, -50, 200), [8, 6, 9], IVec3::new(100, -50, 200)),
			(IVec3::new(10, 20, 30), [7, 5, 6], IVec3::new(15, 23, 34)),
			(IVec3::new(0, 0, 0), [2, 2, 2], IVec3::new(0, 0, 0)),
			(IVec3::new(-3, -3, -3), [1, 1, 1], IVec3::new(-3, -3, -3)),
			(IVec3::new(-2, -2, -2), [5, 5, 5], IVec3::new(-3, -2, 2)),
		] {
			let count = dims[0] * dims[1] * dims[2];
			let through: Vec<f32> = (0..count)
				.map(|i| match i % 7 {
					0 => 1.0,
					1 => 0.0,
					2 => f32::MIN_POSITIVE,
					_ => rand(),
				})
				.collect();
			let fast = propagate(&through, first, dims, source);
			let expected = reference_propagate(&through, first, dims, source);
			assert_eq!(fast, expected, "first={first} dims={dims:?} source={source}");
		}
	}
}
