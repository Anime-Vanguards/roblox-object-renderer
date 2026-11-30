//! A clip's sound: the sound log a recording keeps beside its playback (`events.json`'s `sounds`, written by
//! `ree record`; its format in ree's docs/cli.md, "The sound log") mixed flat into the clip ([`crate::video`]).
//!
//! The log says, for each playback of a Sound (a voice), every change of what it plays: a row with its asset,
//! gains, speed, where in the asset it plays from, whether it loops and its played and looped parts. Rows are
//! applied in the file's order from the recording's start, so a clip that starts in the middle of a voice
//! (a loop, a seek, a speed change) plays it from where the recording's playhead was. Each voice is heard at
//! its own gain (`volume × groupVolume`), resampled at its speed and the clip's (a quarter-speed clip plays
//! its sounds four times slower and lower). As a 0.747 client plays it (measured through a silent WASAPI tap
//! on own tones, 2026-11-30), a stereo asset is heard left in the left ear and right in the right at that
//! gain, and a mono one in both ears at the gain times √½ (constant power at the centre, 3 dB below the gain;
//! before 2026-11-30 this mix played mono at the full gain in each ear). A voice heard from a part or an
//! attachment (a row's `emitter`, ree #80 D) is heard as the client hears it: rolled off with its distance
//! from the log's `listener` and panned by where it is to the listener's side ([`Spatial`], [`Envelope`]),
//! and, where its rows carry SoundService's `dopplerScale` and `distanceFactor`, played faster as it and the
//! listener close on each other and slower as they part, as the client's Doppler does ([`Spatial::pitch`],
//! [`drifts`]); every other voice the same in both ears.
//!
//! The assets come through [`ror_assets::Assets`] (the cache, `--offline`), are decoded by the ffmpeg the
//! clip already uses, and the mix, 48 kHz stereo made a block at a time, is encoded while the frames are
//! drawn: AAC for an MP4, Opus for a WebM. Once the video is written its stream is copied, with the sound
//! track, into a new file put in its place ([`remux`]): the video's bytes are the same as without sound.
//! What cannot be heard (an asset missing or not decoded, no ffmpeg, a montage of `times`) leaves the video
//! as it is and says why in `summary.json`'s `audio`.
//!
//! **Where a decoded asset's frames sit** (measured 2026-11-29 on ffmpeg 7.1 against ree's
//! sound_length.rs, which counts what a client plays: the stream's last granule for every Ogg Vorbis stream
//! Roblox delivers). ffmpeg's decode of an Ogg Vorbis stream starts on the right frame, but where the stream
//! is one audio page (a short sound: 60 of 124 streams, 117 of them a client's cache of Roblox's own
//! sounds) it ends wrong: 47 ended 128 frames short (the decoder's priming counted twice against the end
//! granule), 13 ran up to 1,018 frames long (no end trim). Decoded with ffmpeg's trims off
//! (`-flags2 skip_manual`) every stream is the first packet's priming frame, then the stream's frames from
//! 0; so the first decoded frame is dropped (`aselect`) and the rest cut at the last granule: every one of
//! the 124 then matched ffmpeg's own decode where it started and the client's frame count where it ended,
//! bit for bit.
//!
//! An MP3 (an older upload Roblox delivers as uploaded: one of a game's 1,229 sounds, 2026-11-30) plays in
//! a client with no gapless trims: every frame from the first, the encoder's delay and padding and the
//! decoder's lag kept, and a first frame holding an Info or VBRI tag played as a frame of silence (one
//! holding a Xing tag is not played; ree's sound_length.rs has the measurements). ffmpeg's own decode
//! trims the delay and padding a LAME tag gives (the emote's song 2,970 frames short, its sound 51 ms
//! early); with its trims off it decodes what the client plays, less that Info or VBRI frame, which it
//! reads as its tag. So an MP3 is decoded with `-flags2 skip_manual`, given that frame's silence first and
//! cut or padded to the client's frame count: 31 MP3s then matched the client's count frame for frame.

use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use anyhow::{Context, Result, anyhow, bail};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::video::VideoFormat;

/// The mix's rate: 48,000 frames a second, two channels.
pub const RATE: u32 = 48_000;
/// Frames mixed at once and handed to the encoders (0.1 s, 38 KB).
const BLOCK: usize = 4_800;
/// Assets decoded at once.
const DECODES: usize = 4;
/// Assets whose full decoded PCM fits in this bound (4 MB: ~11.8 s stereo or ~23.7 s mono at 44.1 kHz)
/// are decoded whole so any subsequent clip over another timestamp range hits [`SourceCache`].
const WHOLE_DECODE_BYTES: u64 = 4 << 20;
/// Maximum decoded PCM kept in [`SourceCache`] across clips (128 MB), relieved under memory pressure.
pub(crate) const CACHE_BUDGET: u64 = 128 << 20;
/// Conservative per-asset decoded size estimate for an unbounded looped asset in memory admission
/// (a 3-minute stereo 44.1 kHz song is ~63 MB).
const UNBOUNDED_SOURCE_ESTIMATE: u64 = 64 << 20;

/// What became of a clip's sound (`summary.json`'s `audio`), for a clip whose playback file has a sound
/// log beside it with rows in it.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct AudioReport {
	/// `mixed`: the clip has a sound track with every voice it should hear; `partial`: some were left out
	/// (`skipped`); `silent`: no sound track (none could be made, or no voice is heard in the clip).
	pub status: AudioStatus,
	/// The playbacks (the log's voices) heard in some part of the clip.
	pub voices: usize,
	/// Those of them left out of the mix.
	pub skipped: usize,
	/// Why: assets missing or not decoded, the decoder's or the muxer's error, what the clip's timeline or
	/// the log's version leaves out.
	pub warnings: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AudioStatus {
	Mixed,
	Partial,
	#[default]
	Silent,
}

/// `events.json` as read for its sounds (the rest, its `output`, skipped as it is read).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LogFile {
	#[serde(default)]
	sound_version: Option<serde_json::Value>,
	#[serde(default)]
	sounds: Vec<Row>,
	/// Where the recorded world heard from, from its first spatial voice on: `{time, cframe}` (12 numbers)
	#[serde(default)]
	listener: Vec<ListenerRow>,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct ListenerRow {
	pub time: f64,
	pub cframe: [f64; 12],
}

/// A row's `emitter`: what the voice is heard from (`kind` and `path` say what; only its world `position` is heard).
#[derive(Clone, Debug, Deserialize)]
pub(crate) struct EmitterRow {
	#[serde(default)]
	position: Option<[f64; 3]>,
}

/// One row of the log: a change of what a voice plays, and everything it plays from then on.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Row {
	time: f64,
	/// The recording's frame whose sample took the row (two rows a frame apart give a moving emitter's speed)
	#[serde(default)]
	frame: Option<u64>,
	event: String,
	#[serde(default)]
	voice: Option<u64>,
	#[serde(default, rename = "local")]
	is_local: bool,
	#[serde(default)]
	sound: String,
	#[serde(default)]
	sound_id: String,
	#[serde(default = "half")]
	volume: f64,
	#[serde(default = "one")]
	group_volume: f64,
	#[serde(default = "one")]
	playback_speed: f64,
	#[serde(default)]
	time_position: f64,
	#[serde(default)]
	looped: bool,
	#[serde(default)]
	playback_region: Option<[f64; 2]>,
	#[serde(default)]
	loop_region: Option<[f64; 2]>,
	/// Where the voice is heard from (None or null: flat) and how it rolls off
	#[serde(default)]
	emitter: Option<EmitterRow>,
	#[serde(default)]
	roll_off_mode: Option<String>,
	#[serde(default)]
	roll_off_min_distance: Option<f64>,
	#[serde(default)]
	roll_off_max_distance: Option<f64>,
	#[serde(default)]
	roll_off_scale: Option<f64>,
	/// SoundService's DopplerScale and DistanceFactor (Doppler only where a row has one of them: 1 and 3.33 for the other)
	#[serde(default)]
	doppler_scale: Option<f64>,
	#[serde(default)]
	distance_factor: Option<f64>,
}

fn half() -> f64 {
	0.5
}

fn one() -> f64 {
	1.0
}

/// The log's version: 1 (no `soundVersion`: plays and stops by path), 2 (voices).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Version {
	One,
	Two,
}

/// What a voice plays from a moment on.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Play {
	pub sound_id: String,
	/// The Sound's Volume times its group's
	pub gain: f64,
	/// PlaybackSpeed: seconds of the asset a second
	pub speed: f64,
	/// Where in the asset (seconds) it is at the span's start
	pub position: f64,
	pub looped: bool,
	/// The part of the asset played and the part looped, in seconds (None: all of it; the part played)
	pub playback_region: Option<(f64, f64)>,
	pub loop_region: Option<(f64, f64)>,
	/// Where it is heard from (None: flat, the same in both ears)
	pub spatial: Option<Spatial>,
}

/// Where a voice is heard from, in world studs, and how it rolls off (a row's `emitter` and `rollOff*`; Roblox's
/// defaults where a field is missing: Inverse, 10, 10,000 and 1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Spatial {
	pub position: [f64; 3],
	pub mode: RollOff,
	pub min: f64,
	pub max: f64,
	/// SoundService.RolloffScale
	pub scale: f64,
	/// SoundService's DopplerScale and DistanceFactor; None (a log from before they were written): no Doppler
	pub doppler: Option<(f64, f64)>,
}

/// The speed of sound in a client's Doppler, in DistanceFactor's units (meters) a second: pitch × `1 + DopplerScale ×
/// v / (DistanceFactor × DOPPLER_SPEED)`, `v` the speed (studs/s) at which emitter and listener close on each other
/// (measured 2026-11-30 through the silent tap: 21 glides of 25-800 studs/s, DopplerScale 0.5-4, DistanceFactor 1-10,
/// the listener moving too; residual 0.04 % of pitch at most; linear to at least 1,600 studs/s).
pub(crate) const DOPPLER_SPEED: f64 = 10_190.0;

/// Sound.RollOffMode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RollOff {
	Inverse,
	Linear,
	LinearSquare,
	InverseTapered,
}

impl RollOff {
	fn of(name: &str) -> Option<RollOff> {
		Some(match name {
			"Inverse" => RollOff::Inverse,
			"Linear" => RollOff::Linear,
			"LinearSquare" => RollOff::LinearSquare,
			"InverseTapered" => RollOff::InverseTapered,
			_ => return None,
		})
	}
}

impl Spatial {
	/// The voice's gain at `distance` studs from the listener, as a 0.747 client rolls a Sound off (measured
	/// 2026-11-30 on own tones, every level within 0.11 % of the flat one: ree's notes/engine.md "Sounds"):
	/// the curve is applied to the scaled distance `min + max(RolloffScale, 0.001) × (distance − min)`; 1 up to
	/// `min`, silent past `max` and where the scaled distance reaches `max`; Inverse `min / d'`, Linear
	/// `(max − d') / (max − min)`, LinearSquare that squared, InverseTapered the lesser of Inverse and
	/// LinearSquare.
	pub fn attenuation(&self, distance: f64) -> f64 {
		if distance > self.max {
			return 0.0;
		}
		if distance <= self.min {
			return 1.0;
		}
		let scaled = self.min + self.scale.max(0.001) * (distance - self.min);
		if scaled >= self.max {
			return 0.0;
		}
		let inverse = self.min / scaled;
		let linear = (self.max - scaled) / (self.max - self.min);
		match self.mode {
			RollOff::Inverse => inverse,
			RollOff::Linear => linear,
			RollOff::LinearSquare => linear * linear,
			RollOff::InverseTapered => inverse.min(linear * linear),
		}
	}

	/// The pitch a client gives the voice heard from `listener` while its emitter moves at `emitter` and the listener at
	/// `moving` (studs/s): `1 + DopplerScale × closing / (DistanceFactor × DOPPLER_SPEED)`, `closing` the speed at which they
	/// close along the line between them (each velocity taken along it, as the client's is); 1 without Doppler fields or at
	/// the listener; never below 0.
	pub fn pitch(&self, listener: &Listener, emitter: [f64; 3], moving: [f64; 3]) -> f64 {
		let Some((scale, factor)) = self.doppler else { return 1.0 };
		let offset = [self.position[0] - listener.position[0], self.position[1] - listener.position[1], self.position[2] - listener.position[2]];
		let distance = (offset[0] * offset[0] + offset[1] * offset[1] + offset[2] * offset[2]).sqrt();
		if distance <= 0.0 || factor <= 0.0 || scale == 0.0 {
			return 1.0;
		}
		let relative = [emitter[0] - moving[0], emitter[1] - moving[1], emitter[2] - moving[2]];
		let closing = -(offset[0] * relative[0] + offset[1] * relative[1] + offset[2] * relative[2]) / distance;
		(1.0 + scale * closing / (factor * DOPPLER_SPEED)).max(0.0)
	}

