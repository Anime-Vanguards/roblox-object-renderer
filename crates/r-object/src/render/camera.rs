//! Cameras: an orbit around the scene's bounds (fitted to the view), a look-at, or an explicit
//! CFrame, with Roblox's vertical field of view.

use glam::{Affine3A, Mat4, Vec3};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "camelCase")]
pub enum CameraSpec {
	/// Looks at the bounds' centre from `yaw` / `pitch` degrees (yaw 0 = in front of the model,
	/// on its -Z side looking +Z; yaw 90 = its right (+X) side; pitch up from the horizon). The
	/// distance fits every corner of the bounds into the view, keeping `padding` (a fraction of
	/// the view) free at the tightest edge, unless `distance` is given.
	#[serde(rename_all = "camelCase")]
	Orbit {
		#[serde(default)]
		yaw: f32,
		#[serde(default = "default_pitch")]
		pitch: f32,
		#[serde(default)]
		distance: Option<f32>,
		#[serde(default = "default_padding")]
		padding: f32,
		#[serde(default)]
		target: Option<[f32; 3]>,
		#[serde(default = "default_fov")]
		fov: f32,
	},
	#[serde(rename_all = "camelCase")]
	LookAt {
		eye: [f32; 3],
		target: [f32; 3],
		#[serde(default = "default_fov")]
		fov: f32,
	},
	/// A Roblox CFrame: position then the rotation matrix by rows (x y z R00 R01 R02 R10 ... R22),
	/// looking down its -Z axis.
	#[serde(rename_all = "camelCase")]
	CFrame {
		components: [f32; 12],
		#[serde(default = "default_fov")]
		fov: f32,
		/// The near plane (studs), 0.1 by default.
		#[serde(default)]
		near: Option<f32>,
	},
}

fn default_pitch() -> f32 {
	20.0
}

fn default_padding() -> f32 {
	0.08
}

pub fn default_fov() -> f32 {
	70.0
}

impl Default for CameraSpec {
	fn default() -> Self {
		CameraSpec::Orbit { yaw: 30.0, pitch: default_pitch(), distance: None, padding: default_padding(), target: None, fov: default_fov() }
	}
}

/// A camera placed for a view.
#[derive(Clone, Copy, Debug)]
pub struct Camera {
	pub eye: Vec3,
	/// Camera-to-world transform (looks down -Z, +Y up).
	pub world: Affine3A,
	/// Vertical field of view, degrees.
	pub fov: f32,
	pub near: f32,
}

impl Camera {
	pub fn view(&self) -> Mat4 {
		Mat4::from(self.world.inverse())
	}

	/// Reversed-Z infinite perspective projection (depth 1 at `near`, 0 at infinity).
	pub fn projection(&self, aspect: f32) -> Mat4 {
		Mat4::perspective_infinite_reverse_rh(self.fov.to_radians(), aspect, self.near)
	}

	pub fn view_projection(&self, aspect: f32) -> Mat4 {
		self.projection(aspect) * self.view()
	}

	/// The world position drawn at pixel `(x, y)` of a `width` x `height` view whose depth buffer holds
	/// `depth` there ([`Camera::projection`]'s: `near / distance along the view`), taken at the pixel's
	/// centre as the rasteriser samples it. `None` where nothing was drawn (depth 0).
	pub fn world_at(&self, (x, y): (u32, u32), (width, height): (u32, u32), depth: f32) -> Option<glam::DVec3> {
		if !(depth > 0.0 && depth.is_finite()) {
			return None;
		}
		let along = self.near as f64 / depth as f64;
		let up = along * ((self.fov as f64).to_radians() * 0.5).tan();
		let right = up * width as f64 / height as f64;
		let ndc_x = (x as f64 + 0.5) / width as f64 * 2.0 - 1.0;
		let ndc_y = 1.0 - (y as f64 + 0.5) / height as f64 * 2.0;
		let [x_axis, y_axis, z_axis] = [self.world.matrix3.x_axis, self.world.matrix3.y_axis, self.world.matrix3.z_axis].map(|axis| Vec3::from(axis).as_dvec3());
		Some(self.eye.as_dvec3() + x_axis * (ndc_x * right) + y_axis * (ndc_y * up) - z_axis * along)
	}

