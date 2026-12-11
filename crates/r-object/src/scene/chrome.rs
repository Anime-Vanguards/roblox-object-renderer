//! Roblox's own GUI over a recording of play: the top bar's menu button and Unibar, the player list, the health bar and
//! the flash of a hit, as a Roblox client running its core scripts draws them over the game's GUI (notes/render.md
//! "Roblox's own GUI"). r-interface draws them (a play-mode run of a fixture that puts the recording's state in its engine:
//! render::r_interface::render_chrome); this module reads that state from a client's recording ([`read`]) and writes the fixture
//! ([`Chrome::drawn_by`]).
//!
//! What a client's recording holds for it (r-engine since R1; an older recording holds none of it, and the defaults are
//! drawn: everything on, full health, chat on): the switches a game turned in a root `~StarterGui`'s Bool properties
//! (`Chat`, `PlayerList`, `Health`, `TopbarEnabled`) and `set`s of them; the local player (the first Player of the root
//! `~Players`), its DisplayName (`set` at its first frame) and its `leaderstats`; its Character's Humanoid's Health
//! (`Health_XML` at the first frame, then `set`s of `Health` and `MaxHealth`, one value a frame).
//!
//! What moves (the Unibar after chat turns, the player list sliding in, the flash of a hit) depends on the frames before
//! the one drawn. A flash follows a client's rules over the whole recording ([`Flash`], [`Track`]) and is put in the engine
//! as it stands; the switches' turns are replayed from [`WINDOW`] frames before the moment: the run's last frame is the
//! moment. A clip's states are drawn as frames of one run where it shows each as its own fixture does ([`runs`]), for what
//! the r-interface at hand does with it ([`Timing`]).

use std::sync::Arc;

use rbx_dom_weak::{
	Instance,
	types::{Ref, Variant},
};

use super::{load::Document, playback::Resolved, props};

/// The frames of history a drawn frame's GUI replays, 60 a second: more than anything of it moves for (the Unibar 23
/// frames after chat turns on, the player list 10; a flash in its first frames and the one it started again from, 43).
pub const WINDOW: u32 = 60;

/// The Heartbeats of the run `--time 1` draws after ([`Chrome::drawn_by`]).
const HEARTBEATS: u32 = WINDOW;

/// A switch's turn this many frames old or more moves nothing any more: folded into the state the fixture starts from (a
/// client's Unibar stands still from the 23rd frame after chat turns on, the list's slide ends in the 10th).
const TURN_SETTLED: u32 = 24;

/// A flash this many frames after the one it counts from is over ([`Flash::transparency`]).
const FLASH_SETTLED: i64 = 38;

/// The frames a flash comes up in; those from the one it counts from to the one its fade starts in, and so for a hit that
/// holds one at its fullest; the frames it fades over.
const FLASH_RISE: i64 = 6;
const FLASH_FADE: i64 = 8;
const FLASH_HELD: i64 = 1;
const FLASH_LENGTH: i64 = 30;
/// The frames from the one the session's first flash counts from in which it draws nothing: a client's overlay draws its
/// image from the second frame it shows on (`IsLoaded` false in the first), and its first flash comes up in the first.
const FLASH_LOADING: i64 = 1;
/// The frames the health bar is not drawn in the first time it shows (Health below MaxHealth, the switch on): its images load
/// (13 sessions of 0.747 clients' presented frames, R15). Once drawn it shows in its frame, after Health is turned off and on too.
const BAR_LOADING: i64 = 2;

/// r-interface's frame: the fixture's changes are a frame apart, as a client's at 60 frames a second.
const FRAME: f32 = 1.0 / 60.0;

/// How much later than a frame's time an event is still that frame's: a quarter of a frame, so that neither rounding nor
/// the difference of two f32 times moves an event to another frame.
const SLACK: f32 = 0.25 * FRAME;

/// Raised when the fixtures draw a state ([`Chrome::picture`]) another way, so that pictures kept on disk are drawn again.
const DRAWN: u32 = 1;

/// The kind of device the client ran on: a touch screen shows no player list, a gamepad no menu button or Unibar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Device {
	Desktop,
	Touch,
	Gamepad,
}

impl Device {
	/// r-interface's and r-engine's `--device` name.
	pub fn name(self) -> &'static str {
		match self {
			Device::Desktop => "desktop",
			Device::Touch => "touch",
			Device::Gamepad => "gamepad",
		}
	}
}

/// A core GUI switch a game turns: StarterGui:SetCoreGuiEnabled's Chat, PlayerList and Health, and SetCore's
/// TopbarEnabled (the others change nothing a client draws over the game).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Switch {
	Chat,
	PlayerList,
	Health,
	TopbarEnabled,
}

impl Switch {
	pub const ALL: [Switch; 4] = [Switch::Chat, Switch::PlayerList, Switch::Health, Switch::TopbarEnabled];

	/// Its place in [`Switch::ALL`].
	fn place(self) -> usize {
		Switch::ALL.iter().position(|&each| each == self).unwrap_or(0)
	}

	/// Its Bool property on a recording's `~StarterGui`.
	pub fn property(self) -> &'static str {
		match self {
			Switch::Chat => "Chat",
			Switch::PlayerList => "PlayerList",
			Switch::Health => "Health",
			Switch::TopbarEnabled => "TopbarEnabled",
		}
	}

	/// The Luau that turns it.
	fn call(self, on: bool) -> String {
		match self {
			Switch::TopbarEnabled => format!("StarterGui:SetCore(\"TopbarEnabled\", {on})"),
			_ => format!("StarterGui:SetCoreGuiEnabled(Enum.CoreGuiType.{}, {on})", self.property()),
		}
	}
}

/// A stat the player list shows: its class as r-interface reads it (an IntConstrainedValue as an IntValue, a
/// DoubleConstrainedValue as a NumberValue: a client's list writes them alike), its name and its value.
#[derive(Clone, Debug, PartialEq)]
pub struct Stat {
	pub class: &'static str,
	pub name: String,
	pub value: StatValue,
}

#[derive(Clone, Debug, PartialEq)]
pub enum StatValue {
	Number(f64),
	Text(String),
	Flag(bool),
}

/// The flash of a hit: the frame it counts from and what it comes up from.
///
/// A drop of [`HURT_DROP`] of MaxHealth or more that a client's health bar sees flashes: from the next frame on, its first
/// step a frame after the one it counts from, the drop's own. The session's first flash counts from a frame sooner: the
/// overlay's animation (an Otter ease) starts its clock anew when its goal changes, and its very first goal changes none, so
/// that first step is a frame's (R15, 0.747 clients: a hit, a character coming with less health, a drop found as Health is
/// turned on; never a later one, a new character's first hit included). That flash draws nothing in its first frame
/// ([`FLASH_LOADING`]). With Health off (SetCoreGuiEnabled) it sees none; when Health is turned on it compares the health it
/// last followed with the one it finds, and that flash is a frame later. While a flash comes up a further hit changes
/// nothing; at its fullest a hit holds it there; in its fade a hit starts it again from where it is (r-interface
/// notes/interaction.md "bursts of hits": 63 trains of hits in clients, frame by frame).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flash {
	/// Frames from the one it counts from to the moment (negative: that one is to come).
	pub before: i64,
	/// The ImageTransparency it comes up from: 1 (nothing shows), what an earlier one's fade had reached, 0: held.
	pub from: f64,
}

/// A flash as it shows: two of the same draw the same picture to the byte (the same ImageTransparency reached another way may
/// be a bit of it off, and a level of a pixel).
#[derive(Clone, Copy, Debug, PartialEq)]
enum FlashShown {
	None,
	/// So many frames into coming up, from this ImageTransparency.
	Rising(i64, f64),
	Fullest,
	/// So many frames into its fade, of one that was held or not.
	Fading(i64, bool),
}

impl FlashShown {
	/// A flash `frames` frames after the one it counts from, coming up from `from`; with `holds`, one that comes up from its
	/// fullest (0) stays there a frame and fades (r-interface's chrome.rs `hurt_transparency` since 9817fc4; before, it came up from
	/// there as from anywhere).
	fn of(frames: i64, from: f64, holds: bool) -> Self {
		let (frames, held) = (frames.max(0), holds && from <= 0.0);
		let faded = frames - if held { FLASH_HELD } else { FLASH_FADE };
		if !held && frames < FLASH_RISE {
			if frames == 0 && from >= 1.0 { FlashShown::None } else { FlashShown::Rising(frames, from) }
		} else if faded <= 0 {
			FlashShown::Fullest
		} else if faded < FLASH_LENGTH {
			FlashShown::Fading(faded, held)
		} else {
			FlashShown::None
		}
	}

	/// Its ImageTransparency, as r-interface works it out.
	fn transparency(self) -> f64 {
		match self {
			FlashShown::None => 1.0,
			FlashShown::Rising(frames, from) => from * (1.0 - frames as f64 * (1.0 / 60.0) / 0.1),
			FlashShown::Fullest => 0.0,
			FlashShown::Fading(frames, false) => ((frames + FLASH_FADE) as f64 * (1.0 / 60.0) - 2.0 / 15.0) / 0.5,
			FlashShown::Fading(frames, true) => ((frames + FLASH_HELD) as f64 * (1.0 / 60.0) - 1.0 / 60.0) / 0.5,
		}
	}
}

impl Flash {
	/// It as a client shows it.
	fn shown(self) -> FlashShown {
		FlashShown::of(self.before, self.from, true)
	}
}

/// The local character's Humanoid at the moment, and the flashes of its hits that may show, oldest first (the last one
/// shows).
#[derive(Clone, Debug, PartialEq)]
pub struct Humanoid {
	/// Its Health as the bar draws it: MaxHealth while the bar's images load ([`BAR_LOADING`]).
	pub health: f64,
	pub max: f64,
	pub flashes: Vec<Flash>,
}

/// The least drop of Health, a share of MaxHealth, that flashes ([`super::chrome`]: r-interface's, measured in clients).
const HURT_DROP: f64 = 0.05;

/// Whether a drop of Health from `before` flashes.
fn hurts(before: f64, health: f64, max: f64) -> bool {
	before - health >= HURT_DROP * max - 1e-9 && before > health
}

/// Roblox's own GUI at a moment of a recording of play: what r-interface is given to draw it.
#[derive(Clone, Debug, PartialEq)]
pub struct Chrome {
	pub device: Device,
	/// The local player's DisplayName (its Name when the recording has none; "Player", a client's default, without a
	/// local player).
	pub name: String,
	/// Its leaderstats as they are at the moment, in their order.
	pub stats: Vec<Stat>,
	/// The switches [`WINDOW`] frames before the moment ([`Switch::ALL`]'s order).
	pub switches: [bool; 4],
	/// Each switch turned since: (frames before the moment, the switch, on), oldest first.
	pub turns: Vec<(u32, Switch, bool)>,
	/// The local character's Humanoid, when it has a character with one.
	pub humanoid: Option<Humanoid>,
	/// Where in its recording it was read.
	origin: Origin,
}

impl Chrome {
	/// Whether `switch` is on at the moment.
	pub fn on(&self, switch: Switch) -> bool {
		self.on_before(switch, 0)
	}

	/// Whether `switch` was on `frames` frames before the moment.
	fn on_before(&self, switch: Switch, frames: u32) -> bool {
		self.turns.iter().rev().find(|(before, each, _)| *each == switch && *before >= frames).map_or(self.switches[switch.place()], |&(_, _, on)| on)
	}

	/// Where the top bar's band right of Roblox's buttons starts at the moment (GuiService.TopbarInset's left edge, where
	/// a TopbarSafeInsets ScreenGui is laid out): where the Unibar's right edge was a frame before, 164, 120 with chat off and
	/// between them while it moves (19 calls, alone and in trains, frame by frame in two 0.747 clients); 0 on a gamepad, which
	/// shows no buttons.
	pub fn band_start(&self) -> f32 {
		match self.device {
			Device::Gamepad => 0.0,
			_ => self.unibar(1).edge() as f32,
		}
	}

	/// The Unibar `frames` frames before the moment.
	fn unibar(&self, frames: u32) -> Unibar {
		let mut unibar = Unibar::settled(self.switches[Switch::Chat.place()]);
		for &(before, switch, on) in &self.turns {
			if switch == Switch::Chat && before >= frames {
				unibar.turn(on, -(before as i64));
			}
		}
		unibar.at(-(frames as i64))
	}

	/// What a client shows at the moment.
	fn shown(&self) -> Shown {
		let turned = |switch: Switch| (self.on(switch), self.turns.iter().rev().find(|(_, each, _)| *each == switch).map(|&(before, ..)| before));
		// (a call of Health's shows a frame later)
		let humanoid = self.humanoid.as_ref().filter(|_| self.on_before(Switch::Health, 1));
		Shown {
			unibar: match self.device {
				Device::Gamepad => UnibarShown::None,
				_ => self.unibar(0).shown(),
			},
			list: list_shown(self.device, turned(Switch::PlayerList), turned(Switch::TopbarEnabled)),
			health: humanoid.map(|humanoid| (humanoid.health, humanoid.max)),
			flash: humanoid.and_then(|humanoid| humanoid.flashes.last()).map_or(FlashShown::None, |flash| flash.shown()),
			stats: self.stats.iter().map(|stat| stat.value.clone()).collect(),
		}
	}

