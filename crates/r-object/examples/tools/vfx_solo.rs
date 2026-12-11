// Renders a model at a playback's moment once per group of its effects (emitters, trails and beams
// whose path starts with each prefix), to see which draws what:
//   cargo run -p r-object --release --example tools -- vfx_solo <model> <playback.json> <camera JSON> <out dir> <prefix>...
use std::sync::Arc;

pub fn main() -> anyhow::Result<()> {
	let mut args = std::env::args().skip(1);
	let model = args.next().expect("model");
	let playback: r_object::scene::Playback = serde_json::from_str(&std::fs::read_to_string(args.next().expect("playback"))?)?;
	let camera: r_object::render::camera::CameraSpec = serde_json::from_str(&args.next().expect("camera JSON"))?;
	let out = std::path::PathBuf::from(args.next().expect("out dir"));
	let prefixes: Vec<String> = args.collect();
	let mut document = r_object::scene::load::read_file(std::path::Path::new(&model))?;
	let resolved = playback.resolve(&document)?;
	resolved.apply_state(&mut document)?;
	let mut scene = r_object::scene::extract::extract(&document);
	resolved.apply_history(&document, &mut scene);
	let gpu = Arc::new(r_object::render::gpu::Gpu::new()?);
	let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { repo_dir: Some(r_object::output::repo_dir()), ..r_object_assets::AssetConfig::new(r_object::output::state_dir()) });
	let renderer = r_object::render::Renderer::new(gpu, assets)?;
	let request = r_object::render::ViewRequest { width: 822, height: 558, camera, ..Default::default() };
	for prefix in prefixes.iter().map(String::as_str).chain(["all"]) {
		let mut solo = scene.clone();
		if prefix != "all" {
			solo.particles.retain(|emitter| emitter.path.starts_with(prefix));
			solo.trails.retain(|trail| trail.path.starts_with(prefix));
			solo.beams.retain(|beam| beam.path.starts_with(prefix));
		}
		let (images, _) = renderer.render(&solo, std::slice::from_ref(&request))?;
		let image = images.into_iter().next().expect("image");
		let name: String = prefix.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
		r_object::output::write_png(&out.join(format!("{name}.png")), image.width, image.height, &image.rgba, true)?;
		println!("{prefix}: {} emitters, {} trails, {} beams", solo.particles.len(), solo.trails.len(), solo.beams.len());
	}
	Ok(())
}
