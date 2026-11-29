//! Roblox's own GUI over a recording of play: the top bar's menu button and Unibar, the player list, the health bar and
//! the flash of a hit, as a Roblox client running its core scripts draws them over the game's GUI (notes/render.md
//! "Roblox's own GUI"). rur draws them (a play-mode run of a fixture that puts the recording's state in its engine:
//! render::rur::render_chrome); this module reads that state from a client's recording ([`read`]) and writes the fixture
//! ([`Chrome::fixture`]).
//!
//! What a client's recording holds for it (ree since R1; an older recording holds none of it, and the defaults are
//! drawn: everything on, full health, chat on): the switches a game turned in a root `~StarterGui`'s Bool properties
//! (`Chat`, `PlayerList`, `Health`, `TopbarEnabled`) and `set`s of them; the local player (the first Player of the root
//! `~Players`), its DisplayName (`set` at its first frame) and its `leaderstats`; its Character's Humanoid's Health
//! (`Health_XML` at the first frame, then `set`s of `Health` and `MaxHealth`, one value a frame).
//!
//! What moves (the Unibar after chat turns, the player list sliding in, the flash of a hit) depends on the frames before
//! the one drawn, so the fixture starts from the state [`WINDOW`] frames before the moment and replays each frame's
//! changes since: the run's last frame is the moment. A clip's states are drawn as frames of one run where it shows each as
//! its own fixture does ([`runs`]).

use std::sync::Arc;

use rbx_dom_weak::{
	Instance,
	types::{Ref, Variant},
};

use super::{load::Document, playback::Resolved, props};

/// The frames of history a drawn frame's GUI replays, 60 a second: more than anything of it moves for (the Unibar 23
/// frames after chat turns on, the flash of a hit 38, the player list 10).
pub const WINDOW: u32 = 60;

/// The Heartbeats of the run `--time 1` draws after ([`Chrome::fixture`]).
const HEARTBEATS: u32 = WINDOW;

/// A change this many frames old or more moves nothing any more: folded into the state the fixture starts from (a
/// client's flash of a hit ends at its 38th frame: [`FLASH_SETTLED`]; the Unibar's 23rd, the list's slide 10th:
/// [`TURN_SETTLED`]).
const FLASH_SETTLED: u32 = 39;
const TURN_SETTLED: u32 = 24;

/// The frames of a hit in which its flash still comes up, from where an earlier one left it ([`flash`]).
const FLASH_RISE: i64 = 6;

/// rur's frame: the fixture's changes are a frame apart, as a client's at 60 frames a second.
const FRAME: f32 = 1.0 / 60.0;

/// How much later than a frame's time an event is still that frame's: a quarter of a frame, so that neither rounding nor
/// the difference of two f32 times moves an event to another frame.
const SLACK: f32 = 0.25 * FRAME;

/// The kind of device the client ran on: a touch screen shows no player list, a gamepad no menu button or Unibar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Device {
	Desktop,
	Touch,
	Gamepad,
}

impl Device {
	/// rur's and ree's `--device` name.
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

/// A stat the player list shows: its class as rur reads it (an IntConstrainedValue as an IntValue, a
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

/// A change of the local character's Humanoid: what it has from `before` frames before the moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Change {
	pub before: u32,
	/// The Health it had before the change.
	pub from: f64,
	pub health: f64,
	pub max: f64,
	pub kind: ChangeKind,
}

/// How a client shows a change of Health.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ChangeKind {
	/// The bar follows it at once; it flashes nothing (a rise, a small drop).
	Plain,
	/// A hit ([`HURT_DROP`] of MaxHealth or more lost): the bar follows at once, the flash starts in the next frame.
	Hit,
	/// The first hit of the recording: its flash runs a frame ahead of a later hit's (a 0.747 client's first hit, in all
	/// nine sessions that stepped a frame at a time, against thirteen later hits; whether the hit's own frame already
	/// shows it varies, eight to one). A recording that starts after a client's first hit is drawn a frame early there.
	FirstHit,
	/// Health is off (SetCoreGuiEnabled): a client's health script does not follow it: the change flashes nothing, now
	/// or later (see [`Seen`]).
	Quiet,
}

/// A drop that happened while Health was off, seen when Health is turned on again: a client's health script then
/// compares the health it last followed with the one it finds, and flashes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Seen {
	/// Frames before the moment Health was turned on.
	pub before: u32,
	/// The health it last followed, and the one it finds.
	pub from: f64,
	pub health: f64,
	pub max: f64,
}

/// The local character's Humanoid: its (Health, MaxHealth) [`WINDOW`] frames before the moment, each change since, and
/// the drops a client sees when Health is turned on again.
#[derive(Clone, Debug, PartialEq)]
pub struct Humanoid {
	pub start: (f64, f64),
	pub changes: Vec<Change>,
	pub seen: Vec<Seen>,
}

/// The least drop of Health, a share of MaxHealth, that flashes ([`super::chrome`]: rur's, measured in clients).
const HURT_DROP: f64 = 0.05;

/// Roblox's own GUI at a moment of a recording of play: what rur is given to draw it.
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
	/// Each switch turned since: (frames before the moment, the switch, on).
	pub turns: Vec<(u32, Switch, bool)>,
	/// The local character's Humanoid, when it has a character with one.
	pub humanoid: Option<Humanoid>,
	/// Where in its recording it was read.
	origin: Origin,
}

impl Chrome {
	/// Whether `switch` is on at the moment.
	pub fn on(&self, switch: Switch) -> bool {
		let index = Switch::ALL.iter().position(|&each| each == switch).unwrap_or(0);
		self.turns.iter().rev().find(|(_, each, _)| *each == switch).map_or(self.switches[index], |&(_, _, on)| on)
	}

