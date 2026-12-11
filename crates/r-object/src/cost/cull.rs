//! What a camera skips before drawing, as Roblox's renderer does: what lies outside the view
//! (frustum culling, per instance) and what is hidden behind occluders (occlusion culling).
//!
//! Roblox's occlusion culling (live since December 2024) rasterizes occluders into a depth buffer on
//! a thread of its own and tests each object's screen-space bounding box against it, not its
//! polygons; block parts are its cheapest occluders, low-poly meshes work too and "high detail"
//! meshes are left out (Roblox staff on the DevForum, notes/cost.md "Occlusion"). This is the same
//! scheme in software at a fixed resolution: occluder triangles facing the camera at their nearest
//! depth per pixel, an object hidden when no pixel of its box's screen rectangle lies behind its
//! nearest point.

use glam::{Affine3A, Mat4, Vec3, Vec4};
use rayon::prelude::*;

use crate::render::camera::Camera;

/// Width of the occlusion buffer (its height follows the view's aspect).
pub const BUFFER_WIDTH: u32 = 256;

/// How far outside a triangle (in barycentric weight) a pixel centre still counts as inside it.
const EDGE: f32 = 1e-5;

/// The side of the tiles [`Culler::visible`] reads the furthest depth of, in pixels, and the fewest pixels
/// of a box's rectangle it reads by tiles (a smaller one's pixels are read as quickly one by one).
const TILE: u32 = 8;
const TILED_PIXELS: i64 = 4 * (TILE * TILE) as i64;

/// The depth nearer than which an occluder hides a box whose nearest point lies at `nearest`: an occluder at the box's
/// own nearest depth (its front face) does not hide it.
fn hiding_limit(nearest: f32) -> f32 {
	nearest * (1.0 - 1e-4) - 1e-3
}

/// What [`Culler::visible`] reads of a box: its screen rectangle (first and last x, then y, all in) and the depth a
/// pixel there hides it nearer than ([`Culler::tests_only`]).
#[derive(Clone, Copy, Debug)]
pub struct Test {
	pixels: (i64, i64, i64, i64),
	limit: f32,
}

/// The view as the culling sees it: world-to-view transform, projection and the depth buffer.
#[derive(Clone)]
pub struct Culler {
	view: Affine3A,
	projection: Mat4,
	near: f32,
	width: u32,
	height: u32,
	/// Distance along the view axis of the nearest occluder at each pixel (infinity: none).
	depth: Vec<f32>,
	/// Which occluder wrote each pixel ([`Culler::occlude_as`]; `u16::MAX`: none).
	owner: Vec<u16>,
	/// The occluder [`Culler::occlude`] writes as.
	writer: u16,
	/// A pixel already nearer than anything a triangle can write there is passed over ([`Culler::fill`]; off in a test
	/// comparing the buffers without it)
	skips_nearer: bool,
	/// The pixels passed over so (a test's count that it happens)
	#[cfg(test)]
	passed_over: std::cell::Cell<usize>,
	/// The pixels some box to be tested reads, a bit each, row by row in [`Culler::words`] words a row (x 0 the lowest bit
	/// of a row's first word) ([`Culler::tests_only`]; None: every pixel): [`Culler::occlude`] writes no other.
	reads: Option<Vec<u64>>,
	/// The furthest depth in each tile of TILE x TILE pixels, row by row: made when a box is first tested
	/// after an occluder was drawn ([`Culler::furthest`]).
	tiles: std::sync::OnceLock<Vec<f32>>,
	/// Frustum planes (inward normals, w the offset) in world space.
	planes: [Vec4; 6],
	pub eye: Vec3,
	pub forward: Vec3,
}

/// The bits of a 64-pixel word from pixel `first` to `last` of it (either may lie past the word's ends)
fn span_bits(first: i32, last: i32) -> u64 {
	let (first, last) = (first.max(0), last.min(63));
	if first > last {
		return 0;
	}
	(u64::MAX >> (63 - last)) & (u64::MAX << first)
}

/// A world box as [`Culler::visible`] tests it: its nearest depth and its screen rectangle's first and last pixels.
type Tested = (f32, (i64, i64), (i64, i64));

/// A screen triangle's corner: pixel x and y, and depth
type Corner = (f32, f32, f32);

/// Kill switch: `R_OBJECT_SIMD_OCCLUDE=0` restores the original scalar Rayon path in [`Culler::occlude_all`].
pub fn simd_occlude_enabled() -> bool {
	static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
	*ON.get_or_init(|| !std::env::var("R_OBJECT_SIMD_OCCLUDE").is_ok_and(|value| value == "0" || value.eq_ignore_ascii_case("off")))
}

/// The rows of a band [`Culler::occlude_all`] fills on a thread of its own (legacy Rayon mode),
/// and the fewest screen triangles it fills in bands; and the L1-cache-resident row band height
/// used by the zero-Rayon SIMD path (`16 * 256 * (4 + 2) = 24 KiB`).
const BAND_ROWS: usize = 8;
const SIMD_BAND_ROWS: usize = 16;
const BANDED_TRIANGLES: usize = 16;

/// A screen triangle set up for filling ([`Culler::fill`]): its corners (pixel x and y, and depth), twice its signed
/// area, its pixels' first and last columns and rows, its corners' 1/depth, and the depth no further than which a pixel
/// keeps what it holds without being computed
struct Fill {
	corners: [(f32, f32, f32); 3],
	area: f32,
	columns: (i32, i32),
	rows: (i32, i32),
	inverse: [f32; 3],
	below: f32,
}

impl Fill {
	/// None for a triangle of no area or one off the buffer (`width` by `height` pixels)
	fn new(a: (f32, f32, f32), b: (f32, f32, f32), c: (f32, f32, f32), width: u32, height: u32, skips_nearer: bool) -> Option<Self> {
		let area = (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0);
		if area.abs() < 1e-9 {
			return None;
		}
		let min_x = a.0.min(b.0).min(c.0).floor().max(0.0) as i32;
		let max_x = a.0.max(b.0).max(c.0).ceil().min(width as f32 - 1.0) as i32;
		let min_y = a.1.min(b.1).min(c.1).floor().max(0.0) as i32;
		let max_y = a.1.max(b.1).max(c.1).ceil().min(height as f32 - 1.0) as i32;
		if min_x > max_x || min_y > max_y {
			return None;
		}
		let inverse = [1.0 / a.2.max(1e-6), 1.0 / b.2.max(1e-6), 1.0 / c.2.max(1e-6)];
		// What a pixel within EDGE of the triangle gets is at least its nearest corner's depth over 1 + 2 EDGE (the weights
		// sum to 1, none below -EDGE), less rounding: a pixel holding a depth no further than `below` keeps it, and is not
		// computed. Not when a corner is so much nearer than another that weights within EDGE could take the sum
		// through 0 (a depth below 0 is written over anything).
		let (low, high) = (inverse[0].min(inverse[1]).min(inverse[2]), inverse[0].max(inverse[1]).max(inverse[2]));
		let below = if skips_nearer && high * 4.0 * EDGE <= low { (1.0 / high) * (1.0 - 1e-4) } else { f32::NEG_INFINITY };
		Some(Self { corners: [a, b, c], area, columns: (min_x, max_x), rows: (min_y, max_y), inverse, below })
	}

	/// Fills its pixels in rows `from` to `to` (both in, within its own) as `writer` (keeping the nearest depth,
	/// perspective-correct: 1/depth interpolated), of a band of rows from `first` on of a buffer `width` pixels wide
	/// (`depths` and `owners` the band's), only those `reads` marks if given ([`Culler::reads`], `words` a row): the pixels
	/// passed over as no nearer than it can write ([`Fill::below`])
	#[allow(clippy::too_many_arguments)]
	fn write_rows(&self, (from, to): (i32, i32), first: i32, width: u32, writer: u16, reads: Option<&[u64]>, words: usize, depths: &mut [f32], owners: &mut [u16]) -> usize {
		#[cfg(target_arch = "x86_64")]
		if simd_occlude_enabled() && std::arch::is_x86_feature_detected!("avx2") {
			// SAFETY: `avx2` feature support was checked immediately above; `write_rows_avx2` validates
			// all slice lengths and coordinate ranges before any SIMD load/store.
			return unsafe { write_rows_avx2(self, (from, to), first, width, writer, reads, words, depths, owners) };
		}
		self.write_rows_scalar((from, to), first, width, writer, reads, words, depths, owners)
	}

