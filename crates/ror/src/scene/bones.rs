//! Bones: the skeleton a skinned MeshPart deforms with (notes/mesh.md "Skinning in Studio").
//!
//! Studio deforms a MeshPart saved with `HasSkinnedMesh` (skin-pose "flag-off") with the Bones under
//! it and under the parts joined to it by a Motor6D, Weld or WeldConstraint, in either direction,
//! that share its nearest Model ancestor (skin-joints, skin-partners2). A Bone of the same name
//! under a joined part wins over the MeshPart's own ("dup-own-and-motor", "split"); among joined
//! parts a WeldConstraint's wins over a Weld's and a Weld's over a Motor6D's, in either order, and of
//! one kind the later joint's (skin-partners2; a Roblox client: kweld1/2, kwcm1/2). Bones elsewhere in
//! the model, under parts two joints away or in another Model are not used ("pose-sibling",
//! "motor-chain", "animator-no-joint", "partner-in-other-model"), nor those under a part nested in
//! the part (a client: knested, kownnested): a part's Bones are its Bone children and theirs. A Bone
//! under anything else (an Attachment, a Model) makes a Roblox client refuse the whole file ("Bones
//! must be parented to a BasePart or another Bone"), so such Bones are ignored. A Bone's world CFrame
//! is its parent's (the part's CFrame, or the parent Bone's world CFrame) times its own CFrame:
//! `Bone.Transform`, the animation offset, is not saved in files (a client composes CFrame ·
//! Transform: ktransform; recordings carry it in the Bones' motion).
//!
//! A dynamic head (a skinned mesh with FACS data) also takes its face from a FaceControls
//! ([`face_controls`]; render::skinning poses the mesh's face bones from it).

use std::collections::HashMap;
use std::sync::Arc;

use glam::Affine3A;
use rbx_dom_weak::types::{Ref, Variant};

use super::load::Document;
use super::props;

/// The Bones a skinned MeshPart can use, and the face its FaceControls asks for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Skeleton {
	/// World CFrame of each Bone by name.
	pub bones: HashMap<Arc<str>, Affine3A, foldhash::fast::RandomState>,
	/// The part's FaceControls values in [`FACE_CONTROLS`] order ([`face_controls`]); `None` without
	/// one, or with every value 0 (the neutral face, as without one).
	pub face: Option<[f32; FACE_CONTROLS.len()]>,
}

/// FaceControls' properties in `Enum.FacsActionUnit` order, each with the code a mesh's FACS data
/// names its pose by. A Roblox client (0.747) agrees: `EditableMesh:GetFacsPose` of each unit is the
/// pose of its code's column (Studio's dynamic head, E18).
pub const FACE_CONTROLS: [(&str, &str); 50] = [
	("ChinRaiserUpperLip", "c_CRUL"),
	("ChinRaiser", "c_CR"),
	("FlatPucker", "c_FP"),
	("Funneler", "c_FN"),
	("LowerLipSuck", "c_LLS"),
	("LipPresser", "c_LP"),
	("LipsTogether", "c_LPT"),
	("MouthLeft", "c_ML"),
	("MouthRight", "c_MR"),
	("Pucker", "c_PK"),
	("UpperLipSuck", "c_ULS"),
	("LeftCheekPuff", "l_CHP"),
	("LeftDimpler", "l_DM"),
	("LeftLipCornerDown", "l_LCD"),
	("LeftLowerLipDepressor", "l_LLD"),
	("LeftLipCornerPuller", "l_LCP"),
	("LeftLipStretcher", "l_LS"),
	("LeftUpperLipRaiser", "l_ULR"),
	("RightCheekPuff", "r_CHP"),
	("RightDimpler", "r_DM"),
	("RightLipCornerDown", "r_LCD"),
	("RightLowerLipDepressor", "r_LLD"),
	("RightLipCornerPuller", "r_LCP"),
	("RightLipStretcher", "r_LS"),
	("RightUpperLipRaiser", "r_ULR"),
	("JawDrop", "c_JD"),
	("JawLeft", "c_JL"),
	("JawRight", "c_JR"),
	("Corrugator", "c_COR"),
	("LeftBrowLowerer", "l_BL"),
	("LeftOuterBrowRaiser", "l_OBR"),
	("LeftNoseWrinkler", "l_NW"),
	("LeftInnerBrowRaiser", "l_IBR"),
	("RightBrowLowerer", "r_BL"),
	("RightOuterBrowRaiser", "r_OBR"),
	("RightInnerBrowRaiser", "r_IBR"),
	("RightNoseWrinkler", "r_NW"),
	("EyesLookDown", "c_ELD"),
	("EyesLookLeft", "c_ELL"),
	("EyesLookUp", "c_ELU"),
	("EyesLookRight", "c_ELR"),
	("LeftCheekRaiser", "l_CHR"),
	("LeftEyeUpperLidRaiser", "l_EULR"),
	("LeftEyeClosed", "l_EC"),
	("RightCheekRaiser", "r_CHR"),
	("RightEyeUpperLidRaiser", "r_EULR"),
	("RightEyeClosed", "r_EC"),
	("TongueDown", "c_TD"),
	("TongueOut", "c_TO"),
	("TongueUp", "c_TU"),
];

