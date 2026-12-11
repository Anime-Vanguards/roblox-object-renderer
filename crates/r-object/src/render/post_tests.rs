//! BlurEffect and SunRaysEffect against a Roblox 0.747 client's frames (fixtures/post-effects.luau;
//! notes/render.md "Post effects"), on a scene under a flat Ambient alone.

use super::*;
use crate::scene::Environment;
use crate::scene::build::{ModelBuilder, PartSpec};
use crate::scene::environment::PostEffect;

struct Post {
	renderer: Renderer,
	state: std::path::PathBuf,
}

impl Post {
	fn new() -> Self {
		static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
		let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
		let state = std::env::temp_dir().join(format!("r-object-post-test-{}-{id}", std::process::id()));
		std::fs::create_dir_all(&state).unwrap();
		let gpu = crate::render::test_gpu();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(&state) });
		Self { renderer: Renderer::new(gpu, assets).expect("a renderer"), state }
	}

	/// `scene` from `camera` at the fixture's 1644 x 1116, the red channel of every pixel (0-255).
	fn draw(&self, scene: &Scene, camera: CameraSpec) -> (Vec<f32>, camera::Camera) {
		let view = ViewRequest { width: 1644, height: 1116, camera, background: Background::Sky, ..Default::default() };
		let (images, _) = self.renderer.render(scene, std::slice::from_ref(&view)).expect("a render");
		let placed = view.camera.place(None, view.width, view.height);
		(images[0].rgba.iter().step_by(4).map(|&red| red as f32).collect(), placed)
	}
}

impl Drop for Post {
	fn drop(&mut self) {
		let _ = std::fs::remove_dir_all(&self.state);
	}
}

const WIDTH: usize = 1644;
const HEIGHT: usize = 1116;

/// Where a world point lands on the view, in pixels.
fn pixel(camera: &camera::Camera, point: Vec3) -> (usize, usize) {
	let clip = camera.view_projection(WIDTH as f32 / HEIGHT as f32) * point.extend(1.0);
	((((clip.x / clip.w) * 0.5 + 0.5) * WIDTH as f32) as usize, ((0.5 - (clip.y / clip.w) * 0.5) * HEIGHT as f32) as usize)
}

/// The fixture's flat light: Ambient alone, no sun, sky light or shadows.
fn flat(ambient: f32) -> Environment {
	Environment { brightness: 0.0, ambient: Vec3::splat(ambient), outdoor_ambient: Vec3::ZERO, environment_diffuse_scale: 0.0, environment_specular_scale: 0.0, global_shadows: false, ..Environment::default() }
}

fn sum(image: &[f32], rows: std::ops::Range<usize>, columns: std::ops::Range<usize>) -> f32 {
	rows.flat_map(|y| columns.clone().map(move |x| (y, x))).map(|(y, x)| image[y * WIDTH + x]).sum()
}

/// The client blurs the root of its light at a quarter of the picture's size and shows its square: at Size 24 a
/// white line 4 px wide keeps 0.58-0.60 of its shown light; and under Size 12 it lays the blur of Size 8 over the
/// sharp picture. r-object's pictures of such lines and squares are a client's to 0.013 of 255 at Sizes 1-56; here
/// its 10 of 255 at Size 4, 3 px past a white square's edge pixel.
#[test]
fn the_blur_keeps_the_light_of_thin_lines_and_haloes_small_sizes_as_the_client_does() {
	let post = Post::new();
	let pixel_stud = 1.0 / 25.55;
	let mut model = ModelBuilder::new("Blur");
	model.part(&PartSpec { name: "Backdrop".into(), cframe: Affine3A::from_translation(Vec3::new(0.0, 0.0, 6.0)), size: Vec3::new(200.0, 120.0, 1.0), color: [0; 3], material: 288, cast_shadow: false, ..Default::default() });
	model.part(&PartSpec { name: "Line".into(), cframe: Affine3A::from_translation(Vec3::new(-10.0, 0.0, 0.0)), size: Vec3::new(4.0 * pixel_stud, 6.0, 0.2), color: [255; 3], material: 272, cast_shadow: false, ..Default::default() });
	model.part(&PartSpec { name: "Square".into(), cframe: Affine3A::from_translation(Vec3::new(10.0, 0.0, 0.0)), size: Vec3::new(6.0, 6.0, 0.2), color: [255; 3], material: 272, cast_shadow: false, ..Default::default() });
	let mut scene = crate::scene::extract::extract(&model.into_document());
	let camera = CameraSpec::LookAt { eye: [0.0, 0.0, -60.0], target: [0.0, 0.0, 0.0], fov: 40.0 };
	let mut draw = |size: Option<f32>| {
		scene.environment = Environment { effects: size.map(|size| vec![PostEffect::Blur { size }]).unwrap_or_default(), ..flat(1.0) };
		post.draw(&scene, camera.clone())
	};
	let (sharp, placed) = draw(None);
	let (line_x, middle) = pixel(&placed, Vec3::new(-10.0, 0.0, -0.1));
	let around = |image: &[f32]| sum(image, middle - 40..middle + 40, line_x - 90..line_x + 90);
	let (blurred, _) = draw(Some(24.0));
	let kept = around(&blurred) / around(&sharp);
	assert!((0.57..0.61).contains(&kept), "a 4 px line at Size 24 keeps {kept} of its shown light, the client 0.58-0.60");
	// the square's edge facing the line (the view's +X lies on its left)
	let (square_x, _) = pixel(&placed, Vec3::new(10.0, 0.0, -0.1));
	let edge = (square_x..WIDTH).find(|&x| sharp[middle * WIDTH + x] < 100.0).expect("the square's edge");
	let (small, _) = draw(Some(4.0));
	let halo = (middle - 20..middle + 20).map(|y| small[y * WIDTH + edge + 3]).sum::<f32>() / 40.0;
	assert!((halo - 10.0).abs() <= 0.5, "3 px past a white square's edge at Size 4: {halo}, 10 expected");
}