	/// Its picture told by what a client shows ([`Shown`]): its cache key, whichever r-interface draws it however.
	pub fn picture(&self) -> String {
		let Shown { unibar, list, health, flash, stats: _ } = self.shown();
		// (the name and the stats are the list's alone)
		let list = list.map(|list| {
			let stats: Vec<String> = self.stats.iter().map(|stat| format!("{} {} {}", stat.class, luau_string(&stat.name), stat.value.luau())).collect();
			format!("{list:?} {} {stats:?}", luau_string(&self.name))
		});
		format!("Roblox's own GUI {DRAWN}: {} {unibar:?} {list:?} {health:?} {flash:?}", self.device.name())
	}

	/// The fixture an r-interface of `timing` runs to draw it: a play-mode client whose engine is put in the state it starts from at
	/// its mount (frame 0: drawn as settled), then turns the switches in the frames a client did and is hit where the flash
	/// counts from, so that the frame r-interface draws at `--time 1` is the moment. The device heads it as a comment, so that the
	/// content says all r-interface is given. The DisplayName is written by the fixture: r-interface's engine environment
	/// (`R_INTERFACE_PLAYER_DISPLAY`) is its service's for life, and a run with another is drawn by a process of its own, half a
	/// second each.
	pub fn drawn_by(&self, timing: Timing) -> String {
		Script::of(self, timing).luau(false)
	}

	/// The number of the recorded frame it shows, 60 a second (`None`: between two of them, or not read from a recording).
	pub fn frame(&self) -> Option<i64> {
		let frames = self.origin.0.as_ref()?.0 as f64 * 60.0;
		((frames - frames.round()).abs() < 0.05).then(|| frames.round() as i64)
	}

	/// What it is at a later moment of its recording, should the local player's name, which stats it has and its character
	/// stay as they are here (for drawing a clip's frames ahead of them: one of another is drawn when its frame comes).
	pub fn later(&self, time: f32) -> Option<Chrome> {
		let (_, track) = self.origin.0.as_ref()?;
		let time = frame_at(&track.frames, time);
		let mut stats = self.stats.clone();
		for (stat, changes) in stats.iter_mut().zip(&track.stats) {
			if let Some((_, value)) = changes[..changes.partition_point(|(at, _)| *at <= time + 1e-6)].last() {
				stat.value = value.clone();
			}
		}
		Some(Chrome { device: self.device, name: self.name.clone(), stats, ..at(time, self.humanoid.is_some(), track) })
	}
}

/// What an r-interface build does with a run's calls and hits (render::r_interface::chrome_timing finds it out of the build). What a client
/// shows and a build does not by itself, the fixture makes it show, where it can.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Timing {
	/// It shows chat's switch a frame after a Heartbeat's call, as a client does (r-interface d828959 on).
	pub chat: bool,
	/// And Health's switch, and PlayerList and TopbarEnabled turned on (r-interface 301350c on).
	pub calls: bool,
	/// And the flash of every hit of a run but its first, and that of a drop found when Health is turned on: it follows
	/// Health while it is on (r-interface 301350c on).
	pub hits: bool,
	/// A hit while a flash comes up changes nothing, and one at its fullest holds it there, as in a client (r-interface 9817fc4 on).
	pub bursts: bool,
	/// Chat's calls add up while the Unibar moves, as in a client (r-interface 9817fc4 on).
	pub adds: bool,
}

/// The Unibar's right edge with chat, and what chat's button widens it by, GUI pixels.
const UNIBAR_EDGE: f64 = 164.0;
const CHAT_WIDTH: f64 = 44.0;
/// What its edge still has to go, the frames after a call turning chat off or on (the call's own first;
/// [`UNIBAR_SLOWER`] of it a frame after these), and where it rests: calls in between add up, and the edge is their sum cut
/// down to a whole pixel (r-interface's chrome.rs, fitted there on every width of 164 trains of calls in clients).
const UNIBAR_LEFT: [f64; 13] = [CHAT_WIDTH, 18.836, 15.157, 8.643, 5.879, 3.647, 2.341, 1.51, 0.992, 0.639, 0.357, 0.299, 0.232];
const UNIBAR_SLOWER: f64 = 0.64;
const UNIBAR_REST: f64 = 0.0027;
/// The edges an r-interface before 9817fc4 takes it through after a call, whatever an earlier one did (the call's own frame first; its
/// glyph comes or goes in the next): chat turned off, and on (d828959 on; v0.15.0 has 140 in the second and third).
const OFF_STEPS: [i32; 9] = [164, 138, 135, 128, 125, 123, 122, 121, 120];
const ON_STEPS: [i32; 23] = [120, 145, 148, 155, 158, 160, 161, 162, 163, 163, 163, 163, 163, 163, 163, 163, 163, 163, 163, 163, 163, 163, 164];

/// The Unibar after calls turning chat off and on.
#[derive(Clone, Debug)]
struct Unibar {
	/// Whether chat is on, and the calls it still moves after: the frame each counts from, and on.
	on: bool,
	calls: Vec<(i64, bool)>,
	/// The frame it is looked at in.
	frame: i64,
}

impl Unibar {
	fn settled(on: bool) -> Self {
		Self { on, calls: Vec::new(), frame: 0 }
	}

	/// Chat turned in a Heartbeat of `frame`.
	fn turn(&mut self, on: bool, frame: i64) {
		self.frame = frame;
		if self.left().abs() <= UNIBAR_REST {
			self.calls.clear();
		}
		self.calls.push((frame, on));
		self.on = on;
	}

	fn at(mut self, frame: i64) -> Self {
		self.frame = frame;
		self
	}

	/// How far its edge is from where it settles.
	fn left(&self) -> f64 {
		let after = |age: usize| match UNIBAR_LEFT.get(age) {
			Some(&left) => left,
			None => UNIBAR_LEFT[UNIBAR_LEFT.len() - 1] * UNIBAR_SLOWER.powi((age - UNIBAR_LEFT.len()) as i32 + 1),
		};
		self.calls.iter().map(|&(from, on)| if on { -1.0 } else { 1.0 } * after((self.frame - from).max(0) as usize)).sum()
	}

	/// Its right edge.
	fn edge(&self) -> i32 {
		let (left, settled) = (self.left(), if self.on { UNIBAR_EDGE } else { UNIBAR_EDGE - CHAT_WIDTH });
		if left.abs() <= UNIBAR_REST { settled as i32 } else { (settled + left).floor() as i32 }
	}

	/// Whether chat's glyph shows: each call's comes or goes the frame after.
	fn glyph(&self) -> bool {
		let last = self.calls.iter().rev().find(|&&(from, _)| from < self.frame).map(|&(_, on)| on);
		last.or_else(|| self.calls.first().map(|&(_, on)| !on)).unwrap_or(self.on)
	}

	fn shown(&self) -> UnibarShown {
		UnibarShown::At(self.edge(), self.glyph())
	}
}

/// A write of the fixture's run, in a frame of it.
#[derive(Clone, Debug, PartialEq)]
enum Write {
	/// The Humanoid's Health and MaxHealth, from what they are, with no flash.
	Health { from: (f64, f64), to: (f64, f64) },
	/// A flash: a hit that leaves Health as it is.
	Flash,
	Turn(Switch, bool),
	/// A stat's value (its place in [`Chrome::stats`]).
	Stat(usize, StatValue),
}

type Writes = std::collections::BTreeMap<u32, Vec<Write>>;

impl Write {
	fn luau(&self) -> String {
		match self {
			Write::Health { from, to } => health_writes(*from, *to),
			Write::Flash => "Flash()".into(),
			Write::Turn(switch, on) => switch.call(*on),
			Write::Stat(index, value) => format!("Stats:GetChildren()[{}].Value = {}", index + 1, value.luau()),
		}
	}
}

/// Luau of a hit that leaves Health as it is ([`flash_value`]).
const FLASH_LUAU: &str = "\tlocal function Flash()
		local Health, Max = Humanoid.Health, Humanoid.MaxHealth
		Humanoid.Health = if Health > 0.9 * Max then 0.5 * Max else Max
		Humanoid.Health = Health
	end";

/// The Health a hit that leaves it as it is writes first: down (and back up), or up (and back down): one drop in all.
fn flash_value(health: f64, max: f64) -> f64 {
	if health > 0.9 * max { 0.5 * max } else { max }
}

impl StatValue {
	fn luau(&self) -> String {
		match self {
			StatValue::Number(number) => luau_number(*number),
			StatValue::Text(text) => luau_string(text),
			StatValue::Flag(flag) => flag.to_string(),
		}
	}
}

/// A run of a fixture: the state it starts in, and what it writes by the Heartbeat it is written in (each counts a frame, the
/// mount's first; r-interface draws `--time 1` after the 60th), for an r-interface build of `timing`.
#[derive(Clone)]
struct Script<'a> {
	start: &'a Chrome,
	timing: Timing,
	writes: Writes,
}

impl<'a> Script<'a> {
	/// The run whose frame [`HEARTBEATS`] is `chrome`.
	fn of(chrome: &'a Chrome, timing: Timing) -> Self {
		let mut script = Script { start: chrome, timing, writes: Writes::new() };
		let now = HEARTBEATS as i64;
		let flash = chrome.humanoid.as_ref().filter(|_| chrome.on_before(Switch::Health, 1)).and_then(|humanoid| humanoid.flashes.last());
		if let Some(flash) = flash.filter(|flash| flash.shown() != FlashShown::None) {
			let start = now - flash.before;
			// the frames the flashes it is made of count from: those for one that is at its fullest in a frame and held there
			let held = |frame: i64| if timing.bursts { vec![frame - FLASH_RISE - 1, frame] } else { vec![frame - FLASH_RISE - 1] };
			// and for a fade that is at its ImageTransparency in one
			let faded = |frame: i64| {
				let frames = (flash.from * FLASH_LENGTH as f64).round() as i64;
				if flash.from == FlashShown::Fading(frames, false).transparency() { vec![frame - FLASH_FADE - frames] } else { held(frame - FLASH_HELD - frames) }
			};
			let starts = if flash.from <= 0.0 {
				// (nothing yet but the one it holds)
				if flash.before < 0 { vec![now - FLASH_RISE - 1] } else { held(start) }
			} else if flash.before >= FLASH_RISE || flash.from >= 1.0 {
				vec![start]
			} else if script.flash_frame(start, true) > now {
				// (nothing yet but the one that fades)
				faded(now)
			} else {
				// (a build whose hits are not late looks at the one that fades a frame later)
				[faded(start - timing.hits as i64), vec![start]].concat()
			};
			for start in starts {
				script.flash(start, 0, now);
			}
		}
		let chat: Vec<(u32, bool)> = chrome.turns.iter().filter(|(_, switch, _)| *switch == Switch::Chat).map(|&(before, _, on)| (before, on)).collect();
		let stand_in = if timing.adds || chat.len() < 2 { None } else { script.unibar_stand_in(&chat) };
		for &(before, switch, on) in &chrome.turns {
			// (Health's shows or not: the run starts with it as it shows, and a flash from before it was turned on is seen)
			if !(switch == Switch::Chat && stand_in.is_some() || switch == Switch::Health && before > 0) {
				script.turn(switch, on, now - before as i64, 0, now);
			}
		}
		if let Some((before, on)) = stand_in {
			script.turn(Switch::Chat, on, now - before as i64, 0, now);
		}
		script
	}

	/// The Heartbeat a hit is made in for a flash that counts from `start`: the run's first one, or one after another
	/// (`later`).
	fn flash_frame(&self, start: i64, later: bool) -> i64 {
		start + !(self.timing.hits && later) as i64
	}

	/// Has a flash count from frame `start`, if its Heartbeat is in (`drawn`, `to`].
	fn flash(&mut self, start: i64, drawn: i64, to: i64) {
		let later = self.writes.values().flatten().any(|write| *write == Write::Flash);
		let frame = self.flash_frame(start, later);
		if frame > drawn && frame <= to {
			self.writes.entry(frame as u32).or_default().push(Write::Flash);
		}
	}

	/// Turns a switch as a client's script does in a Heartbeat of `frame`, in the run's Heartbeat that shows it as the client
	/// does, if that is in (`drawn`, `to`]: in a client the list leaves in the frame of the call (and TopbarEnabled's false
	/// with it), everything else is one frame later than the call (the Unibar's first step, the list's first partial frame,
	/// the health bar gone or come), by itself with an r-interface of that timing.
	fn turn(&mut self, switch: Switch, on: bool, frame: i64, drawn: i64, to: i64) {
		let late = match (switch, on) {
			(Switch::PlayerList | Switch::TopbarEnabled, false) => false,
			(Switch::Chat, _) => !self.timing.chat,
			_ => !self.timing.calls,
		};
		let frame = frame + late as i64;
		if frame > drawn && frame <= to {
			self.writes.entry(frame as u32).or_default().push(Write::Turn(switch, on));
		}
	}

