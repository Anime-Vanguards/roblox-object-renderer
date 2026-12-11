//! PNG, JPEG, WebP, GIF, BMP and TGA through the `image` crate, decoded to RGBA8.

use std::io::Cursor;

use crate::{Container, Image, ImageError, PixelFormat, layout, pixel};

fn image_format(container: Container) -> Option<image::ImageFormat> {
	Some(match container {
		Container::Png => image::ImageFormat::Png,
		Container::Jpeg => image::ImageFormat::Jpeg,
		Container::Webp => image::ImageFormat::WebP,
		Container::Gif => image::ImageFormat::Gif,
		Container::Bmp => image::ImageFormat::Bmp,
		Container::Tga => image::ImageFormat::Tga,
		_ => return None,
	})
}

pub(crate) fn decode(bytes: &[u8], container: Container) -> Result<Image, ImageError> {
	let Some(format) = image_format(container) else {
		return Err(ImageError::Unrecognised);
	};
	let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
	let mut limits = image::Limits::default();
	limits.max_image_width = Some(layout::MAX_DIMENSION);
	limits.max_image_height = Some(layout::MAX_DIMENSION);
	limits.max_alloc = Some(layout::MAX_TEXELS * 4);
	reader.limits(limits);

	let decoded = reader.decode().map_err(|e| map_error(container, e))?;
	let source_alpha = decoded.color().has_alpha();
	let (width, height) = (decoded.width(), decoded.height());
	layout::check_dimensions(container, width, height, 1, 1)?;
	// Moves the buffer when the image already is RGBA8
	let rgba = decoded.into_rgba8().into_raw();
	let has_alpha = source_alpha && pixel::any_transparent_rgba8(&rgba);

	Ok(Image {
		width,
		height,
		format: PixelFormat::Rgba8,
		container,
		levels: vec![rgba],
		has_alpha,
		srgb: None,
		depth: 1,
		layers: 1,
		cube: false,
		premultiplied_alpha: false,
		dxt5nm: false,
		metadata: Vec::new(),
	})
}

/// A PNG read a row at a time: the texels [`decode`] gives (RGBA8, bit for bit), without holding the
/// whole image. 8-bit, non-interlaced PNGs only ([`png_rows`]).
pub struct PngRows<'a> {
	reader: png::Reader<Cursor<&'a [u8]>>,
	width: u32,
	height: u32,
	/// Samples a texel the reader gives (gray, gray + alpha, RGB, RGBA)
	samples: usize,
	transparent: bool,
	row: Vec<u8>,
}

/// [`PngRows`] of a PNG [`decode`] would read as 8 bits a channel, not interlaced (the `png` decoder
/// the `image` crate uses, with its transformation: palettes and transparency expanded, bit depths
/// under 8 widened); `None` for anything else, which [`decode`] reads whole (16-bit and interlaced
/// PNGs, other containers) or reports.
pub fn png_rows(bytes: &[u8]) -> Option<PngRows<'_>> {
	if crate::sniff(bytes) != Some(Container::Png) {
		return None;
	}
	let limits = png::Limits { bytes: usize::try_from(layout::MAX_TEXELS * 4).unwrap_or(usize::MAX) };
	let mut decoder = png::Decoder::new_with_limits(Cursor::new(bytes), limits);
	decoder.set_transformations(png::Transformations::EXPAND);
	let reader = decoder.read_info().ok()?;
	let (width, height) = (reader.info().width, reader.info().height);
	if reader.info().interlaced || layout::check_dimensions(Container::Png, width, height, 1, 1).is_err() {
		return None;
	}
	let samples = match reader.output_color_type() {
		(png::ColorType::Grayscale, png::BitDepth::Eight) => 1,
		(png::ColorType::GrayscaleAlpha, png::BitDepth::Eight) => 2,
		(png::ColorType::Rgb, png::BitDepth::Eight) => 3,
		(png::ColorType::Rgba, png::BitDepth::Eight) => 4,
		_ => return None,
	};
	Some(PngRows { reader, width, height, samples, transparent: false, row: vec![0; width as usize * 4] })
}

impl PngRows<'_> {
	pub fn width(&self) -> u32 {
		self.width
	}

	pub fn height(&self) -> u32 {
		self.height
	}

	/// The next row as RGBA8 (gray as R = G = B, opaque where the PNG has no alpha, as
	/// `DynamicImage::into_rgba8` expands them), `None` after the last.
	pub fn next_row(&mut self) -> Result<Option<&[u8]>, ImageError> {
		let Some(row) = self.reader.next_row().map_err(|error| ImageError::Corrupt { container: Container::Png, detail: error.to_string() })? else {
			return Ok(None);
		};
		let data = row.data();
		for (texel, out) in data.chunks_exact(self.samples).zip(self.row.chunks_exact_mut(4)) {
			let rgba = match *texel {
				[l] => [l, l, l, 255],
				[l, a] => [l, l, l, a],
				[r, g, b] => [r, g, b, 255],
				[r, g, b, a] => [r, g, b, a],
				_ => unreachable!("1 to 4 samples"),
			};
			out.copy_from_slice(&rgba);
		}
		if self.samples.is_multiple_of(2) && !self.transparent {
			self.transparent = pixel::any_transparent_rgba8(&self.row);
		}
		Ok(Some(&self.row))
	}

	/// Whether a row read so far has a texel less than opaque ([`Image::has_alpha`] once every row
	/// was read).
	pub fn has_alpha(&self) -> bool {
		self.transparent
	}
}

fn map_error(container: Container, error: image::ImageError) -> ImageError {
	match error {
		image::ImageError::Unsupported(e) => ImageError::Unsupported { container, detail: e.to_string() },
		image::ImageError::Limits(e) => ImageError::Unsupported { container, detail: e.to_string() },
		other => ImageError::Corrupt { container, detail: other.to_string() },
	}
}

