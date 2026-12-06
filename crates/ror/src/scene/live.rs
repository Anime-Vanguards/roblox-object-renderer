//! A recording drawn while it is made (roblox-ui-renderer's `play` window): [`Live`] takes what a recorder streaming a run
//! hands over after each frame (ree's `Recorder::take`: the scene's new instances, the playback's new entries, the camera's
//! new keys) and gives the scene and the camera of the latest frame.
//!
//! The rule it keeps: its scene and camera at a frame are what `ror video` draws from the written recording of the same run
//! at that frame's moment (a streaming recorder writes exactly what its takes handed over). It holds the takes as one
//! growing recording, a document and a playback. The recording's resolution is kept from frame to frame and extended by
//! each take's entries, and a copy of the document is kept at the latest frame's state, each take setting what it changed
//! ([`super::playback::LiveState`]): a frame's work grows with what its take holds, not with the recording. What a take
//! cannot extend it by (an entry out of time order, an action whose effect reaches back) is resolved anew, as a clip
//! resolves its moments. `ROR_LIVE=anew` resolves every frame anew ([`super::playback::Playback::resolve_at`], the state
//! applied, extracted and undone, the history's scans taken up from the frame before: [`super::playback::Scans`]);
//! `ROR_LIVE_CHECK=1` does both and says where they differ.
//!
//! Its frames draw what a clip of the recording draws, with the same differences from a client: where the written
//! recording knows the future and the stream does not, they differ (a reference to an instance that comes later, which the
//! file holds from the start; the first frame of a recording whose camera moves on frame 1, which `ror video` draws from
//! frame 1's camera).

use std::collections::HashMap;

use anyhow::{Context, Result};
use rbx_dom_weak::types::Ref;
use serde::Deserialize;

use super::load::Document;
use super::playback::{Action, Changes, LiveState, Motion, Playback, Scans, ViewerKey};
use super::{Part, Scene};
use crate::render::camera::CameraSpec;
use crate::video::CameraKey;

/// What one take of a streaming recorder hands over (ree's `Streamed`, borrowed).
#[derive(Clone, Copy, Debug, Default)]
pub struct LiveFrame<'a> {
	/// The scene's new instances: a model file whose top-level instances go under `parents`, in order
	pub scene: Option<&'a [u8]>,
	/// The dotted path of the instance each top-level instance of `scene` goes under (empty: the recording's root)
	pub parents: &'a [String],
	/// Instance references to set as the file's values: (instance, property, the instance it names), each a path
	pub refs: &'a [(String, String, String)],
	/// The playback's new entries: `{"actions": [...], "motion": [...], "frames": [...]}`
	pub playback: &'a [u8],
	/// The camera's new keys (camera.json's form)
	pub camera: &'a [u8],
}

/// The playback entries of one take.
#[derive(Deserialize, Default)]
struct Entries {
	#[serde(default)]
	actions: Vec<Action>,
	#[serde(default)]
	motion: Vec<Motion>,
	#[serde(default)]
	frames: Vec<f32>,
}

/// How a live scene resolves its frames (module docs).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
	/// The resolution kept and extended take by take
	Kept,
	/// Resolved anew each frame (`ROR_LIVE=anew`)
	Anew,
	/// Both, compared (`ROR_LIVE_CHECK=1`)
	Check,
}

/// A recording drawn while it is made (module docs).
pub struct Live {
	document: Document,
	playback: Playback,
	/// Each moving target's entry in the playback's motion, by its path: the takes' keys go on its keys
	motion: HashMap<String, usize>,
	camera: Vec<CameraKey>,
	/// The width over the height of the view the frames are drawn at: the emitters a client updates are those its camera
	/// could draw ([`ViewerKey`])
	aspect: f32,
	/// The history's scans of the last frame resolved anew
	scans: Option<Scans>,
	/// The Lighting and the Terrain's Clouds a playback that changes them is given are given
	lit: bool,
	/// The walk's stretches kept between frames resolved anew ([`super::extract::RootReuse`], as a clip keeps them), for
	/// the instances the playback touched and the takes of new instances there were when they were made (a new instance
	/// anywhere makes them anew: they hold the document's shape)
	reuse: Option<(Vec<Ref>, u64, super::extract::RootReuse)>,
	/// The takes that brought new instances so far
	grafts: u64,
	/// Leaves out the recording's `PlayerGui` (its ScreenGuis), which the host draws itself ([`Live::without_screen`])
	screen: bool,
	/// The recording's resolution kept at its latest frame, the document at that frame's state and its walk
	/// ([`super::extract::kept::KeptWalk`]: the scene kept)
	kept: Option<(LiveState, Document, super::extract::kept::KeptWalk)>,
	/// The last scene resolved anew ([`Live::frame`])
	resolved_anew: Option<Scene>,
	/// What came since the frame last drawn: each new subtree's top, each reference set as the file's
	grafted: Vec<Ref>,
	file_refs: Vec<(Ref, &'static str)>,
	/// The document changed otherwise since (given a Lighting): the kept resolution is made anew
	anew: bool,
	mode: Mode,
	/// The frames drawn, and of those the ones `ROR_LIVE_CHECK` found different
	drawn: u64,
	differed: u64,
	/// The frames `ROR_LIVE_CHECK` found the kept document different in
	documents_differed: u64,
	/// The frames whose kept resolution was made anew after the first (a take it could not be extended by)
	remade: u64,
	/// Whether any take since the last [`Live::frame`] changed instances, references, actions, motion, lighting, or aspect
	dirty_since_draw: bool,
	/// Latest timestamp of any action or motion key kept in `playback`, so advancing past a future event is never called still
	max_event_at: f32,
	/// Camera bit-signature and moment of the last [`Live::frame`]
	last_drawn_camera: Option<([u32; 12], u32, Option<u32>)>,
	last_drawn_time: f32,
}

/// Bit-exact signature of a [`CameraSpec::CFrame`] (what [`Live::camera`] always returns), for change detection.
fn camera_bits(spec: &CameraSpec) -> Option<([u32; 12], u32, Option<u32>)> {
	match spec {
		CameraSpec::CFrame { components, fov, near } => Some((components.map(f32::to_bits), fov.to_bits(), near.map(f32::to_bits))),
		_ => None,
	}
}

/// Whether a recording's path is in its `PlayerGui` (the scene's root of the local player's ScreenGuis).
fn in_player_gui(path: &str) -> bool {
	path == "PlayerGui" || path.starts_with("PlayerGui.") || path.starts_with("PlayerGui[")
}

impl Default for Live {
	fn default() -> Self {
		Self::new()
	}
}

impl Live {
	/// An empty recording of play.
	pub fn new() -> Self {
		let mut document = Document::new(rbx_dom_weak::WeakDom::new(rbx_dom_weak::InstanceBuilder::new("DataModel")));
		document.play = true;
		let playback = Playback { play: true, frames: Some(Vec::new()), ..Default::default() };
		let mode = if std::env::var_os("ROR_LIVE_CHECK").is_some_and(|value| !value.is_empty() && value != "0") {
			Mode::Check
		} else if std::env::var("ROR_LIVE").is_ok_and(|value| value == "anew") {
			Mode::Anew
		} else {
			Mode::Kept
		};
		Self {
			document,
			playback,
			motion: HashMap::new(),
			camera: Vec::new(),
			aspect: 16.0 / 9.0,
			scans: None,
			lit: false,
			reuse: None,
			grafts: 0,
			screen: true,
			kept: None,
			resolved_anew: None,
			grafted: Vec::new(),
			file_refs: Vec::new(),
			anew: false,
			mode,
			drawn: 0,
			differed: 0,
			documents_differed: 0,
			remade: 0,
			dirty_since_draw: true,
			max_event_at: f32::NEG_INFINITY,
			last_drawn_camera: None,
			last_drawn_time: f32::NEG_INFINITY,
		}
	}

