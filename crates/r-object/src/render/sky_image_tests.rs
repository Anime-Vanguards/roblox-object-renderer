//! The stars and skybox images that are not square, against a Roblox 0.747 client's frames (fixtures/sky-images.luau;
//! notes/render.md "Sky", "Sky elements"): stars over a black skybox at midnight, their pixels and their twinkle, and
//! a 2 x 7 image stretched over its faces.

use super::*;

struct SkyTest {
	renderer: Renderer,
	state: std::path::PathBuf,
	content: std::path::PathBuf,
}

impl SkyTest {
	fn new() -> Self {
		static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
		let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
		let state = std::env::temp_dir().join(format!("r-object-sky-image-test-{}-{id}", std::process::id()));
		let content = state.join("content");
		std::fs::create_dir_all(content.join("textures")).unwrap();
		let gpu = crate::render::test_gpu();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, studio_content: Some(content.clone()), ..r_object_assets::AssetConfig::new(&state) });
		Self { renderer: Renderer::new(gpu, assets).expect("a renderer"), state, content }
	}

	/// An RGB image of `width` x `height` as a content file, its rbxasset:// address.
	fn image(&self, name: &str, width: u32, height: u32, rgb: &[[u8; 3]]) -> String {
		let rgba: Vec<u8> = rgb.iter().flat_map(|texel| [texel[0], texel[1], texel[2], 255]).collect();
		crate::output::write_png(&self.content.join("textures").join(format!("{name}.png")), width, height, &rgba, true).unwrap();
		format!("rbxasset://textures/{name}.png")
	}

	/// The scene's sky seen from the origin, as √(radiance / SKY_RADIANCE) · 255 (a skybox texel's own value; no
	/// tone curve or bloom), the RGB of each pixel.
	fn shown(&self, scene: &Scene, target: [f32; 3], fov: f32, size: u32) -> Vec<[u8; 3]> {
		let view = ViewRequest { width: size, height: size, camera: CameraSpec::LookAt { eye: [0.0; 3], target, fov }, background: Background::Sky, bloom: false, linear_scale: Some(1.0 / SKY_RADIANCE), ..Default::default() };
		let (images, stats) = self.renderer.render(scene, std::slice::from_ref(&view)).unwrap();
		assert!(stats.missing.is_empty(), "{:?}", stats.missing);
		images[0].rgba.chunks_exact(4).map(|px| [px[0], px[1], px[2]]).collect()
	}
}

impl Drop for SkyTest {
	fn drop(&mut self) {
		let _ = std::fs::remove_dir_all(&self.state);
	}
}

fn night(skybox: String, star_count: i32, clock_time: f32) -> Scene {
	let mut scene = Scene::default();
	scene.environment.clock_time = clock_time;
	scene.environment.sky = Some(crate::scene::environment::Sky { skybox: std::array::from_fn(|_| skybox.clone()), celestial_bodies_shown: star_count > 0, sun_angular_size: 0.0, moon_angular_size: 0.0, star_count, ..Default::default() });
	scene
}

/// Each star: its pixels' values (the brightest channel) over a black sky, eight-connected.
fn stars(pixels: &[[u8; 3]], size: usize) -> Vec<Vec<f32>> {
	let lit: Vec<u8> = pixels.iter().map(|px| px[0].max(px[1]).max(px[2])).collect();
	let mut seen = vec![false; lit.len()];
	let mut found = Vec::new();
	for start in 0..lit.len() {
		if seen[start] || lit[start] == 0 {
			continue;
		}
		let (mut stack, mut star) = (vec![start], Vec::new());
		seen[start] = true;
		while let Some(at) = stack.pop() {
			star.push(lit[at] as f32);
			let (x, y) = ((at % size) as i64, (at / size) as i64);
			for (dx, dy) in [(-1, -1), (0, -1), (1, -1), (-1, 0), (1, 0), (-1, 1), (0, 1), (1, 1)] {
				let (nx, ny) = (x + dx, y + dy);
				if nx >= 0 && ny >= 0 && (nx as usize) < size && (ny as usize) < size {
					let next = ny as usize * size + nx as usize;
					if !seen[next] && lit[next] > 0 {
						seen[next] = true;
						stack.push(next);
					}
				}
			}
		}
		found.push(star);
	}
	found
}

