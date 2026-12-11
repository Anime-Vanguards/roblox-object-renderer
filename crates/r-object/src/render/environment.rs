//! Sky-derived lighting: the skybox cube, its irradiance (9 SH coefficients), a prefiltered
//! specular cube, the split-sum BRDF lookup table, and the sun's direction and colour.
//!
//! Cube faces are filled through [`cube_direction`] — the texel → direction table every graphics
//! API shares — from [`roblox_sky_direction`], Roblox's skybox face layout, so the hardware lookup
//! returns Roblox's sky for any direction.

use glam::{Vec2, Vec3};
use rayon::prelude::*;

/// Linear RGB radiance images for the six cube faces in API order (+X, -X, +Y, -Y, +Z, -Z).
#[derive(Clone)]
pub struct CubeImage {
	pub size: u32,
	pub faces: [Vec<Vec3>; 6],
}

/// The direction of texel (s, t) of a cube face (s, t in 0..1, t downward).
pub fn cube_direction(face: usize, s: f32, t: f32) -> Vec3 {
	let sc = 2.0 * s - 1.0;
	let tc = 2.0 * t - 1.0;
	let direction = match face {
		0 => Vec3::new(1.0, -tc, -sc),
		1 => Vec3::new(-1.0, -tc, sc),
		2 => Vec3::new(sc, 1.0, tc),
		3 => Vec3::new(sc, -1.0, -tc),
		4 => Vec3::new(sc, -tc, 1.0),
		_ => Vec3::new(-sc, -tc, -1.0),
	};
	direction.normalize()
}

/// The cube face and (s, t) a direction samples.
pub fn cube_lookup(direction: Vec3) -> (usize, f32, f32) {
	let a = direction.abs();
	let (face, sc, tc, ma) = if a.x >= a.y && a.x >= a.z {
		if direction.x > 0.0 { (0, -direction.z, -direction.y, a.x) } else { (1, direction.z, -direction.y, a.x) }
	} else if a.y >= a.z {
		if direction.y > 0.0 { (2, direction.x, direction.z, a.y) } else { (3, direction.x, -direction.z, a.y) }
	} else if direction.z > 0.0 {
		(4, direction.x, -direction.y, a.z)
	} else {
		(5, -direction.x, -direction.y, a.z)
	};
	(face, (sc / ma + 1.0) * 0.5, (tc / ma + 1.0) * 0.5)
}

/// Roblox's skybox: which Sky image (Bk, Dn, Ft, Lf, Rt, Up = 0..5) a direction falls on, and
/// where (u right, v down) in it. Measured on Studio's default sky (`sky-faces`,
/// tools/analysis/sky_faces.py, correlation ≥ 0.987): Ft at -Z and Bk at +Z, upright seen from
/// inside; Lf at +X and Rt at -X (named from the viewer's back, as many skybox formats do); Up and
/// Dn turned a quarter turn (u runs towards -Z, v towards -X on Up and +X on Dn).
pub fn roblox_sky_direction(direction: Vec3) -> (usize, f32, f32) {
	let a = direction.abs();
	let (image, u, v) = if a.x >= a.y && a.x >= a.z {
		if direction.x > 0.0 {
			// Lf: looking +X, right is +Z
			(3, direction.z / a.x, -direction.y / a.x)
		} else {
			// Rt: looking -X, right is -Z
			(4, -direction.z / a.x, -direction.y / a.x)
		}
	} else if a.y >= a.z {
		if direction.y > 0.0 {
			(5, -direction.z / a.y, -direction.x / a.y)
		} else {
			(1, -direction.z / a.y, direction.x / a.y)
		}
	} else if direction.z > 0.0 {
		// Bk: looking +Z, right is -X
		(0, -direction.x / a.z, -direction.y / a.z)
	} else {
		// Ft: looking -Z, right is +X
		(2, direction.x / a.z, -direction.y / a.z)
	};
	(image, (u + 1.0) * 0.5, (v + 1.0) * 0.5)
}

/// A decoded sky face, row-major.
pub struct SkyFace {
	pub width: u32,
	pub height: u32,
	pub pixels: SkyPixels,
}

/// A sky face's texels: their linear radiance, or an 8-bit image's RGBA texels with the radiance of
/// each channel value, worked out as a texel is read (the same floats: a 1024² face held as radiance
/// took 12 MB, and the default sky's six faces with their copies 130 MB while its maps were made).
pub enum SkyPixels {
	Radiance(Vec<Vec3>),
	Texels { rgba: Vec<u8>, radiance: Box<[f32; 256]> },
}

impl SkyFace {
	/// The RGBA8 texels of a face made from them.
	pub fn texels(&self) -> Option<&[u8]> {
		match &self.pixels {
			SkyPixels::Texels { rgba, .. } => Some(rgba),
			SkyPixels::Radiance(_) => None,
		}
	}

	/// The radiance of texel (x, y).
	pub fn texel(&self, x: u32, y: u32) -> Vec3 {
		let index = (y * self.width + x) as usize;
		match &self.pixels {
			SkyPixels::Radiance(pixels) => pixels[index],
			SkyPixels::Texels { rgba, radiance } => Vec3::new(radiance[rgba[index * 4] as usize], radiance[rgba[index * 4 + 1] as usize], radiance[rgba[index * 4 + 2] as usize]),
		}
	}

	fn sample(&self, u: f32, v: f32) -> Vec3 {
		let x = (u * self.width as f32 - 0.5).clamp(0.0, self.width as f32 - 1.0);
		let y = (v * self.height as f32 - 0.5).clamp(0.0, self.height as f32 - 1.0);
		let (x0, y0) = (x.floor() as u32, y.floor() as u32);
		let (x1, y1) = ((x0 + 1).min(self.width - 1), (y0 + 1).min(self.height - 1));
		let (fx, fy) = (x - x0 as f32, y - y0 as f32);
		let top = self.texel(x0, y0).lerp(self.texel(x1, y0), fx);
		let bottom = self.texel(x0, y1).lerp(self.texel(x1, y1), fx);
		top.lerp(bottom, fy)
	}
}

/// An image's own first level at most `most` texels a side, as a Roblox client makes it for its sky light (each
/// level half the one above, its texels read bilinearly at their centres from the stored values, odd sides
/// rounded down: a 2 x 7 image's 1 x 3 level takes a third of row 0 and two thirds of row 1, all of row 3, none of
/// rows 2 and 4; [`own_level_ambient`]): its size and its texels' stored values (0 to 1), from the image's RGBA8
/// texels.
pub fn own_level(width: u32, height: u32, rgba: &[u8], most: u32) -> (u32, u32, Vec<Vec3>) {
	let (mut width, mut height) = (width.max(1), height.max(1));
	let mut level: Vec<Vec3> = (0..(width * height) as usize).map(|index| Vec3::new(rgba[index * 4] as f32, rgba[index * 4 + 1] as f32, rgba[index * 4 + 2] as f32) / 255.0).collect();
	while width.max(height) > most.max(1) {
		let (half_width, half_height) = ((width / 2).max(1), (height / 2).max(1));
		let at = |x: u32, y: u32| level[(y * width + x) as usize];
		let mut half = Vec::with_capacity((half_width * half_height) as usize);
		for y in 0..half_height {
			let v = ((y as f32 + 0.5) / half_height as f32 * height as f32 - 0.5).clamp(0.0, (height - 1) as f32);
			let (y0, fy) = (v.floor() as u32, v.fract());
			let y1 = (y0 + 1).min(height - 1);
			for x in 0..half_width {
				let u = ((x as f32 + 0.5) / half_width as f32 * width as f32 - 0.5).clamp(0.0, (width - 1) as f32);
				let (x0, fx) = (u.floor() as u32, u.fract());
				let x1 = (x0 + 1).min(width - 1);
				half.push(at(x0, y0).lerp(at(x1, y0), fx).lerp(at(x0, y1).lerp(at(x1, y1), fx), fy));
			}
		}
		(level, width, height) = (half, half_width, half_height);
	}
	(width, height, level)
}

/// The direction of (u, v) on Roblox's skybox image `image` (Bk, Dn, Ft, Lf, Rt, Up = 0..5; u right, v down),
/// [`roblox_sky_direction`]'s inverse, not normalised.
pub fn roblox_image_direction(image: usize, u: f32, v: f32) -> Vec3 {
	let (a, b) = (2.0 * u - 1.0, 2.0 * v - 1.0);
	match image {
		0 => Vec3::new(-a, -b, 1.0),
		1 => Vec3::new(b, -1.0, -a),
		2 => Vec3::new(a, -b, -1.0),
		3 => Vec3::new(1.0, -b, a),
		4 => Vec3::new(-1.0, -b, -a),
		_ => Vec3::new(-b, 1.0, -a),
	}
}

/// The solid angle a cube face's rectangle [a0, a1] x [b0, b1] (its coordinates, -1 to 1) spans from its centre.
fn face_solid_angle(a0: f32, a1: f32, b0: f32, b1: f32) -> f32 {
	let corner = |a: f32, b: f32| (a * b).atan2((a * a + b * b + 1.0).sqrt());
	corner(a1, b1) - corner(a0, b1) - corner(a1, b0) + corner(a0, b0)
}

/// The scale of the sky light [`own_level_ambient`] gives against [`CubeImage::ambient_cube`]'s (both under the
/// render's sky light scale): fitted on 41 skies of the client's whose images are not all square powers of two
/// (fixtures/sky-images.luau "ball", R27), the light per axis within 0.0027 of the client's, its median 0.6 %.
pub const OWN_LEVEL_LIGHT: f32 = 0.989;