	/// Resolves each frame as `mode` says, whatever the environment says (tests).
	#[cfg(test)]
	fn with_mode(mut self, mode: Mode) -> Self {
		self.mode = mode;
		self
	}

	/// Leaves the recording's ScreenGuis out (the instances and the changes in its `PlayerGui`): a host that draws the
	/// screen's GUI over the world itself (rur's `play`) spends nothing on them. The world is drawn as before (a clip drawn
	/// with `ROR_NO_GUIS=screen`).
	pub fn without_screen(mut self) -> Self {
		self.screen = false;
		self.kept = None;
		self.dirty_since_draw = true;
		self
	}

	/// The width over the height of the view the next frames are drawn at.
	pub fn set_aspect(&mut self, aspect: f32) {
		if aspect.is_finite() && aspect > 0.0 && aspect.to_bits() != self.aspect.to_bits() {
			self.aspect = aspect;
			self.dirty_since_draw = true;
		}
	}

	/// Adds a take.
	pub fn push(&mut self, frame: LiveFrame<'_>) -> Result<()> {
		if let Some(bytes) = frame.scene {
			let mut fragment = super::load::read_bytes(bytes).context("a live frame's new instances")?;
			let mut parents = frame.parents.to_vec();
			if !self.screen {
				let tops: Vec<Ref> = fragment.dom.root().children().to_vec();
				let mut kept = Vec::with_capacity(parents.len());
				for (top, parent) in tops.into_iter().zip(parents) {
					let player_gui = parent.trim().is_empty() && fragment.dom.get_by_ref(top).is_some_and(|instance| instance.class == "PlayerGui");
					if player_gui || in_player_gui(&parent) {
						fragment.dom.destroy(top);
					} else {
						kept.push(parent);
					}
				}
				parents = kept;
			}
			if !parents.is_empty() {
				let tops: Vec<Ref> = fragment.dom.root().children().to_vec();
				self.document.graft(fragment, &parents)?;
				self.grafted.extend(tops);
				self.grafts += 1;
				self.dirty_since_draw = true;
			}
		}
		let screen = self.screen;
		for (instance, property, named) in frame.refs.iter().filter(|(instance, ..)| screen || !in_player_gui(instance)) {
			let (Some(&instance), Some(&named)) = (super::playback::resolve(&self.document, instance)?.first(), super::playback::resolve(&self.document, named)?.first()) else {
				continue;
			};
			if let Some(holder) = self.document.dom.get_by_ref_mut(instance) {
				holder.properties.insert(property.as_str().into(), rbx_dom_weak::types::Variant::Ref(named));
				self.file_refs.push((instance, rbx_dom_weak::ustr(property).as_str()));
				self.grafts += 1;
				self.dirty_since_draw = true;
			}
		}
		let entries: Entries = if frame.playback.is_empty() { Entries::default() } else { serde_json::from_slice(frame.playback).context("a live frame's playback")? };
		for action in entries.actions.into_iter().filter(|action| screen || !in_player_gui(&action.target)) {
			self.dirty_since_draw = true;
			self.max_event_at = self.max_event_at.max(action.at);
			self.playback.actions.push(action);
		}
		// (a rig moving in a ScreenGui's ViewportFrame is left out with its ScreenGui)
		for motion in entries.motion.into_iter().filter(|motion| screen || !in_player_gui(&motion.target)) {
			self.dirty_since_draw = true;
			for key in &motion.keys {
				self.max_event_at = self.max_event_at.max(key.at);
			}
			match self.motion.get(&motion.target) {
				Some(&index) => {
					let kept = &mut self.playback.motion[index];
					kept.keys.extend(motion.keys);
					kept.physics_from = motion.physics_from;
				}
				None => {
					self.motion.insert(motion.target.clone(), self.playback.motion.len());
					self.playback.motion.push(motion);
				}
			}
		}
		if let Some(frames) = self.playback.frames.as_mut() {
			frames.extend(entries.frames);
		}
		if !frame.camera.is_empty() {
			let keys: Vec<CameraKey> = serde_json::from_slice(frame.camera).context("a live frame's camera keys")?;
			for key in keys {
				self.playback.viewer.push(ViewerKey { at: key.at, cframe: key.cframe, fov: key.fov, aspect: self.aspect });
				self.camera.push(key);
			}
		}
		// (a playback that changes the Lighting or the Terrain's Clouds draws them from the recording's own, else ror's default:
		// job::SceneCache::give_lighting without another place's)
		if !self.lit && self.playback.touches_lighting() {
			self.document.give_lighting(None);
			self.lit = true;
			self.grafts += 1;
			self.anew = true;
			self.dirty_since_draw = true;
		}
		Ok(())
	}

