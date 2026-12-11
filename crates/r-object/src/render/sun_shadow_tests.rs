//! The sun's shadow maps far from the camera and under cut-outs, against a Roblox 0.747 client's
//! frames (fixtures/sun-shadows.luau; notes/render.md "Shadows"): no shadow map further than
//! `SUN_SHADOWS.reach` from the camera, no leak under a plate 3 studs over a floor in the last cascade,
//! and an alpha checkerboard's holes as open as the same pattern built from parts.

use super::*;
use crate::scene::build::{ModelBuilder, PartSpec};
use rbx_dom_weak::types::{Content, Vector3};

/// The sun at ClockTime 16.2, GeographicLatitude 38 (the fixture's)
const SUN: Vec3 = Vec3::new(-0.862626, 0.439530, 0.250380);

struct Sun {
	renderer: Renderer,
	state: std::path::PathBuf,
}

impl Sun {
	fn new() -> Self {
		static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
		let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
		let state = std::env::temp_dir().join(format!("r-object-sun-shadow-test-{}-{id}", std::process::id()));
		std::fs::create_dir_all(&state).unwrap();
		let gpu = crate::render::test_gpu();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(&state) });
		Self { renderer: Renderer::new(gpu, assets).expect("a renderer"), state }
	}

	fn uri(path: &std::path::Path) -> String {
		format!("file:///{}", path.display().to_string().replace('\\', "/"))
	}

	/// The fixture's Lighting: the sun alone (no ambient or environment light).
	fn lit(mut scene: Scene) -> Scene {
		let environment = &mut scene.environment;
		(environment.ambient, environment.outdoor_ambient, environment.environment_diffuse_scale, environment.environment_specular_scale) = (Vec3::ZERO, Vec3::ZERO, 0.0, 0.0);
		(environment.clock_time, environment.geographic_latitude, environment.shadow_softness, environment.brightness) = (16.2, 38.0, 0.2, 2.0);
		scene
	}

	/// A Sky of the test's own black images with no sun or moon drawn, for a test that checks every asset
	/// loaded: a scene without a Sky draws Studio's default sky, whose textures are read from a Roblox
	/// install and missing on a machine without one (CI). The sky lights nothing under [`Sun::lit`], and
	/// the views draw a background colour.
	fn black_sky(&self) -> crate::scene::environment::Sky {
		let path = self.state.join("black-sky.png");
		crate::output::write_png(&path, 8, 8, &[0, 0, 0, 255].repeat(64), false).unwrap();
		crate::scene::environment::Sky { skybox: std::array::from_fn(|_| Self::uri(&path)), celestial_bodies_shown: false, ..Default::default() }
	}

	/// The mean level (0-255) of the `side` x `side` pixels round `at` in `image` seen by `view`.
	fn level(image: &ViewImage, view: &ViewRequest, at: Vec3, side: i32) -> f32 {
		let camera = view.camera.place(None, view.width, view.height);
		let clip = camera.view_projection(view.width as f32 / view.height as f32) * at.extend(1.0);
		let (x, y) = (((clip.x / clip.w) * 0.5 + 0.5) * view.width as f32, (0.5 - (clip.y / clip.w) * 0.5) * view.height as f32);
		let mut sum = 0.0;
		for dy in -(side / 2)..=side / 2 {
			for dx in -(side / 2)..=side / 2 {
				let index = ((y as i32 + dy) as u32 * view.width + (x as i32 + dx) as u32) as usize * 4;
				sum += image.rgba[index..index + 3].iter().map(|&channel| channel as f32).sum::<f32>() / 3.0;
			}
		}
		sum / ((side / 2 * 2 + 1) * (side / 2 * 2 + 1)) as f32
	}
}

impl Drop for Sun {
	fn drop(&mut self) {
		let _ = std::fs::remove_dir_all(&self.state);
	}
}

