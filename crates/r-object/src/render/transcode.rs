//! Roblox's KTX2 texture transcodes (notes/image.md "Texture transcodes"): Studio draws image and
//! TexturePack assets from them, BC1 / BC3 with Roblox's own mips, never from the uploaded PNG. They
//! upload as they are (BC on devices with BC, else expanded to RGBA8).
//!
//! - An image asset (a SurfaceAppearance map without a TexturePack, a MeshPart texture, a decal, a
//!   beam or particle texture): its `Image` transcode, the uploaded texels (`colorSpace = Linear`)
//!   with mips box-filtered on them.
//! - A SurfaceAppearance with a TexturePack: the pack's three layers, colour (`Gamma2RGB`: the texels
//!   hold the square root of the linear colour, so the shader squares them), normal (DXT5nm) and
//!   metalness / roughness (red / green of one texture).
//! - The built-in materials' packs and MaterialVariant TexturePacks: the same three layers, the third
//!   with the emissive mask in blue (notes/materials.md "Transcodes").

use anyhow::{Result, anyhow};
use r_object_assets::{Transcode, TranscodeTarget, TranscodeVersion};

use super::texels::TextureUse;
use super::{MaterialKey, Renderer};
use crate::scene::{Geometry, Scene};

/// Material texture keys of a TexturePack's layers: `r-object-transcode:<layer>@<version>:<pack URI>`, a
/// phone's `r-object-transcode:<layer>@phone@<version>:<pack URI>`.
const LAYER_PREFIX: &str = "r-object-transcode:";
const PHONE: &str = "@phone";

/// `R_OBJECT_TRANSCODE_VERSION`: the version of the transcodes drawn (`8` or `7rdo`; unset, r-object-assets'
/// default, [`TranscodeVersion`]), as r-object's asset fetching asks for them (`output::asset_config`).
pub fn transcode_version() -> TranscodeVersion {
	static VERSION: std::sync::OnceLock<TranscodeVersion> = std::sync::OnceLock::new();
	*VERSION.get_or_init(|| match std::env::var("R_OBJECT_TRANSCODE_VERSION").map(|value| value.trim().to_ascii_lowercase()) {
		Ok(value) if value == "8" => TranscodeVersion::V8,
		Ok(value) if value == "7rdo" => TranscodeVersion::V7rdo,
		_ => TranscodeVersion::default(),
	})
}

/// `R_OBJECT_MESH_LODS=0`: meshes drawn from their uploads, not from the level-of-detail representation
/// Roblox clients draw (its chain of levels: notes/assets.md "Mesh levels of detail"), as r-object's asset
/// fetching asks for them (`output::asset_config`).
pub fn mesh_lods() -> bool {
	static LODS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
	*LODS.get_or_init(|| std::env::var("R_OBJECT_MESH_LODS").map_or(true, |value| value.trim() != "0"))
}

/// `R_OBJECT_TRANSCODES`: unset, the transcodes a desktop draws; `0` the uploaded images instead (the path
/// before transcodes, for comparisons); `phone` the transcodes a phone draws (ETC2, decoded on the CPU).
fn setting() -> Option<TranscodeTarget> {
	static SETTING: std::sync::OnceLock<Option<TranscodeTarget>> = std::sync::OnceLock::new();
	*SETTING.get_or_init(|| match std::env::var("R_OBJECT_TRANSCODES").map(|value| value.trim().to_ascii_lowercase()) {
		Ok(value) if value == "0" => None,
		Ok(value) if value == "phone" => Some(TranscodeTarget::Phone),
		_ => Some(TranscodeTarget::Desktop),
	})
}

/// Whether transcodes are drawn at all (`R_OBJECT_TRANSCODES=0`: no).
pub(super) fn enabled() -> bool {
	setting().is_some()
}

/// The GPU formats the transcodes drawn are made for (`R_OBJECT_TRANSCODES=phone`: a phone's ETC2), as
/// r-object's asset fetching asks for them (`output::asset_config`).
pub fn transcode_target() -> TranscodeTarget {
	setting().unwrap_or_default()
}

fn layer_name(layer: Transcode) -> &'static str {
	match layer {
		Transcode::Image => "image",
		Transcode::PackColor => "color",
		Transcode::PackNormal => "normal",
		Transcode::PackMetalnessRoughness => "mr",
	}
}

