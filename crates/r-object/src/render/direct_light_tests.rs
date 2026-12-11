//! The direct light as a Roblox client draws it (notes/render.md "Direct specular"): the sun on plates of known
//! roughness, metalness and normal, read as radiance and held against the law the client's scene target gave
//! (fixtures/sun-highlights.luau is its picture). Scenes that need no Roblox content.

use super::*;
use crate::scene::build::{ModelBuilder, PartSpec};
use rbx_dom_weak::InstanceBuilder;
use rbx_dom_weak::types::{ContentId, Enum, Vector3};

/// How far the camera stands from the plates, in studs.
const DISTANCE: f32 = 20.0;
/// A plate's light at Brightness 1 where a texture's white reflects all of it: 1.0037 of a part's white over 1.02367.
const SUN: f32 = 1.0037 / 1.02367;

struct Kit {
	renderer: Renderer,
	state: std::path::PathBuf,
	quad: String,
	black: String,
}

/// A plate's look.
#[derive(Clone, Copy)]
struct Plate {
	/// the maps' levels; `None` for a part of `material`
	maps: Option<(u8, u8, u8)>,
	material: u32,
	color: u8,
	/// a black Decal over a part
	decal: bool,
	/// a normal map of one direction, its x and y
	normal: Option<(u8, u8)>,
}

/// Where a plate stands: the camera this many degrees from the sun, the plate's normal `turn` degrees from the half
/// vector, about it by `about`.
#[derive(Clone, Copy, Debug)]
struct Place {
	view: f32,
	turn: f32,
	about: f32,
}

fn maps(color: u8, metalness: u8, roughness: u8) -> Plate {
	Plate { maps: Some((color, metalness, roughness)), material: 272, color: 255, decal: false, normal: None }
}

fn part(material: u32, color: u8) -> Plate {
	Plate { maps: None, material, color, decal: false, normal: None }
}

fn sun() -> Vec3 {
	environment::sun_direction(14.5, 0.0)
}

/// The directions to the camera, and of the plate's x, y and normal.
fn frame(place: Place) -> (Vec3, [Vec3; 3]) {
	let side = sun().cross(Vec3::Y).normalize();
	let (sin, cos) = place.view.to_radians().sin_cos();
	let view = (sun() * cos + side * sin).normalize();
	let half = (view + sun()).normalize();
	let across = half.cross(Vec3::new(0.3, 1.0, 0.2)).normalize();
	let axis = glam::Quat::from_axis_angle(half, place.about.to_radians()) * across;
	let normal = (glam::Quat::from_axis_angle(axis, place.turn.to_radians()) * half).normalize();
	let x = Vec3::Y.cross(normal).normalize();
	(view, [x, normal.cross(x), normal])
}

/// The law: what a plate reflects of the sun at Brightness 1, EnvironmentSpecularScale `scale`.
fn law(plate: Plate, place: Place, scale: f32) -> f32 {
	let (view, [x, y, normal]) = frame(place);
	let fade = 1.0 - DISTANCE / 1200.0;
	let (albedo, metalness, roughness) = match plate.maps {
		Some((color, metalness, roughness)) => (color as f32 / 255.0, metalness as f32 / 255.0, roughness as f32 / 255.0),
		None if plate.decal => (0.0, 0.0, 0.2383),
		None => (1.02367 * (plate.color as f32 / 255.0).powi(2), 0.0, 0.4),
	};
	// (the maps are black or white alone: their decode does not matter)
	let slope = match (plate.maps, plate.normal) {
		(Some(_), Some((nx, ny))) => Vec2::new(nx as f32, ny as f32) / 255.0 * 2.0 - 1.0,
		(Some(_), None) => Vec2::splat(1.0 / 255.0),
		_ => Vec2::ZERO,
	};
	let up = if plate.normal.is_some() { (1.0 - slope.length_squared()).sqrt() } else { 1.0 };
	let n = (x * (slope.x * fade) + y * (slope.y * fade) + normal * (1.0 + (up - 1.0) * fade)).normalize();
	let half = (view + sun()).normalize();
	let (nl, nh, vh) = (n.dot(sun()).max(0.0), n.dot(half), view.dot(half));
	let m = metalness * scale * fade;
	let f0 = 0.04 * (1.0 - m) + albedo * m;
	let f = f0 + (1.0 - f0) * (1.0 - vh).powi(5);
	let alpha = (0.089 + 0.911 * roughness).powi(2);
	let d = alpha * alpha / (nh * nh * (alpha * alpha - 1.0) + 1.0).powi(2);
	let lobe = d * (1.0 + alpha * alpha) * 8.0 / ((1.0 + 3.0 * nh) * (1.0 + 6.0 * vh));
	SUN * nl * (albedo * (1.0 - m) * (1.0 - scale * fade * f) + lobe * f)
}

