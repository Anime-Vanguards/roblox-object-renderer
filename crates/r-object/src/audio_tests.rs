//! audio.rs's tests: the sound log r-engine's tests share with this one (fixtures/sound-log, from its
//! tests/data/sound-log: every kind of row, a loop, a playback and a loop region, a seek, a group and two
//! voices on one path) read as voices; the mix's playheads against r-engine's rules; and, where there is an
//! ffmpeg, the tones decoded to the frames a client plays and the sound track a file comes out with,
//! decoded and laid against what the tones' known samples say it must be.

use super::*;

const FIXTURE: &[u8] = include_bytes!("../../../fixtures/sound-log/events.json");
/// The log's tones (ffmpeg's lavfi sine, 440 Hz at 1/8, Ogg Vorbis): 2 s and 0.5 s at 44.1 kHz, mono
const TWO: &[u8] = include_bytes!("../../../fixtures/sounds/two_44k_mono.ogg");
const HALF: &[u8] = include_bytes!("../../../fixtures/sounds/half_44k_mono.ogg");
const TWO_ID: &str = "rbxassetid://9100000007";
const HALF_ID: &str = "rbxassetid://9100000006";

fn fixture() -> Log {
	let file: LogFile = serde_json::from_slice(FIXTURE).unwrap();
	assert_eq!(file.sound_version.as_ref().and_then(|version| version.as_u64()), Some(2));
	spans(&file.sounds, Version::Two)
}

#[test]
fn the_shared_log_reads_as_each_voice_s_spans() {
	let log = fixture();
	assert!(log.warnings.is_empty(), "{:?}", log.warnings);
	let got: Vec<(u64, f64, f64, f64, f64, f64)> = log.spans.iter().map(|span| (span.voice, span.from, span.to, span.play.position, span.play.gain, span.play.speed)).collect();
	let open = f64::INFINITY;
	assert_eq!(
		got,
		vec![
			// played when it loaded, then a seek
			(1, 0.01667, 0.1, 0.0, 0.25, 1.0),
			// the volume set and a pause at one moment: nothing heard between them
			(1, 0.1, 0.15, 1.5, 0.25, 1.0),
			// resumed where it held, at its new volume, to its natural end
			(1, 0.2, 0.65, 1.55, 0.125, 1.0),
			// the other Sound of that path: its own voice, from its playback region's start
			(2, 0.2, 1.2, 0.1, 0.5, 1.0),
			(2, 1.2, 1.25, 0.32, 0.5, 2.0),
			// the local play: on to its end, with no row closing it
			(3, 1.25, open, 1.5, 0.125, 1.0),
			(4, 1.25, 1.28333, 1.5, 0.125, 1.0),
		]
	);
	for span in &log.spans {
		assert_eq!(span.play.sound_id, if span.voice == 2 { HALF_ID } else { TWO_ID });
		assert_eq!(span.play.looped, span.voice == 2);
	}
	assert_eq!((log.spans[3].play.playback_region, log.spans[3].play.loop_region), (Some((0.1, 0.4)), Some((0.2, 0.33))));
}

/// A source whose every frame holds its own index (plus 1000, over 2^17: exact in f32, under 1): a mix of it
/// at gain 1 tells which frame each frame of the mix played.
fn ramp(frames: usize) -> Source {
	Source::whole_from(44_100, 1, (0..frames).map(|index| (index + 1000) as f32 / 131_072.0).collect())
}

/// The frame of its asset (fractional) each frame of the clip plays of `voice`, by mixing its spans at gain 1
/// from ramps as long as the tones (a mono ramp is heard at Ã¢Ë†Å¡Ã‚Â½ in each ear); None where it is silent.
fn played(log: &Log, voice: u64, clip: &Clip) -> Vec<Option<f64>> {
	let (two, half) = (ramp(88_200), ramp(22_050));
	let spans: Vec<Span> = log.spans.iter().filter(|span| span.voice == voice).map(|span| Span { play: Play { gain: 1.0, ..span.play.clone() }, ..span.clone() }).collect();
	let mut voices: Vec<Voice> = spans.iter().map(|span| Voice::new(span, if span.play.sound_id == HALF_ID { &half } else { &two }, clip)).collect();
	let mut out = Vec::new();
	mix(&mut voices, clip, &AtomicBool::new(false), &mut |block| {
		out.extend(block.chunks(2).map(|frame| (frame[0] != 0.0).then(|| frame[0] as f64 * std::f64::consts::SQRT_2 * 131_072.0 - 1000.0)));
		Ok(())
	})
	.unwrap();
	out
}

/// Where r-engine's playhead has `voice` of the shared log at the recording's moment `time` (seconds of its
/// asset), by its rules written out here: None where it is not heard.
fn r_engine_playhead(voice: u64, time: f64) -> Option<f64> {
	// voice 2's loop: from its playback region's start into the loop region 0.2..0.33, round it
	let looping = |at: f64| if at >= 0.33 { 0.2 + (at - 0.33) % 0.13 } else { at };
	let to_end = |at: f64| (at < 2.0).then_some(at);
	match voice {
		1 if (0.01667..0.1).contains(&time) => to_end(time - 0.01667),
		1 if (0.1..0.15).contains(&time) => to_end(1.5 + (time - 0.1)),
		1 if (0.2..0.65).contains(&time) => to_end(1.55 + (time - 0.2)),
		2 if (0.2..1.2).contains(&time) => Some(looping(0.1 + (time - 0.2))),
		2 if (1.2..1.25).contains(&time) => Some(looping(0.32 + 2.0 * (time - 1.2))),
		3 if time >= 1.25 => to_end(1.5 + (time - 1.25)),
		4 if (1.25..1.28333).contains(&time) => to_end(1.5 + (time - 1.25)),
		_ => None,
	}
}

/// The moments a voice's sound changes (a row, a loop's turn, an end), where a frame of the mix may fall
/// either side by rounding.
const CHANGES: [f64; 12] = [0.01667, 0.1, 0.15, 0.2, 0.43, 0.56, 0.65, 1.2, 1.25, 1.28333, 1.75, 0.3];

#[test]
fn each_voice_plays_where_r_engine_s_playhead_is() {
	let log = fixture();
	// the whole recording; a clip starting half way through voice 2's loop; a quarter-speed one
	for clip in [Clip::new(0.0, 1.0, 108, 60.0), Clip::new(0.5, 1.0, 60, 60.0), Clip::new(0.1, 0.25, 120, 60.0)] {
		for voice in 1..=4 {
			let played = played(&log, voice, &clip);
			assert_eq!(played.len(), clip.frames);
			let mut heard = 0;
			for (frame, got) in played.iter().enumerate() {
				let time = clip.time(frame);
				if CHANGES.iter().any(|&change| (time - change).abs() * RATE as f64 / clip.speed <= 1.5) {
					continue;
				}
				let want = r_engine_playhead(voice, time).map(|seconds| seconds * 44_100.0);
				// (the asset's first and last frames are drawn towards the silence past them)
				if want.is_some_and(|want| !(2.0..(if voice == 2 { 22_048.0 } else { 88_198.0 })).contains(&want)) {
					continue;
				}
				match (want, got) {
					(None, None) => {}
					(Some(want), Some(got)) if (want - got).abs() < 0.02 => heard += 1,
					_ => panic!("voice {voice}, clip from {} at {}x: frame {frame} ({time:.5} s) played {got:?} of its asset, where r-engine's playhead is at frame {want:?}", clip.start, clip.speed),
				}
			}
			let expected = (0..clip.frames).filter(|&frame| r_engine_playhead(voice, clip.time(frame)).is_some()).count();
			assert!(heard + 64 >= expected && (expected == 0) == (heard == 0), "voice {voice}: {heard} of {expected} frames heard");
		}
	}
}

#[test]
fn a_crop_after_a_voice_s_end_hears_nothing_of_it() {
	let log = fixture();
	// voice 3 (local, no closing row) ends with its asset at 1.75
	let clip = Clip::new(1.8, 1.0, 30, 60.0);
	for voice in 1..=4 {
		assert!(played(&log, voice, &clip).iter().all(Option::is_none), "voice {voice}");
	}
	let (two, half) = (ramp(88_200), ramp(22_050));
	let heard: Vec<u64> = log.spans.iter().map(|span| Voice::new(span, if span.play.sound_id == HALF_ID { &half } else { &two }, &clip)).filter(|voice| voice.from < voice.to).map(|voice| voice.span.voice).collect();
	assert!(heard.is_empty(), "{heard:?}");
}

#[test]
fn a_version_1_log_plays_and_stops_by_path() {
	let rows: Vec<Row> = serde_json::from_value(serde_json::json!([
		{"time": 0.0, "frame": 0, "event": "play", "local": false, "sound": "Workspace.Hit", "soundId": "rbxassetid://1", "volume": 0.5, "playbackSpeed": 1.0},
		{"time": 0.25, "frame": 15, "event": "play", "local": true, "sound": "Workspace.Hit", "soundId": "rbxassetid://1", "volume": 1.0, "playbackSpeed": 1.0},
		{"time": 0.5, "frame": 30, "event": "play", "local": false, "sound": "Workspace.Hit", "soundId": "rbxassetid://1", "volume": 0.25, "playbackSpeed": 2.0},
		{"time": 0.75, "frame": 45, "event": "stop", "local": false, "sound": "Workspace.Hit", "soundId": "rbxassetid://1", "volume": 0.25, "playbackSpeed": 2.0},
		{"time": 0.8, "frame": 48, "event": "stop", "local": false, "sound": "Workspace.Other", "soundId": "rbxassetid://2", "volume": 0.5, "playbackSpeed": 1.0}
	]))
	.unwrap();
	let log = spans(&rows, Version::One);
	let got: Vec<(f64, f64, f64, f64, f64)> = log.spans.iter().map(|span| (span.from, span.to, span.play.position, span.play.gain, span.play.speed)).collect();
	// a play again of a path that plays starts it over; the local play is on its own
	assert_eq!(got, vec![(0.0, 0.5, 0.0, 0.5, 1.0), (0.25, f64::INFINITY, 0.0, 1.0, 1.0), (0.5, 0.75, 0.0, 0.25, 2.0)]);
	assert_eq!(log.spans.iter().map(|span| span.voice).collect::<std::collections::HashSet<_>>().len(), 3);
	assert!(log.warnings.len() == 1 && log.warnings[0].contains("version 1"), "{:?}", log.warnings);
}