/// The material texture key of a TexturePack's layer (a phone's and each version's apart: their
/// texture files differ).
pub(super) fn layer_key(layer: Transcode, pack: &str) -> String {
	let phone = if transcode_target() == TranscodeTarget::Phone { PHONE } else { "" };
	format!("{LAYER_PREFIX}{}{phone}@{}:{pack}", layer_name(layer), transcode_version().name())
}

/// Why `asset`'s upload is drawn in place of its image transcode, which failed with `error`, as a
/// render reports it in `missing`; `None` when the asset has no transcode (its upload is what Roblox
/// draws).
pub(super) fn stand_in_reason(asset: &str, error: &anyhow::Error) -> Option<String> {
	let why = match error.downcast_ref::<r_object_assets::AssetError>() {
		Some(r_object_assets::AssetError::NoTranscode(_)) => return None,
		Some(r_object_assets::AssetError::Http { status: 406, .. }) => "Roblox is still making its texture transcode (HTTP 406)".to_string(),
		Some(r_object_assets::AssetError::Offline { .. }) => "its texture transcode is not cached (offline)".to_string(),
		_ => format!("its texture transcode did not load ({error:#})"),
	};
	Some(format!("{asset}: {why}; drew the uploaded image instead"))
}

/// Why a MaterialVariant map's 1024² download is drawn in place of its full-size upload, which
/// failed with `error` ([`Renderer::map_upload`]), as a render reports it in `missing`; `None` where
/// the map has no upload apart from that download (404: uploaded at 1024² or less).
pub(super) fn map_stand_in_reason(map: &str, error: &r_object_assets::AssetError) -> Option<String> {
	let why = match error {
		r_object_assets::AssetError::NotFound(_) => return None,
		r_object_assets::AssetError::Offline { .. } => "its full-size upload is not cached (offline)".to_string(),
		error => format!("its full-size upload did not load ({error})"),
	};
	Some(format!("{map}: {why}; drew its 1024² download instead"))
}

/// The texture key of an image asset drawn as Studio draws it: its `Image` transcode (the upload
/// when it has none, `Renderer::load_texture`); other content as is. For SurfaceAppearance maps
/// without a TexturePack, MeshPart / SpecialMesh textures, decals, beams and particles: after their
/// captures Roblox's HTTP cache holds the transcode's packs and not the upload (a character's decal,
/// another's TextureID, a beam's and a particle's textures; the face of `texture-decode`'s
/// SurfaceAppearances all five packs). Not for MaterialVariant maps (notes/materials.md
/// "Transcodes") nor clothing templates (their uploads are cached instead).
pub(super) fn image_key(uri: &str) -> String {
	let asset = matches!(r_object_assets::ContentId::parse(uri), Ok(r_object_assets::ContentId::Asset { .. }));
	if asset && enabled() { layer_key(Transcode::Image, uri) } else { uri.to_string() }
}

/// (layer, pack URI) of a [`layer_key`] (or a [`first_pack_key`]: the image layer).
pub(super) fn parse_layer_key(key: &str) -> Option<(Transcode, &str)> {
	let (name, pack) = key.strip_prefix(LAYER_PREFIX)?.split_once(':')?;
	// the layer, before its target and version
	let name = name.split_once('@').map_or(name, |(name, _)| name);
	if name == FIRST_PACK {
		return Some((Transcode::Image, pack));
	}
	let layer = [Transcode::Image, Transcode::PackColor, Transcode::PackNormal, Transcode::PackMetalnessRoughness].into_iter().find(|&layer| layer_name(layer) == name)?;
	Some((layer, pack))
}

/// The layer name of a [`first_pack_key`].
const FIRST_PACK: &str = "image-first";

/// The layer name of a [`map_key`].
const MAP: &str = "map";

/// The layer name of a [`colour_map_key`].
const COLOUR_MAP: &str = "map-colour";

