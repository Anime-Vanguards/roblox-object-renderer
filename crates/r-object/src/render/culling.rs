//! Conservative clip-volume tests against the bounds of the vertices actually drawn, and the clusters a Roblox
//! client groups parts into.

use glam::{Affine3A, IVec3, Mat4, Vec2, Vec3, Vec4};

/// The cells a Roblox client groups parts into by their middles: a cluster is the parts whose middles share a 128 x 64
/// x 128-stud cell of the world, by the box round them all. That box decides how its parts take the sun near the focus
/// (crate::quality::Quality::back_light_radius; the `cluster` station: a ball's far side follows a part of any
/// material, transparency or kind 68 studs off in its 128 x 64 x 128-stud cell, not one across X = 128 or Y = 64, and a
/// bar whose middle is in the cell while it reaches past it) and whether they are drawn at all past the view distance
/// from Camera.Focus (crate::quality::Quality::near_focus: rows of touching cubes run past it draw while their cell's
/// box is within it, 36 of 36 measured).
pub(super) const CLUSTER_CELL: Vec3 = Vec3::new(128.0, 64.0, 128.0);

/// Each part's cluster box, from the parts' middles and boxes (`(middle, low, high)`, in order): the box round the box of
/// every part whose middle shares its cell ([`CLUSTER_CELL`]). A part whose middle or box is not finite stands alone, as
/// wide as the world.
pub(super) fn cluster_boxes(parts: &[(Vec3, Vec3, Vec3)]) -> Vec<(Vec3, Vec3)> {
	let cells: Vec<Option<IVec3>> =
		parts.iter().map(|&(middle, low, high)| (middle.is_finite() && low.is_finite() && high.is_finite()).then(|| (middle / CLUSTER_CELL).floor().as_ivec3())).collect();
	let mut clusters: std::collections::HashMap<IVec3, (Vec3, Vec3)> = std::collections::HashMap::new();
	for (&cell, &(_, low, high)) in cells.iter().zip(parts) {
		if let Some(cell) = cell {
			let cluster = clusters.entry(cell).or_insert((low, high));
			*cluster = (cluster.0.min(low), cluster.1.max(high));
		}
	}
	cells.iter().map(|cell| cell.map_or((Vec3::splat(-1e30), Vec3::splat(1e30)), |cell| clusters[&cell])).collect()
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Bounds {
	center: Vec3,
	extent: Vec3,
}

impl Bounds {
	pub fn new((low, high): (Vec3, Vec3), world: Affine3A) -> Self {
		let center = world.transform_point3((low + high) * 0.5);
		let half = (high - low) * 0.5;
		let extent = Vec3::from(world.matrix3.x_axis.abs()) * half.x + Vec3::from(world.matrix3.y_axis.abs()) * half.y + Vec3::from(world.matrix3.z_axis.abs()) * half.z;
		// Leave room for the vertex shader's matrix arithmetic at large world coordinates and for
		// vertices lying exactly on a clip plane. Borderline draws stay on the GPU.
		let margin = 1e-4 + (center.abs().max_element() + extent.max_element()) * 2e-6;
		Self { center, extent: extent + Vec3::splat(margin) }
	}

	/// A sphere round the box: its centre and radius.
	pub fn sphere(&self) -> (Vec3, f32) {
		(self.center, self.extent.length())
	}

	/// The box's center and half-extent.
	#[inline]
	pub fn center_extent(&self) -> (Vec3, Vec3) {
		(self.center, self.extent)
	}

	/// Whether `point` lies inside or on the box's faces.
	#[inline]
	pub fn contains(&self, point: Vec3) -> bool {
		let delta = (point - self.center).abs();
		delta.x <= self.extent.x && delta.y <= self.extent.y && delta.z <= self.extent.z
	}

	/// The box's eight corners.
	pub fn corners(&self) -> [Vec3; 8] {
		std::array::from_fn(|index| {
			let sign = Vec3::new(if index & 1 == 0 { -1.0 } else { 1.0 }, if index & 2 == 0 { -1.0 } else { 1.0 }, if index & 4 == 0 { -1.0 } else { 1.0 });
			self.center + sign * self.extent
		})
	}

	/// The clip-space x and y every point of the box lands within under `projection`, which keeps
	/// lines parallel (an orthographic one, a sun cascade's): the lowest and the highest.
	pub fn span(&self, projection: Mat4) -> (Vec2, Vec2) {
		let center = projection.transform_point3(self.center).truncate();
		let half = Vec2::new(projection.row(0).truncate().abs().dot(self.extent), projection.row(1).truncate().abs().dot(self.extent));
		(center - half, center + half)
	}
}

/// An orthonormal oriented bounding box enclosing `world * [low, high]` without axis-realignment bloat,
/// using a Gram-Schmidt basis derived from `world`'s columns (falling back to world axes on degenerate transforms).
#[derive(Clone, Copy)]
pub(super) struct OrientedBounds {
	center: Vec3,
	axes: [Vec3; 3],
	extent: Vec3,
}

impl OrientedBounds {
	pub fn new((low, high): (Vec3, Vec3), world: Affine3A) -> Self {
		let center = world.transform_point3((low + high) * 0.5);
		let half = (high - low) * 0.5;
		let cx = Vec3::from(world.matrix3.x_axis);
		let cy = Vec3::from(world.matrix3.y_axis);
		let cz = Vec3::from(world.matrix3.z_axis);
		let ax = cx * half.x;
		let ay = cy * half.y;
		let az = cz * half.z;
		let axes = orthonormal_basis(cx, cy, cz);
		let mut extent = Vec3::new(
			ax.dot(axes[0]).abs() + ay.dot(axes[0]).abs() + az.dot(axes[0]).abs(),
			ax.dot(axes[1]).abs() + ay.dot(axes[1]).abs() + az.dot(axes[1]).abs(),
			ax.dot(axes[2]).abs() + ay.dot(axes[2]).abs() + az.dot(axes[2]).abs(),
		);
		let margin = 1e-4 + (center.abs().max_element() + extent.max_element()) * 1e-5;
		extent += Vec3::splat(margin);
		Self { center, axes, extent }
	}

	/// Squared Euclidean distance from `point` to the nearest point of the oriented box (0 when inside or non-finite).
	#[inline]
	pub fn distance_squared_to(&self, point: Vec3) -> f32 {
		if !self.center.is_finite() || !self.extent.is_finite() || !point.is_finite() {
			return 0.0;
		}
		let rel = point - self.center;
		let local = Vec3::new(rel.dot(self.axes[0]).abs(), rel.dot(self.axes[1]).abs(), rel.dot(self.axes[2]).abs());
		let outside = (local - self.extent).max(Vec3::ZERO);
		outside.length_squared()
	}

	/// The oriented box's eight corners (bit 0 = axis 0, bit 1 = axis 1, bit 2 = axis 2).
	pub fn corners(&self) -> [Vec3; 8] {
		let sx = self.axes[0] * self.extent.x;
		let sy = self.axes[1] * self.extent.y;
		let sz = self.axes[2] * self.extent.z;
		std::array::from_fn(|index| {
			self.center
				+ if index & 1 == 0 { -sx } else { sx }
				+ if index & 2 == 0 { -sy } else { sy }
				+ if index & 4 == 0 { -sz } else { sz }
		})
	}
}

fn orthonormal_basis(cx: Vec3, cy: Vec3, cz: Vec3) -> [Vec3; 3] {
	let Some(u0) = cx.try_normalize() else {
		return [Vec3::X, Vec3::Y, Vec3::Z];
	};
	let Some(u1) = (cy - u0 * cy.dot(u0)).try_normalize() else {
		let Some(u1) = (cz - u0 * cz.dot(u0)).try_normalize() else {
			return [Vec3::X, Vec3::Y, Vec3::Z];
		};
		return [u0, u1, u0.cross(u1)];
	};
	[u0, u1, u0.cross(u1)]
}

/// A mesh's hollow ([`super::geometry::CpuMesh::hollow`]) as `world` places it: a ball about where its middle goes
/// that none of the placed triangles enters. Its radius is the mesh's times the least `world` stretches any direction
/// (bounded below by the larger of Gershgorin's bound on its columns' dot products and one over its inverse's
/// Frobenius norm), less a thousandth and the vertex shader's rounding at large world coordinates; 0 where nothing is
/// left.
pub fn hollow_in((middle, radius): (Vec3, f32), world: Affine3A) -> (Vec3, f32) {
	let centre = world.transform_point3(middle);
	if radius.is_nan() || radius <= 0.0 || !centre.is_finite() {
		return (centre, 0.0);
	}
	let columns = [world.matrix3.x_axis, world.matrix3.y_axis, world.matrix3.z_axis].map(|axis| Vec3::from(axis).as_dvec3());
	let dot = |i: usize, j: usize| columns[i].dot(columns[j]);
	// the columns' dot products' least eigenvalue is at least a row's diagonal less its other entries' sizes, at the
	// least of the rows
	let gershgorin = (0..3).map(|i| dot(i, i) - (0..3).filter(|&j| j != i).map(|j| dot(i, j).abs()).sum::<f64>()).fold(f64::INFINITY, f64::min);
	let inverse = glam::DMat3::from_cols(columns[0], columns[1], columns[2]).inverse();
	let frobenius = 1.0 / (inverse.x_axis.length_squared() + inverse.y_axis.length_squared() + inverse.z_axis.length_squared());
	let least = gershgorin.max(if frobenius.is_finite() { frobenius } else { 0.0 }).max(0.0);
	let placed = (radius as f64 * least.sqrt()) as f32;
	let placed = placed * (1.0 - 1e-3) - 1e-4 - (centre.abs().max_element() + placed) * 4e-6;
	(centre, if placed.is_finite() && placed > 0.0 { placed } else { 0.0 })
}

pub(super) struct Frustum {
	planes: [Vec4; 6],
}

impl Frustum {
	pub fn new(projection: Mat4) -> Self {
		let [x, y, z, w] = std::array::from_fn(|index| projection.row(index));
		Self { planes: [w + x, w - x, w + y, w - y, z, w - z] }
	}

	pub fn intersects(&self, bounds: Bounds) -> bool {
		!self.planes.iter().any(|plane| {
			let normal = plane.truncate();
			normal.dot(bounds.center) + plane.w + normal.abs().dot(bounds.extent) < 0.0
		})
	}

	pub fn intersects_oriented(&self, bounds: OrientedBounds) -> bool {
		!self.planes.iter().any(|plane| {
			let normal = plane.truncate();
			let support = normal.dot(bounds.axes[0]).abs() * bounds.extent.x
				+ normal.dot(bounds.axes[1]).abs() * bounds.extent.y
				+ normal.dot(bounds.axes[2]).abs() * bounds.extent.z;
			normal.dot(bounds.center) + plane.w + support < 0.0
		})
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	/// A mesh's hollow placed by a part's transform ([`hollow_in`]) holds none of the placed triangles: a ball mesh under
	/// 300 random turns, stretches (0.1 to 50) and shears far from the origin, no point of a grid over each placed triangle
	/// lies in it; under a turn and an even scale it keeps all but about a thousandth of the scaled radius.
	#[test]
	fn a_placed_hollow_holds_none_of_the_placed_triangles() {
		let mesh = super::super::geometry::sphere(8);
		let hollow = mesh.hollow();
		let mut seed = 0x1234_5679u32;
		let mut next = move || {
			seed ^= seed << 13;
			seed ^= seed >> 17;
			seed ^= seed << 5;
			seed as f32 / u32::MAX as f32
		};
		for case in 0..300 {
			let turn = glam::Mat3::from_quat(glam::Quat::from_euler(glam::EulerRot::XYZ, next() * 6.3, next() * 6.3, next() * 6.3));
			let shear = glam::Mat3::from_cols(Vec3::X, Vec3::new(next() * 0.6 - 0.3, 1.0, 0.0), Vec3::new(next() * 0.6 - 0.3, next() * 0.6 - 0.3, 1.0));
			let scale = glam::Mat3::from_diagonal(Vec3::new(0.1 + next() * 50.0, 0.1 + next() * 50.0, 0.1 + next() * 50.0));
			let world = Affine3A::from_mat3_translation(turn * shear * scale, Vec3::new(next(), next(), next()) * 2000.0 - 1000.0);
			let (centre, radius) = hollow_in(hollow, world);
			assert!(radius > 0.0, "case {case}: nothing left of the hollow");
			for triangle in mesh.indices.chunks_exact(3) {
				let [a, b, c]: [Vec3; 3] = std::array::from_fn(|corner| world.transform_point3(Vec3::from(mesh.vertices[triangle[corner] as usize].position)));
				for (i, j) in (0..=4).flat_map(|i| (0..=4 - i).map(move |j| (i, j))) {
					let point = a + (b - a) * (i as f32 / 4.0) + (c - a) * (j as f32 / 4.0);
					assert!(point.distance(centre) >= radius, "case {case}: {point} {} from the middle, in the hollow of {radius}", point.distance(centre));
				}
			}
		}
		let (_, even) = hollow_in(hollow, Affine3A::from_scale_rotation_translation(Vec3::splat(400.0), glam::Quat::from_rotation_y(0.7), Vec3::new(5.0, 4.0, -3.0)));
		assert!(even > hollow.1 * 400.0 * 0.998 && even < hollow.1 * 400.0, "{even} of {}", hollow.1 * 400.0);
	}

	/// An oriented cluster box ([`OrientedBounds`]) encloses every transformed point of `[low, high]` under arbitrary
	/// rotations, non-uniform scales, and shears, and its distance bound never exceeds the true point distance.
	#[test]
	fn oriented_bounds_conservatively_bounds_transformed_points() {
		let mut seed = 0x57ab_1234u32;
		let mut next = move || {
			seed ^= seed << 13;
			seed ^= seed >> 17;
			seed ^= seed << 5;
			seed as f32 / u32::MAX as f32
		};
		for case in 0..300 {
			let turn = glam::Mat3::from_quat(glam::Quat::from_euler(glam::EulerRot::XYZ, next() * 6.3, next() * 6.3, next() * 6.3));
			let shear = glam::Mat3::from_cols(Vec3::X, Vec3::new(next() * 0.6 - 0.3, 1.0, 0.0), Vec3::new(next() * 0.6 - 0.3, next() * 0.6 - 0.3, 1.0));
			let scale = glam::Mat3::from_diagonal(Vec3::new(0.1 + next() * 50.0, 0.1 + next() * 50.0, 0.1 + next() * 50.0));
			let world = Affine3A::from_mat3_translation(turn * shear * scale, Vec3::new(next(), next(), next()) * 2000.0 - 1000.0);
			let low = Vec3::new(next() - 1.0, next() - 1.0, next() - 1.0);
			let high = low + Vec3::new(0.05 + next(), 0.05 + next(), 0.05 + next());
			let obb = OrientedBounds::new((low, high), world);
			let probe = obb.center + (Vec3::new(next(), next(), next()) * 2.0 - 1.0) * 150.0;
			let d_obb = obb.distance_squared_to(probe).sqrt();
			for i in 0..8 {
				let local = Vec3::new(if i & 1 == 0 { low.x } else { high.x }, if i & 2 == 0 { low.y } else { high.y }, if i & 4 == 0 { low.z } else { high.z });
				let pt = world.transform_point3(local);
				let d_pt = pt.distance(probe);
				assert!(d_obb <= d_pt + 1e-3, "case {case}: OBB distance {d_obb} exceeded true distance {d_pt}");
			}
		}
	}

	#[test]
	fn clip_planes_keep_crossing_boxes_and_reject_boxes_outside_each_plane() {
		let frustum = Frustum::new(Mat4::IDENTITY);
		let bounds = |center: Vec3, half: f32| Bounds::new((Vec3::splat(-half), Vec3::splat(half)), Affine3A::from_translation(center));
		assert!(frustum.intersects(bounds(Vec3::new(0.0, 0.0, 0.5), 0.1)));
		for center in [Vec3::new(2.0, 0.0, 0.5), Vec3::new(-2.0, 0.0, 0.5), Vec3::new(0.0, 2.0, 0.5), Vec3::new(0.0, -2.0, 0.5), Vec3::new(0.0, 0.0, -1.0), Vec3::new(0.0, 0.0, 2.0)] {
			assert!(!frustum.intersects(bounds(center, 0.1)));
			assert!(frustum.intersects(bounds(center, 1.0)));
		}
	}

	#[test]
	fn transformed_bounds_enclose_every_corner_with_rotation_and_nonuniform_scale() {
		let world = Affine3A::from_scale_rotation_translation(Vec3::new(0.1, 20.0, -3.0), glam::Quat::from_euler(glam::EulerRot::XYZ, 0.4, 1.7, -0.8), Vec3::new(12000.0, -30.0, 400.0));
		let low = Vec3::new(-2.0, 0.2, -0.4);
		let high = Vec3::new(3.0, 0.3, 2.0);
		let bounds = Bounds::new((low, high), world);
		for corner in 0..8 {
			let point = world.transform_point3(Vec3::new(if corner & 1 == 0 { low.x } else { high.x }, if corner & 2 == 0 { low.y } else { high.y }, if corner & 4 == 0 { low.z } else { high.z }));
			assert!(((point - bounds.center).abs().cmple(bounds.extent)).all());
		}
	}

	#[test]
	fn an_orthographic_span_holds_every_corner() {
		let world = Affine3A::from_scale_rotation_translation(Vec3::new(0.3, 12.0, -3.0), glam::Quat::from_euler(glam::EulerRot::XYZ, 0.4, 1.7, -0.8), Vec3::new(120.0, -30.0, 40.0));
		let (low, high) = (Vec3::new(-2.0, 0.2, -0.4), Vec3::new(3.0, 0.3, 2.0));
		let projection = Mat4::orthographic_rh(-90.0, 90.0, -90.0, 90.0, 0.0, 500.0) * Mat4::look_at_rh(Vec3::new(200.0, 150.0, 90.0), Vec3::new(110.0, -20.0, 30.0), Vec3::Y);
		let (least, most) = Bounds::new((low, high), world).span(projection);
		for corner in 0..8 {
			let point = world.transform_point3(Vec3::new(if corner & 1 == 0 { low.x } else { high.x }, if corner & 2 == 0 { low.y } else { high.y }, if corner & 4 == 0 { low.z } else { high.z }));
			let clip = (projection * point.extend(1.0)).truncate().truncate();
			assert!(clip.cmpge(least).all() && clip.cmple(most).all(), "{clip} within {least} .. {most}");
		}
		assert!((most - least).max_element() < 0.5, "a span about as wide as the box");
	}

	/// The client's rows (E16, Roblox 0.747 and 0.748 alike, a playing client, quality level 1 pinned, a view distance
	/// of 500): three rows of twelve touching 20-stud cubes 150 studs ahead, at heights 50, 120 and -20 (three 64-stud
	/// bands), the first cube's middle at z 115, 72 and 29, each next 20 farther; Camera.Focus at (150, 50, 525). The
	/// first 6, 4 and 2 drew: by their cell's box, not their own (the sixth of the first row is 500 from the focus, the
	/// fourth of the second 507, the second of the third 510; the cubes in the next cells 520, 526 and 529).
	#[test]
	fn cubes_past_the_focus_reach_draw_while_their_cell_is_within_it() {
		let focus = Vec3::new(150.0, 50.0, 525.0);
		let rows = [(50.0, 115.0, 6), (120.0, 72.0, 4), (-20.0, 29.0, 2)];
		let mut parts = Vec::new();
		for (height, first, _) in rows {
			for k in 0..12 {
				let middle = Vec3::new(150.0, height, first - 20.0 * k as f32);
				parts.push((middle, middle - Vec3::splat(10.0), middle + Vec3::splat(10.0)));
			}
		}
		let clusters = cluster_boxes(&parts);
		let quality = crate::quality::Quality::new(1, false, true);
		let mut own_box_misses = 0;
		for (row, &(_, _, drew)) in rows.iter().enumerate() {
			for k in 0..12 {
				let index = row * 12 + k;
				assert_eq!(quality.near_focus(focus, clusters[index]), k < drew, "row {row}, cube {k}");
				own_box_misses += usize::from(quality.near_focus(focus, (parts[index].1, parts[index].2)) != (k < drew));
			}
		}
		assert_eq!(own_box_misses, 2, "by its own box the fourth of the second row and the second of the third would be culled");
		// a part that is not finite stands alone, as wide as the world
		let lone = cluster_boxes(&[(Vec3::splat(f32::NAN), Vec3::ZERO, Vec3::ONE), (Vec3::ONE, Vec3::ZERO, Vec3::splat(2.0))]);
		assert_eq!(lone[0], (Vec3::splat(-1e30), Vec3::splat(1e30)));
		assert_eq!(lone[1], (Vec3::ZERO, Vec3::splat(2.0)));
	}

	#[test]
	fn infinite_reversed_depth_keeps_distant_geometry_and_clips_behind_the_eye() {
		let frustum = Frustum::new(Mat4::perspective_infinite_reverse_rh(1.0, 1.0, 0.1));
		let bounds = |center| Bounds::new((Vec3::splat(-0.2), Vec3::splat(0.2)), Affine3A::from_translation(center));
		assert!(frustum.intersects(bounds(Vec3::new(0.0, 0.0, -100000.0))));
		assert!(frustum.intersects(bounds(Vec3::ZERO)));
		assert!(!frustum.intersects(bounds(Vec3::new(0.0, 0.0, 2.0))));
	}
}
