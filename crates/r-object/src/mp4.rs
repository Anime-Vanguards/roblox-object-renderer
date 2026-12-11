//! An MP4 of one H.264 track, written as its frames come (video.rs's in-process encoder, [`crate::x264`]):
//! the boxes ffmpeg's muxer writes for `-movflags +faststart` (the index before the frames, so a player
//! starts before the whole file has arrived), laid out without its second pass: the index's room is kept
//! ahead of the frames when the file starts (the clip's frame count is known then; what is left over
//! becomes a `free` box) and it is written there at the end.
//!
//! Timing as ffmpeg's: a track time scale of the frame rate's numerator doubled until it is 10,000 or
//! more (30 fps: 15,360, each frame 512 ticks), the movie's in milliseconds, one edit from 0. The
//! colour as the stream's VUI says it (an `nclx` `colr`: BT.709 primaries and matrix, the sRGB transfer,
//! limited range). Frames come in decode order: x264's preset has no B-frames, so that is the display
//! order; an encoder with B-frames ([`crate::nvenc`]) names each frame's place in the display order, kept
//! as composition offsets (`ctts`) with the edit starting at the first frame shown.

use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::Path;

use anyhow::{Context, Result, bail};

/// The writer of one MP4.
pub struct Mp4Writer {
	file: BufWriter<File>,
	width: u32,
	height: u32,
	/// Ticks a second of the track, and of each frame
	timescale: u32,
	delta: u32,
	sps: Vec<u8>,
	pps: Vec<u8>,
	/// Every frame's size and offset in the file, and the keyframes' numbers (from 1)
	sizes: Vec<u32>,
	offsets: Vec<u64>,
	keyframes: Vec<u32>,
	/// Each frame's place in the display order, where any is out of it (B-frames)
	order: Vec<u32>,
	reordered: bool,
	/// The encoder's name in the sample entry
	label: &'static str,
	frames: usize,
	/// Where the index's room starts and how long it is; where the frames' box starts
	room_at: u64,
	room: u64,
	mdat_at: u64,
	written: u64,
	/// True when created via [`Mp4Writer::create_for_audio`] with a tighter `room` estimate
	audio_reserved: bool,
}

/// An AAC track extracted from ffmpeg's temporary `.m4a` MP4, ready to be embedded directly into
/// [`Mp4Writer`] without a stream-copy remux process.
pub(crate) struct AudioTrack {
	/// Track duration in 1,000 Hz movie timescale (for `mvhd`)
	duration_ms: u32,
	/// Patched `tkhd` box (track ID 2, duration in 1,000 Hz)
	tkhd: Vec<u8>,
	/// Optional `edts` box (priming edit list in 1,000 Hz)
	edts: Vec<u8>,
	/// Verbatim `mdia` / `minf` / `stbl` child boxes from the `.m4a`
	mdhd: Vec<u8>,
	hdlr: Vec<u8>,
	smhd: Vec<u8>,
	dinf: Vec<u8>,
	stsd: Vec<u8>,
	stts: Vec<u8>,
	stsz: Vec<u8>,
	/// Optional sample-group boxes (`sgpd`, `sbgp`, e.g. AAC `roll`)
	extra_stbl: Vec<u8>,
	/// Number of encoded audio samples
	sample_count: u32,
	/// Contiguous raw AAC sample bytes to append into `mdat`
	samples: Vec<u8>,
}

/// Iterates ISO BMFF boxes in `buf`, yielding `(type, full_box_bytes, body_bytes)`.
fn mp4_boxes(mut buf: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8], &[u8])> {
	std::iter::from_fn(move || {
		if buf.len() < 8 {
			return None;
		}
		let raw_size = u32::from_be_bytes(buf[0..4].try_into().ok()?) as u64;
		let kind: [u8; 4] = buf[4..8].try_into().ok()?;
		let (size, header) = if raw_size == 1 {
			if buf.len() < 16 {
				return None;
			}
			(u64::from_be_bytes(buf[8..16].try_into().ok()?) as usize, 16usize)
		} else if raw_size == 0 {
			(buf.len(), 8usize)
		} else {
			(raw_size as usize, 8usize)
		};
		if size < header || size > buf.len() {
			return None;
		}
		let full_box = &buf[..size];
		let body = &buf[header..size];
		buf = &buf[size..];
		Some((kind, full_box, body))
	})
}

fn read_be_u32(buf: &[u8], at: usize) -> Result<u32> {
	let slice = buf.get(at..at + 4).context("mp4: truncated u32")?;
	Ok(u32::from_be_bytes(slice.try_into()?))
}

fn read_be_u64(buf: &[u8], at: usize) -> Result<u64> {
	let slice = buf.get(at..at + 8).context("mp4: truncated u64")?;
	Ok(u64::from_be_bytes(slice.try_into()?))
}

fn rescale_ms(value: u64, timescale: u32) -> u64 {
	if timescale == 1000 { value } else { value.saturating_mul(1000).div_ceil(timescale as u64) }
}

