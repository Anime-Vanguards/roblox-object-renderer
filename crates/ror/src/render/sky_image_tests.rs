//! Skybox images that are not square, against a Roblox 0.747 client's frames (fixtures/sky-images.luau; notes/render.md
//! "Sky"): a 2 x 7 image stretched over its faces.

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
		let state = std::env::temp_dir().join(format!("ror-sky-image-test-{}-{id}", std::process::id()));
		let content = state.join("content");
		std::fs::create_dir_all(content.join("textures")).unwrap();
		let gpu = crate::render::test_gpu();
		let assets = ror_assets::Assets::new(ror_assets::AssetConfig { offline: true, studio_content: Some(content.clone()), ..ror_assets::AssetConfig::new(&state) });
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