	/// What each ear hears of the voice from `listener`, as fractions of the whole source: the attenuation `a` and
	/// a constant-power pan by `x`, the direction to the emitter along the listener's RightVector (0 at the
	/// listener): `a × (√(2 − x²) ∓ x) / 2` (the client measured, 36 directions within 0.1 %). Front and back
	/// sound alike, above is the centre, and distance does not change the pan.
	pub fn ears(&self, listener: &Listener) -> (f32, f32) {
		let offset = [self.position[0] - listener.position[0], self.position[1] - listener.position[1], self.position[2] - listener.position[2]];
		let distance = (offset[0] * offset[0] + offset[1] * offset[1] + offset[2] * offset[2]).sqrt();
		let a = self.attenuation(distance);
		if a <= 0.0 {
			return (0.0, 0.0);
		}
		let x = if distance > 0.0 { ((offset[0] * listener.right[0] + offset[1] * listener.right[1] + offset[2] * listener.right[2]) / distance).clamp(-1.0, 1.0) } else { 0.0 };
		let r = (2.0 - x * x).sqrt();
		((a * (r - x) / 2.0) as f32, (a * (r + x) / 2.0) as f32)
	}
}

/// Where the recorded world heard from at a moment: the listener CFrame's position and RightVector.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Listener {
	pub time: f64,
	pub position: [f64; 3],
	pub right: [f64; 3],
}

impl Listener {
	fn of(row: &ListenerRow) -> Listener {
		let c = &row.cframe;
		Listener { time: row.time, position: [c[0], c[1], c[2]], right: [c[3], c[6], c[9]] }
	}
}

/// How long a client's mixer takes to bring a voice to a new place: one block of its 48 kHz mix (1,024 frames,
/// 21.3 ms), a ramp, so a moving voice does not click.
const RAMP: f64 = 1024.0 / 48_000.0;

/// A spatial voice's gains over the recording ([`envelopes`]): from each point's moment, its ears' gains (as
/// [`Spatial::ears`] gives them) move linearly to the next point's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Point {
	pub time: f64,
	pub left: f32,
	pub right: f32,
}

pub(crate) type Envelope = Vec<Point>;

/// The gains of `envelope` at `time`, from the point at or before it (`index`).
#[inline]
fn ears_at(envelope: &[Point], index: usize, time: f64) -> (f32, f32) {
	let point = envelope[index];
	match envelope.get(index + 1) {
		Some(next) if next.time > point.time && time > point.time => {
			let f = (((time - point.time) / (next.time - point.time)) as f32).min(1.0);
			(point.left + (next.left - point.left) * f, point.right + (next.right - point.right) * f)
		}
		_ => (point.left, point.right),
	}
}

impl Row {
	/// Where the row puts its voice (None: flat).
	fn spatial(&self) -> Option<Spatial> {
		Some(Spatial {
			position: self.emitter.as_ref()?.position?,
			mode: self.roll_off_mode.as_deref().and_then(RollOff::of).unwrap_or(RollOff::Inverse),
			min: self.roll_off_min_distance.unwrap_or(10.0),
			max: self.roll_off_max_distance.unwrap_or(10_000.0),
			scale: self.roll_off_scale.unwrap_or(1.0),
			doppler: match (self.doppler_scale, self.distance_factor) {
				(None, None) => None,
				(scale, factor) => Some((scale.unwrap_or(1.0), factor.unwrap_or(3.33))),
			},
		})
	}

	fn play(&self, version: Version) -> Play {
		Play {
			spatial: if version == Version::Two { self.spatial() } else { None },
			sound_id: self.sound_id.clone(),
			gain: (self.volume * self.group_volume).max(0.0),
			speed: self.playback_speed,
			// a version 1 log has no position: its plays start at 0 (a resume among them)
			position: if version == Version::One { 0.0 } else { self.time_position },
			looped: self.looped,
			playback_region: self.playback_region.map(|[start, end]| (start, end)),
			loop_region: self.loop_region.map(|[start, end]| (start, end)),
		}
	}
}

/// A stretch of the recording's timeline (seconds, playback.json's) over which a voice is heard playing one
/// [`Play`]: from its row to the voice's next change, or on to the end (`to` infinite) where none comes.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Span {
	pub voice: u64,
	pub from: f64,
	pub to: f64,
	pub play: Play,
}

/// A log read: its spans in the order they start, and what was skipped reading it; for its spatial voices, each
/// one's gain envelope (by voice).
#[derive(Debug, Default)]
pub(crate) struct Log {
	pub spans: Vec<Span>,
	pub warnings: Vec<String>,
	pub envelopes: HashMap<u64, Envelope>,
	/// Each moving placed voice's Doppler drift ([`drifts`]); none for a voice whose pitch never moved
	pub drifts: HashMap<u64, Vec<DriftPoint>>,
}

impl Log {
	/// Whether any span overlaps `clip` (before asset lengths are decoded).
	pub(crate) fn has_spans(&self, clip: &Clip) -> bool {
		self.spans.iter().any(|span| clip.frame_at(span.from) < clip.frame_at(span.to))
	}
}

/// Fast tail check for `events.json`: `ree record` writes `"sounds": []` as the last key of the root
/// object when a recording played no sounds, after a potentially multi-megabyte `"output"` array.
/// Reading only the last 128 bytes skips parsing `"output"` and starting the audio thread.
///
/// Only matches a top-level `,"sounds":[]}` or `{"sounds":[]}` at EOF (optional JSON whitespace);
/// nested objects (`[]}}`), arrays (`[]}]}`), strings (`"]}`), or non-empty arrays return `false` and
/// fall through to [`read_log`]'s full JSON parse.
pub(crate) fn tail_has_no_sounds(path: &Path) -> bool {
	let Ok(mut file) = std::fs::File::open(path) else {
		return false;
	};
	let Ok(len) = file.seek(SeekFrom::End(0)) else {
		return false;
	};
	if len < 12 {
		return false;
	}
	let start = len.saturating_sub(128);
	if file.seek(SeekFrom::Start(start)).is_err() {
		return false;
	}
	let mut buf = [0u8; 128];
	let mut read = 0usize;
	while read < buf.len() {
		match file.read(&mut buf[read..]) {
			Ok(0) => break,
			Ok(n) => read += n,
			Err(_) => return false,
		}
	}
	tail_bytes_have_no_sounds(&buf[..read])
}

fn tail_bytes_have_no_sounds(mut tail: &[u8]) -> bool {
	fn trim(mut s: &[u8]) -> &[u8] {
		while let Some(&last) = s.last() {
			if matches!(last, b' ' | b'\t' | b'\r' | b'\n') {
				s = &s[..s.len() - 1];
			} else {
				break;
			}
		}
		s
	}
	tail = trim(tail);
	let Some(rest) = tail.strip_suffix(b"}") else { return false };
	tail = trim(rest);
	let Some(rest) = tail.strip_suffix(b"]") else { return false };
	tail = trim(rest);
	let Some(rest) = tail.strip_suffix(b"[") else { return false };
	tail = trim(rest);
	let Some(rest) = tail.strip_suffix(b":") else { return false };
	tail = trim(rest);
	let Some(rest) = tail.strip_suffix(b"\"sounds\"") else { return false };
	tail = trim(rest);
	matches!(tail.last(), Some(b',' | b'{'))
}

/// The log at `path` (an `events.json`): None when it has no sound rows; Err when it cannot be read or its
/// version is not one this reads.
pub(crate) fn read_log(path: &Path) -> Result<Option<Log>> {
	if tail_has_no_sounds(path) {
		return Ok(None);
	}
	let file = std::fs::File::open(path).with_context(|| format!("reading {}", path.display()))?;
	let log: LogFile = serde_json::from_reader(std::io::BufReader::new(file)).with_context(|| format!("reading {}", path.display()))?;
	if log.sounds.is_empty() {
		return Ok(None);
	}
	let version = match &log.sound_version {
		None => Version::One,
		Some(value) if value.as_u64() == Some(1) => Version::One,
		Some(value) if value.as_u64() == Some(2) => Version::Two,
		Some(value) => bail!("events.json: sound log version {value}, where this ror reads versions 1 and 2"),
	};
	let mut read = spans(&log.sounds, version);
	place(&log.sounds, &log.listener, &mut read);
	Ok(Some(read))
}

/// The gain envelopes of `log`'s spatial voices, from their rows and the listener ([`envelopes`]); with no
/// listener a spatial voice plays flat, and the log says so.
pub(crate) fn place(rows: &[Row], listener: &[ListenerRow], log: &mut Log) {
	if !log.spans.iter().any(|span| span.play.spatial.is_some()) {
		return;
	}
	if listener.is_empty() {
		let voices = log.spans.iter().filter(|span| span.play.spatial.is_some()).map(|span| span.voice).collect::<std::collections::HashSet<_>>().len();
		log.warnings.push(format!("events.json places {voices} voices in the world but has no listener: they play flat"));
		for span in &mut log.spans {
			span.play.spatial = None;
		}
		return;
	}
	let mut unknown = 0;
	for row in rows {
		if row.emitter.as_ref().is_some_and(|emitter| emitter.position.is_some()) && row.roll_off_mode.as_deref().is_some_and(|mode| RollOff::of(mode).is_none()) {
			unknown += 1;
		}
	}
	if unknown > 0 {
		log.warnings.push(format!("events.json: {unknown} sound rows of a rollOffMode this ror does not know, rolled off as Inverse"));
	}
	let mut listener: Vec<Listener> = listener.iter().map(Listener::of).collect();
	listener.sort_by(|a, b| a.time.total_cmp(&b.time));
	log.envelopes = envelopes(rows, &listener);
	if rows.iter().any(|row| row.doppler_scale.is_some() || row.distance_factor.is_some()) {
		log.drifts = drifts(rows, &listener);
	}
}

/// From `time` on, a voice plays `drift` source seconds ahead of where its rows put it, gaining `rate` source seconds a
/// second (its Doppler: [`drifts`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DriftPoint {
	pub time: f64,
	pub drift: f64,
	pub rate: f64,
}

/// A velocity (studs/s) from `from` until `to`.
type Motion = (f64, f64, [f64; 3]);

/// The velocity at `time` of a list of [`Motion`]s (in order, not overlapping): zero between them.
fn velocity_at(motions: &[Motion], time: f64) -> [f64; 3] {
	let index = motions.partition_point(|motion| motion.0 <= time);
	match index.checked_sub(1).map(|index| motions[index]) {
		Some((_, to, velocity)) if time < to => velocity,
		_ => [0.0; 3],
	}
}

/// How far each moving placed voice has played ahead of (or behind) its rows' playhead, as a client's Doppler moves it
/// ([`Spatial::pitch`]): its emitter's velocity from two of its rows a frame apart (a row a frame while it moves; the
/// velocity held for one frame after the second), the listener's from two entries a frame apart (the frame's length
/// from the rows' frames and times); the pitch at each change, held until the next; the drift summed over the time the
/// voice is heard, from 0 at each start (play, resume). A place taken after the voice kept still (a teleport) gives no
/// velocity: a client hears such a jump on about half of them, so it is not emulated. Voices whose pitch never moves
/// from 1 get no list (and mix exactly as without Doppler).
pub(crate) fn drifts(rows: &[Row], listener: &[Listener]) -> HashMap<u64, Vec<DriftPoint>> {
	// the recording's frame length: the median of time over frames between rows of different frames (1/60 without any)
	let mut steps: Vec<f64> = Vec::new();
	let mut last: Option<(u64, f64)> = None;
	for row in rows {
		if let Some(frame) = row.frame {
			if let Some((was, at)) = last
				&& frame > was
				&& row.time > at
			{
				steps.push((row.time - at) / (frame - was) as f64);
			}
			last = Some((frame, row.time));
		}
	}
	steps.sort_by(f64::total_cmp);
	let frame_length = steps.get(steps.len() / 2).copied().unwrap_or(1.0 / 60.0);
	let mut moving: Vec<Motion> = Vec::new();
	for pair in listener.windows(2) {
		let span = pair[1].time - pair[0].time;
		if span > 0.0 && span <= frame_length * 1.5 {
			let step = [pair[1].position[0] - pair[0].position[0], pair[1].position[1] - pair[0].position[1], pair[1].position[2] - pair[0].position[2]];
			moving.push((pair[1].time, pair[1].time + span, [step[0] / span, step[1] / span, step[2] / span]));
		}
	}
	let hearer = |time: f64| -> &Listener {
		let index = listener.partition_point(|entry| entry.time <= time);
		&listener[index.saturating_sub(1)]
	};
	let mut by_voice: BTreeMap<u64, Vec<&Row>> = BTreeMap::new();
	for row in rows {
		if let Some(voice) = row.voice {
			by_voice.entry(voice).or_default().push(row);
		}
	}
	let mut out = HashMap::new();
	for (voice, rows) in by_voice {
		let places: Vec<(f64, u64, Spatial)> = rows.iter().filter_map(|row| Some((row.time, row.frame?, row.spatial()?))).collect();
		if !places.iter().any(|place| place.2.doppler.is_some()) {
			continue;
		}
		// the emitter's motion: a place a frame after another
		let mut emitter: Vec<Motion> = Vec::new();
		for pair in places.windows(2) {
			let ((t0, f0, a), (t1, f1, b)) = (pair[0], pair[1]);
			if f1 == f0 + 1 && t1 > t0 && a.position != b.position {
				let span = t1 - t0;
				let step = [b.position[0] - a.position[0], b.position[1] - a.position[1], b.position[2] - a.position[2]];
				emitter.push((t1, t1 + span, [step[0] / span, step[1] / span, step[2] / span]));
			}
		}
		let (first, last) = (rows[0].time, rows.iter().rev().find(|row| matches!(row.event.as_str(), "stop" | "end")).map_or(f64::INFINITY, |row| row.time));
		let mut times: Vec<f64> = rows.iter().map(|row| row.time).collect();
		for motion in emitter.iter().chain(moving.iter().filter(|motion| motion.1 > first && motion.0 < last)) {
			times.push(motion.0);
			times.push(motion.1);
		}
		times.retain(|time| time.is_finite() && *time >= first);
		times.sort_by(f64::total_cmp);
		times.dedup();
		let mut points: Vec<DriftPoint> = Vec::new();
		let (mut next_row, mut place, mut heard, mut speed, mut drift, mut at) = (0usize, None::<Spatial>, false, 1.0f64, 0.0f64, first);
		let mut rate = 0.0f64;
		for &time in &times {
			drift += rate * (time - at);
			at = time;
			while next_row < rows.len() && rows[next_row].time <= time {
				let row = rows[next_row];
				match row.event.as_str() {
					"play" | "resume" => {
						heard = true;
						drift = 0.0;
					}
					"pause" | "stop" | "end" => heard = false,
					_ => {}
				}
				place = row.spatial();
				speed = row.playback_speed;
				next_row += 1;
			}
			rate = match place.filter(|_| heard) {
				Some(spatial) => speed * (spatial.pitch(hearer(time), velocity_at(&emitter, time), velocity_at(&moving, time)) - 1.0),
				None => 0.0,
			};
			points.push(DriftPoint { time, drift, rate });
		}
		if points.iter().any(|point| point.rate != 0.0) {
			out.insert(voice, points);
		}
	}
	out
}

