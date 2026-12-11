//! Typed live-frame delta ingestion for zero-copy streaming from `r_engine::record::Recorder::take_typed`
//! into `r_object::scene::live::Live` without `.rbxm` or JSON serialization.
//!
//! Kill switch: `R_OBJECT_LIVE_TYPED_DELTA=0` disables typed delta ingestion and falls back to serialized
//! `LiveFrame` takes.

use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;

use anyhow::Result;
use rbx_dom_weak::types::{Ref, Variant};
use rbx_dom_weak::{InstanceBuilder, Ustr};
use serde_json::{Value as Json, json};

use super::load::Document;
use super::playback::{Action, Emit, MotionKey};
use crate::video::CameraKey;

/// `R_OBJECT_LIVE_TYPED_DELTA=0` disables typed delta ingestion and falls back to serialized takes.
pub fn enabled() -> bool {
	static ENABLED: OnceLock<bool> = OnceLock::new();
	*ENABLED.get_or_init(|| std::env::var("R_OBJECT_LIVE_TYPED_DELTA").ok().as_deref().map(str::trim) != Some("0"))
}

/// Whether a recording's path is in its `PlayerGui` (ScreenGuis omitted when `screen == false`).
#[inline]
pub fn in_player_gui(path: &str) -> bool {
	path == "PlayerGui" || path.starts_with("PlayerGui.") || path.starts_with("PlayerGui[")
}

/// A scene folder root created on its first appearance (`~Lighting`, `PlayerGui`, `~Players`, `~Teams`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TypedDeltaFolder {
	pub class_name: &'static str,
	pub name: &'static str,
}

/// A new instance entering the live scene with its stable `record_id`.
#[derive(Debug)]
pub struct TypedDeltaInstance {
	pub record_id: u32,
	pub parent_record: Option<u32>,
	pub parent_folder: Option<&'static str>,
	pub create_folder: Option<TypedDeltaFolder>,
	pub class_name: String,
	pub name: String,
	pub path: String,
	pub properties: Vec<(Ustr, Variant)>,
	pub inline_refs: Vec<(Ustr, u32)>,
}

/// A completed file-level instance reference between records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TypedDeltaRef {
	pub source_record: u32,
	pub property: Ustr,
	pub target_record: u32,
}

/// Target of a [`TypedDeltaAction::Set`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TypedDeltaTarget {
	Record(u32),
	Lighting,
	Clouds,
	StarterGui,
}

/// Property value carried by [`TypedDeltaAction::Set`].
#[derive(Clone, Debug, PartialEq)]
pub enum TypedDeltaValue {
	Null,
	Bool(bool),
	Int(i64),
	Uint(u64),
	Float(f64),
	String(String),
	Json(Json),
}

impl TypedDeltaValue {
	pub fn to_json(&self) -> Json {
		match self {
			Self::Null => Json::Null,
			Self::Bool(b) => Json::Bool(*b),
			Self::Int(i) => json!(i),
			Self::Uint(u) => json!(u),
			Self::Float(f) => super::nonfinite::json(*f),
			Self::String(s) => Json::String(s.clone()),
			Self::Json(v) => v.clone(),
		}
	}
}

/// A typed playback action matching `playback::Action` semantics without JSON serialization.
#[derive(Clone, Debug, PartialEq)]
pub enum TypedDeltaAction {
	Set {
		at: f64,
		target: TypedDeltaTarget,
		property: Ustr,
		value: TypedDeltaValue,
	},
	SetRef {
		at: f64,
		record_id: u32,
		property: Ustr,
		target_record: Option<u32>,
	},
	Enabled {
		at: f64,
		record_id: u32,
		class: Ustr,
		enabled: bool,
	},
	TimeScale {
		at: f64,
		record_id: u32,
		class: Ustr,
		time_scale: f64,
	},
	Emit {
		at: f64,
		record_id: u32,
		class: Ustr,
		emit: u64,
		cframe: Option<[f64; 12]>,
		part_size: Option<[f64; 3]>,
	},
	Clear {
		at: f64,
		record_id: u32,
		class: Ustr,
	},
	Parent {
		at: f64,
		record_id: u32,
		parent_record: Option<u32>,
		parent_path: String,
	},
	Stage {
		at: f64,
		class: Ustr,
		shown: bool,
	},
}