	/// The one call of chat, frames before the moment, after which an r-interface that takes each call's steps anew has the Unibar
	/// nearest to where it is after `calls`, its glyph as there: as far as it shows the same for the same Unibar (of the frames
	/// in which it is at one edge, the one nearest the last call's). v0.15.0 is taken for d828959: it has 140 for 145 and 148.
	fn unibar_stand_in(&self, calls: &[(u32, bool)]) -> Option<(u32, bool)> {
		let &(age, _) = calls.last()?;
		let unibar = self.start.unibar(0);
		let (edge, on) = (unibar.edge(), unibar.glyph());
		let steps = if on { ON_STEPS.as_slice() } else { OFF_STEPS.as_slice() };
		(1..steps.len()).min_by_key(|&at| ((steps[at] - edge).abs(), steps[at], at.abs_diff(age as usize))).map(|at| (at as u32, on))
	}

	/// Its fixture. One drawn frame by frame (`frames`) writes a property in each, so that r-interface draws each: it keeps the
	/// picture of a frame that wrote none (a health bar a switch turned off stayed in it until the next write).
	fn luau(&self, frames: bool) -> String {
		let start = self.start;
		let mut lines = vec![
			"-- Roblox's own GUI at a moment of a recording of play, drawn by r-interface for r-object (render::r_interface::render_chrome)".to_string(),
			format!("-- device {}", start.device.name()),
			"return function()".into(),
			"\tlocal Players = game:GetService(\"Players\")".into(),
			"\tlocal StarterGui = game:GetService(\"StarterGui\")".into(),
			"\tlocal Player = Players.LocalPlayer".into(),
			format!("\tPlayer.DisplayName = {}", luau_string(&start.name)),
		];
		if !start.stats.is_empty() {
			lines.push("\tlocal Stats = Instance.new(\"Folder\")".into());
			lines.push("\tStats.Name = \"leaderstats\"".into());
			for stat in &start.stats {
				lines.push(format!("\tdo local Stat = Instance.new(\"{}\") Stat.Name = {} Stat.Value = {} Stat.Parent = Stats end", stat.class, luau_string(&stat.name), stat.value.luau()));
			}
			lines.push("\tStats.Parent = Player".into());
		}
		if let Some(humanoid) = &start.humanoid {
			lines.push("\tlocal Character = Instance.new(\"Model\")".into());
			lines.push("\tCharacter.Name = Player.Name".into());
			lines.push("\tlocal Humanoid = Instance.new(\"Humanoid\")".into());
			lines.push("\tHumanoid.Parent = Character".into());
			lines.push("\tCharacter.Parent = workspace".into());
			// (its health before the health bar follows it: no hit; written twice, so that a build that follows every write has
			// met it)
			lines.push(format!("\tHumanoid.MaxHealth = {}", luau_number(humanoid.max)));
			lines.push(format!("\tHumanoid.Health = {}", luau_number(0.5 * humanoid.health)));
			lines.push(format!("\tHumanoid.Health = {}", luau_number(humanoid.health)));
			lines.push("\tPlayer.Character = Character".into());
			if self.flashes() {
				lines.push(FLASH_LUAU.into());
			}
		}
		// (a build that follows Health while it is on has the character before Health goes off)
		lines.extend(Switch::ALL.into_iter().zip(self.switches()).filter(|(_, on)| !on).map(|(switch, _)| format!("\t{}", switch.call(false))));
		if !self.writes.is_empty() || frames {
			if frames {
				lines.push("\tlocal Drawn = Instance.new(\"IntValue\")".into());
			}
			lines.push("\tlocal Changes = {".into());
			for (frame, writes) in &self.writes {
				lines.push(format!("\t\t[{frame}] = function() {} end,", writes.iter().map(Write::luau).collect::<Vec<_>>().join(" ")));
			}
			lines.push("\t}".into());
			lines.push("\tlocal Frame = 0".into());
			lines.push("\tlocal Connection = game:GetService(\"RunService\").Heartbeat:Connect(function()".into());
			lines.push("\t\tFrame += 1".into());
			if frames {
				lines.push("\t\tDrawn.Value = Frame".into());
			}
			lines.push("\t\tlocal Change = Changes[Frame]".into());
			lines.push("\t\tif Change then Change() end".into());
			lines.push("\tend)".into());
			lines.push("\treturn function() Connection:Disconnect() end".into());
		} else {
			lines.push("\treturn function() end".into());
		}
		lines.push("end".into());
		lines.join("\n") + "\n"
	}

	/// Whether a write of it flashes.
	fn flashes(&self) -> bool {
		self.writes.values().flatten().any(|write| *write == Write::Flash)
	}

	/// The switches as it starts: [`Chrome::switches`], but Health's as it shows at the moment, and chat's as the first call of
	/// it that the run makes leaves it.
	fn switches(&self) -> [bool; 4] {
		let mut switches = self.start.switches;
		switches[Switch::Health.place()] = self.start.on_before(Switch::Health, 1);
		let first = self.writes.values().flatten().find_map(|write| match write {
			Write::Turn(Switch::Chat, on) => Some(*on),
			_ => None,
		});
		if let Some(on) = first {
			switches[Switch::Chat.place()] = !on;
		}
		switches
	}

	/// What it shows after its Heartbeat `heartbeat`.
	fn shown(&self, heartbeat: u32) -> Shown {
		let start = self.start;
		let mut switches = self.switches().map(|on| (on, None));
		let mut unibar = Unibar::settled(switches[Switch::Chat.place()].0);
		let mut stats: Vec<StatValue> = start.stats.iter().map(|stat| stat.value.clone()).collect();
		let mut body = start.humanoid.as_ref().map(|humanoid| Body { timing: self.timing, health: humanoid.health, max: humanoid.max, seen: humanoid.health, hit: None });
		for (&frame, writes) in self.writes.range(..=heartbeat) {
			for write in writes {
				// (a build that follows Health while it is on sees a call of the same Heartbeat a frame later)
				let showing = match switches[Switch::Health.place()] {
					(on, Some(turned)) if turned == frame => !on,
					(on, _) => on,
				};
				match (write, &mut body) {
					(Write::Turn(switch, on), body) => {
						let at = &mut switches[switch.place()];
						if at.0 != *on {
							*at = (*on, Some(frame));
							match (switch, body) {
								(Switch::Chat, _) => unibar.turn(*on, frame as i64),
								(Switch::Health, Some(body)) if self.timing.hits && *on => body.see(frame as i64, 1),
								_ => {}
							}
						}
					}
					(Write::Stat(index, value), _) => {
						if let Some(stat) = stats.get_mut(*index) {
							*stat = value.clone();
						}
					}
					(Write::Health { from, to }, Some(body)) => {
						body.max = from.1.max(to.1);
						for health in health_steps(*from, *to) {
							body.write(frame as i64, health, showing);
						}
						body.max = to.1;
					}
					(Write::Flash, Some(body)) => {
						let health = body.health;
						body.write(frame as i64, flash_value(health, body.max), showing);
						body.write(frame as i64, health, showing);
					}
					(_, None) => {}
				}
			}
		}
		// (a build that shows calls late counts from the frame after)
		let turned = |switch: Switch, late: bool| {
			let (on, turned): (bool, Option<u32>) = switches[switch.place()];
			(on, turned.map(|frame| heartbeat + !late as u32 - frame))
		};
		// (a build that shows a call of Health's a frame late has it as it was in the call's own frame)
		let shows = match switches[Switch::Health.place()] {
			(on, Some(turned)) if self.timing.calls && turned == heartbeat => !on,
			(on, _) => on,
		};
		let body = body.filter(|_| shows);
		Shown {
			unibar: match start.device {
				Device::Gamepad => UnibarShown::None,
				_ if self.timing.adds => unibar.at(heartbeat as i64).shown(),
				_ => {
					let (on, age) = turned(Switch::Chat, self.timing.chat);
					UnibarShown::Turned(on, age.filter(|age| *age < TURN_SETTLED))
				}
			},
			list: list_shown(start.device, turned(Switch::PlayerList, self.timing.calls), turned(Switch::TopbarEnabled, self.timing.calls)),
			health: body.as_ref().map(|body| (body.health, body.max)),
			flash: body.map_or(FlashShown::None, |body| body.flash(heartbeat as i64)),
			stats,
		}
	}
}

/// What r-interface draws of a run in a frame follows from this alone (native/src/engine/chrome.rs `update`: pure in the switches
/// and how long ago they turned, the Unibar, the Humanoid's health, the flash and the stats): two runs alike in it draw the
/// same picture.
#[derive(Clone, Debug, PartialEq)]
struct Shown {
	unibar: UnibarShown,
	/// [`list_shown`].
	list: Option<(Option<u32>, Option<u32>)>,
	/// The Humanoid's Health and MaxHealth, while Health shows.
	health: Option<(f64, f64)>,
	flash: FlashShown,
	stats: Vec<StatValue>,
}

/// The Unibar as it shows.
#[derive(Clone, Copy, Debug, PartialEq)]
enum UnibarShown {
	/// A gamepad shows none.
	None,
	/// Its right edge, and whether chat's glyph shows.
	At(i32, bool),
	/// Chat's switch and the frames since it turned (an r-interface that takes each call's steps anew).
	Turned(bool, Option<u32>),
}

/// The player list as it shows after PlayerList and TopbarEnabled turned (on, the frames since a call showed): hidden with
/// either off, and in the frame a call is made in that turns one on; else the frames since each turned, while it moves for it
/// ([`TURN_SETTLED`]). Only a desktop shows one.
fn list_shown(device: Device, list: (bool, Option<u32>), topbar: (bool, Option<u32>)) -> Option<(Option<u32>, Option<u32>)> {
	let shows = |(on, age): (bool, Option<u32>)| on && age != Some(0);
	let moves = |(_, age): (bool, Option<u32>)| age.filter(|age| *age < TURN_SETTLED);
	(device == Device::Desktop && shows(list) && shows(topbar)).then(|| (moves(list), moves(topbar)))
}

/// A Humanoid as an r-interface build follows its health: its Health and MaxHealth, the Health it saw last, the frame its last flash
/// counts from and the transparency that one comes up from.
struct Body {
	timing: Timing,
	health: f64,
	max: f64,
	seen: f64,
	hit: Option<(i64, f64)>,
}

impl Body {
	/// Health written in Heartbeat `frame` (`showing`: whether a build that follows Health while it is on sees it).
	fn write(&mut self, frame: i64, health: f64, showing: bool) {
		if health != self.health {
			self.health = health;
			if showing || !self.timing.hits {
				self.see(frame, 0);
			}
		}
	}

	/// The build finds Health as it is, in Heartbeat `frame`: a drop flashes, counting from that frame (`later` frames later),
	/// a run's first a frame sooner; by a build whose flashes are not late, always from the frame before.
	fn see(&mut self, frame: i64, later: i64) {
		let before = std::mem::replace(&mut self.seen, self.health);
		if !hurts(before, self.health, self.max) {
			return;
		}
		let start = if self.timing.hits { frame + later } else { frame - 1 };
		// (the frame it looks at an earlier flash in)
		let looked = if self.timing.bursts { start - 1 } else { frame - 1 };
		if self.timing.bursts && self.hit.is_some_and(|(hit, from)| from > 0.0 && (looked - hit).max(0) < FLASH_RISE) {
			return;
		}
		let first = self.timing.hits && self.hit.is_none();
		let from = self.flash(looked).transparency();
		self.hit = Some((start - first as i64, from));
	}

	fn flash(&self, frame: i64) -> FlashShown {
		self.hit.map_or(FlashShown::None, |(hit, from)| FlashShown::of(frame - hit, from, self.timing.bursts))
	}
}

/// Frames of a recording that show the same state, the first and last of them.
#[derive(Clone, Copy, Debug)]
pub struct Stretch<'a> {
	pub first: i64,
	pub last: i64,
	pub chrome: &'a Chrome,
}

/// Several states drawn by one run of one fixture.
#[derive(Debug)]
pub struct Run {
	pub fixture: String,
	/// The stretches it draws, by their place in the list, and the frame that shows each, from the first drawn (which is
	/// the run's after [`WINDOW`] Heartbeats) on.
	pub drawn: Vec<(usize, u32)>,
	/// The frames it draws.
	pub frames: u32,
}

/// Frames a run draws for nothing (those between two states asked for) before a run of its own costs less: a run starts
/// with 60 frames not drawn and a VM (20-30 ms), a frame drawn for nothing takes 2-4 ms.
const GAP: i64 = 10;

