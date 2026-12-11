//! A live scene's walk kept from frame to frame ([`super::super::live`]): what each instance the walk meets added to
//! the scene, in the walk's order, put in place again only where a frame's changes reach.
//!
//! [`super::extract`] walks every instance under the document's roots. A live scene's frame changes a few of them (a
//! lobby's: some dozen of 16,000), so the scene is kept, and each instance the walk meets holds a slot: how many
//! entries its step ([`walk_one`]) added to each of the scene's lists, which are the slots' entries one after another.
//! A frame's changes ([`Changes`]) mark the slots whose step may now add something else, those are stepped again and
//! their entries put where theirs were; an instance put under another parent takes its subtree's slots out and into
//! the walk where it now is. What [`super::finish_walk`] and [`super::noted`] add after the walk (the invisible Glass a
//! Highlight covers, the Highlights, the lineage, the name tags' occluders, the warnings at the end) is made again from
//! the kept slots each frame something changed.
//!
//! A step reads more than its own instance (scene::extract's walk, by branch), and a change marks every slot whose step
//! may read it:
//! - the instance's own slot;
//! - below it, the steps framed by it: its children and down through all but parts, Models and GUIs (a part's
//!   attachments, their lights and emitters; a GUI under it, which its frame places); every slot below it when its Name
//!   changes (their paths);
//! - above it, the steps that read their children: its ancestors up to the first part (a part reads its meshes,
//!   decals, lights and attachments, an attachment its own) and every GUI above it (a GUI copies all it holds);
//! - beside it in a character (a model holding a Humanoid): the Humanoid (its name tag over the Head) and, for anything
//!   but a part's CFrame, the parts (a limb's look reads its siblings', the clothing's and the Humanoid's);
//! - the Models above a part that moves: their attachments, GUIs and Humanoids (a model's pivot and box);
//! - the steps that read it through a reference, a parent's frame or a skeleton ([`KeptWalk::readers`]): beams,
//!   trails, constraints and GUIs by their attachments and adornees, effects and GUIs by the frame they hang from (an
//!   attachment's chain up to its part, or a Model's pivot and every part of it), skinned parts by the parts joined
//!   to them and their Bones;
//! - a new parent: the steps that read their children, the emitters among them (an emitter's seed counts its
//!   namesakes before it), a character's parts and every slot of both parents when a Humanoid moves (whether a part
//!   is a character's); every step that read anything in what moved (whether it is drawn, its frame).
//!
//! The Lighting, the Clouds and the MaterialService are read again when a change is in them; the joints, for skinned
//! parts, when a joint is set or moved ([`Joints::hold`]).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use rbx_dom_weak::Instance;
use rbx_dom_weak::types::{Ref, Variant};

use super::super::bones::{Joints, Skeletons};
use super::super::character::Characters;
use super::super::guis::{self, Gui, GuiKind, Occluder};
use super::super::load::Document;
use super::super::particles::{NumberKeys, ParticleEmitter};
use super::super::playback::Changes;
use super::super::{Light, LivePartEdit, LiveSceneEdits, MaterialVariant, Part, Scene, SceneLiveEdits, props};
use super::{FastMap, FastSet, MAX_HIGHLIGHTS, UNFITTED, adorned_parts, environment, read_highlight, read_material_service, walk_one, without_material_service};

fn next_walk_id() -> u64 {
	static NEXT: AtomicU64 = AtomicU64::new(1);
	NEXT.fetch_add(1, Ordering::Relaxed)
}

fn next_part_uid() -> u64 {
	static NEXT: AtomicU64 = AtomicU64::new(1);
	NEXT.fetch_add(1, Ordering::Relaxed)
}

#[inline]
fn affine_bits_eq(a: glam::Affine3A, b: glam::Affine3A) -> bool {
	let cols_eq = |u: glam::Vec3A, v: glam::Vec3A| u.x.to_bits() == v.x.to_bits() && u.y.to_bits() == v.y.to_bits() && u.z.to_bits() == v.z.to_bits();
	cols_eq(a.matrix3.x_axis, b.matrix3.x_axis)
		&& cols_eq(a.matrix3.y_axis, b.matrix3.y_axis)
		&& cols_eq(a.matrix3.z_axis, b.matrix3.z_axis)
		&& cols_eq(a.translation, b.translation)
}

/// The lists a step adds to, by their index in [`Slot::counts`]: the scene's, and the name tags' occluders.
const PARTS: usize = 0;
const LIGHTS: usize = 1;
const BEAMS: usize = 2;
const PARTICLES: usize = 3;
const TRAILS: usize = 4;
const GUIS: usize = 5;
const SKIPPED: usize = 6;
const VARIANTS: usize = 7;
const WARNINGS: usize = 8;
const OCCLUDERS: usize = 9;
const LISTS: usize = 10;

/// An instance the walk meets, in the walk's order.
#[derive(Clone, Copy)]
struct Slot {
	referent: Ref,
	/// How far below its root (a root: 0)
	depth: u32,
	/// Its place in [`KeptWalk::at`]
	id: u32,
	/// How many entries its step added to each list
	counts: [u32; LISTS],
	/// Its own part is drawn, the first of its parts
	part: bool,
	/// A Highlight, enabled or not
	highlight: Option<bool>,
	/// A skinned MeshPart, which reads the joints
	skinned: bool,
	/// Whether [`in_environment`] is true for this slot (cached O(1) check)
	in_env: bool,
}

/// What one step added.
#[derive(Default)]
struct Entries {
	parts: Vec<Arc<Part>>,
	lights: Vec<Light>,
	beams: Vec<super::super::beams::Beam>,
	particles: Vec<ParticleEmitter>,
	trails: Vec<super::super::trails::Trail>,
	guis: Vec<Gui>,
	skipped: Vec<guis::SkippedGui>,
	variants: Vec<MaterialVariant>,
	warnings: Vec<String>,
	occluders: Vec<Occluder>,
	/// Its layered clothing's warnings, summed up after the walk ([`super::noted`])
	unfitted: Vec<String>,
	/// Its part when an invisible Glass part, which a Highlight still draws
	glass: Option<Part>,
	/// Incremental property-patch state when this slot extracted a pure 2D direct-DOM world GUI.
	gui_patch: Option<guis::GuiPatchCache>,
	part: bool,
	highlight: Option<bool>,
	skinned: bool,
}

impl Entries {
	fn counts(&self) -> [u32; LISTS] {
		let mut counts = [0; LISTS];
		counts[PARTS] = self.parts.len() as u32;
		counts[LIGHTS] = self.lights.len() as u32;
		counts[BEAMS] = self.beams.len() as u32;
		counts[PARTICLES] = self.particles.len() as u32;
		counts[TRAILS] = self.trails.len() as u32;
		counts[GUIS] = self.guis.len() as u32;
		counts[SKIPPED] = self.skipped.len() as u32;
		counts[VARIANTS] = self.variants.len() as u32;
		counts[WARNINGS] = self.warnings.len() as u32;
		counts[OCCLUDERS] = self.occluders.len() as u32;
		counts
	}
}

/// What steps share through a frame: the joints' skeletons and the characters, each found once.
struct Context {
	skeletons: Option<Skeletons>,
	plain: Skeletons,
	characters: Characters,
}

impl Context {
	fn new() -> Self {
		Self { skeletons: None, plain: Skeletons::default(), characters: Characters::default() }
	}
}

/// Partitioned per-frame dirty sets populated during the mark pass.
#[derive(Default)]
struct FastMarks {
	marked: FastSet<Ref>,
	cframe_only: FastSet<Ref>,
	tiling_only: FastSet<Ref>,
	visual_only: FastSet<Ref>,
	skeleton_only: FastSet<Ref>,
	gui_frame_only: FastSet<Ref>,
	gui_prop_only: FastMap<Ref, Vec<(Ref, rbx_dom_weak::Ustr)>>,
	beam_only: FastSet<Ref>,
	trail_only: FastSet<Ref>,
	emitter_frame_only: FastSet<Ref>,
}

impl FastMarks {
	fn clear(&mut self) {
		self.marked.clear();
		self.cframe_only.clear();
		self.tiling_only.clear();
		self.visual_only.clear();
		self.skeleton_only.clear();
		self.gui_frame_only.clear();
		self.gui_prop_only.clear();
		self.beam_only.clear();
		self.trail_only.clear();
		self.emitter_frame_only.clear();
	}
}

/// A live scene's document walked into a scene kept from frame to frame (module docs).
pub(crate) struct KeptWalk {
	scene: Scene,
	slots: Vec<Slot>,
	ids: FastMap<Ref, u32>,
	/// Each id's slot (`u32::MAX`: a free id)
	at: Vec<u32>,
	free: Vec<u32>,
	/// Each slot's first entry in each list, past [`KeptWalk::bases`]: known for the slots before `valid`
	offsets: Vec<[u32; LISTS]>,
	valid: usize,
	totals: [u32; LISTS],
	/// The entries ahead of the slots' in each list: the notes ahead of the warnings, the MaterialService's variants
	bases: [u32; LISTS],
	occluders: Arc<Vec<Occluder>>,
	empty_occluders: Arc<Vec<Occluder>>,
	occluders_detached: bool,
	highlight_count: usize,
	highlights_dirty: bool,
	highlight_overflow_warning: Option<String>,
	name_tags_dirty: bool,
	humanoid_parents: FastMap<Ref, u32>,
	humanoid_parent_of: FastMap<Ref, Ref>,
	/// Direct `Attachment`/`Bone`/`BillboardGui` children of non-`Workspace` `Model`s, so `models_above`
	/// checks O(1) instead of scanning hundreds of children on every moving part.
	model_framed: FastMap<Ref, Vec<Ref>>,
	model_framed_parent_of: FastMap<Ref, Ref>,
	/// Cached O(1) mapping from a leaf `Bone` (no children, no readers on chain, in slots, not in env)
	/// to its plain skinned enclosing `MeshPart`, cleared on tree/reader/skinned-slot changes.
	bone_host: FastMap<Ref, Ref>,
	/// Incremental property-patch caches for pure 2D direct-DOM world GUIs, keyed by GUI root `Ref`.
	gui_patches: FastMap<Ref, guis::GuiPatchCache>,
	/// Reverse index from pure-2D world-GUI descendant `Ref` to its enclosing GUI root `Ref`.
	gui_descendant_owner: FastMap<Ref, Ref>,
	/// Stable walk ID, monotonic update generation, and per-part UIDs parallel to `scene.parts`
	/// for O(dirty) zero-clone live GPU scene synchronization.
	walk_id: u64,
	generation: u64,
	part_uids: Vec<u64>,
	frame_edits: Vec<(usize, LivePartEdit)>,
	frame_edit_index: FastMap<usize, usize>,
	frame_resized: bool,
	frame_removed_filler: bool,
	frame_removed_local_filler: bool,
	glass: FastMap<Ref, Part>,
	unfitted: FastMap<Ref, Vec<String>>,
	/// The slots each instance's change marks besides those its place in the tree does (module docs): referents of
	/// slots, some no longer reading it (they are walked again for nothing) or gone
	readers: FastMap<Ref, Vec<Ref>>,
	/// The joints, while no change set or moved one (skinned parts read them)
	joints: Option<Joints>,
	/// A ForceField's emitters' Transparency as walked: history fades them in place (Resolved::apply_history)
	faded: FastMap<Ref, Vec<NumberKeys>>,
	lineage: FastMap<Ref, Vec<String>>,
	lineage_stale: bool,
	/// No ScreenGuis, no Roblox GUI (a live scene without its screen: scene::live)
	without_screen: bool,
	/// The StarterGui's GUIs after the walk's ([`super::noted`])
	starter_guis: usize,
	scratch: Scene,
	scratch_part_indices: FastMap<Ref, usize>,
	scratch_highlights: Vec<Ref>,
	scratch_any_highlights: Vec<Ref>,
	scratch_invisible_glass: FastMap<Ref, Part>,
	scratch_emitters: FastMap<Ref, (Option<ParticleEmitter>, Vec<String>)>,
	scratch_marks: FastMarks,
	/// What the last update did: slots stepped, slots moved in
	pub(crate) stepped: usize,
	pub(crate) moved: usize,
}

impl KeptWalk {
	/// The whole walk of `document`.
	pub(crate) fn new(document: &Document, without_screen: bool) -> Self {
		let mut walk = Self {
			scene: Scene { setting: document.setting.as_deref().map(super::super::load::path_segment), play: document.play, ..Default::default() },
			slots: Vec::new(),
			ids: FastMap::default(),
			at: Vec::new(),
			free: Vec::new(),
			offsets: Vec::new(),
			valid: 0,
			totals: [0; LISTS],
			bases: [0; LISTS],
			occluders: Arc::new(Vec::new()),
			empty_occluders: Arc::new(Vec::new()),
			occluders_detached: false,
			highlight_count: 0,
			highlights_dirty: true,
			highlight_overflow_warning: None,
			name_tags_dirty: true,
			humanoid_parents: FastMap::default(),
			humanoid_parent_of: FastMap::default(),
			model_framed: FastMap::default(),
			model_framed_parent_of: FastMap::default(),
			bone_host: FastMap::default(),
			gui_patches: FastMap::default(),
			gui_descendant_owner: FastMap::default(),
			walk_id: next_walk_id(),
			generation: 0,
			part_uids: Vec::new(),
			frame_edits: Vec::new(),
			frame_edit_index: FastMap::default(),
			frame_resized: false,
			frame_removed_filler: false,
			frame_removed_local_filler: false,
			glass: FastMap::default(),
			unfitted: FastMap::default(),
			readers: FastMap::default(),
			joints: None,
			faded: FastMap::default(),
			lineage: FastMap::default(),
			lineage_stale: true,
			without_screen,
			starter_guis: 0,
			scratch: Scene::default(),
			scratch_part_indices: FastMap::default(),
			scratch_highlights: Vec::new(),
			scratch_any_highlights: Vec::new(),
			scratch_invisible_glass: FastMap::default(),
			scratch_emitters: FastMap::default(),
			scratch_marks: FastMarks::default(),
			stepped: 0,
			moved: 0,
		};
		walk.read_environment(document);
		walk.scene.warnings = document.notes.clone();
		walk.bases[WARNINGS] = document.notes.len() as u32;
		let mut context = Context::new();
		let mut order = Vec::new();
		for &root in &document.roots {
			walk_order(document, root, 0, &mut order);
		}
		let mut block = Vec::with_capacity(order.len());
		for (referent, depth) in order {
			let entries = walk.step(document, referent, &mut context, true);
			block.push((referent, depth, entries));
		}
		walk.stepped = block.len();
		walk.insert(document, 0, block);
		walk.finish(document);
		walk.scene.live_edits = SceneLiveEdits(Some(LiveSceneEdits {
			walk_id: walk.walk_id,
			generation: walk.generation,
			resized: true,
			removed_filler: false,
			removed_local_filler: false,
			parts: Vec::new(),
			part_uids: walk.part_uids.clone(),
		}));
		walk
	}

	fn record_part_edit(&mut self, part_idx: usize, edit: LivePartEdit) {
		self.frame_removed_filler |= edit.lightgrid_dirty;
		self.frame_removed_local_filler |= edit.local_filler_dirty;
		if let Some(&pos) = self.frame_edit_index.get(&part_idx) {
			let dst = &mut self.frame_edits[pos].1;
			dst.cframe |= edit.cframe;
			dst.tiling |= edit.tiling;
			dst.transparency |= edit.transparency;
			dst.skeleton |= edit.skeleton;
			dst.full |= edit.full;
			if dst.old_transparency.is_none() {
				dst.old_transparency = edit.old_transparency;
			}
			dst.lightgrid_dirty |= edit.lightgrid_dirty;
			dst.local_filler_dirty |= edit.local_filler_dirty;
			dst.new_uid = edit.new_uid;
		} else {
			let pos = self.frame_edits.len();
			self.frame_edit_index.insert(part_idx, pos);
			self.frame_edits.push((part_idx, edit));
		}
	}

	fn clear_gui_patch(&mut self, gui_root: Ref) {
		if let Some(old) = self.gui_patches.remove(&gui_root) {
			for &doc_ref in old.doc_to_order.keys() {
				if doc_ref != gui_root && self.gui_descendant_owner.get(&doc_ref) == Some(&gui_root) {
					self.gui_descendant_owner.remove(&doc_ref);
				}
			}
		}
	}

	fn set_gui_patch(&mut self, gui_root: Ref, patch: Option<guis::GuiPatchCache>) {
		self.clear_gui_patch(gui_root);
		if let Some(patch) = patch {
			for &doc_ref in patch.doc_to_order.keys() {
				if doc_ref != gui_root {
					self.gui_descendant_owner.insert(doc_ref, gui_root);
				}
			}
			self.gui_patches.insert(gui_root, patch);
		}
	}