	#[allow(clippy::too_many_arguments)]
	fn write_pixel_scalar(&self, x: i32, y: i32, py: f32, first: i32, width: u32, writer: u16, depths: &mut [f32], owners: &mut [u16]) -> usize {
		let [a, b, c] = self.corners;
		let index = ((y - first) as u32 * width + x as u32) as usize;
		if depths[index] <= self.below {
			return 1;
		}
		let px = x as f32 + 0.5;
		let w0 = ((b.0 - px) * (c.1 - py) - (b.1 - py) * (c.0 - px)) / self.area;
		let w1 = ((c.0 - px) * (a.1 - py) - (c.1 - py) * (a.0 - px)) / self.area;
		let w2 = 1.0 - w0 - w1;
		// a pixel centre on an edge two triangles share belongs to both: by exact signs a rounding
		// either way left it to neither, a crack the wall's diagonal let a box behind it show through
		// (a 4:3 view's centre column and row run through pixel centres)
		if w0 < -EDGE || w1 < -EDGE || w2 < -EDGE {
			return 0;
		}
		let depth = 1.0 / (w0 * self.inverse[0] + w1 * self.inverse[1] + w2 * self.inverse[2]);
		if depth < depths[index] {
			depths[index] = depth;
			owners[index] = writer;
		}
		0
	}

	#[allow(clippy::too_many_arguments)]
	fn write_rows_scalar(&self, (from, to): (i32, i32), first: i32, width: u32, writer: u16, reads: Option<&[u64]>, words: usize, depths: &mut [f32], owners: &mut [u16]) -> usize {
		let (min_x, max_x) = self.columns;
		let mut passed_over = 0;
		for y in from..=to {
			let py = y as f32 + 0.5;
			match reads {
				// (each pixel of the row's span some test reads, left to right)
				Some(reads) => {
					let row = &reads[y as usize * words..(y as usize + 1) * words];
					let (first_word, last_word) = (min_x as usize / 64, max_x as usize / 64);
					for (word, read) in (first_word..=last_word).zip(&row[first_word..=last_word]) {
						let base = (word * 64) as i32;
						let mut bits = read & span_bits(min_x - base, max_x - base);
						while bits != 0 {
							passed_over += self.write_pixel_scalar(base + bits.trailing_zeros() as i32, y, py, first, width, writer, depths, owners);
							bits &= bits - 1;
						}
					}
				}
				None => {
					for x in min_x..=max_x {
						passed_over += self.write_pixel_scalar(x, y, py, first, width, writer, depths, owners);
					}
				}
			}
		}
		passed_over
	}
}

/// Zero-Rayon 8-wide AVX2 SIMD rasterizer with bit-exact IEEE-754 parity against `Fill::write_rows_scalar`
/// (no FMA, no approximate reciprocals, exact NaN semantics via `_CMP_NLE_UQ` / `_CMP_NLT_UQ` / `_CMP_LT_OQ`).
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[allow(clippy::too_many_arguments)]
unsafe fn write_rows_avx2(
	fill: &Fill,
	(from, to): (i32, i32),
	first: i32,
	width: u32,
	writer: u16,
	reads: Option<&[u64]>,
	words: usize,
	depths: &mut [f32],
	owners: &mut [u16],
) -> usize {
	use std::arch::x86_64::*;

	if from < 0 || from > to || from < first {
		return 0;
	}
	let [a, b, c] = fill.corners;
	let (min_x, max_x) = fill.columns;
	if min_x < 0 || max_x < min_x || max_x >= width as i32 {
		return 0;
	}
	let width_usize = width as usize;
	let needed = ((to - first) as usize + 1).saturating_mul(width_usize);
	if needed > depths.len() || needed > owners.len() {
		return fill.write_rows_scalar((from, to), first, width, writer, reads, words, depths, owners);
	}
	if let Some(r) = reads {
		let read_needed = (to as usize + 1).saturating_mul(words);
		if read_needed > r.len() || words.saturating_mul(64) < width_usize {
			return fill.write_rows_scalar((from, to), first, width, writer, reads, words, depths, owners);
		}
	}

	let v_ax = _mm256_set1_ps(a.0);
	let v_bx = _mm256_set1_ps(b.0);
	let v_cx = _mm256_set1_ps(c.0);
	let v_area = _mm256_set1_ps(fill.area);
	let v_neg_edge = _mm256_set1_ps(-EDGE);
	let v_one = _mm256_set1_ps(1.0);
	let v_inv0 = _mm256_set1_ps(fill.inverse[0]);
	let v_inv1 = _mm256_set1_ps(fill.inverse[1]);
	let v_inv2 = _mm256_set1_ps(fill.inverse[2]);
	let v_below = _mm256_set1_ps(fill.below);
	let v_offsets = _mm256_setr_ps(0.5, 1.5, 2.5, 3.5, 4.5, 5.5, 6.5, 7.5);
	let v_writer = _mm_set1_epi16(writer as i16);

	let mut passed_over = 0usize;
	let first_block = (min_x as usize) / 8;
	let last_block = (max_x as usize) / 8;
	let first_word = first_block / 8;
	let last_word = last_block / 8;

	for y in from..=to {
		let read_row = reads.map(|r| &r[y as usize * words..(y as usize + 1) * words]);
		if let Some(rr) = read_row {
			let mut any = 0u64;
			for &w in &rr[first_word..=last_word] {
				any |= w;
			}
			if any == 0 {
				continue;
			}
		}
		let py = y as f32 + 0.5;
		let v_cy_py = _mm256_set1_ps(c.1 - py);
		let v_by_py = _mm256_set1_ps(b.1 - py);
		let v_ay_py = _mm256_set1_ps(a.1 - py);
		let row_off = (y - first) as usize * width_usize;

		for block in first_block..=last_block {
			let x0 = block * 8;
			let x0_i32 = x0 as i32;
			if x0 + 8 > width_usize {
				let hi = max_x.min(width as i32 - 1);
				for x in x0_i32.max(min_x)..=hi {
					if let Some(rr) = read_row
						&& (rr[x as usize / 64] >> (x as usize & 63)) & 1 == 0
					{
						continue;
					}
					passed_over += fill.write_pixel_scalar(x, y, py, first, width, writer, depths, owners);
				}
				continue;
			}
			let lo_lane = (min_x - x0_i32).max(0) as u32;
			let hi_lane = (max_x - x0_i32).min(7) as u32;
			let span_mask: u32 = ((0xFFu32 >> (7 - hi_lane)) & (0xFFu32 << lo_lane)) & 0xFF;
			let lane_mask: u32 = match read_row {
				Some(rr) => {
					let word = rr[block / 8];
					let byte = ((word >> ((block & 7) * 8)) & 0xFF) as u32;
					byte & span_mask
				}
				None => span_mask,
			};
			if lane_mask == 0 {
				continue;
			}

			let idx = row_off + x0;
			// SAFETY: Verified above: `row_off + width_usize <= depths.len()` and `x0 + 8 <= width_usize`.
			let d_cur = unsafe { _mm256_loadu_ps(depths.as_ptr().add(idx)) };
			// `_CMP_NLE_UQ` is true iff `!(d_cur <= below)` (exact NaN parity with scalar `<=`).
			let keep_going = _mm256_cmp_ps::<_CMP_NLE_UQ>(d_cur, v_below);
			let keep_mask = (_mm256_movemask_ps(keep_going) as u32) & lane_mask;
			passed_over += (lane_mask & !keep_mask).count_ones() as usize;
			if keep_mask == 0 {
				continue;
			}

			let v_px = _mm256_add_ps(_mm256_set1_ps(x0_i32 as f32), v_offsets);
			let bx_px = _mm256_sub_ps(v_bx, v_px);
			let cx_px = _mm256_sub_ps(v_cx, v_px);
			let ax_px = _mm256_sub_ps(v_ax, v_px);

			let w0_num = _mm256_sub_ps(_mm256_mul_ps(bx_px, v_cy_py), _mm256_mul_ps(v_by_py, cx_px));
			let w0 = _mm256_div_ps(w0_num, v_area);

			let w1_num = _mm256_sub_ps(_mm256_mul_ps(cx_px, v_ay_py), _mm256_mul_ps(v_cy_py, ax_px));
			let w1 = _mm256_div_ps(w1_num, v_area);

			let w2 = _mm256_sub_ps(_mm256_sub_ps(v_one, w0), w1);

			// `_CMP_NLT_UQ` is true iff `!(w < -EDGE)` (exact NaN parity with scalar `<`).
			let in0 = _mm256_cmp_ps::<_CMP_NLT_UQ>(w0, v_neg_edge);
			let in1 = _mm256_cmp_ps::<_CMP_NLT_UQ>(w1, v_neg_edge);
			let in2 = _mm256_cmp_ps::<_CMP_NLT_UQ>(w2, v_neg_edge);
			let inside = _mm256_and_ps(_mm256_and_ps(in0, in1), in2);
			let inside_mask = (_mm256_movemask_ps(inside) as u32) & keep_mask;
			if inside_mask == 0 {
				continue;
			}

			let denom = _mm256_add_ps(_mm256_add_ps(_mm256_mul_ps(w0, v_inv0), _mm256_mul_ps(w1, v_inv1)), _mm256_mul_ps(w2, v_inv2));
			let depth = _mm256_div_ps(v_one, denom);

			// `_CMP_LT_OQ` is true iff `depth < d_cur` (false if either operand is NaN).
			let nearer = _mm256_cmp_ps::<_CMP_LT_OQ>(depth, d_cur);
			let write_mask = (_mm256_movemask_ps(nearer) as u32) & inside_mask;
			if write_mask == 0 {
				continue;
			}

			if write_mask == 0xFF {
				// SAFETY: `idx + 8 <= depths.len()` and `idx + 8 <= owners.len()`.
				unsafe {
					_mm256_storeu_ps(depths.as_mut_ptr().add(idx), depth);
					_mm_storeu_si128(owners.as_mut_ptr().add(idx) as *mut __m128i, v_writer);
				}
			} else {
				let bits = _mm256_set1_epi32(write_mask as i32);
				let bit_pos = _mm256_setr_epi32(1, 2, 4, 8, 16, 32, 64, 128);
				let mask_i32 = _mm256_cmpeq_epi32(_mm256_and_si256(bits, bit_pos), bit_pos);
				let d_out = _mm256_blendv_ps(d_cur, depth, _mm256_castsi256_ps(mask_i32));
				let lo128 = _mm256_castsi256_si128(mask_i32);
				let hi128 = _mm256_extracti128_si256::<1>(mask_i32);
				let mask_i16 = _mm_packs_epi32(lo128, hi128);
				// SAFETY: `idx + 8 <= depths.len()` and `idx + 8 <= owners.len()`.
				unsafe {
					_mm256_storeu_ps(depths.as_mut_ptr().add(idx), d_out);
					let o_ptr = owners.as_mut_ptr().add(idx) as *mut __m128i;
					let o_cur = _mm_loadu_si128(o_ptr);
					let o_out = _mm_blendv_epi8(o_cur, v_writer, mask_i16);
					_mm_storeu_si128(o_ptr, o_out);
				}
			}
		}
	}
	passed_over
}

