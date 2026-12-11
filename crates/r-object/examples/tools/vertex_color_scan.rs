// Lists the MeshParts of model / place files whose meshes carry non-white vertex colours (with their
// material and whether they have a SurfaceAppearance or TextureID):
//   cargo run -p r-object --release --example tools -- vertex_color_scan <file> ...
pub fn main() -> anyhow::Result<()> {
	let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { repo_dir: Some(std::env::current_dir()?), ..r_object_assets::AssetConfig::new(r_object::output::state_dir()) });
	let (mut total, mut coloured) = (0usize, 0usize);
	for path in std::env::args().skip(1) {
		let document = r_object::scene::load::read_file(std::path::Path::new(&path))?;
		let scene = r_object::scene::extract::extract(&document);
		for part in &scene.parts {
			let r_object::scene::Geometry::MeshPart { mesh, .. } = &part.geometry else {
				continue;
			};
			total += 1;
			let Ok(fetched) = assets.fetch(mesh) else {
				continue;
			};
			let Ok(decoded) = r_object_mesh::decode_mesh(&fetched.bytes) else {
				continue;
			};
			let tinted = decoded.colors.iter().filter(|color| color[0] < 250 || color[1] < 250 || color[2] < 250).count();
			if tinted == 0 {
				continue;
			}
			coloured += 1;
			println!("{path}: {} material {} sa {} texture {} — {tinted} of {} vertices tinted", part.path, part.material, part.surface_appearance.is_some(), part.texture.is_some(), decoded.colors.len());
		}
	}
	println!("{coloured} of {total} MeshParts have tinted vertex colours");
	Ok(())
}