	/// Detaches `NameTag.occluders` once per frame before mutating `self.occluders` so `Arc::make_mut`
	/// updates the vector in place without cloning.
	fn occluders_mut(&mut self) -> &mut Vec<Occluder> {
		if !self.occluders_detached {
			self.occluders_detached = true;
			for gui in &mut self.scene.guis {
				if let GuiKind::NameTag(tag) = &mut gui.kind {
					tag.occluders = self.empty_occluders.clone();
				}
			}
		}
		Arc::make_mut(&mut self.occluders)
	}

	/// The scene at the document's state.
	pub(crate) fn scene(&self) -> &Scene {
		&self.scene
	}

	pub(crate) fn scene_mut(&mut self) -> &mut Scene {
		&mut self.scene
	}

	/// Brings the scene to `document`'s state after `changes` (made to it since the last update), up to the history
	/// ([`super::super::playback::Resolved::apply_history`]), which comes after.
	pub(crate) fn update(&mut self, document: &Document, changes: &Changes) {
		self.stepped = 0;
		self.moved = 0;
		self.frame_edits.clear();
		self.frame_edit_index.clear();
		self.frame_resized = false;
		self.frame_removed_filler = false;
		self.frame_removed_local_filler = false;
		// the Roblox GUI history adds over the GUIs, and the ForceFields' fades
		self.scene.guis.truncate((self.bases[GUIS] + self.totals[GUIS]) as usize + self.starter_guis);
		self.unfade();
		if changes.props.is_empty() && changes.parents.is_empty() && changes.orders.is_empty() && changes.came.is_empty() {
			self.generation += 1;
			self.scene.live_edits = SceneLiveEdits(Some(LiveSceneEdits {
				walk_id: self.walk_id,
				generation: self.generation,
				resized: false,
				removed_filler: false,
				removed_local_filler: false,
				parts: Vec::new(),
				part_uids: Vec::new(),
			}));
			return;
		}
		let mut marks = std::mem::take(&mut self.scratch_marks);
		marks.clear();
		let mut moved: Vec<Ref> = Vec::new();
		let mut environment = false;
		let mut joints = true;
		let mut refs_or_tree_changed = !changes.parents.is_empty() || !changes.came.is_empty() || !changes.orders.is_empty();
		if refs_or_tree_changed {
			self.bone_host.clear();
		}
		for &(referent, name) in &changes.props {
			let name_str = name.as_str();
			// Ultra-fast O(1) leaf Bone.CFrame check (hundreds to thousands per frame in scenes with animated skinned rigs).
			if !refs_or_tree_changed
				&& name_str == "CFrame"
				&& let Some(&host) = self.bone_host.get(&referent)
			{
				marks.skeleton_only.insert(host);
				continue;
			}
			// O(1) incremental property patch for pure-2D direct-DOM world GUI descendants (avoids
			// cloning WeakDom, re-hashing unchanged nodes, and falsely re-extracting the parent BasePart).
			if !refs_or_tree_changed
				&& name_str != "Name"
				&& self.without_screen
				&& let Some(&gui_root) = self.gui_descendant_owner.get(&referent)
				&& self.index(referent).is_none()
				&& !self.readers.contains_key(&referent)
			{
				marks.gui_prop_only.entry(gui_root).or_default().push((referent, name));
				continue;
			}
			let Some(inst) = document.dom.get_by_ref(referent) else {
				continue;
			};
			if matches!(inst.class.as_str(), "Humanoid" | "Player" | "Players" | "Team" | "Teams") {
				self.name_tags_dirty = true;
			}
			if name_str == "CFrame" {
				if self.try_mark_part_cframe(document, referent, inst, &mut marks, &mut environment) {
					continue;
				}
				if self.try_mark_attachment_cframe(document, referent, inst, !refs_or_tree_changed, &mut marks) {
					continue;
				}
			}
			if self.try_mark_fast_property(document, referent, inst, name_str, &mut marks, &mut environment) {
				continue;
			}
			if !refs_or_tree_changed
				&& (name_str == "HasSkinnedMesh" || matches!(inst.properties.get(&name), Some(Variant::Ref(_))))
			{
				refs_or_tree_changed = true;
				self.bone_host.clear();
			}
			self.mark_property(document, referent, name_str, &mut marks.marked, &mut environment);
			if matches!(name_str, "Part0" | "Part1") && self.joints.as_ref().is_some_and(|kept| !kept.hold(std::iter::once(super::super::playback::Change::Property(referent, name)))) {
				joints = false;
			}
		}
		if !changes.parents.is_empty() || !changes.came.is_empty() || !changes.orders.is_empty() {
			self.highlights_dirty = true;
			self.name_tags_dirty = true;
		}
		for &(referent, old) in &changes.parents {
			self.mark_moved(document, referent, old, &mut marks.marked, &mut environment);
			moved.push(referent);
			if self.joints.as_ref().is_some_and(|kept| !kept.hold(std::iter::once(super::super::playback::Change::Parent(referent, old)))) {
				joints = false;
			}
		}
		for &top in &changes.came {
			self.mark_moved(document, top, Ref::none(), &mut marks.marked, &mut environment);
			moved.push(top);
			// (new joints)
			joints &= !subtree(document, top).iter().any(|&referent| document.dom.get_by_ref(referent).is_some_and(|instance| props::is_a(instance, "JointInstance") || instance.class == "WeldConstraint"));
		}
		for &parent in &changes.orders {
			if let Some(instance) = document.dom.get_by_ref(parent) {
				for &child in instance.children() {
					moved.push(child);
					self.mark_children(document, parent, child, &mut marks.marked);
				}
			}
			joints = false;
		}
		if !joints {
			refs_or_tree_changed = true;
			self.bone_host.clear();
			self.joints = None;
			marks.marked.extend(self.slots.iter().filter(|slot| slot.skinned).map(|slot| slot.referent));
		}
		if environment {
			self.read_environment(document);
		}
		if document.notes.len() as u32 != self.bases[WARNINGS] || self.scene.warnings[..self.bases[WARNINGS] as usize] != document.notes[..] {
			let notes = self.bases[WARNINGS] as usize;
			self.scene.warnings.splice(0..notes, document.notes.iter().cloned());
			self.bases[WARNINGS] = document.notes.len() as u32;
		}
		let mut context = Context::new();
		// what moved out of the walk and into it where it now is, stepped anew
		let mut fresh: FastSet<Ref> = FastSet::default();
		for &referent in &moved {
			if let Some(index) = self.index(referent) {
				let end = self.block_end(index);
				self.remove(index, end);
			}
		}
		for &referent in &moved {
			if self.ids.contains_key(&referent) {
				continue;
			}
			let Some((index, depth)) = self.place(document, referent) else {
				continue;
			};
			let mut order = Vec::new();
			walk_order(document, referent, depth, &mut order);
			let mut block = Vec::with_capacity(order.len());
			for (referent, depth) in order {
				fresh.insert(referent);
				let entries = self.step(document, referent, &mut context, true);
				block.push((referent, depth, entries));
			}
			self.moved += block.len();
			self.insert(document, index, block);
		}
		// O(1) in-place update for plain BaseParts whose only change was CFrame (not also marked for full step)
		if !marks.cframe_only.is_empty() {
			self.settle(self.slots.len());
			let mut fast_indices: Vec<(usize, Ref)> = marks
				.cframe_only
				.iter()
				.copied()
				.filter(|referent| !marks.marked.contains(referent) && !fresh.contains(referent))
				.filter_map(|referent| self.index(referent).map(|index| (index, referent)))
				.collect();
			fast_indices.sort_unstable_by_key(|&(index, _)| index);
			for (index, referent) in fast_indices {
				if !self.update_part_cframe(document, index, referent) {
					marks.marked.insert(referent);
				} else {
					self.stepped += 1;
				}
			}
		}
		// O(1) in-place update for plain BaseParts whose child Texture tiling offsets/studs changed
		if !marks.tiling_only.is_empty() {
			self.settle(self.slots.len());
			let mut fast_tiling: Vec<(usize, Ref)> = marks
				.tiling_only
				.iter()
				.copied()
				.filter(|referent| !marks.marked.contains(referent) && !fresh.contains(referent))
				.filter_map(|referent| self.index(referent).map(|index| (index, referent)))
				.collect();
			fast_tiling.sort_unstable_by_key(|&(index, _)| index);
			for (index, referent) in fast_tiling {
				if !self.update_part_tiling(document, index, referent) {
					marks.marked.insert(referent);
				} else {
					self.stepped += 1;
				}
			}
		}
		// O(1) in-place update for plain drawn non-character BaseParts whose Color/Transparency/Reflectance changed
		if !marks.visual_only.is_empty() {
			self.settle(self.slots.len());
			let mut fast_visual: Vec<(usize, Ref)> = marks
				.visual_only
				.iter()
				.copied()
				.filter(|referent| !marks.marked.contains(referent) && !fresh.contains(referent))
				.filter_map(|referent| self.index(referent).map(|index| (index, referent)))
				.collect();
			fast_visual.sort_unstable_by_key(|&(index, _)| index);
			for (index, referent) in fast_visual {
				if !self.update_part_visual(document, index, referent) {
					marks.marked.insert(referent);
				} else {
					self.stepped += 1;
				}
			}
		}
		// O(1) in-place placement update for SurfaceGui/BillboardGui/NameTag when only their adornee/Head CFrame changed
		if !marks.gui_frame_only.is_empty() {
			self.settle(self.slots.len());
			let mut fast_guis: Vec<(usize, Ref)> = marks
				.gui_frame_only
				.iter()
				.copied()
				.filter(|referent| !marks.marked.contains(referent) && !fresh.contains(referent))
				.filter_map(|referent| self.index(referent).map(|index| (index, referent)))
				.collect();
			fast_guis.sort_unstable_by_key(|&(index, _)| index);
			for (index, referent) in fast_guis {
				if !self.update_gui_frame(document, index, referent) {
					marks.marked.insert(referent);
				} else {
					self.stepped += 1;
				}
			}
		}
		// Incremental in-place 2D property patch for pure-2D direct-DOM world GUIs (no WeakDom clone or replace).
		if !marks.gui_prop_only.is_empty() {
			self.settle(self.slots.len());
			let gui_prop_list: Vec<(Ref, Vec<(Ref, rbx_dom_weak::Ustr)>)> = marks.gui_prop_only.drain().collect();
			for (gui_root, props) in gui_prop_list {
				if marks.marked.contains(&gui_root) || fresh.contains(&gui_root) {
					continue;
				}
				let Some(index) = self.index(gui_root) else {
					marks.marked.insert(gui_root);
					continue;
				};
				if !self.update_gui_props(document, index, gui_root, &props) {
					marks.marked.insert(gui_root);
				} else {
					self.stepped += 1;
				}
			}
		}
		// O(1) in-place update for Beams whose attachments moved or scalar visual props changed
		if !marks.beam_only.is_empty() {
			self.settle(self.slots.len());
			let mut fast_beams: Vec<(usize, Ref)> = marks
				.beam_only
				.iter()
				.copied()
				.filter(|referent| !marks.marked.contains(referent) && !fresh.contains(referent))
				.filter_map(|referent| self.index(referent).map(|index| (index, referent)))
				.collect();
			fast_beams.sort_unstable_by_key(|&(index, _)| index);
			for (index, referent) in fast_beams {
				if !self.update_beam(document, index, referent) {
					marks.marked.insert(referent);
				} else {
					self.stepped += 1;
				}
			}
		}
		// O(1) in-place update for Trails whose attachments moved
		if !marks.trail_only.is_empty() {
			self.settle(self.slots.len());
			let mut fast_trails: Vec<(usize, Ref)> = marks
				.trail_only
				.iter()
				.copied()
				.filter(|referent| !marks.marked.contains(referent) && !fresh.contains(referent))
				.filter_map(|referent| self.index(referent).map(|index| (index, referent)))
				.collect();
			fast_trails.sort_unstable_by_key(|&(index, _)| index);
			for (index, referent) in fast_trails {
				if !self.update_trail_frame(document, index, referent) {
					marks.marked.insert(referent);
				} else {
					self.stepped += 1;
				}
			}
		}
		// O(1) in-place update for plain ParticleEmitters whose parent Attachment/BasePart moved
		if !marks.emitter_frame_only.is_empty() {
			self.settle(self.slots.len());
			let mut fast_emitters: Vec<(usize, Ref)> = marks
				.emitter_frame_only
				.iter()
				.copied()
				.filter(|referent| !marks.marked.contains(referent) && !fresh.contains(referent))
				.filter_map(|referent| self.index(referent).map(|index| (index, referent)))
				.collect();
			fast_emitters.sort_unstable_by_key(|&(index, _)| index);
			for (index, referent) in fast_emitters {
				if !self.update_emitter_frame(document, index, referent) {
					marks.marked.insert(referent);
				} else {
					self.stepped += 1;
				}
			}
		}
		// Fast in-place Skeleton update for skinned MeshParts whose only change was a Bone CFrame
		if !marks.skeleton_only.is_empty() {
			self.settle(self.slots.len());
			let mut fast_skel: Vec<(usize, Ref)> = marks
				.skeleton_only
				.iter()
				.copied()
				.filter(|referent| !marks.marked.contains(referent) && !fresh.contains(referent))
				.filter_map(|referent| self.index(referent).map(|index| (index, referent)))
				.collect();
			fast_skel.sort_unstable_by_key(|&(index, _)| index);
			for (index, referent) in fast_skel {
				if !self.update_part_skeleton(document, index, referent, &mut context) {
					marks.marked.insert(referent);
				} else {
					self.stepped += 1;
				}
			}
		}
		// the marked slots stepped again, in the walk's order
		let mut indices: Vec<usize> = marks.marked.iter().filter(|referent| !fresh.contains(referent)).filter_map(|&referent| self.index(referent)).collect();
		self.scratch_marks = marks;
		indices.sort_unstable();
		for index in indices {
			let slot = self.slots[index];
			let referent = slot.referent;
			if slot.counts == [0; LISTS]
				&& !slot.part
				&& slot.highlight.is_none()
				&& !slot.skinned
				&& !self.glass.contains_key(&referent)
				&& document.dom.get_by_ref(referent).is_some_and(|instance| {
					!slot_can_emit(document, instance)
						|| (!refs_or_tree_changed
							&& super::super::constraints::is_drawn_class(instance.class.as_str())
							&& (!props::bool(instance, "Visible", false) || !props::bool(instance, "Enabled", true)))
				})
			{
				continue;
			}
			let entries = self.step(document, referent, &mut context, refs_or_tree_changed);
			self.replace(index, entries);
			self.stepped += 1;
		}
		self.stepped += fresh.len();
		self.finish(document);
		self.generation += 1;
		let edits = std::mem::take(&mut self.frame_edits);
		self.scene.live_edits = SceneLiveEdits(Some(LiveSceneEdits {
			walk_id: self.walk_id,
			generation: self.generation,
			resized: self.frame_resized,
			removed_filler: self.frame_removed_filler,
			removed_local_filler: self.frame_removed_local_filler,
			parts: edits,
			part_uids: if self.frame_resized { self.part_uids.clone() } else { Vec::new() },
		}));
	}

	/// Fast path for a `BasePart.CFrame` change: queues the part itself into `cframe_only` (while still marking
	/// every dependent slot into `marked`, and pure placement updates into `gui_frame_only`/`beam_only`/
	/// `trail_only`/`emitter_frame_only`) when the slot holds a plain single non-skinned, non-glass part
	/// (drawn or invisible) with no lights/effects/GUIs. Returns `false` to fall back to `mark_property`.
	fn try_mark_part_cframe(
		&self,
		document: &Document,
		referent: Ref,
		instance: &Instance,
		marks: &mut FastMarks,
		environment: &mut bool,
	) -> bool {
		if !props::is_a(instance, "BasePart") || instance.class == "Terrain" {
			return false;
		}
		let Some(index) = self.index(referent) else {
			return false;
		};
		let slot = &self.slots[index];
		let plain_drawn = slot.part && slot.counts[PARTS] == 1;
		let plain_invisible = !slot.part && slot.counts[PARTS] == 0;
		if slot.in_env
			|| !(plain_drawn || plain_invisible)
			|| slot.counts[LIGHTS] != 0
			|| slot.counts[BEAMS] != 0
			|| slot.counts[PARTICLES] != 0
			|| slot.counts[TRAILS] != 0
			|| slot.counts[GUIS] != 0
			|| slot.counts[SKIPPED] != 0
			|| slot.counts[VARIANTS] != 0
			|| slot.counts[WARNINGS] != 0
			|| slot.counts[OCCLUDERS] > 1
			|| self.glass.contains_key(&referent)
		{
			return false;
		}
		if props::cframe(instance, "CFrame").is_none() {
			return false;
		}
		let _ = environment;
		marks.cframe_only.insert(referent);
		if slot.skinned && plain_drawn {
			marks.skeleton_only.insert(referent);
		}
		// Slots in KeptWalk never sit inside a LayerCollector (`walk_order` stops at them), so no LayerCollector walk is needed.
		framed_by_cframe(document, referent, marks);
		// A Humanoid's name tag only reads its sibling `Head` part's CFrame for `tag.head` (plus viewer head).
		if instance.name == "Head"
			&& self.humanoid_parents.contains_key(&instance.parent())
			&& let Some(parent) = document.dom.get_by_ref(instance.parent())
		{
			for &child in parent.children() {
				if document.dom.get_by_ref(child).is_some_and(|sibling| sibling.class == "Humanoid") {
					marks.gui_frame_only.insert(child);
				}
			}
		}
		self.models_above(document, referent, Some(referent), &mut marks.marked, Some(&mut marks.gui_frame_only));
		self.read_by_cframe(document, referent, marks);
		true
	}

