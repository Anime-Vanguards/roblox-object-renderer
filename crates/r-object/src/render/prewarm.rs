//! Zero-VRAM CPU pre-warming for fast GPU wake from a standby process.
//!
//! [`CpuPrewarm::build`] runs purely on the CPU without creating a `wgpu::Device` or touching VRAM:
//! it pre-decodes remote meshes (and their decal faces, hollow spheres, shadow clusters, and LOD0
//! vertex counts), parses remote `TexturePack` XMLs, opens persisted `.tex` files and warms their
//! OS page-cache pages, computes the CPU [`lightgrid::GridState`], builds the CPU environment
//! cubemaps + specular prefilter chain + skybox mips, and prepares the BRDF LUT / Wang index.
//!
//! Kill switch: `R_OBJECT_CPU_PREWARM=0` disables pre-warming and restores the cold path byte-for-byte.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use glam::Vec3;
use parking_lot::Mutex;
use rayon::prelude::*;

use crate::scene::{Geometry, Scene};

use super::environment::{self, CubeImage};
use super::geometry::{self, CpuMesh};
use super::lightgrid;
use super::materials;
use super::resources::{DecalFaces, GpuTexture, TextureUse};
use super::texture_files;
use super::texture_pack::{self, TexturePack};
use super::texels;
use super::transcode;
use super::{HEAD_MESH, SKY_CUBE_TEXELS, SKY_LIGHT_TEXELS, ViewRequest, WANG_INDEX};

/// Cap on pre-opened `.tex` file handles retained in a standby [`CpuPrewarm`].
const MAX_PREWARMED_TEXTURES: usize = 1024;

/// Whether zero-VRAM CPU pre-warming is enabled (`R_OBJECT_CPU_PREWARM=0` disables).
pub fn enabled() -> bool {
	std::env::var("R_OBJECT_CPU_PREWARM").as_deref() != Ok("0")
}

/// Summary of what [`CpuPrewarm::build`] prepared without creating a GPU device.
#[derive(Clone, Copy, Debug, Default)]
pub struct CpuPrewarmStats {
	pub meshes: usize,
	pub packs: usize,
	pub textures: usize,
	pub has_light_grid: bool,
	pub has_environment: bool,
	pub build_ms: f64,
}

pub(super) struct PrewarmedMesh {
	pub cpu: CpuMesh,
	pub hollow: (Vec3, f32),
	pub shadow_clusters: Arc<[(Vec3, Vec3)]>,
	pub decal_faces: Option<Arc<DecalFaces>>,
	pub vertex_alpha: bool,
	pub lod0_distinct: u32,
}

pub(super) enum PrewarmedSkyImages {
	Blocks {
		blocks: Vec<Vec<Vec<u8>>>,
		size: u32,
	},
	Rgba {
		levels: Vec<Vec<Vec<u8>>>,
		width: u32,
		height: u32,
	},
}

pub(super) struct PrewarmedEnvironment {
	pub sky_size: u32,
	pub sky_halves: Vec<u16>,
	pub specular_size: u32,
	pub specular_levels: Vec<super::SpecularLevel>,
	pub faded: Option<super::SpecularChain>,
	pub images: Option<PrewarmedSkyImages>,
	pub rotation: glam::Mat3,
	pub tint: Option<(Vec3, Vec3)>,
	pub atmosphere: Option<environment::AtmosphereParams>,
	pub sh: [Vec3; 9],
	pub cube: [Vec3; 6],
	pub haze: Option<[Vec3; 6]>,
}

/// CPU-only resources prepared ahead of [`super::gpu::Gpu`] creation and consumed on wake by
/// [`super::Renderer::new_with_prewarm`]. Holds zero `wgpu` objects and zero VRAM.
pub struct CpuPrewarm {
	pub(super) supports_bc: bool,
	pub(super) brdf_lut: Option<(u32, Vec<u16>)>,
	pub(super) wang_index: Option<r_object_image::Image>,
	pub(super) packs: Mutex<HashMap<String, TexturePack>>,
	pub(super) textures: Mutex<HashMap<(String, TextureUse), GpuTexture>>,
	pub(super) meshes: Mutex<HashMap<String, PrewarmedMesh>>,
	pub(super) light_grid: Mutex<Option<(Vec<u8>, lightgrid::GridState)>>,
	pub(super) environment: Mutex<Option<(String, PrewarmedEnvironment)>>,
	pub(super) stats: CpuPrewarmStats,
}