impl Culler {
	pub fn new(camera: &Camera, aspect: f32) -> Self {
		let view = camera.world.inverse();
		let projection = Mat4::perspective_rh(camera.fov.to_radians(), aspect, camera.near.max(0.01), 100_000.0);
		let clip = projection * Mat4::from(view);
		let rows = [clip.row(0), clip.row(1), clip.row(2), clip.row(3)];
		let planes = [rows[3] + rows[0], rows[3] - rows[0], rows[3] + rows[1], rows[3] - rows[1], rows[3] + rows[2], rows[3] - rows[2]].map(|plane| plane / plane.truncate().length().max(1e-12));
		let width = BUFFER_WIDTH;
		let height = ((BUFFER_WIDTH as f32 / aspect.max(0.01)).round() as u32).clamp(16, 4096);
		Self {
			view,
			projection,
			near: camera.near.max(0.01),
			width,
			height,
			depth: vec![f32::INFINITY; (width * height) as usize],
			owner: vec![u16::MAX; (width * height) as usize],
			writer: u16::MAX,
			skips_nearer: true,
			#[cfg(test)]
			passed_over: Default::default(),
			reads: None,
			tiles: std::sync::OnceLock::new(),
			planes,
			eye: camera.eye,
			forward: -Vec3::from(camera.world.matrix3.z_axis),
		}
	}

	/// Whether a world box touches the view frustum.
	pub fn in_frustum(&self, (min, max): (Vec3, Vec3)) -> bool {
		self.planes.iter().all(|plane| {
			let normal = plane.truncate();
			// the box corner furthest along the plane's normal
			let corner = Vec3::new(if normal.x >= 0.0 { max.x } else { min.x }, if normal.y >= 0.0 { max.y } else { min.y }, if normal.z >= 0.0 { max.z } else { min.z });
			normal.dot(corner) + plane.w >= 0.0
		})
	}

	/// Distance of a world point along the view axis.
	pub fn depth_of(&self, point: Vec3) -> f32 {
		(point - self.eye).dot(self.forward)
	}

	/// Pixel coordinates (x right, y down) and depth of a view-space point in front of the near plane.
	fn project(&self, view_point: Vec3) -> (f32, f32, f32) {
		let clip = self.projection * view_point.extend(1.0);
		let ndc = clip.truncate() / clip.w;
		((ndc.x * 0.5 + 0.5) * self.width as f32, (0.5 - ndc.y * 0.5) * self.height as f32, -view_point.z)
	}

	/// Rasterizes an occluder's triangles, its pixels marked as written by `owner`.
	pub fn occlude_as(&mut self, triangles: &[[Vec3; 3]], owner: u16) {
		self.writer = owner;
		for triangle in triangles {
			self.occlude(*triangle);
		}
		self.writer = u16::MAX;
	}

	/// Rasterizes one occluder triangle (world space) at its nearest depth per pixel, unless it faces
	/// away: Roblox's occluders are one-sided (a map's ceiling mesh under the camera hid only
	/// what its upward faces cover; notes/cost.md "Occlusion").
	pub fn occlude(&mut self, triangle: [Vec3; 3]) {
		let (screen, count) = self.screen(triangle);
		for [a, b, c] in screen.into_iter().take(count) {
			self.fill(a, b, c);
		}
	}

