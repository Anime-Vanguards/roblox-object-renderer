//! Rules of surfaces as a Roblox client draws them, on a scene each that needs no Roblox content: how far a
//! texture's footprint on a tilted surface is read (notes/materials.md "Texture footprints"), what the ambient
//! occlusion is on (notes/render.md "Ambient occlusion") and how large a classic head is ("Parts").

use super::*;
use crate::scene::build::{ModelBuilder, PartSpec};
use rbx_dom_weak::InstanceBuilder;
use rbx_dom_weak::types::{Enum, Vector3};

struct Rules {
	renderer: Renderer,
	state: std::path::PathBuf,
}

impl Rules {
	fn new(name: &str) -> Self {
		let state = std::env::temp_dir().join(format!("ror-surface-rules-{name}-{}", std::process::id()));
		std::fs::create_dir_all(&state).unwrap();
		let gpu = crate::render::test_gpu();
		let assets = ror_assets::Assets::new(ror_assets::AssetConfig { offline: true, ..ror_assets::AssetConfig::new(&state) });
		Self { renderer: Renderer::new(gpu, assets).expect("a renderer"), state }
	}

	/// `model` under Ambient alone, from `eye` towards `target`: its 320 x 180 picture's red channel.
	fn flat(&self, model: ModelBuilder, eye: [f32; 3], target: [f32; 3], fov: f32) -> Vec<u8> {
		let mut scene = crate::scene::extract::extract(&model.into_document());
		let environment = &mut scene.environment;
		(environment.ambient, environment.outdoor_ambient, environment.brightness) = (Vec3::splat(0.5), Vec3::ZERO, 0.0);
		(environment.environment_diffuse_scale, environment.environment_specular_scale) = (0.0, 0.0);
		environment.global_shadows = false;
		let request = ViewRequest { width: 320, height: 180, camera: CameraSpec::LookAt { eye, target, fov }, background: Background::Color([0.0; 3]), bloom: false, ..Default::default() };
		let (images, stats) = self.renderer.render(&scene, std::slice::from_ref(&request)).unwrap();
		assert!(stats.missing.iter().all(|reason| reason.contains("rbxasset://")), "missing {:?}", stats.missing);
		images[0].rgba.iter().step_by(4).copied().collect()
	}
}

impl Drop for Rules {
	fn drop(&mut self) {
		let _ = std::fs::remove_dir_all(&self.state);
	}
}

fn at(picture: &[u8], x: usize, y: usize) -> i32 {
	picture[y * 320 + x] as i32
}

#[test]
fn the_occlusion_keeps_to_its_own_side_of_a_step() {
	let rules = Rules::new("step");
	// a wall facing the eye and a block standing 1.5 studs before it: the wall's pixels beside the block
	let bare = {
		let mut model = ModelBuilder::new("Wall");
		model.part(&PartSpec { name: "Wall".into(), cframe: Affine3A::from_translation(Vec3::new(0.0, 0.0, 4.5)), size: Vec3::new(40.0, 40.0, 1.0), color: [255; 3], ..Default::default() });
		model.part(&PartSpec { name: "Block".into(), cframe: Affine3A::from_translation(Vec3::new(0.0, 0.0, 2.0)), size: Vec3::new(3.0, 3.0, 1.0), color: [255; 3], ..Default::default() });
		rules.flat(model, [0.0, 0.0, -12.0], [0.0; 3], 50.0)
	};
	// the block's edge: 1.5 studs of 180 / (2 tan 25) / 13.5 pixels from the middle
	let edge = 160 + (1.5 * 180.0 / (2.0 * 25f32.to_radians().tan()) / 13.5f32).ceil() as usize;
	let (near, far) = (edge + 3, 300);
	assert!(at(&bare, near, 90) < at(&bare, far, 90) - 20, "the wall darkens beside the block: {} against {}", at(&bare, near, 90), at(&bare, far, 90));
	// the last pass takes each side's own results: the block is as bright at its edge as in its middle
	assert!((at(&bare, edge - 4, 90) - at(&bare, 160, 90)).abs() <= 1, "the block's own face takes none: {} against {}", at(&bare, edge - 4, 90), at(&bare, 160, 90));
}


#[test]
fn a_classic_head_is_0_8_of_its_mesh() {
	let rules = Rules::new("heads");
	let mut model = ModelBuilder::new("Head");
	let part = model.part(&PartSpec { name: "Head".into(), size: Vec3::new(2.0, 1.0, 1.0), color: [255; 3], ..Default::default() });
	model.child(part, InstanceBuilder::new("SpecialMesh").with_property("MeshType", Enum::from_u32(0)).with_property("Scale", Vector3::new(1.25, 1.25, 1.25)));
	let picture = rules.flat(model, [0.0, 0.0, -20.0], [0.0; 3], 8.0);
	let lit = |x: usize, y: usize| at(&picture, x, y) > 20;
	let (across, tall) = ((0..320).filter(|&x| lit(x, 90)).count() as f32, (0..180).filter(|&y| lit(160, y)).count() as f32);
	// 1.25 studs of the mesh's 1.198 and 1.202 at 0.8, at the silhouette's distance (the middle across; the front rim tall)
	let stud = |distance: f32| 180.0 / (2.0 * 4f32.to_radians().tan() * distance);
	assert!((across - 1.1975 * stud(20.0)).abs() <= 1.5, "{across} pixels across, {} expected", 1.1975 * stud(20.0));
	assert!((tall - 1.2025 * stud(19.5)).abs() <= 2.5, "{tall} pixels tall, {} expected", 1.2025 * stud(19.5));
}
