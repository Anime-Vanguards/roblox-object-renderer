//! What a kept texture file (render::texture_files) holds, byte for byte: which image a texture key
//! draws (its transcode, else its upload with r-object's own mips and compression), how it goes up (as it
//! is, or expanded to RGBA8 where the device takes no block compression or its size is not whole
//! blocks) and the `.tex` layout it is written in.
//!
//! The code deciding a kept file's bytes is this file, render/transcode.rs, r-object-assets' transcode.rs
//! (which representations are asked for) and r-object-image, with the locked versions of r-object-image's
//! dependencies: build.rs hashes exactly those into `R_OBJECT_TEXTURE_CODE` (tests/texture_code.rs fails
//! when they use code it leaves out), the folder the files are kept under, so a build whose texels could differ
//! never reads another's files, and a rebuild that changed none of them keeps every one (the hash took
//! all of resources.rs, texture_files.rs and Cargo.lock before: each change to the GPU caches, the
//! residency's reads or any dependency made every texture again, a map's first frame 10 s instead of
//! 0.1). Keep anything that changes a texel or the layout here; code elsewhere only finds, reads and
//! uploads the files: only this file makes a [`Kept`], and only of a texture made from the sources
//! its name stands for ([`Made::kept`]).

use anyhow::Result;

/// What a texture is sampled as. All are uploaded raw (UNORM): the shader decodes colour itself (a
/// square, or sRGB for material maps). Normal and single-channel maps from RGBA8 sources are
/// compressed on upload (BC5 / BC4: 4x / 8x smaller, error under one fourteenth of a block's range),
/// so large scenes' textures fit the cache.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextureUse {
	Color,
	Data,
	/// A normal map (BC5 of X and Y when compressible).
	Normal,
	/// A single-channel map read from red: roughness, metalness (BC4 when compressible).
	Scalar,
}

impl TextureUse {
	pub fn is_normal(self) -> bool {
		self == TextureUse::Normal
	}
}

/// A `.tex` file's bytes, as only [`Made::kept`] gives them: what texture_files keeps.
pub(super) struct Kept(Vec<u8>);

impl Kept {
	pub(super) fn bytes(&self) -> &[u8] {
		&self.0
	}

	/// The file of `image` (as uploaded, [`uploadable`]) drawn as `usage`, for tests.
	#[cfg(test)]
	pub(super) fn of(image: &r_object_image::Image, usage: TextureUse) -> Option<Kept> {
		file_bytes(image, usage).map(Kept)
	}
}

/// A texture as made, before [`uploadable`].
pub(super) struct Made {
	image: r_object_image::Image,
	/// Why this is drawn in place of another, as a render reports it in `missing`.
	stand_in: Option<String>,
	/// Whether it is made from the sources its name stands for: nothing stood in, for the asset or for
	/// the version of its transcode (which a client draws unremarked, so `stand_in` says nothing).
	exact: bool,
}

impl Made {
	/// `newest`: no older transcode stood in for the version asked for.
	fn new(image: r_object_image::Image, stand_in: Option<String>, newest: bool) -> Made {
		let exact = newest && stand_in.is_none();
		Made { image, stand_in, exact }
	}

	pub(super) fn exact(&self) -> bool {
		self.exact
	}

	/// The file to keep of it, drawn as `usage` (`bc`: the device takes block-compressed formats);
	/// `None` when it is never to be kept, or its levels are not whole (it is then made every time).
	pub(super) fn kept(&self, usage: TextureUse, bc: bool) -> Option<Kept> {
		if !self.exact {
			return None;
		}
		file_bytes(&uploadable(&self.image, bc), usage).map(Kept)
	}

	/// Its image, and why it stands in for another.
	pub(super) fn into_parts(self) -> (r_object_image::Image, Option<String>) {
		(self.image, self.stand_in)
	}
}

/// A `file://` snapshot written for an `EditableImage` (which the client decodes with the square
/// rather than the sRGB curve on a `SurfaceAppearance` colour map).
pub(super) fn is_editable_image_uri(uri: &str) -> bool {
	uri.starts_with("file://") && (uri.contains("/editable-images/") || uri.contains("\\editable-images\\"))
}

/// An EditableImage drawn as a normal map keeps its blue channel as the normal's z: a Roblox client lights such a map
/// by (2 x - 1, 2 y - 1, 2 blue - 1) normalised, whatever its blue (0.747, fixtures/sky-reflections.luau "normal-z":
/// blue 255 to 0 under x 200, 128 and 60), where a BC5 transcode keeps x and y alone and the shader rebuilds z from
/// them. It stays RGBA8 with box mips of its stored values.
pub(super) fn keeps_blue(uri: &str, usage: TextureUse) -> bool {
	usage == TextureUse::Normal && is_editable_image_uri(uri)
}