	/// Whether drawing the latest frame would produce the exact same scene and camera as the last [`Live::frame`]:
	/// no new instances, references, actions, motion, camera change, future event, star twinkle step, local GUI files,
	/// or time-evolving effects (active emitters, live trails, scrolling beams). Used by live hosts (`rur` `play`) to
	/// skip redundant 3D draws on idle frames.
	pub fn is_still_since_draw(&self) -> bool {
		if self.mode != Mode::Kept || self.screen || self.drawn == 0 || self.dirty_since_draw || self.anew || !self.grafted.is_empty() || !self.file_refs.is_empty() {
			return false;
		}
		if !self.playback.tweens.is_empty() || self.playback.texture_streaming > 0.0 {
			return false;
		}
		let Some((state, applied, walk)) = self.kept.as_ref() else {
			return false;
		};
		let time = self.time();
		if !time.is_finite() || time < self.last_drawn_time || self.max_event_at > self.last_drawn_time {
			return false;
		}
		if camera_bits(&self.camera()) != self.last_drawn_camera {
			return false;
		}
		let scene = walk.scene();
		if scene.environment.twinkle_at(time) != scene.environment.twinkle_at(scene.time) {
			return false;
		}
		if !state.effects_still(applied, scene, scene.time, time) {
			return false;
		}
		if scene.guis.iter().any(|gui| {
			!gui.local_files.is_empty()
				|| gui.viewports.iter().any(|viewport| matches!(&viewport.kind, super::guis::ViewportKind::Framed(framed) if !framed.over_local_files.is_empty()))
		}) {
			return false;
		}
		true
	}

	/// The latest frame's moment, seconds after the recording's first.
	pub fn time(&self) -> f32 {
		self.playback.frames.as_ref().and_then(|frames| frames.last().copied()).unwrap_or(0.0)
	}

	/// The camera of the latest frame (the recording's camera track at its moment: `ror video --camera-track`).
	pub fn camera(&self) -> CameraSpec {
		if self.camera.is_empty() {
			return CameraSpec::CFrame { components: crate::video::default_camera_cframe(), fov: crate::render::camera::default_fov(), near: None };
		}
		crate::video::track_camera(&self.camera, self.time(), self.playback.frames.as_deref()).0
	}

	/// The scene of the latest frame, as a clip of the written recording resolves it at that frame's moment.
	pub fn scene(&mut self) -> Result<Scene> {
		self.frame().cloned()
	}

	/// [`Live::scene`], kept by the live scene (drawn from where it is: a frame's scene changes where the takes changed
	/// it, and is not copied).
	pub fn frame(&mut self) -> Result<&Scene> {
		self.drawn += 1;
		match self.mode {
			Mode::Kept => {
				self.scene_kept(None)?;
			}
			Mode::Anew => {
				let scene = self.scene_anew(None)?;
				self.dirty_since_draw = false;
				self.last_drawn_camera = camera_bits(&self.camera());
				self.last_drawn_time = self.time();
				self.resolved_anew = Some(scene);
				return Ok(self.resolved_anew.as_ref().expect("resolved above"));
			}
			Mode::Check => {
				let mut kept_document = None;
				self.scene_kept(Some(&mut kept_document))?;
				let mut anew = self.scene_anew(kept_document.as_ref())?;
				if !self.screen {
					anew.guis.retain(|gui| !matches!(gui.kind, super::guis::GuiKind::Screen(_) | super::guis::GuiKind::Chrome(_)));
				}
				let kept = &self.kept.as_ref().expect("kept above").2;
				let (a, b) = (compared(kept.scene()), compared(&anew));
				if a != b {
					self.differed += 1;
				}
				// (the first few)
				if a != b && self.differed <= 3 {
					let at = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();
					let from = at.saturating_sub(300);
					let around = |text: &str| text.get(from..(at + 300).min(text.len())).unwrap_or("").to_string();
					eprintln!(
						"live check: frame {} at {:.5}: the kept scene differs from the one resolved anew ({} of {} frames so far) at byte {at}:\n  kept: ...{}\n  anew: ...{}",
						self.drawn,
						self.time(),
						self.differed,
						self.drawn,
						around(&a),
						around(&b)
					);
				}
			}
		}
		self.dirty_since_draw = false;
		self.last_drawn_camera = camera_bits(&self.camera());
		self.last_drawn_time = self.time();
		Ok(self.kept.as_ref().expect("kept above").2.scene())
	}

	/// The frames `ROR_LIVE_CHECK` found the kept scene different in (tests).
	#[cfg(test)]
	fn differed(&self) -> u64 {
		self.differed
	}

	/// The frames `ROR_LIVE_CHECK` found the kept document different in (tests).
	#[cfg(test)]
	fn documents_differed(&self) -> u64 {
		self.documents_differed
	}

	/// The frames whose kept resolution was made anew after the first (tests).
	#[cfg(test)]
	fn remade(&self) -> u64 {
		self.remade
	}

	/// Brings the kept scene to the latest frame: the kept resolution extended by the takes since the frame before, the
	/// document set where they changed it, the walk stepped again where that reaches. With `compare`, a copy of the
	/// document at the frame's state goes there.
	fn scene_kept(&mut self, compare: Option<&mut Option<Document>>) -> Result<()> {
		let time = self.time();
		let profile = std::env::var_os("ROR_PROFILE").is_some();
		let started = std::time::Instant::now();
		let grafted = std::mem::take(&mut self.grafted);
		let file_refs = std::mem::take(&mut self.file_refs);
		let mut changes = Changes::default();
		let (grown, reason) = match (self.kept.as_mut(), self.anew) {
			(Some((state, _, _)), false) => match state.grow(&self.playback, &self.document, &grafted, &file_refs) {
				Ok(grown) => {
					let reason = grown.anew;
					(reason.is_none().then_some(grown), reason)
				}
				Err(error) => {
					self.kept = None;
					return Err(error);
				}
			},
			_ => (None, Some(if self.kept.is_none() { "first frame" } else { "the document changed" })),
		};
		let grown_at = started.elapsed();
		let applied_at;
		match grown {
			Some(grown) => {
				let (state, applied, walk) = self.kept.as_mut().expect("grown above");
				if let Err(error) = state.apply(&self.document, applied, &grown, &mut changes) {
					self.kept = None;
					return Err(error);
				}
				applied_at = started.elapsed();
				walk.update(applied, &changes);
			}
			None => {
				let scans = self.kept.take().map(|(state, _, _)| state.into_scans());
				self.remade += u64::from(scans.is_some());
				let mut applied = self.document.copy();
				let mut state = LiveState::new(&self.playback, &self.document, time, !self.screen, &mut applied)?;
				if let Some(scans) = scans {
					state.resume(scans);
				}
				applied_at = started.elapsed();
				let walk = super::extract::kept::KeptWalk::new(&applied, !self.screen);
				self.kept = Some((state, applied, walk));
				self.anew = false;
			}
		}
		let extracted_at = started.elapsed();
		let (state, applied, walk) = self.kept.as_mut().expect("kept above");
		let history = state.resolved().apply_history_timed(applied, walk.scene_mut());
		let history_at = started.elapsed();
		if let Some(compare) = compare {
			*compare = Some(applied.copy());
		}
		if profile {
			let ms = |duration: std::time::Duration| duration.as_secs_f64() * 1000.0;
			eprintln!(
				"profile: live kept {:.2} ms: grow {:.2}, apply {:.2}, extract {:.2}, history {:.2} [before {:.2}, particles {:.2} in {} steps, after {:.2}] ({} actions, {} motion tracks; {} props, {} parents, {} came; {} stepped, {} moved in{}{})",
				ms(started.elapsed()),
				ms(grown_at),
				ms(applied_at - grown_at),
				ms(extracted_at - applied_at),
				ms(history_at - extracted_at),
				history.before_ms,
				history.particle_ms,
				history.particle_substeps,
				history.after_ms,
				self.playback.actions.len(),
				self.playback.motion.len(),
				changes.props.len(),
				changes.parents.len(),
				changes.came.len(),
				walk.stepped,
				walk.moved,
				if reason.is_some() { ", anew: " } else { "" },
				reason.unwrap_or("")
			);
		}
		Ok(())
	}

