//! r-object's animated PNG (`r-object video --format apng`): each frame after the first holds only the rectangle
//! of pixels that changed since the frame before, and frames are packed side by side on the thread pool
//! and written in their order.
//!
//! The png crate's animated writer took every frame whole and packed it on the thread that feeds it, one
//! after the other. A decoder shows the same pixels either way: a frame's rectangle replaces the canvas
//! there (`APNG_BLEND_OP_SOURCE`) and the rest of the canvas stays (`APNG_DISPOSE_OP_NONE`). A frame that
//! changes nothing is one pixel, as a frame must hold at least that.
//!
//! Each frame's data is the image data of a PNG of its rectangle alone, packed as [`crate::output::encode_png`]
//! packs a still (fdeflate, adaptive filter: the settings the animated writer had), in one `fdAT` chunk, so
//! its sequence numbers are known before it is packed: frame n's `fcTL` is 2n - 1 and its `fdAT` 2n.

use std::collections::VecDeque;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::mpsc::{Receiver, sync_channel};

use anyhow::{Context, Result, bail};

/// Frames packed at once: with those waiting to be written, the most whose changed pixels are held (four
/// whole 1080p frames at most, 33 MB).
const AT_ONCE: usize = 4;

/// The rectangle of a frame that changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Area {
	pub x: usize,
	pub y: usize,
	pub width: usize,
	pub height: usize,
}

/// What a clip's frames came to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Written {
	pub frames: u32,
	/// The pixels its frames hold, of `frames` times the canvas
	pub pixels: u64,
}

pub(crate) struct Writer {
	file: BufWriter<std::fs::File>,
	width: u32,
	height: u32,
	/// The frames announced in the header
	frames: u32,
	/// A frame's time, as a fraction of a second
	delay: (u16, u16),
	/// The canvas after the last frame taken
	previous: Vec<u8>,
	written: Written,
	/// The frames being packed, in their order
	packing: VecDeque<Receiver<Result<Vec<u8>>>>,
	at_once: usize,
}

impl Writer {
	/// Starts the file at `path`: `frames` frames of `width` x `height`, each shown `delay.0 / delay.1`
	/// seconds, looping for ever.
	pub(crate) fn create(path: &Path, (width, height): (u32, u32), frames: u32, delay: (u16, u16)) -> Result<Self> {
		if width == 0 || height == 0 || frames == 0 {
			bail!("an animated PNG of {width} x {height} and {frames} frames");
		}
		let file = std::fs::File::create(path).with_context(|| format!("creating {}", path.display()))?;
		let mut file = BufWriter::with_capacity(1 << 20, file);
		file.write_all(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a])?;
		// RGBA, 8 bits a channel, no interlace
		let mut header = Vec::with_capacity(13);
		header.extend_from_slice(&width.to_be_bytes());
		header.extend_from_slice(&height.to_be_bytes());
		header.extend_from_slice(&[8, 6, 0, 0, 0]);
		let mut start = Vec::new();
		chunk(&mut start, b"IHDR", &header);
		let mut animation = Vec::with_capacity(8);
		animation.extend_from_slice(&frames.to_be_bytes());
		animation.extend_from_slice(&0u32.to_be_bytes());
		chunk(&mut start, b"acTL", &animation);
		file.write_all(&start)?;
		Ok(Self { file, width, height, frames, delay, previous: Vec::new(), written: Written::default(), packing: VecDeque::new(), at_once: AT_ONCE.min(rayon::current_num_threads().max(1)) })
	}

	/// The next frame's pixels (RGBA, the canvas's size): what changed of them since the frame before goes
	/// to the thread pool to be packed, and the frames packed before it are written as room is needed.
	pub(crate) fn write(&mut self, rgba: &[u8]) -> Result<()> {
		let (width, height) = (self.width as usize, self.height as usize);
		if rgba.len() != width * height * 4 {
			bail!("an animated PNG's frame of {} bytes, {width} x {height} takes {}", rgba.len(), width * height * 4);
		}
		let index = self.written.frames;
		if index >= self.frames {
			bail!("an animated PNG of {} frames was given one more", self.frames);
		}
		// publish finished frames before allocating the next dirty rectangle so at most `at_once`
		// frame buffers coexist in memory at peak
		while self.packing.len() >= self.at_once {
			self.publish()?;
		}
		let (area, pixels) = if index == 0 {
			self.previous = rgba.to_vec();
			(Area { x: 0, y: 0, width, height }, rgba.to_vec())
		} else {
			let area = changed(&self.previous, rgba, width, height).unwrap_or(Area { x: 0, y: 0, width: 1, height: 1 });
			let mut pixels = Vec::with_capacity(area.width * area.height * 4);
			for row in area.y..area.y + area.height {
				let span = (row * width + area.x) * 4..(row * width + area.x + area.width) * 4;
				pixels.extend_from_slice(&rgba[span.clone()]);
				self.previous[span.clone()].copy_from_slice(&rgba[span]);
			}
			(area, pixels)
		};
		self.written.frames += 1;
		self.written.pixels += (area.width * area.height) as u64;
		let (send, receive) = sync_channel(1);
		let delay = self.delay;
		rayon::spawn(move || {
			let _ = send.send(frame(index, area, &pixels, delay));
		});
		self.packing.push_back(receive);
		Ok(())
	}

	/// Writes the earliest frame being packed, once it is.
	fn publish(&mut self) -> Result<()> {
		let Some(next) = self.packing.pop_front() else { return Ok(()) };
		let chunks = next.recv().context("an animated PNG's frame was not packed")??;
		self.file.write_all(&chunks)?;
		Ok(())
	}

	/// Writes the frames still being packed and ends the file.
	pub(crate) fn finish(mut self) -> Result<Written> {
		while !self.packing.is_empty() {
			self.publish()?;
		}
		if self.written.frames != self.frames {
			bail!("an animated PNG of {} frames was given {}", self.frames, self.written.frames);
		}
		let mut end = Vec::new();
		chunk(&mut end, b"IEND", &[]);
		self.file.write_all(&end)?;
		self.file.flush()?;
		Ok(self.written)
	}
}