/// A local image file's texture: its bytes decoded, with its mips and block compression.
pub(super) fn local_texture(uri: &str, bytes: &[u8], usage: TextureUse, supports_bc: bool) -> Result<Made> {
	let mut image = r_object_image::decode(bytes).map_err(|error| anyhow::anyhow!("{uri}: {error}"))?;
	if image.format == r_object_image::PixelFormat::Rgba8 && image.levels.len() <= 1 {
		let blue = keeps_blue(uri, usage);
		match usage {
			TextureUse::Color => r_object_image::generate_mips_client(&mut image),
			TextureUse::Normal if blue => r_object_image::generate_mips(&mut image),
			TextureUse::Normal => normal_mips(&mut image),
			TextureUse::Data | TextureUse::Scalar => r_object_image::generate_mips(&mut image),
		}
		let compressed = match usage {
			TextureUse::Normal if blue => None,
			TextureUse::Normal if !image.dxt5nm => r_object_image::encode_bc5(&image),
			TextureUse::Scalar => r_object_image::encode_bc4(&image),
			_ => None,
		};
		if let Some(compressed) = compressed.filter(|_| supports_bc) {
			image = compressed;
		}
	}
	Ok(Made::new(image, None, true))
}

/// A `.tex` file: this, then format, width, height, levels and flags (u32, little-endian), the bytes
/// its levels hold unpadded and the bytes that follow (u64), then the levels.
pub(super) const MAGIC: &[u8; 8] = b"RORTEX1\0";
pub(super) const HEADER: usize = 48;
/// Rows padded to this for buffer-to-texture copies.
const ROW_ALIGNMENT: u64 = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as u64;

pub(super) const FLAG_ALPHA: u32 = 1;
pub(super) const FLAG_DXT5NM: u32 = 2;
pub(super) const FLAG_NORMAL_RG: u32 = 4;

fn format_code(format: r_object_image::PixelFormat) -> u32 {
	use r_object_image::PixelFormat;
	match format {
		PixelFormat::Rgba8 => 1,
		PixelFormat::Bc1 => 2,
		PixelFormat::Bc2 => 3,
		PixelFormat::Bc3 => 4,
		PixelFormat::Bc4 => 5,
		PixelFormat::Bc5 => 6,
		PixelFormat::Bc7 => 7,
	}
}

fn format_of(code: u32) -> Option<r_object_image::PixelFormat> {
	use r_object_image::PixelFormat;
	Some(match code {
		1 => PixelFormat::Rgba8,
		2 => PixelFormat::Bc1,
		3 => PixelFormat::Bc2,
		4 => PixelFormat::Bc3,
		5 => PixelFormat::Bc4,
		6 => PixelFormat::Bc5,
		7 => PixelFormat::Bc7,
		_ => return None,
	})
}

/// A level as it is copied: its copy extent, its rows' bytes unpadded and padded, its rows and its
/// offset in the file's levels.
pub(super) struct Level {
	pub extent: wgpu::Extent3d,
	pub row: u64,
	pub padded: u64,
	pub rows: u64,
	pub offset: u64,
}

/// Every level's layout and their total size, as [`super::resources::GpuTexture::upload`] copies them.
pub(super) fn layout(format: r_object_image::PixelFormat, width: u32, height: u32, levels: u32) -> (Vec<Level>, u64) {
	let mut offset = 0;
	let mut out = Vec::with_capacity(levels as usize);
	for level in 0..levels {
		let (w, h) = ((width >> level).max(1), (height >> level).max(1));
		let (row, rows, extent) = match format.block_bytes() {
			Some(block) => (w.div_ceil(4) as u64 * block as u64, h.div_ceil(4) as u64, wgpu::Extent3d { width: w.div_ceil(4) * 4, height: h.div_ceil(4) * 4, depth_or_array_layers: 1 }),
			None => (w as u64 * 4, h as u64, wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 }),
		};
		let padded = row.next_multiple_of(ROW_ALIGNMENT);
		out.push(Level { extent, row, padded, rows, offset });
		offset += padded * rows;
	}
	(out, offset)
}

/// The flags a texture made from `image` (as uploaded, [`uploadable`]) for `usage` takes:
/// `[has_alpha, dxt5nm, normal_rg]`, as [`super::resources::GpuTexture::upload`] sets them.
fn image_flags(image: &r_object_image::Image, usage: TextureUse) -> [bool; 3] {
	[image.has_alpha, image.dxt5nm, usage.is_normal() && image.format == r_object_image::PixelFormat::Bc5]
}

/// The `.tex` file of `image` (as uploaded, [`uploadable`]) drawn as `usage`; `None` when its levels
/// are not whole (it is then made every time).
fn file_bytes(image: &r_object_image::Image, usage: TextureUse) -> Option<Vec<u8>> {
	if image.depth > 1 || image.layers > 1 || image.levels.is_empty() || image.width == 0 || image.height == 0 || image.format.block_bytes().is_none() && image.format != r_object_image::PixelFormat::Rgba8 {
		return None;
	}
	let (levels, size) = layout(image.format, image.width, image.height, image.levels.len() as u32);
	if levels.iter().zip(&image.levels).any(|(level, data)| (data.len() as u64) < level.row * level.rows) {
		return None;
	}
	let [has_alpha, dxt5nm, normal_rg] = image_flags(image, usage);
	let flags = if has_alpha { FLAG_ALPHA } else { 0 } | if dxt5nm { FLAG_DXT5NM } else { 0 } | if normal_rg { FLAG_NORMAL_RG } else { 0 };
	// what GpuTexture::upload counts: every level's bytes as decoded
	let unpadded: u64 = image.levels.iter().map(|level| level.len() as u64).sum();
	let mut bytes = Vec::with_capacity(HEADER + size as usize);
	bytes.extend_from_slice(MAGIC);
	for word in [format_code(image.format), image.width, image.height, image.levels.len() as u32, flags] {
		bytes.extend_from_slice(&word.to_le_bytes());
	}
	bytes.extend_from_slice(&unpadded.to_le_bytes());
	bytes.extend_from_slice(&size.to_le_bytes());
	bytes.resize(HEADER, 0);
	for (level, data) in levels.iter().zip(&image.levels) {
		for row in 0..level.rows {
			let start = (row * level.row) as usize;
			bytes.extend_from_slice(&data[start..start + level.row as usize]);
			bytes.resize(bytes.len() + (level.padded - level.row) as usize, 0);
		}
	}
	Some(bytes)
}

