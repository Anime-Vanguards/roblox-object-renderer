//! What r-interface draws of Roblox's own GUI over a clip of play (scene::chrome), run by run: the states the frames being resolved
//! miss and those of the frames to come, in the fewest runs (notes/render.md "Roblox's own GUI"). render::guis has r-interface draw
//! them and keeps what they drew.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use parking_lot::Mutex;

use super::gui_files::GuiImage;
use super::guis::{GuiKey, Members};
use super::r_interface;
use crate::scene::chrome::{Stretch, Timing, runs};
use crate::scene::guis::{Gui, GuiKind};

/// The frames one run of Roblox's own GUI draws at most ([`jobs`]), and their pixels together: what it writes for
/// r-object to read (a PNG a frame) and what a clip then holds of its frames to come (43 images of 1280 x 720 with a flash: 6 MB).
const RUN_FRAMES: u32 = 120;
const RUN_PIXELS: u64 = 128 << 20;
/// How many of a clip's frames to come are looked through for what a run draws ahead.
const LOOK_AHEAD: usize = 240;
/// What one clip adds to the disk cache for Roblox's own GUI: a flash is 38 images of the whole view (6 MB at 1280 x 720,
/// 18 MB on a phone's 2532 x 1170), and a minute of hits would be thousands; drawn again they cost 3-5 ms each.
const CLIP_BYTES: u64 = 64 << 20;

/// What a clip's GUI stage keeps between its batches of frames: Roblox's own GUI over frames to come, drawn by the run that
/// drew what the last batch missed, and the room the clip has left for it in the disk cache.
pub(crate) struct ClipGuis<'t> {
	/// Each frame's moment, and the frames resolved, the batch being resolved with them.
	times: &'t [f32],
	resolved: usize,
	/// How many frames to come are looked through, and the frames looked through so far.
	reach: usize,
	looked: usize,
	pub(super) ahead: HashMap<GuiKey, Arc<GuiImage>>,
	pub(super) room: Room,
}

/// The room a clip has left in the disk cache for Roblox's own GUI ([`CLIP_BYTES`]).
pub(super) struct Room(Mutex<u64>);

impl Room {
	/// Takes `bytes` of it, if there are as many left.
	pub fn take(&self, bytes: u64) -> bool {
		let mut left = self.0.lock();
		let after = left.checked_sub(bytes);
		*left = after.unwrap_or(*left);
		after.is_some()
	}
}

impl<'t> ClipGuis<'t> {
	pub fn new(times: &'t [f32]) -> Self {
		Self { times, resolved: 0, reach: LOOK_AHEAD, looked: 0, ahead: HashMap::new(), room: Room(Mutex::new(CLIP_BYTES)) }
	}

	/// The frames before `frame` are resolved, or about to be.
	pub fn resolving(&mut self, frame: usize) {
		self.resolved = frame;
	}

	/// The moments of the frames to come to look through, a frame having missed its GUI: fewer each time one misses that
	/// was looked through (the recording's later state was not what the frames before it said: a character or a stat came).
	pub(super) fn look(&mut self) -> &'t [f32] {
		if self.resolved <= self.looked {
			self.reach /= 4;
		}
		let times = self.times.get(self.resolved..).unwrap_or_default();
		let times = &times[..times.len().min(self.reach)];
		self.looked = self.resolved + times.len();
		times
	}
}

/// A state of Roblox's own GUI to draw: for a frame being resolved (`wanted`), or one to come.
pub(super) struct ChromeState<'a> {
	pub key: GuiKey,
	pub gui: &'a Gui,
	pub wanted: bool,
	/// The recorded frames that show it, first and last, when it is a frame's of a recording.
	frames: Option<(i64, i64)>,
}

/// One r-interface run of Roblox's own GUI: its states, each with the frame of the run that shows it, and the run's fixture and
/// frames (`None`: the state's own).
pub(super) struct ChromeJob<'a> {
	pub states: Vec<(ChromeState<'a>, u32)>,
	pub run: Option<(String, u32)>,
}

