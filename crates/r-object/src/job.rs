//! A render job: what to load, which views to draw, where to write them. The CLI runs jobs in
//! process; the render service runs many at once against one warm renderer.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, Result, bail};
use glam::Vec3;
use parking_lot::Mutex;
use rayon::prelude::*;
use r_object_assets::FileStamp;
use serde::{Deserialize, Serialize};

use crate::lint::{Motion, Weightless};
use crate::output;
use crate::render::camera::{CameraSpec, default_fov};
use crate::render::{Background, RenderStats, Renderer, ViewRequest};
use crate::scene::{self, Scene};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
	/// A model or place file (`.rbxm`, `.rbxmx`, `.rbxl`, `.rbxlx`, or a `.rbx` archive of one), or an
	/// asset URI / id (`rbxassetid://123`, `123`).
	pub input: String,
	/// Draw only this instance (dotted path from the file's root).
	#[serde(default)]
	pub select: Option<String>,
	/// Output directory; `<state dir>/out/<input name>` when absent.
	#[serde(default)]
	pub out: Option<PathBuf>,
	#[serde(default = "default_views")]
	pub views: Vec<NamedView>,
	/// Skip PNG encoding (timings only, or a caller that reads `rgba` itself).
	#[serde(default)]
	pub no_png: bool,
	/// Smallest PNGs instead of the fastest encode.
	#[serde(default)]
	pub compact_png: bool,
	/// A place (or model) file whose MaterialService applies: its material generation and
	/// MaterialVariants (an object exported from a game has neither).
	#[serde(default)]
	pub materials_from: Option<String>,
	/// A place file whose Lighting applies (properties, sky, atmosphere, post effects) instead of the
	/// input's own.
	#[serde(default)]
	pub lighting_from: Option<String>,
	/// Draw the model at a moment of an effect's timeline: emits, enabled emitters, trails and beams,
	/// TimeScale, property sets and tweens, motion (scene::playback, docs/playback.md).
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub playback: Option<scene::Playback>,
	/// A playback JSON file read on the runner side instead of inlining it in `playback` (keeps large
	/// recordings off the HTTP request body).
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub playback_file: Option<PathBuf>,
	/// CLI overrides (`--emit`, `--enable`, `--disable`, `--set`, `--tween`, `--parent`, salt) merged
	/// on top of `playback_file` (or `playback`).
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub playback_overlay: Option<scene::Playback>,
	/// Explicit `--time` override applied on top of `playback_file` (preserves the file's `time` when `None`).
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub playback_time: Option<f32>,
	/// Orbit views frame this box (min, max) rather than what the model draws: one camera for every
	/// moment of a timeline, or a region of a map.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub frame: Option<[[f32; 3]; 2]>,
	/// Orbit views frame what is at or under this instance ([`Scene::bounds_at`]), the rest drawn
	/// around it.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub focus: Option<String>,
	/// Draw what the parts collide with instead of what they show, those the filter keeps
	/// (scene::collision)
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub collision: Option<scene::collision::Filter>,
	/// Another file's world drawn around the model, as the setting it sits in (a game map).
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub map: Option<MapSetting>,
	/// Also count what each view costs Roblox to draw: draw calls and triangles per render pass as
	/// its counters report them, the batches behind them and what would cut them most (crate::cost;
	/// cost.json, `<view>.draws.png` and `<view>.heat.png`)
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub cost: Option<crate::cost::CostOptions>,
	/// The folder a relative local path in the input's content is read from (a MeshId
	/// `output/x.mesh` or `file://output/x.mesh`, as a game's asset table may name a file not uploaded yet): its
	/// caller's working directory, which the CLI gives, as the service runs in its state dir. None: the
	/// process's own.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub relative_to: Option<PathBuf>,
	/// With `ids`: how much of this instance (dotted path from the file's root) each view shows ([`Alone`]).
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub alone: Option<String>,
	/// Leave out every BillboardGui, the labels a game floats over its world (`--no-billboards`).
	#[serde(default, skip_serializing_if = "std::ops::Not::not")]
	pub no_billboards: bool,
}

/// How much of an instance a view shows (`--alone`): its parts' pixels in the view, and drawn with nothing else.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Alone {
	pub shown: u32,
	pub whole: u32,
}

/// A world drawn around the model (`--map`, [`scene::load::Document::add_setting`]): never framed, and
/// lighting the model with its Lighting and MaterialService unless `materials_from` / `lighting_from`
/// name others.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MapSetting {
	/// A place file (its Workspace is drawn) or a model file (its top-level instances).
	pub file: String,
	/// The point of the map that lands on the model's origin, and a yaw in degrees turning the map
	/// about it: x, y, z, yaw.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub origin: Option<[f32; 4]>,
}