	/// [`Live::scene`] resolved anew at the latest frame. With `compare`, the document's state at the frame is checked
	/// against it.
	fn scene_anew(&mut self, compare: Option<&Document>) -> Result<Scene> {
		let time = self.time();
		let profile = std::env::var_os("ROR_PROFILE").is_some();
		let started = std::time::Instant::now();
		let Self { document, playback, scans, reuse, grafts, documents_differed, .. } = self;
		let mut resolved = playback.resolve_at(document, time)?;
		let resolved_at = started.elapsed();
		if let Some(kept) = scans.take() {
			resolved.resume(kept);
		}
		// (made on the file's state, before the moment's: video.rs Builder::scene_checked)
		let touched = resolved.touched();
		if reuse.as_ref().is_none_or(|(kept, made_at, _)| *kept != touched || made_at != grafts) {
			let made = super::extract::RootReuse::new(document, &touched);
			*reuse = Some((touched, *grafts, made));
		}
		let reused_at = started.elapsed();
		let undo = resolved.apply_state(document)?;
		let applied_at = started.elapsed();
		if let Some(compare) = compare
			&& let Some(difference) = differs(document, compare)
		{
			*documents_differed += 1;
			eprintln!("live check: at {time:.5}: the kept document differs from the state resolved anew: {difference}");
		}
		// (checked, the whole walk: a RootReuse walks a stretch where the file has it, not where a parent action puts it)
		let mut scene = if compare.is_some() { super::extract::extract(document) } else { super::extract::extract_reusing(document, &mut reuse.as_mut().expect("made above").2, &undo) };
		let extracted_at = started.elapsed();
		resolved.apply_history(document, &mut scene);
		let history_at = started.elapsed();
		undo.restore(document);
		*scans = Some(resolved.into_scans());
		if profile {
			let ms = |duration: std::time::Duration| duration.as_secs_f64() * 1000.0;
			eprintln!(
				"profile: live scene {:.1} ms: resolve {:.1}, reuse {:.1}, state {:.1}, extract {:.1}, history {:.1}, restore {:.1} ({} actions, {} motion tracks, {} instances)",
				ms(started.elapsed()),
				ms(resolved_at),
				ms(reused_at - resolved_at),
				ms(applied_at - reused_at),
				ms(extracted_at - applied_at),
				ms(history_at - extracted_at),
				ms(started.elapsed() - history_at),
				playback.actions.len(),
				playback.motion.len(),
				document.dom.descendants().count()
			);
		}
		Ok(scene)
	}

	/// The recording so far: its document (the file's state) and its playback.
	pub fn recording(&self) -> (&Document, &Playback) {
		(&self.document, &self.playback)
	}
}

/// A scene as text to compare, its lineage in name order (a HashMap's own order differs from map to map).
fn compared(scene: &Scene) -> String {
	use std::fmt::Write;
	let lineage: std::collections::BTreeMap<_, _> = scene.lineage.iter().collect();
	// (a name tag tests its occluders as a set: guis.rs NameTag)
	let mut guis = scene.guis.clone();
	for gui in &mut guis {
		if let super::guis::GuiKind::NameTag(tag) = &mut gui.kind {
			let mut occluders: Vec<String> = tag.occluders.iter().map(|occluder| format!("{occluder:?}")).collect();
			occluders.sort();
			tag.occluders = std::sync::Arc::new(Vec::new());
			gui.path.push_str(&format!(" occluders {occluders:?}"));
		}
	}
	// (a skeleton's bones as a set: a map's order is its own)
	let parts: Vec<_> = scene
		.parts
		.iter()
		.map(|part| {
			let bones = part.skeleton.as_ref().map(|skeleton| (skeleton.bones.iter().collect::<std::collections::BTreeMap<_, _>>(), skeleton.face));
			let mut part = Part::clone(part);
			part.skeleton = None;
			(part, bones)
		})
		.collect();
	let mut text = String::new();
	let _ = write!(text, "{:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {lineage:?}", parts, scene.lights, scene.beams, scene.highlights, scene.kept_glass, scene.particles, scene.trails, guis, scene.skipped_guis, scene.environment, scene.materials, scene.warnings);
	let _ = write!(text, " {:?} {:?} {:?} {:?}", scene.live, scene.setting, scene.time, scene.play);
	text
}

/// Where two documents of the same referents differ: an instance's parent, children's order or a property; None when
/// they do not.
fn differs(a: &Document, b: &Document) -> Option<String> {
	for instance in a.dom.descendants() {
		let referent = instance.referent();
		let Some(other) = b.dom.get_by_ref(referent) else {
			return Some(format!("{} is not in the kept document", a.path_of(referent)));
		};
		if instance.parent() != other.parent() {
			return Some(format!("{}: parent {:?}, kept {:?}", a.path_of(referent), instance.parent(), other.parent()));
		}
		if instance.children() != other.children() {
			return Some(format!("{}: children {:?}, kept {:?}", a.path_of(referent), instance.children(), other.children()));
		}
		for (name, value) in &instance.properties {
			if other.properties.get(name) != Some(value) {
				return Some(format!("{}.{name}: {value:?}, kept {:?}", a.path_of(referent), other.properties.get(name)));
			}
		}
		for name in other.properties.keys() {
			if !instance.properties.contains_key(name) {
				return Some(format!("{}.{name}: none, kept {:?}", a.path_of(referent), other.properties.get(name)));
			}
		}
	}
	if a.roots != b.roots {
		return Some("the roots".into());
	}
	None
}

#[cfg(test)]
mod tests {
	use rbx_dom_weak::types::{CFrame, Matrix3, Vector3};
	use rbx_dom_weak::{InstanceBuilder, WeakDom};

