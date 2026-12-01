//! BC4 / BC5 encoding of RGBA8 images, for single- and two-channel data maps (roughness, metalness,
//! normal maps) kept compressed on the GPU: 8x and 4x smaller than RGBA8 at an error of at most
//! (max - min) / 14 per block, which smooth data maps barely show.
//!
//! Sequential on purpose: callers encode many textures in parallel already, often inside a cache's
//! one-time initialiser, where nested work stealing could pick up a task waiting on that same
//! initialiser.

use crate::{Image, PixelFormat};

/// Fixed-point reciprocals `((1 << 24) / (2 * r)) + 1` for `r in 1..=255`.
/// For every `1 <= r <= 255` and `0 <= d <= r`, `(d * 14 * RECIP[r] + r * RECIP[r]) >> 24` equals
/// `(((d as f32) / (r as f32)) * 7.0).round() as usize` with zero mismatches across all 32,896 pairs.
const RECIP: [u32; 256] = {
	let mut table = [0u32; 256];
	let mut r = 1usize;
	while r < 256 {
		table[r] = ((1u32 << 24) / (2 * r as u32)) + 1;
		r += 1;
	}
	table
};

/// One BC4 block of a channel's 16 values (row-major 4x4): the 8-value mode with the block's
/// extremes as endpoints, every value at its nearest palette entry.
#[inline]
fn bc4_block(values: &[u8; 16]) -> [u8; 8] {
	let mut low = u8::MAX;
	let mut high = u8::MIN;
	for &value in values {
		low = low.min(value);
		high = high.max(value);
	}
	let mut block = [0u8; 8];
	block[0] = high;
	block[1] = low;
	if high == low {
		return block;
	}
	// palette index for each step from high (0) to low (1), the 8-value mode's order
	const ORDER: [u64; 8] = [0, 2, 3, 4, 5, 6, 7, 1];
	let r = (high - low) as u32;
	let recip = RECIP[r as usize];
	let step_mul = 14 * recip;
	let bias = r * recip;
	let mut indices = 0u64;
	for (texel, &value) in values.iter().enumerate() {
		let d = (high - value) as u32;
		let step = ((d * step_mul + bias) >> 24) as usize;
		indices |= ORDER[step] << (3 * texel);
	}
	block[2..8].copy_from_slice(&indices.to_le_bytes()[..6]);
	block
}

/// One level of RGBA8 texels as BC4 (red channel) blocks.
fn encode_level_bc4(rgba: &[u8], width: u32, height: u32) -> Vec<u8> {
	let (w, h) = (width as usize, height as usize);
	let (bw, bh) = (w.div_ceil(4).max(1), h.div_ceil(4).max(1));
	let mut out = vec![0u8; bw * bh * 8];
	let row_stride = w * 4;
	for (by, dst_row) in out.chunks_exact_mut(bw * 8).enumerate() {
		let y0 = by * 4;
		if y0 + 4 <= h && w >= 4 {
			let full_bx = w / 4;
			let r0 = &rgba[y0 * row_stride..(y0 + 1) * row_stride];
			let r1 = &rgba[(y0 + 1) * row_stride..(y0 + 2) * row_stride];
			let r2 = &rgba[(y0 + 2) * row_stride..(y0 + 3) * row_stride];
			let r3 = &rgba[(y0 + 3) * row_stride..(y0 + 4) * row_stride];
			for bx in 0..full_bx {
				let x = bx * 16;
				let p0 = &r0[x..x + 16];
				let p1 = &r1[x..x + 16];
				let p2 = &r2[x..x + 16];
				let p3 = &r3[x..x + 16];
				let values = [p0[0], p0[4], p0[8], p0[12], p1[0], p1[4], p1[8], p1[12], p2[0], p2[4], p2[8], p2[12], p3[0], p3[4], p3[8], p3[12]];
				dst_row[bx * 8..bx * 8 + 8].copy_from_slice(&bc4_block(&values));
			}
			for bx in full_bx..bw {
				let mut values = [0u8; 16];
				for (texel, value) in values.iter_mut().enumerate() {
					let x = (bx * 4 + (texel & 3)).min(w - 1);
					let y = y0 + (texel >> 2);
					*value = rgba[(y * w + x) * 4];
				}
				dst_row[bx * 8..bx * 8 + 8].copy_from_slice(&bc4_block(&values));
			}
		} else {
			for bx in 0..bw {
				let mut values = [0u8; 16];
				for (texel, value) in values.iter_mut().enumerate() {
					let x = (bx * 4 + (texel & 3)).min(w - 1);
					let y = (y0 + (texel >> 2)).min(h - 1);
					*value = rgba[(y * w + x) * 4];
				}
				dst_row[bx * 8..bx * 8 + 8].copy_from_slice(&bc4_block(&values));
			}
		}
	}
	out
}