/// The index in [`FACE_CONTROLS`] of a FACS control code.
pub fn face_control(code: &str) -> Option<usize> {
	FACE_CONTROLS.iter().position(|(_, known)| *known == code)
}

/// The face a skinned MeshPart's FaceControls asks for: its first FaceControls child's values, by
/// child order and whatever its name, each held in 0 to 1 as a client holds what a script sets. A
/// Roblox client (0.747, E18): a FaceControls named otherwise poses the face, one under the part's
/// Model or a second under the part does not; files keep no values (not serialized), so a file's
/// FaceControls is the neutral face until a playback sets them. `None` when every value is 0.
pub fn face_controls(document: &Document, part: Ref) -> Option<[f32; FACE_CONTROLS.len()]> {
	let instance = document.dom.get_by_ref(part)?;
	let face = instance.children().iter().filter_map(|&child| document.dom.get_by_ref(child)).find(|child| child.class == "FaceControls")?;
	let values = FACE_CONTROLS.map(|(name, _)| {
		let value = props::f32(face, name, 0.0);
		if value.is_nan() { 0.0 } else { value.clamp(0.0, 1.0) }
	});
	values.iter().any(|&value| value != 0.0).then_some(values)
}

/// A part joined to another: the joint's precedence (WeldConstraints over welds over Motor6Ds and
/// other joints, then document order).
#[derive(Clone, Copy)]
struct Joined {
	part: Ref,
	rank: u8,
	order: usize,
}

/// A joint's precedence among the parts joined to a skinned MeshPart: a WeldConstraint's Bones win
/// over a Weld's (a Roblox client, either order: kweld1, kweld2) and a Weld's over a Motor6D's
/// (skin-partners2).
fn joint_rank(class: &str) -> u8 {
	match class {
		"WeldConstraint" => 2,
		"Weld" | "ManualWeld" => 1,
		_ => 0,
	}
}

/// Joints and Bones of a document, indexed for the MeshParts that look them up.
#[derive(Default)]
pub struct Skeletons {
	/// Parts joined to each part (either side of the joint).
	joined: Option<Arc<HashMap<Ref, Vec<Joined>>>>,
	/// The Bones under each part (`None`: none).
	under: HashMap<Ref, Option<Arc<Skeleton>>>,
	/// Merged skeletons per list of sources.
	merged: HashMap<Vec<Ref>, Option<Arc<Skeleton>>>,
}

/// A document's joints as [`Skeletons`] reads them, found once for a clip's frames (scene::extract::RootReuse):
/// which parts each joins, and the joints with every instance above one. A moment that sets no joint's Part0 or
/// Part1 and moves none of those instances to another parent leaves them as they are ([`Joints::hold`]): what
/// joins what, and the joints' order (a moved instance with no joint in it does not change the order of those
/// around it).
pub struct Joints {
	joined: Arc<HashMap<Ref, Vec<Joined>>>,
	holders: std::collections::HashSet<Ref, foldhash::fast::RandomState>,
}

