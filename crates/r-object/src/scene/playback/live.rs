//! A resolution a live scene keeps from frame to frame ([`crate::scene::live`]): resolved once, then extended by each
//! take's new frames, actions, motion keys, camera keys and instances, and applied to a document kept at the latest
//! frame's state by setting only what the take changed.
//!
//! The rule it keeps: after each take, it and the document it applies to are what resolving the whole recording anew at
//! the latest frame gives, and what [`Resolved::apply_state`] makes of the file's document then
//! ([`crate::scene::live::Live`] checks it frame by frame under `R_OBJECT_LIVE_CHECK`). Each piece is worked out by the code
//! that resolves a recording at once ([`effect_events`], [`StateEvents::add`], [`track_key`], [`file_timeline`]), on the
//! new entries only: a recording's entries come in time order, so what an earlier take worked out stays as it was, and the
//! new events go after it. Where that does not hold (an entry before the last one, an action of a kind whose effect
//! reaches back or forward in time, a new instance an earlier path could name) the take says so ([`Grown::anew`]) and
//! the live scene resolves the recording anew. One entry before the last is taken up: a parenting of an instance that came
//! in the same take (a recorder hides an instance that appears later by taking it out of the world from the start), which
//! changes nothing an earlier take worked out ([`parents_only`]).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use anyhow::Result;
use glam::{Affine3A, Vec3};
use rbx_dom_weak::types::{Ref, Variant};

use super::{
	Action, Channel, ChannelState, Document, Emit, Event, Movers, Mover, PathCache, Paths, Playback, PreparedViewer, Resolved, StateEvents, StateTouched, Timeline, TimelineSink, Track, TrailAnchor, Burst,
	descendants, effect_events, file_timeline, masked, path_key, props, quantize, reach_terms, rest_cframe, track_key, variant, world_runs, world_spans,
};

/// What a live scene's resolution keeps beside its own fields ([`Resolved::live`]).
pub(super) struct Extra {
	/// Roblox's own GUI is left out (a live scene without the screen: [`crate::scene::live::Live::without_screen`])
	pub(super) no_chrome: bool,
	/// Each emitter's view over the frames so far ([`Resolved::watched_live`])
	pub(super) views: parking_lot::Mutex<HashMap<(Ref, u64, u64), ViewScan>>,
	/// Precomputed camera frustum params parallel to `Resolved::playback.viewer` (avoids per-emitter `tan`/`sqrt`).
	pub(super) prepared_viewer: Vec<PreparedViewer>,
	/// Each effect's timeline's version: a view masks it again when it changes
	versions: HashMap<Ref, u64>,
	/// The tracks the last take gave keys, and the moment after which their poses may differ from before
	pub(super) track_from: HashMap<usize, f32>,
	/// Each emitter's history from the frame before ([`super::live_emitters`])
	pub(super) emitters: parking_lot::Mutex<super::live_emitters::LiveEmitters>,
	/// What else the last take changed that an emitter's history is worked out from: the effects whose timelines it
	/// changed; whether instances came or went or moved under others, or the movers were found again (any emitter's
	/// place may have changed: `places` too); the channels it gave states; and the instances whose place-making
	/// channels changed (a new channel, an attachment's: what an emitter's place on its track follows)
	pub(super) touched: Vec<Ref>,
	pub(super) structure: bool,
	pub(super) channels: Vec<usize>,
	pub(super) places: bool,
	pub(super) place_refs: Vec<Ref>,
	/// Some channel is new (a property the playback had not set before)
	pub(super) new_channels: bool,
	/// What the last frame's live particles read of the past ([`Needs`])
	pub(super) needs: parking_lot::Mutex<Needs>,
}

/// How far back the last frame's live particles read ([`Resolved::live_particles`]): an emitter worked out again reads its
/// track and the properties of its place's chain at each live birth's frame, so a track keeps its keys, and a channel of
/// those instances its states, back to the oldest of them ([`LiveState::forget_motion`], [`LiveState::forget_channel`]).
#[derive(Default)]
pub(super) struct Needs {
	/// By track: the frame of the oldest live birth of an emitter on it
	pub(super) tracks: HashMap<usize, f32>,
	/// By instance (each emitter, and the instances its place is worked out from): the same
	pub(super) refs: HashMap<Ref, f32>,
	/// The oldest live birth of an emitter whose place is not known (every list keeps back to it)
	pub(super) all: Option<f32>,
}

impl Needs {
	/// A list's cut no later than what reads it: `cut`, or the oldest birth `track` or `referent` reads back to.
	pub(super) fn floor(&self, cut: f32, track: Option<usize>, referent: Option<Ref>) -> f32 {
		let mut floor = cut;
		if let Some(all) = self.all {
			floor = floor.min(all);
		}
		if let Some(at) = track.and_then(|track| self.tracks.get(&track)) {
			floor = floor.min(*at);
		}
		if let Some(at) = referent.and_then(|referent| self.refs.get(&referent)) {
			floor = floor.min(*at);
		}
		floor
	}
}

impl Extra {
	/// The version of an effect's timeline: it changes with the timeline.
	pub(super) fn version(&self, referent: Ref) -> u64 {
		self.versions.get(&referent).copied().unwrap_or(0)
	}

	/// Notes an effect's timeline changed.
	fn bump(&mut self, referent: Ref) {
		*self.versions.entry(referent).or_default() += 1;
		self.touched.push(referent);
	}
}

/// Frustum margin band (in studs) within which past frames of a `TrailAnchor::Dynamic` emitter are
/// recorded as border frames and re-checked on ULP-level `(inv, cframe)` drift.
const DYNAMIC_BORDER_BAND: f32 = 1.0;

/// Margin-verified incremental view state for a `TrailAnchor::Dynamic` emitter: proves all past frames
/// outside [`DYNAMIC_BORDER_BAND`] keep the exact same visibility under ULP-level `(inv, cframe)` drift,
/// and re-evaluates only the few border frames.
struct DynamicViewState {
	/// Non-`(inv, cframe)` inputs (track, size channel index, reach/shape properties).
	base_key: [u32; 14],
	/// Reference `(inv * cframe).translation` from when the scan started at frame 0.
	ref_local: Vec3,
	/// Max `||(inv_k * cframe_k).translation - ref_local||` over all frames scanned since frame 0.
	max_local_drift: f32,
	/// Max `||inv.matrix3||_F * ||cframe.translation|| + ||inv.translation||` over all frames scanned since frame 0.
	max_cf_scale: f32,
	/// Max `||tracks[track].pose(frame).matrix3||_F` over `0..scan.frames`.
	max_p_mat_norm: f32,
	/// Max `||tracks[track].pose(frame).translation||` over `0..scan.frames`.
	max_p_trans_norm: f32,
	/// Past frames `(grid_index, viewer_index, seen)` within [`DYNAMIC_BORDER_BAND`] of any frustum plane.
	border_frames: Vec<(usize, usize, bool)>,
}

#[inline]
fn mat3a_frob(m: glam::Mat3A) -> f32 {
	(m.x_axis.length_squared() + m.y_axis.length_squared() + m.z_axis.length_squared()).sqrt()
}

/// An emitter's view as [`Resolved::watched_timeline`] works it out, through the frames scanned so far.
pub(super) struct ViewScan {
	/// What it was worked out for: the emitter's reach and frame, bit for bit ([`view_key`])
	key: Vec<u32>,
	/// Cached `(reach_terms, static_center, static_radius)` valid while `key` holds.
	cached_reach: Option<((f32, f32, f32), Vec3, f32)>,
	/// Margin-verified state for incremental `TrailAnchor::Dynamic` scanning.
	dynamic: Option<DynamicViewState>,
	/// The grid's frames scanned
	frames: usize,
	/// The viewer's key the last frame scanned was seen from
	viewer: usize,
	/// (the static emitter's: the viewer key it last looked from, and what it saw)
	last_viewer: usize,
	last_seen: f32,
	/// (from, seen, the frame it starts at)
	view: Vec<(f32, f32, usize)>,
	/// The timeline masked, the version of the emitter's it was masked from and how much of the view it holds
	masked: Option<(Arc<Timeline>, u64, usize)>,
}