impl CpuPrewarm {
	/// An empty prewarm container (zero work, zero entries).
	pub fn empty() -> Self {
		Self {
			supports_bc: false,
			brdf_lut: None,
			wang_index: None,
			packs: Mutex::new(HashMap::new()),
			textures: Mutex::new(HashMap::new()),
			meshes: Mutex::new(HashMap::new()),
			light_grid: Mutex::new(None),
			environment: Mutex::new(None),
			stats: CpuPrewarmStats::default(),
		}
	}

	/// Summary counts and timing for this prewarm payload.
	pub fn stats(&self) -> CpuPrewarmStats {
		self.stats
	}

	/// Pre-computes CPU-only assets for `scene` and `views` without creating a `wgpu::Device`.
	///
	/// Local files are skipped so file-stamp invalidation stays strictly on the live render path.
	pub fn build(scene: &Scene, views: &[ViewRequest], assets: &r_object_assets::Assets, supports_bc: bool) -> Self {
		if !enabled() {
			return Self::empty();
		}
		let start = Instant::now();
		let config = assets.config();

		// 1. BRDF LUT + Wang index (used in Renderer::new)
		let brdf_lut = assets
			.fetch("rbxasset://textures/brdfLUT.dds")
			.ok()
			.and_then(|fetched| environment::studio_brdf_lut(&fetched.bytes))
			.or_else(|| {
				let size = 128;
				Some((size, environment::brdf_lut(size).iter().flat_map(|[a, b]| [super::half(*a), super::half(*b)]).collect()))
			});
		let wang_index = assets
			.fetch(WANG_INDEX)
			.ok()
			.and_then(|fetched| r_object_image::decode(&fetched.bytes).ok())
			.map(|image| r_object_image::to_rgba8(&image));

		// 2. Collect unique remote mesh / union descriptors.
		let mut mesh_uris: HashSet<String> = HashSet::new();
		let mut union_uris: HashSet<String> = HashSet::new();
		let mut union_data: HashMap<String, Arc<Vec<u8>>> = HashMap::new();
		for part in &scene.parts {
			match &part.geometry {
				Geometry::MeshPart { mesh, .. } => {
					let source = mesh.rsplit_once("#lod=").map_or(mesh.as_str(), |(s, _)| s);
					if !mesh.is_empty() && !super::names_local_file(source) {
						mesh_uris.insert(mesh.clone());
					}
				}
				Geometry::Special { mesh_type: crate::scene::extract::mesh_type::FILE_MESH, mesh: Some(uri), .. } => {
					let source = uri.rsplit_once("#lod=").map_or(uri.as_str(), |(s, _)| s);
					if !uri.is_empty() && !super::names_local_file(source) {
						mesh_uris.insert(uri.clone());
					}
				}
				Geometry::Special { mesh_type: crate::scene::extract::mesh_type::HEAD, .. } => {
					mesh_uris.insert(HEAD_MESH.to_string());
				}
				Geometry::Union { asset, mesh_data, .. } => {
					if let Some(data) = mesh_data {
						let key = format!("union-data:{:016x}", super::fnv1a(data));
						union_data.entry(key).or_insert_with(|| data.clone());
					} else if let Some(uri) = asset
						&& !uri.is_empty()
						&& !super::names_local_file(uri)
					{
						union_uris.insert(uri.clone());
					}
				}
				_ => {}
			}
		}

		// 3. Collect unique remote TexturePack URIs.
		let mut pack_uris: HashSet<String> = HashSet::new();
		for part in &scene.parts {
			if let Some(sa) = &part.surface_appearance
				&& let Some(pack) = &sa.texture_pack
				&& !super::names_local_file(pack)
			{
				pack_uris.insert(pack.clone());
			}
			if let Some(variant) = scene.materials.variant(part.material, &part.material_variant)
				&& let Some(pack) = &variant.texture_pack
				&& !super::names_local_file(pack)
			{
				pack_uris.insert(pack.clone());
			} else if let Some(textures) = materials::built_in_textures(part.material, scene.materials.use_2022) {
				pack_uris.insert(format!("rbxassetid://{}", textures.pack));
			}
		}

		// 4. Decode meshes + unions, parse TexturePacks, build light grid, and build CPU environment.
		let mesh_list: Vec<String> = mesh_uris.into_iter().collect();
		let union_uri_list: Vec<String> = union_uris.into_iter().collect();
		let union_data_list: Vec<(String, Arc<Vec<u8>>)> = union_data.into_iter().collect();
		let pack_list: Vec<String> = pack_uris.into_iter().collect();

		let decoded_meshes: HashMap<String, PrewarmedMesh> = mesh_list
			.par_iter()
			.filter_map(|uri| decode_remote_mesh(assets, uri))
			.chain(union_uri_list.par_iter().filter_map(|uri| decode_remote_union(assets, uri)))
			.chain(union_data_list.par_iter().filter_map(|(key, data)| decode_inline_union(key, data)))
			.collect();

		let parsed_packs: HashMap<String, TexturePack> = pack_list
			.par_iter()
			.filter_map(|uri| {
				let fetched = assets.fetch(uri).ok()?;
				let pack = texture_pack::parse(&fetched.bytes).ok()?;
				Some((super::content_key(uri), pack))
			})
			.collect();

		// 5. Collect unique remote (cache_key, TextureUse) pairs and pre-open + OS-cache their `.tex` files.
		let mut tex_keys: HashSet<(String, TextureUse)> = HashSet::new();
		let push_tex = |set: &mut HashSet<(String, TextureUse)>, uri: String, usage: TextureUse| {
			if !uri.is_empty() && !super::names_local_file(&uri) && texture_files::cacheable(&uri) {
				set.insert((uri, usage));
			}
		};
		for (pack_key, pack_xml) in &parsed_packs {
			if transcode::enabled() {
				push_tex(&mut tex_keys, transcode::layer_key(r_object_assets::Transcode::PackColor, pack_key), TextureUse::Color);
				push_tex(&mut tex_keys, transcode::layer_key(r_object_assets::Transcode::PackNormal, pack_key), TextureUse::Normal);
				push_tex(&mut tex_keys, transcode::layer_key(r_object_assets::Transcode::PackMetalnessRoughness, pack_key), TextureUse::Scalar);
			}
			let [c, n, m, r, e] = super::pack_maps(pack_xml);
			for (opt, usage) in [(c, TextureUse::Color), (n, TextureUse::Normal), (m, TextureUse::Scalar), (r, TextureUse::Scalar), (e, TextureUse::Color)] {
				if let Some(uri) = opt {
					push_tex(&mut tex_keys, transcode::image_key(&uri), usage);
				}
			}
		}
		for part in &scene.parts {
			if let Some(sa) = &part.surface_appearance {
				for (opt, usage) in [
					(&sa.color_map, TextureUse::Color),
					(&sa.normal_map, TextureUse::Normal),
					(&sa.metalness_map, TextureUse::Scalar),
					(&sa.roughness_map, TextureUse::Scalar),
				] {
					if let Some(uri) = opt {
						push_tex(&mut tex_keys, transcode::image_key(uri), usage);
					}
				}
				if let Some(mask) = &sa.emissive_mask {
					push_tex(&mut tex_keys, texels::mask_key(mask), TextureUse::Color);
				}
			}
			if let Some(tex) = &part.texture {
				push_tex(&mut tex_keys, transcode::image_key(tex), TextureUse::Color);
			}
			for decal in &part.decals {
				push_tex(&mut tex_keys, transcode::image_key(&decal.texture), TextureUse::Color);
			}
			if let Some(variant) = scene.materials.variant(part.material, &part.material_variant) {
				if let Some(uri) = &variant.color_map {
					push_tex(&mut tex_keys, transcode::colour_map_key(uri), TextureUse::Color);
				}
				for (opt, usage) in [
					(&variant.normal_map, TextureUse::Normal),
					(&variant.metalness_map, TextureUse::Scalar),
					(&variant.roughness_map, TextureUse::Scalar),
					(&variant.emissive_mask, TextureUse::Color),
				] {
					if let Some(uri) = opt {
						push_tex(&mut tex_keys, transcode::map_key(uri), usage);
					}
				}
			}
		}
		for emitter in &scene.particles {
			if let Some(uri) = transcode::emitter_key(emitter) {
				push_tex(&mut tex_keys, uri, TextureUse::Color);
			}
			let (detail, warp) = emitter.layer_textures();
			if let Some(uri) = detail {
				push_tex(&mut tex_keys, transcode::image_key(uri), TextureUse::Color);
			}
			if let Some(uri) = warp {
				push_tex(&mut tex_keys, transcode::image_key(uri), TextureUse::Data);
			}
		}
		for beam in &scene.beams {
			if let Some(uri) = &beam.texture {
				push_tex(&mut tex_keys, transcode::image_key(uri), TextureUse::Color);
			}
		}
		for trail in &scene.trails {
			if let Some(uri) = &trail.texture {
				push_tex(&mut tex_keys, transcode::image_key(uri), TextureUse::Color);
			}
		}

		let mut tex_list: Vec<(String, TextureUse)> = tex_keys.into_iter().collect();
		tex_list.truncate(MAX_PREWARMED_TEXTURES);
		let opened_textures: HashMap<(String, TextureUse), GpuTexture> = tex_list
			.par_iter()
			.filter_map(|(uri, usage)| {
				let tex = texture_files::open_prewarmed_remote(uri, *usage, supports_bc, config)?;
				Some(((super::content_key(uri), *usage), tex))
			})
			.collect();

		// 6. Warm PART_KEYS interning table for the boot scene.
		let _ = super::prepared::key(scene, 1.0, scene.environment.global_shadows && super::light_grid_enabled());

		// 7. Build CPU LightGrid state (skipped on wake when key matches).
		let light_grid = if scene.environment.global_shadows && super::light_grid_enabled() {
			let drawn: Vec<Option<(Vec3, Vec3)>> = scene
				.parts
				.iter()
				.map(|part| part_drawn_bounds(part, &decoded_meshes))
				.collect();
			let bounds = scene.framing_bounds_drawn(&drawn);
			let sun = super::grid_sun_for(scene, views, bounds);
			let key = lightgrid::key(scene, sun);
			lightgrid::build_from(scene, None, true, sun).map(|state| (key, state))
		} else {
			None
		};

		// 8. Build CPU Environment (sky decode + mip chain + atmosphere + specular prefilter).
		let prewarmed_env = build_prewarmed_environment(scene, assets, supports_bc);

		let stats = CpuPrewarmStats {
			meshes: decoded_meshes.len(),
			packs: parsed_packs.len(),
			textures: opened_textures.len(),
			has_light_grid: light_grid.is_some(),
			has_environment: prewarmed_env.is_some(),
			build_ms: start.elapsed().as_secs_f64() * 1000.0,
		};
		Self {
			supports_bc,
			brdf_lut,
			wang_index,
			packs: Mutex::new(parsed_packs),
			textures: Mutex::new(opened_textures),
			meshes: Mutex::new(decoded_meshes),
			light_grid: Mutex::new(light_grid),
			environment: Mutex::new(prewarmed_env),
			stats,
		}
	}

