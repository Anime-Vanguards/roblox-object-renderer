//! What a view draws at a graphics quality level beyond the shadows and lights (crate::quality, notes/render.md
//! "Graphics quality levels"): the shading tiers by the focus and the camera, the ambient occlusion from 20 and the
//! anti-aliasing by level, the sun's light on faces turned from it, the light grid's voxel sun round the focus, against a
//! Roblox 0.747 client's frames (fixtures/quality-levels.luau `shading`, `kinds`, `ao`, `backs`, `chunk`, `cluster`,
//! `sunfield`, `sunregion`).

use super::*;
use crate::scene::build::{ModelBuilder, PartSpec};

/// The sun at ClockTime 16.2, GeographicLatitude 38 (the fixture's)
const SUN: Vec3 = Vec3::new(-0.862626, 0.439530, 0.250380);

struct Views {
	renderer: Renderer,
	state: std::path::PathBuf,
}

impl Views {
	fn new() -> Self {
		static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
		let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
		let state = std::env::temp_dir().join(format!("r-object-quality-shading-test-{}-{id}", std::process::id()));
		std::fs::create_dir_all(&state).unwrap();
		let gpu = crate::render::test_gpu();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(&state) });
		Self { renderer: Renderer::new(gpu, assets).expect("a renderer"), state }
	}

	/// A Sky of one colour of the test's own (no Roblox install needed), no sun or moon drawn
	fn sky(&self, color: [u8; 3]) -> crate::scene::environment::Sky {
		let path = self.state.join(format!("sky-{}-{}-{}.png", color[0], color[1], color[2]));
		crate::output::write_png(&path, 8, 8, &[color[0], color[1], color[2], 255].repeat(64), false).unwrap();
		let uri = format!("file:///{}", path.display().to_string().replace('\\', "/"));
		crate::scene::environment::Sky { skybox: std::array::from_fn(|_| uri.clone()), celestial_bodies_shown: false, ..Default::default() }
	}

	/// The mean level (0-255) of a view's pixels
	fn level(&self, scene: &Scene, view: ViewRequest) -> f32 {
		let (images, _) = self.renderer.render(scene, &[view]).unwrap();
		let image = &images[0];
		image.rgba.chunks(4).map(|pixel| pixel[..3].iter().map(|&channel| channel as f32).sum::<f32>() / 3.0).sum::<f32>() / (image.rgba.len() / 4) as f32
	}
}

impl Drop for Views {
	fn drop(&mut self) {
		let _ = std::fs::remove_dir_all(&self.state);
	}
}

fn view(eye: Vec3, target: Vec3, fov: f32, quality: Option<u32>) -> ViewRequest {
	ViewRequest { width: 16, height: 16, camera: CameraSpec::LookAt { eye: eye.to_array(), target: target.to_array(), fov }, background: Background::Color([0.0, 0.0, 0.0]), bloom: false, quality, ..Default::default() }
}

/// The client's lowest shading has no sun glare on a large floor (lit by vertex, its corners far from the
/// glare), the per-pixel shading does: a white SmoothPlastic floor under the sun alone, seen against the sun
/// where it mirrors it (`shading`, `kinds`: floor 69 of 255 at level 4, 191 at 6 and 21). At 6 a part within 36
/// studs of the camera is lit per pixel and one farther by vertex, wherever Camera.Focus is (render::EYE_TIERS: the
/// board's quality group at 5 with Focus held on the view's target; P23b's sessions on 2026-11-27 followed the focus:
/// the floor 13 studs from a focus at the eye per pixel, 38 studs from one below it by vertex).
#[test]
fn the_sun_glares_where_a_level_lights_per_pixel() {
	let views = Views::new();
	let mut model = ModelBuilder::new("Glare");
	model.part(&PartSpec { name: "Floor".into(), cframe: Affine3A::from_translation(Vec3::new(0.0, -0.5, 0.0)), size: Vec3::new(400.0, 1.0, 400.0), color: [255; 3], material: 272, ..Default::default() });
	let mut scene = crate::scene::extract::extract(&model.into_document());
	let environment = &mut scene.environment;
	(environment.ambient, environment.outdoor_ambient, environment.environment_diffuse_scale, environment.environment_specular_scale) = (Vec3::ZERO, Vec3::ZERO, 0.0, 0.0);
	(environment.clock_time, environment.geographic_latitude, environment.brightness) = (16.2, 38.0, 2.0);
	environment.sky = Some(views.sky([0, 0, 0]));
	// against the sun, 26 degrees down: the mirror image of the sun on the floor at the origin
	let ahead = Vec3::new(SUN.x, 0.0, SUN.z).normalize();
	let back = -ahead * 26f32.to_radians().cos() + Vec3::Y * 26f32.to_radians().sin();
	// the floor's glare seen from `studs` along `back`, the same spot in view (2 degrees from 30 studs)
	let glare_from = |studs: f32, quality: Option<u32>, focus: Vec3| views.level(&scene, view(back * studs, focus, 60.0 / studs, quality));
	let glare = |quality: Option<u32>, focus: Vec3| glare_from(30.0, quality, focus);
	let top = glare(None, Vec3::ZERO);
	let lowest = glare(Some(4), Vec3::ZERO);
	assert!(top > lowest + 40.0, "the glare at 21 ({top}) over the lowest shading's floor ({lowest})");
	assert!((glare(Some(21), Vec3::ZERO) - top).abs() < 0.5);
	// 6: per pixel 13 studs over the floor, the focus on the floor or 150 studs along the view (52 studs under it)
	let near = glare(Some(6), Vec3::ZERO);
	let focus_far = glare(Some(6), back * 30.0 - back * 150.0);
	assert!(near > lowest + 30.0, "level 6, 13 studs over the floor: per pixel ({near}, lowest {lowest})");
	assert!((focus_far - near).abs() < 0.5, "level 6: the focus 52 studs under the floor changes nothing ({focus_far} against {near})");
	// from 100 studs (44 over the floor) by vertex, the focus on the floor
	let (far, far_lowest) = (glare_from(100.0, Some(6), Vec3::ZERO), glare_from(100.0, Some(4), Vec3::ZERO));
	assert!((far - far_lowest).abs() < 2.0, "level 6, 44 studs over the floor, the focus on it: by vertex ({far}, lowest {far_lowest})");
	assert!(glare_from(100.0, None, Vec3::ZERO) > far_lowest + 40.0, "level 21 from 100 studs: the glare");
	assert!((glare(Some(1), Vec3::ZERO) - lowest).abs() < 0.5, "1 to 4 alike");
}