	use super::{Live, LiveFrame};
	use crate::scene::{Playback, Scene, load};

	/// An rbxm of `roots` (built under a model's root, in order).
	fn model(roots: Vec<InstanceBuilder>) -> Vec<u8> {
		let mut dom = WeakDom::new(InstanceBuilder::new("DataModel"));
		let root = dom.root_ref();
		let refs: Vec<_> = roots.into_iter().map(|builder| dom.insert(root, builder)).collect();
		let mut bytes = Vec::new();
		rbx_binary::to_writer(&mut bytes, &dom, &refs).unwrap();
		bytes
	}

	fn mover() -> InstanceBuilder {
		let emitter = InstanceBuilder::new("ParticleEmitter").with_name("Sparks").with_property("Enabled", false).with_property("Rate", 30.0f32);
		InstanceBuilder::new("Part")
			.with_name("Mover")
			.with_property("Anchored", true)
			.with_property("Size", Vector3::new(2.0, 2.0, 2.0))
			.with_property("CFrame", CFrame::new(Vector3::new(0.0, 5.0, 0.0), Matrix3::identity()))
			.with_child(InstanceBuilder::new("Attachment").with_name("Tip"))
			.with_child(emitter)
	}

	fn late() -> InstanceBuilder {
		InstanceBuilder::new("Part").with_name("Late").with_property("Anchored", true).with_property("Transparency", 1.0f32).with_property("CFrame", CFrame::new(Vector3::new(4.0, 2.0, 0.0), Matrix3::identity()))
	}

	/// The moment of frame `n` as a recording writes it.
	fn at(frame: u32) -> f64 {
		((frame as f64 / 60.0) * 1e5).round() / 1e5
	}

	/// What each take of the stream adds: (new roots, actions, motion), frame by frame.
	fn take(frame: u32) -> (Vec<InstanceBuilder>, Vec<serde_json::Value>, Vec<serde_json::Value>) {
		let t = at(frame);
		let mut roots = Vec::new();
		let mut actions = Vec::new();
		let mut motion = Vec::new();
		if frame == 0 {
			roots.push(mover());
		}
		if frame >= 1 {
			let x = frame as f64 * 0.5;
			motion.push(serde_json::json!({"keys": [{"at": t, "cframe": [x, 5.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]}], "target": "Mover"}));
		}
		if frame == 3 {
			actions.push(serde_json::json!({"at": t, "class": "ParticleEmitter", "enabled": true, "target": "Mover.Sparks"}));
		}
		if frame == 5 {
			roots.push(late());
			actions.push(serde_json::json!({"at": t, "set": {"Transparency": 0.0}, "target": "Late"}));
		}
		(roots, actions, motion)
	}

	/// A scene as text without what differs between two loads of the same file (referents) or between runs (map order), and
	/// without where a chrome was read (its `Origin`, which compares equal to any other: a live scene's holds the frames so
	/// far, the written recording's all of them).
	fn text(mut scene: Scene) -> String {
		scene.lineage.clear();
		let text = format!("{scene:?}");
		let mut out = String::with_capacity(text.len());
		let mut rest = text.as_str();
		while let Some(found) = rest.find("Ref(Some(") {
			out.push_str(&rest[..found]);
			out.push_str("Ref(Some)");
			let after = &rest[found + "Ref(Some(".len()..];
			let end = after.find("))").map_or(after.len(), |end| end + 2);
			rest = &after[end..];
		}
		out.push_str(rest);
		while let Some(found) = out.find("origin: Origin(") {
			let open = found + "origin: Origin".len();
			let mut depth = 0;
			let close = out[open..]
				.char_indices()
				.find(|&(_, c)| {
					depth += match c {
						'(' | '[' | '{' => 1,
						')' | ']' | '}' => -1,
						_ => 0,
					};
					depth == 0
				})
				.map_or(out.len(), |(at, _)| open + at + 1);
			out.replace_range(found..close, "origin");
		}
		out
	}

	#[test]
	fn a_live_scene_without_the_screen_leaves_the_player_gui_out() {
		let mut live = Live::new().without_screen();
		let gui = InstanceBuilder::new("PlayerGui").with_name("PlayerGui").with_child(InstanceBuilder::new("ScreenGui").with_name("Hud"));
		let scene = model(vec![mover(), gui]);
		let parents = [String::new(), String::new()];
		let playback = serde_json::to_vec(&serde_json::json!({
			"actions": [{"at": 0.0, "set": {"Enabled": false}, "target": "PlayerGui.Hud"}, {"at": 0.0, "set": {"Transparency": 0.5}, "target": "Mover"}],
			"motion": [],
			"frames": [0.0]
		}))
		.unwrap();
		live.push(LiveFrame { scene: Some(&scene), parents: &parents, refs: &[], playback: &playback, camera: b"[]" }).unwrap();
		// a ScreenGui that comes later, under the PlayerGui already handed over
		let later = model(vec![InstanceBuilder::new("ScreenGui").with_name("Later")]);
		live.push(LiveFrame { scene: Some(&later), parents: &["PlayerGui".to_string()], refs: &[], playback: b"{\"frames\":[0.01667]}", camera: b"[]" }).unwrap();
		let (document, playback) = live.recording();
		assert!(document.dom.descendants().all(|instance| instance.class != "PlayerGui" && instance.class != "ScreenGui"));
		assert_eq!(playback.actions.len(), 1);
		assert_eq!(playback.actions[0].target, "Mover");
		assert!(live.scene().is_ok());
	}