/// The sky's light along the six axes, +X, -X, +Y, -Y, +Z, -Z, as a Roblox client takes it when one of the
/// skybox's images is not a square power of two: from each image's own level ([`own_level`]; `faces` in Bk, Dn,
/// Ft, Lf, Rt, Up order, their texels' radiance), each texel lighting along its centre's direction with the solid
/// angle it covers, the clamped cosine to each axis summed and divided by π, not by the weights there are (six
/// images of 2 x 7 texels, a column each, leave the four side axes 0.6-0.7 of what that gives), under the time
/// of day's tint by halves ([`CubeImage::tinted_by_halves`]). A Roblox client, 0.747 in the sim (fixtures/
/// sky-images.luau "ball": a white ball lit by such skies alone, its six-colour cube fitted, two sessions alike to
/// 0.0001): one white texel of a 2 x 7 front image lights the front's axis alone from row 3, nothing from rows 2
/// and 4, and up and down from rows 0-1 and 5-6, never the sides; a 3 x 3's middle texel the front's axis alone; 2 x
/// 4, 4 x 2 and every other image as this gives, within 0.0027 of the client's light (the square powers of two's
/// [`CubeImage::ambient_cube`] gave up to 0.25 off).
pub fn own_level_ambient(faces: &[SkyFace; 6], tint: Option<(Vec3, Vec3)>) -> [Vec3; 6] {
	let axes = [Vec3::X, Vec3::NEG_X, Vec3::Y, Vec3::NEG_Y, Vec3::Z, Vec3::NEG_Z];
	let mut light = [Vec3::ZERO; 6];
	let along = |n: u32, size: u32| 2.0 * n as f32 / size as f32 - 1.0;
	for (image, face) in faces.iter().enumerate() {
		let (width, height) = (face.width.max(1), face.height.max(1));
		for y in 0..height {
			for x in 0..width {
				let direction = roblox_image_direction(image, (x as f32 + 0.5) / width as f32, (y as f32 + 0.5) / height as f32).normalize();
				let solid = face_solid_angle(along(x, width), along(x + 1, width), along(y, height), along(y + 1, height));
				let mut colour = face.texel(x, y);
				if let Some((above, below)) = tint {
					let shown = if direction.y > 0.0 { above } else { below };
					colour *= shown * shown;
				}
				for (index, axis) in axes.iter().enumerate() {
					light[index] += colour * (axis.dot(direction).max(0.0) * solid);
				}
			}
		}
	}
	light.map(|value| value * (OWN_LEVEL_LIGHT / std::f32::consts::PI))
}

/// SkyboxOrientation's turn of the skybox: a direction in the world looks along `rotation ·
/// direction` in its images. Rz · Rx · Ry (sky-elements: (10, 20, 30) degrees 94 / 92 % within 2 of
/// 255 front / up, 5 / 13 % as Ry · Rx · Rz; single axes alike either way).
pub fn sky_rotation(orientation_degrees: Vec3) -> glam::Mat3 {
	glam::Mat3::from_euler(glam::EulerRot::ZXY, orientation_degrees.z.to_radians(), orientation_degrees.x.to_radians(), orientation_degrees.y.to_radians()).transpose()
}

/// Builds the sky cube from the six Roblox skybox images (Bk, Dn, Ft, Lf, Rt, Up).
pub fn sky_cube(images: &[SkyFace; 6], size: u32, orientation_degrees: Vec3) -> CubeImage {
	let rotation = sky_rotation(orientation_degrees);
	cube_from(size, |_, _, direction| {
		let (image, u, v) = roblox_sky_direction(rotation * direction);
		images[image].sample(u, v)
	})
}

/// A cube of `size` texels a face from each texel's face, index on it and direction, the texels in
/// parallel.
fn cube_from(size: u32, texel: impl Fn(usize, usize, Vec3) -> Vec3 + Sync) -> CubeImage {
	let faces: Vec<Vec<Vec3>> = (0..6)
		.map(|face| {
			(0..size * size)
				.into_par_iter()
				.map(|index| {
					let (x, y) = (index % size, index / size);
					texel(face, index as usize, cube_direction(face, (x as f32 + 0.5) / size as f32, (y as f32 + 0.5) / size as f32))
				})
				.collect()
		})
		.collect();
	CubeImage { size, faces: faces.try_into().unwrap_or_else(|_| unreachable!()) }
}

/// A plain sky for when no skybox images are available: a vertical gradient.
pub fn gradient_cube(size: u32, zenith: Vec3, horizon: Vec3, ground: Vec3) -> CubeImage {
	let faces: Vec<Vec<Vec3>> = (0..6)
		.map(|face| {
			let mut pixels = Vec::with_capacity((size * size) as usize);
			for y in 0..size {
				for x in 0..size {
					let direction = cube_direction(face, (x as f32 + 0.5) / size as f32, (y as f32 + 0.5) / size as f32);
					let color = if direction.y >= 0.0 { horizon.lerp(zenith, direction.y.powf(0.6)) } else { horizon.lerp(ground, (-direction.y).powf(0.4)) };
					pixels.push(color);
				}
			}
			pixels
		})
		.collect();
	CubeImage { size, faces: faces.try_into().unwrap_or_else(|_| unreachable!()) }
}

impl CubeImage {
	pub fn sample(&self, direction: Vec3) -> Vec3 {
		let (face, s, t) = cube_lookup(direction);
		let size = self.size;
		let x = ((s * size as f32) as u32).min(size - 1);
		let y = ((t * size as f32) as u32).min(size - 1);
		self.faces[face][(y * size + x) as usize]
	}

	/// Bilinear lookup that continues across face edges (a texel beyond an edge is the neighbouring
	/// face's texel in that direction), like a GPU's seamless cube filtering.
	pub fn sample_bilinear(&self, direction: Vec3) -> Vec3 {
		let (face, s, t) = cube_lookup(direction);
		let size = self.size as f32;
		let (x, y) = (s * size - 0.5, t * size - 0.5);
		let (x0, y0) = (x.floor(), y.floor());
		let (fx, fy) = (x - x0, y - y0);
		let texel = |xi: f32, yi: f32| -> Vec3 {
			if xi >= 0.0 && yi >= 0.0 && xi < size && yi < size {
				self.faces[face][(yi as u32 * self.size + xi as u32) as usize]
			} else {
				self.sample(cube_direction(face, (xi + 0.5) / size, (yi + 0.5) / size))
			}
		};
		let top = texel(x0, y0).lerp(texel(x0 + 1.0, y0), fx);
		let bottom = texel(x0, y0 + 1.0).lerp(texel(x0 + 1.0, y0 + 1.0), fx);
		top.lerp(bottom, fy)
	}

	/// Every texel times the time of day's tint along its direction ([`tint_at`]).
	pub fn tinted(&self, tint: (Vec3, Vec3)) -> CubeImage {
		cube_from(self.size, |face, index, direction| self.faces[face][index] * tint_at(tint, direction))
	}

	/// Every texel times the time of day's tint as the sky's light takes it: the colour above the
	/// horizon for every direction above it and the one below for every direction under it, not
	/// blended as the drawn sky ([`tint_at`]; light-night-sky's sky runs, the default skybox lighting a
	/// floor, a wall and tilted tiles by itself at ClockTime 0-22: Studio's light over r-object's with the
	/// drawn sky's blend 0.47-0.85 on the floor at twilight and 1.11-1.53 at midnight, now 0.95-1.08,
	/// midnight's walls 1.05-1.15).
	/// Every texel times the time of day's tint as the sky drawn through an Atmosphere's haze takes it
	/// ([`hazed_tint_at`]).
	pub fn tinted_under_haze(&self, tint: (Vec3, Vec3)) -> CubeImage {
		cube_from(self.size, |face, index, direction| self.faces[face][index] * hazed_tint_at(tint, direction))
	}

	pub fn tinted_by_halves(&self, (above, below): (Vec3, Vec3)) -> CubeImage {
		cube_from(self.size, |face, index, direction| {
			let shown = if direction.y > 0.0 { above } else { below };
			self.faces[face][index] * shown * shown
		})
	}

	/// Box-filtered half-size cube.
	pub fn downsample(&self) -> CubeImage {
		let size = (self.size / 2).max(1);
		let faces: Vec<Vec<Vec3>> = self
			.faces
			.iter()
			.map(|face| {
				let mut pixels = Vec::with_capacity((size * size) as usize);
				for y in 0..size {
					for x in 0..size {
						let at = |dx: u32, dy: u32| face[((y * 2 + dy).min(self.size - 1) * self.size + (x * 2 + dx).min(self.size - 1)) as usize];
						pixels.push((at(0, 0) + at(1, 0) + at(0, 1) + at(1, 1)) * 0.25);
					}
				}
				pixels
			})
			.collect();
		CubeImage { size, faces: faces.try_into().unwrap_or_else(|_| unreachable!()) }
	}

	/// Projects radiance onto 9 real SH coefficients (bands 0-2), basis order
	/// Y00, Y1-1 (y), Y10 (z), Y11 (x), Y2-2 (xy), Y2-1 (yz), Y20, Y21 (xz), Y22 (x²-y²).
	pub fn sh9(&self) -> [Vec3; 9] {
		let mut coefficients = [Vec3::ZERO; 9];
		let mut weight_sum = 0.0;
		let size = self.size;
		for face in 0..6 {
			for y in 0..size {
				for x in 0..size {
					let s = (x as f32 + 0.5) / size as f32;
					let t = (y as f32 + 0.5) / size as f32;
					let (sc, tc) = (2.0 * s - 1.0, 2.0 * t - 1.0);
					// solid angle of the texel
					let weight = 4.0 / ((1.0 + sc * sc + tc * tc).powf(1.5) * (size * size) as f32);
					let direction = cube_direction(face, s, t);
					let color = self.faces[face][(y * size + x) as usize];
					let basis = sh_basis(direction);
					for index in 0..9 {
						coefficients[index] += color * basis[index] * weight;
					}
					weight_sum += weight;
				}
			}
		}
		let normalize = 4.0 * std::f32::consts::PI / weight_sum;
		coefficients.map(|value| value * normalize)
	}

	/// The sky light along the six axes, +X, -X, +Y, -Y, +Z, -Z: the clamped-cosine average of the
	/// cube's texels (by solid angle) around each axis, what a surface of albedo 1 facing that way
	/// reflects (irradiance / π; a uniform sky gives its radiance). Studio's sky light is this ambient
	/// cube of the sky box-filtered to 4 x 4 texels a face, blended by the normal's squared
	/// components (shaders/common.wgsl `sky_light`; notes/render.md "Sky").
	pub fn ambient_cube(&self) -> [Vec3; 6] {
		let axes = [Vec3::X, Vec3::NEG_X, Vec3::Y, Vec3::NEG_Y, Vec3::Z, Vec3::NEG_Z];
		let mut light = [Vec3::ZERO; 6];
		let mut weights = [0.0f32; 6];
		let size = self.size;
		for face in 0..6 {
			for y in 0..size {
				for x in 0..size {
					let s = (x as f32 + 0.5) / size as f32;
					let t = (y as f32 + 0.5) / size as f32;
					let (sc, tc) = (2.0 * s - 1.0, 2.0 * t - 1.0);
					let weight = 4.0 / ((1.0 + sc * sc + tc * tc).powf(1.5) * (size * size) as f32);
					let direction = cube_direction(face, s, t);
					let color = self.faces[face][(y * size + x) as usize];
					for (index, axis) in axes.iter().enumerate() {
						let cosine = axis.dot(direction).max(0.0) * weight;
						light[index] += color * cosine;
						weights[index] += cosine;
					}
				}
			}
		}
		std::array::from_fn(|index| light[index] / weights[index])
	}
}