	/// Where the top bar's band right of Roblox's buttons starts at the moment (GuiService.TopbarInset's left edge, where
	/// a TopbarSafeInsets ScreenGui is laid out; rur's chrome::band_start): 164, 120 with chat off, 0 on a gamepad, which
	/// shows no buttons.
	pub fn band_start(&self) -> f32 {
		match self.device {
			Device::Gamepad => 0.0,
			_ if self.on(Switch::Chat) => 164.0,
			_ => 120.0,
		}
	}

	/// The fixture rur runs to draw it: a play-mode client whose engine is put in the state [`WINDOW`] frames before the
	/// moment at its mount (frame 0: drawn as settled), then given each frame's changes in the frame a client made them,
	/// so that the frame rur draws at `--time 1` is the moment. The device heads it as a comment, so that the content says
	/// all rur is given. The DisplayName is written by the fixture: rur's engine environment (`RUR_PLAYER_DISPLAY`) is its
	/// service's for life, and a run with another is drawn by a process of its own, half a second each.
	///
	/// This one, for a rur that shows every call at once (v0.15.0), names the picture: [`Chrome::drawn_by`] is the one run.
	pub fn fixture(&self) -> String {
		Script::of(self, Timing::default()).luau(false)
	}

	/// [`Chrome::fixture`] for a rur of `timing`.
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

/// Which of a run's calls a rur build shows a frame late, as a client shows what a script does in a Heartbeat handler
/// (render::rur::chrome_timing finds it out of the build). What a build does not, the fixture makes a frame later itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Timing {
	/// Chat's switch (rur d828959 on).
	pub chat: bool,
	/// Health's switch, and PlayerList and TopbarEnabled turned on (rur 301350c on).
	pub calls: bool,
	/// The flash of every hit of a run but its first, and that of a drop found when Health is turned on (rur 301350c on).
	pub hits: bool,
}

/// A write of the fixture's run, in a frame of it.
#[derive(Clone, Debug, PartialEq)]
enum Write {
	/// The Humanoid's Health, in one write.
	Health { health: f64, max: f64 },
	/// A drop that flashes nothing.
	Quiet { health: f64, max: f64 },
	/// A hit: Health back up to `from`, then down.
	Hit { from: f64, health: f64, max: f64 },
	Turn(Switch, bool),
	/// A stat's value (its place in [`Chrome::stats`]).
	Stat(usize, StatValue),
}

type Writes = std::collections::BTreeMap<u32, Vec<Write>>;

impl Write {
	fn luau(&self) -> String {
		match self {
			Write::Health { health, max } => format!("Humanoid.MaxHealth = {} Humanoid.Health = {}", luau_number(*max), luau_number(*health)),
			Write::Quiet { health, max } => quiet_writes(*health, *max),
			Write::Hit { from, health, max } => hit_writes(*from, *health, *max),
			Write::Turn(switch, on) => switch.call(*on),
			Write::Stat(index, value) => format!("Stats:GetChildren()[{}].Value = {}", index + 1, value.luau()),
		}
	}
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
/// mount's first; rur draws `--time 1` after the 60th, and a change made in the n-th is (61 - n) frames old in it: the flash
/// of a hit at the 60th 0.833 transparent, the Unibar's edge 138), for a rur build of `timing`.
#[derive(Clone)]
struct Script<'a> {
	start: &'a Chrome,
	timing: Timing,
	writes: Writes,
	/// Whether the recording's first hit came before it (`None`: nothing tells, and nothing shows it).
	hurt: Option<bool>,
}

impl<'a> Script<'a> {
	/// The run whose frame [`HEARTBEATS`] is `chrome`.
	fn of(chrome: &'a Chrome, timing: Timing) -> Self {
		let mut writes = Writes::new();
		let mut push = |frame: u32, write: Write| writes.entry(frame).or_default().push(write);
		if let Some(humanoid) = &chrome.humanoid {
			for change in &humanoid.changes {
				let frame = HEARTBEATS - change.before;
				let (health, max) = (change.health, change.max);
				match change.kind {
					_ if timing.hits => push(frame, Write::Health { health, max }),
					ChangeKind::Plain | ChangeKind::FirstHit => push(frame, Write::Health { health, max }),
					ChangeKind::Quiet => push(frame, Write::Quiet { health, max }),
					ChangeKind::Hit => {
						// the bar at once, the hit a frame later: the drop made again in one write
						push(frame, Write::Quiet { health, max });
						if frame < HEARTBEATS {
							push(frame + 1, Write::Hit { from: change.from, health, max });
						}
					}
				}
			}
			for seen in humanoid.seen.iter().filter(|_| !timing.hits) {
				// (the script that turned Health on finds the drop a frame after the one it was turned on in: frame
				// 61 - before of the call, then the drop itself)
				if let Some(frame) = (HEARTBEATS + 2).checked_sub(seen.before).filter(|frame| *frame <= HEARTBEATS) {
					push(frame, Write::Hit { from: seen.from, health: seen.health, max: seen.max });
				}
			}
		}
		for &(before, switch, on) in &chrome.turns {
			if let Some(frame) = switch_frame(switch, on, before, timing) {
				push(frame, Write::Turn(switch, on));
			}
		}
		let hurt = chrome.humanoid.as_ref().and_then(|humanoid| {
			let hits = |kind: ChangeKind| humanoid.changes.iter().any(|change| change.kind == kind);
			if hits(ChangeKind::FirstHit) { Some(false) } else { (hits(ChangeKind::Hit) || !humanoid.seen.is_empty()).then_some(true) }
		});
		Script { start: chrome, timing, writes, hurt }
	}

	/// The health the health bar saw last as the run starts: the start's, but with Health off what it showed before that
	/// ([`Seen`]).
	fn followed(humanoid: &Humanoid, on: bool) -> f64 {
		humanoid.seen.first().filter(|_| !on).map_or(humanoid.start.0, |seen| seen.from)
	}

