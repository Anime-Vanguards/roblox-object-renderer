//! The pre-2022 materials' detail normal maps ([`materials::DETAIL_MAPS`]) as one array texture, a layer each, that
//! mesh.wgsl reads over a part's own relief (notes/materials.md "Detail normal maps").
//!
//! Every layer is 512 x 512 RGBA8 with the normal's x in red and y in green. Plastic's file keeps its own levels: their
//! relief holds to level 3 and fades from level 4, which is how the grain leaves with distance. The packs' maps get
//! averaged and renormalised levels, as their transcodes' ([`texels::normal_mips`]).

use super::{materials, texels, Renderer};
use anyhow::{Context, Result, anyhow, bail};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A layer's side in texels.
const SIDE: u32 = 512;
/// The levels of a 512 x 512 chain.
const LEVELS: u32 = 10;
/// How long an array with a layer that did not load stands before it is made again.
const RETRY: Duration = Duration::from_secs(30);

pub(super) struct DetailMaps {
	texture: wgpu::Texture,
	pub view: wgpu::TextureView,
}

pub(super) struct DetailCache {
	maps: Arc<DetailMaps>,
	loaded: [bool; materials::DETAIL_MAPS.len()],
	errors: [Option<String>; materials::DETAIL_MAPS.len()],
	/// Why a layer did not load (drawn flat)
	missing: Vec<String>,
	made: Instant,
	uploads: u64,
}

impl Renderer {
	/// The detail maps, made the first time a scene draws a material that has one (and missing layers
	/// retried past [`RETRY`] in place without recreating or re-uploading already-loaded layers). Each
	/// missing layer adds why to `missing`.
	pub(super) fn detail_maps(&self, missing: &mut Vec<String>) -> Arc<DetailMaps> {
		let mut held = self.detail_maps.lock();
		let cache = match held.as_mut() {
			Some(cache) if cache.missing.is_empty() || cache.made.elapsed() < RETRY => cache,
			Some(cache) => {
				self.retry_detail_maps(cache);
				cache
			}
			None => held.insert(self.make_detail_maps()),
		};
		missing.extend(cache.missing.iter().cloned());
		cache.maps.clone()
	}

	fn upload_detail_layer(&self, texture: &wgpu::Texture, layer: usize, levels: &[Vec<u8>]) -> u64 {
		let mut bytes = 0u64;
		for (level, data) in levels.iter().enumerate() {
			let side = SIDE >> level;
			self.gpu.queue.write_texture(
				wgpu::TexelCopyTextureInfo { texture, mip_level: level as u32, origin: wgpu::Origin3d { x: 0, y: 0, z: layer as u32 }, aspect: wgpu::TextureAspect::All },
				data,
				wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(side * 4), rows_per_image: Some(side) },
				wgpu::Extent3d { width: side, height: side, depth_or_array_layers: 1 },
			);
			bytes += data.len() as u64;
		}
		bytes
	}

	fn make_detail_maps(&self) -> DetailCache {
		let device = &self.gpu.device;
		let texture = device.create_texture(&wgpu::TextureDescriptor {
			label: Some("detail normal maps"),
			size: wgpu::Extent3d { width: SIDE, height: SIDE, depth_or_array_layers: materials::DETAIL_MAPS.len() as u32 },
			mip_level_count: LEVELS,
			sample_count: 1,
			dimension: wgpu::TextureDimension::D2,
			format: wgpu::TextureFormat::Rgba8Unorm,
			usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
			view_formats: &[],
		});
		let mut bytes = 0u64;
		let mut flat: Option<Vec<Vec<u8>>> = None;
		let mut loaded = [false; materials::DETAIL_MAPS.len()];
		let mut errors: [Option<String>; materials::DETAIL_MAPS.len()] = std::array::from_fn(|_| None);
		for (layer, uri) in materials::DETAIL_MAPS.iter().enumerate() {
			match self.detail_levels(uri) {
				Ok(levels) => {
					bytes += self.upload_detail_layer(&texture, layer, &levels);
					loaded[layer] = true;
				}
				Err(error) => {
					errors[layer] = Some(format!("detail normal map {uri}: {error:#}"));
					let levels = flat.get_or_insert_with(flat_levels);
					bytes += self.upload_detail_layer(&texture, layer, levels);
				}
			}
		}
		self.gpu.uploaded(bytes);
		let view = texture.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() });
		let missing = errors.iter().flatten().cloned().collect();
		DetailCache { maps: Arc::new(DetailMaps { texture, view }), loaded, errors, missing, made: Instant::now(), uploads: bytes }
	}

	/// Retries only layers that have not loaded yet, uploading into the existing array texture so loaded
	/// layers are never re-decoded or re-uploaded and still-missing layers keep their flat texels.
	fn retry_detail_maps(&self, cache: &mut DetailCache) {
		let mut bytes = 0u64;
		for (layer, uri) in materials::DETAIL_MAPS.iter().enumerate() {
			if cache.loaded[layer] {
				continue;
			}
			match self.detail_levels(uri) {
				Ok(levels) => {
					bytes += self.upload_detail_layer(&cache.maps.texture, layer, &levels);
					cache.loaded[layer] = true;
					cache.errors[layer] = None;
				}
				Err(error) => {
					cache.errors[layer] = Some(format!("detail normal map {uri}: {error:#}"));
				}
			}
		}
		if bytes > 0 {
			self.gpu.uploaded(bytes);
			cache.uploads += bytes;
		}
		cache.missing = cache.errors.iter().flatten().cloned().collect();
		cache.made = Instant::now();
	}

	/// One layer's levels, RGBA8 with x in red and y in green: an image file as it is (its own levels), a pack's normal
	/// map with renormalised levels.
	fn detail_levels(&self, uri: &str) -> Result<Vec<Vec<u8>>> {
		let map = if uri.starts_with("rbxassetid://") { self.texture_pack(uri)?.normal.clone().with_context(|| format!("{uri}: the pack has no normal map"))? } else { uri.to_string() };
		let fetched = self.assets.fetch(&map).map_err(|error| anyhow!("{error}"))?;
		let mut image = r_object_image::to_rgba8(&r_object_image::decode(&fetched.bytes).map_err(|error| anyhow!("{map}: {error}"))?);
		if image.width != SIDE || image.height != SIDE {
			bail!("{map}: {} x {}, not {SIDE} x {SIDE}", image.width, image.height);
		}
		if image.dxt5nm {
			// x from the alpha channel
			for level in &mut image.levels {
				for texel in level.chunks_exact_mut(4) {
					texel[0] = texel[3];
				}
			}
		}
		if image.levels.len() == 1 {
			texels::normal_mips(&mut image);
		}
		if image.levels.len() < LEVELS as usize {
			bail!("{map}: {} levels", image.levels.len());
		}
		image.levels.truncate(LEVELS as usize);
		Ok(image.levels)
	}
}