fn sh_basis(d: Vec3) -> [f32; 9] {
	[
		0.282095,
		0.488603 * d.y,
		0.488603 * d.z,
		0.488603 * d.x,
		1.092548 * d.x * d.y,
		1.092548 * d.y * d.z,
		0.315392 * (3.0 * d.z * d.z - 1.0),
		1.092548 * d.x * d.z,
		0.546274 * (d.x * d.x - d.y * d.y),
	]
}

fn hammersley(index: u32, count: u32) -> Vec2 {
	Vec2::new(index as f32 / count as f32, index.reverse_bits() as f32 * 2.328_306_4e-10)
}

fn importance_sample_ggx(xi: Vec2, roughness: f32, normal: Vec3) -> Vec3 {
	let (tangent, bitangent) = tangent_frame(normal);
	about(ggx_half(xi, roughness), normal, tangent, bitangent)
}

/// A GGX half vector about +Z.
fn ggx_half(xi: Vec2, roughness: f32) -> Vec3 {
	let a = roughness * roughness;
	let phi = 2.0 * std::f32::consts::PI * xi.x;
	let cos_theta = ((1.0 - xi.y) / (1.0 + (a * a - 1.0) * xi.y)).sqrt();
	let sin_theta = (1.0 - cos_theta * cos_theta).max(0.0).sqrt();
	Vec3::new(sin_theta * phi.cos(), sin_theta * phi.sin(), cos_theta)
}

/// The tangent and bitangent a half vector about +Z is turned about `normal` with.
fn tangent_frame(normal: Vec3) -> (Vec3, Vec3) {
	let up = if normal.z.abs() < 0.999 { Vec3::Z } else { Vec3::X };
	let tangent = up.cross(normal).normalize();
	(tangent, normal.cross(tangent))
}

fn about(h: Vec3, normal: Vec3, tangent: Vec3, bitangent: Vec3) -> Vec3 {
	(tangent * h.x + bitangent * h.y + normal * h.z).normalize()
}

/// The specular mip chain: level 0 is the sky at 128 texels a side, each further level half the size and GGX-filtered
/// (N = V = R) at roughness `i / (levels - 1)` from the level before it, so the blur accumulates down the chain: 6
/// levels, looked up at lod 5 · (0.089 + 0.911 roughness) (shaders/mesh.wgsl). Every level is kept as a Roblox client
/// keeps it, [`stored`], which the first filtered level loses more to ([`FIRST_LEVEL`]). Read from what a client's
/// passes write after a Sky changes (0.747, R11G11B10 levels, light 1 a white sky): from the client's own level 0 this
/// chain's levels hold 1.002 to 1.005 of its light under the default sky, 0.991 to 0.999 under a white one and 1.002
/// (level 1) to 1.036 (level 5) under one of bright patches on dark; shapes within 0.3 to 2 % a texel (levels 3 to 5;
/// 5 to 9 % on the patches' levels 1 and 2, which the client filters in fewer samples).
pub fn prefilter_specular(source: &CubeImage, levels: u32) -> Vec<CubeImage> {
	let [chain] = prefilter_specular_all([source], levels);
	chain
}

/// [`prefilter_specular`] of cubes of one size together: each sample's direction is worked out once
/// for all of them, and every level's rows are filtered in parallel (a clip whose Lighting changes
/// filters a chain, and the haze's, each frame). The first is the sky's light, the others' texels are shares.
pub fn prefilter_specular_all<const N: usize>(sources: [&CubeImage; N], levels: u32) -> [Vec<CubeImage>; N] {
	let mut chains: [Vec<CubeImage>; N] = sources.map(|source| vec![CubeImage { size: source.size, faces: source.faces.each_ref().map(|face| face.iter().map(|&texel| stored(texel)).collect()) }]);
	let samples = 128u32;
	for level in 1..levels as usize {
		let roughness = level as f32 / (levels - 1) as f32;
		let previous: [&CubeImage; N] = std::array::from_fn(|index| &chains[index][level - 1]);
		let size = (previous.first().map_or(1, |cube| cube.size) / 2).max(1);
		let halves: Vec<Vec3> = (0..samples).map(|index| ggx_half(hammersley(index, samples), roughness)).collect();
		let rows: Vec<[Vec<Vec3>; N]> = (0..6 * size)
			.into_par_iter()
			.map(|row| {
				let (face, y) = ((row / size) as usize, row % size);
				let mut pixels: [Vec<Vec3>; N] = std::array::from_fn(|_| Vec::with_capacity(size as usize));
				for x in 0..size {
					let normal = cube_direction(face, (x as f32 + 0.5) / size as f32, (y as f32 + 0.5) / size as f32);
					let (tangent, bitangent) = tangent_frame(normal);
					let mut sums = [Vec3::ZERO; N];
					let mut weight = 0.0;
					for &half in &halves {
						let h = about(half, normal, tangent, bitangent);
						let l = 2.0 * normal.dot(h) * h - normal;
						let n_dot_l = normal.dot(l);
						if n_dot_l > 0.0 {
							for (sum, cube) in sums.iter_mut().zip(previous) {
								*sum += cube.sample_bilinear(l) * n_dot_l;
							}
							weight += n_dot_l;
						}
					}
					for (index, (pixels, sum)) in pixels.iter_mut().zip(sums).enumerate() {
						let kept = if level == 1 && index == 0 { FIRST_LEVEL } else { Vec3::ONE };
						pixels.push(stored(if weight > 0.0 { sum / weight * kept } else { Vec3::ZERO }));
					}
				}
				pixels
			})
			.collect();
		for (index, chain) in chains.iter_mut().enumerate() {
			let faces: [Vec<Vec3>; 6] = std::array::from_fn(|face| rows[face * size as usize..(face + 1) * size as usize].iter().flat_map(|row| row[index].iter().copied()).collect());
			chain.push(CubeImage { size, faces });
		}
	}
	chains
}

/// r-object's radiance of a light of 1 in a Roblox client's scene target (x = 7.75 c² of its colour c, light 4 c²).
const LIGHT_UNIT: f32 = 1.9375;

/// What the first filtered level of the specular chain keeps of the sky's light: a client filters it from a chain of
/// halved copies, each stored again ([`prefilter_specular`]; from level 0 the default sky's level 1 holds 0.977 (red,
/// green) and 0.958 (blue) in a client, 0.993 and 0.986 filtered and stored once).
const FIRST_LEVEL: Vec3 = Vec3::new(0.985, 0.985, 0.973);

/// What an R11G11B10 float texel keeps of a colour: its mantissas cut to 6 bits (red, green) and 5
/// (blue), rounded towards zero, a mean loss of 0.35 · 2⁻⁶ and 0.35 · 2⁻⁵ (as Studio's bloom levels
/// keep theirs, shaders/bloom.wgsl), in a client's unit, a white sky's light ([`LIGHT_UNIT`]).
pub fn stored(color: Vec3) -> Vec3 {
	let cut = |value: f32, mask: u32| f32::from_bits((value / LIGHT_UNIT).max(0.0).to_bits() & mask) * LIGHT_UNIT;
	Vec3::new(cut(color.x, 0xfffe_0000), cut(color.y, 0xfffe_0000), cut(color.z, 0xfffc_0000))
}

/// Split-sum BRDF table (Karis 2013) laid out like Studio's: x = roughness, y = N·V (texel
/// centres) → (scale, bias) of F0. GGX with α = roughness² and the height-correlated Smith
/// visibility: Studio's own table (`brdfLUT.dds`, [`studio_brdf_lut`]) is that within 0.002, where
/// Schlick-GGX (k = α / 2) is 0.15 lower at grazing angles (roughness 0.5, N·V 0.25: 0.606 against
/// 0.757).
pub fn brdf_lut(size: u32) -> Vec<[f32; 2]> {
	(0..size * size)
		.into_par_iter()
		.map(|index| split_sum_brdf(((index % size) as f32 + 0.5) / size as f32, ((index / size) as f32 + 0.5) / size as f32, 512))
		.collect()
}

/// One entry of [`brdf_lut`]: (scale, bias) of F0 at a roughness and N·V.
pub fn split_sum_brdf(roughness: f32, n_dot_v: f32, samples: u32) -> [f32; 2] {
	let v = Vec3::new((1.0 - n_dot_v * n_dot_v).sqrt(), 0.0, n_dot_v);
	let a2 = (roughness * roughness).powi(2);
	let (mut a, mut b) = (0.0f32, 0.0f32);
	for sample in 0..samples {
		let h = importance_sample_ggx(hammersley(sample, samples), roughness, Vec3::Z);
		let l = 2.0 * v.dot(h) * h - v;
		let n_dot_l = l.z;
		if n_dot_l > 0.0 {
			let n_dot_h = h.z.max(1e-6);
			let v_dot_h = v.dot(h).max(0.0);
			let g = 2.0 * n_dot_v * n_dot_l / (n_dot_l * (n_dot_v * n_dot_v * (1.0 - a2) + a2).sqrt() + n_dot_v * (n_dot_l * n_dot_l * (1.0 - a2) + a2).sqrt());
			let g_vis = g * v_dot_h / (n_dot_h * n_dot_v);
			let fc = (1.0 - v_dot_h).powi(5);
			a += (1.0 - fc) * g_vis;
			b += fc * g_vis;
		}
	}
	[a / samples as f32, b / samples as f32]
}

/// Studio's split-sum table (`PlatformContent/pc/textures/brdfLUT.dds`): its side and its texels
/// as raw half floats (scale, bias), in [`brdf_lut`]'s layout. None unless the file is a square
/// DX10 DDS of DXGI_FORMAT_R16G16_FLOAT.
pub fn studio_brdf_lut(bytes: &[u8]) -> Option<(u32, Vec<u16>)> {
	if bytes.len() < 148 || &bytes[0..4] != b"DDS " || &bytes[84..88] != b"DX10" {
		return None;
	}
	let u32_at = |offset: usize| u32::from_le_bytes([bytes[offset], bytes[offset + 1], bytes[offset + 2], bytes[offset + 3]]);
	let (height, width) = (u32_at(12), u32_at(16));
	if u32_at(128) != 34 || width != height || width == 0 {
		return None;
	}
	let data = bytes.get(148..148 + (width * height * 4) as usize)?;
	Some((width, data.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect()))
}