/// A 2,000-stud floor and, when `height` is given, a 60 x 0.4 x 60 plate that far over it whose shadow
/// falls on `target` in the band it throws beside itself (+X, across the sun), where a camera looking
/// along +Z sees the floor past the plate; `maps` off draws it without the sun's shadow maps
/// (`RObjectNoSunShadowMaps`: the light grid's sun alone).
fn far_scene(target: Vec3, height: Option<f32>, maps: bool) -> Scene {
	let mut model = ModelBuilder::new("Far");
	model.part(&PartSpec { name: "Floor".into(), cframe: Affine3A::from_translation(Vec3::new(0.0, -0.5, 0.0)), size: Vec3::new(2000.0, 1.0, 2000.0), color: [255; 3], material: 272, ..Default::default() });
	if let Some(height) = height {
		let offset = -SUN * (height / SUN.y);
		// the shadow's band beside the plate (as wide as offset.x) centred on the target
		let middle = target - offset + Vec3::new(offset.x / 2.0 - 30.0, 0.2, 0.0);
		model.part(&PartSpec { name: "Plate".into(), cframe: Affine3A::from_translation(middle), size: Vec3::new(60.0, 0.4, 60.0), color: [40; 3], material: 272, ..Default::default() });
	}
	let mut scene = Sun::lit(crate::scene::extract::extract(&model.into_document()));
	scene.environment.sun_shadow_maps = maps;
	scene
}

/// The engine (fixtures/sun-shadows.luau "plates" and "leaks"; R20's take of "leaks" from 80 studs up, 100 back, looking
/// 300 studs ahead at a field of view of 40, 1600 x 900, two sessions alike): a plate 3 studs over the floor (Δ 6.8 studs
/// along the sun) shadows it fully in the last cascade, 300 to 590 studs from the camera (1.00 of an 8-stud plate's
/// shadow at the least), and not at all 670 studs away, beyond the shadow maps' reach of 587.5 (a field of view of 70,
/// its last sphere reaching past it), where only the light grid's sun shades the floor (at every graphics quality level:
/// the floor there reads as it does without the maps). r-object let 0.2-0.6 of the light under such plates far out and
/// shadowed to the sphere's end. (Nearer the camera and higher, 160-300 studs from 150 up, the client lets 0.11 through
/// under the same plates: SH-1c.)
#[test]
fn the_suns_shadow_ends_at_its_reach_and_leaks_nothing_far_out() {
	let sun = Sun::new();
	let leak_view = |_: Vec3| ViewRequest { width: 640, height: 360, camera: CameraSpec::LookAt { eye: [0.0, 80.0, -100.0], target: [0.0, 0.0, 200.0], fov: 40.0 }, background: Background::Color([0.0, 0.0, 1.0]), bloom: false, ..Default::default() };
	let reach_view = |target: Vec3| {
		let eye = target + Vec3::new(0.0, 200.0, -640.0);
		ViewRequest { width: 512, height: 512, camera: CameraSpec::LookAt { eye: eye.into(), target: target.into(), fov: 70.0 }, background: Background::Color([0.0, 0.0, 1.0]), bloom: false, ..Default::default() }
	};
	for (target, shadowed) in [(Vec3::new(0.0, 0.0, 350.0), true), (Vec3::new(60.0, 0.0, 450.0), true), (Vec3::new(0.0, 0.0, 300.0), false)] {
		let view = if shadowed { leak_view(target) } else { reach_view(target) };
		let level_with = |height: Option<f32>, maps: bool| {
			let (images, _) = sun.renderer.render(&far_scene(target, height, maps), std::slice::from_ref(&view)).unwrap();
			Sun::level(&images[0], &view, target, 1)
		};
		let level = |height: Option<f32>| level_with(height, true);
		// what a plate 30 studs up takes off (no cascade leaks under it), and one 3 studs up
		let (open, deep, near) = (level(None), level(Some(30.0)), level(Some(3.0)));
		let eye = view.camera.place(None, view.width, view.height).eye;
		let distance = eye.distance(target);
		if shadowed {
			assert!(open - deep > 0.5 * open, "{distance:.0} studs out: a plate 30 studs up shadows the floor ({open} open, {deep} under it)");
			let share = (open - near) / (open - deep);
			assert!(share > 0.95, "{distance:.0} studs out: a plate 3 studs up takes {share} of the light a plate 30 studs up does, all of it expected");
		} else {
			let (grid_near, grid_deep) = (level_with(Some(3.0), false), level_with(Some(30.0), false));
			assert!((near - grid_near).abs() < 0.03 * open && (deep - grid_deep).abs() < 0.03 * open, "{distance:.0} studs out: no shadow map beyond the reach ({open} open; under plates 3 and 30 studs up {near} and {deep}, the light grid's sun alone {grid_near} and {grid_deep})");
		}
	}
}