/// The smallest rectangle holding every pixel of `current` that differs from `previous` (two canvases of
/// `width` x `height` RGBA pixels); none when they are the same.
pub(crate) fn changed(previous: &[u8], current: &[u8], width: usize, height: usize) -> Option<Area> {
	let stride = width * 4;
	let row = |y: usize| y * stride..(y + 1) * stride;
	let differs = |y: usize| previous[row(y)] != current[row(y)];
	let top = (0..height).find(|&y| differs(y))?;
	let bottom = (top..height).rev().find(|&y| differs(y)).unwrap_or(top);
	// the leftmost and rightmost pixel that differs in those rows: each row is read only left of the
	// leftmost found so far and right of the rightmost
	let (mut left, mut right) = (width, 0);
	for y in top..=bottom {
		let (old, new) = (&previous[row(y)], &current[row(y)]);
		if let Some(first) = old[..left * 4].as_chunks::<4>().0.iter().zip(new[..left * 4].as_chunks::<4>().0).position(|(old, new)| old != new) {
			left = first;
		}
		let from = (right + 1).min(width);
		if let Some(last) = old[from * 4..].as_chunks::<4>().0.iter().zip(new[from * 4..].as_chunks::<4>().0).rposition(|(old, new)| old != new) {
			right = from + last;
		}
	}
	// (a row that differs holds a pixel that does: `left` is at most `right`)
	Some(Area { x: left, y: top, width: right + 1 - left, height: bottom + 1 - top })
}

/// A frame's chunks: its control chunk (where its rectangle goes, how long it shows; it replaces the canvas
/// there and leaves the rest) and its data, the image data of a PNG of the rectangle.
fn frame(index: u32, area: Area, pixels: &[u8], delay: (u16, u16)) -> Result<Vec<u8>> {
	let png = crate::output::encode_png(area.width as u32, area.height as u32, pixels, true)?;
	let mut data = Vec::with_capacity(png.len());
	if index > 0 {
		data.extend_from_slice(&(2 * index).to_be_bytes());
	}
	let mut at = 8;
	while at + 12 <= png.len() {
		let length = u32::from_be_bytes([png[at], png[at + 1], png[at + 2], png[at + 3]]) as usize;
		let end = at + 8 + length;
		if end + 4 > png.len() {
			bail!("a PNG's chunk runs past its end");
		}
		if &png[at + 4..at + 8] == b"IDAT" {
			data.extend_from_slice(&png[at + 8..end]);
		}
		at = end + 4;
	}
	let mut control = Vec::with_capacity(26);
	control.extend_from_slice(&(if index == 0 { 0 } else { 2 * index - 1 }).to_be_bytes());
	for value in [area.width, area.height, area.x, area.y] {
		control.extend_from_slice(&(value as u32).to_be_bytes());
	}
	control.extend_from_slice(&delay.0.to_be_bytes());
	control.extend_from_slice(&delay.1.to_be_bytes());
	// APNG_DISPOSE_OP_NONE, APNG_BLEND_OP_SOURCE
	control.extend_from_slice(&[0, 0]);
	let mut chunks = Vec::with_capacity(data.len() + 64);
	chunk(&mut chunks, b"fcTL", &control);
	chunk(&mut chunks, if index == 0 { b"IDAT" } else { b"fdAT" }, &data);
	Ok(chunks)
}