/// Direction towards the sun for a clock time and latitude, as `Lighting:GetSunDirection()` returns
/// it (fitted to Studio 0.741 samples within 1e-4, notes/sun-samples.txt): the sun circles the Z
/// axis, its circle tilted by `latitude - 23.5` degrees.
pub fn sun_direction(clock_time: f32, latitude_degrees: f32) -> Vec3 {
	let hour_angle = (clock_time - 12.0) / 24.0 * std::f32::consts::TAU;
	let tilt = (latitude_degrees - 23.5).to_radians();
	Vec3::new(-hour_angle.sin() * tilt.cos(), hour_angle.cos() * tilt.cos(), tilt.sin())
}

/// `Lighting:GetMoonDirection()`: the sun's direction mirrored in X and Y.
pub fn moon_direction(clock_time: f32, latitude_degrees: f32) -> Vec3 {
	let sun = sun_direction(clock_time, latitude_degrees);
	Vec3::new(-sun.x, -sun.y, sun.z)
}

/// The one directional light Lighting gives: where it comes from and its strength per channel as a
/// share of Brightness (a white surface facing it reaches this · Brightness, tinted by
/// ColorShift_Top).
#[derive(Clone, Copy, Debug)]
pub struct DirectLight {
	pub direction: Vec3,
	pub strength: Vec3,
}

/// The directional light's strength per channel by ClockTime, as its square root (a display value), linear
/// between, round the clock, whatever the light's height or the latitude. Read in a Roblox client's scene
/// target (0.747: a white plate turned to the light at 64 ClockTimes, against the same at noon, every value the
/// keys' to 0.0001): yellow first at sunrise, the half hour's blue a quarter hour behind; 2/15 in the evening,
/// rising to 4/15 at midnight and falling to 2/15 at 5, none at 6.
const LIGHT_STRENGTH: [(f32, [f32; 3]); 10] = [
	(0.0, [4.0 / 15.0; 3]),
	(5.0, [2.0 / 15.0; 3]),
	(6.0, [0.0; 3]),
	(6.125, [0.8, 0.8, 0.0]),
	(6.5, [1.0; 3]),
	(17.5, [1.0; 3]),
	(17.75, [2.0 / 15.0, 2.0 / 15.0, 0.1]),
	(18.0, [2.0 / 15.0, 1.0 / 15.0, 1.0 / 15.0]),
	(18.5, [2.0 / 15.0; 3]),
	(24.0, [4.0 / 15.0; 3]),
];
/// With the sky's light on, the light is at least this much of EnvironmentDiffuseScale (as its square root),
/// whatever the hour (the client's: 0.21775-0.21777 of noon's at 0, 4.5, 5.75, 18, 18.5 and 20 o'clock at
/// EnvironmentDiffuseScale 1); white, shadowing as the sun, ColorShift_Top tinting it; none of it from
/// Ambient, OutdoorAmbient or EnvironmentSpecularScale (light-night-terms, -twilight).
const NIGHT_SKY_LIGHT: f32 = 7.0 / 15.0;
/// The sun lights from this ClockTime to as long before midnight, below the horizon at either end, the moon
/// the rest (the client: the moon at 4.6875 and 19.3125, the sun at 4.75 and 19.25, at latitudes 0 and 45).
const SUN_FROM: f32 = 4.70;

fn table(points: &[(f32, f32)], at: f32) -> f32 {
	let next = points.iter().position(|&(time, _)| time >= at).unwrap_or(points.len() - 1);
	if next == 0 {
		return points[0].1;
	}
	let ((t0, v0), (t1, v1)) = (points[next - 1], points[next]);
	v0 + (v1 - v0) * ((at - t0) / (t1 - t0).max(1e-6)).clamp(0.0, 1.0)
}

fn table3(points: &[(f32, [f32; 3])], at: f32) -> Vec3 {
	let next = points.iter().position(|&(time, _)| time >= at).unwrap_or(points.len() - 1);
	if next == 0 {
		return Vec3::from(points[0].1);
	}
	let ((t0, v0), (t1, v1)) = (points[next - 1], points[next]);
	Vec3::from(v0).lerp(Vec3::from(v1), ((at - t0) / (t1 - t0).max(1e-6)).clamp(0.0, 1.0))
}

/// Whether the moon is Lighting's directional light at a ClockTime in 0-24.
fn moonlit(hours: f32) -> bool {
	!(SUN_FROM..24.0 - SUN_FROM).contains(&hours)
}

/// Lighting's directional light at a ClockTime and latitude with EnvironmentDiffuseScale
/// `diffuse_scale`: towards the sun or the moon, and its strength.
pub fn direct_light(clock_time: f32, latitude_degrees: f32, diffuse_scale: f32) -> DirectLight {
	let hours = clock_time.rem_euclid(24.0);
	let shown = table3(&LIGHT_STRENGTH, hours).max(Vec3::splat(NIGHT_SKY_LIGHT * diffuse_scale.clamp(0.0, 1.0)));
	let direction = if moonlit(hours) { moon_direction(clock_time, latitude_degrees) } else { sun_direction(clock_time, latitude_degrees) };
	DirectLight { direction, strength: shown * shown }
}

/// A ViewportFrame's light in Lighting's units (notes/render.md "ViewportFrames"): a white surface
/// facing a `LightColor` c reaches VIEWPORT_LIGHT · c², its `Ambient` a gives the flat ambient
/// VIEWPORT_AMBIENT · a² (about half Lighting.Ambient's 1.98 · a²), and the light travels along
/// `LightDirection`. Fitted to a game's character card images (Studio captures of the cards'
/// ViewportFrames, shown as √min(1, x) per channel): over the 57 best-aligned cards the ambient's
/// share 1.034 and the light's 1.001 by medians, one factor of 1.03 for both as good; with the light
/// coming from `LightDirection` instead its share fits -0.34. `R_OBJECT_TUNE_VIEWPORT="light,ambient,
/// towards[,neon]"` overrides them for fits (towards -1: the light comes from `LightDirection`). A Roblox
/// client's frames put the light alone at 1.01 (0.747 at level 21, fixtures/screen-guis.luau "vp-metal" and
/// "vp-studs": white Plastic and SmoothPlastic faces lit by it alone 196-197 of 255, 198 at 1.03; coloured
/// Plastic under it and an Ambient of 100 0.986 of r-object's at 1.03, in squared values; the studs' frames within 2
/// of 255 after a blur 96.8 / 91.0 -> 99.5 / 98.7 %).
const VIEWPORT_LIGHT: f32 = 1.01;
const VIEWPORT_AMBIENT: f32 = 1.03;
const VIEWPORT_TOWARDS: f32 = 1.0;
/// Neon in a ViewportFrame as a share of its emission in Lighting's world (`neon_emission`; Roblox
/// draws Neon "at the lowest quality" there), beside the light every surface there shows,
/// [`VIEWPORT_FLOOR`]: the cards with Neon fit about half (one card's shiny card: its 39,556 Neon
/// pixels a mean 2.0 of 255 off at 0.5, 15.8 at 1); a Roblox client (0.747 and 0.748 at level 21,
/// fixtures/screen-guis.luau "vp-neon-ladder": greys 0.2-0.5 and six colours, lit by the frame's light
/// or not alike) fits 0.515, its channels below white a mean 0.6 of 255 off (2.3 at 0.5); with the floor
/// (0.747, "vp-neon-ladder" and "vp-neon-zero": channels at 0 to 0.3 beside others from 0 to 1, two
/// sessions to the pixel) r-object's 156 channels below white are a mean 0.29 off, all within 1 (0.505 and
/// 0.51: 0.85 and 0.34 under; without the floor a channel at 0 read 0 where the client reads 5-6).
const VIEWPORT_NEON: f32 = 0.515;
/// What every surface in a ViewportFrame's world shows at least of its flat ambient, whatever its colour, and
/// Neon beside its emission, in Lighting's units (a Roblox client, 0.747 at level 21, fixtures/screen-guis.luau
/// "vp-floor": SmoothPlastic, Plastic, Metal and Neon of greys 0 to 0.3 read 5-6 of 255 with the frame's light off
/// and no Ambient, the frame's background 0 or as coloured; under an Ambient of 200 the greys 0, 0.02, 0.05 and
/// 0.1 read 6, 6, 10.2 and 20 where r-object drew 0, 4, 10 and 20: the larger of the two, not their sum; under the
/// light alone they gain it, 15 -> 16, 24 -> 24.7 against 16 and 24).
const VIEWPORT_FLOOR: f32 = 0.00056;

fn viewport_tune() -> [f32; 4] {
	static TUNE: std::sync::OnceLock<[f32; 4]> = std::sync::OnceLock::new();
	*TUNE.get_or_init(|| {
		let mut tuned = [VIEWPORT_LIGHT, VIEWPORT_AMBIENT, VIEWPORT_TOWARDS, VIEWPORT_NEON];
		if let Ok(text) = std::env::var("R_OBJECT_TUNE_VIEWPORT") {
			for (slot, value) in tuned.iter_mut().zip(text.split(',').filter_map(|part| part.trim().parse::<f32>().ok())) {
				*slot = value;
			}
		}
		tuned
	})
}

/// A ViewportFrame's directional light: towards where its light comes from, and its strength per
/// channel as a share of a Brightness-1 sun's.
pub fn viewport_light(lighting: &crate::scene::environment::ViewportLighting) -> DirectLight {
	let [light, _, towards, _] = viewport_tune();
	let travels = lighting.light_direction.try_normalize().unwrap_or(Vec3::NEG_Y);
	DirectLight { direction: -travels * towards.signum(), strength: lighting.light_color * lighting.light_color * light }
}

/// A ViewportFrame's flat ambient (the shader's `Frame.ambient`).
pub fn viewport_ambient(lighting: &crate::scene::environment::ViewportLighting) -> Vec3 {
	lighting.ambient * lighting.ambient * viewport_tune()[1]
}

/// Neon's emission in a ViewportFrame, as a share of what it emits in Lighting's world.
pub fn viewport_neon() -> f32 {
	viewport_tune()[3]
}

/// The light every surface in a ViewportFrame's world shows at least ([`VIEWPORT_FLOOR`]).
pub fn viewport_floor() -> f32 {
	VIEWPORT_FLOOR
}

/// Where the Atmosphere's glare sits and how bright it is as a share of the day's, per channel, at a
/// ClockTime, latitude and EnvironmentDiffuseScale: the directional light's own ([`direct_light`]),
/// about the sun or the moon at the light's strength by the hour, never below the sky's light under
/// EnvironmentDiffuseScale (atmosphere-sky, atmosphere-night-glare: a dark skybox under haze, Decay
/// (1, 0.5, 0); the red, even, reads the sun's table to 0.003 at 17.6, 6.1, 6.25 and 6.4; the glare
/// about the moon from 19.5 to 4.5, about the sun below the horizon at 4.75-5.5 and 18-19.25, at
/// latitudes 0 and 45; a Roblox client's scene target, 0.747, fixtures/sky-fog.luau "sky" under a dark
/// skybox and Glare 1 at 0, 3, 19 and 20 o'clock: at EnvironmentDiffuseScale 1 the light's 0.218, at 0
/// and 0.5 its table's 0.071 at midnight, where r-object held every night at 0.221, three times too bright
/// for a place like the game's lobby at 0.545).
pub fn glare_light(clock_time: f32, latitude_degrees: f32, diffuse_scale: f32) -> (Vec3, Vec3) {
	let light = direct_light(clock_time, latitude_degrees, diffuse_scale);
	(light.direction, light.strength)
}