/// Each spatial voice's gains over the recording, as a client's mixer moves them: a voice starts (`play`,
/// `resume`, or a `set` that takes a flat voice into the world) at its gains there; at each later change of its
/// place (a `set`) or of the listener (each `listener` entry) its gains ramp to the new ones over one block of the
/// client's mix ([`RAMP`]), or until the next change if that comes sooner. The listener at a moment is its last
/// entry by then (its first before it).
pub(crate) fn envelopes(rows: &[Row], listener: &[Listener]) -> HashMap<u64, Envelope> {
	enum Change {
		Start(Option<Spatial>),
		Set(Option<Spatial>),
		Halt,
		Listen,
	}
	let mut by_voice: BTreeMap<u64, Vec<&Row>> = BTreeMap::new();
	for row in rows {
		if let Some(voice) = row.voice {
			by_voice.entry(voice).or_default().push(row);
		}
	}
	let hearer = |time: f64| -> &Listener {
		let index = listener.partition_point(|entry| entry.time <= time);
		&listener[index.saturating_sub(1)]
	};
	let mut out = HashMap::new();
	for (voice, rows) in by_voice {
		if !rows.iter().any(|row| row.emitter.as_ref().is_some_and(|emitter| emitter.position.is_some())) {
			continue;
		}
		let mut changes: Vec<(f64, Change)> = Vec::with_capacity(rows.len());
		for row in &rows {
			let spatial = row.spatial();
			changes.push((
				row.time,
				match row.event.as_str() {
					"play" | "resume" => Change::Start(spatial),
					"set" => Change::Set(spatial),
					_ => Change::Halt,
				},
			));
		}
		let (first, last) = (rows[0].time, rows.iter().rev().find(|row| matches!(row.event.as_str(), "stop" | "end")).map_or(f64::INFINITY, |row| row.time));
		for entry in listener.iter().filter(|entry| entry.time > first && entry.time < last) {
			changes.push((entry.time, Change::Listen));
		}
		// (rows before listener entries at one moment; each kind in its own order)
		changes.sort_by(|a, b| a.0.total_cmp(&b.0).then((matches!(a.1, Change::Listen)).cmp(&matches!(b.1, Change::Listen))));
		let mut envelope: Envelope = Vec::new();
		let (mut place, mut heard, mut gains): (Option<Spatial>, bool, Option<(f32, f32)>) = (None, false, None);
		for (index, (time, change)) in changes.iter().enumerate() {
			let fresh = match change {
				Change::Start(spatial) => {
					place = *spatial;
					heard = true;
					true
				}
				Change::Set(spatial) => {
					let fresh = place.is_none();
					place = *spatial;
					fresh
				}
				Change::Halt => {
					heard = false;
					false
				}
				Change::Listen => false,
			};
			let Some(spatial) = place.filter(|_| heard) else {
				gains = None;
				continue;
			};
			let target = spatial.ears(hearer(*time));
			match gains.filter(|_| !fresh) {
				Some((left, right)) => {
					let until = changes.get(index + 1).map_or(f64::INFINITY, |next| next.0).min(time + RAMP);
					envelope.push(Point { time: *time, left, right });
					envelope.push(Point { time: until, left: target.0, right: target.1 });
				}
				None => envelope.push(Point { time: *time, left: target.0, right: target.1 }),
			}
			gains = Some(target);
		}
		if !envelope.is_empty() {
			out.insert(voice, envelope);
		}
	}
	out
}

/// The spans the rows make (rows at one time apply in the file's order).
///
/// Version 2: `play` and `resume` start the voice from the row's position (a playing one again), `pause`
/// holds it, `stop` and `end` close it, and `set` changes what it plays in place. Version 1 (rows of `play`
/// and `stop` only, no voices): a play starts its Sound from 0, again where that path already plays, and a
/// stop ends what that path plays; a local play is a voice of its own.
pub(crate) fn spans(rows: &[Row], version: Version) -> Log {
	struct Open {
		play: Play,
		/// Since when it is heard; None while it is held
		since: Option<f64>,
	}
	let mut spans = Vec::new();
	let mut unknown: BTreeMap<String, usize> = BTreeMap::new();
	let close = |spans: &mut Vec<Span>, voice: u64, open: &Open, at: f64| {
		if let Some(since) = open.since
			&& at > since
		{
			spans.push(Span { voice, from: since, to: at, play: open.play.clone() });
		}
	};
	let mut open: HashMap<u64, Open> = HashMap::new();
	let mut warnings = Vec::new();
	match version {
		Version::Two => {
			let mut voiceless = 0;
			for row in rows {
				let Some(voice) = row.voice else {
					voiceless += 1;
					continue;
				};
				match row.event.as_str() {
					"play" | "resume" => {
						if let Some(was) = open.get(&voice) {
							close(&mut spans, voice, was, row.time);
						}
						open.insert(voice, Open { play: row.play(version), since: Some(row.time) });
					}
					"pause" => {
						if let Some(was) = open.get(&voice) {
							close(&mut spans, voice, was, row.time);
						}
						open.insert(voice, Open { play: row.play(version), since: None });
					}
					"stop" | "end" => {
						if let Some(was) = open.remove(&voice) {
							close(&mut spans, voice, &was, row.time);
						}
					}
					"set" => {
						let since = match open.get(&voice) {
							Some(was) => {
								close(&mut spans, voice, was, row.time);
								was.since.map(|_| row.time)
							}
							None => None,
						};
						open.insert(voice, Open { play: row.play(version), since });
					}
					other => *unknown.entry(other.to_string()).or_default() += 1,
				}
			}
			if voiceless > 0 {
				warnings.push(format!("events.json: {voiceless} sound rows without a voice skipped"));
			}
		}
		Version::One => {
			warnings.push("events.json holds a version 1 sound log (from a ree before its sound log had voices): each play starts its sound from the beginning, a resume too, and a stop ends what that path last started".into());
			// each play its own voice; the open ones by the Sound's path
			let mut voice = 0;
			let mut by_path: HashMap<&str, u64> = HashMap::new();
			for row in rows {
				match row.event.as_str() {
					"play" => {
						voice += 1;
						if !row.is_local
							&& let Some(last) = by_path.insert(row.sound.as_str(), voice)
							&& let Some(was) = open.remove(&last)
						{
							close(&mut spans, last, &was, row.time);
						}
						open.insert(voice, Open { play: row.play(version), since: Some(row.time) });
					}
					"stop" => {
						if let Some(last) = by_path.remove(row.sound.as_str())
							&& let Some(was) = open.remove(&last)
						{
							close(&mut spans, last, &was, row.time);
						}
					}
					other => *unknown.entry(other.to_string()).or_default() += 1,
				}
			}
		}
	}
	for (voice, still) in open {
		if let Some(since) = still.since {
			spans.push(Span { voice, from: since, to: f64::INFINITY, play: still.play });
		}
	}
	for (event, count) in unknown {
		warnings.push(format!("events.json: {count} sound rows of event {event:?}, which this ror does not know, skipped"));
	}
	spans.sort_by(|a, b| a.from.total_cmp(&b.from).then(a.voice.cmp(&b.voice)));
	Log { spans, warnings, envelopes: HashMap::new(), drifts: HashMap::new() }
}

/// The stretch of the recording a clip plays, as frames of the mix: frame `n` is the recording's moment
/// `start + n × speed / RATE`, the moment the video shows at that time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Clip {
	pub start: f64,
	pub speed: f64,
	pub frames: usize,
}

impl Clip {
	/// The clip of `frames` video frames at `fps` from `start`, at `speed`: as long as its video.
	pub fn new(start: f32, speed: f32, frames: usize, fps: f32) -> Clip {
		Clip { start: start as f64, speed: speed as f64, frames: (frames as f64 * RATE as f64 / fps as f64).round() as usize }
	}

	fn time(&self, frame: usize) -> f64 {
		self.start + frame as f64 * self.speed / RATE as f64
	}

	/// The first frame of the mix at or after the recording's moment `time` (0 before the clip, `frames`
	/// after it).
	fn frame_at(&self, time: f64) -> usize {
		if time == f64::INFINITY {
			return self.frames;
		}
		// (a moment a frame of the mix falls on, short of it by rounding, is that frame)
		let frame = ((time - self.start) * RATE as f64 / self.speed - 1e-6).ceil();
		if frame <= 0.0 { 0 } else { (frame as usize).min(self.frames) }
	}
}

/// An asset decoded: all of its played frames (`whole == true`, `offset == 0`), or the window
/// `[offset .. offset + stored_frames]` needed by a clip, interleaved f32.
pub(crate) struct Source {
	pub rate: u32,
	/// 1 or 2
	pub channels: usize,
	/// Total frames the asset plays (`exact_total == true`), or a lower bound strictly past every frame
	/// the clip's spans reach when decoded to a partial window.
	pub total_frames: usize,
	/// First frame index stored in `samples`.
	pub offset: usize,
	/// Whether `samples` holds every frame `0..total_frames` of the asset.
	pub whole: bool,
	/// Whether `total_frames` is the asset's exact length (from EOF, `last_granule`, or `mp3_layout`).
	pub exact_total: bool,
	pub samples: Vec<f32>,
}

#[inline(always)]
fn catmull_rom(t: f32, p0: f32, p1: f32, p2: f32, p3: f32) -> f32 {
	p1 + 0.5 * t * (p2 - p0 + t * (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3 + t * (3.0 * (p1 - p2) + p3 - p0)))
}

impl Source {
	#[cfg(test)]
	pub fn whole_from(rate: u32, channels: usize, samples: Vec<f32>) -> Source {
		let total_frames = samples.len() / channels;
		Source { rate, channels, total_frames, offset: 0, whole: true, exact_total: true, samples }
	}

	#[cfg(test)]
	pub fn frames(&self) -> usize {
		self.total_frames
	}

	pub fn stored_frames(&self) -> usize {
		self.samples.len() / self.channels
	}

	pub fn bytes(&self) -> u64 {
		(self.samples.len() * std::mem::size_of::<f32>()) as u64
	}

	/// Its length in seconds: a Sound's TimeLength
	pub fn seconds(&self) -> f64 {
		self.total_frames as f64 / self.rate as f64
	}

	/// Whether this source holds every frame needed for `window` (`None` asks for the whole asset).
	pub fn covers(&self, window: Option<(usize, usize)>) -> bool {
		if self.whole {
			return true;
		}
		let Some((start, end)) = window else {
			return false;
		};
		if start >= self.total_frames && self.exact_total {
			return true;
		}
		start >= self.offset && end <= self.offset + self.stored_frames() && end <= self.total_frames
	}

	/// Mono Catmull-Rom sample at fractional frame `position`, bit-identical to the two-channel form.
	#[inline(always)]
	fn at_mono(&self, position: f64) -> f32 {
		let whole = position.floor();
		let t = (position - whole) as f32;
		let index = whole as i64;
		let total = self.total_frames as i64;
		let offset = self.offset as i64;
		let local = index - offset;
		let stored = self.samples.len() as i64;
		let (p0, p1, p2, p3) = if index >= 1 && index + 2 < total && local >= 1 && local + 2 < stored {
			let base = (local - 1) as usize;
			let s = &self.samples[base..base + 4];
			(s[0], s[1], s[2], s[3])
		} else {
			let sample = |at: i64| -> f32 {
				if at < 0 || at >= total {
					return 0.0;
				}
				let local = at - offset;
				if local >= 0 { self.samples.get(local as usize).copied().unwrap_or(0.0) } else { 0.0 }
			};
			(sample(index - 1), sample(index), sample(index + 1), sample(index + 2))
		};
		catmull_rom(t, p0, p1, p2, p3)
	}

