//! Roblox's light grid: OutdoorAmbient and the sky's light occluded by parts in 4-stud voxels
//! (notes/render.md "Light grid"; experiments lightgrid, lg-*).
//!
//! Each voxel holds how much sky light enters it from above: the mean over its eight horizontal
//! neighbours one layer up (not the one straight above) of the light entering them times their
//! transmission, 1 above everything and outside the grid; it stores 1 - (1 - L)^4. A part fills a
//! voxel by the share of the voxel's horizontal cross-section it covers inside the voxel's layer
//! (any thickness) for blocks, by volume for balls, cylinders and wedges, times 1 - Transparency; an
//! upright sheet by the share of the voxel's side it covers (`Filler::sheet_share`), a leaning one by the larger of that and
//! the share of the cross-section it covers seen from above, by area ([`Slant`]); a SpecialMesh as
//! the shape it draws in its mesh's box. Parts side by side add up (their union, kept per stud of the
//! cross-section). MeshParts, FileMesh SpecialMeshes, unions and parts without CastShadow do not count.
//! Surfaces read it trilinearly between voxel centres 6 studs along their normal (shaders/mesh.wgsl).
//! A second channel carries the sun's light through the voxels from their neighbours towards the sun
//! ([`propagate_sun`]; upright sheets fill it as a whole share where their top edge stands): what shades the sun where
//! a view's shadow maps do not reach (past their reach from the camera at every graphics quality level, and everywhere
//! below the levels that draw them: crate::quality), within the Roblox client's chunks round Camera.Focus
//! (shaders/shadow.wgsl `light_grid_sun`).

use glam::{Mat3A, Vec3, Vec3A};
use rayon::prelude::*;

use crate::scene::extract::mesh_type;
use crate::scene::{Geometry, Part, Scene};

/// The voxel's side in studs.
pub const VOXEL: f32 = 4.0;
/// The grid's largest extent in voxels, horizontally and vertically (larger scenes keep the voxels
/// around their middle and the top; surfaces outside read the nearest edge).
const MAX_XZ: usize = 384;
const MAX_Y: usize = 96;
/// A voxel's cross-section in cells of a stud: where parts share a voxel, their coverage combines
/// per cell (lg-occupancy "slats": bars 1 stud wide every 2 studs fill half of each voxel, as one
/// part covering half would).
const CELLS: usize = 4;
/// The volume shares of balls, cylinders and wedges sample each cell this many times finer along
/// each axis.
const SPLIT: usize = 2;
/// What an upright sheet across a whole voxel's side fills of the voxel its top edge stands in ([`Filler::sheet_share`]).
const SHEET: f32 = 0.70;
/// Over how many studs of the sheet's top above a voxel that share rises to the whole ([`Filler::sheet_share`]).
const SHEET_RISE: f32 = 2.0;

pub struct LightGrid {
	/// World position of the grid's minimum corner (a multiple of 4).
	pub origin: Vec3,
	/// Voxels along X, Y, Z.
	pub dims: [usize; 3],
	/// Visibility 0..255, X fastest, then Y, then Z (a 3D texture's layout).
	pub values: Vec<u8>,
	/// The sun's light through the grid ([`grid_sun`]), as `values`.
	pub sun: Option<Vec<u8>>,
}

/// How a part fills voxels.
#[derive(Clone, Copy)]
enum Fill {
	/// Horizontal coverage of the part's box inside the voxel's layer.
	Box,
	/// Volume share inside the shape, times a factor fitted per shape (lg-shapes).
	Volume(Shape, f32),
	/// Horizontal coverage of the disc a cylinder standing along Y covers (a SpecialMesh head), any thickness inside
	/// the voxel's layer counting in full as a block's does.
	Disc,
}

#[derive(Clone, Copy)]
enum Shape {
	Ball,
	/// A SpecialMesh sphere: the ellipsoid in the part's box.
	Ellipsoid,
	Cylinder,
	Wedge,
	CornerWedge,
}

pub(crate) fn is_filler(part: &Part) -> bool {
	fill(part).is_some()
}

/// Whether `part` contributes to [`LocalFillers`] (local lights' voxel field).
pub(crate) fn is_local_filler(part: &Part) -> bool {
	part.cast_shadow
		&& part.transparency < 1.0
		&& part.cframe.is_finite()
		&& part.size.is_finite()
		&& !matches!(&part.geometry, Geometry::Special { scale, offset, .. } if !scale.is_finite() || !offset.is_finite())
		&& !(matches!(part.geometry, Geometry::MeshPart { .. }) && part.collision.as_ref().is_some_and(|collision| collision.box_fidelity))
}

fn fill(part: &Part) -> Option<Fill> {
	if !part.cast_shadow || part.transparency >= 1.0 {
		return None;
	}
	// A part whose CFrame or size is not a number (a script's look-at along nothing leaves one) fills nothing: its box
	// would make the grid's bounds NaN.
	if !part.cframe.is_finite() || !part.size.is_finite() {
		return None;
	}
	// lg-shapes: a 20-stud ball, a cylinder 12 across and a 24 x 12 x 24 wedge darken the floor
	// under them as 0.79, 0.93 and 1 of their volume share would (the wedge's fit 0.98 puts 18 % fewer
	// of its pixels within 2 of 255; corner wedges taken as wedges); a block turned 45 degrees by its
	// horizontal coverage; a head MeshPart 24 x 4 x 24 not at all (nor do a character's MeshParts darken
	// a character: ao-model)
	match &part.geometry {
		// lg-shapes: a 24 x 4 x 24 block drawn as the head FileMesh leaves the floor open
		Geometry::Special { mesh_type: mesh_type::FILE_MESH, .. } => None,
		// (a SpecialMesh fills the mesh's box, the part's size times Scale moved by Offset: those must be numbers too)
		Geometry::Special { scale, offset, .. } if !scale.is_finite() || !offset.is_finite() => None,
		// lg-shapes: a SpecialMesh sphere closes the floor as 0.89 of its ellipsoid's volume share would; the light-grid
		// fixture's "shapes" in the engine (0.747): a Wedge, Cylinder and Head SpecialMesh as the shape they draw, a
		// Brick by its mesh's box (Scale 0.5 leaves the floor under a 24-stud part nearly open), Torso and the other
		// types as their box
		Geometry::Special { mesh_type: mesh_type::SPHERE, .. } => Some(Fill::Volume(Shape::Ellipsoid, 0.89)),
		Geometry::Special { mesh_type: mesh_type::WEDGE, .. } => Some(Fill::Volume(Shape::Wedge, 1.0)),
		Geometry::Special { mesh_type: mesh_type::CYLINDER, .. } => Some(Fill::Volume(Shape::Cylinder, 0.93)),
		Geometry::Special { mesh_type: mesh_type::HEAD, .. } => Some(Fill::Disc),
		Geometry::Block | Geometry::Truss { .. } | Geometry::Special { .. } => Some(Fill::Box),
		Geometry::Ball => Some(Fill::Volume(Shape::Ball, 0.79)),
		Geometry::Cylinder => Some(Fill::Volume(Shape::Cylinder, 0.93)),
		Geometry::Wedge => Some(Fill::Volume(Shape::Wedge, 1.0)),
		Geometry::CornerWedge => Some(Fill::Volume(Shape::CornerWedge, 1.0)),
		Geometry::MeshPart { .. } | Geometry::Union { .. } | Geometry::Collision { .. } => None,
	}
}

/// Inside a shape, in its normalized local frame (each coordinate in -1..1 spans the part).
fn inside(shape: Shape, u: Vec3A, size: Vec3) -> bool {
	if u.abs().max_element() > 1.0 {
		return false;
	}
	match shape {
		Shape::Ball => {
			let radius = size.min_element() * 0.5;
			(u * Vec3A::from(size) * 0.5).length_squared() <= radius * radius
		}
		Shape::Ellipsoid => u.length_squared() <= 1.0,
		Shape::Cylinder => {
			let radius = size.y.min(size.z) * 0.5;
			let y = u.y * size.y * 0.5;
			let z = u.z * size.z * 0.5;
			y * y + z * z <= radius * radius
		}
		// full height at +Z, the slope down to the front (-Z) edge
		Shape::Wedge => u.y <= u.z,
		// the apex above the +X, -Z corner
		Shape::CornerWedge => u.y <= u.x && u.y <= -u.z,
	}
}

/// A part as the grid sees it.
#[derive(Clone)]
struct Filler {
	fill: Fill,
	opacity: f32,
	size: Vec3,
	center: Vec3A,
	half: Vec3A,
	/// World to the part's frame.
	inverse: Mat3A,
	/// Half the world box's extent.
	extent: Vec3A,
	/// A box whose axes lie along the world's: its world box is exact.
	aligned: bool,
	/// A box standing as an upright sheet: thinner than a voxel across one horizontal axis and taller than it is
	/// thick (its height's world span, its middle line's ends in X and Z); or leaning off upright ([`Filler::leaning`]).
	sheet: Option<Sheet>,
	/// A sheet leaning off upright seen from above.
	slant: Option<Slant>,
	/// How deep inside a voxel's layer a block counts in full: 0 at any depth (the sky's and the sun's grid), else
	/// that share of its depth there (a shadowed local light's voxels: [`LocalFillers`]).
	depth: f32,
}

/// An upright or leaning sheet as the grid sees it ([`Filler::sheet_share`]).
#[derive(Clone, Copy)]
struct Sheet {
	bottom: f32,
	top: f32,
	from: [f32; 2],
	to: [f32; 2],
	/// Precomputed horizontal length `hypot(to.x - from.x, to.z - from.z)`.
	len: f32,
	/// A leaning sheet's middle line moves this far along X and Z per stud of height from `middle` (0 upright).
	lean: [f32; 2],
	middle: f32,
}

/// Per-layer precomputed state for [`Sheet`] so every `(x, z)` voxel in one `y` layer reuses the vertical
/// bounds, top-fill multipliers (sky and sun), and shifted slice starts.
#[derive(Clone, Copy)]
struct SheetLayer {
	from: [f32; 2],
	delta: [f32; 2],
	len: f32,
	height: f32,
	fill_sky: f32,
	fill_sun: f32,
	leaning: bool,
	slice: f32,
	starts: [[f32; 2]; LEAN_SLICES],
	/// Conservative horizontal AABB `[min_x, max_x, min_z, max_z]` of the middle line across this layer.
	bounds: [f32; 4],
	/// Upper bound on `sky_share` and `sun_share` in this layer (with a tiny safety margin).
	max_sky: f32,
	max_sun: f32,
}

impl Sheet {
	fn new(bottom: f32, top: f32, from: [f32; 2], to: [f32; 2], lean: [f32; 2], middle: f32) -> Self {
		let len = (to[0] - from[0]).hypot(to[1] - from[1]);
		Self { bottom, top, from, to, len, lean, middle }
	}

	/// Precomputes the sheet's state in the layer `[corner_y, corner_y + VOXEL]`, for sky `sky_top` and
	/// optionally sun `sun_top`; `None` when the sheet does not overlap the layer.
	fn layer(self, corner_y: f32, sky_top: f32, sun_top: Option<f32>) -> Option<SheetLayer> {
		let (low, high) = (self.bottom.max(corner_y), self.top.min(corner_y + VOXEL));
		let height = (high - low).clamp(0.0, VOXEL) / VOXEL;
		if height <= 0.0 {
			return None;
		}
		let over = self.top - (corner_y + VOXEL);
		let fill_for = |top: f32| {
			let rise = if top > 0.0 { SHEET_RISE } else { 0.0 };
			if over <= 1e-3 {
				top
			} else if over >= rise {
				1.0
			} else {
				top + (1.0 - top) * over / rise
			}
		};
		let fill_sky = fill_for(sky_top);
		let fill_sun = sun_top.map_or(fill_sky, fill_for);
		let delta = [self.to[0] - self.from[0], self.to[1] - self.from[1]];
		let leaning = self.lean != [0.0; 2];
		let slice = (high - low) / LEAN_SLICES as f32;
		let mut starts = [[0.0f32; 2]; LEAN_SLICES];
		let bounds = if leaning {
			let (mut min_x, mut max_x) = (f32::INFINITY, f32::NEG_INFINITY);
			let (mut min_z, mut max_z) = (f32::INFINITY, f32::NEG_INFINITY);
			for (k, slot) in starts.iter_mut().enumerate() {
				let shift = low + (k as f32 + 0.5) * slice - self.middle;
				let sx = self.from[0] + shift * self.lean[0];
				let sz = self.from[1] + shift * self.lean[1];
				*slot = [sx, sz];
				let ex = sx + delta[0];
				let ez = sz + delta[1];
				min_x = min_x.min(sx).min(ex);
				max_x = max_x.max(sx).max(ex);
				min_z = min_z.min(sz).min(ez);
				max_z = max_z.max(sz).max(ez);
			}
			let pad = (min_x.abs().max(max_x.abs()).max(min_z.abs()).max(max_z.abs()) * 1e-5).max(1e-3);
			[min_x - pad, max_x + pad, min_z - pad, max_z + pad]
		} else {
			let ex = self.from[0] + delta[0];
			let ez = self.from[1] + delta[1];
			let (min_x, max_x) = (self.from[0].min(ex), self.from[0].max(ex));
			let (min_z, max_z) = (self.from[1].min(ez), self.from[1].max(ez));
			let pad = (min_x.abs().max(max_x.abs()).max(min_z.abs()).max(max_z.abs()) * 1e-5).max(1e-3);
			[min_x - pad, max_x + pad, min_z - pad, max_z + pad]
		};
		let max_side = if leaning { LEAN_SLICES as f32 * slice / VOXEL } else { height };
		let max_sky = fill_sky * max_side + 1e-5;
		let max_sun = fill_sun * max_side + 1e-5;
		Some(SheetLayer { from: self.from, delta, len: self.len, height, fill_sky, fill_sun, leaning, slice, starts, bounds, max_sky, max_sun })
	}
}

impl SheetLayer {
	#[inline]
	fn clip(&self, start: [f32; 2], corner_x: f32, corner_z: f32) -> f32 {
		let (mut t0, mut t1) = (0.0f32, 1.0f32);
		let dx = self.delta[0];
		let sx = start[0];
		if dx.abs() < 1e-6 {
			if sx < corner_x || sx > corner_x + VOXEL {
				return 0.0;
			}
		} else if dx > 0.0 {
			if sx >= corner_x + VOXEL || corner_x - sx >= dx {
				return 0.0;
			}
			if sx < corner_x {
				t0 = t0.max((corner_x - sx) / dx);
			}
			if corner_x + VOXEL - sx < dx {
				t1 = t1.min((corner_x + VOXEL - sx) / dx);
			}
			if t1 <= t0 {
				return 0.0;
			}
		} else {
			let neg = -dx;
			if sx <= corner_x || sx - (corner_x + VOXEL) >= neg {
				return 0.0;
			}
			if sx > corner_x + VOXEL {
				t0 = t0.max((corner_x + VOXEL - sx) / dx);
			}
			if sx - corner_x < neg {
				t1 = t1.min((corner_x - sx) / dx);
			}
			if t1 <= t0 {
				return 0.0;
			}
		}
		let dz = self.delta[1];
		let sz = start[1];
		if dz.abs() < 1e-6 {
			if sz < corner_z || sz > corner_z + VOXEL {
				return 0.0;
			}
		} else if dz > 0.0 {
			if sz >= corner_z + VOXEL || corner_z - sz >= dz {
				return 0.0;
			}
			if sz < corner_z {
				t0 = t0.max((corner_z - sz) / dz);
			}
			if corner_z + VOXEL - sz < dz {
				t1 = t1.min((corner_z + VOXEL - sz) / dz);
			}
		} else {
			let neg = -dz;
			if sz <= corner_z || sz - (corner_z + VOXEL) >= neg {
				return 0.0;
			}
			if sz > corner_z + VOXEL {
				t0 = t0.max((corner_z + VOXEL - sz) / dz);
			}
			if sz - corner_z < neg {
				t1 = t1.min((corner_z - sz) / dz);
			}
		}
		if t1 <= t0 { 0.0 } else { ((t1 - t0) * self.len / VOXEL).min(1.0) }
	}

	/// Returns `(sky_share, sun_share)` for the voxel at `(corner_x, corner_z)` in this layer,
	/// bit-identical to calling [`Filler::sheet_share_with_len`] for `sky_top` and `sun_top`.
	#[inline]
	fn shares(&self, corner_x: f32, corner_z: f32) -> (f32, f32) {
		if corner_x + VOXEL < self.bounds[0] || corner_x > self.bounds[1] || corner_z + VOXEL < self.bounds[2] || corner_z > self.bounds[3] {
			return (0.0, 0.0);
		}
		if !self.leaning {
			let along = self.clip(self.from, corner_x, corner_z);
			return (self.fill_sky * along * self.height, self.fill_sun * along * self.height);
		}
		let mut sum = 0.0f32;
		for &start in &self.starts {
			sum += self.clip(start, corner_x, corner_z);
		}
		let side = sum * self.slice / VOXEL;
		(self.fill_sky * side, self.fill_sun * side)
	}
}

/// A sheet leaning off upright seen from above ([`Filler::cells`]): its level axis and the level direction it leans along
/// (unit, in X and Z), and its section across the level axis (a rectangle leaning `sin` / `cos` off upright). It covers
/// each stud cell of a voxel by the area its footprint within the voxel's layer covers (any depth counting in full, as a
/// block's), not by the vertical lines through the cells' middles a turned block takes: the light-grid fixture's "slant"
/// in a Roblox client (0.747, 2026-12-02), rows of sheets 4 x 24 through the layer from 8 to 12, one in the middle of each
/// column of voxels, leaning 45, 60 and 75 degrees leave the floor at 159, 117 and 45 of 255 when 0.05 thick and 142, 81
/// and 0 when 0.5 thick: voxels filled by (4 sin + t cos) / 4 (0.72, 0.87 and 0.97; 0.80, 0.93 and 1), each within 2.5
/// of 255; the cells' middles closed them all or left them open. The sun takes the same fill (its "row" views from far
/// above: the floors under and past the rows).
#[derive(Clone, Copy)]
struct Slant {
	middle: Vec3A,
	along: [f32; 2],
	across: [f32; 2],
	half_along: f32,
	/// Precomputed 4 `(across, y)` corners of the rotated cross-section.
	section: [[f32; 2]; 4],
	/// Precomputed cell projection spread `(near, far)` across the rectangle.
	spread: (f32, f32),
}

/// A [`Slant`]'s cross-section cut to one `y` layer `[corner_y, corner_y + VOXEL]`, reused across all
/// `(x, z)` voxels in that layer.
#[derive(Clone, Copy)]
struct SlantLayer {
	low: f32,
	high: f32,
	centre_x: f32,
	centre_z: f32,
	reach_x: f32,
	reach_z: f32,
}

impl Slant {
	fn new(rotation: Mat3A, size: Vec3, center: Vec3A) -> Option<Self> {
		let along = (0..3).find(|&axis| rotation.col(axis).y.abs() < 1e-4)?;
		let (a, b) = ((along + 1) % 3, (along + 2) % 3);
		let (thick, up) = if size[a] <= size[b] { (a, b) } else { (b, a) };
		let rise = rotation.col(up) * rotation.col(up).y.signum();
		let sin = rise.x.hypot(rise.z);
		let level = rotation.col(along);
		let length = level.x.hypot(level.z);
		(sin > 1e-6 && length > 1e-6).then(|| {
			let across = [rise.x / sin, rise.z / sin];
			let half_up = size[up] * 0.5;
			let half_thick = size[thick] * 0.5;
			let cos = rise.y;
			let corners = [(-1.0f32, -1.0f32), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];
			let section = corners.map(|(up_s, thick_s)| {
				let (u, t) = (up_s * half_up, thick_s * half_thick);
				[u * sin + t * cos, center.y + u * cos - t * sin]
			});
			let cell = VOXEL / CELLS as f32;
			let (sa, sb) = ((across[0] * cell).abs(), (across[1] * cell).abs());
			Slant {
				middle: center,
				along: [level.x / length, level.z / length],
				across,
				half_along: size[along] * 0.5,
				section,
				spread: (sa.min(sb), sa.max(sb)),
			}
		})
	}

	/// Cuts the cross-section to `[corner_y, corner_y + VOXEL]` once for an entire `y` layer.
	fn layer(&self, corner_y: f32) -> Option<SlantLayer> {
		let mut section = Polygon::default();
		for point in self.section {
			section.push(point);
		}
		let section = section.cut(|point| point[1] - corner_y).cut(|point| corner_y + VOXEL - point[1]);
		if section.count == 0 {
			return None;
		}
		let (low, high) = section.points().iter().fold((f32::MAX, f32::MIN), |(low, high), point| (low.min(point[0]), high.max(point[0])));
		if high - low <= 1e-6 {
			return None;
		}
		let reach_x = self.along[0].abs() * self.half_along + self.across[0].abs() * (high - low) * 0.5;
		let reach_z = self.along[1].abs() * self.half_along + self.across[1].abs() * (high - low) * 0.5;
		let mid = (low + high) * 0.5;
		let (centre_x, centre_z) = (self.middle.x + self.across[0] * mid, self.middle.z + self.across[1] * mid);
		Some(SlantLayer { low, high, centre_x, centre_z, reach_x, reach_z })
	}

	/// The share of each stud cell of the voxel at `(corner_x, corner_z)` within precomputed `layer`,
	/// paired with their exact mean; `None` when no cell is covered.
	fn cells_in_layer(&self, layer: SlantLayer, corner_x: f32, corner_z: f32) -> Option<([f32; CELLS * CELLS], f32)> {
		if layer.centre_x + layer.reach_x <= corner_x || layer.centre_x - layer.reach_x >= corner_x + VOXEL || layer.centre_z + layer.reach_z <= corner_z || layer.centre_z - layer.reach_z >= corner_z + VOXEL {
			return None;
		}
		let cell = VOXEL / CELLS as f32;
		// For integer coordinates below 2^24 - VOXEL, `(corner + i * cell) + cell == corner + (i + 1) * cell`
		// is exact in IEEE-754, so separable 1D corner projections match per-cell evaluation bit-for-bit.
		let exact_grid = corner_x.fract() == 0.0 && corner_z.fract() == 0.0 && corner_x.abs() < 16_777_210.0 && corner_z.abs() < 16_777_210.0;
		if !exact_grid {
			let cells = self.cells_in_layer_plain(layer, corner_x, corner_z);
			let mean = cells.iter().sum::<f32>() / (CELLS * CELLS) as f32;
			return (mean > 0.0).then_some((cells, mean));
		}
		const SIDE: usize = CELLS + 1;
		// Each axis' contribution to along(x, z) and across(x, z) is separable and produces the exact same
		// float operations `(point[0] - middle.x) * dir[0] + (point[1] - middle.z) * dir[1]` per corner.
		let ax: [f32; SIDE] = std::array::from_fn(|i| (corner_x + i as f32 * cell - self.middle.x) * self.along[0]);
		let az: [f32; SIDE] = std::array::from_fn(|k| (corner_z + k as f32 * cell - self.middle.z) * self.along[1]);
		let (u00, u40, u44, u04) = (ax[0] + az[0], ax[CELLS] + az[0], ax[CELLS] + az[CELLS], ax[0] + az[CELLS]);
		if !(u00.is_finite() && u40.is_finite() && u44.is_finite() && u04.is_finite()) {
			let cells = self.cells_in_layer_plain(layer, corner_x, corner_z);
			let mean = cells.iter().sum::<f32>() / (CELLS * CELLS) as f32;
			return (mean > 0.0).then_some((cells, mean));
		}
		let u_min = u00.min(u40).min(u44).min(u04);
		let u_max = u00.max(u40).max(u44).max(u04);
		if u_max < -self.half_along || u_min > self.half_along {
			return None;
		}
		let cx: [f32; SIDE] = std::array::from_fn(|i| (corner_x + i as f32 * cell - self.middle.x) * self.across[0]);
		let cz: [f32; SIDE] = std::array::from_fn(|k| (corner_z + k as f32 * cell - self.middle.z) * self.across[1]);
		let (v00, v40, v44, v04) = (cx[0] + cz[0], cx[CELLS] + cz[0], cx[CELLS] + cz[CELLS], cx[0] + cz[CELLS]);
		if !(v00.is_finite() && v40.is_finite() && v44.is_finite() && v04.is_finite()) {
			let cells = self.cells_in_layer_plain(layer, corner_x, corner_z);
			let mean = cells.iter().sum::<f32>() / (CELLS * CELLS) as f32;
			return (mean > 0.0).then_some((cells, mean));
		}
		let v_min = v00.min(v40).min(v44).min(v04);
		let v_max = v00.max(v40).max(v44).max(v04);
		if v_max < layer.low || v_min > layer.high {
			return None;
		}
		let all_within_ends = u_min >= -self.half_along && u_max <= self.half_along;
		if all_within_ends && v_min >= layer.low && v_max <= layer.high {
			return Some(([1.0; CELLS * CELLS], 1.0));
		}
		let mut cells = [0.0f32; CELLS * CELLS];
		let mut sum = 0.0f32;
		if all_within_ends {
			for k in 0..CELLS {
				let (cz0, cz1) = (cz[k], cz[k + 1]);
				for i in 0..CELLS {
					let (v0, v1, v2, v3) = (cx[i] + cz0, cx[i + 1] + cz0, cx[i + 1] + cz1, cx[i] + cz1);
					let lo = v0.min(v1).min(v2).min(v3);
					let hi = v0.max(v1).max(v2).max(v3);
					if hi < layer.low || lo > layer.high {
						continue;
					}
					let val = if lo >= layer.low && hi <= layer.high {
						1.0
					} else {
						(between(layer.high - lo, self.spread) - between(layer.low - lo, self.spread)).clamp(0.0, 1.0)
					};
					cells[i + CELLS * k] = val;
					sum += val;
				}
			}
			let mean = sum / (CELLS * CELLS) as f32;
			return (mean > 0.0).then_some((cells, mean));
		}
		let along = |point: [f32; 2]| (point[0] - self.middle.x) * self.along[0] + (point[1] - self.middle.z) * self.along[1];
		let across = |point: [f32; 2]| (point[0] - self.middle.x) * self.across[0] + (point[1] - self.middle.z) * self.across[1];
		let tol = (self.half_along.abs().max(layer.low.abs()).max(layer.high.abs()) * 1e-4).max(1e-4);
		for k in 0..CELLS {
			let (az0, az1) = (az[k], az[k + 1]);
			let (cz0, cz1) = (cz[k], cz[k + 1]);
			for i in 0..CELLS {
				let (u0, u1, u2, u3) = (ax[i] + az0, ax[i + 1] + az0, ax[i + 1] + az1, ax[i] + az1);
				let u_lo = u0.min(u1).min(u2).min(u3);
				let u_hi = u0.max(u1).max(u2).max(u3);
				if u_hi < -self.half_along || u_lo > self.half_along {
					continue;
				}
				let (v0, v1, v2, v3) = (cx[i] + cz0, cx[i + 1] + cz0, cx[i + 1] + cz1, cx[i] + cz1);
				let v_lo = v0.min(v1).min(v2).min(v3);
				let v_hi = v0.max(v1).max(v2).max(v3);
				if v_hi < layer.low || v_lo > layer.high {
					continue;
				}
				let val = if u_lo >= -self.half_along && u_hi <= self.half_along {
					if v_lo >= layer.low && v_hi <= layer.high {
						1.0
					} else {
						(between(layer.high - v_lo, self.spread) - between(layer.low - v_lo, self.spread)).clamp(0.0, 1.0)
					}
				} else {
					let (x, z) = (corner_x + i as f32 * cell, corner_z + k as f32 * cell);
					let mut cut = Polygon { points: [[x, z], [x + cell, z], [x + cell, z + cell], [x, z + cell], [0.0; 2], [0.0; 2], [0.0; 2], [0.0; 2]], count: 4 };
					if u_lo < -self.half_along {
						cut = cut.cut(|point| along(point) + self.half_along);
					}
					if u_hi > self.half_along - tol {
						cut = cut.cut(|point| self.half_along - along(point));
					}
					if v_lo < layer.low + tol {
						cut = cut.cut(|point| across(point) - layer.low);
					}
					if v_hi > layer.high - tol {
						cut = cut.cut(|point| layer.high - across(point));
					}
					cut.area() / (cell * cell)
				};
				cells[i + CELLS * k] = val;
				sum += val;
			}
		}
		let mean = sum / (CELLS * CELLS) as f32;
		(mean > 0.0).then_some((cells, mean))
	}

	/// Exact fallback for non-integer or huge (`>= 2^24`) voxel coordinates where `(x + i) + 1` can round
	/// differently from `x + (i + 1)`.
	fn cells_in_layer_plain(&self, layer: SlantLayer, corner_x: f32, corner_z: f32) -> [f32; CELLS * CELLS] {
		let mut cells = [0.0f32; CELLS * CELLS];
		let cell = VOXEL / CELLS as f32;
		let along = |point: [f32; 2]| (point[0] - self.middle.x) * self.along[0] + (point[1] - self.middle.z) * self.along[1];
		let across = |point: [f32; 2]| (point[0] - self.middle.x) * self.across[0] + (point[1] - self.middle.z) * self.across[1];
		for k in 0..CELLS {
			for i in 0..CELLS {
				let (x, z) = (corner_x + i as f32 * cell, corner_z + k as f32 * cell);
				let corners = [[x, z], [x + cell, z], [x + cell, z + cell], [x, z + cell]];
				let (mut u_lo, mut u_hi, mut v_lo, mut v_hi) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
				for point in corners {
					let (u, v) = (along(point), across(point));
					(u_lo, u_hi, v_lo, v_hi) = (u_lo.min(u), u_hi.max(u), v_lo.min(v), v_hi.max(v));
				}
				if u_hi < -self.half_along || u_lo > self.half_along || v_hi < layer.low || v_lo > layer.high {
					continue;
				}
				if u_lo >= -self.half_along && u_hi <= self.half_along {
					cells[i + CELLS * k] = if v_lo >= layer.low && v_hi <= layer.high {
						1.0
					} else {
						(between(layer.high - v_lo, self.spread) - between(layer.low - v_lo, self.spread)).clamp(0.0, 1.0)
					};
					continue;
				}
				let mut square = Polygon::default();
				for point in corners {
					square.push(point);
				}
				let cut = square
					.cut(|point| along(point) + self.half_along)
					.cut(|point| self.half_along - along(point))
					.cut(|point| across(point) - layer.low)
					.cut(|point| layer.high - across(point));
				cells[i + CELLS * k] = cut.area() / (cell * cell);
			}
		}
		cells
	}

	/// The share of each stud cell of the voxel at `corner` its part covers seen from above within the voxel's layer (any
	/// depth counting in full, as for blocks): its section cut to the layer, swept along its level axis, by area.
	fn cells(&self, corner: Vec3A) -> [f32; CELLS * CELLS] {
		self.layer(corner.y).and_then(|layer| self.cells_in_layer(layer, corner.x, corner.z)).map_or([0.0; CELLS * CELLS], |(cells, _)| cells)
	}
}

/// The share of a square lying within `t` of its nearest corner across a direction its sides project onto by `near` and
/// `far` (the square's side times the direction's components, smaller and larger): the width across it rises over `near`,
/// holds to `far` and falls to `near + far`.
fn between(t: f32, (near, far): (f32, f32)) -> f32 {
	let t = t.clamp(0.0, near + far);
	if t <= near {
		if near > 0.0 { t * t / (2.0 * near * far) } else { 0.0 }
	} else if t <= far {
		(near * 0.5 + t - near) / far
	} else {
		1.0 - (near + far - t) * (near + far - t) / (2.0 * near * far)
	}
}

/// A small convex polygon in a plane (at most 8 corners: a square cut by four lines).
#[derive(Clone, Copy, Default)]
struct Polygon {
	points: [[f32; 2]; 8],
	count: usize,
}

impl Polygon {
	#[inline]
	fn push(&mut self, point: [f32; 2]) {
		self.points[self.count] = point;
		self.count += 1;
	}

	fn points(&self) -> &[[f32; 2]] {
		&self.points[..self.count]
	}

	/// What lies where `distance` is not negative (Sutherland-Hodgman).
	#[inline]
	fn cut(&self, distance: impl Fn([f32; 2]) -> f32) -> Polygon {
		let n = self.count;
		if n == 0 {
			return Polygon::default();
		}
		let mut dist = [0.0f32; 8];
		let mut all_in = true;
		let mut any_in = false;
		for (slot, &point) in dist[..n].iter_mut().zip(&self.points[..n]) {
			let d = distance(point);
			*slot = d;
			let inside = d >= 0.0;
			all_in &= inside;
			any_in |= inside;
		}
		if all_in {
			return *self;
		}
		if !any_in {
			return Polygon::default();
		}
		let mut cut = Polygon::default();
		for index in 0..n {
			let next_index = if index + 1 == n { 0 } else { index + 1 };
			let (point, next) = (self.points[index], self.points[next_index]);
			let (a, b) = (dist[index], dist[next_index]);
			let in_a = a >= 0.0;
			if in_a {
				cut.push(point);
			}
			if in_a != (b >= 0.0) {
				let t = a / (a - b);
				cut.push([point[0] + (next[0] - point[0]) * t, point[1] + (next[1] - point[1]) * t]);
			}
		}
		cut
	}

	#[inline]
	fn area(&self) -> f32 {
		let n = self.count;
		if n < 3 {
			return 0.0;
		}
		let mut twice = 0.0f32;
		for index in 0..n {
			let next_index = if index + 1 == n { 0 } else { index + 1 };
			let (p, q) = (self.points[index], self.points[next_index]);
			twice += p[0] * q[1] - q[0] * p[1];
		}
		twice.abs() * 0.5
	}
}