impl Joints {
	pub fn new(document: &Document) -> Self {
		let joined = joints(document);
		let mut holders: std::collections::HashSet<Ref, foldhash::fast::RandomState> = Default::default();
		let mut stack = vec![document.dom.root_ref()];
		while let Some(referent) = stack.pop() {
			let Some(instance) = document.dom.get_by_ref(referent) else {
				continue;
			};
			if is_joint(instance) {
				let mut current = referent;
				while let Some(instance) = document.dom.get_by_ref(current) {
					if !holders.insert(current) {
						break;
					}
					current = instance.parent();
				}
			}
			stack.extend(instance.children().iter().copied());
		}
		Self { joined: Arc::new(joined), holders }
	}

	/// The parts joined to `part` (scene::extract::kept: what its skeleton reads).
	pub(crate) fn joined_to(&self, part: Ref) -> impl Iterator<Item = Ref> + '_ {
		self.joined.get(&part).into_iter().flatten().map(|joined| joined.part)
	}

	/// Whether the document with a moment's `changes` (scene::playback::Undo::changes) joins the parts this one
	/// found, in the same order.
	pub fn hold(&self, changes: impl Iterator<Item = super::playback::Change>) -> bool {
		changes.into_iter().all(|change| match change {
			super::playback::Change::Property(referent, name) => !(matches!(name.as_str(), "Part0" | "Part1") && self.holders.contains(&referent)),
			super::playback::Change::Parent(referent, _) => !self.holders.contains(&referent),
		})
	}
}

impl Skeletons {
	/// Skeletons reading `joints`' parts joined, found before (a document a moment changed as [`Joints::hold`] says).
	pub fn with_joints(joints: &Joints) -> Self {
		Self { joined: Some(joints.joined.clone()), ..Default::default() }
	}

	/// The skeleton of a MeshPart: the Bones under it, overridden by those under the parts joined
	/// to it, and the face its FaceControls asks for ([`face_controls`]). `None` when there are
	/// neither.
	pub fn for_part(&mut self, document: &Document, part: Ref) -> Option<Arc<Skeleton>> {
		let bones = self.bones_for_part(document, part);
		let Some(face) = face_controls(document, part) else {
			return bones;
		};
		let mut skeleton = bones.as_deref().cloned().unwrap_or_default();
		skeleton.face = Some(face);
		Some(Arc::new(skeleton))
	}

	fn bones_for_part(&mut self, document: &Document, part: Ref) -> Option<Arc<Skeleton>> {
		let joined = self.joined.get_or_insert_with(|| Arc::new(joints(document)));
		// lowest precedence first: the MeshPart's own Bones, then its joined parts of the same Model:
		// Motor6Ds, then welds, then WeldConstraints, each kind in joint order
		let mut sources = vec![part];
		if let Some(others) = joined.get(&part) {
			let model = nearest_model(document, part);
			let mut others: Vec<Joined> = others.iter().copied().filter(|other| other.part != part && nearest_model(document, other.part) == model).collect();
			others.sort_by_key(|other| (other.rank, other.order));
			sources.extend(others.iter().map(|other| other.part));
		}
		let with_bones: Vec<Ref> = sources.into_iter().filter(|&source| self.bones_under(document, source).is_some()).collect();
		match with_bones.len() {
			0 => None,
			1 => self.bones_under(document, with_bones[0]),
			_ => {
				if let Some(merged) = self.merged.get(&with_bones) {
					return merged.clone();
				}
				let mut skeleton = Skeleton::default();
				for &source in &with_bones {
					if let Some(bones) = self.bones_under(document, source) {
						skeleton.bones.extend(bones.bones.iter().map(|(name, world)| (name.clone(), *world)));
					}
				}
				let merged = Some(Arc::new(skeleton));
				self.merged.insert(with_bones, merged.clone());
				merged
			}
		}
	}

	fn bones_under(&mut self, document: &Document, part: Ref) -> Option<Arc<Skeleton>> {
		self.under.entry(part).or_insert_with(|| collect(document, part).map(Arc::new)).clone()
	}
}