/// One rounded motion key (`at` seconds since frame 0, 12-component CFrame).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TypedDeltaMotionKey {
	pub at: f64,
	pub cframe: [f64; 12],
}

/// One target's new motion keys in [`TypedDeltaFrame::motion_keys`]`[keys_start..keys_start + keys_len]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TypedDeltaMotion {
	pub record_id: u32,
	pub physics_from: Option<f64>,
	pub keys_start: u32,
	pub keys_len: u32,
}

/// One rounded camera key.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TypedDeltaCameraKey {
	pub at: f64,
	pub cframe: [f64; 12],
	pub fov: f64,
}

/// One frame's typed streaming delta from the recorder.
#[derive(Debug, Default)]
pub struct TypedDeltaFrame {
	pub frame: u32,
	pub time: f64,
	pub instances: Vec<TypedDeltaInstance>,
	pub file_roots: Vec<InstanceBuilder>,
	pub refs: Vec<TypedDeltaRef>,
	pub actions: Vec<TypedDeltaAction>,
	pub motion: Vec<TypedDeltaMotion>,
	pub motion_keys: Vec<TypedDeltaMotionKey>,
	pub camera: Vec<TypedDeltaCameraKey>,
	pub frames: Vec<f64>,
}

/// O(1) mapping from stable recorder `record_id`s to live `WeakDom` referents, scene paths, and motion track indices.
#[derive(Default)]
pub struct RecordTable {
	/// Indexed by `record_id`; `None` if omitted (e.g. `PlayerGui` when `screen == false`).
	refs: Vec<Option<Ref>>,
	paths: Vec<String>,
	/// Cached index in `Playback::motion`, indexed by `record_id`, for O(1) motion ingestion.
	motion: Vec<Option<usize>>,
	folders: HashMap<&'static str, Ref>,
}