	/// [`Culler::occlude_as`] of each of `occluders` in turn (its triangles and owner), the buffer filled in bands of
	/// [`BAND_ROWS`] rows at once on rayon's threads: a pixel is written by the triangles covering it in the same order
	/// with the same numbers, a band's its own, so the buffer is the same.
	pub fn occlude_all<'t>(&mut self, occluders: impl IntoIterator<Item = (&'t [[Vec3; 3]], u16)>) {
		let use_simd = simd_occlude_enabled();
		let words = self.words();
		let (reads_min_y, reads_max_y) = if let Some(reads) = self.reads.as_deref() {
			let mut min_y = i32::MAX;
			let mut max_y = -1i32;
			for y in 0..self.height as usize {
				let row = &reads[y * words..(y + 1) * words];
				if row.iter().any(|&w| w != 0) {
					let yi = y as i32;
					min_y = min_y.min(yi);
					max_y = max_y.max(yi);
				}
			}
			if min_y > max_y {
				return;
			}
			(min_y, max_y)
		} else {
			(0, self.height as i32 - 1)
		};

		let mut fills = Vec::new();
		if use_simd {
			let rows = SIMD_BAND_ROWS;
			let band_count = (self.height as usize).div_ceil(rows);
			let mut band_reads: Vec<u64> = if let Some(reads) = self.reads.as_deref() {
				let mut br = vec![0u64; band_count * words];
				for b in 0..band_count {
					let y_start = b * rows;
					let y_end = ((b + 1) * rows).min(self.height as usize);
					let dst = &mut br[b * words..(b + 1) * words];
					for y in y_start..y_end {
						let src = &reads[y * words..(y + 1) * words];
						for k in 0..words {
							dst[k] |= src[k];
						}
					}
				}
				br
			} else {
				Vec::new()
			};
			let mut band_bins: Vec<Vec<u32>> = (0..band_count).map(|_| Vec::new()).collect();
			for (triangles, owner) in occluders {
				for triangle in triangles {
					let (screen, count) = self.screen(*triangle);
					for &[a, b, c] in screen.iter().take(count) {
						let Some(fill) = Fill::new(a, b, c, self.width, self.height, self.skips_nearer) else {
							continue;
						};
						if fill.rows.1 < reads_min_y || fill.rows.0 > reads_max_y {
							continue;
						}
						let b0 = (fill.rows.0.max(reads_min_y) as usize) / rows;
						let b1 = (fill.rows.1.min(reads_max_y) as usize) / rows;
						let idx = fills.len() as u32;
						let mut pushed = false;
						if !band_reads.is_empty() {
							let (min_x, max_x) = fill.columns;
							let w0 = (min_x as usize) / 64;
							let w1 = (max_x as usize) / 64;
							for (b, bin) in band_bins.iter_mut().enumerate().take(b1 + 1).skip(b0) {
								let br = &band_reads[b * words..(b + 1) * words];
								let hit = br[w0..=w1].iter().enumerate().any(|(off, &word)| {
									let base = ((w0 + off) * 64) as i32;
									(word & span_bits(min_x - base, max_x - base)) != 0
								});
								if hit {
									bin.push(idx);
									pushed = true;
								}
							}
						} else {
							for bin in &mut band_bins[b0..=b1] {
								bin.push(idx);
							}
							pushed = true;
						}
						if pushed {
							fills.push((fill, owner));
						}
					}
				}
			}
			let _ = &mut band_reads;
			if fills.is_empty() {
				return;
			}
			self.tiles = std::sync::OnceLock::new();
			let (width, reads) = (self.width, self.reads.as_deref());
			let pixels = width as usize * rows;
			let mut passed_over = 0usize;
			for (index, (depths, owners)) in self.depth.chunks_mut(pixels).zip(self.owner.chunks_mut(pixels)).enumerate() {
				let bin = &band_bins[index];
				if bin.is_empty() {
					continue;
				}
				let first = (index * rows) as i32;
				let last = first + (depths.len() / width as usize) as i32 - 1;
				for &fi in bin {
					let (fill, owner) = &fills[fi as usize];
					passed_over += fill.write_rows((fill.rows.0.max(first), fill.rows.1.min(last)), first, width, *owner, reads, words, depths, owners);
				}
			}
			#[cfg(test)]
			self.passed_over.set(self.passed_over.get() + passed_over);
			#[cfg(not(test))]
			let _ = passed_over;
			return;
		}

		for (triangles, owner) in occluders {
			for triangle in triangles {
				let (screen, count) = self.screen(*triangle);
				fills.extend(screen.into_iter().take(count).filter_map(|[a, b, c]| Fill::new(a, b, c, self.width, self.height, self.skips_nearer)).map(|fill| (fill, owner)));
			}
		}
		if fills.is_empty() {
			return;
		}
		// (the tiles' furthest depths are of the buffer before these triangles)
		self.tiles = std::sync::OnceLock::new();
		let (width, reads) = (self.width, self.reads.as_deref());
		let band = |(index, (depths, owners)): (usize, (&mut [f32], &mut [u16])), rows: usize| {
			let first = (index * rows) as i32;
			let last = first + (depths.len() / width as usize) as i32 - 1;
			fills
				.iter()
				.filter(|(fill, _)| fill.rows.0 <= last && fill.rows.1 >= first)
				.map(|(fill, owner)| fill.write_rows((fill.rows.0.max(first), fill.rows.1.min(last)), first, width, *owner, reads, words, depths, owners))
				.sum::<usize>()
		};
		let rows = if fills.len() < BANDED_TRIANGLES { self.height as usize } else { BAND_ROWS };
		let pixels = width as usize * rows;
		let passed_over: usize = if rows >= self.height as usize {
			band((0, (&mut self.depth[..], &mut self.owner[..])), rows)
		} else {
			self.depth.par_chunks_mut(pixels).zip(self.owner.par_chunks_mut(pixels)).enumerate().map(|band_at| band(band_at, rows)).sum()
		};
		#[cfg(test)]
		self.passed_over.set(self.passed_over.get() + passed_over);
		#[cfg(not(test))]
		let _ = passed_over;
	}

	/// The screen triangles of an occluder triangle (world space), pixel x and y and depth at each corner, and how many
	/// there are: none when it faces away or lies before the near plane, two when the near plane cuts a corner off
	fn screen(&self, triangle: [Vec3; 3]) -> ([[Corner; 3]; 2], usize) {
		let mut screen = [[(0.0, 0.0, 0.0); 3]; 2];
		let points = triangle.map(|point| self.view.transform_point3(point));
		if (points[1] - points[0]).cross(points[2] - points[0]).dot(points[0]) >= 0.0 {
			return (screen, 0);
		}
		// clip against the near plane (view space looks down -Z)
		let near = -self.near;
		// at most 4 corners left (one plane cuts one corner off), on the stack: two allocations a
		// triangle were a grid view's most frequent ones
		let (mut polygon, mut corners) = ([Vec3::ZERO; 4], 0);
		for index in 0..3 {
			let (a, b) = (points[index], points[(index + 1) % 3]);
			let (a_in, b_in) = (a.z <= near, b.z <= near);
			if a_in {
				polygon[corners] = a;
				corners += 1;
			}
			if a_in != b_in {
				let t = (near - a.z) / (b.z - a.z);
				polygon[corners] = a + (b - a) * t;
				corners += 1;
			}
		}
		if corners < 3 {
			return (screen, 0);
		}
		let mut projected = [(0.0, 0.0, 0.0); 4];
		for (index, point) in polygon[..corners].iter().enumerate() {
			projected[index] = self.project(*point);
		}
		for index in 1..corners - 1 {
			screen[index - 1] = [projected[0], projected[index], projected[index + 1]];
		}
		(screen, corners - 2)
	}

	/// Fills a screen triangle, keeping the nearest depth (perspective-correct: 1/depth interpolated).
	fn fill(&mut self, a: (f32, f32, f32), b: (f32, f32, f32), c: (f32, f32, f32)) {
		let Some(fill) = Fill::new(a, b, c, self.width, self.height, self.skips_nearer) else {
			return;
		};
		// (the tiles' furthest depths are of the buffer before this triangle)
		if self.tiles.get().is_some() {
			self.tiles = std::sync::OnceLock::new();
		}
		let words = self.words();
		let passed_over = fill.write_rows(fill.rows, 0, self.width, self.writer, self.reads.as_deref(), words, &mut self.depth, &mut self.owner);
		#[cfg(test)]
		self.passed_over.set(self.passed_over.get() + passed_over);
		#[cfg(not(test))]
		let _ = passed_over;
	}

	/// The words of a row of [`Culler::reads`]
	fn words(&self) -> usize {
		self.width.div_ceil(64) as usize
	}

	/// The pixels of the occlusion buffer a world box covers on screen (its projected rectangle,
	/// clipped to the buffer), and its rectangle's longer side in pixels; a box reaching the near
	/// plane covers the whole buffer.
	pub fn screen_extent(&self, (min, max): (Vec3, Vec3)) -> (f32, f32) {
		let (mut low_x, mut low_y, mut high_x, mut high_y) = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
		for corner in 0..8 {
			let point = Vec3::new(if corner & 1 == 0 { min.x } else { max.x }, if corner & 2 == 0 { min.y } else { max.y }, if corner & 4 == 0 { min.z } else { max.z });
			let view_point = self.view.transform_point3(point);
			if -view_point.z <= self.near {
				let whole = (self.width * self.height) as f32;
				return (whole, self.width.max(self.height) as f32);
			}
			let (x, y, _) = self.project(view_point);
			low_x = low_x.min(x);
			low_y = low_y.min(y);
			high_x = high_x.max(x);
			high_y = high_y.max(y);
		}
		let width = high_x.min(self.width as f32) - low_x.max(0.0);
		let height = high_y.min(self.height as f32) - low_y.max(0.0);
		(width.max(0.0) * height.max(0.0), (high_x - low_x).max(high_y - low_y))
	}

	/// The occluder that hides most of a hidden box: the owner of most pixels in its screen
	/// rectangle (None when nothing marked hides it).
	pub fn hidden_by(&self, (min, max): (Vec3, Vec3)) -> Option<u16> {
		let (mut low_x, mut low_y, mut high_x, mut high_y) = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
		for corner in 0..8 {
			let point = Vec3::new(if corner & 1 == 0 { min.x } else { max.x }, if corner & 2 == 0 { min.y } else { max.y }, if corner & 4 == 0 { min.z } else { max.z });
			let view_point = self.view.transform_point3(point);
			if -view_point.z <= self.near {
				return None;
			}
			let (x, y, _) = self.project(view_point);
			low_x = low_x.min(x);
			low_y = low_y.min(y);
			high_x = high_x.max(x);
			high_y = high_y.max(y);
		}
		let x0 = (low_x.floor().max(0.0) as i64).min(self.width as i64 - 1);
		let x1 = (high_x.ceil() as i64 - 1).clamp(0, self.width as i64 - 1).max(x0);
		let y0 = (low_y.floor().max(0.0) as i64).min(self.height as i64 - 1);
		let y1 = (high_y.ceil() as i64 - 1).clamp(0, self.height as i64 - 1).max(y0);
		// pixels per owner: a rectangle holds a few, in runs (a map per box, one insert a pixel, was
		// a grid view's second most frequent allocation)
		let mut counts: Vec<(u16, u32)> = Vec::new();
		let mut last = usize::MAX;
		for y in y0..=y1 {
			for x in x0..=x1 {
				let owner = self.owner[(y as u32 * self.width + x as u32) as usize];
				if owner == u16::MAX {
					continue;
				}
				if counts.get(last).is_none_or(|(known, _)| *known != owner) {
					last = counts.iter().position(|(known, _)| *known == owner).unwrap_or_else(|| {
						counts.push((owner, 0));
						counts.len() - 1
					});
				}
				counts[last].1 += 1;
			}
		}
		counts.into_iter().max_by_key(|(owner, count)| (*count, u16::MAX - *owner)).map(|(owner, _)| owner)
	}

	/// The pixels [`Culler::visible`] reads for a world box: its screen rectangle (first and last, both in),
	/// with the box's nearest depth; None for a box reaching the near plane, which shows without reading any.
	fn tested(&self, (min, max): (Vec3, Vec3)) -> Option<Tested> {
		let mut nearest = f32::INFINITY;
		let (mut low_x, mut low_y, mut high_x, mut high_y) = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
		for corner in 0..8 {
			let point = Vec3::new(if corner & 1 == 0 { min.x } else { max.x }, if corner & 2 == 0 { min.y } else { max.y }, if corner & 4 == 0 { min.z } else { max.z });
			let view_point = self.view.transform_point3(point);
			if -view_point.z <= self.near {
				return None;
			}
			let (x, y, depth) = self.project(view_point);
			nearest = nearest.min(depth);
			low_x = low_x.min(x);
			low_y = low_y.min(y);
			high_x = high_x.max(x);
			high_y = high_y.max(y);
		}
		let x0 = (low_x.floor().max(0.0) as i64).min(self.width as i64 - 1);
		let x1 = (high_x.ceil() as i64 - 1).clamp(0, self.width as i64 - 1);
		let y0 = (low_y.floor().max(0.0) as i64).min(self.height as i64 - 1);
		let y1 = (high_y.ceil() as i64 - 1).clamp(0, self.height as i64 - 1);
		// boxes thinner than a pixel still cover the one they fall in
		let (x1, y1) = (x1.max(x0), y1.max(y0));
		Some((nearest, (x0, y0), (x1, y1)))
	}

	/// Has the buffer hold what [`Culler::visible`] reads of `boxes` alone, the only boxes to be tested: a pixel none of
	/// them reads is not written ([`Culler::occlude`]), the depth of every one they read is as before. Their tests, for
	/// [`Culler::may_hide`] (none of a box reaching the near plane: it shows without reading a pixel).
	pub fn tests_only(&mut self, boxes: impl IntoIterator<Item = (Vec3, Vec3)>) -> Vec<Test> {
		let tests: Vec<Test> = boxes.into_iter().filter_map(|bounds| self.tested(bounds)).map(|(nearest, (x0, y0), (x1, y1))| Test { pixels: (x0, y0, x1, y1), limit: hiding_limit(nearest) }).collect();
		let words = self.words();
		let mut reads = vec![0u64; words * self.height as usize];
		for test in &tests {
			let (x0, y0, x1, y1) = test.pixels;
			for y in y0 as usize..=y1 as usize {
				let row = &mut reads[y * words..(y + 1) * words];
				let (first, last) = (x0 as usize / 64, x1 as usize / 64);
				for (word, read) in (first..=last).zip(&mut row[first..=last]) {
					let base = (word * 64) as i32;
					*read |= span_bits(x0 as i32 - base, x1 as i32 - base);
				}
			}
		}
		self.reads = Some(reads);
		tests
	}

	/// Whether triangles within a world box may change what `tests` find ([`Culler::tests_only`]): write a pixel of a
	/// test's rectangle (their box's rectangle on screen a pixel wider on each side crosses it) nearer than its limit
	/// (their box's nearest corner is: what a triangle writes is no nearer than its nearest corner, 1/depth taken
	/// within EDGE of the triangle, nor than the box's by the view transform's rounding at the box's and the eye's
	/// distance from the origin). Writing no nearer than a test's limit, a pixel's depth stays on the same side of it.
	/// A box reaching the near plane, or one that does not project to a rectangle, may; an empty one never does.
	pub fn may_hide(&self, bounds: (Vec3, Vec3), tests: &[Test]) -> bool {
		self.may_hide_bounded(bounds, tests, None)
	}

	/// Aggregate screen-space rectangle and furthest limit across `tests`, for O(1) rejection in
	/// [`Culler::may_hide_bounded`].
	pub fn tests_envelope(tests: &[Test]) -> Option<(i64, i64, i64, i64, f32)> {
		let mut iter = tests.iter();
		let first = iter.next()?;
		let (mut x0, mut y0, mut x1, mut y1) = first.pixels;
		let mut max_limit = first.limit;
		for test in iter {
			x0 = x0.min(test.pixels.0);
			y0 = y0.min(test.pixels.1);
			x1 = x1.max(test.pixels.2);
			y1 = y1.max(test.pixels.3);
			max_limit = max_limit.max(test.limit);
		}
		Some((x0, y0, x1, y1, max_limit))
	}

	/// [`Culler::may_hide`] with an optional precomputed [`Culler::tests_envelope`] for O(1) rejection.
	pub fn may_hide_bounded(&self, (min, max): (Vec3, Vec3), tests: &[Test], envelope: Option<(i64, i64, i64, i64, f32)>) -> bool {
		if min.cmpgt(max).any() {
			return false;
		}
		let mut nearest = f32::INFINITY;
		let (mut low_x, mut low_y, mut high_x, mut high_y) = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
		for corner in 0..8 {
			let point = Vec3::new(if corner & 1 == 0 { min.x } else { max.x }, if corner & 2 == 0 { min.y } else { max.y }, if corner & 4 == 0 { min.z } else { max.z });
			let view_point = self.view.transform_point3(point);
			if -view_point.z <= self.near {
				return true;
			}
			let (x, y, depth) = self.project(view_point);
			nearest = nearest.min(depth);
			low_x = low_x.min(x);
			low_y = low_y.min(y);
			high_x = high_x.max(x);
			high_y = high_y.max(y);
		}
		if ![low_x, low_y, high_x, high_y, nearest].iter().all(|value| value.is_finite()) {
			return true;
		}
		// (a pixel is written when its centre lies in a triangle: within its rectangle's whole pixels)
		let (left, right) = (low_x.floor() as i64 - 1, high_x.ceil() as i64 + 1);
		let (top, bottom) = (low_y.floor() as i64 - 1, high_y.ceil() as i64 + 1);
		let slack = 1e-5 * (self.eye.abs().max_element() + min.abs().max(max.abs()).max_element()) + 1e-3;
		let floor = nearest * (1.0 - 1e-4) - slack;
		if let Some((ax0, ay0, ax1, ay1, max_limit)) = envelope
			&& (left > ax1 || right < ax0 || top > ay1 || bottom < ay0 || floor >= max_limit)
		{
			return false;
		}
		tests.iter().any(|test| {
			let (x0, y0, x1, y1) = test.pixels;
			left <= x1 && right >= x0 && top <= y1 && bottom >= y0 && floor < test.limit
		})
	}

	/// Whether a world box shows past the occluders: some pixel of its screen rectangle has nothing
	/// in front of the box's nearest point. A box reaching the near plane always shows.
	pub fn visible(&self, bounds: (Vec3, Vec3)) -> bool {
		let Some((nearest, (x0, y0), (x1, y1))) = self.tested(bounds) else {
			return true;
		};
		let limit = hiding_limit(nearest);
		if (x1 - x0 + 1) * (y1 - y0 + 1) < TILED_PIXELS {
			return self.shows((x0, y0), (x1, y1), limit);
		}
		// a wide rectangle by tiles: one whose furthest depth is nearer than the limit holds no pixel that
		// shows, one wholly inside the rectangle whose furthest is not holds one, and of the rest (those the
		// rectangle's edges cross) the pixels inside it are read. A hidden box read every pixel of its
		// rectangle: a wall across the view all of the buffer's, for each box behind it.
		let furthest = self.furthest();
		let (tile, across) = (TILE as i64, self.width.div_ceil(TILE) as i64);
		for ty in y0 / tile..=y1 / tile {
			for tx in x0 / tile..=x1 / tile {
				if furthest[(ty * across + tx) as usize] >= limit {
					let (left, top) = (tx * tile, ty * tile);
					let (right, bottom) = ((left + tile - 1).min(self.width as i64 - 1), (top + tile - 1).min(self.height as i64 - 1));
					let whole = left >= x0 && right <= x1 && top >= y0 && bottom <= y1;
					if whole || self.shows((left.max(x0), top.max(y0)), (right.min(x1), bottom.min(y1)), limit) {
						return true;
					}
				}
			}
		}
		false
	}

	/// [`Culler::visible`] reading every pixel of the box's rectangle, as it did before the tiles.
	#[cfg(test)]
	fn visible_by_pixels(&self, (min, max): (Vec3, Vec3)) -> bool {
		let mut nearest = f32::INFINITY;
		let (mut low_x, mut low_y, mut high_x, mut high_y) = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
		for corner in 0..8 {
			let point = Vec3::new(if corner & 1 == 0 { min.x } else { max.x }, if corner & 2 == 0 { min.y } else { max.y }, if corner & 4 == 0 { min.z } else { max.z });
			let view_point = self.view.transform_point3(point);
			if -view_point.z <= self.near {
				return true;
			}
			let (x, y, depth) = self.project(view_point);
			nearest = nearest.min(depth);
			low_x = low_x.min(x);
			low_y = low_y.min(y);
			high_x = high_x.max(x);
			high_y = high_y.max(y);
		}
		let x0 = (low_x.floor().max(0.0) as i64).min(self.width as i64 - 1);
		let x1 = (high_x.ceil() as i64 - 1).clamp(0, self.width as i64 - 1);
		let y0 = (low_y.floor().max(0.0) as i64).min(self.height as i64 - 1);
		let y1 = (high_y.ceil() as i64 - 1).clamp(0, self.height as i64 - 1);
		let (x1, y1) = (x1.max(x0), y1.max(y0));
		let limit = hiding_limit(nearest);
		for y in y0..=y1 {
			let row = (y as u32 * self.width) as usize;
			for x in x0..=x1 {
				if self.depth[row + x as usize] >= limit {
					return true;
				}
			}
		}
		false
	}

	/// Whether a pixel of the rectangle (first and last, both in) has nothing nearer than `limit`.
	fn shows(&self, (x0, y0): (i64, i64), (x1, y1): (i64, i64), limit: f32) -> bool {
		for y in y0..=y1 {
			let row = (y as u32 * self.width) as usize;
			for x in x0..=x1 {
				if self.depth[row + x as usize] >= limit {
					return true;
				}
			}
		}
		false
	}

	/// The furthest depth in each tile, as the buffer is now.
	fn furthest(&self) -> &[f32] {
		self.tiles.get_or_init(|| {
			let (across, down) = (self.width.div_ceil(TILE), self.height.div_ceil(TILE));
			let mut tiles = vec![f32::NEG_INFINITY; (across * down) as usize];
			for y in 0..self.height {
				let row = &self.depth[(y * self.width) as usize..((y + 1) * self.width) as usize];
				let tile_row = &mut tiles[(y / TILE * across) as usize..((y / TILE + 1) * across) as usize];
				for (tile, pixels) in tile_row.iter_mut().zip(row.chunks(TILE as usize)) {
					for depth in pixels {
						if *depth > *tile {
							*tile = *depth;
						}
					}
				}
			}
			tiles
		})
	}
}