	pub(super) fn take_mesh(&self, key: &str) -> Option<PrewarmedMesh> {
		self.meshes.lock().remove(key)
	}

	pub(super) fn take_light_grid(&self, key: &[u8]) -> Option<lightgrid::GridState> {
		let mut guard = self.light_grid.lock();
		if guard.as_ref().is_some_and(|(k, _)| k.as_slice() == key) {
			guard.take().map(|(_, state)| state)
		} else {
			None
		}
	}

	pub(super) fn take_environment(&self, key: &str) -> Option<PrewarmedEnvironment> {
		let mut guard = self.environment.lock();
		if guard.as_ref().is_some_and(|(k, _)| k == key) {
			guard.take().map(|(_, env)| env)
		} else {
			None
		}
	}
}

fn finish_cpu_mesh(cpu: CpuMesh, compute_lod0_pos: bool) -> PrewarmedMesh {
	let hollow = cpu.hollow();
	let shadow_clusters = cpu.shadow_clusters();
	let decal_faces = DecalFaces::of(&cpu);
	let vertex_alpha = cpu.vertices.iter().any(|vertex| vertex.color[3] < 255);
	let lod0_distinct = if compute_lod0_pos { super::lod0_distinct_positions(&cpu) } else { 0 };
	PrewarmedMesh { cpu, hollow, shadow_clusters, decal_faces, vertex_alpha, lod0_distinct }
}

