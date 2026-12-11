// Writes the composited textures (body colours and clothing) of every dressed character in a model,
// one PNG per distinct texture, named after the first body part using it:
//   cargo run -p r-object --release --example tools -- composite_atlas <model> <out dir>
pub fn main() -> anyhow::Result<()> {
	let mut args = std::env::args().skip(1);
	let input = args.next().expect("model file");
	let out = std::path::PathBuf::from(args.next().expect("out dir"));
	let document = r_object::scene::load::read_file(std::path::Path::new(&input))?;
	let scene = r_object::scene::extract::extract(&document);
	let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { repo_dir: Some(r_object::output::repo_dir()), ..r_object_assets::AssetConfig::new(r_object::output::state_dir()) });
	let mut seen = std::collections::HashSet::new();
	for part in &scene.parts {
		let Some(composite) = &part.composite else {
			continue;
		};
		if !seen.insert(r_object::render::composite::key(composite)) {
			continue;
		}
		let start = std::time::Instant::now();
		let canvas = r_object::render::composite::canvas(&assets, composite)?;
		let elapsed = start.elapsed().as_secs_f64() * 1000.0;
		let name: String = part.path.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
		let target = out.join(format!("{name}.png"));
		r_object::output::write_png(&target, canvas.width, canvas.height, &canvas.to_rgba8(), true)?;
		println!("{} {:?} {}x{} in {elapsed:.1} ms -> {}", part.path, composite.layout, canvas.width, canvas.height, target.display());
	}
	Ok(())
}