impl AudioTrack {
	/// Reads the `soun` track and its raw sample bytes from an MP4/M4A written by ffmpeg.
	pub(crate) fn from_mp4(path: &Path) -> Result<AudioTrack> {
		let file = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
		let (_, _, moov) = mp4_boxes(&file).find(|(kind, _, _)| kind == b"moov").context("mp4 audio: no moov")?;
		let (_, _, mvhd) = mp4_boxes(moov).find(|(kind, _, _)| kind == b"mvhd").context("mp4 audio: no mvhd")?;
		let mvhd_ver = *mvhd.first().context("mp4 audio: empty mvhd")?;
		let mvhd_timescale = match mvhd_ver {
			0 => read_be_u32(mvhd, 12)?,
			1 => read_be_u32(mvhd, 20)?,
			other => bail!("mp4 audio: unsupported mvhd version {other}"),
		};
		if mvhd_timescale == 0 {
			bail!("mp4 audio: zero mvhd timescale");
		}
		let mut found_trak = None;
		for (kind, _, trak) in mp4_boxes(moov) {
			if &kind != b"trak" {
				continue;
			}
			let is_sound = mp4_boxes(trak)
				.find(|(k, _, _)| k == b"mdia")
				.and_then(|(_, _, mdia)| mp4_boxes(mdia).find(|(k, _, _)| k == b"hdlr"))
				.is_some_and(|(_, _, hdlr)| hdlr.get(8..12) == Some(b"soun"));
			if is_sound {
				found_trak = Some(trak);
				break;
			}
		}
		let trak = found_trak.context("mp4 audio: no soun track")?;

		// Patch tkhd track_id -> 2 and rescale duration to 1,000 Hz if needed
		let (_, tkhd_raw, tkhd_body) = mp4_boxes(trak).find(|(k, _, _)| k == b"tkhd").context("mp4 audio: no tkhd")?;
		let tkhd_hdr = tkhd_raw.len() - tkhd_body.len();
		let mut tkhd = tkhd_raw.to_vec();
		let tkhd_ver = *tkhd_body.first().context("mp4 audio: empty tkhd")?;
		let duration_ms = match tkhd_ver {
			0 => {
				let dur = rescale_ms(read_be_u32(tkhd_body, 20)? as u64, mvhd_timescale);
				tkhd[tkhd_hdr + 12..tkhd_hdr + 16].copy_from_slice(&2u32.to_be_bytes());
				tkhd[tkhd_hdr + 20..tkhd_hdr + 24].copy_from_slice(&(dur as u32).to_be_bytes());
				dur as u32
			}
			1 => {
				let dur = rescale_ms(read_be_u64(tkhd_body, 28)?, mvhd_timescale);
				tkhd[tkhd_hdr + 20..tkhd_hdr + 24].copy_from_slice(&2u32.to_be_bytes());
				tkhd[tkhd_hdr + 28..tkhd_hdr + 36].copy_from_slice(&dur.to_be_bytes());
				dur.min(u32::MAX as u64) as u32
			}
			other => bail!("mp4 audio: unsupported tkhd version {other}"),
		};

		// Keep edts verbatim at 1,000 Hz, or rescale elst segment durations if mvhd timescale differed
		let edts = match mp4_boxes(trak).find(|(k, _, _)| k == b"edts") {
			Some((_, edts_raw, edts_body)) if mvhd_timescale == 1000 => {
				let _ = edts_body;
				edts_raw.to_vec()
			}
			Some((_, _, edts_body)) => {
				let (_, elst_raw, elst_body) = mp4_boxes(edts_body).find(|(k, _, _)| k == b"elst").context("mp4 audio: edts without elst")?;
				let elst_hdr = elst_raw.len() - elst_body.len();
				let mut elst = elst_raw.to_vec();
				let ver = *elst_body.first().context("mp4 audio: empty elst")?;
				let count = read_be_u32(elst_body, 4)? as usize;
				for i in 0..count {
					match ver {
						0 => {
							let off = 8 + i * 12;
							let seg = rescale_ms(read_be_u32(elst_body, off)? as u64, mvhd_timescale) as u32;
							elst[elst_hdr + off..elst_hdr + off + 4].copy_from_slice(&seg.to_be_bytes());
						}
						1 => {
							let off = 8 + i * 20;
							let seg = rescale_ms(read_be_u64(elst_body, off)?, mvhd_timescale);
							elst[elst_hdr + off..elst_hdr + off + 8].copy_from_slice(&seg.to_be_bytes());
						}
						other => bail!("mp4 audio: unsupported elst version {other}"),
					}
				}
				boxed(b"edts", &elst)
			}
			None => Vec::new(),
		};

		let (_, _, mdia) = mp4_boxes(trak).find(|(k, _, _)| k == b"mdia").context("mp4 audio: no mdia")?;
		let mdhd = mp4_boxes(mdia).find(|(k, _, _)| k == b"mdhd").context("mp4 audio: no mdhd")?.1.to_vec();
		let hdlr = mp4_boxes(mdia).find(|(k, _, _)| k == b"hdlr").context("mp4 audio: no hdlr")?.1.to_vec();
		let (_, _, minf) = mp4_boxes(mdia).find(|(k, _, _)| k == b"minf").context("mp4 audio: no minf")?;
		let smhd = mp4_boxes(minf).find(|(k, _, _)| k == b"smhd").context("mp4 audio: no smhd")?.1.to_vec();
		let dinf = mp4_boxes(minf).find(|(k, _, _)| k == b"dinf").context("mp4 audio: no dinf")?.1.to_vec();
		let (_, _, stbl) = mp4_boxes(minf).find(|(k, _, _)| k == b"stbl").context("mp4 audio: no stbl")?;

		let mut stsd = None;
		let mut stts = None;
		let mut stsz_raw = None;
		let mut stsz_body = None;
		let mut stsc_body = None;
		let mut chunk_offsets: Option<Vec<u64>> = None;
		let mut extra_stbl = Vec::new();
		for (kind, full_box, body) in mp4_boxes(stbl) {
			match &kind {
				b"stsd" => stsd = Some(full_box.to_vec()),
				b"stts" => stts = Some(full_box.to_vec()),
				b"stsz" => {
					stsz_raw = Some(full_box.to_vec());
					stsz_body = Some(body);
				}
				b"stsc" => stsc_body = Some(body),
				b"stco" => {
					let count = read_be_u32(body, 4)? as usize;
					let mut offsets = Vec::with_capacity(count);
					for i in 0..count {
						offsets.push(read_be_u32(body, 8 + i * 4)? as u64);
					}
					chunk_offsets = Some(offsets);
				}
				b"co64" => {
					let count = read_be_u32(body, 4)? as usize;
					let mut offsets = Vec::with_capacity(count);
					for i in 0..count {
						offsets.push(read_be_u64(body, 8 + i * 8)?);
					}
					chunk_offsets = Some(offsets);
				}
				b"sgpd" | b"sbgp" => extra_stbl.extend_from_slice(full_box),
				_ => {}
			}
		}

		let stsd = stsd.context("mp4 audio: no stsd")?;
		let stts = stts.context("mp4 audio: no stts")?;
		let stsz = stsz_raw.context("mp4 audio: no stsz")?;
		let stsz_body = stsz_body.context("mp4 audio: no stsz")?;
		let stsc_body = stsc_body.context("mp4 audio: no stsc")?;
		let chunk_offsets = chunk_offsets.context("mp4 audio: no stco/co64")?;

		let uniform_size = read_be_u32(stsz_body, 4)?;
		let sample_count = read_be_u32(stsz_body, 8)?;
		let mut sizes = Vec::with_capacity(sample_count as usize);
		if uniform_size > 0 {
			sizes.resize(sample_count as usize, uniform_size);
		} else {
			for i in 0..sample_count as usize {
				sizes.push(read_be_u32(stsz_body, 12 + i * 4)?);
			}
		}
		let total_bytes: usize = sizes.iter().map(|&s| s as usize).sum();

		let stsc_count = read_be_u32(stsc_body, 4)? as usize;
		let mut stsc = Vec::with_capacity(stsc_count);
		for i in 0..stsc_count {
			stsc.push((read_be_u32(stsc_body, 8 + i * 12)?, read_be_u32(stsc_body, 12 + i * 12)?));
		}
		if stsc.is_empty() && sample_count > 0 {
			bail!("mp4 audio: empty stsc");
		}

		// Extract all raw AAC sample bytes into one contiguous block
		let mut samples = Vec::with_capacity(total_bytes);
		let mut sample_index = 0usize;
		let mut stsc_index = 0usize;
		for (chunk_idx, &chunk_offset) in chunk_offsets.iter().enumerate() {
			let chunk_num = chunk_idx as u32 + 1;
			while stsc_index + 1 < stsc.len() && stsc[stsc_index + 1].0 <= chunk_num {
				stsc_index += 1;
			}
			let per_chunk = stsc[stsc_index].1 as usize;
			let end = (sample_index + per_chunk).min(sizes.len());
			let chunk_bytes: usize = sizes[sample_index..end].iter().map(|&s| s as usize).sum();
			let start_off = usize::try_from(chunk_offset).context("mp4 audio: chunk offset overflow")?;
			let slice = file.get(start_off..start_off.checked_add(chunk_bytes).context("mp4 audio: chunk range overflow")?).context("mp4 audio: chunk past EOF")?;
			samples.extend_from_slice(slice);
			sample_index = end;
		}
		if sample_index != sizes.len() || samples.len() != total_bytes {
			bail!("mp4 audio: extracted {sample_index}/{} samples ({}/{total_bytes} bytes)", sizes.len(), samples.len());
		}

		Ok(AudioTrack { duration_ms, tkhd, edts, mdhd, hdlr, smhd, dinf, stsd, stts, stsz, extra_stbl, sample_count, samples })
	}