fn decode_remote_mesh(assets: &r_object_assets::Assets, uri: &str) -> Option<(String, PrewarmedMesh)> {
	let (source, level) = match uri.rsplit_once("#lod=") {
		Some((source, level)) => (source, level.parse::<usize>().ok()?),
		None => (uri, 0),
	};
	let fetched = assets.fetch_mesh(source).ok()?;
	let mut mesh = r_object_mesh::decode_mesh(&fetched.bytes).ok()?;
	if level > 0 && !mesh.lods.is_empty() {
		mesh.lods = vec![mesh.lods[level.min(mesh.lods.len() - 1)].clone()];
	}
	let cpu = geometry::from_mesh(&mesh);
	let key = format!("mesh:{}", super::content_key(uri));
	Some((key, finish_cpu_mesh(cpu, true)))
}

fn decode_remote_union(assets: &r_object_assets::Assets, uri: &str) -> Option<(String, PrewarmedMesh)> {
	let fetched = assets.fetch(uri).ok()?;
	let mesh = r_object_mesh::decode_union(&fetched.bytes).ok()?;
	let cpu = geometry::from_mesh(&mesh);
	let key = format!("union:{}", super::content_key(uri));
	Some((key, finish_cpu_mesh(cpu, false)))
}

fn decode_inline_union(key: &str, data: &[u8]) -> Option<(String, PrewarmedMesh)> {
	let mesh = r_object_mesh::decode_union(data).ok()?;
	let cpu = geometry::from_mesh(&mesh);
	Some((key.to_string(), finish_cpu_mesh(cpu, false)))
}