/// Below the high-quality shading, which draws no sky specular, the sun's diffuse keeps what that specular would reflect: a
/// client's open Plastic floor under the sun reads the same at levels 5 and 8 to 18 (182, 195, 206 of 255 in the board's
/// quality group, Camera.Focus on the floor), where r-object's had given up the 0.04 a level-21 surface gives the sky specular
/// and read 2 of 255 darker at 1-5. A grey Plastic floor under the sun alone, the sun behind the camera: at 4 (by vertex)
/// and 5 (per pixel) EnvironmentSpecularScale changes nothing; at 21 it darkens the diffuse.
#[test]
fn the_lower_shadings_keep_the_diffuse_the_sky_specular_leaves() {
	let views = Views::new();
	let mut model = ModelBuilder::new("Floor");
	model.part(&PartSpec { name: "Floor".into(), cframe: Affine3A::from_translation(Vec3::new(0.0, -0.5, 0.0)), size: Vec3::new(64.0, 1.0, 64.0), color: [128; 3], material: 256, ..Default::default() });
	let base = crate::scene::extract::extract(&model.into_document());
	let floor = |specular: f32, quality: Option<u32>| {
		let mut scene = base.clone();
		let environment = &mut scene.environment;
		(environment.ambient, environment.outdoor_ambient, environment.environment_diffuse_scale, environment.environment_specular_scale) = (Vec3::ZERO, Vec3::ZERO, 0.0, specular);
		(environment.clock_time, environment.geographic_latitude, environment.brightness) = (16.2, 38.0, 2.0);
		environment.sky = Some(views.sky([0, 0, 0]));
		// from the sun's side, 50 degrees down: no glare
		let ahead = Vec3::new(SUN.x, 0.0, SUN.z).normalize();
		let eye = (ahead * 50f32.to_radians().cos() + Vec3::Y * 50f32.to_radians().sin()) * 12.0;
		views.level(&scene, view(eye, Vec3::ZERO, 10.0, quality))
	};
	let (plain, specular) = (floor(0.0, None), floor(1.0, None));
	assert!(plain > specular + 1.0, "at 21 the diffuse gives up the sky specular's share ({plain} against {specular})");
	for level in [4, 5] {
		let (plain, specular) = (floor(0.0, Some(level)), floor(1.0, Some(level)));
		assert!((plain - specular).abs() < 0.3, "level {level}: the full diffuse whatever EnvironmentSpecularScale ({plain} against {specular})");
		assert!(plain > 20.0 && plain < 240.0, "level {level}: the floor lit, not clipped ({plain})");
	}
}

/// The high-quality shading within its radius of the camera: a Metal plate shows the sky's reflection there and its
/// colour map lit as any surface past it (`hqline`: Metal 108 of 255 near the camera at 21, a flat 128 past level 7's
/// 55 studs). At 7 the plate seen from 20 studs is drawn as at 21, from 150 studs not; the focus on the plate, so it
/// is lit per pixel at both.
#[test]
fn metals_reflect_the_sky_within_the_high_quality_radius() {
	let views = Views::new();
	let mut model = ModelBuilder::new("Metal");
	model.part(&PartSpec { name: "Plate".into(), cframe: Affine3A::from_translation(Vec3::new(0.0, 0.2, 0.0)), size: Vec3::new(12.0, 0.4, 12.0), color: [163, 162, 165], material: 1088, ..Default::default() });
	let mut scene = crate::scene::extract::extract(&model.into_document());
	let environment = &mut scene.environment;
	(environment.ambient, environment.outdoor_ambient, environment.environment_diffuse_scale, environment.environment_specular_scale, environment.brightness) = (Vec3::ZERO, Vec3::ZERO, 1.0, 1.0, 0.0);
	environment.sky = Some(views.sky([90, 140, 230]));
	let plate = |height: f32, quality: Option<u32>| {
		let fov = 2.0 * (4.0f32 / height).atan().to_degrees();
		views.level(&scene, view(Vec3::new(0.0, height, 0.05), Vec3::ZERO, fov, quality))
	};
	let (near, far) = (plate(20.0, None), plate(150.0, None));
	assert!((plate(20.0, Some(7)) - near).abs() < 1.0, "level 7 from 20 studs: the high-quality shading ({}, 21 {near})", plate(20.0, Some(7)));
	let low = plate(150.0, Some(7));
	assert!((low - far).abs() > 6.0, "level 7 from 150 studs: the low-quality shading ({low}, 21 {far})");
	assert!((plate(150.0, Some(18)) - far).abs() < 1.0, "from 18 the high-quality shading everywhere");
}