/// Roblox tints the skybox by the time of day, from a colour above to one below the horizon: none from 6.5 to
/// 17.5, orange at dawn and dusk, purple below the horizon early in the night. (ClockTime, colour, how much
/// EnvironmentDiffuseScale adds to every channel) as display (√) multipliers, linear between, round the clock.
/// Read in a Roblox client's scene target (0.747: the default skybox, its bodies off, at 51 ClockTimes, against
/// the same at noon, at EnvironmentDiffuseScale 1, and at 0 and 0.5 through the nights' ends: the keys' values to
/// 0.001; a white floor and wall lit by the sky alone follow them, to 0.0002) ([`tint_at`] blends them).
const SKY_ABOVE: [(f32, [f32; 3], f32); 10] = [
	(0.0, [0.0; 3], 0.2),
	(4.0, [0.0; 3], 0.1),
	(5.0, [0.07, 0.07, 0.1], 0.1),
	(5.5, [0.2, 0.15, 0.01], 0.1),
	(6.0, [0.2, 0.15, 0.01], 0.1),
	(6.5, [1.0; 3], 0.0),
	(17.5, [1.0; 3], 0.0),
	(18.0, [0.4, 0.2, 0.05], 0.1),
	(18.0 + 1.0 / 3.0, [0.0; 3], 0.1),
	(24.0, [0.0; 3], 0.2),
];
const SKY_BELOW: [(f32, [f32; 3], f32); 12] = [
	(0.0, [0.0; 3], 0.1),
	(3.0, [0.0; 3], 0.2),
	(4.0, [0.21, 0.21, 0.28], 0.0),
	(5.5, [0.4, 0.3, 0.3], 0.0),
	(6.0, [0.3, 0.2, 0.3], 0.0),
	(6.5, [1.0; 3], 0.0),
	(17.5, [1.0; 3], 0.0),
	(18.0, [0.4, 0.3, 0.2], 0.0),
	(18.0 + 1.0 / 3.0, [0.3, 0.2, 0.3], 0.0),
	(20.0, [0.3, 0.2, 0.3], 0.0),
	(21.0, [0.0; 3], 0.2),
	(24.0, [0.0; 3], 0.1),
];

/// The skybox's display tint above and below the horizon at a ClockTime ([`SKY_ABOVE`], [`SKY_BELOW`]) under
/// EnvironmentDiffuseScale `diffuse_scale`; None by day.
pub fn sky_tint(clock_time: f32, diffuse_scale: f32) -> Option<(Vec3, Vec3)> {
	let clock = clock_time.rem_euclid(24.0);
	if (6.5..=17.5).contains(&clock) {
		return None;
	}
	let scale = diffuse_scale.clamp(0.0, 1.0);
	let at = |keys: &[(f32, [f32; 3], f32)]| {
		let next = keys.iter().position(|&(time, ..)| time >= clock).unwrap_or(keys.len() - 1).max(1);
		let ((t0, c0, e0), (t1, c1, e1)) = (keys[next - 1], keys[next]);
		let t = ((clock - t0) / (t1 - t0)).clamp(0.0, 1.0);
		Vec3::from(c0).lerp(Vec3::from(c1), t) + (e0 + (e1 - e0) * t) * scale
	};
	Some((at(&SKY_ABOVE), at(&SKY_BELOW)))
}

/// The most stars a Sky draws: StarCount above it draws as many as this (the Roblox client 0.747, a dark
/// skybox at midnight seen straight up: 5,000, 6,000 and 10,000 drew the same 1,173 and 1,197 stars in two
/// sessions, 4,000 drew 936 and 983).
pub const STARS_MAX: i32 = 5000;

/// How bright the stars are by ClockTime at EnvironmentDiffuseScale 1, as a share of midnight's (the
/// client 0.747, a dark skybox seen straight up, two sessions of two frames each). By night, from 18.835
/// to 5.165, the stars shine at 0.91-1 of midnight's (each star's light summed over its pixels against
/// the same star at midnight, within 0.01 between sessions); in the day's hours, which draw every star
/// anew, the upper quartile and decile of their light: a quarter, a third at 6.25, 0.46 from 6.5 and
/// none from 7.25 to 16.75 (the switches each fall within 0.01 hours: 5.16 0.99, 5.17 0.23; 18.83
/// 0.22, 18.84 0.98; 7.2 0.45, 7.3 none; 16.7 none, 16.8 0.46; the Sun- and MoonAngularSize change
/// nothing; sky-elements stars-dusk, Studio's at 18.5, 0.19). Hours past midnight count on from 24.
const STAR_TIME: [(f32, f32); 32] = [
	(5.165, 0.234),
	(5.25, 0.244),
	(5.5, 0.249),
	(6.0, 0.25),
	(6.25, 0.342),
	(6.5, 0.461),
	(7.25, 0.452),
	(7.251, 0.0),
	(16.749, 0.0),
	(16.75, 0.455),
	(17.5, 0.463),
	(17.75, 0.37),
	(18.0, 0.263),
	(18.25, 0.235),
	(18.5, 0.215),
	(18.835, 0.218),
	(18.836, 0.925),
	(19.0, 0.925),
	(19.5, 0.93),
	(20.0, 0.945),
	(21.0, 0.95),
	(22.0, 0.965),
	(23.0, 0.98),
	(24.0, 1.0),
	(24.5, 0.985),
	(25.0, 0.973),
	(26.0, 0.95),
	(27.0, 0.936),
	(28.0, 0.914),
	(28.5, 0.95),
	(29.0, 0.98),
	(29.164, 0.99),
];

/// What the stars keep at EnvironmentDiffuseScale 0, linear up to all of them at 1 (the upper quartile
/// and decile of their light against the same at 1: midnight 0.875, 0.917, 0.942, 0.985 at 0, 0.25,
/// 0.5, 0.75; 20 and 3 o'clock 0.91 and 0.90 at 0; 18.5 0.87).
const STAR_DIFFUSE: f32 = 0.89;

/// The stars' light at a ClockTime and EnvironmentDiffuseScale, as a share of midnight's at 1
/// ([`STAR_TIME`], [`STAR_DIFFUSE`]): what the sky pass scales each star's light by (shaders/sky.wgsl
/// `stars`). Brightness, ColorShift_Top, Ambient, OutdoorAmbient, EnvironmentSpecularScale,
/// GeographicLatitude and SkyboxOrientation leave the stars as they are (each compared star by star
/// in one session: the same to the pixel); ExposureCompensation scales them as it does the sky.
pub fn star_light(clock_time: f32, diffuse_scale: f32) -> f32 {
	let hours = clock_time.rem_euclid(24.0);
	let since = if hours < STAR_TIME[0].0 { hours + 24.0 } else { hours };
	table(&STAR_TIME, since) * (STAR_DIFFUSE + (1.0 - STAR_DIFFUSE) * diffuse_scale.clamp(0.0, 1.0))
}

/// The radiance tint along `direction`: the display tints above and below the horizon blend linearly
/// on the sky's cube, by saturate(0.75 (1 - y / max(|x|, |z|))): all "above" from the side faces' top
/// edge, all "below" a third of the way down them (sky-elements dim: the share in √ space follows
/// the cube's coordinate within 0.015 sd, against 0.03 for the elevation's sine or tangent).
pub fn tint_at((above, below): (Vec3, Vec3), direction: Vec3) -> Vec3 {
	let side = direction.x.abs().max(direction.z.abs());
	let blend = if side > 0.0 {
		(0.75 * (1.0 - direction.y / side)).clamp(0.0, 1.0)
	} else if direction.y > 0.0 {
		0.0
	} else {
		1.0
	};
	let shown = above.lerp(below, blend);
	shown * shown
}

/// [`tint_at`] for the skybox seen through an Atmosphere's haze: there the colour below the horizon reaches
/// further up, min(0.2 + 0.83 saturate(1 - y / max(|x|, |z|)), 1) of it, a fifth from the side faces' top
/// edge up (a Roblox client's scene target, 0.747, fixtures/sky-fog.luau "sky": the default skybox through a
/// black Atmosphere of Haze 0.5 and 1 against the same without it, at ClockTime 0 and 20, two views; the
/// blend's medians by y / max(|x|, |z|) within 0.03 in every channel, the same at both hours and Hazes,
/// where the drawn sky's 0.75 (1 - y / max(|x|, |z|)) left a midnight sky 1.2-1.6 times too bright up to
/// 45 degrees and the purple below the horizon at 20 o'clock 0.6 times too faint).
pub fn hazed_tint_at((above, below): (Vec3, Vec3), direction: Vec3) -> Vec3 {
	let side = direction.x.abs().max(direction.z.abs());
	let blend = if side > 0.0 {
		(HAZED_TINT_FLOOR + HAZED_TINT_SLOPE * (1.0 - direction.y / side).clamp(0.0, 1.0)).min(1.0)
	} else if direction.y > 0.0 {
		HAZED_TINT_FLOOR
	} else {
		1.0
	};
	let shown = above.lerp(below, blend);
	shown * shown
}

/// [`hazed_tint_at`]'s share of the colour below the horizon straight up, and its rise towards the horizon.
const HAZED_TINT_FLOOR: f32 = 0.2;
const HAZED_TINT_SLOPE: f32 = 0.83;