/// The engine (fixtures/sun-shadows.luau "patterns" in a Roblox client, 0.747, quality 21, R20's views straight down from
/// 150 studs over the 0.75-stud checkerboards' shadows, 1600 x 900, fov 40, two sessions alike): the floor under the card
/// cut into them by its colour map's alpha reads 85.8 at its squares' middles and 89.5 at its holes', the same squares
/// built from parts 92.9 and 97.5 (of 255; the open floor 153). r-object read the alpha card 95.1 and 100.9 with its earlier
/// cascades (texels a third finer); before P16's alpha level it closed the 1.5-stud holes too.
#[test]
fn a_fine_cut_out_checkerboard_shadows_as_a_clients_does() {
	let sun = Sun::new();
	let mesh_path = sun.state.join("card.mesh");
	std::fs::write(&mesh_path, super::vertex_colour_tests::quad_mesh([255; 4])).unwrap();
	let mesh = Sun::uri(&mesh_path);
	let sky = sun.black_sky();
	// the fixture's places: the alpha card's group at (-100, 3, -20), the parts' at (-100, 3, 20); 8 x 8 cells of 0.75
	// studs on a 6-stud card, cell (i, j) (i along +X, j along +Z from the -X -Z corner) opaque where i + j is even
	let (alpha_card, parts_card) = (Vec3::new(-100.0, 3.0, -20.0), Vec3::new(-100.0, 3.0, 20.0));
	let cell = |card: Vec3, i: u32, j: u32| card + Vec3::new((i as f32 + 0.5) * 0.75 - 3.0, 0.0, (j as f32 + 0.5) * 0.75 - 3.0);
	let mut model = ModelBuilder::new("Checker");
	model.part(&PartSpec { name: "Floor".into(), cframe: Affine3A::from_translation(Vec3::new(0.0, -0.5, 0.0)), size: Vec3::new(400.0, 1.0, 400.0), color: [200; 3], material: 272, ..Default::default() });
	let cframe = Affine3A::from_translation(alpha_card) * Affine3A::from_rotation_x(-std::f32::consts::FRAC_PI_2);
	let part = model.part(&PartSpec { class: "MeshPart", name: "Card".into(), cframe, size: Vec3::new(6.0, 6.0, 0.001), material: 272, ..Default::default() });
	model.set(part, "MeshContent", Content::from_uri(mesh.as_str()));
	model.set(part, "InitialSize", Vector3::new(4.0, 4.0, 0.05));
	for (i, j) in (0..8u32).flat_map(|i| (0..8u32).map(move |j| (i, j))).filter(|(i, j)| (i + j).is_multiple_of(2)) {
		model.part(&PartSpec { name: "Square".into(), cframe: Affine3A::from_translation(cell(parts_card, i, j)), size: Vec3::new(0.75, 0.05, 0.75), material: 272, ..Default::default() });
	}
	let mut scene = crate::scene::extract::extract(&model.into_document());
	if let Some(part) = scene.parts.iter_mut().find(|part| matches!(part.geometry, crate::scene::Geometry::MeshPart { .. })) {
		// the quad's v runs towards -Z turned face up: the image's rows from the +Z side, as the fixture's EditableImage
		// lies on the install's quad (u along +X, v along +Z)
		let map_path = sun.state.join("checker-8.png");
		let rgba: Vec<u8> = (0..64u32 * 64).flat_map(|index| [60, 140, 60, if (index % 64 / 8 + (63 - index / 64) / 8).is_multiple_of(2) { 255 } else { 0 }]).collect();
		crate::output::write_png(&map_path, 64, 64, &rgba, false).unwrap();
		Arc::make_mut(part).surface_appearance = Some(crate::scene::SurfaceAppearance {
			color_map: Some(Sun::uri(&map_path)),
			normal_map: None,
			metalness_map: None,
			roughness_map: None,
			texture_pack: None,
			alpha_mode: 1,
			color: Vec3::ONE,
			emissive_mask: None,
			emissive_strength: 1.0,
			emissive_tint: Vec3::ONE,
		});
	}
	let mut scene = Sun::lit(scene);
	// (the fixture's Lighting has Ambient 0.3 grey: the client's levels are read under it)
	scene.environment.ambient = Vec3::splat(0.3);
	scene.environment.sky = Some(sky);
	let shadow = |point: Vec3| point - SUN * (point.y / SUN.y);
	let middle = (shadow(alpha_card) + shadow(parts_card)) / 2.0;
	let view = ViewRequest { width: 960, height: 540, camera: CameraSpec::LookAt { eye: [middle.x, 150.0, middle.z - 0.05], target: middle.into(), fov: 40.0 }, background: Background::Color([0.0, 0.0, 1.0]), bloom: false, ..Default::default() };
	let (images, stats) = sun.renderer.render(&scene, std::slice::from_ref(&view)).unwrap();
	assert!(stats.missing.is_empty(), "missing {:?}", stats.missing);
	let read = |card: Vec3, opaque: bool| {
		let levels: Vec<f32> = (0..8u32).flat_map(|i| (0..8u32).map(move |j| (i, j))).filter(|(i, j)| (i + j).is_multiple_of(2) == opaque).map(|(i, j)| Sun::level(&images[0], &view, shadow(cell(card, i, j)), 3)).collect();
		levels.iter().sum::<f32>() / levels.len() as f32
	};
	for (name, card, client) in [("alpha", alpha_card, [85.8, 89.5]), ("parts", parts_card, [92.9, 97.5])] {
		let drawn = [read(card, true), read(card, false)];
		assert!(drawn.iter().zip(client).all(|(drawn, client)| (drawn - client).abs() < 2.5), "the {name} checkerboard's squares and holes {drawn:?}, the client's {client:?}");
	}
}