	/// Stereo Catmull-Rom `(left, right)` at fractional frame `position`.
	#[inline(always)]
	fn at_stereo(&self, position: f64) -> (f32, f32) {
		let whole = position.floor();
		let t = (position - whole) as f32;
		let index = whole as i64;
		let total = self.total_frames as i64;
		let offset = self.offset as i64;
		let local = index - offset;
		let stored = (self.samples.len() / 2) as i64;
		let (a, b, c, d) = if index >= 1 && index + 2 < total && local >= 1 && local + 2 < stored {
			let base = (local - 1) as usize * 2;
			let s = &self.samples[base..base + 8];
			((s[0], s[1]), (s[2], s[3]), (s[4], s[5]), (s[6], s[7]))
		} else {
			let frame = |at: i64| -> (f32, f32) {
				if at < 0 || at >= total {
					return (0.0, 0.0);
				}
				let local = at - offset;
				if local < 0 {
					return (0.0, 0.0);
				}
				let base = local as usize * 2;
				if base + 1 < self.samples.len() { (self.samples[base], self.samples[base + 1]) } else { (0.0, 0.0) }
			};
			(frame(index - 1), frame(index), frame(index + 1), frame(index + 2))
		};
		(catmull_rom(t, a.0, b.0, c.0, d.0), catmull_rom(t, a.1, b.1, c.1, d.1))
	}
}

/// A span as the mix plays it: its asset, the frames of the mix it covers (its natural end applied) and
/// the asset's played and looped parts.
struct Voice<'a> {
	span: &'a Span,
	source: &'a Source,
	from: usize,
	to: usize,
	/// The part played, the part looped (seconds of the asset)
	end: f64,
	loop_start: f64,
	loop_end: f64,
	/// Where it plays from at `span.from`
	position: f64,
	/// A spatial voice's gains ([`envelopes`]): None plays it flat
	envelope: Option<&'a [Point]>,
	/// A moving placed voice's Doppler drift ([`drifts`]): None plays it where its rows put it
	drift: Option<&'a [DriftPoint]>,
}

impl<'a> Voice<'a> {
	/// As ree's playhead goes (its world/sound.rs `window` and `heard`): the played part is the playback
	/// region held to the asset, the looped part the loop region within it; a position before the played
	/// part plays from its start; a looped voice past the loop's end goes round, the time past it kept; one
	/// not looped is heard to the end of the played part.
	fn new(span: &'a Span, source: &'a Source, clip: &Clip) -> Voice<'a> {
		let length = source.seconds();
		let play = &span.play;
		let (start, end) = match play.playback_region {
			Some((min, max)) if max > min => (min.max(0.0).min(length), max.min(length)),
			_ => (0.0, length),
		};
		let (loop_start, loop_end) = match play.loop_region {
			Some((min, max)) if max > min && max.min(end) > min.max(start) => (min.max(start), max.min(end)),
			_ => (start, end),
		};
		let position = play.position.max(start);
		let from = clip.frame_at(span.from);
		let mut to = clip.frame_at(span.to);
		// a voice not looped is over once its playhead reaches the played part's end
		if !(play.looped && loop_end > loop_start) {
			let over = if position >= end {
				span.from
			} else if play.speed > 0.0 {
				span.from + (end - position) / play.speed
			} else {
				f64::INFINITY
			};
			to = to.min(clip.frame_at(over));
		}
		Voice { span, source, from, to, end, loop_start, loop_end, position, envelope: None, drift: None }
	}

	/// Adds its frames `first..` of the mix into `block` (stereo, interleaved; frame `first` at the start).
	fn mix(&self, block: &mut [f32], first: usize, clip: &Clip) {
		let play = &self.span.play;
		if play.speed <= 0.0 || play.gain <= 0.0 {
			return;
		}
		let start = self.from.max(first);
		let end = self.to.min(first + block.len() / 2);
		if start >= end {
			return;
		}
		let looped = play.looped && self.loop_end > self.loop_start;
		let out = &mut block[(start - first) * 2..(end - first) * 2];
		if let Some(envelope) = self.envelope.filter(|envelope| !envelope.is_empty() && play.spatial.is_some()) {
			match (self.source.channels == 1, looped) {
				(true, false) => self.mix_spatial::<true, false>(out, start, clip, envelope),
				(true, true) => self.mix_spatial::<true, true>(out, start, clip, envelope),
				(false, false) => self.mix_spatial::<false, false>(out, start, clip, envelope),
				(false, true) => self.mix_spatial::<false, true>(out, start, clip, envelope),
			}
			return;
		}
		match (self.source.channels == 1, looped) {
			(true, false) => self.mix_loop::<true, false>(out, start, clip),
			(true, true) => self.mix_loop::<true, true>(out, start, clip),
			(false, false) => self.mix_loop::<false, false>(out, start, clip),
			(false, true) => self.mix_loop::<false, true>(out, start, clip),
		}
	}

	/// [`Voice::mix_loop`] for a spatial voice: each frame's gains from its envelope (fractions of the whole
	/// source an ear hears), a mono source panned as it is and a stereo one as the sum of its channels, as the
	/// client does: a voice at the listener's front within its min distance is heard at its gain × √½ in each ear,
	/// as a flat mono one is, and a stereo one's channels summed into each ear at √½.
	fn mix_spatial<const MONO: bool, const LOOPED: bool>(&self, out: &mut [f32], start: usize, clip: &Clip, envelope: &[Point]) {
		let play = &self.span.play;
		let gain = play.gain as f32;
		let rate = self.source.rate as f64;
		let loop_len = self.loop_end - self.loop_start;
		let mut index = envelope.partition_point(|point| point.time <= clip.time(start)).saturating_sub(1);
		let mut moved = self.drift.map_or(0, |drift| drift.partition_point(|point| point.time <= clip.time(start)).saturating_sub(1));
		for (offset, dst) in out.as_chunks_mut::<2>().0.iter_mut().enumerate() {
			let frame = start + offset;
			let time = clip.time(frame);
			let mut at = self.position + (time - self.span.from) * play.speed;
			// (Doppler: where the voice has drifted to since its start, held across its rows)
			if let Some(drift) = self.drift {
				while moved + 1 < drift.len() && drift[moved + 1].time <= time {
					moved += 1;
				}
				let point = drift[moved];
				if time >= point.time {
					at += point.drift + point.rate * (time - point.time);
				}
			}
			if LOOPED {
				if at >= self.loop_end {
					at = self.loop_start + (at - self.loop_end) % loop_len;
				}
			} else if at >= self.end {
				break;
			}
			while index + 1 < envelope.len() && envelope[index + 1].time <= time {
				index += 1;
			}
			let (left, right) = ears_at(envelope, index, time);
			if MONO {
				let sample = self.source.at_mono(at * rate) * gain;
				dst[0] += sample * left;
				dst[1] += sample * right;
			} else {
				let (l, r) = self.source.at_stereo(at * rate);
				let sample = (l + r) * gain;
				dst[0] += sample * left;
				dst[1] += sample * right;
			}
		}
	}

	/// Specialized per-(mono/stereo, looped/unlooped) inner mix loop, preserving the exact f64
	/// playhead and f32 Catmull-Rom evaluation order so output samples stay bit-identical.
	fn mix_loop<const MONO: bool, const LOOPED: bool>(&self, out: &mut [f32], start: usize, clip: &Clip) {
		let play = &self.span.play;
		// (a mono source at the centre: √½ of its gain in each ear, as a client plays it)
		let gain = if MONO { play.gain as f32 * std::f32::consts::FRAC_1_SQRT_2 } else { play.gain as f32 };
		let rate = self.source.rate as f64;
		let loop_len = self.loop_end - self.loop_start;
		for (offset, dst) in out.as_chunks_mut::<2>().0.iter_mut().enumerate() {
			let frame = start + offset;
			let mut at = self.position + (clip.time(frame) - self.span.from) * play.speed;
			if LOOPED {
				if at >= self.loop_end {
					at = self.loop_start + (at - self.loop_end) % loop_len;
				}
			} else if at >= self.end {
				break;
			}
			if MONO {
				let sample = self.source.at_mono(at * rate) * gain;
				dst[0] += sample;
				dst[1] += sample;
			} else {
				let (left, right) = self.source.at_stereo(at * rate);
				dst[0] += left * gain;
				dst[1] += right * gain;
			}
		}
	}
}

/// Mixes `voices` over the clip, handing `sink` each block of interleaved stereo frames, held to [-1, 1];
/// stops with an error once `cancel` is set.
fn mix(voices: &mut [Voice], clip: &Clip, cancel: &AtomicBool, sink: &mut dyn FnMut(&[f32]) -> Result<()>) -> Result<()> {
	voices.sort_by_key(|voice| voice.from);
	let mut block = vec![0.0f32; BLOCK * 2];
	let (mut next, mut heard) = (0, Vec::new());
	for first in (0..clip.frames).step_by(BLOCK) {
		if cancel.load(Ordering::Relaxed) {
			bail!("cancelled");
		}
		let length = BLOCK.min(clip.frames - first);
		let block = &mut block[..length * 2];
		block.fill(0.0);
		while next < voices.len() && voices[next].from < first + length {
			heard.push(next);
			next += 1;
		}
		heard.retain(|&index| voices[index].to > first);
		for &index in &heard {
			voices[index].mix(block, first, clip);
		}
		for sample in block.iter_mut() {
			*sample = sample.clamp(-1.0, 1.0);
		}
		sink(block)?;
	}
	Ok(())
}

/// The sound track's codec in a file: AAC in an MP4 (and MOV, Matroska), Opus in a WebM.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Codec {
	Aac,
	Opus,
}

impl Codec {
	fn name(self) -> &'static str {
		match self {
			Codec::Aac => "AAC",
			Codec::Opus => "Opus",
		}
	}

	/// A video file's, by its extension; None for a file that holds no sound.
	pub fn of(file: &Path) -> Option<Codec> {
		match file.extension().and_then(|extension| extension.to_str()).map(str::to_ascii_lowercase).as_deref() {
			Some("mp4" | "m4v" | "mov" | "mkv") => Some(Codec::Aac),
			Some("webm") => Some(Codec::Opus),
			_ => None,
		}
	}
}

/// ffmpeg's muxer for a video file, by its extension.
fn muxer(file: &Path) -> Result<&'static str> {
	Ok(match file.extension().and_then(|extension| extension.to_str()).map(str::to_ascii_lowercase).as_deref() {
		Some("mp4" | "m4v") => "mp4",
		Some("mov") => "mov",
		Some("mkv") => "matroska",
		Some("webm") => "webm",
		_ => bail!("{}: no sound track in this kind of file", file.display()),
	})
}

/// Identification header of an Ogg Vorbis stream's first page.
#[derive(Clone, Copy)]
struct VorbisInfo {
	rate: u32,
	channels: usize,
	last_granule: Option<u64>,
}

/// Parses an Ogg stream's first page for a Vorbis identification header (`\x01vorbis`): its rate,
/// channel count and last granule position.
fn vorbis_info(bytes: &[u8]) -> Option<VorbisInfo> {
	if !bytes.starts_with(b"OggS") || bytes.len() < 27 {
		return None;
	}
	let segments = bytes[26] as usize;
	let body = bytes.get(27 + segments..)?;
	if !body.starts_with(b"\x01vorbis") || body.len() < 16 {
		return None;
	}
	let channels = body[11] as usize;
	let rate = u32::from_le_bytes(body[12..16].try_into().ok()?);
	if channels == 0 || rate == 0 {
		return None;
	}
	Some(VorbisInfo { rate, channels, last_granule: last_granule(bytes) })
}

/// An Ogg stream's last granule position: the frames a client plays of a stream starting at 0. Its first
/// logical stream's.
fn last_granule(bytes: &[u8]) -> Option<u64> {
	let mut at = 0usize;
	let (mut serial, mut last) = (None, None);
	while at + 27 <= bytes.len() && &bytes[at..at + 4] == b"OggS" {
		let granule = i64::from_le_bytes(bytes[at + 6..at + 14].try_into().ok()?);
		let stream = u32::from_le_bytes(bytes[at + 14..at + 18].try_into().ok()?);
		let segments = bytes[at + 26] as usize;
		let table = bytes.get(at + 27..at + 27 + segments)?;
		let size: usize = table.iter().map(|&lace| lace as usize).sum();
		if *serial.get_or_insert(stream) == stream && granule >= 0 {
			last = Some(granule as u64);
		}
		at += 27 + segments + size;
	}
	last
}

/// An MPEG audio Layer III frame header: its version bits (3 MPEG-1, 2 MPEG-2, 0 MPEG-2.5), rate,
/// channels, size in bytes and side information's size.
#[derive(Clone, Copy)]
struct Mp3Frame {
	version: u8,
	rate: u32,
	channels: usize,
	size: usize,
	side: usize,
}