/// How much of the skybox Studio's Atmosphere haze hides by elevation e (atmosphere-haze: a white
/// skybox through an orange Color, the blue channel keeps the skybox's share alone): the share
/// left is floor · exp(-τ0 · sin(e)^-b) above the horizon, none below it. Fitted per Haze within
/// 0.004 rms; (Haze, τ0, b, floor), interpolated linearly between. Up to Haze 2 only the exponent
/// grows (b = 0.577 + 0.48 Haze, a 2-3 % veil at the zenith); from 2 to 3 the veil thickens (τ0 to
/// 0.84) and above 3 the haze climbs up the sky, leaving a hole of 36 % skybox straight up.
const HAZE_PROFILE: [(f32, f32, f32, f32); 22] = [
	(0.05, 0.0224, 0.597, 0.992),
	(0.1, 0.0221, 0.624, 0.992),
	(0.25, 0.0214, 0.704, 0.991),
	(0.5, 0.0213, 0.827, 0.991),
	(0.75, 0.0214, 0.946, 0.991),
	(1.0, 0.0216, 1.066, 0.992),
	(1.5, 0.0218, 1.303, 0.992),
	(2.0, 0.0221, 1.540, 0.992),
	(2.05, 0.0719, 1.604, 0.992),
	(2.1, 0.1204, 1.645, 0.989),
	(2.15, 0.1653, 1.693, 0.983),
	(2.2, 0.2113, 1.732, 0.978),
	(2.4, 0.3997, 1.857, 0.968),
	(2.6, 0.5643, 2.025, 0.932),
	(2.8, 0.7414, 2.165, 0.913),
	(3.0, 0.8705, 2.353, 0.865),
	(3.5, 0.8551, 2.664, 0.851),
	(4.0, 0.8443, 2.971, 0.842),
	(5.0, 0.8384, 3.558, 0.836),
	(6.0, 0.8377, 4.135, 0.836),
	(8.0, 0.8360, 5.293, 0.834),
	(10.0, 0.8380, 6.434, 0.836),
];

/// The haze light: Studio lights the haze with the sky light's ambient cube of the skybox (a white
/// skybox's haze is 1.024 x its radiance; one-image skies blend by n² like the sky light,
/// atmosphere-sky face0..5), here relative to the cube [`CubeImage::ambient_cube`] returns.
const HAZE_LIGHT_SCALE: f32 = 1.024;

/// The glare: 0.975 · Brightness · Glare (atmosphere-glare: linear in both, the same at every sun
/// height while the sun is up), about the sun in a lobe ((1 + cos θ) / 2)^n per channel whose
/// exponent n follows that channel's Decay, n = 0.705 (e^(3.785 (1 - Decay)) - 1) (Decay 1 fills
/// the sky evenly, Decay 0 narrows it to about 40 degrees; Color plays no part); dimmer by night
/// ([`glare_light`]: Studio's even red of 0.221 at 0, 18 and 19 o'clock was the light's floor under
/// EnvironmentDiffuseScale 1, (7/15)²; just after sunset, 17.75-17.9, Studio's blue reads 0.256, the Roblox
/// client 0.747's no more than its red).
const GLARE_SCALE: f32 = 0.975;

/// ColorShift_Top tints the glare keeping its channels' sum: 1 + k (s² - mean(s²)) per channel, k =
/// 1.73 (1 - 0.47 EnvironmentDiffuseScale) (atmosphere-shift: Haze 10, Glare 1, no sky light, the
/// haze's own light taken off: a dusk place's pink (1, 0.525, 0.675) gives 1.739 / 0.479 / 0.791 of the
/// untinted glare, red 2.164 / 0.423 / 0.428, white the same as black, at every ClockTime and
/// exposure; lobby-sky tint-black-*: 0.765 and 0.53 of that at EnvironmentDiffuseScale 0.5 and 1,
/// nothing from Ambient, OutdoorAmbient or EnvironmentSpecularScale).
const GLARE_SHIFT: f32 = 1.73;
const GLARE_SHIFT_DIFFUSE: f32 = 0.47;

/// The glare's tint under ColorShift_Top `shift` and EnvironmentDiffuseScale `diffuse_scale`. The
/// sun's light has a rule of its own ([`sun_tint`]), the same at EnvironmentDiffuseScale 0 under a
/// white sun.
pub fn glare_tint(shift: Vec3, diffuse_scale: f32) -> Vec3 {
	let squared = shift * shift;
	let strength = GLARE_SHIFT * (1.0 - GLARE_SHIFT_DIFFUSE * diffuse_scale.max(0.0));
	(Vec3::ONE + strength * (squared - Vec3::splat(squared.element_sum() / 3.0))).max(Vec3::ZERO)
}

/// The directional light's strength per channel (`strength`, [`direct_light`]'s) under ColorShift_Top
/// `shift` and EnvironmentDiffuseScale `diffuse_scale`, linear in the scale between two tints (u =
/// shift², D = u - mean(u), r the strength's root mean square):
/// at 0 strength + √3 r D, the glare's shift added in proportion to the light's brightness, not its
/// colour; at 1 strength (1 - |D|) + √3 r |D| u, the light's own colour kept by how grey the shift is
/// and the shift's colour laid on by how far from grey it is (shift-diffuse: 19 shifts, primaries,
/// mixes, half tones and greys, at EnvironmentDiffuseScale 0-1 in quarters at noon and 0 and 1 at 6.3;
/// dawn-tint at 6.1-6.5 and 17.6-17.7: mean error 0.5 % of the light against 10 % for the glare's rule,
/// which kept the light's colour and turned a red shift's green and blue to 0.69 at 1 where Studio
/// shows 0.22, and a blue shift at dawn to 0.36 of the yellow sun's blue for 0.91). The figures are a
/// Roblox client's (0.747's scene target, fixtures/sky-fog.luau "night": a white floor, wall and tile
/// lit by the sun at noon and 6.3 and the moon with the sky's floor at midnight, the light alone taken
/// as the scene less its Brightness-0 twin: red and orange shifts at EnvironmentDiffuseScale 1 keep
/// 1.000 of 1 - |D| and lay on 1.732 r |D| u at all three hours, on every face to 0.001; at 0 1.732 r D;
/// at 0.5 halfway); Studio 0.741 had read 0.955 and 1.69 at 1, a red shift's green 0.22 for 0.18.
pub fn sun_tint(strength: Vec3, shift: Vec3, diffuse_scale: f32) -> Vec3 {
	let mix = diffuse_scale.clamp(0.0, 1.0);
	let squared = shift * shift;
	let deviation = squared - Vec3::splat(squared.element_sum() / 3.0);
	let spread = deviation.length();
	let brightness = (strength.length_squared() / 3.0).sqrt();
	let none = strength + SUN_SHIFT * brightness * deviation;
	let full = strength * (1.0 - SUN_SHIFT_KEEP * spread) + SUN_SHIFT_FULL * brightness * spread * squared;
	none.lerp(full, mix).max(Vec3::ZERO)
}

/// [`sun_tint`]'s figures: the shift's weight at EnvironmentDiffuseScale 0, and at 1 the light's own
/// colour's loss and the shift colour's weight by the shift's distance from grey.
const SUN_SHIFT: f32 = 1.732;
const SUN_SHIFT_KEEP: f32 = 1.0;
const SUN_SHIFT_FULL: f32 = 1.732;

/// [`AtmosphereSky`] as the sky pass reads it: haze (τ0, b, floor, 1 when on), the haze colour, the
/// light along +X, -X, +Y, -Y, +Z, -Z, the glare, its exponents, the sun's direction.
#[derive(Clone, Copy, Debug, Default)]
pub struct AtmosphereParams {
	pub haze: [f32; 4],
	pub color: [f32; 4],
	pub light: [[f32; 4]; 6],
	pub glare: [f32; 4],
	pub decay: [f32; 4],
	pub sun: [f32; 4],
}

/// The Atmosphere's sky: what Studio draws behind everything, and what its reflections and the
/// light distant objects fade into are made from (atmosphere-light: the sky specular changes with
/// the haze, the sky diffuse does not).
#[derive(Clone, Copy, Debug)]
pub struct AtmosphereSky {
	/// The haze profile (τ0, b, floor) for the Haze; None without haze
	haze: Option<(f32, f32, f32)>,
	/// Color², the haze's tint of the sky light
	color: Vec3,
	/// The skybox's ambient cube times the haze light scale: +X, -X, +Y, -Y, +Z, -Z
	light: [Vec3; 6],
	/// The glare's radiance at its peak, per channel
	glare: Vec3,
	/// The glare lobe's exponent per channel (from Decay)
	decay: Vec3,
	sun: Vec3,
}

impl AtmosphereSky {
	/// `light` is the skybox's ambient cube ([`CubeImage::ambient_cube`]), `glare` [`glare_light`]'s
	/// direction and share, `brightness` Lighting.Brightness and `glare_tint` [`glare_tint`]'s.
	pub fn new(atmosphere: &crate::scene::environment::Atmosphere, light: [Vec3; 6], (towards, share): (Vec3, Vec3), brightness: f32, glare_tint: Vec3) -> Self {
		let haze = (atmosphere.haze > 0.0).then(|| haze_profile(atmosphere.haze));
		Self {
			haze,
			color: atmosphere.color * atmosphere.color,
			light: light.map(|value| value * HAZE_LIGHT_SCALE),
			glare: glare_tint * share * (GLARE_SCALE * brightness.max(0.0) * atmosphere.glare.max(0.0)),
			decay: atmosphere.decay.map(glare_exponent),
			sun: towards,
		}
	}

	/// What the haze of `drawn`, the same Atmosphere under another sky light, shows over this one's
	/// per cube face (+X, -X, +Y, -Y, +Z, -Z), the haze's share along a direction still to apply
	/// ([`Self::haze_cube`]).
	pub fn light_over(&self, drawn: &AtmosphereSky) -> [Vec3; 6] {
		std::array::from_fn(|face| self.color * (drawn.light[face] - self.light[face]))
	}

	/// The haze's share of the sky ([`Self::haze`]) per direction, in every channel.
	pub fn haze_cube(&self, size: u32) -> CubeImage {
		cube_from(size, |_, _, direction| Vec3::splat(self.haze(direction)))
	}

	/// The share of the skybox the haze hides looking along `direction`.
	pub fn haze(&self, direction: Vec3) -> f32 {
		let Some((tau, exponent, floor)) = self.haze else {
			return 0.0;
		};
		if direction.y <= 0.0 {
			return 1.0;
		}
		1.0 - floor * (-tau * direction.y.powf(-exponent)).exp()
	}

	/// These parameters for the sky pass, which draws the same [`Self::sky`] from the skybox's images
	/// (shaders/sky.wgsl `through_atmosphere`).
	pub fn shader_params(&self) -> AtmosphereParams {
		let (tau, exponent, floor) = self.haze.unwrap_or((0.0, 0.0, 0.0));
		AtmosphereParams {
			haze: [tau, exponent, floor, if self.haze.is_some() { 1.0 } else { 0.0 }],
			color: self.color.extend(0.0).to_array(),
			light: self.light.map(|light| light.extend(0.0).to_array()),
			glare: self.glare.extend(0.0).to_array(),
			decay: self.decay.extend(0.0).to_array(),
			sun: self.sun.extend(0.0).to_array(),
		}
	}