	/// Fast path for an `Attachment` or `Bone` `CFrame` change under a `BasePart` or `Attachment`:
	/// `walk_one` emits nothing for the attachment itself, and its enclosing `BasePart` only reads
	/// the attachment if it (or a nested attachment) holds a `Light` or is a skinned `MeshPart`
	/// reading its own `Bone`s (routed to `skeleton_only` when no `Light` is under the bone).
	fn try_mark_attachment_cframe(
		&mut self,
		document: &Document,
		referent: Ref,
		instance: &Instance,
		can_cache_bone: bool,
		marks: &mut FastMarks,
	) -> bool {
		let class = instance.class.as_str();
		if !matches!(class, "Attachment" | "Bone") {
			return false;
		}
		let slot_idx = self.index(referent);
		let in_env = match slot_idx {
			Some(idx) => self.slots[idx].in_env,
			None => in_environment(document, referent),
		};
		if in_env {
			return false;
		}
		let parent = instance.parent();
		let Some(parent_inst) = document.dom.get_by_ref(parent) else {
			return false;
		};
		if !props::is_a(parent_inst, "BasePart") && !props::is_a(parent_inst, "Attachment") {
			return false;
		}
		let has_children = !instance.children().is_empty();
		let (only_bones_below, has_light) = if has_children {
			let only_bones = framed_by_cframe(document, referent, marks);
			let light = if only_bones { false } else { attachment_has_light(document, referent) };
			(only_bones, light)
		} else {
			(true, false)
		};
		let is_bone = class == "Bone";
		let in_slots = slot_idx.is_some();
		let mut current = parent;
		let mut past_part = false;
		let mut any_reader_hit = false;
		let mut fast_host: Option<Ref> = None;
		while let Some(ancestor) = document.dom.get_by_ref(current) {
			if is_bone && !past_part {
				any_reader_hit |= self.read_by_bone(current, &mut marks.marked, &mut marks.skeleton_only);
			}
			if !past_part {
				if props::is_a(ancestor, "BasePart") {
					if has_light {
						marks.marked.insert(current);
					} else if is_bone && let Some(i) = self.index(current) {
						let pslot = self.slots[i];
						if pslot.skinned {
							if pslot.part && pslot.counts[PARTS] == 1 && !pslot.in_env {
								marks.skeleton_only.insert(current);
								fast_host = Some(current);
							} else {
								marks.marked.insert(current);
							}
						}
					}
					past_part = true;
					if in_slots {
						break;
					}
				} else if has_light
					&& matches!(ancestor.class.as_str(), "Attachment" | "Bone")
					&& document.dom.get_by_ref(ancestor.parent()).is_some_and(|p| !props::is_a(p, "BasePart") && !props::is_a(p, "Attachment"))
				{
					marks.marked.insert(current);
				}
			}
			if !in_slots && props::class_is_a(ancestor.class.as_str(), "LayerCollector") {
				marks.marked.insert(current);
			}
			current = ancestor.parent();
		}
		let self_had_readers = self.read_by_cframe(document, referent, marks);
		if can_cache_bone
			&& is_bone
			&& only_bones_below
			&& in_slots
			&& !any_reader_hit
			&& !self_had_readers
			&& let Some(host) = fast_host
		{
			self.bone_host.insert(referent, host);
		}
		true
	}

	/// Fast mark path for `BasePart` appearance properties (`Color`, `Transparency`, `Reflectance`,
	/// `Material`, `CastShadow`, `DoubleSided`), `BasePart.Size`, `Texture` tiling offsets
	/// (`OffsetStudsU/V`, `StudsPerTileU/V`), and `Beam` scalar visual properties.
	fn try_mark_fast_property(
		&self,
		document: &Document,
		referent: Ref,
		instance: &Instance,
		name: &str,
		marks: &mut FastMarks,
		environment: &mut bool,
	) -> bool {
		if instance.class == "Beam"
			&& matches!(
				name,
				"Brightness"
					| "Width0"
					| "Width1"
					| "CurveSize0"
					| "CurveSize1"
					| "Texture"
					| "TextureContent"
					| "TextureMode"
					| "TextureSpeed"
					| "TextureLength"
					| "ZOffset"
					| "LightEmission"
					| "LightInfluence"
					| "Segments"
					| "FaceCamera"
			)
		{
			let slot_idx = self.index(referent);
			let in_env = match slot_idx {
				Some(idx) => self.slots[idx].in_env,
				None => in_environment(document, referent),
			};
			*environment |= in_env;
			if !in_env
				&& let Some(idx) = slot_idx
			{
				let slot = self.slots[idx];
				if slot.counts[BEAMS] == 1 && slot.counts[WARNINGS] == 0 {
					marks.beam_only.insert(referent);
					return true;
				}
			}
			return false;
		}
		if instance.class == "Texture" && matches!(name, "OffsetStudsU" | "OffsetStudsV" | "StudsPerTileU" | "StudsPerTileV") {
			let slot_idx = self.index(referent);
			let in_env = match slot_idx {
				Some(idx) => self.slots[idx].in_env,
				None => in_environment(document, referent),
			};
			*environment |= in_env;
			if slot_idx.is_some()
				&& !in_env
				&& let Some(parent_idx) = self.index(instance.parent())
			{
				let pslot = self.slots[parent_idx];
				if pslot.part && pslot.counts[PARTS] == 1 && !pslot.skinned && !self.glass.contains_key(&pslot.referent) {
					marks.tiling_only.insert(pslot.referent);
					return true;
				}
			}
			above(document, referent, &mut marks.marked);
			return true;
		}
		if !props::is_a(instance, "BasePart") || instance.class == "Terrain" {
			return false;
		}
		if matches!(name, "Color" | "Color3" | "Transparency" | "Reflectance" | "Material" | "MaterialVariant" | "MaterialVariantSerialized" | "CastShadow" | "DoubleSided") {
			let slot_idx = self.index(referent);
			let in_env = match slot_idx {
				Some(idx) => self.slots[idx].in_env,
				None => in_environment(document, referent),
			};
			*environment |= in_env;
			let in_character = self.humanoid_parents.contains_key(&instance.parent());
			if !in_env
				&& !in_character
				&& matches!(name, "Color" | "Color3" | "Transparency" | "Reflectance")
				&& let Some(idx) = slot_idx
			{
				let slot = self.slots[idx];
				if slot.part && slot.counts[PARTS] == 1 && !slot.skinned && !self.glass.contains_key(&referent) {
					marks.visual_only.insert(referent);
					return true;
				}
			}
			marks.marked.insert(referent);
			if slot_idx.is_none() {
				let mut ancestor_ref = instance.parent();
				while let Some(ancestor) = document.dom.get_by_ref(ancestor_ref) {
					if props::class_is_a(ancestor.class.as_str(), "LayerCollector") {
						marks.marked.insert(ancestor_ref);
					}
					ancestor_ref = ancestor.parent();
				}
			}
			if in_character
				&& let Some(parent) = document.dom.get_by_ref(instance.parent())
			{
				for &child in parent.children() {
					if document.dom.get_by_ref(child).is_some_and(|sibling| props::is_a(sibling, "BasePart")) {
						marks.marked.insert(child);
					}
				}
			}
			return true;
		}
		if name == "Size" {
			let slot_idx = self.index(referent);
			*environment |= match slot_idx {
				Some(idx) => self.slots[idx].in_env,
				None => in_environment(document, referent),
			};
			marks.marked.insert(referent);
			framed_by_split(document, referent, &mut marks.marked, Some(&mut marks.gui_frame_only));
			if slot_idx.is_none() {
				let mut ancestor_ref = instance.parent();
				while let Some(ancestor) = document.dom.get_by_ref(ancestor_ref) {
					if props::class_is_a(ancestor.class.as_str(), "LayerCollector") {
						marks.marked.insert(ancestor_ref);
					}
					ancestor_ref = ancestor.parent();
				}
			}
			if self.humanoid_parents.contains_key(&instance.parent())
				&& let Some(parent) = document.dom.get_by_ref(instance.parent())
			{
				for &child in parent.children() {
					if document.dom.get_by_ref(child).is_some_and(|sibling| sibling.class == "Humanoid" || props::is_a(sibling, "BasePart")) {
						marks.marked.insert(child);
					}
				}
			}
			self.models_above(document, referent, None, &mut marks.marked, Some(&mut marks.gui_frame_only));
			self.read_by_split(document, referent, &mut marks.marked, &mut marks.gui_frame_only);
			return true;
		}
		false
	}

	/// Applies a plain `BasePart.CFrame` change directly to `scene.parts` and `self.occluders` in O(1).
	fn update_part_cframe(&mut self, document: &Document, index: usize, referent: Ref) -> bool {
		let Some(instance) = document.dom.get_by_ref(referent) else {
			return false;
		};
		let Some(cframe) = props::cframe(instance, "CFrame") else {
			return false;
		};
		let offsets = self.offsets[index];
		if self.slots[index].part {
			let part_idx = (self.bases[PARTS] + offsets[PARTS]) as usize;
			let existing = &self.scene.parts[part_idx];
			let new_seed = document.loaded_seed(referent).unwrap_or_else(|| super::super::part_seed(glam::Vec3::from(cframe.translation), existing.size));
			if !affine_bits_eq(existing.cframe, cframe) || existing.seed != new_seed {
				let cframe_changed = !affine_bits_eq(existing.cframe, cframe);
				let lightgrid_dirty = cframe_changed && crate::render::lightgrid::is_filler(existing);
				let local_filler_dirty = cframe_changed && crate::render::lightgrid::is_local_filler(existing);
				let seed_changed = existing.seed != new_seed;
				let part = Arc::make_mut(&mut self.scene.parts[part_idx]);
				part.cframe = cframe;
				part.seed = new_seed;
				let uid = next_part_uid();
				self.part_uids[part_idx] = uid;
				self.record_part_edit(
					part_idx,
					LivePartEdit {
						cframe: !seed_changed,
						full: seed_changed,
						lightgrid_dirty,
						local_filler_dirty,
						new_uid: uid,
						..Default::default()
					},
				);
			}
		}
		if self.slots[index].counts[OCCLUDERS] == 1 {
			let occ_idx = (self.bases[OCCLUDERS] + offsets[OCCLUDERS]) as usize;
			if self.occluders[occ_idx].frame != cframe {
				self.occluders_mut()[occ_idx].frame = cframe;
			}
		}
		true
	}

	/// Updates tiled `Texture` offsets/studs on a plain drawn `BasePart` in place without re-running
	/// `extract_part`, `step_occluders`, or `note_reads`. Returns `false` to fall back to `step()`.
	fn update_part_tiling(&mut self, document: &Document, index: usize, referent: Ref) -> bool {
		let Some(instance) = document.dom.get_by_ref(referent) else {
			return false;
		};
		let slot = self.slots[index];
		if !slot.part || slot.counts[PARTS] != 1 {
			return false;
		}
		let part_idx = (self.bases[PARTS] + self.offsets[index][PARTS]) as usize;
		let existing = &self.scene.parts[part_idx];
		if existing.shadow_only {
			return false;
		}
		let expected = existing.decals.len();
		let mut decal_i = 0usize;
		for &child_ref in instance.children() {
			let Some(child) = document.dom.get_by_ref(child_ref) else {
				continue;
			};
			if matches!(child.class.as_str(), "Decal" | "Texture") {
				if props::content(child, &["TextureContent", "Texture"]).is_none() {
					continue;
				}
				if decal_i >= expected {
					return false;
				}
				let is_tex = child.class.as_str() == "Texture";
				if is_tex != existing.decals[decal_i].tiling.is_some() {
					return false;
				}
				decal_i += 1;
			}
		}
		if decal_i != expected {
			return false;
		}
		let mut changed = false;
		let mut check_di = 0usize;
		for &child_ref in instance.children() {
			let Some(child) = document.dom.get_by_ref(child_ref) else {
				continue;
			};
			if matches!(child.class.as_str(), "Decal" | "Texture") {
				if props::content(child, &["TextureContent", "Texture"]).is_none() {
					continue;
				}
				if let Some(tiling) = &existing.decals[check_di].tiling
					&& (tiling.studs_per_tile_u.to_bits() != props::f32(child, "StudsPerTileU", 2.0).to_bits()
						|| tiling.studs_per_tile_v.to_bits() != props::f32(child, "StudsPerTileV", 2.0).to_bits()
						|| tiling.offset_studs_u.to_bits() != props::f32(child, "OffsetStudsU", 0.0).to_bits()
						|| tiling.offset_studs_v.to_bits() != props::f32(child, "OffsetStudsV", 0.0).to_bits())
				{
					changed = true;
					break;
				}
				check_di += 1;
			}
		}
		if !changed {
			return true;
		}
		let part = Arc::make_mut(&mut self.scene.parts[part_idx]);
		let mut di = 0usize;
		for &child_ref in instance.children() {
			let Some(child) = document.dom.get_by_ref(child_ref) else {
				continue;
			};
			if matches!(child.class.as_str(), "Decal" | "Texture") {
				if props::content(child, &["TextureContent", "Texture"]).is_none() {
					continue;
				}
				if let Some(tiling) = &mut part.decals[di].tiling {
					tiling.studs_per_tile_u = props::f32(child, "StudsPerTileU", 2.0);
					tiling.studs_per_tile_v = props::f32(child, "StudsPerTileV", 2.0);
					tiling.offset_studs_u = props::f32(child, "OffsetStudsU", 0.0);
					tiling.offset_studs_v = props::f32(child, "OffsetStudsV", 0.0);
				}
				di += 1;
			}
		}
		let uid = next_part_uid();
		self.part_uids[part_idx] = uid;
		self.record_part_edit(part_idx, LivePartEdit { tiling: true, new_uid: uid, ..Default::default() });
		true
	}

	/// Updates `Color`, `Transparency`, and `Reflectance` on a plain drawn non-character `BasePart`
	/// in place when visibility stays drawn. Falls back to `step()` when visibility flips or the part
	/// is a character limb / shadow-only part.
	fn update_part_visual(&mut self, document: &Document, index: usize, referent: Ref) -> bool {
		let Some(instance) = document.dom.get_by_ref(referent) else {
			return false;
		};
		let slot = self.slots[index];
		if !slot.part || slot.counts[PARTS] != 1 {
			return false;
		}
		let part_idx = (self.bases[PARTS] + self.offsets[index][PARTS]) as usize;
		let existing = &self.scene.parts[part_idx];
		if existing.shadow_only || existing.in_character || existing.body_part.is_some() {
			return false;
		}
		let new_transparency = props::f32(instance, "Transparency", 0.0);
		let still_visible = new_transparency < 1.0 || !existing.decals.is_empty() || document.keep_invisible;
		if !still_visible {
			return false;
		}
		let new_color = props::color(instance, "Color", glam::Vec3::splat(163.0 / 255.0));
		let new_reflectance = props::f32(instance, "Reflectance", 0.0);
		let color_changed = existing.color != new_color;
		let refl_changed = existing.reflectance.to_bits() != new_reflectance.to_bits();
		let trans_changed = existing.transparency.to_bits() != new_transparency.to_bits();
		if !color_changed && !refl_changed && !trans_changed {
			return true;
		}
		let old_transparency = existing.transparency;
		let old_filler = crate::render::lightgrid::is_filler(existing);
		let old_local_filler = crate::render::lightgrid::is_local_filler(existing);
		let old_eligible = part_highlight_eligible(existing);
		let part = Arc::make_mut(&mut self.scene.parts[part_idx]);
		part.color = new_color;
		part.transparency = new_transparency;
		part.reflectance = new_reflectance;
		let lightgrid_dirty = trans_changed && (old_filler || crate::render::lightgrid::is_filler(part));
		let local_filler_dirty = trans_changed && (old_local_filler || crate::render::lightgrid::is_local_filler(part));
		if old_eligible != part_highlight_eligible(part) {
			self.highlights_dirty = true;
		}
		let is_full = color_changed || refl_changed;
		let uid = next_part_uid();
		self.part_uids[part_idx] = uid;
		self.record_part_edit(
			part_idx,
			LivePartEdit {
				transparency: !is_full && trans_changed,
				full: is_full,
				old_transparency: Some(old_transparency),
				lightgrid_dirty,
				local_filler_dirty,
				new_uid: uid,
				..Default::default()
			},
		);
		true
	}