/// One level of RGBA8 texels as BC5 (red and green channels) blocks.
fn encode_level_bc5(rgba: &[u8], width: u32, height: u32) -> Vec<u8> {
	let (w, h) = (width as usize, height as usize);
	let (bw, bh) = (w.div_ceil(4).max(1), h.div_ceil(4).max(1));
	let mut out = vec![0u8; bw * bh * 16];
	let row_stride = w * 4;
	for (by, dst_row) in out.chunks_exact_mut(bw * 16).enumerate() {
		let y0 = by * 4;
		if y0 + 4 <= h && w >= 4 {
			let full_bx = w / 4;
			let r0 = &rgba[y0 * row_stride..(y0 + 1) * row_stride];
			let r1 = &rgba[(y0 + 1) * row_stride..(y0 + 2) * row_stride];
			let r2 = &rgba[(y0 + 2) * row_stride..(y0 + 3) * row_stride];
			let r3 = &rgba[(y0 + 3) * row_stride..(y0 + 4) * row_stride];
			for bx in 0..full_bx {
				let x = bx * 16;
				let p0 = &r0[x..x + 16];
				let p1 = &r1[x..x + 16];
				let p2 = &r2[x..x + 16];
				let p3 = &r3[x..x + 16];
				let red = [p0[0], p0[4], p0[8], p0[12], p1[0], p1[4], p1[8], p1[12], p2[0], p2[4], p2[8], p2[12], p3[0], p3[4], p3[8], p3[12]];
				let green = [p0[1], p0[5], p0[9], p0[13], p1[1], p1[5], p1[9], p1[13], p2[1], p2[5], p2[9], p2[13], p3[1], p3[5], p3[9], p3[13]];
				let offset = bx * 16;
				dst_row[offset..offset + 8].copy_from_slice(&bc4_block(&red));
				dst_row[offset + 8..offset + 16].copy_from_slice(&bc4_block(&green));
			}
			for bx in full_bx..bw {
				let mut red = [0u8; 16];
				let mut green = [0u8; 16];
				for texel in 0..16 {
					let x = (bx * 4 + (texel & 3)).min(w - 1);
					let y = y0 + (texel >> 2);
					let base = (y * w + x) * 4;
					red[texel] = rgba[base];
					green[texel] = rgba[base + 1];
				}
				let offset = bx * 16;
				dst_row[offset..offset + 8].copy_from_slice(&bc4_block(&red));
				dst_row[offset + 8..offset + 16].copy_from_slice(&bc4_block(&green));
			}
		} else {
			for bx in 0..bw {
				let mut red = [0u8; 16];
				let mut green = [0u8; 16];
				for texel in 0..16 {
					let x = (bx * 4 + (texel & 3)).min(w - 1);
					let y = (y0 + (texel >> 2)).min(h - 1);
					let base = (y * w + x) * 4;
					red[texel] = rgba[base];
					green[texel] = rgba[base + 1];
				}
				let offset = bx * 16;
				dst_row[offset..offset + 8].copy_from_slice(&bc4_block(&red));
				dst_row[offset + 8..offset + 16].copy_from_slice(&bc4_block(&green));
			}
		}
	}
	out
}