	fn trak_box(&self, audio_offset: u64) -> Vec<u8> {
		let stsc = full(b"stsc", 0, 0, &be32(&[1, 1, self.sample_count, 1]));
		let chunks = if audio_offset > u32::MAX as u64 {
			full(b"co64", 0, 0, &[&be32(&[1])[..], &audio_offset.to_be_bytes()].concat())
		} else {
			full(b"stco", 0, 0, &be32(&[1, audio_offset as u32]))
		};
		let stbl = boxed(b"stbl", &[self.stsd.as_slice(), &self.stts, &stsc, &self.stsz, &chunks, &self.extra_stbl].concat());
		let minf = boxed(b"minf", &[self.smhd.as_slice(), &self.dinf, &stbl].concat());
		let mdia = boxed(b"mdia", &[self.mdhd.as_slice(), &self.hdlr, &minf].concat());
		boxed(b"trak", &[self.tkhd.as_slice(), &self.edts, &mdia].concat())
	}
}

/// A box: its size and type, then `body`.
fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
	let mut out = Vec::with_capacity(body.len() + 8);
	out.extend_from_slice(&(body.len() as u32 + 8).to_be_bytes());
	out.extend_from_slice(kind);
	out.extend_from_slice(body);
	out
}

/// A full box: version and flags before `body`.
fn full(kind: &[u8; 4], version: u8, flags: u32, body: &[u8]) -> Vec<u8> {
	let mut inner = Vec::with_capacity(body.len() + 4);
	inner.extend_from_slice(&((version as u32) << 24 | flags).to_be_bytes());
	inner.extend_from_slice(body);
	boxed(kind, &inner)
}