/// Which parts are joined to which: every JointInstance (Motor6D, Weld, ...) and WeldConstraint
/// with both parts set, in document order.
fn joints(document: &Document) -> HashMap<Ref, Vec<Joined>> {
	let mut joined: HashMap<Ref, Vec<Joined>> = HashMap::new();
	let mut order = 0;
	let mut stack = vec![document.dom.root_ref()];
	while let Some(referent) = stack.pop() {
		let Some(instance) = document.dom.get_by_ref(referent) else {
			continue;
		};
		if is_joint(instance) {
			let part = |name: &str| match instance.properties.get(&rbx_dom_weak::ustr(name)) {
				Some(Variant::Ref(reference)) if reference.is_some() => Some(*reference),
				_ => None,
			};
			if let (Some(part0), Some(part1)) = (part("Part0"), part("Part1")) {
				let rank = joint_rank(instance.class.as_str());
				joined.entry(part0).or_default().push(Joined { part: part1, rank, order });
				joined.entry(part1).or_default().push(Joined { part: part0, rank, order });
				order += 1;
			}
		}
		stack.extend(instance.children().iter().rev().copied());
	}
	joined
}

/// Whether an instance joins two parts ([`joints`]).
fn is_joint(instance: &rbx_dom_weak::Instance) -> bool {
	props::is_a(instance, "JointInstance") || instance.class == "WeldConstraint"
}

/// The nearest Model ancestor of an instance (Workspace counts, as in Studio), `None` without one.
fn nearest_model(document: &Document, referent: Ref) -> Option<Ref> {
	let mut current = document.dom.get_by_ref(referent)?.parent();
	while let Some(instance) = document.dom.get_by_ref(current) {
		if props::is_a(instance, "Model") {
			return Some(current);
		}
		current = instance.parent();
	}
	None
}

/// Every Bone of a part with its world CFrame: its Bone children and theirs, down the chain (a client
/// uses no other: a part nested in the part brings none, knested and kownnested); the first Bone of a
/// name in depth-first order wins.
fn collect(document: &Document, part: Ref) -> Option<Skeleton> {
	let instance = document.dom.get_by_ref(part)?;
	let frame = props::cframe(instance, "CFrame")?;
	let mut skeleton = Skeleton { bones: HashMap::with_capacity_and_hasher(instance.children().len(), Default::default()), face: None };
	// each entry carries the world CFrame of the part or Bone it hangs from
	let mut stack: Vec<(Ref, Affine3A)> = instance.children().iter().rev().map(|&child| (child, frame)).collect();
	while let Some((referent, parent)) = stack.pop() {
		let Some(instance) = document.dom.get_by_ref(referent) else {
			continue;
		};
		if instance.class != "Bone" {
			continue;
		}
		let world = parent * props::cframe(instance, "CFrame").unwrap_or(Affine3A::IDENTITY);
		if !skeleton.bones.contains_key(instance.name.as_str()) {
			skeleton.bones.insert(Arc::from(instance.name.as_str()), world);
		}
		for &child in instance.children().iter().rev() {
			stack.push((child, world));
		}
	}
	(!skeleton.bones.is_empty()).then_some(skeleton)
}