/// The fewest runs that draw `states` (in the frames' order) with an r-interface of `timing`: a state to come only with others.
pub(super) fn jobs<'a>(mut states: Vec<ChromeState<'a>>, timing: Timing) -> Vec<ChromeJob<'a>> {
	let mut jobs = Vec::new();
	let Some(first) = states.first().map(|state| state.key) else {
		return jobs;
	};
	let view = |key: GuiKey| key.with_content(0);
	let in_runs = r_interface::draws_runs(first.canvas(), first.scale());
	let runnable = |state: &ChromeState| in_runs && state.frames.is_some() && view(state.key) == view(first);
	let alone = |state: ChromeState<'a>| ChromeJob { states: vec![(state, 0)], run: None };
	let (mut together, apart): (Vec<_>, Vec<_>) = states.drain(..).partition(runnable);
	jobs.extend(apart.into_iter().filter(|state| state.wanted).map(alone));
	together.sort_by_key(|state| state.frames);
	let (width, height) = r_interface::image_size(first.canvas(), first.scale(), [0, 0]);
	let most = (RUN_PIXELS / (width as u64 * height as u64).max(1)).clamp(1, RUN_FRAMES as u64) as u32;
	let stretches: Vec<Stretch> = together
		.iter()
		.filter_map(|state| match (&state.gui.kind, state.frames) {
			(GuiKind::Chrome(chrome), Some((first, last))) => Some(Stretch { first, last, chrome }),
			_ => None,
		})
		.collect();
	let runs = runs(&stretches, most, timing);
	let mut together: Vec<Option<ChromeState>> = together.into_iter().map(Some).collect();
	for run in runs {
		let mut states: Vec<(ChromeState, u32)> = run.drawn.iter().filter_map(|&(index, frame)| Some((together.get_mut(index)?.take()?, frame))).collect();
		match states.len() {
			0 => {}
			1 => jobs.extend(states.pop().filter(|(state, _)| state.wanted).map(|(state, _)| alone(state))),
			_ => jobs.push(ChromeJob { states, run: Some((run.fixture, run.frames)) }),
		}
	}
	jobs
}

/// The states of Roblox's own GUI a clip's frames to come (at `times`) show, as the last of `frames` tells them
/// ([`crate::scene::chrome::Chrome::later`]), each frame's in order.
pub(super) fn ahead(frames: &[Members], times: &[f32]) -> Vec<(GuiKey, Gui)> {
	let latest = frames.iter().rev().flatten().find_map(|&(key, gui, ..)| match &gui.kind {
		GuiKind::Chrome(chrome) => Some((key, chrome)),
		_ => None,
	});
	let Some((key, chrome)) = latest else {
		return Vec::new();
	};
	times
		.iter()
		.map_while(|&time| chrome.later(time))
		.map(|chrome| {
			let gui = crate::scene::guis::chrome(chrome);
			(key.with_content(gui.base_content_hash), gui)
		})
		.collect()
}