	/// Updates only `part.skeleton` on a skinned `MeshPart` whose `Bone` moved, skipping
	/// `extract_part`, `path_of`, `collision::of`, `step_occluders`, `replace`, and `note_reads`.
	fn update_part_skeleton(&mut self, document: &Document, index: usize, referent: Ref, context: &mut Context) -> bool {
		let slot = self.slots[index];
		if !slot.part || slot.counts[PARTS] != 1 || !slot.skinned {
			return false;
		}
		let part_idx = (self.bases[PARTS] + self.offsets[index][PARTS]) as usize;
		if !matches!(self.scene.parts[part_idx].geometry, super::super::Geometry::MeshPart { .. }) {
			return false;
		}
		let joints = self.joints.get_or_insert_with(|| Joints::new(document));
		if self.scene.parts[part_idx].skeleton.as_ref().is_some_and(|s| s.face.is_none()) {
			let part = Arc::make_mut(&mut self.scene.parts[part_idx]);
			if let Some(skel_arc) = part.skeleton.as_mut() {
				let skel = Arc::make_mut(skel_arc);
				if super::super::bones::update_skeleton_in_place(document, joints, referent, skel) {
					let uid = next_part_uid();
					self.part_uids[part_idx] = uid;
					self.record_part_edit(part_idx, LivePartEdit { skeleton: true, new_uid: uid, ..Default::default() });
					return true;
				}
			}
		}
		let skeletons = context.skeletons.get_or_insert_with(|| Skeletons::with_joints(joints));
		let new_skel = skeletons.for_part(document, referent);
		let had_skel = self.scene.parts[part_idx].skeleton.is_some();
		let has_skel = new_skel.is_some();
		let part = Arc::make_mut(&mut self.scene.parts[part_idx]);
		part.skeleton = new_skel;
		let is_full = !had_skel || !has_skel;
		let uid = next_part_uid();
		self.part_uids[part_idx] = uid;
		self.record_part_edit(
			part_idx,
			LivePartEdit {
				skeleton: !is_full,
				full: is_full,
				new_uid: uid,
				..Default::default()
			},
		);
		true
	}

	/// Updates only a `SurfaceGui`, `BillboardGui`, or `Humanoid` `NameTag`'s world placement in O(1)
	/// when only its adornee/Head `CFrame` changed (skipping `.rbxm` serialization and `GuiDom` rebuild).
	/// Returns `false` to fall back to a full `step()`.
	fn update_gui_frame(&mut self, document: &Document, index: usize, referent: Ref) -> bool {
		let slot = self.slots[index];
		if slot.counts[GUIS] != 1 || slot.counts[WARNINGS] != 0 || slot.counts[SKIPPED] != 0 || slot.counts[OCCLUDERS] != 0 {
			return false;
		}
		let Some(instance) = document.dom.get_by_ref(referent) else {
			return false;
		};
		let gui_idx = (self.bases[GUIS] + self.offsets[index][GUIS]) as usize;
		let gui = &mut self.scene.guis[gui_idx];
		if let GuiKind::NameTag(tag) = &mut gui.kind {
			let Some(holder) = document.dom.get_by_ref(instance.parent()) else {
				return false;
			};
			let head = holder
				.children()
				.iter()
				.filter_map(|&child| document.dom.get_by_ref(child))
				.find(|child| child.name == "Head" && props::is_a(child, "BasePart"));
			let Some(head) = head else {
				return false;
			};
			let Some(cframe) = props::cframe(head, "CFrame") else {
				return false;
			};
			tag.head = glam::Vec3::from(cframe.translation);
			self.name_tags_dirty = true;
			return true;
		}
		if !gui.viewports.is_empty() || !matches!(gui.kind, GuiKind::Surface(_) | GuiKind::Billboard(_)) {
			return false;
		}
		let Some(kind) = guis::world_gui_kind(document, instance) else {
			return false;
		};
		gui.kind = kind;
		true
	}

	/// Patches changed 2D properties of a pure-2D direct-DOM world GUI in place (zero `WeakDom`
	/// clone, incremental FNV-1a hash from the earliest modified DFS node). Returns `false` to
	/// fall back to full `step()` + `replace()`.
	fn update_gui_props(&mut self, document: &Document, index: usize, referent: Ref, props: &[(Ref, rbx_dom_weak::Ustr)]) -> bool {
		let slot = self.slots[index];
		if slot.counts[GUIS] != 1 || slot.counts[WARNINGS] != 0 || slot.counts[SKIPPED] != 0 || slot.counts[OCCLUDERS] != 0 {
			return false;
		}
		let gui_idx = (self.bases[GUIS] + self.offsets[index][GUIS]) as usize;
		let Some(patch) = self.gui_patches.get_mut(&referent) else {
			return false;
		};
		patch.patch_props(document, &mut self.scene.guis[gui_idx], props)
	}

	/// Updates a `Beam`'s attachment CFrames and scalar visual properties in place without re-reading
	/// `path_of`, `Color`/`Transparency` sequences, `Texture`, or running `overwrite()`.
	fn update_beam(&mut self, document: &Document, index: usize, referent: Ref) -> bool {
		let slot = self.slots[index];
		if slot.counts[BEAMS] != 1 || slot.counts[WARNINGS] != 0 {
			return false;
		}
		let Some(instance) = document.dom.get_by_ref(referent) else {
			return false;
		};
		if !props::bool(instance, "Enabled", true) {
			return false;
		}
		let attachment = |name: &str| -> Option<glam::Affine3A> {
			let Some(Variant::Ref(target)) = props::get(instance, name) else {
				return None;
			};
			if target.is_none() || !super::super::beams::drawn(document, *target) {
				return None;
			}
			super::super::beams::world_cframe(document, *target)
		};
		let (Some(a0), Some(a1)) = (attachment("Attachment0"), attachment("Attachment1")) else {
			return false;
		};
		let beam_idx = (self.bases[BEAMS] + self.offsets[index][BEAMS]) as usize;
		let beam = &mut self.scene.beams[beam_idx];
		beam.attachment0 = a0;
		beam.attachment1 = a1;
		beam.brightness = props::f32(instance, "Brightness", 1.0);
		beam.light_emission = props::f32(instance, "LightEmission", 0.0);
		beam.light_influence = props::f32(instance, "LightInfluence", 0.0);
		beam.texture = props::content(instance, &["TextureContent", "Texture"]);
		beam.texture_length = props::f32(instance, "TextureLength", 1.0);
		beam.texture_mode = props::enum_value(instance, "TextureMode", 0);
		beam.texture_speed = props::f32(instance, "TextureSpeed", 1.0);
		beam.width0 = props::f32(instance, "Width0", 1.0);
		beam.width1 = props::f32(instance, "Width1", 1.0);
		beam.curve_size0 = props::f32(instance, "CurveSize0", 0.0);
		beam.curve_size1 = props::f32(instance, "CurveSize1", 0.0);
		beam.segments = props::i32(instance, "Segments", 10).max(1) as u32;
		beam.face_camera = props::bool(instance, "FaceCamera", false);
		beam.z_offset = props::f32(instance, "ZOffset", 0.0);
		true
	}

	/// Updates a `Trail`'s attachment world CFrames in place when only its attachments moved.
	fn update_trail_frame(&mut self, document: &Document, index: usize, referent: Ref) -> bool {
		let slot = self.slots[index];
		if slot.counts[TRAILS] != 1 || slot.counts[WARNINGS] != 0 {
			return false;
		}
		let Some(instance) = document.dom.get_by_ref(referent) else {
			return false;
		};
		let (Some(a0), Some(a1)) = (props::reference(instance, "Attachment0"), props::reference(instance, "Attachment1")) else {
			return false;
		};
		let trail_idx = (self.bases[TRAILS] + self.offsets[index][TRAILS]) as usize;
		let trail = &mut self.scene.trails[trail_idx];
		if trail.attachment0 != a0 || trail.attachment1 != a1 {
			return false;
		}
		let (Some(cf0), Some(cf1)) = (super::super::beams::world_cframe(document, a0), super::super::beams::world_cframe(document, a1)) else {
			return false;
		};
		trail.cframe0 = cf0;
		trail.cframe1 = cf1;
		true
	}

	/// Updates a plain `ParticleEmitter`'s spawn CFrame in place when only its parent `Attachment`
	/// or `BasePart` moved.
	fn update_emitter_frame(&mut self, document: &Document, index: usize, referent: Ref) -> bool {
		let slot = self.slots[index];
		if slot.counts[PARTICLES] != 1 || slot.counts[WARNINGS] != 0 {
			return false;
		}
		let Some(instance) = document.dom.get_by_ref(referent) else {
			return false;
		};
		let emitter_idx = (self.bases[PARTICLES] + self.offsets[index][PARTICLES]) as usize;
		let emitter = &mut self.scene.particles[emitter_idx];
		if emitter.mount.is_some() || emitter.follow.is_some() {
			return false;
		}
		let parent_ref = instance.parent();
		let Some(parent) = document.dom.get_by_ref(parent_ref) else {
			return false;
		};
		let new_cf = if emitter.attachment {
			if !props::is_a(parent, "Attachment") {
				return false;
			}
			let Some(cf) = super::super::beams::world_cframe(document, parent_ref) else {
				return false;
			};
			cf
		} else if props::is_a(parent, "BasePart") {
			let Some(cf) = props::cframe(parent, "CFrame") else {
				return false;
			};
			cf
		} else {
			return false;
		};
		emitter.cframe = new_cf;
		true
	}

	/// Puts back what history faded in place ([`KeptWalk::faded`]).
	fn unfade(&mut self) {
		if self.faded.is_empty() {
			return;
		}
		self.settle(self.slots.len());
		let faded: Vec<(Ref, Vec<NumberKeys>)> = self.faded.iter().map(|(referent, keys)| (*referent, keys.clone())).collect();
		for (referent, keys) in faded {
			let Some(index) = self.index(referent) else {
				continue;
			};
			let start = (self.bases[PARTICLES] + self.offsets[index][PARTICLES]) as usize;
			let emitters = self.scene.particles[start..start + self.slots[index].counts[PARTICLES] as usize].iter_mut().filter(|emitter| emitter.mount.is_some());
			for (emitter, keys) in emitters.zip(keys) {
				emitter.transparency = keys;
			}
		}
	}

	/// The Lighting's environment, the Clouds and the materials.
	fn read_environment(&mut self, document: &Document) {
		self.scene.environment = environment(document).unwrap_or_default();
		let materials = match document.material_service.and_then(|service| document.dom.get_by_ref(service)) {
			Some(service) => read_material_service(document, service),
			None => without_material_service(document),
		};
		let base = self.bases[VARIANTS] as usize;
		let walked: Vec<MaterialVariant> = if self.scene.materials.variants.len() >= base { self.scene.materials.variants.drain(base..).collect() } else { Vec::new() };
		self.bases[VARIANTS] = materials.variants.len() as u32;
		self.scene.materials = materials;
		self.scene.materials.variants.extend(walked);
	}

	/// One instance's step ([`walk_one`]), alone.
	fn step(&mut self, document: &Document, referent: Ref, context: &mut Context, update_reads: bool) -> Entries {
		let Some(instance) = document.dom.get_by_ref(referent) else {
			return Entries::default();
		};
		if !slot_can_emit(document, instance) {
			return Entries::default();
		}
		let class = instance.class.as_str();
		if self.without_screen
			&& class == "ScreenGui"
			&& document.dom.get_by_ref(instance.parent()).is_some_and(|p| matches!(p.class.as_str(), "PlayerGui" | "StarterGui"))
		{
			return Entries::default();
		}
		if self.without_screen
			&& matches!(class, "SurfaceGui" | "BillboardGui")
			&& crate::render::r_interface::world_gui_direct()
			&& !crate::render::r_interface::world_guis_through_disk()
		{
			let mut entries = Entries::default();
			if let Some((gui, patch)) = guis::read_direct_with_patch(document, referent, instance, &mut entries.warnings, &mut entries.skipped) {
				entries.guis.push(gui);
				entries.gui_patch = patch;
			}
			step_occluders(document, referent, instance, &mut entries.occluders);
			if update_reads {
				self.note_reads(document, referent, instance, false);
			}
			return entries;
		}
		let skinned = class == "MeshPart" && props::bool(instance, "HasSkinnedMesh", false);
		let mut scene = std::mem::take(&mut self.scratch);
		let mut part_indices = std::mem::take(&mut self.scratch_part_indices);
		let mut highlights = std::mem::take(&mut self.scratch_highlights);
		let mut any_highlights = std::mem::take(&mut self.scratch_any_highlights);
		let mut invisible_glass = std::mem::take(&mut self.scratch_invisible_glass);
		let mut emitters = std::mem::take(&mut self.scratch_emitters);
		part_indices.clear();
		highlights.clear();
		any_highlights.clear();
		invisible_glass.clear();
		emitters.clear();
		if class == "ParticleEmitter" {
			let mut warnings = Vec::new();
			let emitter = super::super::particles::read(document, referent, instance, &mut warnings);
			emitters.insert(referent, (emitter, warnings));
		}
		let skeletons = if skinned {
			let joints = self.joints.get_or_insert_with(|| Joints::new(document));
			context.skeletons.get_or_insert_with(|| Skeletons::with_joints(joints))
		} else {
			&mut context.plain
		};
		walk_one(document, referent, &mut scene, skeletons, &mut context.characters, &mut part_indices, &mut highlights, &mut any_highlights, &mut invisible_glass, &mut emitters);
		let mut entries = Entries {
			parts: std::mem::take(&mut scene.parts),
			lights: std::mem::take(&mut scene.lights),
			beams: std::mem::take(&mut scene.beams),
			particles: std::mem::take(&mut scene.particles),
			trails: std::mem::take(&mut scene.trails),
			guis: std::mem::take(&mut scene.guis),
			skipped: std::mem::take(&mut scene.skipped_guis),
			variants: std::mem::take(&mut scene.materials.variants),
			warnings: std::mem::take(&mut scene.warnings),
			part: part_indices.contains_key(&referent),
			highlight: any_highlights.first().map(|_| !highlights.is_empty()),
			glass: invisible_glass.remove(&referent),
			skinned,
			..Default::default()
		};
		self.scratch = scene;
		self.scratch_part_indices = part_indices;
		self.scratch_highlights = highlights;
		self.scratch_any_highlights = any_highlights;
		self.scratch_invisible_glass = invisible_glass;
		self.scratch_emitters = emitters;
		if entries.warnings.iter().any(|warning| warning.ends_with(UNFITTED)) {
			let (unfitted, warnings): (Vec<String>, Vec<String>) = std::mem::take(&mut entries.warnings).into_iter().partition(|warning| warning.ends_with(UNFITTED));
			entries.warnings = warnings;
			entries.unfitted = unfitted.into_iter().map(|warning| warning.strip_suffix(UNFITTED).unwrap_or(&warning).to_string()).collect();
		}
		if self.without_screen {
			entries.guis.retain(|gui| !matches!(gui.kind, GuiKind::Screen(_) | GuiKind::Chrome(_)));
		}
		step_occluders(document, referent, instance, &mut entries.occluders);
		if update_reads {
			self.note_reads(document, referent, instance, skinned);
		}
		entries
	}