/// Fast in-place update of a skinned `MeshPart`'s `Bone` world CFrames (including joined partner
/// parts in the same nearest `Model` when all bone names across sources are unique and there is no
/// `FaceControls`). Returns `false` to fall back to `Skeletons::for_part`.
pub(crate) fn update_skeleton_in_place(document: &Document, joints: &Joints, part: Ref, skeleton: &mut Skeleton) -> bool {
	thread_local! {
		static STACK: std::cell::RefCell<Vec<(Ref, Affine3A)>> = const { std::cell::RefCell::new(Vec::new()) };
		static SOURCES: std::cell::RefCell<Vec<Ref>> = const { std::cell::RefCell::new(Vec::new()) };
	}
	let expected = skeleton.bones.len();
	if expected == 0 {
		return false;
	}
	let Some(part_inst) = document.dom.get_by_ref(part) else {
		return false;
	};
	for &child in part_inst.children() {
		if document.dom.get_by_ref(child).is_some_and(|c| c.class == "FaceControls") {
			return false;
		}
	}
	SOURCES.with(|sources_cell| {
		let mut sources = sources_cell.borrow_mut();
		sources.clear();
		sources.push(part);
		if let Some(others) = joints.joined.get(&part)
			&& !others.is_empty()
		{
			let model = nearest_model(document, part);
			let mut joined_same: Vec<Joined> = others.iter().copied().filter(|other| other.part != part && nearest_model(document, other.part) == model).collect();
			joined_same.sort_by_key(|other| (other.rank, other.order));
			for other in joined_same {
				sources.push(other.part);
			}
		}
		STACK.with(|cell| {
			let mut stack = cell.borrow_mut();
			let mut seen = 0usize;
			for &source in sources.iter() {
				let Some(instance) = document.dom.get_by_ref(source) else {
					continue;
				};
				let Some(frame) = props::cframe(instance, "CFrame") else {
					continue;
				};
				stack.clear();
				for &child in instance.children().iter().rev() {
					stack.push((child, frame));
				}
				while let Some((referent, parent)) = stack.pop() {
					let Some(inst) = document.dom.get_by_ref(referent) else {
						continue;
					};
					if inst.class != "Bone" {
						continue;
					}
					seen += 1;
					if seen > expected {
						return false;
					}
					let world = parent * props::cframe(inst, "CFrame").unwrap_or(Affine3A::IDENTITY);
					let Some(slot) = skeleton.bones.get_mut(inst.name.as_str()) else {
						return false;
					};
					*slot = world;
					for &child in inst.children().iter().rev() {
						stack.push((child, world));
					}
				}
			}
			seen == expected
		})
	})
}

#[cfg(test)]
mod tests {
	use glam::{Affine3A, Vec3};
	use rbx_dom_weak::InstanceBuilder;
	use rbx_dom_weak::types::{ContentId, Ref, Variant, Vector3};

	use crate::scene::build::{ModelBuilder, cframe};
	use crate::scene::{Geometry, Scene, extract};

	fn mesh_part(model: &mut ModelBuilder, parent: Ref, at: Vec3, skinned: bool) -> Ref {
		let part = model.child(parent, InstanceBuilder::new("MeshPart").with_name("Body").with_property("CFrame", cframe(Affine3A::from_translation(at))).with_property("Size", Vector3::new(2.0, 2.0, 2.0)));
		model.set(part, "MeshId", ContentId::from("rbxassetid://1"));
		if skinned {
			model.set(part, "HasSkinnedMesh", true);
		}
		part
	}

	fn rig(model: &mut ModelBuilder, parent: Ref, at: Vec3) -> Ref {
		model.child(parent, InstanceBuilder::new("Part").with_name("Rig").with_property("CFrame", cframe(Affine3A::from_translation(at))))
	}

	fn bone(model: &mut ModelBuilder, parent: Ref, name: &str, offset: Vec3) -> Ref {
		model.child(parent, InstanceBuilder::new("Bone").with_name(name).with_property("CFrame", cframe(Affine3A::from_translation(offset))))
	}

	fn joint(model: &mut ModelBuilder, class: &str, part0: Ref, part1: Ref) {
		model.child(part1, InstanceBuilder::new(class).with_property("Part0", Variant::Ref(part0)).with_property("Part1", Variant::Ref(part1)));
	}

	fn body_bones(scene: &Scene) -> Vec<(String, Vec3)> {
		let part = scene.parts.iter().find(|part| part.path.ends_with("Body") && matches!(part.geometry, Geometry::MeshPart { .. })).expect("Body");
		let mut bones: Vec<(String, Vec3)> = part.skeleton.as_ref().map(|skeleton| skeleton.bones.iter().map(|(name, world)| (name.to_string(), Vec3::from(world.translation))).collect()).unwrap_or_default();
		bones.sort_by(|a, b| a.0.cmp(&b.0));
		bones
	}