impl Kit {
	fn new(name: &str) -> Self {
		let state = std::env::temp_dir().join(format!("r-object-direct-light-{name}-{}", std::process::id()));
		std::fs::create_dir_all(&state).unwrap();
		let gpu = crate::render::test_gpu();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(&state) });
		let mut kit = Self { renderer: Renderer::new(gpu, assets).expect("a renderer"), state, quad: String::new(), black: String::new() };
		// a quad a stud wide facing +Z, u along +X and the image's up along +Y, its tangents the file's own
		let mut bytes = b"version 2.00\n".to_vec();
		bytes.extend_from_slice(&12u16.to_le_bytes());
		bytes.extend_from_slice(&[40, 12]);
		bytes.extend_from_slice(&4u32.to_le_bytes());
		bytes.extend_from_slice(&2u32.to_le_bytes());
		for (x, y) in [(-0.5f32, -0.5f32), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)] {
			for value in [x, y, 0.0, 0.0, 0.0, 1.0, x + 0.5, 0.5 - y] {
				bytes.extend_from_slice(&value.to_le_bytes());
			}
			bytes.extend_from_slice(&[254, 127, 127, 254]);
			bytes.extend_from_slice(&[255; 4]);
		}
		for index in [0u32, 1, 2, 0, 2, 3] {
			bytes.extend_from_slice(&index.to_le_bytes());
		}
		let path = kit.state.join("quad.mesh");
		std::fs::write(&path, bytes).unwrap();
		kit.quad = Self::uri(&path);
		kit.black = kit.image([0; 3]);
		kit
	}

	fn uri(path: &std::path::Path) -> String {
		format!("file:///{}", path.display().to_string().replace('\\', "/"))
	}

	fn image(&self, rgb: [u8; 3]) -> String {
		let path = self.state.join(format!("{}-{}-{}.png", rgb[0], rgb[1], rgb[2]));
		crate::output::write_png(&path, 8, 8, &[rgb[0], rgb[1], rgb[2], 255].repeat(64), false).unwrap();
		Self::uri(&path)
	}

	/// The middle of a plate's radiance under the sun at Brightness 1 and EnvironmentSpecularScale `scale`, the sky
	/// black, near `expected`.
	fn radiance(&self, plate: Plate, place: Place, scale: f32, expected: f32) -> f32 {
		let (view, [x, y, normal]) = frame(place);
		let centre = Vec3::new(0.0, 600.0, 0.0);
		let cframe = Affine3A::from_mat3_translation(glam::Mat3::from_cols(x, y, normal), centre);
		let mut model = ModelBuilder::new("Plate");
		if let Some((color, metalness, roughness)) = plate.maps {
			let size = Vec3::new(4.0, 4.0, 0.1);
			let part = model.part(&PartSpec { class: "MeshPart", name: "Plate".into(), cframe, size, color: [255; 3], material: 272, cast_shadow: false, ..Default::default() });
			model.set(part, "MeshId", ContentId::from(self.quad.as_str()));
			model.set(part, "InitialSize", Vector3::new(1.0, 1.0, 0.1));
			let gray = |level: u8| ContentId::from(self.image([level; 3]).as_str());
			let mut surface = InstanceBuilder::new("SurfaceAppearance").with_property("ColorMap", gray(color)).with_property("MetalnessMap", gray(metalness)).with_property("RoughnessMap", gray(roughness)).with_property("AlphaMode", Enum::from_u32(0));
			if let Some((nx, ny)) = plate.normal {
				let slope = Vec2::new(nx as f32, ny as f32) / 255.0 * 2.0 - 1.0;
				let blue = (((1.0 - slope.length_squared()).sqrt() + 1.0) / 2.0 * 255.0).round() as u8;
				surface = surface.with_property("NormalMap", ContentId::from(self.image([nx, ny, blue]).as_str()));
			}
			model.child(part, surface);
		} else {
			// its back face, NormalId Back, is the plate
			let at = Affine3A::from_mat3_translation(glam::Mat3::from_cols(x, y, normal), centre - normal * 0.05);
			let part = model.part(&PartSpec { name: "Plate".into(), cframe: at, size: Vec3::new(4.0, 4.0, 0.1), color: [plate.color; 3], material: plate.material, cast_shadow: false, ..Default::default() });
			if plate.decal {
				model.child(part, InstanceBuilder::new("Decal").with_property("Texture", ContentId::from(self.black.as_str())).with_property("Face", Enum::from_u32(2)));
			}
		}
		let mut scene = crate::scene::extract::extract(&model.into_document());
		let environment = &mut scene.environment;
		// (the renderer's own target is 10 bits of √: the dim ones under a brighter sun)
		let brightness = (0.4 / expected).clamp(1.0, 10.0);
		(environment.ambient, environment.outdoor_ambient, environment.brightness) = (Vec3::ZERO, Vec3::ZERO, brightness);
		(environment.environment_diffuse_scale, environment.environment_specular_scale) = (0.0, scale);
		(environment.clock_time, environment.geographic_latitude, environment.global_shadows) = (14.5, 0.0, false);
		environment.sky = Some(crate::scene::environment::Sky { skybox: std::array::from_fn(|_| self.black.clone()), celestial_bodies_shown: false, ..Default::default() });
		// the picture holds √(radiance · linear_scale): 0.7 of it at the radiance expected
		let linear_scale = 0.49 / (expected * brightness);
		let request = ViewRequest {
			width: 64,
			height: 64,
			camera: CameraSpec::LookAt { eye: (centre + view * DISTANCE).into(), target: centre.into(), fov: 2.0 },
			background: Background::Color([0.0; 3]),
			bloom: false,
			linear_scale: Some(linear_scale),
			..Default::default()
		};
		let (images, stats) = self.renderer.render(&scene, std::slice::from_ref(&request)).unwrap();
		assert!(stats.missing.iter().all(|reason| reason.contains("rbxasset")), "missing {:?}", stats.missing);
		let mut sum = 0.0;
		for row in 30..34usize {
			for column in 30..34usize {
				sum += (images[0].rgba[(row * 64 + column) * 4] as f32 / 255.0).powi(2);
			}
		}
		sum / 16.0 / linear_scale / brightness
	}

	/// Holds a plate's radiance to the law, within `tolerance` of it and the target's step in the dark.
	fn check(&self, what: &str, plate: Plate, place: Place, scale: f32, tolerance: f32) {
		let expected = law(plate, place, scale);
		let drawn = self.radiance(plate, place, scale, expected);
		assert!((drawn - expected).abs() < expected * tolerance + 5e-5, "{what} at {place:?}, EnvironmentSpecularScale {scale}: {drawn}, {expected} expected");
	}
}

