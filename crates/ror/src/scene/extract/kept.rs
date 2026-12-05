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

use rbx_dom_weak::Instance;
use rbx_dom_weak::types::{Ref, Variant};

use super::super::bones::{Joints, Skeletons};
use super::super::character::Characters;
use super::super::guis::{self, Gui, GuiKind, Occluder};
use super::super::load::Document;
use super::super::particles::{NumberKeys, ParticleEmitter};
use super::super::playback::Changes;
use super::super::{Light, MaterialVariant, Part, Scene, props};
use super::{FastMap, FastSet, MAX_HIGHLIGHTS, UNFITTED, adorned_parts, environment, read_highlight, read_material_service, walk_one, without_material_service};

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
	occluders: Vec<Occluder>,
	occluders_changed: bool,
	shared_occluders: Arc<Vec<Occluder>>,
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
			occluders: Vec::new(),
			occluders_changed: true,
			shared_occluders: Arc::new(Vec::new()),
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
			let entries = walk.step(document, referent, &mut context);
			block.push((referent, depth, entries));
		}
		walk.stepped = block.len();
		walk.insert(0, block);
		walk.finish(document);
		walk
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
		// the Roblox GUI history adds over the GUIs, and the ForceFields' fades
		self.scene.guis.truncate((self.bases[GUIS] + self.totals[GUIS]) as usize + self.starter_guis);
		self.unfade();
		if changes.props.is_empty() && changes.parents.is_empty() && changes.orders.is_empty() && changes.came.is_empty() {
			return;
		}
		let mut marked: FastSet<Ref> = FastSet::default();
		let mut moved: Vec<Ref> = Vec::new();
		let mut environment = false;
		let mut joints = true;
		for &(referent, name) in &changes.props {
			self.mark_property(document, referent, name.as_str(), &mut marked, &mut environment);
			if matches!(name.as_str(), "Part0" | "Part1") && self.joints.as_ref().is_some_and(|kept| !kept.hold(std::iter::once(super::super::playback::Change::Property(referent, name)))) {
				joints = false;
			}
		}
		for &(referent, old) in &changes.parents {
			self.mark_moved(document, referent, old, &mut marked, &mut environment);
			moved.push(referent);
			if self.joints.as_ref().is_some_and(|kept| !kept.hold(std::iter::once(super::super::playback::Change::Parent(referent, old)))) {
				joints = false;
			}
		}
		for &top in &changes.came {
			self.mark_moved(document, top, Ref::none(), &mut marked, &mut environment);
			moved.push(top);
			// (new joints)
			joints &= !subtree(document, top).iter().any(|&referent| document.dom.get_by_ref(referent).is_some_and(|instance| props::is_a(instance, "JointInstance") || instance.class == "WeldConstraint"));
		}
		for &parent in &changes.orders {
			if let Some(instance) = document.dom.get_by_ref(parent) {
				for &child in instance.children() {
					moved.push(child);
					self.mark_children(document, parent, child, &mut marked);
				}
			}
			joints = false;
		}
		if !joints {
			self.joints = None;
			marked.extend(self.slots.iter().filter(|slot| slot.skinned).map(|slot| slot.referent));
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
				let entries = self.step(document, referent, &mut context);
				block.push((referent, depth, entries));
			}
			self.moved += block.len();
			self.insert(index, block);
		}
		// the marked slots stepped again, in the walk's order
		let mut indices: Vec<usize> = marked.iter().filter(|referent| !fresh.contains(referent)).filter_map(|&referent| self.index(referent)).collect();
		indices.sort_unstable();
		for index in indices {
			let referent = self.slots[index].referent;
			let entries = self.step(document, referent, &mut context);
			self.replace(index, entries);
			self.stepped += 1;
		}
		self.stepped += fresh.len();
		self.finish(document);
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
	fn step(&mut self, document: &Document, referent: Ref, context: &mut Context) -> Entries {
		let Some(instance) = document.dom.get_by_ref(referent) else {
			return Entries::default();
		};
		let class = instance.class.as_str();
		let skinned = class == "MeshPart" && props::bool(instance, "HasSkinnedMesh", false);
		let mut scene = std::mem::take(&mut self.scratch);
		let mut part_indices: FastMap<Ref, usize> = FastMap::default();
		let (mut highlights, mut any_highlights) = (Vec::new(), Vec::new());
		let mut invisible_glass: FastMap<Ref, Part> = FastMap::default();
		let mut emitters: FastMap<Ref, (Option<ParticleEmitter>, Vec<String>)> = FastMap::default();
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
		if entries.warnings.iter().any(|warning| warning.ends_with(UNFITTED)) {
			let (unfitted, warnings): (Vec<String>, Vec<String>) = std::mem::take(&mut entries.warnings).into_iter().partition(|warning| warning.ends_with(UNFITTED));
			entries.warnings = warnings;
			entries.unfitted = unfitted.into_iter().map(|warning| warning.strip_suffix(UNFITTED).unwrap_or(&warning).to_string()).collect();
		}
		if self.without_screen {
			entries.guis.retain(|gui| !matches!(gui.kind, GuiKind::Screen(_) | GuiKind::Chrome(_)));
		}
		step_occluders(document, referent, instance, &mut entries.occluders);
		self.note_reads(document, referent, instance, skinned);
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
		if gui || matches!(class, "ParticleEmitter" | "Fire" | "Smoke" | "Sparkles" | "Explosion" | "ForceField" | "Attachment" | "Bone" | "Humanoid" | "Beam" | "Trail") || props::class_is_a(class, "Constraint") {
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
			}
		}
	}

	/// Marks what a property's change may change (module docs).
	fn mark_property(&mut self, document: &Document, referent: Ref, name: &str, marked: &mut FastSet<Ref>, environment: &mut bool) {
		let Some(instance) = document.dom.get_by_ref(referent) else {
			return;
		};
		*environment |= in_environment(document, referent);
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
		if let Some(parent) = document.dom.get_by_ref(instance.parent())
			&& holds_humanoid(document, parent)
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
			models_above(document, referent, marked);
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
		models_above(document, child_or(parent, child, document), marked);
		models_above(document, parent, marked);
		let humanoid = document.dom.get_by_ref(child).is_some_and(|child| child.class == "Humanoid");
		if humanoid {
			marked.extend(subtree(document, parent));
		} else if holds_humanoid(document, instance) {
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
	fn insert(&mut self, index: usize, block: Vec<(Ref, u32, Entries)>) {
		if block.is_empty() {
			return;
		}
		let offsets = self.offsets_at(index);
		let mut lists = Entries::default();
		let mut slots = Vec::with_capacity(block.len());
		for (referent, depth, entries) in block {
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
			slots.push(Slot { referent, depth, id, counts, part: entries.part, highlight: entries.highlight, skinned: entries.skinned });
			self.keep_aside(referent, &entries);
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
		if !lists.occluders.is_empty() {
			self.occluders_changed = true;
		}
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
		let removed = self.splice(offsets, counts, Entries::default());
		if !removed.particles.is_empty() || !removed.beams.is_empty() || !removed.trails.is_empty() {
			self.lineage_stale = true;
		}
		if !removed.occluders.is_empty() {
			self.occluders_changed = true;
		}
		for (total, count) in self.totals.iter_mut().zip(counts) {
			*total -= count;
		}
		for slot in self.slots.drain(index..end) {
			self.ids.remove(&slot.referent);
			self.at[slot.id as usize] = u32::MAX;
			self.free.push(slot.id);
			self.glass.remove(&slot.referent);
			self.unfitted.remove(&slot.referent);
			self.faded.remove(&slot.referent);
		}
		self.offsets.drain(index..end);
		self.valid = self.valid.min(index);
		for (at, slot) in self.slots.iter().enumerate().skip(index) {
			self.at[slot.id as usize] = at as u32;
		}
	}

	/// Puts a slot's new entries in place of its old ones.
	fn replace(&mut self, index: usize, entries: Entries) {
		let offsets = self.offsets_at(index);
		let old = self.slots[index].counts;
		let counts = entries.counts();
		let referent = self.slots[index].referent;
		self.keep_aside(referent, &entries);
		let slot = &mut self.slots[index];
		(slot.part, slot.highlight, slot.skinned, slot.counts) = (entries.part, entries.highlight, entries.skinned, counts);
		let start = |list: usize| (self.bases[list] + offsets[list]) as usize;
		// (an effect's path and referent name its lineage)
		let effects = |particles: &[ParticleEmitter], beams: &[super::super::beams::Beam], trails: &[super::super::trails::Trail]| -> Vec<(String, Option<Ref>)> {
			particles.iter().map(|emitter| (emitter.path.clone(), emitter.referent)).chain(beams.iter().map(|beam| (beam.path.clone(), Some(beam.referent)))).chain(trails.iter().map(|trail| (trail.path.clone(), Some(trail.referent)))).collect()
		};
		let before = effects(
			&self.scene.particles[start(PARTICLES)..start(PARTICLES) + old[PARTICLES] as usize],
			&self.scene.beams[start(BEAMS)..start(BEAMS) + old[BEAMS] as usize],
			&self.scene.trails[start(TRAILS)..start(TRAILS) + old[TRAILS] as usize],
		);
		if before != effects(&entries.particles, &entries.beams, &entries.trails) {
			self.lineage_stale = true;
		}
		if !entries.occluders.is_empty() || old[OCCLUDERS] > 0 {
			let at = start(OCCLUDERS);
			if self.occluders[at..at + old[OCCLUDERS] as usize] != entries.occluders[..] {
				self.occluders_changed = true;
			}
		}
		self.splice(offsets, old, entries);
		if counts != old {
			for ((total, count), old) in self.totals.iter_mut().zip(counts).zip(old) {
				*total = *total + count - old;
			}
			self.valid = self.valid.min(index + 1);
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
		let range = |list: usize| {
			let start = (self.bases[list] + offsets[list]) as usize;
			start..start + counts[list] as usize
		};
		let scene = &mut self.scene;
		Entries {
			parts: scene.parts.splice(range(PARTS), entries.parts).collect(),
			lights: scene.lights.splice(range(LIGHTS), entries.lights).collect(),
			beams: scene.beams.splice(range(BEAMS), entries.beams).collect(),
			particles: scene.particles.splice(range(PARTICLES), entries.particles).collect(),
			trails: scene.trails.splice(range(TRAILS), entries.trails).collect(),
			guis: scene.guis.splice(range(GUIS), entries.guis).collect(),
			skipped: scene.skipped_guis.splice(range(SKIPPED), entries.skipped).collect(),
			variants: scene.materials.variants.splice(range(VARIANTS), entries.variants).collect(),
			warnings: scene.warnings.splice(range(WARNINGS), entries.warnings).collect(),
			occluders: self.occluders.splice(range(OCCLUDERS), entries.occluders).collect(),
			..Default::default()
		}
	}

	/// What the walk's end and the notes add ([`super::finish_walk`], [`super::noted`]), from the slots.
	fn finish(&mut self, document: &Document) {
		self.settle(self.slots.len());
		let scene = &mut self.scene;
		// past the slots' entries: the Glass the Highlights cover, the warnings at the end, the StarterGui's GUIs
		scene.parts.truncate((self.bases[PARTS] + self.totals[PARTS]) as usize);
		scene.kept_glass.clear();
		scene.warnings.truncate((self.bases[WARNINGS] + self.totals[WARNINGS]) as usize);
		scene.guis.truncate((self.bases[GUIS] + self.totals[GUIS]) as usize);
		scene.skipped_guis.truncate((self.bases[SKIPPED] + self.totals[SKIPPED]) as usize);
		let highlights: Vec<(Ref, bool)> = self.slots.iter().filter_map(|slot| slot.highlight.map(|enabled| (slot.referent, enabled))).collect();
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
					}
				}
			}
		}
		if document.is_place && document.material_service.is_none() && !scene.parts.is_empty() {
			scene.warnings.push("the place has no MaterialService: its parts draw with the pre-2022 materials, as Roblox loads such a file (a MaterialService with Use2022Materials on draws the 2022 ones)".into());
		}
		scene.highlights = highlights.iter().filter(|(_, enabled)| *enabled).filter_map(|&(referent, _)| read_highlight(document, referent, &part_indices, &scene.parts)).collect();
		if scene.highlights.len() > MAX_HIGHLIGHTS {
			scene.warnings.push(format!("{} Highlights: Studio draws at most {MAX_HIGHLIGHTS} at once (the first {MAX_HIGHLIGHTS} in the file drawn)", scene.highlights.len()));
			scene.highlights.truncate(MAX_HIGHLIGHTS);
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
				scene.warnings.push(format!("{what} not fitted to the body as Roblox fits it: ror draws {them} as made, so {they} may hide inside the body or stand off it"));
			}
		}
		self.starter_guis = 0;
		for &referent in document.starter_guis() {
			if let Some(instance) = document.dom.get_by_ref(referent)
				&& instance.class == "ScreenGui"
				&& let Some(gui) = guis::read(document, referent, instance, &mut scene.warnings, &mut scene.skipped_guis)
				&& !self.without_screen
			{
				scene.guis.push(gui);
				self.starter_guis += 1;
			}
		}
		// the name tags' occluders and viewer (noted)
		if scene.guis.iter().any(|gui| matches!(gui.kind, GuiKind::NameTag(_))) {
			if self.occluders_changed {
				self.occluders_changed = false;
				for gui in &mut scene.guis {
					if let GuiKind::NameTag(tag) = &mut gui.kind {
						tag.occluders = Arc::new(Vec::new());
					}
				}
				self.shared_occluders = Arc::new(self.occluders.clone());
			}
			let viewer = guis::viewer(document).map(Arc::new);
			for gui in &mut scene.guis {
				guis::tag_team(document, gui, &mut scene.warnings);
				if let GuiKind::NameTag(tag) = &mut gui.kind {
					tag.occluders = self.shared_occluders.clone();
					tag.viewer = viewer.clone();
				}
			}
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

/// What a step framed by `referent` hangs from it: its children, down through all but parts, Models and GUIs.
fn framed_by(document: &Document, referent: Ref, marked: &mut FastSet<Ref>) {
	let Some(instance) = document.dom.get_by_ref(referent) else {
		return;
	};
	let mut stack: Vec<Ref> = instance.children().to_vec();
	while let Some(current) = stack.pop() {
		let Some(instance) = document.dom.get_by_ref(current) else {
			continue;
		};
		marked.insert(current);
		let class = instance.class.as_str();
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
			marked.insert(current);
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

/// The steps framed by the Models at and above `referent`: their attachments, GUIs and Humanoids (a Model's pivot
/// and box, its name tag).
fn models_above(document: &Document, referent: Ref, marked: &mut FastSet<Ref>) {
	let mut current = referent;
	while let Some(instance) = document.dom.get_by_ref(current) {
		if props::is_a(instance, "Model") {
			for &child in instance.children() {
				let Some(inside) = document.dom.get_by_ref(child) else {
					continue;
				};
				let class = inside.class.as_str();
				if matches!(class, "Attachment" | "Bone") {
					marked.insert(child);
					framed_by(document, child, marked);
				} else if class == "Humanoid" || props::class_is_a(class, "LayerCollector") {
					marked.insert(child);
				}
			}
		}
		current = instance.parent();
	}
}

/// Whether a model holds a Humanoid (its parts are a character's).
fn holds_humanoid(document: &Document, instance: &Instance) -> bool {
	instance.children().iter().any(|&child| document.dom.get_by_ref(child).is_some_and(|child| child.class == "Humanoid"))
}

/// What a step reading `referent`'s frame reads: up its attachment chain to the part, or to a Model's pivot (its
/// PrimaryPart, or every part in it).
fn frame_reads(document: &Document, referent: Ref, read: &mut Vec<Ref>) {
	let mut current = referent;
	while let Some(instance) = document.dom.get_by_ref(current) {
		read.push(current);
		let class = instance.class.as_str();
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