/// Heuristic TGA check (TGA has no magic number): a v2 footer, or a plausible header.
pub(crate) fn looks_like_tga(bytes: &[u8]) -> bool {
	if bytes.len() < 18 {
		return false;
	}
	if bytes.len() >= 44 && bytes.ends_with(b"TRUEVISION-XFILE.\0") {
		return true;
	}
	let color_map_type = bytes[1];
	let image_type = bytes[2];
	let color_map_depth = bytes[7];
	let width = u16::from_le_bytes([bytes[12], bytes[13]]);
	let height = u16::from_le_bytes([bytes[14], bytes[15]]);
	let depth = bytes[16];
	let descriptor = bytes[17];

	let mapped = matches!(image_type, 1 | 9);
	let truecolor = matches!(image_type, 2 | 10);
	let gray = matches!(image_type, 3 | 11);
	if color_map_type > 1 || !(mapped || truecolor || gray) || width == 0 || height == 0 || descriptor & 0xc0 != 0 {
		return false;
	}
	if mapped && (color_map_type != 1 || !matches!(color_map_depth, 15 | 16 | 24 | 32) || !matches!(depth, 8 | 16)) {
		return false;
	}
	if truecolor && !matches!(depth, 15 | 16 | 24 | 32) {
		return false;
	}
	if gray && !matches!(depth, 8 | 16) {
		return false;
	}
	// Uncompressed images must contain all their pixels
	if matches!(image_type, 1..=3) {
		let id_len = bytes[0] as usize;
		let map_len = if color_map_type == 1 { u16::from_le_bytes([bytes[5], bytes[6]]) as usize * (color_map_depth as usize).div_ceil(8) } else { 0 };
		let pixels = width as usize * height as usize * (depth as usize).div_ceil(8);
		if bytes.len() < 18 + id_len + map_len + pixels {
			return false;
		}
	}
	true
}

#[cfg(test)]
mod tests {
	use super::*;

	/// A PNG of `width` x `height` written by the png crate: `color`, 8 or 16 bits, an optional
	/// palette and transparency chunk.
	fn png(width: u32, height: u32, color: png::ColorType, depth: png::BitDepth, data: &[u8], palette: Option<&[u8]>, trns: Option<&[u8]>) -> Vec<u8> {
		let mut out = Vec::new();
		{
			let mut encoder = png::Encoder::new(&mut out, width, height);
			encoder.set_color(color);
			encoder.set_depth(depth);
			if let Some(palette) = palette {
				encoder.set_palette(palette.to_vec());
			}
			if let Some(trns) = trns {
				encoder.set_trns(trns.to_vec());
			}
			let mut writer = encoder.write_header().unwrap();
			writer.write_image_data(data).unwrap();
		}
		out
	}

	/// png_rows gives the texels decode gives, row by row, and the same transparency: gray, gray and
	/// alpha, RGB (with and without a transparent colour), RGBA, palettes with transparency, 2-bit
	/// gray; 16-bit PNGs and other containers are left to decode.
	#[test]
	fn png_rows_match_decode() {
		let (width, height) = (7u32, 5u32);
		let n = (width * height) as usize;
		let bytes = |samples: usize| -> Vec<u8> { (0..n * samples).map(|i| (i * 37 % 256) as u8).collect() };
		let packed2: Vec<u8> = (0..height).flat_map(|y| [(y * 51) as u8, 0b1110_0100]).collect();
		let cases: Vec<(&str, Vec<u8>)> = vec![
			("gray", png(width, height, png::ColorType::Grayscale, png::BitDepth::Eight, &bytes(1), None, None)),
			("gray2", png(width, height, png::ColorType::Grayscale, png::BitDepth::Two, &packed2, None, None)),
			("gray-alpha", png(width, height, png::ColorType::GrayscaleAlpha, png::BitDepth::Eight, &bytes(2), None, None)),
			("rgb", png(width, height, png::ColorType::Rgb, png::BitDepth::Eight, &bytes(3), None, None)),
			("rgb-trns", png(width, height, png::ColorType::Rgb, png::BitDepth::Eight, &bytes(3), None, Some(&[0, 37, 0, 74, 0, 111]))),
			("rgba", png(width, height, png::ColorType::Rgba, png::BitDepth::Eight, &bytes(4), None, None)),
			("rgba-opaque", png(width, height, png::ColorType::Rgba, png::BitDepth::Eight, &(0..n * 4).map(|i| if i % 4 == 3 { 255 } else { i as u8 }).collect::<Vec<u8>>(), None, None)),
			("palette", png(width, height, png::ColorType::Indexed, png::BitDepth::Eight, &(0..n).map(|i| (i % 4) as u8).collect::<Vec<u8>>(), Some(&[255, 0, 0, 0, 255, 0, 0, 0, 255, 9, 9, 9]), Some(&[255, 128]))),
		];
		for (name, file) in cases {
			let whole = crate::decode(&file).unwrap();
			let mut rows = png_rows(&file).unwrap_or_else(|| panic!("{name}: streamed"));
			assert_eq!((rows.width(), rows.height()), (width, height), "{name}");
			let mut texels = Vec::new();
			while let Some(row) = rows.next_row().unwrap() {
				texels.extend_from_slice(row);
			}
			assert_eq!(texels, whole.levels[0], "{name}");
			assert_eq!(rows.has_alpha(), whole.has_alpha, "{name}");
		}
		let deep = png(width, height, png::ColorType::Rgb, png::BitDepth::Sixteen, &bytes(6), None, None);
		assert!(png_rows(&deep).is_none() && crate::decode(&deep).is_ok());
		assert!(png_rows(b"not a png").is_none());
	}
}