	/// Its fixture. One drawn frame by frame (`frames`) writes a property in each, so that rur draws each: it keeps the
	/// picture of a frame that wrote none (a health bar a switch turned off stayed in it until the next write).
	fn luau(&self, frames: bool) -> String {
		let start = self.start;
		let mut lines = vec![
			"-- Roblox's own GUI at a moment of a recording of play, drawn by rur for ror (render::rur::render_chrome)".to_string(),
			format!("-- device {}", start.device.name()),
			"return function()".into(),
			"\tlocal Players = game:GetService(\"Players\")".into(),
			"\tlocal StarterGui = game:GetService(\"StarterGui\")".into(),
			"\tlocal Player = Players.LocalPlayer".into(),
			format!("\tPlayer.DisplayName = {}", luau_string(&start.name)),
		];
		let switches = Switch::ALL.into_iter().zip(start.switches).filter(|(_, on)| !on).map(|(switch, _)| format!("\t{}", switch.call(false)));
		// (a build that follows Health while it is on is given the character before Health goes off)
		if !self.timing.hits {
			lines.extend(switches.clone());
		}
		if !start.stats.is_empty() {
			lines.push("\tlocal Stats = Instance.new(\"Folder\")".into());
			lines.push("\tStats.Name = \"leaderstats\"".into());
			for stat in &start.stats {
				lines.push(format!("\tdo local Stat = Instance.new(\"{}\") Stat.Name = {} Stat.Value = {} Stat.Parent = Stats end", stat.class, luau_string(&stat.name), stat.value.luau()));
			}
			lines.push("\tStats.Parent = Player".into());
		}
		if let Some(humanoid) = &start.humanoid {
			let (health, max) = humanoid.start;
			let write = |health: f64| format!("\tHumanoid.Health = {}", luau_number(health));
			let followed = Self::followed(humanoid, start.switches[2]);
			lines.push("\tlocal Character = Instance.new(\"Model\")".into());
			lines.push("\tCharacter.Name = Player.Name".into());
			lines.push("\tlocal Humanoid = Instance.new(\"Humanoid\")".into());
			lines.push("\tHumanoid.Parent = Character".into());
			lines.push("\tCharacter.Parent = workspace".into());
			if self.timing.hits {
				// (its health before the health bar follows it: no hit; then one, long over, when the run's are not its first)
				lines.push(format!("\tHumanoid.MaxHealth = {}", luau_number(max)));
				lines.push(write(followed));
				lines.push("\tPlayer.Character = Character".into());
				if self.hurt.unwrap_or(true) && max.is_finite() && max > 0.0 {
					lines.extend([max, 0.5 * max, followed].map(write));
				}
			} else {
				lines.push("\tPlayer.Character = Character".into());
				lines.push(format!("\tHumanoid.MaxHealth = {}", luau_number(max)));
				lines.push(write(health));
			}
			if self.timing.hits {
				lines.extend(switches.clone());
				if followed != health {
					lines.push(write(health));
				}
			}
		} else if self.timing.hits {
			lines.extend(switches);
		}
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

	/// What it shows after its Heartbeat `heartbeat`.
	fn shown(&self, heartbeat: u32) -> Shown {
		let start = self.start;
		let mut switches = start.switches.map(|on| (on, None));
		let mut stats: Vec<StatValue> = start.stats.iter().map(|stat| stat.value.clone()).collect();
		let mut body = start.humanoid.as_ref().map(|humanoid| {
			let (health, max) = humanoid.start;
			if self.timing.hits {
				let hit = self.hurt.unwrap_or(true).then_some((i64::MIN / 2, 1.0));
				Body { health, max, seen: Some(Self::followed(humanoid, start.switches[2])), hit }
			} else {
				let mut body = Body { health: 100.0, max, seen: None, hit: None };
				body.write(0, health, None);
				body
			}
		});
		for (&frame, writes) in self.writes.range(..=heartbeat) {
			for write in writes {
				// (a build that follows Health while it is on sees a call of the same Heartbeat a frame later)
				let on = match switches[2] {
					(on, Some(turned)) if turned == frame => !on,
					(on, _) => on,
				};
				let showing = self.timing.hits.then_some(on);
				match (write, &mut body) {
					(Write::Turn(switch, on), body) => {
						let at = &mut switches[Switch::ALL.iter().position(|each| each == switch).unwrap_or(0)];
						if at.0 != *on {
							*at = (*on, Some(frame));
							if let Some(body) = body
								&& self.timing.hits && *switch == Switch::Health
								&& *on
							{
								body.see(frame, frame as i64 + 1);
							}
						}
					}
					(Write::Stat(index, value), _) => {
						if let Some(stat) = stats.get_mut(*index) {
							*stat = value.clone();
						}
					}
					(Write::Health { health, max }, Some(body)) => {
						body.max = *max;
						body.write(frame, *health, showing);
					}
					(Write::Quiet { health, max }, Some(body)) => {
						// (as [`quiet_writes`] steps)
						body.max = *max;
						let step = 0.04 * max.max(1.0);
						let mut value = body.health;
						let mut steps = 0;
						while value >= *health && steps < 1000 {
							body.write(frame, value, showing);
							value -= step;
							steps += 1;
						}
						body.write(frame, *health, showing);
					}
					(Write::Hit { from, health, max }, Some(body)) => {
						body.max = *max;
						body.write(frame, *from, showing);
						body.write(frame, *health, showing);
					}
					(_, None) => {}
				}
			}
		}
		let now = heartbeat as i64;
		Shown {
			switches: switches.map(|(on, turned)| (on, turned.map(|frame| heartbeat + 1 - frame).filter(|age| *age < TURN_SETTLED))),
			humanoid: body.as_ref().map(|body| (body.health, body.max)),
			flash: body.and_then(|body| body.hit).map(|(frame, from)| (now.saturating_sub(frame), from)).filter(|(age, _)| *age < FLASH_SETTLED as i64).map(|(age, from)| (age, (age <= FLASH_RISE).then_some(from.to_bits()))),
			stats,
		}
	}
}

/// What rur draws of a run in a frame follows from this alone (native/src/engine/chrome.rs `update`: pure in the switches
/// and how long ago they turned, the Humanoid's health, its last hit and how long ago it was, and the stats): two runs
/// alike in it draw the same picture.
#[derive(Clone, Debug, PartialEq)]
struct Shown {
	/// Each switch, and the frames since it turned while anything moves for it ([`TURN_SETTLED`]).
	switches: [(bool, Option<u32>); 4],
	humanoid: Option<(f64, f64)>,
	/// The frames since the last flash started while it shows, and the transparency it started from while that counts.
	flash: Option<(i64, Option<u64>)>,
	stats: Vec<StatValue>,
}

/// A Humanoid as rur follows its health: its Health and MaxHealth, the Health it saw last, the frame the last flash started
/// in and the transparency it started from.
struct Body {
	health: f64,
	max: f64,
	seen: Option<f64>,
	hit: Option<(i64, f64)>,
}

impl Body {
	/// Health written in Heartbeat `frame`: `showing` says whether a build that follows Health while it is on sees it
	/// (`None`: a build that follows every write, whose flash starts in the frame before its Heartbeat's).
	fn write(&mut self, frame: u32, health: f64, showing: Option<bool>) {
		if health == self.health {
			return;
		}
		self.health = health;
		match showing {
			None => {
				let before = self.seen.replace(health).unwrap_or(self.max);
				self.hit(before, frame, frame as i64 - 1);
			}
			Some(true) => self.see(frame, frame as i64),
			Some(false) => {}
		}
	}