impl Filler {
	fn new(part: &Part, fill: Fill) -> Self {
		let rotation = part.cframe.matrix3;
		// a SpecialMesh fills the box of the mesh it draws: the part's size times abs(Scale), moved by Offset
		// (Roblox applies abs(Scale) to primitive SpecialMeshes, matching render::mod); a head the cylinder standing
		// in it on its smaller horizontal extent (in the engine it closes the floor under a 24-stud one's middle,
		// which the drawn mesh, 0.8 of that across, would leave at 0.1)
		let (size, center) = match &part.geometry {
			Geometry::Special { mesh_type, scale, offset, .. } => {
				let size = part.size * scale.abs();
				let size = if *mesh_type == mesh_type::HEAD {
					let horizontal = size.x.min(size.z);
					Vec3::new(horizontal, size.y, horizontal)
				} else {
					size
				};
				(size, part.cframe.translation + rotation * Vec3A::from(*offset))
			}
			_ => (part.size, part.cframe.translation),
		};
		let half = Vec3A::from(size * 0.5);
		// a box with one axis upright: the thinner of its two others across, the longer along
		let sheet = matches!(fill, Fill::Box)
			.then(|| (0..3).find(|&axis| rotation.col(axis).y.abs() > 0.9999))
			.flatten()
			.and_then(|up| {
				let (a, b) = ((up + 1) % 3, (up + 2) % 3);
				let (across, along) = if size[a] <= size[b] { (a, b) } else { (b, a) };
				(size[across] < VOXEL && size[up] > size[across]).then(|| {
					let reach = rotation.col(along) * half[along];
					Sheet::new(center.y - half[up], center.y + half[up], [center.x - reach.x, center.z - reach.z], [center.x + reach.x, center.z + reach.z], [0.0; 2], center.y)
				})
			})
			.or_else(|| matches!(fill, Fill::Box).then(|| Self::leaning(rotation, size, center, half)).flatten());
		let slant = sheet.and_then(|sheet| (sheet.lean != [0.0; 2]).then(|| Slant::new(rotation, size, center)).flatten());
		Filler {
			fill,
			sheet,
			slant,
			depth: 0.0,
			opacity: 1.0 - part.transparency.clamp(0.0, 1.0),
			size,
			center,
			half,
			inverse: rotation.transpose(),
			extent: rotation.abs() * half,
			aligned: matches!(fill, Fill::Box) && (0..3).all(|column| rotation.col(column).abs().max_element() > 0.9999),
		}
	}

	/// A box leaning off upright as a sheet: one axis level, the thinner of its others under a voxel (and no longer than
	/// the level one), the third taller than it is thick and not lying flat.
	fn leaning(rotation: Mat3A, size: Vec3, center: Vec3A, half: Vec3A) -> Option<Sheet> {
		let along = (0..3).find(|&axis| rotation.col(axis).y.abs() < 1e-4)?;
		let (a, b) = ((along + 1) % 3, (along + 2) % 3);
		let (across, up) = if size[a] <= size[b] { (a, b) } else { (b, a) };
		if !(size[across] < VOXEL && size[up] > size[across] && size[across] <= size[along]) {
			return None;
		}
		let rise = rotation.col(up) * rotation.col(up).y.signum();
		if rise.y < 1e-3 {
			return None;
		}
		let reach = rotation.col(along) * half[along];
		// (its height counts its thickness too)
		let height = half[up] * rise.y + half[across] * rotation.col(across).y.abs();
		Some(Sheet::new(
			center.y - height,
			center.y + height,
			[center.x - reach.x, center.z - reach.z],
			[center.x + reach.x, center.z + reach.z],
			[rise.x / rise.y, rise.z / rise.y],
			center.y,
		))
	}

	/// The share of each stud cell of the voxel at `corner` (its minimum) the part fills, cell
	/// (i, k) at i + CELLS k; an upright sheet fills `top` of its share in the voxel its top edge stands in.
	fn cells(&self, corner: Vec3A, top: f32) -> [f32; CELLS * CELLS] {
		let mut cells = [0.0f32; CELLS * CELLS];
		let cell = VOXEL / CELLS as f32;
		match self.fill {
			Fill::Box if self.aligned => {
				let (lo, hi) = (self.center - self.extent, self.center + self.extent);
				// any thickness inside the layer counts in full (lg-occupancy t0.2-t4)
				let inside = hi.y.min(corner.y + VOXEL) - lo.y.max(corner.y);
				if inside <= 1e-3 {
					return cells;
				}
				let deep = self.deep(inside);
				let overlap = |lo: f32, hi: f32, start: f32| (hi.min(start + cell) - lo.max(start)).clamp(0.0, cell) / cell;
				for k in 0..CELLS {
					let z = overlap(lo.z, hi.z, corner.z + k as f32 * cell);
					if z == 0.0 {
						continue;
					}
					for i in 0..CELLS {
						cells[i + CELLS * k] = overlap(lo.x, hi.x, corner.x + i as f32 * cell) * z * deep;
					}
				}
			}
			Fill::Box if self.slant.is_some() => cells = self.slant.unwrap().cells(corner),
			Fill::Box => {
				// a vertical line through each cell's centre, across the layer, against the turned box
				let up = self.inverse * Vec3A::Y;
				for k in 0..CELLS {
					for i in 0..CELLS {
						let start = self.inverse * (corner + Vec3A::new((i as f32 + 0.5) * cell, 0.0, (k as f32 + 0.5) * cell) - self.center);
						let (mut t0, mut t1) = (0.0f32, VOXEL);
						for axis in 0..3 {
							if up[axis].abs() < 1e-6 {
								if start[axis].abs() > self.half[axis] {
									t1 = -1.0;
								}
							} else {
								let a = (-self.half[axis] - start[axis]) / up[axis];
								let b = (self.half[axis] - start[axis]) / up[axis];
								t0 = t0.max(a.min(b));
								t1 = t1.min(a.max(b));
							}
						}
						if t1 > t0 {
							cells[i + CELLS * k] = self.deep(t1 - t0);
						}
					}
				}
			}
			Fill::Disc => {
				// the head's height inside the layer, then points half a stud apart across each cell
				let reach = self.extent.y;
				if (self.center.y + reach).min(corner.y + VOXEL) - (self.center.y - reach).max(corner.y) <= 1e-3 {
					return cells;
				}
				let step = VOXEL / (CELLS * SPLIT) as f32;
				for k in 0..CELLS {
					for i in 0..CELLS {
						let mut count = 0;
						for b in 0..SPLIT {
							for a in 0..SPLIT {
								let offset = Vec3A::new((i * SPLIT + a) as f32 + 0.5, 0.0, (k * SPLIT + b) as f32 + 0.5) * step;
								let mut u = self.inverse * (corner + offset - self.center) / self.half;
								u.y = 0.0;
								if u.x * u.x + u.z * u.z <= 1.0 {
									count += 1;
								}
							}
						}
						cells[i + CELLS * k] = count as f32 / (SPLIT * SPLIT) as f32;
					}
				}
			}
			// a voxel wholly inside the shape counts every point (each cell `factor`), one wholly past a face
			// of its box none: its corners say so without the 512 points between them ([`Filler::whole`])
			Fill::Volume(shape, factor) => match self.whole(shape, corner) {
				Some(true) => cells = [factor; CELLS * CELLS],
				Some(false) => {}
				None => cells = self.sampled(shape, factor, corner),
			},
		}
		// an upright sheet's share where it is more than its coverage, over the whole cross-section
		let sheet = self.sheet_share(corner, top);
		if sheet > cells.iter().sum::<f32>() / (CELLS * CELLS) as f32 {
			cells = [sheet; CELLS * CELLS];
		}
		cells
	}

	/// What a block `inside` studs deep in a voxel's layer covers of the cells it stands over.
	fn deep(&self, inside: f32) -> f32 {
		if self.depth > 0.0 { (inside / self.depth).min(1.0) } else { 1.0 }
	}

	/// A volume shape's share of each cell of the voxel at `corner`, counted on points half a stud apart
	/// through each cell (the factors' fit samples so).
	fn sampled(&self, shape: Shape, factor: f32, corner: Vec3A) -> [f32; CELLS * CELLS] {
		let mut cells = [0.0f32; CELLS * CELLS];
		let step = VOXEL / (CELLS * SPLIT) as f32;
		for k in 0..CELLS {
			for i in 0..CELLS {
				let mut count = 0;
				for b in 0..SPLIT {
					for a in 0..SPLIT {
						for j in 0..CELLS * SPLIT {
							let offset = Vec3A::new((i * SPLIT + a) as f32 + 0.5, j as f32 + 0.5, (k * SPLIT + b) as f32 + 0.5) * step;
							if inside(shape, self.inverse * (corner + offset - self.center) / self.half, self.size) {
								count += 1;
							}
						}
					}
				}
				cells[i + CELLS * k] = count as f32 / (SPLIT * SPLIT * CELLS * SPLIT) as f32 * factor;
			}
		}
		cells
	}

	/// Whether every point [`Filler::sampled`] counts in the voxel at `corner` is inside the shape (`Some(true)`:
	/// all eight of the voxel's corners are, and the shapes bulge nowhere inwards) or outside it (`Some(false)`:
	/// the corners all lie past one face of the shape's box). `None` where the corners do not say, and far
	/// from the origin, where a float's steps are too coarse to speak for the points between the corners (those
	/// lie a quarter stud inside the voxel, the corners' rounding here under a hundredth).
	fn whole(&self, shape: Shape, corner: Vec3A) -> Option<bool> {
		const FAR: f32 = 1e4;
		const PAST: f32 = 0.05;
		if !(corner.abs().max_element() < FAR && self.center.abs().max_element() < FAR) {
			return None;
		}
		let mut all = true;
		let (mut low, mut high) = (Vec3A::splat(f32::MAX), Vec3A::splat(f32::MIN));
		for index in 0..8 {
			let offset = Vec3A::new(if index & 1 == 0 { 0.0 } else { VOXEL }, if index & 2 == 0 { 0.0 } else { VOXEL }, if index & 4 == 0 { 0.0 } else { VOXEL });
			let local = self.inverse * (corner + offset - self.center);
			all &= inside(shape, local / self.half, self.size);
			low = low.min(local);
			high = high.max(local);
		}
		if all {
			return Some(true);
		}
		// (in studs along the shape's axes: every corner more than PAST beyond the same face)
		((low - self.half).max_element() > PAST || (high + self.half).min_element() < -PAST).then_some(false)
	}

	/// The share of each stud cell of the voxel at `corner` for a turned box (`Fill::Box`, `!self.aligned`),
	/// using precomputed `up = self.inverse * Vec3A::Y`.
	fn turned_box_cells(&self, corner: Vec3A, up: Vec3A) -> [f32; CELLS * CELLS] {
		let mut cells = [0.0f32; CELLS * CELLS];
		let cell = VOXEL / CELLS as f32;
		let up_tiny = [up.x.abs() < 1e-6, up.y.abs() < 1e-6, up.z.abs() < 1e-6];
		for k in 0..CELLS {
			let z_off = (k as f32 + 0.5) * cell;
			for i in 0..CELLS {
				let start = self.inverse * (corner + Vec3A::new((i as f32 + 0.5) * cell, 0.0, z_off) - self.center);
				let (mut t0, mut t1) = (0.0f32, VOXEL);
				for axis in 0..3 {
					if up_tiny[axis] {
						if start[axis].abs() > self.half[axis] {
							t1 = -1.0;
							break;
						}
					} else {
						let a = (-self.half[axis] - start[axis]) / up[axis];
						let b = (self.half[axis] - start[axis]) / up[axis];
						if up[axis] > 0.0 {
							t0 = t0.max(a);
							t1 = t1.min(b);
						} else {
							t0 = t0.max(b);
							t1 = t1.min(a);
						}
						if t1 <= t0 {
							break;
						}
					}
				}
				if t1 > t0 {
					cells[i + CELLS * k] = self.deep(t1 - t0);
				}
			}
		}
		cells
	}

	/// What an upright sheet fills of the voxel at `corner` across the whole cross-section: the share of the voxel's side
	/// its middle line and height cover, `top` of it in the voxel its top edge stands in (SHEET for the sky's light, the
	/// whole share for the sun's: [`SUN_SHEET`]), rising to the whole share as the top edge stands up to SHEET_RISE studs
	/// over the voxel. The light-grid fixture's
	/// "shapes" in the engine (0.747): sheets 0.5 thick and 4 tall through one layer, one in each column of voxels,
	/// darken the floor under them as voxels 0.7 full would, alike turned 30 or 45 degrees and from a voxel's length
	/// up; 3 studs long about 0.45 (2 long or 2 tall 0.3: the floor all but open); sheets as tall across two layers as
	/// the one-layer ones (horizontal coverage alone, 0.125, left the floor open; filling the voxels across the sheet's
	/// thickness closed it). Its "lean" (2026-12-01): rows of such sheets from 8 studs up to 9, 10, 11, 12, 13 and 14 leave
	/// the floor under them at 181, 180, 175.3, 160.6, 114.8 and 0 of 255 (open 181): the layer from 8 to 12 passes 0.66,
	/// 0.48 and 0.30 of the light as the sheet fills 1/2, 3/4 and all of its height, 0.15 with the top a stud over it
	/// (beside the next layer's 0.83), none with it 2 over (the share the top's voxel takes, 0.70, then 0.85, then 1; the
	/// whole share from the first stud over it closed the floor at 13). Its "walls" and lg-specular: down the face of an
	/// 80 x 40 x 0.5-stud wall (0.5 to 2 thick, 20 or 40 tall) OutdoorAmbient falls as in front of a wall whose voxels
	/// are full. A sheet leaning off upright takes the same share of the voxel's side, its middle line taken at heights
	/// through the layer and its height counting its thickness: the fixture's "slant" in a Roblox client (0.747, 2026-12-02),
	/// rows of sheets 4 x 24 through the layer from 8 to 12 leaning 10, 20 and 30 degrees, leave the floor at 162, 165.1 and
	/// 170.3 of 255 when 0.05 thick and 160, 162 and 166.4 when 0.5 thick (upright 160.8): 0.70 of (4 cos + t sin) / 4, the
	/// numbers within 1 of 255; past about 40 degrees the share seen from above is larger ([`Slant`]).
	fn sheet_share(&self, corner: Vec3A, top: f32) -> f32 {
		let Some(sheet) = self.sheet else {
			return 0.0;
		};
		// (a shadowed light's voxels, `top` 0, take the whole share from the first stud over: [`LocalFillers`])
		Self::sheet_share_with_len(sheet, corner, top, if top > 0.0 { SHEET_RISE } else { 0.0 }, sheet.len)
	}

	/// [`Filler::sheet_share`] with the sheet's length known; `rise` 0 takes the whole share in every voxel the sheet rises
	/// through over its top edge's.
	fn sheet_share_with_len(sheet: Sheet, corner: Vec3A, top: f32, rise: f32, sheet_len: f32) -> f32 {
		let (low, high) = (sheet.bottom.max(corner.y), sheet.top.min(corner.y + VOXEL));
		let height = (high - low).clamp(0.0, VOXEL) / VOXEL;
		if height <= 0.0 {
			return 0.0;
		}
		// the middle line clipped to the voxel's square (Liang-Barsky): the share of the voxel's side it covers
		let along = |shift: f32| -> f32 {
			let (mut t0, mut t1) = (0.0f32, 1.0f32);
			for (axis, low) in [(0, corner.x), (1, corner.z)] {
				let start = sheet.from[axis] + shift * sheet.lean[axis];
				let delta = sheet.to[axis] - sheet.from[axis];
				if delta.abs() < 1e-6 {
					if start < low || start > low + VOXEL {
						return 0.0;
					}
					continue;
				}
				let a = (low - start) / delta;
				let b = (low + VOXEL - start) / delta;
				t0 = t0.max(a.min(b));
				t1 = t1.min(a.max(b));
			}
			if t1 <= t0 { 0.0 } else { ((t1 - t0) * sheet_len / VOXEL).min(1.0) }
		};
		// the voxel its top edge stands in `top` full, rising to whole as the top edge stands `rise` studs over it
		let over = sheet.top - (corner.y + VOXEL);
		let fill = if over <= 1e-3 {
			top
		} else if over >= rise {
			1.0
		} else {
			top + (1.0 - top) * over / rise
		};
		if sheet.lean == [0.0; 2] {
			return fill * along(0.0) * height;
		}
		// a leaning sheet's middle line at heights through the voxel's layer, each slice's share by its height
		let slice = (high - low) / LEAN_SLICES as f32;
		let side = (0..LEAN_SLICES).map(|k| along(low + (k as f32 + 0.5) * slice - sheet.middle)).sum::<f32>() * slice / VOXEL;
		fill * side
	}
}

/// The grid's fitted constants: `R_OBJECT_TUNE_GRID="sheet=0.6,sunpower=1.4,sunsheet=0.9,chunk=64,chunkwidth=128"` overrides
/// them (the fits' renders).
struct Tune {
	sheet: f32,
	sun_power: f32,
	sun_sheet: f32,
	/// [`CHUNK_HEIGHT`]
	chunk: f32,
	/// [`CHUNK_WIDTH`]
	chunk_width: f32,
}

/// How many heights through a voxel's layer a leaning sheet's share is taken at ([`Filler::sheet_share_with_len`]).
const LEAN_SLICES: usize = 8;

fn tune() -> &'static Tune {
	static TUNE: std::sync::OnceLock<Tune> = std::sync::OnceLock::new();
	TUNE.get_or_init(|| {
		let mut tune = Tune { sheet: SHEET, sun_power: SUN_SHARE_POWER, sun_sheet: SUN_SHEET, chunk: CHUNK_HEIGHT, chunk_width: CHUNK_WIDTH };
		for pair in std::env::var("R_OBJECT_TUNE_GRID").unwrap_or_default().split(',') {
			let Some((key, value)) = pair.split_once('=') else {
				continue;
			};
			let Ok(value) = value.trim().parse::<f32>() else {
				continue;
			};
			match key.trim() {
				"sheet" => tune.sheet = value,
				"sunpower" => tune.sun_power = value,
				"sunsheet" => tune.sun_sheet = value,
				"chunk" => tune.chunk = value,
				"chunkwidth" => tune.chunk_width = value,
				_ => {}
			}
		}
		tune
	})
}

/// Everything a filler's voxels read of its part: its fill, frame, size, transparency and a
/// SpecialMesh's type, Scale and Offset.
fn encode(part: &Part, fill: Fill, key: &mut Vec<u8>) {
	let floats = |key: &mut Vec<u8>, values: &[f32]| key.extend_from_slice(bytemuck::cast_slice(values));
	let (tag, factor) = match fill {
		Fill::Box => (0u8, 0.0),
		Fill::Disc => (1, 0.0),
		Fill::Volume(shape, factor) => (2 + shape as u8, factor),
	};
	key.push(tag);
	floats(key, &[factor, part.transparency]);
	floats(key, &part.size.to_array());
	floats(key, &part.cframe.to_cols_array());
	if let Geometry::Special { mesh_type, scale, offset, .. } = &part.geometry {
		key.extend_from_slice(&mesh_type.to_le_bytes());
		floats(key, &scale.abs().to_array());
		floats(key, &offset.to_array());
	}
}

/// Everything [`build_from`] reads, in order: the sun it carries and the parts that fill the grid ([`encode`]).
/// Equal keys build equal grids.
pub fn key(scene: &Scene, sun: Option<Vec3>) -> Vec<u8> {
	let mut key = Vec::new();
	if let Some(sun) = sun {
		key.extend_from_slice(bytemuck::cast_slice(&sun.to_array()));
	}
	for part in &scene.parts {
		if let Some(fill) = fill(part) {
			encode(part, fill, &mut key);
		}
	}
	key
}

/// How many parts fill the grid.
pub fn filler_count(scene: &Scene) -> usize {
	scene.parts.iter().filter(|part| fill(part).is_some()).count()
}

/// The parts as a shadowed local light's voxels see them under LightingStyle Soft (render::voxel_field::visibility): every
/// part that casts shadows by its box, MeshParts, unions and balls too, but for MeshParts that collide as their box
/// (CollisionFidelity Box), which hold nothing back (fixtures/lighting-style.luau "meshes" in a Roblox client: a sphere's
/// shell round the light, a pyramid beside it and a bevelled block in the voxel next to it leave the light whole at Box
/// fidelity; at Default or Hull the block darkens as a Part of its box does, so the client goes by what the MeshPart
/// collides with: the lobby's foliage, all Box, holds nothing back). A voxel the parts cover half or more of across
/// (the grid's per-stud cells, any depth in its layer; an upright sheet the layers it rises through, not the one its
/// top edge stands in) lets through what each of them leaves, its opacity times how deep it reaches into the layer, in
/// full from LOCAL_DEPTH; a voxel covered less lets all of it through (fixtures/lighting-style.luau "visibility",
/// "lights", "voxels" in a Roblox client: plates 0.4 thick and a 4-stud ball in one voxel close it as a block does, a
/// 1-stud wall the voxels it rises through; a ball over four voxels' corners, a 1-stud cube, 1- and 2-stud plates and a
/// sheet 0.4 thick and one layer tall leave them about open; a plate 0.4 thick across two layers darkens about half as
/// much as within one, a MeshPart quad 0.001 thick on a layer's boundary nothing; plates of Transparency 0.25 to 0.9
/// 0.72 / 0.47 / 0.29 / 0.23 / 0.08 of an opaque one's darkening).
struct LocalFiller {
	filler: Filler,
	lo: Vec3A,
	hi: Vec3A,
	/// Precomputed `filler.inverse * Vec3A::Y`
	up: Vec3A,
	/// Half-voxel (2 studs) projected onto each local axis of the box, for OBB-vs-voxel-AABB culling
	voxel_proj: Vec3A,
	/// Precomputed sheet length (`hypot`) when `filler.sheet.is_some()`
	sheet_length: f32,
	/// Hash of this filler's exact geometry and opacity, for per-light visibility caching
	hash: u64,
}

/// Coarse 2D X-Z spatial grid indexing [`LocalFiller`]s so each light visits only the fillers whose
/// world AABB can overlap its voxel box.
struct LocalGrid {
	origin: [f32; 2],
	dims: [usize; 2],
	inv_cell: f32,
	starts: Vec<u32>,
	indices: Vec<u32>,
	/// Fillers spanning too many cells or lying outside the clamped grid (and all fillers for small scenes)
	overflow: Vec<u32>,
}

const LOCAL_GRID_CELL: f32 = 32.0;
const LOCAL_GRID_MAX_SIDE: usize = 128;
const LOCAL_GRID_MAX_CELLS_PER_FILLER: usize = 16;

impl LocalGrid {
	fn build(fillers: &[LocalFiller]) -> Self {
		if fillers.len() <= 32 {
			return Self {
				origin: [0.0; 2],
				dims: [0, 0],
				inv_cell: 0.0,
				starts: Vec::new(),
				indices: Vec::new(),
				overflow: (0..fillers.len() as u32).collect(),
			};
		}
		// Compute bounds from compact fillers (ignoring huge baseplates/skyboxes that span > 256 studs)
		// so one giant floor does not blow out the grid resolution for normal parts.
		let (mut lo_x, mut hi_x) = (f32::INFINITY, f32::NEG_INFINITY);
		let (mut lo_z, mut hi_z) = (f32::INFINITY, f32::NEG_INFINITY);
		for lf in fillers {
			let sx = lf.hi.x - lf.lo.x;
			let sz = lf.hi.z - lf.lo.z;
			if sx <= LOCAL_GRID_CELL * 8.0 && sz <= LOCAL_GRID_CELL * 8.0 && lf.lo.x.abs() < 1e6 && lf.lo.z.abs() < 1e6 {
				lo_x = lo_x.min(lf.lo.x);
				hi_x = hi_x.max(lf.hi.x);
				lo_z = lo_z.min(lf.lo.z);
				hi_z = hi_z.max(lf.hi.z);
			}
		}
		if !lo_x.is_finite() || !lo_z.is_finite() {
			return Self {
				origin: [0.0; 2],
				dims: [0, 0],
				inv_cell: 0.0,
				starts: Vec::new(),
				indices: Vec::new(),
				overflow: (0..fillers.len() as u32).collect(),
			};
		}
		let span_x = (hi_x - lo_x).max(LOCAL_GRID_CELL);
		let span_z = (hi_z - lo_z).max(LOCAL_GRID_CELL);
		let cell = LOCAL_GRID_CELL.max(span_x / LOCAL_GRID_MAX_SIDE as f32).max(span_z / LOCAL_GRID_MAX_SIDE as f32);
		let inv_cell = 1.0 / cell;
		let ox = (lo_x * inv_cell).floor() * cell;
		let oz = (lo_z * inv_cell).floor() * cell;
		let nx = (((hi_x - ox) * inv_cell).floor() as usize + 1).clamp(1, LOCAL_GRID_MAX_SIDE);
		let nz = (((hi_z - oz) * inv_cell).floor() as usize + 1).clamp(1, LOCAL_GRID_MAX_SIDE);
		let cell_range = |lf: &LocalFiller| -> Option<(usize, usize, usize, usize)> {
			let x0f = ((lf.lo.x - ox) * inv_cell).floor();
			let x1f = ((lf.hi.x - ox) * inv_cell).floor();
			let z0f = ((lf.lo.z - oz) * inv_cell).floor();
			let z1f = ((lf.hi.z - oz) * inv_cell).floor();
			if x0f < 0.0 || z0f < 0.0 || x1f >= nx as f32 || z1f >= nz as f32 {
				return None;
			}
			let (x0, x1, z0, z1) = (x0f as usize, x1f as usize, z0f as usize, z1f as usize);
			let count = (x1 - x0 + 1).saturating_mul(z1 - z0 + 1);
			(count <= LOCAL_GRID_MAX_CELLS_PER_FILLER).then_some((x0, x1, z0, z1))
		};
		let mut starts = vec![0u32; nx * nz + 1];
		let mut overflow = Vec::new();
		for (idx, lf) in fillers.iter().enumerate() {
			if let Some((x0, x1, z0, z1)) = cell_range(lf) {
				for cz in z0..=z1 {
					let base = cz * nx;
					for cx in x0..=x1 {
						starts[base + cx + 1] += 1;
					}
				}
			} else {
				overflow.push(idx as u32);
			}
		}
		for i in 1..starts.len() {
			starts[i] += starts[i - 1];
		}
		let mut next = starts.clone();
		let mut indices = vec![0u32; *starts.last().unwrap() as usize];
		for (idx, lf) in fillers.iter().enumerate() {
			if let Some((x0, x1, z0, z1)) = cell_range(lf) {
				for cz in z0..=z1 {
					let base = cz * nx;
					for cx in x0..=x1 {
						let cell_idx = base + cx;
						indices[next[cell_idx] as usize] = idx as u32;
						next[cell_idx] += 1;
					}
				}
			}
		}
		Self { origin: [ox, oz], dims: [nx, nz], inv_cell, starts, indices, overflow }
	}
}

pub(super) struct LocalFillers {
	fillers: Vec<LocalFiller>,
	grid: LocalGrid,
}

/// How deep inside a voxel's layer a part closes it in full for a local light's voxels ([`LocalFillers`]).
const LOCAL_DEPTH: f32 = 0.4;

/// What a block `inside` studs deep in a voxel's layer covers of it for a local light's voxels ([`LocalFillers`]).
fn deep(inside: f32) -> f32 {
	(inside / LOCAL_DEPTH).min(1.0)
}
/// The share of a voxel's cross-section parts cover from which they close it for a local light's voxels.
const LOCAL_COVER: f32 = 0.5;

impl LocalFillers {
	pub(super) fn new(scene: &Scene) -> Self {
		use std::hash::{Hash, Hasher};
		let fillers: Vec<LocalFiller> = scene
			.parts
			.iter()
			.filter(|part| part.cast_shadow && part.transparency < 1.0 && part.cframe.is_finite() && part.size.is_finite())
			.filter(|part| !matches!(&part.geometry, Geometry::Special { scale, offset, .. } if !scale.is_finite() || !offset.is_finite()))
			// a MeshPart that collides as its box (CollisionFidelity Box) holds nothing back
			.filter(|part| !(matches!(part.geometry, Geometry::MeshPart { .. }) && part.collision.as_ref().is_some_and(|collision| collision.box_fidelity)))
			.map(|part| {
				let mut filler = Filler { depth: LOCAL_DEPTH, ..Filler::new(part, Fill::Box) };
				// (a sheet leaning off upright is a turned box to a local light's voxels)
				if filler.slant.is_some() || filler.sheet.is_some_and(|sheet| sheet.lean != [0.0; 2]) {
					(filler.sheet, filler.slant) = (None, None);
				}
				let mut hasher = std::collections::hash_map::DefaultHasher::new();
				for value in [filler.center.to_array(), filler.half.to_array(), filler.inverse.x_axis.to_array(), filler.inverse.y_axis.to_array(), filler.inverse.z_axis.to_array()].iter().flatten().chain([&filler.opacity]) {
					value.to_bits().hash(&mut hasher);
				}
				let lo = filler.center - filler.extent;
				let hi = filler.center + filler.extent;
				let up = filler.inverse * Vec3A::Y;
				let abs_inv = filler.inverse.abs();
				let voxel_proj = (abs_inv.x_axis + abs_inv.y_axis + abs_inv.z_axis) * (VOXEL * 0.5);
				let sheet_length = filler.sheet.map_or(0.0, |sheet| (sheet.to[0] - sheet.from[0]).hypot(sheet.to[1] - sheet.from[1]));
				LocalFiller { filler, lo, hi, up, voxel_proj, sheet_length, hash: hasher.finish() }
			})
			.collect();
		let grid = LocalGrid::build(&fillers);
		LocalFillers { fillers, grid }
	}

	pub(super) fn is_empty(&self) -> bool {
		self.fillers.is_empty()
	}

	/// Indices of fillers whose world AABB can overlap the voxel box `[min, min + dims * VOXEL]`,
	/// sorted in ascending original filler order without duplicates.
	pub(super) fn query(&self, min: Vec3, dims: [usize; 3]) -> Vec<u32> {
		let max = min + Vec3::new(dims[0] as f32, dims[1] as f32, dims[2] as f32) * VOXEL;
		let overlaps = |lf: &LocalFiller| lf.hi.x >= min.x && lf.lo.x <= max.x && lf.hi.y >= min.y && lf.lo.y <= max.y && lf.hi.z >= min.z && lf.lo.z <= max.z;
		let mut out = Vec::new();
		for &idx in &self.grid.overflow {
			if overlaps(&self.fillers[idx as usize]) {
				out.push(idx);
			}
		}
		let [nx, nz] = self.grid.dims;
		if nx > 0 && nz > 0 {
			let [ox, oz] = self.grid.origin;
			let inv = self.grid.inv_cell;
			let x0f = ((min.x - ox) * inv).floor();
			let x1f = ((max.x - ox) * inv).floor();
			let z0f = ((min.z - oz) * inv).floor();
			let z1f = ((max.z - oz) * inv).floor();
			if x1f >= 0.0 && z1f >= 0.0 && x0f < nx as f32 && z0f < nz as f32 {
				let x0 = x0f.max(0.0) as usize;
				let x1 = (x1f as usize).min(nx - 1);
				let z0 = z0f.max(0.0) as usize;
				let z1 = (z1f as usize).min(nz - 1);
				for cz in z0..=z1 {
					let base = cz * nx;
					for cx in x0..=x1 {
						let cell = base + cx;
						let start = self.grid.starts[cell] as usize;
						let end = self.grid.starts[cell + 1] as usize;
						for &idx in &self.grid.indices[start..end] {
							if overlaps(&self.fillers[idx as usize]) {
								out.push(idx);
							}
						}
					}
				}
			}
		}
		out.sort_unstable();
		out.dedup();
		out
	}

	/// Per-light visibility cache key: hashes only the light's position, range and the fillers that
	/// overlap its voxel box, so moving parts elsewhere do not invalidate unaffected lights.
	pub(super) fn light_key(&self, candidates: &[u32], position: Vec3, range: f32) -> u64 {
		use std::hash::{Hash, Hasher};
		let mut hasher = std::collections::hash_map::DefaultHasher::new();
		(position.to_array().map(f32::to_bits), range.to_bits(), candidates.len()).hash(&mut hasher);
		for &idx in candidates {
			self.fillers[idx as usize].hash.hash(&mut hasher);
		}
		hasher.finish()
	}

	/// Each voxel's transmission (1 open) of the voxels from `min` (a multiple of the voxel), `dims` along X, Y and Z,
	/// index x + nx (z + nz y), for those whose middle lies within `radius` of `centre` (the others 1).
	#[cfg(test)]
	pub(super) fn transmission(&self, min: Vec3, dims: [usize; 3], centre: Vec3, radius: f32) -> Vec<f32> {
		let candidates = self.query(min, dims);
		self.transmission_candidates(&candidates, min, dims, centre, radius).0
	}