/// Ambient occlusion from level 20 (`ao`: the floor 0.25 studs from a box under Ambient alone 134 of 255 at
/// 1-19, 104 at 20 and 21), the station's box, floor and camera.
#[test]
fn ambient_occlusion_starts_at_level_20() {
	let views = Views::new();
	let mut model = ModelBuilder::new("Occlusion");
	model.part(&PartSpec { name: "Floor".into(), cframe: Affine3A::from_translation(Vec3::new(0.0, -0.5, 0.0)), size: Vec3::new(100.0, 1.0, 100.0), color: [220; 3], material: 272, ..Default::default() });
	model.part(&PartSpec { name: "Box".into(), cframe: Affine3A::from_translation(Vec3::new(-12.0, 4.0, 0.0)), size: Vec3::splat(8.0), color: [220; 3], material: 272, ..Default::default() });
	let mut scene = crate::scene::extract::extract(&model.into_document());
	let environment = &mut scene.environment;
	(environment.ambient, environment.outdoor_ambient, environment.environment_diffuse_scale, environment.environment_specular_scale, environment.brightness) = (Vec3::splat(150.0 / 255.0), Vec3::ZERO, 0.0, 0.0, 0.0);
	environment.sky = Some(views.sky([0, 0, 0]));
	let corner = |quality: Option<u32>| {
		let request = ViewRequest { width: 320, height: 180, camera: CameraSpec::LookAt { eye: [0.0, 20.0, 30.0], target: [0.0, 2.0, 0.0], fov: 50.0 }, background: Background::Color([0.0, 0.0, 0.0]), bloom: false, quality, ..Default::default() };
		let (images, _) = views.renderer.render(&scene, std::slice::from_ref(&request)).unwrap();
		// the floor 0.25 studs off the box's +Z face, 3 x 3 pixels
		let camera = request.camera.place(None, request.width, request.height);
		let clip = camera.view_projection(request.width as f32 / request.height as f32) * Vec3::new(-12.0, 0.0, 4.25).extend(1.0);
		let (x, y) = ((((clip.x / clip.w) * 0.5 + 0.5) * request.width as f32) as i32, ((0.5 - (clip.y / clip.w) * 0.5) * request.height as f32) as i32);
		let mut sum = 0.0;
		for (dx, dy) in (-1..=1).flat_map(|dx| (-1..=1).map(move |dy| (dx, dy))) {
			let index = ((y + dy) as u32 * request.width + (x + dx) as u32) as usize * 4;
			sum += images[0].rgba[index..index + 3].iter().map(|&channel| channel as f32).sum::<f32>() / 27.0;
		}
		sum
	};
	let (open, occluded) = (corner(Some(19)), corner(Some(20)));
	// (the occlusion is sized in pixels: at this small view it darkens 0.25 studs off by ~11 of 255)
	assert!(occluded < open - 6.0, "the floor by the box darkens at 20 ({occluded}) and not at 19 ({open})");
	assert!((corner(None) - occluded).abs() < 0.5);
}

/// Faces turned away from the sun take 0.41 · |n·l| of its light where a part's cluster lies past the level's radius of
/// the camera (crate::quality::Quality::back_light_radius, render::EYE_TIERS; `backs`, `chunk`, `cluster` measured it
/// from the focus before 2026-12-01): a white plate whose face looks straight away from the sun, 50 studs from the
/// camera, without GlobalShadows (no light grid). Lit at level 4 (every part), not at 21 (599.5 studs); at 7 (19.5
/// studs) lit alone in its 128 x 64 x 128-stud cell, not with a block 13 studs from the camera in the cell, lit again
/// with that block across the cell's edge. Half as lit at EnvironmentDiffuseScale 0.5, not at all at 1 (the sky black:
/// its own light nothing).
#[test]
fn faces_turned_from_the_sun_take_its_back_light_past_the_level_radius() {
	let views = Views::new();
	let plate = Vec3::new(64.0, 32.0, 64.0);
	let away = -SUN;
	let focus = plate + away * 40.0;
	let eye = plate + away * 50.0;
	let draw_lit = |other: Option<Vec3>, quality: Option<u32>, diffuse: f32, soft_false: bool| {
		let mut model = ModelBuilder::new("Backs");
		// the plate's top faces away from the sun
		let up = away;
		let side = up.cross(Vec3::Z).normalize();
		let rotation = glam::Mat3::from_cols(side, up, side.cross(up));
		model.part(&PartSpec { name: "Plate".into(), cframe: Affine3A::from_mat3_translation(rotation, plate), size: Vec3::new(8.0, 0.2, 8.0), color: [230; 3], material: 272, ..Default::default() });
		if let Some(at) = other {
			model.part(&PartSpec { name: "Other".into(), cframe: Affine3A::from_translation(at), size: Vec3::ONE, color: [230; 3], material: 272, ..Default::default() });
		}
		let mut scene = crate::scene::extract::extract(&model.into_document());
		let environment = &mut scene.environment;
		(environment.ambient, environment.outdoor_ambient, environment.environment_diffuse_scale, environment.environment_specular_scale) = (Vec3::ZERO, Vec3::ZERO, diffuse, 0.0);
		(environment.clock_time, environment.geographic_latitude, environment.brightness, environment.global_shadows) = (16.2, 38.0, 2.0, false);
		environment.sky = Some(views.sky([0, 0, 0]));
		if soft_false {
			(environment.lighting_style, environment.prioritize_lighting_quality) = (crate::scene::environment::LIGHTING_STYLE_SOFT, false);
		}
		views.level(&scene, view(eye, focus, 2.0 * (3.0f32 / 50.0).atan().to_degrees(), quality))
	};
	let draw_at = |other: Option<Vec3>, quality: Option<u32>, diffuse: f32| draw_lit(other, quality, diffuse, false);
	let draw = |other: Option<Vec3>, quality: Option<u32>| draw_at(other, quality, 0.0);
	let lit = draw(None, Some(4));
	assert!(lit > 60.0, "level 4: the face turned from the sun takes its back light ({lit})");
	assert!(draw(None, None) < 1.0 && draw(None, Some(21)) < 1.0, "level 21: none within 599.5 studs of the focus");
	assert!((draw(None, Some(7)) - lit).abs() < 1.0, "level 7: alone in its cell, 40 studs out ({} against {lit})", draw(None, Some(7)));
	// a block 13 studs from the camera, off the view, in the plate's cell; then across the cell's edge at X = 128
	let near = focus + Vec3::new(0.0, 0.0, 8.0);
	assert!(near.x < 128.0 && near.y < 64.0 && near.z < 128.0 && near.min_element() >= 0.0);
	assert!(draw(Some(near), Some(7)) < 1.0, "level 7: its cluster reaches within 19.5 studs of the camera");
	assert!((draw(Some(near), Some(4)) - lit).abs() < 1.0, "level 4: every cluster");
	assert!((draw(Some(Vec3::new(130.0, near.y, near.z)), Some(7)) - lit).abs() < 1.0, "level 7: a block in the next cell leaves it out");
	let half = draw_at(None, Some(4), 0.5);
	assert!(half > 10.0 && half < lit - 15.0, "EnvironmentDiffuseScale 0.5: about half the light ({half} against {lit})");
	assert!(draw_at(None, Some(4), 1.0) < 1.0, "EnvironmentDiffuseScale 1: none");
	// under Soft with PrioritizeLightingQuality false every part at 21, without a level too (a client's `chunk` and `kinds`)
	for quality in [None, Some(21), Some(14)] {
		let soft = draw_lit(Some(near), quality, 0.0, true);
		assert!((soft - lit).abs() < 1.0, "Soft with PrioritizeLightingQuality false, level {quality:?}: lit within the radius ({soft} against {lit})");
	}
}