/// Return value of [`RecordTable::apply_instances`]: grafted subtree roots and completed file refs.
pub type AppliedInstances = (Vec<Ref>, Vec<(Ref, &'static str)>);

impl RecordTable {
	pub fn new() -> Self {
		Self::default()
	}

	/// Returns the `WeakDom` referent for `record_id`, if present in the live document.
	#[inline]
	pub fn referent(&self, record_id: u32) -> Option<Ref> {
		self.refs.get(record_id as usize).copied().flatten()
	}

	/// Returns the scene path for `record_id`.
	#[inline]
	pub fn path(&self, record_id: u32) -> Option<&str> {
		self.paths.get(record_id as usize).map(String::as_str)
	}

	/// Returns the cached `Playback::motion` index for `record_id`, if already registered.
	#[inline]
	pub fn motion_index(&self, record_id: u32) -> Option<usize> {
		self.motion.get(record_id as usize).copied().flatten()
	}

	/// Caches the `Playback::motion` index for `record_id`.
	#[inline]
	pub fn set_motion_index(&mut self, record_id: u32, index: usize) {
		let slot = record_id as usize;
		if slot >= self.motion.len() {
			self.motion.resize(slot + 1, None);
		}
		self.motion[slot] = Some(index);
	}

	/// Directly inserts `frame`'s new instances, file roots, and completed file refs into
	/// `document.dom` with zero `.rbxm` serialization/deserialization and zero path lookups.
	/// Returns `(grafted_tops, completed_file_refs)` matching `Live::push`'s bookkeeping.
	pub fn apply_instances(&mut self, document: &mut Document, frame: &mut TypedDeltaFrame, screen: bool) -> Result<AppliedInstances> {
		let root = document.dom.root_ref();
		let mut grafted_tops: Vec<Ref> = Vec::new();
		let mut file_refs: Vec<(Ref, &'static str)> = Vec::new();
		let mut folders_created_this_take: Vec<&'static str> = Vec::new();
		let base = self.refs.len();
		for inst in &mut frame.instances {
			let record_id = inst.record_id as usize;
			if record_id >= self.refs.len() {
				self.refs.resize(record_id + 1, None);
				self.paths.resize(record_id + 1, String::new());
			}
			self.paths[record_id] = inst.path.clone();
			if !screen && (inst.parent_folder == Some("PlayerGui") || in_player_gui(&inst.path)) {
				continue;
			}
			if let Some(folder) = inst.create_folder
				&& (screen || folder.name != "PlayerGui")
			{
				let fref = document.dom.insert(root, InstanceBuilder::new(folder.class_name).with_name(folder.name));
				document.roots.push(fref);
				self.folders.insert(folder.name, fref);
				grafted_tops.push(fref);
				folders_created_this_take.push(folder.name);
			}
			let (parent, is_top_graft) = match (inst.parent_record, inst.parent_folder) {
				(Some(p), _) => {
					let Some(pref) = self.referent(p) else {
						continue;
					};
					(pref, (p as usize) < base)
				}
				(None, Some(folder)) => {
					let Some(&fref) = self.folders.get(folder) else {
						continue;
					};
					(fref, !folders_created_this_take.contains(&folder))
				}
				(None, None) => (root, true),
			};
			let props = std::mem::take(&mut inst.properties);
			let r = document.dom.insert(parent, InstanceBuilder::new(inst.class_name.as_str()).with_name(inst.name.as_str()).with_properties(props));
			if let Some(inserted) = document.dom.get_by_ref_mut(r) {
				super::load::normalize_typed_instance(inserted);
			}
			if parent == root {
				document.roots.push(r);
				match inst.class_name.as_str() {
					"Lighting" => document.lighting = Some(r),
					"MaterialService" => document.material_service = Some(r),
					_ => {}
				}
			}
			if is_top_graft {
				grafted_tops.push(r);
			}
			self.refs[record_id] = Some(r);
		}
		// Inline refs within this take's instances
		for inst in &frame.instances {
			let Some(src_ref) = self.referent(inst.record_id) else {
				continue;
			};
			for &(prop, target_id) in &inst.inline_refs {
				if let Some(dst_ref) = self.referent(target_id)
					&& let Some(holder) = document.dom.get_by_ref_mut(src_ref)
				{
					holder.properties.insert(prop, Variant::Ref(dst_ref));
				}
			}
		}
		// First-take file roots (~StarterGui, unplaced Lighting)
		for builder in frame.file_roots.drain(..) {
			let r = document.dom.insert(root, builder);
			document.roots.push(r);
			let mut stack = vec![r];
			while let Some(cur) = stack.pop() {
				if let Some(instance) = document.dom.get_by_ref(cur) {
					stack.extend_from_slice(instance.children());
				}
				if let Some(instance) = document.dom.get_by_ref_mut(cur) {
					super::load::normalize_typed_instance(instance);
				}
			}
			if let Some(instance) = document.dom.get_by_ref(r) {
				match instance.class.as_str() {
					"Lighting" => document.lighting = Some(r),
					"MaterialService" => document.material_service = Some(r),
					_ => {}
				}
			}
			grafted_tops.push(r);
		}
		// Cross-take / pending completed file references
		for r in &frame.refs {
			if let (Some(src), Some(dst)) = (self.referent(r.source_record), self.referent(r.target_record))
				&& let Some(holder) = document.dom.get_by_ref_mut(src)
			{
				holder.properties.insert(r.property, Variant::Ref(dst));
				file_refs.push((src, r.property.as_str()));
			}
		}
		Ok((grafted_tops, file_refs))
	}

	/// Converts typed actions into `playback::Action` entries without JSON serialization/deserialization.
	pub fn convert_actions(&self, frame: &TypedDeltaFrame, screen: bool, out: &mut Vec<Action>) {
		out.reserve(frame.actions.len());
		for action in &frame.actions {
			match action {
				TypedDeltaAction::Set { at, target, property, value } => {
					let target_path = match target {
						TypedDeltaTarget::Record(id) => {
							if !screen && self.referent(*id).is_none() {
								continue;
							}
							self.path(*id).unwrap_or("").to_string()
						}
						TypedDeltaTarget::Lighting => "Lighting".to_string(),
						TypedDeltaTarget::Clouds => "Workspace.Terrain.Clouds".to_string(),
						TypedDeltaTarget::StarterGui => "~StarterGui".to_string(),
					};
					if !screen && in_player_gui(&target_path) {
						continue;
					}
					let mut set = BTreeMap::new();
					set.insert(property.to_string(), value.to_json());
					out.push(Action { at: *at as f32, target: target_path, set, ..Default::default() });
				}
				TypedDeltaAction::SetRef { at, record_id, property, target_record } => {
					if !screen && self.referent(*record_id).is_none() {
						continue;
					}
					let target_path = self.path(*record_id).unwrap_or("").to_string();
					if !screen && in_player_gui(&target_path) {
						continue;
					}
					let val = match target_record.and_then(|id| self.path(id)) {
						Some(p) => Json::String(p.to_string()),
						None => Json::Null,
					};
					let mut set = BTreeMap::new();
					set.insert(property.to_string(), val);
					out.push(Action { at: *at as f32, target: target_path, set, ..Default::default() });
				}
				TypedDeltaAction::Enabled { at, record_id, class, enabled } => {
					if !screen && self.referent(*record_id).is_none() {
						continue;
					}
					let target_path = self.path(*record_id).unwrap_or("").to_string();
					if !screen && in_player_gui(&target_path) {
						continue;
					}
					out.push(Action { at: *at as f32, target: target_path, class: Some(class.to_string()), enabled: Some(*enabled), ..Default::default() });
				}
				TypedDeltaAction::TimeScale { at, record_id, class, time_scale } => {
					if !screen && self.referent(*record_id).is_none() {
						continue;
					}
					let target_path = self.path(*record_id).unwrap_or("").to_string();
					if !screen && in_player_gui(&target_path) {
						continue;
					}
					out.push(Action { at: *at as f32, target: target_path, class: Some(class.to_string()), time_scale: Some(*time_scale as f32), ..Default::default() });
				}
				TypedDeltaAction::Emit { at, record_id, class, emit, cframe, part_size } => {
					if !screen && self.referent(*record_id).is_none() {
						continue;
					}
					let target_path = self.path(*record_id).unwrap_or("").to_string();
					if !screen && in_player_gui(&target_path) {
						continue;
					}
					out.push(Action {
						at: *at as f32,
						target: target_path,
						class: Some(class.to_string()),
						emit: Some(Emit::Count(*emit as u32)),
						cframe: cframe.map(|c| c.iter().map(|&v| v as f32).collect()),
						part_size: part_size.map(|s| [s[0] as f32, s[1] as f32, s[2] as f32]),
						..Default::default()
					});
				}
				TypedDeltaAction::Clear { at, record_id, class } => {
					if !screen && self.referent(*record_id).is_none() {
						continue;
					}
					let target_path = self.path(*record_id).unwrap_or("").to_string();
					if !screen && in_player_gui(&target_path) {
						continue;
					}
					out.push(Action { at: *at as f32, target: target_path, class: Some(class.to_string()), clear: true, ..Default::default() });
				}
				TypedDeltaAction::Parent { at, record_id, parent_record: _, parent_path } => {
					if !screen && self.referent(*record_id).is_none() {
						continue;
					}
					let target_path = self.path(*record_id).unwrap_or("").to_string();
					if !screen && in_player_gui(&target_path) {
						continue;
					}
					out.push(Action { at: *at as f32, target: target_path, parent: Some(parent_path.clone()), ..Default::default() });
				}
				TypedDeltaAction::Stage { at, class, shown } => {
					out.push(Action {
						at: *at as f32,
						target: "Lighting".to_string(),
						class: Some(class.to_string()),
						parent: Some(if *shown { "Lighting".to_string() } else { String::new() }),
						..Default::default()
					});
				}
			}
		}
	}

	/// Converts one [`TypedDeltaMotion`] entry's key slice into `playback::MotionKey`s.
	pub fn motion_keys(&self, frame: &TypedDeltaFrame, entry: &TypedDeltaMotion) -> Vec<MotionKey> {
		let mut out = Vec::with_capacity(entry.keys_len as usize);
		self.extend_motion_keys(frame, entry, &mut out);
		out
	}

	/// Appends one [`TypedDeltaMotion`] entry's keys directly into `dst` without an intermediate `Vec`,
	/// returning the maximum key timestamp appended (or `f32::NEG_INFINITY` if empty).
	pub fn extend_motion_keys(&self, frame: &TypedDeltaFrame, entry: &TypedDeltaMotion, dst: &mut Vec<MotionKey>) -> f32 {
		let start = entry.keys_start as usize;
		let end = start + entry.keys_len as usize;
		let slice = &frame.motion_keys[start..end];
		dst.reserve(slice.len());
		let mut max_at = f32::NEG_INFINITY;
		for k in slice {
			let at = k.at as f32;
			max_at = max_at.max(at);
			dst.push(MotionKey {
				at,
				cframe: k.cframe.iter().map(|&v| v as f32).collect(),
				easing: None,
				direction: None,
			});
		}
		max_at
	}

	/// Converts [`TypedDeltaCameraKey`]s into `video::CameraKey`s.
	pub fn camera_keys(frame: &TypedDeltaFrame) -> Vec<CameraKey> {
		frame
			.camera
			.iter()
			.map(|k| CameraKey {
				at: k.at as f32,
				cframe: k.cframe.map(|v| v as f32),
				fov: super::nonfinite::field_of_view(k.fov as f32),
			})
			.collect()
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use rbx_dom_weak::{WeakDom, ustr};

	#[test]
	fn record_table_grafts_instances_and_converts_actions_without_rbxm_or_json() {
		let mut doc = Document::new(WeakDom::new(InstanceBuilder::new("DataModel")));
		let mut table = RecordTable::new();
		let mut frame = TypedDeltaFrame {
			frame: 0,
			time: 0.0,
			instances: vec![
				TypedDeltaInstance {
					record_id: 0,
					parent_record: None,
					parent_folder: None,
					create_folder: None,
					class_name: "Part".into(),
					name: "A".into(),
					path: "A".into(),
					properties: vec![(ustr("Transparency"), Variant::Float32(0.0))],
					inline_refs: Vec::new(),
				},
				TypedDeltaInstance {
					record_id: 1,
					parent_record: Some(0),
					parent_folder: None,
					create_folder: None,
					class_name: "Attachment".into(),
					name: "A0".into(),
					path: "A.A0".into(),
					properties: Vec::new(),
					inline_refs: Vec::new(),
				},
				TypedDeltaInstance {
					record_id: 2,
					parent_record: None,
					parent_folder: Some("PlayerGui"),
					create_folder: Some(TypedDeltaFolder { class_name: "PlayerGui", name: "PlayerGui" }),
					class_name: "ScreenGui".into(),
					name: "Hud".into(),
					path: "PlayerGui.Hud".into(),
					properties: Vec::new(),
					inline_refs: Vec::new(),
				},
			],
			actions: vec![
				TypedDeltaAction::Set { at: 0.01667, target: TypedDeltaTarget::Record(0), property: ustr("Transparency"), value: TypedDeltaValue::Float(0.5) },
				TypedDeltaAction::Set { at: 0.01667, target: TypedDeltaTarget::Record(0), property: ustr("TeamColor"), value: TypedDeltaValue::Int(21) },
				TypedDeltaAction::Set { at: 0.01667, target: TypedDeltaTarget::Record(2), property: ustr("Enabled"), value: TypedDeltaValue::Bool(false) },
			],
			motion: vec![TypedDeltaMotion { record_id: 0, physics_from: None, keys_start: 0, keys_len: 1 }],
			motion_keys: vec![TypedDeltaMotionKey { at: 0.01667, cframe: [1.0, 2.0, 3.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0] }],
			camera: vec![TypedDeltaCameraKey { at: 0.0, cframe: [0.0, 5.0, 10.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0], fov: 70.0 }],
			frames: vec![0.0],
			..Default::default()
		};
		let (tops, refs) = table.apply_instances(&mut doc, &mut frame, false).unwrap();
		assert_eq!(tops.len(), 1);
		assert!(refs.is_empty());
		assert!(table.referent(0).is_some());
		assert!(table.referent(1).is_some());
		// ScreenGui omitted when screen == false
		assert!(table.referent(2).is_none());
		let mut actions = Vec::new();
		table.convert_actions(&frame, false, &mut actions);
		assert_eq!(actions.len(), 2);
		assert_eq!(actions[0].target, "A");
		assert_eq!(actions[0].set.get("Transparency"), Some(&json!(0.5)));
		assert_eq!(actions[1].target, "A");
		assert_eq!(actions[1].set.get("TeamColor").and_then(Json::as_u64), Some(21));
		let keys = table.motion_keys(&frame, &frame.motion[0]);
		assert_eq!(keys.len(), 1);
		assert_eq!(keys[0].cframe[0], 1.0);
		let cam = RecordTable::camera_keys(&frame);
		assert_eq!(cam.len(), 1);
		assert_eq!(cam[0].fov, 70.0);
	}
}