	/// Unprojects clip positions to directions from the camera: its rotation and projection inverted,
	/// the eye at the origin. The inverse view-projection loses the rays' precision far from the origin
	/// (a survey's cameras ~2,050 studs out drew the sky 0.5 % small and 2 px off).
	pub fn ray_unprojection(&self, aspect: f32) -> Mat4 {
		let rotation = Affine3A { matrix3: self.world.matrix3, translation: glam::Vec3A::ZERO };
		(self.projection(aspect) * Mat4::from(rotation.inverse())).inverse()
	}

	/// The key every see-through draw is ordered by, the farthest first: `point`'s depth along the camera's
	/// forward axis, not its distance from the eye (blend-depth-order, the engine 0.747: a part 180 studs
	/// tall at Transparency 0.3 with rows of unlit effects along its top face; from one eye 32 studs out,
	/// looking 10.6 degrees down all four rows draw over the face and looking 7.1 degrees up only the
	/// nearest, the eye unmoved; a row nearer the eye than the part's middle by 16 studs but 8 deeper
	/// along the look draws under; of the 1,260 readings in the 63 frames kept, 1,028 follow this and
	/// 912 follow distance).
	pub fn depth(&self, point: Vec3) -> f32 {
		(point - self.eye).dot(-Vec3::from(self.world.matrix3.z_axis))
	}

	/// This camera exactly, as a spec (a view placed once and drawn by more than one renderer).
	pub fn spec(&self) -> CameraSpec {
		CameraSpec::CFrame { components: self.cframe_components(), fov: self.fov, near: Some(self.near) }
	}

	/// The camera's CFrame components (x y z R00 R01 R02 R10 R11 R12 R20 R21 R22).
	pub fn cframe_components(&self) -> [f32; 12] {
		let m = self.world.matrix3;
		let p = self.world.translation;
		[p.x, p.y, p.z, m.x_axis.x, m.y_axis.x, m.z_axis.x, m.x_axis.y, m.y_axis.y, m.z_axis.y, m.x_axis.z, m.y_axis.z, m.z_axis.z]
	}
}

/// A camera at `eye` looking at `target` as a Roblox client places `CFrame.lookAt(eye, target)` (`client_look_at`); with
/// `R_OBJECT_NO_CLIENT_LOOKAT` as r-object did before, +Z up within 2.6 degrees of straight up or down.
fn look_at(eye: Vec3, target: Vec3, fov: f32, near: f32) -> Camera {
	if client_look_at_enabled() {
		return client_look_at(eye, target, fov, near);
	}
	let forward = (target - eye).normalize_or(Vec3::NEG_Z);
	let up = if forward.y.abs() > 0.999 { Vec3::Z } else { Vec3::Y };
	let right = forward.cross(up).normalize();
	let up = right.cross(forward);
	let world = Affine3A::from_cols(right.into(), up.into(), (-forward).into(), eye.into());
	Camera { eye, world, fov, near }
}

/// Below this `|look x up|^2` a client's `CFrame.lookAt` takes its right vector from X instead of the up vector, then
/// from Y (|look x up| below 5e-7, r-engine's `types::look_along`, measured in Studio 0.747 to the float step).
const LOOK_AT_PARALLEL: f32 = 2.5e-13;