/// The unity matrix of mvhd and tkhd.
const MATRIX: [u32; 9] = [0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000];

fn be32(values: &[u32]) -> Vec<u8> {
	values.iter().flat_map(|value| value.to_be_bytes()).collect()
}

/// `fps` as ffmpeg's encoder takes `-framerate` (to three places): a fraction in lowest terms.
pub fn frame_rate(fps: f32) -> (u32, u32) {
	let thousandths = ((fps as f64 * 1000.0).round() as u64).max(1);
	let (mut a, mut b) = (thousandths, 1000u64);
	while b != 0 {
		(a, b) = (b, a % b);
	}
	((thousandths / a) as u32, (1000 / a) as u32)
}

impl Mp4Writer {
	/// Starts `path` for `frames` frames of `width` x `height` at `fps` (a fraction), the stream's SPS
	/// and PPS as given (no lengths), from the encoder `label` names; `reordered`: its frames may come
	/// out of display order ([`Mp4Writer::write_at`]).
	#[allow(clippy::too_many_arguments)]
	pub fn create(path: &Path, width: u32, height: u32, fps: (u32, u32), sps: &[u8], pps: &[u8], frames: usize, label: &'static str, reordered: bool) -> Result<Self> {
		Self::create_inner(path, width, height, fps, sps, pps, frames, label, reordered, None)
	}

	/// Like [`Mp4Writer::create`], reserving room in the leading `moov` slot for an AAC audio track of
	/// `audio_frames` 48 kHz PCM frames ([`Mp4Writer::finish_with_audio`]).
	#[allow(clippy::too_many_arguments)]
	pub(crate) fn create_for_audio(path: &Path, width: u32, height: u32, fps: (u32, u32), sps: &[u8], pps: &[u8], frames: usize, label: &'static str, reordered: bool, audio_frames: usize) -> Result<Self> {
		Self::create_inner(path, width, height, fps, sps, pps, frames, label, reordered, Some(audio_frames))
	}