#[test]
fn rows_this_does_not_know_are_skipped_and_said_and_an_unknown_version_refused() {
	let rows: Vec<Row> = serde_json::from_value(serde_json::json!([
		{"time": 0.0, "event": "play", "voice": 1, "soundId": "rbxassetid://1", "timePosition": 0.0, "spatial": {"emitter": null}},
		{"time": 0.1, "event": "duck", "voice": 1, "soundId": "rbxassetid://1"},
		{"time": 0.2, "event": "play", "soundId": "rbxassetid://1"}
	]))
	.unwrap();
	let log = spans(&rows, Version::Two);
	assert_eq!(log.spans.len(), 1);
	assert!(log.warnings.iter().any(|warning| warning.contains("\"duck\"")), "{:?}", log.warnings);
	assert!(log.warnings.iter().any(|warning| warning.contains("without a voice")), "{:?}", log.warnings);
	let dir = scratch("version");
	let file = dir.join("events.json");
	std::fs::write(&file, r#"{"output": [], "soundVersion": 3, "sounds": [{"time": 0, "event": "play"}]}"#).unwrap();
	let error = read_log(&file).unwrap_err().to_string();
	assert!(error.contains("version 3"), "{error}");
	std::fs::write(&file, r#"{"output": [{"text": "hi"}], "soundVersion": 2, "sounds": []}"#).unwrap();
	assert!(read_log(&file).unwrap().is_none(), "no rows: nothing to say");
	let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_clip_s_mix_lasts_as_long_as_its_video() {
	assert_eq!(Clip::new(0.0, 1.0, 45, 30.0).frames, 72_000);
	assert_eq!(Clip::new(0.0, 0.25, 240, 60.0).frames, 192_000);
	assert_eq!(Clip::new(0.0, 1.0, 100, 29.97).frames, 160_160);
	let clip = Clip::new(0.5, 0.5, 60, 60.0);
	assert_eq!((clip.frame_at(0.5), clip.frame_at(0.5 + 0.5 / 60.0), clip.frame_at(0.0), clip.frame_at(f64::INFINITY)), (0, 800, 0, clip.frames));
}

// ---- with ffmpeg

fn scratch(name: &str) -> PathBuf {
	static NEXT: AtomicUsize = AtomicUsize::new(0);
	let dir = std::env::temp_dir().join(format!("r-object-audio-{name}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
	std::fs::create_dir_all(&dir).unwrap();
	dir
}

/// An offline asset resolver whose cache holds `assets` (as a download leaves them).
pub(crate) fn cached(state: &Path, assets: &[(&str, &[u8])]) -> r_object_assets::Assets {
	for (uri, bytes) in assets {
		let mut hash = 0x6c62272e07bb014262b821756295c58du128;
		for byte in uri.as_bytes() {
			hash ^= *byte as u128;
			hash = hash.wrapping_mul(0x0000000001000000000000000000013b);
		}
		let hex = format!("{hash:032x}");
		let dir = state.join("assets").join(&hex[..2]);
		std::fs::create_dir_all(&dir).unwrap();
		std::fs::write(dir.join(format!("{hex}.bin")), bytes).unwrap();
		let meta = serde_json::json!({"uri": uri, "fetched_at": 1, "source_host": "test", "size": bytes.len(), "kind": "ogg"});
		std::fs::write(dir.join(format!("{hex}.json")), meta.to_string()).unwrap();
	}
	r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, studio_content: Some(state.join("no-studio")), ..r_object_assets::AssetConfig::new(state) })
}

fn run_ffmpeg(ffmpeg: &Path, arguments: &[&str]) -> Vec<u8> {
	let mut command = Command::new(ffmpeg);
	r_object_assets::hide_api_key(&mut command);
	let output = command.args(["-hide_banner", "-loglevel", "error", "-y"]).args(arguments).stdin(Stdio::null()).output().unwrap();
	assert!(output.status.success(), "ffmpeg {arguments:?}: {}", String::from_utf8_lossy(&output.stderr));
	output.stdout
}

/// A video of `seconds` with no sound, as a clip's encoder leaves it (H.264 in MP4, VP9 in WebM).
fn video_file(ffmpeg: &Path, dir: &Path, extension: &str, seconds: f64) -> PathBuf {
	let file = dir.join(format!("video.{extension}"));
	let listed = crate::video::ffmpeg_encoders(ffmpeg).unwrap();
	let has = |name: &str| listed.lines().any(|line| line.split_whitespace().nth(1) == Some(name));
	let codec = match extension {
		"webm" if has("libvpx-vp9") => "libvpx-vp9",
		"webm" => "libvpx",
		_ if has("libx264") => "libx264",
		_ => "mpeg4",
	};
	let length = seconds.to_string();
	run_ffmpeg(ffmpeg, &["-f", "lavfi", "-i", "testsrc2=s=64x48:r=30", "-t", &length, "-c:v", codec, "-pix_fmt", "yuv420p", file.to_str().unwrap()]);
	file
}

/// A file's sound track decoded: 48 kHz stereo, its left channel.
fn heard_in(ffmpeg: &Path, file: &Path) -> Vec<f32> {
	let raw = run_ffmpeg(ffmpeg, &["-i", file.to_str().unwrap(), "-map", "0:a:0", "-ac", "2", "-ar", "48000", "-c:a", "pcm_f32le", "-f", "f32le", "-"]);
	raw.chunks_exact(8).map(|frame| f32::from_le_bytes(frame[0..4].try_into().unwrap())).collect()
}

/// The hash of a file's video packets (ffmpeg's streamhash of a stream copy).
fn video_hash(ffmpeg: &Path, file: &Path) -> String {
	String::from_utf8(run_ffmpeg(ffmpeg, &["-i", file.to_str().unwrap(), "-map", "0:v:0", "-c", "copy", "-f", "streamhash", "-hash", "sha256", "-"])).unwrap()
}

/// What the shared log's sound must be in each ear at the recording's moment `time`, from the tones' own
/// samples (`sin(2Ãâ‚¬ 440 n / rate) / 8` at frame `n`, mono: Ã¢Ë†Å¡Ã‚Â½ in each ear) and each voice's gain where r-engine's
/// playhead has it.
fn tone_at(time: f64) -> f64 {
	let gain = |voice: u64| match voice {
		1 if time < 0.15 => 0.25,
		2 => 0.5,
		_ => 0.125,
	};
	(1..=4).filter_map(|voice| r_engine_playhead(voice, time).map(|at| gain(voice) * std::f64::consts::FRAC_1_SQRT_2 * 0.125 * (std::f64::consts::TAU * 440.0 * at).sin())).sum()
}

fn rms(samples: impl Iterator<Item = f64>) -> f64 {
	let (sum, count) = samples.fold((0.0, 0usize), |(sum, count), sample| (sum + sample * sample, count + 1));
	(sum / count.max(1) as f64).sqrt()
}

fn request(log: PathBuf, assets: r_object_assets::Assets, ffmpeg: &Path, out: &Path, clip: Clip, codec: Codec) -> Request {
	Request { log, parsed: None, format: if codec == Codec::Aac { VideoFormat::Mp4 } else { VideoFormat::Webm }, montage: false, ffmpeg: Some(ffmpeg.to_path_buf()), assets, cache: None, out: out.to_path_buf(), clip, codecs: vec![codec] }
}

#[test]
fn the_tones_decode_to_the_frames_a_client_plays() {
	let Some(ffmpeg) = crate::video::find_ffmpeg() else {
		eprintln!("skipped: no ffmpeg");
		return;
	};
	// r-engine's sound_length.rs reads these lengths (a 0.747 client's TimeLength Ãƒâ€” rate); ffmpeg's own trims
	// give the single-page half-second tone 21,922
	for (bytes, frames) in [(TWO, 88_200), (HALF, 22_050)] {
		let source = decode(&ffmpeg, bytes).unwrap();
		assert_eq!((source.rate, source.channels, source.frames()), (44_100, 1, frames));
		// its first frame the tone's first: sin(2Ãâ‚¬ 440 n / 44100) / 8
		let error = rms((0..4_000).map(|frame| source.samples[frame] as f64 - 0.125 * (std::f64::consts::TAU * 440.0 * frame as f64 / 44_100.0).sin()));
		assert!(error < 0.004, "{error}");
	}
}

/// Own MP3 tones (r-engine's tests/data/sounds: ffmpeg 7.1's libmp3lame, 440 Hz) decode to the frames a 0.747
/// client plays of them (r-engine's sound_length.rs), every frame from the first: an Info or VBRI first frame as
/// silence, a Xing one not at all, no gapless trims.
#[test]
fn an_mp3_decodes_to_every_frame_a_client_plays() {
	let Some(ffmpeg) = crate::video::find_ffmpeg() else {
		eprintln!("skipped: no ffmpeg");
		return;
	};
	for (name, bytes, rate, channels, frames, silent) in [
		// (12 frames after an Info frame: 13 x 1,152, where ffmpeg's own trims give the 12,345 encoded)
		("lame_cbr_44k_stereo", &include_bytes!("../../../fixtures/sounds/lame_cbr_44k_stereo.mp3")[..], 44_100, 2, 14_976, 1_152),
		("vbri_44k_stereo", &include_bytes!("../../../fixtures/sounds/vbri_44k_stereo.mp3")[..], 44_100, 2, 14_976, 1_152),
		("lame_vbr_44k_mono", &include_bytes!("../../../fixtures/sounds/lame_vbr_44k_mono.mp3")[..], 44_100, 1, 51_840, 0),
		("noxing_cbr_22k_mono", &include_bytes!("../../../fixtures/sounds/noxing_cbr_22k_mono.mp3")[..], 22_050, 1, 9_216, 0),
	] {
		let source = decode(&ffmpeg, bytes).unwrap();
		assert_eq!((source.rate, source.channels, source.frames()), (rate, channels, frames), "{name}");
		assert!(source.samples[..silent * channels].iter().all(|&sample| sample == 0.0), "{name}");
	}
	// a tone after 1 s of silence starts where a client's PlaybackLoudness heard it (1.05136 s and 1.02501 s): 1,105
	// frames late (LAME's delay and the decoder's lag), 2,257 behind an Info frame
	for (name, bytes, late) in [
		("onset_info_44k_mono", &include_bytes!("../../../fixtures/sounds/onset_info_44k_mono.mp3")[..], 2_257),
		("onset_xing_44k_mono", &include_bytes!("../../../fixtures/sounds/onset_xing_44k_mono.mp3")[..], 1_105),
	] {
		let source = decode(&ffmpeg, bytes).unwrap();
		let first = source.samples.iter().position(|sample| sample.abs() > 0.05).unwrap();
		assert!((44_100 + late..44_100 + late + 8).contains(&first), "{name}: the tone starts at {first}");
	}
}

/// The shared log's sound through the whole path (assets from the cache, decoded, mixed, encoded, put
/// into a video file), decoded from the file: no lag against the tones' known samples, each change where
/// r-engine's playhead has it, each voice at its gain, silence after the last.
#[test]
fn a_file_s_sound_track_lies_on_the_tones_known_samples() {
	let Some(ffmpeg) = crate::video::find_ffmpeg() else {
		eprintln!("skipped: no ffmpeg");
		return;
	};
	for codec in [Codec::Aac, Codec::Opus] {
		let dir = scratch("track");
		let log = dir.join("events.json");
		std::fs::write(&log, FIXTURE).unwrap();
		let assets = cached(&dir.join("state"), &[(TWO_ID, TWO), (HALF_ID, HALF)]);
		let video = video_file(&ffmpeg, &dir, if codec == Codec::Aac { "mp4" } else { "webm" }, 1.8);
		let before = video_hash(&ffmpeg, &video);
		let clip = Clip::new(0.0, 1.0, 54, 30.0);
		let report = Sound::start(request(log, assets, &ffmpeg, &dir, clip, codec)).finish(Some(&ffmpeg), &video, &[]).0.unwrap();
		assert_eq!(report, AudioReport { status: AudioStatus::Mixed, voices: 4, skipped: 0, warnings: Vec::new() }, "{codec:?}");
		assert_eq!(tracks_in(&video, muxer(&video).unwrap()).unwrap(), (1, 1));
		assert_eq!(video_hash(&ffmpeg, &video), before, "{codec:?}: the video's packets as they were");
		let heard = heard_in(&ffmpeg, &video);
		assert!(heard.len() >= clip.frames, "{} frames of {}", heard.len(), clip.frames);
		let want: Vec<f64> = (0..clip.frames).map(|frame| tone_at(clip.time(frame))).collect();
		// no lag: the decoded track lies on the tones best where it starts on their frames
		let fit = |lag: isize| (0..clip.frames).filter_map(|frame| heard.get((frame as isize + lag) as usize).map(|&got| got as f64 * want[frame])).sum::<f64>();
		let best = (-1_000..=1_000).max_by(|&a, &b| fit(a).total_cmp(&fit(b))).unwrap();
		assert_eq!(best, 0, "{codec:?}: the track lags the tones by {best} frames");
		// each change: the sound either side of it as the tones say, which a change a few frames early or
		// late is not (a loop's turn jumps the tone by a fifth of a cycle)
		for change in CHANGES {
			let at = (change * RATE as f64) as usize;
			let window = at.saturating_sub(480)..(at + 480).min(clip.frames);
			let error = rms(window.clone().map(|frame| heard[frame] as f64 - want[frame]));
			let level = rms(window.map(|frame| want[frame]));
			assert!(error <= 0.2 * level + 0.0015, "{codec:?}: at {change} s the track is {error:.5} off a sound of {level:.5}");
		}
		// each stretch at its gain
		for (from, to) in [(0.03, 0.09), (0.11, 0.14), (0.21, 0.6), (0.7, 1.15), (1.29, 1.7)] {
			let frames = (from * 48_000.0) as usize..(to * 48_000.0) as usize;
			let (got, want) = (rms(frames.clone().map(|frame| heard[frame] as f64)), rms(frames.map(|frame| want[frame])));
			assert!((got / want - 1.0).abs() < 0.05, "{codec:?}: {from}..{to} s at {got:.5} where the tones give {want:.5}");
		}
		assert!(rms(((1.76 * 48_000.0) as usize..clip.frames).map(|frame| heard[frame] as f64)) < 0.001, "{codec:?}: silence after the last voice's end");
		let leftovers: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().filter(|entry| entry.file_name().to_string_lossy().contains(".tmp")).collect();
		assert!(leftovers.is_empty(), "no temporary file left: {leftovers:?}");
		let _ = std::fs::remove_dir_all(&dir);
	}
}

#[test]
fn a_missing_asset_leaves_its_voice_out_and_says_so() {
	let Some(ffmpeg) = crate::video::find_ffmpeg() else {
		eprintln!("skipped: no ffmpeg");
		return;
	};
	let dir = scratch("partial");
	let log = dir.join("events.json");
	std::fs::write(&log, FIXTURE).unwrap();
	// the half-second tone not cached, and offline
	let assets = cached(&dir.join("state"), &[(TWO_ID, TWO)]);
	let video = video_file(&ffmpeg, &dir, "mp4", 1.0);
	let report = Sound::start(request(log.clone(), assets.clone(), &ffmpeg, &dir, Clip::new(0.0, 1.0, 30, 30.0), Codec::Aac)).finish(Some(&ffmpeg), &video, &[]).0.unwrap();
	assert_eq!((report.status, report.voices, report.skipped), (AudioStatus::Partial, 2, 1));
	assert!(report.warnings.iter().any(|warning| warning.contains(HALF_ID) && warning.contains("offline")), "{:?}", report.warnings);
	assert_eq!(tracks_in(&video, "mp4").unwrap(), (1, 1));
	// voice 1 alone: from its onset, at its gain
	let heard = heard_in(&ffmpeg, &video);
	let level = rms((1_440..4_320).map(|frame| heard[frame] as f64));
	assert!((level / (0.25 * 0.125 / 2.0) - 1.0).abs() < 0.05, "{level}");
	// every asset missing: nothing mixed, the video as it was
	let video = video_file(&ffmpeg, &dir, "mp4", 1.0);
	let before = std::fs::read(&video).unwrap();
	let none = cached(&dir.join("empty"), &[]);
	let report = Sound::start(request(log, none, &ffmpeg, &dir, Clip::new(0.0, 1.0, 30, 30.0), Codec::Aac)).finish(Some(&ffmpeg), &video, &[]).0.unwrap();
	assert_eq!((report.status, report.voices, report.skipped), (AudioStatus::Silent, 2, 2));
	assert_eq!(report.warnings.len(), 2, "{:?}", report.warnings);
	assert_eq!(std::fs::read(&video).unwrap(), before);
	let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_clip_with_nothing_to_hear_keeps_its_video_and_says_why() {
	let Some(ffmpeg) = crate::video::find_ffmpeg() else {
		eprintln!("skipped: no ffmpeg");
		return;
	};
	let dir = scratch("silent");
	let log = dir.join("events.json");
	std::fs::write(&log, FIXTURE).unwrap();
	let assets = cached(&dir.join("state"), &[(TWO_ID, TWO), (HALF_ID, HALF)]);
	let video = video_file(&ffmpeg, &dir, "mp4", 0.5);
	let before = std::fs::read(&video).unwrap();
	let finish = |request: Request| Sound::start(request).finish(Some(&ffmpeg), &video, &[]).0.unwrap();
	// after every voice's end (the local voice ends with its asset at 1.75 s)
	let report = finish(request(log.clone(), assets.clone(), &ffmpeg, &dir, Clip::new(1.8, 1.0, 15, 30.0), Codec::Aac));
	assert_eq!(report, AudioReport { status: AudioStatus::Silent, voices: 0, skipped: 0, warnings: Vec::new() });
	// a montage of moments
	let report = finish(Request { montage: true, ..request(log.clone(), assets.clone(), &ffmpeg, &dir, Clip::new(0.0, 1.0, 15, 30.0), Codec::Aac) });
	assert!(report.status == AudioStatus::Silent && report.warnings.iter().any(|warning| warning.contains("--times")), "{report:?}");
	// a GIF
	let report = finish(Request { format: VideoFormat::Gif, codecs: Vec::new(), ..request(log.clone(), assets.clone(), &ffmpeg, &dir, Clip::new(0.0, 1.0, 15, 30.0), Codec::Aac) });
	assert!(report.status == AudioStatus::Silent && report.voices == 2 && report.skipped == 2 && report.warnings.iter().any(|warning| warning.contains("gif holds no sound")), "{report:?}");
	// no ffmpeg (an MP4 x264 encodes in the process)
	let report = Sound::start(Request { ffmpeg: None, ..request(log.clone(), assets, &ffmpeg, &dir, Clip::new(0.0, 1.0, 15, 30.0), Codec::Aac) }).finish(None, &video, &[]).0.unwrap();
	assert!(report.status == AudioStatus::Silent && report.voices == 2 && report.warnings.iter().any(|warning| warning.contains("no ffmpeg")), "{report:?}");
	assert_eq!(std::fs::read(&video).unwrap(), before);
	// a log with no rows: nothing said of sound
	std::fs::write(&log, r#"{"output": [], "soundVersion": 2, "sounds": []}"#).unwrap();
	assert_eq!(Sound::start(request(log, cached(&dir.join("state"), &[]), &ffmpeg, &dir, Clip::new(0.0, 1.0, 15, 30.0), Codec::Aac)).finish(Some(&ffmpeg), &video, &[]).0, None);
	let _ = std::fs::remove_dir_all(&dir);
}

/// A clip of a recording with sounds (`r-object video take/scene.rbxm --playback take/playback.json`) carries
/// them, as does a copy that does not say `-an`; its video packets are those of the clip without the log.
#[test]
fn a_clip_of_a_recording_with_sounds_carries_them() {
	use crate::scene::build::{ModelBuilder, PartSpec};
	use crate::video::{VideoCopy, VideoJob};
	let Some(ffmpeg) = crate::video::find_ffmpeg() else {
		eprintln!("skipped: no ffmpeg");
		return;
	};
	let dir = scratch("clip");
	let assets = cached(&dir.join("state"), &[(TWO_ID, TWO), (HALF_ID, HALF)]);
	let renderer = crate::render::Renderer::new(crate::render::test_gpu(), assets).expect("a renderer");
	let take = dir.join("take");
	std::fs::create_dir_all(&take).unwrap();
	let mut model = ModelBuilder::new("Scene");
	model.part(&PartSpec::default());
	std::fs::write(take.join("scene.rbxm"), model.to_rbxm().unwrap()).unwrap();
	std::fs::write(take.join("playback.json"), r#"{"actions": []}"#).unwrap();
	std::fs::write(take.join("events.json"), FIXTURE).unwrap();
	let job = |out: &str, copies: Vec<VideoCopy>| VideoJob {
		input: take.join("scene.rbxm").display().to_string(),
		select: None,
		out: Some(dir.join(out)),
		view: crate::render::ViewRequest { width: 96, height: 64, ..Default::default() },
		name: "video".into(),
		playback: None,
		playback_file: Some(take.join("playback.json")),
		playback_overlay: None,
		start: 0.0,
		duration: 1.0,
		fps: 30.0,
		speed: 1.0,
		times: None,
		orbit: 0.0,
		format: VideoFormat::Mp4,
		sheet: 0,
		materials_from: None,
		lighting_from: None,
		map: None,
		frame: None,
		focus: None,
		ffmpeg: Some(ffmpeg.clone()),
		camera_track: None,
		keep_default_camera: false,
		sheet_first: false,
		copies,
		relative_to: None,
		nvenc: None,
	};
	let (small, quiet) = (dir.join("copies").join("small.mp4"), dir.join("copies").join("quiet.mp4"));
	let copy = |file: &Path, extra: &[&str]| VideoCopy { file: file.to_path_buf(), args: ["-vf", "scale=48:32", "-c:v", "mpeg4", "-q:v", "5"].iter().chain(extra).map(|arg| arg.to_string()).collect() };
	let result = crate::video::run(&renderer, &crate::job::SceneCache::default(), &job("clip", vec![copy(&small, &[]), copy(&quiet, &["-an"])]), None).unwrap();
	// voices 1 and 2 are heard in its second
	assert_eq!(result.audio, Some(AudioReport { status: AudioStatus::Mixed, voices: 2, skipped: 0, warnings: Vec::new() }));
	let summary: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("clip").join("summary.json")).unwrap()).unwrap();
	assert_eq!(summary["audio"], serde_json::json!({"status": "mixed", "voices": 2, "skipped": 0, "warnings": []}));
	assert_eq!(tracks_in(&result.video, "mp4").unwrap(), (1, 1));
	assert!(result.copies.iter().all(|copy| copy.written), "{:?}", result.copies);
	assert_eq!((tracks_in(&small, "mp4").unwrap(), tracks_in(&quiet, "mp4").unwrap()), ((1, 1), (1, 0)));
	let heard = heard_in(&ffmpeg, &result.video);
	let level = rms((1_440..4_320).map(|frame| heard[frame] as f64));
	assert!((level / (0.25 * 0.125 / 2.0) - 1.0).abs() < 0.05, "voice 1 at its gain (Ã¢Ë†Å¡Ã‚Â½ of it in each ear, mono): {level}");
	// without the log: nothing said of sound, and the same video
	std::fs::rename(take.join("events.json"), take.join("events.off")).unwrap();
	let plain = crate::video::run(&renderer, &crate::job::SceneCache::default(), &job("plain", Vec::new()), None).unwrap();
	assert_eq!(plain.audio, None);
	let summary: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("plain").join("summary.json")).unwrap()).unwrap();
	assert!(summary.get("audio").is_none());
	assert_eq!(tracks_in(&plain.video, "mp4").unwrap(), (1, 0));
	assert_eq!(video_hash(&ffmpeg, &plain.video), video_hash(&ffmpeg, &result.video), "the clip's video packets with sound and without");
	drop(renderer);
	let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn empty_sounds_tail_check_matches_only_top_level_empty_arrays() {
	assert!(tail_bytes_have_no_sounds(br#"{"output": [], "soundVersion": 2, "sounds": []}"#));
	assert!(tail_bytes_have_no_sounds(b"{\n  \"output\": [],\n  \"soundVersion\": 2,\n  \"sounds\": [  ]\n}\n"));
	assert!(tail_bytes_have_no_sounds(br#"{"sounds":[]}"#));
	assert!(!tail_bytes_have_no_sounds(br#"{"output": {"sounds": []}}"#));
	assert!(!tail_bytes_have_no_sounds(br#"{"output": [{"sounds": []}]}"#));
	assert!(!tail_bytes_have_no_sounds(br#"{"output": ["\"sounds\": []}"]}"#));
	assert!(!tail_bytes_have_no_sounds(br#"{"output": [], "sounds": [{"time": 0, "event": "play"}]}"#));
	assert!(!tail_bytes_have_no_sounds(br#"{"output": []}"#));

	let dir = scratch("tail");
	let playback = dir.join("playback.json");
	let events = dir.join("events.json");
	std::fs::write(&playback, "{}").unwrap();
	let mut big = String::from(r#"{"output": ["#);
	for i in 0..2000 {
		if i > 0 {
			big.push(',');
		}
		big.push_str(r#"{"text": "a long log line from r-engine"}"#);
	}
	big.push_str(r#"], "soundVersion": 2, "sounds": []}"#);
	std::fs::write(&events, &big).unwrap();
	assert!(tail_has_no_sounds(&events));
	assert!(sidecar(Some(&playback)).is_none(), "empty sounds skips sidecar");
	assert!(inspect_sidecar(Some(&playback)).is_none());
	assert!(read_log(&events).unwrap().is_none());
	let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn specialized_voice_mix_is_bit_identical_to_reference_catmull_rom() {
	fn ref_at(samples: &[f32], channels: usize, position: f64) -> (f32, f32) {
		let whole = position.floor();
		let t = (position - whole) as f32;
		let index = whole as i64;
		let frames = (samples.len() / channels) as i64;
		let frame = |at: i64| -> (f32, f32) {
			if at < 0 || at >= frames {
				return (0.0, 0.0);
			}
			let at = at as usize * channels;
			if channels == 1 { (samples[at], samples[at]) } else { (samples[at], samples[at + 1]) }
		};
		let (a, b, c, d) = (frame(index - 1), frame(index), frame(index + 1), frame(index + 2));
		let spline = |p0: f32, p1: f32, p2: f32, p3: f32| p1 + 0.5 * t * (p2 - p0 + t * (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3 + t * (3.0 * (p1 - p2) + p3 - p0)));
		(spline(a.0, b.0, c.0, d.0), spline(a.1, b.1, c.1, d.1))
	}

	for channels in [1usize, 2] {
		for rate in [44_100u32, 48_000] {
			let frames = 24_000usize;
			let samples: Vec<f32> = (0..frames * channels).map(|i| ((i as f64 * 0.137).sin() * 0.7) as f32).collect();
			let whole = Source::whole_from(rate, channels, samples.clone());
			// Also a partial-window source covering frames 10_000..23_000 (the unlooped span plays 0.25..0.45 s = 11_025..21_600)
			let partial = Source {
				rate,
				channels,
				total_frames: frames,
				offset: 10_000,
				whole: false,
				exact_total: true,
				samples: samples[10_000 * channels..23_000 * channels].to_vec(),
			};
			let clip = Clip::new(0.15, 1.0, 12, 60.0);
			for looped in [false, true] {
				let span = Span {
					voice: 1,
					from: 0.0,
					to: 1.0,
					play: Play {
						ears: false,
						sound_id: "id".into(),
						gain: 0.37,
						speed: if looped { 1.25 } else { 1.0 },
						position: if looped { 0.0 } else { 0.1 },
						looped,
						playback_region: None,
						loop_region: looped.then_some((0.02, 0.12)),
						spatial: None,
					},
				};
				let mut got_whole = vec![0.0f32; clip.frames * 2];
				let mut want = vec![0.0f32; clip.frames * 2];
				let voice = Voice::new(&span, &whole, &clip);
				voice.mix(&mut got_whole, 0, &clip);
				let gain = if channels == 1 { span.play.gain as f32 * std::f32::consts::FRAC_1_SQRT_2 } else { span.play.gain as f32 };
				for frame in voice.from..voice.to {
					let mut at = voice.position + (clip.time(frame) - span.from) * span.play.speed;
					if looped {
						if at >= voice.loop_end {
							at = voice.loop_start + (at - voice.loop_end) % (voice.loop_end - voice.loop_start);
						}
					} else if at >= voice.end {
						break;
					}
					let (l, r) = ref_at(&samples, channels, at * rate as f64);
					want[frame * 2] += l * gain;
					want[frame * 2 + 1] += r * gain;
				}
				assert!(got_whole.iter().zip(&want).all(|(a, b)| a.to_bits() == b.to_bits()), "ch={channels} rate={rate} looped={looped}");
				if !looped {
					let mut got_partial = vec![0.0f32; clip.frames * 2];
					Voice::new(&span, &partial, &clip).mix(&mut got_partial, 0, &clip);
					assert!(got_partial.iter().zip(&want).all(|(a, b)| a.to_bits() == b.to_bits()), "partial ch={channels} rate={rate}");
				}
			}
		}
	}
}

#[test]
fn partial_window_decode_is_bit_identical_to_whole_decode() {
	let Some(ffmpeg) = crate::video::find_ffmpeg() else {
		eprintln!("skipped: no ffmpeg");
		return;
	};
	let onset_info = &include_bytes!("../../../fixtures/sounds/onset_info_44k_mono.mp3")[..];
	let stereo_mp3 = &include_bytes!("../../../fixtures/sounds/lame_cbr_44k_stereo.mp3")[..];
	for (name, bytes, windows) in [
		("two_44k_mono.ogg", TWO, vec![(0, 8_000), (20_000, 32_000), (80_000, 88_200)]),
		("onset_info_44k_mono.mp3", onset_info, vec![(0, 500), (0, 2_500), (500, 2_500), (44_000, 50_000), (85_000, 91_008)]),
		("lame_cbr_44k_stereo.mp3", stereo_mp3, vec![(0, 4_000), (500, 4_000), (10_000, 14_976)]),
	] {
		let full = decode(&ffmpeg, bytes).unwrap();
		for (start, end) in windows {
			let part = decode_window(&ffmpeg, bytes, Some((start, end))).unwrap();
			assert_eq!((part.rate, part.channels, part.offset), (full.rate, full.channels, start), "{name} [{start}..{end})");
			let want = &full.samples[start * full.channels..end * full.channels];
			assert_eq!(part.samples.len(), want.len(), "{name} [{start}..{end}) len");
			assert!(part.samples.iter().zip(want).all(|(a, b)| a.to_bits() == b.to_bits()), "{name} [{start}..{end}) bit-identical");
		}
	}
}

#[test]
fn source_cache_reuses_decodes_bounds_memory_and_releases_on_relief() {
	let Some(ffmpeg) = crate::video::find_ffmpeg() else {
		eprintln!("skipped: no ffmpeg");
		return;
	};
	// Budget fits TWO (~352 KB) + HALF (~88 KB) = ~440 KB? Set budget to 400 KB so adding HALF evicts TWO.
	let cache = SourceCache::with_budget(400_000);
	let a1 = cache.get_or_decode(&ffmpeg, TWO, None).unwrap();
	let a2 = cache.get_or_decode(&ffmpeg, TWO, Some((1000, 5000))).unwrap();
	assert!(Arc::ptr_eq(&a1, &a2), "whole cached entry serves any sub-window without re-decoding");
	assert_eq!(cache.len(), 1);
	drop((a1, a2));
	// Adding HALF pushes total past 400 KB: TWO (LRU idle) is evicted.
	let b = cache.get_or_decode(&ffmpeg, HALF, None).unwrap();
	assert!(cache.bytes() <= 400_000, "cache stays within budget: {}", cache.bytes());
	assert_eq!(cache.len(), 1);
	drop(b);
	let freed = cache.release_all();
	assert!(freed > 0 && cache.len() == 0 && cache.bytes() == 0);
}

#[test]
fn memory_admission_estimate_counts_heard_assets() {
	let log = fixture();
	let clip = Clip::new(0.0, 1.0, 54, 30.0);
	// Two distinct assets heard in the clip: at least 2 * WHOLE_DECODE_BYTES (8 MB)
	let est = estimate_bytes(&log, &clip, VideoFormat::Mp4, false);
	assert!(est >= 2 * WHOLE_DECODE_BYTES, "{est}");
	assert_eq!(estimate_bytes(&log, &clip, VideoFormat::Mp4, true), 0, "montage needs no audio");
	assert_eq!(estimate_bytes(&log, &clip, VideoFormat::Gif, false), 0, "gif needs no audio");
	let empty_log = Log::default();
	assert_eq!(estimate_bytes(&empty_log, &clip, VideoFormat::Mp4, false), 0);
}

const SPATIAL: &[u8] = include_bytes!("../../../fixtures/sound-log/spatial/events.json");

fn spatial_fixture() -> Log {
	let file: LogFile = serde_json::from_slice(SPATIAL).unwrap();
	let mut log = spans(&file.sounds, Version::Two);
	place(&file.sounds, &file.listener, &mut log);
	log
}

fn hearer(position: [f64; 3], right: [f64; 3]) -> Listener {
	Listener { time: 0.0, position, right }
}

/// The client's curves (measured on a 0.747 client, r-engine's notes/engine.md "Sounds"): each mode on the scaled distance, the
/// cut at max (past it, or where the scaled distance reaches it), RolloffScale 0 taken as 0.001, the constant-power pan
#[test]
fn a_spatial_voice_rolls_off_and_pans_as_a_client_hears_it() {
	let at = |mode, min, max, scale, distance| Spatial { position: [0.0; 3], mode, min, max, scale, doppler: None }.attenuation(distance);
	let near = |got: f64, wanted: f64| assert!((got - wanted).abs() < 1e-12, "{got} not {wanted}");
	near(at(RollOff::Inverse, 10.0, 100.0, 1.0, 5.0), 1.0);
	near(at(RollOff::Inverse, 10.0, 100.0, 1.0, 20.0), 0.5);
	near(at(RollOff::Inverse, 10.0, 100.0, 1.0, 99.9), 10.0 / 99.9);
	near(at(RollOff::Inverse, 10.0, 100.0, 1.0, 100.0), 0.0);
	near(at(RollOff::Inverse, 10.0, 100.0, 0.5, 100.0), 10.0 / 55.0);
	near(at(RollOff::Inverse, 10.0, 100.0, 0.5, 100.1), 0.0);
	near(at(RollOff::Inverse, 10.0, 100.0, 2.0, 54.9), 10.0 / 99.8);
	near(at(RollOff::Inverse, 10.0, 100.0, 2.0, 55.0), 0.0);
	near(at(RollOff::Inverse, 10.0, 100.0, 0.0, 100.0), 10.0 / 10.09);
	near(at(RollOff::Linear, 10.0, 100.0, 1.0, 50.0), 50.0 / 90.0);
	near(at(RollOff::Linear, 4.0, 30.0, 1.0, 20.0), 10.0 / 26.0);
	near(at(RollOff::LinearSquare, 10.0, 100.0, 1.0, 50.0), (50.0f64 / 90.0).powi(2));
	near(at(RollOff::InverseTapered, 10.0, 100.0, 1.0, 60.0), 10.0 / 60.0);
	near(at(RollOff::InverseTapered, 10.0, 100.0, 1.0, 70.0), (30.0f64 / 90.0).powi(2));
	// the pan: a mono source's ears as fractions of the whole, at 5 studs (within min) to the front, right, left, behind, above
	let ears = |position: [f64; 3]| Spatial { position, mode: RollOff::Inverse, min: 10.0, max: 100.0, scale: 1.0, doppler: None }.ears(&hearer([0.0; 3], [1.0, 0.0, 0.0]));
	let close = |got: (f32, f32), wanted: (f64, f64)| assert!((got.0 as f64 - wanted.0).abs() < 1e-6 && (got.1 as f64 - wanted.1).abs() < 1e-6, "{got:?} not {wanted:?}");
	let half = std::f64::consts::FRAC_1_SQRT_2;
	close(ears([0.0, 0.0, -5.0]), (half, half));
	close(ears([5.0, 0.0, 0.0]), (0.0, 1.0));
	close(ears([-5.0, 0.0, 0.0]), (1.0, 0.0));
	close(ears([0.0, 0.0, 5.0]), (half, half));
	close(ears([0.0, 5.0, 0.0]), (half, half));
	close(ears([0.0; 3]), (half, half));
	let x = 0.5f64;
	close(ears([2.5, 0.0, -5.0 * (0.75f64).sqrt()]), (((2.0 - x * x).sqrt() - x) / 2.0, ((2.0 - x * x).sqrt() + x) / 2.0));
	// 30 studs to the side: a third, panned as when close
	let far = Spatial { position: [30.0, 0.0, 0.0], mode: RollOff::Inverse, min: 10.0, max: 100.0, scale: 1.0, doppler: None }.ears(&hearer([0.0; 3], [1.0, 0.0, 0.0]));
	close(far, (0.0, 1.0 / 3.0));
	// a listener turned round (its RightVector -X) hears it on the left
	close(Spatial { position: [5.0, 0.0, 0.0], mode: RollOff::Inverse, min: 10.0, max: 100.0, scale: 1.0, doppler: None }.ears(&hearer([0.0; 3], [-1.0, 0.0, 0.0])), (1.0, 0.0));
}

/// The spatial fixture (r-engine's tests/data/sound-log/spatial, recorded): the moving Sound's spans each placed where its row says,
/// the attachment's voice where the attachment is, the flat Sound flat; an envelope for each placed voice, its moves ramping over a
/// block of the client's mix
#[test]
fn the_spatial_log_reads_as_placed_voices() {
	let log = spatial_fixture();
	assert!(log.warnings.is_empty(), "{:?}", log.warnings);
	let tone: Vec<&Span> = log.spans.iter().filter(|span| span.voice == 1).collect();
	assert_eq!(tone[0].play.spatial.map(|spatial| (spatial.position, spatial.mode, spatial.min, spatial.max)), Some(([0.0, 10.0, -5.0], RollOff::Linear, 4.0, 40.0)));
	let xs: Vec<f64> = tone.iter().filter_map(|span| span.play.spatial).map(|spatial| spatial.position[0]).collect();
	assert_eq!(&xs[..31], (0..=30).map(f64::from).collect::<Vec<_>>().as_slice());
	assert!(tone.iter().any(|span| span.play.spatial.is_none()), "taken out of its part, it plays flat a while");
	// a voice's spans follow on without a gap
	for pair in tone.windows(2) {
		assert_eq!(pair[0].to, pair[1].from);
	}
	let chime: Vec<&Span> = log.spans.iter().filter(|span| span.voice == 2).collect();
	assert_eq!(chime.len(), 1);
	assert_eq!(chime[0].play.spatial.map(|spatial| spatial.position), Some([4.0, 10.0, 0.0]));
	assert!(log.spans.iter().filter(|span| span.voice == 3).all(|span| span.play.spatial.is_none()));
	let mut voices: Vec<u64> = log.envelopes.keys().copied().collect();
	voices.sort_unstable();
	assert_eq!(voices, [1, 2]);
	// Tone starts at 5 studs in front (Linear from 4 to 40: 35/36), each ear at the square root of a half of that; its first move
	// ramps to where x = 1 puts it, to the listener's right, until the next move a frame later (sooner than a block of the mix)
	let envelope = &log.envelopes[&1];
	let front = (std::f64::consts::FRAC_1_SQRT_2 * 35.0 / 36.0) as f32;
	assert!(envelope[0].time == 0.01667 && (envelope[0].left - front).abs() < 1e-6 && envelope[0].left == envelope[0].right, "{:?}", envelope[0]);
	assert_eq!((envelope[1].time, envelope[1].left, envelope[1].right), (0.05, envelope[0].left, envelope[0].right));
	assert_eq!(envelope[2].time, 0.06667, "{:?}", envelope[2]);
	assert!(envelope[2].right > envelope[2].left, "moved to the right of the listener: {:?}", envelope[2]);
	// the roll-off's change after it kept still for three frames ramps over a whole block
	let still = envelope.iter().position(|point| point.time == 0.6).unwrap();
	assert!((envelope[still + 1].time - (0.6 + RAMP)).abs() < 1e-12, "{:?}", &envelope[still..still + 2]);
	// the listener's switch to the turned part, then to the camera, are changes too: the still Chime has points there
	let chime = &log.envelopes[&2];
	assert!(chime.iter().any(|point| point.time == 0.66667) && chime.iter().any(|point| point.time == 0.7), "{chime:?}");
}

/// A placed voice mixes by its envelope: a mono source at gain Ãƒâ€” each ear's fraction (Ã¢Ë†Å¡Ã‚Â½ each at the front: its flat level), a
/// stereo one as the sum of its channels; a log with places but no listener plays flat and says so
#[test]
fn a_placed_voice_mixes_by_its_envelope() {
	let clip = Clip { start: 0.0, speed: 1.0, frames: 480 };
	let mono = Source::whole_from(48_000, 1, vec![0.25; 48_000]);
	let stereo = Source::whole_from(48_000, 2, [0.25f32, 0.125].repeat(48_000));
	let spatial = Spatial { position: [5.0, 0.0, 0.0], mode: RollOff::Inverse, min: 10.0, max: 100.0, scale: 1.0, doppler: None };
	let play = Play { ears: false, sound_id: "id".into(), gain: 0.5, speed: 1.0, position: 0.0, looped: false, playback_region: None, loop_region: None, spatial: Some(spatial) };
	let span = Span { voice: 1, from: 0.0, to: 1.0, play };
	let envelope = vec![Point { time: 0.0, left: 0.25, right: 0.75 }];
	for (source, want) in [(&mono, (0.25 * 0.5 * 0.25, 0.25 * 0.5 * 0.75)), (&stereo, (0.375 * 0.5 * 0.25, 0.375 * 0.5 * 0.75))] {
		let mut voice = Voice::new(&span, source, &clip);
		voice.envelope = Some(&envelope);
		let mut block = vec![0.0f32; clip.frames * 2];
		voice.mix(&mut block, 0, &clip);
		assert!((block[200] - want.0).abs() < 1e-6 && (block[201] - want.1).abs() < 1e-6, "{:?} not {want:?}", &block[200..202]);
	}
	// a ramp between two points: halfway there, halfway
	let envelope = vec![Point { time: 0.0, left: 0.0, right: 0.0 }, Point { time: 0.005, left: 1.0, right: 0.5 }];
	let mut voice = Voice::new(&span, &mono, &clip);
	voice.envelope = Some(&envelope);
	let mut block = vec![0.0f32; clip.frames * 2];
	voice.mix(&mut block, 0, &clip);
	let unit = 0.25 * 0.5;
	assert!((block[120 * 2] - unit * 0.5).abs() < 1e-5 && (block[120 * 2 + 1] - unit * 0.25).abs() < 1e-5, "{:?}", &block[240..242]);
	assert!((block[400 * 2] - unit).abs() < 1e-6, "past the ramp: {}", block[800]);
	// no listener: flat, with a warning
	let file: LogFile = serde_json::from_slice(SPATIAL).unwrap();
	let mut log = spans(&file.sounds, Version::Two);
	place(&file.sounds, &[], &mut log);
	assert!(log.spans.iter().all(|span| span.play.spatial.is_none()) && log.envelopes.is_empty());
	assert_eq!(log.warnings, ["events.json places 2 voices in the world but has no listener: they play flat"]);
	// the shared, flat log: no places, no envelopes
	let file: LogFile = serde_json::from_slice(FIXTURE).unwrap();
	let mut flat = spans(&file.sounds, Version::Two);
	place(&file.sounds, &file.listener, &mut flat);
	assert!(flat.envelopes.is_empty() && flat.spans.iter().all(|span| span.play.spatial.is_none()));
}

/// A sine of 440 Hz at 1/8, `frames` long at 44.1 kHz, mono: the shared tones' shape.
fn sine(frames: usize) -> Source {
	Source::whole_from(44_100, 1, (0..frames).map(|n| (2.0 * std::f64::consts::PI * 440.0 * n as f64 / 44_100.0).sin() as f32 / 8.0).collect())
}

/// The mix of `log`'s spans over `clip`, every voice flat, from sines as long as the shared tones.
fn flat_mix(log: &Log, clip: &Clip) -> Vec<f32> {
	let (two, half) = (sine(88_200), sine(22_050));
	let mut voices: Vec<Voice> = log.spans.iter().map(|span| Voice::new(span, if span.play.sound_id == HALF_ID { &half } else { &two }, clip)).collect();
	let mut out = Vec::new();
	mix(&mut voices, clip, &AtomicBool::new(false), &mut |block| {
		out.extend_from_slice(block);
		Ok(())
	})
	.unwrap();
	out
}

/// A reader that plays every voice flat (an older r-object's) hears nothing of the rows that only move a voice: the spatial fixture
/// mixed flat is the same, to float rounding, as it is with those rows left out (each carries the playhead such a reader has
/// reached, unrounded, so its new start lands where the voice already was)
#[test]
fn a_flat_reader_hears_no_seam_at_rows_that_only_move_a_voice() {
	let file: LogFile = serde_json::from_slice(SPATIAL).unwrap();
	let same = |a: &Row, b: &Row| {
		(&a.sound_id, a.volume, a.group_volume, a.playback_speed, a.looped, a.playback_region, a.loop_region)
			== (&b.sound_id, b.volume, b.group_volume, b.playback_speed, b.looped, b.playback_region, b.loop_region)
	};
	let mut last: HashMap<u64, &Row> = HashMap::new();
	let mut kept: Vec<Row> = Vec::new();
	let mut moved = 0;
	for row in &file.sounds {
		let voice = row.voice.unwrap();
		if row.event == "set" && last.get(&voice).is_some_and(|prev| same(prev, row)) {
			moved += 1;
		} else {
			kept.push(row.clone());
		}
		last.insert(voice, row);
	}
	assert_eq!(moved, 33, "the fixture's rows that only move a voice");
	let clip = Clip { start: 0.0, speed: 1.0, frames: 48_000 * 3 / 2 };
	let with = flat_mix(&spans(&file.sounds, Version::Two), &clip);
	let without = flat_mix(&spans(&kept, Version::Two), &clip);
	let worst = with.iter().zip(&without).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
	assert!(worst < 1e-6, "a flat reader hears the moves: {worst}");
	assert!(with.iter().any(|sample| sample.abs() > 0.05), "the mix is heard");
}

/// r-engine writes each row of the sound log and each listener entry on a line of its own (compact JSON in the otherwise pretty
/// events.json, since 2026-12-01), where it spread them over a line a field before: the shared fixtures (spread out) and the
/// same logs a row a line give the same spans, envelopes, drifts and warnings through `read_log`.
#[test]
fn a_log_reads_the_same_a_row_a_line_or_spread_out() {
	fn view(log: &Log) -> String {
		let envelopes: std::collections::BTreeMap<_, _> = log.envelopes.iter().collect();
		let drifts: std::collections::BTreeMap<_, _> = log.drifts.iter().collect();
		format!("{:?} {:?} {envelopes:?} {drifts:?}", log.spans, log.warnings)
	}
	/// `bytes` with each element of its `listener` and `sounds` arrays a line of compact JSON, four spaces in
	fn a_row_a_line(bytes: &[u8]) -> Vec<u8> {
		let mut value: serde_json::Value = serde_json::from_slice(bytes).unwrap();
		let mut arrays = Vec::new();
		for key in ["listener", "sounds"] {
			if let Some(items) = value.get_mut(key) {
				let lines: Vec<String> = items.as_array().unwrap().iter().map(|item| format!("    {}", serde_json::to_string(item).unwrap())).collect();
				*items = serde_json::Value::String(format!("@{key}@"));
				arrays.push((key, lines));
			}
		}
		let mut text = serde_json::to_string_pretty(&value).unwrap();
		for (key, lines) in arrays {
			text = text.replace(&format!("\"@{key}@\""), &format!("[\n{}\n  ]", lines.join(",\n")));
		}
		text.into_bytes()
	}
	let dir = scratch("layout");
	for (name, bytes) in [("flat", FIXTURE), ("spatial", SPATIAL)] {
		let lines = a_row_a_line(bytes);
		let rows = std::str::from_utf8(&lines).unwrap().lines().filter(|line| line.starts_with("    {") && line.ends_with(['}', ','])).count();
		assert!(rows > 10 && lines.len() < bytes.len(), "{name}: a row a line ({rows} lines, {} of {} bytes)", lines.len(), bytes.len());
		let (lines_file, spread_file) = (dir.join(format!("{name}-lines.json")), dir.join(format!("{name}-spread.json")));
		std::fs::write(&lines_file, &lines).unwrap();
		std::fs::write(&spread_file, bytes).unwrap();
		let read = |path: &Path| view(&read_log(path).unwrap().unwrap());
		assert_eq!(read(&lines_file), read(&spread_file), "{name}: the two layouts read otherwise");
	}
	let _ = std::fs::remove_dir_all(&dir);
}

/// The client's Doppler law (measured through the silent tap: notes/video-sound.md): pitch Ãƒâ€” 1 + DopplerScale Ãƒâ€” the speed at which
/// emitter and listener close / (DistanceFactor Ãƒâ€” 10,190), along the line between them; none without the fields
#[test]
fn a_moving_voice_changes_pitch_as_a_client_hears_it() {
	let at = |doppler| Spatial { position: [0.0, 0.0, -100.0], mode: RollOff::Inverse, min: 10.0, max: 1000.0, scale: 1.0, doppler };
	let still = hearer([0.0; 3], [1.0, 0.0, 0.0]);
	let near = |got: f64, wanted: f64| assert!((got - wanted).abs() < 1e-12, "{got} not {wanted}");
	let approach = 1.0 + 200.0 / (3.33 * DOPPLER_SPEED);
	near(at(Some((1.0, 3.33))).pitch(&still, [0.0, 0.0, 200.0], [0.0; 3]), approach);
	near(at(Some((1.0, 3.33))).pitch(&still, [0.0, 0.0, -200.0], [0.0; 3]), 2.0 - approach);
	near(at(Some((1.0, 3.33))).pitch(&still, [0.0; 3], [0.0, 0.0, -200.0]), approach);
	near(at(Some((1.0, 3.33))).pitch(&still, [0.0, 0.0, -200.0], [0.0, 0.0, -200.0]), 1.0);
	near(at(Some((1.0, 3.33))).pitch(&still, [200.0, 0.0, 0.0], [0.0; 3]), 1.0);
	near(at(Some((2.0, 3.33))).pitch(&still, [0.0, 0.0, 200.0], [0.0; 3]), 1.0 + 400.0 / (3.33 * DOPPLER_SPEED));
	near(at(Some((1.0, 10.0))).pitch(&still, [0.0, 0.0, 200.0], [0.0; 3]), 1.0 + 200.0 / (10.0 * DOPPLER_SPEED));
	near(at(Some((0.0, 3.33))).pitch(&still, [0.0, 0.0, 200.0], [0.0; 3]), 1.0);
	near(at(None).pitch(&still, [0.0, 0.0, 200.0], [0.0; 3]), 1.0);
}

/// A log of one looped voice (rbxassetid://1, 0.5 s of source) heard from a part that keeps still at z = -500 for `hold` frames,
/// then moves 200 studs a second toward the listener for 60 frames (a row a frame), with or without the Doppler fields;
/// `teleport` jumps it 100 studs after the hold instead of moving it.
fn moving_log(doppler: bool, hold: u64, teleport: bool) -> (Vec<Row>, Vec<ListenerRow>) {
	let fields = if doppler { r#","dopplerScale":1.0,"distanceFactor":3.33"# } else { "" };
	let row = |frame: u64, event: &str, z: f64| {
		format!(
			r#"{{"time":{},"frame":{frame},"event":"{event}","voice":1,"soundId":"rbxassetid://1","volume":0.5,"playbackSpeed":1.0,"timePosition":{},"looped":true,"emitter":{{"kind":"BasePart","path":"P","position":[0.0,0.0,{z}]}},"rollOffMode":"Inverse","rollOffMinDistance":10000.0,"rollOffMaxDistance":20000.0,"rollOffScale":1.0{fields}}}"#,
			frame as f64 / 60.0,
			frame as f64 / 60.0
		)
	};
	let mut rows = vec![row(0, "play", -500.0)];
	if teleport {
		rows.push(row(hold, "set", -400.0));
	} else {
		for step in 1..=60 {
			rows.push(row(hold + step, "set", -500.0 + 200.0 * step as f64 / 60.0));
		}
	}
	let text = format!(r#"{{"soundVersion":2,"sounds":[{}],"listener":[{{"time":0.0,"cframe":[0,0,0,1,0,0,0,1,0,0,0,1]}}]}}"#, rows.join(","));
	let file: LogFile = serde_json::from_str(&text).unwrap();
	(file.sounds, file.listener)
}

/// The drift a moving voice's Doppler gives it: from its second moving row (a velocity needs two places a frame apart) for a
/// second (a frame less after a hold), at the law's rate; none for a log without the fields (it plays as it did), none for a voice that keeps still, and none
/// for a jump after a hold (a teleport: a client hears one on about half of them)
#[test]
fn a_moving_voice_drifts_by_the_doppler_law() {
	let rate = 200.0 / (3.33 * DOPPLER_SPEED);
	for hold in [0, 30] {
		let (rows, listener) = moving_log(true, hold, false);
		let listener: Vec<Listener> = listener.iter().map(Listener::of).collect();
		let drifts = drifts(&rows, &listener);
		let drift = &drifts[&1];
		let start = (hold + 1) as f64 / 60.0;
		let after = drift.iter().rev().find(|point| point.time <= start + 1.0 + 1e-9).unwrap();
		let total = after.drift + after.rate * (start + 1.0 - after.time);
		// (after a hold the first move gives no velocity: a frame less)
		let wanted = if hold == 0 { rate } else { rate * 59.0 / 60.0 };
		assert!((total - wanted).abs() < 1e-9, "hold {hold}: drifted {total} s, the law gives {wanted} s");
		assert!(drift.iter().all(|point| point.rate == 0.0 || (point.rate - rate).abs() < 1e-12), "{drift:?}");
	}
	let (rows, listener) = moving_log(false, 0, false);
	assert!(drifts(&rows, &listener.iter().map(Listener::of).collect::<Vec<_>>()).is_empty(), "an older log plays as it did");
	let (rows, listener) = moving_log(true, 30, true);
	assert!(drifts(&rows, &listener.iter().map(Listener::of).collect::<Vec<_>>()).is_empty(), "a teleport after a hold: no Doppler");
	// still: only the play row
	let (rows, listener) = moving_log(true, 0, false);
	assert!(drifts(&rows[..1], &listener.iter().map(Listener::of).collect::<Vec<_>>()).is_empty(), "a still voice: none");
}

/// Mixed, the moving voice's playhead runs faster by the law while it approaches and on without a seam across its 60 rows
#[test]
fn a_moving_voice_plays_on_without_a_seam_at_its_doppler_pitch() {
	let (rows, listener_rows) = moving_log(true, 0, false);
	let mut log = spans(&rows, Version::Two);
	place(&rows, &listener_rows, &mut log);
	assert_eq!(log.spans.len(), 61);
	let clip = Clip { start: 0.0, speed: 1.0, frames: 48_000 * 3 / 2 };
	// a ramp of 1.5 s at 48 kHz: each frame of the mix tells where in the source it played (centred: Ã¢Ë†Å¡Ã‚Â½ an ear, a = 1)
	let ramp = Source::whole_from(48_000, 1, (0..96_000).map(|index| (index + 1000) as f32 / 131_072.0).collect());
	let spans: Vec<Span> = log.spans.iter().map(|span| Span { play: Play { gain: 1.0, looped: false, ..span.play.clone() }, ..span.clone() }).collect();
	let mut voices: Vec<Voice> = spans
		.iter()
		.map(|span| {
			let mut voice = Voice::new(span, &ramp, &clip);
			voice.envelope = log.envelopes.get(&1).map(Vec::as_slice);
			voice.drift = log.drifts.get(&1).map(Vec::as_slice);
			voice
		})
		.collect();
	let mut heard = Vec::new();
	mix(&mut voices, &clip, &AtomicBool::new(false), &mut |block| {
		heard.extend(block.chunks(2).map(|frame| frame[0] as f64 / std::f64::consts::FRAC_1_SQRT_2 * 131_072.0 - 1000.0));
		Ok(())
	})
	.unwrap();
	let rate = 200.0 / (3.33 * DOPPLER_SPEED);
	// a frame of the mix a frame of the source, more by the law from 1/60 s to 61/60 s; no jump anywhere
	let mut worst: f64 = 0.0;
	for frame in 1_000..70_000 {
		let time = frame as f64 / 48_000.0;
		let want = if (1.0 / 60.0 + 0.001..61.0 / 60.0 - 0.001).contains(&time) { 1.0 + rate } else if time < 1.0 / 60.0 - 0.001 || time > 61.0 / 60.0 + 0.001 { 1.0 } else { continue };
		worst = worst.max((heard[frame] - heard[frame - 1] - want).abs());
	}
	assert!(worst < 0.05, "the playhead steps {worst} frames off the law's rate");
	let gained = (heard[60_000] - heard[500]) - 59_500.0;
	assert!((gained - rate * 48_000.0).abs() < 0.5, "{gained} frames gained, the law gives {}", rate * 48_000.0);
}

#[test]
fn spatial_and_flat_mix_are_bit_identical_to_reference_scalar() {
	fn ref_at(source: &Source, position: f64) -> (f32, f32) {
		let whole = position.floor();
		let t = (position - whole) as f32;
		let index = whole as i64;
		let total = source.total_frames as i64;
		let offset = source.offset as i64;
		let frame = |at: i64| -> (f32, f32) {
			if at < 0 || at >= total {
				return (0.0, 0.0);
			}
			let local = at - offset;
			if local < 0 {
				return (0.0, 0.0);
			}
			let base = local as usize * source.channels;
			if source.channels == 1 {
				let s = source.samples.get(base).copied().unwrap_or(0.0);
				(s, s)
			} else if base + 1 < source.samples.len() {
				(source.samples[base], source.samples[base + 1])
			} else {
				(0.0, 0.0)
			}
		};
		let (a, b, c, d) = (frame(index - 1), frame(index), frame(index + 1), frame(index + 2));
		let cr = |p0: f32, p1: f32, p2: f32, p3: f32| p1 + 0.5 * t * (p2 - p0 + t * (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3 + t * (3.0 * (p1 - p2) + p3 - p0)));
		(cr(a.0, b.0, c.0, d.0), cr(a.1, b.1, c.1, d.1))
	}

	fn ref_mix_voice(voice: &Voice, block: &mut [f32], first: usize, clip: &Clip) {
		let play = &voice.span.play;
		if play.speed <= 0.0 || play.gain <= 0.0 {
			return;
		}
		let start = voice.from.max(first);
		let end = voice.to.min(first + block.len() / 2);
		if start >= end {
			return;
		}
		let looped = play.looped && voice.loop_end > voice.loop_start;
		let out = &mut block[(start - first) * 2..(end - first) * 2];
		let rate = voice.source.rate as f64;
		let loop_len = voice.loop_end - voice.loop_start;
		if let Some(envelope) = voice.envelope.filter(|e| !e.is_empty() && play.spatial.is_some()) {
			let gain = play.gain as f32;
			let mut index = envelope.partition_point(|p| p.time <= clip.time(start)).saturating_sub(1);
			let mut moved = voice.drift.map_or(0, |d| d.partition_point(|p| p.time <= clip.time(start)).saturating_sub(1));
			for (offset, dst) in out.chunks_exact_mut(2).enumerate() {
				let frame = start + offset;
				let time = clip.time(frame);
				let mut at = voice.position + (time - voice.span.from) * play.speed;
				if let Some(drift) = voice.drift {
					while moved + 1 < drift.len() && drift[moved + 1].time <= time {
						moved += 1;
					}
					let point = drift[moved];
					if time >= point.time {
						at += point.drift + point.rate * (time - point.time);
					}
				}
				if looped {
					if at >= voice.loop_end {
						at = voice.loop_start + (at - voice.loop_end) % loop_len;
					}
				} else if at >= voice.end {
					break;
				}
				while index + 1 < envelope.len() && envelope[index + 1].time <= time {
					index += 1;
				}
				let (left, right) = ears_at(envelope, index, time);
				let (l, r) = ref_at(voice.source, at * rate);
				let sample = if voice.source.channels == 1 { l * gain } else { (l + r) * gain };
				dst[0] += sample * left;
				dst[1] += sample * right;
			}
		} else {
			let gain = if voice.source.channels == 1 { play.gain as f32 * std::f32::consts::FRAC_1_SQRT_2 } else { play.gain as f32 };
			for (offset, dst) in out.chunks_exact_mut(2).enumerate() {
				let frame = start + offset;
				let mut at = voice.position + (clip.time(frame) - voice.span.from) * play.speed;
				if looped {
					if at >= voice.loop_end {
						at = voice.loop_start + (at - voice.loop_end) % loop_len;
					}
				} else if at >= voice.end {
					break;
				}
				let (l, r) = ref_at(voice.source, at * rate);
				if voice.source.channels == 1 {
					let sample = l * gain;
					dst[0] += sample;
					dst[1] += sample;
				} else {
					dst[0] += l * gain;
					dst[1] += r * gain;
				}
			}
		}
	}

	let spatial = Spatial { position: [5.0, 0.0, -10.0], mode: RollOff::Inverse, min: 10.0, max: 100.0, scale: 1.0, doppler: Some((1.0, 3.33)) };
	let envelopes: Vec<(&str, Option<Vec<Point>>)> = vec![
		("flat", None),
		("const", Some(vec![Point { time: 0.0, left: 0.31, right: 0.69 }])),
		("silent", Some(vec![Point { time: 0.0, left: 0.0, right: 0.0 }])),
		(
			"const_ramp_and_silent",
			Some(vec![
				Point { time: 0.0, left: 0.25, right: 0.5 },
				Point { time: 0.04, left: 0.25, right: 0.5 },
				Point { time: 0.04, left: 0.0, right: 0.0 },
				Point { time: 0.08, left: 0.0, right: 0.0 },
				Point { time: 0.08, left: 0.0, right: 0.0 },
				Point { time: 0.12, left: 0.8, right: 0.2 },
			]),
		),
		(
			"dups_and_ramps",
			Some(vec![
				Point { time: 0.0, left: 0.1, right: 0.9 },
				Point { time: 0.0, left: 0.2, right: 0.8 },
				Point { time: 0.015, left: 0.7, right: 0.3 },
				Point { time: 0.015, left: 0.7, right: 0.3 },
				Point { time: 0.03633333333333333, left: 0.0, right: 0.0 },
				Point { time: 0.06, left: 0.0, right: 0.0 },
				Point { time: 0.09, left: 0.95, right: 0.05 },
			]),
		),
	];
	let drifts_list: Vec<(&str, Option<Vec<DriftPoint>>)> = vec![
		("no_drift", None),
		(
			"pos_neg_prefix_dups",
			Some(vec![
				DriftPoint { time: 0.02, drift: 0.0, rate: 0.04 },
				DriftPoint { time: 0.02, drift: 0.0, rate: 0.04 },
				DriftPoint { time: 0.05, drift: 0.0012, rate: -0.06 },
				DriftPoint { time: 0.09, drift: -0.0012, rate: 0.0 },
				DriftPoint { time: 0.11, drift: -0.0012, rate: 0.09 },
			]),
		),
	];

	for channels in [1usize, 2] {
		for rate in [22_050u32, 44_100, 48_000] {
			let frames = 12_000usize;
			let samples: Vec<f32> = (0..frames * channels).map(|i| ((i as f64 * 0.173).sin() * 0.65 - (i as f64 * 0.031).cos() * 0.2) as f32).collect();
			let whole = Source::whole_from(rate, channels, samples.clone());
			let partial = Source {
				rate,
				channels,
				total_frames: frames,
				offset: 1_500,
				whole: false,
				exact_total: true,
				samples: samples[1_500 * channels..10_500 * channels].to_vec(),
			};
			for clip in [Clip { start: 0.0, speed: 1.0, frames: 6_400 }, Clip { start: 0.01, speed: 0.75, frames: 5_117 }] {
				for looped in [false, true] {
					for (env_name, env) in &envelopes {
						for (drift_name, drift) in &drifts_list {
							if env.is_none() && drift.is_some() {
								continue;
							}
							let span = Span {
								voice: 1,
								from: 0.0,
								to: 1.0,
								play: Play {
									ears: false,
									sound_id: "id".into(),
									gain: 0.43,
									speed: if looped { 1.37 } else { 1.13 },
									position: if looped { 0.005 } else { 0.05 },
									looped,
									playback_region: Some((0.004, 0.21)),
									// Short 0.017 s loop exercises passes 0, 1, 2, 3..15+ (Sterbenz multi-peel and seam fallbacks)
									loop_region: looped.then_some((0.01, 0.027)),
									spatial: env.as_ref().map(|_| spatial),
								},
							};
							for (src_name, src) in [("whole", &whole), ("partial", &partial)] {
								if src_name == "partial" && looped {
									continue;
								}
								let mut voice = Voice::new(&span, src, &clip);
								voice.envelope = env.as_deref();
								voice.drift = drift.as_deref();
								// Seed non-zero pre-existing block samples to test accumulation + silent-segment invariance
								let seed: Vec<f32> = (0..clip.frames * 2).map(|i| if i % 7 == 0 { 0.0 } else { ((i as f32) * 0.013).sin() * 0.1 }).collect();
								let mut got = seed.clone();
								let mut want = seed;
								voice.mix(&mut got, 0, &clip);
								ref_mix_voice(&voice, &mut want, 0, &clip);
								if let Some(pos) = got.iter().zip(&want).position(|(a, b)| a.to_bits() != b.to_bits()) {
									panic!(
										"bit mismatch at sample {pos} (frame {}): got={} ({:#x}) want={} ({:#x}) [ch={channels} rate={rate} src={src_name} looped={looped} env={env_name} drift={drift_name} clip_start={} clip_speed={}]",
										pos / 2,
										got[pos],
										got[pos].to_bits(),
										want[pos],
										want[pos].to_bits(),
										clip.start,
										clip.speed
									);
								}
							}
						}
					}
				}
			}
		}
	}
}

#[test]
fn place_envelopes_and_drifts_match_reference_with_moving_listener() {
	// Two voices: voice 1 moves each frame with Doppler, voice 2 stays still with Doppler (must get envelope, and drift only from listener motion);
	// listener also moves with varying frame steps (creating overlapping [t1, t1+span) intervals).
	let mut rows_json = Vec::new();
	let mut listener_json = Vec::new();
	for f in 0..=40u64 {
		let t = f as f64 / 60.0 + if f % 3 == 0 { 0.0005 } else { 0.0 };
		let z1 = -100.0 + 3.0 * f as f64;
		let ev = if f == 0 { "play" } else { "set" };
		rows_json.push(format!(
			r#"{{"time":{t},"frame":{f},"event":"{ev}","voice":1,"sound":"Workspace.P1.S1","soundId":"rbxassetid://1","volume":0.5,"playbackSpeed":1.0,"timePosition":{t},"looped":true,"emitter":{{"kind":"BasePart","path":"P1","position":[5.0,0.0,{z1}]}},"rollOffMode":"Inverse","rollOffMinDistance":10.0,"rollOffMaxDistance":500.0,"rollOffScale":1.0,"dopplerScale":1.5,"distanceFactor":3.33}}"#
		));
		if f == 0 {
			rows_json.push(format!(
				r#"{{"time":{t},"frame":{f},"event":"play","voice":2,"sound":"Workspace.P2.S2","soundId":"rbxassetid://1","volume":0.5,"playbackSpeed":1.0,"timePosition":0.0,"looped":true,"emitter":{{"kind":"BasePart","path":"P2","position":[-20.0,0.0,-40.0]}},"rollOffMode":"UnknownMode","rollOffMinDistance":10.0,"rollOffMaxDistance":500.0,"rollOffScale":1.0,"dopplerScale":1.0,"distanceFactor":3.33}}"#
			));
		}
		if f <= 25 {
			let lz = 0.0 - 1.5 * f as f64;
			listener_json.push(format!(r#"{{"time":{t},"cframe":[0.0,0.0,{lz},1.0,0.0,0.0,0.0,1.0,0.0,0.0,0.0,1.0]}}"#));
		}
	}
	let text = format!(r#"{{"soundVersion":2,"sounds":[{}],"listener":[{}]}}"#, rows_json.join(","), listener_json.join(","));
	let file: LogFile = serde_json::from_str(&text).unwrap();
	let mut log = spans(&file.sounds, Version::Two);
	place(&file.sounds, &file.listener, &mut log);
	assert_eq!(log.warnings.len(), 1);
	assert!(log.warnings[0].contains("1 sound rows of a rollOffMode"), "{:?}", log.warnings);
	assert_eq!(log.envelopes.len(), 2);
	assert_eq!(log.drifts.len(), 2);
	// Independently verify every DriftPoint against binary-search velocity_at and hearer
	let mut listener: Vec<Listener> = file.listener.iter().map(Listener::of).collect();
	listener.sort_by(|a, b| a.time.total_cmp(&b.time));
	assert_eq!(log.envelopes, envelopes(&file.sounds, &listener));
	assert_eq!(log.drifts, drifts(&file.sounds, &listener));
	// Verify listener motion cursor against binary-search velocity_at on overlapping intervals
	let mut moving: Vec<Motion> = Vec::new();
	for pair in listener.windows(2) {
		let span = pair[1].time - pair[0].time;
		if span > 0.0 && span <= (1.0 / 60.0) * 1.5 {
			let step = [pair[1].position[0] - pair[0].position[0], pair[1].position[1] - pair[0].position[1], pair[1].position[2] - pair[0].position[2]];
			moving.push((pair[1].time, pair[1].time + span, [step[0] / span, step[1] / span, step[2] / span]));
		}
	}
	let mut cursor = 0usize;
	for pt in &log.drifts[&2] {
		assert_eq!(velocity_at_cursor(&moving, &mut cursor, pt.time), velocity_at(&moving, pt.time), "t={}", pt.time);
	}
	// Also verify voice 2 has no drift when listener is still
	let still_listener = &file.listener[..1];
	let mut log_still = spans(&file.sounds, Version::Two);
	place(&file.sounds, still_listener, &mut log_still);
	assert!(log_still.drifts.contains_key(&1));
	assert!(!log_still.drifts.contains_key(&2), "still voice with still listener must get no drift list");
}


#[test]
fn u32_range_guard_identity_exhaustive_boundaries() {
	// Proves that for any 1 <= min_idx <= max_idx <= i32::MAX with max_base = (max_idx - min_idx) as u32,
	// `(idx as u32).wrapping_sub(min_idx as u32) <= max_base` holds iff `min_idx <= idx && idx <= max_idx`
	// across ALL signed i32 values, including `i32::MIN` (returned by `_mm256_cvttpd_epi32` on NaN/+/-inf/overflow).
	let min_candidates = [1i32, 2, 3, 100, 10_000, 0x7FFF_FFF0, i32::MAX - 2, i32::MAX - 1, i32::MAX];
	for min_idx in min_candidates {
		let max_candidates = [
			min_idx,
			min_idx.saturating_add(1),
			min_idx.saturating_add(7),
			min_idx.saturating_add(10_000),
			i32::MAX - 1,
			i32::MAX,
		];
		for max_idx in max_candidates {
			if max_idx < min_idx {
				continue;
			}
			let max_base = (max_idx - min_idx) as u32;
			let idxs = [
				i32::MIN,
				i32::MIN + 1,
				i32::MIN + 100,
				-1_000_000,
				-2,
				-1,
				0,
				1,
				min_idx.saturating_sub(2),
				min_idx.saturating_sub(1),
				min_idx,
				min_idx.saturating_add(1),
				max_idx.saturating_sub(1),
				max_idx,
				max_idx.saturating_add(1),
				max_idx.saturating_add(2),
				i32::MAX - 1,
				i32::MAX,
			];
			for idx in idxs {
				let u = (idx as u32).wrapping_sub(min_idx as u32);
				let fast_ok = u <= max_base;
				let exact_ok = idx >= min_idx && idx <= max_idx;
				assert_eq!(fast_ok, exact_ok, "min_idx={min_idx} max_idx={max_idx} max_base={max_base} idx={idx} u={u}");
			}
		}
	}
}

#[derive(Clone, Copy)]
struct SplitMix64(u64);

impl SplitMix64 {
	fn next(&mut self) -> u64 {
		self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
		let mut z = self.0;
		z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
		z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
		z ^ (z >> 31)
	}

	fn usize(&mut self, bound: usize) -> usize {
		(self.next() as usize) % bound
	}

	fn bool(&mut self) -> bool {
		(self.next() & 1) != 0
	}

	fn unit_f64(&mut self) -> f64 {
		((self.next() >> 11) as f64) * (1.0 / ((1u64 << 53) as f64))
	}

	fn extreme_f64(&mut self) -> f64 {
		const POOL: &[f64] = &[
			0.0,
			-0.0,
			1.0,
			-1.0,
			0.5,
			-0.5,
			f64::NAN,
			f64::INFINITY,
			f64::NEG_INFINITY,
			f64::MIN_POSITIVE,
			f64::from_bits(1),
			-f64::from_bits(1),
			1e-12,
			-1e-12,
			1e-300,
			1e6,
			-1e6,
			1e15,
			-1e15,
			1e300,
			-1e300,
			f64::MAX,
			f64::MIN,
			0.25 / 48_000.0,
			0.9 / 48_000.0,
			1.0 / 48_000.0,
			(i32::MAX as f64) / 48_000.0,
		];
		let r = (self.next() & 31) as usize;
		if r < POOL.len() { POOL[r] } else { (self.unit_f64() * 4.0) - 1.0 }
	}

	fn extreme_f32(&mut self) -> f32 {
		const POOL: &[f32] = &[
			0.0,
			-0.0,
			0.25,
			0.5,
			1.0,
			-1.0,
			f32::NAN,
			f32::INFINITY,
			f32::NEG_INFINITY,
			f32::MIN_POSITIVE,
			f32::from_bits(1),
			1e-6,
			1e6,
			1e30,
			f32::MAX,
			f32::MIN,
		];
		let r = (self.next() & 31) as usize;
		if r < POOL.len() { POOL[r] } else { (self.unit_f64() as f32) * 2.0 - 0.5 }
	}
}

fn samples_bit_equal(a: f32, b: f32) -> bool {
	a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan())
}

fn fuzz_case_count(default_cases: usize) -> usize {
	std::env::var("R_OBJECT_FUZZ_CASES").ok().and_then(|s| s.parse().ok()).unwrap_or(default_cases)
}

#[test]
fn avx2_and_scalar_chunk_kernel_fuzz_extreme_inputs() {
	// Directly exercises `simd::mix_chunk_interior_avx2` vs `mix_chunk_interior_scalar` WITHOUT the chunk planner:
	// proves memory safety by construction and bit-for-bit AVX2/scalar equivalence on adversarial parameters.
	#[cfg(target_arch = "x86_64")]
	let has_avx2 = std::arch::is_x86_feature_detected!("avx2");
	#[cfg(not(target_arch = "x86_64"))]
	let has_avx2 = false;

	let seed_pool: Vec<f32> = (0..64).map(|i| if i % 5 == 0 { 0.0 } else { ((i as f32) * 0.13).sin() * 0.25 }).collect();
	let mut want = Vec::with_capacity(64);
	let mut got = Vec::with_capacity(64);
	let mut check_pair = |mono: bool, samples: &[f32], out_len: usize, start_frame: usize, params: &ChunkParams, case_id: usize| {
		want.clear();
		want.extend_from_slice(&seed_pool[..out_len]);
		got.clear();
		got.extend_from_slice(&seed_pool[..out_len]);
		if mono {
			mix_chunk_interior_scalar::<true>(samples, &mut want, start_frame, params);
			#[cfg(target_arch = "x86_64")]
			if has_avx2 {
				unsafe { simd::mix_chunk_interior_avx2::<true>(samples, &mut got, start_frame, params) };
			} else {
				got.copy_from_slice(&want);
			}
			#[cfg(not(target_arch = "x86_64"))]
			got.copy_from_slice(&want);
		} else {
			mix_chunk_interior_scalar::<false>(samples, &mut want, start_frame, params);
			#[cfg(target_arch = "x86_64")]
			if has_avx2 {
				unsafe { simd::mix_chunk_interior_avx2::<false>(samples, &mut got, start_frame, params) };
			} else {
				got.copy_from_slice(&want);
			}
			#[cfg(not(target_arch = "x86_64"))]
			got.copy_from_slice(&want);
		}
		if let Some(pos) = got.iter().zip(&want).position(|(&a, &b)| !samples_bit_equal(a, b)) {
			panic!(
				"chunk kernel mismatch (case #{case_id}, mono={mono}, slen={}, olen={out_len}, sf={start_frame}) at sample {pos}: got={} ({:#x}) want={} ({:#x})",
				samples.len(),
				got[pos],
				got[pos].to_bits(),
				want[pos],
				want[pos].to_bits(),
			);
		}
	};

	// 1. Targeted adversarial matrix: tiny/odd buffers, single out-of-range lane inside a 4-frame group,
	//    huge offsets/start_frames, NaN/+/-inf/subnormal/overflowing positions, and NaN/+/-inf samples.
	let mut matrix_cases = 0usize;
	for mono in [true, false] {
		for samples_len in [0usize, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 16] {
			let samples: Vec<f32> = (0..samples_len)
				.map(|i| match i % 7 {
					0 => 0.25,
					1 => -0.75,
					2 => 0.0,
					3 => -0.0,
					4 => 1.0,
					5 => f32::NAN,
					_ => f32::INFINITY,
				})
				.collect();
			for out_len in [0usize, 1, 2, 3, 6, 7, 8, 9, 10, 15, 16, 17, 24] {
				for &start_frame in &[0usize, 1, (1usize << 53) - 6, (1usize << 53) - 2, (1usize << 53), usize::MAX - 8, usize::MAX] {
					for &offset in &[0usize, 1, i32::MAX as usize - 1, i32::MAX as usize, i32::MAX as usize + 1, usize::MAX] {
						for &pos in &[0.0, -1.0, 1.0 / 48_000.0, 2.0 / 48_000.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1e20, -1e20] {
							let params = ChunkParams {
								clip_start: 0.0,
								clip_speed: 1.0,
								span_from: 0.0,
								position: pos,
								play_speed: 1.0,
								rate: 48_000.0,
								loop_start: 0.0,
								loop_end: 0.001,
								gain: 0.5,
								offset,
								total_frames: samples_len / if mono { 1 } else { 2 },
								drift: None,
								wrap: LoopWrap::NONE,
								gain_mode: GainMode::Flat,
							};
							check_pair(mono, &samples, out_len, start_frame, &params, matrix_cases);
							matrix_cases += 1;
						}
					}
				}
			}
		}
		// Single lane out of range inside a 4-frame group (crossing lower & upper boundaries mid-quad)
		let samples: Vec<f32> = (0..32).map(|i| ((i as f32) * 0.21).sin()).collect();
		for start_pos in [-2.0, -0.5, 0.0, 0.5, 1.0, 2.0, 11.0, 12.0, 13.0, 27.0, 28.0, 29.0] {
			for speed in [-2.0, -1.0, 0.0, 0.5, 1.0, 2.0, 5.0] {
				let params = ChunkParams {
					clip_start: 0.0,
					clip_speed: 1.0,
					span_from: 0.0,
					position: start_pos / 48_000.0,
					play_speed: speed,
					rate: 48_000.0,
					loop_start: 0.0,
					loop_end: 0.001,
					gain: 0.75,
					offset: 0,
					total_frames: if mono { 32 } else { 16 },
					drift: None,
					wrap: LoopWrap::NONE,
					gain_mode: GainMode::SpatialConst { left: 0.4, right: 0.6 },
				};
				check_pair(mono, &samples, 16, 0, &params, matrix_cases);
				matrix_cases += 1;
			}
		}
	}

	// 2. Randomized fuzz over extreme ChunkParams (zero per-case heap allocations)
	let cases = fuzz_case_count(25_000);
	let mut rng = SplitMix64(0xC001_CAFE_DEAD_BEEF);
	let sample_pool: Vec<f32> = (0..64).map(|i| ((i as f32) * 0.37).sin() * 0.8).collect();
	for case in 0..cases {
		let mono = rng.bool();
		let samples_len = match rng.usize(16) {
			0..=9 => rng.usize(11),
			_ => rng.usize(sample_pool.len() + 1),
		};
		let samples = &sample_pool[..samples_len];
		let out_len = match rng.usize(10) {
			0 => 0,
			1 => 1,
			2 => rng.usize(9),
			_ => rng.usize(35),
		};
		let start_frame = match rng.usize(12) {
			0 => 0,
			1 => (1usize << 53) - rng.usize(10),
			2 => (1usize << 53) + rng.usize(10),
			3 => usize::MAX - rng.usize(16),
			_ => rng.usize(4096),
		};
		let offset = match rng.usize(12) {
			0..=7 => 0,
			8 => rng.usize(8),
			9 => i32::MAX as usize - rng.usize(4),
			10 => i32::MAX as usize + rng.usize(4),
			_ => usize::MAX,
		};
		let total_frames = match rng.usize(10) {
			0 => 0,
			1 => rng.usize(5),
			2 => usize::MAX,
			_ => (samples_len / if mono { 1 } else { 2 }).saturating_add(rng.usize(4)),
		};
		let drift = if rng.bool() {
			Some(DriftPoint { time: rng.extreme_f64(), drift: rng.extreme_f64(), rate: rng.extreme_f64() })
		} else {
			None
		};
		let wrapped = rng.bool();
		let mut peels = [0.0f64; 8];
		let count = if wrapped { rng.usize(9) } else { 0 };
		for p in &mut peels[..count] {
			*p = rng.extreme_f64();
		}
		let gain_mode = match rng.usize(3) {
			0 => GainMode::Flat,
			1 => GainMode::SpatialConst { left: rng.extreme_f32(), right: rng.extreme_f32() },
			_ => GainMode::SpatialRamp {
				pt_time: rng.extreme_f64(),
				dt: rng.extreme_f64(),
				pt_left: rng.extreme_f32(),
				dl: rng.extreme_f32(),
				pt_right: rng.extreme_f32(),
				dr: rng.extreme_f32(),
			},
		};
		let rate = match rng.usize(6) {
			0 => 0.0,
			1 => rng.extreme_f64(),
			2 => 1.0,
			3 => 22_050.0,
			4 => 44_100.0,
			_ => 48_000.0,
		};
		let params = ChunkParams {
			clip_start: if rng.usize(4) == 0 { rng.extreme_f64() } else { rng.unit_f64() * 2.0 },
			clip_speed: if rng.usize(4) == 0 { rng.extreme_f64() } else { 0.5 + rng.unit_f64() * 2.0 },
			span_from: if rng.usize(4) == 0 { rng.extreme_f64() } else { rng.unit_f64() },
			position: if rng.usize(3) == 0 { rng.extreme_f64() } else { rng.unit_f64() * 0.001 },
			play_speed: if rng.usize(3) == 0 { rng.extreme_f64() } else { 0.25 + rng.unit_f64() * 3.0 },
			rate,
			loop_start: rng.extreme_f64(),
			loop_end: rng.extreme_f64(),
			gain: if rng.usize(4) == 0 { rng.extreme_f32() } else { 0.5 },
			offset,
			total_frames,
			drift,
			wrap: LoopWrap { wrapped, peels, count },
			gain_mode,
		};
		check_pair(mono, samples, out_len, start_frame, &params, matrix_cases + case);
	}
	println!("avx2_and_scalar_chunk_kernel_fuzz_extreme_inputs: {} matrix + {} random = {} cases passed (avx2={has_avx2})", matrix_cases, cases, matrix_cases + cases);
}

#[test]
fn voice_mix_fuzz_extreme_parameters_bit_identical() {
	// Fuzzes the full `Voice::mix` pipeline (segment splitter, chunk planner, silent skip, ramp collapse,
	// AVX2 + scalar interior kernels, boundary fallback) against an independent bounds-checked scalar reference.
	fn ref_mix_voice_checked(voice: &Voice<'_>, block: &mut [f32], first: usize, clip: &Clip) {
		let play = &voice.span.play;
		if play.speed <= 0.0 || play.gain <= 0.0 {
			return;
		}
		let start = voice.from.max(first);
		let end = voice.to.min(first + block.len() / 2);
		if start >= end {
			return;
		}
		let looped = play.looped && voice.loop_end > voice.loop_start;
		let out = &mut block[(start - first) * 2..(end - first) * 2];
		let rate = voice.source.rate as f64;
		let loop_len = voice.loop_end - voice.loop_start;
		if let Some(envelope) = voice.envelope.filter(|e| !e.is_empty() && play.spatial.is_some()) {
			let gain = play.gain as f32;
			let mut index = envelope.partition_point(|p| p.time <= clip.time(start)).saturating_sub(1);
			let mut moved = voice.drift.filter(|d| !d.is_empty()).map_or(0, |d| d.partition_point(|p| p.time <= clip.time(start)).saturating_sub(1));
			for (offset, dst) in out.as_chunks_mut::<2>().0.iter_mut().enumerate() {
				let frame = start + offset;
				let time = clip.time(frame);
				let mut at = voice.position + (time - voice.span.from) * play.speed;
				if let Some(drift) = voice.drift.filter(|d| !d.is_empty()) {
					while moved + 1 < drift.len() && drift[moved + 1].time <= time {
						moved += 1;
					}
					let point = drift[moved];
					if time >= point.time {
						at += point.drift + point.rate * (time - point.time);
					}
				}
				if looped {
					if at >= voice.loop_end {
						at = voice.loop_start + (at - voice.loop_end) % loop_len;
					}
				} else if at >= voice.end {
					break;
				}
				while index + 1 < envelope.len() && envelope[index + 1].time <= time {
					index += 1;
				}
				let (left, right) = ears_at(envelope, index, time);
				let sample = if voice.source.channels == 1 {
					sample_mono_checked(&voice.source.samples, voice.source.total_frames, voice.source.offset, at * rate) * gain
				} else {
					let (l, r) = sample_stereo_checked(&voice.source.samples, voice.source.total_frames, voice.source.offset, at * rate);
					(l + r) * gain
				};
				dst[0] += sample * left;
				dst[1] += sample * right;
			}
		} else {
			let gain = if voice.source.channels == 1 { play.gain as f32 * std::f32::consts::FRAC_1_SQRT_2 } else { play.gain as f32 };
			for (offset, dst) in out.as_chunks_mut::<2>().0.iter_mut().enumerate() {
				let frame = start + offset;
				let mut at = voice.position + (clip.time(frame) - voice.span.from) * play.speed;
				if looped {
					if at >= voice.loop_end {
						at = voice.loop_start + (at - voice.loop_end) % loop_len;
					}
				} else if at >= voice.end {
					break;
				}
				if voice.source.channels == 1 {
					let sample = sample_mono_checked(&voice.source.samples, voice.source.total_frames, voice.source.offset, at * rate) * gain;
					dst[0] += sample;
					dst[1] += sample;
				} else {
					let (l, r) = sample_stereo_checked(&voice.source.samples, voice.source.total_frames, voice.source.offset, at * rate);
					dst[0] += l * gain;
					dst[1] += r * gain;
				}
			}
		}
	}

	let cases = fuzz_case_count(25_000);
	let mut rng = SplitMix64(0xF00D_FACE_BADC_0FFE);
	let spatial = Spatial { position: [3.0, 0.0, -5.0], mode: RollOff::Inverse, min: 10.0, max: 100.0, scale: 1.0, doppler: Some((1.0, 3.33)) };
	let base_mono: Vec<f32> = (0..128).map(|i| ((i as f32) * 0.29).sin() * 0.7).collect();
	let base_stereo: Vec<f32> = (0..256).map(|i| ((i as f32) * 0.19).cos() * 0.7).collect();
	let mut samples_buf = Vec::with_capacity(256);
	let mut got = Vec::with_capacity(128);
	let mut want = Vec::with_capacity(128);
	let mut env_buf = Vec::with_capacity(6);
	let mut drift_buf = Vec::with_capacity(6);
	let shared_id: SoundId = "s".into();

	for case in 0..cases {
		let channels = if rng.bool() { 1usize } else { 2usize };
		let src_frames = match rng.usize(12) {
			0 => 0,
			1 => 1,
			2 => 2,
			3 => 3,
			4 => 4,
			5 => 5,
			6 => 8,
			7 => 16,
			_ => 64,
		};
		let raw_len = if channels == 2 && rng.usize(10) == 0 && src_frames > 0 {
			src_frames * 2 - 1
		} else {
			src_frames * channels
		};
		samples_buf.clear();
		if channels == 1 {
			samples_buf.extend_from_slice(&base_mono[..raw_len]);
		} else {
			samples_buf.extend_from_slice(&base_stereo[..raw_len]);
		}
		let offset = match rng.usize(10) {
			0..=6 => 0,
			7 => rng.usize(6),
			8 => i32::MAX as usize - rng.usize(4),
			_ => i32::MAX as usize + rng.usize(4),
		};
		let total_frames = match rng.usize(8) {
			0 => 0,
			1 => src_frames,
			2 => src_frames.saturating_add(offset),
			3 => src_frames.saturating_sub(1),
			_ => src_frames.saturating_add(offset).saturating_add(rng.usize(4)),
		};
		let rate = match rng.usize(7) {
			0 => 0,
			1 => 1,
			2 => 8_000,
			3 => 22_050,
			4 => 44_100,
			5 => 48_000,
			_ => u32::MAX,
		};
		let source = Source { rate, channels, total_frames, offset, whole: offset == 0, exact_total: true, samples: std::mem::take(&mut samples_buf) };

		let clip_frames = match rng.usize(8) {
			0 => 0,
			1 => 1,
			2 => 3,
			3 => 4,
			4 => 7,
			5 => 16,
			_ => 32 + rng.usize(33),
		};
		let clip = Clip {
			start: if rng.usize(5) == 0 { rng.extreme_f64() } else { rng.unit_f64() * 0.05 },
			speed: if rng.usize(4) == 0 { rng.extreme_f64() } else { 0.25 + rng.unit_f64() * 3.0 },
			frames: clip_frames,
		};

		let looped = rng.bool();
		let is_spatial = rng.bool();
		let playback_region = match rng.usize(6) {
			0 => None,
			1 => Some((rng.extreme_f64(), rng.extreme_f64())),
			2 => Some((0.02, 0.005)),
			3 => Some((-0.5, -0.1)),
			4 => Some((0.0, 0.5 / 48_000.0)),
			_ => Some((0.0001, 0.001)),
		};
		let loop_region = match rng.usize(7) {
			0 => None,
			1 => Some((rng.extreme_f64(), rng.extreme_f64())),
			2 => Some((0.0005, 0.0001)),
			3 => Some((0.0002, 0.0002 + 0.25 / 48_000.0)),
			4 => Some((0.0002, 0.0002 + f64::from_bits(1))),
			5 => Some((0.0002, 0.0002)),
			_ => Some((0.0001, 0.0004)),
		};
		let span = Span {
			voice: case as u64,
			from: if rng.usize(5) == 0 { rng.extreme_f64() } else { 0.0 },
			to: if rng.usize(5) == 0 { rng.extreme_f64() } else { 10.0 },
			play: Play {
				ears: false,
				sound_id: shared_id.clone(),
				gain: if rng.usize(5) == 0 { rng.extreme_f64() } else { 0.5 },
				speed: if rng.usize(3) == 0 { rng.extreme_f64() } else { 0.5 + rng.unit_f64() * 3.0 },
				position: if rng.usize(4) == 0 { rng.extreme_f64() } else { rng.unit_f64() * 0.0005 },
				looped,
				playback_region,
				loop_region,
				spatial: is_spatial.then_some(spatial),
			},
		};

		let mut voice = if rng.usize(5) == 0 {
			Voice {
				span: &span,
				source: &source,
				from: 0,
				to: clip_frames,
				end: rng.extreme_f64(),
				loop_start: rng.extreme_f64(),
				loop_end: rng.extreme_f64(),
				position: rng.extreme_f64(),
				envelope: None,
				drift: None,
			}
		} else {
			Voice::new(&span, &source, &clip)
		};

		env_buf.clear();
		if is_spatial {
			let n_env = rng.usize(6);
			let mut t = 0.0f64;
			for j in 0..n_env {
				let pt_t = if rng.usize(8) == 0 {
					rng.extreme_f64()
				} else {
					if j > 0 && rng.usize(3) != 0 {
						t += rng.unit_f64() * 0.001;
					}
					t
				};
				let (l, r) = match rng.usize(6) {
					0 => (0.0, 0.0),
					1 => (-0.0, 0.0),
					2 => (0.4, 0.6),
					3 => (rng.extreme_f32(), rng.extreme_f32()),
					_ => (rng.unit_f64() as f32, rng.unit_f64() as f32),
				};
				env_buf.push(Point { time: pt_t, left: l, right: r });
			}
			voice.envelope = Some(&env_buf);
		}

		drift_buf.clear();
		if is_spatial && rng.bool() {
			let n_d = rng.usize(6);
			let mut t = 0.0f64;
			for j in 0..n_d {
				let dt_t = if rng.usize(8) == 0 {
					rng.extreme_f64()
				} else {
					if j > 0 && rng.usize(3) != 0 {
						t += rng.unit_f64() * 0.001;
					}
					t
				};
				let rate = match rng.usize(6) {
					0 => -2.0 - rng.unit_f64() * 5.0,
					1 => -1e6,
					2 => 1e6,
					3 => rng.extreme_f64(),
					4 => 0.0,
					_ => (rng.unit_f64() - 0.5) * 4.0,
				};
				let drift = if rng.usize(5) == 0 { rng.extreme_f64() } else { (rng.unit_f64() - 0.5) * 0.002 };
				drift_buf.push(DriftPoint { time: dt_t, drift, rate });
			}
			voice.drift = Some(&drift_buf);
		}

		let first = if clip_frames > 0 && rng.usize(6) == 0 { rng.usize(clip_frames) } else { 0 };
		let block_frames = clip_frames.saturating_sub(first);
		got.clear();
		got.resize(block_frames * 2, 0.0);
		want.clear();
		want.resize(block_frames * 2, 0.0);
		voice.mix(&mut got, first, &clip);
		ref_mix_voice_checked(&voice, &mut want, first, &clip);
		if let Some(pos) = got.iter().zip(&want).position(|(&a, &b)| !samples_bit_equal(a, b)) {
			panic!(
				"voice fuzz mismatch at case {case} sample {pos} (frame {}): got={} ({:#x}) want={} ({:#x}) [ch={channels} src_frames={src_frames} off={offset} total={total_frames} rate={rate} looped={looped} spatial={is_spatial} clip={clip:?} play_speed={} gain={} pos={} loop=({}, {}) end={} env={:?} drift={:?}]",
				first + pos / 2,
				got[pos],
				got[pos].to_bits(),
				want[pos],
				want[pos].to_bits(),
				span.play.speed,
				span.play.gain,
				voice.position,
				voice.loop_start,
				voice.loop_end,
				voice.end,
				voice.envelope,
				voice.drift,
			);
		}
		samples_buf = source.samples;
	}
	println!("voice_mix_fuzz_extreme_parameters_bit_identical: {cases} cases passed");
}

#[test]
fn fast_log_parser_and_parallel_place_match_serde_bit_for_bit() {
	fn assert_log_bit_eq(a: &Log, b: &Log, label: &str) {
		assert_eq!(a.warnings, b.warnings, "{label}: warnings");
		assert_eq!(a.spans.len(), b.spans.len(), "{label}: span count");
		for (i, (sa, sb)) in a.spans.iter().zip(&b.spans).enumerate() {
			assert_eq!(sa.voice, sb.voice, "{label}: span {i} voice");
			assert_eq!(sa.from.to_bits(), sb.from.to_bits(), "{label}: span {i} from");
			assert_eq!(sa.to.to_bits(), sb.to.to_bits(), "{label}: span {i} to");
			assert_eq!(sa.play.sound_id, sb.play.sound_id, "{label}: span {i} sound_id");
			assert_eq!(sa.play.gain.to_bits(), sb.play.gain.to_bits(), "{label}: span {i} gain");
			assert_eq!(sa.play.speed.to_bits(), sb.play.speed.to_bits(), "{label}: span {i} speed");
			assert_eq!(sa.play.position.to_bits(), sb.play.position.to_bits(), "{label}: span {i} position");
			assert_eq!(sa.play.looped, sb.play.looped, "{label}: span {i} looped");
			assert_eq!(
				sa.play.playback_region.map(|(x, y)| (x.to_bits(), y.to_bits())),
				sb.play.playback_region.map(|(x, y)| (x.to_bits(), y.to_bits())),
				"{label}: span {i} playback_region"
			);
			assert_eq!(
				sa.play.loop_region.map(|(x, y)| (x.to_bits(), y.to_bits())),
				sb.play.loop_region.map(|(x, y)| (x.to_bits(), y.to_bits())),
				"{label}: span {i} loop_region"
			);
			assert_eq!(sa.play.spatial, sb.play.spatial, "{label}: span {i} spatial");
			if let (Some(xa), Some(xb)) = (sa.play.spatial, sb.play.spatial) {
				for k in 0..3 {
					assert_eq!(xa.position[k].to_bits(), xb.position[k].to_bits(), "{label}: span {i} spatial.pos[{k}]");
				}
				assert_eq!(xa.min.to_bits(), xb.min.to_bits());
				assert_eq!(xa.max.to_bits(), xb.max.to_bits());
				assert_eq!(xa.scale.to_bits(), xb.scale.to_bits());
				assert_eq!(
					xa.doppler.map(|(x, y)| (x.to_bits(), y.to_bits())),
					xb.doppler.map(|(x, y)| (x.to_bits(), y.to_bits()))
				);
			}
		}
		assert_eq!(a.envelopes.len(), b.envelopes.len(), "{label}: envelope count");
		for (&voice, ea) in &a.envelopes {
			let eb = &b.envelopes[&voice];
			assert_eq!(ea.len(), eb.len(), "{label}: voice {voice} env len");
			for (i, (pa, pb)) in ea.iter().zip(eb).enumerate() {
				assert_eq!((pa.time.to_bits(), pa.left.to_bits(), pa.right.to_bits()), (pb.time.to_bits(), pb.left.to_bits(), pb.right.to_bits()), "{label}: voice {voice} env {i}");
			}
		}
		assert_eq!(a.drifts.len(), b.drifts.len(), "{label}: drift count");
		for (&voice, da) in &a.drifts {
			let db = &b.drifts[&voice];
			assert_eq!(da.len(), db.len(), "{label}: voice {voice} drift len");
			for (i, (pa, pb)) in da.iter().zip(db).enumerate() {
				assert_eq!((pa.time.to_bits(), pa.drift.to_bits(), pa.rate.to_bits()), (pb.time.to_bits(), pb.drift.to_bits(), pb.rate.to_bits()), "{label}: voice {voice} drift {i}");
			}
		}
	}

	// 1. Float bit-for-bit edge cases + 2,000 random decimal strings vs serde_json
	let edge_floats = [
		"0", "0.0", "-0", "-0.0", "-0.0000", "0.1", "0.3", "3.33", "0.016666666666666666",
		"1e0", "1e22", "1e23", "1e-22", "1e-23", "1e-308", "5e-324", "2.2250738585072014e-308",
		"1.7976931348623157e308", "1e-400", "-1e-400", "9007199254740991", "9007199254740992",
		"9007199254740993", "0.000000000000000000000001", "1.0000000000000000000000001",
		"12345678901234567890", "-1234.5678901234567", "0.000000123456789012345",
	];
	for s in edge_floats {
		let ref_v: f64 = serde_json::from_str(s).unwrap();
		let mut p = FastParser::new(s.as_bytes(), 0);
		if let Some(got_v) = p.parse_f64() {
			assert_eq!(p.pos, s.len(), "float {s}: unconsumed bytes");
			assert_eq!(got_v.to_bits(), ref_v.to_bits(), "float {s}: got={got_v} ref={ref_v}");
		}
	}
	let mut rng = SplitMix64(0x5a17_c0de_f00d_cafe);
	for _ in 0..2000 {
		let neg = if rng.bool() { "-" } else { "" };
		let n_digits = 1 + rng.usize(20);
		let mut digits = String::with_capacity(n_digits);
		digits.push((b'1' + rng.usize(9) as u8) as char);
		for _ in 1..n_digits {
			digits.push((b'0' + rng.usize(10) as u8) as char);
		}
		let s = match rng.usize(4) {
			0 => format!("{neg}{digits}"),
			1 => {
				let split = 1 + rng.usize(digits.len());
				if split < digits.len() { format!("{neg}{}.{}", &digits[..split], &digits[split..]) } else { format!("{neg}0.{digits}") }
			}
			2 => {
				let exp = (rng.usize(60) as i32) - 30;
				format!("{neg}{}.{}e{exp}", &digits[..1], &digits[1..].chars().chain(std::iter::once('0')).collect::<String>())
			}
			_ => {
				let exp = (rng.usize(620) as i32) - 320;
				format!("{neg}{digits}e{exp}")
			}
		};
		let ref_res: std::result::Result<f64, _> = serde_json::from_str(&s);
		let mut p = FastParser::new(s.as_bytes(), 0);
		let got_opt = p.parse_f64();
		match (ref_res, got_opt) {
			(Ok(ref_v), Some(got_v)) => {
				assert_eq!(p.pos, s.len(), "random float {s}");
				assert_eq!(got_v.to_bits(), ref_v.to_bits(), "random float {s}: got={got_v} ref={ref_v}");
			}
			(Err(_), Some(got_v)) => panic!("fast parser accepted invalid/overflow float {s} as {got_v}"),
			_ => {}
		}
	}
	for bad in ["01", ".5", "1.", "+1", "1e", "1e+", "1e400", "-1e400", "NaN", "Infinity"] {
		let mut p = FastParser::new(bad.as_bytes(), 0);
		if let Some(v) = p.parse_f64()
			&& p.pos == bad.len()
		{
			panic!("fast parser accepted invalid JSON number {bad} as {v}");
		}
	}

	// 2. Large (> 256 KB) multi-voice spatial + Doppler log across all 4 layouts (row-per-line LF/CRLF, pretty, compact)
	//    plus `"sounds"` before `"listener"`, plus unknown nested object arrays across chunk boundaries.
	let mut listener_lines = Vec::new();
	for f in 0..200u64 {
		let t = f as f64 / 60.0;
		let lx = (t * 2.0).sin() * 15.0;
		listener_lines.push(format!(r#"    {{"time":{t:.6},"cframe":[{lx:.5},5.0,0.0,1.0,0.0,0.0,0.0,1.0,0.0,0.0,0.0,1.0]}}"#));
	}
	let mut sound_lines = Vec::new();
	for f in 0..160u64 {
		let t = f as f64 / 60.0;
		for v in 1..=12u64 {
			let ev = if f == 0 { "play" } else if f == 159 { "stop" } else { "set" };
			let mode = match v % 5 {
				0 => "Inverse",
				1 => "Linear",
				2 => "LinearSquare",
				3 => "InverseTapered",
				_ => "FutureMode",
			};
			let px = (v as f64) * 4.0 + (f as f64) * 0.25;
			let pz = -30.0 + (f as f64) * 0.5;
			let extra = if f == 80 && v == 6 {
				r#","extra":[{"a":1},
    {"b":2}]"#
			} else {
				""
			};
			sound_lines.push(format!(
				r#"    {{"time":{t:.6},"frame":{f},"event":"{ev}","voice":{v},"sound":"Workspace.Unit{v}.Root.Sfx","soundId":"rbxassetid://1000000{v}","volume":0.75,"groupVolume":0.9,"playbackSpeed":1.05,"timePosition":{t:.6},"looped":true,"playbackRegion":[0.1,4.5],"loopRegion":[0.2,3.5],"emitter":{{"kind":"BasePart","path":"Workspace.Unit{v}.\"Quoted\"\nPath","position":[{px:.4},2.0,{pz:.4}]}},"rollOffMode":"{mode}","rollOffMinDistance":10.0,"rollOffMaxDistance":250.0,"rollOffScale":1.2,"dopplerScale":1.5,"distanceFactor":3.33{extra}}}"#
			));
		}
	}
	// Replace the raw newline inside emitter.path string above with JSON escape `\\n`
	for line in &mut sound_lines {
		*line = line.replace(".\nPath", ".\\nPath");
	}
	let row_per_line_lf = format!(
		"{{\n  \"output\": [\"line1\\n\\t\\\"ok\\\" \\u00e9\", {{\"nested\": [1, true, false, null, -3.5e-2]}}],\n  \"soundVersion\": 2,\n  \"listener\": [\n{}\n  ],\n  \"sounds\": [\n{}\n  ]\n}}\n",
		listener_lines.join(",\n"),
		sound_lines.join(",\n")
	);
	assert!(row_per_line_lf.len() > PARALLEL_SOUNDS_MIN_BYTES, "test fixture must exceed parallel threshold: {}", row_per_line_lf.len());
	let row_per_line_crlf = row_per_line_lf.replace('\n', "\r\n");
	let compact_single_line = serde_json::to_string(&serde_json::from_str::<serde_json::Value>(&row_per_line_lf).unwrap()).unwrap();
	let sounds_not_last = format!(
		"{{\n  \"soundVersion\": 2,\n  \"sounds\": [\n{}\n  ],\n  \"listener\": [\n{}\n  ]\n}}\n",
		sound_lines.join(",\n"),
		listener_lines.join(",\n")
	);
	// Version 1 logs: UTF-8 sound path through fast path, and escaped soundId falling back to serde_json
	let v1_utf8 = r#"{"sounds":[{"time":0.0,"event":"play","sound":"Workspace.Café.S1","soundId":"rbxassetid://12","volume":0.6,"local":true},{"time":1.0,"event":"stop","sound":"Workspace.Café.S1"}]}"#.to_string();
	let v1_escaped = r#"{"sounds":[{"time":0.0,"event":"play","sound":"Workspace.Café.S1","soundId":"rbxassetid://1\u0032","volume":0.6,"local":true},{"time":1.0,"event":"stop","sound":"Workspace.Café.S1"}]}"#.to_string();

	assert!(try_parse_log_fast(row_per_line_lf.as_bytes()).is_some(), "row_per_line_lf must take fast path");
	assert!(try_parse_log_fast(row_per_line_crlf.as_bytes()).is_some(), "row_per_line_crlf must take fast path");
	assert!(try_parse_log_fast(compact_single_line.as_bytes()).is_some(), "compact_single_line must take fast path");
	assert!(try_parse_log_fast(sounds_not_last.as_bytes()).is_some(), "sounds_not_last must take fast path");
	assert!(try_parse_log_fast(v1_utf8.as_bytes()).is_some(), "v1_utf8 must take fast path");
	let first_row = row_per_line_lf.find("\"sounds\": [\n").unwrap() + "\"sounds\": [\n".len();
	let first_brace = first_row + row_per_line_lf[first_row..].find('{').unwrap();
	assert!(try_parse_sounds_parallel(row_per_line_lf.as_bytes(), first_brace, true).is_some(), "row_per_line_lf must take parallel sounds path");

	let dir = scratch("fast-log-fuzz");
	for (label, text) in [
		("row_per_line_lf", row_per_line_lf),
		("row_per_line_crlf", row_per_line_crlf),
		("compact_single_line", compact_single_line),
		("sounds_not_last", sounds_not_last),
		("v1_utf8", v1_utf8),
		("v1_escaped", v1_escaped),
	] {
		let bytes = text.as_bytes();
		let ref_file: LogFile = serde_json::from_slice(bytes).unwrap();
		let fast_file: LogFile = parse_log_file(bytes).unwrap();
		assert_eq!(fast_file.sounds.len(), ref_file.sounds.len(), "{label}: sounds len");
		assert_eq!(fast_file.listener.len(), ref_file.listener.len(), "{label}: listener len");
		let version = if ref_file.sound_version.as_ref().and_then(|v| v.as_u64()) == Some(2) { Version::Two } else { Version::One };
		let mut ref_log = spans(&ref_file.sounds, version);
		place(&ref_file.sounds, &ref_file.listener, &mut ref_log);
		// Independently verify O(N) merged + parallel envelopes against a plain sort_by reference
		if !ref_file.listener.is_empty() && ref_log.spans.iter().any(|s| s.play.spatial.is_some()) {
			let mut ref_listener: Vec<Listener> = ref_file.listener.iter().map(Listener::of).collect();
			ref_listener.sort_by(|a, b| a.time.total_cmp(&b.time));
			let by_voice = group_by_voice(&ref_file.sounds);
			for (&voice, vrows) in &by_voice {
				if !vrows.iter().any(|row| row.emitter.is_some_and(|e| e.position.is_some())) {
					continue;
				}
				let (first, last) = (vrows[0].time, vrows.iter().rev().find(|r| matches!(r.event, EventKind::Stop | EventKind::End)).map_or(f64::INFINITY, |r| r.time));
				let mut changes: Vec<(f64, u8, Option<Spatial>)> = Vec::new();
				for r in vrows {
					let kind = match r.event { EventKind::Play | EventKind::Resume => 0, EventKind::Set => 1, _ => 2 };
					changes.push((r.time, kind, r.spatial()));
				}
				for e in &ref_listener {
					if e.time > first && e.time < last {
						changes.push((e.time, 3, None));
					}
				}
				changes.sort_by(|a, b| a.0.total_cmp(&b.0).then((a.1 == 3).cmp(&(b.1 == 3))));
				let mut expected = Envelope::new();
				let (mut cur, mut heard, mut gains): (Option<Spatial>, bool, Option<(f32, f32)>) = (None, false, None);
				let mut li = 0usize;
				for (idx, (t, kind, sp)) in changes.iter().enumerate() {
					let fresh = match kind {
						0 => { cur = *sp; heard = true; true }
						1 => { let f = cur.is_none(); cur = *sp; f }
						2 => { heard = false; false }
						_ => false,
					};
					let Some(sp) = cur.filter(|_| heard) else { gains = None; continue };
					while li + 1 < ref_listener.len() && ref_listener[li + 1].time <= *t { li += 1; }
					let target = sp.ears(&ref_listener[li]);
					match gains.filter(|_| !fresh) {
						Some((l, r)) => {
							let until = changes.get(idx + 1).map_or(f64::INFINITY, |n| n.0).min(t + RAMP);
							expected.push(Point { time: *t, left: l, right: r });
							expected.push(Point { time: until, left: target.0, right: target.1 });
						}
						None => expected.push(Point { time: *t, left: target.0, right: target.1 }),
					}
					gains = Some(target);
				}
				let got = ref_log.envelopes.get(&voice).map(Vec::as_slice).unwrap_or(&[]);
				assert_eq!(got.len(), expected.len(), "{label}: voice {voice} plain-sort env len");
				for (i, (pa, pb)) in got.iter().zip(&expected).enumerate() {
					assert_eq!((pa.time.to_bits(), pa.left.to_bits(), pa.right.to_bits()), (pb.time.to_bits(), pb.left.to_bits(), pb.right.to_bits()), "{label}: voice {voice} plain-sort env {i}");
				}
			}
		}
		let file = dir.join(format!("{label}.json"));
		std::fs::write(&file, bytes).unwrap();
		let fast_log = read_log(&file).unwrap().unwrap();
		assert_log_bit_eq(&fast_log, &ref_log, label);
	}

	// Ignored overflow numbers in `output` succeed in serde_json's IgnoredAny and must succeed identically via fallback
	let ignored_overflow = br#"{"soundVersion":2,"output":[1e9999],"sounds":[{"time":0.0,"event":"play"}]}"#;
	assert_eq!(parse_log_file(ignored_overflow).unwrap().sounds.len(), serde_json::from_slice::<LogFile>(ignored_overflow).unwrap().sounds.len());

	// 3. Invalid JSON inputs must all error identically to serde_json
	let invalid_cases = [
		r#"{"soundVersion":2,"sounds":[{"time":0.0,"event":"play","x":"raw
    {"}]}"#,
		r#"{"soundVersion":2,"sounds":[{"time":0.0,"event":"play"},]}"#,
		r#"{"soundVersion":2,"sounds":[{"time":1e9999,"event":"play"}]}"#,
		r#"{"soundVersion":2,"listener":[{"time":0.0,"time":1.0,"cframe":[0,0,0,1,0,0,0,1,0,0,0,1]}],"sounds":[]}"#,
		r#"{"soundVersion":2,"sounds":[{"event":"play"}]}"#,
		r#"{"soundVersion":2,"sounds":[{"time":0.0}]}trailing"#,
	];
	for (i, bad) in invalid_cases.iter().enumerate() {
		assert!(serde_json::from_slice::<LogFile>(bad.as_bytes()).is_err(), "case {i} should fail serde");
		assert!(parse_log_file(bad.as_bytes()).is_err(), "case {i} must also fail parse_log_file");
	}
	let _ = std::fs::remove_dir_all(&dir);
}

/// Measures `read_log` vs the original `serde_json::from_slice` + sequential `place` path on a file
/// named by `R_OBJECT_AUDIO_BENCH_FILE` (`R_OBJECT_AUDIO_BENCH_MODE=ref|fast`, `R_OBJECT_AUDIO_BENCH_ITERS=15`).
#[test]
#[ignore]
fn audio_read_log_bench() {
	let path = PathBuf::from(std::env::var("R_OBJECT_AUDIO_BENCH_FILE").expect("R_OBJECT_AUDIO_BENCH_FILE"));
	let mode = std::env::var("R_OBJECT_AUDIO_BENCH_MODE").unwrap_or_else(|_| "fast".into());
	let iters: usize = std::env::var("R_OBJECT_AUDIO_BENCH_ITERS").ok().and_then(|v| v.parse().ok()).unwrap_or(15);
	let run_once = || -> usize {
		if mode == "ref" {
			let bytes = std::fs::read(&path).unwrap();
			let log: LogFile = serde_json::from_slice(&bytes).unwrap();
			let version = match &log.sound_version {
				None => Version::One,
				Some(v) if v.as_u64() == Some(1) => Version::One,
				Some(v) if v.as_u64() == Some(2) => Version::Two,
				_ => panic!("bad version"),
			};
			let mut read = spans(&log.sounds, version);
			if read.spans.iter().any(|span| span.play.spatial.is_some()) && !log.listener.is_empty() {
				let mut listener: Vec<Listener> = log.listener.iter().map(Listener::of).collect();
				listener.sort_by(|a, b| a.time.total_cmp(&b.time));
				let by_voice = group_by_voice(&log.sounds);
				let mut env_out = HashMap::new();
				for (&voice, rows) in &by_voice {
					if let Some(env) = envelope_for_voice(rows, &listener) {
						env_out.insert(voice, env);
					}
				}
				read.envelopes = env_out;
				if log.sounds.iter().any(|r| r.doppler_scale.is_some() || r.distance_factor.is_some()) {
					let mut moving: Vec<Motion> = Vec::new();
					if listener.len() >= 2 {
						let mut steps: Vec<f64> = Vec::new();
						let mut last: Option<(u64, f64)> = None;
						for row in &log.sounds {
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
						let frame_length = if steps.is_empty() { 1.0 / 60.0 } else { let mid = steps.len() / 2; *steps.select_nth_unstable_by(mid, f64::total_cmp).1 };
						for pair in listener.windows(2) {
							let span = pair[1].time - pair[0].time;
							if span > 0.0 && span <= frame_length * 1.5 {
								let step = [pair[1].position[0] - pair[0].position[0], pair[1].position[1] - pair[0].position[1], pair[1].position[2] - pair[0].position[2]];
								moving.push((pair[1].time, pair[1].time + span, [step[0] / span, step[1] / span, step[2] / span]));
							}
						}
					}
					let mut drift_out = HashMap::new();
					for (&voice, rows) in &by_voice {
						if let Some(pts) = drift_for_voice(rows, &listener, &moving) {
							drift_out.insert(voice, pts);
						}
					}
					read.drifts = drift_out;
				}
			}
			read.spans.len() + read.envelopes.len() + read.drifts.len()
		} else {
			let read = read_log(&path).unwrap().unwrap();
			read.spans.len() + read.envelopes.len() + read.drifts.len()
		}
	};
	// Warmup
	let check = run_once();
	let mut times = Vec::with_capacity(iters);
	for _ in 0..iters {
		let t0 = std::time::Instant::now();
		let n = run_once();
		assert_eq!(n, check);
		times.push(t0.elapsed().as_secs_f64() * 1000.0);
	}
	times.sort_by(f64::total_cmp);
	println!("READ_LOG_MS={:.4} BEST_MS={:.4} COUNT={check}", times[times.len() / 2], times[0]);
}


/// An AudioPlayer's voice heard through emitters and listeners (r-engine's audio graph: rows with `ears`, `groupVolume` 0) plays at its
/// volume with each ear's share from its rows: a mono source as the shares say, a stereo one summed at √½ (a 0.747 client's
/// downmix, agsl kit spatial.luau); a reader that knows no ears hears it at gain 0. The effects named on rows are said once.
#[test]
fn an_audio_player_voice_with_ears_plays_its_shares() {
	let rows: Vec<Row> = serde_json::from_value(serde_json::json!([
		{"time": 0.0, "event": "play", "voice": 1, "soundId": "id", "volume": 0.5, "groupVolume": 0.0, "playbackSpeed": 1.0, "timePosition": 0.0, "looped": true, "ears": [0.0, 0.6], "effects": ["AudioFilter", "AudioReverb"]},
		{"time": 0.0, "event": "play", "voice": 2, "soundId": "id", "volume": 0.5, "groupVolume": 1.5, "playbackSpeed": 1.0, "timePosition": 0.0, "looped": true, "effects": ["AudioFilter"]},
		{"time": 0.5, "event": "set", "voice": 1, "soundId": "id", "volume": 0.5, "groupVolume": 0.0, "playbackSpeed": 1.0, "timePosition": 0.5, "looped": true, "ears": [0.4, 0.2], "effects": ["AudioFilter", "AudioReverb"]}
	]))
	.unwrap();
	let mut log = spans(&rows, Version::Two);
	ears(&rows, &mut log);
	assert_eq!(log.warnings, ["events.json: 2 voices play through effects this r-object does not mix (AudioFilter, AudioReverb): heard without them"]);
	let spatial = log.spans.iter().find(|span| span.voice == 1).unwrap();
	assert!(spatial.play.ears && spatial.play.spatial.is_none() && spatial.play.gain == 0.5, "{:?}", spatial.play);
	let flat = log.spans.iter().find(|span| span.voice == 2).unwrap();
	assert!(!flat.play.ears && (flat.play.gain - 0.75).abs() < 1e-12);
	let (mono, stereo) = &log.ears[&1];
	assert_eq!((mono[0].left, mono[0].right), (0.0, 0.6));
	let half = std::f32::consts::FRAC_1_SQRT_2;
	assert!((stereo[0].right - 0.6 * half).abs() < 1e-6);
	// the change ramps over one mixer block from the row's moment
	assert_eq!(mono.len(), 3);
	assert!((mono[2].time - (0.5 + RAMP)).abs() < 1e-12 && (mono[2].left, mono[2].right) == (0.4, 0.2));
	let clip = Clip { start: 0.0, speed: 1.0, frames: 48_000 };
	let mono_source = Source::whole_from(48_000, 1, vec![0.25; 48_000]);
	let stereo_source = Source::whole_from(48_000, 2, [0.25f32, 0.125].repeat(48_000));
	for (source, envelope, sum) in [(&mono_source, mono, 0.25f32), (&stereo_source, stereo, 0.375 * half)] {
		// every span of the voice (the row at 0.5 s starts another), each with the voice's envelope, as the mix gives them
		let mut block = vec![0.0f32; clip.frames * 2];
		for span in log.spans.iter().filter(|span| span.voice == 1) {
			let mut voice = Voice::new(span, source, &clip);
			voice.envelope = Some(envelope);
			voice.mix(&mut block, 0, &clip);
		}
		let at = |frame: usize| (block[frame * 2], block[frame * 2 + 1]);
		let (left, right) = at(12_000);
		assert!(left.abs() < 1e-6 && (right - sum * 0.5 * 0.6).abs() < 1e-5, "{:?}", at(12_000));
		let (left, right) = at(36_000);
		assert!((left - sum * 0.5 * 0.4).abs() < 1e-5 && (right - sum * 0.5 * 0.2).abs() < 1e-5, "{:?}", at(36_000));
	}
	// a log without ears or effects: nothing added, nothing said
	let file: LogFile = serde_json::from_slice(FIXTURE).unwrap();
	let mut plain = spans(&file.sounds, Version::Two);
	ears(&file.sounds, &mut plain);
	assert!(plain.ears.is_empty() && plain.warnings.is_empty() && plain.spans.iter().all(|span| !span.play.ears));
}

/// The fast reader and serde's read `ears` and `effects` alike (a row with them is not one the fast reader gives up on)
#[test]
fn the_fast_reader_reads_ears_and_effects() {
	let text = br#"{"output": [], "soundVersion": 2, "sounds": [
{"time":0.0,"frame":1,"event":"play","voice":1,"local":false,"sound":"Workspace.Music","soundId":"rbxassetid://1","volume":0.5,"groupVolume":0.0,"playbackSpeed":1.0,"timePosition":0.25,"looped":true,"playbackRegion":null,"loopRegion":null,"ears":[0.125,0.75],"effects":["AudioFilter"]},
{"time":0.5,"frame":31,"event":"stop","voice":1,"local":false,"sound":"Workspace.Music","soundId":"rbxassetid://1","volume":0.5,"groupVolume":0.0,"playbackSpeed":1.0,"timePosition":0.75,"looped":true,"playbackRegion":null,"loopRegion":null,"ears":[0.125,0.75]}
]}"#;
	let dir = scratch("ears");
	let file = dir.join("events.json");
	std::fs::write(&file, text).unwrap();
	let log = read_log(&file).unwrap().unwrap();
	let serde: LogFile = serde_json::from_slice(text).unwrap();
	assert_eq!(serde.sounds[0].ears, Some([0.125, 0.75]));
	assert_eq!(serde.sounds[0].effects.as_deref(), Some(&["AudioFilter".to_string()][..]));
	assert_eq!(log.spans.len(), 1);
	assert!(log.spans[0].play.ears);
	assert_eq!((log.ears[&1].0[0].left, log.ears[&1].0[0].right), (0.125, 0.75));
	assert_eq!(log.warnings.len(), 1, "{:?}", log.warnings);
	let _ = std::fs::remove_dir_all(&dir);
}