/// Appends a PNG chunk: its length, its kind, its data and their checksum.
fn chunk(to: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
	to.extend_from_slice(&(data.len() as u32).to_be_bytes());
	to.extend_from_slice(kind);
	to.extend_from_slice(data);
	let mut checksum = crc32fast::Hasher::new();
	checksum.update(kind);
	checksum.update(data);
	to.extend_from_slice(&checksum.finalize().to_be_bytes());
}

#[cfg(test)]
mod tests {
	use super::*;

	/// An animated PNG's frames as a viewer shows them: each frame's rectangle put on the canvas as its
	/// control chunk says, with every frame's delay.
	#[allow(clippy::type_complexity)]
	fn shown(path: &Path) -> (u32, u32, Vec<(Vec<u8>, (u16, u16))>) {
		let mut reader = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).unwrap())).read_info().unwrap();
		let (width, height) = (reader.info().width, reader.info().height);
		let frames = reader.info().animation_control().expect("an animated PNG").num_frames;
		let mut canvas = vec![0u8; (width * height * 4) as usize];
		let mut out = Vec::new();
		for _ in 0..frames {
			let mut buffer = vec![0u8; reader.output_buffer_size().unwrap()];
			let frame = reader.next_frame(&mut buffer).unwrap();
			let control = *reader.info().frame_control().expect("a frame's control chunk");
			assert_eq!((frame.width, frame.height), (control.width, control.height));
			assert_eq!((control.dispose_op, control.blend_op), (png::DisposeOp::None, png::BlendOp::Source));
			for row in 0..control.height as usize {
				let to = ((control.y_offset as usize + row) * width as usize + control.x_offset as usize) * 4;
				let from = row * control.width as usize * 4;
				canvas[to..to + control.width as usize * 4].copy_from_slice(&buffer[from..from + control.width as usize * 4]);
			}
			out.push((canvas.clone(), (control.delay_num, control.delay_den)));
		}
		(width, height, out)
	}

	/// A clip's frames: a noisy background, a block that moves, frames that repeat, a frame that changes
	/// one pixel and one that changes all.
	fn clip(width: usize, height: usize) -> Vec<Vec<u8>> {
		let mut state = 0x2545f4914f6cdd1du64;
		let mut noise = || {
			state ^= state << 13;
			state ^= state >> 7;
			state ^= state << 17;
			(state >> 32) as u8
		};
		let background: Vec<u8> = (0..width * height * 4).map(|_| noise()).collect();
		let mut frames = Vec::new();
		for index in 0..14usize {
			let mut frame = frames.last().cloned().unwrap_or_else(|| background.clone());
			match index {
				// the same pixels again
				3 | 4 | 9 => {}
				// one pixel, in the last row and column
				5 => frame[(height * width - 1) * 4 + 1] ^= 0x40,
				// every pixel
				8 => frame.iter_mut().for_each(|value| *value = value.wrapping_add(17)),
				// a block that moves across, its alpha changing too
				_ => {
					frame.copy_from_slice(&background);
					for y in 5..12 {
						for x in index * 3..index * 3 + 9 {
							frame[(y * width + x) * 4..(y * width + x) * 4 + 4].copy_from_slice(&[255, index as u8 * 9, 0, 128 + index as u8]);
						}
					}
				}
			}
			frames.push(frame);
		}
		frames
	}

	/// The frames r-object's animated PNG shows are the frames it was given, pixel for pixel, as the png crate's
	/// writer of whole frames shows them, in fewer bytes: what a frame keeps of the one before is not
	/// stored again.
	#[test]
	fn an_animated_png_shows_the_frames_whole_frames_do() {
		let dir = std::env::temp_dir().join(format!("r-object-apng-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&dir);
		std::fs::create_dir_all(&dir).unwrap();
		let (width, height) = (61usize, 23usize);
		let frames = clip(width, height);
		let delay = (100u16, 3000u16);
		// whole frames, as before
		let whole = dir.join("whole.png");
		{
			let mut encoder = png::Encoder::new(BufWriter::new(std::fs::File::create(&whole).unwrap()), width as u32, height as u32);
			encoder.set_color(png::ColorType::Rgba);
			encoder.set_depth(png::BitDepth::Eight);
			encoder.set_compression(png::Compression::Fast);
			encoder.set_animated(frames.len() as u32, 0).unwrap();
			encoder.set_frame_delay(delay.0, delay.1).unwrap();
			let mut writer = encoder.write_header().unwrap();
			for frame in &frames {
				writer.write_image_data(frame).unwrap();
			}
			writer.finish().unwrap();
		}
		let changed_only = dir.join("changed.png");
		let mut writer = Writer::create(&changed_only, (width as u32, height as u32), frames.len() as u32, delay).unwrap();
		for frame in &frames {
			writer.write(frame).unwrap();
		}
		let written = writer.finish().unwrap();
		let (before, after) = (shown(&whole), shown(&changed_only));
		assert_eq!((after.0, after.1, after.2.len()), (width as u32, height as u32, frames.len()));
		for (index, frame) in frames.iter().enumerate() {
			assert!(after.2[index].0 == *frame, "frame {index} shows other pixels than it was given");
			assert!(after.2[index].0 == before.2[index].0, "frame {index} differs from the whole frames' file");
			assert_eq!(after.2[index].1, before.2[index].1, "frame {index}'s delay");
		}
		// the first frame whole, the moving block's frames their two blocks' box, a repeat one pixel
		assert_eq!(written.frames, frames.len() as u32);
		assert!(written.pixels < (frames.len() * width * height) as u64 / 3, "{} pixels stored of {}", written.pixels, frames.len() * width * height);
		let (whole_bytes, changed_bytes) = (std::fs::metadata(&whole).unwrap().len(), std::fs::metadata(&changed_only).unwrap().len());
		assert!(changed_bytes * 2 < whole_bytes, "{changed_bytes} bytes against the whole frames' {whole_bytes}");
		// the png crate reads it as a still too: its first frame
		let (still_width, still_height, still) = crate::output::decode_png(&changed_only).unwrap();
		assert!((still_width, still_height) == (width as u32, height as u32) && still == frames[0]);
		// a frame too many, a frame too few
		let mut writer = Writer::create(&dir.join("short.png"), (2, 2), 2, delay).unwrap();
		writer.write(&[1; 16]).unwrap();
		assert!(writer.finish().is_err(), "one frame of two is no file");
		let mut writer = Writer::create(&dir.join("long.png"), (2, 2), 1, delay).unwrap();
		writer.write(&[1; 16]).unwrap();
		assert!(writer.write(&[2; 16]).is_err() && writer.write(&[1; 12]).is_err());
		let _ = std::fs::remove_dir_all(&dir);
	}

	/// The changed rectangle is the smallest that holds every pixel that differs.
	#[test]
	fn the_changed_rectangle_holds_every_pixel_that_differs() {
		let (width, height) = (9usize, 7usize);
		let previous = vec![7u8; width * height * 4];
		assert_eq!(changed(&previous, &previous, width, height), None);
		let mut state = 88172645463325252u64;
		let mut next = |below: usize| {
			state ^= state << 13;
			state ^= state >> 7;
			state ^= state << 17;
			(state >> 33) as usize % below
		};
		for _ in 0..2000 {
			let mut current = previous.clone();
			let (mut low, mut high) = ((width, height), (0, 0));
			for _ in 0..1 + next(4) {
				let (x, y, channel) = (next(width), next(height), next(4));
				current[(y * width + x) * 4 + channel] = 9;
				low = (low.0.min(x), low.1.min(y));
				high = (high.0.max(x), high.1.max(y));
			}
			assert_eq!(changed(&previous, &current, width, height), Some(Area { x: low.0, y: low.1, width: high.0 + 1 - low.0, height: high.1 + 1 - low.1 }));
		}
	}
}