impl Drop for Kit {
	fn drop(&mut self) {
		let _ = std::fs::remove_dir_all(&self.state);
	}
}

const PLACES: [Place; 6] = [
	Place { view: 10.0, turn: 0.0, about: 0.0 },
	Place { view: 50.0, turn: 14.0, about: 40.0 },
	Place { view: 90.0, turn: 5.0, about: 150.0 },
	Place { view: 90.0, turn: 30.0, about: 250.0 },
	Place { view: 130.0, turn: 10.0, about: 200.0 },
	Place { view: 20.0, turn: 45.0, about: 100.0 },
];

/// A SurfaceAppearance's plates of four roughnesses, dielectrics and metals, at and round the sun's mirror direction and
/// up to 130 degrees of view: GGX at (0.089 + 0.911 roughness)², its level, its visibility of n·h and v·h alone,
/// Schlick's rise from 0.04 or the metal's colour, the diffuse light giving up the Fresnel's share.
#[test]
fn the_sun_s_light_is_the_client_s_law() {
	let kit = Kit::new("law");
	for place in PLACES {
		for roughness in [77u8, 128, 190, 255] {
			kit.check("a black dielectric", maps(0, 0, roughness), place, 0.0, 0.03);
		}
		kit.check("a white dielectric", maps(255, 0, 128), place, 0.0, 0.015);
		kit.check("a white dielectric", maps(255, 0, 190), place, 1.0, 0.015);
		kit.check("a white metal", maps(255, 255, 128), place, 1.0, 0.03);
		kit.check("a white metal, half fading in", maps(255, 255, 190), place, 0.5, 0.02);
	}
}

/// Parts without textures: SmoothPlastic's roughness is 0.4, a part's colour is 1.02367 of a texture's, and a Decal
/// shines at 0.2383 whatever its part's.
#[test]
fn parts_and_decals_shine_as_the_client_s() {
	let kit = Kit::new("parts");
	for place in PLACES {
		kit.check("black SmoothPlastic", part(272, 0), place, 0.0, 0.02);
		kit.check("white SmoothPlastic", part(272, 255), place, 0.0, 0.01);
		if place.turn < 40.0 {
			kit.check("a black Decal", Plate { decal: true, ..part(272, 255) }, place, 0.0, 0.03);
		}
	}
}

/// A normal map leans a surface by its texel times 1 - depth / 1200, and a SurfaceAppearance without one by the 1/255
/// of a client's flat texel (128, 128, 255): on smooth plates a tenth of a degree of it is seen.
#[test]
fn normal_maps_lean_as_the_client_s() {
	let kit = Kit::new("normals");
	let place = |turn: f32, about: f32| Place { view: 40.0, turn, about };
	for about in [0.0, 90.0, 180.0, 270.0] {
		// (33 of 255 is an α of 0.043: half a lobe's width off, where its slope is steepest)
		kit.check("no normal map", maps(0, 0, 33), place(1.5, about), 0.0, 0.05);
		let leaning = Plate { normal: Some((150, 120)), ..maps(0, 0, 150) };
		kit.check("a normal map", leaning, place(18.0, about), 0.0, 0.05);
	}
}