/// A Roblox client averages a pixel's four multisampling points in the skybox's shown unit, not in light: each
/// pixel of a star holds a quarter, a half, three quarters or all of the star's value (1,240 pixels of 791 stars in
/// its scene target), and a star's value (its brightest channel) is spread as the client's (median 0.432 of 378
/// stars over 50 degrees up). Averaged in light a three-pixel star's pixels held 0.41 / 0.29 / 0.29 of it.
#[test]
fn a_star_s_pixels_hold_quarters_of_its_value() {
	let sky = SkyTest::new();
	let black = sky.image("black", 4, 4, &[[0, 0, 0]; 16]);
	// 512 pixels across 60 degrees: two stars touch about as seldom as in the client's view
	let size = 512usize;
	let pixels = sky.shown(&night(black, 5000, 0.0), [0.0, 100.0, 0.01], 60.0, size as u32);
	let found = stars(&pixels, size);
	assert!(found.len() > 300, "{} stars", found.len());
	let (mut quarters, mut shares) = (0, 0);
	let mut values = Vec::new();
	for star in &found {
		let sum: f32 = star.iter().sum();
		values.push(sum / 255.0);
		if sum < 120.0 || star.len() < 2 {
			continue;
		}
		for &pixel in star {
			let share = pixel / sum;
			shares += 1;
			quarters += usize::from(((share * 4.0).round() / 4.0 - share).abs() < 0.03);
		}
	}
	assert!(shares > 150 && quarters as f32 > 0.95 * shares as f32, "{quarters} of {shares} pixels hold a quarter's multiple of their star");
	values.sort_by(f32::total_cmp);
	let median = values[values.len() / 2];
	assert!((0.38..0.50).contains(&median), "median star value {median}");
}

/// A third of a client's stars take a brightness and colour anew at each of its redraws, STAR_TWINKLE_SECONDS
/// apart, the rest hold still; none by day (0.747 in the sim: 261 of 779 stars changed at each redraw, the same
/// ones, every 0.80-0.83 s; at 17 o'clock none in 120 frames).
#[test]
fn a_third_of_the_stars_twinkle_at_each_redraw() {
	let sky = SkyTest::new();
	let black = sky.image("black", 4, 4, &[[0, 0, 0]; 16]);
	let size = 256usize;
	let at = |time: f32, clock_time: f32| -> Vec<f32> {
		let mut scene = night(black.clone(), 5000, clock_time);
		scene.time = time;
		stars(&sky.shown(&scene, [0.0, 100.0, 0.01], 90.0, size as u32), size).iter().map(|star| star.iter().sum()).collect()
	};
	let first = at(0.0, 0.0);
	assert_eq!(at(0.5, 0.0), first, "within one redraw nothing changes");
	let next = at(0.9, 0.0);
	assert_eq!(next.len(), first.len(), "the stars stay where they are");
	let changed = first.iter().zip(&next).filter(|(a, b)| a != b).count();
	let share = changed as f32 / first.len() as f32;
	assert!((0.25..0.45).contains(&share), "{changed} of {} stars changed at the redraw", first.len());
	let again = at(1.7, 0.0);
	let both = first.iter().zip(&next).zip(&again).filter(|((a, b), c)| a != b && b != c).count();
	assert!(both as f32 > 0.8 * changed as f32, "the same stars twinkle at the next redraw: {both} of {changed}");
	assert_eq!(at(0.9, 17.0), at(0.0, 17.0), "none twinkle in the day's hours");
}

/// A client stretches every skybox image over its face, whatever its size, and samples it bilinearly on its stored
/// values (fixtures/sky-images.luau "faces": a 2 x 7 image within 0.14 of 255 of that in its scene target), as it
/// does a square one: the front image's middle column the mean of its two columns' values, not of their light.
#[test]
fn a_skybox_image_that_is_not_square_is_stretched_over_its_face() {
	let sky = SkyTest::new();
	let texels: Vec<[u8; 3]> = (0..14).map(|index| {
		let (x, y) = (index % 2, index / 2);
		[if x == 0 { 0 } else { 255 }, (20 + 35 * y) as u8, 120]
	}).collect();
	let image = sky.image("tall", 2, 7, &texels);
	let size = 70u32;
	let pixels = sky.shown(&night(image, 0, 12.0), [0.0, 0.0, -1.0], 90.0, size);
	// looking along -Z through 90 degrees the front image fills the view: pixel (x, y) samples it at
	// ((x + 0.5) / size, (y + 0.5) / size)
	for (x, y) in [(5u32, 5u32), (35, 35), (20, 50), (60, 12), (34, 64)] {
		let (u, v) = ((x as f32 + 0.5) / size as f32, (y as f32 + 0.5) / size as f32);
		let column = (u * 2.0 - 0.5).clamp(0.0, 1.0);
		let row = (v * 7.0 - 0.5).clamp(0.0, 6.0);
		let expected = [column * 255.0, 20.0 + 35.0 * row];
		let shown = pixels[(y * size + x) as usize];
		assert!((shown[0] as f32 - expected[0]).abs() <= 2.0 && (shown[1] as f32 - expected[1]).abs() <= 2.0, "pixel ({x}, {y}): {shown:?}, expected {expected:?}");
	}
}