	/// A clip's moments read the joints its document had found once while a moment changes none of them
	/// (super::Joints): a joined part changed otherwise, a joint's Part0 set to another part, the joint taken out
	/// of the world and put back. Every moment's skeleton is the one the document walked whole gives.
	#[test]
	fn a_clips_moments_read_the_joints_they_have() {
		use crate::scene::playback::{Action, Playback};
		let mut model = ModelBuilder::new("Test");
		let root = model.model;
		let part = mesh_part(&mut model, root, Vec3::ZERO, true);
		bone(&mut model, part, "Shared", Vec3::Y);
		let rig = |model: &mut ModelBuilder, name: &str, x: f32| model.child(root, InstanceBuilder::new("Part").with_name(name).with_property("CFrame", cframe(Affine3A::from_translation(Vec3::new(x, 0.0, 0.0)))));
		let (a, b) = (rig(&mut model, "RigA", 1.0), rig(&mut model, "RigB", 2.0));
		bone(&mut model, a, "Shared", Vec3::ZERO);
		bone(&mut model, b, "Shared", Vec3::ZERO);
		model.child(part, InstanceBuilder::new("Weld").with_name("Weld").with_property("Part0", Variant::Ref(a)).with_property("Part1", Variant::Ref(part)));
		let mut document = model.into_document();
		let action = |at: f32, target: &str| Action { at, target: target.into(), ..Default::default() };
		let playback = Playback {
			actions: vec![
				Action { set: [("Transparency".to_string(), serde_json::json!(0.5))].into(), ..action(0.5, "Test.RigA") },
				Action { set: [("Part0".to_string(), serde_json::json!("Test.RigB"))].into(), ..action(1.0, "Test.Body.Weld") },
				Action { parent: Some(String::new()), ..action(2.0, "Test.Body.Weld") },
				Action { parent: Some("Test.Body".into()), ..action(3.0, "Test.Body.Weld") },
			],
			..Default::default()
		};
		let mut reuse = None;
		let mut held = 0;
		for time in [0.0f32, 0.75, 1.5, 0.25, 2.5, 3.5, 0.75, 1.25, 2.25, 0.6] {
			let resolved = playback.resolve_at(&document, time).unwrap();
			// (found on the document before the moment changes it, as a clip's producer does)
			let reuse = reuse.get_or_insert_with(|| extract::RootReuse::new(&document, &resolved.touched()));
			let undo = resolved.apply_state(&mut document).unwrap();
			held += usize::from(reuse.joints().hold(undo.changes()));
			let reused = extract::extract_reusing(&document, reuse, &undo);
			let whole = extract::extract(&document);
			assert!(reused == whole, "at {time} s");
			let expected = match time {
				t if t < 1.0 => Vec3::new(1.0, 0.0, 0.0),
				t if t < 2.0 => Vec3::new(2.0, 0.0, 0.0),
				t if t < 3.0 => Vec3::Y,
				_ => Vec3::new(2.0, 0.0, 0.0),
			};
			assert_eq!(body_bones(&reused), vec![("Shared".to_string(), expected)], "at {time} s");
			undo.restore(&mut document);
		}
		assert!(held >= 4, "only {held} moments kept the joints");
	}

	/// A skinned part's face (super::face_controls) is its first FaceControls child's, whatever its name,
	/// each value held in 0 to 1 (a client reads back 1 after JawDrop = 2); a second one, one under the
	/// part's Model and one with every value 0 give none (a client: the neutral face). Files keep no
	/// values: a clip's moments read what its playback sets, its reused walks too.
	#[test]
	fn a_skinned_parts_first_face_controls_is_its_face() {
		use crate::scene::playback::{Action, Playback};
		let mut model = ModelBuilder::new("Test");
		let root = model.model;
		let part = mesh_part(&mut model, root, Vec3::ZERO, true);
		model.child(root, InstanceBuilder::new("FaceControls").with_name("FaceControls"));
		model.child(part, InstanceBuilder::new("FaceControls").with_name("Face"));
		model.child(part, InstanceBuilder::new("FaceControls").with_name("FaceControls"));
		let mut document = model.into_document();
		let index = |name: &str| super::FACE_CONTROLS.iter().position(|(known, _)| *known == name).unwrap();
		let face = |scene: &Scene| scene.parts.iter().find(|part| part.path.ends_with("Body")).and_then(|part| part.skeleton.as_ref()).and_then(|skeleton| skeleton.face);
		assert_eq!(face(&extract::extract(&document)), None);
		let set = |at: f32, target: &str, name: &str, value: f32| Action { at, target: target.into(), set: [(name.to_string(), serde_json::json!(value))].into(), ..Default::default() };
		let playback = Playback {
			actions: vec![
				set(0.5, "Test.Body.Face", "JawDrop", 2.0),
				set(0.5, "Test.Body.FaceControls", "LeftEyeClosed", 1.0),
				set(0.5, "Test.FaceControls", "Pucker", 1.0),
				set(1.0, "Test.Body.Face", "Pucker", 0.25),
				set(2.0, "Test.Body.Face", "JawDrop", 0.0),
				set(2.0, "Test.Body.Face", "Pucker", -1.0),
			],
			..Default::default()
		};
		let mut reuse = None;
		for time in [0.0f32, 0.75, 1.5, 0.25, 2.5, 1.25, 0.6] {
			let resolved = playback.resolve_at(&document, time).unwrap();
			let reuse = reuse.get_or_insert_with(|| extract::RootReuse::new(&document, &resolved.touched()));
			let undo = resolved.apply_state(&mut document).unwrap();
			let reused = extract::extract_reusing(&document, reuse, &undo);
			assert!(reused == extract::extract(&document), "at {time} s");
			let expected = match time {
				t if t < 0.5 => None,
				t if t >= 2.0 => None,
				t => {
					let mut values = [0.0; super::FACE_CONTROLS.len()];
					values[index("JawDrop")] = 1.0;
					values[index("Pucker")] = if t >= 1.0 { 0.25 } else { 0.0 };
					Some(values)
				}
			};
			assert_eq!(face(&reused), expected, "at {time} s");
			undo.restore(&mut document);
		}
	}