/// A cascade's blurs drawn over its casters' texels alone, into an atlas of those places ([`SunPlace`]),
/// shade every pixel as its whole square drawn does: casters near and far, turned and round, a view whose
/// first cascades hold none of them, one in a scene with no caster at all.
#[test]
fn cascades_drawn_by_their_casters_texels_shade_as_their_whole_squares() {
	use std::sync::atomic::Ordering;
	struct Whole;
	impl Drop for Whole {
		fn drop(&mut self) {
			SUN_ATLAS_WHOLE.store(false, Ordering::Relaxed);
		}
	}
	let sun = Sun::new();
	let scene = |casters: usize, maps: bool| {
		let mut model = ModelBuilder::new("Casters");
		model.part(&PartSpec { name: "Floor".into(), cframe: Affine3A::from_translation(Vec3::new(0.0, -0.5, 0.0)), size: Vec3::new(700.0, 1.0, 700.0), color: [255; 3], cast_shadow: false, ..Default::default() });
		let mut seed = 0x2b5e_91d3u32;
		let mut random = move || {
			seed ^= seed << 13;
			seed ^= seed >> 17;
			seed ^= seed << 5;
			seed as f32 / u32::MAX as f32
		};
		for index in 0..casters {
			// most of them within 60 studs of the middle, the rest out to 300
			let spread = if index % 4 == 3 { 300.0 } else { 60.0 };
			let size = Vec3::new(1.0 + random() * 9.0, 1.0 + random() * 14.0, 1.0 + random() * 9.0);
			let at = Vec3::new((random() * 2.0 - 1.0) * spread, size.y / 2.0 + random() * 6.0, (random() * 2.0 - 1.0) * spread);
			let turn = glam::Quat::from_euler(glam::EulerRot::YXZ, random() * 6.0, random() * 0.8, random() * 0.8);
			model.part(&PartSpec { name: format!("Caster{index}"), cframe: Affine3A::from_rotation_translation(turn, at), size, color: [90, 120, 200], shape: (index % 5 == 0).then_some(0), ..Default::default() });
		}
		let mut scene = Sun::lit(crate::scene::extract::extract(&model.into_document()));
		scene.environment.sun_shadow_maps = maps;
		scene
	};
	let look = |eye: [f32; 3], target: [f32; 3], width: u32, height: u32| ViewRequest { width, height, camera: CameraSpec::LookAt { eye, target, fov: 70.0 }, background: Background::Color([0.0, 0.0, 1.0]), bloom: false, ..Default::default() };
	let views = [
		look([20.0, 12.0, -30.0], [0.0, 2.0, 0.0], 640, 360),
		look([0.0, 320.0, -10.0], [0.0, 0.0, 0.0], 512, 512),
		// (the casters far behind it or far ahead: none in its first cascades)
		look([-330.0, 6.0, -330.0], [-345.0, 2.0, -345.0], 480, 270),
		look([250.0, 40.0, 250.0], [0.0, 0.0, 0.0], 640, 360),
		ViewRequest { msaa: 1, supersample: 2, ..look([-40.0, 5.0, 10.0], [60.0, 3.0, -20.0], 320, 240) },
	];
	let draw = |scene: &Scene| -> Vec<Vec<u8>> { sun.renderer.render(scene, &views).unwrap().0.into_iter().map(|image| image.rgba).collect() };
	let (some, none) = (scene(48, true), scene(0, true));
	let by_texels = [draw(&some), draw(&none)];
	let whole = {
		let _whole = Whole;
		SUN_ATLAS_WHOLE.store(true, Ordering::Relaxed);
		[draw(&some), draw(&none)]
	};
	for (casters, (texels, whole)) in ["48 casters", "no caster"].into_iter().zip(by_texels.iter().zip(&whole)) {
		for (view, (texels, whole)) in texels.iter().zip(whole).enumerate() {
			let apart = texels.as_chunks::<4>().0.iter().zip(whole.as_chunks::<4>().0).filter(|(a, b)| a != b).count();
			assert_eq!(apart, 0, "{casters}, view {view}: {apart} pixels are not those of the whole squares");
		}
	}
	// (and the maps shade what is seen: without them the views differ)
	let unshaded = draw(&scene(48, false));
	for view in [0, 1, 3, 4] {
		let apart = by_texels[0][view].as_chunks::<4>().0.iter().zip(unshaded[view].as_chunks::<4>().0).filter(|(a, b)| a != b).count();
		assert!(apart > 200, "view {view}: the sun's maps shade {apart} pixels");
	}
}

