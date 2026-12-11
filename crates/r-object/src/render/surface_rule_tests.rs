//! Rules of surfaces as a Roblox client draws them, on a scene each that needs no Roblox content: how far a
//! texture's footprint on a tilted surface is read (notes/materials.md "Texture footprints"), what the ambient
//! occlusion is on (notes/render.md "Ambient occlusion"), how large a classic head is ("Parts") and how opaque a
//! ForceField is ("ForceField").

use super::*;
use crate::scene::build::{ModelBuilder, PartSpec};
use rbx_dom_weak::InstanceBuilder;
use rbx_dom_weak::types::{Content, ContentId, Enum, Vector3};

struct Rules {
	renderer: Renderer,
	state: std::path::PathBuf,
}

impl Rules {
	fn new(name: &str) -> Self {
		let state = std::env::temp_dir().join(format!("r-object-surface-rules-{name}-{}", std::process::id()));
		std::fs::create_dir_all(&state).unwrap();
		let gpu = crate::render::test_gpu();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(&state) });
		Self { renderer: Renderer::new(gpu, assets).expect("a renderer"), state }
	}

	fn file(&self, name: &str, bytes: &[u8]) -> String {
		let path = self.state.join(name);
		std::fs::write(&path, bytes).unwrap();
		format!("file:///{}", path.display().to_string().replace('\\', "/"))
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

/// An uncompressed DDS file, 128 texels a side, level 0 white and every other level black.
fn white_then_black() -> Vec<u8> {
	let mut bytes = b"DDS ".to_vec();
	let mut word = |value: u32| bytes.extend_from_slice(&value.to_le_bytes());
	[124, 0x2_100f, 128, 128, 512, 0, 8].into_iter().for_each(&mut word);
	(0..11).for_each(|_| word(0));
	[32, 0x41, 0, 32, 0x00ff_0000, 0x0000_ff00, 0x0000_00ff, 0xff00_0000].into_iter().for_each(&mut word);
	[0x40_1008, 0, 0, 0, 0].into_iter().for_each(&mut word);
	for level in 0..8 {
		let side = 128usize >> level;
		let texel = if level == 0 { [255u8; 4] } else { [0, 0, 0, 255] };
		bytes.extend(std::iter::repeat_n(texel, side * side).flatten());
	}
	bytes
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

#[test]
fn a_footprint_is_its_ellipse_and_a_part_s_own_texture_reads_its_long_axis() {
	let rules = Rules::new("footprints");
	let texture = rules.file("levels.dds", &white_then_black());
	let quad = rules.file("quad.mesh", &vertex_colour_tests::quad_mesh([255; 4]));
	// 4 studs of 128 texels from where a stud is 45 pixels, 0.7 texels a pixel facing on, tilted 70 degrees about an
	// axis: the footprint is an ellipse of 0.7 by 2.1 texels, its axes along the screen's (`0`) or the diagonals' (`45`)
	let distance = 180.0 / (2.0 * 10f32.to_radians().tan() * 45.25);
	let tilted = |about: f32| {
		let (sin, cos) = about.to_radians().sin_cos();
		Affine3A::from_axis_angle(Vec3::new(cos, sin, 0.0), 70f32.to_radians())
	};
	let middle = |model: ModelBuilder| at(&rules.flat(model, [0.0, 0.0, -distance], [0.0; 3], 20.0), 160, 90);
	for about in [0.0, 45.0, 20.0, 70.0] {
		// a Decal reads along the long axis: level 0
		let mut model = ModelBuilder::new("Decal");
		let part = model.part(&PartSpec { cframe: tilted(about), size: Vec3::new(4.0, 4.0, 0.05), color: [0; 3], cast_shadow: false, ..Default::default() });
		model.child(part, InstanceBuilder::new("Decal").with_property("Texture", ContentId::from(texture.as_str())).with_property("Face", Enum::from_u32(5)));
		let decal = middle(model);
		assert!(decal > 110, "a Decal tilted about {about} degrees reads level 0: {decal}");
		// a MeshPart's TextureContent reads the long axis' level, 1, as near as the adapter's own level goes: on the
		// diagonals some take the longer derivative's, 0.65 (a software adapter 26 of 255, a GPU under 20)
		let mut model = ModelBuilder::new("TextureContent");
		let part = model.part(&PartSpec { class: "MeshPart", cframe: tilted(about), size: Vec3::new(4.0, 4.0, 0.05), cast_shadow: false, ..Default::default() });
		model.set(part, "MeshContent", Content::from_uri(quad.as_str()));
		model.set(part, "InitialSize", Vector3::new(4.0, 4.0, 0.05));
		model.set(part, "TextureContent", Content::from_uri(texture.as_str()));
		let own = middle(model);
		assert!(own < if about == 0.0 { 20 } else { 64 }, "a MeshPart's own texture tilted about {about} degrees reads level 1: {own}");
	}
}


#[test]
fn decals_take_no_ambient_occlusion() {
	let rules = Rules::new("decals");
	let path = rules.state.join("white.png");
	crate::output::write_png(&path, 8, 8, &[255; 8 * 8 * 4], false).unwrap();
	let white = format!("file:///{}", path.display().to_string().replace('\\', "/"));
	// a wall facing the eye and a block standing 1.5 studs before it: the wall's pixels beside the block
	let wall = |decal: bool| {
		let mut model = ModelBuilder::new("Wall");
		let part = model.part(&PartSpec { name: "Wall".into(), cframe: Affine3A::from_translation(Vec3::new(0.0, 0.0, 4.5)), size: Vec3::new(40.0, 40.0, 1.0), color: [255; 3], ..Default::default() });
		if decal {
			model.child(part, InstanceBuilder::new("Decal").with_property("Texture", ContentId::from(white.as_str())).with_property("Face", Enum::from_u32(5)));
		}
		model.part(&PartSpec { name: "Block".into(), cframe: Affine3A::from_translation(Vec3::new(0.0, 0.0, 2.0)), size: Vec3::new(3.0, 3.0, 1.0), color: [255; 3], ..Default::default() });
		rules.flat(model, [0.0, 0.0, -12.0], [0.0; 3], 50.0)
	};
	let (bare, covered) = (wall(false), wall(true));
	// the block's edge: 1.5 studs of 180 / (2 tan 25) / 13.5 pixels from the middle
	let edge = 160 + (1.5 * 180.0 / (2.0 * 25f32.to_radians().tan()) / 13.5f32).ceil() as usize;
	let (near, far) = (edge + 3, 300);
	assert!(at(&bare, near, 90) < at(&bare, far, 90) - 20, "the wall darkens beside the block: {} against {}", at(&bare, near, 90), at(&bare, far, 90));
	assert!((at(&covered, near, 90) - at(&covered, far, 90)).abs() <= 1, "the Decal on it does not: {} against {}", at(&covered, near, 90), at(&covered, far, 90));
}

/// What a ForceField of `gray` shows over black through layers of these alphas, as the gray of a SmoothPlastic part
/// under `flat`'s Ambient that shows the same: √(1.9375) c times what they cover, over √(1.9815 · 0.5²).
/// A MaterialVariant shades as its maps make it, not as its base material: a Roblox client 0.747 draws a cube of a
/// variant on Metal exactly as one on Plastic, Wood, Brick, Concrete or Fabric, maps or none (the scene board's
/// material-variants, under the sun and the sky). Before, r-object drew the Metal variant as metal.
#[test]
fn a_material_variant_shades_alike_on_every_base_material() {
	let rules = Rules::new("variant-base");
	let draw = |material: u32, variant: bool| {
		let mut model = ModelBuilder::new("Variant");
		model.part(&PartSpec { name: "Cube".into(), size: Vec3::splat(3.0), color: [163, 162, 165], material, ..Default::default() });
		let mut scene = crate::scene::extract::extract(&model.into_document());
		if variant {
			Arc::make_mut(&mut scene.parts[0]).material_variant = "V".into();
			scene.materials.variants.push(crate::scene::MaterialVariant {
				name: "V".into(),
				base_material: material,
				color_map: None,
				normal_map: None,
				metalness_map: None,
				roughness_map: None,
				emissive_mask: None,
				texture_pack: None,
				studs_per_tile: 10.0,
				pattern: 0,
				emissive_strength: 1.0,
				emissive_tint: Vec3::ONE,
			});
		}
		let request = ViewRequest { width: 160, height: 90, camera: CameraSpec::LookAt { eye: [3.2, 3.0, 4.2], target: [0.0, 0.0, 0.0], fov: 50.0 }, background: Background::Color([0.4, 0.6, 0.8]), bloom: false, ..Default::default() };
		let (images, _) = rules.renderer.render(&scene, std::slice::from_ref(&request)).unwrap();
		images[0].rgba.clone()
	};
	let plastic = draw(256, true);
	assert_eq!(draw(1088, true), plastic, "a variant on Metal shades as one on Plastic");
	assert_eq!(draw(512, true), plastic, "and on Wood");
	assert_ne!(draw(1088, false), plastic, "plain Metal is metal");
}

/// A MaterialVariant with a map a client never loads (a local `rbxasset://` file) draws without its maps at half its
/// colour: a Roblox client 0.747 draws such a variant's cube in its colour times 0.50 (white, red, blue and grey parts,
/// a local ColorMap or NormalMap alike). Before, r-object drew the local map over the part's whole colour.
#[test]
fn a_material_variant_with_a_local_map_draws_at_half_its_colour() {
	let rules = Rules::new("variant-local");
	let draw = |color: [u8; 3], map: Option<&str>| {
		let mut model = ModelBuilder::new("Variant");
		model.part(&PartSpec { name: "Cube".into(), size: Vec3::splat(3.0), color, material: 256, ..Default::default() });
		let mut scene = crate::scene::extract::extract(&model.into_document());
		Arc::make_mut(&mut scene.parts[0]).material_variant = "V".into();
		scene.materials.variants.push(crate::scene::MaterialVariant {
			name: "V".into(),
			base_material: 256,
			color_map: None,
			normal_map: map.map(str::to_string),
			metalness_map: None,
			roughness_map: None,
			emissive_mask: None,
			texture_pack: None,
			studs_per_tile: 10.0,
			pattern: 0,
			emissive_strength: 1.0,
			emissive_tint: Vec3::ONE,
		});
		let request = ViewRequest { width: 160, height: 90, camera: CameraSpec::LookAt { eye: [3.2, 3.0, 4.2], target: [0.0, 0.0, 0.0], fov: 50.0 }, background: Background::Color([0.4, 0.6, 0.8]), bloom: false, ..Default::default() };
		let (images, _) = rules.renderer.render(&scene, std::slice::from_ref(&request)).unwrap();
		images[0].rgba.clone()
	};
	let local = draw([200, 100, 40], Some("rbxasset://textures/SurfacesDefault.png"));
	let half = draw([100, 50, 20], None);
	let apart = local.iter().zip(&half).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
	assert!(apart <= 1, "a variant with a local map draws as its colour at half, without maps: {apart} of 255 apart");
	assert_ne!(local, draw([200, 100, 40], None), "and not at its whole colour");
}

fn forcefield_gray(gray: f32, alphas: &[f32]) -> f32 {
	let covered = 1.0 - alphas.iter().map(|alpha| 1.0 - alpha).product::<f32>();
	gray * covered * (1.9375f32 / (1.9815 * 0.25)).sqrt()
}

#[test]
fn a_forcefield_is_as_opaque_as_its_rim_and_its_contact_squared() {
	let rules = Rules::new("forcefield");
	let reference = |gray: f32| {
		let mut model = ModelBuilder::new("Reference");
		let channel = gray.round().clamp(0.0, 255.0) as u8;
		model.part(&PartSpec { name: "Tile".into(), size: Vec3::new(40.0, 40.0, 1.0), color: [channel; 3], material: 272, ..Default::default() });
		at(&rules.flat(model, [0.0, 0.0, -20.0], [0.0; 3], 50.0), 160, 90)
	};
	// a slab far off, turned from the view: both faces at 1 - 2 n·v, squared, 0.05 at the least
	for (degrees, n_dot_v) in [(0.0f32, 1.0f32), (70.0, 0.34202), (80.0, 0.17365)] {
		let mut model = ModelBuilder::new("Slab");
		model.part(&PartSpec { name: "Slab".into(), cframe: Affine3A::from_rotation_y(degrees.to_radians()), size: Vec3::new(8.0, 8.0, 0.05), color: [128; 3], material: 1584, cast_shadow: false, ..Default::default() });
		let alpha = (1.0 - 2.0 * n_dot_v).max(0.0).powi(2).max(0.05);
		let (shown, expected) = (at(&rules.flat(model, [0.0, 0.0, -200.0], [0.0; 3], 4.0), 160, 90), reference(forcefield_gray(128.0, &[alpha; 2])));
		assert!((shown - expected).abs() <= 2, "a slab turned {degrees} degrees shows {shown}, {expected} expected");
	}
	// slabs facing the eye before a black wall on a step of the kept depth (2622 of 131.07 a stud): 1 - 3 gaps, squared
	let wall = 2622.0 / 131.07;
	for gap in [0.1f32, 0.2, 0.28] {
		let mut model = ModelBuilder::new("Contact");
		model.part(&PartSpec { name: "Wall".into(), cframe: Affine3A::from_translation(Vec3::new(0.0, 0.0, wall + 0.5)), size: Vec3::new(40.0, 40.0, 1.0), color: [0; 3], material: 288, cast_shadow: false, ..Default::default() });
		model.part(&PartSpec { name: "Slab".into(), cframe: Affine3A::from_translation(Vec3::new(0.0, 0.0, wall - gap - 0.025)), size: Vec3::new(8.0, 8.0, 0.05), color: [128; 3], material: 1584, cast_shadow: false, ..Default::default() });
		let alphas = [gap + 0.05, gap].map(|gap| (1.0 - 3.0 * gap).max(0.0).powi(2).max(0.05));
		let (shown, expected) = (at(&rules.flat(model, [0.0; 3], [0.0, 0.0, wall], 50.0), 160, 90), reference(forcefield_gray(128.0, &alphas)));
		assert!((shown - expected).abs() <= 2, "a slab {gap} studs before a wall shows {shown}, {expected} expected");
	}
}

#[test]
fn a_part_s_own_texture_blends_its_levels() {
	let rules = Rules::new("own");
	let texture = rules.file("levels.dds", &white_then_black());
	let quad = rules.file("quad.mesh", &vertex_colour_tests::quad_mesh([255; 4]));
	// 4 studs of 128 texels facing the eye from where a pixel is `texels` of them: between level 0 (white) and level
	// 1 (black) by the base-2 logarithm
	for texels in [1.0f32, 1.19, 1.41, 1.68, 2.0] {
		let distance = 180.0 / (2.0 * 10f32.to_radians().tan() * 32.0 / texels);
		let mut model = ModelBuilder::new("TextureContent");
		let part = model.part(&PartSpec { class: "MeshPart", size: Vec3::new(4.0, 4.0, 0.05), cast_shadow: false, ..Default::default() });
		model.set(part, "MeshContent", Content::from_uri(quad.as_str()));
		model.set(part, "InitialSize", Vector3::new(4.0, 4.0, 0.05));
		model.set(part, "TextureContent", Content::from_uri(texture.as_str()));
		let shown = at(&rules.flat(model, [0.0, 0.0, -distance], [0.0; 3], 20.0), 160, 90);
		let mut model = ModelBuilder::new("Reference");
		let channel = (255.0 * (1.0 - texels.log2())).round().clamp(0.0, 255.0) as u8;
		model.part(&PartSpec { name: "Tile".into(), size: Vec3::new(4.0, 4.0, 0.05), color: [channel; 3], material: 272, cast_shadow: false, ..Default::default() });
		let expected = at(&rules.flat(model, [0.0, 0.0, -distance], [0.0; 3], 20.0), 160, 90);
		assert!((shown - expected).abs() <= 2, "{texels} texels a pixel: {shown}, {expected} expected");
	}
}
