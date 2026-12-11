//! FACS: how a dynamic head's FaceControls pose its face bones (notes/mesh.md "FACS").
//!
//! A mesh's FACS data holds, for each face bone (a row) and each pose (a column: the controls, then
//! the two-pose and the three-pose correctives), six channels: a move in studs (mesh space) and a
//! turn in degrees about X, Y and Z. Measured in a Roblox client (0.747, Studio's own dynamic head
//! `characterR15DynamicHeadV2.rbxm`, E18):
//!
//! - `EditableMesh:GetFacsPose` of a control is `CFrame.new(px, py, pz) · Rz · Ry · Rx` of its
//!   column's channels (to 7e-8 for all 50), the u16 channels read as `min + (max - min) · q / 65535`.
//! - `GetFacsCorrectivePose` of a set of controls is the same of the channels summed over the
//!   controls and every corrective among them (pairs and the triple: to 2e-7 for all 65): the face is
//!   one linear blend of the columns, each weighed by its control's value, a corrective by its
//!   controls' values multiplied.
//! - A bone's pose is its bind CFrame relative to its parent times that pose (as a Bone's CFrame times
//!   its Transform), down the mesh's bone tree: the jaw's children go with it.
//!
//! The client does not write any of it into Bone instances (a Bone's Transform stays as it was), so
//! nothing of it is a script's to see.

use glam::{Affine3A, Mat3, Vec3};

use crate::scene::bones::{FACE_CONTROLS, face_control};

/// The controls a column is weighed by: up to three [`FACE_CONTROLS`] indices.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Weighing {
	controls: [u8; 3],
	count: u8,
}

impl Weighing {
	/// Its weight: the controls' values multiplied (0 for a column naming a control nobody knows).
	fn weight(&self, face: &[f32; FACE_CONTROLS.len()]) -> f32 {
		if self.count == 0 {
			return 0.0;
		}
		self.controls[..self.count as usize].iter().map(|&control| face[control as usize]).product()
	}
}

/// A dynamic head's FACS data, decoded once per mesh.
pub(super) struct Facs {
	/// Each face bone's index among the mesh's bones (`None`: a name the skeleton does not have).
	bones: Vec<Option<usize>>,
	/// What weighs each column.
	columns: Vec<Weighing>,
	/// The channels, column by column: `values[column * rows + row]` is px, py, pz (studs), rx, ry, rz
	/// (degrees).
	values: Vec<[f32; 6]>,
}

struct Reader<'a> {
	data: &'a [u8],
	at: usize,
}

impl<'a> Reader<'a> {
	fn bytes(&mut self, count: usize) -> Option<&'a [u8]> {
		let end = self.at.checked_add(count)?;
		let bytes = self.data.get(self.at..end)?;
		self.at = end;
		Some(bytes)
	}
	fn u16(&mut self) -> Option<u16> {
		self.bytes(2).map(|bytes| u16::from_le_bytes([bytes[0], bytes[1]]))
	}
	fn u32(&mut self) -> Option<u32> {
		self.bytes(4).map(|bytes| u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
	}
	fn f32(&mut self) -> Option<f32> {
		self.u32().map(f32::from_bits)
	}
}

/// NUL-terminated names, in order.
fn names(blob: &[u8]) -> Vec<&[u8]> {
	let mut names: Vec<&[u8]> = blob.split(|&byte| byte == 0).collect();
	// the blob ends with a NUL: the piece after it is empty
	if names.last().is_some_and(|last| last.is_empty()) {
		names.pop();
	}
	names
}