impl Mp3Frame {
	fn at(bytes: &[u8], at: usize) -> Option<Mp3Frame> {
		const KBPS: [[u16; 15]; 2] = [[0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320], [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160]];
		let &[sync, flags, rates, mode] = bytes.get(at..at.checked_add(4)?)? else { return None };
		let version = (flags >> 3) & 3;
		let (bitrate, rate_index) = (usize::from(rates >> 4), usize::from((rates >> 2) & 3));
		if sync != 0xFF || flags & 0xE0 != 0xE0 || version == 1 || (flags >> 1) & 3 != 1 || bitrate == 0 || bitrate == 15 || rate_index == 3 {
			return None;
		}
		let mpeg1 = version == 3;
		let rate: u32 = [44_100, 48_000, 32_000][rate_index] >> [2, 0, 1, 0][usize::from(version)];
		let size = if mpeg1 { 144_000 } else { 72_000 } * usize::from(KBPS[usize::from(!mpeg1)][bitrate]) / rate as usize + usize::from((rates >> 1) & 1);
		let mono = mode >> 6 == 3;
		let channels = if mono { 1 } else { 2 };
		let side = match (mpeg1, mono) {
			(true, false) => 32,
			(true, true) | (false, false) => 17,
			(false, true) => 9,
		};
		Some(Mp3Frame { version, rate, channels, size, side })
	}

	fn same_stream(self, next: Mp3Frame) -> bool {
		next.version == self.version && next.rate == self.rate
	}
}

/// Client playback layout of an MP3 stream (ree's sound_length.rs `read_mp3`).
#[derive(Clone, Copy)]
struct Mp3Layout {
	rate: u32,
	channels: usize,
	frames: usize,
	silent: usize,
}

/// What a client plays of an MP3 (ree's sound_length.rs `read_mp3`, measured on a 0.747 client): every
/// frame after the ID3v2 tags and any junk, with no gapless trims, a first frame that holds a Xing tag
/// left out and one holding an Info or VBRI tag played as silence. None for bytes that are no MP3 ree reads.
fn mp3_layout(bytes: &[u8]) -> Option<Mp3Layout> {
	let mut at = 0usize;
	while let Some(&[b'I', b'D', b'3', _, _, flags, a, b, c, d]) = bytes.get(at..at + 10) {
		if (a | b | c | d) & 0x80 != 0 {
			return None;
		}
		at += 10 + ((usize::from(a) << 21) | (usize::from(b) << 14) | (usize::from(c) << 7) | usize::from(d)) + if flags & 0x10 != 0 { 10 } else { 0 };
	}
	// (junk before the first frame: the first of two frames of one stream, within 64 KB)
	let (start, first) = Mp3Frame::at(bytes, at).map(|frame| (at, frame)).or_else(|| {
		(at + 1..bytes.len().min(at.saturating_add(64 * 1024))).find_map(|at| {
			let frame = Mp3Frame::at(bytes, at)?;
			frame.same_stream(Mp3Frame::at(bytes, at + frame.size)?).then_some((at, frame))
		})
	})?;
	let mut frames = 0usize;
	at = start;
	while let Some(frame) = Mp3Frame::at(bytes, at).filter(|frame| first.same_stream(*frame)) {
		frames += 1;
		at = at.saturating_add(frame.size);
	}
	let per_frame = if first.version == 3 { 1152 } else { 576 };
	let (tag, vbri) = (bytes.get(start + 4 + first.side..start + 8 + first.side), bytes.get(start + 36..start + 40));
	if tag == Some(b"Xing") {
		frames -= 1;
	}
	let silent = if tag == Some(b"Info") || vbri == Some(b"VBRI") { per_frame } else { 0 };
	(frames > 0).then_some(Mp3Layout { rate: first.rate, channels: first.channels, frames: frames * per_frame, silent })
}

/// Computes the frame window `[start, end)` needed from an asset for `spans` in `clip`, or `None` when
/// decoding the whole asset is cheaper (small assets `<= WHOLE_DECODE_BYTES`, or spans covering most of
/// the asset). Returns `Some((full, full))` when every span ends before the clip.
fn needed_window(bytes: &[u8], spans: &[&Span], clip: &Clip) -> Option<(usize, usize)> {
	let vorbis = vorbis_info(bytes);
	let mp3 = if vorbis.is_some() || bytes.starts_with(b"OggS") { None } else { mp3_layout(bytes) };
	let (rate, channels, full_frames, exact_frames) = match (vorbis, mp3) {
		(Some(info), _) => {
			let granule = info.last_granule? as usize;
			(info.rate, info.channels.min(2), granule, None)
		}
		(_, Some(layout)) => (layout.rate, layout.channels.min(2), layout.frames, Some(layout.frames)),
		_ => return None,
	};
	let full_bytes = full_frames as u64 * channels as u64 * 4;
	if full_bytes <= WHOLE_DECODE_BYTES {
		return None;
	}
	let mut min_frame = usize::MAX;
	let mut max_frame = 0usize;
	for span in spans {
		let play = &span.play;
		let c_from = clip.frame_at(span.from);
		let c_to = clip.frame_at(span.to);
		if c_from >= c_to {
			continue;
		}
		if let Some(exact) = exact_frames {
			let length = exact as f64 / rate as f64;
			let (start, end) = match play.playback_region {
				Some((min, max)) if max > min => (min.max(0.0).min(length), max.min(length)),
				_ => (0.0, length),
			};
			let (loop_start, loop_end) = match play.loop_region {
				Some((min, max)) if max > min && max.min(end) > min.max(start) => (min.max(start), max.min(end)),
				_ => (start, end),
			};
			let position = play.position.max(start);
			let looped = play.looped && loop_end > loop_start;
			if play.speed <= 0.0 {
				continue;
			}
			let at_first = position + (clip.time(c_from) - span.from) * play.speed;
			let at_last = position + (clip.time(c_to - 1) - span.from) * play.speed;
			let (lo_sec, hi_sec) = if looped {
				if at_last < loop_end {
					(at_first, at_last)
				} else {
					let lo = if at_first >= loop_end { loop_start } else { at_first.min(loop_start) };
					(lo, loop_end)
				}
			} else {
				if position >= end || at_first >= end {
					continue;
				}
				(at_first, at_last.min(end))
			};
			let lo = ((lo_sec * rate as f64).floor() as i64 - 2).max(0) as usize;
			let hi = (((hi_sec * rate as f64).ceil() as i64 + 4).max(0) as usize).min(exact);
			min_frame = min_frame.min(lo);
			max_frame = max_frame.max(hi);
		} else {
			let start_bound = match play.playback_region {
				Some((min, max)) if max > min => min.max(0.0),
				_ => 0.0,
			};
			let position = play.position.max(start_bound);
			if play.speed <= 0.0 {
				let hi = (((position * rate as f64).ceil() as i64 + 4).max(0) as usize).min(full_frames);
				min_frame = 0;
				max_frame = max_frame.max(hi);
				continue;
			}
			let at_first = position + (clip.time(c_from) - span.from) * play.speed;
			let at_end = position + (clip.time(c_to) - span.from) * play.speed;
			if play.looped {
				// Starting from frame 0 ensures that if the asset is shorter than `hi`, EOF delivers
				// the whole file so wrapping stays exact.
				let hi_sec = match (play.playback_region, play.loop_region) {
					(Some((pmin, pmax)), Some((lmin, lmax))) if pmax > pmin && lmax > lmin && lmax.min(pmax) > lmin.max(pmin) => at_end.min(lmax.min(pmax)),
					(_, Some((lmin, lmax))) if lmax > lmin => at_end.min(lmax),
					(Some((pmin, pmax)), _) if pmax > pmin => at_end.min(pmax),
					_ => at_end,
				};
				let hi = (((hi_sec * rate as f64).ceil() as i64 + 4).max(0) as usize).min(full_frames);
				min_frame = 0;
				max_frame = max_frame.max(hi);
			} else {
				let hi_sec = match play.playback_region {
					Some((min, max)) if max > min => at_end.min(max),
					_ => at_end,
				};
				let lo = ((at_first * rate as f64).floor() as i64 - 2).max(0) as usize;
				let hi = (((hi_sec * rate as f64).ceil() as i64 + 4).max(0) as usize).min(full_frames);
				min_frame = min_frame.min(lo);
				max_frame = max_frame.max(hi);
			}
		}
	}
	if min_frame > max_frame || min_frame >= full_frames {
		return Some((full_frames, full_frames));
	}
	let window_bytes = (max_frame - min_frame) as u64 * channels as u64 * 4;
	if window_bytes * 2 >= full_bytes && full_bytes.saturating_sub(window_bytes) < WHOLE_DECODE_BYTES {
		return None;
	}
	Some((min_frame, max_frame))
}