/// The texture key of a MaterialVariant's map that no pack lists, drawn as the pack a Roblox client
/// makes of it, from the map's full-size upload ([`Renderer::map_upload`]): `r-object-transcode:map:<map
/// URI>`. Other content (not an asset id), and every map with transcodes off, as is.
pub(super) fn map_key(uri: &str) -> String {
	let asset = matches!(r_object_assets::ContentId::parse(uri), Ok(r_object_assets::ContentId::Asset { .. }));
	if asset && enabled() { format!("{LAYER_PREFIX}{MAP}:{uri}") } else { uri.to_string() }
}

/// [`map_key`] of a variant's ColorMap: `r-object-transcode:map-colour:<map URI>`, the colour layer of the
/// pack a client makes, which holds the square root of linear light (gamma 2, as a published pack's
/// colour layer) as BC3 (render::texels); other content, and every map with transcodes off, as is.
pub(super) fn colour_map_key(uri: &str) -> String {
	let asset = matches!(r_object_assets::ContentId::parse(uri), Ok(r_object_assets::ContentId::Asset { .. }));
	if asset && enabled() { format!("{LAYER_PREFIX}{COLOUR_MAP}:{uri}") } else { uri.to_string() }
}

/// The map URI of a [`map_key`] or [`colour_map_key`], and whether it is the colour map's.
pub(super) fn parse_map_key(key: &str) -> Option<(&str, bool)> {
	let layer = key.strip_prefix(LAYER_PREFIX)?;
	match layer.strip_prefix(COLOUR_MAP) {
		Some(rest) => rest.strip_prefix(':').map(|uri| (uri, true)),
		None => layer.strip_prefix(MAP)?.strip_prefix(':').map(|uri| (uri, false)),
	}
}

/// The asset a texture key draws: a transcode layer's or a [`map_key`]'s, else the key itself.
pub(super) fn key_source(key: &str) -> &str {
	parse_layer_key(key).map(|(_, asset)| asset).or_else(|| parse_map_key(key).map(|(map, _)| map)).unwrap_or(key)
}

/// The texture key of an image asset's transcode drawn from its first pack alone (32 x 32 and its
/// mips), as a Roblox client draws a texture whose larger packs it has not streamed in yet
/// (scene::Playback::texture_streaming); other content as [`image_key`] keys it.
pub(super) fn first_pack_key(uri: &str) -> String {
	let asset = matches!(r_object_assets::ContentId::parse(uri), Ok(r_object_assets::ContentId::Asset { .. }));
	if !(asset && enabled()) {
		return uri.to_string();
	}
	let phone = if transcode_target() == TranscodeTarget::Phone { PHONE } else { "" };
	format!("{LAYER_PREFIX}{FIRST_PACK}{phone}@{}:{uri}", transcode_version().name())
}

/// Whether a texture key draws its transcode's first pack alone ([`first_pack_key`]).
pub(super) fn is_first_pack(key: &str) -> bool {
	key.strip_prefix(LAYER_PREFIX).and_then(|rest| rest.split_once(':')).is_some_and(|(name, _)| name.split_once('@').map_or(name, |(name, _)| name) == FIRST_PACK)
}

/// The texture key a particle emitter's texture is drawn with: its first pack's while a client streams
/// it in ([`first_pack_key`]), else [`image_key`]'s.
pub(super) fn emitter_key(emitter: &crate::scene::particles::ParticleEmitter) -> Option<String> {
	emitter.texture.as_deref().map(|uri| if emitter.first_pack { first_pack_key(uri) } else { image_key(uri) })
}