/// The fewest runs that draw `stretches` (in order, each state once) with an r-interface of `timing`, at most `most` frames each. A
/// run starts in its first state and makes what the states after it show change in the frames they do; a state it would not
/// show exactly as that state's own fixture does ([`Shown`]) starts a run of its own.
pub fn runs(stretches: &[Stretch], most: u32, timing: Timing) -> Vec<Run> {
	let mut runs: Vec<Drawing> = Vec::new();
	for (index, stretch) in stretches.iter().enumerate() {
		if runs.last_mut().is_some_and(|run| run.take(index, stretch, most)) {
			continue;
		}
		// (a state that stays, drawn in the frame nearest the next state's; a frame sooner where only that lets the run draw the
		// next one too: a session's first flash, first drawn a frame after its hit, is made in the hit's own frame, which the run
		// must then not draw)
		let chrome = stretch.chrome;
		let stays = chrome.turns.is_empty() && chrome.humanoid.as_ref().is_none_or(|humanoid| humanoid.flashes.is_empty());
		let next = stretches.get(index + 1).filter(|next| stays && next.first > stretch.last && next.first - stretch.last <= GAP);
		let origin = match next {
			Some(next) => {
				let joins = |origin: i64| Drawing::new(chrome, timing, index, origin).take(index + 1, next, most);
				if stretch.first < stretch.last && !joins(stretch.last) && joins(stretch.last - 1) { stretch.last - 1 } else { stretch.last }
			}
			None => stretch.first,
		};
		runs.push(Drawing::new(chrome, timing, index, origin));
	}
	runs.into_iter().map(Drawing::finish).collect()
}

/// A run being put together.
struct Drawing<'a> {
	script: Script<'a>,
	/// The recorded frame its Heartbeat [`HEARTBEATS`] is.
	origin: i64,
	/// The last recorded frame it draws, and the stats and Health and MaxHealth in it.
	last: i64,
	stats: Vec<StatValue>,
	health: Option<(f64, f64)>,
	drawn: Vec<(usize, u32)>,
}

impl<'a> Drawing<'a> {
	/// A run that draws the state of stretch `index`, `chrome`, in recorded frame `origin`.
	fn new(chrome: &'a Chrome, timing: Timing, index: usize, origin: i64) -> Self {
		Drawing { script: Script::of(chrome, timing), origin, last: origin, stats: chrome.stat_values(), health: chrome.health(), drawn: vec![(index, 0)] }
	}

	/// Draws `stretch` too, in its first frame, when the run, given what happened since the last frame it draws, shows there
	/// what the state's own fixture does.
	fn take(&mut self, index: usize, stretch: &Stretch, most: u32) -> bool {
		let (frame, chrome) = (stretch.first, stretch.chrome);
		let start = self.script.start;
		let same_stats = start.stats.len() == chrome.stats.len() && start.stats.iter().zip(&chrome.stats).all(|(a, b)| a.class == b.class && a.name == b.name);
		if frame <= self.last || frame - self.last > GAP || frame - self.origin >= most as i64 || start.device != chrome.device || start.name != chrome.name || !same_stats || start.humanoid.is_some() != chrome.humanoid.is_some() {
			return false;
		}
		let later = (frame - self.origin) as u32;
		let at = HEARTBEATS + later;
		let (drawn, now) = (HEARTBEATS as i64 + self.last - self.origin, at as i64);
		let mut script = self.script.clone();
		for &(before, switch, on) in &chrome.turns {
			script.turn(switch, on, now - before as i64, drawn, now);
		}
		let (stats, health) = (chrome.stat_values(), chrome.health());
		if let (Some(from), Some(to)) = (self.health, health)
			&& from != to
		{
			script.writes.entry(at).or_default().push(Write::Health { from, to });
		}
		for flash in chrome.humanoid.iter().flat_map(|humanoid| &humanoid.flashes) {
			// (one that is held is nothing to a build that would start it anew)
			if flash.from > 0.0 || script.timing.bursts {
				script.flash(now - flash.before, drawn, now);
			}
		}
		for (place, (was, now)) in self.stats.iter().zip(&stats).enumerate() {
			if was != now {
				script.writes.entry(at).or_default().push(Write::Stat(place, now.clone()));
			}
		}
		if script.shown(at) != Script::of(chrome, script.timing).shown(HEARTBEATS) {
			return false;
		}
		self.script = script;
		self.stats = stats;
		self.health = health;
		self.last = frame;
		self.drawn.push((index, later));
		true
	}

	fn finish(self) -> Run {
		Run { fixture: self.script.luau(true), drawn: self.drawn, frames: (self.last - self.origin) as u32 + 1 }
	}
}

impl Chrome {
	fn stat_values(&self) -> Vec<StatValue> {
		self.stats.iter().map(|stat| stat.value.clone()).collect()
	}

	/// The Humanoid's Health and MaxHealth.
	fn health(&self) -> Option<(f64, f64)> {
		self.humanoid.as_ref().map(|humanoid| (humanoid.health, humanoid.max))
	}
}

/// The step a Health and MaxHealth go down to others by so that no write of it flashes ([`HURT_DROP`], of the larger
/// MaxHealth), when one write would.
fn health_step(from: (f64, f64), to: (f64, f64)) -> Option<f64> {
	let max = from.1.max(to.1);
	let step = 0.04 * max;
	(hurts(from.0, to.0, max) && step > 0.0 && (from.0 - to.0) / step < 1000.0).then_some(step)
}

/// The Healths [`health_writes`] writes, in order.
fn health_steps(from: (f64, f64), to: (f64, f64)) -> Vec<f64> {
	let mut steps = Vec::new();
	if let Some(step) = health_step(from, to) {
		let mut value = from.0;
		while value >= to.0 {
			steps.push(value);
			value -= step;
		}
	}
	steps.push(to.0);
	steps
}

/// Luau that takes the Humanoid's Health and MaxHealth from what they are to others with no flash ([`health_steps`]), under
/// the larger MaxHealth.
fn health_writes(from: (f64, f64), to: (f64, f64)) -> String {
	let health = match health_step(from, to) {
		Some(step) => format!("for V = Humanoid.Health, {health}, {step} do Humanoid.Health = V end Humanoid.Health = {health}", health = luau_number(to.0), step = luau_number(-step)),
		None => format!("Humanoid.Health = {}", luau_number(to.0)),
	};
	let max = format!("Humanoid.MaxHealth = {}", luau_number(to.1));
	match to.1.partial_cmp(&from.1) {
		Some(std::cmp::Ordering::Equal) => health,
		Some(std::cmp::Ordering::Less) => format!("{health} {max}"),
		_ => format!("{max} {health}"),
	}
}

/// A Luau string literal of `text`.
fn luau_string(text: &str) -> String {
	let mut out = String::with_capacity(text.len() + 2);
	out.push('"');
	for character in text.chars() {
		match character {
			'"' => out.push_str("\\\""),
			'\\' => out.push_str("\\\\"),
			'\n' => out.push_str("\\n"),
			'\r' => out.push_str("\\r"),
			'\t' => out.push_str("\\t"),
			character if (character as u32) < 0x20 || character as u32 == 0x7f => out.push_str(&format!("\\{}", character as u32)),
			character => out.push(character),
		}
	}
	out.push('"');
	out
}

/// A Luau number literal of `value` that reads back to it.
fn luau_number(value: f64) -> String {
	if value.is_nan() {
		"(0 / 0)".into()
	} else if value.is_infinite() {
		if value > 0.0 { "math.huge".into() } else { "-math.huge".into() }
	} else {
		format!("{value:?}")
	}
}

/// The instance under the document's root of this class (a recording's `~Players`, `~StarterGui`).
fn root_child(document: &Document, class: &str) -> Option<Ref> {
	let dom = &document.dom;
	dom.root().children().iter().copied().find(|&child| dom.get_by_ref(child).is_some_and(|instance| instance.class == class))
}

/// Whether a recording of play keeps its Humanoids' live Health (r-engine since R1, whose client recordings also keep a root
/// `~StarterGui`): `Health_XML` is then the Health a Humanoid held at its first frame, and the playback sets `Health`
/// where it changes; an older recording wrote the engine's default.
pub fn keeps_live_health(document: &Document) -> bool {
	root_child(document, "StarterGui").is_some()
}

/// A JSON value a playback holds as a number.
fn number(value: &serde_json::Value) -> Option<f64> {
	value.as_f64()
}

/// A stat's value and class as the player list reads it; None for a class the list leaves out.
fn stat(instance: &Instance) -> Option<Stat> {
	// (a constrained value keeps its value as ConstrainedValue, `value` in the file; a playback's set writes Value)
	let read = |names: &[&str]| names.iter().find_map(|name| instance.properties.get(&rbx_dom_weak::ustr(name)));
	let numeric = |variant: Option<&Variant>| match variant {
		Some(Variant::Float32(value)) => *value as f64,
		Some(Variant::Float64(value)) => *value,
		Some(Variant::Int32(value)) => *value as f64,
		Some(Variant::Int64(value)) => *value as f64,
		_ => 0.0,
	};
	let (class, value) = match instance.class.as_str() {
		"IntValue" => ("IntValue", StatValue::Number(numeric(read(&["Value"])))),
		"IntConstrainedValue" => ("IntValue", StatValue::Number(numeric(read(&["Value", "ConstrainedValue", "value"])))),
		"NumberValue" => ("NumberValue", StatValue::Number(numeric(read(&["Value"])))),
		"DoubleConstrainedValue" => ("NumberValue", StatValue::Number(numeric(read(&["Value", "ConstrainedValue", "value"])))),
		"StringValue" => ("StringValue", StatValue::Text(match read(&["Value"]) {
			Some(Variant::String(text)) => text.clone(),
			_ => String::new(),
		})),
		"BoolValue" => ("BoolValue", StatValue::Flag(matches!(read(&["Value"]), Some(Variant::Bool(true))))),
		_ => return None,
	};
	Some(Stat { class, name: instance.name.to_string(), value })
}

/// A value of the recording's over time: the file's, and its changes by their times, oldest first.
#[derive(Debug)]
struct Steps<T> {
	file: T,
	changes: Vec<(f32, T)>,
}

impl<T: Copy> Steps<T> {
	fn at(&self, time: f32) -> T {
		match self.changes.partition_point(|(at, _)| *at <= time + 1e-6) {
			0 => self.file,
			count => self.changes[count - 1].1,
		}
	}
}

/// A recording's frames and every change of what its GUI is read from, at the frames they happen in: each moment's GUI is
/// read from it, and the moments' after it ([`Chrome::later`]).
#[derive(Debug)]
pub struct Track {
	frames: Vec<f32>,
	/// The switches ([`Switch::ALL`]'s order).
	switches: [Steps<bool>; 4],
	/// Health and MaxHealth of the Humanoid of the local player's character, whichever it is then.
	health: Steps<Option<(f64, f64)>>,
	/// Each stat's values by their times ([`Chrome::stats`]' order).
	stats: Vec<Vec<(f32, StatValue)>>,
	/// Every flash of the recording, by the time of what makes it: the frame it counts from, in 60ths of a second, and
	/// [`Flash::from`].
	flashes: Vec<(f32, f64, f64)>,
	/// When the health bar first shows ([`BAR_LOADING`]).
	bar_from: Option<f32>,
}

impl Track {
	fn switch(&self, switch: Switch) -> &Steps<bool> {
		&self.switches[switch.place()]
	}
}

/// The frames of 60ths of a second between two of their times, what is a quarter of a frame off one taken for it.
fn frames_between(from: f64, to: f64) -> i64 {
	(to - from + 0.25).floor() as i64
}

/// The Health and MaxHealth a client's health bar holds before the local player's first character (its top bar's
/// `InitialHealth`). The character's coming is a change of health like any other, so one with 95 or less flashes; while the
/// player has no character the bar keeps the last one's (R15, 0.747 clients: a character at 50 of 100 or 90 of 1000 coming
/// to none flashes, one at 60 coming after one at 40 and none between does not).
const INITIAL_HEALTH: f64 = 100.0;

/// A recording's flashes ([`Flash`]), from its Health's switch and the local character's health over time. A client's recording
/// starts as the client joins (r-engine), so its first flash is the client's first.
fn flashes(switch: &Steps<bool>, health: &Steps<Option<(f64, f64)>>) -> Vec<(f32, f64, f64)> {
	let mut times: Vec<f32> = switch.changes.iter().map(|(at, _)| *at).chain(health.changes.iter().map(|(at, _)| *at)).collect();
	times.sort_by(f32::total_cmp);
	// what the bar sees at each: the switch and the health (a character the recording starts with comes in its first frame,
	// before what that frame changes)
	let start = health.file.map(|state| (0.0, Some(state), switch.file));
	let seen = start.into_iter().chain(times.into_iter().map(|time| (time, health.at(time + SLACK), switch.at(time + SLACK))));
	let mut flashes: Vec<(f32, f64, f64)> = Vec::new();
	// what a client's health script followed last (it follows Health while it is on, and looks again when it is turned on), and
	// the MaxHealth its bar holds, which a drop it follows counts against (the bar takes a Humanoid's Health before its
	// MaxHealth: a character at 90 of 1000 coming to none flashes)
	let mut followed = INITIAL_HEALTH;
	let mut bar_max = INITIAL_HEALTH;
	let mut was_on = switch.file;
	for (time, state, on) in seen {
		let found = on && !was_on;
		let Some((health, max)) = state else {
			was_on = on;
			continue;
		};
		// (a call shows a frame later: in the one that turns Health off it is followed yet)
		if on || was_on {
			// (one found as Health is turned on counts against the MaxHealth there is then)
			if hurts(followed, health, if found { max } else { bar_max }) {
				let start = time as f64 * 60.0 + found as u8 as f64;
				let from = match flashes.last() {
					None => Some(1.0),
					Some(&(_, last, from)) => {
						// (it looks at the flash there is in the frame before)
						let flash = Flash { before: frames_between(last, start - 1.0), from };
						let comes_up = from > 0.0 && flash.before < FLASH_RISE;
						(!comes_up).then(|| flash.shown().transparency())
					}
				};
				if let Some(from) = from {
					// (the first is a frame ahead of the others)
					flashes.push((time, start - flashes.is_empty() as u8 as f64, from));
				}
			}
			followed = health;
		}
		bar_max = max;
		was_on = on;
	}
	flashes
}