/// The tiers follow the camera, not Camera.Focus (render::EYE_TIERS): at level 7 the face turned from the sun stays dark
/// with a block 13 studs from the camera in its cell, the view's focus (its target) 10, 50 or 350 studs out along the
/// view; measured from the focus (`R_OBJECT_NO_EYE_TIERS`) the cell is 300 studs from the last and the face would be lit.
#[test]
fn the_shading_tiers_follow_the_camera_not_the_focus() {
	assert_ne!(shading_terms() & EYE_TIERS, 0, "on by default");
	let views = Views::new();
	let plate = Vec3::new(64.0, 32.0, 64.0);
	let away = -SUN;
	let eye = plate + away * 50.0;
	let block = plate + away * 40.0 + Vec3::new(0.0, 0.0, 8.0);
	let draw = |focus: Vec3, with_block: bool| {
		let mut model = ModelBuilder::new("Backs");
		let up = away;
		let side = up.cross(Vec3::Z).normalize();
		let rotation = glam::Mat3::from_cols(side, up, side.cross(up));
		model.part(&PartSpec { name: "Plate".into(), cframe: Affine3A::from_mat3_translation(rotation, plate), size: Vec3::new(8.0, 0.2, 8.0), color: [230; 3], material: 272, ..Default::default() });
		if with_block {
			model.part(&PartSpec { name: "Other".into(), cframe: Affine3A::from_translation(block), size: Vec3::ONE, color: [230; 3], material: 272, ..Default::default() });
		}
		let mut scene = crate::scene::extract::extract(&model.into_document());
		let environment = &mut scene.environment;
		(environment.ambient, environment.outdoor_ambient, environment.environment_diffuse_scale, environment.environment_specular_scale) = (Vec3::ZERO, Vec3::ZERO, 0.0, 0.0);
		(environment.clock_time, environment.geographic_latitude, environment.brightness, environment.global_shadows) = (16.2, 38.0, 2.0, false);
		environment.sky = Some(views.sky([0, 0, 0]));
		views.level(&scene, view(eye, focus, 2.0 * (3.0f32 / 50.0).atan().to_degrees(), Some(7)))
	};
	let lit = draw(plate, false);
	assert!(lit > 60.0, "alone in its cell, 50 studs from the camera: lit ({lit})");
	for focus in [plate + away * 40.0, plate, plate - away * 300.0] {
		let dark = draw(focus, true);
		assert!(dark < 1.0, "the block 13 studs from the camera, the focus {} studs out: dark ({dark})", (focus - eye).length());
	}
}

/// The light grid's voxel sun where a level draws no shadow maps (level 4, the sun 26 degrees up), as a Roblox client
/// draws it (fixtures/quality-levels.luau `sunfield`, `sunregion`): read 6 studs along the normal, so a 4-stud block on a
/// floor leaves the floor beside it in the sun where a 16-stud block shades it; and only within the 128 x 64 x 128-stud
/// chunks round Camera.Focus (from two below the focus's chunk to one above): the same views with their focus 1,000
/// studs further along them draw the floor unshadowed.
#[test]
fn the_voxel_sun_reads_six_studs_out_within_the_focus_chunks() {
	let views = Views::new();
	let mut model = ModelBuilder::new("VoxelSun");
	model.part(&PartSpec { name: "Floor".into(), cframe: Affine3A::from_translation(Vec3::new(0.0, -0.5, 0.0)), size: Vec3::new(240.0, 1.0, 240.0), color: [200; 3], material: 272, ..Default::default() });
	model.part(&PartSpec { name: "Tall".into(), cframe: Affine3A::from_translation(Vec3::new(8.0, 8.0, 8.0)), size: Vec3::splat(16.0), color: [200; 3], material: 272, ..Default::default() });
	model.part(&PartSpec { name: "Low".into(), cframe: Affine3A::from_translation(Vec3::new(-38.0, 2.0, -38.0)), size: Vec3::splat(4.0), color: [200; 3], material: 272, ..Default::default() });
	let mut scene = crate::scene::extract::extract(&model.into_document());
	let environment = &mut scene.environment;
	(environment.ambient, environment.outdoor_ambient, environment.environment_diffuse_scale, environment.environment_specular_scale) = (Vec3::ZERO, Vec3::ZERO, 0.0, 0.0);
	(environment.clock_time, environment.geographic_latitude, environment.brightness) = (16.2, 38.0, 2.0);
	environment.sky = Some(views.sky([0, 0, 0]));
	// the floor seen from 40 studs straight up, a stud across, the focus on it or 1,000 studs on along the view
	let floor = |point: Vec3, far: bool| {
		let eye = point + Vec3::new(0.0, 40.0, 0.05);
		let target = if far { point + (point - eye).normalize() * 1000.0 } else { point };
		views.level(&scene, view(eye, target, 2.0 * (0.5f32 / 40.0).atan().to_degrees(), Some(4)))
	};
	// along the sun's bearing past each block's far side
	let bearing = Vec3::new(-SUN.x, 0.0, -SUN.z).normalize();
	let past = |middle: Vec3, half: f32, distance: f32| middle + bearing * (half * (bearing.x.abs() + bearing.z.abs()) + distance);
	let tall = past(Vec3::new(8.0, 0.0, 8.0), 8.0, 4.0);
	let (shaded, open) = (floor(tall, false), floor(tall, true));
	assert!(shaded < open * 0.6, "4 studs past the 16-stud block: {shaded} with the focus there, {open} 1,000 studs on");
	let low = past(Vec3::new(-38.0, 0.0, -38.0), 2.0, 2.0);
	let (beside, open) = (floor(low, false), floor(low, true));
	assert!((beside - open).abs() < 1.5, "2 studs past the 4-stud block: {beside} against {open} unshadowed");
}