impl Facs {
	/// The FACS blob (`r_object_mesh::Mesh::facs`) read against the mesh's bone names: `None` when it is not
	/// one this reads (sizes that do not add up, matrices of other shapes), so the head draws as saved.
	pub(super) fn parse<'a>(blob: &[u8], bone_names: impl Iterator<Item = &'a str> + Clone) -> Option<Self> {
		let mut reader = Reader { data: blob, at: 0 };
		let bone_bytes = reader.u32()? as usize;
		let control_bytes = reader.u32()? as usize;
		let quantized = usize::try_from(u64::from(reader.u32()?) | (u64::from(reader.u32()?) << 32)).ok()?;
		let two_bytes = reader.u32()? as usize;
		let three_bytes = reader.u32()? as usize;
		let face_bones = names(reader.bytes(bone_bytes)?);
		let controls = names(reader.bytes(control_bytes)?);
		let rows = face_bones.len();
		let (pairs, triples) = (two_bytes / 4, three_bytes / 6);
		let cols = controls.len() + pairs + triples;
		if rows == 0 || cols == 0 || !two_bytes.is_multiple_of(4) || !three_bytes.is_multiple_of(6) {
			return None;
		}
		let start = reader.at;
		let mut values = vec![[0.0f32; 6]; rows * cols];
		for channel in 0..6 {
			let kind = reader.u16()?;
			if reader.u32()? as usize != rows || reader.u32()? as usize != cols {
				return None;
			}
			// stored row by row (a face bone's columns together)
			match kind {
				1 => {
					for index in 0..rows * cols {
						values[(index % cols) * rows + index / cols][channel] = reader.f32()?;
					}
				}
				2 => {
					let (low, high) = (reader.f32()?, reader.f32()?);
					let step = (high - low) / 65535.0;
					for index in 0..rows * cols {
						values[(index % cols) * rows + index / cols][channel] = low + step * f32::from(reader.u16()?);
					}
				}
				_ => return None,
			}
		}
		if reader.at - start != quantized {
			return None;
		}
		let control = |index: u16| controls.get(usize::from(index)).and_then(|code| std::str::from_utf8(code).ok()).and_then(face_control);
		let mut columns: Vec<Weighing> = controls
			.iter()
			.map(|code| match std::str::from_utf8(code).ok().and_then(face_control) {
				Some(index) => Weighing { controls: [index as u8, 0, 0], count: 1 },
				None => Weighing::default(),
			})
			.collect();
		for size in [2usize, 3] {
			for _ in 0..if size == 2 { pairs } else { triples } {
				let mut weighing = Weighing { controls: [0; 3], count: size as u8 };
				for slot in 0..size {
					match control(reader.u16()?) {
						Some(index) => weighing.controls[slot] = index as u8,
						None => weighing.count = 0,
					}
				}
				if weighing.count == 0 {
					weighing = Weighing::default();
				}
				columns.push(weighing);
			}
		}
		let bones = face_bones
			.iter()
			.map(|name| {
				let name = std::str::from_utf8(name).ok()?;
				bone_names.clone().position(|bone| bone == name)
			})
			.collect();
		Some(Self { bones, columns, values })
	}

	/// Whether the mesh bone `index` is one of its face bones.
	pub(super) fn names(&self, index: usize) -> bool {
		self.bones.contains(&Some(index))
	}

	/// The bytes it holds.
	pub(super) fn bytes(&self) -> u64 {
		(self.values.len() * 24 + self.columns.len() * 4 + self.bones.len() * 8) as u64
	}

	/// Each mesh bone's FACS pose relative to its bind pose (`count` bones; identity for those the
	/// face does not move): the channels of every column weighed by `face` and summed, as
	/// `T(px, py, pz) · Rz · Ry · Rx`.
	pub(super) fn poses(&self, face: &[f32; FACE_CONTROLS.len()], count: usize) -> Vec<Option<Affine3A>> {
		let rows = self.bones.len();
		let mut sums = vec![[0.0f32; 6]; rows];
		for (column, weighing) in self.columns.iter().enumerate() {
			let weight = weighing.weight(face);
			if weight == 0.0 {
				continue;
			}
			for (sum, value) in sums.iter_mut().zip(&self.values[column * rows..(column + 1) * rows]) {
				for channel in 0..6 {
					sum[channel] += weight * value[channel];
				}
			}
		}
		let mut poses = vec![None; count];
		for (row, sum) in sums.iter().enumerate() {
			let Some(bone) = self.bones[row].filter(|&bone| bone < count) else {
				continue;
			};
			if sum.iter().all(|&value| value == 0.0) {
				continue;
			}
			let rotation = Mat3::from_rotation_z(sum[5].to_radians()) * Mat3::from_rotation_y(sum[4].to_radians()) * Mat3::from_rotation_x(sum[3].to_radians());
			poses[bone] = Some(Affine3A::from_mat3_translation(rotation, Vec3::new(sum[0], sum[1], sum[2])));
		}
		poses
	}
}