/// A flat layer's levels: (128, 128, 255).
fn flat_levels() -> Vec<Vec<u8>> {
	(0..LEVELS).map(|level| [128, 128, 255, 255].repeat(((SIDE >> level) * (SIDE >> level)) as usize)).collect()
}

#[cfg(test)]
mod tests {
	use super::super::*;
	use crate::scene::build::{ModelBuilder, PartSpec};

	/// An uncompressed DDS file, 512 texels a side, one level: a normal map of two stripes leaning +x and -x.
	fn stripes() -> Vec<u8> {
		let mut bytes = b"DDS ".to_vec();
		let mut word = |value: u32| bytes.extend_from_slice(&value.to_le_bytes());
		[124, 0x100f, 512, 512, 2048, 0, 1].into_iter().for_each(&mut word);
		(0..11).for_each(|_| word(0));
		[32, 0x41, 0, 32, 0x00ff_0000, 0x0000_ff00, 0x0000_00ff, 0xff00_0000].into_iter().for_each(&mut word);
		[0x1000, 0, 0, 0, 0].into_iter().for_each(&mut word);
		for _ in 0..512 {
			for x in 0..512 {
				// B, G, R, A: x in red
				let red: u8 = if x < 256 { 200 } else { 56 };
				bytes.extend_from_slice(&[255, 128, red, 255]);
			}
		}
		bytes
	}

	/// A white 40-stud slab of `material` seen straight down from 3 studs under a low sun from the east: its 320 x 180
	/// picture's red channel, averaged down each column.
	fn columns(renderer: &Renderer, material: u32, use_2022: bool) -> Vec<f32> {
		let mut model = ModelBuilder::new("Slab");
		model.part(&PartSpec { name: "Slab".into(), size: Vec3::new(40.0, 1.0, 40.0), color: [255; 3], material, ..Default::default() });
		let mut scene = crate::scene::extract::extract(&model.into_document());
		scene.materials.use_2022 = use_2022;
		let environment = &mut scene.environment;
		(environment.ambient, environment.outdoor_ambient, environment.brightness) = (Vec3::ZERO, Vec3::ZERO, 2.0);
		(environment.environment_diffuse_scale, environment.environment_specular_scale) = (0.0, 0.0);
		(environment.clock_time, environment.geographic_latitude, environment.global_shadows) = (8.0, 0.0, false);
		let request = ViewRequest {
			width: 320,
			height: 180,
			camera: CameraSpec::LookAt { eye: [0.0, 3.5, -0.003], target: [0.0, 0.5, 0.0], fov: 70.0 },
			background: Background::Color([0.0; 3]),
			bloom: false,
			..Default::default()
		};
		let (images, _) = renderer.render(&scene, std::slice::from_ref(&request)).unwrap();
		(0..320).map(|x| (0..180).map(|y| images[0].rgba[(y * 320 + x) * 4] as f32).sum::<f32>() / 180.0).collect()
	}