/// A Roblox client keeps the sky's grid only in the square 512 studs either side of the multiple of 128 nearest the camera
/// along X and Z (fixtures/light-grid.luau "region"): a plate's underside under OutdoorAmbient alone reads closed from a
/// camera under it, and open from one 800 studs off along X looking at the same spot.
#[test]
fn the_sky_grid_holds_only_round_the_camera() {
	let views = Views::new();
	let mut model = ModelBuilder::new("Region");
	model.part(&PartSpec { name: "Plate".into(), cframe: Affine3A::from_translation(Vec3::new(0.0, -0.5, 0.0)), size: Vec3::new(2000.0, 1.0, 600.0), color: [200; 3], material: 272, ..Default::default() });
	let mut scene = crate::scene::extract::extract(&model.into_document());
	let environment = &mut scene.environment;
	(environment.ambient, environment.outdoor_ambient, environment.environment_diffuse_scale, environment.environment_specular_scale) = (Vec3::ZERO, Vec3::ONE, 0.0, 0.0);
	(environment.brightness, environment.global_shadows) = (0.0, true);
	environment.sky = Some(views.sky([0, 0, 0]));
	let under = |eye: Vec3, spot: Vec3| views.level(&scene, view(eye, spot, 2.0, None));
	let near = under(Vec3::new(20.0, -30.0, 0.05), Vec3::new(20.0, -1.0, 0.0));
	assert!(near < 5.0, "the underside from a camera under it: {near} (closed)");
	// from 800 studs along X the camera's square runs from 256 to 1,280: the spot past it reads open, one within it closed
	let far = under(Vec3::new(800.0, -30.0, 0.05), Vec3::new(20.0, -1.0, 0.0));
	assert!(far > 100.0, "the same spot from a camera 800 studs off along X: {far} (open)");
	let within = under(Vec3::new(800.0, -30.0, 0.05), Vec3::new(700.0, -1.0, 0.0));
	assert!(within < 5.0, "a spot 700 studs along from that camera: {within} (closed)");
}

/// Where the grid lets through part of the sky a Roblox client adds OutdoorAmbient over Ambient by that part,
/// A + v max(O - A, 0) (fixtures/light-grid.luau "edge", across a roof's edge under Ambient 100 or 60 and OutdoorAmbient
/// 178): a floor under a row of sheets (v 0.76) lit by both reads brighter than by either alone, and an open floor as the
/// brighter of the two.
#[test]
fn ambient_and_outdoor_ambient_mix_by_the_grid() {
	let views = Views::new();
	let mut model = ModelBuilder::new("Mix");
	model.part(&PartSpec { name: "Floor".into(), cframe: Affine3A::from_translation(Vec3::new(0.0, -0.5, 0.0)), size: Vec3::new(200.0, 1.0, 48.0), color: [200; 3], material: 272, ..Default::default() });
	for i in -3..3 {
		model.part(&PartSpec { name: format!("Sheet{i}"), cframe: Affine3A::from_translation(Vec3::new(4.0 * i as f32 + 2.0, 10.0, 0.0)), size: Vec3::new(0.5, 4.0, 24.0), color: [200; 3], material: 272, ..Default::default() });
	}
	let mut scene = crate::scene::extract::extract(&model.into_document());
	let environment = &mut scene.environment;
	(environment.environment_diffuse_scale, environment.environment_specular_scale, environment.brightness, environment.global_shadows) = (0.0, 0.0, 0.0, true);
	environment.sky = Some(views.sky([0, 0, 0]));
	let floor = |scene: &Scene, x: f32| views.level(scene, view(Vec3::new(x, 7.0, 0.05), Vec3::new(x, 0.0, 0.0), 20.0, None));
	let lit = |ambient: f32, outdoor: f32, x: f32| {
		let mut scene = scene.clone();
		(scene.environment.ambient, scene.environment.outdoor_ambient) = (Vec3::splat(ambient), Vec3::splat(outdoor));
		floor(&scene, x)
	};
	let (a, o, both) = (lit(0.4, 0.0, 0.0), lit(0.0, 0.7, 0.0), lit(0.4, 0.7, 0.0));
	assert!(both > a.max(o) + 4.0, "under the sheets: Ambient {a}, OutdoorAmbient {o}, both {both}");
	let (a, o, both) = (lit(0.4, 0.0, 60.0), lit(0.0, 0.7, 60.0), lit(0.4, 0.7, 60.0));
	assert!((both - a.max(o)).abs() < 0.5, "open: Ambient {a}, OutdoorAmbient {o}, both {both}");
}