/// The eight corners of a box: a part's (its CFrame and Size) or any oriented box.
pub fn box_corners(cframe: &Affine3A, size: Vec3) -> [Vec3; 8] {
	let half = size * 0.5;
	std::array::from_fn(|corner| {
		let local = Vec3::new(if corner & 1 == 0 { -half.x } else { half.x }, if corner & 2 == 0 { -half.y } else { half.y }, if corner & 4 == 0 { -half.z } else { half.z });
		cframe.transform_point3(local)
	})
}

/// The world-aligned box around an oriented one.
pub fn world_box(cframe: &Affine3A, size: Vec3) -> (Vec3, Vec3) {
	let extent = Vec3::from(cframe.matrix3.abs() * glam::Vec3A::from(size * 0.5));
	let center = Vec3::from(cframe.translation);
	(center - extent, center + extent)
}

/// A block's twelve triangles.
pub fn block_triangles(cframe: &Affine3A, size: Vec3) -> [[Vec3; 3]; 12] {
	let c = box_corners(cframe, size);
	// faces as corner indices (bit 0 x, bit 1 y, bit 2 z)
	const FACES: [[usize; 4]; 6] = [[1, 3, 7, 5], [0, 4, 6, 2], [2, 6, 7, 3], [0, 1, 5, 4], [4, 5, 7, 6], [0, 2, 3, 1]];
	let mut out = [[Vec3::ZERO; 3]; 12];
	for (index, face) in FACES.iter().enumerate() {
		out[index * 2] = [c[face[0]], c[face[1]], c[face[2]]];
		out[index * 2 + 1] = [c[face[0]], c[face[2]], c[face[3]]];
	}
	out
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_pixel_nearer_than_a_triangle_can_write_is_passed_over_with_the_same_buffer() {
		let mut seed = 0x2545_f491_4f6c_dd1du64;
		let mut random = move || {
			seed ^= seed << 13;
			seed ^= seed >> 7;
			seed ^= seed << 17;
			(seed >> 40) as f32 / (1u64 << 24) as f32
		};
		let (mut views, mut written, mut passed) = (0, 0usize, 0usize);
		for view in 0..120 {
			let eye = Vec3::new(random() * 60.0 - 30.0, random() * 20.0 + 1.0, random() * 60.0 - 30.0);
			let world = Affine3A::look_at_rh(eye, Vec3::new(0.0, 1.0, 0.0), Vec3::Y).inverse();
			let camera = Camera { eye, world, fov: 30.0 + random() * 70.0, near: 0.1 };
			let (mut skipping, mut plain) = (Culler::new(&camera, 16.0 / 9.0), Culler::new(&camera, 16.0 / 9.0));
			plain.skips_nearer = false;
			if view % 2 == 1 {
				// (half the views read a few boxes' pixels alone)
				let boxes: Vec<(Vec3, Vec3)> = (0..1 + (random() * 8.0) as usize).map(|_| {
					let centre = Vec3::new(random() * 40.0 - 20.0, random() * 8.0, random() * 40.0 - 20.0);
					let half = Vec3::splat(random() * 3.0 + 0.1);
					(centre - half, centre + half)
				}).collect();
				skipping.tests_only(boxes.iter().copied());
				plain.tests_only(boxes.iter().copied());
			}
			for rank in 0..60u16 {
				// blocks, thin walls, and corners near the eye (depths far apart within a triangle)
				let place = Vec3::new(random() * 50.0 - 25.0, random() * 10.0, random() * 50.0 - 25.0);
				let near_eye = rank % 7 == 0;
				let place = if near_eye { eye + (place - eye).normalize_or_zero() * (random() * 2.0 + 0.02) } else { place };
				let rotation = glam::Quat::from_euler(glam::EulerRot::XYZ, random() * 6.3, random() * 6.3, random() * 6.3);
				let size = Vec3::new(random() * 15.0 + 0.05, random() * 15.0 + 0.05, if rank % 3 == 0 { 0.05 } else { random() * 15.0 + 0.05 });
				let triangles = block_triangles(&Affine3A::from_rotation_translation(rotation, place), size);
				skipping.occlude_as(&triangles, rank);
				plain.occlude_as(&triangles, rank);
			}
			let same = |a: &[f32], b: &[f32]| a.iter().zip(b).all(|(a, b)| a.to_bits() == b.to_bits());
			assert!(same(&skipping.depth, &plain.depth) && skipping.owner == plain.owner, "view {view} from {eye:?}");
			(written, passed) = (written + plain.depth.iter().filter(|depth| depth.is_finite()).count(), passed + skipping.passed_over.get());
			assert_eq!(plain.passed_over.get(), 0);
			views += 1;
		}
		assert!(views == 120 && written > 100_000 && passed > 100_000, "{views} views, {written} pixels written, {passed} passed over");
	}

	#[test]
	fn occluders_filled_in_bands_make_the_buffer_they_make_one_by_one() {
		let mut seed = 0x9e37_79b9_7f4a_7c15u64;
		let mut random = move || {
			seed ^= seed << 13;
			seed ^= seed >> 7;
			seed ^= seed << 17;
			(seed >> 40) as f32 / (1u64 << 24) as f32
		};
		let (mut written, mut passed, mut banded) = (0usize, 0usize, 0);
		for view in 0..120 {
			let eye = Vec3::new(random() * 60.0 - 30.0, random() * 20.0 + 1.0, random() * 60.0 - 30.0);
			let world = Affine3A::look_at_rh(eye, Vec3::new(random() * 4.0 - 2.0, random() * 2.0, random() * 4.0 - 2.0), Vec3::Y).inverse();
			let camera = Camera { eye, world, fov: 30.0 + random() * 70.0, near: 0.1 };
			let aspect = [16.0 / 9.0, 4.0 / 3.0, 21.0 / 9.0, 1.0][view % 4];
			let (mut bands, mut one_by_one) = (Culler::new(&camera, aspect), Culler::new(&camera, aspect));
			if view % 2 == 1 {
				// (half the views read a few boxes' pixels alone)
				let boxes: Vec<(Vec3, Vec3)> = (0..1 + (random() * 8.0) as usize).map(|_| {
					let centre = Vec3::new(random() * 40.0 - 20.0, random() * 8.0, random() * 40.0 - 20.0);
					let half = Vec3::splat(random() * 3.0 + 0.1);
					(centre - half, centre + half)
				}).collect();
				bands.tests_only(boxes.iter().copied());
				one_by_one.tests_only(boxes.iter().copied());
			}
			// (a few views of a few blocks: filled on the calling thread)
			let blocks = if view % 10 == 0 { 1 } else { 60 };
			let occluders: Vec<([[Vec3; 3]; 12], u16)> = (0..blocks as u16).map(|rank| {
				// blocks, thin walls, and corners near the eye (depths far apart within a triangle)
				let place = Vec3::new(random() * 50.0 - 25.0, random() * 10.0, random() * 50.0 - 25.0);
				let place = if rank % 7 == 0 { eye + (place - eye).normalize_or_zero() * (random() * 2.0 + 0.02) } else { place };
				let rotation = glam::Quat::from_euler(glam::EulerRot::XYZ, random() * 6.3, random() * 6.3, random() * 6.3);
				let size = Vec3::new(random() * 15.0 + 0.05, random() * 15.0 + 0.05, if rank % 3 == 0 { 0.05 } else { random() * 15.0 + 0.05 });
				(block_triangles(&Affine3A::from_rotation_translation(rotation, place), size), rank % 5)
			}).collect();
			// (the tiles read before the occluders, made again after)
			let probe = (Vec3::new(-1.0, 0.0, -1.0), Vec3::new(1.0, 2.0, 1.0));
			assert_eq!(bands.visible(probe), one_by_one.visible(probe));
			for (triangles, owner) in &occluders {
				one_by_one.occlude_as(triangles, *owner);
			}
			bands.occlude_all(occluders.iter().map(|(triangles, owner)| (&triangles[..], *owner)));
			let same = |a: &[f32], b: &[f32]| a.iter().zip(b).all(|(a, b)| a.to_bits() == b.to_bits());
			assert!(same(&bands.depth, &one_by_one.depth) && bands.owner == one_by_one.owner, "view {view} from {eye:?}");
			assert_eq!(bands.passed_over.get(), one_by_one.passed_over.get(), "view {view}");
			assert_eq!(bands.furthest(), one_by_one.furthest(), "view {view}");
			assert_eq!(bands.visible(probe), one_by_one.visible(probe), "view {view}");
			(written, passed) = (written + bands.depth.iter().filter(|depth| depth.is_finite()).count(), passed + bands.passed_over.get());
			banded += usize::from(blocks > 1);
		}
		assert!(banded > 100 && written > 100_000 && passed > 10_000, "{banded} views in bands, {written} pixels written, {passed} passed over");
	}

	fn camera() -> Camera {
		// at the origin looking down -Z
		Camera { eye: Vec3::ZERO, world: Affine3A::IDENTITY, fov: 70.0, near: 0.1 }
	}

	#[test]
	fn a_wall_hides_what_is_behind_it() {
		let mut culler = Culler::new(&camera(), 1.5);
		for triangle in block_triangles(&Affine3A::from_translation(Vec3::new(0.0, 0.0, -20.0)), Vec3::new(400.0, 400.0, 1.0)) {
			culler.occlude(triangle);
		}
		let behind = (Vec3::new(-1.0, -1.0, -42.0), Vec3::new(1.0, 1.0, -40.0));
		let in_front = (Vec3::new(-1.0, -1.0, -12.0), Vec3::new(1.0, 1.0, -10.0));
		assert!(culler.in_frustum(behind));
		assert!(!culler.visible(behind));
		assert!(culler.visible(in_front));
		// the wall's own box shows
		assert!(culler.visible(world_box(&Affine3A::from_translation(Vec3::new(0.0, 0.0, -20.0)), Vec3::new(400.0, 400.0, 1.0))));
	}

	#[test]
	fn a_face_turned_away_hides_nothing() {
		let wall = block_triangles(&Affine3A::from_translation(Vec3::new(0.0, 0.0, -20.0)), Vec3::new(400.0, 400.0, 1.0));
		let normal = |triangle: &[Vec3; 3]| (triangle[1] - triangle[0]).cross(triangle[2] - triangle[0]);
		let behind = (Vec3::new(-1.0, -1.0, -42.0), Vec3::new(1.0, 1.0, -40.0));
		// the wall's far face alone, its back to the camera
		let mut culler = Culler::new(&camera(), 1.5);
		for triangle in wall.iter().filter(|triangle| normal(triangle).z < 0.0) {
			culler.occlude(*triangle);
		}
		assert!(culler.visible(behind));
		// its near face
		for triangle in wall.iter().filter(|triangle| normal(triangle).z > 0.0) {
			culler.occlude(*triangle);
		}
		assert!(!culler.visible(behind));
	}

	#[test]
	fn the_frustum_leaves_out_what_is_behind_the_camera() {
		let culler = Culler::new(&camera(), 1.5);
		assert!(!culler.in_frustum((Vec3::new(-1.0, -1.0, 10.0), Vec3::new(1.0, 1.0, 12.0))));
		assert!(culler.in_frustum((Vec3::new(-1.0, -1.0, -12.0), Vec3::new(1.0, 1.0, -10.0))));
		// far off to the side
		assert!(!culler.in_frustum((Vec3::new(200.0, -1.0, -12.0), Vec3::new(202.0, 1.0, -10.0))));
	}

	#[test]
	fn a_walls_diagonal_hides_what_is_behind_it() {
		// a 4:3 view, the wall's two triangles meeting on a diagonal through the buffer's pixel centres
		let mut culler = Culler::new(&camera(), 4.0 / 3.0);
		culler.occlude_as(&block_triangles(&Affine3A::from_translation(Vec3::new(0.0, 0.0, -30.0)), Vec3::new(10.0, 10.0, 1.0)), 0);
		assert!(!culler.visible((Vec3::new(-1.1, -1.1, -37.1), Vec3::new(1.1, 1.1, -34.9))));
	}

	/// Boxes of every size among random occluders, tested between the occluders' draws too: by tiles a box
	/// shows exactly when one of its rectangle's pixels does.
	#[test]
	fn boxes_show_by_tiles_as_by_their_pixels() {
		let mut seed = 0x51ed_270bu32;
		let mut random = move || {
			seed ^= seed << 13;
			seed ^= seed >> 17;
			seed ^= seed << 5;
			seed as f32 / u32::MAX as f32
		};
		let (mut shown, mut hidden, mut wide) = (0, 0, 0);
		for (view, aspect) in [1.0f32, 16.0 / 9.0, 0.6, 4.0 / 3.0].into_iter().enumerate() {
			let mut culler = Culler::new(&camera(), aspect);
			for round in 0..40 {
				// walls, pillars and slabs at random depths, some turned, some with gaps between them
				for _ in 0..3 {
					let center = Vec3::new(random() * 120.0 - 60.0, random() * 80.0 - 40.0, -(8.0 + random() * 150.0));
					let size = match (random() * 4.0) as u32 {
						0 => Vec3::new(20.0 + random() * 200.0, 20.0 + random() * 200.0, 1.0),
						1 => Vec3::new(1.0 + random() * 6.0, 30.0 + random() * 100.0, 1.0 + random() * 6.0),
						2 => Vec3::new(30.0 + random() * 100.0, 1.0 + random() * 4.0, 30.0 + random() * 100.0),
						_ => Vec3::splat(2.0 + random() * 25.0),
					};
					let turn = glam::Quat::from_euler(glam::EulerRot::YXZ, random() * 6.0 * (view % 2) as f32, random() * 0.6, 0.0);
					culler.occlude_as(&block_triangles(&Affine3A::from_rotation_translation(turn, center), size), round as u16);
				}
				for _ in 0..400 {
					let center = Vec3::new(random() * 300.0 - 150.0, random() * 200.0 - 100.0, -(1.0 + random() * 260.0));
					let half = Vec3::new(random(), random(), random()) * if random() < 0.3 { 60.0 } else { 6.0 } + Vec3::splat(0.05);
					let bounds = (center - half, center + half);
					let (by_tiles, by_pixels) = (culler.visible(bounds), culler.visible_by_pixels(bounds));
					assert_eq!(by_tiles, by_pixels, "view {view} round {round}: the box {bounds:?}");
					shown += usize::from(by_tiles);
					hidden += usize::from(!by_tiles);
					wide += usize::from(culler.screen_extent(bounds).0 >= TILED_PIXELS as f32);
				}
			}
		}
		assert!(shown > 5000 && hidden > 5000 && wide > 5000, "{shown} boxes shown, {hidden} hidden, {wide} wide enough for the tiles");
	}

	#[test]
	fn a_gap_in_a_wall_shows_what_is_behind_it() {
		let mut culler = Culler::new(&camera(), 1.0);
		// two halves of a wall with a gap at x in -2..2
		for (center, size) in [(Vec3::new(-102.0, 0.0, -20.0), Vec3::new(200.0, 400.0, 1.0)), (Vec3::new(102.0, 0.0, -20.0), Vec3::new(200.0, 400.0, 1.0))] {
			for triangle in block_triangles(&Affine3A::from_translation(center), size) {
				culler.occlude(triangle);
			}
		}
		assert!(culler.visible((Vec3::new(-1.0, -1.0, -42.0), Vec3::new(1.0, 1.0, -40.0))));
		assert!(!culler.visible((Vec3::new(-60.0, -1.0, -42.0), Vec3::new(-58.0, 1.0, -40.0))));
	}

	/// Verifies the AVX2 8-wide rasterizer matches `write_rows_scalar` bit-for-bit across extreme
	/// inputs: NaN, +/-Inf, subnormals, huge/negative coordinates, degenerate/zero-area triangles,
	/// 4:3 exact pixel-center diagonals, non-multiple-of-8 widths, undersized slices, and 2,000
	/// randomized fuzz triangles with and without `reads` bitmasks.
	#[cfg(target_arch = "x86_64")]
	#[test]
	fn avx2_rasterizer_extreme_input_fuzz_matches_scalar_bit_for_bit() {
		if !std::arch::is_x86_feature_detected!("avx2") {
			return;
		}
		let check_fill = |fill: &Fill, width: u32, height: u32, first: i32, reads: Option<&[u64]>, words: usize, init_depths: &[f32], writer: u16| {
			let mut d_scalar = init_depths.to_vec();
			let mut o_scalar = vec![u16::MAX; init_depths.len()];
			let mut d_avx = init_depths.to_vec();
			let mut o_avx = vec![u16::MAX; init_depths.len()];
			let rows = (fill.rows.0.max(first), fill.rows.1.min(height as i32 - 1));
			let p_scalar = fill.write_rows_scalar(rows, first, width, writer, reads, words, &mut d_scalar, &mut o_scalar);
			// SAFETY: checked `avx2` above.
			let p_avx = unsafe { write_rows_avx2(fill, rows, first, width, writer, reads, words, &mut d_avx, &mut o_avx) };
			assert_eq!(p_avx, p_scalar, "passed_over mismatch (width={width})");
			for i in 0..d_scalar.len() {
				assert_eq!(d_avx[i].to_bits(), d_scalar[i].to_bits(), "depth bits mismatch at {i} (width={width}): avx={} scalar={}", d_avx[i], d_scalar[i]);
				assert_eq!(o_avx[i], o_scalar[i], "owner mismatch at {i} (width={width})");
			}
		};

		// 1. Extreme synthetic Fill structs (NaN, +/-Inf, subnormals, negative depths, huge coords).
		let extreme_fills = [
			Fill { corners: [(f32::NAN, 1.0, 2.0), (10.0, 1.0, 2.0), (5.0, 10.0, 2.0)], area: 45.0, columns: (0, 20), rows: (0, 15), inverse: [0.5; 3], below: f32::NEG_INFINITY },
			Fill { corners: [(0.0, 0.0, 1.0), (30.0, 0.0, 1.0), (0.0, 30.0, 1.0)], area: f32::NAN, columns: (0, 29), rows: (0, 29), inverse: [1.0; 3], below: f32::NAN },
			Fill { corners: [(-1e30, -1e30, 1e-38), (1e30, -1e30, 1e38), (0.0, 1e30, f32::INFINITY)], area: 1e30, columns: (0, 31), rows: (0, 31), inverse: [f32::INFINITY, 1e-38, 0.0], below: f32::NEG_INFINITY },
			Fill { corners: [(0.5, 0.5, 10.0), (20.5, 0.5, 10.0), (0.5, 20.5, 10.0)], area: 400.0, columns: (0, 20), rows: (0, 20), inverse: [0.1; 3], below: 9.999 },
			Fill { corners: [(0.5, 0.5, -5.0), (25.5, 0.5, 5.0), (12.5, 25.5, 0.0)], area: 625.0, columns: (0, 25), rows: (0, 25), inverse: [-0.2, 0.2, f32::INFINITY], below: f32::NEG_INFINITY },
			Fill { corners: [(1.0, 1.0, 1.0), (1.0 + 1e-6, 1.0, 1.0), (1.0, 1.0 + 1e-6, 1.0)], area: 1e-12, columns: (0, 5), rows: (0, 5), inverse: [1.0; 3], below: 0.999 },
			// Inverted/out-of-range columns and rows (must safely return 0 without UB).
			Fill { corners: [(0.0, 0.0, 1.0), (10.0, 0.0, 1.0), (0.0, 10.0, 1.0)], area: 100.0, columns: (-5, 10), rows: (0, 10), inverse: [1.0; 3], below: f32::NEG_INFINITY },
			Fill { corners: [(0.0, 0.0, 1.0), (10.0, 0.0, 1.0), (0.0, 10.0, 1.0)], area: 100.0, columns: (0, 999), rows: (0, 10), inverse: [1.0; 3], below: f32::NEG_INFINITY },
		];
		for width in [17u32, 32, 63, 64, 255, 256] {
			let height = 32u32;
			let mut init = vec![f32::INFINITY; (width * height) as usize];
			init[0] = f32::NAN;
			init[7] = 5.0;
			init[13] = 10.0;
			init[width as usize + 3] = f32::NEG_INFINITY;
			for (i, fill) in extreme_fills.iter().enumerate() {
				if fill.columns.0 >= 0 && fill.columns.1 < width as i32 {
					check_fill(fill, width, height, 0, None, width.div_ceil(64) as usize, &init, i as u16);
				} else {
					// Out-of-range column bounds must safely return 0 without touching memory.
					let mut d = init.clone();
					let mut o = vec![u16::MAX; init.len()];
					// SAFETY: checked `avx2` above.
					assert_eq!(unsafe { write_rows_avx2(fill, fill.rows, 0, width, i as u16, None, 1, &mut d, &mut o) }, 0);
				}
			}
		}

		// 2. Undersized slices fallback check (must safely fall back without out-of-bounds access).
		{
			let fill = Fill { corners: [(0.0, 0.0, 5.0), (15.0, 0.0, 5.0), (0.0, 15.0, 5.0)], area: 225.0, columns: (0, 15), rows: (0, 15), inverse: [0.2; 3], below: f32::NEG_INFINITY };
			let mut small_d = vec![f32::INFINITY; 16 * 16];
			let mut small_o = vec![u16::MAX; 16 * 16];
			// SAFETY: checked `avx2` above; fallback runs when `needed > len`.
			let _ = unsafe { write_rows_avx2(&fill, (0, 15), 0, 16, 1, None, 1, &mut small_d, &mut small_o) };
		}

		// 3. 2,000 randomized fuzz triangles across non-multiple-of-8 widths + `reads` bitmasks.
		let mut seed = 0xD1B5_4A32_D192_ED03u64;
		fn next_u64(seed: &mut u64) -> u64 {
			*seed ^= *seed << 13;
			*seed ^= *seed >> 7;
			*seed ^= *seed << 17;
			*seed
		}
		fn next_f32(seed: &mut u64) -> f32 {
			((next_u64(seed) >> 40) as f32) / ((1u64 << 24) as f32)
		}
		for (case_idx, width) in [256u32, 137, 255, 65].into_iter().enumerate() {
			let height = 64u32;
			let words = width.div_ceil(64) as usize;
			let mut reads = vec![0u64; words * height as usize];
			for w in &mut reads {
				*w = next_u64(&mut seed);
			}
			let mut d_scalar = vec![f32::INFINITY; (width * height) as usize];
			let mut o_scalar = vec![u16::MAX; (width * height) as usize];
			let mut d_avx = d_scalar.clone();
			let mut o_avx = o_scalar.clone();
			for tri in 0..500u16 {
				let a = (next_f32(&mut seed) * (width as f32 + 20.0) - 10.0, next_f32(&mut seed) * (height as f32 + 20.0) - 10.0, next_f32(&mut seed) * 100.0 + 0.01);
				let b = (next_f32(&mut seed) * (width as f32 + 20.0) - 10.0, next_f32(&mut seed) * (height as f32 + 20.0) - 10.0, next_f32(&mut seed) * 100.0 + 0.01);
				let c = (next_f32(&mut seed) * (width as f32 + 20.0) - 10.0, next_f32(&mut seed) * (height as f32 + 20.0) - 10.0, next_f32(&mut seed) * 100.0 + 0.01);
				let Some(fill) = Fill::new(a, b, c, width, height, tri % 3 != 0) else {
					continue;
				};
				let mask = (case_idx % 2 == 1).then_some(reads.as_slice());
				let ps = fill.write_rows_scalar(fill.rows, 0, width, tri, mask, words, &mut d_scalar, &mut o_scalar);
				// SAFETY: checked `avx2` above.
				let pa = unsafe { write_rows_avx2(&fill, fill.rows, 0, width, tri, mask, words, &mut d_avx, &mut o_avx) };
				assert_eq!(pa, ps, "case {case_idx} tri {tri} passed_over mismatch");
			}
			for i in 0..d_scalar.len() {
				assert_eq!(d_avx[i].to_bits(), d_scalar[i].to_bits(), "case {case_idx} depth mismatch at {i}");
				assert_eq!(o_avx[i], o_scalar[i], "case {case_idx} owner mismatch at {i}");
			}
		}
	}
}