/// Everything drawing `scene` downloads: meshes and unions, SurfaceAppearance TexturePacks (their
/// description and transcoded layers) or maps, textures, decals, clothing templates, the built-in
/// materials' packs (or the public maps standing in for a private one), particle, beam and trail
/// textures, as [`r_object_assets::Assets::warm`] takes them, to fetch ahead of a render. Studio's own
/// content and local files are left out.
pub fn downloads(scene: &Scene) -> Vec<r_object_assets::Download> {
	use r_object_assets::Download;
	let mut out: Vec<Download> = Vec::new();
	// an image drawn as its transcode (or, without one, its upload)
	let image = |uri: &str, out: &mut Vec<Download>| {
		if matches!(r_object_assets::ContentId::parse(uri), Ok(r_object_assets::ContentId::Asset { .. })) {
			out.push(if enabled() { Download::Transcode(uri.to_string(), Transcode::Image) } else { Download::Asset(uri.to_string()) });
		}
	};
	for part in &scene.parts {
		match &part.geometry {
			// as Roblox clients draw them, with the levels Roblox made (Renderer::load_mesh)
			Geometry::MeshPart { mesh, .. } => out.push(Download::Mesh(mesh.clone())),
			Geometry::Special { mesh: Some(mesh), .. } => out.push(Download::Mesh(mesh.clone())),
			Geometry::Union { asset: Some(asset), .. } => out.push(Download::Asset(asset.clone())),
			_ => {}
		}
		if let Some(appearance) = &part.surface_appearance {
			match appearance.texture_pack.as_ref().filter(|_| enabled()) {
				// the pack's layers are drawn (Renderer::pack_layers)
				Some(pack) => {
					out.push(Download::Asset(pack.clone()));
					for layer in [Transcode::PackColor, Transcode::PackNormal, Transcode::PackMetalnessRoughness] {
						out.push(Download::Transcode(pack.clone(), layer));
					}
				}
				None => {
					for map in [&appearance.color_map, &appearance.normal_map, &appearance.metalness_map, &appearance.roughness_map, &appearance.emissive_mask].into_iter().flatten() {
						image(map, &mut out);
					}
				}
			}
		}
		if let Some(texture) = &part.texture {
			image(texture, &mut out);
		}
		for decal in &part.decals {
			image(&decal.texture, &mut out);
		}
		if let Some(composite) = &part.composite {
			for layer in composite.layers() {
				out.push(Download::Asset(layer.image.clone()));
			}
		}
		// a plain part's built-in material: its pack's description and layers, and the public maps a
		// private pack lists (shared by every scene: fetched once)
		let plain = part.surface_appearance.is_none() && part.texture.is_none() && part.composite.is_none() && !matches!(part.geometry, Geometry::Special { .. });
		if let Some(textures) = super::materials::built_in_textures(part.material, scene.materials.use_2022).filter(|_| plain) {
			let pack = format!("rbxassetid://{}", textures.pack);
			if enabled() {
				for layer in [Transcode::PackColor, Transcode::PackNormal, Transcode::PackMetalnessRoughness] {
					out.push(Download::Transcode(pack.clone(), layer));
				}
			}
			for map in super::materials::public_maps(textures.pack).into_iter().flatten().flatten() {
				out.push(Download::Asset(format!("rbxassetid://{map}")));
			}
			out.push(Download::Asset(pack));
		}
	}
	let effects = scene.particles.iter().map(|emitter| &emitter.texture).chain(scene.beams.iter().map(|beam| &beam.texture)).chain(scene.trails.iter().map(|trail| &trail.texture));
	for texture in effects.flatten() {
		image(texture, &mut out);
	}
	for texture in scene.particles.iter().flat_map(|emitter| {
		let (detail, warp) = emitter.layer_textures();
		detail.into_iter().chain(warp)
	}) {
		image(texture, &mut out);
	}
	let mut seen = std::collections::HashSet::new();
	out.retain(|download| seen.insert(download.clone()));
	out
}

/// How many packs a transcode's pack 0 lists (0 for a file without a pack table), for
/// [`r_object_assets::Assets::warm`].
pub fn transcode_packs(pack0: &[u8]) -> u32 {
	r_object_image::decode(pack0).map(|image| r_object_image::ktx2_pack_table(&image).len() as u32).unwrap_or(0)
}

impl Renderer {
	/// The upload a MaterialVariant's map that no pack lists is drawn from, as a Roblox client makes
	/// the variant's pack: the map's full-size upload (the `Original` representation, up to 4096²),
	/// whose levels it builds itself (render::texels), where assetdelivery's default download is a
	/// 1024² resize of it. A client's GPU holds 4096 x 4096 layers with 13 levels for such a variant's
	/// 4096² maps; its colour layer is the full-size upload's texels (as the square root of linear
	/// light) within 0.1 of 255 on average, its 1024² level 2.96 rms from the full-size upload's
	/// levels against 5.07 from the default download (notes/materials.md "MaterialVariant"). A map
	/// uploaded at 1024² or less: its default download, which is its upload. With why, where the full
	/// size is not to be had now (not cached offline, refused, being made): the default download stands
	/// in, reported and not kept.
	pub(super) fn map_upload(&self, uri: &str) -> Result<(std::sync::Arc<r_object_assets::Fetched>, Option<String>)> {
		let stand_in = match self.assets.fetch_original(uri) {
			Ok(fetched) => return Ok((fetched, None)),
			Err(error) => map_stand_in_reason(uri, &error),
		};
		let fetched = self.assets.fetch(uri).map_err(|error| anyhow!("{error}"))?;
		Ok((fetched, stand_in))
	}