/// A sun 30 degrees off the view's axis gives rays of cos 30 degrees beside it, whatever the field of view
/// (the client: 0.866-0.869 through 50 and 90 degree views; r-object's exp(-0.09 r²) of the sun's distance in
/// half heights gave 0.871 and 0.970); past the view's edge they fade further.
#[test]
fn sun_rays_fade_by_the_sun_s_angle_from_the_view_s_axis() {
	// a sun 40 degrees up (its rays' daytime colour) and a view turned from it by `degrees` sideways
	let sun = Vec3::new(0.0, 40f32.to_radians().sin(), -40f32.to_radians().cos());
	let fade = |degrees: f32, fov: f32| {
		let across = sun.cross(Vec3::X).normalize();
		let target = glam::Quat::from_axis_angle(across, degrees.to_radians()) * sun * 10.0;
		let placed = CameraSpec::LookAt { eye: [0.0, 0.0, 0.0], target: target.into(), fov }.place(None, 1644, 1116);
		let aspect = 1644.0 / 1116.0;
		let uniform = super::post::sun_rays_uniform((0.05, 1.0), sun, placed.view_projection(aspect), placed.ray_unprojection(aspect), aspect).expect("rays");
		// screen.z, after the 16 floats of the rays and the 4 of the sun
		let floats: &[f32] = bytemuck::cast_slice(bytemuck::bytes_of(&uniform));
		floats[22]
	};
	let cos30 = 30f32.to_radians().cos();
	for fov in [50.0f32, 90.0] {
		let faded = fade(30.0, fov);
		assert!((faded - cos30).abs() < 0.005, "the sun 30 degrees off a {fov} degree view's axis: fade {faded}, the client 0.866-0.869");
	}
	// 40 degrees off a 50 degree view's axis lies past its edge (34.5 degrees across): under cos 40
	let past = fade(40.0, 50.0);
	assert!(past < 40f32.to_radians().cos() - 0.02 && past > 0.65, "a sun past the view's edge: fade {past}, the client 0.73-0.75");
}

/// Each depth-of-field layer draws what it did when every layer looked through all that blends for its step: the
/// same draws, in blend order, under any steps, a draw past the steps' end in the layer of step 0, none of a step
/// with no layer.
#[test]
fn depth_of_field_layers_draw_what_each_step_holds() {
	let mut seed = 0x51f1_5eedu32;
	let mut random = move |below: u32| {
		seed ^= seed << 13;
		seed ^= seed >> 17;
		seed ^= seed << 5;
		seed % below
	};
	for round in 0..200 {
		let count = random(60) as usize;
		let far_steps: Vec<u8> = (0..count.saturating_sub(random(4) as usize)).map(|_| random(super::post::FAR_STEPS + 1) as u8).collect();
		let mut steps: Vec<u8> = (0..random(6)).map(|_| random(super::post::FAR_STEPS + 1) as u8).collect();
		steps.sort_unstable_by(|a, b| b.cmp(a));
		steps.dedup();
		let looked: Vec<Vec<usize>> = steps.iter().map(|&step| (0..count).filter(|&index| far_steps.get(index).copied().unwrap_or(0) == step).collect()).collect();
		assert_eq!(super::layer_draws(&far_steps, count, &steps), looked, "round {round}");
	}
}