/// A Roblox client's sun cascades (0.747, quality 21, 1600 x 900; its shadow maps read from RenderDoc frames of
/// fixtures/sun-shadows.luau "plates", the camera 10 studs up looking 100 studs ahead): the second, third and last
/// maps' texels in studs (the plates' lattice in each) and their depth ranges (the floor's ramp in each, z -1..1) at
/// fields of view 40, 55 and 70. r-object's earlier cascades (spheres to 19.6, 45.3, 131.8 and 400 studs, 512, 1024, 1280
/// and 1280 texels across, depth over the sphere) drew the second and third maps' texels a quarter finer and the last
/// one's 0.66 studs at 55, over depth ranges of 96, 280 and 850 studs.
#[test]
fn the_cascades_have_a_clients_texels_and_depth_ranges() {
	let measured = [
		(40.0, [0.0870, 0.2030, 0.4606], [130.6, 271.3, 1005.0]),
		(55.0, [0.1244, 0.2903, 0.6228], [159.2, 360.6, 1337.0]),
		(70.0, [0.1673, 0.3904, 0.8370], [192.1, 463.0, 1775.0]),
	];
	let bounds = (Vec3::new(-1000.0, -1.0, -100.0), Vec3::new(1000.0, 6.0, 1900.0));
	for (fov, texels, ranges) in measured {
		let camera = CameraSpec::LookAt { eye: [0.0, 10.0, -60.0], target: [0.0, 0.0, 40.0], fov }.place(None, 1600, 900);
		let cascades = sun_cascades(&camera, 1600.0 / 900.0, SUN, bounds, 0.2, &SUN_SHADOWS);
		assert_eq!(cascades.len(), 4, "fov {fov}: four cascades");
		for (index, cascade) in cascades.iter().enumerate().skip(1) {
			let (texel, range) = (cascade.texel(), 2.0 * (cascade.radius + SUN_DEPTH_MARGIN));
			assert!((texel / texels[index - 1] - 1.0).abs() < 0.01, "fov {fov}, cascade {index}: texels of {texel} studs, the client's {}", texels[index - 1]);
			assert!((range / ranges[index - 1] - 1.0).abs() < 0.01, "fov {fov}, cascade {index}: a depth range of {range} studs, the client's {}", ranges[index - 1]);
		}
	}
}