/// A camera as a Roblox client places `CFrame.lookAt(eye, target)`: right `(look x Y).Unit`, up `right x look`, however
/// near straight up or down it looks; only along Y itself is right `(look x X).Unit`. Seen from just above (`eye` 0.01
/// studs off the vertical), +X is down the frame and +Z left. r-object had turned +Z up within 2.6 degrees of the vertical,
/// so its views from above were a client's turned a quarter (the scene board's `grazing/tile-*` and `shapes/*-top`:
/// wedges, shadows and material textures alike), and an orbit's view jumped there whatever its yaw.
fn client_look_at(eye: Vec3, target: Vec3, fov: f32, near: f32) -> Camera {
	let forward = (target - eye).normalize_or(Vec3::NEG_Z);
	let mut right = forward.cross(Vec3::Y);
	if right.length_squared() < LOOK_AT_PARALLEL {
		right = forward.cross(Vec3::X);
		if right.length_squared() < LOOK_AT_PARALLEL {
			right = forward.cross(Vec3::Y);
		}
	}
	let right = right.normalize();
	let up = right.cross(forward);
	let world = Affine3A::from_cols(right.into(), up.into(), (-forward).into(), eye.into());
	Camera { eye, world, fov, near }
}

/// `R_OBJECT_NO_CLIENT_LOOKAT` places look-at and orbit cameras as r-object did before it followed the client's `CFrame.lookAt`
/// (`look_at`).
fn client_look_at_enabled() -> bool {
	static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
	*ENABLED.get_or_init(|| std::env::var_os("R_OBJECT_NO_CLIENT_LOOKAT").is_none())
}

/// A [`CameraSpec`] as a key: its numbers by their bits, so one spec is the same key and nothing else
/// is (0.0 and -0.0, which place the same camera, are two keys: a draw too many, never one too few).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum CameraKey {
	Orbit { yaw: u32, pitch: u32, distance: Option<u32>, padding: u32, target: Option<[u32; 3]>, fov: u32 },
	LookAt { eye: [u32; 3], target: [u32; 3], fov: u32 },
	CFrame { components: [u32; 12], fov: u32, near: Option<u32> },
}

impl CameraSpec {
	pub(crate) fn key(&self) -> CameraKey {
		match self {
			CameraSpec::Orbit { yaw, pitch, distance, padding, target, fov } => CameraKey::Orbit { yaw: yaw.to_bits(), pitch: pitch.to_bits(), distance: distance.map(f32::to_bits), padding: padding.to_bits(), target: target.map(|target| target.map(f32::to_bits)), fov: fov.to_bits() },
			CameraSpec::LookAt { eye, target, fov } => CameraKey::LookAt { eye: eye.map(f32::to_bits), target: target.map(f32::to_bits), fov: fov.to_bits() },
			CameraSpec::CFrame { components, fov, near } => CameraKey::CFrame { components: components.map(f32::to_bits), fov: fov.to_bits(), near: near.map(f32::to_bits) },
		}
	}

	pub fn fov(&self) -> f32 {
		match self {
			CameraSpec::Orbit { fov, .. } | CameraSpec::LookAt { fov, .. } | CameraSpec::CFrame { fov, .. } => *fov,
		}
	}

	/// Where the camera stands when that does not depend on the scene's bounds (an orbit's does).
	pub fn fixed_eye(&self) -> Option<[f32; 3]> {
		match self {
			CameraSpec::Orbit { .. } => None,
			CameraSpec::LookAt { eye, .. } => Some(*eye),
			CameraSpec::CFrame { components, .. } => Some([components[0], components[1], components[2]]),
		}
	}

	/// Places the camera for a `width` x `height` view of `bounds`.
	pub fn place(&self, bounds: Option<(Vec3, Vec3)>, width: u32, height: u32) -> Camera {
		let aspect = width as f32 / height.max(1) as f32;
		match *self {
			CameraSpec::LookAt { eye, target, fov } => {
				let eye = Vec3::from(eye);
				look_at(eye, Vec3::from(target), fov, near_for(eye.distance(Vec3::from(target))))
			}
			CameraSpec::CFrame { components: c, fov, near } => {
				let world = Affine3A::from_cols(
					glam::Vec3A::new(c[3], c[6], c[9]),
					glam::Vec3A::new(c[4], c[7], c[10]),
					glam::Vec3A::new(c[5], c[8], c[11]),
					glam::Vec3A::new(c[0], c[1], c[2]),
				);
				Camera { eye: Vec3::new(c[0], c[1], c[2]), world, fov, near: near.unwrap_or(0.1) }
			}
			CameraSpec::Orbit { yaw, pitch, distance, padding, target, fov } => {
				let bounds = bounds.unwrap_or((Vec3::splat(-1.0), Vec3::splat(1.0)));
				let center = target.map(Vec3::from).unwrap_or((bounds.0 + bounds.1) * 0.5);
				let (direction, fitted) = orbit_fit(bounds, center, yaw, pitch, fov, padding, aspect);
				let distance = distance.unwrap_or(fitted);
				look_at(center + direction * distance, center, fov, near_for(distance))
			}
		}
	}