	/// What changes the joints found ([`super::Joints::hold`]): a joint's Part0 or Part1, a joint or an instance above
	/// one moved; not a joint's other properties, nor a part with no joint in it moved.
	#[test]
	fn joints_hold_unless_a_joint_or_what_holds_one_changes() {
		use crate::scene::playback::Change;
		let mut model = ModelBuilder::new("Test");
		let root = model.model;
		let part = mesh_part(&mut model, root, Vec3::ZERO, true);
		let other = rig(&mut model, root, Vec3::X);
		let weld = model.child(part, InstanceBuilder::new("Weld").with_property("Part0", Variant::Ref(other)).with_property("Part1", Variant::Ref(part)));
		let joints = super::Joints::new(&model.into_document());
		let name = rbx_dom_weak::ustr;
		assert!(joints.hold([Change::Property(weld, name("C0")), Change::Property(other, name("CFrame")), Change::Parent(other, root)].into_iter()));
		for change in [Change::Property(weld, name("Part0")), Change::Property(weld, name("Part1")), Change::Parent(weld, part), Change::Parent(part, root)] {
			assert!(!joints.hold(std::iter::once(change)));
		}
	}

	#[test]
	fn own_bones_chain_through_parent_bones() {
		let mut model = ModelBuilder::new("Test");
		let root = model.model;
		let part = mesh_part(&mut model, root, Vec3::new(10.0, 0.0, 0.0), true);
		let upper = bone(&mut model, part, "Upper", Vec3::new(0.0, 1.0, 0.0));
		bone(&mut model, upper, "Lower", Vec3::new(0.0, 0.5, 0.0));
		let bones = body_bones(&extract::extract(&model.into_document()));
		assert_eq!(bones, vec![("Lower".to_string(), Vec3::new(10.0, 1.5, 0.0)), ("Upper".to_string(), Vec3::new(10.0, 1.0, 0.0))]);
	}

	#[test]
	fn needs_has_skinned_mesh() {
		let mut model = ModelBuilder::new("Test");
		let root = model.model;
		let part = mesh_part(&mut model, root, Vec3::ZERO, false);
		bone(&mut model, part, "Upper", Vec3::Y);
		assert!(body_bones(&extract::extract(&model.into_document())).is_empty());
	}

	#[test]
	fn joined_parts_bones_win_and_merge() {
		let mut model = ModelBuilder::new("Test");
		let root = model.model;
		let part = mesh_part(&mut model, root, Vec3::ZERO, true);
		bone(&mut model, part, "Own", Vec3::Y);
		bone(&mut model, part, "Shared", Vec3::Y);
		let rig = rig(&mut model, root, Vec3::new(0.0, 0.0, 5.0));
		bone(&mut model, rig, "Shared", Vec3::X);
		joint(&mut model, "Motor6D", rig, part);
		let bones = body_bones(&extract::extract(&model.into_document()));
		assert_eq!(bones, vec![("Own".to_string(), Vec3::Y), ("Shared".to_string(), Vec3::new(1.0, 0.0, 5.0))]);
	}