/// Anti-aliasing by level: none at 1-16, 2 samples at 17 (4 on a device without 2), 4 from 18, as `msaa` asks no more.
#[test]
fn a_level_draws_its_samples() {
	let at = |quality: Option<u32>, msaa: u32, two: bool| view_samples(&ViewRequest { quality, msaa, ..Default::default() }, two);
	assert_eq!([None, Some(21), Some(18), Some(17), Some(16), Some(1)].map(|quality| at(quality, 4, true)), [4, 4, 4, 2, 1, 1]);
	assert_eq!(at(Some(17), 4, false), 4);
	assert_eq!((at(Some(21), 1, true), at(Some(17), 1, true)), (1, 1));
	// a view that asks for 2 itself (a ViewportFrame's picture at level 17)
	assert_eq!((at(None, 2, true), at(None, 2, false), at(Some(16), 2, true)), (2, 4, 1));
}

/// A view without a level draws level 21 under its scene's LightingStyle and PrioritizeLightingQuality, as a Roblox client
/// at 21 does, which is what `--quality 21` draws: with PrioritizeLightingQuality true as before (Realistic's switches are
/// [`Quality::top`]'s); under Realistic with it false local lights per pixel only to 284 studs; under Soft with it false no
/// sun shadow maps.
#[test]
fn a_view_without_a_level_draws_21_under_its_scenes_lighting() {
	use crate::quality::Quality;
	for (soft, prioritize) in [(false, true), (true, true), (false, false), (true, false)] {
		let environment = crate::scene::Environment { lighting_style: if soft { crate::scene::environment::LIGHTING_STYLE_SOFT } else { 0 }, prioritize_lighting_quality: prioritize, ..Default::default() };
		let without = view_quality(&ViewRequest::default(), &environment);
		assert_eq!(without, view_quality(&ViewRequest { quality: Some(21), ..Default::default() }, &environment), "soft {soft}, prioritize {prioritize}");
		assert_eq!(without, Quality::new(21, soft, prioritize));
	}
	let realistic = |prioritize: bool| crate::scene::Environment { prioritize_lighting_quality: prioritize, ..Default::default() };
	assert_eq!(view_quality(&ViewRequest::default(), &realistic(true)), Quality::top());
	assert_eq!(view_quality(&ViewRequest::default(), &realistic(false)).light_reach, 284.0);
}

/// The same in the picture: the floor 2 studs past a 4-stud block on the side away from the sun (26 degrees up) lies in
/// the block's sharp shadow where the sun's shadow maps are drawn; under Soft with PrioritizeLightingQuality false a view
/// without a level draws none, and the voxel sun leaves that floor as lit as open floor
/// (`the_voxel_sun_reads_six_studs_out_within_the_focus_chunks`). Under Realistic with it false a shadowed PointLight
/// 400 studs from the camera lights the floor from its voxels, where with it true its shadow map darkens the floor under a
/// plate (`a_quality_level_lights_per_pixel_only_to_its_reach`).
#[test]
fn a_view_without_a_level_follows_prioritize_lighting_quality() {
	let views = Views::new();
	let mut model = ModelBuilder::new("DefaultLevel");
	model.part(&PartSpec { name: "Floor".into(), cframe: Affine3A::from_translation(Vec3::new(0.0, -0.5, 0.0)), size: Vec3::new(240.0, 1.0, 240.0), color: [200; 3], material: 272, ..Default::default() });
	model.part(&PartSpec { name: "Low".into(), cframe: Affine3A::from_translation(Vec3::new(-38.0, 2.0, -38.0)), size: Vec3::splat(4.0), color: [200; 3], material: 272, ..Default::default() });
	let mut scene = crate::scene::extract::extract(&model.into_document());
	let environment = &mut scene.environment;
	(environment.ambient, environment.outdoor_ambient, environment.environment_diffuse_scale, environment.environment_specular_scale) = (Vec3::ZERO, Vec3::ZERO, 0.0, 0.0);
	(environment.clock_time, environment.geographic_latitude, environment.brightness) = (16.2, 38.0, 2.0);
	environment.sky = Some(views.sky([0, 0, 0]));
	let bearing = Vec3::new(-SUN.x, 0.0, -SUN.z).normalize();
	let behind = Vec3::new(-38.0, 0.0, -38.0) + bearing * (2.0 * (bearing.x.abs() + bearing.z.abs()) + 2.0);
	let open = Vec3::new(40.0, 0.0, 40.0);
	let floor = |scene: &Scene, point: Vec3, quality: Option<u32>| views.level(scene, view(point + Vec3::new(0.0, 40.0, 0.05), point, 2.0 * (0.5f32 / 40.0).atan().to_degrees(), quality));
	let lit = floor(&scene, open, None);
	assert!(lit > 60.0, "open floor in the sun ({lit})");
	let shaded = floor(&scene, behind, None);
	assert!(shaded < 0.3 * lit, "Realistic with PrioritizeLightingQuality true: the block's shadow ({shaded} against {lit})");
	scene.environment.lighting_style = crate::scene::environment::LIGHTING_STYLE_SOFT;
	assert!((floor(&scene, behind, None) - shaded).abs() < 1.0, "Soft with it true: the shadow maps as under Realistic");
	scene.environment.prioritize_lighting_quality = false;
	let soft = floor(&scene, behind, None);
	assert!((soft - lit).abs() < 1.5, "Soft with it false: no shadow maps, the voxel sun alone ({soft} against {lit})");
	assert!((soft - floor(&scene, behind, Some(21))).abs() < 0.01, "as at --quality 21");

	let mut model = ModelBuilder::new("DefaultLights");
	model.part(&PartSpec { name: "Floor".into(), cframe: Affine3A::from_translation(Vec3::new(0.0, -0.5, 0.0)), size: Vec3::new(60.0, 1.0, 60.0), color: [255; 3], material: 272, ..Default::default() });
	model.part(&PartSpec { name: "Plate".into(), cframe: Affine3A::from_translation(Vec3::new(5.0, 4.0, 0.0)), size: Vec3::new(6.0, 0.4, 6.0), color: [255; 3], material: 272, ..Default::default() });
	let carrier = model.part(&PartSpec { name: "Lamp".into(), cframe: Affine3A::from_translation(Vec3::new(0.0, 8.0, 0.0)), size: Vec3::splat(0.2), transparency: 1.0, cast_shadow: false, ..Default::default() });
	model.child(carrier, rbx_dom_weak::InstanceBuilder::new("PointLight").with_property("Shadows", true).with_property("Range", 16.0f32).with_property("Brightness", 2.0f32));
	let mut scene = crate::scene::extract::extract(&model.into_document());
	let environment = &mut scene.environment;
	(environment.ambient, environment.outdoor_ambient, environment.environment_diffuse_scale, environment.environment_specular_scale, environment.brightness) = (Vec3::ZERO, Vec3::ZERO, 0.0, 0.0, 0.0);
	environment.sky = Some(views.sky([0, 0, 0]));
	// the floor 400 studs straight under the camera: in the plate's shadow, the other side
	let under = |scene: &Scene, x: f32| views.level(scene, view(Vec3::new(x, 400.0, -0.05), Vec3::new(x, 0.0, 0.0), 0.4, None));
	let (shade, open) = (under(&scene, 10.0), under(&scene, -10.0));
	assert!(open > 40.0 && shade < 0.15 * open, "PrioritizeLightingQuality true: per pixel, the plate's shadow ({shade} against {open})");
	scene.environment.prioritize_lighting_quality = false;
	let (shade, open) = (under(&scene, 10.0), under(&scene, -10.0));
	assert!(open > 40.0 && shade > 0.9 * open, "false: from the voxels past 284 studs, the shadow lit like the other side ({shade} and {open})");
}