/// DepthOfFieldEffect as a Roblox client draws it (0.747, its passes' targets; fixtures/post-effects.luau "sweep"):
/// behind the field a disc of 17.4 px · share² · FarIntensity at 1116 px, the share by the distance from the camera
/// held at 500 studs (a 3 px dot 400 studs out under FarIntensity 1 reaches half its light 15.8 px out, under 0.25
/// 4.5 px); before it the share's edge stops 200 studs out, so a near-only field focused at 300 leaves a square 250
/// studs out sharp and blurs one 60 studs out over its fixed disc (the client's edge ramps ~20 px).
#[test]
fn depth_of_field_blurs_by_distance_and_holds_its_edges_as_the_client_does() {
	let post = Post::new();
	let focal = 558.0 / 25f32.to_radians().tan();
	// a white square `pixels` wide at `depth` studs on the view's axis, before a black backdrop 3,000 studs out
	let draw = |depth: f32, pixels: f32, effects: Vec<PostEffect>| {
		let mut model = ModelBuilder::new("Field");
		model.part(&PartSpec { name: "Backdrop".into(), cframe: Affine3A::from_translation(Vec3::new(0.0, 0.0, 3000.0)), size: Vec3::new(2000.0, 2000.0, 1.0), color: [0; 3], material: 288, cast_shadow: false, ..Default::default() });
		let side = pixels * depth / focal;
		model.part(&PartSpec { name: "Square".into(), cframe: Affine3A::from_translation(Vec3::new(0.0, 0.0, depth)), size: Vec3::new(side, side, 0.001 * depth), color: [255; 3], material: 272, cast_shadow: false, ..Default::default() });
		let mut scene = crate::scene::extract::extract(&model.into_document());
		scene.environment = Environment { effects, fog_end: 1e9, ..flat(1.0) };
		post.draw(&scene, CameraSpec::LookAt { eye: [0.0, 0.0, 0.0], target: [0.0, 0.0, 10.0], fov: 50.0 }).0
	};
	let field = |far: f32, focus: f32, radius: f32, near: f32| vec![PostEffect::DepthOfField { far_intensity: far, focus_distance: focus, in_focus_radius: radius, near_intensity: near }];
	let (middle_x, middle_y) = (WIDTH / 2, HEIGHT / 2);
	// a 3 px dot's radius (px) where its light round it falls under half of its middle's, over the backdrop's own
	// light (the default sky's haze that far out)
	let reach = |depth: f32, effects: Vec<PostEffect>| {
		let image = draw(depth, 3.0, effects);
		let ring = |r: usize| (0..64).map(|k| {
			let angle = k as f32 / 64.0 * std::f32::consts::TAU;
			let (x, y) = (middle_x as f32 + angle.cos() * r as f32, middle_y as f32 + angle.sin() * r as f32);
			image[y as usize * WIDTH + x as usize]
		}).sum::<f32>() / 64.0;
		let backdrop = ring(60);
		let peak = ring(0).max(ring(1)) - backdrop;
		(0..40).find(|&r| ring(r) - backdrop < 0.5 * peak).unwrap_or(40)
	};
	let wide = reach(400.0, field(1.0, 20.0, 0.0, 0.0));
	assert!((14..=17).contains(&wide), "FarIntensity 1, 400 studs: half the light {wide} px out, the client 15.8");
	let narrow = reach(400.0, field(0.25, 20.0, 0.0, 0.0));
	assert!((3..=6).contains(&narrow), "FarIntensity 0.25, 400 studs: {narrow} px, the client 4.5");
	// past 500 studs the share holds
	assert_eq!(reach(900.0, field(1.0, 20.0, 0.0, 0.0)), reach(2000.0, field(1.0, 20.0, 0.0, 0.0)));
	// a 48 px square's edge on the middle row: the pixels between a tenth and nine tenths of its light
	let ramp = |depth: f32, effects: Vec<PostEffect>| {
		let image = draw(depth, 48.0, effects);
		let row = &image[middle_y * WIDTH..(middle_y + 1) * WIDTH];
		let (inside, outside) = (row[middle_x], row[middle_x + 80]);
		row[middle_x..middle_x + 80].iter().filter(|&&value| value < inside - 0.1 * (inside - outside) && value > outside + 0.1 * (inside - outside)).count()
	};
	let sharp = ramp(250.0, Vec::new());
	assert_eq!(ramp(250.0, field(0.0, 300.0, 10.0, 1.0)), sharp, "a near-only field focused at 300 leaves 250 studs sharp");
	let near = ramp(60.0, field(0.0, 300.0, 10.0, 1.0));
	assert!(near >= sharp + 8, "and blurs 60 studs: an edge ramp of {near} px against {sharp}");
}