	#[allow(clippy::too_many_arguments)]
	fn create_inner(path: &Path, width: u32, height: u32, fps: (u32, u32), sps: &[u8], pps: &[u8], frames: usize, label: &'static str, reordered: bool, audio_frames: Option<usize>) -> Result<Self> {
		if sps.len() < 4 || pps.is_empty() {
			bail!("mp4: no SPS or PPS");
		}
		let (numerator, denominator) = fps;
		let mut timescale = numerator.max(1);
		while timescale < 10_000 {
			timescale *= 2;
		}
		let delta = denominator * (timescale / numerator.max(1));
		let file = File::create(path).with_context(|| format!("creating {}", path.display()))?;
		let mut writer = Mp4Writer {
			file: BufWriter::with_capacity(1 << 20, file),
			width,
			height,
			timescale,
			delta,
			sps: sps.to_vec(),
			pps: pps.to_vec(),
			sizes: Vec::with_capacity(frames),
			offsets: Vec::with_capacity(frames),
			keyframes: Vec::new(),
			order: Vec::new(),
			reordered,
			label,
			frames,
			room_at: 0,
			room: 0,
			mdat_at: 0,
			written: 0,
			audio_reserved: audio_frames.is_some(),
		};
		let ftyp = boxed(b"ftyp", b"isom\0\0\x02\0isomiso2avc1mp41");
		writer.file.write_all(&ftyp)?;
		writer.room_at = ftyp.len() as u64;
		writer.room = match audio_frames {
			None => {
				// the index of `frames` frames at the most: 64-bit offsets, a sync sample table (none when every
				// frame is a keyframe) of all but one; and the room for a free box's header after it
				let stss = 16 + 4 * frames as u64;
				let ctts = if reordered { 16 + 8 * frames as u64 } else { 0 };
				writer.moov_with_audio(&vec![0; frames], &vec![u64::MAX; frames], &(1..=frames as u32).collect::<Vec<_>>(), frames, None).len() as u64 + stss + ctts + 8
			}
			Some(pcm_frames) => {
				// Tight faststart room for video (32-bit stco + realistic stss) plus a single-chunk AAC track
				// (549..573 B fixed + 4 B per 1,024-sample AAC frame); overflows (>4 GB co64) fall back cleanly.
				let kf = frames.min(frames / 25 + 8);
				let stss = 16 + 4 * kf as u64;
				let ctts = if reordered { 16 + 8 * frames as u64 } else { 0 };
				let aac_samples = pcm_frames.div_ceil(1024) + 1;
				let audio_trak = 608 + 4 * (aac_samples as u64 + 2);
				writer.moov_with_audio(&vec![0; frames], &vec![0u64; frames], &(1..=frames as u32).collect::<Vec<_>>(), frames, None).len() as u64 + stss + ctts + audio_trak + 8
			}
		};
		writer.file.write_all(&free(writer.room))?;
		writer.mdat_at = writer.room_at + writer.room;
		// the frames' box, 64-bit sized: its size is written at the end
		writer.file.write_all(&[0, 0, 0, 1, b'm', b'd', b'a', b't', 0, 0, 0, 0, 0, 0, 0, 0])?;
		writer.written = writer.mdat_at + 16;
		Ok(writer)
	}

	/// Adds the next frame: its NAL units with 4-byte lengths, in display order.
	pub fn write(&mut self, data: &[u8], keyframe: bool) -> Result<()> {
		self.write_at(data, keyframe, self.sizes.len())
	}

	/// Adds the next frame in decode order, shown as the clip's frame `display` (from 0).
	pub fn write_at(&mut self, data: &[u8], keyframe: bool, display: usize) -> Result<()> {
		if display != self.sizes.len() && !self.reordered {
			bail!("mp4: frame {display} came as number {}: frames out of order", self.sizes.len());
		}
		if display >= self.frames {
			bail!("mp4: a frame shown at {display} of {} frames", self.frames);
		}
		self.order.push(display as u32);
		if self.sizes.len() >= self.frames {
			bail!("mp4: more than the {} frames it was started for", self.frames);
		}
		self.file.write_all(data)?;
		self.offsets.push(self.written);
		self.sizes.push(data.len() as u32);
		if keyframe {
			self.keyframes.push(self.sizes.len() as u32);
		}
		self.written += data.len() as u64;
		Ok(())
	}

	/// Writes the index into its room and the frames' size; the file is complete.
	pub fn finish(self) -> Result<()> {
		if self.sizes.len() != self.frames {
			bail!("mp4: {} frames of the {} it was started for", self.sizes.len(), self.frames);
		}
		let moov = self.moov_with_audio(&self.sizes, &self.offsets, &self.keyframes, self.frames, None);
		if moov.len() as u64 + 8 > self.room {
			if !self.audio_reserved {
				bail!("mp4: an index of {} bytes in room for {}", moov.len(), self.room);
			}
			return self.finish_moov_at_end(&moov);
		}
		self.write_faststart_moov(&moov)
	}

	/// Appends `audio`'s samples to `mdat` and writes both tracks' index into the leading `moov` room,
	/// returning `Ok(true)`. If the combined `moov` exceeds the reserved room (e.g. a >4 GB file needing
	/// `co64`), finishes video-only cleanly and returns `Ok(false)` so the caller can fall back to remux.
	pub(crate) fn finish_with_audio(mut self, audio: &AudioTrack) -> Result<bool> {
		if self.sizes.len() != self.frames {
			bail!("mp4: {} frames of the {} it was started for", self.sizes.len(), self.frames);
		}
		let audio_offset = self.written;
		let moov = self.moov_with_audio(&self.sizes, &self.offsets, &self.keyframes, self.frames, Some((audio, audio_offset)));
		if moov.len() as u64 + 8 > self.room {
			let video_moov = self.moov_with_audio(&self.sizes, &self.offsets, &self.keyframes, self.frames, None);
			if video_moov.len() as u64 + 8 <= self.room {
				self.write_faststart_moov(&video_moov)?;
			} else {
				self.finish_moov_at_end(&video_moov)?;
			}
			return Ok(false);
		}
		self.file.write_all(&audio.samples)?;
		self.written += audio.samples.len() as u64;
		self.write_faststart_moov(&moov)?;
		Ok(true)
	}

