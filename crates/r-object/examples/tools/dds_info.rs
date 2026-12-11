// Prints the format, size, levels and flags of images by content URI:
//   cargo run -p r-object --release --example tools -- dds_info <uri>...
pub fn main() -> anyhow::Result<()> {
	let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { repo_dir: Some(std::env::current_dir()?), ..r_object_assets::AssetConfig::new(r_object::output::state_dir()) });
	for uri in std::env::args().skip(1) {
		let fetched = assets.fetch(&uri).map_err(|error| anyhow::anyhow!("{uri}: {error}"))?;
		let image = r_object_image::decode(&fetched.bytes).map_err(|error| anyhow::anyhow!("{uri}: {error}"))?;
		println!("{uri}: {:?} {}x{} levels {} has_alpha {} dxt5nm {} srgb {:?}", image.format, image.width, image.height, image.levels.len(), image.has_alpha, image.dxt5nm, image.srgb);
	}
	Ok(())
}