/// What a take changed of a [`LiveState`]'s resolution, which [`LiveState::apply`] sets in the document drawn.
#[derive(Default)]
pub(crate) struct Grown {
	/// Why it could not be extended: the recording is resolved anew
	pub(crate) anew: Option<&'static str>,
	channels: Vec<usize>,
	tracks: Vec<usize>,
	/// Previously active tracks whose `last_key.0 >= prev_time`, needing one final `apply` after time advances past their last key.
	settle_tracks: Vec<usize>,
	/// The movers were found again (a new moving target)
	movers: bool,
	/// New movers (in new instances)
	new_movers: usize,
	parents: Vec<usize>,
	refs: Vec<usize>,
	file_refs: Vec<(Ref, &'static str)>,
	grafted: Vec<Ref>,
}

/// What [`LiveState::apply`] changed in the document drawn.
#[derive(Default, Debug)]
pub(crate) struct Changes {
	/// Each property set or put back
	pub(crate) props: Vec<(Ref, rbx_dom_weak::Ustr)>,
	/// Each instance put under another parent, with the one it had
	pub(crate) parents: Vec<(Ref, Ref)>,
	/// Each parent whose children's order changed
	pub(crate) orders: Vec<Ref>,
	/// The instances that came (each new subtree's top)
	pub(crate) came: Vec<Ref>,
}

/// Precomputed static/reparent-updated data parallel to [`Movers::list`] so `LiveState::apply`
/// avoids per-frame DOM ancestor walks (`beams::parent_frame`, `track_of` RwLock) and redundant
/// channel/ref/seed hash lookups for moving parts, models, and bones/attachments.
#[derive(Clone, Copy)]
struct MoverCache {
	rest: Option<Affine3A>,
	rest_inv: Option<Affine3A>,
	is_self: bool,
	att_parent_track: Option<usize>,
	has_override: bool,
}

/// A recording's resolution a live scene extends take by take (module docs).
pub(crate) struct LiveState {
	resolved: Resolved<'static>,
	paths: PathCache,
	ref_by_key: HashMap<(Ref, &'static str), usize>,
	/// Each channel by the content ID name it also sets ([`Channel::alias`])
	alias_of: HashMap<(Ref, &'static str), usize>,
	/// How much of the playback it holds: actions, each motion's keys, frames, camera keys
	actions: usize,
	keys: Vec<usize>,
	frames: usize,
	viewer: usize,
	/// The actions that reach under their target (effects, switches, a class's instances), by target: what an instance
	/// that comes under it is given ([`LiveState::graft`])
	reaching: HashMap<Ref, Vec<usize>>,
	/// Some action names everything drawn or every child (`""`, `*`): a new instance changes what it names
	wildcards: bool,
	/// The Explosions that went off at 0 for want of an emit ([`Playback::resolve_at`]), and those an emit reaches
	explosions_at_start: HashSet<Ref>,
	emitted: HashSet<Ref>,
	/// The effects (of [`world_runs`] classes) with an instance the playback parents in their file's line, and whether
	/// each is in the world now
	world: HashMap<Ref, bool>,
	/// The latest action's frame, and the latest parenting's
	last_action: f32,
	last_parent: f32,
	/// Each parented instance's parent at the latest frame (by its index in [`Resolved::parents`])
	targets: Vec<Ref>,
	/// The instances under each parent that are not its in the file, by their index in [`Resolved::parents`]
	moved_in: HashMap<Ref, BTreeMap<usize, Ref>>,
	/// Each mover's index in [`Movers::list`], by its instance
	mover_index: HashMap<Ref, usize>,
	/// Mover indices in [`Movers::list`] driven by each track index (Part, Model, and Attachment own-track).
	track_movers: Vec<Vec<usize>>,
	/// Attachment mover indices whose current parent rides a different track (`parent_track -> Vec<mover_idx>`).
	parent_track_atts: HashMap<usize, Vec<usize>>,
	/// Each `Mover::Attachment` index's currently indexed `parent_track` in `parent_track_atts`.
	att_parent_track: HashMap<usize, Option<usize>>,
	/// Precomputed per-mover data parallel to [`Movers::list`].
	mover_cache: Vec<MoverCache>,
	/// Frame-stamped cache of `tracks[i].delta(time)` so shared parent tracks compute `pose * rest^-1` once per frame.
	delta_cache: Vec<(u64, Affine3A)>,
	apply_epoch: u64,
	/// Reusable buffer for dirty mover indices in `LiveState::apply`.
	scratch_dirty_movers: Vec<usize>,
	/// Track indices whose last key timestamp was `>= resolved.time` at the end of the previous frame
	/// (so `Track::pose(time)` can still change on the next frame even without new keys, e.g. leaving `between(..., 1.0)`).
	unsettled_tracks: Vec<usize>,
	/// Why it cannot be extended at all: each frame is resolved anew
	unsupported: Option<&'static str>,
}

impl LiveState {
	/// The recording resolved at its latest frame, and `applied`, a copy of `file`, brought to that frame's state.
	pub(crate) fn new(playback: &Playback, file: &Document, time: f32, no_chrome: bool, fast: bool, applied: &mut Document) -> Result<Self> {
		let paths = Paths::new(file);
		let mut resolved = playback.resolve_with(file, time, &paths)?;
		resolved.for_live(fast);
		let _ = resolved.apply_state(applied)?;
		let prepared_viewer = resolved.playback.viewer.iter().map(PreparedViewer::of).collect();
		resolved.live = Some(Box::new(Extra {
			no_chrome,
			views: Default::default(),
			prepared_viewer,
			versions: Default::default(),
			track_from: Default::default(),
			emitters: Default::default(),
			touched: Vec::new(),
			structure: false,
			channels: Vec::new(),
			places: false,
			place_refs: Vec::new(),
			new_channels: false,
			needs: Default::default(),
		}));
		let ref_by_key = resolved.refs.iter().enumerate().map(|(index, (referent, property, _))| ((*referent, *property), index)).collect();
		let alias_of = resolved.channels.iter().enumerate().filter_map(|(index, channel)| channel.alias.map(|alias| ((channel.referent, alias), index))).collect();
		let mut state = Self {
			resolved,
			paths: PathCache::default(),
			ref_by_key,
			alias_of,
			actions: 0,
			keys: playback.motion.iter().map(|motion| motion.keys.len()).collect(),
			frames: playback.frames.as_ref().map_or(0, Vec::len),
			viewer: playback.viewer.len(),
			reaching: HashMap::new(),
			wildcards: false,
			explosions_at_start: HashSet::new(),
			emitted: HashSet::new(),
			world: HashMap::new(),
			last_action: f32::NEG_INFINITY,
			last_parent: f32::NEG_INFINITY,
			targets: Vec::new(),
			moved_in: HashMap::new(),
			mover_index: HashMap::new(),
			track_movers: Vec::new(),
			parent_track_atts: HashMap::new(),
			att_parent_track: HashMap::new(),
			mover_cache: Vec::new(),
			delta_cache: Vec::new(),
			apply_epoch: 0,
			scratch_dirty_movers: Vec::new(),
			unsettled_tracks: Vec::new(),
			unsupported: (!playback.tweens.is_empty()).then_some("tweens"),
		};
		let paths = Paths::with(file, paths.into_cache());
		for (index, action) in playback.actions.iter().enumerate() {
			state.note(file, &paths, index, action)?;
		}
		state.actions = playback.actions.len();
		state.paths = paths.into_cache();
		let r = &state.resolved;
		for (&referent, timeline) in &r.timelines {
			if file.dom.get_by_ref(referent).is_some_and(|instance| instance.class == "Explosion") && !state.emitted.contains(&referent) && !timeline.emits.is_empty() {
				state.explosions_at_start.insert(referent);
			}
		}
		state.last_parent = r.parents.iter().flat_map(|(_, events)| events.iter().map(|&(at, _)| at)).fold(f32::NEG_INFINITY, f32::max);
		let effects: Vec<Ref> = r.timelines.keys().copied().filter(|&referent| file.dom.get_by_ref(referent).is_some_and(|instance| world_runs(instance.class.as_str()))).collect();
		for referent in effects {
			state.note_world(file, referent);
		}
		let r = &state.resolved;
		let targets: Vec<Ref> = r.parents.iter().map(|(referent, events)| target_at(file, *referent, events, r.time)).collect();
		for (index, &target) in targets.iter().enumerate() {
			let referent = r.parents[index].0;
			if target.is_some() && file.dom.get_by_ref(referent).map(|instance| instance.parent()) != Some(target) {
				state.moved_in.entry(target).or_default().insert(index, referent);
			}
		}
		state.targets = targets;
		state.unsettled_tracks = state.resolved.tracks.iter().enumerate().filter_map(|(i, track)| track.keys.last().is_some_and(|k| k.0 >= state.resolved.time).then_some(i)).collect();
		state.find_movers(file);
		Ok(state)
	}

	/// The resolution at the latest frame.
	pub(crate) fn resolved(&self) -> &Resolved<'static> {
		&self.resolved
	}

	/// Whether every time-evolving effect in `scene` (particles, ForceField onset, trails, scrolling beams)
	/// produces the exact same result from `from` through `to` with no new actions or motion.
	pub(crate) fn effects_still(&self, applied: &Document, scene: &crate::scene::Scene, from: f32, to: f32) -> bool {
		if to == from {
			return true;
		}
		let r = &self.resolved;
		for emitter in &scene.particles {
			if emitter.births.as_deref().is_some_and(|births| !births.is_empty()) || !emitter.bursts.is_empty() {
				return false;
			}
			if let Some(referent) = emitter.referent {
				if emitter.mount.is_some() && r.forcefield_onset(applied, referent, to) != r.forcefield_onset(applied, referent, from) {
					return false;
				}
				if let Some(timeline) = r.timelines.get(&referent) {
					if emitter.rate > 0.0
						&& (timeline.enabled_at(from) || timeline.enabled_at(to) || timeline.next_enabled_after(from).is_some_and(|next| next <= to + 1e-6))
					{
						return false;
					}
					if timeline.emits.iter().any(|burst| burst.at > from - 1e-6 && burst.at <= to + 1e-6) {
						return false;
					}
				} else if emitter.enabled && emitter.rate > 0.0 {
					return false;
				}
			} else if emitter.enabled && emitter.rate > 0.0 {
				return false;
			}
		}
		for trail in &scene.trails {
			if !trail.points.is_empty() {
				return false;
			}
			let active = r.timelines.get(&trail.referent).map_or(trail.enabled, |timeline| {
				timeline.enabled_at(from) || timeline.enabled_at(to) || timeline.next_enabled_after(from).is_some_and(|next| next <= to + 1e-6)
			});
			if active {
				return false;
			}
		}
		for beam in &scene.beams {
			if beam.texture_speed != 0.0 {
				let active = r.timelines.get(&beam.referent).is_none_or(|timeline| {
					timeline.enabled_at(from) || timeline.enabled_at(to) || timeline.next_enabled_after(from).is_some_and(|next| next <= to + 1e-6)
				});
				if active {
					return false;
				}
			}
		}
		true
	}

	/// What its history keeps for a resolution made anew ([`super::Scans`]).
	pub(crate) fn into_scans(self) -> super::Scans {
		self.resolved.into_scans()
	}

	/// Takes up what an earlier resolution's history kept ([`Resolved::resume`]).
	pub(crate) fn resume(&mut self, kept: super::Scans) {
		self.resolved.resume(kept);
	}

	/// Whether it cannot be extended at all (each frame is resolved anew from the whole recording, which then keeps it all).
	pub(crate) fn unsupported(&self) -> bool {
		self.unsupported.is_some()
	}

	/// How many of the playback's motion `index`'s keys it took in (None: not that motion yet).
	pub(crate) fn keys_taken(&self, index: usize) -> Option<usize> {
		self.keys.get(index).copied()
	}

	/// How many of the playback's actions it took in.
	pub(crate) fn actions_taken(&self) -> usize {
		self.actions
	}

	/// The playback's motion `index` forgot its first `count` keys ([`crate::scene::live::Live::forget_before`]): its tracks
	/// forget theirs before `cut` too ([`forget_track`]). Returns the tracks' keys forgotten.
	pub(crate) fn forget_motion(&mut self, index: usize, count: usize, cut: f32) -> usize {
		if let Some(taken) = self.keys.get_mut(index) {
			*taken -= count.min(*taken);
		}
		let Some(tracks) = self.resolved.motion_tracks.get(index).cloned() else {
			return 0;
		};
		let needs = self.resolved.live.as_ref().map(|live| live.needs.lock());
		let floor = |track: usize| needs.as_ref().map_or(cut, |needs| needs.floor(cut, Some(track), Some(self.resolved.tracks[track].referent)));
		let floors: Vec<(usize, f32)> = tracks.map(|track| (track, floor(track))).collect();
		drop(needs);
		floors.into_iter().map(|(track, floor)| forget_track(&mut self.resolved.tracks[track], floor)).sum()
	}

	/// How far back the playback's motion `index` is read ([`Needs`]): `cut`, or its tracks' oldest live birth.
	pub(crate) fn motion_floor(&self, index: usize, cut: f32) -> f32 {
		let (Some(live), Some(tracks)) = (self.resolved.live.as_ref(), self.resolved.motion_tracks.get(index)) else {
			return cut;
		};
		let needs = live.needs.lock();
		tracks.clone().map(|track| needs.floor(cut, Some(track), Some(self.resolved.tracks[track].referent))).fold(cut, f32::min)
	}

	/// The keys its tracks hold, and the states and events its channels hold (tests).
	#[cfg(test)]
	pub(crate) fn held(&self) -> [usize; 3] {
		let r = &self.resolved;
		[r.tracks.iter().map(|track| track.keys.len()).sum(), r.channels.iter().map(|channel| channel.states.len()).sum(), r.channels.iter().map(|channel| channel.events.len()).sum()]
	}

	/// How many channels it holds.
	pub(crate) fn channel_count(&self) -> usize {
		self.resolved.channels.len()
	}

	/// Channel `index` forgets its states before `cut` ([`forget_channel`]). Returns the states forgotten.
	pub(crate) fn forget_channel(&mut self, index: usize, cut: f32) -> usize {
		let floor = match (self.resolved.live.as_ref(), self.resolved.channels.get(index)) {
			(Some(live), Some(channel)) => live.needs.lock().floor(cut, None, Some(channel.referent)),
			_ => cut,
		};
		self.resolved.channels.get_mut(index).map_or(0, |channel| forget_channel(channel, floor))
	}

	/// The playback's actions were kept as `kept` says (by their index before; [`crate::scene::live::Live::forget_before`]): the
	/// actions it took in and those that reach under their targets are counted and named as they are now.
	pub(crate) fn forgot_actions(&mut self, kept: &[bool]) {
		let mut now = Vec::with_capacity(kept.len());
		let mut next = 0usize;
		for &keep in kept {
			now.push(keep.then_some(next));
			next += usize::from(keep);
		}
		let taken = self.actions.min(kept.len());
		self.actions = kept[..taken].iter().filter(|&&keep| keep).count() + (self.actions - taken);
		self.reaching.retain(|_, indices| {
			indices.retain_mut(|index| match now.get(*index).copied().flatten() {
				Some(moved) => {
					*index = moved;
					true
				}
				None => false,
			});
			!indices.is_empty()
		});
	}

	/// Notes an action the resolution holds: what it reaches, what it needs.
	fn note(&mut self, file: &Document, paths: &Paths<'_>, index: usize, action: &Action) -> Result<()> {
		if action.force {
			self.unsupported = Some("forced switches");
		}
		if matches!(action.emit, Some(Emit::Mode(_))) {
			self.unsupported = Some("emits by attributes");
		}
		let wild = |path: &str| path.trim().is_empty() || path.contains('*');
		if wild(&action.target) || action.parent.as_deref().is_some_and(|path| path.contains('*')) || action.set.values().any(|value| value.as_str().is_some_and(|text| text.contains('*'))) {
			self.wildcards = true;
		}
		let reaches = action.enabled.is_some() || action.time_scale.is_some() || action.emit.is_some() || action.clear || (action.class.is_some() && (!action.set.is_empty() || action.parent.is_some()));
		if reaches || action.emit.is_some() {
			let targets = paths.get(&action.target)?;
			if reaches {
				for &target in &targets {
					self.reaching.entry(target).or_default().push(index);
				}
			}
			if action.emit.is_some() {
				for &target in &targets {
					for referent in descendants(file, target) {
						if file.dom.get_by_ref(referent).is_some_and(|instance| instance.class == "Explosion" && action.class.as_deref().is_none_or(|class| props::is_a(instance, class))) {
							self.emitted.insert(referent);
						}
					}
				}
			}
		}
		self.last_action = self.last_action.max(quantize(&self.resolved.grid, action.at));
		Ok(())
	}

	/// Notes whether an effect has an instance the playback parents in its file's line, and if so whether it is in the
	/// world now.
	fn note_world(&mut self, file: &Document, referent: Ref) {
		let r = &self.resolved;
		let mut current = referent;
		let mut touched = false;
		while current.is_some() {
			if r.parent_by_ref.contains_key(&current) {
				touched = true;
				break;
			}
			current = file.dom.get_by_ref(current).map_or(Ref::none(), |instance| instance.parent());
		}
		if !touched {
			return;
		}
		let inside = match r.out_of_world.get(&referent) {
			Some((_, spans)) => spans.last().is_some_and(|&(_, inside)| inside),
			None => in_world(file, &r.parents, &r.parent_by_ref, referent, -r.playback.prewarm),
		};
		self.world.insert(referent, inside);
	}

	/// Finds what the tracks move in the file's document, as [`Resolved::apply_state`] does for each moment.
	fn find_movers(&mut self, file: &Document) {
		let r = &mut self.resolved;
		r.moving.get_mut().clear();
		r.moving_base.clear();
		let mut list = Vec::new();
		let mut part_in_track = HashMap::new();
		if !r.tracks.is_empty() {
			for instance in file.dom.descendants() {
				add_mover(r, file, instance, &mut list, &mut part_in_track);
			}
		}
		r.moving_base = std::mem::take(r.moving.get_mut());
		self.mover_index = list.iter().enumerate().map(|(index, mover)| (mover_ref(*mover), index)).collect();
		self.track_movers = vec![Vec::new(); r.tracks.len()];
		self.parent_track_atts.clear();
		self.att_parent_track.clear();
		self.mover_cache.clear();
		self.mover_cache.reserve(list.len());
		let mut attachments: Vec<(usize, Ref, usize)> = Vec::new();
		for (index, &mover) in list.iter().enumerate() {
			let entry = match mover {
				Mover::Part(referent, track) => {
					self.track_movers[track].push(index);
					let rest = file.dom.get_by_ref(referent).and_then(|instance| props::cframe(instance, "CFrame"));
					let is_self = r.tracks[track].referent == referent;
					let has_override = r.channel_by_key.contains_key(&(referent, "CFrame"))
						|| self.alias_of.contains_key(&(referent, "CFrame"))
						|| self.ref_by_key.contains_key(&(referent, "CFrame"));
					MoverCache { rest, rest_inv: None, is_self, att_parent_track: None, has_override }
				}
				Mover::Model(referent, track) => {
					self.track_movers[track].push(index);
					let rest = file.dom.get_by_ref(referent).and_then(|instance| props::cframe(instance, "WorldPivotData"));
					let is_self = r.tracks[track].referent == referent;
					let has_override = r.channel_by_key.contains_key(&(referent, "WorldPivotData"))
						|| self.alias_of.contains_key(&(referent, "WorldPivotData"))
						|| self.ref_by_key.contains_key(&(referent, "WorldPivotData"));
					MoverCache { rest, rest_inv: None, is_self, att_parent_track: None, has_override }
				}
				Mover::Attachment(referent, track) => {
					self.track_movers[track].push(index);
					attachments.push((index, referent, track));
					let has_override = r.channel_by_key.contains_key(&(referent, "CFrame"))
						|| self.alias_of.contains_key(&(referent, "CFrame"))
						|| self.ref_by_key.contains_key(&(referent, "CFrame"));
					MoverCache { rest: None, rest_inv: None, is_self: false, att_parent_track: None, has_override }
				}
			};
			self.mover_cache.push(entry);
		}
		r.movers = std::sync::OnceLock::from(Movers { list, at_rest: HashMap::new(), part_in_track });
		for (index, referent, track) in attachments {
			self.index_attachment_parent(file, index, referent, track);
		}
	}

	/// Updates `parent_track_atts`, `att_parent_track`, and `mover_cache[mover_idx]` for one
	/// `Mover::Attachment` so `LiveState::apply` evaluates it in O(1) without DOM walks.
	fn index_attachment_parent(&mut self, file: &Document, mover_idx: usize, referent: Ref, own_track: usize) {
		let parent = self
			.resolved
			.parent_by_ref
			.get(&referent)
			.map(|&pidx| self.targets[pidx])
			.unwrap_or_else(|| file.dom.get_by_ref(referent).map_or(Ref::none(), |instance| instance.parent()));
		let raw_pt = self.resolved.track_of(file, parent);
		if let Some(mc) = self.mover_cache.get_mut(mover_idx) {
			let rest = crate::scene::beams::parent_frame(file, parent);
			mc.rest = rest;
			mc.rest_inv = if raw_pt.is_none() { rest.map(|r| r.inverse()) } else { None };
			mc.att_parent_track = raw_pt;
		}
		let new_pt = raw_pt.filter(|&pt| pt != own_track);
		let old_pt = self.att_parent_track.insert(mover_idx, new_pt).flatten();
		if old_pt == new_pt {
			return;
		}
		if let Some(old) = old_pt
			&& let Some(list) = self.parent_track_atts.get_mut(&old)
		{
			if let Some(pos) = list.iter().position(|&idx| idx == mover_idx) {
				list.swap_remove(pos);
			}
			if list.is_empty() {
				self.parent_track_atts.remove(&old);
			}
		}
		if let Some(pt) = new_pt {
			self.parent_track_atts.entry(pt).or_default().push(mover_idx);
		}
	}

	/// Extends the resolution by what the playback gained since the last take: its new frames, camera keys, actions and
	/// motion keys (`touched_motion`: indices of existing `playback.motion` entries that gained keys or changed `physics_from`),
	/// and the instances `file` gained (`grafted`: each new subtree's top) and the references it was given
	/// (`file_refs`). When it cannot, [`Grown::anew`] says why, and it is to be made anew.
	pub(crate) fn grow(&mut self, playback: &Playback, file: &Document, grafted: &[Ref], file_refs: &[(Ref, &'static str)], touched_motion: &[usize]) -> Result<Grown> {
		let mut grown = Grown::default();
		if let Some(reason) = self.unsupported {
			grown.anew = Some(reason);
			return Ok(grown);
		}
		if !playback.tweens.is_empty() {
			grown.anew = Some("tweens");
			return Ok(grown);
		}
		let start = -self.resolved.playback.prewarm;
		let prev_time = self.resolved.time;
		// the frames, in order
		let frames = playback.frames.as_deref().unwrap_or(&[]);
		if frames.len() < self.frames {
			grown.anew = Some("fewer frames");
			return Ok(grown);
		}
		{
			let r = &mut self.resolved;
			for &frame in &frames[self.frames..] {
				if !frame.is_finite() || frame < 0.0 || r.grid.last().is_some_and(|&last| frame < last) {
					grown.anew = Some("a frame out of order");
					return Ok(grown);
				}
			}
			r.grid.extend_from_slice(&frames[self.frames..]);
			r.frames.extend_from_slice(&frames[self.frames..]);
			if let Some(kept) = r.playback.frames.as_mut() {
				kept.extend_from_slice(&frames[self.frames..]);
			}
			self.frames = frames.len();
			r.time = frames.last().copied().unwrap_or(0.0);
			let new_viewer = &playback.viewer[self.viewer.min(playback.viewer.len())..];
			r.playback.viewer.extend_from_slice(new_viewer);
			if let Some(extra) = r.live.as_mut() {
				extra.prepared_viewer.extend(new_viewer.iter().map(PreparedViewer::of));
			}
			self.viewer = playback.viewer.len();
		}
		let new_actions = &playback.actions[self.actions.min(playback.actions.len())..];
		let grid_end = self.resolved.grid.last().copied().unwrap_or(f32::NEG_INFINITY);
		// the actions before the last one, or parenting at the last parenting's frame: each taken up only when it parents
		// what came in this take ([`parents_only`]), else why the take is made anew
		let mut early: Vec<(usize, &'static str)> = Vec::new();
		for (offset, action) in new_actions.iter().enumerate() {
			// (an action ahead of the frames: the frame it waits for is not known yet)
			if action.at - 1e-5 > grid_end {
				grown.anew = Some("an action ahead of its frame");
				return Ok(grown);
			}
			let at = quantize(&self.resolved.grid, action.at);
			if at < self.last_action {
				early.push((offset, "an action before the last"));
			} else if action.parent.is_some() && at <= self.last_parent {
				early.push((offset, "a parenting at the last one's frame"));
			}
		}
		if let Some(extra) = self.resolved.live.as_mut() {
			extra.track_from.clear();
			extra.touched.clear();
		}
		let channels_before = self.resolved.channels.len();
		let mut paths = Paths::with(file, std::mem::take(&mut self.paths));
		let result = self.grow_with(playback, file, &mut paths, new_actions, &early, grafted, file_refs, touched_motion, start, &mut grown);
		self.paths = paths.into_cache();
		result?;
		if grown.anew.is_some() {
			return Ok(grown);
		}
		let r = &mut self.resolved;
		if r.time != prev_time {
			let prev_unsettled = std::mem::take(&mut self.unsettled_tracks);
			for track_idx in prev_unsettled {
				grown.settle_tracks.push(track_idx);
				if r.tracks.get(track_idx).and_then(|t| t.keys.last()).is_some_and(|k| k.0 >= r.time) {
					self.unsettled_tracks.push(track_idx);
				}
			}
		}
		for &track_idx in &grown.tracks {
			if r.tracks.get(track_idx).and_then(|t| t.keys.last()).is_some_and(|k| k.0 >= r.time) {
				self.unsettled_tracks.push(track_idx);
			}
		}
		if self.unsettled_tracks.len() > 1 {
			self.unsettled_tracks.sort_unstable();
			self.unsettled_tracks.dedup();
		}
		if let Some(extra) = r.live.as_mut() {
			extra.structure = !grown.parents.is_empty() || !grown.grafted.is_empty() || grown.movers || grown.new_movers > 0;
			extra.channels.clone_from(&grown.channels);
			extra.new_channels = grown.channels.iter().any(|&index| index >= channels_before);
			extra.places = extra.structure;
			extra.place_refs.clear();
			for &index in &grown.channels {
				let referent = r.channels[index].referent;
				if index >= channels_before || file.dom.get_by_ref(referent).is_none_or(|instance| props::is_a(instance, "Attachment")) {
					extra.place_refs.push(referent);
				}
			}
		}
		r.playback.events = !playback.actions.is_empty();
		if let Some(latest) = new_actions.iter().map(|action| action.at + 10.0).reduce(f32::max) {
			r.playback.events_latest = Some(r.playback.events_latest.map_or(latest, |kept| kept.max(latest)));
		}
		r.latest = r.playback.latest(r.time);
		self.actions = playback.actions.len();
		Ok(grown)
	}

	#[allow(clippy::too_many_arguments)]
	fn grow_with(
		&mut self,
		playback: &Playback,
		file: &Document,
		paths: &mut Paths<'_>,
		new_actions: &[Action],
		early: &[(usize, &'static str)],
		grafted: &[Ref],
		file_refs: &[(Ref, &'static str)],
		touched_motion: &[usize],
		start: f32,
		grown: &mut Grown,
	) -> Result<()> {
		if !grafted.is_empty() {
			self.graft(playback, file, paths, grafted, start, grown)?;
			if grown.anew.is_some() {
				return Ok(());
			}
		}
		if !early.is_empty() {
			let came: HashSet<Ref> = grown.grafted.iter().flat_map(|&top| descendants(file, top)).collect();
			for &(offset, reason) in early {
				let action = &new_actions[offset];
				if !parents_only(action) || !paths.get(&action.target)?.iter().all(|target| came.contains(target)) {
					grown.anew = Some(reason);
					return Ok(());
				}
			}
		}
		for &(referent, property) in file_refs {
			if let Some(&index) = self.ref_by_key.get(&(referent, property)) {
				self.resolved.named[index] = file.dom.get_by_ref(referent).and_then(|instance| props::reference(instance, property)).unwrap_or(Ref::none());
			}
			grown.file_refs.push((referent, property));
		}
		// the actions' events
		let mut lens: HashMap<Ref, [usize; 5]> = HashMap::new();
		{
			let r = &mut self.resolved;
			let mut sink = TimelineSink { timelines: &mut r.timelines, raw: Some(&mut r.out_of_world), touched: Some(&mut lens) };
			for action in new_actions {
				effect_events(action, file, paths, &r.grid, &mut sink, None)?;
			}
		}
		let old_parents = self.resolved.parents.len();
		let old_refs = self.resolved.refs.len();
		let old_channels = self.resolved.channels.len();
		let mut touched = StateTouched::default();
		{
			let r = &mut self.resolved;
			let mut state = StateEvents {
				channels: std::mem::take(&mut r.channels),
				known: std::mem::take(&mut r.channel_by_key),
				parents: std::mem::take(&mut r.parents),
				parent_by_ref: std::mem::take(&mut r.parent_by_ref),
				refs: std::mem::take(&mut r.refs),
				ref_by_key: std::mem::take(&mut self.ref_by_key),
			};
			let mut result = Ok(());
			for action in new_actions {
				result = state.add(action, file, paths, &r.grid, None, Some(&mut touched));
				if result.is_err() {
					break;
				}
			}
			let StateEvents { channels, known, parents, parent_by_ref, refs, ref_by_key } = state;
			(r.channels, r.channel_by_key, r.parents, r.parent_by_ref, r.refs) = (channels, known, parents, parent_by_ref, refs);
			self.ref_by_key = ref_by_key;
			result?;
		}
		let first = self.actions.min(playback.actions.len());
		for (offset, action) in new_actions.iter().enumerate() {
			self.note(file, paths, first + offset, action)?;
		}
		// an Explosion that went off at 0 for want of an emit and now has one
		if lens.keys().any(|referent| self.explosions_at_start.contains(referent) && self.emitted.contains(referent)) {
			grown.anew = Some("an Explosion's first emit");
			return Ok(());
		}
		// the timelines given events: the new ones in time order after the old ones
		for (&referent, lens) in &lens {
			self.settle_timeline(file, referent, Some(*lens), start);
		}
		// the channels given events: their states on from the last
		let mut channels = touched.channels;
		channels.extend(old_channels..self.resolved.channels.len());
		channels.sort_unstable();
		channels.dedup();
		let fast = self.resolved.fast;
		for &index in &channels {
			let channel = &mut self.resolved.channels[index];
			if let Some(alias) = channel.alias {
				self.alias_of.insert((channel.referent, alias), index);
			}
			extend(channel, &self.resolved.grid, fast);
		}
		grown.channels.extend(channels);
		// parentings and references, in time order (stably, as resolving sorts them)
		let mut parents = touched.parents;
		parents.sort_unstable();
		parents.dedup();
		for &index in &parents {
			self.resolved.parents[index].1.sort_by(|a, b| a.0.total_cmp(&b.0));
		}
		for index in old_parents..self.resolved.parents.len() {
			let referent = self.resolved.parents[index].0;
			self.resolved.homes.push(file.dom.get_by_ref(referent).map_or(Ref::none(), |instance| instance.parent()));
			self.targets.push(file.dom.get_by_ref(referent).map_or(Ref::none(), |instance| instance.parent()));
		}
		let mut refs = touched.refs;
		refs.sort_unstable();
		refs.dedup();
		for &index in &refs {
			self.resolved.refs[index].2.sort_by(|a, b| a.0.total_cmp(&b.0));
		}
		for index in old_refs..self.resolved.refs.len() {
			let (referent, property, _) = self.resolved.refs[index];
			self.resolved.named.push(file.dom.get_by_ref(referent).and_then(|instance| props::reference(instance, property)).unwrap_or(Ref::none()));
		}
		grown.refs.extend(refs);
		// what the new parentings take out of the world and back
		if !parents.is_empty() {
			self.parented(file, &parents, old_parents, start, !early.is_empty());
			grown.parents.extend(parents);
		}
		// the motion's new keys and new moving targets
		self.motion(playback, file, paths, touched_motion, grown)?;
		if grown.movers {
			self.find_movers(file);
		}
		Ok(())
	}

	/// An effect's timeline after it was given events (`lens`: its lists' lengths before; None: made anew): the new ones
	/// in time order after the old ones, as resolving sorts them, and taken out of the world where the playback takes it.
	fn settle_timeline(&mut self, file: &Document, referent: Ref, lens: Option<[usize; 5]>, start: f32) {
		let r = &mut self.resolved;
		let explosion = file.dom.get_by_ref(referent).is_some_and(|instance| instance.class == "Explosion");
		match r.out_of_world.get_mut(&referent) {
			Some((raw, spans)) => {
				if let Some(lens) = lens {
					merge(raw, lens);
				}
				let moved = raw.clone().in_world(spans);
				let timeline = if explosion { moved.goes_off_entering(spans) } else { moved }.sorted(start);
				r.timelines.insert(referent, timeline);
			}
			None => {
				if let Some(timeline) = r.timelines.get_mut(&referent) {
					match lens {
						Some(lens) => {
							let scales = timeline.time_scale.len() != lens[1] || timeline.spawn_scale.len() != lens[2];
							merge(timeline, lens);
							if scales {
								*timeline = std::mem::take(timeline).with_curves(start);
							}
						}
						None => *timeline = std::mem::take(timeline).sorted(start),
					}
				}
			}
		}
		if let Some(extra) = r.live.as_mut() {
			extra.bump(referent);
		}
	}

	/// What the take's parentings (`parents`, by index; those from `old` on new) take out of the world and back: each
	/// effect with one in its line is looked at the take's parenting moments, and its timeline worked out again when it
	/// came in or went out ([`world_spans`]). `early`: some of them came before the last parenting's frame (of what came
	/// in this take, [`parents_only`]): the effects under the new ones are looked at every parenting moment, as resolving
	/// looks at them.
	fn parented(&mut self, file: &Document, parents: &[usize], old: usize, start: f32, early: bool) {
		// the effects under what the playback parents for the first time
		let mut whole: Vec<Ref> = Vec::new();
		for index in old..self.resolved.parents.len() {
			let referent = self.resolved.parents[index].0;
			let effects: Vec<Ref> = descendants(file, referent)
				.into_iter()
				.filter(|effect| (early || !self.world.contains_key(effect)) && self.resolved.timelines.contains_key(effect) && file.dom.get_by_ref(*effect).is_some_and(|instance| world_runs(instance.class.as_str())))
				.collect();
			for effect in effects {
				if early {
					whole.push(effect);
					continue;
				}
				// (in the world as at the start until now: nothing in its line was parented before)
				let inside = in_world(file, &self.resolved.parents, &self.resolved.parent_by_ref, effect, start);
				self.world.insert(effect, inside);
			}
		}
		let mut times: Vec<f32> = parents.iter().flat_map(|&index| self.resolved.parents[index].1.iter().map(|&(at, _)| at)).filter(|&at| at > self.last_parent && at > start).collect();
		times.sort_by(f32::total_cmp);
		times.dedup();
		let mut changed: Vec<(Ref, Vec<(f32, bool)>)> = Vec::new();
		{
			let r = &self.resolved;
			for (&effect, &inside) in &self.world {
				let mut now = inside;
				let mut changes = Vec::new();
				for &time in &times {
					let at = in_world(file, &r.parents, &r.parent_by_ref, effect, time);
					if at != now {
						changes.push((time, at));
						now = at;
					}
				}
				if !changes.is_empty() {
					changed.push((effect, changes));
				}
			}
		}
		if let Some(&last) = times.last() {
			self.last_parent = self.last_parent.max(last);
		}
		for (effect, changes) in changed {
			self.world.insert(effect, changes.last().is_some_and(|&(_, inside)| inside));
			let r = &mut self.resolved;
			match r.out_of_world.get_mut(&effect) {
				Some((_, spans)) => spans.extend(changes),
				None => {
					let raw = r.timelines.get(&effect).cloned().unwrap_or_default();
					let first = in_world(file, &r.parents, &r.parent_by_ref, effect, start);
					let mut spans = vec![(start, first)];
					spans.extend(changes);
					r.out_of_world.insert(effect, (raw, spans));
				}
			}
			self.settle_timeline(file, effect, None, start);
		}
		// (each effect under a new parenting, its spans from the start as resolving finds them: [`world_spans`] of the same
		// parentings)
		let mut seen: HashSet<Ref> = HashSet::new();
		whole.retain(|&effect| seen.insert(effect));
		for effect in whole {
			let r = &mut self.resolved;
			let raw = match r.out_of_world.remove(&effect) {
				Some((raw, _)) => raw,
				None => r.timelines.get(&effect).cloned().unwrap_or_default(),
			};
			match world_spans(file, &r.parents, start, std::iter::once(effect)).pop() {
				Some((_, spans)) => {
					self.world.insert(effect, spans.last().is_some_and(|&(_, inside)| inside));
					r.out_of_world.insert(effect, (raw, spans));
				}
				None => {
					let inside = in_world(file, &r.parents, &r.parent_by_ref, effect, start);
					self.world.insert(effect, inside);
					r.timelines.insert(effect, raw);
				}
			}
			self.settle_timeline(file, effect, None, start);
		}
		// each parented instance's parent now
		let r = &self.resolved;
		for &index in parents {
			let (referent, events) = &r.parents[index];
			let target = target_at(file, *referent, events, r.time);
			let home = file.dom.get_by_ref(*referent).map_or(Ref::none(), |instance| instance.parent());
			let before = self.targets[index];
			if before.is_some() && before != home
				&& let Some(moved) = self.moved_in.get_mut(&before)
			{
				moved.remove(&index);
			}
			if target.is_some() && target != home {
				self.moved_in.entry(target).or_default().insert(index, *referent);
			}
			self.targets[index] = target;
		}
	}

	/// The motion's new keys (for `touched_motion` existing entries only, O(dirty) instead of scanning all tracks),
	/// and the tracks of new moving targets.
	fn motion(&mut self, playback: &Playback, file: &Document, paths: &Paths<'_>, touched_motion: &[usize], grown: &mut Grown) -> Result<()> {
		let existing_len = self.keys.len();
		if !touched_motion.is_empty() {
			let mut touched: Vec<usize> = touched_motion.iter().copied().filter(|&index| index < existing_len).collect();
			touched.sort_unstable();
			touched.dedup();
			for index in touched {
				let motion = &playback.motion[index];
				let taken = self.keys[index].min(motion.keys.len());
				let new_keys = &motion.keys[taken..];
				let r = &mut self.resolved;
				for track_index in r.motion_tracks[index].clone() {
					let track = &mut r.tracks[track_index];
					let physics = track.physics_from != motion.physics_from;
					track.physics_from = motion.physics_from;
					if new_keys.is_empty() {
						if physics {
							grown.tracks.push(track_index);
						}
						continue;
					}
					let old = track.keys.len();
					let last = track.keys.last().map(|key| (key.0, key.1));
					for key in new_keys {
						let key = track_key(motion, track.rest, key)?;
						track.keys.push(key);
					}
					let ordered = track.keys[old.saturating_sub(1)..].windows(2).all(|pair| pair[0].0 <= pair[1].0);
					// the moment after which its poses may differ from the ones before: none were before its last key, and
					// a first new key where the last one stood holds it to there
					let from = if !ordered {
						track.keys.sort_by(|a, b| a.0.total_cmp(&b.0));
						f32::NEG_INFINITY
					} else {
						match last {
							Some((at, pose)) if track.keys[old].0 > at && track.keys[old].1 == pose => track.keys[old].0,
							Some((at, _)) => at,
							None => f32::NEG_INFINITY,
						}
					};
					grown.tracks.push(track_index);
					if let Some(extra) = r.live.as_mut() {
						let entry = extra.track_from.entry(track_index).or_insert(from);
						*entry = entry.min(from);
					}
				}
				self.keys[index] = motion.keys.len();
			}
		}
		for (offset, motion) in playback.motion[existing_len..].iter().enumerate() {
			let _ = offset;
			let r = &mut self.resolved;
			let first = r.tracks.len();
			for referent in paths.get(&motion.target)? {
				if let Some(tag) = &motion.tagged
					&& !file.dom.get_by_ref(referent).is_some_and(|instance| crate::scene::follow::has_tag(instance, tag))
				{
					continue;
				}
				let rest = rest_cframe(file, referent).ok_or_else(|| anyhow::anyhow!("playback: {} has no CFrame to move", motion.target))?;
				let mut keys = Vec::new();
				for key in &motion.keys {
					keys.push(track_key(motion, rest, key)?);
				}
				keys.sort_by(|a, b| a.0.total_cmp(&b.0));
				let track_index = r.tracks.len();
				r.tracks.push(Track { referent, rest, keys, physics_from: motion.physics_from });
				r.track_by_ref.entry(referent).or_insert(track_index);
				grown.tracks.push(track_index);
				if let Some(extra) = r.live.as_mut() {
					extra.track_from.insert(track_index, f32::NEG_INFINITY);
				}
			}
			r.motion_tracks.push(first..r.tracks.len());
			self.keys.push(motion.keys.len());
			grown.movers = true;
		}
		Ok(())
	}

	/// Takes in new instances (`tops`: each new subtree's top, already in `file`): their effects' timelines, the
	/// earlier actions that reach under where they came (as resolving the recording anew gives them those actions'
	/// events), what moves them.
	fn graft(&mut self, playback: &Playback, file: &Document, paths: &mut Paths<'_>, tops: &[Ref], start: f32, grown: &mut Grown) -> Result<()> {
		if self.wildcards {
			grown.anew = Some("a new instance where an action names every child");
			return Ok(());
		}
		let mut all: Vec<Ref> = Vec::new();
		for &top in tops {
			let Some(instance) = file.dom.get_by_ref(top) else {
				continue;
			};
			let parent = instance.parent();
			// (a name a sibling has: an earlier path names the new one too)
			if file.dom.get_by_ref(parent).is_some_and(|parent| parent.children().iter().any(|&child| child != top && file.dom.get_by_ref(child).is_some_and(|child| child.name == instance.name))) {
				grown.anew = Some("a new instance named as a sibling");
				return Ok(());
			}
			// (a moving model's pivot from its parts' centre)
			let mut current = parent;
			while let Some(ancestor) = file.dom.get_by_ref(current) {
				if let Some(&track) = self.resolved.track_by_ref.get(&current)
					&& rest_cframe(file, current).is_none_or(|rest| rest != self.resolved.tracks[track].rest)
				{
					grown.anew = Some("new parts in a moving model without a pivot");
					return Ok(());
				}
				current = ancestor.parent();
			}
			paths.add_child(parent, top, &instance.name);
			all.extend(descendants(file, top));
			grown.grafted.push(top);
		}
		let fresh: Vec<Ref> = all.iter().copied().filter(|&referent| file.dom.get_by_ref(referent).and_then(|instance| file_timeline(instance, self.resolved.playback.prewarm)).is_some()).collect();
		for &referent in &fresh {
			if let Some(timeline) = file.dom.get_by_ref(referent).and_then(|instance| file_timeline(instance, self.resolved.playback.prewarm)) {
				self.resolved.timelines.insert(referent, timeline);
			}
		}
		// the earlier actions that reach under the new instances, in their order, each with the new instances under its
		// target
		let mut reach_of: std::collections::BTreeMap<usize, Vec<Ref>> = std::collections::BTreeMap::new();
		for &top in &grown.grafted {
			let under = descendants(file, top);
			let mut current = file.dom.get_by_ref(top).map_or(Ref::none(), |instance| instance.parent());
			while let Some(ancestor) = file.dom.get_by_ref(current) {
				if let Some(reaching) = self.reaching.get(&current) {
					for &index in reaching {
						reach_of.entry(index).or_default().extend(under.iter().copied());
					}
				}
				current = ancestor.parent();
			}
		}
		let old_channels = self.resolved.channels.len();
		let old_parents = self.resolved.parents.len();
		let old_refs = self.resolved.refs.len();
		let mut touched = StateTouched::default();
		for (&index, reach) in &reach_of {
			let action = &playback.actions[index];
			if paths.get(&action.target)?.len() != 1 {
				grown.anew = Some("a new instance under an action of many targets");
				return Ok(());
			}
			let r = &mut self.resolved;
			let mut sink = TimelineSink { timelines: &mut r.timelines, raw: None, touched: None };
			effect_events(action, file, paths, &r.grid, &mut sink, Some(reach))?;
			let mut state = StateEvents {
				channels: std::mem::take(&mut r.channels),
				known: std::mem::take(&mut r.channel_by_key),
				parents: std::mem::take(&mut r.parents),
				parent_by_ref: std::mem::take(&mut r.parent_by_ref),
				refs: std::mem::take(&mut r.refs),
				ref_by_key: std::mem::take(&mut self.ref_by_key),
			};
			let result = state.add(action, file, paths, &r.grid, Some(reach), Some(&mut touched));
			let StateEvents { channels, known, parents, parent_by_ref, refs, ref_by_key } = state;
			(r.channels, r.channel_by_key, r.parents, r.parent_by_ref, r.refs) = (channels, known, parents, parent_by_ref, refs);
			self.ref_by_key = ref_by_key;
			result?;
		}
		if self.resolved.parents.len() != old_parents || touched.parents.iter().any(|&index| index < old_parents) || self.resolved.refs.len() != old_refs || touched.refs.iter().any(|&index| index < old_refs) {
			// (an earlier action parenting a class's instances, or setting their references: not taken up later)
			grown.anew = Some("a new instance an earlier action parents");
			return Ok(());
		}
		// the new channels' states
		for index in old_channels..self.resolved.channels.len() {
			let channel = &mut self.resolved.channels[index];
			if let Some(alias) = channel.alias {
				self.alias_of.insert((channel.referent, alias), index);
			}
			channel.finalize(&self.resolved.grid);
			grown.channels.push(index);
		}
		// the new effects: an Explosion nothing emits goes off at 0, then their events in time order, then out of the world
		// where the playback takes their line
		for &referent in &fresh {
			let explosion = file.dom.get_by_ref(referent).is_some_and(|instance| instance.class == "Explosion");
			if let Some(timeline) = self.resolved.timelines.get_mut(&referent) {
				if explosion {
					if timeline.emits.is_empty() {
						timeline.emits.push(Burst::at(quantize(&self.resolved.grid, 0.0), 1));
						self.explosions_at_start.insert(referent);
					} else {
						self.emitted.insert(referent);
					}
				}
				*timeline = std::mem::take(timeline).sorted(start);
			}
			if file.dom.get_by_ref(referent).is_some_and(|instance| world_runs(instance.class.as_str())) {
				let spans = world_spans(file, &self.resolved.parents, start, std::iter::once(referent));
				for (effect, spans) in spans {
					let raw = self.resolved.timelines.get(&effect).cloned().unwrap_or_default();
					self.resolved.out_of_world.insert(effect, (raw, spans));
					self.settle_timeline(file, effect, None, start);
				}
				self.note_world(file, referent);
			}
			if let Some(extra) = self.resolved.live.as_mut() {
				extra.bump(referent);
			}
		}
		// what moves the new instances
		if !self.resolved.tracks.is_empty() {
			let r = &mut self.resolved;
			// (what the last frame's history found is not the file's)
			r.moving.get_mut().clear();
			let mut list = Vec::new();
			let mut part_in_track = HashMap::new();
			for &referent in &all {
				if let Some(instance) = file.dom.get_by_ref(referent) {
					add_mover(r, file, instance, &mut list, &mut part_in_track);
				}
			}
			let found = std::mem::take(r.moving.get_mut());
			r.moving_base.extend(found);
			grown.new_movers = list.len();
			let mut new_attachments: Vec<(usize, Ref, usize)> = Vec::new();
			if let Some(movers) = r.movers.get_mut() {
				if self.track_movers.len() < r.tracks.len() {
					self.track_movers.resize_with(r.tracks.len(), Vec::new);
				}
				for mover in list {
					let mover_idx = movers.list.len();
					self.mover_index.insert(mover_ref(mover), mover_idx);
					let entry = match mover {
						Mover::Part(referent, track) => {
							self.track_movers[track].push(mover_idx);
							let rest = file.dom.get_by_ref(referent).and_then(|instance| props::cframe(instance, "CFrame"));
							let is_self = r.tracks[track].referent == referent;
							let has_override = r.channel_by_key.contains_key(&(referent, "CFrame"))
								|| self.alias_of.contains_key(&(referent, "CFrame"))
								|| self.ref_by_key.contains_key(&(referent, "CFrame"));
							MoverCache { rest, rest_inv: None, is_self, att_parent_track: None, has_override }
						}
						Mover::Model(referent, track) => {
							self.track_movers[track].push(mover_idx);
							let rest = file.dom.get_by_ref(referent).and_then(|instance| props::cframe(instance, "WorldPivotData"));
							let is_self = r.tracks[track].referent == referent;
							let has_override = r.channel_by_key.contains_key(&(referent, "WorldPivotData"))
								|| self.alias_of.contains_key(&(referent, "WorldPivotData"))
								|| self.ref_by_key.contains_key(&(referent, "WorldPivotData"));
							MoverCache { rest, rest_inv: None, is_self, att_parent_track: None, has_override }
						}
						Mover::Attachment(referent, track) => {
							self.track_movers[track].push(mover_idx);
							new_attachments.push((mover_idx, referent, track));
							let has_override = r.channel_by_key.contains_key(&(referent, "CFrame"))
								|| self.alias_of.contains_key(&(referent, "CFrame"))
								|| self.ref_by_key.contains_key(&(referent, "CFrame"));
							MoverCache { rest: None, rest_inv: None, is_self: false, att_parent_track: None, has_override }
						}
					};
					self.mover_cache.push(entry);
					movers.list.push(mover);
				}
				movers.part_in_track.extend(part_in_track);
			}
			for (mover_idx, referent, track) in new_attachments {
				self.index_attachment_parent(file, mover_idx, referent, track);
			}
		}
		Ok(())
	}

	/// Brings `applied` (the document at the last frame's state) to the latest frame's: the instances that came, then
	/// every property, parent and reference the take changed, set as [`Resolved::apply_state`] sets them on the file's
	/// document. What it changed goes in `changes`.
	pub(crate) fn apply(&mut self, file: &Document, applied: &mut Document, grown: &Grown, changes: &mut Changes) -> Result<()> {
		// the new instances, under their parents where they are now
		for &top in &grown.grafted {
			copy_into(file, top, applied);
			changes.came.push(top);
		}
		if !grown.grafted.is_empty() {
			applied.roots = file.roots.clone();
			applied.lighting = file.lighting;
			applied.material_service = file.material_service;
			applied.notes = file.notes.clone();
			let parents: Vec<Ref> = grown.grafted.iter().filter_map(|&top| file.dom.get_by_ref(top).map(|instance| instance.parent())).collect();
			for parent in parents {
				if self.moved_in.get(&parent).is_some_and(|moved| !moved.is_empty()) {
					self.order(file, applied, parent, changes);
				}
			}
		}
		// (Roblox's own GUI is read over the frames so far: anew each frame, as a resolution made anew reads it)
		*self.resolved.chrome.get_mut() = None;
		// Update attachment parent-track index when any moving attachment was reparented in this take.
		let mut reparented_atts: Vec<usize> = Vec::new();
		if !grown.parents.is_empty() && !grown.movers {
			self.resolved.moving.get_mut().clear();
			let mut updates: Vec<(usize, Ref, usize)> = Vec::new();
			if let Some(movers) = self.resolved.movers.get() {
				for &pidx in &grown.parents {
					let referent = self.resolved.parents[pidx].0;
					if let Some(&mover_idx) = self.mover_index.get(&referent)
						&& let Mover::Attachment(_, track) = movers.list[mover_idx]
					{
						updates.push((mover_idx, referent, track));
						reparented_atts.push(mover_idx);
					}
				}
			}
			for (mover_idx, referent, track) in updates {
				self.index_attachment_parent(file, mover_idx, referent, track);
			}
		}
		// Keep `MoverCache::has_override` accurate when any new channel, alias, or ref targets a mover's property.
		if let Some(movers) = self.resolved.movers.get() {
			for &index in &grown.channels {
				let channel = &self.resolved.channels[index];
				if (matches!(channel.property, "CFrame" | "WorldPivotData")
					|| channel.alias.is_some_and(|a| matches!(a, "CFrame" | "WorldPivotData")))
					&& let Some(&mover_idx) = self.mover_index.get(&channel.referent)
				{
					let want = match movers.list[mover_idx] {
						Mover::Part(..) | Mover::Attachment(..) => "CFrame",
						Mover::Model(..) => "WorldPivotData",
					};
					if channel.property == want || channel.alias == Some(want) {
						self.mover_cache[mover_idx].has_override = true;
					}
				}
			}
			for &index in &grown.refs {
				let (referent, property, _) = self.resolved.refs[index];
				if matches!(property, "CFrame" | "WorldPivotData")
					&& let Some(&mover_idx) = self.mover_index.get(&referent)
				{
					let want = match movers.list[mover_idx] {
						Mover::Part(..) | Mover::Attachment(..) => "CFrame",
						Mover::Model(..) => "WorldPivotData",
					};
					if property == want {
						self.mover_cache[mover_idx].has_override = true;
					}
				}
			}
		}
		// Keep `r.moving` clean for `apply_history` (zero lock via `get_mut()`).
		self.resolved.moving.get_mut().clear();
		self.apply_epoch = self.apply_epoch.wrapping_add(1);
		if self.apply_epoch == 0 {
			self.delta_cache.clear();
			self.apply_epoch = 1;
		}
		let epoch = self.apply_epoch;
		if self.delta_cache.len() < self.resolved.tracks.len() {
			self.delta_cache.resize(self.resolved.tracks.len(), (0, Affine3A::IDENTITY));
		}
		let cframe_ustr = rbx_dom_weak::ustr("CFrame");
		let pivot_ustr = rbx_dom_weak::ustr("WorldPivotData");
		let mut override_keys: Vec<(Ref, &'static str, Option<Variant>)> = Vec::new();
		if let Some(movers) = self.resolved.movers.get() {
			let r = &self.resolved;
			let time = r.time;
			let mover_cache = &self.mover_cache;
			let delta_cache = &mut self.delta_cache;
			let mut eval_and_apply = |mover_idx: usize| {
				let mover = movers.list[mover_idx];
				let mc = mover_cache[mover_idx];
				let delta_of = |delta_cache: &mut [(u64, Affine3A)], track: usize| -> Affine3A {
					let slot = &mut delta_cache[track];
					if slot.0 != epoch {
						slot.0 = epoch;
						slot.1 = r.tracks[track].delta(time);
					}
					slot.1
				};
				let (referent, prop_str, prop_ustr, val, is_part) = match mover {
					Mover::Part(referent, track) => {
						let Some(rest) = mc.rest else { return };
						let cframe = if mc.is_self { r.tracks[track].pose(time) } else { delta_of(delta_cache, track) * rest };
						(referent, "CFrame", cframe_ustr, Variant::from(crate::scene::build::cframe(cframe)), true)
					}
					Mover::Model(referent, track) => {
						let Some(rest) = mc.rest else { return };
						let pivot = if mc.is_self { r.tracks[track].pose(time) } else { delta_of(delta_cache, track) * rest };
						(referent, "WorldPivotData", pivot_ustr, Variant::OptionalCFrame(Some(crate::scene::build::cframe(pivot))), false)
					}
					Mover::Attachment(referent, track) => {
						let parent_inv = match (mc.rest, mc.att_parent_track) {
							(Some(rest), Some(moving)) => (delta_of(delta_cache, moving) * rest).inverse(),
							(Some(_), None) => mc.rest_inv.expect("precomputed for static parent"),
							_ => Affine3A::IDENTITY,
						};
						let local = parent_inv * r.tracks[track].pose(time);
						(referent, "CFrame", cframe_ustr, Variant::from(crate::scene::build::cframe(local)), false)
					}
				};
				if mc.has_override {
					override_keys.push((referent, prop_str, Some(val)));
				} else if is_part {
					if applied.dom.get_by_ref(referent).is_some_and(|instance| instance.properties.get(&prop_ustr) != Some(&val)) {
						applied.keep_seed(referent);
						if let Some(instance) = applied.dom.get_by_ref_mut(referent) {
							if let Some(slot) = instance.properties.get_mut(&prop_ustr) {
								*slot = val;
							} else {
								instance.properties.insert(prop_ustr, val);
							}
						}
						changes.props.push((referent, prop_ustr));
					}
				} else if let Some(instance) = applied.dom.get_by_ref_mut(referent) {
					let changed = match instance.properties.get_mut(&prop_ustr) {
						Some(slot) if *slot == val => false,
						Some(slot) => {
							*slot = val;
							true
						}
						None => {
							instance.properties.insert(prop_ustr, val);
							true
						}
					};
					if changed {
						changes.props.push((referent, prop_ustr));
					}
				}
			};
			if grown.movers {
				for mover_idx in 0..movers.list.len() {
					eval_and_apply(mover_idx);
				}
			} else {
				let first_new = movers.list.len() - grown.new_movers;
				let mut dirty_movers = std::mem::take(&mut self.scratch_dirty_movers);
				dirty_movers.clear();
				for &track in &grown.tracks {
					if let Some(list) = self.track_movers.get(track) {
						dirty_movers.extend_from_slice(list);
					}
					if let Some(atts) = self.parent_track_atts.get(&track) {
						dirty_movers.extend_from_slice(atts);
					}
				}
				// Unsettled tracks (`last_key >= prev_time`) only need settling for `Mover::Attachment`
				// (preserving a458aebf / 3167170f where `Mover::Part`/`Mover::Model` update only on `grown.tracks`
				// while `Mover::Attachment` evaluates every frame).
				for &track in &grown.settle_tracks {
					if let Some(list) = self.track_movers.get(track) {
						for &mover_idx in list {
							if matches!(movers.list[mover_idx], Mover::Attachment(..)) {
								dirty_movers.push(mover_idx);
							}
						}
					}
					if let Some(atts) = self.parent_track_atts.get(&track) {
						dirty_movers.extend_from_slice(atts);
					}
				}
				dirty_movers.extend(first_new..movers.list.len());
				dirty_movers.extend(reparented_atts);
				dirty_movers.sort_unstable();
				dirty_movers.dedup();
				for &mover_idx in &dirty_movers {
					eval_and_apply(mover_idx);
				}
				self.scratch_dirty_movers = dirty_movers;
			}
		}
		if !override_keys.is_empty() || !grown.channels.is_empty() || !grown.refs.is_empty() || !grown.file_refs.is_empty() {
			let mut settled: std::collections::HashSet<(Ref, &'static str), foldhash::fast::RandomState> = std::collections::HashSet::default();
			for (referent, property, mover) in override_keys {
				settled.insert((referent, property));
				self.settle(file, applied, referent, property, mover, changes)?;
			}
			for &index in &grown.channels {
				let channel = &self.resolved.channels[index];
				let (referent, property, alias) = (channel.referent, channel.property, channel.alias);
				for name in std::iter::once(property).chain(alias) {
					if settled.insert((referent, name)) {
						let mover = self.mover_value(file, referent, name);
						self.settle(file, applied, referent, name, mover, changes)?;
					}
				}
			}
			for &index in &grown.refs {
				let (referent, property, _) = self.resolved.refs[index];
				if settled.insert((referent, property)) {
					self.settle(file, applied, referent, property, None, changes)?;
				}
			}
			for &(referent, property) in &grown.file_refs {
				if settled.insert((referent, property)) {
					self.settle(file, applied, referent, property, None, changes)?;
				}
			}
		}
		// the parents, in the order resolving keeps them
		let mut orders: Vec<Ref> = Vec::new();
		for &index in &grown.parents {
			let referent = self.resolved.parents[index].0;
			let target = self.targets[index];
			let home = file.dom.get_by_ref(referent).map_or(Ref::none(), |instance| instance.parent());
			let now = applied.dom.get_by_ref(referent).map_or(Ref::none(), |instance| instance.parent());
			// (a parent not in the document leaves it where the file has it)
			let target = if target.is_some() && applied.dom.get_by_ref(target).is_none() { home } else { target };
			if target != now {
				applied.dom.transfer_within(referent, target);
				changes.parents.push((referent, now));
				if target.is_some() {
					orders.push(target);
				}
			}
		}
		orders.sort_unstable_by_key(|parent| format!("{parent:?}"));
		orders.dedup();
		for parent in orders {
			self.order(file, applied, parent, changes);
		}
		Ok(())
	}

	/// A moving instance's CFrame or pivot as its mover sets it at the latest frame, when it has one.
	fn mover_value(&self, file: &Document, referent: Ref, property: &str) -> Option<Variant> {
		if !matches!(property, "CFrame" | "WorldPivotData") {
			return None;
		}
		let r = &self.resolved;
		let movers = r.movers.get()?;
		let time = r.time;
		let mover = movers.list[*self.mover_index.get(&referent)?];
		{
			match mover {
				Mover::Part(of, track) if of == referent && property == "CFrame" => {
					let rest = file.dom.get_by_ref(referent).and_then(|instance| props::cframe(instance, "CFrame"))?;
					let moving = &r.tracks[track];
					return Some(crate::scene::build::cframe(if moving.referent == referent { moving.pose(time) } else { moving.delta(time) * rest }).into());
				}
				Mover::Model(of, track) if of == referent && property == "WorldPivotData" => {
					let rest = file.dom.get_by_ref(referent).and_then(|instance| props::cframe(instance, "WorldPivotData"))?;
					let moving = &r.tracks[track];
					return Some(Variant::OptionalCFrame(Some(crate::scene::build::cframe(if moving.referent == referent { moving.pose(time) } else { moving.delta(time) * rest }))));
				}
				Mover::Attachment(of, track) if of == referent && property == "CFrame" => {
					let parent = r
						.parent_by_ref
						.get(&referent)
						.and_then(|&index| {
							let events = &r.parents[index].1;
							let pos = events.partition_point(|(at, _)| *at <= time + 1e-6);
							(pos > 0).then(|| events[pos - 1].1)
						})
						.unwrap_or_else(|| file.dom.get_by_ref(referent).map(|instance| instance.parent()).unwrap_or_else(Ref::none));
					let parent_now = match (crate::scene::beams::parent_frame(file, parent), r.track_of(file, parent)) {
						(Some(rest), Some(moving)) => r.tracks[moving].delta(time) * rest,
						(Some(rest), None) => rest,
						_ => Affine3A::IDENTITY,
					};
					return Some(crate::scene::build::cframe(parent_now.inverse() * r.tracks[track].pose(time)).into());
				}
				_ => {}
			}
		}
		None
	}

	/// Sets one property of one instance in `applied` as [`Resolved::apply_state`] leaves it at the latest frame: the
	/// file's value, its mover's (`mover`), its channel's or its alias channel's, its reference's, the last of these that
	/// sets it.
	fn settle(&self, file: &Document, applied: &mut Document, referent: Ref, property: &'static str, mover: Option<Variant>, changes: &mut Changes) -> Result<()> {
		let r = &self.resolved;
		let time = r.time;
		let Some(file_instance) = file.dom.get_by_ref(referent) else {
			return Ok(());
		};
		let name = rbx_dom_weak::ustr(property);
		let moved = mover.is_some();
		let mut value: Option<Variant> = None;
		let mut value_set = false;
		if let Some(m) = mover {
			value = Some(m);
			value_set = true;
		}
		if let Some(&index) = r.channel_by_key.get(&(referent, property)) {
			let channel = &r.channels[index];
			// (what the document holds there then: the mover's value, else the file's or its class's default)
			let existing = if moved { value.as_ref() } else { props::get(file_instance, property) };
			if let Some(converted) = channel_value(applied, channel, time, existing)? {
				value = Some(converted);
				value_set = true;
			}
		} else if let Some(&index) = self.alias_of.get(&(referent, property)) {
			let channel = &r.channels[index];
			if let Some(old) = file_instance.properties.get(&name)
				&& let Some(converted) = alias_value(applied, channel, time, old)?
			{
				value = Some(converted);
				value_set = true;
			}
		}
		if let Some(&index) = self.ref_by_key.get(&(referent, property)) {
			let events = &r.refs[index].2;
			let pos = if events.last().is_some_and(|(at, _)| *at <= time + 1e-6) {
				events.len()
			} else {
				events.partition_point(|(at, _)| *at <= time + 1e-6)
			};
			if pos > 0 {
				value = Some(Variant::Ref(events[pos - 1].1));
				value_set = true;
			}
		}
		if !value_set {
			value = file_instance.properties.get(&name).cloned();
		}
		let Some(instance) = applied.dom.get_by_ref(referent) else {
			return Ok(());
		};
		if instance.properties.get(&name) == value.as_ref() {
			return Ok(());
		}
		// a part moved or resized keeps the random draws of where it was loaded (Part::seed)
		if matches!(property, "CFrame" | "Size") {
			applied.keep_seed(referent);
		}
		if let Some(instance) = applied.dom.get_by_ref_mut(referent) {
			match value {
				Some(value) => {
					if let Some(slot) = instance.properties.get_mut(&name) {
						*slot = value;
					} else {
						instance.properties.insert(name, value);
					}
				}
				None => {
					instance.properties.remove(&name);
				}
			}
		}
		changes.props.push((referent, name));
		Ok(())
	}

	/// Puts `parent`'s children in the order [`Resolved::apply_state`] leaves them in: the file's that are still there, in
	/// the file's order, then those the playback put there, in the order it first parents them.
	fn order(&self, file: &Document, applied: &mut Document, parent: Ref, changes: &mut Changes) {
		let r = &self.resolved;
		let mut desired: Vec<Ref> = Vec::new();
		if let Some(instance) = file.dom.get_by_ref(parent) {
			for &child in instance.children() {
				let stays = match r.parent_by_ref.get(&child) {
					Some(&index) => self.targets[index] == parent || (self.targets[index].is_some() && applied.dom.get_by_ref(self.targets[index]).is_none()),
					None => true,
				};
				if stays {
					desired.push(child);
				}
			}
		}
		if let Some(moved) = self.moved_in.get(&parent) {
			desired.extend(moved.values().copied());
		}
		let Some(current) = applied.dom.get_by_ref(parent).map(|instance| instance.children().to_vec()) else {
			return;
		};
		if current == desired {
			return;
		}
		let same = current.iter().zip(&desired).take_while(|(a, b)| a == b).count();
		for &child in &desired[same..] {
			if applied.dom.get_by_ref(child).is_some() {
				applied.dom.transfer_within(child, parent);
			}
		}
		changes.orders.push(parent);
	}
}

/// What a channel sets its property to at `time` in a document whose value there is `existing` (None: it sets
/// nothing then), converted as [`Resolved::apply_state`] converts it.
fn channel_value(document: &Document, channel: &Channel, time: f32, existing: Option<&Variant>) -> Result<Option<Variant>> {
	if channel.keyframes.is_none() {
		let index = if channel.states.last().is_some_and(|(at, _)| *at <= time + 1e-6) {
			channel.states.len()
		} else {
			channel.states.partition_point(|(at, _)| *at <= time + 1e-6)
		};
		if index == 0 {
			return Ok(None);
		}
		if let ChannelState::Value { json, primary, .. } = &channel.states[index - 1].1 {
			let Some(value) = json.as_ref() else {
				return Ok(None);
			};
			let converted = match primary.get() {
				Some(cached) => cached.clone(),
				None => {
					let converted = variant(value, existing).map_err(|error| error.context(format!("playback: {}", channel.property)))?;
					let converted = document.local_content(converted);
					let _ = primary.set(converted.clone());
					converted
				}
			};
			return Ok(Some(converted));
		}
	}
	let Some(value) = channel.at(time) else {
		return Ok(None);
	};
	let converted = variant(&value, existing).map_err(|error| error.context(format!("playback: {}", channel.property)))?;
	Ok(Some(document.local_content(converted)))
}

/// What a channel sets its content ID name (its alias) to at `time`, where the instance holds `old` there.
fn alias_value(document: &Document, channel: &Channel, time: f32, old: &Variant) -> Result<Option<Variant>> {
	if channel.keyframes.is_none() {
		let index = if channel.states.last().is_some_and(|(at, _)| *at <= time + 1e-6) {
			channel.states.len()
		} else {
			channel.states.partition_point(|(at, _)| *at <= time + 1e-6)
		};
		if index == 0 {
			return Ok(None);
		}
		if let ChannelState::Value { json, alias, .. } = &channel.states[index - 1].1 {
			let Some(value) = json.as_ref() else {
				return Ok(None);
			};
			let converted = match alias.get() {
				Some(cached) => cached.clone(),
				None => {
					let computed = Some(document.local_content(variant(value, Some(old))?));
					let _ = alias.set(computed.clone());
					computed
				}
			};
			return Ok(converted);
		}
	}
	let Some(value) = channel.at(time) else {
		return Ok(None);
	};
	Ok(Some(document.local_content(variant(&value, Some(old))?)))
}

/// Adds an instance's mover as [`Resolved::apply_state`] finds it, if it has one.
fn add_mover(r: &Resolved<'_>, file: &Document, instance: &rbx_dom_weak::Instance, list: &mut Vec<Mover>, part_in_track: &mut HashMap<Ref, (usize, Affine3A)>) {
	let referent = instance.referent();
	if props::is_a(instance, "BasePart") {
		if let Some(index) = r.track_of(file, referent) {
			list.push(Mover::Part(referent, index));
			if r.tracks[index].referent != referent
				&& let Some(rest) = props::cframe(instance, "CFrame")
			{
				part_in_track.insert(referent, (index, r.tracks[index].rest.inverse() * rest));
			}
		}
	} else if props::is_a(instance, "Model") {
		list.extend(r.track_of(file, referent).map(|index| Mover::Model(referent, index)));
	} else if props::is_a(instance, "Attachment")
		&& let Some(&index) = r.track_by_ref.get(&referent)
	{
		list.push(Mover::Attachment(referent, index));
	}
}

/// The instance a mover moves.
fn mover_ref(mover: Mover) -> Ref {
	match mover {
		Mover::Part(referent, _) | Mover::Model(referent, _) | Mover::Attachment(referent, _) => referent,
	}
}

/// Whether an action only parents its target (a path naming no wildcard) elsewhere: one before the last that parents what
/// came in its take changes nothing an earlier take worked out (what it parents has no state, timeline or parenting from
/// before, and nothing else is under it), and resolving takes each parenting in its time order whichever take it came in.
fn parents_only(action: &Action) -> bool {
	let wild = |path: &str| path.trim().is_empty() || path.contains('*');
	action.parent.as_deref().is_some_and(|parent| !parent.contains('*'))
		&& !wild(&action.target)
		&& action.set.is_empty()
		&& action.class.is_none()
		&& action.enabled.is_none()
		&& action.time_scale.is_none()
		&& action.emit.is_none()
		&& !action.clear
		&& !action.force
		&& action.cframe.is_none()
}

/// The parent an instance the playback parents has at `time`: the last one it was given by then, else the file's.
fn target_at(file: &Document, referent: Ref, events: &[(f32, Ref)], time: f32) -> Ref {
	let pos = events.partition_point(|(at, _)| *at <= time + 1e-6);
	if pos > 0 { events[pos - 1].1 } else { file.dom.get_by_ref(referent).map_or(Ref::none(), |instance| instance.parent()) }
}

/// Whether an instance is in the world at `time` while the playback parents things elsewhere, as [`world_spans`] finds it.
fn in_world(file: &Document, parents: &[(Ref, Vec<(f32, Ref)>)], parent_by_ref: &HashMap<Ref, usize>, referent: Ref, time: f32) -> bool {
	let parent_at = |referent: Ref| -> Ref {
		match parent_by_ref.get(&referent).and_then(|&index| parents[index].1.iter().rev().find(|&&(at, _)| at <= time + 1e-6)) {
			Some(&(_, parent)) => parent,
			None => file.dom.get_by_ref(referent).map_or(Ref::none(), |instance| instance.parent()),
		}
	};
	let mut current = referent;
	for _ in 0..4096 {
		if file.roots.contains(&current) {
			return true;
		}
		current = parent_at(current);
		if current.is_none() {
			return false;
		}
	}
	false
}

/// A timeline's lists after events were added at their ends (`lens`: their lengths before): each in time order, the
/// new ones after the old ones at one time, as resolving sorts them all.
fn merge(timeline: &mut Timeline, lens: [usize; 5]) {
	fn merged<T>(list: &mut [T], from: usize, at: impl Fn(&T) -> f32) {
		if from >= list.len() {
			return;
		}
		list[from..].sort_by(|a, b| at(a).total_cmp(&at(b)));
		if from > 0 && at(&list[from]) < at(&list[from - 1]) {
			list.sort_by(|a, b| at(a).total_cmp(&at(b)));
		}
	}
	merged(&mut timeline.enabled, lens[0], |event| event.0);
	merged(&mut timeline.time_scale, lens[1], |event| event.0);
	merged(&mut timeline.spawn_scale, lens[2], |event| event.0);
	merged(&mut timeline.emits, lens[3], |burst| burst.at);
	merged(&mut timeline.clears, lens[4], |&clear| clear);
}

/// A channel's states on through its new events ([`Channel::finalize`] for the events after those its states follow),
/// worked out from the start where that would not give the same: a tween, keyframes, new events at or before the last.
fn extend(channel: &mut Channel, grid: &[f32], fast: bool) {
	let from = channel.done;
	// (a tween's state comes of a tween's play: [`Channel::finalize`] notes those it went through, the take's are the rest;
	// `R_OBJECT_LIVE_HISTORY_FAST=0` looks through them all, as before)
	let tweened = channel.keyframes.is_some()
		|| if fast {
			channel.tweens || channel.events.get(from..).is_some_and(|new| new.iter().any(|(_, event)| matches!(event, Event::Tween(_))))
		} else {
			channel.events.iter().any(|(_, event)| matches!(event, Event::Tween(_))) || channel.states.iter().any(|(_, state)| matches!(state, ChannelState::Tween { .. }))
		};
	if from == 0 || tweened || from > channel.events.len() {
		channel.finalize(grid);
		return;
	}
	channel.events[from..].sort_by(|a, b| a.0.total_cmp(&b.0));
	if channel.events.get(from).is_some_and(|event| event.0 <= channel.events[from - 1].0 + 1e-6) {
		channel.finalize(grid);
		return;
	}
	let initial = channel.initial.as_ref();
	let mut value: Option<serde_json::Value> = match channel.states.last() {
		Some((_, ChannelState::Value { json, .. })) => json.clone(),
		_ => None,
	};
	let mut next = from;
	while next < channel.events.len() {
		let time = channel.events[next].0;
		let first = next;
		while next < channel.events.len() && channel.events[next].0 <= time + 1e-6 {
			next += 1;
		}
		for (_, event) in &channel.events[first..next] {
			if let Event::Set(set) = event {
				let current = value.as_ref().or(initial);
				if let Some(resolved) = super::resolved_value(set, current, initial) {
					value = Some(resolved);
				}
			}
		}
		let same = matches!(channel.states.last(), Some((_, ChannelState::Value { json, .. })) if *json == value);
		if !same {
			channel.states.push((time, ChannelState::value(value.clone())));
		}
	}
	channel.done = channel.events.len();
}

/// How far before the cut an entry stands to be the state kept at it: later than this, a frame at the cut could read it
/// apart from the one before (a key exactly at a frame lerps from the one before; a state within its 1e-6 of it).
const FORGET_MARGIN: f32 = 1e-3;

/// Forgets a track's keys before its last one before `cut` ([`FORGET_MARGIN`]), when they are at least half as many as
/// those kept (so each key is moved about once and the track holds at most half again what it needs): its pose at `cut` and
/// after is what it was ([`Track::pose`] holds the first key before it). Returns the keys forgotten.
pub(super) fn forget_track(track: &mut Track, cut: f32) -> usize {
	let before = track.keys.partition_point(|key| key.0 < cut - FORGET_MARGIN);
	if before < 2 {
		return 0;
	}
	let forgotten = before - 1;
	if forgotten * 2 < track.keys.len() - forgotten || !track.keys[..before].windows(2).all(|pair| pair[0].0 <= pair[1].0) {
		return 0;
	}
	track.keys.drain(..forgotten);
	forgotten
}

/// Forgets a channel's states before its last one before `cut` ([`FORGET_MARGIN`]), and its events up to that state's made
/// one set of its value at its moment (what [`Channel::finalize`] works out again on from there), when they are at least half
/// as many as those kept: its value at `cut` and after is what it was. A keyframe tween's channel, or one a tween plays,
/// keeps all. Returns the states forgotten.
pub(super) fn forget_channel(channel: &mut Channel, cut: f32) -> usize {
	if channel.keyframes.is_some() || channel.tweens {
		return 0;
	}
	let before = channel.states.partition_point(|(at, _)| *at < cut - FORGET_MARGIN);
	if before < 2 {
		return 0;
	}
	let forgotten = before - 1;
	if forgotten * 2 < channel.states.len() - forgotten {
		return 0;
	}
	let (at, ChannelState::Value { json: Some(value), .. }) = &channel.states[forgotten] else {
		return 0;
	};
	let (at, value) = (*at, value.clone());
	let done = channel.done.min(channel.events.len());
	let through = channel.events[..done].partition_point(|(time, _)| *time <= at + 1e-6);
	if through == 0 || !channel.events[..through].windows(2).all(|pair| pair[0].0 <= pair[1].0) || channel.events[..through].iter().any(|(_, event)| matches!(event, Event::Tween(_))) {
		return 0;
	}
	channel.states.drain(..forgotten);
	channel.events.splice(..through, [(at, Event::Set(value))]).for_each(drop);
	channel.done = done - through + 1;
	forgotten
}

/// Copies an instance and everything under it from `file` into `applied` with the same referents, under the parent it
/// has in `file`.
fn copy_into(file: &Document, top: Ref, applied: &mut Document) {
	let builder = |instance: &rbx_dom_weak::Instance| {
		rbx_dom_weak::InstanceBuilder::new(instance.class).with_referent(instance.referent()).with_name(instance.name.clone()).with_properties(instance.properties.iter().map(|(name, value)| (*name, value.clone())))
	};
	let mut queue: std::collections::VecDeque<Ref> = std::collections::VecDeque::from([top]);
	while let Some(referent) = queue.pop_front() {
		if let Some(instance) = file.dom.get_by_ref(referent) {
			if applied.dom.get_by_ref(instance.parent()).is_some() && applied.dom.get_by_ref(referent).is_none() {
				applied.dom.insert(instance.parent(), builder(instance));
			}
			queue.extend(instance.children().iter().copied());
		}
	}
}

impl Paths<'_> {
	/// Notes a child that came under `parent` in the children indexed for it.
	fn add_child(&mut self, parent: Ref, child: Ref, name: &str) {
		if let Some(by_name) = self.cache.get_mut().children.get_mut(&parent) {
			by_name.entry(name.to_string()).or_default().push(child);
		}
	}
}

/// What an emitter's view is worked out for, bit for bit: whether it stands still, where (its anchor: its frame, or its
/// track and its place on it), its size channel and how far its particles reach.
pub(super) fn view_key(r: &Resolved<'_>, emitter: &crate::scene::particles::ParticleEmitter, anchor: &TrailAnchor, size_channel: Option<&Channel>) -> Vec<u32> {
	let (reach_a, reach_b, reach_c) = reach_terms(emitter);
	let mut key: Vec<u32> = Vec::with_capacity(48);
	key.push(u32::from(matches!(anchor, TrailAnchor::Static { .. }) && size_channel.is_none()));
	match *anchor {
		TrailAnchor::Tracked { track, local } => {
			key.extend([1, track as u32]);
			key.extend(local.to_cols_array().map(f32::to_bits));
		}
		TrailAnchor::Dynamic { track, inv, cframe } => {
			key.extend([2, track as u32]);
			key.extend(inv.to_cols_array().map(f32::to_bits));
			key.extend(cframe.to_cols_array().map(f32::to_bits));
		}
		TrailAnchor::Static { cframe } => {
			key.extend([3, u32::MAX]);
			key.extend(cframe.to_cols_array().map(f32::to_bits));
		}
	}
	key.push(size_channel.and_then(|channel| r.channel_by_key.get(&(channel.referent, channel.property)).map(|&index| index as u32)).unwrap_or(u32::MAX));
	key.extend([reach_a, reach_b, reach_c, emitter.size.x, emitter.size.y, emitter.size.z, emitter.shape_partial].map(f32::to_bits));
	key.extend([u32::from(emitter.attachment), emitter.shape, emitter.emission_direction, emitter.shape_style]);
	key
}

impl Resolved<'_> {
	/// [`Resolved::watched_timeline`] for a live scene's resolution: the view kept from the frame before and scanned on
	/// through the new frames (from where a track's new keys may have moved the emitter), the same as working it out over
	/// the whole grid each frame.
	#[allow(clippy::too_many_arguments)]
	pub(super) fn watched_live(&self, live: &Extra, referent: Ref, base: &Timeline, emitter: &crate::scene::particles::ParticleEmitter, anchor: &TrailAnchor, size_channel: Option<&Channel>) -> Arc<Timeline> {
		let view_key_of = (referent, emitter.seed, path_key(&emitter.path));
		let key = view_key(self, emitter, anchor, size_channel);
		let version = live.version(referent);
		let mut views = live.views.lock();
		let scan = views.entry(view_key_of).or_insert_with(ViewScan::new);
		scan.advance(self, live, || base, emitter, anchor, size_channel, Some(key), version)
	}
}

impl ViewScan {
	pub(super) fn new() -> Self {
		ViewScan { key: Vec::new(), cached_reach: None, dynamic: None, frames: 0, viewer: 0, last_viewer: usize::MAX, last_seen: 0.0, view: Vec::new(), masked: None }
	}

	/// Scans the view on through the frames not scanned yet, from where a track's new keys may have moved the emitter
	/// or from the first frame where it was worked out for another `key` ([`view_key`]; None: the caller knows it is the
	/// same), and returns a borrowed reference to the masked timeline (`base`'s at `version`, masked again only when
	/// either changed) with zero `Arc` refcount churn.
	#[allow(clippy::too_many_arguments)]
	pub(super) fn advance_ref<'a, 'b>(
		&'a mut self,
		r: &Resolved<'_>,
		live: &Extra,
		base: impl FnOnce() -> &'b Timeline,
		emitter: &crate::scene::particles::ParticleEmitter,
		anchor: &TrailAnchor,
		size_channel: Option<&Channel>,
		key: Option<Vec<u32>>,
		version: u64,
	) -> &'a Timeline {
		self.advance_arc(r, live, base, emitter, anchor, size_channel, key, version).as_ref()
	}

	/// Like [`ViewScan::advance_ref`], returning a cloned `Arc<Timeline>`.
	#[allow(clippy::too_many_arguments)]
	pub(super) fn advance<'b>(
		&mut self,
		r: &Resolved<'_>,
		live: &Extra,
		base: impl FnOnce() -> &'b Timeline,
		emitter: &crate::scene::particles::ParticleEmitter,
		anchor: &TrailAnchor,
		size_channel: Option<&Channel>,
		key: Option<Vec<u32>>,
		version: u64,
	) -> Arc<Timeline> {
		self.advance_arc(r, live, base, emitter, anchor, size_channel, key, version).clone()
	}

	#[allow(clippy::too_many_arguments)]
	fn advance_arc<'a, 'b>(
		&'a mut self,
		r: &Resolved<'_>,
		live: &Extra,
		base: impl FnOnce() -> &'b Timeline,
		emitter: &crate::scene::particles::ParticleEmitter,
		anchor: &TrailAnchor,
		size_channel: Option<&Channel>,
		key: Option<Vec<u32>>,
		version: u64,
	) -> &'a Arc<Timeline> {
		let viewer = &r.playback.viewer;
		let prepared_viewer = &live.prepared_viewer;
		let scan = self;
		// from where its frames are to be scanned again
		let mut from = scan.frames;
		if let TrailAnchor::Dynamic { track, inv, cframe } = *anchor
			&& r.fast
		{
			let size_idx = size_channel.and_then(|channel| r.channel_by_key.get(&(channel.referent, channel.property)).copied());
			let size_dirty = size_idx.is_some_and(|idx| live.channels.contains(&idx));
			let (reach_a, reach_b, reach_c) = scan.cached_reach.filter(|_| key.is_none()).map_or_else(|| reach_terms(emitter), |(reach, _, _)| reach);
			let base_key: [u32; 14] = [
				track as u32,
				size_idx.map_or(u32::MAX, |idx| idx as u32),
				reach_a.to_bits(),
				reach_b.to_bits(),
				reach_c.to_bits(),
				emitter.size.x.to_bits(),
				emitter.size.y.to_bits(),
				emitter.size.z.to_bits(),
				emitter.shape_partial.to_bits(),
				u32::from(emitter.attachment),
				emitter.shape,
				emitter.emission_direction,
				emitter.shape_style,
				u32::from(size_channel.is_some()),
			];
			let cur_local = Vec3::from((inv * cframe).translation);
			let cur_cf_scale = mat3a_frob(inv.matrix3) * Vec3::from(cframe.translation).length() + Vec3::from(inv.translation).length();
			let static_radius = emitter.size.length() * 0.5 + emitter.spawn_spill(emitter.size) + reach_a + reach_b + reach_c;
			let effective_from = match live.track_from.get(&track) {
				Some(&moved) => scan.frames.min(r.grid.partition_point(|&frame| frame <= moved)),
				None => scan.frames,
			};
			let mut reused = false;
			if let Some(dyn_state) = scan.dynamic.as_mut()
				&& !size_dirty
				&& dyn_state.base_key == base_key
			{
				let local_diff = (cur_local - dyn_state.ref_local).length();
				let fp_slack = 5e-6 * (1.0 + dyn_state.max_p_mat_norm * (cur_cf_scale + dyn_state.max_cf_scale) + dyn_state.max_p_trans_norm);
				let delta_bound = dyn_state.max_p_mat_norm * (local_diff + dyn_state.max_local_drift) + fp_slack;
				if delta_bound.is_finite() && delta_bound < DYNAMIC_BORDER_BAND {
					let mut all_borders_hold = true;
					for &(j, v_idx, was_seen) in &dyn_state.border_frames {
						if j >= effective_from {
							continue;
						}
						let frame = r.grid[j];
						let center = Vec3::from(((r.tracks[track].pose(frame) * inv) * cframe).translation);
						let radius = match size_channel {
							Some(channel) => {
								let size = channel.at_vec3(frame).unwrap_or(emitter.size);
								size.length() * 0.5 + emitter.spawn_spill(size) + reach_a + reach_b + reach_c
							}
							None => static_radius,
						};
						let now_seen = match prepared_viewer.get(v_idx) {
							Some(pv) => pv.sees(center, radius),
							None => viewer[v_idx].sees(center, radius),
						};
						if now_seen != was_seen {
							all_borders_hold = false;
							break;
						}
					}
					if all_borders_hold {
						from = effective_from;
						if from < scan.frames {
							dyn_state.border_frames.retain(|&(j, _, _)| j < from);
						}
						if from < r.grid.len() {
							dyn_state.max_local_drift = dyn_state.max_local_drift.max(local_diff);
							dyn_state.max_cf_scale = dyn_state.max_cf_scale.max(cur_cf_scale);
						}
						reused = true;
					}
				}
			}
			if !reused {
				from = 0;
				scan.cached_reach = Some(((reach_a, reach_b, reach_c), Vec3::ZERO, static_radius));
				scan.dynamic = Some(DynamicViewState {
					base_key,
					ref_local: cur_local,
					max_local_drift: 0.0,
					max_cf_scale: cur_cf_scale,
					max_p_mat_norm: 0.0,
					max_p_trans_norm: 0.0,
					border_frames: Vec::new(),
				});
			}
		} else {
			scan.dynamic = None;
			if key.as_ref().is_some_and(|key| *key != scan.key) {
				from = 0;
				scan.cached_reach = None;
			} else if let TrailAnchor::Tracked { track: index, .. } | TrailAnchor::Dynamic { track: index, .. } = *anchor
				&& let Some(&moved) = live.track_from.get(&index)
			{
				from = from.min(r.grid.partition_point(|&frame| frame <= moved));
			}
		}
		if from < scan.frames {
			scan.view.retain(|&(_, _, start)| start < from);
			scan.frames = from;
			scan.viewer = 0;
			if from > 0 {
				let frame = r.grid[from - 1];
				while scan.viewer + 1 < viewer.len() && viewer[scan.viewer + 1].at <= frame + 1e-4 {
					scan.viewer += 1;
				}
			}
			scan.last_viewer = usize::MAX;
			scan.masked = None;
		}
		if let Some(key) = key {
			scan.key = key;
		}
		let ((reach_a, reach_b, reach_c), static_center, static_radius) = *scan.cached_reach.get_or_insert_with(|| {
			let reach = reach_terms(emitter);
			let center = match anchor {
				TrailAnchor::Static { cframe } => Vec3::from(cframe.translation),
				_ => Vec3::ZERO,
			};
			let radius = emitter.size.length() * 0.5 + emitter.spawn_spill(emitter.size) + reach.0 + reach.1 + reach.2;
			(reach, center, radius)
		});
		let static_emitter = matches!(anchor, TrailAnchor::Static { .. }) && size_channel.is_none();
		let mut track_cursor = if scan.frames < r.grid.len() {
			match *anchor {
				TrailAnchor::Tracked { track, .. } | TrailAnchor::Dynamic { track, .. } => {
					let first_frame = r.grid[scan.frames];
					r.tracks[track].keys.partition_point(|k| k.0 < first_frame)
				}
				TrailAnchor::Static { .. } => 0,
			}
		} else {
			0
		};
		let view_before = scan.view.len();
		for index in scan.frames..r.grid.len() {
			let frame = r.grid[index];
			while scan.viewer + 1 < viewer.len() && viewer[scan.viewer + 1].at <= frame + 1e-4 {
				scan.viewer += 1;
			}
			let seen = if static_emitter {
				if scan.viewer != scan.last_viewer {
					scan.last_viewer = scan.viewer;
					let visible = match prepared_viewer.get(scan.viewer) {
						Some(prepared) => prepared.sees(static_center, static_radius),
						None => viewer[scan.viewer].sees(static_center, static_radius),
					};
					scan.last_seen = if visible { 1.0 } else { 0.0 };
				}
				scan.last_seen
			} else if let TrailAnchor::Dynamic { track, inv, cframe } = *anchor
				&& let Some(dyn_state) = scan.dynamic.as_mut()
			{
				let p = r.tracks[track].pose_cursor(frame, &mut track_cursor);
				dyn_state.max_p_mat_norm = dyn_state.max_p_mat_norm.max(mat3a_frob(p.matrix3));
				dyn_state.max_p_trans_norm = dyn_state.max_p_trans_norm.max(Vec3::from(p.translation).length());
				let center = Vec3::from(((p * inv) * cframe).translation);
				let radius = match size_channel {
					Some(channel) => {
						let size = channel.at_vec3(frame).unwrap_or(emitter.size);
						size.length() * 0.5 + emitter.spawn_spill(size) + reach_a + reach_b + reach_c
					}
					None => static_radius,
				};
				let (visible, margin) = match prepared_viewer.get(scan.viewer) {
					Some(prepared) => prepared.sees_with_margin(center, radius),
					None => PreparedViewer::of(&viewer[scan.viewer]).sees_with_margin(center, radius),
				};
				if margin <= DYNAMIC_BORDER_BAND {
					dyn_state.border_frames.push((index, scan.viewer, visible));
				}
				if visible { 1.0 } else { 0.0 }
			} else {
				let center = match anchor {
					TrailAnchor::Static { .. } => static_center,
					moving => Vec3::from(moving.sample_cursor(&r.tracks, frame, &mut track_cursor).translation),
				};
				let size = size_channel.and_then(|channel| channel.at_vec3(frame)).unwrap_or(emitter.size);
				let radius = size.length() * 0.5 + emitter.spawn_spill(size) + reach_a + reach_b + reach_c;
				let visible = match prepared_viewer.get(scan.viewer) {
					Some(prepared) => prepared.sees(center, radius),
					None => viewer[scan.viewer].sees(center, radius),
				};
				if visible { 1.0 } else { 0.0 }
			};
			let from = if index == 0 { f32::NEG_INFINITY } else { r.grid[index - 1] };
			if scan.view.last().is_none_or(|&(_, last, _)| last != seen) {
				scan.view.push((from, seen, index));
			}
		}
		scan.frames = r.grid.len();
		if let Some((_, at_version, at_len)) = &scan.masked
			&& *at_version == version
			&& *at_len == scan.view.len()
			&& view_before == scan.view.len()
		{
			return &scan.masked.as_ref().expect("checked above").0;
		}
		let base = base();
		// the view went on: its new turns taken onto the timeline masked last, when they come after every time it holds
		let start = -r.playback.prewarm;
		if r.fast
			&& let Some((masked, at_version, at_len)) = &mut scan.masked
			&& *at_version == version
			&& *at_len > 0
		{
			let turns: Vec<(f32, f32)> = scan.view[*at_len..].iter().map(|&(from, seen, _)| (from, seen)).collect();
			if masked.masked_extends(base, &turns, start) {
				Arc::make_mut(masked).extend_masked(base, &turns);
				*at_len = scan.view.len();
				return &scan.masked.as_ref().expect("checked above").0;
			}
		}
		let view: Vec<(f32, f32)> = scan.view.iter().map(|&(from, seen, _)| (from, seen)).collect();
		let masked_timeline = Arc::new(
			Timeline {
				enabled: base.enabled.clone(),
				time_scale: masked(&base.time_scale, &view),
				spawn_scale: masked(&base.spawn_scale, &view),
				emits: base.emits.clone(),
				clears: base.clears.clone(),
				time_curve: Default::default(),
				spawn_curve: Default::default(),
			}
			.with_curves(-r.playback.prewarm),
		);
		scan.masked = Some((masked_timeline, version, scan.view.len()));
		&scan.masked.as_ref().expect("populated above").0
	}
}