	/// A rig moving in a ViewportFrame of a ScreenGui: its motion is left out with the PlayerGui it moves in, as its
	/// actions are (a track kept would move an instance the scene does not hold).
	#[test]
	fn a_live_scene_without_the_screen_leaves_a_rig_moving_in_the_player_gui_out() {
		let mut live = Live::new().without_screen();
		let rig = InstanceBuilder::new("Model").with_name("Rig").with_child(InstanceBuilder::new("Part").with_name("Torso").with_property("CFrame", CFrame::new(Vector3::new(0.0, 0.0, 0.0), Matrix3::identity())));
		let world_model = InstanceBuilder::new("WorldModel").with_name("WorldModel").with_child(rig);
		let viewport = InstanceBuilder::new("ViewportFrame").with_name("ViewportFrame").with_child(world_model);
		let gui = InstanceBuilder::new("PlayerGui").with_name("PlayerGui").with_child(InstanceBuilder::new("ScreenGui").with_name("Rewards").with_child(viewport));
		let scene = model(vec![mover(), gui]);
		let parents = [String::new(), String::new()];
		let key = |x: f64| serde_json::json!([x, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]);
		let playback = serde_json::to_vec(&serde_json::json!({
			"motion": [{"keys": [{"at": 0.0, "cframe": key(0.0)}], "target": "PlayerGui.Rewards.ViewportFrame.WorldModel.Rig.Torso"}, {"keys": [{"at": 0.0, "cframe": key(1.0)}], "target": "Mover"}],
			"frames": [0.0]
		}))
		.unwrap();
		live.push(LiveFrame { scene: Some(&scene), parents: &parents, refs: &[], playback: &playback, camera: b"[]" }).unwrap();
		let more = serde_json::to_vec(&serde_json::json!({"motion": [{"keys": [{"at": 0.01667, "cframe": key(2.0)}], "target": "PlayerGui.Rewards.ViewportFrame.WorldModel.Rig.Torso"}], "frames": [0.01667]})).unwrap();
		live.push(LiveFrame { scene: None, parents: &[], refs: &[], playback: &more, camera: b"[]" }).unwrap();
		let (_, playback) = live.recording();
		assert_eq!(playback.motion.len(), 1);
		assert_eq!(playback.motion[0].target, "Mover");
		assert!(live.scene().is_ok());
	}

	#[test]
	fn a_live_scene_is_the_written_recording_at_each_frame() {
		const FRAMES: u32 = 40;
		let mut live = Live::new();
		let (mut all_actions, mut keys) = (Vec::new(), Vec::new());
		for frame in 0..FRAMES {
			let (roots, actions, motion) = take(frame);
			let scene = (!roots.is_empty()).then(|| model(roots));
			let parents: Vec<String> = scene.iter().map(|_| String::new()).collect();
			let playback = serde_json::to_vec(&serde_json::json!({"actions": actions, "motion": motion, "frames": [at(frame)]})).unwrap();
			all_actions.extend(actions);
			keys.extend(motion.iter().flat_map(|entry| entry["keys"].as_array().unwrap().clone()));
			live.push(LiveFrame { scene: scene.as_deref(), parents: &parents, refs: &[], playback: &playback, camera: b"[]" }).unwrap();
			let drawn = live.scene().unwrap();
			// the written recording: every instance in one file, the playback whole, resolved at this frame
			let mut document = load::read_bytes(&model(vec![mover(), late()])).unwrap();
			document.play = true;
			let written = serde_json::json!({"actions": all_actions, "motion": [{"keys": keys, "target": "Mover"}], "frames": (0..FRAMES).map(at).collect::<Vec<_>>(), "play": true});
			let playback: Playback = serde_json::from_value(written).unwrap();
			// (the written file holds the late part from the start, hidden: a live scene before it came draws it nowhere either)
			let time = at(frame) as f32;
			let resolved = playback.resolve_at(&document, time).unwrap();
			let undo = resolved.apply_state(&mut document).unwrap();
			let mut whole = crate::scene::extract::extract(&document);
			resolved.apply_history(&document, &mut whole);
			undo.restore(&mut document);
			if frame >= 5 {
				assert_eq!(text(drawn), text(whole), "frame {frame}");
			} else {
				// (before it came, the written file's late part is a hidden part the live scene does not have)
				let mut whole = whole;
				whole.parts.retain(|part| part.transparency < 1.0);
				let mut drawn = drawn;
				drawn.parts.retain(|part| part.transparency < 1.0);
				assert_eq!(text(drawn), text(whole), "frame {frame}");
			}
		}
	}

	/// A small random stream, the same for a seed: a rig walking and holding still, a trail and an emitter on it, effects
	/// switched under a model that new parts keep coming into, a model parented out of the world and back and into a
	/// folder, parts parented into a folder in another order than they first moved, beams given their attachments later
	/// by reference, Explosions, two frames in a take at times.
	struct Stream {
		seed: u64,
		frame: u32,
		parts: u32,
		beams: u32,
	}

	/// A take: new roots (with their parents' paths), references, playback entries, camera keys
	type Take = (Vec<(InstanceBuilder, String)>, Vec<(String, String, String)>, serde_json::Value, serde_json::Value);

	impl Stream {
		fn next(&mut self) -> u64 {
			self.seed = self.seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
			self.seed >> 33
		}

		fn chance(&mut self, percent: u64) -> bool {
			self.next() % 100 < percent
		}

		fn world() -> InstanceBuilder {
			let body = InstanceBuilder::new("Part")
				.with_name("Body")
				.with_property("Size", Vector3::new(2.0, 2.0, 2.0))
				.with_property("CFrame", CFrame::new(Vector3::new(0.0, 3.0, 0.0), Matrix3::identity()))
				.with_child(InstanceBuilder::new("Attachment").with_name("A0").with_property("CFrame", CFrame::new(Vector3::new(0.0, 1.0, 0.0), Matrix3::identity())))
				.with_child(InstanceBuilder::new("Attachment").with_name("A1").with_property("CFrame", CFrame::new(Vector3::new(0.0, -1.0, 0.0), Matrix3::identity())))
				.with_child(InstanceBuilder::new("ParticleEmitter").with_name("Sparks").with_property("Enabled", false).with_property("Rate", 40.0f32))
				.with_child(InstanceBuilder::new("PointLight").with_name("Lamp").with_property("Enabled", false));
			let rig = InstanceBuilder::new("Model").with_name("Rig").with_child(body);
			let core = InstanceBuilder::new("Part")
				.with_name("Core")
				.with_property("CFrame", CFrame::new(Vector3::new(6.0, 2.0, 0.0), Matrix3::identity()))
				.with_child(InstanceBuilder::new("ParticleEmitter").with_name("Glow").with_property("Rate", 15.0f32))
				.with_child(InstanceBuilder::new("Fire").with_name("Flame").with_property("Enabled", false));
			let fx = InstanceBuilder::new("Model").with_name("Fx").with_child(core);
			let pad = InstanceBuilder::new("Part").with_name("Pad").with_property("Size", Vector3::new(8.0, 1.0, 8.0)).with_property("CFrame", CFrame::new(Vector3::new(0.0, 0.0, 0.0), Matrix3::identity()));
			let crates = (0..3).map(|index| InstanceBuilder::new("Part").with_name(format!("Crate{index}")).with_property("CFrame", CFrame::new(Vector3::new(-4.0 - index as f32 * 2.0, 1.0, 3.0), Matrix3::identity())));
			InstanceBuilder::new("Folder").with_name("World").with_child(rig).with_child(fx).with_child(pad).with_children(crates).with_child(InstanceBuilder::new("Folder").with_name("Store"))
		}