/// The time the health bar first shows in a recording: the local character's Health below its MaxHealth while Health's switch
/// shows (a frame after a call turns it on).
fn bar_from(switch: &Steps<bool>, health: &Steps<Option<(f64, f64)>>) -> Option<f32> {
	let mut times: Vec<f32> = health.file.map(|_| 0.0).into_iter().chain(health.changes.iter().map(|(at, _)| *at)).chain(switch.changes.iter().map(|(at, _)| *at + FRAME)).collect();
	times.sort_by(f32::total_cmp);
	times.into_iter().find(|&time| switch.at(time - FRAME + SLACK) && health.at(time + SLACK).is_some_and(|(health, max)| health < max))
}

/// Where in a recording a chrome was read: its frame's time, and the recording's [`Track`]. Any two are equal: what a
/// chrome shows is in its other fields (a clip's frame that shows the same draws the same).
#[derive(Clone, Debug, Default)]
struct Origin(Option<(f32, Arc<Track>)>);

impl PartialEq for Origin {
	fn eq(&self, _: &Self) -> bool {
		true
	}
}

/// The frame a moment shows: the last of `frames` at or before it.
fn frame_at(frames: &[f32], time: f32) -> f32 {
	match frames.partition_point(|&frame| frame <= time + 1e-6) {
		0 => time,
		count => frames[count - 1],
	}
}

/// Roblox's own GUI at the moment `resolved` stands at, from `document` at that moment (after `apply_state`): `None`
/// unless the document is a recording of play (a client's view; never a still of a place or model, which is Studio's
/// edit viewport and shows none).
pub fn read(document: &Document, resolved: &Resolved, device: Device) -> Option<Chrome> {
	if !document.play {
		return None;
	}
	let dom = &document.dom;
	// the frame the world shows at the moment ([`Resolved::frame_time`]): its GUI is that frame's too
	let time = resolved.frame_time();
	let player = root_child(document, "Players").and_then(|players| dom.get_by_ref(players)?.children().iter().copied().find(|&child| dom.get_by_ref(child).is_some_and(|instance| instance.class == "Player")));
	let player_instance = player.and_then(|player| dom.get_by_ref(player));
	let name = player_instance.map_or_else(|| "Player".to_string(), |player| props::string(player, "DisplayName").filter(|name| !name.is_empty()).unwrap_or_else(|| player.name.to_string()));
	let (stat_places, stats): (Vec<Ref>, Vec<Stat>) = player_instance
		.and_then(|player| player.children().iter().filter_map(|&child| dom.get_by_ref(child)).find(|child| child.name == "leaderstats"))
		.map(|folder| folder.children().iter().filter_map(|&child| Some((child, stat(dom.get_by_ref(child)?)?))).unzip())
		.unwrap_or_default();
	let has_humanoid = player_instance
		.and_then(|player| props::reference(player, "Character"))
		.filter(|&character| super::beams::drawn(document, character))
		.and_then(|character| humanoid_in(document, character))
		.is_some();
	let track = resolved.chrome_track((player, stat_places.clone()), || {
		let stats = stat_places
			.iter()
			.zip(&stats)
			.map(|(&place, stat)| {
				let read = |value: &serde_json::Value| match &stat.value {
					StatValue::Number(_) => value.as_f64().map(StatValue::Number),
					StatValue::Text(_) => value.as_str().map(|text| StatValue::Text(text.to_string())),
					StatValue::Flag(_) => value.as_bool().map(StatValue::Flag),
				};
				resolved.steps(place, "Value").iter().filter_map(|(at, value)| Some((*at, read(value)?))).collect()
			})
			.collect();
		let switches = Switch::ALL.map(|switch| switch_steps(document, resolved, switch));
		let health = player.map_or(Steps { file: None, changes: Vec::new() }, |player| local_health(document, resolved, player));
		let flashes = flashes(&switches[Switch::Health.place()], &health);
		let bar_from = bar_from(&switches[Switch::Health.place()], &health);
		Track { frames: resolved.frames_to_come().to_vec(), switches, health, stats, flashes, bar_from }
	});
	Some(Chrome { device, name, stats, ..at(time, has_humanoid, &track) })
}

/// The Humanoid right in a character, in the document as it is.
fn humanoid_in(document: &Document, character: Ref) -> Option<Ref> {
	let dom = &document.dom;
	dom.get_by_ref(character)?.children().iter().copied().find(|&child| dom.get_by_ref(child).is_some_and(|instance| instance.class == "Humanoid"))
}

/// A core GUI switch over the recording (an older recording has no ~StarterGui: all on).
fn switch_steps(document: &Document, resolved: &Resolved, switch: Switch) -> Steps<bool> {
	let starter = root_child(document, "StarterGui");
	let instance = starter.and_then(|starter| document.dom.get_by_ref(starter));
	let file = match starter.and_then(|starter| resolved.file_value(starter, switch.property())) {
		Some(value) => value.as_bool().unwrap_or(true),
		None => instance.is_none_or(|instance| props::bool(instance, switch.property(), true)),
	};
	let changes = starter.map(|starter| resolved.steps(starter, switch.property())).unwrap_or_default();
	Steps { file, changes: changes.iter().map(|(at, value)| (*at, value.as_bool().unwrap_or(true))).collect() }
}

/// A Humanoid over the recording: what it is in, and its Health and MaxHealth.
struct HumanoidSteps {
	parent: Steps<Ref>,
	health: Steps<f64>,
	max: Steps<f64>,
}

/// A Humanoid's [`HumanoidSteps`], given what it is in (its Health_XML is the live Health only in a recording that keeps
/// ~StarterGui; an older one wrote the engine's default, and is drawn at full health).
fn humanoid_steps(document: &Document, resolved: &Resolved, humanoid: Ref, parent: Steps<Ref>) -> HumanoidSteps {
	let instance = document.dom.get_by_ref(humanoid);
	let file_max = instance.map_or(100.0, |instance| resolved.file_value(humanoid, "MaxHealth").as_ref().and_then(number).unwrap_or_else(|| props::f32(instance, "MaxHealth", 100.0) as f64));
	let file_health = instance.filter(|_| keeps_live_health(document)).map_or(file_max, |instance| props::f32(instance, "Health_XML", file_max as f32) as f64);
	// (a value r-object cannot read is the file's)
	let steps = |property: &str, file: f64| Steps { file, changes: resolved.steps(humanoid, property).iter().map(|(at, value)| (*at, number(value).unwrap_or(file))).collect() };
	HumanoidSteps { parent, health: steps("Health", file_health), max: steps("MaxHealth", file_max) }
}

/// Health and MaxHealth over the recording of the Humanoid of `player`'s character: of each character it has in it, while it
/// is the player's and the Humanoid is in it.
fn local_health(document: &Document, resolved: &Resolved, player: Ref) -> Steps<Option<(f64, f64)>> {
	let dom = &document.dom;
	let characters = match resolved.reference_steps(player, "Character") {
		Some((file, changes)) => Steps { file, changes: changes.to_vec() },
		None => Steps { file: dom.get_by_ref(player).and_then(|player| props::reference(player, "Character")).unwrap_or(Ref::none()), changes: Vec::new() },
	};
	let of: std::collections::HashSet<Ref> = characters.changes.iter().map(|(_, character)| *character).chain([characters.file]).filter(|character| character.is_some()).collect();
	let is_humanoid = |referent: Ref| dom.get_by_ref(referent).is_some_and(|instance| instance.class == "Humanoid");
	// the Humanoids that are in one of them at some time, with where each is over time
	let moved = resolved.parent_steps().filter(|(referent, file, changes)| is_humanoid(*referent) && (of.contains(file) || changes.iter().any(|(_, parent)| of.contains(parent))));
	let mut humanoids: Vec<HumanoidSteps> = moved.map(|(humanoid, file, changes)| humanoid_steps(document, resolved, humanoid, Steps { file, changes: changes.to_vec() })).collect();
	for &character in &of {
		for &child in dom.get_by_ref(character).map(|character| character.children()).unwrap_or_default() {
			if is_humanoid(child) && resolved.parent_steps().all(|(referent, ..)| referent != child) {
				humanoids.push(humanoid_steps(document, resolved, child, Steps { file: character, changes: Vec::new() }));
			}
		}
	}
	let at = |time: f32| {
		let character = Some(characters.at(time)).filter(|character| character.is_some())?;
		let humanoid = humanoids.iter().find(|humanoid| humanoid.parent.at(time) == character)?;
		Some((humanoid.health.at(time), humanoid.max.at(time)))
	};
	let mut times: Vec<f32> = characters.changes.iter().map(|(time, _)| *time).collect();
	for HumanoidSteps { parent, health, max } in &humanoids {
		times.extend(parent.changes.iter().map(|(time, _)| *time).chain(health.changes.iter().chain(&max.changes).map(|(time, _)| *time)));
	}
	times.sort_by(f32::total_cmp);
	times.dedup();
	let file = at(f32::NEG_INFINITY);
	let mut changes: Vec<(f32, Option<(f64, f64)>)> = Vec::new();
	for time in times {
		let now = at(time);
		if now != changes.last().map_or(file, |(_, before)| *before) {
			changes.push((time, now));
		}
	}
	Steps { file, changes }
}

/// The switches and the Humanoid of a chrome at a frame's time, from the recording over the [`WINDOW`] frames before it
/// (its device, name and stats left for the caller).
fn at(time: f32, has_humanoid: bool, track: &Arc<Track>) -> Chrome {
	// the samples' times: WINDOW frames before that frame, ..., that frame
	let sample = |before: u32| time - before as f32 * FRAME + SLACK;
	let switch_at = |switch: Switch, before: u32| track.switch(switch).at(sample(before));
	let mut switches = Switch::ALL.map(|switch| switch_at(switch, WINDOW));
	let mut turns = Vec::new();
	for switch in Switch::ALL {
		let mut was = switch_at(switch, WINDOW);
		for before in (0..WINDOW).rev() {
			let now = switch_at(switch, before);
			if now != was {
				turns.push((before, switch, now));
				was = now;
			}
		}
	}
	turns.sort_by_key(|&(before, ..)| std::cmp::Reverse(before));
	let humanoid = has_humanoid.then(|| {
		let (mut health, max) = track.health.at(sample(0)).unwrap_or((100.0, 100.0));
		// (the bar is not drawn while its images load: as at full health, which a client shows no bar at)
		if track.bar_from.is_some_and(|from| (0..BAR_LOADING).contains(&frames_between(from as f64 * 60.0, time as f64 * 60.0))) {
			health = max;
		}
		let known = &track.flashes[..track.flashes.partition_point(|(at, ..)| *at <= sample(0) + 1e-6)];
		let flashes = known
			.iter()
			.enumerate()
			.map(|(index, &(_, start, from))| (index, Flash { before: frames_between(start, time as f64 * 60.0), from }))
			// (the session's first is not drawn while the overlay's image loads)
			.filter(|&(index, flash)| flash.before < FLASH_SETTLED && !(index == 0 && flash.before <= FLASH_LOADING))
			.map(|(_, flash)| flash)
			.collect();
		Humanoid { health, max, flashes }
	});
	// (what no longer moves is where the fixture starts: a frame's GUI then depends on few frames before it; a call of chat's
	// moves the Unibar on from where the one before has it)
	let mut moves_from = 0;
	let chat: Vec<u32> = turns.iter().rev().filter(|(_, switch, _)| *switch == Switch::Chat).map(|&(before, ..)| before).take_while(|&before| before - std::mem::replace(&mut moves_from, before) < TURN_SETTLED).collect();
	turns.retain(|&(before, switch, on)| {
		let moves = if switch == Switch::Chat { chat.contains(&before) } else { before < TURN_SETTLED };
		if !moves {
			switches[switch.place()] = on;
		}
		moves
	});
	Chrome { device: Device::Desktop, name: String::new(), stats: Vec::new(), switches, turns, humanoid, origin: Origin(Some((time, track.clone()))) }
}

#[cfg(test)]
pub(crate) mod tests {
	use super::*;

	fn chrome() -> Chrome {
		Chrome { device: Device::Desktop, name: "Player".into(), stats: Vec::new(), switches: [true; 4], turns: Vec::new(), humanoid: None, origin: Origin::default() }
	}