	/// The column profile less its 9-column mean: the relief without the light's slow change across the view.
	fn relief(columns: &[f32]) -> Vec<f32> {
		(4..columns.len() - 4).map(|x| columns[x] - columns[x - 4..=x + 4].iter().sum::<f32>() / 9.0).collect()
	}

	fn spread(relief: &[f32]) -> f32 {
		(relief.iter().map(|value| value * value).sum::<f32>() / relief.len() as f32).sqrt()
	}

	/// Pre-2022 Plastic shows the install's detail normal map (here two stripes a tile) every 1 / 1.3 studs, at its
	/// strength; SmoothPlastic and 2022 Plastic show none (render::materials::DETAIL_PRE2022).
	#[test]
	fn pre_2022_plastic_shows_its_detail_normal_map() {
		let state = std::env::temp_dir().join(format!("r-object-detail-maps-{}", std::process::id()));
		let content = state.join("content");
		std::fs::create_dir_all(content.join("textures").join("plastic")).unwrap();
		std::fs::write(content.join("textures").join("plastic").join("normaldetail.dds"), stripes()).unwrap();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, studio_content: Some(content), ..r_object_assets::AssetConfig::new(&state) });
		let renderer = Renderer::new(crate::render::test_gpu(), assets).expect("a renderer");
		let plastic = relief(&columns(&renderer, materials::PLASTIC, false));
		let smooth = relief(&columns(&renderer, 272, false));
		let plastic_2022 = relief(&columns(&renderer, materials::PLASTIC, true));
		let _ = std::fs::remove_dir_all(&state);
		assert!(spread(&plastic) > 3.0, "pre-2022 Plastic: {}", spread(&plastic));
		assert!(spread(&smooth) < 0.5 && spread(&plastic_2022) < 0.5, "SmoothPlastic {}, 2022 Plastic {}", spread(&smooth), spread(&plastic_2022));
		// the stripes repeat every tile: 1 / 1.3 studs, 180 / (2 x 3 x tan 35°) = 42.84 pixels a stud
		let at = |lag: usize| plastic.iter().zip(&plastic[lag..]).map(|(x, y)| x * y).sum::<f32>() / (plastic.len() - lag) as f32;
		let period = (20..50).max_by(|a, b| at(*a).total_cmp(&at(*b))).unwrap();
		assert!((period as f32 - 42.84 / 1.3).abs() <= 1.0, "period {period} px");
	}

	/// Retrying detail normal maps past [`RETRY`] offline keeps the existing array texture, does not
	/// re-fetch, re-decode, or re-upload already-loaded layers, uploads zero bytes when missing layers
	/// remain unavailable, and still reports the missing layers.
	#[test]
	fn retry_only_reloads_missing_detail_layers() {
		let state = std::env::temp_dir().join(format!("r-object-detail-retry-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&state);
		let content = state.join("content");
		let plastic_dds = content.join("textures").join("plastic").join("normaldetail.dds");
		std::fs::create_dir_all(plastic_dds.parent().unwrap()).unwrap();
		std::fs::write(&plastic_dds, stripes()).unwrap();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, studio_content: Some(content), ..r_object_assets::AssetConfig::new(&state) });
		let renderer = Renderer::new(crate::render::test_gpu(), assets).expect("a renderer");

		let mut missing1 = Vec::new();
		let maps1 = renderer.detail_maps(&mut missing1);
		assert_eq!(missing1.len(), materials::DETAIL_MAPS.len() - 1);
		let (loaded_before, uploads_before) = {
			let mut guard = renderer.detail_maps.lock();
			let cache = guard.as_mut().unwrap();
			assert!(cache.loaded[0] && cache.loaded[1..].iter().all(|&ok| !ok));
			// Force the next call past RETRY and remove Plastic's DDS to prove layer 0 is never re-read
			cache.made -= super::RETRY + std::time::Duration::from_secs(1);
			(cache.loaded, cache.uploads)
		};
		std::fs::remove_file(&plastic_dds).unwrap();

		let mut missing2 = Vec::new();
		let maps2 = renderer.detail_maps(&mut missing2);
		assert!(Arc::ptr_eq(&maps1, &maps2), "retry must reuse the existing array texture");
		assert_eq!(missing2, missing1, "retry must keep reporting still-missing layers");
		{
			let guard = renderer.detail_maps.lock();
			let cache = guard.as_ref().unwrap();
			assert_eq!(cache.loaded, loaded_before);
			assert_eq!(cache.uploads, uploads_before, "still-missing offline retry must upload 0 bytes");
		}
		// Layer 0 stays intact on the GPU after retry
		let plastic = relief(&columns(&renderer, materials::PLASTIC, false));
		assert!(spread(&plastic) > 3.0, "pre-2022 Plastic after retry: {}", spread(&plastic));
		let _ = std::fs::remove_dir_all(&state);
	}
}