impl MapSetting {
	/// `--map-origin`'s text: x,y,z or x,y,z,yaw.
	pub fn parse_origin(text: &str) -> Result<[f32; 4]> {
		let numbers: Vec<f32> = text.split(',').map(|word| word.trim().parse::<f32>().with_context(|| format!("--map-origin: {word:?} is not a number"))).collect::<Result<_>>()?;
		match numbers[..] {
			[x, y, z] => Ok([x, y, z, 0.0]),
			[x, y, z, yaw] => Ok([x, y, z, yaw]),
			_ => bail!("--map-origin takes x,y,z or x,y,z,yaw (got {} numbers)", numbers.len()),
		}
	}
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NamedView {
	pub name: String,
	#[serde(flatten)]
	pub view: ViewRequest,
}

fn default_views() -> Vec<NamedView> {
	vec![NamedView { name: "render".into(), view: ViewRequest::default() }]
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewResult {
	pub name: String,
	pub file: Option<PathBuf>,
	/// With `ids`: which part is in front at every pixel (`ids_png`), indices into `parts.json`.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub ids_file: Option<PathBuf>,
	/// With `ids`: the depth of that same pass at every pixel (`depth_png`).
	#[serde(skip_serializing_if = "Option::is_none")]
	pub depth_file: Option<PathBuf>,
	pub width: u32,
	pub height: u32,
	/// The camera used: CFrame components (x y z R00 .. R22), vertical field of view and near plane
	/// (`--camera-from` draws another render from it).
	pub camera: [f32; 12],
	pub fov: f32,
	pub near: f32,
	/// With the view's `lod`: the levels its meshes drew at and the parts left out (render::LodView)
	#[serde(skip_serializing_if = "Option::is_none")]
	pub lod: Option<crate::render::LodView>,
	#[serde(skip_serializing_if = "Option::is_none")]
	pub alone: Option<Alone>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JobResult {
	pub out: PathBuf,
	pub views: Vec<ViewResult>,
	pub parts: usize,
	pub lights: usize,
	pub bounds: Option<[[f32; 3]; 2]>,
	pub stats: RenderStats,
	/// Which GUIs were drawn and which were skipped (with reasons).
	pub guis: scene::guis::GuiReport,
	/// The ParticleEmitters emitting at the moment drawn whose particles fly weightless (crate::lint).
	pub weightless: Weightless,
	/// With `cost`: what each view costs Roblox to draw (each view's costliest batches; cost.json
	/// holds every one)
	#[serde(skip_serializing_if = "Option::is_none")]
	pub cost: Option<crate::cost::CostReport>,
	pub warnings: Vec<String>,
	pub timings: Timings,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Timings {
	pub load_ms: f64,
	/// Getting GUI textures before the render (r-interface's renders on cache misses); part of `render_ms`.
	pub gui_ms: f64,
	/// Fetching the scene's files not yet on disk ahead of drawing, beside the GUI textures; part of
	/// `render_ms`.
	pub warm_ms: f64,
	pub render_ms: f64,
	pub encode_ms: f64,
	pub total_ms: f64,
	pub scene_cached: bool,
	/// Waiting for the GPU memory its draws' targets add (crate::budget::GpuGate); part of `render_ms`.
	pub gpu_wait_ms: f64,
}

/// Part ids as an opaque RGBA8 image: the id's low, middle and high bytes in red, green and blue.
fn ids_png(ids: &[u32]) -> Vec<u8> {
	ids.iter().flat_map(|id| [(id & 0xff) as u8, ((id >> 8) & 0xff) as u8, ((id >> 16) & 0xff) as u8, 255]).collect()
}

/// The ids pass's depth as an RGBA8 image, as lossless as [`ids_png`]: each pixel's 32-bit float, its
/// bytes in red, green, blue and alpha, low byte first.
fn depth_png(depth: &[f32]) -> Vec<u8> {
	depth.iter().flat_map(|depth| depth.to_le_bytes()).collect()
}

/// Named camera presets: `front`, `back`, `left`, `right`, `top`, `bottom`, `iso`, `default`,
/// and `turntable:N` (N views around the model).
pub fn preset_views(spec: &str, width: u32, height: u32, background: Background, fov: Option<f32>) -> Result<Vec<NamedView>> {
	let mut views = Vec::new();
	let orbit = |yaw: f32, pitch: f32| CameraSpec::Orbit { yaw, pitch, distance: None, padding: 0.08, target: None, fov: fov.unwrap_or_else(default_fov) };
	for name in spec.split(',').map(str::trim).filter(|name| !name.is_empty()) {
		let mut push = |name: String, camera: CameraSpec| {
			views.push(NamedView { name, view: ViewRequest { width, height, camera, background, ..Default::default() } });
		};
		match name {
			"front" => push(name.into(), orbit(0.0, 0.0)),
			"back" => push(name.into(), orbit(180.0, 0.0)),
			"right" => push(name.into(), orbit(90.0, 0.0)),
			"left" => push(name.into(), orbit(-90.0, 0.0)),
			"top" => push(name.into(), orbit(0.0, 89.9)),
			"bottom" => push(name.into(), orbit(0.0, -89.9)),
			"iso" => push(name.into(), orbit(45.0, 35.264)),
			"default" | "render" => push(name.into(), orbit(30.0, 20.0)),
			other => {
				if let Some(count) = other.strip_prefix("turntable:").or_else(|| other.strip_prefix("turntable")) {
					let count: u32 = if count.is_empty() { 8 } else { count.parse().context("turntable:N")? };
					for index in 0..count.max(1) {
						let yaw = index as f32 * 360.0 / count.max(1) as f32;
						push(format!("turntable-{index:02}"), orbit(yaw, 20.0));
					}
				} else {
					bail!("unknown view {other:?} (front, back, left, right, top, bottom, iso, default, turntable:N)");
				}
			}
		}
	}
	Ok(views)
}

/// What a place lends another scene: its MaterialService and its Lighting, as the environment it
/// makes and (for a playback that changes it) a copy of the instances.
struct PlaceSettings {
	materials: scene::Materials,
	environment: Option<scene::Environment>,
	lighting: Option<scene::load::LightingCopy>,
}

/// Parsed scenes, kept while their file is unchanged (the service reuses them across requests).
#[derive(Default)]
pub struct SceneCache {
	/// By file, selection, the folder its relative local paths are read from and whether it keeps the
	/// invisible parts (the collisions-only view's: [`scene::load::Document::keep_invisible`])
	entries: Mutex<SceneEntries>,
	places: Mutex<HashMap<PathBuf, (FileStamp, Arc<PlaceSettings>)>>,
	maps: Mutex<HashMap<PathBuf, (FileStamp, Arc<scene::load::Document>)>>,
	/// Videos' inputs ([`crate::video::FixedInput`]) by [`SceneCache::video_key`], the last used last
	videos: Mutex<Vec<(String, Arc<crate::video::FixedInput>)>>,
	/// Decoded sound assets kept across clips ([`crate::audio::SourceCache`]), bounded and relieved on memory pressure
	audio: Arc<crate::audio::SourceCache>,
	/// The file being loaded into each cache, so jobs missing the same one at once load it once
	loading: Loading,
	/// The draws under way, so jobs asking for the same views of a scene at once draw them once
	drawing: Drawing,
	/// Per file: when the run of stills of a playback began, and how many there have been
	stills: Mutex<HashMap<PathBuf, (Instant, u32)>>,
}

/// [`SceneCache`]'s scenes by file, selection, relative folder and whether invisible parts are kept.
type SceneEntries = HashMap<(PathBuf, Option<String>, Option<PathBuf>, bool), (FileStamp, Arc<Scene>)>;

/// Stills of one file's playback in [`STILL_WINDOW`] that make a timeline drawn frame by frame.
const FRAME_BY_FRAME: u32 = 8;
const STILL_WINDOW: std::time::Duration = std::time::Duration::from_secs(30);

/// One load per file at a time: a job that misses a file another job is loading waits for that load and
/// takes its result from the cache, instead of parsing the file again beside it (a batch of a hundred jobs on
/// one 20 MB place parsed it a hundred times at once, 2026-10-17).
#[derive(Default)]
struct Loading {
	files: Mutex<HashMap<(&'static str, PathBuf), Turn>>,
}

/// A file's turn to load in one cache ([`Loading`]).
type Turn = Arc<Mutex<()>>;

impl Loading {
	/// Runs `load` holding the file's turn: `cached` is asked again once the turn is ours, since the job
	/// before may have loaded it.
	fn once<T>(&self, cache: &'static str, path: &Path, cached: impl Fn() -> Option<T>, load: impl FnOnce() -> Result<T>) -> Result<T> {
		let key = (cache, path.to_path_buf());
		let turn = self.files.lock().entry(key.clone()).or_default().clone();
		let result = {
			// a load this thread holds steps aside while it waits (crate::budget::park)
			let _turn = {
				let _parked = crate::budget::park();
				turn.lock()
			};
			match cached() {
				Some(hit) => Ok(hit),
				None => load(),
			}
		};
		let mut files = self.files.lock();
		// the map's and ours: no one else waits for this file
		if Arc::strong_count(&turn) == 2 {
			files.remove(&key);
		}
		result
	}
}

/// What a job's views draw to: their images and the draw's stats.
type Drawn = (Vec<crate::render::ViewImage>, RenderStats);

/// The draws under way, by the scene and the views drawn: a job that asks for the very same views of
/// the very same scene while they are drawn takes that draw's images instead of drawing them again
/// beside it (24 clients at once on six views of one file drew each view four times). Only while the
/// draw runs: nothing is kept past it, and a job that comes after it draws anew. A draw that fails
/// fails its own job alone: the jobs that waited for it draw for themselves.
#[derive(Default)]
struct Drawing {
	draws: Mutex<HashMap<DrawKey, Arc<Draw>>>,
	/// Jobs that took another's draw
	shared: std::sync::atomic::AtomicU64,
	/// Jobs waiting for another's draw now
	waiting: std::sync::atomic::AtomicUsize,
}

/// What a draw is the draw of, for the jobs that may take its images ([`Drawing`]): two jobs with one
/// key ask for the same pixels of the same content.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct DrawKey {
	/// The scene, by its address: the draw holds it, so the address stays its own
	scene: usize,
	/// The device drawn on
	device: usize,
	/// The handle the scene's content is read through ([`r_object_assets::Assets::identity`]): its caches
	/// and credentials, and whether it reads offline. A renderer given other assets
	/// ([`Renderer::with_assets`]) shares the device and reads other content.
	assets: (usize, bool),
	/// The scene's local files as they stood when the job asked ([`crate::render::local_stamps`]): a
	/// job that asks after a file of the scene was written again finds another key than the draw under
	/// way, which may have read the file as it was, and draws for itself.
	local: Vec<String>,
	/// The views as asked ([`ViewRequest::key`])
	views: Vec<crate::render::ViewKey>,
}

impl DrawKey {
	fn of(renderer: &Renderer, scene: &Arc<Scene>, requests: &[ViewRequest]) -> Self {
		Self {
			scene: Arc::as_ptr(scene) as usize,
			device: Arc::as_ptr(&renderer.gpu) as usize,
			assets: renderer.assets.identity(),
			local: crate::render::local_stamps(scene),
			views: requests.iter().map(ViewRequest::key).collect(),
		}
	}
}

struct Draw {
	_scene: Arc<Scene>,
	state: Mutex<DrawState>,
	ended: parking_lot::Condvar,
}

enum DrawState {
	Drawing,
	Done(Arc<Drawn>),
	Failed,
}

impl Drawing {
	/// What `draw` draws, or what the draw of `key` under way does.
	fn once(&self, key: DrawKey, scene: &Arc<Scene>, draw: impl FnOnce() -> Result<Drawn>) -> Result<Arc<Drawn>> {
		use std::sync::atomic::Ordering;
		let mut draw = Some(draw);
		loop {
			let (under_way, mine) = {
				let mut draws = self.draws.lock();
				match draws.get(&key) {
					Some(under_way) => (under_way.clone(), false),
					None => {
						let new = Arc::new(Draw { _scene: scene.clone(), state: Mutex::new(DrawState::Drawing), ended: parking_lot::Condvar::new() });
						draws.insert(key.clone(), new.clone());
						(new, true)
					}
				}
			};
			if mine {
				// however it ends (an error, a panic), it leaves the list and wakes the jobs waiting for it
				struct End<'a> {
					drawing: &'a Drawing,
					key: &'a DrawKey,
					draw: &'a Draw,
					drawn: Option<Arc<Drawn>>,
				}
				impl Drop for End<'_> {
					fn drop(&mut self) {
						self.drawing.draws.lock().remove(self.key);
						*self.draw.state.lock() = self.drawn.take().map_or(DrawState::Failed, DrawState::Done);
						self.draw.ended.notify_all();
					}
				}
				let mut end = End { drawing: self, key: &key, draw: &under_way, drawn: None };
				let drawn = Arc::new(draw.take().expect("a job's own draw, once")()?);
				end.drawn = Some(drawn.clone());
				return Ok(drawn);
			}
			// (a load this thread holds steps aside while it waits: crate::budget::park)
			let _parked = crate::budget::park();
			self.waiting.fetch_add(1, Ordering::AcqRel);
			let mut state = under_way.state.lock();
			while matches!(*state, DrawState::Drawing) {
				under_way.ended.wait(&mut state);
			}
			self.waiting.fetch_sub(1, Ordering::AcqRel);
			if let DrawState::Done(drawn) = &*state {
				self.shared.fetch_add(1, Ordering::Relaxed);
				return Ok(drawn.clone());
			}
			// it failed, for its job: this one's own draw (or the next one under way)
		}
	}
}

/// Video inputs kept ([`SceneCache::keep_video_input`])
const KEPT_VIDEO_INPUTS: usize = 2;

/// Snapshot-backed key for [`SceneCache::keep_video_input`], carrying the snapshots/stamps of the
/// input file and every supporting map/place file so the video input is only cached if every read
/// matched the exact stamped files.
pub(crate) struct VideoKey {
	pub key: String,
	pub input: (PathBuf, r_object_assets::FileSnapshot),
	pub map: Option<FileStamp>,
	pub materials: Option<FileStamp>,
	pub lighting: Option<FileStamp>,
}

impl VideoKey {
	pub(crate) fn untrusted_hashes(&self) -> usize {
		usize::from(self.input.1.is_untrusted_hash())
			+ usize::from(self.map.is_some_and(|s| s.is_untrusted_hash()))
			+ usize::from(self.materials.is_some_and(|s| s.is_untrusted_hash()))
			+ usize::from(self.lighting.is_some_and(|s| s.is_untrusted_hash()))
	}
}

impl SceneCache {
	/// Counts a still of a playback of `path`; true once, when a run of them is a timeline drawn frame by
	/// frame. Each such still parses the file and extracts the whole scene again; `r-object video --times` makes
	/// them from one load (a layer's moments 73 ms a frame by stills against 23, 2026-11-02).
	fn frame_by_frame(&self, path: &Path) -> bool {
		let mut stills = self.stills.lock();
		let now = Instant::now();
		let run = stills.entry(path.to_path_buf()).or_insert((now, 0));
		if now.duration_since(run.0) > STILL_WINDOW {
			*run = (now, 0);
		}
		run.1 += 1;
		run.1 == FRAME_BY_FRAME
	}

	/// What a video's input as it stands depends on: its file, the map drawn around it and the places
	/// lending MaterialService and Lighting (each stamped by [`FileStamp`]), what it selects and
	/// where its relative local paths are read from. `None` when the input is not a file (an asset).
	#[cfg(test)]
	pub(crate) fn video_key(&self, input: &str, select: Option<&str>, map: Option<&MapSetting>, lenders: (Option<&str>, Option<&str>), relative_to: Option<&Path>) -> Option<String> {
		self.video_key_checked(input, select, map, lenders, relative_to).map(|vk| vk.key)
	}

	/// Like [`SceneCache::video_key`], returning the snapshots/stamps needed to prove every file
	/// read matches the key before caching the [`crate::video::FixedInput`].
	pub(crate) fn video_key_checked(&self, input: &str, select: Option<&str>, map: Option<&MapSetting>, (materials, lighting): (Option<&str>, Option<&str>), relative_to: Option<&Path>) -> Option<VideoKey> {
		let input_path = PathBuf::from(input);
		let input_snap = FileStamp::snapshot_file(&input_path)?;
		let mut key = format!("{input:?} {} select {select:?} relative to {relative_to:?}", input_snap.stamp.key_suffix());
		let map_stamp = if let Some(map) = map {
			let stamp = FileStamp::of_file(Path::new(&map.file))?;
			key += &format!(" map {:?} {} at {:?}", map.file, stamp.key_suffix(), map.origin.map(|origin| origin.map(f32::to_bits)));
			Some(stamp)
		} else {
			None
		};
		let mat_stamp = if let Some(path) = materials {
			let stamp = FileStamp::of_file(Path::new(path))?;
			key += &format!(" materials {path:?} {}", stamp.key_suffix());
			Some(stamp)
		} else {
			None
		};
		let light_stamp = if let Some(path) = lighting {
			let stamp = FileStamp::of_file(Path::new(path))?;
			key += &format!(" lighting {path:?} {}", stamp.key_suffix());
			Some(stamp)
		} else {
			None
		};
		Some(VideoKey { key, input: (input_path, input_snap), map: map_stamp, materials: mat_stamp, lighting: light_stamp })
	}

	/// The video input kept under `key`.
	pub(crate) fn video_input(&self, key: &str) -> Option<Arc<crate::video::FixedInput>> {
		let mut videos = self.videos.lock();
		let index = videos.iter().position(|(kept, _)| kept == key)?;
		let entry = videos.remove(index);
		let input = entry.1.clone();
		videos.push(entry);
		Some(input)
	}

	/// The views of `requests` drawn ([`render_in_groups`]): once for the jobs that ask for the same views
	/// of the same scene while they are drawn ([`Drawing`]). A parsed scene is the cache's one copy while
	/// its file stands as it was read, so the jobs on one file share it; a scene a job made for itself (a
	/// playback's, one lent another place's Lighting) is drawn for that job.
	fn drawn(&self, renderer: &Renderer, scene: &Arc<Scene>, requests: &[ViewRequest], gpu: Option<&crate::budget::GpuGate>) -> Result<Arc<Drawn>> {
		// an image kept on the GPU leaves with its job; scenes with GUIs have their own local GUI
		// image snapshots and nested ViewportFrame renders outside `local_stamps`, so draw them fresh
		if !scene.guis.is_empty() || requests.iter().any(|request| request.texture || request.opaque_share) {
			return render_in_groups(renderer, scene, requests, gpu).map(Arc::new);
		}
		self.drawing.once(DrawKey::of(renderer, scene, requests), scene, || render_in_groups(renderer, scene, requests, gpu))
	}

	/// How many jobs took the images of another job's draw of the same views ([`Drawing`]).
	pub fn draws_shared(&self) -> u64 {
		self.drawing.shared.load(std::sync::atomic::Ordering::Relaxed)
	}

	/// The decoded-sound cache shared by clips running against this `SceneCache`.
	pub(crate) fn audio_cache(&self) -> Arc<crate::audio::SourceCache> {
		self.audio.clone()
	}

	/// Lets go of every video input kept.
	pub(crate) fn release_video_inputs(&self) {
		self.videos.lock().clear();
	}

	/// Lets go of every decoded sound asset kept; returns the idle bytes freed.
	pub(crate) fn release_audio(&self) -> u64 {
		self.audio.release_all()
	}

	/// Lets go of every parsed scene, map, place, video input and decoded sound kept (the jobs holding
	/// one keep theirs): for a process short of memory, the next job reads its files again.
	pub fn release_all(&self) {
		self.release_video_inputs();
		self.audio.release_all();
		self.entries.lock().clear();
		self.maps.lock().clear();
		self.places.lock().clear();
	}

	/// Keeps a video's input for the next job of the same, the least recently used going past
	/// [`KEPT_VIDEO_INPUTS`].
	pub(crate) fn keep_video_input(&self, key: String, input: Arc<crate::video::FixedInput>) {
		let mut videos = self.videos.lock();
		videos.retain(|(kept, _)| *kept != key);
		videos.push((key, input));
		while videos.len() > KEPT_VIDEO_INPUTS {
			videos.remove(0);
		}
	}

	/// A map file's document, parsed once while the file is unchanged (a game map is tens of
	/// thousands of instances). Returns the proven [`FileStamp`] (`None` if the file moved while
	/// being read, in which case the parsed document is returned for this draw alone and not kept).
	fn map_document(&self, path: &Path) -> Result<(Arc<scene::load::Document>, Option<FileStamp>)> {
		let snapshot = FileStamp::snapshot(path).with_context(|| format!("--map: reading {}", path.display()))?;
		let stamp = snapshot.stamp;
		let cached = || self.maps.lock().get(path).filter(|(kept, _)| *kept == stamp).map(|(_, document)| (document.clone(), Some(stamp)));
		if let Some(hit) = cached() {
			return Ok(hit);
		}
		self.loading.once("maps", path, cached, || {
			crate::render::run_test_read_hook(path);
			let bytes = std::fs::read(path).with_context(|| format!("--map: reading {}", path.display()))?;
			let verified = snapshot.verify_read(path, &bytes);
			let document = Arc::new(scene::load::read_bytes(&bytes).with_context(|| format!("--map {}", path.display()))?);
			if verified {
				let mut maps = self.maps.lock();
				if maps.len() > 4 {
					maps.clear();
				}
				maps.insert(path.to_path_buf(), (stamp, document.clone()));
			}
			Ok((document, verified.then_some(stamp)))
		})
	}

	/// Draws `map`'s world around the document's ([`scene::load::Document::add_setting`]), returning
	/// the proven stamp of `map.file` (`None` if it moved while being read).
	pub(crate) fn add_map(&self, document: &mut scene::load::Document, map: &MapSetting) -> Result<Option<FileStamp>> {
		let (world, proven) = self.map_document(Path::new(&map.file))?;
		document.add_setting(&world, map.origin);
		Ok(proven)
	}

	/// The places that lend the scene its MaterialService and Lighting: those named, else the map's
	/// own when it has one. A map place without a MaterialService lends its materials too: the
	/// pre-2022 set the engine loads such a place with ([`scene::extract::materials`]).
	pub(crate) fn lenders<'a>(&self, map: Option<&'a MapSetting>, materials_from: Option<&'a str>, lighting_from: Option<&'a str>) -> Result<(Option<&'a str>, Option<&'a str>)> {
		let Some(map) = map else {
			return Ok((materials_from, lighting_from));
		};
		let (world, _) = self.map_document(Path::new(&map.file))?;
		let materials = materials_from.or_else(|| (world.material_service.is_some() || world.is_place).then_some(map.file.as_str()));
		let lighting = lighting_from.or_else(|| world.lighting.map(|_| map.file.as_str()));
		Ok((materials, lighting))
	}

	fn place(&self, path: &Path) -> Result<(Arc<PlaceSettings>, Option<FileStamp>)> {
		let snapshot = FileStamp::snapshot(path).with_context(|| format!("reading {}", path.display()))?;
		let stamp = snapshot.stamp;
		let cached = || self.places.lock().get(path).filter(|(kept, _)| *kept == stamp).map(|(_, place)| (place.clone(), Some(stamp)));
		if let Some(hit) = cached() {
			return Ok(hit);
		}
		self.loading.once("places", path, cached, || {
			crate::render::run_test_read_hook(path);
			let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
			let verified = snapshot.verify_read(path, &bytes);
			let document = scene::load::read_bytes(&bytes).with_context(|| format!("parsing {}", path.display()))?;
			let place = Arc::new(PlaceSettings { materials: scene::extract::materials(&document), environment: scene::extract::environment(&document), lighting: scene::load::LightingCopy::of(&document) });
			if verified {
				let mut places = self.places.lock();
				if places.len() > 16 {
					places.clear();
				}
				places.insert(path.to_path_buf(), (stamp, place.clone()));
			}
			Ok((place, verified.then_some(stamp)))
		})
	}

	/// Gives `scene` another place's MaterialService (`materials_from`) and Lighting (`lighting_from`),
	/// returning their proven stamps (`None` if absent or if the file moved while being read).
	pub(crate) fn lend(&self, scene: &mut Scene, materials_from: Option<&str>, lighting_from: Option<&str>) -> Result<(Option<FileStamp>, Option<FileStamp>)> {
		let mat_proven = if let Some(path) = materials_from {
			let (place, proven) = self.place(Path::new(path))?;
			scene.take_materials(&place.materials);
			proven
		} else {
			None
		};
		let light_proven = if let Some(path) = lighting_from {
			let (place, proven) = self.place(Path::new(path))?;
			scene.environment = place.environment.clone().with_context(|| format!("{path} has no Lighting"))?;
			proven
		} else {
			None
		};
		Ok((mat_proven, light_proven))
	}

	/// Gives a playback's document the Lighting and the Terrain's Clouds it changes, when it names
	/// either: `lighting_from`'s (a copy), else the document's own, else r-object's default
	/// ([`scene::load::Document::give_lighting`]). True when the document holds `lighting_from`'s: its
	/// scene then takes no Lighting from [`SceneCache::lend`].
	pub(crate) fn give_lighting(&self, document: &mut scene::load::Document, playback: &scene::Playback, lighting_from: Option<&str>) -> Result<bool> {
		if !playback.touches_lighting() {
			return Ok(false);
		}
		let Some(path) = lighting_from else {
			document.give_lighting(None);
			return Ok(false);
		};
		let (place, _) = self.place(Path::new(path))?;
		document.give_lighting(Some(place.lighting.as_ref().with_context(|| format!("{path} has no Lighting"))?));
		Ok(true)
	}

	/// A scene at a moment of a playback (not cached: every job has its own).
	fn load_playback(&self, document: scene::load::Document, playback: &scene::Playback) -> Result<Scene> {
		let mut document = document;
		let resolved = playback.resolve(&document)?;
		resolved.apply_state(&mut document)?;
		let mut scene = scene::extract::extract(&document);
		resolved.apply_history(&document, &mut scene);
		Ok(scene)
	}

	#[cfg(test)]
	fn load(&self, path: &Path, select: Option<&str>, relative_to: Option<&Path>, keep_invisible: bool) -> Result<(Arc<Scene>, bool)> {
		self.load_checked(path, select, relative_to, keep_invisible).map(|(scene, cached, _)| (scene, cached))
	}

	fn load_checked(&self, path: &Path, select: Option<&str>, relative_to: Option<&Path>, keep_invisible: bool) -> Result<(Arc<Scene>, bool, bool)> {
		let snapshot = FileStamp::snapshot(path).with_context(|| format!("reading {}", path.display()))?;
		let stamp = snapshot.stamp;
		let untrusted = stamp.is_untrusted_hash();
		let key = (path.to_path_buf(), select.map(str::to_string), relative_to.map(Path::to_path_buf), keep_invisible);
		let cached = || self.entries.lock().get(&key).filter(|(kept, _)| *kept == stamp).map(|(_, scene)| (scene.clone(), true, untrusted));
		if let Some(hit) = cached() {
			return Ok(hit);
		}
		self.loading.once("scenes", path, cached, || {
			// the parse and the extraction within the machine's free memory, as one load
			let _budget = crate::budget::reserve(stamp.len());
			crate::render::run_test_read_hook(path);
			let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
			let verified = snapshot.verify_read(path, &bytes);
			let mut document = scene::load::read_bytes(&bytes).with_context(|| format!("parsing {}", path.display()))?;
			document.keep_invisible = keep_invisible;
			if let Some(select) = select {
				document.select(select)?;
			}
			if let Some(folder) = relative_to {
				document.read_relative_to(folder);
			}
			let scene = Arc::new(scene::extract::extract(&document));
			drop(document);
			if verified {
				let mut entries = self.entries.lock();
				if entries.len() > 256 {
					entries.clear();
				}
				entries.insert(key.clone(), (stamp, scene.clone()));
			}
			Ok((scene, false, untrusted))
		})
	}
}

/// An input's bytes: a model or place file, else an asset id or URI fetched.
pub(crate) fn input_bytes(renderer: &Renderer, input: &str) -> Result<Vec<u8>> {
	let path = Path::new(input);
	if path.is_file() {
		return std::fs::read(path).with_context(|| format!("reading {}", path.display()));
	}
	let uri = if input.chars().all(|c| c.is_ascii_digit()) { format!("rbxassetid://{input}") } else { input.to_string() };
	let fetched = renderer.assets.fetch(&uri).map_err(|error| anyhow::anyhow!("{input} is not a file, and as an asset: {error}"))?;
	Ok(fetched.bytes.to_vec())
}

/// An input's name as an output folder's (`<state dir>/out/<name>`).
pub fn input_name(input: &str) -> String {
	let path = Path::new(input);
	let stem = path.file_stem().map(|stem| stem.to_string_lossy().to_string()).unwrap_or_else(|| input.to_string());
	stem.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect()
}

/// Views drawn at once: a job of more (a map's sweep of views) draws them in groups, so their targets
/// never all take GPU memory together (72 views at 1920x1080 ran a 16 GB GPU out of memory).
const VIEWS_AT_ONCE: usize = 8;

/// [`Renderer::render`] of `requests`, [`VIEWS_AT_ONCE`] at a time, each group admitted within the
/// GPU's free memory by `gpu` ([`crate::budget::GpuGate`]); the stats added up over the groups.
fn render_in_groups(renderer: &Renderer, scene: &Scene, requests: &[ViewRequest], gpu: Option<&crate::budget::GpuGate>) -> Result<(Vec<crate::render::ViewImage>, RenderStats)> {
	let mut images = Vec::with_capacity(requests.len());
	let mut stats: Option<RenderStats> = None;
	for group in requests.chunks(VIEWS_AT_ONCE.max(1)) {
		let (drawn, more) = renderer.render_gated(scene, group, gpu)?;
		images.extend(drawn);
		add_stats(&mut stats, more);
	}
	Ok((images, stats.unwrap_or_default()))
}

/// Adds a further draw's stats to a job's: the first as they are, the next ones' times and counts added up.
fn add_stats(stats: &mut Option<RenderStats>, more: RenderStats) {
	match stats.as_mut() {
		None => *stats = Some(more),
		Some(stats) => {
			stats.gpu_wait_ms += more.gpu_wait_ms;
			stats.prepare_ms += more.prepare_ms;
			stats.sun_shadow_ms += more.sun_shadow_ms;
			stats.light_shadow_ms += more.light_shadow_ms;
			stats.assets_ms += more.assets_ms;
			stats.light_grid_ms += more.light_grid_ms;
			stats.draw_ms += more.draw_ms;
			stats.readback_ms += more.readback_ms;
			stats.skinned += more.skinned;
			stats.skin_ms += more.skin_ms;
			stats.skin_upload_ms += more.skin_upload_ms;
			stats.skin_upload_bytes += more.skin_upload_bytes;
			stats.draws += more.draws;
			stats.triangles += more.triangles;
			stats.guis += more.guis;
			stats.gui_ms += more.gui_ms;
			stats.particles += more.particles;
			stats.untrusted_stamp_hashes = stats.untrusted_stamp_hashes.max(more.untrusted_stamp_hashes);
			for missing in more.missing {
				if !stats.missing.contains(&missing) {
					stats.missing.push(missing);
				}
			}
			for warning in more.warnings {
				if !stats.warnings.contains(&warning) {
					stats.warnings.push(warning);
				}
			}
			stats.gui_report.merge(&more.gui_report);
		}
	}
}

/// Views a job of more than [`VIEWS_AT_ONCE`] draws and writes at a time ([`in_windows`]): its images are
/// held a window at a time, twice that at most, however many views it has. A job kept every view's image
/// until its last was drawn before: 72 views at 1920 x 1080 held 597 MB of pixels (as much again with
/// `--ids`), a visibility sweep of thousands of views every one of its id images.
const VIEW_WINDOW: usize = 4;

/// The window a job of `views` views draws by: all of them in one draw up to [`VIEWS_AT_ONCE`] (what the
/// jobs asking for the same views share whole, [`Drawing`]), [`VIEW_WINDOW`] past that.
fn view_window(views: usize) -> usize {
	if views > VIEWS_AT_ONCE { VIEW_WINDOW } else { views.max(1) }
}

/// The pixels of its views a job holds at once, for its admission: every view's of a job drawn in one
/// window, the largest two windows' of a longer one ([`in_windows`]).
fn pixels_held(views: &[NamedView]) -> u64 {
	let mut pixels: Vec<u64> = views.iter().map(|named| named.view.width as u64 * named.view.height as u64 * (named.view.supersample.max(1) as u64).pow(2)).collect();
	let window = view_window(pixels.len());
	if pixels.len() > window {
		pixels.sort_unstable_by(|a, b| b.cmp(a));
		pixels.truncate(2 * window);
	}
	pixels.iter().sum()
}

/// `count` views in windows of `window`, in order: `draw` gives a window's views (on this thread, one
/// window after the other) and `write` turns them into what the job keeps of them (a file's path, a
/// camera), letting go of the rest. More than one window: `write` runs on a thread of its own while the next
/// window is drawn, and `draw` waits with a drawn window in hand until `write` takes it, so no more than two
/// windows' views are held at once (one being written, one drawn), and each window's results come back in
/// the views' order. An error ends it with the windows drawn so far: `draw`'s own, else `write`'s.
#[doc(hidden)]
pub fn in_windows<D: Send, W: Send>(count: usize, window: usize, mut draw: impl FnMut(std::ops::Range<usize>) -> Result<D>, write: impl Fn(std::ops::Range<usize>, D) -> Result<Vec<W>> + Sync) -> Result<Vec<W>> {
	let window = window.max(1);
	if count == 0 {
		return Ok(Vec::new());
	}
	if count <= window || rayon::current_thread_index().is_some() {
		let mut all = Vec::with_capacity(count);
		for first in (0..count).step_by(window) {
			let range = first..(first + window).min(count);
			let drawn = draw(range.clone())?;
			all.extend(write(range, drawn)?);
		}
		return Ok(all);
	}
	std::thread::scope(|scope| {
		let (send, receive) = std::sync::mpsc::sync_channel::<(std::ops::Range<usize>, D)>(0);
		let write = &write;
		let writer = std::thread::Builder::new().name("r-object-views".into()).spawn_scoped(scope, move || -> Result<Vec<W>> {
			let mut all = Vec::with_capacity(count);
			for (range, drawn) in receive {
				all.extend(write(range, drawn)?);
			}
			Ok(all)
		})?;
		let mut failed = None;
		for first in (0..count).step_by(window) {
			let range = first..(first + window).min(count);
			match draw(range.clone()) {
				// (the writer gone: it failed, its error below)
				Ok(drawn) => {
					if send.send((range, drawn)).is_err() {
						break;
					}
				}
				Err(error) => {
					failed = Some(error);
					break;
				}
			}
		}
		drop(send);
		let written = writer.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic));
		match failed {
			Some(error) => Err(error),
			None => written,
		}
	})
}

