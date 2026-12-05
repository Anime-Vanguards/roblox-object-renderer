//! A recording drawn while it is made (roblox-ui-renderer's `play` window): [`Live`] takes what a recorder streaming a run
//! hands over after each frame (ree's `Recorder::take`: the scene's new instances, the playback's new entries, the camera's
//! new keys) and gives the scene and the camera of the latest frame.
//!
//! The rule it keeps: its scene and camera at a frame are what `ror video` draws from the written recording of the same run
//! at that frame's moment (a streaming recorder writes exactly what its takes handed over). It holds the takes as one
//! growing recording, a document and a playback, and resolves each frame from them as a clip resolves its moments
//! ([`super::playback::Playback::resolve_at`], the state applied, extracted and undone), the history's scans taken up from
//! the frame before ([`super::playback::Scans`]): the frames before are never stepped again.
//!
//! Its frames draw what a clip of the recording draws, with the same differences from a client: where the written
//! recording knows the future and the stream does not, they differ (a reference to an instance that comes later, which the
//! file holds from the start; the first frame of a recording whose camera moves on frame 1, which `ror video` draws from
//! frame 1's camera).

use std::collections::HashMap;

use anyhow::{Context, Result};
use serde::Deserialize;

use super::load::Document;
use super::playback::{Action, Motion, Playback, Scans, ViewerKey};
use super::Scene;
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
	/// The history's scans of the last frame drawn
	scans: Option<Scans>,
	/// The Lighting and the Terrain's Clouds a playback that changes them is given are given
	lit: bool,
	/// The walk's stretches kept between frames ([`super::extract::RootReuse`], as a clip keeps them), for the instances the
	/// playback touched and the takes of new instances there were when they were made (a new instance anywhere makes them
	/// anew: they hold the document's shape)
	reuse: Option<(Vec<rbx_dom_weak::types::Ref>, u64, super::extract::RootReuse)>,
	/// The takes that brought new instances so far
	grafts: u64,
	/// Leaves out the recording's `PlayerGui` (its ScreenGuis), which the host draws itself ([`Live::without_screen`])
	screen: bool,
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
		Self { document, playback, motion: HashMap::new(), camera: Vec::new(), aspect: 16.0 / 9.0, scans: None, lit: false, reuse: None, grafts: 0, screen: true }
	}

	/// Leaves the recording's ScreenGuis out (the instances and the changes in its `PlayerGui`): a host that draws the
	/// screen's GUI over the world itself (rur's `play`) spends nothing on them. The world is drawn as before (a clip drawn
	/// with `ROR_NO_GUIS=screen`).
	pub fn without_screen(mut self) -> Self {
		self.screen = false;
		self
	}

	/// The width over the height of the view the next frames are drawn at.
	pub fn set_aspect(&mut self, aspect: f32) {
		if aspect.is_finite() && aspect > 0.0 {
			self.aspect = aspect;
		}
	}

	/// Adds a take.
	pub fn push(&mut self, frame: LiveFrame<'_>) -> Result<()> {
		if let Some(bytes) = frame.scene {
			let mut fragment = super::load::read_bytes(bytes).context("a live frame's new instances")?;
			let mut parents = frame.parents.to_vec();
			if !self.screen {
				let tops: Vec<rbx_dom_weak::types::Ref> = fragment.dom.root().children().to_vec();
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
				self.document.graft(fragment, &parents)?;
				self.grafts += 1;
			}
		}
		let screen = self.screen;
		for (instance, property, named) in frame.refs.iter().filter(|(instance, ..)| screen || !in_player_gui(instance)) {
			let (Some(&instance), Some(&named)) = (super::playback::resolve(&self.document, instance)?.first(), super::playback::resolve(&self.document, named)?.first()) else {
				continue;
			};
			if let Some(instance) = self.document.dom.get_by_ref_mut(instance) {
				instance.properties.insert(property.as_str().into(), rbx_dom_weak::types::Variant::Ref(named));
				self.grafts += 1;
			}
		}
		let entries: Entries = if frame.playback.is_empty() { Entries::default() } else { serde_json::from_slice(frame.playback).context("a live frame's playback")? };
		self.playback.actions.extend(entries.actions.into_iter().filter(|action| screen || !in_player_gui(&action.target)));
		for motion in entries.motion.into_iter().filter(|motion| screen || !in_player_gui(&motion.target)) {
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
		}
		Ok(())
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
		let time = self.time();
		let profile = std::env::var_os("ROR_PROFILE").is_some();
		let started = std::time::Instant::now();
		let Self { document, playback, scans, reuse, grafts, .. } = self;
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
		let mut scene = super::extract::extract_reusing(document, &mut reuse.as_mut().expect("made above").2, &undo);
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
}