	/// Notes what a step read through references, a parent's frame or joints ([`KeptWalk::readers`]).
	fn note_reads(&mut self, document: &Document, referent: Ref, instance: &Instance, skinned: bool) {
		let mut read: Vec<Ref> = Vec::new();
		let class = instance.class.as_str();
		let gui = props::class_is_a(class, "LayerCollector");
		// what it names (a GUI: anything in it names)
		let named = |instance: &Instance, read: &mut Vec<Ref>| {
			for value in instance.properties.values() {
				if let Variant::Ref(target) = value
					&& target.is_some()
				{
					frame_reads(document, *target, read);
				}
			}
		};
		named(instance, &mut read);
		if gui {
			for inside in subtree(document, referent).into_iter().skip(1) {
				if let Some(inside) = document.dom.get_by_ref(inside) {
					named(inside, &mut read);
				}
			}
		}
		// the frame it hangs from
		if gui
			|| matches!(class, "ParticleEmitter" | "Fire" | "Smoke" | "Sparkles" | "Explosion" | "ForceField" | "Attachment" | "Bone" | "Humanoid" | "Beam" | "Trail")
			|| super::super::constraints::is_drawn_class(class)
		{
			frame_reads(document, instance.parent(), &mut read);
		}
		// a skeleton's: the parts joined to it, their Bones
		if skinned && let Some(joints) = &self.joints {
			for part in joints.joined_to(referent) {
				read.push(part);
				for inside in subtree(document, part) {
					if document.dom.get_by_ref(inside).is_some_and(|instance| instance.class == "Bone") {
						read.push(inside);
					}
				}
			}
		}
		for target in read {
			if target == referent {
				continue;
			}
			let readers = self.readers.entry(target).or_default();
			if !readers.contains(&referent) {
				readers.push(referent);
				self.bone_host.clear();
			}
		}
	}

	/// Marks what a property's change may change (module docs).
	fn mark_property(&mut self, document: &Document, referent: Ref, name: &str, marked: &mut FastSet<Ref>, environment: &mut bool) {
		let Some(instance) = document.dom.get_by_ref(referent) else {
			return;
		};
		*environment |= match self.index(referent) {
			Some(idx) => self.slots[idx].in_env,
			None => in_environment(document, referent),
		};
		marked.insert(referent);
		if name == "Name" {
			let all = subtree(document, referent);
			for &inside in &all {
				self.lineage.remove(&inside);
			}
			marked.extend(all);
			self.lineage_stale = true;
			// (an emitter's seed counts its namesakes before it)
			if let Some(parent) = document.dom.get_by_ref(instance.parent()) {
				marked.extend(parent.children().iter().copied().filter(|&child| document.dom.get_by_ref(child).is_some_and(|child| child.class == instance.class)));
			}
		}
		framed_by(document, referent, marked);
		above(document, referent, marked);
		let part = props::is_a(instance, "BasePart");
		if self.humanoid_parents.contains_key(&instance.parent())
			&& let Some(parent) = document.dom.get_by_ref(instance.parent())
		{
			for &child in parent.children() {
				let Some(sibling) = document.dom.get_by_ref(child) else {
					continue;
				};
				if sibling.class == "Humanoid" || (props::is_a(sibling, "BasePart") && !(part && name == "CFrame")) {
					marked.insert(child);
				}
			}
		}
		if part || props::is_a(instance, "Model") {
			self.models_above(document, referent, None, marked, None);
		}
		if instance.class == "Bone" {
			// (a skeleton reads the Bones under a part joined to it)
			let mut current = instance.parent();
			while let Some(ancestor) = document.dom.get_by_ref(current) {
				self.read_by(current, marked);
				if props::is_a(ancestor, "BasePart") {
					break;
				}
				current = ancestor.parent();
			}
		}
		self.read_by(referent, marked);
	}

	/// Marks what moving `referent` from `old` (none: it came) may change (module docs).
	fn mark_moved(&mut self, document: &Document, referent: Ref, old: Ref, marked: &mut FastSet<Ref>, environment: &mut bool) {
		*environment |= in_environment(document, referent) || in_environment(document, old) || document.dom.get_by_ref(old).is_some_and(|old| matches!(old.class.as_str(), "Workspace" | "Terrain"));
		let new = document.dom.get_by_ref(referent).map_or(Ref::none(), |instance| instance.parent());
		*environment |= document.dom.get_by_ref(new).is_some_and(|new| matches!(new.class.as_str(), "Workspace" | "Terrain"));
		for parent in [old, new] {
			if document.dom.get_by_ref(parent).is_some() {
				self.mark_children(document, parent, referent, marked);
			}
		}
		// what read anything in it: whether it is drawn, its frame
		for inside in subtree(document, referent) {
			self.read_by(inside, marked);
			self.lineage.remove(&inside);
		}
		self.lineage_stale = true;
	}

	/// Marks what a change to `parent`'s children (`child` in or out of them, or moved among them) may change.
	fn mark_children(&mut self, document: &Document, parent: Ref, child: Ref, marked: &mut FastSet<Ref>) {
		let Some(instance) = document.dom.get_by_ref(parent) else {
			return;
		};
		marked.insert(parent);
		above(document, child_or(parent, child, document), marked);
		self.models_above(document, child_or(parent, child, document), None, marked, None);
		self.models_above(document, parent, None, marked, None);
		let humanoid = document.dom.get_by_ref(child).is_some_and(|child| child.class == "Humanoid");
		if humanoid {
			marked.extend(subtree(document, parent));
		} else if self.humanoid_parents.contains_key(&parent) || holds_humanoid(document, instance) {
			marked.extend(instance.children().iter().copied().filter(|&sibling| document.dom.get_by_ref(sibling).is_some_and(|sibling| sibling.class == "Humanoid" || props::is_a(sibling, "BasePart"))));
		}
		// (an emitter's seed counts its namesakes before it)
		marked.extend(instance.children().iter().copied().filter(|&sibling| document.dom.get_by_ref(sibling).is_some_and(|sibling| matches!(sibling.class.as_str(), "ParticleEmitter" | "Fire" | "Smoke" | "Sparkles" | "Explosion" | "ForceField"))));
		self.read_by(parent, marked);
	}

	fn read_by(&self, referent: Ref, marked: &mut FastSet<Ref>) {
		if let Some(readers) = self.readers.get(&referent) {
			marked.extend(readers.iter().copied());
		}
	}

	fn read_by_bone(&self, referent: Ref, marked: &mut FastSet<Ref>, skeleton_only: &mut FastSet<Ref>) -> bool {
		if let Some(readers) = self.readers.get(&referent) {
			for &reader in readers {
				if let Some(i) = self.index(reader) {
					let slot = self.slots[i];
					if slot.skinned && slot.part && slot.counts[PARTS] == 1 && !slot.in_env {
						skeleton_only.insert(reader);
						continue;
					}
				}
				marked.insert(reader);
			}
			!readers.is_empty()
		} else {
			false
		}
	}

	fn read_by_split(&self, document: &Document, referent: Ref, marked: &mut FastSet<Ref>, gui_frame_only: &mut FastSet<Ref>) {
		if let Some(readers) = self.readers.get(&referent) {
			for &reader in readers {
				if document.dom.get_by_ref(reader).is_some_and(|inst| matches!(inst.class.as_str(), "SurfaceGui" | "BillboardGui")) {
					gui_frame_only.insert(reader);
				} else {
					marked.insert(reader);
				}
			}
		}
	}

	fn read_by_cframe(&self, document: &Document, referent: Ref, marks: &mut FastMarks) -> bool {
		if let Some(readers) = self.readers.get(&referent) {
			for &reader in readers {
				match document.dom.get_by_ref(reader).map(|inst| inst.class.as_str()) {
					Some("SurfaceGui" | "BillboardGui") => {
						marks.gui_frame_only.insert(reader);
					}
					Some("Beam") => {
						marks.beam_only.insert(reader);
					}
					Some("Trail") => {
						marks.trail_only.insert(reader);
					}
					Some("ParticleEmitter") => {
						marks.emitter_frame_only.insert(reader);
					}
					_ => {
						if let Some(i) = self.index(reader) {
							let slot = self.slots[i];
							if slot.skinned && slot.part && slot.counts[PARTS] == 1 && slot.counts[LIGHTS] == 0 && !slot.in_env {
								marks.skeleton_only.insert(reader);
								continue;
							}
						}
						marks.marked.insert(reader);
					}
				}
			}
			!readers.is_empty()
		} else {
			false
		}
	}

	/// The slot of `referent`'s index.
	fn index(&self, referent: Ref) -> Option<usize> {
		self.ids.get(&referent).map(|&id| self.at[id as usize] as usize)
	}

	/// The end of the slots under the one at `index` (its subtree's).
	fn block_end(&self, index: usize) -> usize {
		let depth = self.slots[index].depth;
		let mut end = index + 1;
		while end < self.slots.len() && self.slots[end].depth > depth {
			end += 1;
		}
		end
	}

	/// Where `referent`'s subtree goes in the walk, and its depth: after the subtree of its nearest sibling before it
	/// that the walk holds, else after its parent; `None` when the walk does not meet it (out of the roots, or in a GUI).
	fn place(&self, document: &Document, referent: Ref) -> Option<(usize, u32)> {
		let instance = document.dom.get_by_ref(referent)?;
		if let Some(position) = document.roots.iter().position(|&root| root == referent) {
			let before = document.roots[..position].iter().rev().find_map(|&root| self.index(root));
			return Some((before.map_or(0, |index| self.block_end(index)), 0));
		}
		let parent = instance.parent();
		let parent_index = self.index(parent)?;
		if document.dom.get_by_ref(parent).is_some_and(|parent| props::class_is_a(parent.class.as_str(), "LayerCollector")) {
			return None;
		}
		let siblings = document.dom.get_by_ref(parent)?.children();
		let position = siblings.iter().position(|&sibling| sibling == referent)?;
		let before = siblings[..position].iter().rev().find_map(|&sibling| self.index(sibling));
		Some((before.map_or(parent_index + 1, |index| self.block_end(index)), self.slots[parent_index].depth + 1))
	}

	/// Each slot's offsets known up to `index` (inclusive, while there is a slot there).
	fn settle(&mut self, index: usize) {
		let index = index.min(self.slots.len().saturating_sub(1));
		while self.valid <= index && self.valid < self.slots.len() {
			let offsets = match self.valid {
				0 => [0; LISTS],
				at => {
					let mut offsets = self.offsets[at - 1];
					for (offset, count) in offsets.iter_mut().zip(self.slots[at - 1].counts) {
						*offset += count;
					}
					offsets
				}
			};
			self.offsets[self.valid] = offsets;
			self.valid += 1;
		}
	}

	/// The offsets of the slot at `index`, or past the last slot's entries.
	fn offsets_at(&mut self, index: usize) -> [u32; LISTS] {
		if index >= self.slots.len() {
			return self.totals;
		}
		self.settle(index);
		self.offsets[index]
	}

	/// Puts `block`'s slots (a subtree's, in walk order) and their entries in at `index`.
	fn insert(&mut self, document: &Document, index: usize, block: Vec<(Ref, u32, Entries)>) {
		if block.is_empty() {
			return;
		}
		let offsets = self.offsets_at(index);
		let mut lists = Entries::default();
		let mut slots = Vec::with_capacity(block.len());
		for (referent, depth, mut entries) in block {
			let gui_patch = entries.gui_patch.take();
			let id = match self.free.pop() {
				Some(id) => id,
				None => {
					self.at.push(u32::MAX);
					(self.at.len() - 1) as u32
				}
			};
			self.ids.insert(referent, id);
			let counts = entries.counts();
			for (total, count) in self.totals.iter_mut().zip(counts) {
				*total += count;
			}
			if entries.highlight.is_some() {
				self.highlight_count += 1;
			}
			if let Some(inst) = document.dom.get_by_ref(referent) {
				let parent = inst.parent();
				if inst.class == "Humanoid" {
					self.humanoid_parent_of.insert(referent, parent);
					*self.humanoid_parents.entry(parent).or_insert(0) += 1;
				} else if matches!(inst.class.as_str(), "Attachment" | "Bone" | "BillboardGui")
					&& document.dom.get_by_ref(parent).is_some_and(|p| props::is_a(p, "Model") && p.class != "Workspace")
				{
					self.model_framed_parent_of.insert(referent, parent);
					self.model_framed.entry(parent).or_default().push(referent);
				}
			}
			let in_env = in_environment(document, referent);
			slots.push(Slot { referent, depth, id, counts, part: entries.part, highlight: entries.highlight, skinned: entries.skinned, in_env });
			self.keep_aside(referent, &entries);
			if gui_patch.is_some() {
				self.set_gui_patch(referent, gui_patch);
			}
			if entries.particles.iter().chain(&lists.particles).next().is_some() || !entries.beams.is_empty() || !entries.trails.is_empty() {
				self.lineage_stale = true;
			}
			lists.parts.extend(entries.parts);
			lists.lights.extend(entries.lights);
			lists.beams.extend(entries.beams);
			lists.particles.extend(entries.particles);
			lists.trails.extend(entries.trails);
			lists.guis.extend(entries.guis);
			lists.skipped.extend(entries.skipped);
			lists.variants.extend(entries.variants);
			lists.warnings.extend(entries.warnings);
			lists.occluders.extend(entries.occluders);
		}
		self.highlights_dirty = true;
		self.splice(offsets, [0; LISTS], lists);
		let count = slots.len();
		self.slots.splice(index..index, slots);
		self.offsets.splice(index..index, std::iter::repeat_n([0; LISTS], count));
		self.valid = self.valid.min(index);
		for (at, slot) in self.slots.iter().enumerate().skip(index) {
			self.at[slot.id as usize] = at as u32;
		}
	}

	/// Takes the slots from `index` to `end` and their entries out.
	fn remove(&mut self, index: usize, end: usize) {
		let offsets = self.offsets_at(index);
		let mut counts = [0; LISTS];
		for slot in &self.slots[index..end] {
			for (count, slot_count) in counts.iter_mut().zip(slot.counts) {
				*count += slot_count;
			}
		}
		self.highlights_dirty = true;
		let removed = self.splice(offsets, counts, Entries::default());
		if !removed.particles.is_empty() || !removed.beams.is_empty() || !removed.trails.is_empty() {
			self.lineage_stale = true;
		}
		for (total, count) in self.totals.iter_mut().zip(counts) {
			*total -= count;
		}
		for slot in self.slots.drain(index..end) {
			if slot.highlight.is_some() {
				self.highlight_count -= 1;
			}
			if let Some(parent) = self.humanoid_parent_of.remove(&slot.referent)
				&& let Some(count) = self.humanoid_parents.get_mut(&parent)
			{
				*count -= 1;
				if *count == 0 {
					self.humanoid_parents.remove(&parent);
				}
			}
			if let Some(parent) = self.model_framed_parent_of.remove(&slot.referent)
				&& let Some(list) = self.model_framed.get_mut(&parent)
			{
				if let Some(pos) = list.iter().position(|&r| r == slot.referent) {
					list.swap_remove(pos);
				}
				if list.is_empty() {
					self.model_framed.remove(&parent);
				}
			}
			self.ids.remove(&slot.referent);
			self.at[slot.id as usize] = u32::MAX;
			self.free.push(slot.id);
			self.glass.remove(&slot.referent);
			self.unfitted.remove(&slot.referent);
			self.faded.remove(&slot.referent);
			if let Some(old) = self.gui_patches.remove(&slot.referent) {
				for &doc_ref in old.doc_to_order.keys() {
					if doc_ref != slot.referent && self.gui_descendant_owner.get(&doc_ref) == Some(&slot.referent) {
						self.gui_descendant_owner.remove(&doc_ref);
					}
				}
			}
		}
		self.offsets.drain(index..end);
		self.valid = self.valid.min(index);
		for (at, slot) in self.slots.iter().enumerate().skip(index) {
			self.at[slot.id as usize] = at as u32;
		}
	}