	#[test]
	fn the_band_follows_chat_and_the_device() {
		let mut chrome = chrome();
		assert_eq!(chrome.band_start(), 164.0);
		// (a frame after the Unibar)
		for (before, off, on) in [(0, 164.0, 120.0), (1, 164.0, 120.0), (2, 138.0, 145.0), (4, 128.0, 155.0), (9, 120.0, 163.0)] {
			chrome.turns = vec![(before, Switch::Chat, false)];
			chrome.switches[0] = true;
			assert_eq!(chrome.band_start(), off, "{before} frames after chat is turned off");
			chrome.turns = vec![(before, Switch::Chat, true)];
			chrome.switches[0] = false;
			assert_eq!(chrome.band_start(), on, "{before} frames after chat is turned on");
		}
		chrome.turns = vec![(9, Switch::Chat, false)];
		chrome.device = Device::Gamepad;
		assert_eq!(chrome.band_start(), 0.0);
	}

	/// The r-interfaces there are: v0.15.0, d828959 (chat late), 301350c (calls and hits late) and 9817fc4 (all as a client).
	const R_INTERFACES: [Timing; 4] = [
		Timing { chat: false, calls: false, hits: false, bursts: false, adds: false },
		Timing { chat: true, calls: false, hits: false, bursts: false, adds: false },
		Timing { chat: true, calls: true, hits: true, bursts: false, adds: false },
		CLIENT,
	];
	const CLIENT: Timing = Timing { chat: true, calls: true, hits: true, bursts: true, adds: true };

	#[test]
	fn the_fixture_puts_the_state_then_each_frames_changes() {
		let mut chrome = chrome();
		chrome.name = "The \"Rival\"".into();
		chrome.switches = [false, true, true, false];
		chrome.stats = vec![
			Stat { class: "IntValue", name: "Coins".into(), value: StatValue::Number(1234.0) },
			Stat { class: "NumberValue", name: "Time".into(), value: StatValue::Number(0.5) },
			Stat { class: "StringValue", name: "Rank".into(), value: StatValue::Text("Gold".into()) },
			Stat { class: "BoolValue", name: "Ready".into(), value: StatValue::Flag(true) },
		];
		chrome.humanoid = Some(Humanoid { health: 75.0, max: 100.0, flashes: vec![Flash { before: 21, from: 1.0 }] });
		chrome.turns = vec![(10, Switch::PlayerList, false)];
		let fixture = chrome.drawn_by(Timing::default());
		assert!(fixture.contains("-- device desktop\n") && fixture.contains("\tPlayer.DisplayName = \"The \\\"Rival\\\"\"\n"), "{fixture}");
		assert!(fixture.contains("StarterGui:SetCoreGuiEnabled(Enum.CoreGuiType.Chat, false)"), "{fixture}");
		assert!(fixture.contains("StarterGui:SetCore(\"TopbarEnabled\", false)"), "{fixture}");
		assert!(!fixture.contains("CoreGuiType.Health, false"), "{fixture}");
		assert!(fixture.contains("Stat.Name = \"Coins\" Stat.Value = 1234.0"), "{fixture}");
		assert!(fixture.contains("Stat.Name = \"Ready\" Stat.Value = true"), "{fixture}");
		assert!(fixture.contains("\tHumanoid.MaxHealth = 100.0\n\tHumanoid.Health = 37.5\n\tHumanoid.Health = 75.0\n\tPlayer.Character = Character\n"), "{fixture}");
		assert!(fixture.contains("[40] = function() Flash() end,"), "{fixture}");
		assert!(fixture.contains("[50] = function() StarterGui:SetCoreGuiEnabled(Enum.CoreGuiType.PlayerList, false) end,"), "{fixture}");
	}

	/// The flash of trains of hits, frame by frame, as a 0.747 client has it (hits in the Heartbeats of these frames, an earlier
	/// flash over; its ImageTransparency in 180ths, cut down, from the first hit's frame on; r-interface's data/studio/
	/// topbar-motion.json): while it comes up further hits change nothing, at its fullest they hold it, in its fade they start it
	/// again from where it is.
	#[test]
	fn flashes_follow_a_client_through_trains_of_hits() {
		let trains: [(&[u32], &[u16]); 8] = [
			(&[0, 6], &[180, 149, 120, 90, 59, 30, 0, 0, 0, 5, 12, 18, 23]),
			(&[0, 7], &[180, 149, 120, 90, 59, 30, 0, 0, 0, 5, 12, 18, 23]),
			(&[0, 8], &[180, 149, 120, 90, 59, 30, 0, 0, 0, 0, 5, 12, 18]),
			(&[0, 9], &[180, 149, 120, 90, 59, 30, 0, 0, 0, 0, 0, 5, 12]),
			(&[0, 10], &[180, 149, 120, 90, 59, 30, 0, 0, 0, 5, 5, 5, 4, 3, 2, 1, 0, 0, 0, 5, 12, 18]),
			(&[0, 1, 8, 14, 15, 18], &[180, 149, 120, 90, 59, 30, 0, 0, 0, 0, 5, 12, 18, 23, 23, 20, 16, 12, 7, 4, 0, 0, 0, 5, 12]),
			(&[0, 7, 8, 9, 10, 11], &[180, 149, 120, 90, 59, 30, 0, 0, 0, 0, 0, 0, 0, 5, 12, 18]),
			(
				&[0, 22, 23, 28, 30, 32, 54, 55],
				&[
					180, 149, 120, 90, 59, 30, 0, 0, 0, 5, 12, 18, 23, 30, 36, 41, 48, 54, 59, 66, 72, 77, 77, 65, 52, 39, 25, 13, 0, 0, 0, 0, 0, 0, 5, 12, 18, 23, 30, 36, 41, 48, 54, 59, 66, 72, 77, 84, 90, 95, 102, 108, 113, 120, 120, 100, 79, 59, 40, 20, 0, 0, 0, 5,
				],
			),
		];
		for (hits, shown) in trains {
			let mut health = 450.0;
			// (one long before them, the session's first)
			let mut changes: Vec<(f32, Option<(f64, f64)>)> = vec![(0.0, Some((health, 500.0)))];
			for hit in hits {
				health -= 30.0;
				changes.push(((100 + hit) as f32 / 60.0, Some((health, 500.0))));
			}
			let flashes = flashes(&Steps { file: true, changes: Vec::new() }, &Steps { file: Some((500.0, 500.0)), changes });
			for (frame, shown) in shown.iter().enumerate() {
				let now = 100.0 + frame as f64;
				let &(_, start, from) = flashes.iter().rev().find(|(at, ..)| frames_between(*at as f64 * 60.0, now) >= 0).expect("a flash");
				let flash = Flash { before: frames_between(start, now), from };
				assert!((flash.shown().transparency() * 180.0 - *shown as f64).abs() < 1.01, "{hits:?} frame {frame}: {flash:?}, {shown} of 180");
			}
		}
	}

	/// The Unibar after trains of calls turning chat off and on, frame by frame, as a 0.747 client has it (calls in the Heartbeats
	/// of these frames; its width from the frame after the first one's on; r-interface's data/studio/topbar-motion.json).
	#[test]
	fn the_unibar_follows_a_client_through_trains_of_calls() {
		let trains: [(bool, &[u32], &[i32]); 3] = [
			(false, &[0, 12, 15, 21], &[52, 77, 80, 87, 90, 92, 93, 94, 95, 95, 95, 95, 95, 70, 67, 60, 83, 84, 89, 91, 93, 94, 69, 66, 60, 57, 55, 54, 53, 52]),
			(true, &[0, 3, 4], &[96, 70, 67, 60, 83, 59, 60, 56, 55, 53, 53, 52]),
			(false, &[0, 7, 9, 10, 11, 18], &[52, 77, 80, 87, 90, 92, 93, 94, 69, 66, 85, 61, 87, 85, 91, 92, 93, 94, 95, 70, 66, 60, 57, 55, 54, 53, 52]),
		];
		for (first, calls, widths) in trains {
			for (frame, width) in widths.iter().enumerate() {
				let mut chrome = chrome();
				chrome.switches[0] = first;
				let mut on = first;
				for call in calls {
					on = !on;
					chrome.turns.extend((frame as u32).checked_sub(*call).map(|before| (before, Switch::Chat, on)));
				}
				assert_eq!(chrome.unibar(0).edge() - 68, *width, "{calls:?} frame {frame}");
			}
		}
	}

	/// A client's recording: the local player (DisplayName by a playback's set) with stats, a character whose Humanoid
	/// holds `health`, the switches all on; what `actions` then change.
	pub(crate) fn recording(health: f32, actions: serde_json::Value) -> (Document, super::super::playback::Playback) {
		use crate::scene::build::ModelBuilder;
		use crate::scene::build::PartSpec;
		use rbx_dom_weak::InstanceBuilder;
		let mut model = ModelBuilder::new("Scene");
		let me = model.child(model.model, InstanceBuilder::new("Model").with_name("Me"));
		let head = model.part(&PartSpec { name: "Head".into(), ..Default::default() });
		model.dom.transfer_within(head, me);
		model.child(me, InstanceBuilder::new("Humanoid").with_property("Health_XML", health));
		let root = model.dom.root_ref();
		let players = model.dom.insert(root, InstanceBuilder::new("Players").with_name("~Players"));
		let player = model.dom.insert(players, InstanceBuilder::new("Player").with_name("Player").with_property("Character", Variant::Ref(me)));
		let stats = model.dom.insert(player, InstanceBuilder::new("Folder").with_name("leaderstats"));
		model.dom.insert(stats, InstanceBuilder::new("IntValue").with_name("Coins").with_property("Value", 120i64));
		model.dom.insert(stats, InstanceBuilder::new("StringValue").with_name("Rank").with_property("Value", "Gold".to_string()));
		model.dom.insert(root, InstanceBuilder::new("StarterGui").with_name("~StarterGui").with_property("Chat", true).with_property("PlayerList", true).with_property("Health", true).with_property("TopbarEnabled", true));
		let mut document = model.into_document();
		document.play = true;
		let playback: super::super::playback::Playback = serde_json::from_value(serde_json::json!({ "actions": actions, "play": true })).unwrap();
		(document, playback)
	}

	/// The chrome of a moment, from the document at it.
	fn at(document: &mut Document, playback: &super::super::playback::Playback, time: f32) -> Chrome {
		let resolved = playback.resolve_at(document, time).unwrap();
		let undo = resolved.apply_state(document).unwrap();
		let chrome = read(document, &resolved, Device::Desktop).expect("a recording of play");
		undo.restore(document);
		chrome
	}

	#[test]
	fn a_recording_becomes_the_chrome_at_a_moment() {
		let (mut document, playback) = recording(
			100.0,
			serde_json::json!([
				{"at": 0, "set": {"DisplayName": "The Player"}, "target": "~Players.Player"},
				{"at": 0.2, "set": {"Health": 60}, "target": "Scene.Me.Humanoid"},
				{"at": 0.5, "set": {"Chat": false}, "target": "~StarterGui"},
				{"at": 0.6, "set": {"Health": 40}, "target": "Scene.Me.Humanoid"},
				{"at": 0.6, "set": {"Value": 135}, "target": "~Players.Player.leaderstats.Coins"}
			]),
		);
		let chrome = at(&mut document, &playback, 0.7);
		assert_eq!(chrome.name, "The Player");
		assert_eq!(chrome.stats, [Stat { class: "IntValue", name: "Coins".into(), value: StatValue::Number(135.0) }, Stat { class: "StringValue", name: "Rank".into(), value: StatValue::Text("Gold".into()) }]);
		assert_eq!(chrome.turns, [(12, Switch::Chat, false)]);
		assert!(!chrome.on(Switch::Chat) && chrome.on(Switch::PlayerList) && chrome.band_start() == 120.0);
		let humanoid = chrome.humanoid.expect("its character's Humanoid");
		// (the first hit's a frame ahead, the second's from where its fade is)
		assert_eq!(humanoid, Humanoid { health: 40.0, max: 100.0, flashes: vec![Flash { before: 31, from: 1.0 }, Flash { before: 6, from: faded(16) }] });
		// before the moment's window nothing is the recording's: the file's state
		let early = at(&mut document, &playback, 0.05);
		assert!(early.turns.is_empty() && early.humanoid.as_ref().expect("its Humanoid").flashes.is_empty() && early.on(Switch::Chat));
		// 2 s on, the flashes are long over
		let late = at(&mut document, &playback, 2.0);
		assert!(late.turns.is_empty() && !late.on(Switch::Chat));
		assert_eq!(late.humanoid, Some(Humanoid { health: 40.0, max: 100.0, flashes: Vec::new() }));
	}

	/// The GUI is the frame's the world shows: a moment rounded to just before a frame shows the frame before, for both.
	#[test]
	fn the_chrome_is_the_frames_the_world_shows() {
		// (a first hit long before, whose bar and flash have loaded)
		let (mut document, playback) = recording(
			100.0,
			serde_json::json!([
				{"at": 0.1, "set": {"Health": 90}, "target": "Scene.Me.Humanoid"},
				{"at": 0.2, "set": {"Health": 100}, "target": "Scene.Me.Humanoid"},
				{"at": 1.53333, "set": {"Health": 60}, "target": "Scene.Me.Humanoid"}
			]),
		);
		for (time, hurt) in [(1.53333f32, false), (92.0 / 60.0, true), (1.54, true)] {
			let resolved = playback.resolve_at(&document, time).unwrap();
			let undo = resolved.apply_state(&mut document).unwrap();
			let humanoid = document.dom.descendants().find(|instance| instance.class == "Humanoid").unwrap();
			let world = props::f32(humanoid, "Health", 100.0) < 100.0;
			let chrome = read(&document, &resolved, Device::Desktop).unwrap().humanoid.unwrap();
			undo.restore(&mut document);
			assert_eq!((world, chrome.health < 100.0, !chrome.flashes.is_empty()), (hurt, hurt, hurt), "at {time}");
		}
		// far into a recording, where two f32 times a frame apart no longer differ by a frame to the microsecond
		let (mut document, playback) = recording(100.0, serde_json::json!([{"at": 600.0, "set": {"Health": 60}, "target": "Scene.Me.Humanoid"}]));
		let chrome = at(&mut document, &playback, 600.0 + 20.0 / 60.0);
		assert_eq!(chrome.humanoid.unwrap().flashes, [Flash { before: 21, from: 1.0 }]);
	}