/// Each mesh bone's deformation in mesh space (`posed · bind⁻¹`) under the FACS `poses`
/// ([`Facs::poses`]): a bone's posed CFrame is its parent's times its bind CFrame relative to the
/// parent times its own pose. `binds` and `parents` are the mesh's bones'.
pub(super) fn deformations(binds: &[Affine3A], parents: &[Option<usize>], poses: &[Option<Affine3A>]) -> Vec<Affine3A> {
	let count = binds.len();
	let mut posed: Vec<Option<Affine3A>> = vec![None; count];
	// whether a bone or one above it moves (`None` until known)
	let mut moved: Vec<Option<bool>> = vec![None; count];
	fn resolve(index: usize, binds: &[Affine3A], parents: &[Option<usize>], poses: &[Option<Affine3A>], posed: &mut [Option<Affine3A>], moved: &mut [Option<bool>], depth: usize) -> bool {
		if let Some(known) = moved[index] {
			return known;
		}
		// a malformed parent cycle ends here, unmoved
		let parent = parents[index].filter(|&parent| parent < binds.len() && depth < binds.len());
		let parent_moved = parent.is_some_and(|parent| resolve(parent, binds, parents, poses, posed, moved, depth + 1));
		let own = poses[index];
		let result = parent_moved || own.is_some();
		if result {
			let local = match parent {
				Some(parent) => binds[parent].inverse() * binds[index],
				None => binds[index],
			};
			let above = match parent {
				Some(parent) => posed[parent].unwrap_or(binds[parent]),
				None => Affine3A::IDENTITY,
			};
			posed[index] = Some(above * local * own.unwrap_or(Affine3A::IDENTITY));
		}
		moved[index] = Some(result);
		result
	}
	for index in 0..count {
		resolve(index, binds, parents, poses, &mut posed, &mut moved, 0);
	}
	(0..count).map(|index| posed[index].map_or(Affine3A::IDENTITY, |posed| posed * binds[index].inverse())).collect()
}

/// A FACS blob (`r_object_mesh::Mesh::facs`) of `bones` x (`controls`, `two`, `three`) columns, each channel's
/// values row by row (`values[row * cols + column]`), stored as f32 or quantized to u16.
#[cfg(test)]
pub(super) fn blob(bones: &[&str], controls: &[&str], two: &[[u16; 2]], three: &[[u16; 3]], values: &[[f32; 6]], quantized: bool) -> Vec<u8> {
	let names = |list: &[&str]| -> Vec<u8> { list.iter().flat_map(|name| name.bytes().chain([0])).collect() };
	let (bone_names, control_names) = (names(bones), names(controls));
	let cols = (controls.len() + two.len() + three.len()) as u32;
	let mut matrices = Vec::new();
	for channel in 0..6 {
		matrices.extend_from_slice(&(if quantized { 2u16 } else { 1 }).to_le_bytes());
		matrices.extend_from_slice(&(bones.len() as u32).to_le_bytes());
		matrices.extend_from_slice(&cols.to_le_bytes());
		if quantized {
			let low = values.iter().map(|value| value[channel]).fold(f32::INFINITY, f32::min);
			let high = values.iter().map(|value| value[channel]).fold(f32::NEG_INFINITY, f32::max);
			matrices.extend_from_slice(&low.to_le_bytes());
			matrices.extend_from_slice(&high.to_le_bytes());
			for value in values {
				let q = if high > low { ((value[channel] - low) / (high - low) * 65535.0).round() as u16 } else { 0 };
				matrices.extend_from_slice(&q.to_le_bytes());
			}
		} else {
			for value in values {
				matrices.extend_from_slice(&value[channel].to_le_bytes());
			}
		}
	}
	let mut out = Vec::new();
	for size in [bone_names.len() as u32, control_names.len() as u32] {
		out.extend_from_slice(&size.to_le_bytes());
	}
	out.extend_from_slice(&(matrices.len() as u64).to_le_bytes());
	out.extend_from_slice(&((two.len() * 4) as u32).to_le_bytes());
	out.extend_from_slice(&((three.len() * 6) as u32).to_le_bytes());
	out.extend_from_slice(&bone_names);
	out.extend_from_slice(&control_names);
	out.extend_from_slice(&matrices);
	for index in two.iter().flatten().chain(three.iter().flatten()) {
		out.extend_from_slice(&index.to_le_bytes());
	}
	out
}

#[cfg(test)]
mod tests {
	use glam::{Affine3A, Vec3};

	use super::{Facs, blob, deformations};
	use crate::scene::bones::{FACE_CONTROLS, face_control};

	fn face(values: &[(&str, f32)]) -> [f32; FACE_CONTROLS.len()] {
		let mut face = [0.0; FACE_CONTROLS.len()];
		for (name, value) in values {
			face[FACE_CONTROLS.iter().position(|(known, _)| known == name).unwrap()] = *value;
		}
		face
	}

	fn close(a: Vec3, b: Vec3) -> bool {
		(a - b).length() < 1e-4
	}

