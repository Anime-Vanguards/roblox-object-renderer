//! A window may draw a material before all its remote images have arrived. A normal render
//! of the same clip (including a screenshot) always resolves the complete material.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, mpsc};

use parking_lot::Mutex;

use super::resources::{GpuTexture, TextureUse};
use super::{ClipKept, PartMaterial, RenderStats, Renderer, Scene, ViewImage, ViewRequest, transcode};

const WORKERS: usize = 3;
const QUEUE_SIZE: usize = 128;
const HISTORY_LIMIT: usize = 4096;

pub(super) type FrameMaps<'a> = (&'a MapStream, &'a Mutex<Vec<Arc<GpuTexture>>>);

#[derive(Clone, Eq, PartialEq, Hash)]
enum Key {
	Image(String, TextureUse),
	Pack(String),
}

fn remote(uri: &str) -> bool {
	matches!(r_object_assets::ContentId::parse(uri), Ok(r_object_assets::ContentId::Asset { .. }))
}

#[derive(Default)]
struct Loads {
	pending: Mutex<HashSet<Key>>,
	images: Mutex<HashSet<String>>,
	changed: AtomicBool,
	#[cfg(test)]
	done: parking_lot::Condvar,
}

#[derive(Default)]
pub(super) struct MapStream {
	active: bool,
	loads: OnceLock<Arc<Loads>>,
	queue: OnceLock<mpsc::SyncSender<Key>>,
}

impl ClipKept {
	/// Remote image assets requested by this window, for a later cache warmup.
	/// Includes maps on parts which have since left the scene.
	pub fn streamed_images(&self) -> Vec<String> {
		let Some(loads) = self.maps.loads.get() else { return Vec::new() };
		let mut images: Vec<_> = loads.images.lock().iter().cloned().collect();
		images.sort_unstable();
		images
	}
}

impl Renderer {
	/// Draw one frame of an interactive window. A cold image map arrives on a later frame.
	/// Use `render_kept` for captures, playback and comparisons, even on this same clip.
	pub fn render_interactive(&self, scene: &Scene, views: &[ViewRequest], kept: &mut ClipKept) -> anyhow::Result<(Vec<ViewImage>, RenderStats)> {
		static ENABLED: OnceLock<bool> = OnceLock::new();
		kept.maps.active = scene.live
			&& scene.play
			&& kept.live_gpu
			&& !self.assets.config().offline
			&& !self.assets.is_offline_view()
			&& *ENABLED.get_or_init(|| std::env::var("R_OBJECT_STREAM_MAPS").as_deref() != Ok("0"));
		let result = self.render_kept(scene, views, kept);
		kept.maps.active = false;
		result
	}
}

impl MapStream {
	/// The next regular render must also revisit any incomplete parts, even if their loads
	/// are still in flight. Its normal cache lookup waits for the worker in that case.
	pub(super) fn refresh(&self) -> bool {
		self.loads.get().is_some_and(|loads| !self.active || loads.changed.swap(false, Ordering::AcqRel))
	}

	fn workers(renderer: &Renderer, loads: &Arc<Loads>) -> mpsc::SyncSender<Key> {
		let (send, receive) = mpsc::sync_channel::<Key>(QUEUE_SIZE);
		let receive = Arc::new(Mutex::new(receive));
		for _ in 0..WORKERS {
			let receive = receive.clone();
			let loads = Arc::downgrade(loads);
			let worker = renderer.with_assets(renderer.assets.clone());
			let _ = std::thread::Builder::new().name("r-object-map".into()).spawn(move || {
				loop {
					let Ok(key) = receive.lock().recv() else { break };
					let Some(loads) = loads.upgrade() else { break };
					// The normal texture cache owns both the result and the retry policy for failures.
					match &key {
						Key::Image(uri, usage) => {
							if let Some((r_object_assets::Transcode::Image, source)) = transcode::parse_layer_key(uri) {
								let mut images = loads.images.lock();
								if images.len() < HISTORY_LIMIT {
									images.insert(source.to_owned());
								}
							}
							let _ = worker.load_whole(uri, *usage);
						}
						Key::Pack(uri) => {
							let _ = worker.texture_pack(uri);
						}
					}
					let mut pending = loads.pending.lock();
					pending.remove(&key);
					loads.changed.store(true, Ordering::Release);
					#[cfg(test)]
					loads.done.notify_all();
				}
			});
		}
		send
	}