	#[test]
	fn a_drop_while_health_is_off_is_seen_when_it_returns() {
		let (mut document, playback) = recording(
			100.0,
			serde_json::json!([
				{"at": 0.2, "set": {"Health": false}, "target": "~StarterGui"},
				{"at": 0.3, "set": {"Health": 30}, "target": "Scene.Me.Humanoid"},
				{"at": 0.5, "set": {"Health": true}, "target": "~StarterGui"}
			]),
		);
		let flashes = |chrome: &Chrome| chrome.humanoid.as_ref().expect("its character's Humanoid").flashes.clone();
		// the drop itself flashes nothing, and the frame of the call that turns Health on shows neither bar nor flash
		assert_eq!(flashes(&at(&mut document, &playback, 29.0 / 60.0)), []);
		let call = at(&mut document, &playback, 0.5);
		assert_eq!((call.shown().health, call.shown().flash), (None, FlashShown::None));
		// (the recording's first, and so a frame ahead of one found later)
		let chrome = at(&mut document, &playback, 0.6);
		assert_eq!(flashes(&chrome), [Flash { before: 6, from: 1.0 }]);
		assert_eq!(chrome.shown().health, Some((30.0, 100.0)));
		let fixture = chrome.drawn_by(Timing::default());
		assert!(fixture.contains("[55] = function() Flash() end,") && !fixture.contains("CoreGuiType.Health"), "{fixture}");
		let off = at(&mut document, &playback, 0.45).drawn_by(Timing::default());
		assert!(off.contains("StarterGui:SetCoreGuiEnabled(Enum.CoreGuiType.Health, false)") && !off.contains("Flash"), "{off}");
	}

	/// The local player's health is its character's, whichever it has then: a new character with that much less health
	/// flashes, and its first hit is not the recording's first.
	#[test]
	fn the_health_is_that_of_the_character_the_player_has() {
		use crate::scene::build::{ModelBuilder, PartSpec};
		use rbx_dom_weak::InstanceBuilder;
		let mut model = ModelBuilder::new("Scene");
		let [me, _] = [("Me", 100.0f32), ("Again", 90.0)].map(|(name, health)| {
			let rig = model.child(model.model, InstanceBuilder::new("Model").with_name(name));
			let head = model.part(&PartSpec { name: "Head".into(), ..Default::default() });
			model.dom.transfer_within(head, rig);
			model.child(rig, InstanceBuilder::new("Humanoid").with_property("Health_XML", health));
			rig
		});
		let root = model.dom.root_ref();
		let players = model.dom.insert(root, InstanceBuilder::new("Players").with_name("~Players"));
		model.dom.insert(players, InstanceBuilder::new("Player").with_name("Player").with_property("Character", Variant::Ref(me)));
		model.dom.insert(root, InstanceBuilder::new("StarterGui").with_name("~StarterGui"));
		let mut document = model.into_document();
		document.play = true;
		let playback: super::super::playback::Playback = serde_json::from_value(serde_json::json!({ "play": true, "actions": [
			// (as a recording has it: a Humanoid out of the world until its character comes)
			{"at": 0.0, "parent": "", "target": "Scene.Again.Humanoid"},
			{"at": 0.5, "set": {"Health": 60}, "target": "Scene.Me.Humanoid"},
			{"at": 1.5, "parent": "", "target": "Scene.Me.Humanoid"},
			{"at": 1.5, "parent": "Scene.Again", "target": "Scene.Again.Humanoid"},
			{"at": 1.5, "set": {"Character": "Scene.Again"}, "target": "~Players.Player"},
			{"at": 2.0, "set": {"Health": 80}, "target": "Scene.Again.Humanoid"},
			{"at": 2.2, "parent": "Scene.Me", "target": "Scene.Me.Humanoid"},
			{"at": 2.2, "set": {"Character": "Scene.Me"}, "target": "~Players.Player"}
		] }))
		.unwrap();
		let mut humanoid = |time: f32| at(&mut document, &playback, time).humanoid.expect("a Humanoid");
		let is = |health: f64, flashes: &[(i64, f64)]| Humanoid { health, max: 100.0, flashes: flashes.iter().map(|&(before, from)| Flash { before, from }).collect() };
		// read from the end of the recording as from its start; the last character 20 lower than the one before, in its flash's fade
		assert_eq!(humanoid(2.2 + 4.0 / 60.0), is(60.0, &[(16, 1.0), (4, faded(3))]));
		assert_eq!(humanoid(0.55), is(60.0, &[(4, 1.0)]));
		// a rise flashes nothing; its first hit does, with no frame sooner
		assert_eq!(humanoid(1.6), is(90.0, &[]));
		assert_eq!(humanoid(2.05), is(80.0, &[(3, 1.0)]));
	}

	/// A client's first hit, frame by frame, against a later one (R15, 0.747 clients, presented frames, kit probe/r-object-R15): the
	/// bar's health and the ImageTransparency drawn from the hit's own frame on (100 and 1: nothing drawn). The first flash comes
	/// up a frame sooner and draws nothing in its own frame, and the bar shows from the third, their images loading; a later
	/// hit's bar shows in its own frame and its flash starts from 1.
	#[test]
	fn the_clients_first_flash_is_a_frame_sooner_and_loads_in_its_first() {
		let (mut document, playback) = recording(
			100.0,
			serde_json::json!([
				{"at": 3.0, "set": {"Health": 60}, "target": "Scene.Me.Humanoid"},
				{"at": 4.5, "set": {"Health": 100}, "target": "Scene.Me.Humanoid"},
				{"at": 5.5, "set": {"Health": 60}, "target": "Scene.Me.Humanoid"}
			]),
		);
		let drawn = |document: &mut Document, frame: i64| {
			let chrome = at(document, &playback, frame as f32 / 60.0);
			(chrome.shown().health.map(|(health, _)| health), chrome.shown().flash.transparency())
		};
		// (the client's rows: first 1, 4/6, 3/6, 2/6, 1/6, 0, 0, 0, then its fade, the bar from the third; later 1, 5/6, 4/6, ...)
		let first = [1.0, 4.0 / 6.0, 3.0 / 6.0, 2.0 / 6.0, 1.0 / 6.0, 0.0, 0.0, 0.0, 1.0 / 30.0];
		let later = [1.0, 5.0 / 6.0, 4.0 / 6.0, 3.0 / 6.0, 2.0 / 6.0, 1.0 / 6.0, 0.0, 0.0, 0.0, 1.0 / 30.0];
		assert_eq!(drawn(&mut document, 179), (Some(100.0), 1.0));
		for (hit, rows, bar) in [(180, first.as_slice(), 2), (330, later.as_slice(), 0)] {
			for (k, transparency) in rows.iter().enumerate() {
				let (health, shown) = drawn(&mut document, hit + k as i64);
				let bar_health = if k < bar { 100.0 } else { 60.0 };
				assert!(health == Some(bar_health) && (shown - transparency).abs() < 1e-6, "hit at {hit}, frame {k}: {health:?} {shown}, the client {bar_health} {transparency}");
			}
		}
	}

	/// What makes a client's flashes (R15, 0.747 clients): its bar holds 100 of 100 before the player's first character and
	/// keeps the last one's while it has none, and a drop counts against the MaxHealth the bar held.
	#[test]
	fn the_bar_starts_at_100_and_keeps_a_gone_characters_health() {
		let health = |file: Option<(f64, f64)>, changes: &[(f32, Option<(f64, f64)>)]| Steps { file, changes: changes.to_vec() };
		let on = Steps { file: true, changes: Vec::new() };
		let starts = |flashes: Vec<(f32, f64, f64)>| flashes.iter().map(|&(_, start, _)| (start * 1000.0).round() / 1000.0).collect::<Vec<_>>();
		// a character at 50 of 100 coming to none flashes, the first (a frame sooner); a hit later counts from its own frame
		assert_eq!(starts(flashes(&on, &health(None, &[(0.5, Some((50.0, 100.0))), (1.5, Some((30.0, 100.0)))]))), [29.0, 90.0]);
		// one at 96 does not; one at 90 of 1000 does (10 of the bar's 100); one the recording starts with at 50 does, in its first frame
		assert_eq!(starts(flashes(&on, &health(None, &[(0.5, Some((96.0, 100.0)))]))), [] as [f64; 0]);
		assert_eq!(starts(flashes(&on, &health(None, &[(0.5, Some((90.0, 1000.0))), (1.5, Some((900.0, 1000.0))), (2.5, Some((850.0, 1000.0)))]))), [29.0, 150.0]);
		assert_eq!(starts(flashes(&on, &health(Some((50.0, 100.0)), &[]))), [-1.0]);
		// at 40, then none, then a character at 60: nothing (the bar kept 40)
		assert_eq!(starts(flashes(&on, &health(Some((100.0, 100.0)), &[(0.2, Some((40.0, 100.0))), (0.5, None), (1.0, Some((60.0, 100.0)))]))), [11.0]);
		// a drop found as Health is turned on, the first: from the frame of the call (a later one's a frame after)
		let off_on = Steps { file: false, changes: vec![(0.5, true)] };
		assert_eq!(starts(flashes(&off_on, &health(Some((100.0, 100.0)), &[(0.3, Some((60.0, 100.0)))]))), [30.0]);
	}

	/// The recording's chrome at each of its first frames.
	pub(crate) fn frames(document: &mut Document, playback: &super::super::playback::Playback, count: u32) -> Vec<Chrome> {
		(0..count).map(|frame| at(document, playback, frame as f32 / 60.0)).collect()
	}