	/// Puts a slot's new entries in place of its old ones.
	fn replace(&mut self, index: usize, mut entries: Entries) {
		let offsets = self.offsets_at(index);
		let old_slot = self.slots[index];
		let old = old_slot.counts;
		let counts = entries.counts();
		let referent = old_slot.referent;
		let gui_patch = entries.gui_patch.take();
		let had_glass = self.glass.contains_key(&referent);
		self.keep_aside(referent, &entries);
		if gui_patch.is_some() || self.gui_patches.contains_key(&referent) {
			self.set_gui_patch(referent, gui_patch);
		}
		let had_highlight = old_slot.highlight.is_some();
		let has_highlight = entries.highlight.is_some();
		if had_highlight != has_highlight {
			if has_highlight {
				self.highlight_count += 1;
			} else {
				self.highlight_count -= 1;
			}
		}
		let part_eligibility_changed = if old_slot.part && entries.part && old[PARTS] == counts[PARTS] && counts[PARTS] >= 1 {
			let old_part = &self.scene.parts[(self.bases[PARTS] + offsets[PARTS]) as usize];
			let new_part = &entries.parts[0];
			part_highlight_eligible(old_part) != part_highlight_eligible(new_part)
		} else {
			old_slot.part != entries.part || old[PARTS] != counts[PARTS]
		};
		if had_highlight || has_highlight || part_eligibility_changed || had_glass || entries.glass.is_some() {
			self.highlights_dirty = true;
		}
		if entries.guis.iter().any(|gui| matches!(gui.kind, GuiKind::NameTag(_))) {
			self.name_tags_dirty = true;
		}
		let slot = &mut self.slots[index];
		let old_bone_host_ok = slot.skinned && slot.part && slot.counts[PARTS] == 1 && !slot.in_env;
		let new_bone_host_ok = entries.skinned && entries.part && counts[PARTS] == 1 && !slot.in_env;
		(slot.part, slot.highlight, slot.skinned, slot.counts) = (entries.part, entries.highlight, entries.skinned, counts);
		if old_bone_host_ok != new_bone_host_ok {
			self.bone_host.clear();
		}
		let bases = self.bases;
		let start = |list: usize| (bases[list] + offsets[list]) as usize;
		if old[PARTICLES] > 0 || old[BEAMS] > 0 || old[TRAILS] > 0 || counts[PARTICLES] > 0 || counts[BEAMS] > 0 || counts[TRAILS] > 0 {
			let p_old = &self.scene.particles[start(PARTICLES)..start(PARTICLES) + old[PARTICLES] as usize];
			let b_old = &self.scene.beams[start(BEAMS)..start(BEAMS) + old[BEAMS] as usize];
			let t_old = &self.scene.trails[start(TRAILS)..start(TRAILS) + old[TRAILS] as usize];
			let same = p_old.len() == entries.particles.len()
				&& b_old.len() == entries.beams.len()
				&& t_old.len() == entries.trails.len()
				&& p_old.iter().zip(&entries.particles).all(|(a, b)| a.path == b.path && a.referent == b.referent)
				&& b_old.iter().zip(&entries.beams).all(|(a, b)| a.path == b.path && a.referent == b.referent)
				&& t_old.iter().zip(&entries.trails).all(|(a, b)| a.path == b.path && a.referent == b.referent);
			if !same {
				self.lineage_stale = true;
			}
		}
		if counts == old {
			self.overwrite(offsets, counts, entries);
		} else {
			self.splice(offsets, old, entries);
			for ((total, count), old) in self.totals.iter_mut().zip(counts).zip(old) {
				*total = *total + count - old;
			}
			self.valid = self.valid.min(index + 1);
		}
	}

	/// Overwrites a slot's entries in place when every list's count is unchanged (zero allocations or shifts).
	fn overwrite(&mut self, offsets: [u32; LISTS], counts: [u32; LISTS], entries: Entries) {
		fn write_slice<T>(dst: &mut [T], start: usize, src: Vec<T>) {
			for (slot, value) in dst[start..start + src.len()].iter_mut().zip(src) {
				*slot = value;
			}
		}
		let bases = self.bases;
		let start = |list: usize| (bases[list] + offsets[list]) as usize;
		if counts[PARTS] > 0 {
			let start_p = start(PARTS);
			for (offset, new_part) in entries.parts.into_iter().enumerate() {
				let p_idx = start_p + offset;
				let old_part = &self.scene.parts[p_idx];
				let lightgrid_dirty = (crate::render::lightgrid::is_filler(old_part) || crate::render::lightgrid::is_filler(&new_part))
					&& !crate::render::live_gpu::part_lightgrid_same(old_part, &new_part);
				let local_filler_dirty = (crate::render::lightgrid::is_local_filler(old_part) || crate::render::lightgrid::is_local_filler(&new_part))
					&& !crate::render::live_gpu::part_local_filler_same(old_part, &new_part);
				let diff = crate::render::live_gpu::classify_part_diff(old_part, &new_part);
				let old_transparency = Some(old_part.transparency);
				self.scene.parts[p_idx] = new_part;
				if diff != crate::render::live_gpu::PartDiff::Same || lightgrid_dirty || local_filler_dirty {
					let uid = next_part_uid();
					self.part_uids[p_idx] = uid;
					let edit = match diff {
						crate::render::live_gpu::PartDiff::Same => LivePartEdit {
							lightgrid_dirty,
							local_filler_dirty,
							new_uid: uid,
							..Default::default()
						},
						crate::render::live_gpu::PartDiff::Fast { cframe, tiling, transparency } => LivePartEdit {
							cframe,
							tiling,
							transparency,
							old_transparency,
							lightgrid_dirty,
							local_filler_dirty,
							new_uid: uid,
							..Default::default()
						},
						crate::render::live_gpu::PartDiff::SkinnedPose { cframe } => LivePartEdit {
							cframe,
							skeleton: true,
							lightgrid_dirty,
							local_filler_dirty,
							new_uid: uid,
							..Default::default()
						},
						crate::render::live_gpu::PartDiff::Full => LivePartEdit {
							full: true,
							old_transparency,
							lightgrid_dirty,
							local_filler_dirty,
							new_uid: uid,
							..Default::default()
						},
					};
					self.record_part_edit(p_idx, edit);
				}
			}
		}
		if counts[LIGHTS] > 0 {
			write_slice(&mut self.scene.lights, start(LIGHTS), entries.lights);
		}
		if counts[BEAMS] > 0 {
			write_slice(&mut self.scene.beams, start(BEAMS), entries.beams);
		}
		if counts[PARTICLES] > 0 {
			write_slice(&mut self.scene.particles, start(PARTICLES), entries.particles);
		}
		if counts[TRAILS] > 0 {
			write_slice(&mut self.scene.trails, start(TRAILS), entries.trails);
		}
		if counts[GUIS] > 0 {
			write_slice(&mut self.scene.guis, start(GUIS), entries.guis);
		}
		if counts[SKIPPED] > 0 {
			write_slice(&mut self.scene.skipped_guis, start(SKIPPED), entries.skipped);
		}
		if counts[VARIANTS] > 0 {
			write_slice(&mut self.scene.materials.variants, start(VARIANTS), entries.variants);
		}
		if counts[WARNINGS] > 0 {
			write_slice(&mut self.scene.warnings, start(WARNINGS), entries.warnings);
		}
		if counts[OCCLUDERS] > 0 {
			let start_occ = start(OCCLUDERS);
			let end_occ = start_occ + entries.occluders.len();
			if self.occluders[start_occ..end_occ] != entries.occluders[..] {
				let occluders = self.occluders_mut();
				write_slice(occluders, start_occ, entries.occluders);
			}
		}
	}

	/// What a step keeps beside its entries: its invisible Glass, its layered clothing, a ForceField's fades.
	fn keep_aside(&mut self, referent: Ref, entries: &Entries) {
		match &entries.glass {
			Some(part) => {
				self.glass.insert(referent, part.clone());
			}
			None => {
				self.glass.remove(&referent);
			}
		}
		if entries.unfitted.is_empty() {
			self.unfitted.remove(&referent);
		} else {
			self.unfitted.insert(referent, entries.unfitted.clone());
		}
		let fades: Vec<NumberKeys> = entries.particles.iter().filter(|emitter| emitter.mount.is_some()).map(|emitter| emitter.transparency.clone()).collect();
		if fades.is_empty() {
			self.faded.remove(&referent);
		} else {
			self.faded.insert(referent, fades);
		}
	}

	/// Puts `entries` in place of the `counts` entries at `offsets` in each list, giving back those.
	fn splice(&mut self, offsets: [u32; LISTS], counts: [u32; LISTS], entries: Entries) -> Entries {
		let bases = self.bases;
		let range = |list: usize| {
			let start = (bases[list] + offsets[list]) as usize;
			start..start + counts[list] as usize
		};
		let occ_range = range(OCCLUDERS);
		let occluders = if !occ_range.is_empty() || !entries.occluders.is_empty() {
			self.occluders_mut().splice(occ_range, entries.occluders).collect()
		} else {
			Vec::new()
		};
		let parts_range = range(PARTS);
		let new_parts_len = entries.parts.len();
		if !parts_range.is_empty() || new_parts_len > 0 {
			if !self.frame_removed_filler || !self.frame_removed_local_filler {
				for old_part in &self.scene.parts[parts_range.clone()] {
					if !self.frame_removed_filler && crate::render::lightgrid::is_filler(old_part) {
						self.frame_removed_filler = true;
					}
					if !self.frame_removed_local_filler && crate::render::lightgrid::is_local_filler(old_part) {
						self.frame_removed_local_filler = true;
					}
				}
			}
			self.part_uids.splice(parts_range.clone(), (0..new_parts_len).map(|_| next_part_uid()));
			self.frame_resized = true;
		}
		let scene = &mut self.scene;
		Entries {
			parts: scene.parts.splice(parts_range, entries.parts).collect(),
			lights: scene.lights.splice(range(LIGHTS), entries.lights).collect(),
			beams: scene.beams.splice(range(BEAMS), entries.beams).collect(),
			particles: scene.particles.splice(range(PARTICLES), entries.particles).collect(),
			trails: scene.trails.splice(range(TRAILS), entries.trails).collect(),
			guis: scene.guis.splice(range(GUIS), entries.guis).collect(),
			skipped: scene.skipped_guis.splice(range(SKIPPED), entries.skipped).collect(),
			variants: scene.materials.variants.splice(range(VARIANTS), entries.variants).collect(),
			warnings: scene.warnings.splice(range(WARNINGS), entries.warnings).collect(),
			occluders,
			..Default::default()
		}
	}

	/// What the walk's end and the notes add ([`super::finish_walk`], [`super::noted`]), from the slots.
	fn finish(&mut self, document: &Document) {
		self.settle(self.slots.len());
		let base_parts = (self.bases[PARTS] + self.totals[PARTS]) as usize;
		let rebuild_highlights = self.highlights_dirty || self.scene.parts.len() != base_parts + self.scene.kept_glass.len();
		let scene = &mut self.scene;
		scene.warnings.truncate((self.bases[WARNINGS] + self.totals[WARNINGS]) as usize);
		scene.guis.truncate((self.bases[GUIS] + self.totals[GUIS]) as usize);
		scene.skipped_guis.truncate((self.bases[SKIPPED] + self.totals[SKIPPED]) as usize);
		if rebuild_highlights {
			self.highlights_dirty = false;
			let prev_len = scene.parts.len();
			if prev_len > base_parts {
				for old_part in &scene.parts[base_parts..] {
					if crate::render::lightgrid::is_filler(old_part) {
						self.frame_removed_filler = true;
					}
					if crate::render::lightgrid::is_local_filler(old_part) {
						self.frame_removed_local_filler = true;
					}
				}
				self.frame_resized = true;
			}
			scene.parts.truncate(base_parts);
			self.part_uids.truncate(base_parts);
			scene.kept_glass.clear();
			let highlights: Vec<(Ref, bool)> = if self.highlight_count == 0 {
				Vec::new()
			} else {
				self.slots.iter().filter_map(|slot| slot.highlight.map(|enabled| (slot.referent, enabled))).collect()
			};
			let mut part_indices: FastMap<Ref, usize> = FastMap::default();
			if !highlights.is_empty() {
				let mut glass_left: FastSet<Ref> = self.glass.keys().copied().collect();
				for &(referent, _) in &highlights {
					for adorned in adorned_parts(document, referent) {
						if let Some(&id) = self.ids.get(&adorned) {
							let index = self.at[id as usize] as usize;
							if self.slots[index].part {
								part_indices.insert(adorned, (self.bases[PARTS] + self.offsets[index][PARTS]) as usize);
							}
						}
						// (not a character's: read_highlight)
						if glass_left.remove(&adorned)
							&& let Some(part) = self.glass.get(&adorned).filter(|part| !part.in_character)
						{
							part_indices.insert(adorned, scene.parts.len());
							scene.kept_glass.push(scene.parts.len());
							scene.parts.push(Arc::new(part.clone()));
							self.part_uids.push(next_part_uid());
							self.frame_resized = true;
						}
					}
				}
			}
			scene.highlights = highlights.iter().filter(|(_, enabled)| *enabled).filter_map(|&(referent, _)| read_highlight(document, referent, &part_indices, &scene.parts)).collect();
			if scene.highlights.len() > MAX_HIGHLIGHTS {
				self.highlight_overflow_warning = Some(format!("{} Highlights: Studio draws at most {MAX_HIGHLIGHTS} at once (the first {MAX_HIGHLIGHTS} in the file drawn)", scene.highlights.len()));
				scene.highlights.truncate(MAX_HIGHLIGHTS);
			} else {
				self.highlight_overflow_warning = None;
			}
		}
		if document.is_place && document.material_service.is_none() && !scene.parts.is_empty() {
			scene.warnings.push("the place has no MaterialService: its parts draw with the pre-2022 materials, as Roblox loads such a file (a MaterialService with Use2022Materials on draws the 2022 ones)".into());
		}
		if let Some(warning) = &self.highlight_overflow_warning {
			scene.warnings.push(warning.clone());
		}
		if self.lineage_stale {
			self.lineage_stale = false;
			let effects = scene.particles.iter().filter_map(|emitter| emitter.referent.map(|referent| (&emitter.path, referent)));
			let mut named: std::collections::HashMap<String, Ref> = std::collections::HashMap::new();
			for (path, referent) in effects.chain(scene.beams.iter().map(|beam| (&beam.path, beam.referent))).chain(scene.trails.iter().map(|trail| (&trail.path, trail.referent))) {
				named.entry(path.clone()).or_insert(referent);
			}
			let kept = &mut self.lineage;
			scene.lineage = named.into_iter().map(|(path, referent)| (path, kept.entry(referent).or_insert_with(|| document.lineage(referent)).clone())).collect();
		}
		// the layered clothing items, in one line (noted)
		if !self.unfitted.is_empty() {
			let mut items: Vec<(usize, &Vec<String>)> = self.unfitted.iter().filter_map(|(referent, items)| self.ids.get(referent).map(|&id| (self.at[id as usize] as usize, items))).collect();
			items.sort_unstable_by_key(|(index, _)| *index);
			let count: usize = items.iter().map(|(_, items)| items.len()).sum();
			if let Some(first) = items.first().and_then(|(_, items)| items.first()) {
				let (what, them, they) = match count {
					1 => (format!("{first}: layered clothing"), "it", "it"),
					count => (format!("{count} layered clothing items ({first} and {} more)", count - 1), "them", "they"),
				};
				scene.warnings.push(format!("{what} not fitted to the body as Roblox fits it: r-object draws {them} as made, so {they} may hide inside the body or stand off it"));
			}
		}
		self.starter_guis = 0;
		if !self.without_screen {
			for &referent in document.starter_guis() {
				if let Some(instance) = document.dom.get_by_ref(referent)
					&& instance.class == "ScreenGui"
					&& let Some(gui) = guis::read(document, referent, instance, &mut scene.warnings, &mut scene.skipped_guis)
				{
					scene.guis.push(gui);
					self.starter_guis += 1;
				}
			}
		}
		// the name tags' occluders and viewer (noted)
		if self.name_tags_dirty {
			self.name_tags_dirty = false;
			self.occluders_detached = false;
			if scene.guis.iter().any(|gui| matches!(gui.kind, GuiKind::NameTag(_))) {
				let viewer = guis::viewer(document).map(Arc::new);
				for gui in &mut scene.guis {
					guis::tag_team(document, gui, &mut scene.warnings);
					if let GuiKind::NameTag(tag) = &mut gui.kind {
						tag.occluders = self.occluders.clone();
						tag.viewer = viewer.clone();
					}
				}
			}
		} else if self.occluders_detached {
			self.occluders_detached = false;
			for gui in &mut scene.guis {
				if let GuiKind::NameTag(tag) = &mut gui.kind {
					tag.occluders = self.occluders.clone();
				}
			}
		}
	}

	/// The steps framed by the Models at and above `referent`: their attachments and unadorned/self-adorned
	/// `BillboardGui`s (a Model's pivot and box). Uses `self.model_framed` (O(1) lookup per ancestor)
	/// instead of scanning every child of large container Models.
	fn models_above(
		&self,
		document: &Document,
		referent: Ref,
		cframe_only_part: Option<Ref>,
		marked: &mut FastSet<Ref>,
		mut gui_frame_only: Option<&mut FastSet<Ref>>,
	) {
		if self.model_framed.is_empty() {
			return;
		}
		let mut current = referent;
		while let Some(instance) = document.dom.get_by_ref(current) {
			if let Some(children) = self.model_framed.get(&current) {
				let pivot_affected = match cframe_only_part {
					None => true,
					Some(moved_part) => {
						if let Some(primary) = props::reference(instance, "PrimaryPart")
							&& document.dom.get_by_ref(primary).and_then(|p| props::cframe(p, "CFrame")).is_some()
						{
							primary == moved_part
						} else {
							props::cframe(instance, "WorldPivotData").is_none()
						}
					}
				};
				for &child in children {
					let Some(inside) = document.dom.get_by_ref(child) else {
						continue;
					};
					let class = inside.class.as_str();
					if matches!(class, "Attachment" | "Bone") {
						if pivot_affected {
							marked.insert(child);
							framed_by_split(document, child, marked, gui_frame_only.as_deref_mut());
						}
					} else if class == "BillboardGui" {
						let adornee = props::reference(inside, "Adornee");
						if adornee.is_none() || adornee == Some(current) {
							if let Some(gui_only) = gui_frame_only.as_deref_mut() {
								gui_only.insert(child);
							} else {
								marked.insert(child);
							}
						}
					}
				}
			}
			current = instance.parent();
		}
	}
}