	fn write_faststart_moov(mut self, moov: &[u8]) -> Result<()> {
		let mdat = self.written - self.mdat_at;
		self.file.flush()?;
		let file = self.file.get_mut();
		file.seek(SeekFrom::Start(self.room_at))?;
		file.write_all(moov)?;
		file.write_all(&free(self.room - moov.len() as u64))?;
		file.seek(SeekFrom::Start(self.mdat_at + 8))?;
		file.write_all(&mdat.to_be_bytes())?;
		file.flush()?;
		Ok(())
	}

	fn finish_moov_at_end(mut self, moov: &[u8]) -> Result<()> {
		let mdat = self.written - self.mdat_at;
		self.file.write_all(moov)?;
		self.file.flush()?;
		let file = self.file.get_mut();
		file.seek(SeekFrom::Start(self.mdat_at + 8))?;
		file.write_all(&mdat.to_be_bytes())?;
		file.flush()?;
		Ok(())
	}

	/// The index (`moov`) of video frames of these sizes at these offsets with these keyframes, plus an
	/// optional embedded AAC track.
	fn moov_with_audio(&self, sizes: &[u32], offsets: &[u64], keyframes: &[u32], frames: usize, audio: Option<(&AudioTrack, u64)>) -> Vec<u8> {
		let media_duration = frames as u64 * self.delta as u64;
		// the movie in milliseconds, rounded up (as ffmpeg's av_rescale_rnd rounds it up)
		let duration = (media_duration * 1000).div_ceil(self.timescale as u64) as u32;
		let movie_duration = audio.map_or(duration, |(track, _)| duration.max(track.duration_ms));
		let next_track_id = if audio.is_some() { 3 } else { 2 };
		let mut mvhd = be32(&[0, 0, 1000, movie_duration, 0x0001_0000]);
		mvhd.extend_from_slice(&[0x01, 0x00, 0, 0]);
		mvhd.extend_from_slice(&[0; 8]);
		mvhd.extend(be32(&MATRIX));
		mvhd.extend_from_slice(&[0; 24]);
		mvhd.extend(be32(&[next_track_id]));
		let mvhd = full(b"mvhd", 0, 0, &mvhd);

		let mut tkhd = be32(&[0, 0, 1, 0, duration, 0, 0]);
		tkhd.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0]);
		tkhd.extend(be32(&MATRIX));
		tkhd.extend(be32(&[self.width << 16, self.height << 16]));
		let tkhd = full(b"tkhd", 0, 3, &tkhd);
		// frames out of display order: each decoded `delay` frames before the earliest it could be shown,
		// its offset from there to its place, and the edit starting where the first frame shows
		let delay = self.order.iter().enumerate().map(|(index, &display)| (index as u32).saturating_sub(display)).max().unwrap_or(0);
		let ctts = if delay == 0 {
			Vec::new()
		} else {
			let offsets: Vec<u32> = self.order.iter().enumerate().flat_map(|(index, &display)| [1, (display + delay - index as u32) * self.delta]).collect();
			full(b"ctts", 0, 0, &[&be32(&[self.order.len() as u32])[..], &be32(&offsets)].concat())
		};
		let elst = full(b"elst", 0, 0, &be32(&[1, duration, delay * self.delta, 0x0001_0000]));
		let edts = boxed(b"edts", &elst);

		let mut mdhd = be32(&[0, 0, self.timescale, media_duration as u32]);
		// "und"
		mdhd.extend_from_slice(&[0x55, 0xc4, 0, 0]);
		let mdhd = full(b"mdhd", 0, 0, &mdhd);
		let hdlr = full(b"hdlr", 0, 0, b"\0\0\0\0vide\0\0\0\0\0\0\0\0\0\0\0\0VideoHandler\0");

		let vmhd = full(b"vmhd", 0, 1, &[0; 8]);
		let dref = full(b"dref", 0, 0, &[&be32(&[1])[..], &full(b"url ", 0, 1, &[])].concat());
		let dinf = boxed(b"dinf", &dref);

		let stsd = full(b"stsd", 0, 0, &[&be32(&[1])[..], &self.avc1()].concat());
		let stts = full(b"stts", 0, 0, &be32(&[1, frames as u32, self.delta]));
		// every frame a keyframe: no stss (all are sync samples)
		let stss = if keyframes.len() == frames { Vec::new() } else { full(b"stss", 0, 0, &[&be32(&[keyframes.len() as u32])[..], &be32(keyframes)].concat()) };
		// a chunk a frame
		let stsc = full(b"stsc", 0, 0, &be32(&[1, 1, 1, 1]));
		let stsz = full(b"stsz", 0, 0, &[&be32(&[0, frames as u32])[..], &be32(sizes)].concat());
		let wide = offsets.iter().any(|&offset| offset > u32::MAX as u64);
		let chunks = if wide {
			full(b"co64", 0, 0, &[&be32(&[frames as u32])[..], &offsets.iter().flat_map(|offset| offset.to_be_bytes()).collect::<Vec<u8>>()].concat())
		} else {
			full(b"stco", 0, 0, &[&be32(&[frames as u32])[..], &be32(&offsets.iter().map(|&offset| offset as u32).collect::<Vec<u32>>())].concat())
		};
		let stbl = boxed(b"stbl", &[stsd, stts, ctts, stss, stsc, stsz, chunks].concat());
		let minf = boxed(b"minf", &[vmhd, dinf, stbl].concat());
		let mdia = boxed(b"mdia", &[mdhd, hdlr, minf].concat());
		let trak = boxed(b"trak", &[tkhd, edts, mdia].concat());
		let audio_trak = audio.map(|(track, offset)| track.trak_box(offset)).unwrap_or_default();
		boxed(b"moov", &[mvhd, trak, audio_trak].concat())
	}

	/// The sample entry: an `avc1` with its `avcC` (the parameter sets) and `colr`.
	fn avc1(&self) -> Vec<u8> {
		let mut entry = vec![0u8; 6];
		entry.extend_from_slice(&1u16.to_be_bytes());
		entry.extend_from_slice(&[0; 16]);
		entry.extend_from_slice(&(self.width as u16).to_be_bytes());
		entry.extend_from_slice(&(self.height as u16).to_be_bytes());
		entry.extend(be32(&[0x0048_0000, 0x0048_0000, 0]));
		entry.extend_from_slice(&1u16.to_be_bytes());
		let mut name = [0u8; 32];
		let label = self.label.as_bytes();
		name[0] = label.len() as u8;
		name[1..=label.len()].copy_from_slice(label);
		entry.extend_from_slice(&name);
		entry.extend_from_slice(&[0x00, 0x18, 0xff, 0xff]);
		let mut avcc = vec![1, self.sps[1], self.sps[2], self.sps[3], 0xff, 0xe1];
		avcc.extend_from_slice(&(self.sps.len() as u16).to_be_bytes());
		avcc.extend_from_slice(&self.sps);
		avcc.push(1);
		avcc.extend_from_slice(&(self.pps.len() as u16).to_be_bytes());
		avcc.extend_from_slice(&self.pps);
		// the High profiles' extension (4:2:0, 8 bits, no SPS extensions)
		if matches!(self.sps[1], 100 | 110 | 122 | 144) {
			avcc.extend_from_slice(&[0xfc | 1, 0xf8, 0xf8, 0]);
		}
		entry.extend(boxed(b"avcC", &avcc));
		// BT.709 primaries, the sRGB transfer (13), BT.709 matrix, limited range
		entry.extend(boxed(b"colr", &[b"nclx".as_slice(), &[0, 1, 0, 13, 0, 1, 0]].concat()));
		boxed(b"avc1", &entry)
	}
}