/// The glow by level, as a Roblox client's frames show it (fixtures/quality-levels.luau `glow`, levels 3, 5, 6, 8, 11 and
/// 12): none at 1-5, whatever the BloomEffects; at 6-11 the chain from an eighth of the picture, its light held to 1 and
/// under the BloomEffects' Threshold and Intensity; from 12 the whole chain. A Neon square of grey 0.6 in the dark (light
/// 1.72, under the built-in threshold of 2) glows only under a BloomEffect of Threshold 0.8; a white one (light 4, the cap)
/// glows as much at level 8 with a BloomEffect of Intensity 3 as without (held to 1), less with Intensity 0.3.
#[test]
fn the_glow_below_level_12_starts_at_an_eighth() {
	let views = Views::new();
	let square = |grey: u8| {
		let mut model = ModelBuilder::new("Glow");
		model.part(&PartSpec { name: "Square".into(), cframe: Affine3A::from_translation(Vec3::new(0.0, 0.1, 0.0)), size: Vec3::new(3.0, 0.2, 3.0), color: [grey; 3], material: 288, ..Default::default() });
		let mut scene = crate::scene::extract::extract(&model.into_document());
		let environment = &mut scene.environment;
		(environment.ambient, environment.outdoor_ambient, environment.environment_diffuse_scale, environment.environment_specular_scale, environment.brightness) = (Vec3::ZERO, Vec3::ZERO, 0.0, 0.0, 0.0);
		environment.sky = Some(views.sky([0, 0, 0]));
		scene
	};
	// the level 8 pixels outside the square's edge (it spans 36 of the view's 128 pixels)
	let halo = |scene: &Scene, quality: Option<u32>, bloom: bool| {
		let request = ViewRequest { width: 128, height: 128, camera: CameraSpec::LookAt { eye: [0.0, 20.0, 0.01], target: [0.0; 3], fov: 30.0 }, background: Background::Color([0.0; 3]), bloom, quality, ..Default::default() };
		let (images, _) = views.renderer.render(scene, &[request]).unwrap();
		let index = (64 * 128 + 64 + 18 + 8) * 4;
		images[0].rgba[index] as f32
	};
	let with = |mut scene: Scene, intensity: f32, threshold: f32| {
		scene.environment.effects = vec![crate::scene::environment::PostEffect::Bloom { intensity, size: 24.0, threshold }];
		scene
	};
	let (white, grey) = (square(255), square(153));
	let dark = halo(&white, Some(8), false);
	for level in [1, 5] {
		assert_eq!(halo(&white, Some(level), true), dark, "level {level}: no glow");
		assert_eq!(halo(&with(white.clone(), 3.0, 0.0), Some(level), true), dark, "level {level}: no glow with a BloomEffect");
	}
	let plain = halo(&white, Some(8), true);
	assert!(plain > dark + 20.0, "level 8 glows round the white square: {plain} against {dark}");
	let (stronger, weaker) = (halo(&with(white.clone(), 3.0, 2.0), Some(8), true), halo(&with(white.clone(), 0.3, 2.0), Some(8), true));
	assert!(weaker < plain - 10.0, "Intensity 0.3 holds it lower: {weaker} against {plain}");
	assert!(stronger - plain < (plain - weaker) * 0.5, "held to 1: Intensity 3 ({stronger}) adds little to 1's ({plain})");
	let under = halo(&grey, Some(8), true);
	assert!(under <= dark + 1.0, "the grey square is under the built-in threshold: {under} against {dark}");
	let lit = halo(&with(grey.clone(), 1.0, 0.8), Some(8), true);
	assert!(lit > dark + 10.0, "a BloomEffect of Threshold 0.8 lights the grey square's halo: {lit}");
}