	/// The camera framing `bounds` rather than what the scene draws (`--frame`, `--focus`): an orbit
	/// with its target and distance fixed for a `width` x `height` view; other cameras are fixed
	/// already.
	pub fn framing(&self, bounds: (Vec3, Vec3), width: u32, height: u32) -> CameraSpec {
		match *self {
			CameraSpec::Orbit { yaw, pitch, distance, padding, target, fov } => {
				let center = target.map(Vec3::from).unwrap_or((bounds.0 + bounds.1) * 0.5);
				let (_, fitted) = orbit_fit(bounds, center, yaw, pitch, fov, padding, width as f32 / height.max(1) as f32);
				CameraSpec::Orbit { yaw, pitch, distance: Some(distance.unwrap_or(fitted)), padding, target: Some(center.into()), fov }
			}
			ref other => other.clone(),
		}
	}
}

/// An orbit's direction from its centre, and the distance that fits every corner of `(min, max)`
/// into a view of `aspect`, keeping `padding` of the view free at the tightest edge.
fn orbit_fit((min, max): (Vec3, Vec3), center: Vec3, yaw: f32, pitch: f32, fov: f32, padding: f32, aspect: f32) -> (Vec3, f32) {
	let (yaw, pitch) = (yaw.to_radians(), pitch.to_radians());
	let direction = Vec3::new(yaw.sin() * pitch.cos(), pitch.sin(), -yaw.cos() * pitch.cos()).normalize();
	let probe = look_at(center + direction, center, fov, 0.1);
	let right = Vec3::from(probe.world.matrix3.x_axis);
	let up = Vec3::from(probe.world.matrix3.y_axis);
	let tan_y = (fov.to_radians() * 0.5).tan() * (1.0 - padding.clamp(0.0, 0.9));
	let tan_x = tan_y * aspect;
	let mut needed: f32 = 0.0;
	for index in 0..8 {
		let corner = Vec3::new(if index & 1 == 0 { min.x } else { max.x }, if index & 2 == 0 { min.y } else { max.y }, if index & 4 == 0 { min.z } else { max.z }) - center;
		let along = corner.dot(direction);
		needed = needed.max(corner.dot(right).abs() / tan_x + along).max(corner.dot(up).abs() / tan_y + along);
	}
	// at least a twentieth of a stud off (the near plane is a hundredth): an effect a fifth of a stud
	// across fills the view (an effect's black hole, which half a stud's floor left a dot)
	(direction, needed.max(0.05))
}