/// A `free` box `size` bytes long (header included; at least 8).
fn free(size: u64) -> Vec<u8> {
	let mut out = vec![0u8; size as usize];
	out[..4].copy_from_slice(&(size as u32).to_be_bytes());
	out[4..8].copy_from_slice(b"free");
	out
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn rates_are_ffmpegs_fractions() {
		assert_eq!(frame_rate(30.0), (30, 1));
		assert_eq!(frame_rate(29.97), (2997, 100));
		assert_eq!(frame_rate(12.5), (25, 2));
		assert_eq!(frame_rate(60.0), (60, 1));
	}

	#[test]
	fn an_mp4_holds_its_frames_and_index() {
		let dir = std::env::temp_dir().join(format!("r-object-mp4-test-{}", std::process::id()));
		std::fs::create_dir_all(&dir).unwrap();
		let path = dir.join("clip.mp4");
		let sps = [0x67, 0x42, 0xc0, 0x1e, 0xda];
		let pps = [0x68, 0xce, 0x0f, 0xc8];
		let mut writer = Mp4Writer::create(&path, 64, 48, (30, 1), &sps, &pps, 3, "r-object x264", false).unwrap();
		for (index, size) in [10usize, 20, 30].into_iter().enumerate() {
			writer.write(&vec![index as u8 + 1; size], index == 0).unwrap();
		}
		writer.finish().unwrap();
		let bytes = std::fs::read(&path).unwrap();
		// ftyp, moov, free, mdat in that order; the mdat's 64-bit size covers its frames
		let mut offset = 0usize;
		let mut kinds = Vec::new();
		while offset < bytes.len() {
			let mut size = u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap()) as u64;
			let kind = String::from_utf8_lossy(&bytes[offset + 4..offset + 8]).into_owned();
			if size == 1 {
				size = u64::from_be_bytes(bytes[offset + 8..offset + 16].try_into().unwrap());
				assert_eq!(size, 16 + 60);
			}
			kinds.push(kind);
			offset += size as usize;
		}
		assert_eq!(kinds, ["ftyp", "moov", "free", "mdat"]);
		assert_eq!(offset, bytes.len());
		let find = |kind: &str| bytes.windows(4).position(|window| window == kind.as_bytes());
		for kind in ["mvhd", "tkhd", "elst", "mdhd", "hdlr", "avcC", "colr", "stts", "stss", "stsz", "stco"] {
			assert!(find(kind).is_some(), "{kind}");
		}
		// the frames where the index says
		let stco = find("stco").unwrap();
		let first = u32::from_be_bytes(bytes[stco + 12..stco + 16].try_into().unwrap()) as usize;
		assert_eq!(&bytes[first..first + 10], &[1u8; 10]);
		assert!(find("ctts").is_none(), "frames in display order have no composition offsets");
		assert!(Mp4Writer::create(&path, 64, 48, (30, 1), &sps, &pps, 1, "r-object x264", false).unwrap().finish().is_err(), "a frame short");
		// decoded I P B B, shown I B B P: each frame's offset from its decode time, the edit a frame in
		let mut writer = Mp4Writer::create(&path, 64, 48, (30, 1), &sps, &pps, 4, "r-object nvenc", true).unwrap();
		for (index, display) in [0usize, 3, 1, 2].into_iter().enumerate() {
			writer.write_at(&[index as u8; 8], index == 0, display).unwrap();
		}
		writer.finish().unwrap();
		let bytes = std::fs::read(&path).unwrap();
		let at = |kind: &str| bytes.windows(4).position(|window| window == kind.as_bytes()).unwrap();
		let word = |offset: usize| u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap());
		let ctts = at("ctts");
		assert_eq!(word(ctts + 8), 4);
		assert_eq!([word(ctts + 16), word(ctts + 24), word(ctts + 32), word(ctts + 40)], [512, 3 * 512, 0, 0]);
		assert_eq!(word(at("elst") + 16), 512, "the edit starts at the first frame shown");
		let mut writer = Mp4Writer::create(&path, 64, 48, (30, 1), &sps, &pps, 2, "r-object x264", false).unwrap();
		assert!(writer.write_at(&[0; 8], true, 1).is_err(), "out of order where none was said");
		std::fs::remove_dir_all(&dir).unwrap();
	}

	#[test]
	fn an_mp4_embeds_an_aac_track_directly() {
		let Some(ffmpeg) = crate::video::find_ffmpeg() else {
			eprintln!("skipped: no ffmpeg");
			return;
		};
		let dir = std::env::temp_dir().join(format!("r-object-mp4-audio-test-{}", std::process::id()));
		std::fs::create_dir_all(&dir).unwrap();
		let m4a = dir.join("audio.m4a");
		let status = std::process::Command::new(&ffmpeg)
			.args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "sine=f=440:r=48000:d=0.5", "-ac", "2", "-c:a", "aac", "-b:a", "128k", "-f", "mp4"])
			.arg(&m4a)
			.status()
			.unwrap();
		assert!(status.success());
		let audio = AudioTrack::from_mp4(&m4a).unwrap();
		assert!(audio.sample_count >= 24 && !audio.samples.is_empty());

		let path = dir.join("clip.mp4");
		let sps = [0x67, 0x42, 0xc0, 0x1e, 0xda];
		let pps = [0x68, 0xce, 0x0f, 0xc8];
		let mut writer = Mp4Writer::create_for_audio(&path, 64, 48, (30, 1), &sps, &pps, 15, "r-object x264", false, 24_000).unwrap();
		for index in 0..15usize {
			writer.write(&[index as u8 + 1; 16], index == 0).unwrap();
		}
		assert!(writer.finish_with_audio(&audio).unwrap(), "AAC track fits in faststart room");
		assert_eq!(crate::audio::tracks_in(&path, "mp4").unwrap(), (1, 1));
		// Check top-level layout: ftyp, moov, free, mdat
		let bytes = std::fs::read(&path).unwrap();
		let kinds: Vec<[u8; 4]> = mp4_boxes(&bytes).map(|(kind, _, _)| kind).collect();
		assert_eq!(kinds, [*b"ftyp", *b"moov", *b"free", *b"mdat"]);
		// Room too small falls back cleanly without error
		let fallback = dir.join("fallback.mp4");
		let mut writer = Mp4Writer::create_for_audio(&fallback, 64, 48, (30, 1), &sps, &pps, 15, "r-object x264", false, 0).unwrap();
		writer.room = 64;
		for index in 0..15usize {
			writer.write(&[index as u8 + 1; 16], index == 0).unwrap();
		}
		assert!(!writer.finish_with_audio(&audio).unwrap(), "overflow returns false for remux fallback");
		assert_eq!(crate::audio::tracks_in(&fallback, "mp4").unwrap(), (1, 0));
		std::fs::remove_dir_all(&dir).unwrap();
	}
}