/// The instances at and under `referent` in the walk's order, each with its depth (`depth` its own), not into a GUI
/// ([`super::walk_order`]).
fn walk_order(document: &Document, referent: Ref, depth: u32, order: &mut Vec<(Ref, u32)>) {
	let mut stack = vec![(referent, depth)];
	while let Some((referent, depth)) = stack.pop() {
		let Some(instance) = document.dom.get_by_ref(referent) else {
			continue;
		};
		order.push((referent, depth));
		if props::class_is_a(instance.class.as_str(), "LayerCollector") {
			continue;
		}
		stack.extend(instance.children().iter().rev().map(|&child| (child, depth + 1)));
	}
}

/// Every instance at and under `referent`.
fn subtree(document: &Document, referent: Ref) -> Vec<Ref> {
	let mut found = Vec::new();
	let mut stack = vec![referent];
	while let Some(current) = stack.pop() {
		let Some(instance) = document.dom.get_by_ref(current) else {
			continue;
		};
		found.push(current);
		stack.extend(instance.children().iter().copied());
	}
	found
}

/// Whether a drawn `Part` qualifies for a `Highlight` (matching `extract::read_highlight`).
#[inline]
fn part_highlight_eligible(part: &Part) -> bool {
	!part.shadow_only
		&& if part.in_character {
			part.transparency < 1.0
		} else {
			part.transparency <= super::super::OPAQUE_TRANSPARENCY || part.material == 1568
		}
}

/// Whether `walk_one`, `step_occluders`, or `note_reads` can ever emit anything for `instance`
/// under its current parent. Classes outside this set (e.g. `Model`, `Folder`, `Script`, `Decal`,
/// `PointLight`, `Attachment`/`Bone` under a `BasePart` or `Attachment`, undrawn Constraint
/// subclasses) always produce empty `Entries`.
fn slot_can_emit(document: &Document, instance: &Instance) -> bool {
	let class = instance.class.as_str();
	if props::class_is_a(class, "LayerCollector")
		|| class == "Humanoid"
		|| (props::class_is_a(class, "BasePart") && class != "Terrain")
		|| matches!(
			class,
			"Highlight" | "Beam" | "WrapLayer" | "ParticleEmitter" | "Trail" | "Fire" | "Smoke" | "Sparkles" | "Explosion" | "ForceField" | "MaterialVariant"
		)
		|| super::super::constraints::is_drawn_class(class)
	{
		return true;
	}
	if matches!(class, "Attachment" | "Bone") {
		return document.dom.get_by_ref(instance.parent()).is_some_and(|parent| !props::is_a(parent, "BasePart") && !props::is_a(parent, "Attachment"));
	}
	false
}

/// Whether an `Attachment` or `Bone` (or any nested `Attachment`/`Bone` under it) holds a Light.
fn attachment_has_light(document: &Document, referent: Ref) -> bool {
	let Some(instance) = document.dom.get_by_ref(referent) else {
		return false;
	};
	for &child in instance.children() {
		let Some(inside) = document.dom.get_by_ref(child) else {
			continue;
		};
		match inside.class.as_str() {
			"PointLight" | "SpotLight" | "SurfaceLight" => return true,
			"Attachment" | "Bone" => {
				if attachment_has_light(document, child) {
					return true;
				}
			}
			_ => {}
		}
	}
	false
}

/// What a step framed by `referent` hangs from it: its emitting children, down through all but parts, Models and GUIs.
fn framed_by(document: &Document, referent: Ref, marked: &mut FastSet<Ref>) {
	framed_by_split(document, referent, marked, None);
}

/// Like [`framed_by_split`], also routing pure `CFrame`-dependent `Beam`, `Trail`, and
/// `ParticleEmitter` children into their O(1) in-place update sets. Returns `true` when every
/// visited descendant is a `Bone` (no emitters, lights, attachments, parts, or other classes),
/// allowing non-leaf rig `Bone`s to be cached in `KeptWalk::bone_host`.
fn framed_by_cframe(document: &Document, referent: Ref, marks: &mut FastMarks) -> bool {
	thread_local! {
		static STACK: std::cell::RefCell<Vec<Ref>> = const { std::cell::RefCell::new(Vec::new()) };
	}
	let Some(instance) = document.dom.get_by_ref(referent) else {
		return true;
	};
	if instance.children().is_empty() {
		return true;
	}
	STACK.with(|cell| {
		let mut stack = cell.borrow_mut();
		stack.clear();
		stack.extend_from_slice(instance.children());
		let mut only_bones = true;
		while let Some(current) = stack.pop() {
			let Some(instance) = document.dom.get_by_ref(current) else {
				continue;
			};
			let class = instance.class.as_str();
			if class != "Bone" {
				only_bones = false;
			}
			if slot_can_emit(document, instance) {
				only_bones = false;
				match class {
					"SurfaceGui" | "BillboardGui" => {
						marks.gui_frame_only.insert(current);
					}
					"Beam" => {
						marks.beam_only.insert(current);
					}
					"Trail" => {
						marks.trail_only.insert(current);
					}
					"ParticleEmitter" => {
						marks.emitter_frame_only.insert(current);
					}
					_ => {
						marks.marked.insert(current);
					}
				}
			}
			if !(props::class_is_a(class, "BasePart") || props::class_is_a(class, "Model") || props::class_is_a(class, "LayerCollector")) {
				stack.extend_from_slice(instance.children());
			}
		}
		only_bones
	})
}

/// Like [`framed_by`], routing pure world-GUI (`SurfaceGui` / `BillboardGui`) children into
/// `gui_frame_only` when provided (used on pure `CFrame` updates where 2D GUI content is unchanged).
fn framed_by_split(document: &Document, referent: Ref, marked: &mut FastSet<Ref>, mut gui_frame_only: Option<&mut FastSet<Ref>>) {
	let Some(instance) = document.dom.get_by_ref(referent) else {
		return;
	};
	if instance.children().is_empty() {
		return;
	}
	let mut stack: Vec<Ref> = instance.children().to_vec();
	while let Some(current) = stack.pop() {
		let Some(instance) = document.dom.get_by_ref(current) else {
			continue;
		};
		let class = instance.class.as_str();
		if slot_can_emit(document, instance) {
			if let Some(gui_only) = gui_frame_only.as_deref_mut()
				&& matches!(class, "SurfaceGui" | "BillboardGui")
			{
				gui_only.insert(current);
			} else {
				marked.insert(current);
			}
		}
		if !(props::class_is_a(class, "BasePart") || props::class_is_a(class, "Model") || props::class_is_a(class, "LayerCollector")) {
			stack.extend(instance.children().iter().copied());
		}
	}
}

/// The steps above `referent` that read their children: its ancestors up to the first part, and every GUI.
fn above(document: &Document, referent: Ref, marked: &mut FastSet<Ref>) {
	let mut current = document.dom.get_by_ref(referent).map_or(Ref::none(), |instance| instance.parent());
	let mut past_part = false;
	while let Some(instance) = document.dom.get_by_ref(current) {
		if !past_part {
			if slot_can_emit(document, instance) {
				marked.insert(current);
			}
			past_part = props::is_a(instance, "BasePart");
		} else if props::class_is_a(instance.class.as_str(), "LayerCollector") {
			marked.insert(current);
		}
		current = instance.parent();
	}
}

/// `child` when it is in the document, else `parent` (what a change below `parent` starts from).
fn child_or(parent: Ref, child: Ref, document: &Document) -> Ref {
	if document.dom.get_by_ref(child).is_some_and(|instance| instance.parent() == parent) { child } else { parent }
}

/// Whether a model holds a Humanoid (its parts are a character's).
fn holds_humanoid(document: &Document, instance: &Instance) -> bool {
	instance.children().iter().any(|&child| document.dom.get_by_ref(child).is_some_and(|child| child.class == "Humanoid"))
}

/// What a step reading `referent`'s frame reads: up its attachment chain to the part, or to a Model's pivot (its
/// PrimaryPart, or every part in it). Stops at `Workspace` (which does not provide a Model frame).
fn frame_reads(document: &Document, referent: Ref, read: &mut Vec<Ref>) {
	let mut current = referent;
	while let Some(instance) = document.dom.get_by_ref(current) {
		let class = instance.class.as_str();
		if class == "Workspace" {
			return;
		}
		read.push(current);
		if props::class_is_a(class, "Model") {
			if let Some(Variant::Ref(primary)) = instance.properties.get(&rbx_dom_weak::ustr("PrimaryPart"))
				&& primary.is_some()
			{
				read.push(*primary);
			}
			read.extend(subtree(document, current).into_iter().skip(1).filter(|&inside| document.dom.get_by_ref(inside).is_some_and(|inside| props::is_a(inside, "BasePart"))));
			return;
		}
		if !matches!(class, "Attachment" | "Bone") {
			return;
		}
		current = instance.parent();
	}
}

/// Whether a change at `referent` is one in the Lighting, the MaterialService or the Clouds ([`environment`]).
fn in_environment(document: &Document, referent: Ref) -> bool {
	let mut current = referent;
	while let Some(instance) = document.dom.get_by_ref(current) {
		if Some(current) == document.lighting || Some(current) == document.material_service || (current == referent && matches!(instance.class.as_str(), "Clouds" | "Terrain" | "Workspace")) {
			return true;
		}
		current = instance.parent();
	}
	false
}

/// The name tags' occluders a step adds ([`guis::occluders`]): its own part's, or a GUI's parts'.
fn step_occluders(document: &Document, referent: Ref, instance: &Instance, out: &mut Vec<Occluder>) {
	let gui = props::class_is_a(instance.class.as_str(), "LayerCollector");
	if !(gui || (props::is_a(instance, "BasePart") && instance.class != "Terrain")) {
		return;
	}
	// the Humanoid's model it belongs to: the nearest above it, up to its root
	let owner_of = |referent: Ref| {
		let mut current = referent;
		while let Some(ancestor) = document.dom.get_by_ref(current) {
			if ancestor.class == "Model" && holds_humanoid(document, ancestor) {
				return current;
			}
			if document.roots.contains(&current) {
				break;
			}
			current = ancestor.parent();
		}
		Ref::none()
	};
	let found = if gui { subtree(document, referent) } else { vec![referent] };
	for current in found {
		let Some(instance) = document.dom.get_by_ref(current) else {
			continue;
		};
		if props::is_a(instance, "BasePart")
			&& instance.class != "Terrain"
			&& (props::bool(instance, "CanCollide", true) || props::bool(instance, "CanQuery", true))
			&& let Some(cframe) = props::cframe(instance, "CFrame")
		{
			let size = props::vec3(instance, "Size", glam::Vec3::new(4.0, 1.0, 2.0)).abs();
			// Enum.PartType.Ball 0
			let ball = instance.class == "Part" && props::enum_value(instance, "Shape", 1) == 0;
			out.push(Occluder { frame: cframe, half: size * 0.5, ball, owner: owner_of(current) });
		}
	}
}

#[cfg(test)]
mod fuzz_tests {
	use super::*;
	use rbx_dom_weak::types::{CFrame, Color3, Matrix3, Variant, Vector3};
	use rbx_dom_weak::{InstanceBuilder, WeakDom, ustr};

	fn next_u64(rng: &mut u64) -> u64 {
		*rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
		*rng
	}

	fn rand_f32(rng: &mut u64, lo: f32, hi: f32) -> f32 {
		let u = ((next_u64(rng) >> 40) as f32) / ((1u32 << 24) as f32);
		lo + (hi - lo) * u
	}

	fn make_cframe(x: f32, y: f32, z: f32) -> Variant {
		Variant::CFrame(CFrame::new(Vector3::new(x, y, z), Matrix3::identity()))
	}