	/// [`transmission`] restricted to pre-queried `candidates`, also reporting whether any voxel ended
	/// up with transmission != 1.0.
	pub(super) fn transmission_candidates(&self, candidates: &[u32], min: Vec3, dims: [usize; 3], centre: Vec3, radius: f32) -> (Vec<f32>, bool) {
		let [nx, ny, nz] = dims;
		let count = nx * ny * nz;
		// per voxel: what the parts covering it let through, whether one covers all of its cross-section, else the
		// cells' union cover (any depth) of those covering some
		let mut through = vec![1.0f32; count];
		let mut full = vec![false; count];
		let mut open: foldhash::HashMap<usize, [f32; CELLS * CELLS]> = foldhash::HashMap::with_hasher(Default::default());
		let reach_sq = radius * radius;
		let cell = VOXEL / CELLS as f32;
		let overlap = |lo: f32, hi: f32, start: f32| (hi.min(start + cell) - lo.max(start)).clamp(0.0, cell) / cell;
		for &idx in candidates {
			let lf = &self.fillers[idx as usize];
			let filler = &lf.filler;
			let Some((first, last)) = reach(filler, min, dims) else {
				continue;
			};
			// AABB-vs-sphere reject against the clipped voxel-centre box (conservative margin for float rounding)
			let bmin = Vec3::new(min.x + first[0] as f32 * VOXEL + VOXEL * 0.5, min.y + first[1] as f32 * VOXEL + VOXEL * 0.5, min.z + first[2] as f32 * VOXEL + VOXEL * 0.5);
			let bmax = Vec3::new(min.x + last[0] as f32 * VOXEL + VOXEL * 0.5, min.y + last[1] as f32 * VOXEL + VOXEL * 0.5, min.z + last[2] as f32 * VOXEL + VOXEL * 0.5);
			let nearest = centre.clamp(bmin, bmax);
			if (nearest - centre).length_squared() > reach_sq + 1e-2 {
				continue;
			}
			let (lo, hi) = (lf.lo, lf.hi);
			if filler.aligned && filler.sheet.is_none() {
				// Axis-aligned, non-sheet block: hoist Y depth/factor and Z cell overlaps out of the inner X loop.
				for y in first[1]..=last[1] {
					let at_y = min.y + y as f32 * VOXEL;
					let dy = at_y + VOXEL * 0.5 - centre.y;
					let dy2 = dy * dy;
					if dy2 > reach_sq + 1e-2 {
						continue;
					}
					let inside = hi.y.min(at_y + VOXEL) - lo.y.max(at_y);
					if inside <= 1e-3 {
						continue;
					}
					let deep = self::deep(inside);
					let factor = 1.0 - filler.opacity * deep;
					let y_off = nz * y;
					for z in first[2]..=last[2] {
						let at_z = min.z + z as f32 * VOXEL;
						let dz = at_z + VOXEL * 0.5 - centre.z;
						let dz2 = dz * dz;
						if dy2 + dz2 > reach_sq + 1e-2 {
							continue;
						}
						let across_z = (hi.z.min(at_z + VOXEL) - lo.z.max(at_z)).clamp(0.0, VOXEL) / VOXEL;
						if across_z <= 0.0 {
							continue;
						}
						let full_z = across_z >= 1.0;
						let oz: [f32; CELLS] = std::array::from_fn(|k| overlap(lo.z, hi.z, at_z + k as f32 * cell));
						let oz_sum = oz[0] + oz[1] + oz[2] + oz[3];
						let row_off = nx * (z + y_off);
						for x in first[0]..=last[0] {
							let at_x = min.x + x as f32 * VOXEL;
							let dx = at_x + VOXEL * 0.5 - centre.x;
							if dx * dx + dy2 + dz2 > reach_sq {
								continue;
							}
							let voxel = x + row_off;
							if full[voxel] && through[voxel] == 0.0 {
								continue;
							}
							let across_x = (hi.x.min(at_x + VOXEL) - lo.x.max(at_x)).clamp(0.0, VOXEL) / VOXEL;
							if across_x >= 1.0 && full_z {
								full[voxel] = true;
								through[voxel] *= factor;
								continue;
							}
							if across_x <= 0.0 || oz_sum <= 0.0 {
								continue;
							}
							let ox: [f32; CELLS] = std::array::from_fn(|i| overlap(lo.x, hi.x, at_x + i as f32 * cell));
							if ox[0] + ox[1] + ox[2] + ox[3] <= 0.0 {
								continue;
							}
							if !full[voxel] {
								let entry = open.entry(voxel).or_insert([1.0; CELLS * CELLS]);
								for (k, &zk) in oz.iter().enumerate() {
									if zk == 0.0 {
										continue;
									}
									let base = CELLS * k;
									for (i, &xi) in ox.iter().enumerate() {
										entry[base + i] *= 1.0 - (xi * zk).min(1.0);
									}
								}
							}
							through[voxel] *= factor;
						}
					}
				}
			} else if filler.aligned {
				// Axis-aligned upright sheet: hoist Y overlap and Z cell overlaps, compute sheet_share once.
				let sheet = filler.sheet.unwrap();
				for y in first[1]..=last[1] {
					let at_y = min.y + y as f32 * VOXEL;
					let dy = at_y + VOXEL * 0.5 - centre.y;
					let dy2 = dy * dy;
					if dy2 > reach_sq + 1e-2 {
						continue;
					}
					let inside = hi.y.min(at_y + VOXEL) - lo.y.max(at_y);
					if inside <= 1e-3 {
						continue;
					}
					let deep_val = self::deep(inside);
					let y_off = nz * y;
					for z in first[2]..=last[2] {
						let at_z = min.z + z as f32 * VOXEL;
						let dz = at_z + VOXEL * 0.5 - centre.z;
						let dz2 = dz * dz;
						if dy2 + dz2 > reach_sq + 1e-2 {
							continue;
						}
						let oz: [f32; CELLS] = std::array::from_fn(|k| overlap(lo.z, hi.z, at_z + k as f32 * cell));
						let row_off = nx * (z + y_off);
						for x in first[0]..=last[0] {
							let at_x = min.x + x as f32 * VOXEL;
							let dx = at_x + VOXEL * 0.5 - centre.x;
							if dx * dx + dy2 + dz2 > reach_sq {
								continue;
							}
							let voxel = x + row_off;
							if full[voxel] && through[voxel] == 0.0 {
								continue;
							}
							let ox: [f32; CELLS] = std::array::from_fn(|i| overlap(lo.x, hi.x, at_x + i as f32 * cell));
							let mut box_any = [0.0f32; CELLS * CELLS];
							let mut box_deep = [0.0f32; CELLS * CELLS];
							for (k, &zk) in oz.iter().enumerate() {
								if zk == 0.0 {
									continue;
								}
								let base = CELLS * k;
								for (i, &xi) in ox.iter().enumerate() {
									let a = xi * zk;
									box_any[base + i] = a;
									box_deep[base + i] = a * deep_val;
								}
							}
							let at = Vec3A::new(at_x, at_y, at_z);
							let s = Filler::sheet_share_with_len(sheet, at, 0.0, 0.0, lf.sheet_length);
							let deep_sum: f32 = box_deep.iter().sum();
							let deep_cells = if s > deep_sum / (CELLS * CELLS) as f32 { [s; CELLS * CELLS] } else { box_deep };
							let any_sum: f32 = box_any.iter().sum();
							let cover = if s > any_sum / (CELLS * CELLS) as f32 { [s; CELLS * CELLS] } else { box_any };
							let covered: f32 = cover.iter().sum();
							if covered <= 0.0 {
								continue;
							}
							if !full[voxel] {
								for (c, share) in open.entry(voxel).or_insert([1.0; CELLS * CELLS]).iter_mut().zip(cover) {
									*c *= 1.0 - share.min(1.0);
								}
							}
							let deep = (deep_cells.iter().sum::<f32>() / covered).min(1.0);
							through[voxel] *= 1.0 - filler.opacity * deep;
						}
					}
				}
			} else {
				// Turned block (or turned sheet): 3-axis OBB-vs-voxel-AABB reject, wholly-inside fast path,
				// and single 16-ray pass (no duplicate cells() call for sheets).
				let center_max = filler.center.abs().max_element();
				for y in first[1]..=last[1] {
					let at_y = min.y + y as f32 * VOXEL;
					let dy = at_y + VOXEL * 0.5 - centre.y;
					let dy2 = dy * dy;
					if dy2 > reach_sq + 1e-2 {
						continue;
					}
					let y_off = nz * y;
					for z in first[2]..=last[2] {
						let at_z = min.z + z as f32 * VOXEL;
						let dz = at_z + VOXEL * 0.5 - centre.z;
						let dz2 = dz * dz;
						if dy2 + dz2 > reach_sq + 1e-2 {
							continue;
						}
						let row_off = nx * (z + y_off);
						for x in first[0]..=last[0] {
							let at_x = min.x + x as f32 * VOXEL;
							let dx = at_x + VOXEL * 0.5 - centre.x;
							if dx * dx + dy2 + dz2 > reach_sq {
								continue;
							}
							let voxel = x + row_off;
							if full[voxel] && through[voxel] == 0.0 {
								continue;
							}
							let at = Vec3A::new(at_x, at_y, at_z);
							let abs_c = (filler.inverse * (at + Vec3A::splat(VOXEL * 0.5) - filler.center)).abs();
							let margin = (at.abs().max_element().max(center_max) * 1e-5).max(1e-3);
							if (abs_c - filler.half - lf.voxel_proj).max_element() > margin {
								continue;
							}
							if filler.sheet.is_none() && (abs_c + lf.voxel_proj + Vec3A::splat(margin) - filler.half).max_element() < 0.0 {
								full[voxel] = true;
								through[voxel] *= 1.0 - filler.opacity;
								continue;
							}
							let box_deep = filler.turned_box_cells(at, lf.up);
							let (deep_cells, cover) = if let Some(sheet) = filler.sheet {
								let box_any = box_deep.map(|share| if share > 0.0 { 1.0 } else { 0.0 });
								let s = Filler::sheet_share_with_len(sheet, at, 0.0, 0.0, lf.sheet_length);
								let dc = if s > box_deep.iter().sum::<f32>() / (CELLS * CELLS) as f32 { [s; CELLS * CELLS] } else { box_deep };
								let cov = if s > box_any.iter().sum::<f32>() / (CELLS * CELLS) as f32 { [s; CELLS * CELLS] } else { box_any };
								(dc, cov)
							} else {
								let cov = box_deep.map(|share| if share > 0.0 { 1.0 } else { 0.0 });
								(box_deep, cov)
							};
							let covered: f32 = cover.iter().sum();
							if covered <= 0.0 {
								continue;
							}
							if !full[voxel] {
								for (c, share) in open.entry(voxel).or_insert([1.0; CELLS * CELLS]).iter_mut().zip(cover) {
									*c *= 1.0 - share.min(1.0);
								}
							}
							let deep = (deep_cells.iter().sum::<f32>() / covered).min(1.0);
							through[voxel] *= 1.0 - filler.opacity * deep;
						}
					}
				}
			}
		}
		for (voxel, cells) in open {
			if !full[voxel] && 1.0 - cells.iter().sum::<f32>() / ((CELLS * CELLS) as f32) < LOCAL_COVER {
				through[voxel] = 1.0;
			}
		}
		let any_blocked = through.iter().any(|&v| v != 1.0);
		(through, any_blocked)
	}
}

/// The scene's grid, carrying the sun while it is up ([`grid_sun`]).
pub fn build(scene: &Scene) -> Option<LightGrid> {
	build_from(scene, None, false, grid_sun(scene)).map(|state| LightGrid { origin: state.origin, dims: state.dims, values: state.values, sun: state.sun })
}

/// The direction the grid's sun light comes from while the sun or moon is up; `None` otherwise and in a
/// ViewportFrame's world. A view reads it where its shadow maps do not reach: past their reach from the camera at
/// every graphics quality level (the client's `voxsun` from 900 studs up is the same at levels 3-21), everywhere at
/// a level without them or under `RObjectNoSunShadowMaps` (crate::quality, render::view_sun_cascades).
pub fn grid_sun(scene: &Scene) -> Option<Vec3> {
	let environment = &scene.environment;
	if environment.viewport.is_some() {
		return None;
	}
	let direct = super::environment::direct_light(environment.clock_time, environment.geographic_latitude, environment.environment_diffuse_scale);
	(direct.direction.y > 0.0 && direct.strength.max_element() > 0.0).then_some(direct.direction)
}

/// What a build keeps for the next one's update: each filler's key and voxels, the voxels'
/// transmissions and the light entering every layer, and what the sun's light was propagated with.
struct Detail {
	keys: Vec<u8>,
	ranges: Vec<std::ops::Range<usize>>,
	filled: Vec<Vec<(u32, f32)>>,
	transmission: Vec<f32>,
	entering: Vec<f32>,
	/// The sun the state's `sun` was propagated from and whether its transmissions were its own ([`sun_differs`])
	sun_from: Option<(Vec3, bool)>,
	/// What lets the sun's light be propagated again only where it can change ([`propagate_sun_again`])
	sun: Option<SunDetail>,
}

/// Each voxel's sun light (as the transmissions' layout) and, where upright sheets make them differ from the sky's
/// ([`sun_differs`]), the transmissions the sun passed through and the sheets' own voxel lists.
struct SunDetail {
	light: Vec<f32>,
	own: Option<SunOwn>,
}

struct SunOwn {
	transmission: Vec<f32>,
	/// A sheet's voxels for the sun ([`SUN_SHEET`]), none for the other fillers (theirs are the sky's)
	sheets: Vec<Option<Vec<(u32, f32)>>>,
}

impl SunOwn {
	fn bytes(&self) -> usize {
		self.transmission.len() * 4 + self.sheets.iter().map(|sheet| sheet.as_ref().map_or(0, |voxels| voxels.len() * 8) + 24).sum::<usize>()
	}
}

/// Which of a grid's voxels may hold other values than the grid it was updated from ([`GridState::change`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Change {
	/// Built anew, from no grid.
	Anew,
	/// Those within the box from `min` to `max` (voxels along X, Y and Z, `max` excluded): none when it is empty.
	Within { min: [usize; 3], max: [usize; 3] },
}

impl Change {
	const NONE: Change = Change::Within { min: [usize::MAX; 3], max: [0; 3] };

	/// No voxel's values changed.
	pub fn none(&self) -> bool {
		matches!(self, Change::Within { min, max } if (0..3).any(|axis| min[axis] >= max[axis]))
	}

	fn add(&mut self, x: usize, y: usize, z: usize) {
		if let Change::Within { min, max } = self {
			for (axis, at) in [x, y, z].into_iter().enumerate() {
				min[axis] = min[axis].min(at);
				max[axis] = max[axis].max(at + 1);
			}
		}
	}

	fn whole(dims: [usize; 3]) -> Change {
		Change::Within { min: [0; 3], max: dims }
	}
}

/// Live uploads use one tight box per occupied tile. Two distant changes
/// must not force a write of all the unchanged texels between them.
#[derive(Default)]
pub(super) struct Patches {
	pub boxes: std::collections::HashMap<[usize; 3], Change, foldhash::fast::RandomState>,
	pub writes: usize,
}

trait RecordChange {
	fn add(&mut self, x: usize, y: usize, z: usize);
}

impl RecordChange for Change {
	fn add(&mut self, x: usize, y: usize, z: usize) {
		Change::add(self, x, y, z);
	}
}

struct Changes<'a> {
	overall: Change,
	patches: Option<&'a mut Patches>,
}

impl Changes<'_> {
	fn whole(&mut self, dims: [usize; 3]) {
		self.overall = Change::whole(dims);
		if let Some(patches) = &mut self.patches {
			patches.boxes.clear();
		}
	}
}

impl RecordChange for Changes<'_> {
	fn add(&mut self, x: usize, y: usize, z: usize) {
		self.overall.add(x, y, z);
		if let Some(patches) = &mut self.patches {
			const TILE: usize = 32;
			let tile = [x / TILE, y / TILE, z / TILE];
			patches.boxes.entry(tile).or_insert(Change::NONE).add(x, y, z);
			patches.writes += 1;
		}
	}
}

/// A built grid, with what its next update needs when it was asked to keep that.
pub struct GridState {
	pub origin: Vec3,
	pub dims: [usize; 3],
	/// Its visibility per voxel, as [`LightGrid::values`]
	pub values: Vec<u8>,
	/// The sun's light per voxel, as [`LightGrid::sun`]
	pub sun: Option<Vec<u8>>,
	/// Where its values differ from those of the grid it was updated from
	pub change: Change,
	fillers: usize,
	detail: Option<Detail>,
}

impl GridState {
	pub(super) fn check(&self, scene: &Scene, sun: Option<Vec3>) {
		let fresh = build_from(scene, None, true, sun).expect("live grid without fillers");
		assert_eq!((self.origin, self.dims), (fresh.origin, fresh.dims));
		assert!(self.values == fresh.values, "sky bytes differ");
		assert!(self.sun == fresh.sun, "sun bytes differ");
		let detail = self.detail.as_ref().unwrap();
		let expected = fresh.detail.as_ref().unwrap();
		assert!(same_bits(&detail.transmission, &expected.transmission), "transmission differs");
		assert!(same_bits(&detail.entering, &expected.entering), "entering light differs");
		assert_eq!(detail.sun_from, expected.sun_from);
		if let Some(reference) = &expected.sun {
			let actual = detail.sun.as_ref().unwrap();
			assert!(same_bits(&actual.light, &reference.light), "sun light differs");
			if let Some(own) = &reference.own {
				assert!(same_bits(&actual.own.as_ref().unwrap().transmission, &own.transmission), "sun transmission differs");
			}
		}
	}

	pub fn fillers(&self) -> usize {
		self.fillers
	}

	pub fn kept(&self) -> bool {
		self.detail.is_some()
	}

	/// Lets go of what only an update reads.
	pub fn forget(&mut self) {
		self.detail = None;
		self.values = Vec::new();
		self.sun = None;
	}

	/// Lets go of what only propagates the sun's light again where it changed (the next update propagates it anew
	/// where any of its transmissions changed); whether there was any.
	pub fn forget_sun(&mut self) -> bool {
		self.detail.as_mut().and_then(|detail| detail.sun.take()).is_some()
	}

	pub fn bytes(&self) -> u64 {
		let detail = self.detail.as_ref().map_or(0, |detail| {
			let sun = detail.sun.as_ref().map_or(0, |sun| sun.light.len() * 4 + sun.own.as_ref().map_or(0, SunOwn::bytes));
			detail.keys.len() + detail.ranges.len() * 16 + detail.filled.iter().map(|voxels| voxels.len() * 8 + 24).sum::<usize>() + (detail.transmission.len() + detail.entering.len()) * 4 + sun
		});
		(self.values.len() + self.sun.as_ref().map_or(0, Vec::len) + detail) as u64
	}
}

/// The scene's grid, carrying `sun`'s light if given ([`grid_sun`]; only a view that sees past its sun shadow maps
/// reads it, render::grid_sun_for). From `previous` (a state kept from a scene with as many fillers in the same
/// grid) only the voxels the changed fillers filled or fill now are combined again, and the light below them
/// propagated again; otherwise it is built anew. `keep` keeps what the next update needs.
pub fn build_from(scene: &Scene, previous: Option<GridState>, keep: bool, sun: Option<Vec3>) -> Option<GridState> {
	build_grid(scene, previous, keep, sun, None)
}

pub(super) fn build_live(scene: &Scene, previous: Option<GridState>, sun: Option<Vec3>, patches: &mut Patches) -> Option<GridState> {
	build_grid(scene, previous, true, sun, Some(patches))
}

fn build_grid(scene: &Scene, previous: Option<GridState>, keep: bool, sun: Option<Vec3>, patches: Option<&mut Patches>) -> Option<GridState> {
	let need_keys = keep || previous.as_ref().is_some_and(|p| p.detail.is_some());
	let mut keys = Vec::new();
	let mut ranges = Vec::new();
	let capacity = if patches.is_some() { previous.as_ref().map_or(0, GridState::fillers) } else { scene.parts.len() };
	let mut fillers = Vec::with_capacity(capacity);
	for part in &scene.parts {
		if let Some(fill) = fill(part) {
			if need_keys {
				let start = keys.len();
				encode(part, fill, &mut keys);
				ranges.push(start..keys.len());
			}
			fillers.push(Filler::new(part, fill));
		}
	}
	if fillers.is_empty() {
		return None;
	}
	let (min, dims) = frame(&fillers);
	// (a kept grid of the same size moved elsewhere: what it propagated is this one's where its transmissions are)
	let mut same_size = None;
	if let Some(GridState { origin, dims: kept_dims, values, sun: kept_sun, detail: Some(detail), .. }) = previous
		&& kept_dims == dims
	{
		if origin == min && (patches.is_some() || detail.ranges.len() == ranges.len()) {
			if let Some(state) = update(&fillers, (&keys, &ranges), (min, dims), (values, kept_sun), detail, keep, sun, patches) {
				return Some(state);
			}
		} else if patches.is_none() {
			same_size = Some(Propagated { values, sun: kept_sun, detail, floors: chunk_floors(origin, kept_dims) });
		}
	}
	Some(full(&fillers, (keys, ranges), (min, dims), keep, sun, same_size))
}

/// The grid's minimum corner and its voxels along X, Y and Z around `fillers`.
fn frame(fillers: &[Filler]) -> (Vec3, [usize; 3]) {
	let mut lo = Vec3A::splat(f32::MAX);
	let mut hi = Vec3A::splat(f32::MIN);
	for filler in fillers {
		lo = lo.min(filler.center - filler.extent);
		hi = hi.max(filler.center + filler.extent);
	}
	// two open voxels around, one above (the light entering it is the open sky's)
	let mut min = ((Vec3::from(lo) - Vec3::new(8.0, 8.0, 8.0)) / VOXEL).floor() * VOXEL;
	let mut max = ((Vec3::from(hi) + Vec3::new(8.0, 4.0, 8.0)) / VOXEL).ceil() * VOXEL;
	let limits = Vec3::new(MAX_XZ as f32, MAX_Y as f32, MAX_XZ as f32) * VOXEL;
	for axis in 0..3 {
		if max[axis] - min[axis] > limits[axis] {
			let middle = ((min[axis] + max[axis]) * 0.5 / VOXEL).round() * VOXEL;
			// keep the top (where the light enters) when cutting vertically
			if axis == 1 {
				min[axis] = max[axis] - limits[axis];
			} else {
				min[axis] = middle - limits[axis] * 0.5;
				max[axis] = middle + limits[axis] * 0.5;
			}
		}
	}
	// (at least a voxel along each axis: past about 1e11 studs a float cannot hold the cut's span around the middle, and
	// the cut came out empty)
	let dims = [((max.x - min.x) / VOXEL) as usize, ((max.y - min.y) / VOXEL) as usize, ((max.z - min.z) / VOXEL) as usize].map(|n| n.max(1));
	(min, dims)
}

/// A voxel's minimum corner (voxel x + nx (z + nz y)).
fn corner(voxel: usize, min: Vec3, [nx, _, nz]: [usize; 3]) -> Vec3A {
	let (x, rest) = (voxel % nx, voxel / nx);
	let (z, y) = (rest % nz, rest / nz);
	Vec3A::from(min) + Vec3A::new(x as f32, y as f32, z as f32) * VOXEL
}

/// The voxels a filler's world box reaches within the grid: the first and the last along X, Y and Z; none
/// where it lies outside.
fn reach(filler: &Filler, min: Vec3, [nx, ny, nz]: [usize; 3]) -> Option<([usize; 3], [usize; 3])> {
	let first = ((Vec3::from(filler.center - filler.extent) - min) / VOXEL).floor().max(Vec3::ZERO);
	let last = ((Vec3::from(filler.center + filler.extent) - min) / VOXEL).floor().min(Vec3::new((nx - 1) as f32, (ny - 1) as f32, (nz - 1) as f32));
	if first.x > last.x || first.y > last.y || first.z > last.z {
		return None;
	}
	Some(([first.x as usize, first.y as usize, first.z as usize], [last.x as usize, last.y as usize, last.z as usize]))
}

/// Which fillers can cover a voxel, by blocks of BLOCK voxels a side: those whose world box reaches the
/// block, in their order (a voxel a filler covers is one its box reaches: [`voxels`]). An update asked every
/// filler for each voxel it combined again ([`voxel_transmission`]): on a place of 30,000 parts two reads
/// of each part's list a voxel, for the handful that reach it.
struct Blocks {
	dims: [usize; 3],
	/// Each block's first number in `numbers` (and the end after the last block's)
	starts: Vec<u32>,
	numbers: Vec<u32>,
}

const BLOCK: usize = 4;

impl Blocks {
	fn new<V: AsRef<[(u32, f32)]>>(fillers: &[Filler], filled: &[V], min: Vec3, dims: [usize; 3]) -> Self {
		let blocks = dims.map(|voxels| voxels.div_ceil(BLOCK));
		let reaches: Vec<Option<([usize; 3], [usize; 3])>> = fillers.iter().zip(filled).map(|(filler, filled)| if filled.as_ref().is_empty() { None } else { reach(filler, min, dims) }).collect();
		let each = |first: [usize; 3], last: [usize; 3], visit: &mut dyn FnMut(usize)| {
			for y in first[1] / BLOCK..=last[1] / BLOCK {
				for z in first[2] / BLOCK..=last[2] / BLOCK {
					for x in first[0] / BLOCK..=last[0] / BLOCK {
						visit(x + blocks[0] * (z + blocks[2] * y));
					}
				}
			}
		};
		let mut starts = vec![0u32; blocks[0] * blocks[1] * blocks[2] + 1];
		for (first, last) in reaches.iter().flatten() {
			each(*first, *last, &mut |block| starts[block + 1] += 1);
		}
		for block in 1..starts.len() {
			starts[block] += starts[block - 1];
		}
		// (each block's numbers ascend: the fillers are placed in their order)
		let mut next = starts.clone();
		let mut numbers = vec![0u32; *starts.last().unwrap() as usize];
		for (number, reach) in reaches.iter().enumerate() {
			if let Some((first, last)) = reach {
				each(*first, *last, &mut |block| {
					numbers[next[block] as usize] = number as u32;
					next[block] += 1;
				});
			}
		}
		Self { dims, starts, numbers }
	}

	/// The fillers whose box reaches `voxel`'s block, ascending.
	fn near(&self, voxel: u32) -> &[u32] {
		let [nx, _, nz] = self.dims;
		let (x, rest) = (voxel as usize % nx, voxel as usize / nx);
		let (z, y) = (rest % nz, rest / nz);
		let blocks = self.dims.map(|voxels| voxels.div_ceil(BLOCK));
		let block = x / BLOCK + blocks[0] * (z / BLOCK + blocks[2] * (y / BLOCK));
		&self.numbers[self.starts[block] as usize..self.starts[block + 1] as usize]
	}
}

/// Cached per-cell coverage of one partial voxel of a leaning sheet so `combine` and the sun's delta combine
/// never recompute [`Slant::cells`] or [`Filler::sheet_share`].
#[derive(Clone, Copy)]
enum CachedCells {
	Uniform(f32),
	Cells([f32; CELLS * CELLS]),
}

/// What the single per-filler pass in [`full`] produces.
struct FillerBuild {
	sky: Vec<(u32, f32)>,
	/// Present only when `keep` is true, `sun_top` is active, and `filler.sheet.is_some()`.
	sun: Option<Vec<(u32, f32)>>,
	/// Cached cells for partial sky voxels (`share < 1.0 - 1e-6`) of leaning sheets, in lockstep with
	/// the partial entries of `sky`. Empty for non-leaning fillers.
	sky_cache: Vec<CachedCells>,
	/// Voxels where this sheet's sun cells or sun share differ from its sky cells/share:
	/// `(voxel, uniform sun sheet share, sun share)`, sorted ascending by `voxel`.
	sun_changed: Vec<(u32, f32, f32)>,
	/// Whether any voxel's sun share differs bit-for-bit from its sky share (matches `sun_own`'s `!same`).
	sun_share_changed: bool,
}

/// Converts a world-space `[min_x, max_x, min_z, max_z]` box into an inclusive voxel range clamped to
/// `first..=last`, returning `None` when disjoint. Falls back to `first..=last` at extreme coordinates
/// where `f32` subtraction loses sub-voxel precision.
#[inline]
fn layer_xz_range(bounds: [f32; 4], min: Vec3, first: [usize; 3], last: [usize; 3]) -> Option<(usize, usize, usize, usize)> {
	if min.abs().max_element() >= 1e5 || bounds.iter().any(|v| !v.is_finite() || v.abs() >= 1e5) {
		return Some((first[0], last[0], first[2], last[2]));
	}
	let x0f = ((bounds[0] - min.x) / VOXEL - 1e-3).floor();
	let x1f = ((bounds[1] - min.x) / VOXEL + 1e-3).floor();
	let z0f = ((bounds[2] - min.z) / VOXEL - 1e-3).floor();
	let z1f = ((bounds[3] - min.z) / VOXEL + 1e-3).floor();
	if x1f < first[0] as f32 || x0f > last[0] as f32 || z1f < first[2] as f32 || z0f > last[2] as f32 {
		return None;
	}
	let x0 = (x0f.max(first[0] as f32) as usize).max(first[0]);
	let x1 = (x1f.min(last[0] as f32) as usize).min(last[0]);
	let z0 = (z0f.max(first[2] as f32) as usize).max(first[2]);
	let z1 = (z1f.min(last[2] as f32) as usize).min(last[2]);
	(x0 <= x1 && z0 <= z1).then_some((x0, x1, z0, z1))
}