/// The level (0-255, the mean of the channels) of `image` seen by `view` at `at`, bilinear between pixels.
fn level_at(image: &ViewImage, view: &ViewRequest, at: Vec3) -> f32 {
	let camera = view.camera.place(None, view.width, view.height);
	let clip = camera.view_projection(view.width as f32 / view.height as f32) * at.extend(1.0);
	let (x, y) = (((clip.x / clip.w) * 0.5 + 0.5) * view.width as f32 - 0.5, (0.5 - (clip.y / clip.w) * 0.5) * view.height as f32 - 0.5);
	let (x0, y0) = (x.floor(), y.floor());
	let pixel = |px: f32, py: f32| {
		let index = (py as u32 * view.width + px as u32) as usize * 4;
		image.rgba[index..index + 3].iter().map(|&channel| channel as f32).sum::<f32>() / 3.0
	};
	let (fx, fy) = (x - x0, y - y0);
	let top = pixel(x0, y0) * (1.0 - fx) + pixel(x0 + 1.0, y0) * fx;
	let bottom = pixel(x0, y0 + 1.0) * (1.0 - fx) + pixel(x0 + 1.0, y0 + 1.0) * fx;
	top * (1.0 - fy) + bottom * fy
}

/// The engine (fixtures/sun-shadows.luau "gap" in a Roblox client, 0.747, quality 21, 1600 x 900, ShadowSoftness 0,
/// two sessions to the bit): the lower edge of a square plate's shadow, 6 studs out along the sun, across a white board
/// turned 75 degrees from the sun in the cascade round the camera, and across one three times the size turned 60
/// degrees in the second cascade, lies (the half-way level up the board) 0.164 studs below where the plate's edge
/// throws it and 0.124 studs above. Where the shadow lies is the client's texel grid: its maps' texels and their
/// place in the world (SUN_SHADOWS); with r-object's earlier finer cascades the edges lay 0.117 studs above and 0.057
/// below, a texel or so out in the maps.
#[test]
fn a_shadow_edge_across_a_turned_board_lies_where_a_clients_does() {
	let sun = Sun::new();
	let sky = sun.black_sky();
	let towards = Vec3::new(SUN.x, 0.0, SUN.z).normalize();
	let across = towards.cross(Vec3::Y).normalize();
	let up = (Vec3::Y - SUN * SUN.y).normalize();
	// (scale, turn, the row's place in the fixture, the client's edge up the board in studs)
	for (scale, turn, origin, client) in [(1.0f32, 75.0f32, Vec3::new(0.0, 20.0, 0.0), -0.164f32), (3.0, 60.0, Vec3::new(0.0, 60.0, 0.0), 0.124)] {
		let (row, radians) = (if turn == 75.0 { 1.0 } else { 0.0 }, turn.to_radians());
		let centre = origin + across * (row * 24.0 * scale);
		let normal = SUN * radians.cos() - up * radians.sin();
		let rise = SUN * radians.sin() + up * radians.cos();
		let board = centre + across * (3.0 * 2.8 * scale);
		let mut model = ModelBuilder::new("Gap");
		model.part(&PartSpec { name: "Board".into(), cframe: Affine3A::from_cols((-across).into(), rise.into(), normal.into(), (board - normal * 0.1 * scale).into()), size: Vec3::new(2.4, 2.4, 0.2) * scale, color: [255; 3], material: 272, ..Default::default() });
		let middle = board + SUN * 6.0 * scale + up * 2.0 * scale + across * 2.0 * scale;
		model.part(&PartSpec { name: "Blocker".into(), cframe: Affine3A::from_cols(across.into(), up.into(), across.cross(up).into(), middle.into()), size: Vec3::new(4.0, 4.0, 0.2) * scale, color: [40; 3], material: 272, ..Default::default() });
		let mut scene = Sun::lit(crate::scene::extract::extract(&model.into_document()));
		scene.environment.shadow_softness = 0.0;
		scene.environment.sky = Some(sky.clone());
		let view_turn = (turn + 30.0).to_radians();
		let eye = centre + (SUN * view_turn.cos() - up * view_turn.sin()).normalize() * 14.0 * scale;
		let view = ViewRequest { width: 960, height: 540, camera: CameraSpec::LookAt { eye: eye.into(), target: centre.into(), fov: 50.0 }, background: Background::Color([0.0, 0.0, 1.0]), bloom: false, ..Default::default() };
		let (images, stats) = sun.renderer.render(&scene, std::slice::from_ref(&view)).unwrap();
		assert!(stats.missing.is_empty(), "missing {:?}", stats.missing);
		// up the board's front where the plate's shadow covers its upper half
		let face = board + normal * 0.001 * scale;
		let profile: Vec<(f32, f32)> = (0..=800)
			.map(|step| {
				let along = (step as f32 / 500.0 - 0.8) * scale;
				let level = [0.4, 0.5, 0.6, 0.7, 0.8].iter().map(|&side| level_at(&images[0], &view, face + rise * along + across * side * scale)).sum::<f32>() / 5.0;
				(along, level)
			})
			.collect();
		let mean = |low: f32, high: f32| {
			let levels: Vec<f32> = profile.iter().filter(|(along, _)| (low * scale..high * scale).contains(along)).map(|&(_, level)| level).collect();
			levels.iter().sum::<f32>() / levels.len() as f32
		};
		let (lit, dark) = (mean(-0.8, -0.5), mean(0.5, 0.8));
		let half = (lit + dark) / 2.0;
		let edge = profile.windows(2).find(|pair| pair[0].1 >= half && pair[1].1 < half).map(|pair| pair[0].0 + (pair[0].1 - half) / (pair[0].1 - pair[1].1) * (pair[1].0 - pair[0].0)).expect("the shadow's edge");
		assert!(lit - dark > 60.0, "scale {scale}: the board lit {lit}, shadowed {dark}");
		assert!((edge - client).abs() < 0.02, "scale {scale}, turned {turn} degrees: the edge {edge} studs up the board, the client's {client}");
	}
}