fn near_for(distance: f32) -> f32 {
	(distance * 0.002).clamp(0.01, 0.1)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_direct_camera_keeps_its_field_of_view() {
		for fov in [0.5, 70.0, 130.0] {
			let spec = CameraSpec::LookAt { eye: [0.0, 0.0, 1.0], target: [0.0; 3], fov };
			assert_eq!(spec.place(None, 640, 360).fov, fov);
		}
	}

	#[test]
	fn a_framed_orbit_places_as_the_orbit_of_its_box() {
		let bounds = (Vec3::new(-3.0, 0.0, -1.0), Vec3::new(5.0, 4.0, 2.0));
		let orbit = CameraSpec::Orbit { yaw: 30.0, pitch: 20.0, distance: None, padding: 0.08, target: None, fov: 40.0 };
		let fitted = orbit.place(Some(bounds), 800, 600);
		// framed once, it stands where it would for that box whatever the scene's own bounds
		let framed = orbit.framing(bounds, 800, 600).place(Some((Vec3::splat(-100.0), Vec3::splat(100.0))), 800, 600);
		assert!(fitted.eye.distance(framed.eye) < 1e-4, "{:?} against {:?}", fitted.eye, framed.eye);
	}

	fn components(spec: CameraSpec) -> [f32; 12] {
		spec.place(None, 640, 360).cframe_components()
	}

	fn near(got: [f32; 12], want: [f32; 12]) -> bool {
		got.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-5)
	}

	/// A look-at camera is a client's `CFrame.lookAt`, also when it looks nearly or exactly straight down or up: the
	/// rotation `CFrame.lookAt` gives in Studio 0.747 (r-engine's datatype tests: from the origin to (0, 10, 0),
	/// `0 0 0 0 1 -0 0 -0 -1 -1 0 -0`), and the board's view from 0.01 studs off the vertical (`grazing/tile-*`,
	/// `shapes/*-top`), whose frames r-object drew turned a quarter.
	#[test]
	fn a_look_at_camera_is_the_clients_cframe_look_at() {
		let look = |eye: [f32; 3], target: [f32; 3]| components(CameraSpec::LookAt { eye, target, fov: 50.0 });
		assert!(near(look([0.0, 0.0, 0.0], [0.0, 10.0, 0.0]), [0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, -1.0, -1.0, 0.0, 0.0]));
		// straight down: right (look x X).Unit = +Z, up +X
		assert!(near(look([0.0, 10.0, 0.0], [0.0, 0.0, 0.0]), [0.0, 10.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0]));
		// 0.01 studs off the vertical from 10 up: right -Z, up -X (the frame's top is -X, its right -Z)
		let above = look([0.01, 10.0, -60.0], [0.0, 0.0, -60.0]);
		let (right, up) = ([above[3], above[6], above[9]], [above[4], above[7], above[10]]);
		assert!((right[2] + 1.0).abs() < 1e-5 && right[0].abs() < 1e-5, "right {right:?}");
		assert!((up[0] + 1.0).abs() < 1e-5 && up[2].abs() < 1e-5, "up {up:?}");
		// off the vertical: right (look x Y).Unit, up right x look
		let oblique = look([7.0, 6.0, 9.0], [0.0, 1.5, 0.0]);
		let forward = (Vec3::new(0.0, 1.5, 0.0) - Vec3::new(7.0, 6.0, 9.0)).normalize();
		let right = forward.cross(Vec3::Y).normalize();
		assert!(right.distance(Vec3::new(oblique[3], oblique[6], oblique[9])) < 1e-6);
		assert!(right.cross(forward).distance(Vec3::new(oblique[4], oblique[7], oblique[10])) < 1e-6);
	}

	/// An orbit looking nearly straight down keeps its yaw: the frame's up is the way it looks, as at any other pitch
	/// (r-object had turned +Z up past 87.4 degrees whatever the yaw)
	#[test]
	fn an_orbit_from_nearly_above_keeps_its_yaw() {
		let bounds = Some((Vec3::splat(-1.0), Vec3::splat(1.0)));
		for (yaw, pitch) in [(30.0f32, 88.0f32), (120.0, 89.5), (-75.0, 87.0)] {
			let camera = CameraSpec::Orbit { yaw, pitch, distance: Some(10.0), padding: 0.08, target: None, fov: 50.0 }.place(bounds, 640, 360);
			let up = Vec3::from(camera.world.matrix3.y_axis);
			// the orbit stands at (sin yaw, -cos yaw) of the centre, so the frame's up points the other way
			let away = Vec3::new(-yaw.to_radians().sin(), 0.0, yaw.to_radians().cos());
			assert!(up.dot(away) > 0.99, "yaw {yaw} pitch {pitch}: up {up:?}");
		}
	}
}