	/// Wait for the pack description before choosing which layers to stream. A failed layer
	/// takes the normal fallback path, including streaming the individual maps it selects.
	pub(super) fn pack_pending(&self, renderer: &Renderer, uri: &str, appearance: bool, held: &Mutex<Vec<Arc<GpuTexture>>>) -> bool {
		if !self.active || !remote(uri) {
			return false;
		}
		let pack = uri.to_owned();
		let layers = match renderer.packs.get(&pack) {
			None if !renderer.packs.failed(&pack) => return self.schedule(renderer, Key::Pack(pack)),
			_ if !transcode::enabled() => return false,
			Some(xml) if !appearance => xml.material_maps(uri),
			Some(xml) if xml.usage != 0 => return false,
			_ if appearance => transcode::appearance_maps(uri),
			_ => return false,
		};
		let mut waiting = false;
		for (key, usage) in layers.textures() {
			waiting |= self.pending(renderer, key, usage, held);
		}
		waiting
	}

	fn pending(&self, renderer: &Renderer, uri: &str, usage: TextureUse, held: &Mutex<Vec<Arc<GpuTexture>>>) -> bool {
		let source = uri.strip_prefix(super::texels::MASK_PREFIX).unwrap_or_else(|| transcode::key_source(uri));
		if !remote(source) {
			return false;
		}
		let key = (uri.to_string(), usage);
		if self.loads.get().is_some_and(|loads| loads.pending.lock().contains(&Key::Image(key.0.clone(), usage))) {
			return true;
		}
		if let Some(texture) = renderer.textures.get(&key) {
			held.lock().push(texture);
			return false;
		}
		!renderer.textures.failed(&key) && self.schedule(renderer, Key::Image(key.0, usage))
	}

	fn schedule(&self, renderer: &Renderer, key: Key) -> bool {
		let loads = self.loads.get_or_init(Default::default);
		let queue = self.queue.get_or_init(|| Self::workers(renderer, loads));
		let mut pending = loads.pending.lock();
		if pending.insert(key.clone()) {
			match queue.try_send(key) {
				Ok(()) => {}
				Err(mpsc::TrySendError::Full(key)) => {
					// Retry after the workers make room. Never block the drawing thread on a full queue.
					pending.remove(&key);
				}
				Err(mpsc::TrySendError::Disconnected(key)) => {
					pending.remove(&key);
					return false;
				}
			}
		}
		true
	}