/// The exact mean of a uniform `[value; CELLS * CELLS]` cell array, matching
/// `[value; CELLS * CELLS].iter().sum::<f32>() / (CELLS * CELLS) as f32` bit-for-bit.
#[inline]
fn uniform_share(value: f32) -> f32 {
	[value; CELLS * CELLS].iter().sum::<f32>() / (CELLS * CELLS) as f32
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn record_sun(
	sun_vec: &mut Option<Vec<(u32, f32)>>,
	sun_changed: &mut Vec<(u32, f32, f32)>,
	sun_share_changed: &mut bool,
	voxel: u32,
	geom_share: f32,
	sky_share: f32,
	sky_sheet: f32,
	sun_sheet: f32,
	sky_uniform: bool,
) {
	let sun_share = if sun_sheet > sky_share { uniform_share(sun_sheet) } else { sky_share };
	if let Some(sun_vec) = sun_vec.as_mut() {
		sun_vec.push((voxel, sun_share));
	}
	let share_differs = sun_share.to_bits() != sky_share.to_bits();
	if share_differs {
		*sun_share_changed = true;
	}
	if (sun_sheet > geom_share && (!sky_uniform || sun_sheet.to_bits() != sky_sheet.to_bits())) || share_differs {
		sun_changed.push((voxel, sun_sheet, sun_share));
	}
}

/// Computes a filler's sky voxels (and, when `sun_top` is `Some` with `sun_top >= sky_top > 0`, its sun
/// deltas and cached cells for shared-voxel combining) in one pass.
fn build_filler(filler: &Filler, min: Vec3, dims: [usize; 3], sky_top: f32, sun_top: Option<f32>, keep_sun: bool) -> FillerBuild {
	let [nx, _, nz] = dims;
	let want_sun = sun_top.is_some() && filler.sheet.is_some();
	let is_slant = matches!(filler.fill, Fill::Box) && filler.slant.is_some();
	let mut sky = if is_slant { Vec::with_capacity(16) } else { Vec::new() };
	let mut sun = (want_sun && keep_sun).then(|| if is_slant { Vec::with_capacity(16) } else { Vec::new() });
	let mut sky_cache = if is_slant { Vec::with_capacity(16) } else { Vec::new() };
	let mut sun_changed = Vec::new();
	let mut sun_share_changed = false;
	let Some((first, last)) = reach(filler, min, dims) else {
		return FillerBuild { sky, sun, sky_cache, sun_changed, sun_share_changed };
	};
	match filler.fill {
		Fill::Box if filler.slant.is_some() => {
			let slant = filler.slant.unwrap();
			let sheet = filler.sheet.unwrap();
			for y in first[1]..=last[1] {
				let corner_y = min.y + y as f32 * VOXEL;
				let slant_layer = slant.layer(corner_y);
				let sheet_layer = sheet.layer(corner_y, sky_top, sun_top);
				if slant_layer.is_none() && sheet_layer.is_none() {
					continue;
				}
				// Tight XZ voxel bounds covering the union of the slant footprint and sheet middle line in this layer.
				let bounds = match (slant_layer, sheet_layer) {
					(Some(sl), Some(sh)) => [
						(sl.centre_x - sl.reach_x).min(sh.bounds[0]),
						(sl.centre_x + sl.reach_x).max(sh.bounds[1]),
						(sl.centre_z - sl.reach_z).min(sh.bounds[2]),
						(sl.centre_z + sl.reach_z).max(sh.bounds[3]),
					],
					(Some(sl), None) => [sl.centre_x - sl.reach_x, sl.centre_x + sl.reach_x, sl.centre_z - sl.reach_z, sl.centre_z + sl.reach_z],
					(None, Some(sh)) => sh.bounds,
					(None, None) => unreachable!(),
				};
				let Some((x0, x1, z0, z1)) = layer_xz_range(bounds, min, first, last) else {
					continue;
				};
				let sheet_cap = sheet_layer.map_or(0.0, |sh| if want_sun { sh.max_sky.max(sh.max_sun) } else { sh.max_sky });
				let y_off = nz * y;
				for z in z0..=z1 {
					let corner_z = min.z + z as f32 * VOXEL;
					let row_off = nx * (z + y_off);
					for x in x0..=x1 {
						let corner_x = min.x + x as f32 * VOXEL;
						let voxel = (x + row_off) as u32;
						let slant_hit = slant_layer.and_then(|sl| slant.cells_in_layer(sl, corner_x, corner_z));
						let geom_share = slant_hit.map_or(0.0, |(_, share)| share);
						let (sky_sheet, sun_sheet) = match sheet_layer {
							Some(sh) if !(sheet_cap.is_finite() && geom_share >= sheet_cap) => sh.shares(corner_x, corner_z),
							_ => (0.0, 0.0),
						};
						let sky_uniform = sky_sheet > geom_share;
						let sky_share = if sky_uniform { uniform_share(sky_sheet) } else { geom_share };
						if sky_share > 0.0 {
							sky.push((voxel, sky_share));
							if sky_share < 1.0 - 1e-6 {
								sky_cache.push(if sky_uniform { CachedCells::Uniform(sky_sheet) } else { CachedCells::Cells(slant_hit.unwrap().0) });
							}
							if want_sun {
								record_sun(&mut sun, &mut sun_changed, &mut sun_share_changed, voxel, geom_share, sky_share, sky_sheet, sun_sheet, sky_uniform);
							}
						}
					}
				}
			}
		}
		Fill::Box if filler.aligned => {
			let (lo, hi) = (filler.center - filler.extent, filler.center + filler.extent);
			let cell = VOXEL / CELLS as f32;
			let overlap = |lo: f32, hi: f32, start: f32| (hi.min(start + cell) - lo.max(start)).clamp(0.0, cell) / cell;
			for y in first[1]..=last[1] {
				let corner_y = min.y + y as f32 * VOXEL;
				let inside = hi.y.min(corner_y + VOXEL) - lo.y.max(corner_y);
				let sheet_layer = filler.sheet.and_then(|s| s.layer(corner_y, sky_top, sun_top));
				if inside <= 1e-3 && sheet_layer.is_none() {
					continue;
				}
				let sheet_cap = sheet_layer.map_or(0.0, |sh| if want_sun { sh.max_sky.max(sh.max_sun) } else { sh.max_sky });
				let deep = if inside > 1e-3 { filler.deep(inside) } else { 0.0 };
				let y_off = nz * y;
				for z in first[2]..=last[2] {
					let corner_z = min.z + z as f32 * VOXEL;
					let oz: [f32; CELLS] = if inside > 1e-3 { std::array::from_fn(|k| overlap(lo.z, hi.z, corner_z + k as f32 * cell)) } else { [0.0; CELLS] };
					let oz_any = oz[0] > 0.0 || oz[1] > 0.0 || oz[2] > 0.0 || oz[3] > 0.0;
					if !oz_any && sheet_layer.is_none() {
						continue;
					}
					let oz_full = deep == 1.0 && oz[0] == 1.0 && oz[1] == 1.0 && oz[2] == 1.0 && oz[3] == 1.0;
					let row_off = nx * (z + y_off);
					for x in first[0]..=last[0] {
						let corner_x = min.x + x as f32 * VOXEL;
						let voxel = (x + row_off) as u32;
						let geom_share = if oz_any {
							let ox: [f32; CELLS] = std::array::from_fn(|i| overlap(lo.x, hi.x, corner_x + i as f32 * cell));
							if oz_full && ox[0] == 1.0 && ox[1] == 1.0 && ox[2] == 1.0 && ox[3] == 1.0 {
								1.0
							} else {
								let mut sum = 0.0f32;
								for &zk in &oz {
									if zk == 0.0 {
										continue;
									}
									for &xi in &ox {
										sum += xi * zk * deep;
									}
								}
								sum / (CELLS * CELLS) as f32
							}
						} else {
							0.0
						};
						let (sky_sheet, sun_sheet) = match sheet_layer {
							Some(sh) if !(sheet_cap.is_finite() && geom_share >= sheet_cap) => sh.shares(corner_x, corner_z),
							_ => (0.0, 0.0),
						};
						let sky_uniform = sky_sheet > geom_share;
						let sky_share = if sky_uniform { uniform_share(sky_sheet) } else { geom_share };
						if sky_share > 0.0 {
							sky.push((voxel, sky_share));
							if want_sun {
								record_sun(&mut sun, &mut sun_changed, &mut sun_share_changed, voxel, geom_share, sky_share, sky_sheet, sun_sheet, sky_uniform);
							}
						}
					}
				}
			}
		}
		Fill::Box => {
			// Turned non-leaning block (may be a turned upright sheet): hoist `up` and OBB-vs-voxel-AABB reject/accept.
			let up = filler.inverse * Vec3A::Y;
			let abs_inv = filler.inverse.abs();
			let voxel_proj = (abs_inv.x_axis + abs_inv.y_axis + abs_inv.z_axis) * (VOXEL * 0.5);
			let center_max = filler.center.abs().max_element();
			let obb_ok = center_max < 1e5;
			for y in first[1]..=last[1] {
				let corner_y = min.y + y as f32 * VOXEL;
				let sheet_layer = filler.sheet.and_then(|s| s.layer(corner_y, sky_top, sun_top));
				let sheet_cap = sheet_layer.map_or(0.0, |sh| if want_sun { sh.max_sky.max(sh.max_sun) } else { sh.max_sky });
				let y_off = nz * y;
				for z in first[2]..=last[2] {
					let corner_z = min.z + z as f32 * VOXEL;
					let row_off = nx * (z + y_off);
					for x in first[0]..=last[0] {
						let corner_x = min.x + x as f32 * VOXEL;
						let voxel = (x + row_off) as u32;
						let at = Vec3A::new(corner_x, corner_y, corner_z);
						let (geom_share, box_cells) = if obb_ok && at.abs().max_element() < 1e5 {
							let abs_c = (filler.inverse * (at + Vec3A::splat(VOXEL * 0.5) - filler.center)).abs();
							let margin = (at.abs().max_element().max(center_max) * 1e-4).max(1e-2);
							if (abs_c - filler.half - voxel_proj).max_element() > margin {
								(0.0, None)
							} else if filler.depth == 0.0 && (abs_c + voxel_proj + Vec3A::splat(margin) - filler.half).max_element() < 0.0 {
								(1.0, None)
							} else {
								let c = filler.turned_box_cells(at, up);
								(c.iter().sum::<f32>() / (CELLS * CELLS) as f32, Some(c))
							}
						} else {
							let c = filler.turned_box_cells(at, up);
							(c.iter().sum::<f32>() / (CELLS * CELLS) as f32, Some(c))
						};
						let (sky_sheet, sun_sheet) = match sheet_layer {
							Some(sh) if !(sheet_cap.is_finite() && geom_share >= sheet_cap) => sh.shares(corner_x, corner_z),
							_ => (0.0, 0.0),
						};
						let sky_uniform = sky_sheet > geom_share;
						let sky_share = if sky_uniform { uniform_share(sky_sheet) } else { geom_share };
						if sky_share > 0.0 {
							sky.push((voxel, sky_share));
							if sky_share < 1.0 - 1e-6 {
								sky_cache.push(if sky_uniform { CachedCells::Uniform(sky_sheet) } else { CachedCells::Cells(box_cells.unwrap()) });
							}
							if want_sun {
								record_sun(&mut sun, &mut sun_changed, &mut sun_share_changed, voxel, geom_share, sky_share, sky_sheet, sun_sheet, sky_uniform);
							}
						}
					}
				}
			}
		}
		Fill::Disc | Fill::Volume(_, _) => {
			for y in first[1]..=last[1] {
				let y_off = nz * y;
				for z in first[2]..=last[2] {
					let row_off = nx * (z + y_off);
					for x in first[0]..=last[0] {
						let voxel = x + row_off;
						let share = filler.cells(corner(voxel, min, dims), sky_top).iter().sum::<f32>() / (CELLS * CELLS) as f32;
						if share > 0.0 {
							sky.push((voxel as u32, share));
						}
					}
				}
			}
		}
	}
	FillerBuild { sky, sun, sky_cache, sun_changed, sun_share_changed }
}

/// The voxels a filler covers (index x + nx (z + nz y), ascending) and the share of each, an upright sheet `top` of
/// its share in the voxel its top edge stands in ([`Filler::sheet_share`]).
fn voxels(filler: &Filler, min: Vec3, dims: [usize; 3], top: f32) -> Vec<(u32, f32)> {
	build_filler(filler, min, dims, top, None, false).sky
}

/// Several parts covering a voxel in part, combined per cell: its transmission's factor.
fn partial_cover(voxel: usize, group: impl Iterator<Item = usize>, fillers: &[Filler], min: Vec3, dims: [usize; 3], top: f32) -> f32 {
	let mut cells = [1.0f32; CELLS * CELLS];
	for number in group {
		let filler = &fillers[number];
		for (cell, share) in cells.iter_mut().zip(filler.cells(corner(voxel, min, dims), top)) {
			*cell *= 1.0 - (share * filler.opacity).min(1.0);
		}
	}
	cells.iter().sum::<f32>() / (CELLS * CELLS) as f32
}

/// Combines a shared partial voxel's fillers using cached cell arrays where available (avoiding
/// recomputing [`Slant::cells`] or [`Filler::sheet_share`]).
#[inline]
fn apply_cached(cells: &mut [f32; CELLS * CELLS], opacity: f32, cached: CachedCells) {
	match cached {
		CachedCells::Uniform(share) => {
			let factor = 1.0 - (share * opacity).min(1.0);
			for cell in cells.iter_mut() {
				*cell *= factor;
			}
		}
		CachedCells::Cells(shares) => {
			for (cell, share) in cells.iter_mut().zip(shares) {
				*cell *= 1.0 - (share * opacity).min(1.0);
			}
		}
	}
}

fn partial_cover_cached(voxel: usize, group: &[(u32, u32, f32, u32)], fillers: &[Filler], builds: &[FillerBuild], min: Vec3, dims: [usize; 3], top: f32) -> f32 {
	let mut cells = [1.0f32; CELLS * CELLS];
	let mut at = None;
	for &(_, number, _, cache_idx) in group {
		let filler = &fillers[number as usize];
		if cache_idx != u32::MAX {
			apply_cached(&mut cells, filler.opacity, builds[number as usize].sky_cache[cache_idx as usize]);
		} else {
			let c = *at.get_or_insert_with(|| corner(voxel, min, dims));
			for (cell, share) in cells.iter_mut().zip(filler.cells(c, top)) {
				*cell *= 1.0 - (share * filler.opacity).min(1.0);
			}
		}
	}
	cells.iter().sum::<f32>() / (CELLS * CELLS) as f32
}

fn partial_cover_sun(voxel: usize, group: &[(u32, u32, f32, u32)], fillers: &[Filler], builds: &[FillerBuild], min: Vec3, dims: [usize; 3], sun_top: f32) -> f32 {
	let mut cells = [1.0f32; CELLS * CELLS];
	let mut at = None;
	let v = voxel as u32;
	for &(_, number, share, cache_idx) in group {
		if share >= 1.0 - 1e-6 {
			continue;
		}
		let filler = &fillers[number as usize];
		let build = &builds[number as usize];
		if let Ok(pos) = build.sun_changed.binary_search_by_key(&v, |&(vox, _, _)| vox) {
			apply_cached(&mut cells, filler.opacity, CachedCells::Uniform(build.sun_changed[pos].1));
		} else if cache_idx != u32::MAX {
			apply_cached(&mut cells, filler.opacity, build.sky_cache[cache_idx as usize]);
		} else {
			let c = *at.get_or_insert_with(|| corner(voxel, min, dims));
			for (cell, share) in cells.iter_mut().zip(filler.cells(c, sun_top)) {
				*cell *= 1.0 - (share * filler.opacity).min(1.0);
			}
		}
	}
	cells.iter().sum::<f32>() / (CELLS * CELLS) as f32
}

/// A kept grid's propagated values and what made them, for a grid of its size built anew ([`full`]).
struct Propagated {
	values: Vec<u8>,
	sun: Option<Vec<u8>>,
	detail: Detail,
	/// Its chunk floors and sides ([`chunk_floors`]): its light holds only for a grid with the same
	floors: ChunkFloors,
}

fn full(fillers: &[Filler], (keys, ranges): (Vec<u8>, Vec<std::ops::Range<usize>>), (min, dims): (Vec3, [usize; 3]), keep: bool, sun: Option<Vec3>, earlier: Option<Propagated>) -> GridState {
	let [nx, ny, nz] = dims;
	let top = tune().sheet;
	let sun_top = tune().sun_sheet;
	let differs = sun_differs(fillers);
	// Fast single-pass sun-sheet derivation holds whenever `0 < top <= sun_top` (the normal 0.70 / 1.0).
	let combined_sun = sun.is_some() && differs && top > 0.0 && sun_top >= top;
	let builds: Vec<FillerBuild> = if fillers.len() >= 128 {
		fillers.par_iter().with_min_len(64).map(|filler| build_filler(filler, min, dims, top, combined_sun.then_some(sun_top), keep)).collect()
	} else {
		fillers.iter().map(|filler| build_filler(filler, min, dims, top, combined_sun.then_some(sun_top), keep)).collect()
	};
	let (transmission, sun_transmission) = combine_full(fillers, &builds, (min, dims), top, combined_sun.then_some(sun_top));
	// the visibility and the sun's light are the propagation of the transmissions alone: a grid of this size whose
	// transmissions are these, bit for bit, propagated them already (a clip's grid moving with its fillers over open voxels)
	let sun_from = sun.map(|sun| (sun, differs));
	if keep
		&& let Some(Propagated { values, sun: kept_sun, detail, floors }) = earlier
		&& floors == chunk_floors(min, dims)
		&& !differs
		&& detail.sun_from == sun_from
		&& (sun.is_none() || (kept_sun.is_some() && detail.sun.as_ref().is_some_and(|kept| kept.own.is_none())))
		&& same_bits(&detail.transmission, &transmission)
	{
		let filled: Vec<Vec<(u32, f32)>> = builds.into_iter().map(|b| b.sky).collect();
		let detail = Detail { keys, ranges, filled, transmission, entering: detail.entering, sun_from, sun: detail.sun };
		return GridState { origin: min, dims, values, sun: kept_sun, change: Change::NONE, fillers: fillers.len(), detail: Some(detail) };
	}
	let mut entering = keep.then(|| vec![0.0f32; nx * ny * nz]);
	let values = propagate(&transmission, dims, &chunk_floors(min, dims), entering.as_deref_mut());
	let (sun_values, sun_detail, filled) = match sun {
		Some(sun) if combined_sun => {
			let through = sun_transmission.as_deref().unwrap_or(transmission.as_slice());
			let mut light = keep.then(|| vec![0.0f32; through.len()]);
			let values = propagate_sun(through, dims, sun, light.as_deref_mut());
			let (filled, own) = if keep {
				let mut filled = Vec::with_capacity(builds.len());
				let mut sheets = Vec::with_capacity(builds.len());
				for b in builds {
					filled.push(b.sky);
					sheets.push(b.sun);
				}
				let own_tx = sun_transmission.unwrap_or_else(|| transmission.clone());
				(Some(filled), Some(SunOwn { transmission: own_tx, sheets }))
			} else {
				(None, None)
			};
			(Some(values), light.map(|light| SunDetail { light, own }), filled)
		}
		Some(sun) => {
			let filled: Vec<Vec<(u32, f32)>> = builds.into_iter().map(|b| b.sky).collect();
			let (values, detail) = sun_anew(fillers, &filled, &transmission, (min, dims), sun, keep);
			(Some(values), detail, keep.then_some(filled))
		}
		None => {
			let filled = keep.then(|| builds.into_iter().map(|b| b.sky).collect());
			(None, None, filled)
		}
	};
	let detail = filled.zip(entering).map(|(filled, entering)| Detail { keys, ranges, filled, transmission, entering, sun_from, sun: sun_detail });
	GridState { origin: min, dims, values, sun: sun_values, change: Change::Anew, fillers: fillers.len(), detail }
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn apply_partial_entry(cells: &mut [f32; CELLS * CELLS], voxel: usize, number: usize, cache_idx: u32, fillers: &[Filler], builds: &[FillerBuild], min: Vec3, dims: [usize; 3], top: f32) {
	let filler = &fillers[number];
	if cache_idx != u32::MAX {
		apply_cached(cells, filler.opacity, builds[number].sky_cache[cache_idx as usize]);
	} else {
		for (cell, share) in cells.iter_mut().zip(filler.cells(corner(voxel, min, dims), top)) {
			*cell *= 1.0 - (share * filler.opacity).min(1.0);
		}
	}
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn apply_partial_sun_entry(cells: &mut [f32; CELLS * CELLS], voxel: usize, number: usize, cache_idx: u32, fillers: &[Filler], builds: &[FillerBuild], min: Vec3, dims: [usize; 3], sun_top: f32) {
	let filler = &fillers[number];
	let build = &builds[number];
	if let Ok(pos) = build.sun_changed.binary_search_by_key(&(voxel as u32), |&(vox, _, _)| vox) {
		apply_cached(cells, filler.opacity, CachedCells::Uniform(build.sun_changed[pos].1));
	} else if cache_idx != u32::MAX {
		apply_cached(cells, filler.opacity, build.sky_cache[cache_idx as usize]);
	} else {
		for (cell, share) in cells.iter_mut().zip(filler.cells(corner(voxel, min, dims), sun_top)) {
			*cell *= 1.0 - (share * filler.opacity).min(1.0);
		}
	}
}

/// Grids up to this many voxels combine partial voxels directly in O(N) without sorting.
const DIRECT_COMBINE_MAX: usize = 524_288;

/// Combines all fillers into sky transmissions, and when `sun_top` is `Some` and at least one sheet's
/// sun share differs from its sky share, derives sun transmissions by recomputing only those dirty voxels.
fn combine_full(fillers: &[Filler], builds: &[FillerBuild], (min, dims): (Vec3, [usize; 3]), sky_top: f32, sun_top: Option<f32>) -> (Vec<f32>, Option<Vec<f32>>) {
	let [nx, ny, nz] = dims;
	let count = nx * ny * nz;
	let any_sun_change = sun_top.is_some() && builds.iter().any(|b| b.sun_share_changed);
	let mut sun_dirty = if any_sun_change {
		let mut bits = vec![0u64; count.div_ceil(64)];
		for b in builds {
			for &(voxel, _, _) in &b.sun_changed {
				bits[voxel as usize >> 6] |= 1u64 << (voxel & 63);
			}
		}
		bits
	} else {
		Vec::new()
	};
	let mut transmission = vec![1.0f32; count];
	if count <= DIRECT_COMBINE_MAX {
		// Direct O(N) accumulation in ascending filler order (bit-identical to sorting by `(voxel, number)`).
		const MULTI_BIT: u32 = 0x8000_0000;
		let mut slot = vec![u32::MAX; count];
		let mut singles: Vec<(u32, u32, f32, u32)> = Vec::new();
		let mut multis: Vec<(u32, [f32; CELLS * CELLS])> = Vec::new();
		let mut sun_dirty_entries: Vec<(u32, u32, f32, u32)> = Vec::new();
		for (number, build) in builds.iter().enumerate() {
			let opacity = fillers[number].opacity;
			let has_cache = !build.sky_cache.is_empty();
			let mut cache_cursor = 0u32;
			let mut sun_cursor = 0usize;
			let sun_changed = build.sun_changed.as_slice();
			for &(voxel, share) in &build.sky {
				let is_full = share >= 1.0 - 1e-6;
				let cache_idx = if !is_full && has_cache {
					let c = cache_cursor;
					cache_cursor += 1;
					c
				} else {
					u32::MAX
				};
				let v = voxel as usize;
				if is_full {
					transmission[v] *= 1.0 - opacity;
				} else {
					let s = slot[v];
					if s == u32::MAX {
						slot[v] = singles.len() as u32;
						singles.push((voxel, number as u32, share, cache_idx));
					} else if s < MULTI_BIT {
						let (_, n0, _, c0) = singles[s as usize];
						singles[s as usize].0 = u32::MAX;
						let mut cells = [1.0f32; CELLS * CELLS];
						apply_partial_entry(&mut cells, v, n0 as usize, c0, fillers, builds, min, dims, sky_top);
						apply_partial_entry(&mut cells, v, number, cache_idx, fillers, builds, min, dims, sky_top);
						slot[v] = MULTI_BIT | (multis.len() as u32);
						multis.push((voxel, cells));
					} else {
						apply_partial_entry(&mut multis[(s & !MULTI_BIT) as usize].1, v, number, cache_idx, fillers, builds, min, dims, sky_top);
					}
				}
				if any_sun_change && (sun_dirty[v >> 6] & (1u64 << (voxel & 63))) != 0 {
					while sun_cursor < sun_changed.len() && sun_changed[sun_cursor].0 < voxel {
						sun_cursor += 1;
					}
					let sun_share = if sun_cursor < sun_changed.len() && sun_changed[sun_cursor].0 == voxel { sun_changed[sun_cursor].2 } else { share };
					sun_dirty_entries.push((voxel, number as u32, sun_share, cache_idx));
				}
			}
		}
		drop(std::mem::take(&mut sun_dirty));
		for &(voxel, number, share, _) in &singles {
			if voxel != u32::MAX {
				transmission[voxel as usize] *= 1.0 - (share * fillers[number as usize].opacity).min(1.0);
			}
		}
		for &(voxel, ref cells) in &multis {
			transmission[voxel as usize] *= cells.iter().sum::<f32>() / (CELLS * CELLS) as f32;
		}
		let sun_tx = if let Some(sun_top) = sun_top.filter(|_| any_sun_change) {
			let mut sun_tx = transmission.clone();
			for &(voxel, _, _, _) in &sun_dirty_entries {
				let v = voxel as usize;
				sun_tx[v] = 1.0;
				slot[v] = u32::MAX;
			}
			singles.clear();
			multis.clear();
			for &(voxel, number, sun_share, cache_idx) in &sun_dirty_entries {
				let v = voxel as usize;
				if sun_share >= 1.0 - 1e-6 {
					sun_tx[v] *= 1.0 - fillers[number as usize].opacity;
				} else {
					let s = slot[v];
					if s == u32::MAX {
						slot[v] = singles.len() as u32;
						singles.push((voxel, number, sun_share, cache_idx));
					} else if s < MULTI_BIT {
						let (_, n0, _, c0) = singles[s as usize];
						singles[s as usize].0 = u32::MAX;
						let mut cells = [1.0f32; CELLS * CELLS];
						apply_partial_sun_entry(&mut cells, v, n0 as usize, c0, fillers, builds, min, dims, sun_top);
						apply_partial_sun_entry(&mut cells, v, number as usize, cache_idx, fillers, builds, min, dims, sun_top);
						slot[v] = MULTI_BIT | (multis.len() as u32);
						multis.push((voxel, cells));
					} else {
						apply_partial_sun_entry(&mut multis[(s & !MULTI_BIT) as usize].1, v, number as usize, cache_idx, fillers, builds, min, dims, sun_top);
					}
				}
			}
			for &(voxel, number, share, _) in &singles {
				if voxel != u32::MAX {
					sun_tx[voxel as usize] *= 1.0 - (share * fillers[number as usize].opacity).min(1.0);
				}
			}
			for &(voxel, ref cells) in &multis {
				sun_tx[voxel as usize] *= cells.iter().sum::<f32>() / (CELLS * CELLS) as f32;
			}
			Some(sun_tx)
		} else {
			None
		};
		return (transmission, sun_tx);
	}
	let mut partial: Vec<(u32, u32, f32, u32)> = Vec::new();
	let mut sun_dirty_entries: Vec<(u32, u32, f32, u32)> = Vec::new();
	for (number, build) in builds.iter().enumerate() {
		let opacity = fillers[number].opacity;
		let has_cache = !build.sky_cache.is_empty();
		let mut cache_cursor = 0u32;
		let mut sun_cursor = 0usize;
		let sun_changed = build.sun_changed.as_slice();
		for &(voxel, share) in &build.sky {
			let is_full = share >= 1.0 - 1e-6;
			let cache_idx = if !is_full && has_cache {
				let c = cache_cursor;
				cache_cursor += 1;
				c
			} else {
				u32::MAX
			};
			if is_full {
				transmission[voxel as usize] *= 1.0 - opacity;
			} else {
				partial.push((voxel, number as u32, share, cache_idx));
			}
			if any_sun_change && (sun_dirty[voxel as usize >> 6] & (1u64 << (voxel & 63))) != 0 {
				while sun_cursor < sun_changed.len() && sun_changed[sun_cursor].0 < voxel {
					sun_cursor += 1;
				}
				let sun_share = if sun_cursor < sun_changed.len() && sun_changed[sun_cursor].0 == voxel { sun_changed[sun_cursor].2 } else { share };
				sun_dirty_entries.push((voxel, number as u32, sun_share, cache_idx));
			}
		}
	}
	drop(std::mem::take(&mut sun_dirty));
	if partial.len() >= 4096 {
		partial.par_sort_unstable_by_key(|&(voxel, number, _, _)| (voxel, number));
	} else {
		partial.sort_unstable_by_key(|&(voxel, number, _, _)| (voxel, number));
	}
	// Collect multi-filler partial groups so large batches can run in parallel across cores.
	let mut multi: Vec<(usize, usize)> = Vec::new();
	let mut start = 0usize;
	while start < partial.len() {
		let voxel = partial[start].0;
		let mut end = start + 1;
		while end < partial.len() && partial[end].0 == voxel {
			end += 1;
		}
		if end - start == 1 {
			let (_, number, share, _) = partial[start];
			transmission[voxel as usize] *= 1.0 - (share * fillers[number as usize].opacity).min(1.0);
		} else {
			multi.push((start, end));
		}
		start = end;
	}
	if multi.len() >= 512 {
		let factors: Vec<(usize, f32)> = multi
			.par_iter()
			.with_min_len(128)
			.map(|&(s, e)| {
				let group = &partial[s..e];
				let voxel = group[0].0 as usize;
				(voxel, partial_cover_cached(voxel, group, fillers, builds, min, dims, sky_top))
			})
			.collect();
		for (voxel, factor) in factors {
			transmission[voxel] *= factor;
		}
	} else {
		for (s, e) in multi {
			let group = &partial[s..e];
			let voxel = group[0].0 as usize;
			transmission[voxel] *= partial_cover_cached(voxel, group, fillers, builds, min, dims, sky_top);
		}
	}
	let sun_tx = if let Some(sun_top) = sun_top.filter(|_| any_sun_change) {
		let mut sun_tx = transmission.clone();
		if sun_dirty_entries.len() >= 4096 {
			sun_dirty_entries.par_sort_unstable_by_key(|&(voxel, number, _, _)| (voxel, number));
		} else {
			sun_dirty_entries.sort_unstable_by_key(|&(voxel, number, _, _)| (voxel, number));
		}
		let mut dirty_groups: Vec<(usize, usize)> = Vec::new();
		let mut pos = 0usize;
		while pos < sun_dirty_entries.len() {
			let voxel = sun_dirty_entries[pos].0;
			let mut end = pos + 1;
			while end < sun_dirty_entries.len() && sun_dirty_entries[end].0 == voxel {
				end += 1;
			}
			dirty_groups.push((pos, end));
			pos = end;
		}
		let eval_dirty = |group: &[(u32, u32, f32, u32)]| -> (usize, f32) {
			let voxel = group[0].0 as usize;
			let mut t = 1.0f32;
			let mut partial_count = 0usize;
			let mut last_partial = (0usize, 0.0f32);
			for &(_, number, share, _) in group {
				if share >= 1.0 - 1e-6 {
					t *= 1.0 - fillers[number as usize].opacity;
				} else {
					partial_count += 1;
					last_partial = (number as usize, share);
				}
			}
			if partial_count == 1 {
				t *= 1.0 - (last_partial.1 * fillers[last_partial.0].opacity).min(1.0);
			} else if partial_count > 1 {
				t *= partial_cover_sun(voxel, group, fillers, builds, min, dims, sun_top);
			}
			(voxel, t)
		};
		if dirty_groups.len() >= 512 {
			let updated: Vec<(usize, f32)> = dirty_groups.par_iter().with_min_len(128).map(|&(s, e)| eval_dirty(&sun_dirty_entries[s..e])).collect();
			for (voxel, t) in updated {
				sun_tx[voxel] = t;
			}
		} else {
			for (s, e) in dirty_groups {
				let (voxel, t) = eval_dirty(&sun_dirty_entries[s..e]);
				sun_tx[voxel] = t;
			}
		}
		Some(sun_tx)
	} else {
		None
	};
	(transmission, sun_tx)
}

/// The sun's light through the grid built anew ([`propagate_sun`]) and, with `keep`, what propagates it again
/// only where it changes ([`SunDetail`]).
fn sun_anew(fillers: &[Filler], filled: &[Vec<(u32, f32)>], transmission: &[f32], (min, dims): (Vec3, [usize; 3]), sun: Vec3, keep: bool) -> (Vec<u8>, Option<SunDetail>) {
	let own = sun_differs(fillers).then(|| sun_own(fillers, filled, transmission, (min, dims)));
	let through = own.as_ref().map_or(transmission, |own| own.transmission.as_slice());
	let mut light = keep.then(|| vec![0.0f32; through.len()]);
	let values = propagate_sun(through, dims, sun, light.as_deref_mut());
	(values, light.map(|light| SunDetail { light, own }))
}

/// Every voxel's transmission (1 open; index x + nx (z + nz y), layer-major for the propagation) from the voxels each
/// filler covers: a filler covering a voxel's whole cross-section multiplies its transmission alone; the voxels fillers
/// cover in part are combined per cell once every filler is known ([`partial_cover`]).
fn combine<V: AsRef<[(u32, f32)]>>(fillers: &[Filler], filled: &[V], (min, dims): (Vec3, [usize; 3]), top: f32) -> Vec<f32> {
	let [nx, ny, nz] = dims;
	let mut transmission = vec![1.0f32; nx * ny * nz];
	let mut partial: Vec<(u32, u32, f32)> = Vec::new();
	for (number, voxels) in filled.iter().enumerate() {
		let opacity = fillers[number].opacity;
		for &(voxel, share) in voxels.as_ref() {
			if share >= 1.0 - 1e-6 {
				transmission[voxel as usize] *= 1.0 - opacity;
			} else {
				partial.push((voxel, number as u32, share));
			}
		}
	}
	partial.par_sort_unstable_by_key(|&(voxel, number, _)| (voxel, number));
	for group in partial.chunk_by(|a, b| a.0 == b.0) {
		let voxel = group[0].0 as usize;
		if let [(_, number, share)] = group {
			transmission[voxel] *= 1.0 - (share * fillers[*number as usize].opacity).min(1.0);
			continue;
		}
		transmission[voxel] *= partial_cover(voxel, group.iter().map(|&(_, number, _)| number as usize), fillers, min, dims, top);
	}
	transmission
}

/// Whether the transmissions the sun's light passes through differ from the sky's: an upright sheet fills the voxel its
/// top edge stands in by the whole share it covers for the sun ([`SUN_SHEET`]).
fn sun_differs(fillers: &[Filler]) -> bool {
	tune().sun_sheet != tune().sheet && fillers.iter().any(|filler| filler.sheet.is_some())
}

/// The transmissions the sun's light passes through where they differ from the sky's ([`sun_differs`]): the sheets'
/// voxels taken again for the sun ([`sun_voxels`]), the other fillers' as the sky's (`filled`); the sky's transmissions
/// (`sky`) themselves where no sheet's share changes.
fn sun_own(fillers: &[Filler], filled: &[Vec<(u32, f32)>], sky: &[f32], (min, dims): (Vec3, [usize; 3])) -> SunOwn {
	let top = tune().sun_sheet;
	let sheets: Vec<Option<Vec<(u32, f32)>>> = fillers.par_iter().zip(filled).map(|(filler, sky)| filler.sheet.is_some().then(|| sun_voxels(filler, sky, min, dims))).collect();
	// (the same shares make the same cells for each voxel, so the same transmissions)
	let same = sheets.iter().zip(filled).all(|(sheet, sky)| sheet.as_ref().is_none_or(|sheet| sheet.len() == sky.len() && sheet.iter().zip(sky).all(|(a, b)| a.0 == b.0 && a.1.to_bits() == b.1.to_bits())));
	let transmission = if same { sky.to_vec() } else { combine(fillers, &sun_lists(&sheets, filled), (min, dims), top) };
	SunOwn { transmission, sheets }
}

/// A sheet's voxels for the sun from its voxels for the sky (`sky`, [`voxels`] with the sky's top share): the sun's share of
/// the voxel the top stands in is never below the sky's, so a voxel takes the side's share for the sun where that passes
/// the sky's (spread over the cells as [`Filler::cells`] spreads it) and keeps the sky's elsewhere, its cells not taken
/// again; as [`voxels`] with the sun's top share.
fn sun_voxels(filler: &Filler, sky: &[(u32, f32)], min: Vec3, dims: [usize; 3]) -> Vec<(u32, f32)> {
	let top = tune().sun_sheet;
	let sky_top = tune().sheet;
	if top < sky_top {
		return voxels(filler, min, dims, top);
	}
	let rise_same = sky_top > 0.0 && top > 0.0;
	let sheet_top = filler.sheet.map_or(f32::NEG_INFINITY, |s| s.top);
	sky.iter()
		.map(|&(voxel, share)| {
			let c = corner(voxel as usize, min, dims);
			// Below the top-rise band, fill == 1.0 for both sky and sun so the side share is identical.
			if rise_same && sheet_top - (c.y + VOXEL) >= SHEET_RISE {
				return (voxel, share);
			}
			let side = filler.sheet_share(c, top);
			(voxel, if side > share { uniform_share(side) } else { share })
		})
		.collect()
}

/// Each filler's voxels for the sun: a sheet's own, the others' the sky's.
fn sun_lists<'a>(sheets: &'a [Option<Vec<(u32, f32)>>], filled: &'a [Vec<(u32, f32)>]) -> Vec<&'a [(u32, f32)]> {
	sheets.iter().zip(filled).map(|(sheet, filled)| sheet.as_deref().unwrap_or(filled)).collect()
}

/// The transmission [`full`] gives one voxel: the parts covering all of it in their order, then
/// those covering some of it together. `near` names the fillers that can cover it, ascending ([`Blocks::near`]).
fn voxel_transmission<V: AsRef<[(u32, f32)]>>(voxel: u32, near: &[u32], fillers: &[Filler], filled: &[V], min: Vec3, dims: [usize; 3], top: f32) -> f32 {
	let mut transmission = 1.0f32;
	let mut partial: Vec<(usize, f32)> = Vec::new();
	for number in near.iter().map(|number| *number as usize) {
		let voxels = filled[number].as_ref();
		let (Some(first), Some(last)) = (voxels.first(), voxels.last()) else {
			continue;
		};
		if voxel < first.0 || voxel > last.0 {
			continue;
		}
		if let Ok(at) = voxels.binary_search_by_key(&voxel, |&(voxel, _)| voxel) {
			let share = voxels[at].1;
			if share >= 1.0 - 1e-6 {
				transmission *= 1.0 - fillers[number].opacity;
			} else {
				partial.push((number, share));
			}
		}
	}
	match partial.as_slice() {
		[] => {}
		[(number, share)] => transmission *= 1.0 - (share * fillers[*number].opacity).min(1.0),
		group => transmission *= partial_cover(voxel as usize, group.iter().map(|&(number, _)| number), fillers, min, dims, top),
	}
	transmission
}

/// Whether two grids' transmissions are the same, bit for bit.
fn same_bits(a: &[f32], b: &[f32]) -> bool {
	a.len() == b.len() && a.par_chunks(1 << 16).zip(b.par_chunks(1 << 16)).all(|(a, b)| bytemuck::cast_slice::<f32, u32>(a) == bytemuck::cast_slice::<f32, u32>(b))
}

/// A rectangle of voxel columns, x0..x1 by z0..z1.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Columns {
	x0: usize,
	x1: usize,
	z0: usize,
	z1: usize,
}

impl Columns {
	fn add(columns: &mut Option<Columns>, x: usize, z: usize) {
		*columns = Some(match *columns {
			Some(c) => Columns { x0: c.x0.min(x), x1: c.x1.max(x + 1), z0: c.z0.min(z), z1: c.z1.max(z + 1) },
			None => Columns { x0: x, x1: x + 1, z0: z, z1: z + 1 },
		});
	}

	fn union(a: Option<Columns>, b: Option<Columns>) -> Option<Columns> {
		match (a, b) {
			(Some(a), Some(b)) => Some(Columns { x0: a.x0.min(b.x0), x1: a.x1.max(b.x1), z0: a.z0.min(b.z0), z1: a.z1.max(b.z1) }),
			(a, None) => a,
			(None, b) => b,
		}
	}

	/// One column wider on every side, within the grid.
	fn grown(self, nx: usize, nz: usize) -> Columns {
		Columns { x0: self.x0.saturating_sub(1), x1: (self.x1 + 1).min(nx), z0: self.z0.saturating_sub(1), z1: (self.z1 + 1).min(nz) }
	}
}

fn sparse_sky_enabled() -> bool {
	static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
	*ENABLED.get_or_init(|| std::env::var("R_OBJECT_SPARSE_SKY").as_deref() != Ok("0"))
}

/// One bit per column, one row per Z. A bit covers the column and its two X neighbours
/// in the layer below. The three neighbouring rows are combined when reading the bits.
struct SkyRows {
	words: Vec<u64>,
	stride: usize,
}

impl SkyRows {
	fn new(nx: usize, nz: usize) -> Self {
		let stride = nx.div_ceil(64);
		Self { words: vec![0; stride * (nz + 2)], stride }
	}

	fn mark(&mut self, x: usize, z: usize) {
		let word = (z + 1) * self.stride + x / 64;
		let bit = 1u64 << (x % 64);
		self.words[word] |= bit | (bit << 1) | (bit >> 1);
		if bit == 1 && x != 0 {
			self.words[word - 1] |= 1 << 63;
		}
		if bit == 1 << 63 && x / 64 + 1 < self.stride {
			self.words[word + 1] |= 1;
		}
	}

	fn below(&self, z: usize, word: usize) -> u64 {
		let i = z * self.stride + word;
		self.words[i] | self.words[i + self.stride] | self.words[i + 2 * self.stride]
	}
}

/// The sorted voxels in `through` changed transmission. Follow the light down only as far
/// as its floating point value changes. Equal rounded bytes alone cannot stop propagation.
fn update_sky(through: &[u32], entering: &mut [f32], transmission: &[f32], values: &mut [u8], dims: [usize; 3], floors: &ChunkFloors, change: &mut impl RecordChange) -> usize {
	if through.is_empty() {
		return 0;
	}
	let [nx, ny, nz] = dims;
	let plane = nx * nz;
	let mut above_rows = SkyRows::new(nx, nz);
	let mut next = SkyRows::new(nx, nz);
	let mut pending = through.iter().rev().map(|&v| v as usize).peekable();
	let mut visited = 0;
	let mut spread = false;
	for y in (0..ny.saturating_sub(1)).rev() {
		let base = (y + 1) * plane;
		while let Some(index) = pending.next_if(|&v| v >= base) {
			above_rows.mark(index % nx, (index - base) / nx);
			spread = true;
		}
		if !spread {
			if pending.peek().is_none() {
				break;
			}
			continue;
		}
		let (lower, upper) = entering.split_at_mut(base);
		let here = &mut lower[base - plane..];
		let above = &upper[..plane];
		let layer = &transmission[base..base + plane];
		let on_floor = floors.layers[y + 1];
		spread = false;
		next.words.fill(0);
		for z in 0..nz {
			for word in 0..above_rows.stride {
				let mut bits = above_rows.below(z, word);
				while bits != 0 {
					let x = 64 * word + bits.trailing_zeros() as usize;
					bits &= bits - 1;
					if x >= nx {
						break;
					}
					visited += 1;
					let light = if on_floor { floor_entering_at(above, layer, x, z, nx, nz, floors) } else { entering_at(above, layer, x, z, nx, nz) };
					let old = &mut here[x + nx * z];
					if old.to_bits() == light.to_bits() {
						continue;
					}
					*old = light;
					next.mark(x, z);
					spread = true;
					let value = visibility(light);
					let at = &mut values[x + nx * (y + ny * z)];
					if *at != value {
						*at = value;
						change.add(x, y, z);
					}
				}
			}
		}
		std::mem::swap(&mut above_rows, &mut next);
	}
	visited
}

fn update_sky_rectangle(through: &[u32], entering: &mut [f32], transmission: &[f32], values: &mut [u8], dims: [usize; 3], floors: &ChunkFloors, change: &mut impl RecordChange) {
	let [nx, ny, nz] = dims;
	let mut columns = vec![None; ny];
	for &voxel in through {
		let (x, rest) = (voxel as usize % nx, voxel as usize / nx);
		Columns::add(&mut columns[rest / nz], x, rest % nz);
	}
	// a layer's light reads the layer above's: from the highest changed layer down
	let mut reached: Option<Columns> = None;
	for y in (0..ny.saturating_sub(1)).rev() {
		reached = Columns::union(reached, columns[y + 1]).map(|columns| columns.grown(nx, nz));
		let Some(region) = reached else {
			continue;
		};
		let (lower, upper) = entering.split_at_mut(nx * nz * (y + 1));
		let here = &mut lower[nx * nz * y..];
		let above = &upper[..nx * nz];
		let layer = &transmission[nx * nz * (y + 1)..nx * nz * (y + 2)];
		let on_floor = floors.layers[y + 1];
		for z in region.z0..region.z1 {
			for x in region.x0..region.x1 {
				let light = if on_floor { floor_entering_at(above, layer, x, z, nx, nz, floors) } else { entering_at(above, layer, x, z, nx, nz) };
				here[x + nx * z] = light;
				let value = visibility(light);
				let at = &mut values[x + nx * (y + ny * z)];
				if *at != value {
					*at = value;
					change.add(x, y, z);
				}
			}
		}
	}
}

// Tiny edits cost more to dispatch to worker threads than to combine in place.
const SERIAL_EDITS: usize = 8;
const SERIAL_FILLERS: usize = 128;

/// [`full`]'s grid from a kept one with the same bounds: the voxels
/// the changed fillers covered or cover now get their transmission again ([`voxel_transmission`]),
/// and where one changed, the light below it is propagated again over the columns it can reach (a
/// voxel's light reads the 3 x 3 columns above it: one more column on each side per layer down), and
/// the sun's light where it can change ([`propagate_sun_again`]): under the same sun with no transmission
/// changed it is the kept one. Outside live clips a change covering more than a layer returns
/// `None` so the caller can rebuild.
#[allow(clippy::too_many_arguments)]
fn update(fillers: &[Filler], (keys, ranges): (&[u8], &[std::ops::Range<usize>]), (min, dims): (Vec3, [usize; 3]), (mut values, kept_sun): (Vec<u8>, Option<Vec<u8>>), mut detail: Detail, keep: bool, sun: Option<Vec3>, patches: Option<&mut Patches>) -> Option<GridState> {
	let [nx, _, nz] = dims;
	let live = patches.is_some();
	let mut affected = Vec::new();
	if ranges.len() != detail.ranges.len() {
		// Align the common suffix after an insertion or deletion. Removed
		// coverage must be revisited even when no new part replaces it.
		let common = ranges.len().min(detail.ranges.len());
		let prefix = (0..common).take_while(|&i| keys[ranges[i].clone()] == detail.keys[detail.ranges[i].clone()]).count();
		let suffix = ranges.iter().rev().zip(detail.ranges.iter().rev()).take(common - prefix)
			.take_while(|(a, b)| keys[(*a).clone()] == detail.keys[(*b).clone()]).count();
		let old = prefix..detail.ranges.len() - suffix;
		let inserted = ranges.len() - prefix - suffix;
		for list in detail.filled.splice(old.clone(), std::iter::repeat_with(Vec::new).take(inserted)) {
			affected.extend(list.into_iter().map(|(voxel, _)| voxel));
		}
		if let Some(own) = detail.sun.as_mut().and_then(|sun| sun.own.as_mut()) {
			for list in own.sheets.splice(old.clone(), std::iter::repeat_n(None, inserted)).flatten() {
				affected.extend(list.into_iter().map(|(voxel, _)| voxel));
			}
		}
		detail.ranges.splice(old, std::iter::repeat_n(0..0, inserted));
	}
	let changed: Vec<usize> = (0..fillers.len()).filter(|&number| keys[ranges[number].clone()] != detail.keys[detail.ranges[number].clone()]).collect();
	let top = tune().sheet;
	let build = |&number: &usize| voxels(&fillers[number], min, dims, top);
	let fresh: Vec<Vec<(u32, f32)>> = if live && changed.len() <= SERIAL_EDITS {
		changed.iter().map(build).collect()
	} else {
		changed.par_iter().map(build).collect()
	};
	let covered: usize = changed.iter().zip(&fresh).map(|(&number, voxels)| detail.filled[number].len() + voxels.len()).sum();
	if !live && covered > nx * nz {
		return None;
	}
	affected.extend(changed.iter().zip(&fresh).flat_map(|(&number, voxels)| detail.filled[number].iter().chain(voxels).map(|&(voxel, _)| voxel)));
	affected.sort_unstable();
	affected.dedup();
	for (&number, voxels) in changed.iter().zip(fresh) {
		detail.filled[number] = voxels;
	}
	let transmissions: Vec<f32> = if affected.len() < 64 {
		let all: Vec<u32> = (0..fillers.len() as u32).collect();
		let combine = |&voxel: &u32| voxel_transmission(voxel, &all, fillers, &detail.filled, min, dims, top);
		if live && fillers.len() <= SERIAL_FILLERS {
			affected.iter().map(combine).collect()
		} else {
			affected.par_iter().map(combine).collect()
		}
	} else {
		let blocks = Blocks::new(fillers, &detail.filled, min, dims);
		affected.par_iter().map(|&voxel| voxel_transmission(voxel, blocks.near(voxel), fillers, &detail.filled, min, dims, top)).collect()
	};
	#[cfg(test)]
	tests::UPDATES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
	// the voxels whose transmission changed
	let mut through: Vec<u32> = Vec::new();
	for (&voxel, transmission) in affected.iter().zip(transmissions) {
		let old = &mut detail.transmission[voxel as usize];
		if old.to_bits() != transmission.to_bits() {
			*old = transmission;
			through.push(voxel);
		}
	}
	let mut change = Changes { overall: Change::NONE, patches };
	let floors = chunk_floors(min, dims);
	if sparse_sky_enabled() {
		update_sky(&through, &mut detail.entering, &detail.transmission, &mut values, dims, &floors, &mut change);
	} else {
		update_sky_rectangle(&through, &mut detail.entering, &detail.transmission, &mut values, dims, &floors, &mut change);
	}
	if keep {
		detail.keys = keys.to_vec();
		detail.ranges = ranges.to_vec();
	}
	// the sun's light: the kept one where nothing it passes through changed under the same sun, else propagated again
	// where it can change, else anew
	let sun_from = sun.map(|sun| (sun, sun_differs(fillers)));
	let same = sun_from.is_some() && detail.sun_from == sun_from && kept_sun.is_some();
	let mut sun_detail = detail.sun.take().filter(|_| same);
	// (the sun's own transmissions where sheets make them differ: those the changed fillers covered or cover now for the sun)
	let through = match sun_detail.as_mut().map(|kept| kept.own.as_mut()) {
		_ if !same => None,
		Some(Some(own)) => Some(own_again(fillers, &changed, &affected, own, &detail.filled, (min, dims), live)),
		_ if sun_from.is_some_and(|(_, differs)| differs) => None,
		_ => Some(through),
	};
	let sun_values = match (sun, through, kept_sun) {
		(None, _, kept) => {
			if kept.is_some() {
				change.whole(dims);
			}
			None
		}
		(Some(_), Some(through), Some(kept)) if through.is_empty() => Some(kept),
		(Some(sun), Some(through), Some(mut kept)) if sun_detail.is_some() => {
			let SunDetail { light, own } = sun_detail.as_mut().unwrap();
			let transmission = own.as_ref().map_or(detail.transmission.as_slice(), |own| own.transmission.as_slice());
			propagate_sun_again(transmission, &through, light, &mut kept, dims, sun, &mut change);
			Some(kept)
		}
		(Some(sun), _, _) => {
			let (values, kept) = sun_anew(fillers, &detail.filled, &detail.transmission, (min, dims), sun, keep);
			sun_detail = kept;
			change.whole(dims);
			Some(values)
		}
	};
	detail.sun_from = sun_from;
	detail.sun = sun_detail;
	Some(GridState { origin: min, dims, values, sun: sun_values, change: change.overall, fillers: fillers.len(), detail: keep.then_some(detail) })
}

/// The sun's own transmissions again ([`SunOwn`]) where the `changed` fillers covered or cover now (`affected`, their
/// sky voxels; a sheet's own for the sun), `filled` already the sky's new lists: the voxels whose transmission changed.
fn own_again(fillers: &[Filler], changed: &[usize], affected: &[u32], own: &mut SunOwn, filled: &[Vec<(u32, f32)>], (min, dims): (Vec3, [usize; 3]), live: bool) -> Vec<u32> {
	let top = tune().sun_sheet;
	let build = |&number: &usize| fillers[number].sheet.is_some().then(|| sun_voxels(&fillers[number], &filled[number], min, dims));
	let fresh: Vec<Option<Vec<(u32, f32)>>> = if live && changed.len() <= SERIAL_EDITS {
		changed.iter().map(build).collect()
	} else {
		changed.par_iter().map(build).collect()
	};
	let mut voxels: Vec<u32> = changed.iter().zip(&fresh).flat_map(|(&number, sheet)| own.sheets[number].iter().chain(sheet).flatten().map(|&(voxel, _)| voxel)).chain(affected.iter().copied()).collect();
	voxels.sort_unstable();
	voxels.dedup();
	for (&number, sheet) in changed.iter().zip(fresh) {
		own.sheets[number] = sheet;
	}
	let lists = sun_lists(&own.sheets, filled);
	let transmissions: Vec<f32> = if voxels.len() < 64 {
		let all: Vec<u32> = (0..fillers.len() as u32).collect();
		let combine = |&voxel: &u32| voxel_transmission(voxel, &all, fillers, &lists, min, dims, top);
		if live && fillers.len() <= SERIAL_FILLERS {
			voxels.iter().map(combine).collect()
		} else {
			voxels.par_iter().map(combine).collect()
		}
	} else {
		let blocks = Blocks::new(fillers, &lists, min, dims);
		voxels.par_iter().map(|&voxel| voxel_transmission(voxel, blocks.near(voxel), fillers, &lists, min, dims, top)).collect()
	};
	let mut through = Vec::new();
	for (&voxel, transmission) in voxels.iter().zip(transmissions) {
		let old = &mut own.transmission[voxel as usize];
		if old.to_bits() != transmission.to_bits() {
			*old = transmission;
			through.push(voxel);
		}
	}
	through
}

/// The height of a Roblox client's grid chunks (studs): their floors are the world heights that are a multiple of it
/// ([`ChunkFloors`]).
const CHUNK_HEIGHT: f32 = 64.0;
/// The width of a Roblox client's grid chunks along X and Z (studs): their sides are the multiples of it.
const CHUNK_WIDTH: f32 = 128.0;

/// Where a grid's chunk floors and chunk sides fall. A Roblox client propagates the sky's light chunk by chunk: the layer
/// just under a chunk's floor takes the light from the layer over the floor, but a neighbour there across one of the
/// chunk's sides (X or Z a multiple of [`CHUNK_WIDTH`]) it reads at its own column along that axis, as if the chunk's
/// edge went on. So beside a wall standing on a chunk side (z = 0 between the wall and the air before it) the air under
/// the floor reads its own lit column where the wall is, and is more open, while a roof standing on the floor still
/// closes the layer under it (its own column is the roof too). The client's frames (0.747, quality 21; the scene board's
/// probes of its `banding` wall, 80 x 40 x 1 studs, its front face 2.5 studs short of z = 0): just below y = 0, 64 and
/// -64 the wall reads more of the sky than its twin raised clear of the floor (by night under exposure +3 darker, by
/// 1.2-6.2 of 255 in red just below the floor, about half that further down; by day and at dusk brighter, 1-3 of 255),
/// a 4-stud-thick wall alike; nothing at y = 32; a 40-stud roof on the floor leaves the floor under it as its twin's; and
/// the scene board's `edges` walls, 120 x 70 studs across y = 0 but 30 studs from z = 0, show no band.
/// `R_OBJECT_NO_GRID_CHUNKS` leaves every layer as the others.
#[derive(Clone, PartialEq, Debug)]
struct ChunkFloors {
	/// Per layer: whether it stands on a chunk floor (the light leaving it crosses the floor)
	layers: Vec<bool>,
	/// Per column along X and along Z: the index of its chunk, counted from the first column's (so a grid moved by whole
	/// chunks has the same)
	x: Vec<i64>,
	z: Vec<i64>,
}

impl ChunkFloors {
	/// None, for every layer
	fn none(ny: usize) -> ChunkFloors {
		ChunkFloors { layers: vec![false; ny], x: Vec::new(), z: Vec::new() }
	}
}

/// The chunk floors and sides of a grid whose minimum corner is `min`, `dims` voxels.
fn chunk_floors(min: Vec3, [nx, ny, nz]: [usize; 3]) -> ChunkFloors {
	let (height, width) = (tune().chunk, tune().chunk_width);
	if !grid_chunks_enabled() || height.is_nan() || height <= 0.0 || width.is_nan() || width <= 0.0 {
		return ChunkFloors::none(ny);
	}
	let index = |from: f32, n: usize| {
		let first = (from / width).floor() as i64;
		(0..n).map(|i| ((from + i as f32 * VOXEL) / width).floor() as i64 - first).collect()
	};
	ChunkFloors {
		layers: (0..ny).map(|layer| ((min.y + layer as f32 * VOXEL) / height).fract() == 0.0).collect(),
		x: index(min.x, nx),
		z: index(min.z, nz),
	}
}

fn grid_chunks_enabled() -> bool {
	static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
	*ENABLED.get_or_init(|| std::env::var_os("R_OBJECT_NO_GRID_CHUNKS").is_none())
}

/// The light entering voxel column (x, z) of the layer just under a chunk floor from the layer over it (`above`: its
/// entering light; `layer`: its transmission), as [`entering_at`] sums it but for a neighbour across a chunk side, read at
/// the column's own X or Z ([`ChunkFloors`]); outside the grid 1.
fn floor_entering_at(above: &[f32], layer: &[f32], x: usize, z: usize, nx: usize, nz: usize, floors: &ChunkFloors) -> f32 {
	let mut sum = 0.0f32;
	for dz in -1isize..=1 {
		for dx in -1isize..=1 {
			if dx == 0 && dz == 0 {
				continue;
			}
			let (mut xx, mut zz) = (x as isize + dx, z as isize + dz);
			if xx < 0 || xx >= nx as isize || zz < 0 || zz >= nz as isize {
				sum += 1.0;
				continue;
			}
			if floors.x[xx as usize] != floors.x[x] {
				xx = x as isize;
			}
			if floors.z[zz as usize] != floors.z[z] {
				zz = z as isize;
			}
			let at = xx as usize + nx * zz as usize;
			sum += above[at] * layer[at];
		}
	}
	sum / 8.0
}

/// The light entering voxel column (x, z) of a layer from the one above it (its entering light and
/// transmission), as [`propagate`] sums it: each row of three, then the three rows, less the
/// centre, over 8; outside the grid 1 (the rows beyond it 3).
fn entering_at(above: &[f32], layer: &[f32], x: usize, z: usize, nx: usize, nz: usize) -> f32 {
	let passed = |x: isize, z: usize| if x < 0 || x >= nx as isize { 1.0 } else { above[x as usize + nx * z] * layer[x as usize + nx * z] };
	let row = |z: isize| {
		if z < 0 || z >= nz as isize {
			3.0
		} else {
			let x = x as isize;
			passed(x - 1, z as usize) + passed(x, z as usize) + passed(x + 1, z as usize)
		}
	};
	let z = z as isize;
	let sum = row(z - 1) + row(z) + row(z + 1) - passed(x as isize, z as usize);
	sum / 8.0
}

/// The visibility stored for the light entering a voxel: 1 - (1 - L)^4, of 255.
#[inline]
fn visibility(entering: f32) -> u8 {
	let visibility = 1.0 - (1.0 - entering.clamp(0.0, 1.0)).powi(4);
	(visibility * 255.0).round() as u8
}

/// Visibility per voxel (0..255, X fastest, then Y, then Z) from transmissions (X fastest, then Z,
/// then Y): the light entering each voxel from above, layer by layer from the top, is the 3 x 3 sum
/// over the layer above (light times transmission, 1 outside: a border of open voxels) less its
/// centre, over 8; under a chunk floor its neighbours across a chunk side read at its own column (`floors`,
/// [`ChunkFloors`]). `kept` (X fastest, then Z, then Y) takes each layer's entering light.
fn propagate(transmission: &[f32], dims: [usize; 3], floors: &ChunkFloors, mut kept: Option<&mut [f32]>) -> Vec<u8> {
	let [nx, ny, nz] = dims;
	let size = nx * nz;
	let mut values = vec![255u8; nx * ny * nz];
	if size == 0 || ny == 0 {
		return values;
	}
	let mut entering = vec![1.0f32; size];
	let mut passed = vec![1.0f32; size];
	let mut rows = vec![3.0f32; nx * (nz + 2)];
	// while every voxel above let all the light through, each layer's entering light is exactly 1 (8 / 8): stored 255
	let mut open = true;
	let parallel = size >= 16_384;
	for y in (0..ny).rev() {
		let layer: &[f32] = if y + 1 == ny { &[] } else { &transmission[size * (y + 1)..size * (y + 2)] };
		if open && (y + 1 == ny || if parallel { layer.par_iter().all(|&through| through == 1.0) } else { layer.iter().all(|&through| through == 1.0) }) {
			if let Some(kept) = kept.as_deref_mut() {
				kept[size * y..size * (y + 1)].fill(1.0);
			}
			continue;
		}
		open = false;
		if floors.layers.get(y + 1).copied().unwrap_or(false) {
			// under a chunk floor: its own sums, a voxel at a time
			let under: Vec<f32> = (0..size).map(|at| floor_entering_at(&entering, layer, at % nx, at / nx, nx, nz, floors)).collect();
			for (at, &light) in under.iter().enumerate() {
				values[at % nx + nx * (y + ny * (at / nx))] = visibility(light);
			}
			if let Some(kept) = kept.as_deref_mut() {
				kept[size * y..size * (y + 1)].copy_from_slice(&under);
			}
			entering = under;
			continue;
		}
		// Pass 1: compute each voxel's passed light and its 3-wide horizontal row sum while hot in cache.
		let compute_row = |z: usize, pass_row: &mut [f32], sum_row: &mut [f32]| {
			let ent_row = &entering[z * nx..(z + 1) * nx];
			let lay_row = &layer[z * nx..(z + 1) * nx];
			let mut prev = 1.0f32;
			let mut cur = ent_row[0] * lay_row[0];
			pass_row[0] = cur;
			for x in 0..nx - 1 {
				let next = ent_row[x + 1] * lay_row[x + 1];
				pass_row[x + 1] = next;
				sum_row[x] = prev + cur + next;
				prev = cur;
				cur = next;
			}
			sum_row[nx - 1] = prev + cur + 1.0;
		};
		if parallel {
			passed.par_chunks_mut(nx).zip(rows[nx..nx * (nz + 1)].par_chunks_mut(nx)).enumerate().for_each(|(z, (pass_row, sum_row))| {
				compute_row(z, pass_row, sum_row);
			});
		} else {
			for (z, (pass_row, sum_row)) in passed.chunks_mut(nx).zip(rows[nx..nx * (nz + 1)].chunks_mut(nx)).enumerate() {
				compute_row(z, pass_row, sum_row);
			}
		}
		// Pass 2: combine three row sums into entering light, write stored visibility and optional kept layer.
		let finish_row = |z: usize, ent_row: &mut [f32], val_slice: &mut [u8], kept_row: Option<&mut [f32]>| {
			let r0 = &rows[nx * z..nx * (z + 1)];
			let r1 = &rows[nx * (z + 1)..nx * (z + 2)];
			let r2 = &rows[nx * (z + 2)..nx * (z + 3)];
			let pass_row = &passed[nx * z..nx * (z + 1)];
			let val_row = &mut val_slice[nx * y..nx * (y + 1)];
			if let Some(kept_row) = kept_row {
				for x in 0..nx {
					let e = (r0[x] + r1[x] + r2[x] - pass_row[x]) / 8.0;
					ent_row[x] = e;
					kept_row[x] = e;
					val_row[x] = visibility(e);
				}
			} else {
				for x in 0..nx {
					let e = (r0[x] + r1[x] + r2[x] - pass_row[x]) / 8.0;
					ent_row[x] = e;
					val_row[x] = visibility(e);
				}
			}
		};
		if parallel {
			if let Some(kept) = kept.as_deref_mut() {
				entering
					.par_chunks_mut(nx)
					.zip(values.par_chunks_mut(nx * ny))
					.zip(kept[size * y..size * (y + 1)].par_chunks_mut(nx))
					.enumerate()
					.for_each(|(z, ((ent_row, val_slice), kept_row))| {
						finish_row(z, ent_row, val_slice, Some(kept_row));
					});
			} else {
				entering.par_chunks_mut(nx).zip(values.par_chunks_mut(nx * ny)).enumerate().for_each(|(z, (ent_row, val_slice))| {
					finish_row(z, ent_row, val_slice, None);
				});
			}
		} else if let Some(kept) = kept.as_deref_mut() {
			for (z, ((ent_row, val_slice), kept_row)) in entering.chunks_mut(nx).zip(values.chunks_mut(nx * ny)).zip(kept[size * y..size * (y + 1)].chunks_mut(nx)).enumerate() {
				finish_row(z, ent_row, val_slice, Some(kept_row));
			}
		} else {
			for (z, (ent_row, val_slice)) in entering.chunks_mut(nx).zip(values.chunks_mut(nx * ny)).enumerate() {
				finish_row(z, ent_row, val_slice, None);
			}
		}
	}
	values
}

/// How a voxel shares out where its sun light comes from among its three neighbours towards the sun: by each of the sun's
/// components' magnitude to this power ([`propagate_sun`]'s fit).
const SUN_SHARE_POWER: f32 = 1.5;
/// What an upright sheet fills of the voxel its top edge stands in, for the sun's light: the whole share of the voxel's
/// side it covers (the sky's light passes a third of it there: [`SHEET`]).
const SUN_SHEET: f32 = 1.0;

/// The sun's light per voxel (0..255 linear, X fastest, then Y, then Z): the light entering each voxel from its three
/// neighbours towards the sun, one along each axis, as each passed it on (its own light times its transmission; 1 outside
/// the grid), weighted by the sun's components' magnitudes to the power SUN_SHARE_POWER (normalised): from the top layer
/// down, each layer's rows from the sun's side. Surfaces read it 6 studs along their normal, as the sky's
/// (shaders/shadow.wgsl `light_grid_sun`), within the Roblox client's chunks round Camera.Focus.
///
/// Fitted on the Roblox client (0.747, graphics quality 5, fixtures/quality-levels.luau `sunslice`, `sunfield`; notes/render.md
/// "Light grid", "The sun through the grid"): upright quads that fill no voxel through bars, slabs and walls 32 studs long
/// show the field across the sun's path; under a sun 26 degrees up a caster's shadow leaves it nearly level and sinks a
/// stud for every four along X, spreading as it goes (the sun's slope is one for two), under suns 60 and 70 degrees up it
/// falls straight down, sharp, and the light entering a voxel is the one its upstream neighbours let through: a block one
/// layer tall on a floor leaves the floor 6 studs up open, a block two layers tall shades it. Field shares off the client's
/// over the quads, rms: r-object's renders with the sweep along the sun's largest component, half of each voxel's light spread
/// over its 8 neighbours and read 2 studs out (P23), 0.0515 (under the 26-degree sun 0.073), with this rule 0.0150
/// (0.021); a numpy model of it with the weights' power 1 0.037, 2 0.042, with the light leaving each voxel stored instead
/// of the light entering it 0.051. The `sunfield` floors 0.058 -> 0.017 and the faces turned from the sun 0.226 -> 0.043
/// of their light without the grid.
fn propagate_sun(transmission: &[f32], dims: [usize; 3], sun: Vec3, mut kept: Option<&mut [f32]>) -> Vec<u8> {
	let [nx, ny, nz] = dims;
	if nx * ny * nz >= SUN_LAYERS_FROM && ny > 1 {
		return propagate_sun_layers(transmission, dims, sun, kept);
	}
	let size = nx * nz;
	let mut values = vec![255u8; nx * ny * nz];
	if size == 0 || ny == 0 {
		return values;
	}
	let Sweep { w, step_x, step_z, zs, ys, .. } = sweep(dims, sun);
	// the light the layer before passed on (its light times its transmission), 1 before the first
	let mut passed = vec![1.0f32; size];
	// the light the previous row along Z passed on
	let mut row_z = vec![1.0f32; nx];
	let rev_x = step_x > 0;
	for &y in &ys {
		let layer = &transmission[size * y..size * (y + 1)];
		let mut kept_layer = kept.as_deref_mut().map(|buf| &mut buf[size * y..size * (y + 1)]);
		for &z in &zs {
			let from_z = z as isize + step_z;
			let inside_z = from_z >= 0 && from_z < nz as isize;
			let row_off = nx * z;
			let val_off = nx * (y + ny * z);
			let lay_row = &layer[row_off..row_off + nx];
			let pass_row = &mut passed[row_off..row_off + nx];
			let val_row = &mut values[val_off..val_off + nx];
			let mut kept_row = kept_layer.as_deref_mut().map(|buf| &mut buf[row_off..row_off + nx]);
			let mut from_x_light = 1.0f32;
			let mut from_x_through = 1.0f32;
			macro_rules! step_voxel {
				($x:expr, $inside_z:expr) => {{
					let x = $x;
					let along_z = if $inside_z { row_z[x] } else { 1.0 };
					let here = w.x * from_x_light * from_x_through + w.y * pass_row[x] + w.z * along_z;
					let t = lay_row[x];
					let pt = here * t;
					pass_row[x] = pt;
					row_z[x] = pt;
					val_row[x] = sun_value(here);
					if let Some(ref mut kr) = kept_row {
						kr[x] = here;
					}
					from_x_light = here;
					from_x_through = t;
				}};
			}
			match (rev_x, inside_z) {
				(true, true) => {
					for x in (0..nx).rev() {
						step_voxel!(x, true);
					}
				}
				(true, false) => {
					for x in (0..nx).rev() {
						step_voxel!(x, false);
					}
				}
				(false, true) => {
					for x in 0..nx {
						step_voxel!(x, true);
					}
				}
				(false, false) => {
					for x in 0..nx {
						step_voxel!(x, false);
					}
				}
			}
		}
	}
	values
}

/// Grids of this many voxels or more propagate the sun's light a layer per thread ([`propagate_sun_layers`]).
const SUN_LAYERS_FROM: usize = 1 << 20;

/// A pointer threads write disjoint elements through ([`propagate_sun_layers`]).
#[derive(Clone, Copy)]
struct Shared<T>(*mut T);
// SAFETY: the threads given one write disjoint elements, and read another's only after its release ([`propagate_sun_layers`])
unsafe impl<T> Send for Shared<T> {}
unsafe impl<T> Sync for Shared<T> {}

/// [`propagate_sun`] across several threads at once (optionally filling `kept` with each voxel's light):
/// a layer's row reads the row before it in its own layer and the same row of the layer before (towards the sun), so a
/// thread takes each row of its layers once the thread before has published that row of the layer before. When `kept` is
/// `None`, a compact ring buffer of `threads.max(2)` layers holds each voxel's passed light (`here * transmission`),
/// avoiding both the full-grid `light` allocation and previous-layer transmission reloads. Every voxel is computed from
/// the same values by the same operations as [`propagate_sun`]: the light and the values are its, bit for bit.
fn propagate_sun_layers(transmission: &[f32], dims: [usize; 3], sun: Vec3, kept: Option<&mut [f32]>) -> Vec<u8> {
	use std::sync::atomic::{AtomicUsize, Ordering};
	let [nx, ny, nz] = dims;
	let size = nx * nz;
	let mut values = vec![255u8; nx * ny * nz];
	if size == 0 || ny == 0 {
		return values;
	}
	let Sweep { w, step_x, step_z, zs, ys, .. } = sweep(dims, sun);
	let threads = std::thread::available_parallelism().map_or(1, |count| count.get()).clamp(1, 8).min(ny);
	let ring_slots = threads.max(2);
	let store_passed = kept.is_none();
	let mut ring = store_passed.then(|| vec![0.0f32; size * ring_slots]);
	let buf: &mut [f32] = match kept {
		Some(light) => {
			assert!(light.len() >= size * ny);
			light
		}
		None => ring.as_mut().unwrap(),
	};
	assert!(transmission.len() >= size * ny);
	// each layer's rows done (in the sweep's order of layers and rows)
	let done: Vec<AtomicUsize> = (0..ny).map(|_| AtomicUsize::new(0)).collect();
	let (buf_at, values_at) = (Shared(buf.as_mut_ptr()), Shared(values.as_mut_ptr()));
	let (zs, ys, done) = (&zs, &ys, &done);
	let rev_x = step_x > 0;
	std::thread::scope(|scope| {
		for first in 0..threads {
			scope.spawn(move || {
				let (buf_at, values_at) = (buf_at, values_at);
				let mut row_z = vec![1.0f32; nx];
				for order in (first..ny).step_by(threads) {
					let y = ys[order];
					let layer = &transmission[size * y..size * (y + 1)];
					let cur_base = size * if store_passed { order % ring_slots } else { y };
					let prev_y = (order > 0).then(|| ys[order - 1]);
					let prev_base = (order > 0).then(|| size * if store_passed { (order - 1) % ring_slots } else { ys[order - 1] });
					for (row, &z) in zs.iter().enumerate() {
						if order > 0 {
							let mut spins = 0u32;
							while done[order - 1].load(Ordering::Acquire) <= row {
								spins += 1;
								if spins < 64 {
									std::hint::spin_loop();
								} else {
									std::thread::yield_now();
								}
							}
						}
						let from_z = z as isize + step_z;
						let inside_z = from_z >= 0 && from_z < nz as isize;
						let row_off = nx * z;
						let lay_row = &layer[row_off..row_off + nx];
						let prev_lay_row = prev_y.map(|py| &transmission[size * py + row_off..size * py + row_off + nx]);
						let dst_val_off = nx * (y + ny * z);
						let mut from_x_light = 1.0f32;
						let mut from_x_through = 1.0f32;
						// SAFETY: all indices are within `buf`, `transmission`, and `values` (asserted above).
						// Each thread owns disjoint `y` slices in `values` and disjoint `cur_base` slots in `buf`
						// (`ys[order]` when `kept` is `Some`, or `order % ring_slots` where `ring_slots == threads`
						// when `threads >= 2`, or a single thread alternating 2 slots when `threads == 1`).
						// Waiting on `done[order - 1].load(Acquire) > row` transitively happens-after both
						// `order - 1` writing row `row` of `prev_base` and (in ring mode for `order >= threads`)
						// `order - threads + 1` finishing all reads of row `row` of `cur_base` (later rows never
						// revisit row `row`).
						unsafe {
							let cur_ptr = buf_at.0.add(cur_base + row_off);
							let val_ptr = values_at.0.add(dst_val_off);
							let prev_ptr = prev_base.map(|pb| buf_at.0.add(pb + row_off));
							macro_rules! step_layer {
								($x:expr, $inside_z:expr, $has_prev:expr, $passed_mode:expr) => {{
									let x = $x;
									let along_z = if $inside_z { row_z[x] } else { 1.0 };
									let passed = if $has_prev {
										if $passed_mode {
											*prev_ptr.unwrap().add(x)
										} else {
											*prev_ptr.unwrap().add(x) * prev_lay_row.unwrap()[x]
										}
									} else {
										1.0
									};
									let here = w.x * from_x_light * from_x_through + w.y * passed + w.z * along_z;
									let t = lay_row[x];
									let pt = here * t;
									row_z[x] = pt;
									*cur_ptr.add(x) = if $passed_mode { pt } else { here };
									*val_ptr.add(x) = sun_value(here);
									from_x_light = here;
									from_x_through = t;
								}};
							}
							macro_rules! run_row {
								($inside_z:expr, $has_prev:expr, $passed_mode:expr) => {
									if rev_x {
										for x in (0..nx).rev() {
											step_layer!(x, $inside_z, $has_prev, $passed_mode);
										}
									} else {
										for x in 0..nx {
											step_layer!(x, $inside_z, $has_prev, $passed_mode);
										}
									}
								};
							}
							match (inside_z, prev_base.is_some(), store_passed) {
								(true, true, true) => run_row!(true, true, true),
								(true, true, false) => run_row!(true, true, false),
								(true, false, true) => run_row!(true, false, true),
								(true, false, false) => run_row!(true, false, false),
								(false, true, true) => run_row!(false, true, true),
								(false, true, false) => run_row!(false, true, false),
								(false, false, true) => run_row!(false, false, true),
								(false, false, false) => run_row!(false, false, false),
							}
						}
						done[order].store(row + 1, Ordering::Release);
					}
				}
			});
		}
	});
	values
}

/// A voxel's stored sun light, of 255.
#[inline]
fn sun_value(light: f32) -> u8 {
	(light.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// How [`propagate_sun`] sweeps the grid under a sun: each axis's weight, the step towards the sun along X and Z
/// (+1 or -1), and the order it takes the columns, rows and layers in (from the sun's side).
struct Sweep {
	w: Vec3,
	step_x: isize,
	step_z: isize,
	xs: Vec<usize>,
	zs: Vec<usize>,
	ys: Vec<usize>,
}

fn sweep([nx, ny, nz]: [usize; 3], sun: Vec3) -> Sweep {
	let power = tune().sun_power;
	let weights = sun.abs().powf(power);
	let total = weights.element_sum();
	let w = if total > 0.0 { weights / total } else { Vec3::Y };
	// the neighbour towards the sun along X and Z, as a step through the indices (the layers from the sun's side too)
	let (step_x, step_z) = (if sun.x > 0.0 { 1isize } else { -1 }, if sun.z > 0.0 { 1isize } else { -1 });
	let xs: Vec<usize> = if step_x > 0 { (0..nx).rev().collect() } else { (0..nx).collect() };
	let zs: Vec<usize> = if step_z > 0 { (0..nz).rev().collect() } else { (0..nz).collect() };
	let ys: Vec<usize> = if sun.y >= 0.0 { (0..ny).rev().collect() } else { (0..ny).collect() };
	Sweep { w, step_x, step_z, xs, zs, ys }
}

/// [`propagate_sun`]'s light again after the transmissions of the voxels `through` names changed (`transmission`
/// holds the new ones), from `light`, each voxel's light it gave before (as the transmissions' layout), which takes the
/// new light, and `values` the new values. A voxel's light reads only its three neighbours towards the sun (their light
/// and transmission), so only the voxels one of whose neighbours changed are computed again, as [`propagate_sun`]
/// computes them, and a change goes no further than where the light it reaches comes out the same: the values are
/// those of the grid propagated anew, bit for bit. `change` takes the voxels whose value changed.
fn propagate_sun_again(transmission: &[f32], through: &[u32], light: &mut [f32], values: &mut [u8], dims: [usize; 3], sun: Vec3, change: &mut impl RecordChange) {
	let [nx, ny, nz] = dims;
	let size = nx * nz;
	let Sweep { w, step_x, step_z, xs, zs, ys } = sweep(dims, sun);
	// the changed transmissions by layer, as voxels in the layer
	let mut by_layer: Vec<Vec<u32>> = vec![Vec::new(); ny];
	for &voxel in through {
		by_layer[voxel as usize / size].push(voxel % size as u32);
	}
	let mut remaining = through.len();
	// the voxels of this layer and of the one before (in the sweep's order) whose light or transmission changed, as
	// flags with their list (to clear them) and their rows; this layer's changed transmissions
	let (mut before, mut before_list, mut before_rows) = (vec![false; size], Vec::<u32>::new(), vec![false; nz]);
	let (mut now, mut now_list, mut now_rows) = (vec![false; size], Vec::<u32>::new(), vec![false; nz]);
	let (mut moved, mut moved_rows) = (vec![false; size], vec![false; nz]);
	for (order, &y) in ys.iter().enumerate() {
		if before_list.is_empty() && remaining == 0 {
			break;
		}
		for &voxel in &by_layer[y] {
			moved[voxel as usize] = true;
			moved_rows[voxel as usize / nx] = true;
		}
		remaining -= by_layer[y].len();
		let base = size * y;
		let previous = (order > 0).then(|| size * ys[order - 1]);
		for &z in &zs {
			let from_z = z as isize + step_z;
			let inside_z = from_z >= 0 && from_z < nz as isize;
			if !(before_rows[z] || moved_rows[z] || inside_z && now_rows[from_z as usize]) {
				continue;
			}
			// whether the voxel before along X changed
			let mut from_changed = false;
			for (k, &x) in xs.iter().enumerate() {
				let index = x + nx * z;
				let neighbour = inside_z.then(|| x + nx * from_z as usize);
				if !(from_changed || before[index] || moved[index] || neighbour.is_some_and(|neighbour| now[neighbour])) {
					from_changed = false;
					continue;
				}
				let (from_x_light, from_x_through) = if k == 0 {
					(1.0f32, 1.0f32)
				} else {
					let from = (x as isize + step_x) as usize + nx * z;
					(light[base + from], transmission[base + from])
				};
				let along_z = match neighbour {
					Some(neighbour) => light[base + neighbour] * transmission[base + neighbour],
					None => 1.0,
				};
				let passed = match previous {
					Some(previous) => light[previous + index] * transmission[previous + index],
					None => 1.0,
				};
				let here = w.x * from_x_light * from_x_through + w.y * passed + w.z * along_z;
				let differs = here.to_bits() != light[base + index].to_bits();
				if differs {
					light[base + index] = here;
					let value = sun_value(here);
					let at = &mut values[x + nx * (y + ny * z)];
					if *at != value {
						*at = value;
						change.add(x, y, z);
					}
				}
				from_changed = differs || moved[index];
				if from_changed && !now[index] {
					now[index] = true;
					now_list.push(index as u32);
					now_rows[z] = true;
				}
			}
		}
		for &voxel in &by_layer[y] {
			moved[voxel as usize] = false;
			moved_rows[voxel as usize / nx] = false;
		}
		for &index in &before_list {
			before[index as usize] = false;
			before_rows[index as usize / nx] = false;
		}
		before_list.clear();
		std::mem::swap(&mut before, &mut now);
		std::mem::swap(&mut before_list, &mut now_list);
		std::mem::swap(&mut before_rows, &mut now_rows);
	}
}

#[cfg(test)]
mod tests {
	use std::sync::Arc;

	use glam::Affine3A;

	use super::*;

	fn block(min: Vec3, max: Vec3) -> Part {
		Part {
			path: "Part".into(),
			class: "Part".into(),
			cframe: Affine3A::from_translation((min + max) * 0.5),
			size: max - min,
			geometry: Geometry::Block,
			color: Vec3::ONE,
			material: 256,
			material_variant: String::new(),
			transparency: 0.0,
			reflectance: 0.0,
			cast_shadow: true,
			shadow_only: false,
			double_sided: false,
			texture: None,
			vertex_color: Vec3::ONE,
			surface_appearance: None,
			decals: Vec::new(),
			surfaces: [0; 6],
			skeleton: None,
			body_part: None,
			in_character: false,
			composite: None,
			seed: 0,
			collision: None,
			referent: None,
		}
	}

	/// fixtures/lighting-style.luau "meshes" in a Roblox client: a MeshPart that collides as its box (the collision data
	/// Studio saves at CollisionFidelity Box, or the property on a part without saved data) leaves a shadowed light's
	/// voxel open where a Part, or a MeshPart at Default fidelity, of the same box closes it.
	#[test]
	fn mesh_parts_colliding_as_their_box_hold_a_local_lights_voxels_back_nowhere() {
		use crate::scene::build::{ModelBuilder, PartSpec};
		use rbx_dom_weak::types::{Enum, SharedString};
		let through = |class: &'static str, data: Option<&[u8]>, fidelity: Option<u32>| {
			let mut model = ModelBuilder::new("Meshes");
			let part = model.part(&PartSpec { class, cframe: Affine3A::from_translation(Vec3::new(2.0, 10.0, 2.0)), size: Vec3::splat(4.0), ..Default::default() });
			if class == "MeshPart" {
				// (a MeshPart without a mesh draws as a block)
				model.set(part, "MeshId", rbx_dom_weak::types::ContentId::from("rbxassetid://1"));
			}
			if let Some(data) = data {
				model.set(part, "PhysicalConfigData", SharedString::new(data.to_vec()));
			}
			if let Some(fidelity) = fidelity {
				model.set(part, "CollisionFidelity", Enum::from_u32(fidelity));
			}
			let scene = crate::scene::extract::extract(&model.into_document());
			LocalFillers::new(&scene).transmission(Vec3::new(0.0, 8.0, 0.0), [1, 1, 1], Vec3::new(2.0, 10.0, 2.0), 100.0)[0]
		};
		assert_eq!(through("Part", None, None), 0.0);
		assert_eq!(through("MeshPart", None, None), 0.0, "Default fidelity: as its box");
		assert_eq!(through("MeshPart", Some(b"CSGPHS\x08hulls"), None), 0.0, "saved hulls: as its box");
		assert_eq!(through("MeshPart", Some(crate::scene::collision::BOX_DATA), None), 1.0, "saved at Box fidelity");
		assert_eq!(through("MeshPart", None, Some(2)), 1.0, "CollisionFidelity Box, no saved data");
		assert_eq!(through("MeshPart", None, Some(1)), 0.0, "Hull");
	}

	/// The stored visibility at a world point's voxel.
	fn at(grid: &LightGrid, point: Vec3) -> f32 {
		let v = ((point - grid.origin) / VOXEL).floor();
		let [nx, ny, _] = grid.dims;
		grid.values[v.x as usize + nx * (v.y as usize + ny * v.z as usize)] as f32 / 255.0
	}

	#[test]
	fn roof_closes_the_layer_below_its_own() {
		// lg-height: a 48-stud roof at 8-9; the voxel under it (4-8) is closed, its own layer open
		let scene = Scene { parts: vec![Arc::new(block(Vec3::new(-24.0, 8.0, -24.0), Vec3::new(24.0, 9.0, 24.0)))], ..Default::default() };
		let grid = build(&scene).unwrap();
		assert_eq!(at(&grid, Vec3::new(2.0, 6.0, 2.0)), 0.0);
		assert_eq!(at(&grid, Vec3::new(2.0, 10.0, 2.0)), 1.0);
	}

	/// A part whose CFrame is not a number (a script's look-at along nothing leaves one) fills no voxel, wherever it comes
	/// among the parts: the grid is the other parts'. It made the grid's bounds NaN and every dimension 0 (a 0.86 x 0.43 x
	/// 0.43 part among five), and `corner` divided by zero.
	#[test]
	fn a_part_that_is_not_a_number_fills_nothing() {
		let roof = block(Vec3::new(-24.0, 8.0, -24.0), Vec3::new(24.0, 9.0, 24.0));
		let floor = block(Vec3::new(-30.0, -1.0, -30.0), Vec3::new(30.0, 0.0, 30.0));
		let mut lost = block(Vec3::ZERO, Vec3::new(0.86, 0.43, 0.43));
		lost.cframe = Affine3A { matrix3: Mat3A::from_cols_array(&[f32::NAN; 9]), translation: Vec3A::splat(f32::NAN) };
		let alone = build(&Scene { parts: vec![Arc::new(roof.clone()), Arc::new(floor.clone())], ..Default::default() }).unwrap();
		for parts in [vec![roof.clone(), floor.clone(), lost.clone()], vec![lost.clone(), roof.clone(), floor.clone()]] {
			let scene = Scene { parts: parts.into_iter().map(Arc::new).collect(), ..Default::default() };
			assert_eq!(filler_count(&scene), 2);
			let grid = build(&scene).unwrap();
			assert_eq!((grid.origin, grid.dims), (alone.origin, alone.dims));
			assert!(grid.values == alone.values);
		}
	}

	/// A part parked very far off (1e11 studs) leaves the grid at least a voxel along each axis: a float cannot hold the
	/// cut's span around the middle of such a scene, the cut came out empty, and `corner` divided by zero.
	#[test]
	fn a_part_parked_very_far_off_leaves_the_grid_a_voxel_at_least() {
		let roof = block(Vec3::new(-24.0, 8.0, -24.0), Vec3::new(24.0, 9.0, 24.0));
		let parked = block(Vec3::new(1.0e11, 0.0, 0.0), Vec3::new(1.0e11 + 4.0, 4.0, 4.0));
		let grid = build(&Scene { parts: vec![Arc::new(roof), Arc::new(parked)], ..Default::default() }).unwrap();
		assert!(grid.dims.iter().all(|&n| n >= 1), "{:?}", grid.dims);
		assert_eq!(grid.values.len(), grid.dims.iter().product::<usize>());
	}

	#[test]
	fn parts_side_by_side_fill_a_voxel_together() {
		// two halves of every voxel from two parts close the layer below as one roof would
		let left = block(Vec3::new(-24.0, 8.0, -24.0), Vec3::new(0.0, 9.0, 24.0));
		let halves: Vec<Part> = (0..12).map(|k| block(Vec3::new(-24.0 + 4.0 * k as f32, 8.0, -24.0), Vec3::new(-22.0 + 4.0 * k as f32, 9.0, 24.0))).collect();
		let mut parts = vec![left];
		parts.extend(halves.iter().map(|part| {
			let mut part = part.clone();
			part.cframe.translation.x += 2.0;
			part
		}));
		parts.extend(halves);
		let grid = build(&Scene { parts: parts.into_iter().map(Arc::new).collect(), ..Default::default() }).unwrap();
		assert_eq!(at(&grid, Vec3::new(-10.0, 6.0, 2.0)), 0.0);
		assert_eq!(at(&grid, Vec3::new(10.0, 6.0, 2.0)), 0.0);
		// slats 1 wide every 2 studs: half of each voxel, 1 - 0.5^4 under them
		let slats = (0..24).map(|k| Arc::new(block(Vec3::new(-24.0 + 2.0 * k as f32, 8.0, -24.0), Vec3::new(-23.0 + 2.0 * k as f32, 9.0, 24.0)))).collect();
		let grid = build(&Scene { parts: slats, ..Default::default() }).unwrap();
		assert!((at(&grid, Vec3::new(2.0, 6.0, 2.0)) - 0.9375).abs() < 0.003);
	}

	#[test]
	fn an_upright_sheet_fills_part_of_its_voxels() {
		// lg-specular: an 80 x 40 x 0.5-stud wall darkens the open grid in front of it; slats
		// (parts_side_by_side_fill_a_voxel_together) keep their share
		let wall = block(Vec3::new(-40.0, -20.0, 6.25), Vec3::new(40.0, 20.0, 6.75));
		let grid = build(&Scene { parts: vec![Arc::new(wall)], ..Default::default() }).unwrap();
		assert!(at(&grid, Vec3::new(0.0, -10.0, 2.0)) < 0.95);
		// the light-grid fixture's "shapes" in the engine: a roof of sheets 0.5 thick, 4 tall through the layer from 8 to
		// 12, one in the middle of each column of voxels, leaves the voxels below SHEET of the light (the sheets'
		// coverage alone, 0.125, left them open; filling the voxels across their thickness closed them); turned 45
		// degrees alike, sheets 2 studs long one in each voxel half as much
		let sheets = |length: f32, turn: f32| -> Vec<Arc<Part>> {
			let mut parts = Vec::new();
			for i in -3..3 {
				for k in -3..3 {
					if length < 24.0 || k == 0 {
						let centre = Vec3::new(4.0 * i as f32 + 2.0, 10.0, if length < 24.0 { 4.0 * k as f32 + 2.0 } else { 0.0 });
						let mut sheet = block(Vec3::new(-0.25, -2.0, -length / 2.0), Vec3::new(0.25, 2.0, length / 2.0));
						sheet.cframe = Affine3A::from_rotation_translation(glam::Quat::from_rotation_y(turn.to_radians()), centre);
						parts.push(Arc::new(sheet));
					}
				}
			}
			parts
		};
		let below = |parts: Vec<Arc<Part>>| at(&build(&Scene { parts, ..Default::default() }).unwrap(), Vec3::new(2.0, 6.0, 2.0));
		let full = 1.0 - SHEET.powi(4);
		let long = below(sheets(24.0, 0.0));
		assert!((long - full).abs() < 0.01, "a roof of sheets: {long} below, {full} for voxels {SHEET} full");
		let turned = below(sheets(24.0, 45.0));
		assert!((turned - full).abs() < 0.1, "turned 45 degrees: {turned} below");
		let short = below(sheets(2.0, 0.0));
		let half = 1.0 - (SHEET / 2.0).powi(4);
		assert!((short - half).abs() < 0.01, "sheets 2 studs long: {short} below, {half} for voxels {} full", SHEET / 2.0);
		// a sheet fills the voxels it rises through above whole ("walls": down a tall wall's face as in front of full
		// voxels): sheets from 4 to 12 close the layer under their top one
		let tall: Vec<Arc<Part>> = sheets(24.0, 0.0)
			.into_iter()
			.map(|sheet| {
				let mut sheet = (*sheet).clone();
				sheet.size.y = 8.0;
				sheet.cframe.translation.y = 8.0;
				Arc::new(sheet)
			})
			.collect();
		assert_eq!(at(&build(&Scene { parts: tall, ..Default::default() }).unwrap(), Vec3::new(2.0, 2.0, 2.0)), 0.0, "under sheets rising through two layers");
		// "lean": sheets from 8 up to 13, a stud over the layer from 8 to 12, leave the floor 0.417 of the sky in the client
		// (that layer passing 0.15, the next 0.83), up to 14 none of it: the share rises over the 2 studs over the layer
		let over = |top: f32| -> f32 {
			let parts = sheets(24.0, 0.0)
				.into_iter()
				.map(|sheet| {
					let mut sheet = (*sheet).clone();
					sheet.size.y = top - 8.0;
					sheet.cframe.translation.y = (top + 8.0) / 2.0;
					Arc::new(sheet)
				})
				.collect();
			below(parts)
		};
		let a_stud_over = over(13.0);
		assert!((a_stud_over - 0.417).abs() < 0.02, "sheets a stud over the layer: {a_stud_over} below, 0.417 in the client");
		assert!(over(14.0) < 0.01, "sheets 2 studs over the layer: {} below", over(14.0));
		assert!((over(11.0) - 0.924).abs() < 0.01, "sheets 3 studs tall: {} below, 0.924 in the client", over(11.0));
	}

	/// The light-grid fixture's "slant" in a Roblox client (0.747, 2026-12-02): rows of sheets 4 x 24, one in the middle of
	/// each column of voxels, through the layer from 8 to 12 and leaning off upright, leave the floor under them as voxels
	/// filled by the larger of the share of the voxel's side they cover (their height in it, thickness and all, 0.70 of it
	/// in the voxel their top stands in, as upright) and the share of its cross-section they cover seen from above:
	/// 0.05 thick leaning 30 / 45 / 60 degrees 170 / 159 / 117 of 255 (open 181, upright 161), 0.5 thick 166 / 142 / 81;
	/// both sides alike (-45 as 45). r-object took a turned box by its stud cells' middles alone: 176 at 30 degrees, closed at 60.
	#[test]
	fn a_leaning_sheet_fills_by_its_side_or_from_above() {
		let below = |lean: f32, thick: f32| -> f32 {
			let parts = (-3..3)
				.map(|i| {
					let mut sheet = block(Vec3::new(-thick / 2.0, -2.0, -12.0), Vec3::new(thick / 2.0, 2.0, 12.0));
					sheet.cframe = Affine3A::from_rotation_translation(glam::Quat::from_rotation_z(lean.to_radians()), Vec3::new(4.0 * i as f32 + 2.0, 10.0, 0.0));
					Arc::new(sheet)
				})
				.collect();
			at(&build(&Scene { parts, ..Default::default() }).unwrap(), Vec3::new(2.0, 6.0, 2.0))
		};
		let side = |lean: f32, thick: f32| SHEET * (4.0 * lean.to_radians().cos() + thick * lean.to_radians().sin()) / 4.0;
		let above = |lean: f32, thick: f32| (4.0 * lean.to_radians().sin() + thick * lean.to_radians().cos()) / 4.0;
		for (lean, thick, share) in [(30.0, 0.05, side(30.0, 0.05)), (30.0, 0.5, side(30.0, 0.5)), (45.0, 0.05, above(45.0, 0.05)), (-45.0, 0.5, above(45.0, 0.5)), (60.0, 0.5, above(60.0, 0.5))] {
			let expected = 1.0 - share.powi(4);
			let got = below(lean, thick);
			assert!((got - expected).abs() < 0.01, "sheets {thick} thick leaning {lean}: {got} below, {expected} for voxels {share} full");
		}
	}

	/// The fixture's "slant" under the sun 50 degrees up along -X, seen from far above (past the shadow maps): the floor
	/// under the row of sheets 0.05 thick leaning 10 degrees is as dark as under the upright row (26 and 55 of 255 between
	/// the middle sheets, open 211), where r-object's cells' middles left it in the sun.
	#[test]
	fn a_leaning_sheet_shades_the_sun_as_an_upright_one() {
		let shade = |lean: f32| -> f32 {
			let mut parts: Vec<Arc<Part>> = (-3..3)
				.map(|i| {
					let mut sheet = block(Vec3::new(-0.025, -2.0, -12.0), Vec3::new(0.025, 2.0, 12.0));
					sheet.cframe = Affine3A::from_rotation_translation(glam::Quat::from_rotation_z(lean.to_radians()), Vec3::new(4.0 * i as f32 + 2.0, 10.0, 0.0));
					Arc::new(sheet)
				})
				.collect();
			parts.push(Arc::new(block(Vec3::new(-20.0, -1.0, -20.0), Vec3::new(20.0, 0.0, 20.0))));
			let mut scene = Scene { parts, ..Default::default() };
			(scene.environment.clock_time, scene.environment.geographic_latitude) = (14.667, 23.5);
			sun_read(&build(&scene).unwrap(), Vec3::new(4.0, 6.0, 0.0))
		};
		let (upright, leaning) = (shade(0.0), shade(10.0));
		assert!(upright < 0.3 && leaning < 0.3, "the floor under the rows: upright {upright}, leaning 10 degrees {leaning}");
	}

	/// The light-grid fixture's "shapes" in the engine (0.747), floors under 24 x 4 x 24 parts drawn by SpecialMeshes, 10 studs
	/// up: a Brick at Scale 0.5 across leaves the floor nearly open (the part's box closed it), a Cylinder (along X,
	/// 4 across) leaves it open, a Wedge closes the floor under its high side and not its low one, a Head closes a disc.
	#[test]
	fn special_meshes_fill_the_shapes_they_draw() {
		let special = |mesh_type: u32, size: Vec3, scale: Vec3| {
			let mut part = block(-size / 2.0 + Vec3::new(0.0, 10.0, 0.0), size / 2.0 + Vec3::new(0.0, 10.0, 0.0));
			part.geometry = Geometry::Special { mesh_type, mesh: None, scale, offset: Vec3::ZERO };
			build(&Scene { parts: vec![Arc::new(part)], ..Default::default() }).unwrap()
		};
		let slab = Vec3::new(24.0, 4.0, 24.0);
		assert_eq!(at(&special(mesh_type::BRICK, slab, Vec3::ONE), Vec3::new(2.0, 6.0, 2.0)), 0.0, "a Brick fills its box");
		assert!(at(&special(mesh_type::BRICK, slab, Vec3::new(0.5, 1.0, 0.5)), Vec3::new(2.0, 6.0, 2.0)) > 0.5, "a Brick at Scale 0.5 fills half its part across");
		assert!(at(&special(mesh_type::CYLINDER, slab, Vec3::ONE), Vec3::new(2.0, 6.0, 2.0)) > 0.99, "a Cylinder 4 across along X");
		let wedge = special(mesh_type::WEDGE, Vec3::new(24.0, 12.0, 24.0), Vec3::ONE);
		assert!(at(&wedge, Vec3::new(2.0, 2.0, 6.0)) < at(&wedge, Vec3::new(2.0, 2.0, -10.0)), "a Wedge rises towards +Z");
		let head = special(mesh_type::HEAD, slab, Vec3::ONE);
		assert_eq!(at(&head, Vec3::new(2.0, 6.0, 2.0)), 0.0, "a Head closes the floor under its middle");
		let block_roof = build(&Scene { parts: vec![Arc::new(block(Vec3::new(-12.0, 8.0, -12.0), Vec3::new(12.0, 12.0, 12.0)))], ..Default::default() }).unwrap();
		let open = |grid: &LightGrid| grid.values.iter().map(|&value| value as u32).sum::<u32>();
		assert!(open(&head) > open(&block_roof), "a Head's disc leaves its box's corners open");
	}

	/// The grid's sun read as a surface reads it (shaders/shadow.wgsl `light_grid_sun`): trilinear between voxel
	/// centres, 1 outside the grid.
	fn sun_read(grid: &LightGrid, point: Vec3) -> f32 {
		let sun = grid.sun.as_ref().expect("a sun channel");
		let [nx, ny, nz] = grid.dims;
		let u = (point - grid.origin) / VOXEL - Vec3::splat(0.5);
		let base = u.floor();
		let f = u - base;
		let mut total = 0.0;
		for corner in 0..8 {
			let offset = Vec3::new((corner & 1) as f32, ((corner >> 1) & 1) as f32, ((corner >> 2) & 1) as f32);
			let weight = (0..3).map(|axis| if offset[axis] > 0.5 { f[axis] } else { 1.0 - f[axis] }).product::<f32>();
			let v = base + offset;
			let value = if v.min_element() < 0.0 || v.x >= nx as f32 || v.y >= ny as f32 || v.z >= nz as f32 {
				1.0
			} else {
				sun[v.x as usize + nx * (v.y as usize + ny * v.z as usize)] as f32 / 255.0
			};
			total += weight * value;
		}
		total
	}

	/// The sun's light through the grid (render::lightgrid propagate_sun): a 48 x 1 x 48 roof 16 studs up, the sun 46.7
	/// degrees up towards -X (ClockTime 14.667 at the default latitude). The voxels under the roof's middle are in its
	/// shade, those under its edge towards the sun lighter than under the edge away from it, and past that edge the shade
	/// goes on (the light-grid fixture's "roof" at graphics quality 1 in the engine: offset along the sun), where the sky's
	/// visibility is closed under all of it. The channel is there whether the scene draws the shadow maps or not (past
	/// their reach the client shades the sun by it at every level).
	#[test]
	fn the_grid_passes_the_sun_along_its_direction() {
		let roof = block(Vec3::new(-24.0, 16.0, -24.0), Vec3::new(24.0, 17.0, 24.0));
		let mut scene = Scene { parts: vec![Arc::new(roof)], ..Default::default() };
		(scene.environment.clock_time, scene.environment.geographic_latitude) = (14.667, 41.733);
		let with_maps = build(&scene).unwrap().sun.expect("a sun channel with the shadow maps too");
		scene.environment.sun_shadow_maps = false;
		let grid = build(&scene).unwrap();
		assert_eq!(grid.sun.as_ref(), Some(&with_maps), "the same channel without the maps");
		// the voxels of the layer under the roof's (8 to 12)
		let sun = |x: f32| {
			let v = ((Vec3::new(x, 10.0, 2.0) - grid.origin) / VOXEL).floor();
			let [nx, ny, _] = grid.dims;
			grid.sun.as_ref().expect("a sun channel")[v.x as usize + nx * (v.y as usize + ny * v.z as usize)] as f32 / 255.0
		};
		assert_eq!(at(&grid, Vec3::new(14.0, 10.0, 2.0)), 0.0, "the sky closed");
		assert!(sun(0.0) < 0.05, "under the roof's middle: {}", sun(0.0));
		assert!(sun(-22.0) > sun(22.0) + 0.4, "the edge towards the sun lighter: {} against {}", sun(-22.0), sun(22.0));
		assert!(sun(26.0) < 0.5, "past the edge away from the sun, shaded: {}", sun(26.0));
		assert!(sun(-30.0) > 0.99, "past the edge towards the sun, lit: {}", sun(-30.0));
	}

	/// The Roblox client's voxel sun round occupied voxels (0.747, graphics quality 5, fixtures/quality-levels.luau, the sun
	/// 26 degrees up), read 6 studs along the normal as a surface reads it: a block one layer tall on a floor leaves the
	/// floor beside it in the sun (`sunfield`: 1.00 from 2 studs past it; P23's sweep across the layers 0.73), a block two
	/// layers tall shades it (0.34, 0.47, 0.58 at 2, 4 and 6 studs past it); a 4 x 4 bar 16 studs up casts a shadow that
	/// leaves it nearly level and sinks a stud for every four along X (`sunslice` a1: 0.61 ten studs past the bar at its
	/// height, the sweep 0.85), and under a sun 60 degrees up towards +Z falls straight down, sharp.
	#[test]
	fn a_low_sun_crosses_the_layers() {
		let floor = || block(Vec3::new(-60.0, -1.0, -60.0), Vec3::new(60.0, 0.0, 60.0));
		let low = |parts: Vec<Part>| {
			let mut scene = Scene { parts: parts.into_iter().map(Arc::new).collect(), ..Default::default() };
			(scene.environment.clock_time, scene.environment.geographic_latitude) = (16.2, 38.0);
			scene
		};
		let scene = low(vec![floor(), block(Vec3::new(8.0, 0.0, 8.0), Vec3::new(12.0, 4.0, 12.0)), block(Vec3::new(-24.0, 0.0, -24.0), Vec3::new(-16.0, 8.0, -16.0))]);
		let sun = grid_sun(&scene).unwrap();
		assert!(sun.x.abs() > sun.y, "the sun is low: {sun}");
		let grid = build(&scene).unwrap();
		// along the sun's bearing from each block's far side, the floor read 6 studs up
		let bearing = Vec3::new(-sun.x, 0.0, -sun.z).normalize();
		let past = |middle: Vec3, half: f32, distance: f32| sun_read(&grid, middle + bearing * (half * (bearing.x.abs() + bearing.z.abs()) + distance) + Vec3::Y * 6.0);
		for distance in [2.0, 4.0, 8.0] {
			let beside = past(Vec3::new(10.0, 0.0, 10.0), 2.0, distance);
			assert!(beside > 0.98, "a block one layer tall, {distance} studs past it: {beside}");
		}
		let (two, six) = (past(Vec3::new(-20.0, 0.0, -20.0), 4.0, 2.0), past(Vec3::new(-20.0, 0.0, -20.0), 4.0, 6.0));
		assert!(two > 0.2 && two < 0.45 && six > two + 0.15 && six < 0.75, "a block two layers tall: {two} 2 studs past, {six} 6");
		// the bar: x 0 to 4, 16 to 20 up, 32 studs along Z
		let scene = low(vec![floor(), block(Vec3::new(0.0, 16.0, -16.0), Vec3::new(4.0, 20.0, 16.0))]);
		let grid = build(&scene).unwrap();
		let level = sun_read(&grid, Vec3::new(14.0, 18.0, 0.0));
		assert!(level > 0.5 && level < 0.7, "ten studs past the bar at its height: {level}");
		let mut scene = scene;
		(scene.environment.clock_time, scene.environment.geographic_latitude) = (12.0, 53.5);
		let grid = build(&scene).unwrap();
		let (under, beside) = (sun_read(&grid, Vec3::new(2.0, 8.0, 0.0)), sun_read(&grid, Vec3::new(6.0, 8.0, 0.0)));
		assert!(under < 0.1 && beside > 0.95, "the sun 60 degrees up: under the bar {under}, a stud past its side {beside}");
	}

	/// An upright sheet fills the voxel its top edge stands in by its whole share for the sun (`sunfield`, `sunslice`: walls
	/// 8 x 8 and 0.2, 1 and 2 thick on a floor shade the faces turned from the sun behind them alike, 0.19 / 0.29 / 0.41 /
	/// 0.59 of the light without the grid 1 / 3 / 5 / 7 studs up): 6 studs behind a 0.2-stud sheet 0.31 / 0.53 of the
	/// sun 5 / 7 studs up, with the sky's two thirds in its top voxel 0.47 / 0.67. The sky's visibility keeps its two
	/// thirds (an_upright_sheet_fills_part_of_its_voxels).
	#[test]
	fn an_upright_sheet_takes_the_sun_whole_where_its_top_stands() {
		let mut scene = Scene { parts: vec![Arc::new(block(Vec3::new(-60.0, -1.0, -60.0), Vec3::new(60.0, 0.0, 60.0))), Arc::new(block(Vec3::new(1.9, 0.0, -12.0), Vec3::new(2.1, 8.0, 12.0)))], ..Default::default() };
		(scene.environment.clock_time, scene.environment.geographic_latitude) = (16.2, 38.0);
		let grid = build(&scene).unwrap();
		let behind = |height: f32| sun_read(&grid, Vec3::new(8.1, height, 0.0));
		assert!(behind(5.0) < 0.36 && behind(7.0) < 0.6, "behind the sheet 5 and 7 studs up: {} {}", behind(5.0), behind(7.0));
		assert!(behind(1.0) < behind(5.0) && behind(5.0) < behind(7.0));
	}

	#[test]
	fn propagation_matches_the_plain_loop() {
		let dims = [7, 5, 6];
		let [nx, ny, nz] = dims;
		let mut seed = 7u32;
		let transmission: Vec<f32> = (0..nx * ny * nz)
			.map(|_| {
				seed ^= seed << 13;
				seed ^= seed >> 17;
				seed ^= seed << 5;
				(seed % 1000) as f32 / 999.0
			})
			.collect();
		let mut expected = vec![255u8; nx * ny * nz];
		let mut entering = vec![1.0f32; nx * nz];
		for y in (0..ny).rev() {
			if y + 1 < ny {
				let passed: Vec<f32> = (0..nx * nz).map(|i| entering[i] * transmission[i + nx * nz * (y + 1)]).collect();
				for z in 0..nz {
					for x in 0..nx {
						let mut sum = 0.0;
						for dz in -1i32..=1 {
							for dx in -1i32..=1 {
								if dx == 0 && dz == 0 {
									continue;
								}
								let (sx, sz) = (x as i32 + dx, z as i32 + dz);
								sum += if sx < 0 || sz < 0 || sx >= nx as i32 || sz >= nz as i32 { 1.0 } else { passed[sx as usize + nx * sz as usize] };
							}
						}
						entering[x + nx * z] = sum / 8.0;
					}
				}
			}
			for z in 0..nz {
				for x in 0..nx {
					expected[x + nx * (y + ny * z)] = ((1.0 - (1.0 - entering[x + nx * z].clamp(0.0, 1.0)).powi(4)) * 255.0).round() as u8;
				}
			}
		}
		assert_eq!(propagate(&transmission, dims, &ChunkFloors::none(dims[1]), None), expected);
	}

	#[test]
	fn separated_sky_changes_stop_at_an_opaque_layer() {
		// Move light on both sides of word boundaries and at the two grid edges.
		let dims = [193, 24, 49];
		let [nx, ny, nz] = dims;
		let plane = nx * nz;
		let floors = chunk_floors(Vec3::ZERO, dims);
		let mut transmission = vec![1.0; plane * ny];
		transmission[plane * 18..plane * 19].fill(0.0);
		let mut entering = vec![0.0; plane * ny];
		let mut values = propagate(&transmission, dims, &floors, Some(&mut entering));
		let changed = [(64, 21, 0), (0, 23, 0), (63, 23, 7), (127, 23, 33), (192, 23, 48)];
		let through = changed.map(|(x, y, z)| (x + nx * z + plane * y) as u32);
		for fraction in [0.0, 0.999_99, 1.0] {
			for &v in &through {
				transmission[v as usize] = fraction;
			}
			let mut reference = entering.clone();
			let mut bytes = values.clone();
			let mut previous = Change::NONE;
			update_sky_rectangle(&through, &mut reference, &transmission, &mut bytes, dims, &floors, &mut previous);
			let mut change = Change::NONE;
			let visited = update_sky(&through, &mut entering, &transmission, &mut values, dims, &floors, &mut change);
			assert_eq!(change, previous);
			assert_eq!(values, bytes);
			assert!(same_bits(&entering, &reference));
			assert!(visited < plane, "{visited} cells visited for five isolated changes");
		}
	}

	#[test]
	fn resident_grid_matches_fresh_after_edits() {
		let mut scene = Scene::default();
		let mut seed = 0x7124_a3b5u32;
		let mut random = || {
			seed ^= seed << 13;
			seed ^= seed >> 17;
			seed ^= seed << 5;
			seed
		};
		let special = |mesh_type| Geometry::Special { mesh_type, mesh: None, scale: Vec3::ONE, offset: Vec3::ZERO };
		let kinds = [
			Geometry::Block,
			Geometry::Ball,
			Geometry::Cylinder,
			Geometry::Wedge,
			Geometry::CornerWedge,
			special(mesh_type::HEAD),
			special(mesh_type::SPHERE),
		];
		let floor = block(Vec3::new(-24.0, -1.0, -24.0), Vec3::new(24.0, 0.0, 24.0));
		let pillar = block(Vec3::new(-1.0, 0.0, -1.0), Vec3::new(1.0, 36.0, 1.0));
		scene.parts.extend([Arc::new(floor), Arc::new(pillar)]);
		for i in 0..28 {
			let mut part = block(Vec3::ZERO, Vec3::new(8.0, 12.0, 8.0));
			part.geometry = kinds[i % kinds.len()].clone();
			if i == 7 || i == 14 {
				part.size.x = 0.25;
				if i == 14 {
					part.cframe.matrix3 = glam::Mat3A::from_rotation_z(0.25);
				}
			}
			part.transparency = (random() % 100) as f32 * 0.01;
			scene.parts.push(Arc::new(part));
		}
		let day = Some(Vec3::new(0.31, 0.73, -0.5).normalize());
		let mut grid = build_from(&scene, None, true, day).unwrap();
		grid.check(&scene, day);
		let mut sun = day;
		for step in 0..150 {
			let pos = 2 + random() as usize % (scene.parts.len() - 2);
			match step % 15 {
				0..=2 => {
					let part = Arc::make_mut(&mut scene.parts[pos]);
					part.cframe.translation.x = (random() % 51) as f32 * 0.25 - 6.0;
					part.cframe.matrix3 = glam::Mat3A::from_rotation_y(step as f32 * 0.13);
				}
				3 => {
					Arc::make_mut(&mut scene.parts[pos]).size.y = (random() % 22) as f32 + 0.125;
				}
				4 | 5 => {
					Arc::make_mut(&mut scene.parts[pos]).transparency = if step % 15 == 4 { 1.0 } else { 0.33 };
				}
				6 => {
					let part = Arc::make_mut(&mut scene.parts[pos]);
					part.cast_shadow = !part.cast_shadow;
				}
				7 => {
					scene.parts.insert(pos, Arc::new(block(Vec3::ZERO, Vec3::splat(4.0))));
				}
				8 => {
					scene.parts.swap(2, pos);
				}
				9 => {
					scene.parts.remove(pos);
				}
				10 | 11 => {
					Arc::make_mut(&mut scene.parts[1]).cframe.translation.x = if step % 15 == 10 { 39.0 } else { 0.0 };
				}
				12 => sun = None,
				13 => sun = Some(Vec3::new(-0.2, 0.15, 0.45).normalize()),
				_ => sun = day,
			}
			let mut patches = Patches::default();
			grid = build_live(&scene, Some(grid), sun, &mut patches).unwrap();
			if matches!(step % 15, 7..=9) {
				assert_ne!(grid.change, Change::Anew, "a count or order change rebuilt the grid");
			}
			grid.check(&scene, sun);
		}
	}

	#[test]
	fn resident_grid_texture_survives_another_scene_and_a_quiet_clip() {
		use crate::render::{gpu::Gpu, reuse::Reuse, resident_grid};
		let gpu = Gpu::new().expect("GPU or software adapter");
		let reuse = Reuse::default();
		let mut scene = Scene::default();
		let floor = block(Vec3::new(-100.0, -1.0, -12.0), Vec3::new(100.0, 0.0, 12.0));
		let roof = block(Vec3::new(-86.0, 12.0, -6.0), Vec3::new(-78.0, 16.0, 6.0));
		let mut other = Scene::default();
		other.parts.push(Arc::new(roof.clone()));
		scene.parts.extend([Arc::new(floor), Arc::new(roof.clone())]);
		let sun = Some(Vec3::new(0.5, 0.8, 0.1).normalize());
		let mut live = None;
		let mut previous: Option<(Arc<crate::render::prepared::PreparedGrid>, Vec<u8>)> = None;
		for step in 0..8 {
			match step {
				1 => {
					let lease = reuse.lease(&gpu);
					let _other = resident_grid(&gpu, &lease, &other, None, None).unwrap();
					if std::env::var_os("R_OBJECT_TEST_GRID_EXPIRY").is_some() {
						std::thread::sleep(std::time::Duration::from_secs(31));
					}
				}
				2 => scene.parts.push(Arc::new(roof.clone())),
				3 => Arc::make_mut(&mut scene.parts[2]).cframe.translation.x += 164.0,
				4 => {
					Arc::make_mut(&mut scene.parts[1]).transparency = 0.5;
					Arc::make_mut(&mut scene.parts[2]).transparency = 0.25;
				}
				5 => scene.parts.swap(1, 2),
				6 => {
					scene.parts.remove(1);
				}
				_ => {}
			}
			let sun = if step == 7 { None } else { sun };
			let lease = reuse.lease(&gpu);
			let next = resident_grid(&gpu, &lease, &scene, sun, live).unwrap();
			let fresh = resident_grid(&gpu, &lease, &scene, sun, None).unwrap();
			let read = crate::render::reuse::read_grid;
			let actual = read(&gpu, &next.drawn.texture);
			assert_eq!(actual, read(&gpu, &fresh.drawn.texture));
			if let Some((old, bytes)) = previous.take() {
				assert_eq!(read(&gpu, &old.texture), bytes);
				if step == 1 {
					assert!(Arc::ptr_eq(&old, &next.drawn));
				}
			}
			previous = Some((next.drawn.clone(), actual));
			live = Some(next);
		}
	}

	#[test]
	fn updates_match_a_grid_built_anew() {
		let mut seed = 99u32;
		let mut random = move || {
			seed ^= seed << 13;
			seed ^= seed >> 17;
			seed ^= seed << 5;
			seed as f32 / u32::MAX as f32
		};
		// a floor and a tall pillar fix the grid's frame; blocks (some turned, some see-through),
		// balls, cylinders and wedges over it share voxels whole and in part
		let mut parts = vec![block(Vec3::new(-64.0, -1.0, -64.0), Vec3::new(64.0, 0.0, 64.0)), block(Vec3::new(-2.0, 0.0, -2.0), Vec3::new(2.0, 60.0, 2.0))];
		for index in 0..60 {
			let position = Vec3::new(random() * 100.0 - 50.0, random() * 40.0, random() * 100.0 - 50.0);
			let size = Vec3::new(0.5 + random() * 9.0, 0.5 + random() * 5.0, 0.5 + random() * 9.0);
			let mut part = block(position, position + size);
			part.geometry = [Geometry::Block, Geometry::Ball, Geometry::Cylinder, Geometry::Wedge, Geometry::Block][index % 5].clone();
			if index % 3 == 0 {
				part.cframe = Affine3A::from_rotation_translation(glam::Quat::from_rotation_y(random() * 6.0), part.cframe.translation.into());
			}
			if index % 4 == 0 {
				part.transparency = 0.5;
			}
			parts.push(part);
		}
		let mut scene = Scene { parts: parts.into_iter().map(Arc::new).collect(), ..Default::default() };
		let mut state = build_from(&scene, None, true, grid_sun(&scene)).unwrap();
		let mut updated = 0;
		for step in 0..40 {
			// limbs swinging: a few parts move a little, turn, fade or stop filling (CastShadow)
			for index in [2 + step % 7, 9, 20 + step % 11, 33] {
				let part = Arc::make_mut(&mut scene.parts[index]);
				part.cframe.translation += glam::Vec3A::new(random() * 3.0 - 1.5, random() * 2.0 - 1.0, random() * 3.0 - 1.5);
				if step % 3 == 0 {
					part.cframe.matrix3 = glam::Mat3A::from_rotation_y(random() * 6.0) * part.cframe.matrix3;
				}
				if step % 5 == 0 {
					part.transparency = random();
				}
			}
			if step % 10 == 9 {
				let part = Arc::make_mut(&mut scene.parts[40]);
				part.cast_shadow = !part.cast_shadow;
			}
			let expected = build(&scene).unwrap();
			let fillers = filler_count(&scene);
			let previous = Some(state).filter(|state| state.fillers() == fillers);
			updated += usize::from(previous.as_ref().is_some_and(|previous| previous.origin == expected.origin && previous.dims == expected.dims));
			state = build_from(&scene, previous, true, grid_sun(&scene)).unwrap();
			assert_eq!((state.origin, state.dims), (expected.origin, expected.dims), "step {step}");
			assert!(state.values == expected.values, "step {step}: {} voxels differ", state.values.iter().zip(&expected.values).filter(|(a, b)| a != b).count());
		}
		assert!(updated >= 15, "only {updated} steps updated a kept grid");
	}

	/// How many grids came from a kept one ([`update`]).
	pub(super) static UPDATES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

	/// Parts of every kind the grid fills, moved, turned, resized, faded, parked on top of one another, taken
	/// out and put back at random: each grid updated from the one before is the grid built anew, voxel for
	/// voxel, the sky's light and the sun's.
	#[test]
	fn random_moves_removals_and_overlaps_update_to_the_grid_built_anew() {
		let mut seed = 0x2b5f_91c3u32;
		let mut random = move || {
			seed ^= seed << 13;
			seed ^= seed >> 17;
			seed ^= seed << 5;
			seed as f32 / u32::MAX as f32
		};
		let kinds = [Geometry::Block, Geometry::Ball, Geometry::Cylinder, Geometry::Wedge, Geometry::CornerWedge];
		// a floor and a tall pillar fix the grid's frame
		let mut parts = vec![block(Vec3::new(-72.0, -1.0, -72.0), Vec3::new(72.0, 0.0, 72.0)), block(Vec3::new(-2.0, 0.0, -2.0), Vec3::new(2.0, 68.0, 2.0))];
		for index in 0..90 {
			let position = Vec3::new(random() * 110.0 - 55.0, random() * 44.0, random() * 110.0 - 55.0);
			// (some big enough to hold whole voxels, some thin upright sheets)
			let size = match index % 6 {
				0 => Vec3::new(10.0 + random() * 14.0, 10.0 + random() * 14.0, 10.0 + random() * 14.0),
				1 => Vec3::new(0.5, 4.0 + random() * 8.0, 4.0 + random() * 12.0),
				_ => Vec3::new(0.5 + random() * 9.0, 0.5 + random() * 5.0, 0.5 + random() * 9.0),
			};
			let mut part = block(position, position + size);
			part.geometry = if index % 6 == 1 { Geometry::Block } else { kinds[index % kinds.len()].clone() };
			if index % 3 == 0 {
				part.cframe = Affine3A::from_rotation_translation(glam::Quat::from_euler(glam::EulerRot::YXZ, random() * 6.0, random() * 2.0 - 1.0, 0.0), part.cframe.translation.into());
			}
			if index % 4 == 0 {
				part.transparency = 0.25 + random() * 0.5;
			}
			parts.push(part);
		}
		let count = parts.len();
		let mut scene = Scene { parts: parts.into_iter().map(Arc::new).collect(), ..Default::default() };
		(scene.environment.clock_time, scene.environment.geographic_latitude) = (15.0, 30.0);
		let sun = grid_sun(&scene);
		assert!(sun.is_some(), "the sun is up");
		let mut state = build_from(&scene, None, true, sun).unwrap();
		let before = UPDATES.load(std::sync::atomic::Ordering::Relaxed);
		let (mut kept, mut changed_steps) = (0, 0);
		for step in 0..60 {
			let moved = 1 + (random() * 5.0) as usize;
			for _ in 0..moved {
				let index = 2 + (random() * (count - 2) as f32) as usize % (count - 2);
				let other = 2 + (random() * (count - 2) as f32) as usize % (count - 2);
				let onto = scene.parts[other].cframe.translation;
				let part = Arc::make_mut(&mut scene.parts[index]);
				match (random() * 7.0) as u32 {
					// a small move, a far one, onto another part, a turn, another size, a fade
					0 | 1 => part.cframe.translation += glam::Vec3A::new(random() * 4.0 - 2.0, random() * 3.0 - 1.5, random() * 4.0 - 2.0),
					2 => part.cframe.translation = glam::Vec3A::new(random() * 110.0 - 55.0, random() * 44.0, random() * 110.0 - 55.0),
					3 => part.cframe.translation = onto + glam::Vec3A::new(random() - 0.5, random() - 0.5, random() - 0.5),
					4 => part.cframe.matrix3 = glam::Mat3A::from_quat(glam::Quat::from_euler(glam::EulerRot::YXZ, random() * 6.0, random() * 2.0 - 1.0, random() - 0.5)) * part.cframe.matrix3,
					5 => part.size = (part.size * (0.6 + random() * 0.9)).max(Vec3::splat(0.3)),
					_ => part.transparency = (random() * 1.2 - 0.1).clamp(0.0, 0.95),
				}
			}
			// taken out and put back: as many fillers stay only while its place is kept by leaving the grid whole
			if step % 9 == 4 {
				let part = Arc::make_mut(&mut scene.parts[10 + step % 30]);
				part.cast_shadow = !part.cast_shadow;
			}
			let anew = build_from(&scene, None, false, sun).unwrap();
			let fillers = filler_count(&scene);
			let (values_before, sun_before) = (state.values.clone(), state.sun.clone());
			let previous = Some(state).filter(|state| state.fillers() == fillers && state.origin == anew.origin && state.dims == anew.dims);
			kept += usize::from(previous.is_some());
			let updating = previous.is_some();
			state = build_from(&scene, previous, true, sun).unwrap();
			assert_eq!((state.origin, state.dims), (anew.origin, anew.dims), "step {step}");
			assert!(state.values == anew.values, "step {step}: the sky's light differs in {} voxels", state.values.iter().zip(&anew.values).filter(|(a, b)| a != b).count());
			assert!(state.sun == anew.sun, "step {step}: the sun's light differs");
			// every voxel whose values changed lies in the change it reports
			if updating {
				changed_steps += usize::from(!state.change.none());
				within(&state, &values_before, sun_before.as_deref(), step);
			}
			// and what it keeps for the next update is what a grid built anew keeps
			let whole = build_from(&scene, None, true, sun).unwrap();
			let (kept_detail, whole_detail) = (state.detail.as_ref().unwrap(), whole.detail.as_ref().unwrap());
			assert!(kept_detail.transmission.iter().map(|value| value.to_bits()).eq(whole_detail.transmission.iter().map(|value| value.to_bits())), "step {step}: the kept transmissions differ");
			assert!(kept_detail.entering.iter().map(|value| value.to_bits()).eq(whole_detail.entering.iter().map(|value| value.to_bits())), "step {step}: the kept entering light differs");
			assert!(kept_detail.filled == whole_detail.filled, "step {step}: the kept voxel lists differ");
			let (kept_sun, whole_sun) = (kept_detail.sun.as_ref().unwrap(), whole_detail.sun.as_ref().unwrap());
			assert!(kept_sun.light.iter().map(|value| value.to_bits()).eq(whole_sun.light.iter().map(|value| value.to_bits())), "step {step}: the kept sun light differs");
			let (kept_own, whole_own) = (kept_sun.own.as_ref().expect("sheets: the sun's own transmissions"), whole_sun.own.as_ref().unwrap());
			assert!(kept_own.transmission.iter().map(|value| value.to_bits()).eq(whole_own.transmission.iter().map(|value| value.to_bits())), "step {step}: the sun's kept transmissions differ");
			assert!(kept_own.sheets == whole_own.sheets, "step {step}: the sheets' kept voxel lists for the sun differ");
		}
		let updates = UPDATES.load(std::sync::atomic::Ordering::Relaxed) - before;
		assert!(kept >= 40 && updates >= 30, "{kept} steps had a grid to update, {updates} updates ran");
		assert!(changed_steps >= 20, "only {changed_steps} updates changed a voxel");
	}

	/// Every voxel whose sky or sun value differs from the grid's before an update lies in the change it reports.
	fn within(state: &GridState, values: &[u8], sun: Option<&[u8]>, step: usize) {
		let [nx, ny, _] = state.dims;
		let differs = |index: usize| values[index] != state.values[index] || sun.zip(state.sun.as_deref()).is_some_and(|(before, now)| before[index] != now[index]) || sun.is_some() != state.sun.is_some();
		for index in (0..values.len()).filter(|&index| differs(index)) {
			let (x, y, z) = (index % nx, index / nx % ny, index / (nx * ny));
			match state.change {
				Change::Anew => {}
				Change::Within { min, max } => assert!((0..3).all(|axis| (min[axis]..max[axis]).contains(&[x, y, z][axis])), "step {step}: voxel {:?} changed outside {:?}..{:?}", [x, y, z], min, max),
			}
		}
	}

	/// The sun's light propagated again where transmissions changed ([`propagate_sun_again`]) is the light propagated
	/// anew, bit for bit, under suns from every side, whatever changed: a voxel, many, none, a transmission set to what
	/// it was.
	#[test]
	fn the_sun_propagated_again_is_the_sun_propagated_anew() {
		let mut seed = 0x9e37_79b9u32;
		let mut random = move || {
			seed ^= seed << 13;
			seed ^= seed >> 17;
			seed ^= seed << 5;
			seed as f32 / u32::MAX as f32
		};
		let dims = [9, 6, 7];
		let count = dims[0] * dims[1] * dims[2];
		let mut transmission: Vec<f32> = (0..count).map(|_| if random() < 0.6 { 1.0 } else { random() }).collect();
		let suns = [Vec3::new(0.4, 0.8, 0.3), Vec3::new(-0.5, 0.7, 0.2), Vec3::new(0.3, 0.9, -0.6), Vec3::new(-0.2, 0.5, -0.8), Vec3::new(0.0, 1.0, 0.0), Vec3::new(0.6, -0.3, 0.1)];
		for (round, sun) in suns.into_iter().enumerate() {
			let sun = sun.normalize();
			let mut light = vec![0.0f32; count];
			let mut values = propagate_sun(&transmission, dims, sun, Some(&mut light));
			for step in 0..40 {
				let changes = [0, 1, 1, 2, 5, 30][(random() * 6.0) as usize % 6];
				let mut through = Vec::new();
				for _ in 0..changes {
					let voxel = (random() * count as f32) as usize % count;
					let old = transmission[voxel];
					transmission[voxel] = match (random() * 4.0) as u32 {
						0 => 1.0,
						1 => 0.0,
						2 => old,
						_ => random(),
					};
					if transmission[voxel].to_bits() != old.to_bits() && !through.contains(&(voxel as u32)) {
						through.push(voxel as u32);
					}
				}
				let before = values.clone();
				let mut change = Change::NONE;
				propagate_sun_again(&transmission, &through, &mut light, &mut values, dims, sun, &mut change);
				let mut fresh = vec![0.0f32; count];
				let anew = propagate_sun(&transmission, dims, sun, Some(&mut fresh));
				assert!(values == anew, "sun {round} step {step}: {} values differ", values.iter().zip(&anew).filter(|(a, b)| a != b).count());
				assert!(light.iter().map(|value| value.to_bits()).eq(fresh.iter().map(|value| value.to_bits())), "sun {round} step {step}: the kept light differs");
				let state = GridState { origin: Vec3::ZERO, dims, values: values.clone(), sun: None, change, fillers: 0, detail: None };
				within(&state, &before, None, step);
				assert_eq!(change.none(), before == values, "sun {round} step {step}");
			}
		}
	}

	/// A part moved within the voxels it fills (a block shifted inside its layer) leaves every voxel as it was: the
	/// update says nothing changed, and the grid is the one built anew.
	#[test]
	fn a_move_that_fills_the_same_voxels_changes_nothing() {
		let mut scene = Scene { parts: vec![Arc::new(block(Vec3::new(-40.0, -1.0, -40.0), Vec3::new(40.0, 0.0, 40.0))), Arc::new(block(Vec3::new(0.0, 9.0, 0.0), Vec3::new(8.0, 10.0, 8.0))), Arc::new(block(Vec3::new(30.0, 0.0, 30.0), Vec3::new(32.0, 40.0, 32.0)))], ..Default::default() };
		(scene.environment.clock_time, scene.environment.geographic_latitude) = (15.0, 30.0);
		let sun = grid_sun(&scene);
		assert!(sun.is_some(), "the sun is up");
		let first = build_from(&scene, None, true, sun).unwrap();
		assert_eq!(first.change, Change::Anew);
		Arc::make_mut(&mut scene.parts[1]).cframe.translation.y += 1.5;
		let updated = build_from(&scene, Some(first), true, sun).unwrap();
		assert!(updated.change.none(), "{:?}", updated.change);
		let anew = build_from(&scene, None, false, sun).unwrap();
		assert!(updated.values == anew.values && updated.sun == anew.sun);
		// then moved into the next layer: those voxels change
		Arc::make_mut(&mut scene.parts[1]).cframe.translation.y += 4.0;
		let (values, before_sun) = (updated.values.clone(), updated.sun.clone());
		let moved = build_from(&scene, Some(updated), true, sun).unwrap();
		assert!(!moved.change.none() && moved.change != Change::Anew, "{:?}", moved.change);
		within(&moved, &values, before_sun.as_deref(), 0);
		let anew = build_from(&scene, None, false, sun).unwrap();
		assert!(moved.values == anew.values && moved.sun == anew.sun);
	}

	/// The volume shapes' whole voxels ([`Filler::whole`]) are what the points count ([`Filler::sampled`]):
	/// every voxel of random balls, ellipsoids, cylinders, wedges and corner wedges, turned and not.
	#[test]
	fn whole_voxels_of_volume_shapes_match_the_sampled_ones() {
		let mut seed = 0x7f4a_7c15u32;
		let mut random = move || {
			seed ^= seed << 13;
			seed ^= seed >> 17;
			seed ^= seed << 5;
			seed as f32 / u32::MAX as f32
		};
		let (mut inside_count, mut outside_count, mut mixed) = (0, 0, 0);
		for index in 0..400 {
			let (shape, factor) = [(Shape::Ball, 0.79), (Shape::Ellipsoid, 0.89), (Shape::Cylinder, 0.93), (Shape::Wedge, 1.0), (Shape::CornerWedge, 1.0)][index % 5];
			let size = Vec3::new(1.0 + random() * 40.0, 1.0 + random() * 40.0, 1.0 + random() * 40.0);
			let position = Vec3::new(random() * 400.0 - 200.0, random() * 100.0, random() * 400.0 - 200.0);
			let mut part = block(position - size * 0.5, position + size * 0.5);
			match index % 4 {
				// (unturned, and by quarter turns: faces and slopes through the voxels' corners; then any turn)
				0 => part.cframe.translation = ((position / VOXEL).round() * VOXEL).into(),
				1 => part.cframe.matrix3 = glam::Mat3A::from_rotation_y(std::f32::consts::FRAC_PI_2 * (index / 4 % 4) as f32),
				_ => part.cframe.matrix3 = glam::Mat3A::from_quat(glam::Quat::from_euler(glam::EulerRot::YXZ, random() * 6.0, random() * 3.0, random() * 3.0)),
			}
			if index % 4 == 0 {
				part.size = (size / VOXEL).ceil() * VOXEL * 2.0;
			}
			let filler = Filler::new(&part, Fill::Volume(shape, factor));
			let low = ((Vec3::from(filler.center - filler.extent) / VOXEL).floor() - Vec3::ONE) * VOXEL;
			let high = ((Vec3::from(filler.center + filler.extent) / VOXEL).ceil() + Vec3::ONE) * VOXEL;
			let mut y = low.y;
			while y < high.y {
				let mut z = low.z;
				while z < high.z {
					let mut x = low.x;
					while x < high.x {
						let corner = Vec3A::new(x, y, z);
						let sampled = filler.sampled(shape, factor, corner);
						match filler.whole(shape, corner) {
							Some(true) => {
								inside_count += 1;
								assert!(sampled.iter().all(|cell| cell.to_bits() == factor.to_bits()), "part {index}: a whole voxel at {corner} sampled {sampled:?}");
							}
							Some(false) => {
								outside_count += 1;
								assert!(sampled.iter().all(|cell| *cell == 0.0), "part {index}: a voxel past the box at {corner} sampled {sampled:?}");
							}
							None => mixed += 1,
						}
						assert!(filler.cells(corner, SHEET).iter().map(|cell| cell.to_bits()).eq(sampled.iter().map(|cell| cell.to_bits())), "part {index}: the voxel at {corner}");
						x += VOXEL;
					}
					z += VOXEL;
				}
				y += VOXEL;
			}
		}
		assert!(inside_count > 2000 && outside_count > 2000 && mixed > 2000, "{inside_count} whole voxels, {outside_count} past the box, {mixed} sampled");
	}

	/// A sparse update's cost on a place of many blocks: `cargo test --release lightgrid_update_cost -- --ignored --nocapture`
	#[test]
	#[ignore]
	fn lightgrid_update_cost() {
		let mut parts = vec![block(Vec3::new(-1024.0, -1.0, -1024.0), Vec3::new(1024.0, 0.0, 1024.0))];
		let mut seed = 12345u32;
		let mut random = move || {
			seed ^= seed << 13;
			seed ^= seed >> 17;
			seed ^= seed << 5;
			seed as f32 / u32::MAX as f32
		};
		for index in 0..30000 {
			let position = Vec3::new(random() * 1500.0 - 750.0, random() * 300.0, random() * 1500.0 - 750.0);
			let size = Vec3::new(1.0 + random() * 12.0, 1.0 + random() * 6.0, 1.0 + random() * 12.0);
			let mut part = block(position, position + size);
			part.cframe = Affine3A::from_rotation_translation(glam::Quat::from_rotation_y(random() * 6.0), part.cframe.translation.into());
			if index % 10 == 0 {
				part.geometry = [Geometry::Ball, Geometry::Cylinder, Geometry::Wedge][index / 10 % 3].clone();
				part.size *= 4.0;
			}
			parts.push(part);
		}
		let mut scene = Scene { parts: parts.into_iter().map(Arc::new).collect(), ..Default::default() };
		let start = std::time::Instant::now();
		let mut state = build_from(&scene, None, true, None).unwrap();
		eprintln!("{} parts: {:?} voxels built in {:.1} ms", scene.parts.len(), state.dims, start.elapsed().as_secs_f64() * 1000.0);
		// some parts' voxels combined again, asking every filler (as an update did) and those of the blocks: of the
		// three parts the updates below move, and of 300 parts (a wave of units walking)
		for moved in [vec![100usize, 5000, 20000], (0..300).map(|index| 50 + index * 97).collect()] {
			let fillers: Vec<Filler> = scene.parts.iter().filter_map(|part| fill(part).map(|fill| Filler::new(part, fill))).collect();
			let detail = state.detail.as_ref().unwrap();
			let top = tune().sheet;
			let every: Vec<u32> = (0..fillers.len() as u32).collect();
			let mut affected: Vec<u32> = moved.iter().flat_map(|&number| detail.filled[number].iter().map(|&(voxel, _)| voxel)).collect();
			affected.sort_unstable();
			affected.dedup();
			let mut by_every = Vec::new();
			let mut by_blocks = Vec::new();
			for _ in 0..9 {
				let start = std::time::Instant::now();
				let asked: Vec<f32> = affected.par_iter().map(|&voxel| voxel_transmission(voxel, &every, &fillers, &detail.filled, state.origin, state.dims, top)).collect();
				by_every.push(start.elapsed().as_secs_f64() * 1000.0);
				let start = std::time::Instant::now();
				let blocks = Blocks::new(&fillers, &detail.filled, state.origin, state.dims);
				let near: Vec<f32> = affected.par_iter().map(|&voxel| voxel_transmission(voxel, blocks.near(voxel), &fillers, &detail.filled, state.origin, state.dims, top)).collect();
				by_blocks.push(start.elapsed().as_secs_f64() * 1000.0);
				assert!(asked.iter().zip(&near).all(|(a, b)| a.to_bits() == b.to_bits()));
			}
			by_every.sort_by(f64::total_cmp);
			by_blocks.sort_by(f64::total_cmp);
			eprintln!("{} parts' {} voxels combined again: median {:.3} ms asking every filler, {:.3} ms by blocks (their index made each time)", moved.len(), affected.len(), by_every[4], by_blocks[4]);
		}
		let mut times = Vec::new();
		for step in 0..20 {
			for index in [100 + step * 37, 5000 + step * 91, 20000 + step * 13] {
				Arc::make_mut(&mut scene.parts[index]).cframe.translation += glam::Vec3A::new(1.5, 0.5, -1.0);
			}
			let start = std::time::Instant::now();
			state = build_from(&scene, Some(state), true, None).unwrap();
			times.push(start.elapsed().as_secs_f64() * 1000.0);
		}
		times.sort_by(f64::total_cmp);
		eprintln!("updates of 3 moved parts: median {:.2} ms, least {:.2} ms, most {:.2} ms", times[times.len() / 2], times[0], times[times.len() - 1]);
	}

	/// The build's cost on a place of many blocks: `cargo test --release lightgrid_cost -- --ignored --nocapture`
	#[test]
	#[ignore]
	fn lightgrid_cost() {
		let mut parts = vec![block(Vec3::new(-1024.0, -1.0, -1024.0), Vec3::new(1024.0, 0.0, 1024.0))];
		let mut seed = 12345u32;
		let mut random = move || {
			seed ^= seed << 13;
			seed ^= seed >> 17;
			seed ^= seed << 5;
			seed as f32 / u32::MAX as f32
		};
		for _ in 0..30000 {
			let position = Vec3::new(random() * 1500.0 - 750.0, random() * 300.0, random() * 1500.0 - 750.0);
			let size = Vec3::new(1.0 + random() * 12.0, 1.0 + random() * 6.0, 1.0 + random() * 12.0);
			let mut part = block(position, position + size);
			part.cframe = Affine3A::from_rotation_translation(glam::Quat::from_rotation_y(random() * 6.0), part.cframe.translation.into());
			parts.push(part);
		}
		let scene = Scene { parts: parts.into_iter().map(Arc::new).collect(), ..Default::default() };
		let start = std::time::Instant::now();
		let grid = build(&scene).unwrap();
		eprintln!("{} parts: {:?} voxels in {:.1} ms", scene.parts.len(), grid.dims, start.elapsed().as_secs_f64() * 1000.0);
	}

	/// A negatively scaled Sphere `SpecialMesh` uses `abs(Scale)` in Roblox, so its light-grid
	/// occlusion and cache key must match the positive-scale sphere (not collapse to zero).
	#[test]
	fn mirrored_sphere_special_mesh_fills_light_grid_like_positive_scale() {
		let make = |scale: Vec3| {
			let mut sphere = block(Vec3::new(-4.0, 2.0, -4.0), Vec3::new(4.0, 10.0, 4.0));
			sphere.geometry = Geometry::Special { mesh_type: mesh_type::SPHERE, mesh: None, scale, offset: Vec3::ZERO };
			Scene {
				parts: vec![Arc::new(block(Vec3::new(-24.0, -2.0, -24.0), Vec3::new(24.0, 0.0, 24.0))), Arc::new(sphere)],
				..Default::default()
			}
		};
		let pos = make(Vec3::new(1.0, 1.0, 1.0));
		let pos_grid = build(&pos).expect("positive sphere grid");
		let pos_key = key(&pos, grid_sun(&pos));
		let empty = Scene { parts: vec![pos.parts[0].clone()], ..Default::default() };
		let empty_grid = build(&empty).expect("floor-only grid");
		assert_ne!(pos_grid.values, empty_grid.values, "positive sphere must darken the light grid");

		for scale in [Vec3::new(-1.0, 1.0, 1.0), Vec3::new(1.0, -1.0, 1.0), Vec3::new(-1.0, -1.0, -1.0)] {
			let neg = make(scale);
			let neg_grid = build(&neg).expect("mirrored sphere grid");
			assert_eq!(key(&neg, grid_sun(&neg)), pos_key, "mirrored sphere {scale:?} must share light-grid key");
			assert_eq!((neg_grid.origin, neg_grid.dims, &neg_grid.values), (pos_grid.origin, pos_grid.dims, &pos_grid.values), "mirrored sphere {scale:?} must fill light grid identically to positive scale");
		}
	}

	/// The sun's light propagated a layer per thread is the plain sweep's, voxel for voxel and bit for bit, under suns
	/// from every side, with open voxels, closed ones and every share between.
	#[test]
	fn the_sun_propagated_by_layers_is_the_plain_sweep() {
		let mut seed = 0x2545_f491u32;
		let mut random = move || {
			seed ^= seed << 13;
			seed ^= seed >> 17;
			seed ^= seed << 5;
			seed as f32 / u32::MAX as f32
		};
		for dims in [[37, 9, 23], [5, 2, 41], [64, 17, 3], [1, 6, 1]] {
			let count = dims[0] * dims[1] * dims[2];
			let transmission: Vec<f32> = (0..count).map(|_| match (random() * 4.0) as u32 { 0 | 1 => 1.0, 2 => 0.0, _ => random() }).collect();
			for sun in [Vec3::new(0.4, 0.8, 0.3), Vec3::new(-0.5, 0.7, 0.2), Vec3::new(0.3, 0.9, -0.6), Vec3::new(-0.2, 0.5, -0.8), Vec3::Y, Vec3::new(0.6, -0.3, 0.1)] {
				let sun = sun.normalize();
				let (mut plain, mut layered) = (vec![0.0f32; count], vec![0.0f32; count]);
				let expected = propagate_sun(&transmission, dims, sun, Some(&mut plain));
				let plain_unkept = propagate_sun(&transmission, dims, sun, None);
				assert!(plain_unkept == expected, "{dims:?} {sun}: unkept plain sweep differs");
				let values = propagate_sun_layers(&transmission, dims, sun, Some(&mut layered));
				assert!(values == expected, "{dims:?} {sun}: {} values differ", values.iter().zip(&expected).filter(|(a, b)| a != b).count());
				assert!(plain.iter().map(|light| light.to_bits()).eq(layered.iter().map(|light| light.to_bits())), "{dims:?} {sun}: the kept light differs");
				let ring_values = propagate_sun_layers(&transmission, dims, sun, None);
				assert!(ring_values == expected, "{dims:?} {sun}: ring layered sweep differs in {} values", ring_values.iter().zip(&expected).filter(|(a, b)| a != b).count());
			}
		}
	}

	/// Layers under open voxels alone are passed over as the light entering them is 1: the visibility and the
	/// light kept for every layer are those of the plain loop, open layers on top, a closed one, open ones again.
	#[test]
	fn open_layers_propagate_as_the_plain_loop() {
		let mut seed = 11u32;
		let mut random = move || {
			seed ^= seed << 13;
			seed ^= seed >> 17;
			seed ^= seed << 5;
			(seed % 1000) as f32 / 999.0
		};
		for dims in [[9, 8, 7], [130, 4, 130]] {
			let [nx, ny, nz] = dims;
			for closed in [None, Some(ny - 1), Some(ny / 2), Some(0)] {
				let transmission: Vec<f32> = (0..nx * ny * nz).map(|voxel| if Some(voxel / (nx * nz)) <= closed && closed.is_some() { random() } else { 1.0 }).collect();
				let mut expected = vec![255u8; nx * ny * nz];
				let mut expected_kept = vec![0.0f32; nx * ny * nz];
				let mut entering = vec![1.0f32; nx * nz];
				for y in (0..ny).rev() {
					if y + 1 < ny {
						let passed: Vec<f32> = (0..nx * nz).map(|i| entering[i] * transmission[i + nx * nz * (y + 1)]).collect();
						let rows: Vec<f32> = (0..nx * nz)
							.map(|i| {
								let (x, z) = ((i % nx) as i32, (i / nx) as i32);
								let at = |sx: i32, sz: i32| if sx < 0 || sz < 0 || sx >= nx as i32 || sz >= nz as i32 { 1.0 } else { passed[sx as usize + nx * sz as usize] };
								let row = |sz: i32| if sz < 0 || sz >= nz as i32 { 3.0 } else { at(x - 1, sz) + at(x, sz) + at(x + 1, sz) };
								(row(z - 1) + row(z) + row(z + 1) - at(x, z)) / 8.0
							})
							.collect();
						entering = rows;
					}
					for z in 0..nz {
						for x in 0..nx {
							expected[x + nx * (y + ny * z)] = visibility(entering[x + nx * z]);
						}
					}
					expected_kept[nx * nz * y..nx * nz * (y + 1)].copy_from_slice(&entering);
				}
				let mut kept = vec![0.0f32; nx * ny * nz];
				assert_eq!(propagate(&transmission, dims, &ChunkFloors::none(dims[1]), Some(&mut kept)), expected, "{dims:?} closed from layer {closed:?}");
				assert_eq!(propagate(&transmission, dims, &ChunkFloors::none(dims[1]), None), expected, "{dims:?} unkept closed from layer {closed:?}");
				assert!(kept.iter().map(|light| light.to_bits()).eq(expected_kept.iter().map(|light| light.to_bits())), "{dims:?} closed from layer {closed:?}: the kept light differs");
			}
		}
	}

	/// A Roblox client propagates the sky's light chunk by chunk ([`ChunkFloors`]): beside a wall standing on a chunk side
	/// (z = 0) across a chunk floor (y = 0) the air under the floor is more open than its twin's 20 studs higher, where no
	/// floor cuts the wall (the scene board's `banding` wall, 80 x 40 studs, the client's band below y = 0), while above
	/// the floor the two are the same voxel for voxel; the same wall 30 studs from the side has no band (the board's
	/// `edges` walls); and under a roof standing on the floor (y 0..4) the layer below stays as closed as its twin's (the
	/// client's frames of the floor under it, by day and by night, identical).
	#[test]
	fn the_sky_crosses_a_chunk_floor_as_a_client_does() {
		let scene = |parts: Vec<Part>| Scene { parts: parts.into_iter().map(Arc::new).collect(), ..Default::default() };
		let at = |grid: &GridState, point: Vec3| {
			let v = ((point - grid.origin) / VOXEL).floor();
			let [nx, ny, _] = grid.dims;
			grid.values[v.x as usize + nx * (v.y as usize + ny * v.z as usize)]
		};
		let wall = |dy: f32, dz: f32| {
			build_from(&scene(vec![block(Vec3::new(-40.0, -14.0 + dy, -3.5 + dz), Vec3::new(40.0, 26.0 + dy, -2.5 + dz))]), None, false, None).unwrap()
		};
		let (low, high) = (wall(0.0, 0.0), wall(20.0, 0.0));
		for y in [2.0, 6.0, 14.0] {
			assert_eq!(at(&low, Vec3::new(1.0, y, 2.0)), at(&high, Vec3::new(1.0, y + 20.0, 2.0)), "above the floor, y {y}");
		}
		for y in [-2.0, -6.0] {
			let (under, twin) = (at(&low, Vec3::new(1.0, y, 2.0)), at(&high, Vec3::new(1.0, y + 20.0, 2.0)));
			assert!(under >= twin + 2, "y {y}: {under} beside the wall under the floor against its twin's {twin}");
		}
		let (low, high) = (wall(0.0, -28.0), wall(20.0, -28.0));
		for y in [2.0, -2.0, -6.0, -10.0] {
			assert_eq!(at(&low, Vec3::new(1.0, y, -26.0)), at(&high, Vec3::new(1.0, y + 20.0, -26.0)), "away from the chunk's side, y {y}");
		}
		let roof = |dy: f32| {
			build_from(&scene(vec![block(Vec3::new(-20.0, 1.5 + dy, -20.0), Vec3::new(20.0, 2.5 + dy, 20.0)), block(Vec3::new(-30.0, -13.0 + dy, -30.0), Vec3::new(30.0, -12.0 + dy, 30.0))]), None, false, None).unwrap()
		};
		let (low, high) = (roof(0.0), roof(20.0));
		for y in [-2.0, -6.0] {
			for (x, z) in [(1.0, 1.0), (-1.0, -1.0), (9.0, -13.0)] {
				assert_eq!(at(&low, Vec3::new(x, y, z)), at(&high, Vec3::new(x, y + 20.0, z)), "under the roof, ({x}, {y}, {z})");
			}
		}
	}

	/// A clip's grid moved with its fillers by whole chunks (so its chunk floors and sides cut it where they did:
	/// [`chunk_floors`]) fills the same voxels at its new place: built from the one before, it keeps what that one
	/// propagated (no voxel's values change), and is the grid built anew there. Moved by a voxel, a chunk floor or side
	/// cuts it elsewhere: it is propagated again, as the grid built anew there.
	#[test]
	fn a_grid_moved_with_its_fillers_keeps_what_it_propagated() {
		let place = |offset: Vec3| {
			let parts = [
				block(Vec3::new(-20.0, -1.0, -20.0), Vec3::new(20.0, 0.0, 20.0)),
				block(Vec3::new(-2.0, 0.0, -2.0), Vec3::new(2.0, 12.0, 2.0)),
				block(Vec3::new(4.5, 3.0, -6.0), Vec3::new(9.0, 3.5, 1.5)),
			];
			Scene { parts: parts.into_iter().map(|mut part| {
				part.cframe.translation += glam::Vec3A::from(offset);
				Arc::new(part)
			}).collect(), ..Default::default() }
		};
		for sun_up in [true, false] {
			let first = place(Vec3::ZERO);
			let sun = |scene: &Scene| if sun_up { grid_sun(scene) } else { None };
			let mut state = build_from(&first, None, true, sun(&first)).unwrap();
			for (step, offset) in [Vec3::new(128.0, 0.0, 0.0), Vec3::new(128.0, 64.0, -128.0), Vec3::new(-256.0, 64.0, 128.0), Vec3::new(-256.0, 68.0, 128.0)].into_iter().enumerate() {
				let moved = place(offset);
				let expected = build_from(&moved, None, true, sun(&moved)).unwrap();
				let origin = state.origin;
				state = build_from(&moved, Some(state), true, sun(&moved)).unwrap();
				assert_ne!(state.origin, origin, "step {step}: the grid moved");
				// (the last step moves it up a voxel: the floor at y = 64 cuts it elsewhere)
				assert_eq!(state.change.none(), step < 3, "step {step}: the grid moved whole kept what it propagated");
				assert_eq!((state.origin, state.dims), (expected.origin, expected.dims), "step {step}");
				assert!(state.values == expected.values && state.sun == expected.sun, "step {step}: the kept propagation differs from the grid built anew");
			}
		}
	}

	/// `LocalFillers::transmission` (spatial grid, hoisted loops, OBB culling, single-pass sheets) must match
	/// the plain unindexed reference bit-for-bit across aligned blocks, rotated blocks, aligned & rotated
	/// upright sheets, overlapping transparent parts, and coordinates far from the origin.
	#[test]
	fn local_fillers_fast_matches_reference_bit_for_bit() {
		fn reference_transmission(fillers: &[LocalFiller], min: Vec3, dims: [usize; 3], centre: Vec3, radius: f32) -> Vec<f32> {
			let [nx, ny, nz] = dims;
			let count = nx * ny * nz;
			let mut through = vec![1.0f32; count];
			let mut full = vec![false; count];
			let mut open: std::collections::HashMap<usize, [f32; CELLS * CELLS]> = std::collections::HashMap::new();
			let reach_sq = radius * radius;
			for lf in fillers {
				let filler = &lf.filler;
				let Some((first, last)) = reach(filler, min, dims) else {
					continue;
				};
				let plain = filler.aligned && filler.sheet.is_none();
				let (lo, hi) = (filler.center - filler.extent, filler.center + filler.extent);
				let anywhere = Filler { depth: 0.0, ..filler.clone() };
				for y in first[1]..=last[1] {
					for z in first[2]..=last[2] {
						for x in first[0]..=last[0] {
							let voxel = x + nx * (z + nz * y);
							let at = corner(voxel, min, dims);
							if (Vec3::from(at) + VOXEL * 0.5 - centre).length_squared() > reach_sq {
								continue;
							}
							let deep = if plain {
								let inside = hi.y.min(at.y + VOXEL) - lo.y.max(at.y);
								if inside <= 1e-3 {
									continue;
								}
								let across = |axis: usize| (hi[axis].min(at[axis] + VOXEL) - lo[axis].max(at[axis])).clamp(0.0, VOXEL) / VOXEL;
								if across(0) >= 1.0 && across(2) >= 1.0 {
									full[voxel] = true;
									through[voxel] *= 1.0 - filler.opacity * super::deep(inside);
									continue;
								}
								if across(0) <= 0.0 || across(2) <= 0.0 {
									continue;
								}
								super::deep(inside)
							} else {
								0.0
							};
							let deep_cells = (!plain).then(|| filler.cells(at, 0.0));
							let cover = match deep_cells {
								Some(cells) if filler.sheet.is_none() => cells.map(|share| if share > 0.0 { 1.0 } else { 0.0 }),
								_ => anywhere.cells(at, 0.0),
							};
							let covered: f32 = cover.iter().sum();
							if covered <= 0.0 {
								continue;
							}
							if !full[voxel] {
								for (cell, share) in open.entry(voxel).or_insert([1.0; CELLS * CELLS]).iter_mut().zip(cover) {
									*cell *= 1.0 - share.min(1.0);
								}
							}
							let deep = deep_cells.map_or(deep, |cells| (cells.iter().sum::<f32>() / covered).min(1.0));
							through[voxel] *= 1.0 - filler.opacity * deep;
						}
					}
				}
			}
			for (voxel, cells) in open {
				if !full[voxel] && 1.0 - cells.iter().sum::<f32>() / ((CELLS * CELLS) as f32) < LOCAL_COVER {
					through[voxel] = 1.0;
				}
			}
			through
		}

		let mut seed = 0x9e37_79b9u32;
		let mut rand = || {
			seed ^= seed << 13;
			seed ^= seed >> 17;
			seed ^= seed << 5;
			seed as f32 / u32::MAX as f32
		};
		for origin in [Vec3::ZERO, Vec3::new(12_000.0, -400.0, -8_000.0)] {
			let mut parts = Vec::new();
			// Large baseplate (hits overflow list)
			parts.push(Arc::new(block(origin + Vec3::new(-300.0, -4.0, -300.0), origin + Vec3::new(300.0, 0.0, 300.0))));
			// 80 mixed parts: aligned blocks, aligned sheets, turned blocks, turned sheets, transparent plates
			for idx in 0..80 {
				let pos = origin + Vec3::new((rand() - 0.5) * 80.0, (rand() - 0.5) * 32.0, (rand() - 0.5) * 80.0);
				let (size, rot) = match idx % 5 {
					0 => (Vec3::new(0.5 + rand() * 14.0, 0.05 + rand() * 12.0, 0.5 + rand() * 14.0), glam::Quat::IDENTITY),
					1 => (Vec3::new(0.3 + rand() * 2.0, 6.0 + rand() * 12.0, 4.0 + rand() * 16.0), glam::Quat::IDENTITY),
					2 => (
						Vec3::new(0.4 + rand() * 12.0, 0.4 + rand() * 12.0, 0.4 + rand() * 12.0),
						glam::Quat::from_euler(glam::EulerRot::YXZ, rand() * std::f32::consts::TAU, rand() * std::f32::consts::PI, rand() * std::f32::consts::PI),
					),
					3 => (Vec3::new(0.4 + rand() * 1.5, 5.0 + rand() * 12.0, 5.0 + rand() * 16.0), glam::Quat::from_rotation_y(rand() * std::f32::consts::TAU)),
					_ => (Vec3::new(10.0 + rand() * 10.0, 10.0 + rand() * 10.0, 10.0 + rand() * 10.0), glam::Quat::from_euler(glam::EulerRot::XYZ, 0.4, 0.7, 0.2)),
				};
				let mut part = block(Vec3::ZERO, size);
				part.cframe = Affine3A::from_rotation_translation(rot, pos);
				part.transparency = if idx % 3 == 0 { rand() * 0.95 } else { 0.0 };
				parts.push(Arc::new(part));
			}
			let scene = Scene { parts, ..Default::default() };
			let lf = LocalFillers::new(&scene);
			for &(offset, radius) in &[(Vec3::new(1.5, 3.0, -2.5), 26.0), (Vec3::new(-18.0, 8.0, 14.0), 18.0), (Vec3::ZERO, 0.0)] {
				let centre = origin + offset;
				let first = ((centre - (radius + 4.0)) * 0.25).floor();
				let last = ((centre + (radius + 4.0)) * 0.25).floor();
				let dims = [(last.x - first.x) as usize + 1, (last.y - first.y) as usize + 1, (last.z - first.z) as usize + 1];
				let min = first * VOXEL;
				let fast = lf.transmission(min, dims, centre, radius);
				let expected = reference_transmission(&lf.fillers, min, dims, centre, radius);
				assert_eq!(fast.len(), expected.len());
				for (i, (a, b)) in fast.iter().zip(&expected).enumerate() {
					assert_eq!(a.to_bits(), b.to_bits(), "origin {origin} offset {offset} radius {radius} voxel {i}: fast={a} ref={b}");
				}
			}
		}
	}

	/// The single-pass filler builder, hoisted `SheetLayer`/`SlantLayer`, separable `Slant::cells_in_layer`,
	/// cached `combine_full` and delta sun transmission must match the plain reference bit-for-bit across
	/// leaning planks/slabs, upright sheets, turned and aligned blocks, transparent overlaps, `keep` updates,
	/// and extreme coordinates (`2^24`, `1e11`, tiny sizes, NaN/Inf parts).
	#[test]
	fn full_grid_fast_matches_reference_bit_for_bit() {
		fn ref_slant_cells(slant: &Slant, corner: Vec3A) -> [f32; CELLS * CELLS] {
			let mut cells = [0.0f32; CELLS * CELLS];
			let mut section = Polygon::default();
			for point in slant.section {
				section.push(point);
			}
			let section = section.cut(|point| point[1] - corner.y).cut(|point| corner.y + VOXEL - point[1]);
			if section.count == 0 {
				return cells;
			}
			let (low, high) = section.points().iter().fold((f32::MAX, f32::MIN), |(low, high), point| (low.min(point[0]), high.max(point[0])));
			if high - low <= 1e-6 {
				return cells;
			}
			let reach_x = slant.along[0].abs() * slant.half_along + slant.across[0].abs() * (high - low) * 0.5;
			let reach_z = slant.along[1].abs() * slant.half_along + slant.across[1].abs() * (high - low) * 0.5;
			let mid = (low + high) * 0.5;
			let (centre_x, centre_z) = (slant.middle.x + slant.across[0] * mid, slant.middle.z + slant.across[1] * mid);
			if centre_x + reach_x <= corner.x || centre_x - reach_x >= corner.x + VOXEL || centre_z + reach_z <= corner.z || centre_z - reach_z >= corner.z + VOXEL {
				return cells;
			}
			let cell = VOXEL / CELLS as f32;
			let along = |point: [f32; 2]| (point[0] - slant.middle.x) * slant.along[0] + (point[1] - slant.middle.z) * slant.along[1];
			let across = |point: [f32; 2]| (point[0] - slant.middle.x) * slant.across[0] + (point[1] - slant.middle.z) * slant.across[1];
			let (a, b) = ((slant.across[0] * cell).abs(), (slant.across[1] * cell).abs());
			let spread = (a.min(b), a.max(b));
			for k in 0..CELLS {
				for i in 0..CELLS {
					let (x, z) = (corner.x + i as f32 * cell, corner.z + k as f32 * cell);
					let corners = [[x, z], [x + cell, z], [x + cell, z + cell], [x, z + cell]];
					let (mut u_lo, mut u_hi, mut v_lo, mut v_hi) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
					for point in corners {
						let (u, v) = (along(point), across(point));
						(u_lo, u_hi, v_lo, v_hi) = (u_lo.min(u), u_hi.max(u), v_lo.min(v), v_hi.max(v));
					}
					if u_hi < -slant.half_along || u_lo > slant.half_along || v_hi < low || v_lo > high {
						continue;
					}
					if u_lo >= -slant.half_along && u_hi <= slant.half_along {
						cells[i + CELLS * k] = if v_lo >= low && v_hi <= high { 1.0 } else { (between(high - v_lo, spread) - between(low - v_lo, spread)).clamp(0.0, 1.0) };
						continue;
					}
					let mut square = Polygon::default();
					for point in corners {
						square.push(point);
					}
					let cut = square
						.cut(|point| along(point) + slant.half_along)
						.cut(|point| slant.half_along - along(point))
						.cut(|point| across(point) - low)
						.cut(|point| high - across(point));
					cells[i + CELLS * k] = cut.area() / (cell * cell);
				}
			}
			cells
		}

		fn ref_filler_cells(filler: &Filler, at: Vec3A, top: f32) -> [f32; CELLS * CELLS] {
			if let Some(slant) = filler.slant {
				let mut cells = ref_slant_cells(&slant, at);
				let sheet = filler.sheet_share(at, top);
				if sheet > cells.iter().sum::<f32>() / (CELLS * CELLS) as f32 {
					cells = [sheet; CELLS * CELLS];
				}
				cells
			} else {
				filler.cells(at, top)
			}
		}

		fn ref_voxels(filler: &Filler, min: Vec3, dims: [usize; 3], top: f32) -> Vec<(u32, f32)> {
			let [nx, _, nz] = dims;
			let mut out = Vec::new();
			let Some((first, last)) = reach(filler, min, dims) else {
				return out;
			};
			for y in first[1]..=last[1] {
				for z in first[2]..=last[2] {
					for x in first[0]..=last[0] {
						let voxel = x + nx * (z + nz * y);
						let share = ref_filler_cells(filler, corner(voxel, min, dims), top).iter().sum::<f32>() / (CELLS * CELLS) as f32;
						if share > 0.0 {
							out.push((voxel as u32, share));
						}
					}
				}
			}
			out
		}

		fn ref_combine<V: AsRef<[(u32, f32)]>>(fillers: &[Filler], filled: &[V], (min, dims): (Vec3, [usize; 3]), top: f32) -> Vec<f32> {
			let [nx, ny, nz] = dims;
			let mut tx = vec![1.0f32; nx * ny * nz];
			let mut partial: Vec<(u32, u32, f32)> = Vec::new();
			for (number, list) in filled.iter().enumerate() {
				let opacity = fillers[number].opacity;
				for &(voxel, share) in list.as_ref() {
					if share >= 1.0 - 1e-6 {
						tx[voxel as usize] *= 1.0 - opacity;
					} else {
						partial.push((voxel, number as u32, share));
					}
				}
			}
			partial.sort_unstable_by_key(|&(voxel, number, _)| (voxel, number));
			for group in partial.chunk_by(|a, b| a.0 == b.0) {
				let voxel = group[0].0 as usize;
				if let [(_, number, share)] = group {
					tx[voxel] *= 1.0 - (share * fillers[*number as usize].opacity).min(1.0);
					continue;
				}
				let mut cells = [1.0f32; CELLS * CELLS];
				for &(_, number, _) in group {
					let filler = &fillers[number as usize];
					for (cell, share) in cells.iter_mut().zip(ref_filler_cells(filler, corner(voxel, min, dims), top)) {
						*cell *= 1.0 - (share * filler.opacity).min(1.0);
					}
				}
				tx[voxel] *= cells.iter().sum::<f32>() / (CELLS * CELLS) as f32;
			}
			tx
		}

		let mut seed = 0x51a7_c0deu32;
		let mut rand = || {
			seed ^= seed << 13;
			seed ^= seed >> 17;
			seed ^= seed << 5;
			seed as f32 / u32::MAX as f32
		};
		let sun_dir = Vec3::new(0.4, 0.85, -0.35).normalize();
		for origin in [Vec3::ZERO, Vec3::new(16_000.0, -120.0, -12_000.0), Vec3::new(16_777_216.0, 0.0, 16_777_216.0), Vec3::new(1e11, 0.0, -1e11)] {
			let mut parts = Vec::new();
			// Ground plate + NaN/Inf garbage part that must be skipped cleanly
			parts.push(Arc::new(block(origin + Vec3::new(-40.0, -4.0, -40.0), origin + Vec3::new(40.0, 0.0, 40.0))));
			let mut bad = block(Vec3::ZERO, Vec3::ONE);
			bad.cframe = Affine3A::from_translation(Vec3::new(f32::NAN, f32::INFINITY, 0.0));
			parts.push(Arc::new(bad));
			// 90 mixed parts: leaning planks (thin & thick), leaning slabs, upright sheets (aligned & turned),
			// turned non-sheet blocks, aligned blocks, tiny sheets, overlapping transparent parts
			for idx in 0..90 {
				let pos = origin + Vec3::new((rand() - 0.5) * 44.0, 1.0 + rand() * 20.0, (rand() - 0.5) * 44.0);
				let (size, rot) = match idx % 6 {
					0 => {
						// Thin leaning plank
						let yaw = rand() * std::f32::consts::TAU;
						let tilt = (5.0 + rand() * 80.0).to_radians();
						(Vec3::new(3.0 + rand() * 10.0, 4.0 + rand() * 14.0, 0.05 + rand() * 0.6), glam::Quat::from_rotation_y(yaw) * glam::Quat::from_rotation_x(tilt))
					}
					1 => {
						// Thick leaning slab (up to 3.9 studs thick)
						let yaw = rand() * std::f32::consts::TAU;
						let tilt = (10.0 + rand() * 75.0).to_radians();
						(Vec3::new(4.0 + rand() * 12.0, 6.0 + rand() * 16.0, 0.8 + rand() * 3.0), glam::Quat::from_rotation_y(yaw) * glam::Quat::from_rotation_z(tilt))
					}
					2 => (Vec3::new(0.2 + rand() * 2.5, 4.0 + rand() * 12.0, 3.0 + rand() * 14.0), glam::Quat::from_rotation_y(rand() * std::f32::consts::TAU)),
					3 => (Vec3::new(0.3 + rand() * 1.5, 3.0 + rand() * 10.0, 4.0 + rand() * 12.0), glam::Quat::IDENTITY),
					4 => (
						Vec3::new(0.5 + rand() * 10.0, 0.5 + rand() * 10.0, 0.5 + rand() * 10.0),
						glam::Quat::from_euler(glam::EulerRot::YXZ, rand() * std::f32::consts::TAU, rand() * std::f32::consts::PI, rand() * std::f32::consts::PI),
					),
					_ => (Vec3::new(1e-3 + rand() * 12.0, 1e-3 + rand() * 10.0, 1e-3 + rand() * 12.0), glam::Quat::IDENTITY),
				};
				let mut part = block(Vec3::ZERO, size);
				part.cframe = Affine3A::from_rotation_translation(rot, pos);
				part.transparency = if idx % 3 == 0 { rand() * 0.9 } else { 0.0 };
				parts.push(Arc::new(part));
			}
			let scene = Scene { parts, ..Default::default() };
			let fillers: Vec<Filler> = scene.parts.iter().filter_map(|p| fill(p).map(|f| Filler::new(p, f))).collect();
			let (min, dims) = frame(&fillers);
			let top = tune().sheet;
			let sun_top = tune().sun_sheet;

			// Reference sky & sun transmissions
			let ref_sky_lists: Vec<Vec<(u32, f32)>> = fillers.iter().map(|f| ref_voxels(f, min, dims, top)).collect();
			let ref_sky_tx = ref_combine(&fillers, &ref_sky_lists, (min, dims), top);
			let ref_sun_sheets: Vec<Option<Vec<(u32, f32)>>> = fillers
				.iter()
				.zip(&ref_sky_lists)
				.map(|(f, sky)| {
					f.sheet.is_some().then(|| {
						sky.iter()
							.map(|&(voxel, share)| {
								let side = f.sheet_share(corner(voxel as usize, min, dims), sun_top);
								(voxel, if side > share { [side; CELLS * CELLS].iter().sum::<f32>() / (CELLS * CELLS) as f32 } else { share })
							})
							.collect()
					})
				})
				.collect();
			let ref_same = ref_sun_sheets.iter().zip(&ref_sky_lists).all(|(s, sky)| s.as_ref().is_none_or(|s| s.len() == sky.len() && s.iter().zip(sky).all(|(a, b)| a.0 == b.0 && a.1.to_bits() == b.1.to_bits())));
			let ref_sun_tx = if ref_same { ref_sky_tx.clone() } else { ref_combine(&fillers, &sun_lists(&ref_sun_sheets, &ref_sky_lists), (min, dims), sun_top) };

			// Fast path: build_filler + combine_full
			for keep_sun in [false, true] {
				let builds: Vec<FillerBuild> = fillers.iter().map(|f| build_filler(f, min, dims, top, Some(sun_top), keep_sun)).collect();
				for (idx, (b, r)) in builds.iter().zip(&ref_sky_lists).enumerate() {
					assert_eq!(b.sky.len(), r.len(), "origin {origin} keep_sun={keep_sun} filler {idx} sky len mismatch");
					for (&(av, as_), &(bv, bs)) in b.sky.iter().zip(r) {
						assert_eq!((av, as_.to_bits()), (bv, bs.to_bits()), "origin {origin} keep_sun={keep_sun} filler {idx} voxel {av}/{bv}: fast={as_} ref={bs}");
					}
				}
				let (fast_sky_tx, fast_sun_tx) = combine_full(&fillers, &builds, (min, dims), top, Some(sun_top));
				for (i, (a, b)) in fast_sky_tx.iter().zip(&ref_sky_tx).enumerate() {
					assert_eq!(a.to_bits(), b.to_bits(), "origin {origin} keep_sun={keep_sun} sky tx voxel {i}: fast={a} ref={b}");
				}
				let fast_sun_slice = fast_sun_tx.as_deref().unwrap_or(&fast_sky_tx);
				for (i, (a, b)) in fast_sun_slice.iter().zip(&ref_sun_tx).enumerate() {
					assert_eq!(a.to_bits(), b.to_bits(), "origin {origin} keep_sun={keep_sun} sun tx voxel {i}: fast={a} ref={b}");
				}
			}

			// Full build_from (both keep=false and keep=true + incremental update)
			let ref_values = propagate(&ref_sky_tx, dims, &chunk_floors(min, dims), None);
			let ref_sun_values = propagate_sun(&ref_sun_tx, dims, sun_dir, None);
			for keep in [false, true] {
				let state = build_from(&scene, None, keep, Some(sun_dir)).unwrap();
				assert_eq!(state.values, ref_values, "origin {origin} keep={keep} sky values mismatch");
				assert_eq!(state.sun.as_deref(), Some(ref_sun_values.as_slice()), "origin {origin} keep={keep} sun values mismatch");
				if keep && origin == Vec3::ZERO {
					// Move one leaning plank and verify incremental update matches fresh build bit-for-bit
					let mut moved = scene.clone();
					let mut p = (*moved.parts[2]).clone();
					p.cframe.translation += Vec3A::new(3.0, 1.5, -2.0);
					moved.parts[2] = Arc::new(p);
					let updated = build_from(&moved, Some(state), true, Some(sun_dir)).unwrap();
					let fresh = build_from(&moved, None, false, Some(sun_dir)).unwrap();
					assert_eq!(updated.values, fresh.values, "incremental sky update mismatch");
					assert_eq!(updated.sun, fresh.sun, "incremental sun update mismatch");
				}
			}
		}
	}
}