/// The blur a Roblox client gives each of its maps (0.747, quality 21; the weights read from its targets in RenderDoc
/// frames of fixtures/sun-shadows.luau "plates" and "gap", to 1e-3): by the map's texel in studs and ShadowSoftness,
/// [1, 4, 1] / 6 (one tap a side), a binomial row (taps a side, no sigma) or a Gaussian (sigma² read from its weights).
#[test]
fn each_map_blurs_as_a_clients_does() {
	// (texel, ShadowSoftness, taps a side, the Gaussian's sigma² or 0)
	let measured = [(0.6228, 0.2, 1, 0.0), (0.5572, 0.2, 1, 0.0), (0.1244, 0.0, 1, 0.0), (0.4606, 0.2, 2, 0.0), (0.3904, 0.2, 2, 0.0), (0.2903, 0.2, 3, 0.0), (0.2030, 0.2, 3, 2.1), (0.1488, 0.2, 4, 2.7), (0.1042, 0.2, 5, 4.2), (0.0870, 0.2, 5, 4.7)];
	for (texel, softness, taps, variance) in measured {
		let (sigma, drawn) = SunCascade::blur(texel, softness, &SUN_SHADOWS);
		assert_eq!(drawn, taps, "texels of {texel} studs at ShadowSoftness {softness}: {drawn} taps a side, the client's {taps}");
		if variance > 0.0 {
			assert!((sigma * sigma / variance - 1.0).abs() < 0.1, "texels of {texel} studs: a Gaussian of sigma² {}, the client's {variance}", sigma * sigma);
		} else {
			assert_eq!(sigma, 0.0, "texels of {texel} studs: [1, 4, 1] / 6 or a binomial row");
		}
	}
}