	/// The face is one linear blend of the columns: each control's by its value, a corrective's by its
	/// controls' values multiplied (a client: LeftLipCornerPuller and Pucker at 0.5 each draw the
	/// corrective at 0.25, not 0.5), the summed turns read as Rz · Ry · Rx in degrees.
	#[test]
	fn poses_sum_the_columns_weighed_by_the_face() {
		// one face bone, "jaw" (the mesh's second bone); JawDrop moves it down, Pucker turns it, and the
		// two together move it along X
		let values = [[0.0, -0.5, 0.0, 0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 0.0, 0.0, 90.0], [0.25, 0.0, 0.0, 0.0, 0.0, 0.0]];
		for quantized in [false, true] {
			let facs = Facs::parse(&blob(&["jaw"], &["c_JD", "c_PK"], &[[0, 1]], &[], &values, quantized), ["Root", "jaw"].into_iter()).unwrap();
			let poses = facs.poses(&face(&[("JawDrop", 0.5), ("Pucker", 0.5)]), 2);
			assert_eq!(poses[0], None);
			let jaw = poses[1].unwrap();
			assert!(close(jaw.translation.into(), Vec3::new(0.0625, -0.25, 0.0)), "{quantized}: {jaw:?}");
			let half = std::f32::consts::FRAC_1_SQRT_2;
			assert!(close(jaw.transform_vector3(Vec3::X), Vec3::new(half, half, 0.0)), "{quantized}: {jaw:?}");
			assert!(facs.names(1) && !facs.names(0));
			// a face that names none of its controls moves nothing
			assert!(facs.poses(&face(&[("LeftEyeClosed", 1.0)]), 2).iter().all(Option::is_none));
		}
	}

	/// Turns compose as Rz · Ry · Rx (a client: EditableMesh:GetFacsPose of LeftLipCornerPuller, -9.63,
	/// -2.81 and -40.09 degrees, matches it to 1e-5 and no other order).
	#[test]
	fn turns_are_z_then_y_then_x() {
		let facs = Facs::parse(&blob(&["jaw"], &["c_JD"], &[], &[], &[[0.0, 0.0, 0.0, 90.0, 0.0, 90.0]], false), ["jaw"].into_iter()).unwrap();
		let jaw = facs.poses(&face(&[("JawDrop", 1.0)]), 1)[0].unwrap();
		// Rz(90) · Rx(90): X to Y, Y to Z (Rx · Rz would take X to Z)
		assert!(close(jaw.transform_vector3(Vec3::X), Vec3::Y));
		assert!(close(jaw.transform_vector3(Vec3::Y), Vec3::Z));
	}

	/// A blob this does not read draws the head as saved: sizes that do not add up, matrices of another
	/// shape, a column naming a control no FaceControls has (weighed 0).
	#[test]
	fn reads_only_what_adds_up() {
		let good = blob(&["jaw"], &["c_JD", "x_NOPE"], &[], &[], &[[0.0, 1.0, 0.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0, 0.0, 0.0]], true);
		let facs = Facs::parse(&good, ["jaw"].into_iter()).unwrap();
		assert!(facs.poses(&face(&[("JawDrop", 1.0)]), 1)[0].is_some());
		assert_eq!(face_control("x_NOPE"), None);
		for cut in [0, 10, 24, good.len() - 1] {
			assert!(Facs::parse(&good[..cut], ["jaw"].into_iter()).is_none(), "cut at {cut}");
		}
		let mut wrong_rows = good.clone();
		let rows_at = 24 + "jaw\0".len() + "c_JD\0x_NOPE\0".len() + 2;
		wrong_rows[rows_at] = 2;
		assert!(Facs::parse(&wrong_rows, ["jaw"].into_iter()).is_none());
		// a face bone the mesh has no bone of moves nothing
		let other = Facs::parse(&good, ["Root"].into_iter()).unwrap();
		assert!(other.poses(&face(&[("JawDrop", 1.0)]), 1).iter().all(Option::is_none));
	}

	/// A bone's posed CFrame is its parent's times its bind CFrame relative to the parent times its own
	/// pose: a moved jaw takes its children along; each deformation is posed · bind⁻¹.
	#[test]
	fn children_go_with_a_posed_bone() {
		let binds = [Affine3A::IDENTITY, Affine3A::from_translation(Vec3::Y), Affine3A::from_translation(Vec3::new(0.0, 1.0, -1.0))];
		let parents = [None, Some(0), Some(1)];
		let poses = [None, Some(Affine3A::from_translation(Vec3::new(0.0, -0.5, 0.0))), None];
		let deformed = deformations(&binds, &parents, &poses);
		assert_eq!(deformed[0], Affine3A::IDENTITY);
		assert!(close(deformed[1].transform_point3(Vec3::new(0.0, 1.0, -0.5)), Vec3::new(0.0, 0.5, -0.5)));
		assert!(close(deformed[2].transform_point3(Vec3::new(0.0, 1.0, -1.0)), Vec3::new(0.0, 0.5, -1.0)));
	}
}
