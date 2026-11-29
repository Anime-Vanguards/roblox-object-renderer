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
//! changes since: the run's last frame is the moment.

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
	/// service's for life, and a run with another is drawn by a process of its own, a second each.
	pub fn fixture(&self) -> String {
		let mut lines = vec![
			"-- Roblox's own GUI at a moment of a recording of play, drawn by rur for ror (render::rur::render_chrome)".to_string(),
			format!("-- device {}", self.device.name()),
			"return function()".into(),
			"\tlocal Players = game:GetService(\"Players\")".into(),
			"\tlocal StarterGui = game:GetService(\"StarterGui\")".into(),
			"\tlocal Player = Players.LocalPlayer".into(),
			format!("\tPlayer.DisplayName = {}", luau_string(&self.name)),
		];
		for (switch, on) in Switch::ALL.into_iter().zip(self.switches) {
			if !on {
				lines.push(format!("\t{}", switch.call(false)));
			}
		}
		if !self.stats.is_empty() {
			lines.push("\tlocal Stats = Instance.new(\"Folder\")".into());
			lines.push("\tStats.Name = \"leaderstats\"".into());
			for stat in &self.stats {
				let value = match &stat.value {
					StatValue::Number(number) => luau_number(*number),
					StatValue::Text(text) => luau_string(text),
					StatValue::Flag(flag) => flag.to_string(),
				};
				lines.push(format!("\tdo local Stat = Instance.new(\"{}\") Stat.Name = {} Stat.Value = {value} Stat.Parent = Stats end", stat.class, luau_string(&stat.name)));
			}
			lines.push("\tStats.Parent = Player".into());
		}
		let mut changes: std::collections::BTreeMap<u32, Vec<String>> = std::collections::BTreeMap::new();
		if let Some(humanoid) = &self.humanoid {
			lines.push("\tlocal Character = Instance.new(\"Model\")".into());
			lines.push("\tCharacter.Name = Player.Name".into());
			lines.push("\tlocal Humanoid = Instance.new(\"Humanoid\")".into());
			lines.push("\tHumanoid.Parent = Character".into());
			lines.push("\tCharacter.Parent = workspace".into());
			lines.push("\tPlayer.Character = Character".into());
			let (health, max) = humanoid.start;
			lines.push(format!("\tHumanoid.MaxHealth = {}", luau_number(max)));
			lines.push(format!("\tHumanoid.Health = {}", luau_number(health)));
			for change in &humanoid.changes {
				let frame = HEARTBEATS - change.before;
				let plain = format!("Humanoid.MaxHealth = {} Humanoid.Health = {}", luau_number(change.max), luau_number(change.health));
				match change.kind {
					ChangeKind::Plain | ChangeKind::FirstHit => changes.entry(frame).or_default().push(plain),
					ChangeKind::Quiet => changes.entry(frame).or_default().push(quiet_writes(change.health, change.max)),
					ChangeKind::Hit => {
						// the bar at once, the hit a frame later: the drop made again in one write
						changes.entry(frame).or_default().push(quiet_writes(change.health, change.max));
						if frame < HEARTBEATS {
							changes.entry(frame + 1).or_default().push(hit_writes(change.from, change.health, change.max));
						}
					}
				}
			}
			for seen in &humanoid.seen {
				// (the script that turned Health on finds the drop a frame after the one it was turned on in: frame
				// 61 - before of the call, then the drop itself)
				if let Some(frame) = (HEARTBEATS + 2).checked_sub(seen.before).filter(|frame| *frame <= HEARTBEATS) {
					changes.entry(frame).or_default().push(hit_writes(seen.from, seen.health, seen.max));
				}
			}
		}
		for &(before, switch, on) in &self.turns {
			if let Some(frame) = switch_frame(switch, on, before) {
				changes.entry(frame).or_default().push(switch.call(on));
			}
		}
		if !changes.is_empty() {
			// (each Heartbeat counts a frame, the mount's first; rur draws `--time 1` after the 60th, and a change made in
			// the n-th is (61 - n) frames old in it: the flash of a hit at the 60th 0.833 transparent, the Unibar's edge 138)
			lines.push("\tlocal Changes = {".into());
			for (frame, calls) in &changes {
				lines.push(format!("\t\t[{frame}] = function() {} end,", calls.join(" ")));
			}
			lines.push("\t}".into());
			lines.push("\tlocal Frame = 0".into());
			lines.push("\tlocal Connection = game:GetService(\"RunService\").Heartbeat:Connect(function()".into());
			lines.push("\t\tFrame += 1".into());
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
}

/// The Heartbeat of the fixture's run a switch's turn is made in, so that the run's drawn frame shows it `before` frames
/// old: in a client the list leaves in the frame of the call (and TopbarEnabled's false with it), everything else is one
/// frame later than the call (the Unibar's first step, the list's first partial frame, the health bar gone or come).
fn switch_frame(switch: Switch, on: bool, before: u32) -> Option<u32> {
	let late = !matches!((switch, on), (Switch::PlayerList | Switch::TopbarEnabled, false));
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
	// the samples' times: WINDOW frames before that frame, ..., that frame
	let sample = |before: u32| time - before as f32 * FRAME + SLACK;
	let player = root_child(document, "Players").and_then(|players| dom.get_by_ref(players)?.children().iter().copied().find(|&child| dom.get_by_ref(child).is_some_and(|instance| instance.class == "Player")));
	let player_instance = player.and_then(|player| dom.get_by_ref(player));
	let name = player_instance.map_or_else(|| "Player".to_string(), |player| props::string(player, "DisplayName").filter(|name| !name.is_empty()).unwrap_or_else(|| player.name.to_string()));
	let stats = player_instance
		.and_then(|player| player.children().iter().filter_map(|&child| dom.get_by_ref(child)).find(|child| child.name == "leaderstats"))
		.map(|folder| folder.children().iter().filter_map(|&child| dom.get_by_ref(child)).filter_map(stat).collect())
		.unwrap_or_default();
	// the switches as they were at each sample (an older recording has no ~StarterGui: all on)
	let starter = root_child(document, "StarterGui");
	let starter_instance = starter.and_then(|starter| dom.get_by_ref(starter));
	let switch_at = |switch: Switch, before: u32| -> bool {
		let (Some(starter), Some(instance)) = (starter, starter_instance) else {
			return true;
		};
		match resolved.changed_value(starter, switch.property(), sample(before)).or_else(|| resolved.file_value(starter, switch.property())) {
			Some(value) => value.as_bool().unwrap_or(true),
			None => props::bool(instance, switch.property(), true),
		}
	};
	let switches = Switch::ALL.map(|switch| switch_at(switch, WINDOW));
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
	// (what no longer moves is where the fixture starts: a frame's GUI then depends on few frames before it)
	let mut switches = switches;
	turns.retain(|&(before, switch, on)| {
		if before >= TURN_SETTLED {
			switches[Switch::ALL.iter().position(|&each| each == switch).unwrap_or(0)] = on;
		}
		before < TURN_SETTLED
	});
	// the local character's Humanoid: its Health at each sample (a Humanoid's Health_XML is the live Health only in a
	// recording that keeps ~StarterGui; an older one wrote the engine's default, and is drawn at full health)
	let humanoid = player_instance
		.and_then(|player| props::reference(player, "Character"))
		.filter(|&character| super::beams::drawn(document, character))
		.and_then(|character| dom.get_by_ref(character)?.children().iter().copied().find(|&child| dom.get_by_ref(child).is_some_and(|instance| instance.class == "Humanoid")))
		.and_then(|humanoid| {
			let instance = dom.get_by_ref(humanoid)?;
			let file_max = resolved.file_value(humanoid, "MaxHealth").as_ref().and_then(number).unwrap_or_else(|| props::f32(instance, "MaxHealth", 100.0) as f64);
			let file_health = if keeps_live_health(document) { props::f32(instance, "Health_XML", file_max as f32) as f64 } else { file_max };
			// (at the frames they change in, a property that changes every frame among them: each frame's own value)
			let steps = |property: &str| resolved.steps(humanoid, property).into_iter().filter_map(|(at, value)| Some((at, number(&value)?))).collect::<Vec<_>>();
			let (healths, maxes) = (steps("Health"), steps("MaxHealth"));
			let value = |steps: &[(f32, f64)], file: f64, time: f32| steps[..steps.partition_point(|(at, _)| *at <= time + 1e-6)].last().map_or(file, |step| step.1);
			let at = |before: u32| (value(&healths, file_health, sample(before)), value(&maxes, file_max, sample(before)));
			// the recording's first hit (its times are the playback's, the sets' own; the health it dropped from the file's
			// before them)
			let first_hit = {
				let mut health = file_health;
				let mut first = None;
				for &(at, now) in &healths {
					if health - now >= HURT_DROP * file_max - 1e-9 {
						first = Some(at);
						break;
					}
					health = now;
				}
				first
			};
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
					} else if hit && first_hit.is_some_and(|first| (time - before as f32 * FRAME - first).abs() < 0.5 * FRAME) {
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
			Some(Humanoid { start, changes, seen })
		});
	Some(Chrome { device, name, stats, switches, turns, humanoid })
}

#[cfg(test)]
mod tests {
	use super::*;

	fn chrome() -> Chrome {
		Chrome { device: Device::Desktop, name: "Player".into(), stats: Vec::new(), switches: [true; 4], turns: Vec::new(), humanoid: None }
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
	fn recording(health: f32, actions: serde_json::Value) -> (Document, super::super::playback::Playback) {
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