	/// The sky along `direction` (unit) whose skybox there is `skybox`.
	pub fn sky(&self, direction: Vec3, skybox: Vec3) -> Vec3 {
		let haze = self.haze(direction);
		if haze <= 0.0 {
			return skybox;
		}
		let n2 = direction * direction;
		let axis = |positive: bool, plus: usize| if positive { self.light[plus] } else { self.light[plus + 1] };
		let light = (axis(direction.x > 0.0, 0) * n2.x + axis(direction.y > 0.0, 2) * n2.y + axis(direction.z > 0.0, 4) * n2.z) / (n2.x + n2.y + n2.z).max(1e-8);
		let lobe = (0.5 + 0.5 * direction.dot(self.sun)).max(0.0);
		let glare = self.glare * Vec3::new(lobe.powf(self.decay.x), lobe.powf(self.decay.y), lobe.powf(self.decay.z));
		// the haze takes over from the skybox, its glare grows with its square (atmosphere-sky glare
		// runs above the horizon: the glare's share follows h², the haze colour h)
		skybox * (1.0 - haze) + self.color * light * haze + glare * (haze * haze)
	}
}

/// What a Roblox client keeps of the skybox through the haze over Studio's [`HAZE_PROFILE`]: its floor times
/// this (0.747's scene target, fixtures/sky-fog.luau "sky": the default skybox by day through a black
/// Atmosphere against the same without it, two views; 1.008-1.010 of the profile's share left from 6 to 90
/// degrees up at Haze 0.5 and 1, 1.010-1.012 straight up at 2.2 and 3: about none hidden straight up under a
/// light haze, where Studio hid 0.8 %; unseen by day, where the haze is about as bright as the sky it hides,
/// but under a night's dark skybox r-object's haze straight up was 1.3-1.4 times the client's).
const HAZE_KEPT: f32 = 1.0085;

/// (τ0, b, floor) of [`HAZE_PROFILE`] at a Haze, the floor the client's ([`HAZE_KEPT`]).
fn haze_profile(haze: f32) -> (f32, f32, f32) {
	let (tau, exponent, floor) = studio_haze_profile(haze);
	(tau, exponent, floor * HAZE_KEPT)
}

fn studio_haze_profile(haze: f32) -> (f32, f32, f32) {
	let first = HAZE_PROFILE[0];
	if haze <= first.0 {
		return (first.1, first.2, first.3);
	}
	for pair in HAZE_PROFILE.windows(2) {
		let ((h0, t0, b0, f0), (h1, t1, b1, f1)) = (pair[0], pair[1]);
		if haze <= h1 {
			let t = (haze - h0) / (h1 - h0);
			return (t0 + (t1 - t0) * t, b0 + (b1 - b0) * t, f0 + (f1 - f0) * t);
		}
	}
	let last = HAZE_PROFILE[HAZE_PROFILE.len() - 1];
	(last.1, last.2, last.3)
}

/// The glare lobe's exponent for a channel's Decay (atmosphere-glare: fitted per channel over Decay
/// 0-1 within ~5 %).
fn glare_exponent(decay: f32) -> f32 {
	0.705 * ((3.785 * (1.0 - decay.clamp(0.0, 1.0))).exp() - 1.0)
}

/// The skybox cube seen through the Atmosphere ([`AtmosphereSky::sky`] per texel).
pub fn atmosphere_cube(sky: &CubeImage, atmosphere: &AtmosphereSky) -> CubeImage {
	cube_from(sky.size, |face, index, direction| atmosphere.sky(direction, sky.faces[face][index]))
}

#[cfg(test)]
mod tests {
	use super::*;

	/// A Roblox client's light from skybox images that are not square powers of two (fixtures/sky-images.luau "ball",
	/// 0.747 in the sim, two sessions alike: a white ball lit by each sky alone, the six-colour cube fitted, per axis
	/// +X, -X, +Y, -Y, +Z, -Z): one white texel of a 2 x 7 front image (the rest of the sky black) at rows 0-3, a 3 x 3's
	/// middle texel, a 2 x 4's at (0, 1), and six 2 x 7 grey ramps.
	#[test]
	fn images_not_square_powers_light_from_their_own_levels() {
		let level = |width: u32, height: u32, rgb: &dyn Fn(u32, u32) -> u8| -> SkyFace {
			let rgba: Vec<u8> = (0..width * height).flat_map(|index| {
				let value = rgb(index % width, index / width);
				[value, value, value, 255]
			}).collect();
			let (width, height, stored) = own_level(width, height, &rgba, 4);
			SkyFace { width, height, pixels: SkyPixels::Radiance(stored.into_iter().map(|t| t * t * super::super::SKY_RADIANCE).collect()) }
		};
		let black = || SkyFace { width: 4, height: 4, pixels: SkyPixels::Radiance(vec![Vec3::ZERO; 16]) };
		let front = |face: SkyFace| -> [SkyFace; 6] { [black(), black(), face, black(), black(), black()] };
		// the probe's ramp: 255 down to 0 over the rows (rounded half to even), its second column half the first
		let ramp = |x: u32, y: u32| [255u8, 212, 170, 128, 85, 42, 0][y as usize] / if x == 1 { 2 } else { 1 };
		let cases: Vec<(&str, [SkyFace; 6], [f32; 6])> = vec![
			("2 x 7 row 0", front(level(2, 7, &|x, y| if (x, y) == (0, 0) { 255 } else { 0 })), [0.0, 0.0, 0.0061, 0.0, 0.0, 0.0089]),
			("2 x 7 row 1", front(level(2, 7, &|x, y| if (x, y) == (0, 1) { 255 } else { 0 })), [0.0, 0.0, 0.0232, 0.0, 0.0, 0.0345]),
			("2 x 7 row 2", front(level(2, 7, &|x, y| if (x, y) == (0, 2) { 255 } else { 0 })), [0.0; 6]),
			("2 x 7 row 3", front(level(2, 7, &|x, y| if (x, y) == (0, 3) { 255 } else { 0 })), [0.0, 0.0, 0.0, 0.0, 0.0, 0.1421]),
			("3 x 3 middle", front(level(3, 3, &|x, y| if (x, y) == (1, 1) { 255 } else { 0 })), [0.0, 0.0, 0.0, 0.0, 0.0, 0.2542]),
			("2 x 4 (0, 1)", front(level(2, 4, &|x, y| if (x, y) == (0, 1) { 255 } else { 0 })), [0.0, 0.0889, 0.0452, 0.0, 0.0, 0.178]),
			("six 2 x 7 ramps", std::array::from_fn(|_| level(2, 7, &ramp)), [0.3129, 0.3143, 0.5883, 0.2259, 0.219, 0.2211]),
		];
		for (name, faces, client) in cases {
			let light = own_level_ambient(&faces, None).map(|axis| axis.x * super::super::SKY_LIGHT_SCALE);
			for (axis, (ours, theirs)) in light.iter().zip(client).enumerate() {
				assert!((ours - theirs).abs() < 0.004, "{name}: axis {axis} {ours} against the client's {theirs} ({light:?})");
			}
		}
		// the 2 x 7's 1 x 3 level: a third of row 0 and two thirds of row 1, all of row 3, nothing of rows 2 and 4
		let (width, height, stored) = own_level(2, 7, &(0..14).flat_map(|index| [if index / 2 == 1 { 255 } else { 0 }, 0, 0, 255]).collect::<Vec<u8>>(), 4);
		assert_eq!((width, height), (1, 3));
		assert!((stored[0].x - 2.0 / 3.0).abs() < 1e-5 && stored[1].x == 0.0 && stored[2].x == 0.0, "{stored:?}");
	}

	#[test]
	fn viewport_frame_light() {
		// the match place's cards: LightColor 175 gray along (1, 1, 0.5), Ambient 210 gray
		let lighting = crate::scene::environment::ViewportLighting { ambient: Vec3::splat(210.0 / 255.0), light_color: Vec3::splat(175.0 / 255.0), light_direction: Vec3::new(1.0, 1.0, 0.5), sky: None };
		let light = viewport_light(&lighting);
		// towards where the light comes from: against the way LightDirection says it travels
		assert!((light.direction + Vec3::new(1.0, 1.0, 0.5).normalize()).length() < 1e-6, "{:?}", light.direction);
		assert!((light.strength - Vec3::splat((175.0f32 / 255.0).powi(2) * VIEWPORT_LIGHT)).abs().max_element() < 1e-6);
		assert!((viewport_ambient(&lighting) - Vec3::splat((210.0f32 / 255.0).powi(2) * VIEWPORT_AMBIENT)).abs().max_element() < 1e-6);
		// a LightDirection of zero length: straight down
		let down = viewport_light(&crate::scene::environment::ViewportLighting { light_direction: Vec3::ZERO, ..lighting });
		assert_eq!(down.direction, Vec3::Y);
	}

	#[test]
	fn the_chain_s_levels_are_stored_in_a_client_s_unit() {
		// what a client's levels hold of a light: level 0 cut to the stored mantissas, whose unit a white sky's light
		// is, the first filtered level of it less (its light comes through a chain of halved copies)
		assert_eq!(stored(Vec3::splat(LIGHT_UNIT)), Vec3::splat(LIGHT_UNIT));
		let light = Vec3::splat(LIGHT_UNIT * 0.9999);
		let kept = stored(light);
		assert!((kept - LIGHT_UNIT * Vec3::new(127.0 / 128.0, 127.0 / 128.0, 63.0 / 64.0)).abs().max_element() < 1e-6, "{kept:?}");
		let sky = cube_from(8, |_, _, _| light);
		let chain = prefilter_specular(&sky, 3);
		assert!(chain[0].faces.iter().flatten().all(|&texel| texel == kept), "level 0: {:?}", chain[0].faces[0][0]);
		let first = stored(kept * FIRST_LEVEL);
		assert!(chain[1].faces.iter().flatten().all(|&texel| (texel - first).abs().max_element() < 1e-6), "level 1: {:?}", chain[1].faces[0][0]);
		// a white sky's light at the roughest level of a client's chain: 0.968 of it (red, green), 0.937 (blue), within a
		// step of the stored mantissas and a little (which a uniform light crosses or not by its last bit)
		let chain = prefilter_specular(&cube_from(128, |_, _, _| light), 6);
		let rough = chain[5].faces.iter().flatten().fold(Vec3::ZERO, |sum, &texel| sum + texel) / (6.0 * 16.0) / LIGHT_UNIT;
		assert!((rough - Vec3::new(0.968, 0.968, 0.937)).abs().max_element() < 0.017, "{rough:?}");
	}