/// An RGBA8 image (all its levels) as BC4 of its red channel, or `None` when the image is not
/// RGBA8 or its size is not a multiple of 4 (GPUs need whole blocks at level 0).
pub fn encode_bc4(image: &Image) -> Option<Image> {
	encode(image, PixelFormat::Bc4, encode_level_bc4)
}

/// An RGBA8 image (all its levels) as BC5 of its red and green channels (a normal map's X and Y;
/// Z is reconstructed when sampling), or `None` as for [`encode_bc4`].
pub fn encode_bc5(image: &Image) -> Option<Image> {
	encode(image, PixelFormat::Bc5, encode_level_bc5)
}

fn encode(image: &Image, format: PixelFormat, encode_level: fn(&[u8], u32, u32) -> Vec<u8>) -> Option<Image> {
	if image.format != PixelFormat::Rgba8 || image.width % 4 != 0 || image.height % 4 != 0 || image.layers != 1 || image.depth > 1 {
		return None;
	}
	let levels = image
		.levels
		.iter()
		.enumerate()
		.map(|(level, data)| {
			let (width, height) = ((image.width >> level).max(1), (image.height >> level).max(1));
			encode_level(data, width, height)
		})
		.collect();
	Some(Image { format, levels, has_alpha: false, srgb: Some(false), dxt5nm: false, ..image.clone_without_levels() })
}

#[cfg(test)]
mod tests {
	use super::*;

	fn bc4_block_ref(values: &[u8; 16]) -> [u8; 8] {
		let (low, high) = values.iter().fold((u8::MAX, u8::MIN), |(low, high), &value| (low.min(value), high.max(value)));
		let mut block = [0u8; 8];
		block[0] = high;
		block[1] = low;
		if high == low {
			return block;
		}
		const ORDER: [u64; 8] = [0, 2, 3, 4, 5, 6, 7, 1];
		let range = (high - low) as f32;
		let mut indices = 0u64;
		for (texel, &value) in values.iter().enumerate() {
			let step = (((high - value) as f32 / range) * 7.0).round() as usize;
			indices |= ORDER[step.min(7)] << (3 * texel);
		}
		block[2..8].copy_from_slice(&indices.to_le_bytes()[..6]);
		block
	}

	fn encode_level_ref(rgba: &[u8], width: u32, height: u32, channels: &[usize]) -> Vec<u8> {
		let (w, h) = (width as usize, height as usize);
		let (bw, bh) = (w.div_ceil(4).max(1), h.div_ceil(4).max(1));
		let block_bytes = 8 * channels.len();
		let mut out = vec![0u8; bw * bh * block_bytes];
		out.chunks_mut(bw * block_bytes).enumerate().for_each(|(by, row)| {
			for bx in 0..bw {
				for (slot, &channel) in channels.iter().enumerate() {
					let mut values = [0u8; 16];
					for (texel, value) in values.iter_mut().enumerate() {
						let x = (bx * 4 + texel % 4).min(w - 1);
						let y = (by * 4 + texel / 4).min(h - 1);
						*value = rgba[(y * w + x) * 4 + channel];
					}
					let offset = bx * block_bytes + slot * 8;
					row[offset..offset + 8].copy_from_slice(&bc4_block_ref(&values));
				}
			}
		});
		out
	}

	#[test]
	fn bc4_recip_matches_float_round_exhaustively() {
		for r in 1u32..=255 {
			let recip = RECIP[r as usize];
			let step_mul = 14 * recip;
			let bias = r * recip;
			let rf = r as f32;
			for d in 0..=r {
				let expected = (((d as f32) / rf) * 7.0).round() as usize;
				let got = ((d * step_mul + bias) >> 24) as usize;
				assert_eq!(got, expected, "r={r} d={d}");
			}
		}
		// Full mip-chain bit-for-bit comparison (including non-multiple-of-4 mip levels down to 1x1)
		for (width, height) in [(16, 8), (12, 12), (20, 12), (4, 4)] {
			let mut seed = (width * 0x9e37_79b9) ^ (height * 0x85eb_ca6b);
			let pixels: Vec<u8> = (0..width * height * 4)
				.map(|_| {
					seed ^= seed << 13;
					seed ^= seed >> 17;
					seed ^= seed << 5;
					(seed >> 24) as u8
				})
				.collect();
			let mut img = Image::from_rgba8(width, height, pixels);
			crate::generate_mips(&mut img);
			let bc4 = encode_bc4(&img).unwrap();
			let bc5 = encode_bc5(&img).unwrap();
			for (level, rgba) in img.levels.iter().enumerate() {
				let (w, h) = ((width >> level).max(1), (height >> level).max(1));
				assert_eq!(bc4.levels[level], encode_level_ref(rgba, w, h, &[0]), "bc4 {width}x{height} level {level}");
				assert_eq!(bc5.levels[level], encode_level_ref(rgba, w, h, &[0, 1]), "bc5 {width}x{height} level {level}");
			}
		}
	}