	/// An asset's transcode as one image with the whole mip chain: pack 0, then the packs it lists
	/// (fetched side by side on threads of their own: this runs inside the texture cache's one-time
	/// load, where a rayon worker could steal a render task waiting on that same load), joined.
	/// Errors when the asset has none (not an asset id, not an image, still being made).
	/// With `first_only`, its first pack alone (a client streaming the rest in: [`first_pack_key`]).
	/// With the image, whether every pack is of the version asked for: `false` where an older one stood
	/// in for any ([`r_object_assets::Assets::fetch_transcode`]), which is drawn but never kept (render::texels).
	pub(super) fn transcode_chain(&self, uri: &str, transcode: Transcode, first_only: bool) -> Result<(r_object_image::Image, bool)> {
		let wanted = self.assets.config().transcode_version;
		let older = std::sync::atomic::AtomicBool::new(false);
		let decode = |pack: u32| -> Result<r_object_image::Image> {
			// the asset error kept as it is: whether the upload stands in for it (stand_in_reason)
			let (fetched, version) = self.assets.fetch_transcode_versioned(uri, transcode, pack).map_err(anyhow::Error::new)?;
			if version != wanted {
				older.store(true, std::sync::atomic::Ordering::Relaxed);
			}
			r_object_image::decode(&fetched.bytes).map_err(|error| anyhow!("{uri}: transcode pack {pack}: {error}"))
		};
		let first = decode(0)?;
		let packs = r_object_image::ktx2_pack_table(&first).len() as u32;
		let mut image = if packs == 0 || first_only {
			first
		} else {
			let rest = std::thread::scope(|scope| {
				let handles: Vec<_> = (1..packs).map(|pack| scope.spawn(move || decode(pack))).collect();
				handles.into_iter().map(|handle| handle.join().unwrap_or_else(|_| Err(anyhow!("{uri}: transcode fetch panicked")))).collect::<Result<Vec<_>>>()
			})?;
			r_object_image::join_packs(std::iter::once(first).chain(rest).collect()).map_err(|error| anyhow!("{uri}: transcode: {error}"))?
		};
		// an image transcode is BC3 only for an image with alpha, never a DXT5nm normal map (those come
		// as BC1 RGB): a texture whose blocks are all full red without blue only looks like one
		if transcode == Transcode::Image && image.dxt5nm {
			image.dxt5nm = false;
			image.has_alpha = image.meta("avgAlpha").and_then(|alpha| alpha.trim().parse::<u32>().ok()).is_none_or(|alpha| alpha < 255);
		}
		Ok((image, !older.load(std::sync::atomic::Ordering::Relaxed)))
	}

	/// A SurfaceAppearance TexturePack's three transcoded layers as material textures (metalness and
	/// roughness both the one layer, roughness read from green), when all of them load. Such a pack
	/// (`<usage>0</usage>`) always has all three: maps it lacks are 4 x 4 constants (a flat normal;
	/// metalness 0, roughness 127 / 255), which Studio draws (a ship close-up within 2 of 255 on
	/// 79.5 % of pixels with them, 77.5 % with the part material's metalness and roughness instead).
	/// None for the built-in materials' kind of pack (usage 3, [`Renderer::material_layers`]), whose
	/// third layer differs.
	pub(super) fn pack_layers(&self, pack: &str, stand_ins: Option<&super::ClipStandIns>) -> Option<MaterialKey> {
		if self.texture_pack(pack).is_ok_and(|xml| xml.usage != 0) {
			return None;
		}
		let color = layer_key(Transcode::PackColor, pack);
		let normal = layer_key(Transcode::PackNormal, pack);
		let mr = layer_key(Transcode::PackMetalnessRoughness, pack);
		let loaded = [(&color, TextureUse::Color), (&normal, TextureUse::Normal), (&mr, TextureUse::Scalar)].into_iter().all(|(key, usage)| self.load_texture_in(key, usage, stand_ins).is_ok());
		loaded.then(|| MaterialKey { color: Some(color), normal: Some(normal), metalness: Some(mr.clone()), roughness: Some(mr), emissive: None, clamped: false })
	}