	/// 300-frame differential fuzz: `KeptWalk::update` (exercising O(1) `update_part_cframe`,
	/// in-place `overwrite`, `highlight_count`, `Arc::make_mut` occluders, reparents, spawns,
	/// despawns, lights, highlights, and glass) matches full `extract::extract` with 0 differing frames.
	#[test]
	fn kept_walk_300_frame_fuzz_matches_full_extract_zero_diff() {
		let mut dom = WeakDom::new(InstanceBuilder::new("DataModel"));
		let root = dom.root_ref();
		let ws = dom.insert(root, InstanceBuilder::new("Workspace"));
		let parked = dom.insert(root, InstanceBuilder::new("ReplicatedStorage"));
		let folder_a = dom.insert(ws, InstanceBuilder::new("Folder").with_name("FolderA"));
		let folder_b = dom.insert(ws, InstanceBuilder::new("Folder").with_name("FolderB"));

		let mut rng = 0x5eed_cafe_beef_1234u64;
		let mut parts: Vec<Ref> = Vec::new();
		for i in 0..48usize {
			let parent = if i % 2 == 0 { folder_a } else { folder_b };
			let r = dom.insert(
				parent,
				InstanceBuilder::new("Part")
					.with_name(format!("P{i}"))
					.with_property("CFrame", make_cframe(rand_f32(&mut rng, -50.0, 50.0), rand_f32(&mut rng, 0.0, 20.0), rand_f32(&mut rng, -50.0, 50.0)))
					.with_property("Size", Variant::Vector3(Vector3::new(2.0, 2.0, 2.0)))
					.with_property("Color", Variant::Color3(Color3::new(0.5, 0.6, 0.7)))
					.with_property("Transparency", Variant::Float32(0.0)),
			);
			parts.push(r);
		}
		// Attach a PointLight to part 0 so moving part 0 tests the non-plain-part fallback!
		let _light = dom.insert(
			parts[0],
			InstanceBuilder::new("PointLight")
				.with_name("Lamp")
				.with_property("Brightness", Variant::Float32(1.5))
				.with_property("Range", Variant::Float32(16.0)),
		);
		// Workspace-level Attachment + BillboardGui (tests Workspace exclusion in frame_reads/models_above).
		let ws_att = dom.insert(ws, InstanceBuilder::new("Attachment").with_name("WsAtt").with_property("CFrame", make_cframe(1.0, 2.0, 3.0)));
		let _ws_att_light = dom.insert(ws_att, InstanceBuilder::new("PointLight").with_name("WsLamp").with_property("Brightness", Variant::Float32(1.0)).with_property("Range", Variant::Float32(8.0)));
		let _ws_bb = dom.insert(ws, InstanceBuilder::new("BillboardGui").with_name("WsBB").with_property("Adornee", Variant::Ref(parts[1])));
		// SurfaceGui mounted directly on a moving BasePart (tests O(1) update_gui_frame) + invisible moving BasePart.
		let _part_sg = dom.insert(parts[7], InstanceBuilder::new("SurfaceGui").with_name("PanelSG"));
		let invis_part = dom.insert(
			folder_a,
			InstanceBuilder::new("Part")
				.with_name("InvisAnchor")
				.with_property("CFrame", make_cframe(0.0, 2.0, 0.0))
				.with_property("Size", Variant::Vector3(Vector3::new(2.0, 2.0, 2.0)))
				.with_property("Transparency", Variant::Float32(1.0)),
		);
		parts.push(invis_part);
		// Character Model with Humanoid + Head + moving Limb.
		let char_model = dom.insert(ws, InstanceBuilder::new("Model").with_name("Hero"));
		let _hum = dom.insert(char_model, InstanceBuilder::new("Humanoid").with_name("Humanoid"));
		let char_head = dom.insert(char_model, InstanceBuilder::new("Part").with_name("Head").with_property("CFrame", make_cframe(0.0, 5.0, 0.0)).with_property("Size", Variant::Vector3(Vector3::new(2.0, 1.0, 1.0))));
		let char_limb = dom.insert(char_model, InstanceBuilder::new("Part").with_name("LeftArm").with_property("CFrame", make_cframe(-2.0, 3.0, 0.0)).with_property("Size", Variant::Vector3(Vector3::new(1.0, 2.0, 1.0))));
		parts.push(char_head);
		parts.push(char_limb);
		// Model with PrimaryPart, Attachment, unadorned BillboardGui, and cross-adorned BillboardGui.
		let prop_model = dom.insert(ws, InstanceBuilder::new("Model").with_name("PropModel"));
		let prop_primary = dom.insert(prop_model, InstanceBuilder::new("Part").with_name("Root").with_property("CFrame", make_cframe(10.0, 1.0, 0.0)).with_property("Size", Variant::Vector3(Vector3::new(2.0, 2.0, 2.0))));
		let prop_child = dom.insert(prop_model, InstanceBuilder::new("Part").with_name("Wing").with_property("CFrame", make_cframe(13.0, 1.0, 0.0)).with_property("Size", Variant::Vector3(Vector3::new(2.0, 2.0, 2.0))));
		dom.get_by_ref_mut(prop_model).unwrap().properties.insert(ustr("PrimaryPart"), Variant::Ref(prop_primary));
		let _model_att = dom.insert(prop_model, InstanceBuilder::new("Attachment").with_name("PivotAtt").with_property("CFrame", make_cframe(0.0, 1.0, 0.0)));
		let _model_bb_self = dom.insert(prop_model, InstanceBuilder::new("BillboardGui").with_name("SelfBB"));
		let _model_bb_other = dom.insert(prop_model, InstanceBuilder::new("BillboardGui").with_name("OtherBB").with_property("Adornee", Variant::Ref(parts[3])));
		parts.push(prop_primary);
		parts.push(prop_child);
		// Attachments & Bone under BaseParts: one with PointLight, one plain driving a Beam + ParticleEmitter.
		let att_lit = dom.insert(parts[4], InstanceBuilder::new("Attachment").with_name("LitAtt").with_property("CFrame", make_cframe(0.0, 1.0, 0.0)));
		let _att_lamp = dom.insert(att_lit, InstanceBuilder::new("PointLight").with_name("AttLamp").with_property("Brightness", Variant::Float32(2.0)).with_property("Range", Variant::Float32(12.0)));
		let att_plain = dom.insert(parts[6], InstanceBuilder::new("Attachment").with_name("PlainAtt").with_property("CFrame", make_cframe(0.5, 0.0, 0.0)));
		let bone_nested = dom.insert(att_plain, InstanceBuilder::new("Bone").with_name("Bone0").with_property("CFrame", make_cframe(0.0, 0.5, 0.0)));
		let _emitter = dom.insert(bone_nested, InstanceBuilder::new("ParticleEmitter").with_name("Sparks"));
		let beam = dom.insert(
			ws,
			InstanceBuilder::new("Beam")
				.with_name("Laser")
				.with_property("Attachment0", Variant::Ref(att_lit))
				.with_property("Attachment1", Variant::Ref(att_plain)),
		);
		let _trail = dom.insert(
			ws,
			InstanceBuilder::new("Trail")
				.with_name("Ribbon")
				.with_property("Attachment0", Variant::Ref(att_lit))
				.with_property("Attachment1", Variant::Ref(att_plain)),
		);
		// Skinned MeshPart with direct child Bone + nested child Bone (exercises own-Bone marking in try_mark_attachment_cframe).
		let skinned_grass = dom.insert(
			folder_a,
			InstanceBuilder::new("MeshPart")
				.with_name("GrassPatch")
				.with_property("CFrame", make_cframe(0.0, 0.0, 0.0))
				.with_property("Size", Variant::Vector3(Vector3::new(4.0, 2.0, 4.0)))
				.with_property("MeshId", Variant::ContentId(rbx_dom_weak::types::ContentId::from("rbxassetid://777111")))
				.with_property("HasSkinnedMesh", Variant::Bool(true)),
		);
		let grass_bone_root = dom.insert(skinned_grass, InstanceBuilder::new("Bone").with_name("Root").with_property("CFrame", make_cframe(0.0, 0.5, 0.0)));
		let grass_bone_tip = dom.insert(grass_bone_root, InstanceBuilder::new("Bone").with_name("Tip").with_property("CFrame", make_cframe(0.0, 1.0, 0.0)));
		// Tiled Texture on parts[8] (exercises O(1) update_part_tiling).
		let tiled_tex = dom.insert(
			parts[8],
			InstanceBuilder::new("Texture")
				.with_name("ScrollTex")
				.with_property("Texture", Variant::ContentId(rbx_dom_weak::types::ContentId::from("rbxassetid://888222")))
				.with_property("OffsetStudsU", Variant::Float32(0.0))
				.with_property("OffsetStudsV", Variant::Float32(0.0))
				.with_property("StudsPerTileU", Variant::Float32(4.0))
				.with_property("StudsPerTileV", Variant::Float32(4.0)),
		);
		// Invisible BallSocketConstraint (drawn class) and AnimationConstraint (undrawn class).
		let ball_socket = dom.insert(
			ws,
			InstanceBuilder::new("BallSocketConstraint")
				.with_name("RigSocket")
				.with_property("Attachment0", Variant::Ref(att_lit))
				.with_property("Attachment1", Variant::Ref(att_plain))
				.with_property("Visible", Variant::Bool(false)),
		);
		let _anim_constraint = dom.insert(
			ws,
			InstanceBuilder::new("AnimationConstraint")
				.with_name("AnimC")
				.with_property("Attachment0", Variant::Ref(att_lit))
				.with_property("Attachment1", Variant::Ref(att_plain))
				.with_property("Visible", Variant::Bool(true)),
		);
		let attachments = [att_lit, att_plain, bone_nested, grass_bone_root, grass_bone_tip];
		let mut highlight_ref: Option<Ref> = None;

		let normalize_occluders = |scene: &Scene| -> Scene {
			let mut out = scene.clone();
			for gui in &mut out.guis {
				if let GuiKind::NameTag(tag) = &mut gui.kind {
					let mut occs = (*tag.occluders).clone();
					occs.sort_unstable_by_key(|o| {
						(
							o.frame.translation.x.to_bits(),
							o.frame.translation.y.to_bits(),
							o.frame.translation.z.to_bits(),
							o.half.x.to_bits(),
							o.half.y.to_bits(),
							o.half.z.to_bits(),
							o.ball,
						)
					});
					tag.occluders = Arc::new(occs);
				}
			}
			out
		};

		let mut doc = Document::new(dom);
		let mut kept = KeptWalk::new(&doc, false);
		assert_eq!(normalize_occluders(kept.scene()), normalize_occluders(&super::super::extract(&doc)), "frame 0");

		let mut spawned_id = 100usize;
		for step in 1..=300usize {
			let mut changes = Changes::default();
			// Move 3..10 parts via CFrame (most are plain parts hitting try_mark_part_cframe!)
			let moves = 3 + (next_u64(&mut rng) as usize % 8);
			for _ in 0..moves {
				if parts.is_empty() {
					break;
				}
				let r = parts[next_u64(&mut rng) as usize % parts.len()];
				if let Some(inst) = doc.dom.get_by_ref_mut(r) {
					inst.properties.insert(
						ustr("CFrame"),
						make_cframe(rand_f32(&mut rng, -80.0, 80.0), rand_f32(&mut rng, -10.0, 40.0), rand_f32(&mut rng, -80.0, 80.0)),
					);
					changes.props.push((r, ustr("CFrame")));
				}
			}
			// Move 1..3 attachments/bones via CFrame (exercises try_mark_attachment_cframe!).
			for _ in 0..(1 + (next_u64(&mut rng) as usize % 3)) {
				let a = attachments[next_u64(&mut rng) as usize % attachments.len()];
				if let Some(inst) = doc.dom.get_by_ref_mut(a) {
					inst.properties.insert(
						ustr("CFrame"),
						make_cframe(rand_f32(&mut rng, -4.0, 4.0), rand_f32(&mut rng, -4.0, 4.0), rand_f32(&mut rng, -4.0, 4.0)),
					);
					changes.props.push((a, ustr("CFrame")));
				}
			}
			// Mutate Texture tiling offsets every frame (exercises update_part_tiling).
			if let Some(inst) = doc.dom.get_by_ref_mut(tiled_tex) {
				inst.properties.insert(ustr("OffsetStudsU"), Variant::Float32(rand_f32(&mut rng, -5.0, 5.0)));
				inst.properties.insert(ustr("OffsetStudsV"), Variant::Float32(rand_f32(&mut rng, -5.0, 5.0)));
				changes.props.push((tiled_tex, ustr("OffsetStudsU")));
				changes.props.push((tiled_tex, ustr("OffsetStudsV")));
			}
			// Mutate Beam scalar visual props every frame (exercises O(1) update_beam).
			if let Some(inst) = doc.dom.get_by_ref_mut(beam) {
				inst.properties.insert(ustr("Brightness"), Variant::Float32(rand_f32(&mut rng, 0.2, 4.0)));
				inst.properties.insert(ustr("Width0"), Variant::Float32(rand_f32(&mut rng, 0.1, 3.0)));
				inst.properties.insert(ustr("Width1"), Variant::Float32(rand_f32(&mut rng, 0.1, 3.0)));
				changes.props.push((beam, ustr("Brightness")));
				changes.props.push((beam, ustr("Width0")));
				changes.props.push((beam, ustr("Width1")));
				if step % 23 == 0 {
					let en = (step / 23) % 2 == 1;
					inst.properties.insert(ustr("Enabled"), Variant::Bool(en));
					changes.props.push((beam, ustr("Enabled")));
				}
			}
			// Periodically mutate non-CFrame props, glass, highlights, reparent, spawn, or remove.
			match step % 14 {
				0 => {
					// Toggle BallSocketConstraint visibility (exercises invisible-constraint skip + wake-up).
					if let Some(inst) = doc.dom.get_by_ref_mut(ball_socket) {
						let vis = (step / 14) % 2 == 1;
						inst.properties.insert(ustr("Visible"), Variant::Bool(vis));
						changes.props.push((ball_socket, ustr("Visible")));
					}
				}
				2 => {
					// Mutate plain BasePart Color + Reflectance (exercises update_part_visual).
					if let Some(&r) = parts.get(10)
						&& let Some(inst) = doc.dom.get_by_ref_mut(r)
					{
						inst.properties.insert(ustr("Color"), Variant::Color3(Color3::new(rand_f32(&mut rng, 0.0, 1.0), rand_f32(&mut rng, 0.0, 1.0), rand_f32(&mut rng, 0.0, 1.0))));
						inst.properties.insert(ustr("Reflectance"), Variant::Float32(rand_f32(&mut rng, 0.0, 1.0)));
						changes.props.push((r, ustr("Color")));
						changes.props.push((r, ustr("Reflectance")));
					}
				}
				13 => {
					// Reparent att_plain between BasePart and prop_model (flips slot_can_emit!).
					let old_p = doc.dom.get_by_ref(att_plain).unwrap().parent();
					let new_p = if old_p == parts[6] { prop_model } else { parts[6] };
					doc.dom.transfer_within(att_plain, new_p);
					changes.parents.push((att_plain, old_p));
				}
				12 => {
					// Toggle PrimaryPart on prop_model.
					let next_primary = if (step / 14) % 2 == 0 { Ref::none() } else { prop_primary };
					doc.dom.get_by_ref_mut(prop_model).unwrap().properties.insert(ustr("PrimaryPart"), Variant::Ref(next_primary));
					changes.props.push((prop_model, ustr("PrimaryPart")));
				}
				1 => {
					if let Some(&r) = parts.get(next_u64(&mut rng) as usize % parts.len().max(1))
						&& let Some(inst) = doc.dom.get_by_ref_mut(r)
					{
						inst.properties.insert(ustr("Transparency"), Variant::Float32(rand_f32(&mut rng, 0.0, 1.0)));
						changes.props.push((r, ustr("Transparency")));
					}
				}
				3 => {
					// Toggle invisible Glass on a part (tests glass fast-path exclusion).
					if let Some(&r) = parts.get(2)
						&& let Some(inst) = doc.dom.get_by_ref_mut(r)
					{
						let glass = (step / 12) % 2 == 0;
						inst.properties.insert(ustr("Material"), Variant::Enum(rbx_dom_weak::types::Enum::from_u32(if glass { 1568 } else { 256 })));
						inst.properties.insert(ustr("Transparency"), Variant::Float32(if glass { 1.0 } else { 0.0 }));
						changes.props.push((r, ustr("Material")));
						changes.props.push((r, ustr("Transparency")));
					}
				}
				5 => {
					// Add or remove a Highlight (tests highlight_count tracking).
					if let Some(h) = highlight_ref.take() {
						doc.dom.transfer_within(h, parked);
						changes.parents.push((h, folder_a));
					} else {
						let h = doc.dom.insert(folder_a, InstanceBuilder::new("Highlight").with_name("HL"));
						highlight_ref = Some(h);
						changes.came.push(h);
					}
				}
				7 => {
					// Reparent a plain part between folders.
					if parts.len() > 5 {
						let r = parts[5];
						let old_parent = doc.dom.get_by_ref(r).unwrap().parent();
						let new_parent = if old_parent == folder_a { folder_b } else { folder_a };
						doc.dom.transfer_within(r, new_parent);
						changes.parents.push((r, old_parent));
					}
				}
				9 => {
					// Spawn a new part.
					let name = format!("S{spawned_id}");
					spawned_id += 1;
					let r = doc.dom.insert(
						folder_b,
						InstanceBuilder::new("Part")
							.with_name(name)
							.with_property("CFrame", make_cframe(rand_f32(&mut rng, -40.0, 40.0), 5.0, rand_f32(&mut rng, -40.0, 40.0)))
							.with_property("Size", Variant::Vector3(Vector3::new(3.0, 1.0, 3.0))),
					);
					parts.push(r);
					changes.came.push(r);
				}
				11 => {
					// Despawn the last spawned part (keep initial scene parts).
					if parts.len() > 53 {
						let r = parts.pop().unwrap();
						let old_parent = doc.dom.get_by_ref(r).unwrap().parent();
						doc.dom.transfer_within(r, parked);
						changes.parents.push((r, old_parent));
					}
				}
				_ => {}
			}
			kept.update(&doc, &changes);
			let reference = super::super::extract(&doc);
			assert_eq!(
				normalize_occluders(kept.scene()),
				normalize_occluders(&reference),
				"KeptWalk diverged from full extract on frame {step}"
			);
			assert_eq!(kept.scene(), KeptWalk::new(&doc, false).scene(), "KeptWalk::update diverged from KeptWalk::new on frame {step}");
		}
	}

	#[test]
	fn direct_world_gui_matches_read_dom_and_hashes_deterministically() {
		let mut dom = WeakDom::new(InstanceBuilder::new("DataModel"));
		let root = dom.root_ref();
		let ws = dom.insert(root, InstanceBuilder::new("Workspace"));
		let part = dom.insert(
			ws,
			InstanceBuilder::new("Part")
				.with_name("Board")
				.with_property("CFrame", make_cframe(0.0, 5.0, 0.0))
				.with_property("Size", Variant::Vector3(Vector3::new(8.0, 4.0, 1.0))),
		);
		let sg = dom.insert(part, InstanceBuilder::new("SurfaceGui").with_name("TimerGui"));
		let lbl = dom.insert(
			sg,
			InstanceBuilder::new("TextLabel")
				.with_name("Countdown")
				.with_property("Text", Variant::String("00:59".into()))
				.with_property("BackgroundTransparency", Variant::Float32(0.5)),
		);
		let mut doc = Document::new(dom);
		let mut kept = KeptWalk::new(&doc, true);
		let gui0 = kept.scene().guis.first().expect("SurfaceGui extracted").clone();
		assert!(gui0.dom.is_some(), "direct world GUI keeps GuiDom");
		let h0 = gui0.base_content_hash;

		// Change TextLabel.Text -> hash must change.
		doc.dom.get_by_ref_mut(lbl).unwrap().properties.insert(ustr("Text"), Variant::String("00:58".into()));
		let mut ch1 = Changes::default();
		ch1.props.push((lbl, ustr("Text")));
		kept.update(&doc, &ch1);
		let h1 = kept.scene().guis[0].base_content_hash;
		assert_ne!(h0, h1, "changing GUI text must change direct base_content_hash");

		// Change TextLabel.Text back -> hash must return to exact h0.
		doc.dom.get_by_ref_mut(lbl).unwrap().properties.insert(ustr("Text"), Variant::String("00:59".into()));
		let mut ch2 = Changes::default();
		ch2.props.push((lbl, ustr("Text")));
		kept.update(&doc, &ch2);
		let h2 = kept.scene().guis[0].base_content_hash;
		assert_eq!(h0, h2, "restoring GUI text must reproduce identical direct base_content_hash");
	}
}