/// What a `.tex` file's header says: format, width, height, levels, flags, unpadded bytes, size.
pub(super) struct Header {
	pub format: r_object_image::PixelFormat,
	pub width: u32,
	pub height: u32,
	pub levels: u32,
	pub flags: u32,
	pub bytes: u64,
	pub size: u64,
}

pub(super) fn header(bytes: &[u8; HEADER]) -> Option<Header> {
	if &bytes[..8] != MAGIC {
		return None;
	}
	let word = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
	let long = |at: usize| u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap());
	let header = Header { format: format_of(word(8))?, width: word(12), height: word(16), levels: word(20), flags: word(24), bytes: long(28), size: long(36) };
	(header.width > 0 && header.height > 0 && header.levels > 0 && header.levels <= 32 && layout(header.format, header.width, header.height, header.levels).1 == header.size).then_some(header)
}

/// `image` as [`super::resources::GpuTexture::upload`] puts it on the GPU (`bc`: the device takes
/// block-compressed formats): block-compressed as it is where the device takes BC and its size is
/// whole blocks, else expanded to RGBA8.
pub(super) fn uploadable(image: &r_object_image::Image, bc: bool) -> std::borrow::Cow<'_, r_object_image::Image> {
	use r_object_image::PixelFormat;
	let block_aligned = image.width % 4 == 0 && image.height % 4 == 0;
	if image.format != PixelFormat::Rgba8 && (!bc || !block_aligned) { std::borrow::Cow::Owned(r_object_image::to_rgba8(image)) } else { std::borrow::Cow::Borrowed(image) }
}