	/// The frames' states as a clip asks for them: each once, in the frames that show it.
	fn stretches(frames: &[Chrome]) -> Vec<Stretch<'_>> {
		let mut stretches: Vec<(String, Stretch)> = Vec::new();
		for chrome in frames {
			let frame = chrome.frame().expect("a frame of a recording");
			let picture = chrome.picture();
			match stretches.iter().position(|(drawn, _)| *drawn == picture) {
				Some(index) if index + 1 == stretches.len() => stretches[index].1.last = frame,
				Some(_) => {}
				None => stretches.push((picture, Stretch { first: frame, last: frame, chrome })),
			}
		}
		stretches.into_iter().map(|(_, stretch)| stretch).collect()
	}

	#[test]
	fn a_moments_chrome_tells_the_frames_after_it() {
		let (mut document, playback) = recording(
			100.0,
			serde_json::json!([
				{"at": 0, "set": {"DisplayName": "The Player"}, "target": "~Players.Player"},
				{"at": 0.2, "set": {"Health": 60}, "target": "Scene.Me.Humanoid"},
				{"at": 0.5, "set": {"Chat": false}, "target": "~StarterGui"},
				{"at": 0.6, "set": {"Health": 40}, "target": "Scene.Me.Humanoid"},
				{"at": 0.7, "set": {"Health": 41}, "target": "Scene.Me.Humanoid"},
				{"at": 0.9, "set": {"Value": 135}, "target": "~Players.Player.leaderstats.Coins"}
			]),
		);
		let frames = frames(&mut document, &playback, 80);
		for (frame, chrome) in frames.iter().enumerate() {
			let later = frames[0].later(frame as f32 / 60.0).expect("the recording says");
			assert_eq!(later, *chrome, "frame {frame}");
			assert_eq!(later.frame(), Some(frame as i64));
			assert_eq!(later.picture(), chrome.picture(), "frame {frame}");
		}
		// a moment between two frames shows the first of them
		assert_eq!(frames[0].later(0.21), Some(frames[12].clone()));
	}

	/// r-engine writes a property that changes every frame as a tween's keys (their times to five decimals, those on a line left
	/// out): a frame's health is the one at that frame, not a part of the way to the next one's.
	#[test]
	fn health_that_changes_every_frame_is_each_frames_own() {
		let (mut document, mut playback) = recording(100.0, serde_json::json!([]));
		playback.tweens = serde_json::from_value(serde_json::json!([{"target": "Scene.Me.Humanoid", "property": "Health", "keys": [
			{"at": 0.68333, "value": 100.0}, {"at": 0.7, "value": 60.0}, {"at": 0.73333, "value": 60.0}, {"at": 0.75, "value": 58.0}, {"at": 0.85, "value": 70.0}, {"at": 0.86667, "value": 40.0}
		]}])).unwrap();
		let shown = |chrome: &Chrome| chrome.humanoid.clone().map(|humanoid| (humanoid.health, humanoid.flashes)).expect("its Humanoid");
		let flash = |before: i64, from: f64| Flash { before, from };
		// the frame before the hit (41) shows none of it; the hit is the recording's first, whose own frame draws neither the
		// flash nor the bar, and the next the flash alone
		assert_eq!(shown(&at(&mut document, &playback, 41.0 / 60.0)), (100.0, vec![]));
		assert_eq!(shown(&at(&mut document, &playback, 42.0 / 60.0)), (100.0, vec![]));
		assert_eq!(shown(&at(&mut document, &playback, 43.0 / 60.0)), (100.0, vec![flash(2, 1.0)]));
		assert_eq!(shown(&at(&mut document, &playback, 44.0 / 60.0)), (60.0, vec![flash(3, 1.0)]));
		// it rises 2 a frame, and a drop of 30 in the flash's fade starts it again
		for frame in 45..52 {
			let (health, flashes) = shown(&at(&mut document, &playback, frame as f32 / 60.0));
			assert!((health - (58.0 + 2.0 * (frame - 45) as f64)).abs() < 0.01 && flashes == [flash(frame - 41, 1.0)], "frame {frame}: {health}, {flashes:?}");
		}
		let late = at(&mut document, &playback, 52.0 / 60.0);
		assert_eq!(shown(&late), (40.0, vec![flash(11, 1.0), flash(0, faded(2))]));
		assert_eq!(at(&mut document, &playback, 0.0).later(52.0 / 60.0), Some(late));
	}

	#[test]
	fn a_hits_frames_are_one_run() {
		let (mut document, playback) = recording(
			100.0,
			serde_json::json!([
				{"at": 0.5, "set": {"Health": 60}, "target": "Scene.Me.Humanoid"},
				{"at": 0.6, "set": {"Value": 135}, "target": "~Players.Player.leaderstats.Coins"},
				{"at": 2.0, "set": {"Health": 40}, "target": "Scene.Me.Humanoid"}
			]),
		);
		let frames = frames(&mut document, &playback, 200);
		let stretches = stretches(&frames);
		// full health, the first hit's own frame too (neither its flash nor the bar draws yet); its flash without the bar, three
		// shades coming up with it, its fullest, with the stat's new value its fullest, 29 shades of its fade; settled. The
		// second's none yet, five coming up, its fullest, its fade's 29; settled as it began
		assert_eq!(stretches.len(), 1 + 1 + 3 + 1 + 1 + 29 + 1 + 1 + 5 + 1 + 29);
		for timing in R_INTERFACES {
			let runs = super::runs(&stretches, 120, timing);
			assert_eq!(runs.iter().map(|run| (run.drawn.len(), run.frames)).collect::<Vec<_>>(), [(37, 39), (36, 38)], "{timing:?}");
			// full health in the frame before the hit, and every state in a frame after the one before it
			assert!(runs[0].drawn.iter().enumerate().all(|(place, (index, _))| place == *index) && runs[0].drawn.windows(2).all(|pair| pair[0].1 < pair[1].1));
			// hit in the hit's own frame (the run's frame 60 is the recording's 29), which it does not draw, the bar from the hit's
			// third frame, and the stat's new value in the frame that shows it (36 is 0.6 s)
			let fixture = &runs[0].fixture;
			assert!(fixture.contains("[61] = function() Flash() end,") && runs[0].drawn[1].1 == 2, "{fixture}");
			assert!(fixture.contains("[63] = function() for V = Humanoid.Health, 60.0, -4.0 do Humanoid.Health = V end Humanoid.Health = 60.0 end,"), "{fixture}");
			assert!(fixture.contains("[67] = function() Stats:GetChildren()[1].Value = 135.0 end,"), "{fixture}");
		}
		// a run draws so many frames at most
		let short = super::runs(&stretches, 16, Timing::default());
		assert!(short.iter().all(|run| run.frames <= 16) && short.iter().map(|run| run.drawn.len()).sum::<usize>() == stretches.len());
	}

	/// With an r-interface that shows a call made in a Heartbeat a frame later itself, the fixture makes each when it was made; with
	/// one that does not, it makes what a client shows late a frame later. Its flashes alike.
	#[test]
	fn the_fixture_is_written_for_the_r_interface_that_draws_it() {
		let mut chrome = chrome();
		chrome.turns = vec![(20, Switch::Chat, false), (15, Switch::PlayerList, false), (10, Switch::PlayerList, true), (5, Switch::Health, false), (0, Switch::Health, true)];
		let has = |fixture: &str, lines: &[&str]| {
			for line in lines {
				assert!(fixture.contains(line), "{line} in {fixture}");
			}
		};
		let call = |frame: u32, call: &str| format!("[{frame}] = function() StarterGui:SetCoreGuiEnabled(Enum.CoreGuiType.{call}) end,");
		let early = chrome.drawn_by(R_INTERFACES[0]);
		has(&early, &[&call(41, "Chat, false"), &call(45, "PlayerList, false"), &call(51, "PlayerList, true"), "\tStarterGui:SetCoreGuiEnabled(Enum.CoreGuiType.Health, false)\n"]);
		assert!(!early.contains("Health, true"), "not shown yet: {early}");
		has(&chrome.drawn_by(R_INTERFACES[1]), &[&call(40, "Chat, false"), &call(51, "PlayerList, true")]);
		for late in [R_INTERFACES[2], CLIENT] {
			has(&chrome.drawn_by(late), &[&call(40, "Chat, false"), &call(45, "PlayerList, false"), &call(50, "PlayerList, true"), &call(60, "Health, true")]);
		}
		// a flash: a run's first hit counts from the frame before its Heartbeat's, with each of them
		chrome.turns.clear();
		let flash = |before: i64, from: f64| Some(Humanoid { health: 60.0, max: 100.0, flashes: vec![Flash { before, from }] });
		let hit = |frame: u32| format!("[{frame}] = function() Flash() end,");
		chrome.humanoid = flash(10, 1.0);
		R_INTERFACES.iter().for_each(|r_interface| has(&chrome.drawn_by(*r_interface), &[&hit(51)]));
		// one started again in a fade: the flash that fades and it, the second a frame sooner with an r-interface whose hits are late, which
		// looks at the fade a frame sooner too
		chrome.humanoid = flash(3, faded(10));
		R_INTERFACES[..2].iter().for_each(|r_interface| has(&chrome.drawn_by(*r_interface), &[&hit(40), &hit(58)]));
		R_INTERFACES[2..].iter().for_each(|r_interface| has(&chrome.drawn_by(*r_interface), &[&hit(39), &hit(57)]));
		// in the frame it counts from it shows where the fade was: no hit yet, with an r-interface whose hits are not late
		chrome.humanoid = flash(0, faded(10));
		R_INTERFACES[..2].iter().for_each(|r_interface| has(&chrome.drawn_by(*r_interface), &[&hit(43)]));
		R_INTERFACES[2..].iter().for_each(|r_interface| has(&chrome.drawn_by(*r_interface), &[&hit(42), &hit(60)]));
		// one held: with an r-interface that holds none, that of a hit whose fade starts when its does
		chrome.humanoid = flash(3, 0.0);
		R_INTERFACES[..3].iter().for_each(|r_interface| has(&chrome.drawn_by(*r_interface), &[&hit(51)]));
		has(&chrome.drawn_by(CLIENT), &[&hit(51), &hit(57)]);
		// while Health is off there is none, and the character has its health, and is followed, before Health goes off
		chrome.switches[2] = false;
		for r_interface in R_INTERFACES {
			let fixture = chrome.drawn_by(r_interface);
			assert!(!fixture.contains("Flash") && fixture.find("Player.Character = Character").unwrap() < fixture.find("Health, false)").unwrap(), "{fixture}");
		}
	}

	/// After several calls of chat an r-interface that takes each call's steps anew is given the one call that leaves the Unibar nearest
	/// to where a client has it, with chat's glyph as there.
	#[test]
	fn an_older_r_interfaces_unibar_is_near_a_clients() {
		let mut chrome = chrome();
		// off and, a frame later, on again: in the frame after, at 160 on its way to 164
		chrome.turns = vec![(2, Switch::Chat, false), (1, Switch::Chat, true)];
		assert_eq!(chrome.unibar(0).shown(), UnibarShown::At(160, true));
		let calls = |timing: Timing| chrome.drawn_by(timing).lines().filter(|line| line.contains("] = function() StarterGui")).map(|line| line.trim().to_string()).collect::<Vec<_>>();
		let call = |frame: u32, on: bool| format!("[{frame}] = function() StarterGui:SetCoreGuiEnabled(Enum.CoreGuiType.Chat, {on}) end,");
		assert_eq!(calls(R_INTERFACES[0]), [call(56, true)]);
		assert_eq!(calls(R_INTERFACES[1]), [call(55, true)]);
		assert_eq!(calls(R_INTERFACES[2]), [call(55, true)]);
		assert!(chrome.drawn_by(R_INTERFACES[2]).contains("\tStarterGui:SetCoreGuiEnabled(Enum.CoreGuiType.Chat, false)\n"));
		assert_eq!(calls(CLIENT), [call(58, false), call(59, true)]);
	}

	/// The ImageTransparency so many frames into a fade.
	fn faded(frames: i64) -> f64 {
		FlashShown::Fading(frames, false).transparency()
	}

	/// Whatever a recording does, every state is drawn once, by a run that shows in that frame what the state's own fixture
	/// does, and few runs do it.
	#[test]
	fn runs_show_what_each_states_own_fixture_does() {
		let mut seed = 7u64;
		let mut random = move |below: u64| {
			seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
			(seed >> 33) % below
		};
		for case in 0..12 {
			let mut actions = vec![serde_json::json!({"at": 0, "set": {"DisplayName": "The Player"}, "target": "~Players.Player"})];
			let mut health = 100.0f64;
			let mut frame = 0;
			while frame < 220 {
				frame += 1 + random(if case % 2 == 0 { 4 } else { 30 });
				let at = frame as f64 / 60.0;
				let action = match random(6) {
					0 | 1 => {
						health = (health - 1.0 - random(30) as f64).max(0.0);
						serde_json::json!({"at": at, "set": {"Health": health}, "target": "Scene.Me.Humanoid"})
					}
					2 => {
						health = (health + random(40) as f64).min(100.0);
						serde_json::json!({"at": at, "set": {"Health": health}, "target": "Scene.Me.Humanoid"})
					}
					3 => serde_json::json!({"at": at, "set": {"Value": random(900)}, "target": "~Players.Player.leaderstats.Coins"}),
					4 => serde_json::json!({"at": at, "set": {"Value": format!("Rank {}", random(9))}, "target": "~Players.Player.leaderstats.Rank"}),
					_ => {
						let switch = Switch::ALL[random(4) as usize].property();
						serde_json::json!({"at": at, "set": {switch: random(2) == 0}, "target": "~StarterGui"})
					}
				};
				actions.push(action);
			}
			let (mut document, playback) = recording(100.0, serde_json::json!(actions));
			let frames = frames(&mut document, &playback, 240);
			let stretches = stretches(&frames);
			for timing in R_INTERFACES {
				// each state's own fixture has the flash, the health and the list as a client, and with an r-interface that does all as one
				// the Unibar too
				for chrome in &frames {
					let (mut shown, client) = (Script::of(chrome, timing).shown(HEARTBEATS), chrome.shown());
					if timing != CLIENT {
						assert!((shown.flash.transparency() - client.flash.transparency()).abs() < 1e-9, "case {case} {timing:?}: {shown:?}, {client:?}");
						(shown.unibar, shown.flash) = (client.unibar, client.flash);
					}
					assert_eq!(shown, client, "case {case} {timing:?}");
				}
				let runs = super::runs(&stretches, 120, timing);
				let mut drawn = vec![0; stretches.len()];
				for run in &runs {
					assert!(run.frames <= 120 && run.drawn.iter().all(|(_, frame)| *frame < run.frames));
					for (index, _) in &run.drawn {
						drawn[*index] += 1;
					}
				}
				assert!(drawn.iter().all(|&times| times == 1), "case {case} {timing:?}");
				// (an older r-interface's runs end where a hit holds a flash, starts it again or chat is turned half way)
				let most = stretches.len() / if timing == CLIENT { 8 } else { 3 } + 4;
				assert!(runs.len() <= most, "case {case} {timing:?}: {} runs for {} states", runs.len(), stretches.len());
			}
		}
	}

	#[test]
	fn a_still_of_a_place_shows_no_chrome() {
		let (mut document, playback) = recording(100.0, serde_json::json!([]));
		document.play = false;
		let resolved = playback.resolve_at(&document, 0.0).unwrap();
		assert_eq!(read(&document, &resolved, Device::Desktop), None);
	}

	#[test]
	fn luau_literals_read_back() {
		assert_eq!(luau_string("a\"b\\c\n"), "\"a\\\"b\\\\c\\n\"");
		assert_eq!(luau_number(1e21), "1e21");
		assert_eq!(luau_number(f64::NAN), "(0 / 0)");
		assert_eq!(luau_number(-f64::INFINITY), "-math.huge");
	}
}