/// Anti-aliasing at level 17 takes 2 samples a pixel, as a Roblox client's frames do (`edges`: a white plate turned 7
/// degrees, its edge's pixels only none, half or all of it), 4 from 18, none at 16; on a device without 2 samples 17 draws 4.
#[test]
fn level_17_draws_two_samples() {
	let views = Views::new();
	let mut model = ModelBuilder::new("Edges");
	model.part(&PartSpec { name: "Plate".into(), cframe: Affine3A::from_rotation_y(7f32.to_radians()), size: Vec3::new(10.0, 1.0, 10.0), color: [255; 3], material: 272, ..Default::default() });
	let mut scene = crate::scene::extract::extract(&model.into_document());
	let environment = &mut scene.environment;
	(environment.ambient, environment.outdoor_ambient, environment.environment_diffuse_scale, environment.environment_specular_scale, environment.brightness) = (Vec3::ONE, Vec3::ZERO, 0.0, 0.0, 0.0);
	environment.sky = Some(views.sky([0, 0, 0]));
	let shades = |quality: u32| {
		let request = ViewRequest { width: 96, height: 96, camera: CameraSpec::LookAt { eye: [0.0, 40.0, 0.01], target: [0.0; 3], fov: 20.0 }, background: Background::Color([0.0; 3]), bloom: false, quality: Some(quality), ..Default::default() };
		let (images, _) = views.renderer.render(&scene, &[request]).unwrap();
		// the plate's own level aside: what its edges' pixels take between it and the black
		let plate = images[0].rgba.chunks(4).map(|pixel| pixel[0]).max().unwrap_or(0);
		let mut levels: Vec<u8> = images[0].rgba.chunks(4).map(|pixel| pixel[0]).filter(|&level| level > 2 && level + 3 < plate).collect();
		levels.sort_unstable();
		levels.dedup_by(|a, b| a.abs_diff(*b) <= 2);
		levels.len()
	};
	assert_eq!(shades(16), 0, "no anti-aliasing at 16");
	assert!(shades(18) >= 3, "4 samples at 18");
	if views.renderer.two_samples {
		assert_eq!(shades(17), 1, "2 samples at 17: one shade between");
	} else {
		assert_eq!(shades(17), shades(18));
	}
}

/// A client culls round Camera.Focus as well as round the camera, by the same distance (E16): at level 1 (500 studs) a cube
/// 200 studs ahead is left out when the view looks at a focus 700 studs past it (its box 680 from the focus), and drawn with
/// the focus 400 studs past it, at 13 (2,200), at 21, and from a CFrame camera, whose focus is the camera itself.
#[test]
fn a_level_culls_round_the_focus_too() {
	let views = Views::new();
	let mut model = ModelBuilder::new("Far");
	model.part(&PartSpec { name: "Cube".into(), cframe: Affine3A::from_translation(Vec3::new(0.0, 0.0, -210.0)), size: Vec3::splat(20.0), color: [255; 3], material: 288, ..Default::default() });
	let mut scene = crate::scene::extract::extract(&model.into_document());
	scene.environment.sky = Some(views.sky([0, 0, 0]));
	let looking = |target: f32, quality: Option<u32>| views.level(&scene, view(Vec3::ZERO, Vec3::new(0.0, 0.0, -target), 10.0, quality));
	let drawn = looking(900.0, None);
	assert!(drawn > 60.0, "the cube fills the view at 21 ({drawn})");
	assert!(looking(900.0, Some(1)) < 5.0, "level 1, the focus 680 studs from the cube: left out");
	// (a level shades the Neon its own way: drawn is most of the view lit)
	for (target, quality) in [(600.0, 1), (900.0, 13), (900.0, 21)] {
		let level = looking(target, Some(quality));
		assert!(level > 60.0, "level {quality}, the focus {target} studs out: drawn ({level})");
	}
	let from_camera = ViewRequest { camera: CameraSpec::CFrame { components: [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0], fov: 10.0, near: None }, ..view(Vec3::ZERO, Vec3::NEG_Z, 10.0, Some(1)) };
	let level = views.level(&scene, from_camera);
	assert!(level > 60.0, "a CFrame camera at level 1: drawn ({level})");
}

/// A part's cluster: the box round every part whose middle shares its 128 x 64 x 128-stud cell (`cluster`: a ball's far
/// side follows a part 68 studs off in its cell, of any material, and a bar whose middle is in the cell while it reaches
/// past it; not a part across X = 128 or Y = 64).
#[test]
fn parts_share_the_box_of_their_cell() {
	let instance = |middle: Vec3, size: Vec3| {
		let mut data = InstanceData::zeroed();
		data.part_inverse = Mat4::from(Affine3A::from_scale_rotation_translation(size, glam::Quat::IDENTITY, middle)).inverse().to_cols_array_2d();
		data
	};
	let mut instances = vec![
		instance(Vec3::new(32.0, 32.0, 32.0), Vec3::splat(4.0)),
		instance(Vec3::new(100.0, 32.0, 100.0), Vec3::splat(4.0)),
		// its middle in the cell, reaching past X = 128
		instance(Vec3::new(120.0, 32.0, 32.0), Vec3::new(40.0, 4.0, 4.0)),
		// across X = 128, over Y = 64
		instance(Vec3::new(140.0, 32.0, 32.0), Vec3::splat(4.0)),
		instance(Vec3::new(32.0, 70.0, 32.0), Vec3::splat(4.0)),
	];
	cluster_boxes(&mut instances);
	let cluster = |index: usize| (Vec3::from_slice(&instances[index].cluster_low[..3]), Vec3::from_slice(&instances[index].cluster_high[..3]));
	let shared = (Vec3::new(30.0, 30.0, 30.0), Vec3::new(140.0, 34.0, 102.0));
	for index in 0..3 {
		let (low, high) = cluster(index);
		assert!(low.abs_diff_eq(shared.0, 1e-3) && high.abs_diff_eq(shared.1, 1e-3), "part {index}: {low} {high}");
	}
	assert!(cluster(3).0.abs_diff_eq(Vec3::new(138.0, 30.0, 30.0), 1e-3));
	assert!(cluster(4).1.abs_diff_eq(Vec3::new(34.0, 72.0, 34.0), 1e-3));
}