/// The mip chain of an RGBA8 tangent-space normal map (x in red, y in green, levels 1.. replaced) as
/// Roblox's transcoder builds it: each texel the renormalised average of the 2 x 2 unit normals
/// below it (z rebuilt from x and y), alpha averaged. The transcodes in Roblox's HTTP cache match it
/// level by level (DiamondPlate's levels 1-4: slope std 0.991-1.002 of it), while a box filter of
/// the stored values loses 2-11 % of the slopes by level 3-4 (Brick: 16-18 %). Sizes that do not
/// halve evenly fall back to that box filter.
pub fn normal_mips(image: &mut r_object_image::Image) {
	use r_object_image::PixelFormat;
	let (mut width, mut height) = (image.width as usize, image.height as usize);
	if image.format != PixelFormat::Rgba8 || image.levels.len() != 1 || image.depth > 1 || image.layers > 1 || image.levels[0].len() != width * height * 4 {
		r_object_image::generate_mips(image);
		return;
	}
	let mut dims = (width, height);
	while dims != (1, 1) {
		if (dims.0 > 1 && dims.0 % 2 == 1) || (dims.1 > 1 && dims.1 % 2 == 1) {
			r_object_image::generate_mips(image);
			return;
		}
		dims = ((dims.0 / 2).max(1), (dims.1 / 2).max(1));
	}
	// unit normals and alpha in floats, so levels do not drift through rounding
	let mut texels: Vec<[f32; 4]> = image.levels[0]
		.chunks_exact(4)
		.map(|p| {
			let x = p[0] as f32 / 127.5 - 1.0;
			let y = p[1] as f32 / 127.5 - 1.0;
			let z = (1.0 - x * x - y * y).max(0.0).sqrt();
			[x, y, z, p[3] as f32 / 255.0]
		})
		.collect();
	let encode = |value: f32| ((value * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
	while (width, height) != (1, 1) {
		let (next_width, next_height) = ((width / 2).max(1), (height / 2).max(1));
		let (step_x, step_y) = (width / next_width, height / next_height);
		let mut next = Vec::with_capacity(next_width * next_height);
		for y in 0..next_height {
			for x in 0..next_width {
				let mut sum = [0.0f32; 4];
				for dy in 0..step_y {
					for dx in 0..step_x {
						let texel = texels[(y * step_y + dy) * width + x * step_x + dx];
						for (total, value) in sum.iter_mut().zip(texel) {
							*total += value;
						}
					}
				}
				let length = (sum[0] * sum[0] + sum[1] * sum[1] + sum[2] * sum[2]).sqrt().max(1e-6);
				let count = (step_x * step_y) as f32;
				next.push([sum[0] / length, sum[1] / length, sum[2] / length, sum[3] / count]);
			}
		}
		image.levels.push(next.iter().flat_map(|n| [encode(n[0]), encode(n[1]), encode(n[2]), (n[3].clamp(0.0, 1.0) * 255.0 + 0.5) as u8]).collect());
		texels = next;
		(width, height) = (next_width, next_height);
	}
}

/// [`normal_mips`] of `image`'s first level, then BC5 of it (`bc`, a size of whole blocks, not DXT5nm)
/// as [`r_object_image::encode_bc5`] makes it, bit for bit, made a row at a time ([`NormalChain`]): neither
/// the levels nor the unit normals of the first one (a 4096² map's 256 MB of floats) are held whole.
/// Chains normal_mips makes otherwise (sides that do not halve evenly, not one RGBA8 level) are made
/// whole as before.
pub fn normal_chain(mut image: r_object_image::Image, bc: bool) -> r_object_image::Image {
	use r_object_image::PixelFormat;
	let single = image.format == PixelFormat::Rgba8 && image.levels.len() == 1 && image.depth <= 1 && image.layers <= 1 && image.levels[0].len() == image.width as usize * image.height as usize * 4;
	let Some(mut chain) = single.then(|| NormalChain::new(image.width, image.height, bc && !image.dxt5nm, false)).flatten() else {
		normal_mips(&mut image);
		return r_object_image::encode_bc5(&image).filter(|_| bc && !image.dxt5nm).unwrap_or(image);
	};
	let base = std::mem::take(&mut image.levels[0]);
	for row in base.chunks_exact(image.width as usize * 4) {
		chain.push(row);
	}
	chain.finish_like(image, base)
}

/// [`normal_chain`] of a first level that comes a row at a time: each level made from two rows of the
/// one above as normal_mips sums them (the unit normals of the first level's texels, renormalised
/// sums, alpha averaged), encoded as its rows come.
pub struct NormalChain {
	levels: Vec<r_object_image::LevelEncoder>,
	/// A row of the level above each level's next row reads with it, where it halves down
	pending: Vec<Option<Vec<[f32; 4]>>>,
	format: r_object_image::PixelFormat,
	keep_first: bool,
	width: u32,
	height: u32,
}

impl NormalChain {
	/// The chain of a `width` x `height` normal map, BC5 where `compress` and the size is whole blocks;
	/// `None` where normal_mips makes it otherwise (a side that does not halve evenly at some level).
	/// `keep_first`: the first level's rows are kept too (else the caller has them).
	pub fn new(width: u32, height: u32, compress: bool, keep_first: bool) -> Option<NormalChain> {
		use r_object_image::PixelFormat;
		let count = u32::BITS - width.max(height).max(1).leading_zeros();
		let dims = |level: u32| ((width >> level).max(1), (height >> level).max(1));
		let halves = (0..count).all(|level| {
			let (w, h) = dims(level);
			(w == 1 || w.is_multiple_of(2)) && (h == 1 || h.is_multiple_of(2))
		});
		if !halves {
			return None;
		}
		let format = if compress && width.is_multiple_of(4) && height.is_multiple_of(4) { PixelFormat::Bc5 } else { PixelFormat::Rgba8 };
		let levels = (0..count).map(|level| r_object_image::LevelEncoder::new(format, dims(level).0, dims(level).1)).collect();
		Some(NormalChain { levels, pending: vec![None; count as usize], format, keep_first: keep_first || format != PixelFormat::Rgba8, width, height })
	}

	/// Takes the first level's next row (`width` RGBA8 texels).
	pub fn push(&mut self, row: &[u8]) {
		if self.keep_first {
			self.levels[0].push(row);
		}
		let dims = |level: usize| (((self.width >> level).max(1)) as usize, ((self.height >> level).max(1)) as usize);
		let encode = |value: f32| ((value * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
		// unit normals and alpha in floats, as normal_mips reads the first level
		let mut row: Vec<[f32; 4]> = row
			.chunks_exact(4)
			.map(|p| {
				let x = p[0] as f32 / 127.5 - 1.0;
				let y = p[1] as f32 / 127.5 - 1.0;
				let z = (1.0 - x * x - y * y).max(0.0).sqrt();
				[x, y, z, p[3] as f32 / 255.0]
			})
			.collect();
		for level in 0..self.levels.len() - 1 {
			let ((w, h), (next_width, next_height)) = (dims(level), dims(level + 1));
			let (step_x, step_y) = (w / next_width, h / next_height);
			let rows = if step_y == 2 {
				match self.pending[level].take() {
					Some(first) => [first, row],
					None => {
						self.pending[level] = Some(row);
						return;
					}
				}
			} else {
				[row, Vec::new()]
			};
			// each texel the renormalised sum of the unit normals below it, alpha averaged: normal_mips' sums
			let next: Vec<[f32; 4]> = (0..next_width)
				.map(|x| {
					let mut sum = [0.0f32; 4];
					for below in &rows[..step_y] {
						for dx in 0..step_x {
							for (total, value) in sum.iter_mut().zip(below[x * step_x + dx]) {
								*total += value;
							}
						}
					}
					let length = (sum[0] * sum[0] + sum[1] * sum[1] + sum[2] * sum[2]).sqrt().max(1e-6);
					let count = (step_x * step_y) as f32;
					[sum[0] / length, sum[1] / length, sum[2] / length, sum[3] / count]
				})
				.collect();
			let bytes: Vec<u8> = next.iter().flat_map(|n| [encode(n[0]), encode(n[1]), encode(n[2]), (n[3].clamp(0.0, 1.0) * 255.0 + 0.5) as u8]).collect();
			self.levels[level + 1].push(&bytes);
			row = next;
		}
	}

	/// The image, once every row came: a decoded PNG's (`has_alpha`: r_object_image::PngRows::has_alpha).
	pub fn finish(self, has_alpha: bool) -> r_object_image::Image {
		let like = r_object_image::Image { has_alpha, ..r_object_image::Image::from_rgba8(1, 1, vec![0; 4]) };
		let like = r_object_image::Image { width: self.width, height: self.height, levels: Vec::new(), ..like };
		self.finish_like(like, Vec::new())
	}

	/// The image `like` describes with the levels made (`first`: its first level, where it was not kept).
	fn finish_like(self, mut like: r_object_image::Image, first: Vec<u8>) -> r_object_image::Image {
		let format = self.format;
		let mut made: Vec<Vec<u8>> = self.levels.into_iter().map(r_object_image::LevelEncoder::finish).collect();
		if format == r_object_image::PixelFormat::Rgba8 && !first.is_empty() {
			made[0] = first;
		}
		like.levels = made;
		if format == r_object_image::PixelFormat::Rgba8 {
			return like;
		}
		// as encode_bc5 marks a normal map's blocks
		r_object_image::Image { format, has_alpha: false, srgb: Some(false), dxt5nm: false, ..like }
	}
}

/// Which chain a texture's colour takes ([`super::Renderer::chain`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Colour {
	/// An image file's, as a Roblox client builds it (`r_object_image::generate_mips_client`)
	ImageFile,
	/// A TexturePack's colour layer stood in for by its map's upload, and a variant's EmissiveMask
	/// map no pack lists ([`super::transcode::map_key`]): a tent in linear light, stored as sRGB, RGBA8
	PackLayer,
	/// A variant's ColorMap no pack lists ([`super::transcode::colour_map_key`]), as the colour layer
	/// of the pack a Roblox client makes of it: a tent in linear light, every level stored as the
	/// square root of linear light (the material squares it), BC3 where the device takes it. A 0.747
	/// client's layer (R19's kit, RenderDoc) is BC3 of the full-size upload as the square root of
	/// linear light, 3.67 / 1.63 rms of 255 from it at 4096² (Sandstone / Slate); r-object's blocks of the
	/// same texels lie 3.00 / 1.36 from the client's (60 / 71 % of their colour endpoints the same),
	/// closer than the uncompressed texels at every level (notes/materials.md "MaterialVariant"). BC3
	/// of the stored sRGB values instead left the client's errors and r-object's independent: Slate from 59
	/// studs 95.1 -> 87.0 % of pixels within 2 of 255.
	Map,
}

/// What [`mask_key`] puts before an EmissiveMask image's URI.
pub(super) const MASK_PREFIX: &str = "r-object-mask:";

/// The texture key of a SurfaceAppearance's EmissiveMask image (an asset drawn as its transcode; other content as
/// [`super::transcode::image_key`] keys it): the image's level 0 read as a single-channel map, its red box-filtered
/// on the stored values into the smaller levels (BC4 where the device takes it), as a Roblox client builds the layer
/// it makes of an appearance's maps. The transcode's own levels are not what a client draws: 32-stud quads of the
/// portal atlas (the R18 kit's place, a 0.747 client in darkness, the mask straight on at 0.5 to 8 texels a pixel)
/// glow 0.997-0.998 of a box filter of the image's red at levels 1-3 (r 0.99), while the transcode's levels read
/// 0.999 / 1.007 / 1.041 x the client's (1.14 x in its dimmest fifth at level 3); the client's level 0 differs from
/// the transcode's and the upload's in 4 x 4 blocks of its own compression.
pub(super) fn mask_key(uri: &str) -> String {
	let asset = matches!(r_object_assets::ContentId::parse(uri), Ok(r_object_assets::ContentId::Asset { .. }));
	if asset && super::transcode::enabled() { format!("{MASK_PREFIX}{uri}") } else { super::transcode::image_key(uri) }
}

/// `image`'s level 0 as an EmissiveMask's layer ([`mask_key`]): RGBA8, every smaller level box-filtered on the
/// stored values, BC4 of its red where the device takes block compression.
fn mask_layer(mut image: r_object_image::Image, bc: bool) -> r_object_image::Image {
	image.levels.truncate(1);
	let mut layer = if image.format == r_object_image::PixelFormat::Rgba8 { image } else { r_object_image::to_rgba8(&image) };
	r_object_image::generate_mips(&mut layer);
	match r_object_image::encode_bc4(&layer).filter(|_| bc) {
		Some(compressed) => compressed,
		None => layer,
	}
}

impl super::Renderer {
	/// The image a texture key (a transcode layer's, else an image's URI) draws, before
	/// [`uploadable`]: an image asset's transcode, else (none, or not an asset) its upload with r-object's
	/// own mips. With the upload drawn in place of a transcode that should be there (Roblox still
	/// making it, none cached offline, not fetched now), why: a stand-in, reported and not kept. An
	/// older transcode standing in for the version asked for is not kept either ([`Made::kept`]).
	pub(super) fn texture_image(&self, uri: &str, usage: TextureUse) -> Result<Made> {
		// an EmissiveMask image (mask_key): its transcode's level 0 (the upload where that is not to be had), its red
		// box-filtered into the smaller levels
		if let Some(mask) = uri.strip_prefix(MASK_PREFIX) {
			let (image, stand_in, newest) = match self.transcode_chain(mask, r_object_assets::Transcode::Image, false) {
				Ok((image, newest)) => (image, None, newest),
				Err(error) => {
					let fetched = self.assets.fetch(mask).map_err(|e| anyhow::anyhow!("{e}"))?;
					let image = r_object_image::decode(&fetched.bytes).map_err(|e| anyhow::anyhow!("{mask}: {e}"))?;
					(image, super::transcode::stand_in_reason(mask, &error), true)
				}
			};
			return Ok(Made::new(mask_layer(image, self.gpu.supports_bc()), stand_in, newest));
		}
		match super::transcode::parse_layer_key(uri) {
			Some((layer, asset)) => match self.transcode_chain(asset, layer, super::transcode::is_first_pack(uri)) {
				Ok((image, newest)) => Ok(Made::new(image, None, newest)),
				// an image asset without a transcode draws its upload, as does one whose transcode is
				// not to be had now; TexturePack layers are only keyed once they loaded
				// (Renderer::pack_layers)
				Err(error) if layer == r_object_assets::Transcode::Image => Ok(Made::new(self.source_image(asset, usage, false)?, super::transcode::stand_in_reason(asset, &error), true)),
				Err(error) => Err(error),
			},
			None => match super::transcode::parse_map_key(uri) {
				// a MaterialVariant's map no pack lists: a client makes a pack of its full-size upload
				// (Renderer::map_upload), its ColorMap the pack's colour layer (colour_map_key)
				Some((map, colour)) => {
					let (fetched, stand_in) = self.map_upload(map)?;
					Ok(Made::new(self.upload_levels(map, &fetched.bytes, usage, if colour { Colour::Map } else { Colour::PackLayer })?, stand_in, true))
				}
				// an asset drawn by its own URI, not as an image transcode, stands in for a TexturePack's
				// layer (a private pack's public maps, render::materials)
				None => Ok(Made::new(self.source_image(uri, usage, matches!(r_object_assets::ContentId::parse(uri), Ok(r_object_assets::ContentId::Asset { .. })))?, None, true)),
			},
		}
	}

	/// The uploaded image (PNG, JPEG, DDS, ...) with r-object's own mips: colour as a Roblox client builds an
	/// image file's mips, on the stored values with the colour under transparent texels averaged in (an
	/// image transcode's are box-filtered on them too; notes/image.md "Mips a Roblox client builds"),
	/// or, standing in for a TexturePack's colour layer (`pack_layer`), in linear light with a tent as
	/// Roblox's transcoder builds those (organic-sun's Slate and Sandstone maps from their PNGs: 76 / 79 %
	/// of pixels within 2 of Studio's this way, 64 / 68 % with the image file's chain); data mips with a
	/// box, normal maps' as averaged and renormalised normals (normal_mips).
	fn source_image(&self, uri: &str, usage: TextureUse, pack_layer: bool) -> Result<r_object_image::Image> {
		let fetched = self.assets.fetch(uri).map_err(|error| anyhow::anyhow!("{error}"))?;
		self.upload_levels(uri, &fetched.bytes, usage, if pack_layer { Colour::PackLayer } else { Colour::ImageFile })
	}

	/// An upload's levels ([`Self::chain`]), read a row at a time where its chain takes rows (an 8-bit
	/// PNG, r_object_image::png_rows): neither the upload decoded nor any of its levels uncompressed is then
	/// held whole, only the levels' blocks (a 4096² map's 64 MB of texels, 112 MB while an RGB PNG's
	/// were widened to RGBA8, for each of a variant's maps at once). The same texels as decoding it whole.
	fn upload_levels(&self, uri: &str, bytes: &[u8], usage: TextureUse, colour: Colour) -> Result<r_object_image::Image> {
		if let Some(mut rows) = r_object_image::png_rows(bytes)
			&& let Some(mut chain) = self.plan(usage, colour).rows(rows.width(), rows.height())
		{
			while let Some(row) = rows.next_row().map_err(|error| anyhow::anyhow!("{uri}: {error}"))? {
				chain.push(row);
			}
			return Ok(chain.finish(rows.has_alpha()));
		}
		let image = r_object_image::decode(bytes).map_err(|error| anyhow::anyhow!("{uri}: {error}"))?;
		Ok(self.chain(image, usage, colour))
	}

	/// How an upload drawn as `usage` (its colour by `colour`'s chain) takes its levels, block-compressed
	/// where the device takes it: colour by `colour` (a variant's ColorMap as the square root of linear
	/// light in BC3), a normal map's renormalised normals as BC5, a single-channel map's box as BC4, data
	/// a box, RGBA8.
	fn plan(&self, usage: TextureUse, colour: Colour) -> Plan {
		use r_object_image::{MipFilter, MipSpace, PixelFormat};
		let bc = self.gpu.supports_bc();
		let compressed = |format: PixelFormat| if bc { format } else { PixelFormat::Rgba8 };
		match usage {
			TextureUse::Color => match colour {
				Colour::ImageFile => Plan::Client,
				Colour::PackLayer => Plan::Chain(MipFilter::Triangle, MipSpace::Linear, PixelFormat::Rgba8),
				Colour::Map => Plan::Chain(MipFilter::Triangle, MipSpace::Gamma2, compressed(PixelFormat::Bc3)),
			},
			TextureUse::Normal => Plan::Normal(bc),
			TextureUse::Scalar => Plan::Chain(MipFilter::Box, MipSpace::Stored, compressed(PixelFormat::Bc4)),
			TextureUse::Data => Plan::Chain(MipFilter::Box, MipSpace::Stored, PixelFormat::Rgba8),
		}
	}

	/// A decoded upload's levels below its first (one RGBA8 level; others as they are) by [`Self::plan`].
	/// Each but an image file's colour is made a few rows at a time (r_object_image::generate_mips_encoded,
	/// [`normal_chain`]): the same texels as their whole chains, without holding those (a 4096² map's
	/// levels and float copies took 200-450 MB a map while its pack was made).
	fn chain(&self, mut image: r_object_image::Image, usage: TextureUse, colour: Colour) -> r_object_image::Image {
		if image.format != r_object_image::PixelFormat::Rgba8 || image.levels.len() > 1 {
			return image;
		}
		match self.plan(usage, colour) {
			Plan::Client => {
				r_object_image::generate_mips_client(&mut image);
				image
			}
			Plan::Chain(filter, space, format) => r_object_image::generate_mips_encoded(image, filter, space, format),
			Plan::Normal(bc) => normal_chain(image, bc),
		}
	}
}

/// How an upload takes its levels ([`super::Renderer::plan`]).
#[derive(Clone, Copy, Debug)]
enum Plan {
	/// An image file's colour, as a Roblox client builds it (made whole)
	Client,
	/// r_object_image::generate_mips_encoded's chain: its filter, space and format
	Chain(r_object_image::MipFilter, r_object_image::MipSpace, r_object_image::PixelFormat),
	/// [`normal_chain`], BC5 where the device takes it
	Normal(bool),
}

/// A chain made from its first level's rows as they are decoded.
enum Rows {
	Chain(r_object_image::ChainEncoder),
	Normal(NormalChain),
}

impl Plan {
	/// The chain of a `width` x `height` first level coming a row at a time, where one takes rows.
	fn rows(self, width: u32, height: u32) -> Option<Rows> {
		match self {
			Plan::Client => None,
			Plan::Chain(filter, space, format) => r_object_image::ChainEncoder::new(width, height, filter, space, format, true).map(Rows::Chain),
			Plan::Normal(bc) => NormalChain::new(width, height, bc, true).map(Rows::Normal),
		}
	}
}

impl Rows {
	fn push(&mut self, row: &[u8]) {
		match self {
			Rows::Chain(chain) => chain.push(row),
			Rows::Normal(chain) => chain.push(row),
		}
	}

	fn finish(self, has_alpha: bool) -> r_object_image::Image {
		match self {
			Rows::Chain(chain) => chain.finish(has_alpha),
			Rows::Normal(chain) => chain.finish(has_alpha),
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn layouts_pad_rows_and_round_blocks() {
		let (levels, size) = layout(r_object_image::PixelFormat::Bc1, 13, 6, 4);
		assert_eq!(levels.len(), 4);
		// 4 blocks of 8 bytes a row, 2 rows of blocks, padded to 256
		assert_eq!((levels[0].row, levels[0].padded, levels[0].rows), (32, 256, 2));
		assert_eq!((levels[0].extent.width, levels[0].extent.height), (16, 8));
		// 1 x 1: a whole block
		assert_eq!((levels[3].row, levels[3].rows, levels[3].extent.width), (8, 1, 4));
		assert_eq!(size, levels.iter().map(|level| level.padded * level.rows).sum::<u64>());
		let (levels, _) = layout(r_object_image::PixelFormat::Rgba8, 100, 3, 2);
		assert_eq!((levels[1].row, levels[1].padded, levels[1].rows, levels[1].offset), (200, 256, 1, 3 * 512));
	}

	/// A SurfaceAppearance's EmissiveMask image is drawn as its red alone, box-filtered on the stored values into the
	/// smaller levels (`mask_key`; here its upload stands in for a transcode not cached offline): a red checker of 0 and
	/// 255 under blue, green and a varying alpha reads 127.5 at every level above 0, where a colour map's chain in linear
	/// light would read 188.
	#[test]
	fn emissive_masks_box_filter_their_red() {
		let state = std::env::temp_dir().join(format!("r-object-emissive-mask-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&state);
		std::fs::create_dir_all(&state).unwrap();
		let config = r_object_assets::AssetConfig { offline: true, studio_content: Some(state.join("no-studio")), ..r_object_assets::AssetConfig::new(&state) };
		let renderer = super::super::Renderer::new(super::super::test_gpu(), r_object_assets::Assets::new(config)).expect("a renderer");
		let uri = "rbxassetid://7171717";
		let rgba: Vec<u8> = (0..16 * 16).flat_map(|index| [if (index % 16 + index / 16) % 2 == 0 { 255 } else { 0 }, 90, 200, (index * 7 % 256) as u8]).collect();
		let png = state.join("mask.png");
		crate::output::write_png(&png, 16, 16, &rgba, true).unwrap();
		// the asset cache's layout (r_object_assets: FNV-1a 128 of the URI)
		let mut hash = 0x6c62272e07bb014262b821756295c58du128;
		for byte in uri.as_bytes() {
			hash ^= *byte as u128;
			hash = hash.wrapping_mul(0x0000000001000000000000000000013b);
		}
		let hex = format!("{hash:032x}");
		let dir = state.join("assets").join(&hex[..2]);
		std::fs::create_dir_all(&dir).unwrap();
		let bytes = std::fs::read(&png).unwrap();
		std::fs::write(dir.join(format!("{hex}.bin")), &bytes).unwrap();
		std::fs::write(dir.join(format!("{hex}.json")), serde_json::json!({"uri": uri, "fetched_at": 1, "source_host": "test", "size": bytes.len(), "kind": "png"}).to_string()).unwrap();

		let key = mask_key(uri);
		assert_ne!(key, super::super::transcode::image_key(uri));
		assert!(key.ends_with(uri));
		// content that is not an asset keeps its image key
		assert_eq!(mask_key("rbxasset://textures/x.png"), super::super::transcode::image_key("rbxasset://textures/x.png"));
		let (image, stand_in) = renderer.texture_image(&key, TextureUse::Color).expect("the upload").into_parts();
		assert!(stand_in.is_some(), "the upload stands in for the transcode");
		let rgba = r_object_image::to_rgba8(&image);
		assert_eq!(rgba.levels.len(), 5);
		for level in 1..rgba.levels.len() {
			let red: Vec<f32> = rgba.levels[level].chunks_exact(4).map(|texel| texel[0] as f32).collect();
			let mean = red.iter().sum::<f32>() / red.len() as f32;
			assert!((mean - 127.5).abs() < 3.0, "level {level}: red {mean}");
		}
		drop(renderer);
		let _ = std::fs::remove_dir_all(&state);
	}

	#[test]
	fn normal_mips_renormalise_the_averaged_normals() {
		// unit normals (0, 0.707, 0.707) twice and (0, 0, 1) twice: their sum normalised has
		// y = 0.383, where a box filter of the stored values gives 0.354
		let tilt = (0.5f32.sqrt() * 127.5 + 127.5).round() as u8;
		let texels = [[128, tilt, 255, 255], [128, tilt, 255, 255], [128, 128, 255, 255], [128, 128, 255, 255]];
		let mut image = r_object_image::Image::from_rgba8(2, 2, texels.iter().flatten().copied().collect());
		normal_mips(&mut image);
		assert_eq!(image.levels.len(), 2);
		let y = image.levels[1][1] as f32 / 127.5 - 1.0;
		assert!((y - 0.383).abs() < 0.01, "y {y}");
	}

	/// A normal map's chain made a row at a time is normal_mips' then encode_bc5's, bit for bit and
	/// with the same flags: sides that halve evenly (streamed), thin and unit ones, odd ones (made
	/// whole), with and without BC, and alpha that varies.
	#[test]
	fn normal_chains_match_normal_mips_bit_for_bit() {
		let mut seed = 4242u32;
		let mut next = move || {
			seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
			(seed >> 24) as u8
		};
		for (width, height) in [(16u32, 16u32), (32, 8), (8, 32), (64, 4), (4, 4), (2, 2), (1, 1), (1, 8), (12, 12), (20, 8), (6, 4)] {
			let pixels: Vec<u8> = (0..width * height).flat_map(|_| [next(), next(), 255, next()]).collect();
			for bc in [false, true] {
				let mut expected = r_object_image::Image::from_rgba8(width, height, pixels.clone());
				normal_mips(&mut expected);
				let expected = r_object_image::encode_bc5(&expected).filter(|_| bc).unwrap_or(expected);
				let got = normal_chain(r_object_image::Image::from_rgba8(width, height, pixels.clone()), bc);
				assert_eq!((got.format, got.has_alpha, got.srgb, got.dxt5nm), (expected.format, expected.has_alpha, expected.srgb, expected.dxt5nm), "{width} x {height} bc {bc}");
				assert!(got.levels == expected.levels, "{width} x {height} bc {bc}");
				// fed a decoded PNG's rows
				if let Some(mut chain) = NormalChain::new(width, height, bc, true) {
					for row in pixels.chunks_exact(width as usize * 4) {
						chain.push(row);
					}
					let rows = chain.finish(expected.has_alpha);
					assert_eq!((rows.format, rows.has_alpha, rows.srgb, rows.dxt5nm, rows.width), (expected.format, expected.has_alpha, expected.srgb, expected.dxt5nm, expected.width), "rows {width} x {height} bc {bc}");
					assert!(rows.levels == expected.levels, "rows {width} x {height} bc {bc}");
				}
			}
		}
	}

	#[test]
	fn mask_layer_matches_full_expand_reference_bit_for_bit() {
		let pixels: Vec<u8> = (0..16 * 16).flat_map(|i| [(i * 19 % 256) as u8, (i * 7 % 256) as u8, (i * 3 % 256) as u8, 255]).collect();
		let mut rgba = r_object_image::Image::from_rgba8(16, 16, pixels);
		r_object_image::generate_mips(&mut rgba);
		let bc4 = r_object_image::encode_bc4(&rgba).unwrap();
		for src in [rgba, bc4] {
			for bc in [false, true] {
				let mut expected = r_object_image::to_rgba8(&src);
				expected.levels.truncate(1);
				r_object_image::generate_mips(&mut expected);
				let expected = r_object_image::encode_bc4(&expected).filter(|_| bc).unwrap_or(expected);
				let got = mask_layer(src.clone(), bc);
				assert_eq!(got.format, expected.format);
				assert_eq!(got.levels, expected.levels);
			}
		}
	}
}