fn part_drawn_bounds(part: &crate::scene::Part, meshes: &HashMap<String, PrewarmedMesh>) -> Option<(Vec3, Vec3)> {
	match &part.geometry {
		Geometry::MeshPart { mesh, initial_size, .. } => {
			let key = format!("mesh:{}", super::content_key(mesh));
			let pm = meshes.get(&key)?;
			let reference = Vec3::select(initial_size.cmpgt(Vec3::splat(super::MESH_FLAT_EXTENT)), *initial_size, Vec3::ONE);
			let local = glam::Affine3A::from_scale(part.size / reference);
			Some(super::transformed_bounds(&local, pm.cpu.bounds))
		}
		Geometry::Union { asset, mesh_data, initial_size, .. } => {
			let key = match (mesh_data, asset.as_deref()) {
				(Some(data), _) => format!("union-data:{:016x}", super::fnv1a(data)),
				(None, Some(uri)) => format!("union:{}", super::content_key(uri)),
				(None, None) => return None,
			};
			let pm = meshes.get(&key)?;
			let (min, max) = pm.cpu.bounds;
			let extent = (max - min).max(Vec3::splat(1e-6));
			let reference = if initial_size.min_element() > 1e-6 { *initial_size } else { extent };
			let center = (min + max) * 0.5;
			let local = glam::Affine3A::from_scale(part.size / reference) * glam::Affine3A::from_translation(-center);
			Some(super::transformed_bounds(&local, pm.cpu.bounds))
		}
		_ => None,
	}
}