	pub(super) fn stream(&self, renderer: &Renderer, material: &mut PartMaterial, held: &Mutex<Vec<Arc<GpuTexture>>>) {
		if !self.active {
			return;
		}
		let mut omit = |slot: &mut Option<String>, usage, flags: u32| {
			if slot.as_deref().is_some_and(|uri| self.pending(renderer, uri, usage, held)) {
				*slot = None;
				material.flags &= !flags;
				material.streaming = true;
			}
		};
		let key = &mut material.key;
		let color = super::TEX_COLOR | super::TEX_SRGB | super::TEX_ALPHA_OVERLAY | super::TEX_ALPHA_TRANSPARENCY | super::TEX_ALPHA_TINTMASK;
		omit(&mut key.color, TextureUse::Color, color);
		omit(&mut key.normal, TextureUse::Normal, super::TEX_NORMAL);
		omit(&mut key.metalness, TextureUse::Scalar, super::TEX_METALNESS);
		omit(&mut key.roughness, TextureUse::Scalar, super::TEX_ROUGHNESS);
		omit(&mut key.emissive, TextureUse::Color, super::TEX_EMISSIVE);
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::render::camera::CameraSpec;
	use crate::render::resources::LoadOutcome;
	use crate::scene::SurfaceAppearance;
	use crate::scene::build::{ModelBuilder, PartSpec};
	use crate::scene::environment::ViewportLighting;
	use glam::Vec3;
	use std::time::Duration;

	#[test]
	fn window_draws_while_a_map_loads_then_matches_a_fresh_capture() {
		if !transcode::enabled() || std::env::var("R_OBJECT_STREAM_MAPS").as_deref() == Ok("0") {
			return;
		}
		draw_during_load(false);
		draw_during_load(true);
	}

	fn draw_during_load(pack: bool) {
		let state = std::env::temp_dir().join(format!("r-object-stream-test-{}", std::process::id()));
		let config = r_object_assets::AssetConfig {
			store: None,
			offline: false,
			studio_content: Some(state.join("no-install")),
			..r_object_assets::AssetConfig::new(&state)
		};
		let renderer = Renderer::new(crate::render::test_gpu(), r_object_assets::Assets::new(config)).unwrap();
		let mut model = ModelBuilder::new("Streaming");
		model.part(&PartSpec { size: Vec3::splat(4.0), ..Default::default() });
		let mut scene = crate::scene::extract::extract(&model.into_document());
		scene.in_viewport_frame(ViewportLighting {
			ambient: Vec3::ONE,
			light_color: Vec3::ZERO,
			light_direction: Vec3::NEG_Y,
			sky: None,
		});
		scene.live = true;
		scene.play = true;
		let uri = "rbxassetid://7070709";
		let pack_uri = "rbxassetid://7070710";
		Arc::make_mut(&mut scene.parts[0]).surface_appearance = Some(SurfaceAppearance {
			color_map: Some(uri.into()),
			normal_map: None,
			metalness_map: None,
			roughness_map: None,
			texture_pack: pack.then(|| pack_uri.into()),
			alpha_mode: 0,
			color: Vec3::ONE,
			emissive_mask: None,
			emissive_strength: 0.0,
			emissive_tint: Vec3::ONE,
		});
		let views = [ViewRequest {
			width: 96,
			height: 96,
			camera: CameraSpec::LookAt { eye: [0.0, 0.0, -8.0], target: [0.0; 3], fov: 65.0 },
			..Default::default()
		}];
		let mut kept = ClipKept::live();
		let mut capture = ClipKept::live();
		let image = r_object_image::Image::from_rgba8(4, 4, [240, 16, 8, 255].repeat(16));
		let color = GpuTexture::upload(&renderer.gpu, uri, &image, TextureUse::Color).unwrap();
		let key = (transcode::image_key(uri), TextureUse::Color);
		// Hold the cache's one cold loader open until two frames have actually drawn. No network.
		let (started, ready) = mpsc::channel();
		let (release, wait) = mpsc::channel();
		let loader = renderer.with_assets(renderer.assets.clone());
		let load = std::thread::spawn(move || {
			let hold = || {
				started.send(()).unwrap();
				wait.recv_timeout(Duration::from_secs(60)).expect("window waited for the map");
			};
			if pack {
				// Usage 3 makes the appearance select its own colour map once the XML arrives.
				loader.textures.insert_cached(key, color);
				loader.packs.get_or_load_checked(&pack_uri.to_string(), false, || {
					hold();
					let value = crate::render::TexturePack { usage: 3, ..Default::default() };
					Ok(LoadOutcome { value, keep: true, offline_fallback: false })
				}).unwrap();
			} else {
				loader.textures.get_or_load_checked(&key, false, || {
					hold();
					Ok(LoadOutcome { value: color, keep: true, offline_fallback: false })
				}).unwrap();
			}
		});
		ready.recv().unwrap();
		let cold = renderer.render_interactive(&scene, &views, &mut kept).unwrap().0;
		let again = renderer.render_interactive(&scene, &views, &mut kept).unwrap().0;
		renderer.render_interactive(&scene, &views, &mut capture).unwrap();
		assert!(cold[0].rgba == again[0].rgba);
		let loads = kept.maps.loads.get().unwrap();
		assert_eq!(loads.pending.lock().len(), 1);
		release.send(()).unwrap();
		load.join().unwrap();
		let shot = renderer.render_kept(&scene, &views, &capture).unwrap().0;
		{
			let mut pending = loads.pending.lock();
			loads.done.wait_while_for(&mut pending, |keys| !keys.is_empty(), Duration::from_secs(30));
			assert!(pending.is_empty());
		}
		if !pack {
			assert_eq!(kept.streamed_images(), [uri]);
		}
		let resident = renderer.render_interactive(&scene, &views, &mut kept).unwrap().0;
		let (read, _) = renderer.capture_kept(&scene, views[0].clone(), &kept).unwrap();
		let fresh = renderer.render_kept(&scene, &views, &ClipKept::live()).unwrap().0;
		let captured = std::thread::spawn(read).join().unwrap().unwrap();
		assert!(captured.rgba == fresh[0].rgba, "a later frame changed the queued capture");
		assert!(cold[0].rgba != fresh[0].rgba, "the map should change the picture");
		assert!(shot[0].rgba == fresh[0].rgba, "synchronous capture reused the pending material");
		assert!(resident[0].rgba == fresh[0].rgba, "completed map did not replace the pending material");
	}
}