		/// The next take: new roots (with their parents' paths), references, playback entries, camera keys.
		fn take(&mut self) -> Take {
			let mut roots = Vec::new();
			let mut refs = Vec::new();
			let mut actions = Vec::new();
			let mut motion = Vec::new();
			let mut frames = Vec::new();
			let mut camera = Vec::new();
			if self.frame == 0 {
				roots.push((Self::world(), String::new()));
			}
			let count = if self.frame > 0 && self.chance(20) { 2 } else { 1 };
			for _ in 0..count {
				let frame = self.frame;
				self.frame += 1;
				let t = at(frame);
				frames.push(t);
				let x = (frame as f64 * 0.3).sin() * 4.0;
				camera.push(serde_json::json!({"at": t, "cframe": [x, 6.0, 14.0, 1.0, 0.0, 0.0, 0.0, 0.94, 0.33, 0.0, -0.33, 0.94], "fov": 70.0}));
				// the rig walks, or holds still (no key) for a while
				if frame == 0 || self.chance(70) {
					let y = 3.0 + (frame % 7) as f64 * 0.1;
					motion.push(serde_json::json!({"keys": [{"at": t, "cframe": [x, y, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]}], "target": "World.Rig.Body"}));
				}
				if self.chance(30) {
					actions.push(serde_json::json!({"at": t, "set": {"Transparency": (self.next() % 10) as f64 / 10.0}, "target": "World.Pad"}));
				}
				if self.chance(15) {
					actions.push(serde_json::json!({"at": t, "enabled": self.chance(50), "target": "World.Fx"}));
				}
				if self.chance(15) {
					actions.push(serde_json::json!({"at": t, "class": "ParticleEmitter", "enabled": self.chance(60), "target": "World.Rig.Body.Sparks"}));
				}
				if self.chance(10) {
					actions.push(serde_json::json!({"at": t, "emit": 1 + self.next() % 5, "target": "World.Rig.Body.Sparks"}));
				}
				if self.chance(8) {
					actions.push(serde_json::json!({"at": t, "set": {"Enabled": self.chance(50)}, "target": "World.Rig.Body.Lamp"}));
				}
				if self.chance(6) {
					let to = ["", "World", "World.Store"][(self.next() % 3) as usize];
					actions.push(serde_json::json!({"at": t, "parent": to, "target": "World.Fx"}));
				}
				if self.chance(6) {
					let index = self.next() % 3;
					let to = ["World.Store", "World", ""][(self.next() % 3) as usize];
					actions.push(serde_json::json!({"at": t, "parent": to, "target": format!("World.Crate{index}")}));
				}
				if self.chance(10) {
					// a new part with its emitter under the switched model, after its switches
					let name = format!("P{}", self.parts);
					self.parts += 1;
					let part = InstanceBuilder::new("Part")
						.with_name(name.clone())
						.with_property("CFrame", CFrame::new(Vector3::new(6.0, 4.0 + self.parts as f32, 0.0), Matrix3::identity()))
						.with_child(InstanceBuilder::new("ParticleEmitter").with_name("Puff").with_property("Rate", 8.0f32));
					roots.push((part, "World.Fx".into()));
					if self.chance(50) {
						actions.push(serde_json::json!({"at": t, "set": {"Color": [0.2, 0.4, 0.9]}, "target": format!("World.Fx.{name}")}));
					}
				}
				if self.chance(5) {
					let name = format!("Boom{}", self.parts);
					self.parts += 1;
					roots.push((InstanceBuilder::new("Explosion").with_name(name), "World".into()));
				}
				if self.chance(6) {
					// a model with an emitter that appears now: the recorder hides it from the start (out of the world at 0)
					// and shows it at its frame, in one take
					let name = format!("Prop{}", self.parts);
					self.parts += 1;
					let base = InstanceBuilder::new("Part")
						.with_name("Base")
						.with_property("CFrame", CFrame::new(Vector3::new(-6.0, 1.0 + self.parts as f32, -3.0), Matrix3::identity()))
						.with_child(InstanceBuilder::new("ParticleEmitter").with_name("Dust").with_property("Rate", 12.0f32));
					roots.push((InstanceBuilder::new("Model").with_name(name.clone()).with_child(base), "World".into()));
					actions.push(serde_json::json!({"at": 0.0, "parent": "", "target": format!("World.{name}")}));
					actions.push(serde_json::json!({"at": t, "parent": "World", "target": format!("World.{name}")}));
				}
				if self.chance(6) {
					let name = format!("Beam{}", self.beams);
					self.beams += 1;
					roots.push((InstanceBuilder::new("Beam").with_name(name.clone()).with_property("Width0", 0.5f32).with_property("Width1", 0.5f32), "World.Rig.Body".into()));
					refs.push((format!("World.Rig.Body.{name}"), "Attachment0".into(), "World.Rig.Body.A0".into()));
					refs.push((format!("World.Rig.Body.{name}"), "Attachment1".into(), "World.Fx.Core".into()));
				}
			}
			// (the recorder hands over a take's actions record by record, not in time order)
			if actions.len() > 1 && self.chance(50) {
				actions.reverse();
			}
			let playback = serde_json::json!({"actions": actions, "motion": motion, "frames": frames});
			(roots, refs, playback, serde_json::Value::Array(camera))
		}
	}

