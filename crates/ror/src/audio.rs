//! A clip's sound: the sound log a recording keeps beside its playback (`events.json`'s `sounds`, written by
//! `ree record`; its format in ree's docs/cli.md, "The sound log") mixed flat into the clip ([`crate::video`]).
//!
//! The log says, for each playback of a Sound (a voice), every change of what it plays: a row with its asset,
//! gains, speed, where in the asset it plays from, whether it loops and its played and looped parts. Rows are
//! applied in the file's order from the recording's start, so a clip that starts in the middle of a voice
//! (a loop, a seek, a speed change) plays it from where the recording's playhead was. Each voice is heard at
//! its own gain (`volume × groupVolume`), resampled at its speed and the clip's (a quarter-speed clip plays
//! its sounds four times slower and lower), the same in both ears: no emitter position, no roll-off.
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
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};

use crate::video::VideoFormat;

/// The mix's rate: 48,000 frames a second, two channels.
pub const RATE: u32 = 48_000;
/// Frames mixed at once and handed to the encoders (0.1 s, 38 KB).
const BLOCK: usize = 4_800;
/// Assets decoded at once.
const DECODES: usize = 4;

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
}

/// One row of the log: a change of what a voice plays, and everything it plays from then on.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Row {
	time: f64,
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
}

impl Row {
	fn play(&self, version: Version) -> Play {
		Play {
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

/// A log read: its spans in the order they start, and what was skipped reading it.
#[derive(Debug, Default)]
pub(crate) struct Log {
	pub spans: Vec<Span>,
	pub warnings: Vec<String>,
}

/// The log at `path` (an `events.json`): None when it has no sound rows; Err when it cannot be read or its
/// version is not one this reads.
pub(crate) fn read_log(path: &Path) -> Result<Option<Log>> {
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
	Ok(Some(spans(&log.sounds, version)))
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
	Log { spans, warnings }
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

/// An asset decoded: its frames from the first the stream plays to its last, interleaved.
pub(crate) struct Source {
	pub rate: u32,
	/// 1 or 2
	pub channels: usize,
	pub samples: Vec<f32>,
}

impl Source {
	pub fn frames(&self) -> usize {
		self.samples.len() / self.channels
	}

	/// Its length in seconds: a Sound's TimeLength
	pub fn seconds(&self) -> f64 {
		self.frames() as f64 / self.rate as f64
	}

	/// The (left, right) at a fractional frame, Catmull-Rom between the frames on either side (none past
	/// either end).
	#[inline]
	fn at(&self, position: f64) -> (f32, f32) {
		let whole = position.floor();
		let t = (position - whole) as f32;
		let index = whole as i64;
		let frames = self.frames() as i64;
		let frame = |at: i64| -> (f32, f32) {
			if at < 0 || at >= frames {
				return (0.0, 0.0);
			}
			let at = at as usize * self.channels;
			if self.channels == 1 { (self.samples[at], self.samples[at]) } else { (self.samples[at], self.samples[at + 1]) }
		};
		let (a, b, c, d) = (frame(index - 1), frame(index), frame(index + 1), frame(index + 2));
		let spline = |p0: f32, p1: f32, p2: f32, p3: f32| p1 + 0.5 * t * (p2 - p0 + t * (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3 + t * (3.0 * (p1 - p2) + p3 - p0)));
		(spline(a.0, b.0, c.0, d.0), spline(a.1, b.1, c.1, d.1))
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
		Voice { span, source, from, to, end, loop_start, loop_end, position }
	}

	/// Adds its frames `first..` of the mix into `block` (stereo, interleaved; frame `first` at the start).
	fn mix(&self, block: &mut [f32], first: usize, clip: &Clip) {
		let play = &self.span.play;
		if play.speed <= 0.0 || play.gain <= 0.0 {
			return;
		}
		let gain = play.gain as f32;
		let looped = play.looped && self.loop_end > self.loop_start;
		let rate = self.source.rate as f64;
		let last = first + block.len() / 2;
		for frame in self.from.max(first)..self.to.min(last) {
			let mut at = self.position + (clip.time(frame) - self.span.from) * play.speed;
			if looped {
				if at >= self.loop_end {
					at = self.loop_start + (at - self.loop_end) % (self.loop_end - self.loop_start);
				}
			} else if at >= self.end {
				break;
			}
			let (left, right) = self.source.at(at * rate);
			let out = (frame - first) * 2;
			block[out] += left * gain;
			block[out + 1] += right * gain;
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

/// Whether an Ogg stream's first page holds a Vorbis identification header.
fn is_vorbis(bytes: &[u8]) -> bool {
	if !bytes.starts_with(b"OggS") || bytes.len() < 27 {
		return false;
	}
	let segments = bytes[26] as usize;
	bytes.get(27 + segments..).is_some_and(|body| body.starts_with(b"\x01vorbis"))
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

/// An MPEG audio Layer III frame header: its version bits (3 MPEG-1, 2 MPEG-2, 0 MPEG-2.5), rate, size in
/// bytes and side information's size.
#[derive(Clone, Copy)]
struct Mp3Frame {
	version: u8,
	rate: u32,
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
		let side = match (mpeg1, mode >> 6 == 3) {
			(true, false) => 32,
			(true, true) | (false, false) => 17,
			(false, true) => 9,
		};
		Some(Mp3Frame { version, rate, size, side })
	}

	fn same_stream(self, next: Mp3Frame) -> bool {
		next.version == self.version && next.rate == self.rate
	}
}

/// What a client plays of an MP3 (ree's sound_length.rs `read_mp3`, measured on a 0.747 client): every
/// frame after the ID3v2 tags and any junk, with no gapless trims, a first frame that holds a Xing tag
/// left out and one holding an Info or VBRI tag played as silence. The frames it plays, and those of
/// silence a decode by ffmpeg lacks at its start (ffmpeg reads an Info or VBRI frame as its tag). None for
/// bytes that are no MP3 ree reads.
fn mp3_layout(bytes: &[u8]) -> Option<(usize, usize)> {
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
	(frames > 0).then_some((frames * per_frame, silent))
}

/// Decodes an asset's bytes with ffmpeg: an Ogg Vorbis stream from its first played frame to its last, an
/// MP3 as a client plays every frame of it (module notes), anything else as ffmpeg trims it; more than two
/// channels mixed down to two.
pub(crate) fn decode(ffmpeg: &Path, bytes: &[u8]) -> Result<Source> {
	let vorbis = is_vorbis(bytes);
	let mp3 = if vorbis || bytes.starts_with(b"OggS") { None } else { mp3_layout(bytes) };
	let mut command = Command::new(ffmpeg);
	ror_assets::hide_api_key(&mut command);
	command.args(["-hide_banner", "-nostats", "-loglevel", "error"]);
	if vorbis || mp3.is_some() {
		command.args(["-flags2", "skip_manual"]);
	}
	command.args(["-i", "pipe:0", "-map", "0:a:0", "-af"]);
	command.arg(if vorbis { "aselect=gte(n\\,1),aformat=channel_layouts=mono|stereo" } else { "aformat=channel_layouts=mono|stereo" });
	command.args(["-c:a", "pcm_f32le", "-f", "wav", "pipe:1"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
	crate::video::below_normal(&mut command);
	let mut child = command.spawn().with_context(|| format!("starting {}", ffmpeg.display()))?;
	let mut stdin = child.stdin.take().context("ffmpeg's stdin")?;
	let mut stderr = child.stderr.take().context("ffmpeg's stderr")?;
	let mut stdout = child.stdout.take().context("ffmpeg's stdout")?;
	let mut wav = Vec::new();
	let (read, said) = std::thread::scope(|scope| {
		scope.spawn(move || {
			// (a decoder that stops early closes the pipe: what it said explains it)
			let _ = stdin.write_all(bytes);
		});
		let errors = scope.spawn(move || {
			let mut text = String::new();
			let _ = stderr.read_to_string(&mut text);
			text
		});
		let read = stdout.read_to_end(&mut wav);
		(read, errors.join().unwrap_or_default())
	});
	let status = child.wait()?;
	read.context("reading ffmpeg's output")?;
	if !status.success() {
		bail!("ffmpeg could not decode it: {}", said.trim().lines().last().unwrap_or("no reason given"));
	}
	// (the tag frame a client plays and ffmpeg leaves out, as silence before ffmpeg's frames)
	let (rate, channels, samples) = wav_samples(&wav, mp3.map_or(0, |(_, silent)| silent))?;
	let mut source = Source { rate, channels, samples };
	if vorbis && let Some(granule) = last_granule(bytes) {
		let frames = (granule as usize).min(source.frames());
		source.samples.truncate(frames * channels);
	}
	if let Some((frames, _)) = mp3 {
		// (ending where the client's frames do)
		source.samples.resize(frames * channels, 0.0);
	}
	if source.frames() == 0 {
		bail!("no audio in it");
	}
	Ok(source)
}

/// A WAV of 32-bit float frames (ffmpeg's to a pipe: its data chunk's size not known, so read to the end):
/// its rate, channels and samples.
fn wav_samples(wav: &[u8], silence: usize) -> Result<(u32, usize, Vec<f32>)> {
	if wav.len() < 12 || &wav[0..4] != b"RIFF" || &wav[8..12] != b"WAVE" {
		bail!("ffmpeg gave no WAV");
	}
	let mut at = 12;
	let mut format = None;
	while at + 8 <= wav.len() {
		let kind = &wav[at..at + 4];
		let size = u32::from_le_bytes(wav[at + 4..at + 8].try_into()?) as usize;
		if kind == b"fmt " && at + 16 <= wav.len() {
			let channels = u16::from_le_bytes(wav[at + 10..at + 12].try_into()?) as usize;
			let rate = u32::from_le_bytes(wav[at + 12..at + 16].try_into()?);
			format = Some((rate, channels));
		}
		if kind == b"data" {
			let (rate, channels) = format.context("a WAV without its format")?;
			if !(1..=2).contains(&channels) || rate == 0 {
				bail!("{channels} channels at {rate} Hz");
			}
			let data = &wav[at + 8..];
			let data = &data[..data.len() / (4 * channels) * 4 * channels];
			let mut samples = Vec::with_capacity(silence * channels + data.len() / 4);
			samples.resize(silence * channels, 0.0);
			samples.extend(data.chunks_exact(4).map(|bytes| f32::from_le_bytes(bytes.try_into().expect("4 bytes"))));
			return Ok((rate, channels, samples));
		}
		at += 8 + size + (size & 1);
	}
	bail!("a WAV without its data")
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
	pub format: VideoFormat,
	/// A montage of `times`: no stretch of the recording to play
	pub montage: bool,
	pub ffmpeg: Option<PathBuf>,
	pub assets: ror_assets::Assets,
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
	cancel: Arc<AtomicBool>,
}

/// The sound log beside a clip's playback file, if there is one.
pub(crate) fn sidecar(playback_file: Option<&Path>) -> Option<PathBuf> {
	let log = playback_file?.with_file_name("events.json");
	log.is_file().then_some(log)
}

impl Sound {
	/// Reads the log, fetches and decodes the assets and encodes the mix, on a thread of its own.
	pub fn start(request: Request) -> Sound {
		let cancel = Arc::new(AtomicBool::new(false));
		let stop = cancel.clone();
		let thread = std::thread::Builder::new()
			.name("ror-audio".into())
			.spawn(move || {
				crate::video::thread_below_normal();
				let started = std::time::Instant::now();
				let prepared = prepare(&request, &stop);
				(prepared, started.elapsed().as_secs_f64() * 1000.0)
			})
			.ok();
		Sound { thread, cancel }
	}

	/// The tracks put into the clip's file (`video`) and its copies' (`copies`: those written, each with
	/// whether it takes sound), each by a stream copy into a new file put in its place; the report of what
	/// was heard (None: the log has no sound rows), and how long the sound took to make beside the frames
	/// (ms: reading the log, fetching, decoding, mixing and encoding).
	pub fn finish(mut self, ffmpeg: Option<&Path>, video: &Path, copies: &[(PathBuf, bool)]) -> (Option<AudioReport>, f64) {
		let Some(thread) = self.thread.take() else { return (None, 0.0) };
		let (prepared, made_ms) = thread.join().unwrap_or_else(|_| (Prepared::Done { report: AudioReport { warnings: vec!["the sound's thread panicked".into()], ..Default::default() }, tracks: Vec::new() }, 0.0));
		let (mut report, tracks) = match prepared {
			Prepared::Nothing => return (None, made_ms),
			Prepared::Done { report, tracks } => (report, tracks),
		};
		let track = |codec: Codec| tracks.iter().find(|(made, _)| *made == codec).map(|(_, file)| file.as_path());
		if let Some(ffmpeg) = ffmpeg {
			if report.status != AudioStatus::Silent {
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
		(Some(report), made_ms)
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

/// The clip's sound, made on [`Sound`]'s thread: the log read, its voices in the clip found, their assets
/// fetched and decoded, and the mix encoded into a track per codec asked for.
fn prepare(request: &Request, cancel: &AtomicBool) -> Prepared {
	let silent = |voices: usize, warnings: Vec<String>| Prepared::Done { report: AudioReport { status: AudioStatus::Silent, voices, skipped: voices, warnings }, tracks: Vec::new() };
	let log = match read_log(&request.log) {
		Ok(Some(log)) => log,
		Ok(None) => return Prepared::Nothing,
		Err(error) => return silent(0, vec![format!("{error:#}")]),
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
	// each asset fetched (many at once) and decoded (a few at once)
	let mut ids: Vec<&str> = spans.iter().map(|span| span.play.sound_id.as_str()).filter(|id| !id.is_empty()).collect();
	ids.sort_unstable();
	ids.dedup();
	let fetched = request.assets.fetch_many(&ids);
	let next = AtomicUsize::new(0);
	let decoded: Vec<parking_lot::Mutex<Option<Result<Source, String>>>> = ids.iter().map(|_| parking_lot::Mutex::new(None)).collect();
	std::thread::scope(|scope| {
		for _ in 0..DECODES.min(ids.len()) {
			scope.spawn(|| {
				loop {
					let index = next.fetch_add(1, Ordering::Relaxed);
					if index >= ids.len() || cancel.load(Ordering::Relaxed) {
						break;
					}
					let source = match &fetched[index] {
						Ok(asset) => decode(ffmpeg, &asset.bytes).map_err(|error| format!("{}: {error:#}", ids[index])),
						Err(error) => Err(error.to_string()),
					};
					*decoded[index].lock() = Some(source);
				}
			});
		}
	});
	let mut sources: HashMap<&str, Result<Source, String>> = HashMap::new();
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
				let voice = Voice::new(span, source, clip);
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