fn build_prewarmed_environment(scene: &Scene, assets: &r_object_assets::Assets, supports_bc: bool) -> Option<(String, PrewarmedEnvironment)> {
	let sky = scene.environment.sky.clone().unwrap_or_default();
	if sky.skybox.iter().any(|uri| super::names_local_file(uri)) {
		return None;
	}
	let snaps: [Option<(std::path::PathBuf, r_object_assets::FileSnapshot)>; 6] = Default::default();
	let (_sky_key, key, tint, atmosphere, glare_light, glare_tint) = super::environment_cache_key(scene, &snaps);
	let lighting = &scene.environment;
	let built = super::inner_pool().install(|| -> Option<PrewarmedEnvironment> {
		let faces_res: Vec<anyhow::Result<super::SkyFaceImages>> = sky.skybox.par_iter().map(|uri| super::decode_sky_face(assets, uri, None)).collect();
		if !faces_res.iter().all(Result::is_ok) {
			return None;
		}
		let mut cubes = Vec::with_capacity(6);
		let mut lights = Vec::with_capacity(6);
		let mut sizes = Vec::with_capacity(6);
		let mut blocks = Vec::with_capacity(6);
		for face in faces_res.into_iter().flatten() {
			cubes.push(face.radiance);
			lights.push(face.light);
			sizes.push((face.width, face.height));
			blocks.push(face.blocks);
		}
		let faces: [environment::SkyFace; 6] = cubes.try_into().ok()?;
		let lights: [environment::SkyFace; 6] = lights.try_into().ok()?;
		let size = sizes[0].0;
		let square = sizes.iter().all(|(w, h)| *w == size && *h == size);
		let levels = blocks.first().and_then(|first| first.as_ref()).map(Vec::len);
		let sky_images = if square && supports_bc && levels.is_some() && blocks.iter().all(|face| face.as_ref().map(Vec::len) == levels) {
			let blocks: Vec<Vec<Vec<u8>>> = blocks.into_iter().flatten().collect();
			Some(PrewarmedSkyImages::Blocks { blocks, size })
		} else {
			let width = sizes.iter().map(|(w, _)| *w).max().unwrap_or(1);
			let height = sizes.iter().map(|(_, h)| *h).max().unwrap_or(1);
			let resampled: Vec<std::borrow::Cow<'_, [u8]>> = faces.iter().map(|face| super::stretched_texels(face, width, height)).collect();
			let texels: Vec<&[u8]> = resampled.iter().map(std::borrow::Cow::as_ref).collect();
			let (out_w, out_h, mips) = super::build_sky_rgba_mips(&texels, width, height);
			Some(PrewarmedSkyImages::Rgba { levels: mips, width: out_w, height: out_h })
		};
		let cube = environment::sky_cube(&faces, SKY_CUBE_TEXELS, sky.skybox_orientation);
		let light = environment::sky_cube(&lights, SKY_LIGHT_TEXELS, sky.skybox_orientation);
		let upright = (sky.skybox_orientation != Vec3::ZERO).then(|| (environment::sky_cube(&faces, SKY_CUBE_TEXELS, Vec3::ZERO), environment::sky_cube(&lights, SKY_LIGHT_TEXELS, Vec3::ZERO)));
		let light_faces = lights.iter().any(|face| face.width != SKY_LIGHT_TEXELS || face.height != SKY_LIGHT_TEXELS).then_some(lights);

		fn tinted(cube: &CubeImage, tint: Option<(Vec3, Vec3)>) -> std::borrow::Cow<'_, CubeImage> {
			match tint {
				Some(tint) => std::borrow::Cow::Owned(cube.tinted(tint)),
				None => std::borrow::Cow::Borrowed(cube),
			}
		}
		let light_ref = upright.as_ref().map_or(&light, |(_, light)| light);
		let ambient_cube = |tint: Option<(Vec3, Vec3)>| match (&light_faces, tint) {
			(Some(faces), tint) => environment::own_level_ambient(faces, tint),
			(None, Some(tint)) => light_ref.tinted_by_halves(tint).ambient_cube(),
			(None, None) => light_ref.ambient_cube(),
		};
		let ambient = ambient_cube(tint);
		let cube_tinted = tinted(&cube, tint);
		let cube_ref = cube_tinted.as_ref();
		let upright_tinted = upright.as_ref().map(|(u, _)| tinted(u, tint));
		let hazed = atmosphere.map(|atm| environment::AtmosphereSky::new(&atm, ambient, glare_light, lighting.brightness, glare_tint));
		let shown = hazed.as_ref().map(|h| environment::atmosphere_cube(cube_ref, h));
		let drawn = match (tint, atmosphere) {
			(Some(_), Some(atm)) => Some(environment::AtmosphereSky::new(&atm, ambient_cube(None), glare_light, lighting.brightness, glare_tint)),
			_ => None,
		};
		let drawn_cube = drawn.as_ref().zip(tint).map(|(d, t)| environment::atmosphere_cube(&cube.tinted_under_haze(t), d));
		let haze = hazed.as_ref().zip(drawn.as_ref()).map(|(h, d)| (h.light_over(d), *h));
		let drawn_params = drawn.as_ref().or(hazed.as_ref()).map(environment::AtmosphereSky::shader_params);
		let shown = match tint {
			Some(t) => Some(drawn_cube.as_ref().or(shown.as_ref()).unwrap_or(cube_ref).tinted(t)),
			None => shown,
		};
		let reflected = shown.as_ref().unwrap_or(cube_ref);
		let faded_cube = upright_tinted.as_ref().map(|u| match &hazed {
			Some(h) => environment::atmosphere_cube(u, h),
			None => u.as_ref().clone(),
		});
		let skybox = upright_tinted.as_deref().unwrap_or(cube_ref);
		let drawn_final = drawn_cube.as_ref().unwrap_or(if tint.is_some() { cube_ref } else { reflected });

		let sky_halves = super::cube_to_halves(drawn_final, None);
		let haze_sky = haze.as_ref().map(|(_, h)| h);
		let (specular_size, specular_levels) = super::build_specular_chain(reflected, haze_sky, 6);
		let faded = faded_cube.as_ref().map(|f| super::build_specular_chain(f, haze_sky, 6));
		let mut small = skybox.clone();
		while small.size > 32 {
			small = small.downsample();
		}
		Some(PrewarmedEnvironment {
			sky_size: drawn_final.size,
			sky_halves,
			specular_size,
			specular_levels,
			faded,
			images: sky_images,
			rotation: environment::sky_rotation(sky.skybox_orientation),
			tint,
			atmosphere: drawn_params,
			sh: small.sh9(),
			cube: ambient,
			haze: haze.map(|(h, _)| h),
		})
	});
	built.map(|env| (key, env))
}