pub fn run(renderer: &Renderer, scenes: &SceneCache, job: &Job) -> Result<JobResult> {
	run_gated(renderer, scenes, job, None)
}

/// Each view's [`Alone`] for the instance at `path`: its parts' ids counted in `images`, and in the same views
/// drawn again from the same cameras with only those parts.
fn alone(renderer: &Renderer, scene: &Scene, path: &str, requests: &[ViewRequest], images: &[crate::render::ViewImage], gpu: Option<&crate::budget::GpuGate>) -> Result<Vec<Alone>> {
	let under = format!("{path}.");
	let mine: Vec<usize> = scene.parts.iter().enumerate().filter(|(_, part)| part.path == path || part.path.starts_with(&under)).map(|(index, _)| index).collect();
	if mine.is_empty() {
		bail!("--alone {path:?}: no part is at or under it");
	}
	let only = Scene { parts: mine.iter().map(|&index| scene.parts[index].clone()).collect(), environment: scene.environment.clone(), ..Default::default() };
	let again: Vec<ViewRequest> = requests
		.iter()
		.zip(images)
		.map(|(request, image)| ViewRequest { camera: CameraSpec::CFrame { components: image.camera.cframe_components(), fov: image.camera.fov, near: Some(image.camera.near) }, bloom: false, ..request.clone() })
		.collect();
	let (drawn, _) = render_in_groups(renderer, &only, &again, gpu)?;
	let mut is_mine = vec![false; scene.parts.len() + 1];
	for &index in &mine {
		is_mine[index + 1] = true;
	}
	let count = |ids: Option<&[u32]>, of: &dyn Fn(u32) -> bool| ids.unwrap_or(&[]).iter().filter(|&&id| of(id)).count() as u32;
	Ok(images.iter().zip(&drawn).map(|(image, alone)| Alone { shown: count(image.ids.as_deref(), &|id| is_mine[id as usize]), whole: count(alone.ids.as_deref(), &|id| id > 0) }).collect())
}

/// [`run`], each draw admitted within the GPU's free memory by `gpu` (loading, readbacks and PNG encoding
/// run outside it).
pub fn run_gated(renderer: &Renderer, scenes: &SceneCache, job: &Job, gpu: Option<&crate::budget::GpuGate>) -> Result<JobResult> {
	// within the memory the machine has free, beside the process's other jobs (crate::budget::admit)
	let pixels: u64 = job.views.iter().map(|named| named.view.width as u64 * named.view.height as u64 * (named.view.supersample.max(1) as u64).pow(2)).sum();
	let key = format!("render {} {:?} {pixels}", job.input, job.select);
	let input_bytes = crate::budget::file_bytes([Some(Path::new(&job.input)), job.playback_file.as_deref(), job.map.as_ref().map(|map| Path::new(&map.file))].into_iter().flatten());
	// (its need by the views it holds at once: a long job's two windows, `pixels_held`)
	let mut admitted = admit(renderer, scenes, &format!("render of {}", job.input), key, crate::budget::still_need(pixels_held(&job.views), input_bytes))?;
	let result = run_admitted(renderer, scenes, job, gpu);
	if result.is_ok() {
		admitted.finished();
	}
	result
}

/// Admits a job ([`crate::budget::admit`]): short of memory, the renderer's and `scenes`' caches let go of
/// what they keep first.
pub(crate) fn admit(renderer: &Renderer, scenes: &SceneCache, what: &str, key: String, need: crate::budget::Need) -> Result<crate::budget::JobGuard> {
	crate::budget::admit(what, Some(key), need, &|goal| relieve(renderer, scenes, goal))
}

/// Has the renderer's caches and `scenes` let go of what they keep (up to `goal` bytes of the renderer's,
/// all of the parsed scenes) and the allocator give its free pages back; returns how far this process's
/// commit fell, or the renderer's bytes freed where that is not known.
pub fn relieve(renderer: &Renderer, scenes: &SceneCache, goal: u64) -> u64 {
	let before = crate::process_commit();
	let freed = renderer.relieve(goal).saturating_add(scenes.release_audio());
	scenes.release_all();
	crate::release_free_memory();
	match (before, crate::process_commit()) {
		(Some(before), Some(after)) => before.saturating_sub(after),
		_ => freed,
	}
}

/// `--no-billboards`: the scene without its BillboardGuis, its SurfaceGuis and ScreenGuis kept (a game's map
/// floats tags, counters and name plates over its world; a sign or a moon drawn on a part is a SurfaceGui).
fn without_billboards(scene: Arc<Scene>) -> Arc<Scene> {
	let billboard = |gui: &scene::guis::Gui| matches!(gui.kind, scene::guis::GuiKind::Billboard(_));
	if !scene.guis.iter().any(billboard) {
		return scene;
	}
	let mut scene = scene.as_ref().clone();
	scene.guis.retain(|gui| !billboard(gui));
	Arc::new(scene)
}