	/// Why a SurfaceAppearance TexturePack's layers did not load ([`Renderer::pack_layers`] none: still
	/// being made, not cached offline, refused), as a render reports it; its maps are drawn instead.
	/// None for the built-in materials' kind of pack, and when they load.
	pub(super) fn pack_layers_missing(&self, pack: &str, stand_ins: Option<&super::ClipStandIns>) -> Option<String> {
		if self.texture_pack(pack).is_ok_and(|xml| xml.usage != 0) {
			return None;
		}
		let error = [(Transcode::PackColor, TextureUse::Color), (Transcode::PackNormal, TextureUse::Normal), (Transcode::PackMetalnessRoughness, TextureUse::Scalar)]
			.into_iter()
			.find_map(|(layer, usage)| self.load_texture_in(&layer_key(layer, pack), usage, stand_ins).err())?;
		Some(format!("{pack}: its TexturePack's layers did not load ({error:#}); drew its maps instead"))
	}

	/// A material's pack (a built-in material's: `<usage>` 1 on the pre-2022 classic packs, 3 on the
	/// others; a MaterialVariant's TexturePack) as material textures from its transcoded layers:
	/// colour (gamma 2, with the colour map's alpha), normal (DXT5nm) and the third layer, metalness in
	/// red, roughness in green and the emissive mask in blue (usage 3: CrackedLava's, the emissive map's
	/// texels; the alpha is a height map parts do not show). Only the maps the pack lists: a pack
	/// without a colour map has a white 4 x 4 colour layer, one without a roughness map a green of 127,
	/// where the material's own values apply as with the PNGs. None unless every layer loads.
	pub(super) fn material_layers(&self, pack: &str, stand_ins: Option<&super::ClipStandIns>) -> Option<MaterialKey> {
		let xml = self.texture_pack(pack).ok()?;
		let third = layer_key(Transcode::PackMetalnessRoughness, pack);
		let listed = |map: &Option<String>| map.as_ref().map(|_| third.clone());
		let key = MaterialKey {
			color: xml.color.as_ref().map(|_| layer_key(Transcode::PackColor, pack)),
			normal: xml.normal.as_ref().map(|_| layer_key(Transcode::PackNormal, pack)),
			metalness: listed(&xml.metalness),
			roughness: listed(&xml.roughness),
			emissive: listed(&xml.emissive),
			clamped: false,
		};
		let loaded = key.textures().all(|(uri, usage)| self.load_texture_in(uri, usage, stand_ins).is_ok());
		loaded.then_some(key)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn only_a_transcode_to_be_had_later_makes_a_stand_in() {
		let uri = "rbxassetid://1";
		let error = |error: r_object_assets::AssetError| anyhow::Error::new(error);
		// no transcode at all: the upload is what Roblox draws
		assert_eq!(stand_in_reason(uri, &error(r_object_assets::AssetError::NoTranscode(uri.into()))), None);
		let being_made = stand_in_reason(uri, &error(r_object_assets::AssetError::Http { uri: uri.into(), status: 406, reason: None })).unwrap();
		assert_eq!(being_made, "rbxassetid://1: Roblox is still making its texture transcode (HTTP 406); drew the uploaded image instead");
		assert!(stand_in_reason(uri, &error(r_object_assets::AssetError::Offline { uri: uri.into() })).unwrap().contains("not cached (offline)"));
		assert!(stand_in_reason(uri, &error(r_object_assets::AssetError::Network { uri: uri.into(), detail: "timed out".into() })).unwrap().contains("timed out"));
	}

	#[test]
	fn map_keys_name_their_map_and_only_asset_ids() {
		if !enabled() {
			return;
		}
		let key = map_key("rbxassetid://75311569459836");
		assert_eq!(key, "r-object-transcode:map:rbxassetid://75311569459836");
		assert_eq!(parse_map_key(&key), Some(("rbxassetid://75311569459836", false)));
		let colour = colour_map_key("rbxassetid://75311569459836");
		assert_ne!(colour, key, "the colour map's layer is its own");
		assert_eq!(parse_map_key(&colour), Some(("rbxassetid://75311569459836", true)));
		assert_eq!(key_source(&colour), "rbxassetid://75311569459836");
		assert_eq!(colour_map_key("rbxasset://textures/x.png"), "rbxasset://textures/x.png");
		assert_eq!(parse_layer_key(&key), None, "not a transcode layer");
		assert_eq!(key_source(&key), "rbxassetid://75311569459836");
		assert_eq!(key_source(&layer_key(Transcode::PackColor, "rbxassetid://9")), "rbxassetid://9");
		assert_eq!(key_source("rbxassetid://9"), "rbxassetid://9");
		// local files and Studio's content as they are
		assert_eq!(map_key("rbxasset://textures/x.png"), "rbxasset://textures/x.png");
		assert_eq!(parse_map_key("rbxassetid://1"), None);
		let map = "rbxassetid://1";
		assert_eq!(map_stand_in_reason(map, &r_object_assets::AssetError::NotFound(map.into())), None, "uploaded at 1024² or less: the download is the upload");
		assert!(map_stand_in_reason(map, &r_object_assets::AssetError::Offline { uri: map.into() }).unwrap().contains("not cached (offline)"));
	}

	/// A MaterialVariant's map no pack lists draws its full-size upload (the `Original` representation),
	/// with r-object's levels below it, as a client makes the variant's pack; where that is not to be had now
	/// the 1024² download stands in, reported (and so never kept); the same asset drawn by its own URI
	/// (a private pack's public map) keeps its download.
	#[test]
	fn variant_maps_draw_their_full_size_upload() {
		if !enabled() {
			return;
		}
		let state = std::env::temp_dir().join(format!("r-object-variant-original-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&state);
		std::fs::create_dir_all(&state).unwrap();
		let config = r_object_assets::AssetConfig { offline: true, studio_content: Some(state.join("no-studio")), ..r_object_assets::AssetConfig::new(&state) };
		let renderer = super::super::Renderer::new(super::super::test_gpu(), r_object_assets::Assets::new(config)).expect("a renderer");
		// the asset cache's layout (r_object_assets: FNV-1a 128 of the key)
		let seed = |key: &str, size: u32, grey: u8| {
			let png = state.join(format!("{size}-{grey}.png"));
			crate::output::write_png(&png, size, size, &vec![grey; (size * size * 4) as usize], true).unwrap();
			let mut hash = 0x6c62272e07bb014262b821756295c58du128;
			for byte in key.as_bytes() {
				hash ^= *byte as u128;
				hash = hash.wrapping_mul(0x0000000001000000000000000000013b);
			}
			let hex = format!("{hash:032x}");
			let dir = state.join("assets").join(&hex[..2]);
			std::fs::create_dir_all(&dir).unwrap();
			let bytes = std::fs::read(&png).unwrap();
			std::fs::write(dir.join(format!("{hex}.bin")), &bytes).unwrap();
			std::fs::write(dir.join(format!("{hex}.json")), serde_json::json!({"uri": key, "fetched_at": 1, "source_host": "test", "size": bytes.len(), "kind": "png"}).to_string()).unwrap();
		};
		let (full, only) = ("rbxassetid://8181818", "rbxassetid://8282828");
		seed(full, 4, 100);
		seed(&format!("{full}#Original"), 16, 200);
		seed(only, 4, 100);
		// a ColorMap kept as the client's pack keeps its colour: the square root of linear light (grey 200:
		// linear 0.578, stored 194), BC3 where the device takes BC
		let colour = if renderer.gpu.supports_bc() { r_object_image::PixelFormat::Bc3 } else { r_object_image::PixelFormat::Rgba8 };
		let (image, stand_in) = renderer.texture_image(&colour_map_key(full), TextureUse::Color).expect("the full-size upload").into_parts();
		assert_eq!((image.width, image.levels.len(), image.format, stand_in), (16, 5, colour, None));
		assert!((r_object_image::to_rgba8(&image).levels[0][0] as i32 - 194).abs() <= 1);
		// another map (an EmissiveMask) keeps its stored values, uncompressed
		let (image, stand_in) = renderer.texture_image(&map_key(full), TextureUse::Color).expect("the full-size upload").into_parts();
		assert_eq!((image.width, image.levels.len(), image.format, stand_in), (16, 5, r_object_image::PixelFormat::Rgba8, None));
		assert_eq!(image.levels[0][0], 200);
		let (image, stand_in) = renderer.texture_image(&colour_map_key(only), TextureUse::Color).expect("the download").into_parts();
		assert_eq!((image.width, image.format), (4, colour));
		assert!(stand_in.is_some_and(|why| why.starts_with(only) && why.contains("not cached (offline)")));
		let (image, stand_in) = renderer.texture_image(full, TextureUse::Color).expect("the download").into_parts();
		assert_eq!((image.width, image.format, stand_in), (4, r_object_image::PixelFormat::Rgba8, None), "by its own URI: the download, RGBA8");
		drop(renderer);
		let _ = std::fs::remove_dir_all(&state);
	}

	/// A particle's detail and warp download ahead with its texture, as the images `Renderer::particle_groups_with`
	/// loads them as
	#[test]
	fn particle_layers_download_ahead() {
		use crate::scene::build::{ModelBuilder, PartSpec};
		use rbx_dom_weak::InstanceBuilder;
		use rbx_dom_weak::types::{Content, ContentId};
		let mut model = ModelBuilder::new("Layers");
		let part = model.part(&PartSpec { name: "Emitter".into(), ..Default::default() });
		let emitter = InstanceBuilder::new("ParticleEmitter")
			.with_property("Texture", ContentId::from("rbxassetid://10"))
			.with_property("DetailEnabled", true)
			.with_property("DetailContent", Content::from_uri("rbxassetid://11"))
			.with_property("WarpEnabled", true)
			.with_property("WarpContent", Content::from_uri("rbxassetid://12"));
		model.child(part, emitter);
		let downloads = downloads(&crate::scene::extract::extract(&model.into_document()));
		let image = |uri: &str| if enabled() { r_object_assets::Download::Transcode(uri.into(), Transcode::Image) } else { r_object_assets::Download::Asset(uri.into()) };
		for uri in ["rbxassetid://10", "rbxassetid://11", "rbxassetid://12"] {
			assert!(downloads.contains(&image(uri)), "{uri}: {downloads:?}");
		}
	}

	#[test]
	fn layer_keys_round_trip() {
		// a phone's layers' keys (R_OBJECT_TRANSCODES=phone) read the same
		assert_eq!(parse_layer_key("r-object-transcode:normal@phone:rbxassetid://1"), Some((Transcode::PackNormal, "rbxassetid://1")));
		for layer in [Transcode::Image, Transcode::PackColor, Transcode::PackNormal, Transcode::PackMetalnessRoughness] {
			let key = layer_key(layer, "rbxassetid://123456789");
			assert_eq!(parse_layer_key(&key), Some((layer, "rbxassetid://123456789")));
		}
		assert_eq!(parse_layer_key("rbxassetid://1"), None);
		// a texture streaming in: its own key (its own texture file), the image layer of the same asset
		if enabled() {
			let first = first_pack_key("rbxassetid://123456789");
			assert_ne!(first, image_key("rbxassetid://123456789"));
			assert_eq!(parse_layer_key(&first), Some((Transcode::Image, "rbxassetid://123456789")));
			assert!(is_first_pack(&first) && !is_first_pack(&image_key("rbxassetid://123456789")) && !is_first_pack("rbxassetid://1"));
		}
		assert_eq!(first_pack_key("rbxasset://textures/face.png"), "rbxasset://textures/face.png", "not an asset: as image_key keys it");
		assert_eq!(parse_layer_key("r-object-transcode:other:rbxassetid://1"), None);
		// image keys only for asset ids
		assert_eq!(image_key("rbxasset://textures/face.png"), "rbxasset://textures/face.png");
		if enabled() {
			assert_eq!(parse_layer_key(&image_key("http://www.roblox.com/asset/?id=12224218")), Some((Transcode::Image, "http://www.roblox.com/asset/?id=12224218")));
		}
	}
}