#[cfg(test)]
mod tests {
	use glam::{Affine3A, Vec3};

	use super::*;
	use crate::render::camera::CameraSpec;
	use crate::render::gpu::{Gpu, GpuAdapter};
	use crate::render::{ClipKept, Renderer, ViewRequest};

	#[test]
	fn cpu_prewarm_produces_pixel_identical_render() {
		let state = std::env::temp_dir().join(format!("r-object-cpu-prewarm-test-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&state);
		std::fs::create_dir_all(&state).unwrap();
		let mut model = crate::scene::build::ModelBuilder::new("PrewarmScene");
		model.part(&crate::scene::build::PartSpec {
			name: "Floor".into(),
			cframe: Affine3A::from_translation(Vec3::new(0.0, -0.5, 0.0)),
			size: Vec3::new(40.0, 1.0, 40.0),
			color: [166, 173, 184],
			..Default::default()
		});
		model.part(&crate::scene::build::PartSpec {
			name: "Pillar".into(),
			cframe: Affine3A::from_translation(Vec3::new(-3.0, 3.0, 2.0)),
			size: Vec3::new(2.0, 6.0, 2.0),
			color: [217, 89, 64],
			..Default::default()
		});
		model.part(&crate::scene::build::PartSpec {
			name: "Arch".into(),
			cframe: Affine3A::from_translation(Vec3::new(2.5, 2.0, 1.0)),
			size: Vec3::new(4.0, 4.0, 4.0),
			color: [64, 140, 217],
			..Default::default()
		});
		let mut scene = crate::scene::extract::extract(&model.into_document());
		scene.environment.global_shadows = true;
		let request = ViewRequest {
			width: 256,
			height: 144,
			camera: CameraSpec::LookAt { eye: [0.0, 6.0, -14.0], target: [0.0, 2.0, 1.0], fov: 70.0 },
			..Default::default()
		};
		let views = std::slice::from_ref(&request);
		let make_assets = || r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(&state) });
		let gpu = crate::render::test_gpu();

		let cold = Renderer::new(gpu.clone(), make_assets()).expect("cold renderer");
		let kept_cold = ClipKept::live();
		let (cold_images, _) = cold.render_kept(&scene, views, &kept_cold).expect("cold render");

		let prewarm = CpuPrewarm::build(&scene, views, &make_assets(), gpu.supports_bc());
		assert!(prewarm.stats().has_light_grid, "GlobalShadows scene must prewarm light grid");
		let warm = Renderer::new_with_prewarm(gpu.clone(), make_assets(), Some(prewarm)).expect("warm renderer");
		warm.prewarm_live_pipelines(request.msaa);
		let kept_warm = ClipKept::live();
		let (warm_images, _) = warm.render_kept(&scene, views, &kept_warm).expect("warm render");

		assert_eq!(cold_images[0].rgba, warm_images[0].rgba, "prewarmed + parallel-PSO render must match cold render pixel-for-pixel");
		drop((cold, warm));
		let _ = std::fs::remove_dir_all(&state);
	}

	#[test]
	fn adapter_read_pipeline_cache_and_on_adapter_with_cache() {
		let found = GpuAdapter::find().expect("adapter");
		let _supports_bc = found.supports_bc();
		let cached = Gpu::read_pipeline_cache(&found);
		let gpu = Gpu::on_adapter_with_cache(&found, cached.as_deref()).expect("device with preloaded cache");
		assert_eq!(gpu.supports_bc(), found.supports_bc());
	}
}