/// Runs ffmpeg to decode `bytes` with `filter`, streaming the WAV stdout directly into `Vec<f32>`
/// (with `silence` leading silent frames, avoiding an intermediate whole-file byte buffer).
fn run_decode_ffmpeg(ffmpeg: &Path, bytes: &[u8], skip_manual: bool, filter: &str, silence: usize, cap_frames: Option<usize>) -> Result<(u32, usize, Vec<f32>)> {
	let mut command = Command::new(ffmpeg);
	ror_assets::hide_api_key(&mut command);
	command.args(["-hide_banner", "-nostats", "-loglevel", "error"]);
	if skip_manual {
		command.args(["-flags2", "skip_manual"]);
	}
	command.args(["-i", "pipe:0", "-map", "0:a:0", "-af", filter]);
	command.args(["-c:a", "pcm_f32le", "-f", "wav", "pipe:1"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
	crate::video::below_normal(&mut command);
	let mut child = command.spawn().with_context(|| format!("starting {}", ffmpeg.display()))?;
	let mut stdin = child.stdin.take().context("ffmpeg's stdin")?;
	let mut stderr = child.stderr.take().context("ffmpeg's stderr")?;
	let mut stdout = child.stdout.take().context("ffmpeg's stdout")?;
	let (decoded, said) = std::thread::scope(|scope| {
		scope.spawn(move || {
			// (a decoder that stops early closes the pipe: what it said explains it)
			let _ = stdin.write_all(bytes);
		});
		let errors = scope.spawn(move || {
			let mut text = String::new();
			let _ = stderr.read_to_string(&mut text);
			text
		});
		let decoded = read_wav(&mut stdout, silence, cap_frames);
		(decoded, errors.join().unwrap_or_default())
	});
	let status = child.wait()?;
	if !status.success() {
		bail!("ffmpeg could not decode it: {}", said.trim().lines().last().unwrap_or("no reason given"));
	}
	decoded
}

/// Decodes an asset's bytes with ffmpeg: an Ogg Vorbis stream from its first played frame to its last, an
/// MP3 as a client plays every frame of it (module notes), anything else as ffmpeg trims it; more than two
/// channels mixed down to two.
#[cfg(test)]
pub(crate) fn decode(ffmpeg: &Path, bytes: &[u8]) -> Result<Source> {
	decode_window(ffmpeg, bytes, None)
}

/// Decodes either the full asset (`window == None`) or only frames `[start, end)` (`Some((start, end))`),
/// producing samples bit-identical to decoding the whole asset and slicing `[start..end]`.
pub(crate) fn decode_window(ffmpeg: &Path, bytes: &[u8], window: Option<(usize, usize)>) -> Result<Source> {
	let vorbis = vorbis_info(bytes);
	let mp3 = if vorbis.is_some() || bytes.starts_with(b"OggS") { None } else { mp3_layout(bytes) };
	let skip_manual = vorbis.is_some() || mp3.is_some();
	let base_af = if vorbis.is_some() { "aselect=gte(n\\,1),aformat=channel_layouts=mono|stereo" } else { "aformat=channel_layouts=mono|stereo" };

	if let Some((win_start, win_end)) = window {
		if let Some(layout) = mp3 {
			let win_start = win_start.min(layout.frames);
			let win_end = win_end.min(layout.frames);
			if win_start >= win_end {
				let filter = format!("{base_af},atrim=end_sample=1");
				let (rate, channels, _) = run_decode_ffmpeg(ffmpeg, bytes, true, &filter, 0, Some(1))?;
				return Ok(Source { rate, channels, total_frames: layout.frames, offset: layout.frames, whole: false, exact_total: true, samples: Vec::new() });
			}
			let want = win_end - win_start;
			let lead_silence = layout.silent.saturating_sub(win_start).min(want);
			let ff_start = win_start.saturating_sub(layout.silent);
			let ff_end = win_end.saturating_sub(layout.silent);
			if ff_start >= ff_end {
				let filter = format!("{base_af},atrim=end_sample=1");
				let (rate, channels, _) = run_decode_ffmpeg(ffmpeg, bytes, true, &filter, 0, Some(1))?;
				return Ok(Source { rate, channels, total_frames: layout.frames, offset: win_start, whole: false, exact_total: true, samples: vec![0.0; lead_silence * channels] });
			}
			let filter = if ff_start == 0 {
				format!("{base_af},atrim=end_sample={ff_end}")
			} else {
				format!("{base_af},atrim=start_sample={ff_start}:end_sample={ff_end}")
			};
			let (rate, channels, mut samples) = run_decode_ffmpeg(ffmpeg, bytes, true, &filter, lead_silence, Some(want))?;
			samples.resize(want * channels, 0.0);
			let whole = win_start == 0 && win_end == layout.frames;
			return Ok(Source { rate, channels, total_frames: layout.frames, offset: win_start, whole, exact_total: true, samples });
		}
		if let Some(info) = vorbis {
			let granule = info.last_granule.map(|g| g as usize);
			let win_end = granule.map_or(win_end, |g| win_end.min(g));
			if let Some(g) = granule
				&& win_start >= g
			{
				let filter = format!("{base_af},atrim=end_sample=1");
				let (rate, channels, probe) = run_decode_ffmpeg(ffmpeg, bytes, true, &filter, 0, Some(1))?;
				if probe.is_empty() {
					bail!("no audio in it");
				}
				return Ok(Source { rate, channels, total_frames: g, offset: g, whole: false, exact_total: true, samples: Vec::new() });
			}
			let want = win_end.saturating_sub(win_start);
			let filter = if win_start == 0 {
				format!("{base_af},atrim=end_sample={win_end}")
			} else {
				format!("{base_af},atrim=start_sample={win_start}:end_sample={win_end}")
			};
			let (rate, channels, mut samples) = run_decode_ffmpeg(ffmpeg, bytes, true, &filter, 0, Some(want))?;
			let got = samples.len() / channels;
			if got == 0 {
				if win_start > 0 {
					// A stream with shifted granules ended before `win_start`: decode whole for its true end.
					return decode_window(ffmpeg, bytes, None);
				}
				bail!("no audio in it");
			}
			if got < want {
				let total_frames = win_start + got;
				return Ok(Source { rate, channels, total_frames, offset: win_start, whole: win_start == 0, exact_total: true, samples });
			}
			samples.truncate(want * channels);
			let reached_granule = granule.is_some_and(|g| win_end >= g);
			let whole = win_start == 0 && reached_granule;
			return Ok(Source { rate, channels, total_frames: win_end, offset: win_start, whole, exact_total: reached_granule, samples });
		}
	}

	let cap_frames = mp3.map(|layout| layout.frames).or_else(|| vorbis.and_then(|info| info.last_granule.map(|g| g as usize)));
	let (rate, channels, mut samples) = run_decode_ffmpeg(ffmpeg, bytes, skip_manual, base_af, mp3.map_or(0, |layout| layout.silent), cap_frames)?;
	if let Some(info) = vorbis
		&& let Some(granule) = info.last_granule
	{
		let frames = (granule as usize).min(samples.len() / channels);
		samples.truncate(frames * channels);
	}
	if let Some(layout) = mp3 {
		// (ending where the client's frames do)
		samples.resize(layout.frames * channels, 0.0);
	}
	let total_frames = samples.len() / channels;
	if total_frames == 0 {
		bail!("no audio in it");
	}
	Ok(Source { rate, channels, total_frames, offset: 0, whole: true, exact_total: true, samples })
}

/// Streams a WAV of 32-bit float frames from `reader` (ffmpeg's to a pipe: its data chunk's size is
/// unknown, so read until EOF) directly into `Vec<f32>`, avoiding a whole-file byte buffer copy.
fn read_wav(reader: &mut impl Read, silence: usize, cap_frames: Option<usize>) -> Result<(u32, usize, Vec<f32>)> {
	let mut riff = [0u8; 12];
	reader.read_exact(&mut riff).context("ffmpeg gave no WAV")?;
	if &riff[0..4] != b"RIFF" || &riff[8..12] != b"WAVE" {
		bail!("ffmpeg gave no WAV");
	}
	let mut format = None;
	loop {
		let mut head = [0u8; 8];
		if reader.read_exact(&mut head).is_err() {
			bail!("a WAV without its data");
		}
		let kind = &head[0..4];
		let size = u32::from_le_bytes(head[4..8].try_into()?) as usize;
		if kind == b"data" {
			let (rate, channels) = format.context("a WAV without its format")?;
			if !(1..=2).contains(&channels) || rate == 0 {
				bail!("{channels} channels at {rate} Hz");
			}
			let frame_bytes = 4 * channels;
			let mut samples = Vec::with_capacity(cap_frames.map_or(silence * channels, |frames| frames.max(silence) * channels));
			samples.resize(silence * channels, 0.0);
			// Aligned 64 KB staging buffer: read bytes straight into f32 slots on little-endian.
			let mut chunk = vec![0.0f32; 16_384];
			let mut carry = [0u8; 8];
			let mut carry_len = 0usize;
			loop {
				let raw = bytemuck::cast_slice_mut::<f32, u8>(&mut chunk);
				raw[..carry_len].copy_from_slice(&carry[..carry_len]);
				let n = reader.read(&mut raw[carry_len..]).context("reading ffmpeg's output")?;
				if n == 0 {
					break;
				}
				let total = carry_len + n;
				let complete = total / frame_bytes * frame_bytes;
				carry_len = total - complete;
				carry[..carry_len].copy_from_slice(&raw[complete..total]);
				#[cfg(target_endian = "little")]
				samples.extend_from_slice(&chunk[..complete / 4]);
				#[cfg(not(target_endian = "little"))]
				samples.extend(raw[..complete].chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().expect("4 bytes"))));
			}
			return Ok((rate, channels, samples));
		}
		let skip = size + (size & 1);
		if kind == b"fmt " && size >= 16 {
			let mut fmt = vec![0u8; skip];
			reader.read_exact(&mut fmt).context("reading WAV format")?;
			let channels = u16::from_le_bytes(fmt[2..4].try_into()?) as usize;
			let rate = u32::from_le_bytes(fmt[4..8].try_into()?);
			format = Some((rate, channels));
		} else {
			let mut discarded = reader.take(skip as u64);
			std::io::copy(&mut discarded, &mut std::io::sink()).context("skipping WAV chunk")?;
		}
	}
}

struct CacheEntry {
	source: Arc<Source>,
	last_used: u64,
}

/// Bounded LRU cache of decoded audio sources keyed by the compressed asset's BLAKE3 hash.
/// Shared across clips in the render service via [`crate::job::SceneCache`], deduplicating concurrent
/// decodes of the same asset and relieved under memory pressure ([`crate::job::relieve`]).
pub(crate) struct SourceCache {
	entries: Mutex<HashMap<[u8; 32], CacheEntry>>,
	inflight: Mutex<HashMap<[u8; 32], Arc<Mutex<()>>>>,
	tick: AtomicU64,
	budget: u64,
}

impl Default for SourceCache {
	fn default() -> Self {
		Self::with_budget(CACHE_BUDGET)
	}
}

impl SourceCache {
	pub(crate) fn with_budget(budget: u64) -> Self {
		Self { entries: Mutex::default(), inflight: Mutex::default(), tick: AtomicU64::new(0), budget }
	}

	/// Returns a cached decoded [`Source`] covering `window` (`None` for the whole asset), or decodes
	/// and caches it under the BLAKE3 hash of `bytes`. Concurrent misses for one asset decode it once.
	pub(crate) fn get_or_decode(&self, ffmpeg: &Path, bytes: &[u8], window: Option<(usize, usize)>) -> Result<Arc<Source>> {
		let key = *blake3::hash(bytes).as_bytes();
		if let Some(hit) = self.lookup(&key, window) {
			return Ok(hit);
		}
		let turn = self.inflight.lock().entry(key).or_default().clone();
		let result = {
			let _turn = turn.lock();
			if let Some(hit) = self.lookup(&key, window) {
				Ok(hit)
			} else {
				let source = Arc::new(decode_window(ffmpeg, bytes, window)?);
				if source.bytes() <= self.budget {
					let tick = self.tick.fetch_add(1, Ordering::Relaxed);
					let mut entries = self.entries.lock();
					let replace = entries.get(&key).is_none_or(|existing| !(existing.source.whole && !source.whole));
					if replace {
						entries.insert(key, CacheEntry { source: source.clone(), last_used: tick });
						Self::evict_locked(&mut entries, self.budget);
					}
				}
				Ok(source)
			}
		};
		let mut inflight = self.inflight.lock();
		if Arc::strong_count(&turn) == 2 {
			inflight.remove(&key);
		}
		result
	}

	fn lookup(&self, key: &[u8; 32], window: Option<(usize, usize)>) -> Option<Arc<Source>> {
		let mut entries = self.entries.lock();
		let entry = entries.get_mut(key)?;
		if !entry.source.covers(window) {
			return None;
		}
		entry.last_used = self.tick.fetch_add(1, Ordering::Relaxed);
		Some(entry.source.clone())
	}

	fn evict_locked(entries: &mut HashMap<[u8; 32], CacheEntry>, budget: u64) -> u64 {
		let mut total: u64 = entries.values().map(|entry| entry.source.bytes()).sum();
		let before = total;
		if total <= budget {
			return 0;
		}
		// Evict idle LRU entries first, then active LRU entries so the cache never retains past budget.
		let mut order: Vec<(bool, u64, [u8; 32])> = entries.iter().map(|(&key, entry)| (Arc::strong_count(&entry.source) > 1, entry.last_used, key)).collect();
		order.sort_by_key(|&(in_use, tick, _)| (in_use, tick));
		for (_, _, key) in order {
			if total <= budget {
				break;
			}
			if let Some(removed) = entries.remove(&key) {
				total = total.saturating_sub(removed.source.bytes());
			}
		}
		before - total
	}

	/// Drops every cached entry and returns the idle bytes freed immediately.
	pub(crate) fn release_all(&self) -> u64 {
		let mut entries = self.entries.lock();
		let freed: u64 = entries.values().filter(|entry| Arc::strong_count(&entry.source) == 1).map(|entry| entry.source.bytes()).sum();
		entries.clear();
		freed
	}

	#[cfg(test)]
	pub(crate) fn bytes(&self) -> u64 {
		self.entries.lock().values().map(|entry| entry.source.bytes()).sum()
	}

	#[cfg(test)]
	pub(crate) fn len(&self) -> usize {
		self.entries.lock().len()
	}
}

/// An encoder of the mix into a sound track file (the clip's codec, or a copy's).
struct Track {
	codec: Codec,
	child: std::process::Child,
	input: Option<Box<dyn Write + Send>>,
	errors: Option<std::thread::JoinHandle<String>>,
	file: PathBuf,
}

impl Track {
	fn start(ffmpeg: &Path, codec: Codec, out: &Path) -> Result<Track> {
		let listed = crate::video::ffmpeg_encoders(ffmpeg)?;
		let has = |name: &str| listed.lines().any(|line| line.split_whitespace().nth(1) == Some(name));
		let (arguments, muxer, name): (&[&str], &str, &str) = match codec {
			Codec::Aac if has("aac") => (&["-c:a", "aac", "-b:a", "128k"], "mp4", "audio.m4a"),
			Codec::Aac => bail!("{} has no AAC encoder", ffmpeg.display()),
			Codec::Opus if has("libopus") => (&["-c:a", "libopus", "-b:a", "96k"], "webm", "audio.weba"),
			Codec::Opus if has("libvorbis") => (&["-c:a", "libvorbis", "-q:a", "4"], "webm", "audio.weba"),
			Codec::Opus => bail!("{} has no Opus or Vorbis encoder", ffmpeg.display()),
		};
		let file = crate::output::temporary_of(&out.join(name));
		let mut command = Command::new(ffmpeg);
		ror_assets::hide_api_key(&mut command);
		command.args(["-hide_banner", "-nostats", "-loglevel", "error", "-y", "-f", "f32le", "-ar", "48000", "-ac", "2", "-i", "pipe:0"]).args(arguments);
		command.args(["-f", muxer]).arg(&file).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped());
		let input = crate::video::encoder_input(&mut command);
		crate::video::below_normal(&mut command);
		let mut child = command.spawn().with_context(|| format!("starting {}", ffmpeg.display()))?;
		let mut stderr = child.stderr.take().context("ffmpeg's stderr")?;
		let errors = std::thread::spawn(move || {
			let mut text = String::new();
			let _ = stderr.read_to_string(&mut text);
			text
		});
		let input: Box<dyn Write + Send> = match input {
			Some(file) => Box::new(file),
			None => Box::new(child.stdin.take().context("ffmpeg's stdin")?),
		};
		Ok(Track { codec, child, input: Some(input), errors: Some(errors), file })
	}

	fn write(&mut self, block: &[f32]) -> Result<()> {
		let input = self.input.as_mut().context("the track's input closed")?;
		input.write_all(bytemuck::cast_slice(block)).context("writing to ffmpeg")
	}

	/// Its input closed and its ffmpeg waited for: the file, or why there is none.
	fn finish(mut self) -> Result<PathBuf> {
		drop(self.input.take());
		let status = self.child.wait()?;
		let said = self.errors.take().and_then(|errors| errors.join().ok()).unwrap_or_default();
		if !status.success() {
			bail!("ffmpeg ({status}): {}", said.trim().lines().last().unwrap_or("no reason given"));
		}
		Ok(std::mem::take(&mut self.file))
	}
}

impl Drop for Track {
	fn drop(&mut self) {
		if self.input.take().is_some() {
			let _ = self.child.kill();
			let _ = self.child.wait();
		}
		if !self.file.as_os_str().is_empty() {
			let _ = std::fs::remove_file(&self.file);
		}
	}
}