	/// What a recorder hides from the start as it appears later (parented out of the world at 0 and back at its frame, in
	/// the take it came in) extends the kept resolution, after other actions and parentings, and draws what resolving anew
	/// draws.
	#[test]
	fn what_came_hidden_from_the_start_extends_the_kept_resolution() {
		let mut live = Live::new().with_mode(super::Mode::Check);
		let mut frame = 0;
		for index in 0..12 {
			let t = at(frame);
			let mut roots = Vec::new();
			let mut actions = vec![
				serde_json::json!({"at": t, "set": {"Transparency": (index % 3) as f64 / 4.0}, "target": "World.Pad"}),
				serde_json::json!({"at": t, "parent": (["World.Store", "World"][index % 2]), "target": "World.Crate1"}),
			];
			if index == 0 {
				roots.push((Stream::world(), String::new()));
			} else if index % 3 == 0 {
				let name = format!("Prop{index}");
				let base = InstanceBuilder::new("Part")
					.with_name("Base")
					.with_property("CFrame", CFrame::new(Vector3::new(-6.0, 1.0, -3.0), Matrix3::identity()))
					.with_child(InstanceBuilder::new("ParticleEmitter").with_name("Dust").with_property("Rate", 12.0f32));
				roots.push((InstanceBuilder::new("Model").with_name(name.clone()).with_child(base), "World".into()));
				actions.push(serde_json::json!({"at": 0.0, "parent": "", "target": format!("World.{name}")}));
				actions.push(serde_json::json!({"at": t, "parent": "World", "target": format!("World.{name}")}));
			}
			frame += 1;
			let parents: Vec<String> = roots.iter().map(|(_, parent)| parent.clone()).collect();
			let scene = (!roots.is_empty()).then(|| model(roots.into_iter().map(|(root, _)| root).collect()));
			let playback = serde_json::to_vec(&serde_json::json!({"actions": actions, "frames": [t]})).unwrap();
			live.push(LiveFrame { scene: scene.as_deref(), parents: &parents, refs: &[], playback: &playback, camera: b"[]" }).unwrap();
			live.scene().unwrap();
		}
		assert_eq!((live.differed(), live.documents_differed(), live.remade()), (0, 0, 0));
		// (an earlier action on what was there before is still made anew)
		let t = at(frame);
		let actions = serde_json::json!([{"at": 0.0, "parent": "", "target": "World.Crate2"}]);
		let playback = serde_json::to_vec(&serde_json::json!({"actions": actions, "frames": [t]})).unwrap();
		live.push(LiveFrame { scene: None, parents: &[], refs: &[], playback: &playback, camera: b"[]" }).unwrap();
		live.scene().unwrap();
		assert_eq!((live.differed(), live.documents_differed(), live.remade()), (0, 0, 1));
	}

	#[test]
	fn live_is_still_since_draw_tracks_camera_actions_and_effects() {
		let mut live = Live::new().without_screen();
		assert!(!live.is_still_since_draw(), "not still before the first draw");
		let cam = |x: f64, at: f64| serde_json::to_vec(&serde_json::json!([{"at": at, "cframe": [x, 5.0, 12.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0], "fov": 70.0}])).unwrap();
		let scene_bytes = model(vec![mover()]);
		let pb0 = serde_json::to_vec(&serde_json::json!({"frames": [0.0]})).unwrap();
		live.push(LiveFrame { scene: Some(&scene_bytes), parents: &[String::new()], refs: &[], playback: &pb0, camera: &cam(0.0, 0.0) }).unwrap();
		assert!(!live.is_still_since_draw());
		live.frame().unwrap();
		assert!(live.is_still_since_draw(), "still right after drawing a static scene");

		// Advancing frame with identical camera and no world deltas stays still.
		let pb1 = serde_json::to_vec(&serde_json::json!({"frames": [at(1)]})).unwrap();
		live.push(LiveFrame { scene: None, parents: &[], refs: &[], playback: &pb1, camera: &cam(0.0, at(1)) }).unwrap();
		assert!(live.is_still_since_draw(), "identical camera key and empty delta stays still");

		// PlayerGui-only actions are filtered out by `without_screen`, so the 3D world remains still.
		let pb_gui = serde_json::to_vec(&serde_json::json!({"actions": [{"at": at(2), "set": {"Visible": false}, "target": "PlayerGui.Hud"}], "frames": [at(2)]})).unwrap();
		live.push(LiveFrame { scene: None, parents: &[], refs: &[], playback: &pb_gui, camera: &cam(0.0, at(2)) }).unwrap();
		assert!(live.is_still_since_draw(), "PlayerGui-only action does not dirty the 3D world");

		// Moving the camera breaks stillness until redrawn.
		let pb3 = serde_json::to_vec(&serde_json::json!({"frames": [at(3)]})).unwrap();
		live.push(LiveFrame { scene: None, parents: &[], refs: &[], playback: &pb3, camera: &cam(1.0, at(3)) }).unwrap();
		assert!(!live.is_still_since_draw(), "camera move breaks stillness");
		live.frame().unwrap();
		assert!(live.is_still_since_draw(), "still again after redrawing");

		// Enabling a particle emitter via timeline action breaks stillness on subsequent frames even with empty takes.
		let pb4 = serde_json::to_vec(&serde_json::json!({"actions": [{"at": at(4), "class": "ParticleEmitter", "enabled": true, "target": "Mover.Sparks"}], "frames": [at(4)]})).unwrap();
		live.push(LiveFrame { scene: None, parents: &[], refs: &[], playback: &pb4, camera: &cam(1.0, at(4)) }).unwrap();
		assert!(!live.is_still_since_draw());
		live.frame().unwrap();
		let pb5 = serde_json::to_vec(&serde_json::json!({"frames": [at(5)]})).unwrap();
		live.push(LiveFrame { scene: None, parents: &[], refs: &[], playback: &pb5, camera: &cam(1.0, at(5)) }).unwrap();
		assert!(!live.is_still_since_draw(), "active ParticleEmitter is never still when time advances");
	}

	#[test]
	fn a_kept_live_scene_is_the_scene_resolved_anew_at_each_frame() {
		for seed in [1u64, 7, 42, 1234] {
			let mut live = Live::new().with_mode(super::Mode::Check);
			let mut stream = Stream { seed, frame: 0, parts: 0, beams: 0 };
			while stream.frame < 150 {
				let (roots, refs, playback, camera) = stream.take();
				let parents: Vec<String> = roots.iter().map(|(_, parent)| parent.clone()).collect();
				let scene = (!roots.is_empty()).then(|| model(roots.into_iter().map(|(root, _)| root).collect()));
				let playback = serde_json::to_vec(&playback).unwrap();
				let camera = serde_json::to_vec(&camera).unwrap();
				live.push(LiveFrame { scene: scene.as_deref(), parents: &parents, refs: &refs, playback: &playback, camera: &camera }).unwrap();
				live.scene().unwrap();
			}
			assert_eq!((live.differed(), live.documents_differed()), (0, 0), "seed {seed}");
		}
	}
}