fn run_admitted(renderer: &Renderer, scenes: &SceneCache, job: &Job, gpu: Option<&crate::budget::GpuGate>) -> Result<JobResult> {
	let start = Instant::now();
	let mut timings = Timings::default();
	let path = Path::new(&job.input);
	// the places lending MaterialService and Lighting: those named, else a map's own
	let (materials_from, lighting_from) = scenes.lenders(job.map.as_ref(), job.materials_from.as_deref(), job.lighting_from.as_deref())?;
	// a playback that changes the Lighting or the Terrain's Clouds has `lighting_from`'s in its document already
	let mut lent_lighting = false;
	// the cost model reads the document the scene came from (its parts' referents point into it)
	let mut cost_document = None;
	let mut input_untrusted = 0usize;
	let playback = scene::Playback::resolve_source(job.playback.as_ref(), job.playback_file.as_deref(), job.playback_overlay.as_ref(), job.playback_time)?;
	// trails space their points by the distance from the camera (scene::playback::Playback::trail_eye): a
	// still's, its first view's
	let playback = playback.map(|mut playback| {
		if playback.viewer.is_empty() && playback.trail_eye.is_none() {
			playback.trail_eye = job.views.iter().find_map(|view| view.view.camera.fixed_eye());
		}
		playback
	});
	let (scene, cached) = if playback.is_some() || job.map.is_some() || job.cost.is_some() {
		// every such job has a document of its own: its parse and scene within the machine's free memory, as one load
		let _budget = crate::budget::reserve(std::fs::metadata(path).map(|metadata| metadata.len()).unwrap_or(0));
		let mut document = if path.is_file() {
			scene::load::read_file(path)?
		} else {
			let uri = if job.input.chars().all(|c| c.is_ascii_digit()) { format!("rbxassetid://{}", job.input) } else { job.input.clone() };
			let fetched = renderer.assets.fetch(&uri).map_err(|error| anyhow::anyhow!("{} is not a file, and as an asset: {error}", job.input))?;
			scene::load::read_bytes(&fetched.bytes)?
		};
		document.keep_invisible = job.collision.is_some();
		if let Some(select) = &job.select {
			document.select(select)?;
		}
		if let Some(folder) = &job.relative_to {
			document.read_relative_to(folder);
		}
		if let Some(map) = &job.map
			&& scenes.add_map(&mut document, map)?.is_some_and(|s| s.is_untrusted_hash())
		{
			input_untrusted += 1;
		}
		// Multi-frame timeline costing steps one loaded document across moments without mutating it.
		if let Some(options) = &job.cost
			&& let Some(tl) = &options.timeline
		{
			if let Some(playback) = &playback {
				document.play = playback.play;
				document.salt = playback.salt.clone();
				lent_lighting = scenes.give_lighting(&mut document, playback, lighting_from)?;
			}
			let lighting_from = lighting_from.filter(|_| !lent_lighting);
			let lent_lighting_flag = lighting_from.is_some() || lent_lighting;
			let collision_filter = job.collision;
			if collision_filter.is_some() {
				scene::collision::require()?;
			}
			let lend = |scene: &mut Scene| -> Result<()> {
				if materials_from.is_some() || lighting_from.is_some() {
					scenes.lend(scene, materials_from, lighting_from)?;
				}
				if let Some(filter) = collision_filter {
					*scene = scene::collision::view(scene, filter).0;
				}
				Ok(())
			};
			timings.load_ms = start.elapsed().as_secs_f64() * 1000.0;
			let out = job.out.clone().unwrap_or_else(|| output::state_dir().join("out").join(input_name(&job.input)));
			std::fs::create_dir_all(&out).with_context(|| format!("creating {}", out.display()))?;
			let cost = crate::cost::timeline::run(
				renderer,
				&mut document,
				playback.as_ref(),
				options,
				tl,
				&job.views,
				job.frame,
				job.focus.as_deref(),
				&out,
				gpu,
				&job.input,
				lent_lighting_flag,
				&lend,
			)?;
			timings.total_ms = start.elapsed().as_secs_f64() * 1000.0;
			let result = JobResult {
				out: out.clone(),
				views: Vec::new(),
				parts: cost.scene.parts as usize,
				lights: 0,
				bounds: None,
				stats: RenderStats::default(),
				guis: Default::default(),
				weightless: Motion::default().weightless(),
				cost: Some(cost),
				warnings: Vec::new(),
				timings,
			};
			output::write_json_atomic(&out.join("summary.json"), &result, true)?;
			return Ok(result);
		}
		match &playback {
			Some(playback) => {
				if job.cost.is_none() && scenes.frame_by_frame(path) {
					crate::say(&format!("{FRAME_BY_FRAME} stills of {}'s playback in {} s: `r-object video --times a,b,c --format png` draws moments from one load, about a third of the time each", path.display(), STILL_WINDOW.as_secs()));
				}
				document.play = playback.play;
				document.salt = playback.salt.clone();
				lent_lighting = scenes.give_lighting(&mut document, playback, lighting_from)?;
				let scene = if job.cost.is_some() {
					let resolved = playback.resolve(&document)?;
					resolved.apply_state(&mut document)?;
					let mut scene = scene::extract::extract(&document);
					resolved.apply_history(&document, &mut scene);
					cost_document = Some(document);
					scene
				} else {
					scenes.load_playback(document, playback)?
				};
				(Arc::new(scene), false)
			}
			None => {
				let scene = scene::extract::extract(&document);
				if job.cost.is_some() {
					cost_document = Some(document);
				}
				(Arc::new(scene), false)
			}
		}
	} else if path.is_file() {
		let (scene, cached, untrusted) = scenes.load_checked(path, job.select.as_deref(), job.relative_to.as_deref(), job.collision.is_some())?;
		input_untrusted += usize::from(untrusted);
		(scene, cached)
	} else {
		let uri = if job.input.chars().all(|c| c.is_ascii_digit()) { format!("rbxassetid://{}", job.input) } else { job.input.clone() };
		let fetched = renderer.assets.fetch(&uri).map_err(|error| anyhow::anyhow!("{} is not a file, and as an asset: {error}", job.input))?;
		let mut document = scene::load::read_bytes(&fetched.bytes)?;
		document.keep_invisible = job.collision.is_some();
		if let Some(select) = &job.select {
			document.select(select)?;
		}
		if let Some(folder) = &job.relative_to {
			document.read_relative_to(folder);
		}
		(Arc::new(scene::extract::extract(&document)), false)
	};
	// another place's MaterialService / Lighting
	let lighting_from = lighting_from.filter(|_| !lent_lighting);
	// another file's Lighting or MaterialService drawn (the cost loop's trials keep them, and charge
	// the lent Lighting's effects to no instance of this file)
	let lent = (lighting_from.is_some() || lent_lighting, materials_from.is_some());
	let scene = if materials_from.is_some() || lighting_from.is_some() {
		let mut scene = scene.as_ref().clone();
		let (mat_stamp, light_stamp) = scenes.lend(&mut scene, materials_from, lighting_from)?;
		input_untrusted += usize::from(mat_stamp.is_some_and(|s| s.is_untrusted_hash())) + usize::from(light_stamp.is_some_and(|s| s.is_untrusted_hash()));
		Arc::new(scene)
	} else {
		scene
	};
	let scene = match job.collision {
		Some(filter) => {
			scene::collision::require()?;
			Arc::new(scene::collision::view(&scene, filter).0)
		}
		None => scene,
	};
	let scene = if job.no_billboards { without_billboards(scene) } else { scene };
	timings.load_ms = start.elapsed().as_secs_f64() * 1000.0;
	timings.scene_cached = cached;

	let render_start = Instant::now();
	let mut requests: Vec<ViewRequest> = job.views.iter().map(|view| view.view.clone()).collect();
	// orbit views on a given box, or on what is at an instance, rather than the whole model; with a
	// map, on the model alone
	let framed = match (&job.frame, &job.focus) {
		(Some([min, max]), _) => Some((Vec3::from(*min).min(Vec3::from(*max)), Vec3::from(*min).max(Vec3::from(*max)))),
		(None, Some(focus)) => Some(scene.bounds_at(focus).with_context(|| format!("focus {focus:?}: no part or effect is at or under it"))?),
		(None, None) => scene.framing_subject().and_then(|subject| crate::video::subject_box(renderer, &subject)),
	};
	if let Some(bounds) = framed {
		for view in &mut requests {
			view.camera = view.camera.framing(bounds, view.width.max(1), view.height.max(1));
		}
	}
	// a cost job without images needs only the views' cameras; a grid's too (its views' images are
	// never written: the grid's own image is drawn from above, cost::run)
	let cameras_only = job.cost.as_ref().is_some_and(|options| options.no_images || options.grid.is_some());
	// GUI content (r-interface's renders) before taking a GPU slot, and meanwhile the scene's downloads fetched
	// many at a time (Assets::warm: assetdelivery's batch endpoint) rather than a round trip per file and
	// transcode pack as drawing asks for each: the Lift an Egg map's 615 files (76 MB) from an empty
	// cache took 4-6 s so against 31-41 s. A scene the service has loaded before has its files already;
	// otherwise, all cached, the check takes ~20 ms.
	let mut warnings = scene.warnings.clone();
	if !cameras_only {
		let (gui_warnings, gui_ms, warm_ms) = std::thread::scope(|scope| {
			let warming = (!cached).then(|| {
				scope.spawn(|| {
					let start = Instant::now();
					renderer.assets.warm(&crate::render::downloads(&scene), &crate::render::transcode_packs);
					start.elapsed().as_secs_f64() * 1000.0
				})
			});
			let gui = renderer.prefetch_guis(&scene, &requests);
			let gui_ms = render_start.elapsed().as_secs_f64() * 1000.0;
			(gui, gui_ms, warming.map_or(0.0, |warming| warming.join().unwrap_or(0.0)))
		});
		warnings.extend(gui_warnings);
		timings.gui_ms = gui_ms;
		timings.warm_ms = warm_ms;
	}
	// the views drawn, or those of the same draw another job has under way (Drawing), a window at a time
	// (`in_windows`): each window's images are written and let go while the next window is drawn
	let out = job.out.clone().unwrap_or_else(|| output::state_dir().join("out").join(input_name(&job.input)));
	let fast = !job.compact_png;
	let wants_ids = requests.iter().any(|request| request.ids && !request.texture);
	/// What a job keeps of a drawn view
	struct Written {
		file: Option<PathBuf>,
		ids: bool,
		shot: (crate::render::camera::Camera, u32, u32),
		lod: Option<crate::render::LodView>,
		/// Its parts and the pixels each shows (visible.json), with ids
		visible: Option<Vec<(u32, u32)>>,
	}
	let mut stats: Option<RenderStats> = None;
	let mut alone_views: Vec<Alone> = Vec::new();
	let mut draw_ms = 0.0;
	let encode_ns = std::sync::atomic::AtomicU64::new(0);
	let written: Vec<Written> = if cameras_only {
		Vec::new()
	} else {
		in_windows(
			requests.len(),
			view_window(requests.len()),
			|range| {
				let start = Instant::now();
				let drawn = scenes.drawn(renderer, &scene, &requests[range.clone()], gpu)?;
				if let Some(path) = &job.alone
					&& wants_ids
				{
					alone_views.extend(alone(renderer, &scene, path, &requests[range], &drawn.0, gpu)?);
				}
				add_stats(&mut stats, drawn.1.clone());
				draw_ms += start.elapsed().as_secs_f64() * 1000.0;
				Ok(drawn)
			},
			|range, drawn: Arc<Drawn>| {
				let start = Instant::now();
				std::fs::create_dir_all(&out).with_context(|| format!("creating {}", out.display()))?;
				let written = job.views[range]
					.par_iter()
					.zip(drawn.0.par_iter())
					.map(|(view, image)| -> Result<Written> {
						let mut file = None;
						if !job.no_png {
							let path = out.join(format!("{}.png", view.name));
							output::write_png(&path, image.width, image.height, &image.rgba, fast)?;
							if let Some(ids) = &image.ids {
								output::write_png(&out.join(format!("{}.ids.png", view.name)), image.width, image.height, &ids_png(ids), fast)?;
							}
							if let Some(depth) = &image.depth {
								output::write_png(&out.join(format!("{}.depth.png", view.name)), image.width, image.height, &depth_png(depth), fast)?;
							}
							file = Some(path);
						}
						// visible.json: the view's parts and the pixels each shows (what --no-png still keeps of the
						// ids: visibility sweeps over thousands of views write no images)
						let visible = wants_ids.then(|| {
							let mut counts: std::collections::BTreeMap<u32, u32> = std::collections::BTreeMap::new();
							for &id in image.ids.as_deref().unwrap_or(&[]) {
								if id > 0 {
									*counts.entry(id - 1).or_default() += 1;
								}
							}
							counts.into_iter().collect()
						});
						Ok(Written { file, ids: image.ids.is_some(), shot: (image.camera, image.width, image.height), lod: image.lod.clone(), visible })
					})
					.collect();
				encode_ns.fetch_add(start.elapsed().as_nanos() as u64, std::sync::atomic::Ordering::Relaxed);
				written
			},
		)?
	};
	let mut stats = stats.unwrap_or_default();
	let alone = alone_views;
	let mut warned_r_interface = std::collections::HashSet::new();
	crate::render::guis::warn_invalid_r_interface_once(&mut warned_r_interface, &stats.gui_report);
	stats.untrusted_stamp_hashes += input_untrusted;
	let bounds = if cameras_only {
		let subject = scene.framing_subject();
		renderer.framing_bounds(subject.as_ref().unwrap_or(&scene))
	} else {
		None
	};
	// each view's camera and size, as drawn (or as it would be)
	let shots: Vec<(crate::render::camera::Camera, u32, u32)> = if cameras_only {
		requests.iter().map(|request| (request.camera.place(bounds, request.width.max(1), request.height.max(1)), request.width, request.height)).collect()
	} else {
		written.iter().map(|view| view.shot).collect()
	};
	// with a map, the box the views framed is the model's, not the map's
	if job.frame.is_none() && job.focus.is_none() && scene.setting.is_some() {
		stats.framed = framed.map(|(min, max)| [min.into(), max.into()]);
	}
	stats.account = renderer.assets.account_advice(&stats.missing);
	for warning in stats.warnings.iter().chain(&stats.account) {
		if !warnings.contains(warning) {
			warnings.push(warning.clone());
		}
	}
	let encode_ms = encode_ns.load(std::sync::atomic::Ordering::Relaxed) as f64 / 1e6;
	// (a job of one window draws, then writes: its render time is the time up to its images, as before; a
	// longer one's is its draws', the writing beside them)
	timings.render_ms = if written.len() > view_window(written.len()) { timings.gui_ms + timings.warm_ms + draw_ms } else { (render_start.elapsed().as_secs_f64() * 1000.0 - encode_ms).max(0.0) };
	timings.gpu_wait_ms = stats.gpu_wait_ms;

	std::fs::create_dir_all(&out).with_context(|| format!("creating {}", out.display()))?;
	let encode_start = Instant::now();
	if written.iter().any(|view| view.ids) {
		let parts: Vec<serde_json::Value> = scene
			.parts
			.iter()
			.map(|part| serde_json::json!({"path": part.path, "class": part.class, "material": part.material, "transparency": part.transparency, "surfaceAppearance": part.surface_appearance.is_some(), "position": Vec3::from(part.cframe.translation).to_array()}))
			.collect();
		output::write_atomic(&out.join("parts.json"), serde_json::to_string_pretty(&parts)?.as_bytes())?;
		let visible: Vec<serde_json::Value> = job.views.iter().zip(&written).map(|(view, written)| serde_json::json!({ "name": view.name, "parts": written.visible.as_deref().unwrap_or(&[]) })).collect();
		output::write_atomic(&out.join("visible.json"), serde_json::to_string(&serde_json::json!({ "views": visible }))?.as_bytes())?;
	}
	timings.encode_ms = encode_ms + encode_start.elapsed().as_secs_f64() * 1000.0;

	let mut views = Vec::with_capacity(shots.len());
	for (index, (view, (camera, width, height))) in job.views.iter().zip(&shots).enumerate() {
		let file = written.get(index).and_then(|written| written.file.clone());
		let ids = written.get(index).is_some_and(|written| written.ids);
		views.push(ViewResult {
			name: view.name.clone(),
			ids_file: file.as_ref().filter(|_| ids).map(|_| out.join(format!("{}.ids.png", view.name))),
			depth_file: file.as_ref().filter(|_| ids).map(|_| out.join(format!("{}.depth.png", view.name))),
			file,
			width: *width,
			height: *height,
			camera: camera.cframe_components(),
			fov: camera.fov,
			near: camera.near,
			lod: written.get(index).and_then(|written| written.lod.clone()),
			alone: alone.get(index).copied(),
		});
	}
	let cost = match (&job.cost, &cost_document) {
		(Some(options), Some(document)) => {
			// the cost loop's what-if reads the file again for each trial (not a playback's or a map's)
			let reload = || -> Result<scene::load::Document> {
				let mut document = if path.is_file() {
					scene::load::read_file(path)?
				} else {
					let uri = if job.input.chars().all(|c| c.is_ascii_digit()) { format!("rbxassetid://{}", job.input) } else { job.input.clone() };
					scene::load::read_bytes(&renderer.assets.fetch(&uri).map_err(|error| anyhow::anyhow!("{}: {error}", job.input))?.bytes)?
				};
				if let Some(select) = &job.select {
					document.select(select)?;
				}
				if let Some(folder) = &job.relative_to {
					document.read_relative_to(folder);
				}
				Ok(document)
			};
			let reload: Option<&dyn Fn() -> Result<scene::load::Document>> = (playback.is_none() && job.map.is_none()).then_some(&reload as _);
			Some(crate::cost::run(renderer, &scene, document, options, &job.views, &shots, &out, gpu, reload, &job.input, lent)?)
		}
		_ => None,
	};
	// the authoring lint reads the model, not the map around it
	let mut motion = Motion::default();
	motion.add(scene.framing_subject().as_ref().unwrap_or(&scene));
	timings.total_ms = start.elapsed().as_secs_f64() * 1000.0;
	let result = JobResult {
		out: out.clone(),
		views,
		parts: scene.parts.len(),
		lights: scene.lights.len(),
		bounds: scene.bounds().map(|(min, max)| [min.into(), max.into()]),
		guis: stats.gui_report.clone(),
		stats,
		weightless: motion.weightless(),
		cost,
		warnings,
		timings,
	};
	output::write_json_atomic(&out.join("summary.json"), &result, true)?;
	Ok(result)
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::time::SystemTime;

	/// `--no-billboards` leaves out a scene's BillboardGuis and keeps its SurfaceGuis.
	#[test]
	fn no_billboards_keeps_surface_guis() {
		let mut model = crate::scene::build::ModelBuilder::new("Model");
		let part = model.part(&crate::scene::build::PartSpec { name: "Sign".into(), ..Default::default() });
		let size = rbx_dom_weak::types::UDim2::new(rbx_dom_weak::types::UDim::new(4.0, 0), rbx_dom_weak::types::UDim::new(1.0, 0));
		model.child(part, rbx_dom_weak::InstanceBuilder::new("BillboardGui").with_property("Size", size));
		model.child(part, rbx_dom_weak::InstanceBuilder::new("SurfaceGui"));
		let scene = Arc::new(scene::extract::extract(&model.into_document()));
		let kinds = |scene: &Scene| scene.guis.iter().map(|gui| matches!(gui.kind, scene::guis::GuiKind::Billboard(_))).collect::<Vec<_>>();
		assert_eq!(kinds(&scene).len(), 2, "the scene draws both");
		assert_eq!(kinds(&without_billboards(scene)), [false], "the SurfaceGui alone stays");
	}

	/// A map lends the model the materials it is drawn in: a place's MaterialService, else, for a place
	/// without one, the pre-2022 set the engine loads it with; a map model has none to lend.
	#[test]
	fn a_map_place_without_a_material_service_lends_the_pre_2022_materials() {
		let state = std::env::temp_dir().join(format!("r-object-map-materials-{}", std::process::id()));
		std::fs::create_dir_all(&state).unwrap();
		let part = r#"<Item class="Part" referent="P"><Properties><string name="Name">Ground</string></Properties></Item>"#;
		let service = |on: bool| format!(r#"<Item class="MaterialService" referent="MS"><Properties><string name="Name">MaterialService</string><bool name="Use2022MaterialsXml">{on}</bool></Properties></Item>"#);
		let place = |extra: &str| format!(r#"<roblox version="4"><Item class="Workspace" referent="W"><Properties><string name="Name">Workspace</string></Properties>{part}</Item>{extra}</roblox>"#);
		let scenes = SceneCache::default();
		for (name, text, lends, use_2022) in [
			("bare.rbxlx", place(""), true, false),
			("on.rbxlx", place(&service(true)), true, true),
			("off.rbxlx", place(&service(false)), true, false),
			("model.rbxmx", format!(r#"<roblox version="4">{part}</roblox>"#), false, true),
		] {
			let path = state.join(name);
			std::fs::write(&path, text).unwrap();
			let map = MapSetting { file: path.display().to_string(), origin: None };
			let (materials, _) = scenes.lenders(Some(&map), None, None).unwrap();
			assert_eq!(materials.is_some(), lends, "{name} lends its materials");
			let mut scene = Scene::default();
			scenes.lend(&mut scene, materials, None).unwrap();
			assert_eq!(scene.materials.use_2022, use_2022, "{name}: the 2022 materials");
		}
		let _ = std::fs::remove_dir_all(&state);
	}

	/// A lent MaterialService reaches the worlds of the scene's ViewportFrames too: a Roblox client draws a frame
	/// with the place's materials, as it draws the place (fixtures/screen-guis.luau "vp-metal-ladder" in a place
	/// without a MaterialService: Metal in a frame as the pre-2022 set draws it). Before, a frame kept the set of the
	/// document it came from (a script's or a model's: the 2022 one).
	#[test]
	fn lent_materials_reach_a_viewport_frames_world() {
		use rbx_dom_weak::InstanceBuilder;
		use rbx_dom_weak::types::{CFrame, Matrix3, Variant, Vector3};
		let state = std::env::temp_dir().join(format!("r-object-frame-materials-{}", std::process::id()));
		std::fs::create_dir_all(&state).unwrap();
		let mut model = crate::scene::build::ModelBuilder::new("Scene");
		let player_gui = model.child(model.model, InstanceBuilder::new("PlayerGui").with_name("PlayerGui"));
		let view = model.child(player_gui, InstanceBuilder::new("ScreenGui").with_name("View"));
		let frame = model.child(view, InstanceBuilder::new("ViewportFrame"));
		let world = model.child(frame, InstanceBuilder::new("WorldModel"));
		let part = model.part(&crate::scene::build::PartSpec::default());
		model.dom.transfer_within(part, world);
		let camera = model.child(frame, InstanceBuilder::new("Camera").with_property("CFrame", CFrame::new(Vector3::new(0.0, 0.0, 10.0), Matrix3::identity())));
		model.set(frame, "CurrentCamera", Variant::Ref(camera));
		let mut scene = crate::scene::extract::extract(&model.into_document());
		let frame_materials = |scene: &Scene| scene.guis[0].viewports[0].scene.materials.use_2022;
		assert!(frame_materials(&scene), "a model's frame draws the 2022 set of its own");
		let path = state.join("bare.rbxlx");
		std::fs::write(&path, r#"<roblox version="4"><Item class="Workspace" referent="W"><Properties><string name="Name">Workspace</string></Properties></Item></roblox>"#).unwrap();
		SceneCache::default().lend(&mut scene, Some(path.to_str().unwrap()), None).unwrap();
		assert!(!scene.materials.use_2022 && !frame_materials(&scene), "the place's pre-2022 set, in the world and in its frame");
		let _ = std::fs::remove_dir_all(&state);
	}

	/// A job's relative local paths are read from the folder it names (its caller's working directory,
	/// which the CLI sends to a service running in its state dir), whatever the process's own: a
	/// MeshPart naming its mesh by a repo-relative path or a relative file:// URI draws as one naming
	/// the absolute path, and without the folder it is missing, as the service drew it before.
	#[test]
	fn a_jobs_relative_local_paths_are_read_from_its_folder() {
		use rbx_dom_weak::types::{Content, Vector3};
		let state = std::env::temp_dir().join(format!("r-object-relative-job-{}", std::process::id()));
		let project = state.join("project");
		std::fs::create_dir_all(project.join("output")).unwrap();
		// a 4 x 4 quad, both sides (FileMesh 1.01: position, normal and uvw a vertex, three vertices a face)
		let corner = |x: i32, y: i32| format!("[{x},{y},0][0,0,-1][{},{},0]", (x + 2) / 4, (y + 2) / 4);
		let faces = [(-2, -2), (2, -2), (2, 2), (-2, -2), (2, 2), (-2, 2), (-2, -2), (2, 2), (2, -2), (-2, -2), (-2, 2), (2, 2)].map(|(x, y)| corner(x, y)).concat();
		std::fs::write(project.join("output").join("Quad.mesh"), format!("version 1.01\n4\n{faces}\n")).unwrap();
		let absolute = project.join("output").join("Quad.mesh").display().to_string();
		let render = |name: &str, mesh: &str, relative_to: Option<&Path>| {
			let mut model = crate::scene::build::ModelBuilder::new("Model");
			let part = model.part(&crate::scene::build::PartSpec { class: "MeshPart", name: "Quad".into(), size: glam::Vec3::new(4.0, 4.0, 0.05), color: [220, 60, 40], ..Default::default() });
			model.set(part, "MeshContent", Content::from_uri(mesh));
			model.set(part, "InitialSize", Vector3::new(4.0, 4.0, 0.05));
			let input = state.join(format!("{name}.rbxm"));
			std::fs::write(&input, model.to_rbxm().unwrap()).unwrap();
			let camera = CameraSpec::LookAt { eye: [0.0, 0.0, -9.0], target: [0.0; 3], fov: 50.0 };
			Job {
				input: input.display().to_string(),
				select: None,
				out: Some(state.join(name)),
				views: vec![NamedView { name: "front".into(), view: ViewRequest { width: 96, height: 96, camera, ..Default::default() } }],
				no_png: false,
				compact_png: false,
				materials_from: None,
				lighting_from: None,
				playback: None,
				playback_file: None,
				playback_overlay: None,
				playback_time: None,
				frame: None,
				focus: None,
				collision: None,
				map: None,
				cost: None,
				relative_to: relative_to.map(Path::to_path_buf),
				alone: None,
				no_billboards: false,
			}
		};
		let gpu = crate::render::test_gpu();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(state.join("cache")) });
		let renderer = Renderer::new(gpu, assets).expect("a renderer");
		let scenes = SceneCache::default();
		let drawn = |job: &Job| {
			let result = run(&renderer, &scenes, job).unwrap();
			(result.stats.missing.clone(), std::fs::read(result.views[0].file.as_ref().unwrap()).unwrap())
		};
		let (missing, by_path) = drawn(&render("absolute", &format!("file://{absolute}"), None));
		// (without a Studio install its sky and sun are missing too, in every render here)
		let no_quad = |missing: &[String]| missing.iter().any(|line| line.contains("Quad.mesh"));
		assert!(!no_quad(&missing), "{missing:?}");
		for (name, mesh) in [("relative", "output/Quad.mesh"), ("uri", "file://output/Quad.mesh")] {
			let (missing, pixels) = drawn(&render(name, mesh, Some(&project)));
			assert!(!no_quad(&missing) && pixels == by_path, "{name}: {missing:?}");
			// the process's own folder (a service's state dir) has no output/Quad.mesh: the quad is not drawn
			let (missing, unmeshed) = drawn(&render(&format!("{name}-here"), mesh, None));
			assert!(no_quad(&missing) && unmeshed != by_path, "{name} read from here: {missing:?}");
		}
		let _ = std::fs::remove_dir_all(&state);
	}

	/// A still of a playback that sets the Terrain's Clouds draws the stage's clouds as it leaves them.
	#[test]
	fn a_still_draws_the_stages_clouds_as_the_playback_leaves_them() {
		use rbx_dom_weak::{InstanceBuilder, WeakDom, types::Color3};
		let folder = std::env::temp_dir().join(format!("r-object-still-clouds-{}", std::process::id()));
		std::fs::create_dir_all(&folder).unwrap();
		let mut place = WeakDom::new(InstanceBuilder::new("DataModel"));
		let root = place.root_ref();
		let workspace = place.insert(root, InstanceBuilder::new("Workspace").with_name("Workspace"));
		let terrain = place.insert(workspace, InstanceBuilder::new("Terrain").with_name("Terrain"));
		place.insert(terrain, InstanceBuilder::new("Clouds").with_name("Clouds").with_property("Cover", 0.84f32).with_property("Density", 0.03f32).with_property("Color", Color3::new(2.5, 3.49, 4.98)));
		let lighting = place.insert(root, InstanceBuilder::new("Lighting").with_name("Lighting"));
		let stage = folder.join("stage.rbxl");
		let mut bytes = Vec::new();
		rbx_binary::to_writer(&mut bytes, &place, &[workspace, lighting]).unwrap();
		std::fs::write(&stage, bytes).unwrap();
		let mut model = crate::scene::build::ModelBuilder::new("Model");
		model.part(&crate::scene::build::PartSpec::default());
		let playback: scene::Playback = serde_json::from_value(serde_json::json!({
			"time": 0.5,
			"actions": [{"at": 0.2, "target": "Workspace.Terrain.Clouds", "set": {"Cover": 0.95, "Color": [0.27451, 0.2902, 0.3451]}}],
		}))
		.unwrap();
		let scenes = SceneCache::default();
		let mut document = model.into_document();
		assert!(scenes.give_lighting(&mut document, &playback, Some(&stage.display().to_string())).unwrap(), "the stage's look is in the document");
		let clouds = scenes.load_playback(document, &playback).unwrap().environment.clouds.expect("the stage's clouds");
		assert!((clouds.cover - 0.95).abs() < 1e-6 && (clouds.density - 0.03).abs() < 1e-6 && clouds.color.abs_diff_eq(glam::Vec3::new(0.27451, 0.2902, 0.3451), 1e-5), "{clouds:?}");
		let _ = std::fs::remove_dir_all(&folder);
	}

	/// The collisions-only view draws an invisible wall that collides as it draws the same wall seen, and
	/// leaves out one that does not collide; a render without the view still draws nothing of either.
	#[test]
	fn the_collision_view_draws_invisible_parts_that_collide() {
		if !scene::collision::AVAILABLE {
			return;
		}
		use crate::scene::build::{ModelBuilder, PartSpec};
		use crate::scene::collision::Filter;
		let state = std::env::temp_dir().join(format!("r-object-collision-invisible-{}", std::process::id()));
		std::fs::create_dir_all(&state).unwrap();
		// a floor and, in front of the camera, a wall (its Transparency and CanCollide) or none
		let model = |name: &str, wall: Option<(f32, bool)>| {
			let mut model = ModelBuilder::new("Model");
			model.part(&PartSpec { name: "Floor".into(), cframe: glam::Affine3A::from_translation(Vec3::new(0.0, -3.0, 0.0)), size: Vec3::new(12.0, 1.0, 12.0), ..Default::default() });
			if let Some((transparency, can_collide)) = wall {
				let part = model.part(&PartSpec { name: "Wall".into(), size: Vec3::new(6.0, 4.0, 1.0), color: [40, 120, 220], transparency, ..Default::default() });
				model.set(part, "CanCollide", can_collide);
			}
			let input = state.join(format!("{name}.rbxm"));
			std::fs::write(&input, model.to_rbxm().unwrap()).unwrap();
			input
		};
		let inputs = [("none", None), ("seen", Some((0.0, true))), ("invisible", Some((1.0, true))), ("ghost", Some((1.0, false)))].map(|(name, wall)| (name, model(name, wall)));
		let gpu = crate::render::test_gpu();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(state.join("cache")) });
		let renderer = Renderer::new(gpu, assets).expect("a renderer");
		let scenes = SceneCache::default();
		let drawn = |name: &str, collision: Option<Filter>| {
			let input = &inputs.iter().find(|(wall, _)| *wall == name).unwrap().1;
			let camera = CameraSpec::LookAt { eye: [0.0, 1.0, -10.0], target: [0.0; 3], fov: 50.0 };
			let job = Job {
				input: input.display().to_string(),
				select: None,
				out: Some(state.join(format!("{name}-{}", if collision.is_some() { "collision" } else { "plain" }))),
				views: vec![NamedView { name: "front".into(), view: ViewRequest { width: 64, height: 64, camera, ..Default::default() } }],
				no_png: false,
				compact_png: false,
				materials_from: None,
				lighting_from: None,
				playback: None,
				playback_file: None,
				playback_overlay: None,
				playback_time: None,
				frame: None,
				focus: None,
				collision,
				map: None,
				cost: None,
				relative_to: None,
				alone: None,
				no_billboards: false,
			};
			let result = run(&renderer, &scenes, &job).unwrap();
			(result.parts, std::fs::read(result.views[0].file.as_ref().unwrap()).unwrap())
		};
		let plain = |name: &str| drawn(name, None);
		let collision = |name: &str| drawn(name, Some(Filter::Collide));
		assert!(plain("seen") != plain("none"), "the camera sees the wall");
		assert!(plain("invisible") == plain("none") && plain("ghost") == plain("none"), "an invisible wall draws nothing");
		assert!(collision("seen") != collision("none"), "the view sees the wall");
		let (invisible, seen) = (collision("invisible"), collision("seen"));
		assert!(invisible == seen, "an invisible wall collides as the wall seen ({} parts drawn, {} with the wall seen)", invisible.0, seen.0);
		assert!(collision("ghost") == collision("none"), "a wall that does not collide is left out");
		let _ = std::fs::remove_dir_all(&state);
	}

	#[test]
	fn alone_counts_what_hides_an_instance_in_each_view() {
		use crate::scene::build::{ModelBuilder, PartSpec};
		let state = std::env::temp_dir().join(format!("r-object-alone-{}", std::process::id()));
		std::fs::create_dir_all(&state).unwrap();
		// a block, and between it and the front camera a wall over its left half
		let mut model = ModelBuilder::new("Model");
		model.part(&PartSpec { name: "Subject".into(), size: Vec3::new(2.0, 2.0, 2.0), ..Default::default() });
		model.part(&PartSpec { name: "Wall".into(), cframe: glam::Affine3A::from_translation(Vec3::new(3.0, 0.0, -4.0)), size: Vec3::new(6.0, 6.0, 0.5), ..Default::default() });
		let input = state.join("model.rbxm");
		std::fs::write(&input, model.to_rbxm().unwrap()).unwrap();
		let gpu = crate::render::test_gpu();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(state.join("cache")) });
		let renderer = Renderer::new(gpu, assets).expect("a renderer");
		let view = |name: &str, z: f32| NamedView { name: name.into(), view: ViewRequest { width: 96, height: 96, ids: true, camera: CameraSpec::LookAt { eye: [0.0, 0.0, z], target: [0.0; 3], fov: 40.0 }, ..Default::default() } };
		let job = |alone: &str| Job {
			input: input.display().to_string(),
			select: None,
			out: Some(state.join("out")),
			views: vec![view("front", -12.0), view("back", 12.0)],
			no_png: true,
			compact_png: false,
			materials_from: None,
			lighting_from: None,
			playback: None,
			playback_file: None,
			playback_overlay: None,
			playback_time: None,
			frame: None,
			focus: None,
			collision: None,
			map: None,
			cost: None,
			relative_to: None,
			alone: Some(alone.into()),
			no_billboards: false,
		};
		let result = run(&renderer, &SceneCache::default(), &job("Model.Subject")).unwrap();
		let [front, back] = [result.views[0].alone.unwrap(), result.views[1].alone.unwrap()];
		assert!(front.whole > 100 && back.whole == front.whole, "the block alone fills the same pixels from both sides: {front:?} {back:?}");
		assert_eq!(back.shown, back.whole, "nothing hides it from behind");
		assert!(front.shown * 3 > front.whole && front.shown * 3 < front.whole * 2, "the wall hides about half of it from the front: {front:?}");
		assert!(run(&renderer, &SceneCache::default(), &job("Model.Nothing")).is_err(), "an instance with no part is an error");
		let _ = std::fs::remove_dir_all(&state);
	}

	/// A model file, map file, lending place (`materials_from` / `lighting_from`) or video fixed input
	/// replaced at the same byte length with its modified time put back (write + set_modified, rename
	/// over, time-preserving copy) must never be served from `SceneCache` as the old file, even past
	/// the 2 s recent window.
	#[test]
	fn replaced_model_map_place_and_video_key_never_reuse_stale_cache() {
		let state = std::env::temp_dir().join(format!("r-object-replaced-inputs-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&state);
		std::fs::create_dir_all(&state).unwrap();
		let old = SystemTime::now() - std::time::Duration::from_secs(3600);
		let set_mtime = |path: &Path| {
			std::fs::File::options().write(true).open(path).unwrap().set_modified(old).unwrap();
		};
		let model_xml = |width: u32| -> Vec<u8> {
			format!(
				r#"<roblox version="4"><Item class="Part" referent="P1"><Properties><string name="Name">Board</string><bool name="Anchored">true</bool><Vector3 name="size"><X>{width}</X><Y>8</Y><Z>1</Z></Vector3><CoordinateFrame name="CFrame"><X>0</X><Y>0</Y><Z>0</Z><R00>1</R00><R01>0</R01><R02>0</R02><R10>0</R10><R11>1</R11><R12>0</R12><R20>0</R20><R21>0</R21><R22>1</R22></CoordinateFrame></Properties></Item></roblox>"#
			)
			.into_bytes()
		};
		let map_xml = |tag: char, width: u32| -> Vec<u8> {
			format!(
				r#"<roblox version="4"><Item class="Part" referent="M1"><Properties><string name="Name">Map{tag}</string><bool name="Anchored">true</bool><Vector3 name="size"><X>{width}</X><Y>2</Y><Z>2</Z></Vector3><CoordinateFrame name="CFrame"><X>0</X><Y>-4</Y><Z>0</Z><R00>1</R00><R01>0</R01><R02>0</R02><R10>0</R10><R11>1</R11><R12>0</R12><R20>0</R20><R21>0</R21><R22>1</R22></CoordinateFrame></Properties></Item></roblox>"#
			)
			.into_bytes()
		};
		let materials_xml = |studs: u32| -> Vec<u8> {
			format!(
				r#"<roblox version="4"><Item class="MaterialService" referent="MS1"><Properties><string name="Name">MaterialService</string></Properties><Item class="MaterialVariant" referent="MV1"><Properties><string name="Name">Mat</string><float name="StudsPerTile">{studs}</float></Properties></Item></Item></roblox>"#
			)
			.into_bytes()
		};
		let lighting_xml = |brightness: u32| -> Vec<u8> {
			format!(
				r#"<roblox version="4"><Item class="Lighting" referent="L1"><Properties><string name="Name">Lighting</string><float name="Brightness">{brightness}</float></Properties></Item></roblox>"#
			)
			.into_bytes()
		};
		let pairs: [(&str, Vec<u8>, Vec<u8>); 4] = [
			("model.rbxmx", model_xml(2), model_xml(9)),
			("map.rbxmx", map_xml('A', 2), map_xml('B', 9)),
			("materials.rbxlx", materials_xml(2), materials_xml(9)),
			("lighting.rbxlx", lighting_xml(1), lighting_xml(9)),
		];
		for (name, a, b) in &pairs {
			assert_eq!(a.len(), b.len(), "{name}: replacement fixture must have identical byte length");
		}
		let ways = ["write_mtime_back", "rename_over", "copy_preserving_mtime"];
		let anchor = state.join("anchor.rbxmx");
		std::fs::write(&anchor, model_xml(2)).unwrap();
		set_mtime(&anchor);
		for way in ways {
			let dir = state.join(way);
			std::fs::create_dir_all(&dir).unwrap();
			for (name, a, b) in &pairs {
				let target = dir.join(name);
				let src = dir.join(format!("{name}.src"));
				std::fs::write(&target, a).unwrap();
				set_mtime(&target);
				std::fs::write(&src, b).unwrap();
				set_mtime(&src);
			}
		}
		// Age past the 2 s recent window so change time must distinguish same-size, same-mtime files.
		std::thread::sleep(std::time::Duration::from_millis(2200));

		let gpu = crate::render::test_gpu();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(state.join("cache")) });
		let renderer = Renderer::new(gpu, assets).expect("a renderer");
		let scenes = SceneCache::default();
		let render_model = |model: &Path, out: PathBuf| -> Vec<u8> {
			let job = Job {
				input: model.display().to_string(),
				select: None,
				out: Some(out),
				views: vec![NamedView {
					name: "front".into(),
					view: ViewRequest { width: 96, height: 96, background: Background::Color([0.0, 0.0, 0.0]), ..Default::default() },
				}],
				no_png: false,
				compact_png: false,
				materials_from: None,
				lighting_from: None,
				playback: None,
				playback_file: None,
				playback_overlay: None,
				playback_time: None,
				frame: Some([[-8.0, -8.0, -1.0], [8.0, 8.0, 1.0]]),
				focus: None,
				collision: None,
				map: None,
				cost: None,
				relative_to: None,
				alone: None,
				no_billboards: false,
			};
			let result = run(&renderer, &scenes, &job).unwrap();
			std::fs::read(result.views[0].file.as_ref().unwrap()).unwrap()
		};

		let anchor_s = anchor.display().to_string();
		let mut before = Vec::new();
		for way in ways {
			let dir = state.join(way);
			let model = dir.join("model.rbxmx");
			let map = dir.join("map.rbxmx");
			let materials = dir.join("materials.rbxlx");
			let lighting = dir.join("lighting.rbxlx");
			let (loaded, cached) = scenes.load(&model, None, None, false).unwrap();
			assert!(!cached && (loaded.parts[0].size.x - 2.0).abs() < 1e-4, "{way}: initial model");
			let png_a = render_model(&model, dir.join("out_a"));
			let mut doc = crate::scene::build::ModelBuilder::new("Model").into_document();
			scenes.add_map(&mut doc, &MapSetting { file: map.display().to_string(), origin: None }).unwrap();
			assert!(scene::extract::extract(&doc).parts.iter().any(|part| part.path.ends_with("MapA")), "{way}: initial map");
			let mut lent_scene = Scene::default();
			let mat_s = materials.display().to_string();
			let light_s = lighting.display().to_string();
			scenes.lend(&mut lent_scene, Some(&mat_s), Some(&light_s)).unwrap();
			assert!((lent_scene.materials.variants[0].studs_per_tile - 2.0).abs() < 1e-4, "{way}: initial materials");
			assert!((lent_scene.environment.brightness - 1.0).abs() < 1e-4, "{way}: initial lighting");
			let vkey_model = scenes.video_key(&model.display().to_string(), None, None, (None, None), None).unwrap();
			let vkey_map = scenes.video_key(&anchor_s, None, Some(&MapSetting { file: map.display().to_string(), origin: None }), (None, None), None).unwrap();
			let vkey_mat = scenes.video_key(&anchor_s, None, None, (Some(&mat_s), None), None).unwrap();
			let vkey_light = scenes.video_key(&anchor_s, None, None, (None, Some(&light_s)), None).unwrap();
			let metas: Vec<_> = pairs
				.iter()
				.map(|(name, _, _)| {
					let meta = std::fs::metadata(dir.join(name)).unwrap();
					(meta.len(), meta.modified().unwrap())
				})
				.collect();
			before.push((way, png_a, vkey_model, vkey_map, vkey_mat, vkey_light, metas));
		}

		// Replace every input using its method, keeping exact byte length and old modified time.
		for way in ways {
			let dir = state.join(way);
			for (name, _, b) in &pairs {
				let target = dir.join(name);
				let src = dir.join(format!("{name}.src"));
				match way {
					"write_mtime_back" => {
						std::fs::write(&target, b).unwrap();
						set_mtime(&target);
					}
					"rename_over" => {
						std::fs::rename(&src, &target).unwrap();
					}
					"copy_preserving_mtime" => {
						std::fs::copy(&src, &target).unwrap();
						set_mtime(&target);
					}
					_ => unreachable!(),
				}
			}
		}
		std::thread::sleep(std::time::Duration::from_millis(2200));

		let mut failures = Vec::new();
		for (way, png_a, vkey_model, vkey_map, vkey_mat, vkey_light, metas) in before {
			let dir = state.join(way);
			for ((name, _, _), (len_before, mtime_before)) in pairs.iter().zip(&metas) {
				let meta = std::fs::metadata(dir.join(name)).unwrap();
				assert_eq!((meta.len(), meta.modified().unwrap()), (*len_before, *mtime_before), "{way}/{name}: test setup needs same len and mtime");
			}
			let model = dir.join("model.rbxmx");
			let map = dir.join("map.rbxmx");
			let materials = dir.join("materials.rbxlx");
			let lighting = dir.join("lighting.rbxlx");
			let (loaded, cached) = scenes.load(&model, None, None, false).unwrap();
			if cached || (loaded.parts[0].size.x - 9.0).abs() >= 1e-4 {
				failures.push(format!("{way}: model SceneCache::load stale (cached={cached}, width={})", loaded.parts[0].size.x));
			}
			let png_b = render_model(&model, dir.join("out_b"));
			if png_a == png_b {
				failures.push(format!("{way}: model job::run drew stale PNG"));
			}
			let mut doc = crate::scene::build::ModelBuilder::new("Model").into_document();
			scenes.add_map(&mut doc, &MapSetting { file: map.display().to_string(), origin: None }).unwrap();
			if !scene::extract::extract(&doc).parts.iter().any(|part| part.path.ends_with("MapB")) {
				failures.push(format!("{way}: map SceneCache::map_document stale"));
			}
			let mut lent_scene = Scene::default();
			let mat_s = materials.display().to_string();
			let light_s = lighting.display().to_string();
			scenes.lend(&mut lent_scene, Some(&mat_s), Some(&light_s)).unwrap();
			if (lent_scene.materials.variants[0].studs_per_tile - 9.0).abs() >= 1e-4 {
				failures.push(format!("{way}: materials_from SceneCache::place stale"));
			}
			if (lent_scene.environment.brightness - 9.0).abs() >= 1e-4 {
				failures.push(format!("{way}: lighting_from SceneCache::place stale"));
			}
			if vkey_model == scenes.video_key(&model.display().to_string(), None, None, (None, None), None).unwrap() {
				failures.push(format!("{way}: video_key missed replaced model"));
			}
			if vkey_map == scenes.video_key(&anchor_s, None, Some(&MapSetting { file: map.display().to_string(), origin: None }), (None, None), None).unwrap() {
				failures.push(format!("{way}: video_key missed replaced map"));
			}
			if vkey_mat == scenes.video_key(&anchor_s, None, None, (Some(&mat_s), None), None).unwrap() {
				failures.push(format!("{way}: video_key missed replaced materials_from"));
			}
			if vkey_light == scenes.video_key(&anchor_s, None, None, (None, Some(&light_s)), None).unwrap() {
				failures.push(format!("{way}: video_key missed replaced lighting_from"));
			}
		}
		drop(renderer);
		let _ = std::fs::remove_dir_all(&state);
		assert!(failures.is_empty(), "stale cache hits after same-size same-mtime replacement ({}):\n{}", failures.len(), failures.join("\n"));
	}

	/// Deterministic A -> B -> A race test on `SceneCache::load` (zero sleeps): a scene file that
	/// moves between snapshot and `std::fs::read` is returned for that load alone and never kept
	/// under A's stamp, so returning to A loads A rather than cached B.
	#[test]
	fn scene_cache_a_to_b_to_a_never_caches_b_under_a() {
		let state = std::env::temp_dir().join(format!("r-object-scene-race-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&state);
		std::fs::create_dir_all(&state).unwrap();
		let model_xml = |width: f32| {
			format!(
				r#"<roblox version="4"><Item class="Part"><Properties><string name="Name">Box</string><Vector3 name="size"><X>{width:.1}</X><Y>2.0</Y><Z>2.0</Z></Vector3></Properties></Item></roblox>"#
			)
			.into_bytes()
		};
		let bytes_a = model_xml(2.0);
		let bytes_b = model_xml(9.0);
		let model = state.join("model.rbxmx");
		std::fs::write(&model, &bytes_a).unwrap();

		let scenes = SceneCache::default();
		let hook_path = model.clone();
		let hook_b = bytes_b.clone();
		crate::render::set_test_read_hook(model.clone(), move || {
			std::fs::write(&hook_path, &hook_b).unwrap();
		});
		let (during, cached_during) = scenes.load(&model, None, None, false).unwrap();
		assert!(!cached_during);
		assert!((during.parts[0].size.x - 9.0).abs() < 1e-4, "hook must have swapped file to B before read");

		// Restore A on disk; SceneCache must NOT serve B under A's stamp.
		std::fs::write(&model, &bytes_a).unwrap();
		let (after, cached_after) = scenes.load(&model, None, None, false).unwrap();
		assert!(!cached_after, "moving read of B must not have been cached under A's stamp");
		assert!((after.parts[0].size.x - 2.0).abs() < 1e-4, "returning to A must load A, not cached B");
		let (hit, cached_hit) = scenes.load(&model, None, None, false).unwrap();
		assert!(cached_hit && (hit.parts[0].size.x - 2.0).abs() < 1e-4, "settled A should cache normally");
		let _ = std::fs::remove_dir_all(&state);
	}

	/// `r-object cost --playback <file> --edits <edits>` must recognize `playback_file` as a playback
	/// (not reload the bare model file without playback for `--edits` trials).
	#[test]
	fn cost_edits_refuses_playback_file_just_like_inline_playback() {
		let state = std::env::temp_dir().join(format!("r-object-cost-playback-file-edits-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&state);
		std::fs::create_dir_all(&state).unwrap();
		let mut model = crate::scene::build::ModelBuilder::new("Model");
		model.part(&crate::scene::build::PartSpec { name: "Box".into(), size: glam::Vec3::splat(4.0), ..Default::default() });
		let rbxm = state.join("model.rbxm");
		std::fs::write(&rbxm, model.to_rbxm().unwrap()).unwrap();
		let playback_path = state.join("playback.json");
		std::fs::write(&playback_path, r#"{"time":0.5,"actions":[{"at":0.25,"target":"Model.Box","set":{"Transparency":0.5}}]}"#).unwrap();

		let gpu = crate::render::test_gpu();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(&state) });
		let renderer = Renderer::new(gpu, assets).expect("a renderer");
		let scenes = SceneCache::default();
		let mut cost = crate::cost::CostOptions {
			attribute: true,
			no_images: true,
			edits: Some(crate::cost::edits::EditsFile {
				edits: vec![crate::cost::edits::Edit::Hide { targets: vec!["Model.Box".into()], classes: Vec::new() }],
				..Default::default()
			}),
			..Default::default()
		};
		let job = Job {
			input: rbxm.display().to_string(),
			select: None,
			out: Some(state.join("out")),
			views: vec![NamedView {
				name: "front".into(),
				view: ViewRequest {
					width: 32,
					height: 32,
					msaa: 1,
					bloom: false,
					camera: CameraSpec::LookAt { eye: [0.0, 0.0, 12.0], target: [0.0; 3], fov: 50.0 },
					..Default::default()
				},
			}],
			no_png: true,
			compact_png: false,
			materials_from: None,
			lighting_from: None,
			map: None,
			playback: None,
			playback_file: Some(playback_path),
			playback_overlay: None,
			playback_time: None,
			alone: None,
			no_billboards: false,
			collision: None,
			cost: Some(std::mem::take(&mut cost)),
			relative_to: None,
			focus: None,
			frame: None,
		};
		let err = run(&renderer, &scenes, &job).expect_err("--edits with playbackFile must not silently reload bare file without playback");
		assert!(err.to_string().contains("not a playback"), "unexpected error: {err:#}");
		let _ = std::fs::remove_dir_all(&state);
	}

	/// Jobs that ask for a draw under way take its images, a job on other views draws beside it, nothing
	/// is kept past a draw, and a draw that fails fails its own job: the one that waited draws for itself.
	#[test]
	fn jobs_asking_for_a_draw_under_way_take_its_images() {
		use std::sync::atomic::{AtomicUsize, Ordering};
		use std::time::Duration;
		let drawing = Drawing::default();
		let scene = Arc::new(Scene::default());
		let key = |views: &str| -> DrawKey {
			let view = ViewRequest { camera: CameraSpec::Orbit { yaw: if views == "iso" { 45.0 } else { 0.0 }, pitch: 20.0, distance: None, padding: 0.08, target: None, fov: 70.0 }, ..Default::default() };
			DrawKey { scene: Arc::as_ptr(&scene) as usize, device: 0, assets: (0, true), local: Vec::new(), views: vec![view.key()] }
		};
		let drawn = |mark: usize| -> Drawn { (Vec::new(), RenderStats { draws: mark, ..Default::default() }) };
		let draws = AtomicUsize::new(0);
		// what a draw does: counts itself, then waits for `waiting` jobs to wait for it
		let draw = |mark: usize, waiting: usize| -> Result<Drawn> {
			draws.fetch_add(1, Ordering::SeqCst);
			let start = Instant::now();
			while drawing.waiting.load(Ordering::SeqCst) < waiting {
				assert!(start.elapsed() < Duration::from_secs(20), "{waiting} jobs never waited for the draw");
				std::thread::sleep(Duration::from_millis(2));
			}
			Ok(drawn(mark))
		};
		let under_way = || drawing.draws.lock().len();
		std::thread::scope(|scope| {
			let first = scope.spawn(|| drawing.once(key("iso"), &scene, || draw(7, 2)).unwrap());
			while under_way() == 0 {
				std::thread::sleep(Duration::from_millis(2));
			}
			// another view's draw runs beside it, and ends first
			assert_eq!(drawing.once(key("front"), &scene, || draw(9, 0)).unwrap().1.draws, 9);
			assert_eq!(under_way(), 1);
			let others = [scope.spawn(|| drawing.once(key("iso"), &scene, || draw(8, 0)).unwrap()), scope.spawn(|| drawing.once(key("iso"), &scene, || draw(8, 0)).unwrap())];
			let first = first.join().unwrap();
			assert_eq!(first.1.draws, 7);
			for other in others {
				assert!(Arc::ptr_eq(&other.join().unwrap(), &first), "a job that asked for the draw under way drew its own");
			}
		});
		assert_eq!((draws.load(Ordering::SeqCst), drawing.shared.load(Ordering::SeqCst), under_way(), drawing.waiting.load(Ordering::SeqCst)), (2, 2, 0, 0));
		// past the draw nothing is kept: the same views again are drawn again
		assert_eq!(drawing.once(key("iso"), &scene, || draw(10, 0)).unwrap().1.draws, 10);
		assert_eq!(draws.load(Ordering::SeqCst), 3);
		// a draw that fails: its job's error, and the job that waited for it draws
		std::thread::scope(|scope| {
			let failing = scope.spawn(|| {
				drawing.once(key("iso"), &scene, || {
					draw(0, 1)?;
					bail!("the GPU is full")
				})
			});
			while under_way() == 0 {
				std::thread::sleep(Duration::from_millis(2));
			}
			let waited = scope.spawn(|| drawing.once(key("iso"), &scene, || draw(11, 0)).unwrap());
			assert!(failing.join().unwrap().is_err_and(|error| error.to_string().contains("the GPU is full")));
			assert_eq!(waited.join().unwrap().1.draws, 11);
		});
		assert_eq!((drawing.shared.load(Ordering::SeqCst), under_way()), (2, 0), "a failed draw's images are no one's");
	}

	/// A job of many views holds two windows of them at most, whatever their number ([`in_windows`]): one
	/// being written and one drawn, waiting for the writer. Every view is written once, the results come
	/// back in the views' order, and an error of either side ends the job with it. (Every view's image
	/// was held until the last was drawn before.)
	#[test]
	fn a_long_job_holds_two_windows_of_views_at_most() {
		use std::sync::atomic::{AtomicUsize, Ordering};
		static HELD: AtomicUsize = AtomicUsize::new(0);
		static MOST: AtomicUsize = AtomicUsize::new(0);
		/// A drawn view: counted while it lives
		struct Image(usize);
		impl Image {
			fn new(index: usize) -> Self {
				MOST.fetch_max(HELD.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
				Self(index)
			}
		}
		impl Drop for Image {
			fn drop(&mut self) {
				HELD.fetch_sub(1, Ordering::SeqCst);
			}
		}
		const WINDOW: usize = 4;
		let draws = AtomicUsize::new(0);
		let draw = |range: std::ops::Range<usize>| -> Result<Vec<Image>> {
			draws.fetch_add(1, Ordering::SeqCst);
			Ok(range.map(Image::new).collect())
		};
		// writing takes longer than drawing: the drawn windows wait for it
		let write = |range: std::ops::Range<usize>, images: Vec<Image>| -> Result<Vec<usize>> {
			assert_eq!(range.len(), images.len());
			std::thread::sleep(std::time::Duration::from_millis(3));
			Ok(images.iter().map(|image| image.0 * 10).collect())
		};
		let written = in_windows(70, WINDOW, draw, write).unwrap();
		assert_eq!(written, (0..70).map(|index| index * 10).collect::<Vec<_>>(), "every view once, in order");
		assert_eq!(draws.load(Ordering::SeqCst), 18, "70 views in windows of four");
		assert_eq!(HELD.load(Ordering::SeqCst), 0, "nothing is held past the job");
		let most = MOST.load(Ordering::SeqCst);
		assert!(most > WINDOW && most <= 2 * WINDOW, "{most} views were held at once: a window being written and a window drawn, {} at most", 2 * WINDOW);
		// a job of one window draws and writes on its own thread, all its views at once
		MOST.store(0, Ordering::SeqCst);
		let thread = std::thread::current().id();
		let written = in_windows(
			3,
			8,
			|range| Ok(range.map(Image::new).collect::<Vec<_>>()),
			|_, images: Vec<Image>| {
				assert_eq!(std::thread::current().id(), thread);
				Ok(images.iter().map(|image| image.0).collect())
			},
		);
		assert_eq!((written.unwrap(), MOST.load(Ordering::SeqCst)), (vec![0, 1, 2], 3));
		assert!(in_windows(0, 4, |_| -> Result<()> { bail!("no view, no draw") }, |_, _| Ok(vec![0])).unwrap().is_empty());
		// a draw that fails ends the job with its error, after the windows before it were written; a write that
		// fails ends it before every window is drawn
		let wrote = AtomicUsize::new(0);
		let failed = in_windows(
			20,
			WINDOW,
			|range| {
				if range.start == 8 {
					bail!("the GPU is full");
				}
				Ok(range.map(Image::new).collect::<Vec<_>>())
			},
			|range, _| {
				wrote.fetch_add(range.len(), Ordering::SeqCst);
				Ok(vec![0; range.len()])
			},
		);
		assert!(failed.is_err_and(|error| error.to_string().contains("the GPU is full")));
		assert_eq!((wrote.load(Ordering::SeqCst), HELD.load(Ordering::SeqCst)), (8, 0));
		let drew = AtomicUsize::new(0);
		let failed = in_windows(
			400,
			WINDOW,
			|range| {
				drew.fetch_add(1, Ordering::SeqCst);
				Ok(range.map(Image::new).collect::<Vec<_>>())
			},
			|range, _| -> Result<Vec<usize>> {
				if range.start == 4 {
					bail!("the disk is full");
				}
				Ok(vec![0; range.len()])
			},
		);
		assert!(failed.is_err_and(|error| error.to_string().contains("the disk is full")));
		assert!(drew.load(Ordering::SeqCst) <= 4, "{} windows were drawn past a write that failed at the second", drew.load(Ordering::SeqCst));
		assert_eq!(HELD.load(Ordering::SeqCst), 0);
		// what a job is admitted by: the views it holds at once
		let view = |side: u32| NamedView { name: side.to_string(), view: ViewRequest { width: side, height: side, ..Default::default() } };
		let few: Vec<NamedView> = (0..8).map(|_| view(100)).collect();
		assert_eq!((view_window(8), pixels_held(&few)), (8, 80_000));
		let many: Vec<NamedView> = (0..72).map(|index| view(if index == 40 { 200 } else { 100 })).collect();
		assert_eq!((view_window(72), pixels_held(&many)), (VIEW_WINDOW, 40_000 + 7 * 10_000), "the two largest windows of a long job");
	}

	/// A job of more views than one draw takes writes each view as a job of that view alone does, file for
	/// file, with every result in the views' order ([`in_windows`]: its views drawn and written a window at a time).
	#[test]
	fn a_long_job_writes_the_views_shorter_jobs_write() {
		use crate::scene::build::{ModelBuilder, PartSpec};
		let state = std::env::temp_dir().join(format!("r-object-windows-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&state);
		std::fs::create_dir_all(&state).unwrap();
		let mut model = ModelBuilder::new("Model");
		model.part(&PartSpec { name: "Block".into(), size: Vec3::new(2.0, 3.0, 4.0), ..Default::default() });
		model.part(&PartSpec { name: "Floor".into(), cframe: glam::Affine3A::from_translation(Vec3::new(0.0, -2.0, 0.0)), size: Vec3::new(12.0, 1.0, 12.0), ..Default::default() });
		let input = state.join("model.rbxm");
		std::fs::write(&input, model.to_rbxm().unwrap()).unwrap();
		let gpu = crate::render::test_gpu();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(state.join("cache")) });
		let renderer = Renderer::new(gpu, assets).expect("a renderer");
		const VIEWS: usize = VIEWS_AT_ONCE + 3;
		let view = |index: usize| NamedView {
			name: format!("v{index}"),
			view: ViewRequest { width: 48, height: 32, ids: true, bloom: false, camera: CameraSpec::Orbit { yaw: index as f32 * 31.0, pitch: 20.0, distance: None, padding: 0.08, target: None, fov: 50.0 }, ..Default::default() },
		};
		let job = |out: &str, views: std::ops::Range<usize>| Job {
			input: input.display().to_string(),
			select: None,
			out: Some(state.join(out)),
			views: views.map(view).collect(),
			no_png: false,
			compact_png: false,
			materials_from: None,
			lighting_from: None,
			playback: None,
			playback_file: None,
			playback_overlay: None,
			playback_time: None,
			frame: None,
			focus: None,
			collision: None,
			map: None,
			cost: None,
			relative_to: None,
			alone: Some("Model.Block".into()),
			no_billboards: false,
		};
		assert!(VIEWS > view_window(VIEWS), "the long job draws in windows");
		let scenes = SceneCache::default();
		let long = run(&renderer, &scenes, &job("long", 0..VIEWS)).unwrap();
		assert_eq!(long.views.iter().map(|view| view.name.clone()).collect::<Vec<_>>(), (0..VIEWS).map(|index| format!("v{index}")).collect::<Vec<_>>());
		let visible = |out: &str| -> Vec<serde_json::Value> { serde_json::from_slice::<serde_json::Value>(&std::fs::read(state.join(out).join("visible.json")).unwrap()).unwrap()["views"].as_array().unwrap().clone() };
		let long_visible = visible("long");
		assert_eq!(long_visible.len(), VIEWS);
		for (index, shown) in long_visible.iter().enumerate() {
			let out = format!("one{index}");
			let one = run(&renderer, &scenes, &job(&out, index..index + 1)).unwrap();
			for name in [format!("v{index}.png"), format!("v{index}.ids.png"), format!("v{index}.depth.png")] {
				assert!(std::fs::read(state.join("long").join(&name)).unwrap() == std::fs::read(state.join(&out).join(&name)).unwrap(), "{name} of the long job is not the one its own job writes");
			}
			assert_eq!(long.views[index].file.as_deref(), Some(state.join("long").join(format!("v{index}.png")).as_path()));
			assert_eq!((long.views[index].camera, long.views[index].alone.map(|alone| (alone.shown, alone.whole))), (one.views[0].camera, one.views[0].alone.map(|alone| (alone.shown, alone.whole))), "view {index}");
			assert!(long.views[index].alone.is_some_and(|alone| alone.whole > 0));
			assert_eq!(*shown, visible(&out)[0], "view {index}'s visible parts");
		}
		assert_eq!((long.stats.draws > 0, long.parts), (true, 2));
		let _ = std::fs::remove_dir_all(&state);
	}

	/// `--ids` writes the ids pass's depth beside the ids, and a pixel of it gives back the world position
	/// of the surface there ([`crate::inspect::surface`]): a wall's face at a known plane far from the
	/// origin, a see-through pane in front of part of it, the sky, and a render without the depth file.
	#[test]
	fn a_pixel_gives_back_the_world_position_of_the_surface_it_shows() {
		use crate::inspect::{Rendered, Surface, at, surface};
		use crate::scene::build::{ModelBuilder, PartSpec};
		let state = std::env::temp_dir().join(format!("r-object-depth-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&state);
		std::fs::create_dir_all(&state).unwrap();
		// far from the origin, where f32 positions are coarser than around it
		let centre = Vec3::new(1200.0, 40.0, -800.0);
		let face = centre.z + 1.0;
		let aim = Vec3::new(centre.x + 1.25, centre.y - 0.5, face);
		let eye = aim + Vec3::new(6.0, 4.0, 18.0);
		let mut model = ModelBuilder::new("Model");
		model.part(&PartSpec { name: "Wall".into(), cframe: glam::Affine3A::from_translation(centre), size: Vec3::new(12.0, 8.0, 2.0), ..Default::default() });
		model.part(&PartSpec { name: "Pane".into(), cframe: glam::Affine3A::from_translation(centre + Vec3::new(-3.0, 0.0, 3.0)), size: Vec3::new(2.0, 2.0, 0.5), transparency: 0.5, ..Default::default() });
		let input = state.join("model.rbxm");
		std::fs::write(&input, model.to_rbxm().unwrap()).unwrap();
		let gpu = crate::render::test_gpu();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(state.join("cache")) });
		let renderer = Renderer::new(gpu, assets).expect("a renderer");
		// odd sides: the middle pixel's centre is on the view's axis, so it shows exactly `aim`
		let (width, height, fov) = (161u32, 121u32, 50.0f32);
		let out = state.join("out");
		let job = Job {
			input: input.display().to_string(),
			select: None,
			out: Some(out.clone()),
			views: vec![NamedView { name: "front".into(), view: ViewRequest { width, height, ids: true, bloom: false, camera: CameraSpec::LookAt { eye: eye.to_array(), target: aim.to_array(), fov }, ..Default::default() } }],
			no_png: false,
			compact_png: false,
			materials_from: None,
			lighting_from: None,
			playback: None,
			playback_file: None,
			playback_overlay: None,
			playback_time: None,
			frame: None,
			focus: None,
			collision: None,
			map: None,
			cost: None,
			relative_to: None,
			alone: None,
			no_billboards: false,
		};
		let result = run(&renderer, &SceneCache::default(), &job).unwrap();
		assert_eq!(result.views[0].depth_file.as_deref(), Some(out.join("front.depth.png").as_path()));
		let summary: serde_json::Value = serde_json::from_slice(&std::fs::read(out.join("summary.json")).unwrap()).unwrap();
		assert!(summary["views"][0]["depthFile"].as_str().is_some_and(|file| file.ends_with("front.depth.png")));

		let rendered = Rendered::open(&out).unwrap();
		let view = rendered.view(None).unwrap();
		let part_at = |x: u32, y: u32| at(&rendered, view, x, y).unwrap().0.map(|(_, part)| part.path);
		// the pixel's ray from the camera the job asked for (not the recorded one `surface` reads), up to the
		// plane `z`
		let forward = (aim - eye).as_dvec3().normalize();
		let right = forward.cross(glam::DVec3::Y).normalize();
		let up = right.cross(forward);
		let expected = |x: u32, y: u32, z: f32| {
			let tan = ((fov as f64).to_radians() * 0.5).tan();
			let ndc_x = (x as f64 + 0.5) / width as f64 * 2.0 - 1.0;
			let ndc_y = 1.0 - (y as f64 + 0.5) / height as f64 * 2.0;
			let ray = forward + right * (ndc_x * tan * width as f64 / height as f64) + up * (ndc_y * tan);
			let eye = eye.as_dvec3();
			eye + ray * ((z as f64 - eye.z) / ray.z)
		};
		// The tolerance, in studs: the depth itself is good to a few millionths here (32-bit float
		// reversed Z, about 1 part in 10^7 of the distance); what limits it is the f32 vertex transform
		// and camera at coordinates near 1200, where one step is 0.00012. 0.002 is 16 such steps.
		const TOLERANCE: f64 = 0.002;
		let check = |x: u32, y: u32, z: f32, name: &str| {
			assert!(part_at(x, y).is_some_and(|path| path.ends_with(name)), "{x},{y} shows {name}: {:?}", part_at(x, y));
			let Surface::At { position, distance } = surface(view, x, y).unwrap() else { panic!("{x},{y} has a position") };
			let (position, expected) = (glam::DVec3::from(position), expected(x, y, z));
			assert!(position.distance(expected) < TOLERANCE, "{name} at {x},{y}: {position} instead of {expected}");
			assert!((distance - expected.distance(eye.as_dvec3())).abs() < TOLERANCE, "{name} at {x},{y}: {distance} studs");
		};
		check(width / 2, height / 2, face, "Wall");
		assert!(expected(width / 2, height / 2, face).distance(aim.as_dvec3()) < 1e-6, "the middle pixel looks at the aim");
		// off the axis in both directions (the field of view and the aspect)
		check(110, 40, face, "Wall");
		check(95, 78, face, "Wall");
		// a see-through part's own face, not the wall behind it: the depth is the ids pass's
		let pane = centre + Vec3::new(-3.0, 0.0, 3.25);
		let (_, _, ids) = crate::inspect::read_ids(view.ids.as_deref().unwrap()).unwrap();
		let (x, y) = (0..width * height)
			.map(|index| (index % width, index / width))
			.find(|&(x, y)| {
				let on = expected(x, y, pane.z);
				ids[(y * width + x) as usize] > 0 && (on.x - pane.x as f64).abs() < 0.8 && (on.y - pane.y as f64).abs() < 0.8
			})
			.expect("a pixel of the pane's front face");
		check(x, y, pane.z, "Pane");
		// the sky: no part, no position
		assert_eq!((part_at(2, 2), surface(view, 2, 2).unwrap()), (None, Surface::Empty));
		assert!(surface(view, width, 0).is_err(), "outside");

		// a render made before the depth file: no position, even beside a stale depth file its
		// summary.json does not name
		let mut summary = summary;
		summary["views"][0].as_object_mut().unwrap().remove("depthFile");
		std::fs::write(out.join("summary.json"), serde_json::to_vec(&summary).unwrap()).unwrap();
		let older = Rendered::open(&out).unwrap();
		assert_eq!(surface(older.view(None).unwrap(), width / 2, height / 2).unwrap(), Surface::NoDepth);
		std::fs::remove_file(out.join("front.depth.png")).unwrap();
		std::fs::remove_file(out.join("summary.json")).unwrap();
		let bare = Rendered::open(&out).unwrap();
		assert_eq!(bare.view_names(), "front");
		assert_eq!(surface(bare.view(None).unwrap(), width / 2, height / 2).unwrap(), Surface::NoDepth);
		let _ = std::fs::remove_dir_all(&state);
	}

	/// A draw is another job's only when it is the same content read the same way: a scene whose local
	/// file was written again since the draw began, a renderer reading through other assets, or a view
	/// that differs in any number, each has a key of its own.
	#[test]
	fn a_draw_is_shared_only_for_the_same_content_and_views() {
		let state = std::env::temp_dir().join(format!("r-object-draw-key-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&state);
		std::fs::create_dir_all(&state).unwrap();
		let texture = state.join("label.png");
		let write = |pixel: [u8; 4], size: u32| std::fs::write(&texture, crate::output::encode_png(size, size, &pixel.repeat((size * size) as usize), true).unwrap()).unwrap();
		write([200, 40, 40, 255], 4);
		let uri = format!("file://{}", texture.display());
		let mut model = crate::scene::build::ModelBuilder::new("Model");
		let part = model.part(&crate::scene::build::PartSpec { class: "MeshPart", name: "Sign".into(), size: glam::Vec3::new(4.0, 4.0, 1.0), ..Default::default() });
		model.set(part, "TextureContent", rbx_dom_weak::types::Content::from_uri(uri.as_str()));
		let scene = Arc::new(scene::extract::extract(&model.into_document()));
		assert!(scene.parts.iter().any(|part| part.texture.as_deref() == Some(uri.as_str())), "the part names the local file");
		let gpu = crate::render::test_gpu();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(state.join("cache")) });
		let renderer = Renderer::new(gpu, assets.clone()).expect("a renderer");
		let views = [ViewRequest { width: 64, height: 64, ..Default::default() }];
		let key = DrawKey::of(&renderer, &scene, &views);
		assert_eq!(key.local.len(), 1, "the scene's local file, stamped: {:?}", key.local);
		assert_eq!(key, DrawKey::of(&renderer, &scene, &views), "the same job again asks for the same draw");

		// the file written again while a draw is under way: a job asking now is not that draw's
		write([40, 200, 40, 255], 8);
		let edited = DrawKey::of(&renderer, &scene, &views);
		assert_ne!(key.local, edited.local, "the file's stamp moved with its content");
		assert_ne!(key, edited);
		let drawing = Drawing::default();
		let draws = std::sync::atomic::AtomicUsize::new(0);
		let drawn = || -> Result<Drawn> {
			draws.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
			Ok((Vec::new(), RenderStats::default()))
		};
		let (hold, held) = (std::sync::Barrier::new(2), std::sync::Barrier::new(2));
		std::thread::scope(|scope| {
			let first = scope.spawn(|| {
				drawing.once(key.clone(), &scene, || {
					held.wait();
					hold.wait();
					drawn()
				})
			});
			held.wait();
			// under way on the file as it was: the job on the file as it is draws its own, at once
			drawing.once(edited.clone(), &scene, drawn).unwrap();
			assert_eq!(draws.load(std::sync::atomic::Ordering::SeqCst), 1, "it did not wait for the draw under way");
			hold.wait();
			first.join().unwrap().unwrap();
		});
		assert_eq!((draws.load(std::sync::atomic::Ordering::SeqCst), drawing.shared.load(std::sync::atomic::Ordering::SeqCst)), (2, 0));

		// other assets on the same device and caches: an offline view of the same, and a handle of its own
		let offline_view = renderer.with_assets(assets.with_offline(false));
		assert_ne!(edited, DrawKey::of(&offline_view, &scene, &views), "the same assets read online");
		let other = renderer.with_assets(r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(state.join("other-cache")) }));
		assert_ne!(edited, DrawKey::of(&other, &scene, &views), "another handle's content");
		assert_eq!(edited, DrawKey::of(&renderer.with_assets(assets.clone()), &scene, &views), "the same handle given again");

		// the views, by every number: no text of them stands in for the key
		let with = |change: &dyn Fn(&mut ViewRequest)| {
			let mut view = views[0].clone();
			change(&mut view);
			DrawKey::of(&renderer, &scene, &[view])
		};
		let changes: [&dyn Fn(&mut ViewRequest); 9] = [
			&|view| view.width = 65,
			&|view| view.camera = CameraSpec::Orbit { yaw: 30.000002, pitch: 20.0, distance: None, padding: 0.08, target: None, fov: 70.0 },
			&|view| view.camera = CameraSpec::LookAt { eye: [0.0, 0.0, -9.0], target: [0.0; 3], fov: 70.0 },
			&|view| view.background = Background::Color([0.1, 0.2, 0.3]),
			&|view| view.background = Background::Transparent,
			&|view| view.msaa = 1,
			&|view| view.ids = true,
			&|view| view.gui_scale = Some(1.5),
			&|view| view.quality = Some(10),
		];
		let mut keys = vec![edited.clone()];
		for change in changes {
			let changed = with(change);
			assert!(!keys.contains(&changed), "a changed view kept a key: {changed:?}");
			keys.push(changed);
		}
		assert_eq!(edited, with(&|_| {}));
		// a scene without local files has none to stamp
		assert!(crate::render::local_stamps(&Scene::default()).is_empty());
		let _ = std::fs::remove_dir_all(&state);
	}

	/// Calling `in_windows` from inside a Rayon thread pool (even a 1-thread pool where `write`
	/// uses Rayon parallelism) must run serially on the calling thread rather than deadlocking the
	/// synchronous channel handoff.
	#[test]
	fn in_windows_inside_rayon_pool_runs_serially_without_deadlock() {
		let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
		let written = pool.install(|| {
			let caller = std::thread::current().id();
			in_windows(
				10,
				3,
				|range| {
					assert_eq!(std::thread::current().id(), caller);
					Ok(range.collect::<Vec<_>>())
				},
				|_, items| {
					assert_eq!(std::thread::current().id(), caller);
					Ok(items.into_iter().map(|i| i * 2).collect())
				},
			)
		});
		assert_eq!(written.unwrap(), (0..10).map(|i| i * 2).collect::<Vec<_>>());
	}

	/// `ViewRequest::layers_only` is internal to cost passes and cannot be enabled via JSON input.
	#[test]
	fn view_request_json_ignores_internal_layers_only() {
		for json in [r#"{"width":64,"height":64,"layersOnly":true}"#, r#"{"width":64,"height":64,"layers_only":true}"#] {
			let view: ViewRequest = serde_json::from_str(json).unwrap();
			assert!(!view.layers_only, "JSON {json} must not enable internal layers_only");
		}
	}
}