	#[test]
	#[ignore]
	fn encode_bc4_bench() {
		let mode = std::env::var("ROR_BC4_BENCH_MODE").unwrap_or_else(|_| "fast".into());
		let iters: usize = std::env::var("ROR_BC4_BENCH_ITERS").ok().and_then(|v| v.parse().ok()).unwrap_or(15);
		let mut seed = 0x1234_5678u32;
		let pixels: Vec<u8> = (0..1024 * 1024 * 4)
			.map(|_| {
				seed ^= seed << 13;
				seed ^= seed >> 17;
				seed ^= seed << 5;
				(seed >> 24) as u8
			})
			.collect();
		let mut img = Image::from_rgba8(1024, 1024, pixels);
		crate::generate_mips(&mut img);
		let run = || -> usize {
			if mode == "ref" {
				let levels: Vec<Vec<u8>> = img.levels.iter().enumerate().map(|(l, d)| encode_level_ref(d, (img.width >> l).max(1), (img.height >> l).max(1), &[0])).collect();
				let out = Image { format: PixelFormat::Bc4, levels, has_alpha: false, srgb: Some(false), dxt5nm: false, ..img.clone() };
				out.levels.iter().map(Vec::len).sum()
			} else {
				encode_bc4(&img).unwrap().levels.iter().map(Vec::len).sum()
			}
		};
		let check = run();
		let mut times = Vec::with_capacity(iters);
		for _ in 0..iters {
			let t0 = std::time::Instant::now();
			assert_eq!(run(), check);
			times.push(t0.elapsed().as_secs_f64() * 1000.0);
		}
		times.sort_by(f64::total_cmp);
		println!("BC4_MS={:.4} BEST_MS={:.4} BYTES={check}", times[times.len() / 2], times[0]);
	}

	#[test]
	fn bc4_round_trips_within_a_step() {
		let width = 16;
		let height = 8;
		let pixels: Vec<u8> = (0..width * height).flat_map(|index| [(index * 7 % 251) as u8, (index * 3 % 200) as u8, 0, 255]).collect();
		let image = Image::from_rgba8(width, height, pixels.clone());
		for (encoded, channels) in [(encode_bc4(&image).unwrap(), vec![0]), (encode_bc5(&image).unwrap(), vec![0, 1])] {
			let decoded = crate::to_rgba8(&encoded);
			for (index, texel) in decoded.levels[0].chunks_exact(4).enumerate() {
				for &channel in &channels {
					let x = (index as u32 % width) / 4 * 4;
					let y = (index as u32 / width) / 4 * 4;
					// the block's range bounds the error: (max - min) / 14
					let block: Vec<u8> = (0..16).map(|t| pixels[(((y + t / 4) * width + x + t % 4) * 4) as usize + channel]).collect();
					let range = (*block.iter().max().unwrap() - *block.iter().min().unwrap()) as i32;
					let error = (texel[channel] as i32 - pixels[index * 4 + channel] as i32).abs();
					assert!(error <= range / 14 + 1, "texel {index} channel {channel}: error {error}, range {range}");
				}
			}
		}
		assert!(encode_bc4(&Image::from_rgba8(6, 4, vec![0; 6 * 4 * 4])).is_none());
	}
}