/// What the clip asks of its sound.
pub(crate) struct Request {
	/// The sound log (an `events.json` beside the playback file)
	pub log: PathBuf,
	/// Pre-parsed log from [`inspect_sidecar`], avoiding a second read of `events.json`.
	pub parsed: Option<Result<Log, String>>,
	pub format: VideoFormat,
	/// A montage of `times`: no stretch of the recording to play
	pub montage: bool,
	pub ffmpeg: Option<PathBuf>,
	pub assets: ror_assets::Assets,
	/// Bounded decoded-source cache shared across clips in the render service.
	pub cache: Option<Arc<SourceCache>>,
	/// The clip's folder (the tracks' temporary files)
	pub out: PathBuf,
	pub clip: Clip,
	/// The tracks to encode: the clip's codec, then its copies'
	pub codecs: Vec<Codec>,
}

/// What the mix made, once the clip's frames are drawn.
enum Prepared {
	/// The log has no sound rows: the clip says nothing of sound
	Nothing,
	/// No track (`report.status` silent), or the tracks made for the report's voices
	Done { report: AudioReport, tracks: Vec<(Codec, PathBuf)> },
}

/// A clip's sound made beside its frames ([`Sound::start`]) and put in its files once they are written
/// ([`Sound::finish`]). Dropped unfinished (the clip failed), its work stops and its files go.
pub(crate) struct Sound {
	/// The work, and how long it took (ms)
	thread: Option<std::thread::JoinHandle<(Prepared, f64)>>,
	/// Settled without spawning a thread (empty log, montage, non-audio format, no ffmpeg, or bad log)
	immediate: Option<Prepared>,
	cancel: Arc<AtomicBool>,
}

/// The sound log beside a clip's playback file, if there is one and its tail does not already say
/// `"sounds": []`.
pub(crate) fn sidecar(playback_file: Option<&Path>) -> Option<PathBuf> {
	let log = playback_file?.with_file_name("events.json");
	(log.is_file() && !tail_has_no_sounds(&log)).then_some(log)
}

/// Reads `events.json` beside `playback_file` once if present and not trivially empty (`"sounds": []`).
/// Returns `None` when there are no sound rows (zero thread, zero admission overhead), `Some(Ok(..))`
/// when sound rows exist, or `Some(Err(..))` when the log could not be read or has an unsupported version.
pub(crate) fn inspect_sidecar(playback_file: Option<&Path>) -> Option<Result<(PathBuf, Log), (PathBuf, String)>> {
	let path = sidecar(playback_file)?;
	match read_log(&path) {
		Ok(Some(log)) => Some(Ok((path, log))),
		Ok(None) => None,
		Err(error) => Some(Err((path, format!("{error:#}")))),
	}
}

/// Upper-bound estimate of decoded PCM f32 bytes this clip's sound spans will hold in RAM (for
/// [`crate::budget::clip_need_with_audio`]).
pub(crate) fn estimate_bytes(log: &Log, clip: &Clip, format: VideoFormat, montage: bool) -> u64 {
	if montage || !matches!(format, VideoFormat::Mp4 | VideoFormat::Webm) {
		return 0;
	}
	let mut by_id: HashMap<&str, (f64, f64, bool)> = HashMap::new();
	for span in &log.spans {
		let c_from = clip.frame_at(span.from);
		let c_to = clip.frame_at(span.to);
		if c_from >= c_to || span.play.sound_id.is_empty() {
			continue;
		}
		let entry = by_id.entry(span.play.sound_id.as_str()).or_insert((f64::INFINITY, 0.0, false));
		let play = &span.play;
		if play.speed <= 0.0 {
			continue;
		}
		let start_bound = match play.playback_region {
			Some((min, max)) if max > min => min.max(0.0),
			_ => 0.0,
		};
		let position = play.position.max(start_bound);
		let at_first = position + (clip.time(c_from) - span.from) * play.speed;
		let at_end = position + (clip.time(c_to) - span.from) * play.speed;
		if !at_first.is_finite() || !at_end.is_finite() {
			entry.2 = true;
			continue;
		}
		if play.looped {
			let hi_sec = match (play.playback_region, play.loop_region) {
				(Some((pmin, pmax)), Some((lmin, lmax))) if pmax > pmin && lmax > lmin && lmax.min(pmax) > lmin.max(pmin) => at_end.min(lmax.min(pmax)),
				(_, Some((lmin, lmax))) if lmax > lmin => at_end.min(lmax),
				(Some((pmin, pmax)), _) if pmax > pmin => at_end.min(pmax),
				_ => at_end,
			};
			entry.0 = 0.0;
			entry.1 = entry.1.max(hi_sec);
		} else {
			let hi_sec = match play.playback_region {
				Some((min, max)) if max > min => at_end.min(max),
				_ => at_end,
			};
			entry.0 = entry.0.min(at_first.max(0.0));
			entry.1 = entry.1.max(hi_sec);
		}
	}
	let mut total = 0u64;
	for (_, (lo, hi, unbounded)) in by_id {
		let bytes = if unbounded || !lo.is_finite() || !hi.is_finite() {
			UNBOUNDED_SOURCE_ESTIMATE
		} else {
			let secs = (hi - lo).max(0.0);
			((secs * (RATE as f64 * 2.0 * 4.0)).ceil() as u64).max(WHOLE_DECODE_BYTES)
		};
		total = total.saturating_add(bytes);
	}
	total
}

impl Sound {
	/// Reads the log, fetches and decodes the assets and encodes the mix, on a thread of its own
	/// (or settles immediately without spawning a thread when there is nothing to mix).
	pub fn start(mut request: Request) -> Sound {
		let cancel = Arc::new(AtomicBool::new(false));
		if let Some(immediate) = settle_early(&mut request) {
			return Sound { thread: None, immediate: Some(immediate), cancel };
		}
		let stop = cancel.clone();
		let thread = std::thread::Builder::new()
			.name("ror-audio".into())
			.spawn(move || {
				crate::video::thread_below_normal();
				let started = std::time::Instant::now();
				let prepared = prepare(request, &stop);
				(prepared, started.elapsed().as_secs_f64() * 1000.0)
			})
			.ok();
		Sound { thread, immediate: None, cancel }
	}

	/// The tracks put into the clip's file (`video`) and its copies' (`copies`: those written, each with
	/// whether it takes sound), each by a stream copy into a new file put in its place; the report of what
	/// was heard (None: the log has no sound rows), and how long the sound took to make beside the frames
	/// (ms: reading the log, fetching, decoding, mixing and encoding).
	#[cfg(test)]
	pub(crate) fn finish(self, ffmpeg: Option<&Path>, video: &Path, copies: &[(PathBuf, bool)]) -> (Option<AudioReport>, f64) {
		self.finish_into(ffmpeg, video, copies, None).expect("no pending MP4 to fail")
	}

	/// Like [`Sound::finish`], but when `pending_mp4` holds an open in-process [`crate::mp4::Mp4Writer`]
	/// (x264 or NVENC), embeds the AAC track directly into `pending_mp4` without launching a remux
	/// `ffmpeg` process (falling back to [`remux`] if the reserved `moov` room ever overflows).
	pub(crate) fn finish_into(
		mut self,
		ffmpeg: Option<&Path>,
		video: &Path,
		copies: &[(PathBuf, bool)],
		pending_mp4: Option<crate::video::PendingMp4>,
	) -> Result<(Option<AudioReport>, f64)> {
		let (prepared, made_ms) = if let Some(immediate) = self.immediate.take() {
			(immediate, 0.0)
		} else if let Some(thread) = self.thread.take() {
			thread.join().unwrap_or_else(|_| (Prepared::Done { report: AudioReport { warnings: vec!["the sound's thread panicked".into()], ..Default::default() }, tracks: Vec::new() }, 0.0))
		} else {
			if let Some(pending) = pending_mp4 {
				pending.finish_video_only()?;
			}
			return Ok((None, 0.0));
		};
		let (mut report, tracks) = match prepared {
			Prepared::Nothing => {
				if let Some(pending) = pending_mp4 {
					pending.finish_video_only()?;
				}
				return Ok((None, made_ms));
			}
			Prepared::Done { report, tracks } => (report, tracks),
		};
		let track = |codec: Codec| tracks.iter().find(|(made, _)| *made == codec).map(|(_, file)| file.as_path());
		let mut main_muxed = false;
		if let Some(pending) = pending_mp4 {
			if report.status != AudioStatus::Silent
				&& let Some(aac) = track(Codec::Aac)
			{
				match crate::mp4::AudioTrack::from_mp4(aac) {
					Ok(audio_track) => {
						main_muxed = pending.finish_with_audio(&audio_track)?;
					}
					Err(error) => {
						pending.finish_video_only()?;
						if ffmpeg.is_none() {
							report.warnings.push(format!("the sound track could not be put in {}: {error:#}", video.display()));
							report.status = AudioStatus::Silent;
							report.skipped = report.voices;
						}
					}
				}
			} else {
				pending.finish_video_only()?;
			}
		}
		if let Some(ffmpeg) = ffmpeg {
			if !main_muxed && report.status != AudioStatus::Silent {
				let put = Codec::of(video).and_then(track).context("no track for the clip's file").and_then(|track| remux(ffmpeg, video, track));
				if let Err(error) = put {
					report.warnings.push(format!("the sound track could not be put in {}: {error:#}", video.display()));
					report.status = AudioStatus::Silent;
					report.skipped = report.voices;
				}
			}
			if report.status != AudioStatus::Silent {
				for (copy, _) in copies.iter().filter(|(_, takes)| *takes) {
					let put = Codec::of(copy).and_then(track).context("no track for its kind of file").and_then(|track| remux(ffmpeg, copy, track));
					if let Err(error) = put {
						report.warnings.push(format!("copy {} has no sound: {error:#}", copy.display()));
					}
				}
			}
		}
		for (_, file) in &tracks {
			let _ = std::fs::remove_file(file);
		}
		Ok((Some(report), made_ms))
	}
}

impl Drop for Sound {
	fn drop(&mut self) {
		self.cancel.store(true, Ordering::Relaxed);
		if let Some(thread) = self.thread.take()
			&& let Ok((Prepared::Done { tracks, .. }, _)) = thread.join()
		{
			for (_, file) in tracks {
				let _ = std::fs::remove_file(file);
			}
		}
	}
}

/// Checks whether `request` can be answered immediately without starting the audio thread (empty log,
/// failed parse, montage, format without sound, no ffmpeg, or no spans overlapping the clip).
fn settle_early(request: &mut Request) -> Option<Prepared> {
	let silent = |voices: usize, warnings: Vec<String>| Prepared::Done { report: AudioReport { status: AudioStatus::Silent, voices, skipped: voices, warnings }, tracks: Vec::new() };
	if request.parsed.is_none() && tail_has_no_sounds(&request.log) {
		return Some(Prepared::Nothing);
	}
	let parsed = request.parsed.as_ref()?;
	let log = match parsed {
		Ok(log) => log,
		Err(error) => return Some(silent(0, vec![error.clone()])),
	};
	let mut warnings = log.warnings.clone();
	if request.montage {
		warnings.push("a clip of moments (--times) plays no stretch of the recording: no sound".into());
		return Some(silent(0, warnings));
	}
	let clip = &request.clip;
	let spans: Vec<&Span> = log.spans.iter().filter(|span| clip.frame_at(span.from) < clip.frame_at(span.to)).collect();
	let voices_by_rows = |spans: &[&Span]| spans.iter().map(|span| span.voice).collect::<std::collections::HashSet<_>>().len();
	if !matches!(request.format, VideoFormat::Mp4 | VideoFormat::Webm) {
		warnings.push(format!("{} holds no sound", format!("{:?}", request.format).to_lowercase()));
		return Some(silent(voices_by_rows(&spans), warnings));
	}
	if request.ffmpeg.is_none() {
		warnings.push("no ffmpeg (ROR_FFMPEG, PATH or winget's Gyan.FFmpeg) to decode and encode sound: no sound".into());
		return Some(silent(voices_by_rows(&spans), warnings));
	}
	if spans.is_empty() {
		return Some(silent(0, warnings));
	}
	None
}