	#[test]
	fn prefiltering_cubes_together_changes_no_texel() {
		// the chain as it was filtered: face by face, one cube at a time, each sample turned anew
		fn one_at_a_time(source: &CubeImage, first: Vec3, levels: u32) -> Vec<CubeImage> {
			let mut chain = vec![CubeImage { size: source.size, faces: source.faces.each_ref().map(|face| face.iter().map(|&texel| stored(texel)).collect()) }];
			for level in 1..levels {
				let kept = if level == 1 { first } else { Vec3::ONE };
				let roughness = level as f32 / (levels - 1) as f32;
				let previous = &chain[level as usize - 1];
				let size = (previous.size / 2).max(1);
				let faces: [Vec<Vec3>; 6] = std::array::from_fn(|face| {
					let mut pixels = Vec::new();
					for y in 0..size {
						for x in 0..size {
							let normal = cube_direction(face, (x as f32 + 0.5) / size as f32, (y as f32 + 0.5) / size as f32);
							let (mut sum, mut weight) = (Vec3::ZERO, 0.0);
							for index in 0..128 {
								let h = importance_sample_ggx(hammersley(index, 128), roughness, normal);
								let l = 2.0 * normal.dot(h) * h - normal;
								let n_dot_l = normal.dot(l);
								if n_dot_l > 0.0 {
									sum += previous.sample_bilinear(l) * n_dot_l;
									weight += n_dot_l;
								}
							}
							pixels.push(stored(if weight > 0.0 { sum / weight * kept } else { Vec3::ZERO }));
						}
					}
					pixels
				});
				chain.push(CubeImage { size, faces });
			}
			chain
		}
		let sky = gradient_cube(16, Vec3::new(0.2, 0.4, 0.9), Vec3::new(0.6, 0.7, 0.9), Vec3::new(0.3, 0.3, 0.2));
		let haze = cube_from(16, |_, _, direction| Vec3::splat(direction.y.max(0.0).powf(0.7)));
		let [sky_chain, haze_chain] = prefilter_specular_all([&sky, &haze], 4);
		for (together, alone) in [(sky_chain, one_at_a_time(&sky, FIRST_LEVEL, 4)), (haze_chain, one_at_a_time(&haze, Vec3::ONE, 4))] {
			assert_eq!(together.len(), alone.len());
			for (a, b) in together.iter().zip(&alone) {
				assert_eq!((a.size, &a.faces), (b.size, &b.faces));
			}
		}
	}

	#[test]
	fn split_sum_matches_studio_table() {
		// Studio's brdfLUT.dds at texel centres (row n·v, column roughness): (roughness, n·v, scale, bias)
		let samples = [
			(0.501953, 0.251953, 0.7554, 0.0798),
			(0.998047, 0.998047, 0.3096, 0.0),
			(0.001953, 0.501953, 0.9692, 0.0306),
			(0.751953, 0.064453, 0.8320, 0.0611),
			(0.251953, 0.783203, 0.9922, 0.0008),
			(0.126953, 0.126953, 0.5005, 0.4895),
		];
		for (roughness, n_dot_v, scale, bias) in samples {
			let [a, b] = split_sum_brdf(roughness, n_dot_v, 4096);
			assert!((a - scale).abs() < 0.006 && (b - bias).abs() < 0.006, "roughness {roughness} n·v {n_dot_v}: {a} {b} vs {scale} {bias}");
		}
	}

	/// The client's sky through an Atmosphere: the haze's share straight up (1 - h 0.9791 over the default skybox
	/// 77 degrees up at Haze 1, Studio's profile 0.9702), and by night the skybox under the haze tinted towards the
	/// colour below the horizon (a fifth of it straight up, all of it at the horizon, 0.62 where y / max(|x|, |z|) is
	/// 0.5; without haze none, 0.375).
	#[test]
	fn the_sky_through_the_haze_is_the_clients() {
		let atmosphere = crate::scene::environment::Atmosphere { density: 0.3, offset: 0.0, color: Vec3::ZERO, decay: Vec3::ONE, glare: 0.0, haze: 1.0 };
		let sky = AtmosphereSky::new(&atmosphere, [Vec3::ZERO; 6], (Vec3::Y, Vec3::ONE), 0.0, Vec3::ONE);
		let up = Vec3::new(0.0, 77f32.to_radians().sin(), 77f32.to_radians().cos());
		assert!((1.0 - sky.haze(up) - 0.9791).abs() < 0.0015, "{}", 1.0 - sky.haze(up));
		let tint = (Vec3::ZERO, Vec3::ONE);
		let share = |direction: Vec3, hazed: bool| if hazed { hazed_tint_at(tint, direction).x.sqrt() } else { tint_at(tint, direction).x.sqrt() };
		assert!((share(Vec3::Y, true) - 0.2).abs() < 1e-6 && share(Vec3::Y, false) == 0.0);
		assert!((share(Vec3::new(0.0, 1.0, 0.0001), true) - 0.2).abs() < 1e-3);
		assert!((share(Vec3::new(0.0, 1.0, 2.0).normalize(), true) - 0.615).abs() < 1e-3 && (share(Vec3::new(0.0, 1.0, 2.0).normalize(), false) - 0.375).abs() < 1e-3);
		assert_eq!(share(Vec3::new(1.0, 0.0, 0.0), true), 1.0);
		assert_eq!(share(Vec3::new(1.0, -0.5, 0.0), true), 1.0);
	}

	/// The Atmosphere's glare by night is the directional light's own, its floor under EnvironmentDiffuseScale
	/// included (the client's scene target: 0.218 at midnight and 20 o'clock at 1, 0.071 at midnight at 0 and 0.5).
	#[test]
	fn the_night_glare_follows_the_light() {
		for (clock, scale, share) in [(0.0f32, 1.0f32, 0.21778f32), (0.0, 0.545, 0.07111), (0.0, 0.0, 0.07111), (20.0, 1.0, 0.21778), (20.0, 0.0, 0.02880), (12.0, 0.5, 1.0)] {
			let (towards, strength) = glare_light(clock, 0.0, scale);
			assert!((strength - Vec3::splat(share)).abs().max_element() < 2e-4, "{clock} at {scale}: {strength:?}");
			assert_eq!(towards, direct_light(clock, 0.0, scale).direction);
		}
	}

	/// ColorShift_Top on the directional light as the client's scene target shows it (a white light at noon or the
	/// sky's floor at midnight alike): a red shift at EnvironmentDiffuseScale 1 leaves 1.598, 0.184, 0.184 of the
	/// light, an orange one 1.539, 0.583, 0.264; at 0 red gives 2.155, 0.423, 0.423; at 0.5 halfway.
	#[test]
	fn colour_shift_top_tints_the_light_as_the_client_does() {
		let white = Vec3::splat(0.5);
		for (shift, scale, relative) in [(Vec3::X, 1.0f32, Vec3::new(1.598, 0.184, 0.184)), (Vec3::new(1.0, 0.5, 0.0), 1.0, Vec3::new(1.539, 0.583, 0.264)), (Vec3::X, 0.0, Vec3::new(2.155, 0.423, 0.423)), (Vec3::X, 0.5, Vec3::new(1.876, 0.303, 0.303))] {
			let tinted = sun_tint(white, shift, scale) / white;
			assert!((tinted - relative).abs().max_element() < 0.003, "{shift:?} at {scale}: {tinted:?}");
		}
	}

	/// The client's light and sky by ClockTime (LIGHT_STRENGTH, SKY_ABOVE, SKY_BELOW) between their keys.
	#[test]
	fn the_light_and_the_sky_follow_the_clients_keys() {
		for (clock, red, blue) in [(0.0f32, 0.07111, 0.07111), (4.0, 0.0256, 0.0256), (5.5, 0.00444, 0.00444), (6.1875, 0.69444, 0.02778), (6.375, 0.87111, 0.44444), (12.0, 1.0, 1.0), (17.625, 0.32111, 0.3025), (17.875, 0.01778, 0.00694), (19.5, 0.02483, 0.02483), (23.0, 0.05877, 0.05877)] {
			let light = direct_light(clock, 0.0, 0.0);
			assert!((light.strength.x - red).abs() < 2e-4 && (light.strength.z - blue).abs() < 2e-4, "{clock}: {:?}", light.strength);
			// and at least the sky's own light with EnvironmentDiffuseScale 1
			assert!((direct_light(clock, 0.0, 1.0).strength.x - red.max(0.21778)).abs() < 2e-4, "{clock}");
		}
		let moonlit = |clock: f32| (direct_light(clock, 40.0, 0.0).direction - moon_direction(clock, 40.0)).length() < 1e-4;
		assert!(moonlit(4.6875) && !moonlit(4.75) && !moonlit(19.25) && moonlit(19.3125));
		for (clock, scale, above, below) in [(0.0f32, 1.0f32, [0.2, 0.2, 0.2], [0.1, 0.1, 0.1]), (4.5, 1.0, [0.135, 0.135, 0.15], [0.27333, 0.24, 0.28667]), (5.25, 1.0, [0.235, 0.21, 0.155], [0.36833, 0.285, 0.29667]), (5.25, 0.0, [0.135, 0.11, 0.055], [0.36833, 0.285, 0.29667]), (18.25, 1.0, [0.2, 0.15, 0.1125], [0.325, 0.225, 0.275]), (20.5, 0.5, [0.0691, 0.0691, 0.0691], [0.2, 0.15, 0.2]), (22.0, 0.0, [0.0; 3], [0.0; 3])] {
			let (a, b) = sky_tint(clock, scale).expect("a tint by night");
			assert!((a - Vec3::from(above)).abs().max_element() < 1e-3 && (b - Vec3::from(below)).abs().max_element() < 1e-3, "{clock} at {scale}: {a:?} {b:?}");
		}
		assert!(sky_tint(6.5, 1.0).is_none() && sky_tint(12.0, 1.0).is_none() && sky_tint(17.5, 1.0).is_none());
	}

	#[test]
	fn sun_matches_studio_samples() {
		// latitude, clock time, Studio's GetSunDirection()
		let samples = [
			(0.0, 14.5, Vec3::new(-0.558276, 0.727560, -0.398729)),
			(41.7333, 14.5, Vec3::new(-0.578192, 0.753514, 0.312908)),
			(-30.0, 3.0, Vec3::new(0.420604, -0.420604, -0.803856)),
			(90.0, 21.0, Vec3::new(-0.281928, -0.281928, 0.917079)),
			(23.5, 6.0, Vec3::new(1.0, 0.0, 0.000004)),
		];
		for (latitude, time, expected) in samples {
			let direction = sun_direction(time, latitude);
			assert!(direction.distance(expected) < 2e-4, "{latitude} {time}: {direction} vs {expected}");
		}
	}
}