	/// The health bar finds Health as it is, in Heartbeat `frame`: a drop flashes from frame `start`, a run's first one a
	/// frame sooner.
	fn see(&mut self, frame: u32, start: i64) {
		if let Some(before) = self.seen.replace(self.health) {
			let first = self.hit.is_none() as i64;
			self.hit(before, frame, start - first);
		}
	}

	fn hit(&mut self, before: f64, frame: u32, start: i64) {
		if before - self.health >= HURT_DROP * self.max - 1e-9 && before > self.health {
			let from = self.hit.map_or(1.0, |(hit, from)| flash((frame as i64 - 1).saturating_sub(hit), from));
			self.hit = Some((start, from));
		}
	}
}

/// The flash's transparency `frames` frames into a hit that started from `from` (rur's chrome.rs `hurt_transparency`).
fn flash(frames: i64, from: f64) -> f64 {
	let time = frames.max(0) as f64 / 60.0;
	if time < 0.1 {
		from * (1.0 - time / 0.1)
	} else if time < 2.0 / 15.0 {
		0.0
	} else {
		((time - 2.0 / 15.0) / 0.5).min(1.0)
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

/// The fewest runs that draw `stretches` (in order, each state once) with a rur of `timing`, at most `most` frames each. A
/// run starts in its first state and makes what the states after it show change in the frames they do; a state it would not
/// show exactly as that state's own fixture does ([`Shown`]) starts a run of its own.
pub fn runs(stretches: &[Stretch], most: u32, timing: Timing) -> Vec<Run> {
	let mut runs: Vec<Drawing> = Vec::new();
	for (index, stretch) in stretches.iter().enumerate() {
		if runs.last_mut().is_some_and(|run| run.take(index, stretch, most)) {
			continue;
		}
		// (a state that stays, drawn in the frame nearest the next state's)
		let near = stretches.get(index + 1).is_some_and(|next| next.first > stretch.last && next.first - stretch.last <= GAP);
		let origin = if near { stretch.last } else { stretch.first };
		let stats = stretch.chrome.stats.iter().map(|stat| stat.value.clone()).collect();
		runs.push(Drawing { script: Script::of(stretch.chrome, timing), origin, last: origin, stats, drawn: vec![(index, 0)] });
	}
	runs.into_iter().map(Drawing::finish).collect()
}

/// A run being put together.
struct Drawing<'a> {
	script: Script<'a>,
	/// The recorded frame its Heartbeat [`HEARTBEATS`] is.
	origin: i64,
	/// The last recorded frame it draws.
	last: i64,
	stats: Vec<StatValue>,
	drawn: Vec<(usize, u32)>,
}

impl Drawing<'_> {
	/// Draws `stretch` too, in its first frame, when the run shows there what its own fixture does.
	fn take(&mut self, index: usize, stretch: &Stretch, most: u32) -> bool {
		let (frame, chrome) = (stretch.first, stretch.chrome);
		let start = self.script.start;
		let same_stats = start.stats.len() == chrome.stats.len() && start.stats.iter().zip(&chrome.stats).all(|(a, b)| a.class == b.class && a.name == b.name);
		if frame <= self.last || frame - self.last > GAP || frame - self.origin >= most as i64 || start.device != chrome.device || start.name != chrome.name || !same_stats || start.humanoid.is_some() != chrome.humanoid.is_some() {
			return false;
		}
		let later = (frame - self.origin) as u32;
		let drawn = HEARTBEATS + (self.last - self.origin) as u32;
		let own = Script::of(chrome, self.script.timing);
		let mut script = self.script.clone();
		// (whether a hit came before the run shows in none of its frames so far when nothing told)
		script.hurt = script.hurt.or(own.hurt);
		for (&at, own) in &own.writes {
			let at = at + later;
			if at > drawn {
				script.writes.insert(at, own.clone());
			} else {
				// (a frame the run has drawn: it made these there, and may have made others, which this state starts after)
				let mut made = script.writes.get(&at).into_iter().flatten();
				if !own.iter().all(|write| made.any(|made| made == write)) {
					return false;
				}
			}
		}
		let at = HEARTBEATS + later;
		let stats: Vec<StatValue> = chrome.stats.iter().map(|stat| stat.value.clone()).collect();
		for (place, (was, now)) in self.stats.iter().zip(&stats).enumerate() {
			if was != now {
				script.writes.entry(at).or_default().push(Write::Stat(place, now.clone()));
			}
		}
		if script.shown(at) != own.shown(HEARTBEATS) {
			return false;
		}
		self.script = script;
		self.stats = stats;
		self.last = frame;
		self.drawn.push((index, later));
		true
	}

	fn finish(self) -> Run {
		Run { fixture: self.script.luau(true), drawn: self.drawn, frames: (self.last - self.origin) as u32 + 1 }
	}
}

/// The Heartbeat of the fixture's run a switch's turn is made in, so that the run's drawn frame shows it `before` frames
/// old: in a client the list leaves in the frame of the call (and TopbarEnabled's false with it), everything else is one
/// frame later than the call (the Unibar's first step, the list's first partial frame, the health bar gone or come), by
/// itself with a rur of that timing.
fn switch_frame(switch: Switch, on: bool, before: u32, timing: Timing) -> Option<u32> {
	let late = match (switch, on) {
		(Switch::PlayerList | Switch::TopbarEnabled, false) => false,
		(Switch::Chat, _) => !timing.chat,
		_ => !timing.calls,
	};
	(HEARTBEATS + late as u32).checked_sub(before).filter(|frame| *frame <= HEARTBEATS)
}

/// Luau that makes a hit: Health back up to `from`, then down to `health` in one write, which a client (and rur) sees as
/// the drop it is.
fn hit_writes(from: f64, health: f64, max: f64) -> String {
	format!("Humanoid.MaxHealth = {} Humanoid.Health = {} Humanoid.Health = {}", luau_number(max), luau_number(from), luau_number(health))
}

/// Luau that writes Health down from what it is to `health` (and MaxHealth `max`) in steps smaller than the least drop
/// that flashes ([`HURT_DROP`]), so that none does; a rise in one write.
fn quiet_writes(health: f64, max: f64) -> String {
	format!("Humanoid.MaxHealth = {max} for V = Humanoid.Health, {health}, {step} do Humanoid.Health = V end Humanoid.Health = {health}", max = luau_number(max), health = luau_number(health), step = luau_number(-0.04 * max.max(1.0)))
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

/// Whether a recording of play keeps its Humanoids' live Health (ree since R1, whose client recordings also keep a root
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

/// What of a recording a moment's GUI is read from over time: a switch (1 on, 0 off), the local character's Humanoid's
/// Health and MaxHealth.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Source {
	Switch(Switch),
	Health,
	MaxHealth,
}

impl Source {
	const ALL: [Source; 6] = [Source::Switch(Switch::Chat), Source::Switch(Switch::PlayerList), Source::Switch(Switch::Health), Source::Switch(Switch::TopbarEnabled), Source::Health, Source::MaxHealth];
}

/// A recording's frames and every change of what its GUI is read from ([`Source`]), at the frames they happen in: each
/// moment's GUI is read from it, and the moments' after it ([`Chrome::later`]).
#[derive(Debug)]
pub struct Track {
	frames: Vec<f32>,
	/// Each source's value in the file, and its changes by their times ([`Source::ALL`]'s order).
	values: [(f64, Vec<(f32, f64)>); 6],
	/// Each stat's values by their times ([`Chrome::stats`]' order).
	stats: Vec<Vec<(f32, StatValue)>>,
	/// When the recording's first hit is.
	first_hit: Option<f32>,
}

impl Track {
	fn value(&self, source: Source, time: f32) -> f64 {
		let (file, changes) = &self.values[Source::ALL.iter().position(|&each| each == source).unwrap_or(0)];
		match changes.partition_point(|(at, _)| *at <= time + 1e-6) {
			0 => *file,
			count => changes[count - 1].1,
		}
	}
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
	// the switches (an older recording has no ~StarterGui: all on)
	let starter = root_child(document, "StarterGui");
	let starter_instance = starter.and_then(|starter| dom.get_by_ref(starter));
	// the local character's Humanoid: its Health (a Humanoid's Health_XML is the live Health only in a recording that
	// keeps ~StarterGui; an older one wrote the engine's default, and is drawn at full health)
	let humanoid = player_instance
		.and_then(|player| props::reference(player, "Character"))
		.filter(|&character| super::beams::drawn(document, character))
		.and_then(|character| dom.get_by_ref(character)?.children().iter().copied().find(|&child| dom.get_by_ref(child).is_some_and(|instance| instance.class == "Humanoid")));
	let humanoid_instance = humanoid.and_then(|humanoid| dom.get_by_ref(humanoid));
	// each source's instance and property, and its value before anything changes it
	let place = |source: Source| match source {
		Source::Switch(switch) => (starter, switch.property()),
		Source::Health => (humanoid, "Health"),
		Source::MaxHealth => (humanoid, "MaxHealth"),
	};
	let read = |source: Source, value: &serde_json::Value| match source {
		Source::Switch(_) => Some(value.as_bool().unwrap_or(true) as u8 as f64),
		Source::Health | Source::MaxHealth => number(value),
	};
	let file_max = humanoid.zip(humanoid_instance).map_or(100.0, |(humanoid, instance)| resolved.file_value(humanoid, "MaxHealth").as_ref().and_then(number).unwrap_or_else(|| props::f32(instance, "MaxHealth", 100.0) as f64));
	let file_health = humanoid_instance.filter(|_| keeps_live_health(document)).map_or(file_max, |instance| props::f32(instance, "Health_XML", file_max as f32) as f64);
	let file = |source: Source| match source {
		Source::Switch(switch) => match starter.and_then(|starter| resolved.file_value(starter, switch.property())) {
			Some(value) => value.as_bool().unwrap_or(true) as u8 as f64,
			None => starter_instance.is_none_or(|instance| props::bool(instance, switch.property(), true)) as u8 as f64,
		},
		Source::Health => file_health,
		Source::MaxHealth => file_max,
	};
	let track = resolved.chrome_track((humanoid, stat_places.clone()), || {
		let values = Source::ALL.map(|source| {
			let (instance, property) = place(source);
			let changes = instance.map(|instance| resolved.steps(instance, property)).unwrap_or_default();
			// (a value ror cannot read is the file's)
			(file(source), changes.iter().map(|(at, value)| (*at, read(source, value).unwrap_or_else(|| file(source)))).collect::<Vec<_>>())
		});
		// the recording's first hit (the health it dropped from the file's before the first change)
		let mut health = file_health;
		let mut first_hit = None;
		for &(at, now) in &values[Source::ALL.iter().position(|&source| source == Source::Health).unwrap_or(0)].1 {
			if health - now >= HURT_DROP * file_max - 1e-9 {
				first_hit = Some(at);
				break;
			}
			health = now;
		}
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
		Track { frames: resolved.frames_to_come().to_vec(), values, stats, first_hit }
	});
	Some(Chrome { device, name, stats, ..at(time, humanoid.is_some(), &track) })
}

/// The switches and the Humanoid of a chrome at a frame's time, from the recording over the [`WINDOW`] frames before it
/// (its device, name and stats left for the caller).
fn at(time: f32, has_humanoid: bool, track: &Arc<Track>) -> Chrome {
	// the samples' times: WINDOW frames before that frame, ..., that frame
	let sample = |before: u32| time - before as f32 * FRAME + SLACK;
	let switch_at = |switch: Switch, before: u32| track.value(Source::Switch(switch), sample(before)) != 0.0;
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
		let at = |before: u32| (track.value(Source::Health, sample(before)), track.value(Source::MaxHealth, sample(before)));
		let mut start = at(WINDOW);
		let mut changes = Vec::new();
		let mut seen = Vec::new();
		// what a client's health script followed last (it follows Health while it is on, and looks again when it is
		// turned on)
		let mut followed = start.0;
		let mut was = start;
		let mut was_on = switch_at(Switch::Health, WINDOW);
		for before in (0..WINDOW).rev() {
			let now = at(before);
			let on = switch_at(Switch::Health, before);
			if on && !was_on && followed - now.0 >= HURT_DROP * now.1 - 1e-9 {
				seen.push(Seen { before, from: followed, health: now.0, max: now.1 });
			}
			if now != was {
				let hit = was.0 - now.0 >= HURT_DROP * now.1 - 1e-9;
				let kind = if !on {
					ChangeKind::Quiet
				} else if hit && track.first_hit.is_some_and(|first| (time - before as f32 * FRAME - first).abs() < 0.5 * FRAME) {
					ChangeKind::FirstHit
				} else if hit {
					ChangeKind::Hit
				} else {
					ChangeKind::Plain
				};
				changes.push(Change { before, from: was.0, health: now.0, max: now.1, kind });
				was = now;
			}
			if on {
				followed = now.0;
			}
			was_on = on;
		}
		changes.retain(|change| {
			if change.before >= FLASH_SETTLED {
				start = (change.health, change.max);
			}
			change.before < FLASH_SETTLED
		});
		seen.retain(|seen| seen.before < FLASH_SETTLED);
		Humanoid { start, changes, seen }
	});
	// (what no longer moves is where the fixture starts: a frame's GUI then depends on few frames before it; a Health turn
	// while the flash of what it found may show)
	let found = humanoid.as_ref().is_some_and(|humanoid| !humanoid.seen.is_empty());
	turns.retain(|&(before, switch, on)| {
		let moves = before < if switch == Switch::Health && found { FLASH_SETTLED } else { TURN_SETTLED };
		if !moves {
			switches[Switch::ALL.iter().position(|&each| each == switch).unwrap_or(0)] = on;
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
		chrome.turns.push((3, Switch::Chat, false));
		assert_eq!(chrome.band_start(), 120.0);
		chrome.device = Device::Gamepad;
		assert_eq!(chrome.band_start(), 0.0);
	}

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
		chrome.humanoid = Some(Humanoid { start: (100.0, 100.0), changes: vec![Change { before: 20, from: 100.0, health: 75.0, max: 100.0, kind: ChangeKind::FirstHit }], seen: Vec::new() });
		chrome.turns = vec![(10, Switch::PlayerList, false)];
		let fixture = chrome.fixture();
		assert!(fixture.contains("-- device desktop\n") && fixture.contains("\tPlayer.DisplayName = \"The \\\"Rival\\\"\"\n"), "{fixture}");
		assert!(fixture.contains("StarterGui:SetCoreGuiEnabled(Enum.CoreGuiType.Chat, false)"), "{fixture}");
		assert!(fixture.contains("StarterGui:SetCore(\"TopbarEnabled\", false)"), "{fixture}");
		assert!(!fixture.contains("CoreGuiType.Health, false"), "{fixture}");
		assert!(fixture.contains("Stat.Name = \"Coins\" Stat.Value = 1234.0"), "{fixture}");
		assert!(fixture.contains("Stat.Name = \"Ready\" Stat.Value = true"), "{fixture}");
		assert!(fixture.contains("[40] = function() Humanoid.MaxHealth = 100.0 Humanoid.Health = 75.0 end,"), "{fixture}");
		assert!(fixture.contains("[50] = function() StarterGui:SetCoreGuiEnabled(Enum.CoreGuiType.PlayerList, false) end,"), "{fixture}");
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
		assert_eq!(humanoid.start, (100.0, 100.0));
		assert_eq!(humanoid.changes.iter().map(|change| (change.before, change.health, change.kind)).collect::<Vec<_>>(), [(30, 60.0, ChangeKind::FirstHit), (6, 40.0, ChangeKind::Hit)]);
		assert!(humanoid.seen.is_empty());
		// before the moment's window nothing is the recording's: the file's state
		let early = at(&mut document, &playback, 0.05);
		assert!(early.turns.is_empty() && early.humanoid.as_ref().expect("its Humanoid").changes.is_empty() && early.on(Switch::Chat));
		// 2 s on, the Health change is long settled: the fixture starts from the last state
		let late = at(&mut document, &playback, 2.0);
		assert!(late.turns.is_empty() && !late.on(Switch::Chat));
		let humanoid = late.humanoid.expect("its Humanoid");
		assert_eq!((humanoid.start, humanoid.changes.len()), ((40.0, 100.0), 0));
	}

	/// The GUI is the frame's the world shows: a moment rounded to just before a frame shows the frame before, for both.
	#[test]
	fn the_chrome_is_the_frames_the_world_shows() {
		let (mut document, playback) = recording(100.0, serde_json::json!([{"at": 0.53333, "set": {"Health": 60}, "target": "Scene.Me.Humanoid"}]));
		for (time, hurt) in [(0.53333f32, false), (32.0 / 60.0, true), (0.54, true)] {
			let resolved = playback.resolve_at(&document, time).unwrap();
			let undo = resolved.apply_state(&mut document).unwrap();
			let humanoid = document.dom.descendants().find(|instance| instance.class == "Humanoid").unwrap();
			let world = props::f32(humanoid, "Health", 100.0) < 100.0;
			let chrome = read(&document, &resolved, Device::Desktop).unwrap().humanoid.unwrap();
			undo.restore(&mut document);
			assert_eq!((world, !chrome.changes.is_empty()), (hurt, hurt), "at {time}");
		}
		// far into a recording, where two f32 times a frame apart no longer differ by a frame to the microsecond
		let (mut document, playback) = recording(100.0, serde_json::json!([{"at": 600.0, "set": {"Health": 60}, "target": "Scene.Me.Humanoid"}]));
		let chrome = at(&mut document, &playback, 600.0 + 20.0 / 60.0);
		assert_eq!(chrome.humanoid.unwrap().changes.iter().map(|change| change.before).collect::<Vec<_>>(), [20]);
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
		let chrome = at(&mut document, &playback, 0.6);
		let humanoid = chrome.humanoid.as_ref().expect("its character's Humanoid");
		assert_eq!(humanoid.changes.iter().map(|change| (change.before, change.kind)).collect::<Vec<_>>(), [(18, ChangeKind::Quiet)]);
		assert_eq!(humanoid.seen.iter().map(|seen| (seen.before, seen.from, seen.health)).collect::<Vec<_>>(), [(6, 100.0, 30.0)]);
		let fixture = chrome.fixture();
		assert!(fixture.contains("[42] = function() Humanoid.MaxHealth = 100.0 for V = Humanoid.Health, 30.0, -4.0 do Humanoid.Health = V end Humanoid.Health = 30.0 end,"), "{fixture}");
		assert!(fixture.contains("[56] = function() Humanoid.MaxHealth = 100.0 Humanoid.Health = 100.0 Humanoid.Health = 30.0 end,"), "{fixture}");
		// (off at 0.2 s, 24 frames or more before: where the fixture starts from)
		assert!(fixture.contains("StarterGui:SetCoreGuiEnabled(Enum.CoreGuiType.Health, false)"), "{fixture}");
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
			let fixture = chrome.fixture();
			match stretches.iter().position(|(drawn, _)| *drawn == fixture) {
				Some(index) if index + 1 == stretches.len() => stretches[index].1.last = frame,
				Some(_) => {}
				None => stretches.push((fixture, Stretch { first: frame, last: frame, chrome })),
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
			assert_eq!(later.fixture(), chrome.fixture(), "frame {frame}");
		}
		// a moment between two frames shows the first of them
		assert_eq!(frames[0].later(0.21), Some(frames[12].clone()));
	}

	/// ree writes a property that changes every frame as a tween's keys (their times to five decimals, those on a line left
	/// out): a frame's health is the one at that frame, not a part of the way to the next one's.
	#[test]
	fn health_that_changes_every_frame_is_each_frames_own() {
		let (mut document, mut playback) = recording(100.0, serde_json::json!([]));
		playback.tweens = serde_json::from_value(serde_json::json!([{"target": "Scene.Me.Humanoid", "property": "Health", "keys": [
			{"at": 0.68333, "value": 100.0}, {"at": 0.7, "value": 60.0}, {"at": 0.73333, "value": 60.0}, {"at": 0.75, "value": 58.0}, {"at": 0.85, "value": 70.0}, {"at": 0.86667, "value": 40.0}
		]}])).unwrap();
		let kinds = |chrome: &Chrome| chrome.humanoid.as_ref().expect("its Humanoid").changes.iter().map(|change| (change.before, change.health, change.kind)).collect::<Vec<_>>();
		// the frame before the hit (41) shows none of it; the hit is the recording's first
		assert_eq!(kinds(&at(&mut document, &playback, 41.0 / 60.0)), []);
		assert_eq!(kinds(&at(&mut document, &playback, 42.0 / 60.0)), [(0, 60.0, ChangeKind::FirstHit)]);
		assert_eq!(kinds(&at(&mut document, &playback, 44.0 / 60.0)), [(2, 60.0, ChangeKind::FirstHit)]);
		let late = at(&mut document, &playback, 52.0 / 60.0);
		let changes = kinds(&late);
		assert_eq!((changes[1], *changes.last().expect("the second hit")), ((7, 58.0, ChangeKind::Plain), (0, 40.0, ChangeKind::Hit)));
		// it rises 2 a frame between them
		for (index, &(before, health, kind)) in changes[2..8].iter().enumerate() {
			assert!(before == 6 - index as u32 && (health - (60.0 + 2.0 * index as f64)).abs() < 0.01 && kind == ChangeKind::Plain, "{changes:?}");
		}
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
		// full health, the first hit's 39 frames, then settled; the second's 39, then settled
		assert_eq!(stretches.len(), 1 + 39 + 1 + 39 + 1);
		let runs = runs(&stretches, 120, Timing::default());
		assert_eq!(runs.iter().map(|run| (run.drawn.len(), run.frames)).collect::<Vec<_>>(), [(41, 41), (40, 40)]);
		// full health in the frame before the hit, and every state a frame after the one before it
		assert_eq!(runs[0].drawn, (0..41).map(|index| (index as usize, index)).collect::<Vec<_>>());
		let fixture = &runs[0].fixture;
		assert!(fixture.contains("[61] = function() Humanoid.MaxHealth = 100.0 Humanoid.Health = 60.0 end,"), "{fixture}");
		// the stat's new value in the frame that shows it (36 is 0.6 s; the run's frame 60 is the recording's 29)
		assert!(fixture.contains("[67] = function() Stats:GetChildren()[1].Value = 135.0 end,"), "{fixture}");
		// a run draws so many frames at most
		assert_eq!(super::runs(&stretches, 16, Timing::default()).iter().map(|run| run.frames).collect::<Vec<_>>(), [16, 16, 9, 16, 16, 8]);
	}

	/// A rur that shows calls as a client does (301350c).
	const LATE: Timing = Timing { chat: true, calls: true, hits: true };

	/// With a rur that shows a call made in a Heartbeat a frame later itself, the fixture makes each when it was made; with
	/// one that does not, it makes what a client shows late a frame later.
	#[test]
	fn the_fixture_is_written_for_the_rur_that_draws_it() {
		let mut chrome = chrome();
		chrome.turns = vec![(20, Switch::Chat, false), (15, Switch::PlayerList, false), (10, Switch::PlayerList, true), (5, Switch::Health, false), (0, Switch::Health, true)];
		let lines = |timing: Timing, hits: bool| {
			let mut chrome = chrome.clone();
			if hits {
				chrome.humanoid = Some(Humanoid {
					start: (100.0, 100.0),
					changes: vec![Change { before: 20, from: 100.0, health: 75.0, max: 100.0, kind: ChangeKind::FirstHit }, Change { before: 8, from: 75.0, health: 60.0, max: 100.0, kind: ChangeKind::Hit }],
					seen: Vec::new(),
				});
			}
			chrome.drawn_by(timing)
		};
		let has = |fixture: &str, lines: &[&str]| {
			for line in lines {
				assert!(fixture.contains(line), "{line} in {fixture}");
			}
		};
		let call = |frame: u32, call: &str| format!("[{frame}] = function() StarterGui:SetCoreGuiEnabled(Enum.CoreGuiType.{call}) end,");
		let early = lines(Timing::default(), false);
		has(&early, &[&call(41, "Chat, false"), &call(45, "PlayerList, false"), &call(51, "PlayerList, true"), &call(56, "Health, false")]);
		assert!(!early.contains("Health, true"), "not shown yet: {early}");
		assert_eq!(early, { let mut plain = chrome.clone(); plain.humanoid = None; plain.fixture() });
		let chat = lines(Timing { chat: true, ..Timing::default() }, false);
		has(&chat, &[&call(40, "Chat, false"), &call(51, "PlayerList, true"), &call(56, "Health, false")]);
		let late = lines(LATE, false);
		has(&late, &[&call(40, "Chat, false"), &call(45, "PlayerList, false"), &call(50, "PlayerList, true"), &call(55, "Health, false"), &call(60, "Health, true")]);
		// the hits: a later one's flash made a frame late, or late by itself
		has(&lines(Timing::default(), true), &["[40] = function() Humanoid.MaxHealth = 100.0 Humanoid.Health = 75.0 end,", "[53] = function() Humanoid.MaxHealth = 100.0 Humanoid.Health = 75.0 Humanoid.Health = 60.0 end,"]);
		let late = lines(LATE, true);
		has(&late, &["[40] = function() Humanoid.MaxHealth = 100.0 Humanoid.Health = 75.0 StarterGui:SetCoreGuiEnabled(Enum.CoreGuiType.Chat, false) end,", "[52] = function() Humanoid.MaxHealth = 100.0 Humanoid.Health = 60.0 end,"]);
		// the character has its health before it is followed, and (the first hit being one of the run's) no hit comes before it
		assert!(late.find("Humanoid.Health = 100.0\n").unwrap() < late.find("Player.Character = Character").unwrap() && !late.contains("Humanoid.Health = 50.0"), "{late}");
		chrome.humanoid = Some(Humanoid { start: (75.0, 100.0), changes: vec![Change { before: 8, from: 75.0, health: 60.0, max: 100.0, kind: ChangeKind::Hit }], seen: Vec::new() });
		let hurt = chrome.drawn_by(LATE);
		assert!(hurt.contains("\tPlayer.Character = Character\n\tHumanoid.Health = 100.0\n\tHumanoid.Health = 50.0\n\tHumanoid.Health = 75.0\n"), "{hurt}");
		// a drop from before the run, found when Health is turned on in it: the health it was shown with, then the drop unseen
		chrome.turns.clear();
		chrome.switches[2] = false;
		chrome.humanoid = Some(Humanoid { start: (30.0, 100.0), changes: Vec::new(), seen: vec![Seen { before: 4, from: 100.0, health: 30.0, max: 100.0 }] });
		let seen = chrome.drawn_by(LATE);
		assert!(seen.find("Health, false)").unwrap() < seen.rfind("\tHumanoid.Health = 30.0\n").unwrap() && seen.contains("\tHumanoid.Health = 100.0\n\tPlayer.Character"), "{seen}");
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
			for timing in [Timing::default(), Timing { chat: true, ..Timing::default() }, LATE] {
				let runs = super::runs(&stretches, 120, timing);
				let mut drawn = vec![0; stretches.len()];
				for run in &runs {
					assert!(run.frames <= 120 && run.drawn.iter().all(|(_, frame)| *frame < run.frames));
					for (index, _) in &run.drawn {
						drawn[*index] += 1;
					}
				}
				assert!(drawn.iter().all(|&times| times == 1), "case {case} {timing:?}");
				assert!(runs.len() <= stretches.len() / 8 + 4, "case {case} {timing:?}: {} runs for {} states", runs.len(), stretches.len());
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