/// The clip's sound, made on [`Sound`]'s thread: the log read, its voices in the clip found, their assets
/// fetched and decoded, and the mix encoded into a track per codec asked for.
fn prepare(request: Request, cancel: &AtomicBool) -> Prepared {
	let silent = |voices: usize, warnings: Vec<String>| Prepared::Done { report: AudioReport { status: AudioStatus::Silent, voices, skipped: voices, warnings }, tracks: Vec::new() };
	let log = match request.parsed {
		Some(Ok(log)) => log,
		Some(Err(error)) => return silent(0, vec![error]),
		None => match read_log(&request.log) {
			Ok(Some(log)) => log,
			Ok(None) => return Prepared::Nothing,
			Err(error) => return silent(0, vec![format!("{error:#}")]),
		},
	};
	let mut warnings = log.warnings;
	if request.montage {
		warnings.push("a clip of moments (--times) plays no stretch of the recording: no sound".into());
		return silent(0, warnings);
	}
	let clip = &request.clip;
	// the spans heard in the clip, as far as the rows tell (an asset's end is known once it is decoded)
	let spans: Vec<&Span> = log.spans.iter().filter(|span| clip.frame_at(span.from) < clip.frame_at(span.to)).collect();
	let voices_by_rows = |spans: &[&Span]| spans.iter().map(|span| span.voice).collect::<std::collections::HashSet<_>>().len();
	if !matches!(request.format, VideoFormat::Mp4 | VideoFormat::Webm) {
		warnings.push(format!("{} holds no sound", format!("{:?}", request.format).to_lowercase()));
		return silent(voices_by_rows(&spans), warnings);
	}
	let Some(ffmpeg) = request.ffmpeg.as_deref() else {
		warnings.push("no ffmpeg (ROR_FFMPEG, PATH or winget's Gyan.FFmpeg) to decode and encode sound: no sound".into());
		return silent(voices_by_rows(&spans), warnings);
	};
	if spans.is_empty() {
		return silent(0, warnings);
	}
	// the encoders started first, their launch (130-185 ms each, ffmpeg 7.1 on Windows) beside the decodes;
	// dropped unused, each is stopped and its file removed
	let mut tracks = Vec::new();
	for &codec in &request.codecs {
		match Track::start(ffmpeg, codec, &request.out) {
			Ok(track) => tracks.push(track),
			Err(error) => warnings.push(format!("no {} track: {error:#}", codec.name())),
		}
	}
	if tracks.is_empty() {
		return silent(voices_by_rows(&spans), warnings);
	}
	// each asset fetched (many at once) and decoded (a few at once, reusing cached decodes and trimming
	// large assets to the window the clip plays)
	let mut ids: Vec<&str> = spans.iter().map(|span| span.play.sound_id.as_str()).filter(|id| !id.is_empty()).collect();
	ids.sort_unstable();
	ids.dedup();
	let fetched = request.assets.fetch_many(&ids);
	let spans_by_id: Vec<Vec<&Span>> = ids.iter().map(|&id| spans.iter().copied().filter(|span| span.play.sound_id == id).collect()).collect();
	let next = AtomicUsize::new(0);
	type DecodeSlot = Mutex<Option<Result<Arc<Source>, String>>>;
	let decoded: Vec<DecodeSlot> = ids.iter().map(|_| Mutex::new(None)).collect();
	let cache = request.cache.as_deref();
	std::thread::scope(|scope| {
		for _ in 0..DECODES.min(ids.len()) {
			scope.spawn(|| {
				loop {
					let index = next.fetch_add(1, Ordering::Relaxed);
					if index >= ids.len() || cancel.load(Ordering::Relaxed) {
						break;
					}
					let source = match &fetched[index] {
						Ok(asset) => {
							let window = needed_window(&asset.bytes, &spans_by_id[index], clip);
							let got = match cache {
								Some(cache) => cache.get_or_decode(ffmpeg, &asset.bytes, window),
								None => decode_window(ffmpeg, &asset.bytes, window).map(Arc::new),
							};
							got.map_err(|error| format!("{}: {error:#}", ids[index]))
						}
						Err(error) => Err(error.to_string()),
					};
					*decoded[index].lock() = Some(source);
				}
			});
		}
	});
	let mut sources: HashMap<&str, Result<Arc<Source>, String>> = HashMap::new();
	for (id, source) in ids.iter().zip(decoded) {
		sources.insert(id, source.into_inner().unwrap_or_else(|| Err(format!("{id}: not decoded"))));
	}
	for source in sources.values() {
		if let Err(error) = source {
			warnings.push(error.clone());
		}
	}
	// the voices heard: a span of a decoded asset heard past its natural end's frame, or one left out
	let (mut heard, mut skipped) = (std::collections::HashSet::new(), std::collections::HashSet::new());
	let mut mixed: Vec<Voice> = Vec::new();
	let mut empty = 0;
	for span in &spans {
		match sources.get(span.play.sound_id.as_str()) {
			Some(Ok(source)) => {
				let mut voice = Voice::new(span, source.as_ref(), clip);
				if span.play.spatial.is_some() {
					voice.envelope = log.envelopes.get(&span.voice).map(Vec::as_slice);
					voice.drift = log.drifts.get(&span.voice).map(Vec::as_slice);
				}
				if voice.from < voice.to {
					heard.insert(span.voice);
					mixed.push(voice);
				}
			}
			Some(Err(_)) => {
				heard.insert(span.voice);
				skipped.insert(span.voice);
			}
			None => {
				heard.insert(span.voice);
				skipped.insert(span.voice);
				empty += 1;
			}
		}
	}
	if empty > 0 {
		warnings.push(format!("{empty} sound rows without a SoundId skipped"));
	}
	let (voices, skipped) = (heard.len(), skipped.len());
	if mixed.is_empty() {
		return silent(voices, warnings);
	}
	// the mix, a block at a time, into each track
	let mixing = mix(&mut mixed, clip, cancel, &mut |block| {
		for track in &mut tracks {
			track.write(block)?;
		}
		Ok(())
	});
	let mut made = Vec::new();
	let mut failed = None;
	for track in tracks {
		let codec = track.codec;
		match (&mixing, track.finish()) {
			(Ok(()), Ok(file)) => made.push((codec, file)),
			(Ok(()), Err(error)) => failed = Some(format!("{error:#}")),
			(Err(error), Ok(file)) => {
				let _ = std::fs::remove_file(file);
				failed = Some(format!("{error:#}"));
			}
			(Err(error), Err(_)) => failed = Some(format!("{error:#}")),
		}
	}
	if let Some(failed) = failed {
		warnings.push(format!("the sound track was not encoded: {failed}"));
		if made.is_empty() {
			return silent(voices, warnings);
		}
	}
	let status = if skipped == 0 { AudioStatus::Mixed } else { AudioStatus::Partial };
	Prepared::Done { report: AudioReport { status, voices, skipped, warnings }, tracks: made }
}

/// `video` with `track` beside its video stream: both copied as they are into a new file, checked to hold
/// a sound track, and put in `video`'s place.
fn remux(ffmpeg: &Path, video: &Path, track: &Path) -> Result<()> {
	let muxer = muxer(video)?;
	let temporary = crate::output::temporary_of(video);
	let mut command = Command::new(ffmpeg);
	ror_assets::hide_api_key(&mut command);
	command.args(["-hide_banner", "-nostats", "-loglevel", "error", "-y", "-i"]).arg(video).arg("-i").arg(track);
	command.args(["-map", "0:v:0", "-map", "1:a:0", "-c", "copy"]);
	if matches!(muxer, "mp4" | "mov") {
		command.args(["-movflags", "+faststart"]);
	}
	command.args(["-f", muxer]).arg(&temporary).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
	crate::video::below_normal(&mut command);
	let output = command.output().with_context(|| format!("starting {}", ffmpeg.display()))?;
	let checked = if output.status.success() {
		tracks_in(&temporary, muxer).and_then(|(video_tracks, sound_tracks)| if video_tracks == 1 && sound_tracks == 1 { Ok(()) } else { Err(anyhow!("it came out with {video_tracks} video and {sound_tracks} sound tracks")) })
	} else {
		Err(anyhow!("ffmpeg ({}): {}", output.status, String::from_utf8_lossy(&output.stderr).trim().lines().last().unwrap_or("no reason given")))
	};
	if let Err(error) = checked.and_then(|()| std::fs::rename(&temporary, video).with_context(|| format!("writing {}", video.display()))) {
		let _ = std::fs::remove_file(&temporary);
		return Err(error);
	}
	Ok(())
}

/// The video and sound tracks a file holds: an MP4's (or MOV's) by its `moov`'s handlers, a WebM's (or
/// Matroska's) by its `Tracks`' types.
pub(crate) fn tracks_in(file: &Path, muxer: &str) -> Result<(usize, usize)> {
	let mut reader = std::io::BufReader::new(std::fs::File::open(file).with_context(|| format!("reading {}", file.display()))?);
	if matches!(muxer, "mp4" | "mov") { mp4_tracks(&mut reader) } else { ebml_tracks(&mut reader) }
}

fn mp4_tracks(reader: &mut (impl Read + Seek)) -> Result<(usize, usize)> {
	let length = reader.seek(SeekFrom::End(0))?;
	reader.seek(SeekFrom::Start(0))?;
	let mut at = 0u64;
	while at + 8 <= length {
		let mut head = [0u8; 8];
		reader.read_exact(&mut head)?;
		let mut size = u32::from_be_bytes(head[0..4].try_into()?) as u64;
		let mut header = 8;
		if size == 1 {
			let mut large = [0u8; 8];
			reader.read_exact(&mut large)?;
			size = u64::from_be_bytes(large);
			header = 16;
		} else if size == 0 {
			size = length - at;
		}
		if size < header {
			bail!("a broken MP4 box at {at}");
		}
		if &head[4..8] == b"moov" {
			let mut moov = vec![0u8; usize::try_from(size - header)?];
			reader.read_exact(&mut moov)?;
			let (mut video, mut sound) = (0, 0);
			for trak in children(&moov).filter(|(kind, _)| kind == b"trak") {
				for mdia in children(trak.1).filter(|(kind, _)| kind == b"mdia") {
					for hdlr in children(mdia.1).filter(|(kind, _)| kind == b"hdlr") {
						match hdlr.1.get(8..12) {
							Some(b"vide") => video += 1,
							Some(b"soun") => sound += 1,
							_ => {}
						}
					}
				}
			}
			return Ok((video, sound));
		}
		at += size;
		reader.seek(SeekFrom::Start(at))?;
	}
	bail!("an MP4 without its moov")
}

/// An MP4 box's children: (type, body).
fn children(body: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
	let mut at = 0usize;
	std::iter::from_fn(move || {
		let size = u32::from_be_bytes(body.get(at..at + 4)?.try_into().ok()?) as usize;
		let kind: [u8; 4] = body.get(at + 4..at + 8)?.try_into().ok()?;
		let inner = body.get(at + 8..at.checked_add(size)?)?;
		at += size.max(8);
		Some((kind, inner))
	})
}

fn ebml_tracks(reader: &mut (impl Read + Seek)) -> Result<(usize, usize)> {
	/// An EBML number: (value, its length); an ID keeps its marker bit, a size does not
	fn number(reader: &mut impl Read, keep_marker: bool) -> Result<(u64, usize)> {
		let mut first = [0u8; 1];
		reader.read_exact(&mut first)?;
		let length = first[0].leading_zeros() as usize + 1;
		if length > 8 {
			bail!("a broken EBML number");
		}
		let mut value = if keep_marker { first[0] as u64 } else { (first[0] as u64) & (0xff >> length) };
		let mut unknown = value == (0xff >> length) && !keep_marker;
		for _ in 1..length {
			let mut byte = [0u8; 1];
			reader.read_exact(&mut byte)?;
			value = value << 8 | byte[0] as u64;
			unknown &= byte[0] == 0xff;
		}
		Ok((if unknown { u64::MAX } else { value }, length))
	}
	const SEGMENT: u64 = 0x1853_8067;
	const TRACKS: u64 = 0x1654_AE6B;
	const TRACK: u64 = 0xAE;
	const TRACK_TYPE: u64 = 0x83;
	const CLUSTER: u64 = 0x1F43_B675;
	let length = reader.seek(SeekFrom::End(0))?;
	reader.seek(SeekFrom::Start(0))?;
	let mut at = 0u64;
	while at < length {
		let (id, id_length) = number(reader, true)?;
		let (size, size_length) = number(reader, false)?;
		at += (id_length + size_length) as u64;
		match id {
			// inside the segment: its elements follow
			SEGMENT => continue,
			TRACKS => {
				let mut body = vec![0u8; usize::try_from(size)?];
				reader.read_exact(&mut body)?;
				let (mut video, mut sound) = (0, 0);
				let mut tracks = std::io::Cursor::new(body.as_slice());
				while (tracks.position() as usize) < body.len() {
					let (id, _) = number(&mut tracks, true)?;
					let (size, _) = number(&mut tracks, false)?;
					let end = tracks.position() + size;
					if id == TRACK {
						while tracks.position() < end {
							let (id, _) = number(&mut tracks, true)?;
							let (size, _) = number(&mut tracks, false)?;
							if id == TRACK_TYPE {
								let mut value = 0u64;
								for _ in 0..size {
									let mut byte = [0u8; 1];
									tracks.read_exact(&mut byte)?;
									value = value << 8 | byte[0] as u64;
								}
								match value {
									1 => video += 1,
									2 => sound += 1,
									_ => {}
								}
							} else {
								tracks.seek(SeekFrom::Current(size as i64))?;
							}
						}
					}
					tracks.seek(SeekFrom::Start(end))?;
				}
				return Ok((video, sound));
			}
			CLUSTER => break,
			_ if size == u64::MAX => bail!("an EBML element of unknown size before the tracks"),
			_ => {
				at += size;
				reader.seek(SeekFrom::Start(at))?;
			}
		}
	}
	bail!("a WebM without its tracks")
}

#[cfg(test)]
#[path = "audio_tests.rs"]
mod tests;