/// `missing` states of Roblox's own GUI in the frames' order, and those to come that `have` none of.
pub(super) fn states<'a>(frames: &[Members<'a>], ahead: &'a [(GuiKey, Gui)], missing: &HashSet<GuiKey>, have: impl Fn(&GuiKey) -> bool) -> Vec<ChromeState<'a>> {
	let now = frames.iter().flatten().map(|&(key, gui, ..)| (key, gui, missing.contains(&key)));
	let later = ahead.iter().map(|(key, gui)| (*key, gui, false));
	let mut states: Vec<ChromeState> = Vec::new();
	let mut found: HashMap<GuiKey, Option<usize>> = HashMap::new();
	let mut before = None;
	for (key, gui, wanted) in now.chain(later) {
		let GuiKind::Chrome(chrome) = &gui.kind else { continue };
		let frame = chrome.frame();
		match found.get(&key) {
			Some(&index) => {
				// (the frames right after its first show it too)
				if let Some(state) = index.and_then(|index| states.get_mut(index)).filter(|_| before == Some(key))
					&& let (Some((_, last)), Some(frame)) = (&mut state.frames, frame)
				{
					*last = (*last).max(frame);
				}
			}
			None => {
				let index = if wanted || (!missing.contains(&key) && !have(&key)) {
					states.push(ChromeState { key, gui, wanted, frames: frame.map(|frame| (frame, frame)) });
					Some(states.len() - 1)
				} else {
					None
				};
				found.insert(key, index);
			}
		}
		before = Some(key);
	}
	states
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::render::guis::GuiSnaps;
	use crate::scene::chrome::tests::{frames, recording};

	/// A clip's frames with their keys in a view of `width` x 720 (at `scale` device pixels a GUI pixel).
	fn clip(width: f32, scale: f32, hit: f32) -> Vec<(GuiKey, Gui)> {
		let (mut document, playback) = recording(100.0, serde_json::json!([{"at": hit, "set": {"Health": 60}, "target": "Scene.Me.Humanoid"}]));
		frames(&mut document, &playback, 90)
			.into_iter()
			.map(|chrome| {
				let gui = crate::scene::guis::chrome(chrome);
				(GuiKey::within(gui.base_content_hash, [width / scale, 720.0 / scale], scale, true, 4088.0), gui)
			})
			.collect()
	}

	fn members<'a>(clip: &'a [(GuiKey, Gui)], snaps: &'a GuiSnaps) -> Vec<Members<'a>> {
		clip.iter().map(|(key, gui)| vec![(*key, gui, &gui.content, snaps)]).collect()
	}

	/// The jobs of a clip whose first `resolving` frames are resolved, with none of its images drawn yet but those `have`.
	fn planned(clip: &[(GuiKey, Gui)], resolving: usize, have: impl Fn(&GuiKey) -> bool) -> Vec<(usize, usize, Option<u32>)> {
		let snaps: GuiSnaps = Arc::from([]);
		let batch = members(&clip[..resolving], &snaps);
		let times: Vec<f32> = (resolving..clip.len()).map(|frame| frame as f32 / 60.0).collect();
		let to_come = ahead(&batch, &times);
		// (what the frames to come show is told by the frames there are)
		assert!(to_come.iter().zip(&clip[resolving..]).all(|((told, _), (key, _))| told == key));
		let missing: HashSet<GuiKey> = clip[..resolving].iter().map(|(key, _)| *key).filter(|key| !have(key)).collect();
		let jobs = jobs(states(&batch, &to_come, &missing, have), Timing::default());
		jobs.iter().map(|job| (job.states.len(), job.states.iter().filter(|(state, _)| state.wanted).count(), job.run.as_ref().map(|(_, frames)| *frames))).collect()
	}

	#[test]
	fn a_clips_states_are_drawn_in_one_run_with_the_first_it_misses() {
		// full health for 31 frames (the hit's own frame shows as the one before: neither the session's first flash nor the bar
		// draws there yet), the flash without the bar, then with it (34 of its 37 frames differ), then settled: 36 states, drawn
		// from the frame before the hit's (the run makes the hit in the hit's own frame, which an r-interface flashes)
		let hits = clip(1280.0, 1.0, 0.5);
		assert_eq!(planned(&hits, 4, |_| false), [(36, 1, Some(39))]);
		assert_eq!(planned(&hits, 40, |_| false), [(36, 8, Some(39))]);
		// the clip's later states are drawn already, or those before: what is left
		assert_eq!(planned(&hits, 4, |key| *key != hits[0].0), [(1, 1, None)]);
		let first = hits[0].0;
		assert_eq!(planned(&hits, 31, |key| *key == first), [(35, 0, Some(37))]);
		// a phone's frames are bigger: fewer in a run
		let phone = clip(2532.0, 3.0, 0.5);
		assert_eq!(planned(&phone, 4, |_| false), [(36, 1, Some(39))]);
		let huge = clip(4080.0, 3.0, 0.5);
		assert_eq!(planned(&huge, 4, |_| false), [(36, 1, Some(39))]);
	}

	#[test]
	fn a_view_of_odd_size_is_drawn_state_by_state() {
		let odd = clip(1365.0, 1.5, 0.5);
		assert_eq!(planned(&odd, 34, |_| false), vec![(1, 1, None); 4]);
	}

	#[test]
	fn a_clip_looks_less_far_ahead_when_it_was_told_wrong() {
		let times: Vec<f32> = (0..1000).map(|frame| frame as f32 / 60.0).collect();
		let mut clip = ClipGuis::new(&times);
		clip.resolving(4);
		assert_eq!(clip.look().len(), LOOK_AHEAD);
		// a frame past those looked through
		clip.resolving(4 + LOOK_AHEAD + 4);
		assert_eq!(clip.look().len(), LOOK_AHEAD);
		// frames among them
		for (frame, reach) in [(300, 60), (304, 15), (308, 3)] {
			clip.resolving(frame);
			assert_eq!(clip.look().len(), reach);
		}
		clip.resolving(310);
		assert!(clip.look().is_empty());
		clip.resolving(1000);
		assert!(clip.look().is_empty());
	}

	#[test]
	fn a_clip_puts_so_much_in_the_disk_cache() {
		let room = ClipGuis::new(&[]).room;
		assert!(room.take(CLIP_BYTES - 10) && !room.take(11) && room.take(10) && !room.take(1));
	}
}