	#[test]
	fn welds_win_over_motors_and_later_joints_over_earlier() {
		// skin-partners2: two-partners, weld-then-motor, two-motors, two-welds; a Roblox client: a
		// WeldConstraint's Bones over a Weld's in either order (kweld1, kweld2)
		for (first, second, winner) in [
			("Motor6D", "Weld", 2.0),
			("Weld", "Motor6D", 1.0),
			("Motor6D", "Motor6D", 2.0),
			("Weld", "Weld", 2.0),
			("Weld", "WeldConstraint", 2.0),
			("WeldConstraint", "Weld", 1.0),
		] {
			let mut model = ModelBuilder::new("Test");
			let root = model.model;
			let part = mesh_part(&mut model, root, Vec3::ZERO, true);
			let a = rig(&mut model, root, Vec3::new(1.0, 0.0, 0.0));
			let b = rig(&mut model, root, Vec3::new(2.0, 0.0, 0.0));
			bone(&mut model, a, "Shared", Vec3::ZERO);
			bone(&mut model, b, "Shared", Vec3::ZERO);
			joint(&mut model, first, a, part);
			joint(&mut model, second, b, part);
			let bones = body_bones(&extract::extract(&model.into_document()));
			assert_eq!(bones, vec![("Shared".to_string(), Vec3::new(winner, 0.0, 0.0))], "{first} then {second}");
		}
	}

	#[test]
	fn ignores_unjoined_parts_far_joints_and_other_models() {
		let mut model = ModelBuilder::new("Test");
		let root = model.model;
		let part = mesh_part(&mut model, root, Vec3::ZERO, true);
		// a sibling part with Bones but no joint
		let sibling = rig(&mut model, root, Vec3::ZERO);
		bone(&mut model, sibling, "Sibling", Vec3::ZERO);
		// two joints away
		let middle = rig(&mut model, root, Vec3::ZERO);
		let far = rig(&mut model, root, Vec3::ZERO);
		bone(&mut model, far, "Far", Vec3::ZERO);
		joint(&mut model, "Motor6D", middle, part);
		joint(&mut model, "Motor6D", far, middle);
		// joined, but in another Model
		let other = model.child(root, InstanceBuilder::new("Model").with_name("Other"));
		let elsewhere = rig(&mut model, other, Vec3::ZERO);
		bone(&mut model, elsewhere, "Elsewhere", Vec3::ZERO);
		joint(&mut model, "Weld", elsewhere, part);
		assert!(body_bones(&extract::extract(&model.into_document())).is_empty());
	}

	#[test]
	fn ignores_bones_under_nested_parts_and_attachments() {
		// a Roblox client uses no Bones under a part nested in the MeshPart or in a joined part
		// (kownnested, knested), and refuses a file with a Bone under an Attachment
		let mut model = ModelBuilder::new("Test");
		let root = model.model;
		let part = mesh_part(&mut model, root, Vec3::ZERO, true);
		let nested = model.child(part, InstanceBuilder::new("Part").with_name("Inner").with_property("CFrame", cframe(Affine3A::from_translation(Vec3::X))));
		bone(&mut model, nested, "OwnNested", Vec3::ZERO);
		let holder = model.child(part, InstanceBuilder::new("Attachment").with_name("Holder"));
		bone(&mut model, holder, "UnderAttachment", Vec3::ZERO);
		let rig = rig(&mut model, root, Vec3::new(0.0, 0.0, 5.0));
		let inner = model.child(rig, InstanceBuilder::new("Part").with_name("Inner").with_property("CFrame", cframe(Affine3A::from_translation(Vec3::Z))));
		bone(&mut model, inner, "JoinedNested", Vec3::ZERO);
		joint(&mut model, "Motor6D", rig, part);
		assert!(body_bones(&extract::extract(&model.into_document())).is_empty());
	}
}
