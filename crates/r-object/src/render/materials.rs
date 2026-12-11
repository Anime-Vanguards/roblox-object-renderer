//! Roblox materials → shading parameters and textures.
//!
//! The values are first estimates unless notes/render.md or notes/materials.md record how they were
//! measured against Studio captures.

/// Shading models (mirrors `SHADING_*` in shaders/common.wgsl).
pub const SHADING_STANDARD: u32 = 0;
pub const SHADING_NEON: u32 = 1;
pub const SHADING_GLASS: u32 = 2;
pub const SHADING_FORCEFIELD: u32 = 3;
/// A Hinge's or Motor's pin and disc (`Renderer::push_joints`): their own light (shaders/mesh.wgsl).
pub const SHADING_JOINT: u32 = 5;
/// A constraint's pieces (`scene::constraints::is_piece`): a part's light without its specular, and none of the
/// ambient occlusion (shaders/mesh.wgsl).
pub const SHADING_ADORN: u32 = 6;

/// `Enum.Material` values.
pub const PLASTIC: u32 = 256;
pub const NEON: u32 = 288;

/// ForceField's radiance as a multiple of c² (c the part colour in 0..1): a client's own unit, light c²
/// (render/bloom.rs LIGHT_CAP over LIGHT_AT_CAP; notes/render.md "ForceField").
pub const FORCEFIELD_RADIANCE: f32 = 1.9375;

/// Studs per tile of the built-in materials' textures (material-swatches: every pattern repeats
/// every 8 studs).
pub const BUILT_IN_STUDS_PER_TILE: f32 = 8.0;

#[derive(Clone, Copy, Debug)]
pub struct MaterialParams {
	pub shading: u32,
	/// Used where the material's textures have no roughness map.
	pub roughness: f32,
	/// Used where the material's textures have no metalness map.
	pub metalness: f32,
	/// Emitted radiance as a multiple of the base colour.
	pub emissive: f32,
	/// Dielectric specular reflectance at normal incidence.
	pub f0: f32,
}

/// The sky specular, the metalness and a normal map's relief fade out with the view depth (shaders/mesh.wgsl
/// `specular_fade`), [level depth, metalness depth, level, metalness]: each linearly to none at its
/// depth in studs, from `level` (the sky specular's) and `metalness` (times the map's) at depth 0.
/// Read in a Roblox client's scene target (0.747): metals' F0 and their diffuse and the slope of one-direction normal
/// maps at 5 to 1150 studs, a white sky's reflection at 20, 300 and 900, are 1 - depth / 1200 of themselves, the
/// view's depth and not the distance (a 90-degree view 300 studs off).
pub const SPECULAR_FADE: [f32; 4] = [1200.0, 1200.0, 1.0, 1.0];

/// The sky specular's colour against the prefiltered sky's: none. Through the tone curve before the client's
/// (a toe of 0.00329) Studio's reflections read 1-1.2 % less blue than r-object's, and r-object took half (blue x 0.994);
/// through the client's curve every sky experiment scores higher without it (within 2 of 255: `ibl-walls` 98.36 →
/// 98.78 %, `ibl-panels` 89.29 → 89.62, `ibl-spheres` 97.98 → 98.02, `sky-reflection` 96.19 → 96.23; blue x 0.988
/// lost on all of them), the ship close-up 95.27 → 95.23 and the survey within 0.03; the client draws these
/// experiments as Studio did to the pixel (notes/render.md "Specular fade").
pub const SKY_SPECULAR_COLOUR: [f32; 3] = [1.0, 1.0, 1.0];

/// What a colour texture's white reflects, of a white part's (shaders/common.wgsl TEXTURE_ALBEDO_SCALE).
pub const TEXTURE_ALBEDO: f32 = 1.0 / 1.02367;

/// The roughness a Decal or Texture shines with, whatever its part's: a client's scene target, flat images of four
/// levels on SmoothPlastic under the sun, 0.2383 (shaders/mesh.wgsl `direct_light`'s law within 0.0002 of it).
pub const DECAL_ROUGHNESS: f32 = 0.2383;

/// A SurfaceAppearance's roughness where it has no roughness map: a TexturePack's 4 x 4 constant, and what a Roblox
/// client (0.747) draws, 127 and not 128 (balls beside uniform maps of both: notes/render.md "SurfaceAppearance").
pub const SA_DEFAULT_ROUGHNESS: f32 = 127.0 / 255.0;

/// A dielectric's specular reflectance at normal incidence (a client's scene target: 0.0400 at every roughness).
const F0: f32 = 0.04;

const fn standard(roughness: f32, metalness: f32) -> MaterialParams {
	MaterialParams { shading: SHADING_STANDARD, roughness, metalness, emissive: 0.0, f0: F0 }
}

/// Parameters of an `Enum.Material` value; unknown values shade as SmoothPlastic.
pub fn params(material: u32) -> MaterialParams {
	match material {
		// Plastic and SmoothPlastic: 153 and 102 of 255 (a client's scene target, black parts' lobes: 153.4 and 102.0)
		256 => standard(0.6, 0.0),
		272 => standard(0.4, 0.0),
		// Neon
		288 => MaterialParams { shading: SHADING_NEON, roughness: 1.0, metalness: 0.0, emissive: 1.0, f0: F0 },
		// Wood, WoodPlanks
		512 | 528 => standard(0.7, 0.0),
		// Marble
		784 => standard(0.35, 0.0),
		// CorrodedMetal
		1040 => standard(0.7, 0.8),
		// DiamondPlate
		1056 => standard(0.4, 1.0),
		// Foil (its pack has no roughness map): 0.45 catches the low sun's glints off its crumples
		// (metal-diffuse, the slab at EnvironmentSpecularScale 1: Studio 0.750, r-object 0.567 at 0.3,
		// 0.767 at 0.45, 0.993 at 0.6; at 0.5: 0.672 / 0.550 / 0.645); pre-2022 Foil in the client
		// alike (fixtures/sky-specular.luau: within 0.96-1.04 at 12, 48 and 200 studs). The 2022 pack's
		// lobe widens with the view depth instead (FOIL_LOBE)
		1072 => standard(0.45, 1.0),
		// Metal
		1088 => standard(0.35, 1.0),
		// Ice, Glacier
		1536 | 1552 => standard(0.2, 0.0),
		// Glass
		1568 => MaterialParams { shading: SHADING_GLASS, roughness: 0.05, metalness: 0.0, emissive: 0.0, f0: F0 },
		// ForceField: unlit, emissive is its radiance per c² (the shader's forcefield())
		1584 => MaterialParams { shading: SHADING_FORCEFIELD, roughness: 1.0, metalness: 0.0, emissive: FORCEFIELD_RADIANCE, f0: F0 },
		_ => standard(0.75, 0.0),
	}
}

/// The Organic pattern's noise frequency on MaterialVariants: noise uv per tile (organic-variant;
/// notes/materials.md "Organic pattern").
pub const VARIANT_ORGANIC_NOISE: f32 = 0.03;

/// The albedo (times the part colour, decoded) of a MaterialVariant a client cannot make a pack of, one with a map that
/// is a local `rbxasset://` file: its colour at half, squared (render::Renderer::part_material).
pub const VARIANT_UNLOADED_ALBEDO: f32 = 0.25;

/// A MaterialVariant's emission per unit of part colour (decoded), colour map, mask (as stored, not
/// squared), EmissiveTint (as stored) and EmissiveStrength: a white part with a uniform mask of 255 at
/// strength 1 emits 1.94 in darkness, 0.97 at strength 0.5, 0.506 and 0.299 of it with masks of 130
/// and 76; a gray (128) part 0.25 of it, a purple one its colour squared; a tint (1, 0.5, 0.25) as
/// stored; a colour map of 130 0.223 (variant-emission). The variant's AlphaMode changes nothing.
pub const VARIANT_EMISSION: f32 = 1.94;

/// A colour map's second, larger tiling, blended in with view depth.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FarTiling {
	/// Far tiles per near tile (0.25: four times larger).
	pub scale: f32,
	/// View depth (studs) where the far tiling has fully replaced the near one; the blend is linear
	/// from the camera.
	pub depth: f32,
}

/// The view depth where 2022 Granite's far tiling has taken over, and Fabric's, Salt's and Cobblestone's, pre-2022
/// Granite's, CorrodedMetal's and Salt's: in the engine (0.747; material-statistics "tiles", the near and far layers
/// fitted alike on its frames and on r-object's, the camera's focus on the slab) every one of them blends linearly from
/// the camera to 120-122 studs. The capture Studio (0.741) had pre-2022 Granite and CorrodedMetal at 115.
const FAR_DEPTH: f32 = 122.0;

/// A built-in material's textures: its texture pack (an asset id) and how it tiles.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BuiltInTextures {
	pub pack: &'static str,
	pub studs_per_tile: f32,
	/// The Organic pattern's noise frequency (noise uv per tile), when it tiles with it.
	pub organic: Option<f32>,
	/// The texture is a 4 x 4 atlas of quarter-tile cells; Studio's wang index picks the atlas cell
	/// of every quarter-tile cell of the surface (the pre-2022 packs with `<tiling>2</tiling>`).
	pub wang: bool,
	pub far: Option<FarTiling>,
	/// The normal map's far tiling: Foil's crumples, in both generations, blend into 4 x larger tiles with view depth
	/// ([`FOIL_FAR`], [`FOIL_PRE2022_FAR`]); no other pack's relief does.
	pub normal_far: Option<FarTiling>,
	/// Studio shifts the texture by a random offset per part (material-offsets: a new one each time
	/// the part is created), so no capture can be matched exactly; r-object derives one from the part.
	/// The Organic materials too (organic-anchor, organic-reset), and every pre-2022 pack but the
	/// newer materials'.
	pub random_offset: bool,
	/// Studio draws the pack without its colour map (DiamondPlate: its flat-lit swatch is uniform,
	/// std 0.0, and its sun-lit one is a white albedo's, while the pack's normal map matches), the
	/// part colour at [`untextured_level`].
	pub skip_color: bool,
	/// How strongly the pack's normal map tilts the surface (1: as stored), from `normal_falloff`'s view depth on.
	pub normal_strength: f32,
	/// (view depth in studs, power): nearer than that depth the strength grows as (depth / it) to the power (a
	/// negative one; 0: the same strength at every depth).
	pub normal_falloff: (f32, f32),
	/// A lobe widening with the view depth where the pack has no roughness map: (roughness at depth 0, the GGX
	/// width α = roughness²'s growth per stud of depth); growth 0: the material's roughness at every depth (2022
	/// Foil: FOIL_LOBE).
	pub lobe: (f32, f32),
	/// The normal map's two levels round the LOD mix linearly by its fraction, as a client reads Plastic's, not as
	/// Studio mixes the other maps (mesh.wgsl `studio_mips`).
	pub normal_linear: bool,
}

/// Plastic's normal map draws at half its relief, its two levels round the LOD mixed linearly
/// ([`BuiltInTextures::normal_linear`]), as the pre-2022 grain ([`DETAIL_PRE2022`]). The stored captures (Studio 0.741),
/// mean abs difference on the parts at 0.40 / 0.44 / 0.47 / 0.50 / 0.55 through Studio's narrowed mix of the other maps:
/// `meshpart-relief` (5-21 studs) 0.377 / 0.350 / 0.363 / 0.398 / 0.487, `surfaces` (40 studs) 0.319 / 0.290 / 0.273 /
/// 0.261 / 0.254 (no one strength serves both); mixed linearly 0.425 / 0.365 / 0.335 / 0.328 / 0.380 and 0.279 / 0.253 /
/// 0.241 / 0.235 / 0.245. (Every material's normal map mixed so instead: the Brick, Carpet and CeramicTiles swatches,
/// placed as r-object places them, 96-99 % within 2 of 255 -> 30-72 %.) Its pack's map is 9475362634 (0.38 of the steeper map
/// of the 4096 table's pack, 92358737762614, whose slopes are 1.15 x).
const PLASTIC_NORMAL_STRENGTH: f32 = 0.5;

/// Foil's crumples tilt about twice as far as its normal map says (its transcode is the PNG's), and more up close:
/// 2.0 from 40 studs of view depth on, nearer (depth / 40)^-0.15 times that (2.66 at 6 studs, 2.40 at 12, 2.16 at
/// 24). material-zoom's sun-lit slab (straight down from 6 to 96 studs) against Studio's, per band of the high-pass
/// (1.5-4 / 4-12 px): at a constant 2.0 1.27 / 1.37 at 6 studs, 1.21 / 1.24 at 12, 1.11 / 1.05 at 24, 0.95 / 0.85 at
/// 48, 0.97 / 1.05 at 96 (rms log 0.157); with the falloff 0.98 / 1.06, 1.04 / 1.06, 1.04 / 0.98, 0.95 / 0.85, 0.97 /
/// 1.05 (0.063). A falloff past 40 studs flattens 96 (1.20-1.34 x at (12, -0.15)). The swatch (59 studs), surfaces
/// (40) and metal-diffuse (200) keep 2.0. DiamondPlate's matches at 1 (0.99-1.07 from 6 to 48 studs).
const FOIL_NORMAL_STRENGTH: f32 = 2.0;
const FOIL_NORMAL_FALLOFF: (f32, f32) = (40.0, -0.15);

/// 2022 Glass barely shows its normal map: the sun-lit swatch's high-pass is 5.0 x Studio's at 1,
/// 1.10 at 0.1, 1.01 at 0.05 and 0.93 without (its colour map's own contrast); within 2 of 255 22 /
/// 82 / 87 / 89 % (material-swatches; surfaces' Glass block from 40 studs alike, 23 / 82 / 86 / 89 %).
const GLASS_NORMAL_STRENGTH: f32 = 0.05;

/// Pre-2022 Glass (its pack 7547304948 at 4 studs per tile) shows a tenth of its normal map's relief, as 2022
/// Glass shows little of its own: the sun-lit swatch's contrast 7.5 x Studio's at 1, 1.10 / 1.00 / 0.91 at 0.12
/// / 0.1 / 0.08 (material-swatches, the pre-2022 capture Studio), 0.98 and 1.02 at 12 and 120 studs
/// (material-depths); in the engine a PointLight's mirror image 1.5 studs over a Glass floor within 8 of 255 on
/// 91 % of pixels at 0.1, 74 % at 1 (materials-generation).
const GLASS_PRE2022_NORMAL_STRENGTH: f32 = 0.1;

/// Foil's normal map blends into 4 x larger tiles with view depth, linearly from the camera, as 2022 Granite's colour map
/// does: in a Roblox client (0.747; fixtures/material-statistics.luau, 600-stud slabs straight down from 12 to 300 studs
/// under a low sun, two sessions) 2022 Foil repeats every 32 studs from 200 studs out (its tile 8) and pre-2022 Foil
/// every 40 (its tile 10), where r-object repeated every 8 and 10 and showed 1.2-21 x less relief in the wider bands of the
/// high-pass. Fitted on r-object's renders against the client's, every band (finest, 1.5-4, 4-12, 12-40 px) at every depth:
/// 2022 Foil over 340 studs (rms log of client / r-object 1.16 -> 0.14 over 13 views; 320 / 360 studs 0.16 / 0.15), pre-2022
/// Foil over 300 (1.01 -> 0.017; 280 / 320 studs 0.041 / 0.049). The near law stays (`FOIL_NORMAL_FALLOFF`); a later
/// start, a finer level for the far tiles or its own strength fitted no better.
const FOIL_FAR: FarTiling = FarTiling { scale: 0.25, depth: 340.0 };
const FOIL_PRE2022_FAR: FarTiling = FarTiling { scale: 0.25, depth: 300.0 };

/// Materials whose texture Studio shifts by a random offset per part (material-offsets: Marble,
/// CrackedLava, Pavement, Pebble, Cobblestone, Salt, Glass, Fabric and Metal changed phase between
/// two captures of the same slabs, high-passed NCC -0.13-0.06 against 0.998-1.000 for Brick,
/// WoodPlanks and the 2023 materials, which keep the corner-origin phase; material-phase: Foil and
/// DiamondPlate on four 16- and 24-stud slabs, Foil, DiamondPlate and Fabric at a new offset on every
/// slab and load, Leather and Plaster at one). Granite shows one layer at an offset other than the
/// corner's (material-swatches), Organic materials one too (organic-reset).
const RANDOM_OFFSET: [u32; 12] = [784, 804, 832, 836, 864, 880, 1056, 1072, 1088, 1312, 1392, 1568];

/// 2022 Granite blends its colour map into 4 x larger tiles with view depth like the pre-2022 far
/// tilings (the 32-stud repeat of its 200-stud slab), at a quarter of the near tiling's offset (+
/// whole tiles). material-zoom (one slab, one offset, straight down from 12 to 96 studs): far weight
/// 0.11, 0.15, 0.20, 0.27, 0.38, 0.80 at 12, 17, 24, 34, 48, 96 studs, depth / weight 110-127, D = 122
/// through the origin; the swatch 0.43-0.46 at 59 (material-swatches), 0.98 at 236 (organic-builtin).
/// The engine agrees (material-statistics "tiles", a 600-stud slab from 6 to 300 studs: the far weight
/// fitted alike on its frames and r-object's within 0.01, contrast within 2 %).
const GRANITE_FAR: FarTiling = FarTiling { scale: 0.25, depth: FAR_DEPTH };

/// 2022 Fabric, Salt and Cobblestone blend their colour map into 1 / 0.6 times larger tiles (13.3 studs) with view
/// depth, over Granite's depth: material-swatches' straight-down swatches (59 studs) are an even mix of the map at 8
/// and at 13.3 studs per tile (Salt 0.50 / 0.50, fit r 0.88; Cobblestone 0.49 / 0.51, r 0.91; one tiling r 0.59 /
/// 0.61), the larger at 0.6 times the near tiling's coordinate (its offset predicted from the near one's within 0.002
/// tiles), no other tile size or turn fitting; that even mix is why r-object's single tiling had 1.25-1.41 x Studio's
/// contrast. In the engine (material-statistics "tiles", 600-stud slabs straight down) Salt's and Cobblestone's far
/// weight is 0.10-0.11 / 0.20-0.21 / 0.43-0.44 / 0.83 at 12 / 24 / 48 / 96 studs and whole from 150, as 2022
/// Granite's (0.09 / 0.21 / 0.43 / 0.84). Their relief keeps the near tiling (material-zoom's sun-lit Fabric repeats
/// every 8 studs at 0.93-0.95 from 24 to 48 studs while its flat-lit colour falls 0.84 -> 0.55).
const FAR_2022: [(u32, FarTiling); 4] = [
	(832, GRANITE_FAR),
	(880, FarTiling { scale: 0.6, depth: FAR_DEPTH }),
	(1312, FarTiling { scale: 0.6, depth: FAR_DEPTH }),
	(1392, FarTiling { scale: 0.6, depth: FAR_DEPTH }),
];

/// CrackedLava's emissive mask glows like a MaterialVariant's (VARIANT_EMISSION): the part colour
/// times the colour map times the mask as stored, here 3.55 x. material-glass, CrackedLava-*-dark (in
/// darkness; a white slab 0.0248 radiance over the frame, a red one only in red, a black one nothing):
/// Studio / r-object at the 90th, 95th, 97.5th, 99th, 99.5th and 99.9th percentiles of the white slab's
/// glow 1.00, 1.06, 1.00, 1.01, 0.94, 1.08 (with the mask squared and no colour map, fitted on the
/// mean: 2.87, 1.94, 1.25, 1.05, 1.50, 2.23); its pixels above 0.01 0.179 of the frame against
/// Studio's 0.172 (0.108). Under flat light the same amount adds on top.
pub const EMISSIVE_STRENGTH: f32 = 3.55;

/// Packs only the account can read (assetdelivery answers 401 without the cookie) and the public
/// maps they list, for renders without it: 2022 Plastic's pack holds a normal map only.
const PUBLIC_MAPS: [(&str, [Option<&str>; 5]); 1] = [("9475422736", [None, Some("9475362634"), None, None, None])];

/// The maps (colour, normal, metalness, roughness, emissive asset ids) of a pack only the account
/// can read.
pub fn public_maps(pack: &str) -> Option<[Option<&'static str>; 5]> {
	PUBLIC_MAPS.iter().find(|(id, _)| *id == pack).map(|&(_, maps)| maps)
}

/// Leather and Plaster tile with the Organic pattern at noise frequency 0 and no random offsets, in
/// both generations: every part reads the noise at its origin, k = 0.531 (noise.dds bilinear at
/// (0, 0)), so it shows layer 4 at (sin 12, sin 28) = (0.463, 0.271) tiles cross-faded 0.25 with
/// layer 5. material-swatches, material-offsets: Studio's pattern sits at (0.465, 0.270) tiles on
/// 36- and 16-stud slabs, turned or not, with 0.78 of the colour map's contrast at 2-16 texels (two
/// uncorrelated layers at 0.75 / 0.25: 0.79).
const ORGANIC_FIXED: [u32; 2] = [2309, 2310];

/// The built-in materials' texture packs with `MaterialService.Use2022Materials`: the set the
/// terrain materials share, 1024² (512² Glass) `<usage>` 3 packs. 4096² packs of the same images
/// also exist, which Studio 0.741 does not draw: their transcoded layers give Brick's and WoodPlanks' deterministic flat swatches 47.3 %
/// and 39.7 % of pixels within 2 of 255 against 100.0 % and 100.0 % with these (material-swatches;
/// notes/materials.md "Where the textures come from"); after its captures Roblox's HTTP cache holds
/// these packs' layers, not the 4096² ones. The newer materials (Cardboard ... Rubber) use the
/// pre-2022 table's packs. The third value is the Organic pattern's noise frequency (noise uv per
/// tile), measured on a 200-stud slab of each material seen from 236 studs (organic-builtin: the
/// noise registers at one frequency and shift, level rms 0.06-0.14 (Limestone 0.46) against the next
/// shift's 1.1-1.2; the swatches agree to 0.0006), 0 for the Regular pattern. SmoothPlastic, Neon and
/// ForceField have none.
const PACKS_2022: [(u32, &str, f32); 40] = [
	(256, "9475422736", 0.0),          // Plastic (a normal map only; the account's: PUBLIC_MAPS)
	(512, "9920625499", 0.03),         // Wood
	(528, "9920626896", 0.0),          // WoodPlanks
	(784, "9873292869", 0.0),          // Marble
	(788, "9920482224", 0.05),         // Basalt
	(800, "9920600052", 0.03),         // Slate
	(804, "9920485426", 0.0),          // CrackedLava
	(816, "9920484334", 0.03),         // Concrete
	(820, "9920561624", 0.04),         // Limestone
	(832, "9920550720", 0.0),          // Granite (no Organic levels; far tiling: GRANITE_FAR)
	(836, "9920580094", 0.0),          // Pavement
	(848, "9920482992", 0.0),          // Brick
	(864, "9920581197", 0.0),          // Pebble
	(880, "9919719550", 0.0),          // Cobblestone
	(896, "10129366149", 0.045),       // Rock
	(912, "9920596353", 0.03),         // Sandstone
	(1040, "9920589512", 0.03),        // CorrodedMetal
	(1056, "10237721036", 0.0),        // DiamondPlate
	(1072, "9438410239", 0.0),         // Foil (a normal map only)
	(1088, "9920574966", 0.0),         // Metal
	(1280, "9920552044", 0.02),        // Grass
	(1284, "9920558145", 0.05),        // LeafyGrass
	(1296, "9920591862", 0.03),        // Sand
	(1312, "9920517963", 0.0),         // Fabric
	(1328, "9920620451", 0.03),        // Snow
	(1344, "9920578676", 0.03),        // Mud
	(1360, "9920554695", 0.05),        // Ground (frequency from its swatch)
	(1376, "9930003180", 0.03),        // Asphalt (frequency from its swatch)
	(1392, "9920590478", 0.0),         // Salt
	(1536, "9920556429", 0.03),        // Ice
	(1552, "9920518995", 0.03),        // Glacier
	(1568, "9873284556", 0.0),         // Glass
	(2304, "14108654559", 0.0),        // Cardboard
	(2305, "14108663921", 0.0),        // Carpet
	(2306, "17429458668", 0.0),        // CeramicTiles
	(2307, "18147685875", 0.0),        // ClayRoofTiles
	(2308, "91579661064923", 0.0),     // RoofShingles
	(2309, "14108671010", 0.0),        // Leather
	(2310, "14108672569", 0.0),        // Plaster
	(2311, "14108675388", 0.0),        // Rubber
];

/// A 2022 pack (and the newer materials' in both generations): 8 studs per tile, Organic where it
/// has a noise frequency.
const fn pack_2022(material: u32, pack: &'static str, noise: f32) -> BuiltInTextures {
	let mut random_offset = noise > 0.0;
	let mut index = 0;
	while index < RANDOM_OFFSET.len() {
		random_offset |= RANDOM_OFFSET[index] == material;
		index += 1;
	}
	let mut organic = noise > 0.0;
	let mut index = 0;
	while index < ORGANIC_FIXED.len() {
		organic |= ORGANIC_FIXED[index] == material;
		index += 1;
	}
	BuiltInTextures {
		pack,
		studs_per_tile: BUILT_IN_STUDS_PER_TILE,
		organic: if organic { Some(noise) } else { None },
		wang: false,
		far: None,
		normal_far: None,
		random_offset,
		skip_color: material == 1056,
		normal_strength: 1.0,
		normal_falloff: (1.0, 0.0),
		lobe: (0.0, 0.0),
		normal_linear: false,
	}
}

/// A pre-2022 pack, tiling regularly from a random offset per part.
const fn pre(pack: &'static str, studs_per_tile: f32) -> BuiltInTextures {
	BuiltInTextures { pack, studs_per_tile, organic: None, wang: false, far: None, normal_far: None, random_offset: true, skip_color: false, normal_strength: 1.0, normal_falloff: (1.0, 0.0), lobe: (0.0, 0.0), normal_linear: false }
}

/// A pre-2022 pack tiled in Wang cells.
const fn pre_wang(pack: &'static str, studs_per_tile: f32) -> BuiltInTextures {
	BuiltInTextures { wang: true, ..pre(pack, studs_per_tile) }
}

/// A pre-2022 pack with the Organic pattern, at 8 studs per tile.
const fn pre_organic(pack: &'static str, noise: f32) -> BuiltInTextures {
	BuiltInTextures { organic: Some(noise), ..pre(pack, BUILT_IN_STUDS_PER_TILE) }
}

/// A pre-2022 pack whose colour map blends to `1 / scale` times larger tiles by `depth` studs.
const fn pre_far(pack: &'static str, studs_per_tile: f32, scale: f32, depth: f32) -> BuiltInTextures {
	BuiltInTextures { far: Some(FarTiling { scale, depth }), ..pre(pack, studs_per_tile) }
}

/// The view depth where pre-2022 Concrete's far tiling has taken over: 75 studs in the engine (0.747; flat-lit 600-stud
/// slabs straight down from 20 to 80 studs, fixtures/materials-generation.luau "detail": the near and far layers fitted
/// alike on its frames and r-object's read 0.61 / 0.76 / 0.88 at 40 / 50 / 60 studs against 0.74 / 0.86 / 0.96 at 64, and
/// every band of the high-pass 0.98-1.02 of the client's from 20 to 80 studs at 75, 0.85-1.04 at 64, 1.00-1.12 at 80).
/// The capture Studio (0.741) had 64.
const CONCRETE_PRE2022_FAR_DEPTH: f32 = 75.0;

/// The built-in materials' textures without `MaterialService.Use2022Materials` (notes/materials.md
/// "Pre-2022 materials"). material-swatches matched every capture against the pack tables: the
/// classic materials show 2021 packs at 4-15 studs per tile, the terrain-type ones 2022-era packs at
/// 8, the eight newer ones their 2022 packs. Tile sizes from autocorrelation peaks and whole-frame
/// fits; Wang and far tilings from material-swatches, material-far and material-depths; the Organic
/// noise frequencies are the 2022 materials' (not measured on these packs). Plastic's grain and the detail relief of
/// Concrete, Slate and Wood are [`DETAIL_PRE2022`]; SmoothPlastic, Neon and ForceField have no textures.
const PACKS_PRE2022: [(u32, BuiltInTextures); 39] = [
	(512, pre("7547303225", 5.0)),                          // Wood
	(528, pre_wang("7547332968", 8.0)),                     // WoodPlanks
	(784, pre_wang("7547177270", 10.0)),                    // Marble
	(788, pre_organic("9873270487", 0.05)),                 // Basalt
	(800, pre_far("7547298114", 10.0, 0.25, 72.0)),         // Slate
	(804, pre("9438582231", 8.0)),                          // CrackedLava
	(816, pre_far("7546653951", 20.0 / 3.0, 0.25, CONCRETE_PRE2022_FAR_DEPTH)), // Concrete
	(820, pre_organic("9873289812", 0.04)),                 // Limestone
	(832, pre_far("7547164710", 10.0, 0.25, FAR_DEPTH)),    // Granite
	(836, pre("9873322398", 8.0)),                          // Pavement
	(848, pre_wang("7546650097", 8.0)),                     // Brick
	(864, pre("7547291361", 10.0)),                         // Pebble
	(880, pre_wang("7546652947", 400.0 / 27.0)),            // Cobblestone
	(896, pre_organic("9873515198", 0.045)),                // Rock
	(912, pre_organic("9873521380", 0.03)),                 // Sandstone
	(1040, pre_far("7547184629", 10.0, 0.5, FAR_DEPTH)),    // CorrodedMetal
	(1056, pre("7547162198", 5.0)),                         // DiamondPlate
	(1072, BuiltInTextures { normal_far: Some(FOIL_PRE2022_FAR), ..pre("7546645012", 10.0) }), // Foil (a normal map; white colour, its relief as stored)
	(1088, pre("7547288171", 5.0)),                         // Metal
	(1280, pre_wang("7547169285", 400.0 / 39.0)),           // Grass
	(1284, pre_organic("9873288083", 0.05)),                // LeafyGrass
	(1296, pre("7547295153", 10.0)),                        // Sand
	(1312, pre("7547101130", 20.0 / 3.0)),                  // Fabric
	(1328, pre_organic("9439632387", 0.03)),                // Snow
	(1344, pre_organic("9873319819", 0.03)),                // Mud
	(1360, pre_organic("9439044431", 0.05)),                // Ground
	(1376, pre_organic("9873267379", 0.03)),                // Asphalt
	(1392, pre_far("9439566986", 8.0, 0.6, FAR_DEPTH)),     // Salt (FAR_2022's tiling: the engine's far weight as 2022 Salt's)
	(1536, pre("7547171356", 10.0)),                        // Ice (a normal map; white colour)
	(1552, pre_organic("9438851661", 0.03)),                // Glacier
	(1568, BuiltInTextures { normal_strength: GLASS_PRE2022_NORMAL_STRENGTH, ..pre("7547304948", 4.0) }), // Glass
	(2304, pack_2022(2304, "14108654559", 0.0)),            // Cardboard
	(2305, pack_2022(2305, "14108663921", 0.0)),            // Carpet
	(2306, pack_2022(2306, "17429458668", 0.0)),            // CeramicTiles
	(2307, pack_2022(2307, "18147685875", 0.0)),            // ClayRoofTiles
	(2308, pack_2022(2308, "91579661064923", 0.0)),         // RoofShingles
	(2309, pack_2022(2309, "14108671010", 0.0)),            // Leather
	(2310, pack_2022(2310, "14108672569", 0.0)),            // Plaster
	(2311, pack_2022(2311, "14108675388", 0.0)),            // Rubber
];

/// A pre-2022 material's detail normal map: layer `layer` of [`DETAIL_MAPS`], `studs_per_tile` studs a tile from the
/// part's texture offset in the material's own face frame, its slopes times `strength` added to the material's relief.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DetailNormal {
	pub layer: u32,
	pub studs_per_tile: f32,
	pub strength: f32,
}

/// The detail normal maps (render::detail holds them as one array, a layer each): Plastic's grain from the install's
/// `plastic/normaldetail.dds` (its own levels, which keep their relief to level 3 and fade it from level 4; read without
/// anisotropy, mesh.wgsl `detail_slopes`), then the normal maps of three normal-only pre-2022 packs.
pub const DETAIL_MAPS: [&str; 4] = ["rbxasset://textures/plastic/normaldetail.dds", "rbxassetid://7546654144", "rbxassetid://7547298323", "rbxassetid://7547298786"];

/// Which pre-2022 materials show a detail normal map over their own relief, (material, layer, studs per tile, strength).
/// In a Roblox client (0.747; fixtures/materials-generation.luau "detail", white 600-stud slabs straight down from 1.5
/// to 200 studs under a low sun from the east and from the south) each one's close-up high-pass folds onto one tile of
/// its map, in the material's face frame, unturned: Plastic every 0.769 studs (1 / 1.3; the fold keeps 0.61-0.79 of
/// the high-pass at 3-6 studs, the map at the view's levels explains 0.83-0.92 of the fold), Concrete every 2/3 stud
/// (its tile / 10; 0.71), Slate every 2 studs (its tile / 5; 0.45), Wood every 5/7 stud (its tile / 7; 0.74).
/// SmoothPlastic, Ice and the other classic materials fold onto nothing (Ice's close-up excess stays open).
/// Strengths: the layer's share of each band of the high-pass (finest, 1.5-4, 4-12, 12-40 px), sqrt(client² - r-object
/// without it²) over sqrt(r-object with it² - r-object without it²), in the bands it makes most of (east and south arms): Plastic
/// 0.49-0.51 from 1.5 to 24 studs (median 0.506 over 43 bands), Concrete 0.95-1.07 (1.02), Slate 0.96-1.11 (0.99), Wood
/// 0.55-0.59 (0.56).
const DETAIL_PRE2022: [(u32, u32, f32, f32); 4] = [(256, 0, 1.0 / 1.3, 0.5), (816, 1, 20.0 / 3.0 / 10.0, 1.0), (800, 2, 2.0, 1.0), (512, 3, 5.0 / 7.0, 0.56)];

/// A material's detail normal map in a place with or without the 2022 materials (only the pre-2022 set has them).
pub fn detail_normal(material: u32, use_2022: bool) -> Option<DetailNormal> {
	if use_2022 {
		return None;
	}
	let tuned = tune_detail_normal();
	DETAIL_PRE2022.iter().find(|(value, ..)| *value == material).map(|&(_, layer, studs_per_tile, strength)| DetailNormal {
		layer,
		studs_per_tile,
		strength: tuned.map_or(strength, |strengths| strengths[layer as usize]),
	})
}

/// `R_OBJECT_TUNE_DETAIL_NORMAL=<plastic>,<concrete>,<slate>,<wood>`: the detail maps' strengths, for fits.
fn tune_detail_normal() -> Option<[f32; 4]> {
	static TUNE: std::sync::OnceLock<Option<[f32; 4]>> = std::sync::OnceLock::new();
	*TUNE.get_or_init(|| {
		let numbers: Vec<f32> = std::env::var("R_OBJECT_TUNE_DETAIL_NORMAL").ok()?.split(',').map(|number| number.trim().parse().ok()).collect::<Option<_>>()?;
		numbers.try_into().ok()
	})
}

/// The part colour's level for a built-in material whose pack is drawn without a colour map: 2022 DiamondPlate (its own
/// left out, [`BuiltInTextures::skip_color`]) and 2022 Foil (a normal map alone) reflect as a white texture does, not as
/// a part's colour (a Roblox client's scene target, 256-stud white slabs straight down from 60 studs under Ambient and
/// the sun: 0.975 and 0.974 of a SmoothPlastic slab, whose relief takes 0.3-0.8 % of the sun's light; DiamondPlate's
/// 600-stud slab under the sky's light and the sun 0.968-0.984, notes/materials.md "DiamondPlate's level"). 2022
/// Plastic, a normal map alone too, reflects as a part (the stored swatches).
pub fn untextured_level(material: u32, use_2022: bool) -> f32 {
	match (material, use_2022) {
		(1056 | 1072, true) => TEXTURE_ALBEDO,
		_ => 1.0,
	}
}

/// The textures a built-in material shows in a place with or without the 2022 materials.
pub fn built_in_textures(material: u32, use_2022: bool) -> Option<BuiltInTextures> {
	if use_2022 {
		PACKS_2022.iter().find(|(value, ..)| *value == material).map(|&(_, pack, noise)| BuiltInTextures {
			normal_strength: match material {
				256 => tune_plastic_normal().unwrap_or(PLASTIC_NORMAL_STRENGTH),
				1072 => tune_foil_normal().map_or(FOIL_NORMAL_STRENGTH, |(strength, _)| strength),
				1568 => GLASS_NORMAL_STRENGTH,
				_ => 1.0,
			},
			normal_falloff: if material == 1072 { tune_foil_normal().map_or(FOIL_NORMAL_FALLOFF, |(_, falloff)| falloff) } else { (1.0, 0.0) },
			lobe: if material == 1072 { foil_lobe() } else { (0.0, 0.0) },
			normal_far: (material == 1072).then_some(FOIL_FAR),
			normal_linear: material == PLASTIC,
			far: FAR_2022.iter().find(|(value, _)| *value == material).map(|&(_, far)| far),
			..pack_2022(material, pack, noise)
		})
	} else {
		PACKS_PRE2022.iter().find(|(value, _)| *value == material).map(|&(_, textures)| match tune_foil_normal() {
			Some((normal_strength, normal_falloff)) if material == 1072 => BuiltInTextures { normal_strength, normal_falloff, ..textures },
			_ => textures,
		})
	}
}

/// `R_OBJECT_TUNE_FOIL_NORMAL=<strength>,<depth>,<power>`: Foil's normal strength law in either generation, for fits.
fn tune_foil_normal() -> Option<(f32, (f32, f32))> {
	static TUNE: std::sync::OnceLock<Option<(f32, (f32, f32))>> = std::sync::OnceLock::new();
	*TUNE.get_or_init(|| {
		let value = std::env::var("R_OBJECT_TUNE_FOIL_NORMAL").ok()?;
		let numbers: Vec<f32> = value.split(',').map(|number| number.trim().parse().ok()).collect::<Option<_>>()?;
		match numbers[..] {
			[strength, depth, power] => Some((strength, (depth, power))),
			_ => None,
		}
	})
}

/// 2022 Foil's lobe, (roughness at view depth 0, the GGX width's growth per stud of view depth): α = roughness²
/// grows linearly with the depth, sharp glints off its crumples up close and a wide sheen far away. The client
/// (fixtures/sky-specular.luau, 2022 Foil at EnvironmentSpecularScale 1 under a low sun and the sky) wants
/// roughness 0.20-0.21 at 12 studs in every view (straight down, and 40 and 70 degrees up from four sides: at 0.2
/// client / r-object 0.97-1.02 in green radiance, at 0.45 0.63-0.97), 0.25-0.27 at 48 and 0.44 at 200 (straight down;
/// metal-diffuse's 200-stud slab in Studio was fitted at 0.45). Straight down at 12 / 24 / 48 / 200 studs r-object
/// at the fixed 0.45 read 1.38 / 1.34 / 1.32 / 1.03 x the client's sun and sky together, the sky alone 1.11 /
/// 1.10 / 1.12 / 1.03 x. Pre-2022 Foil keeps 0.45 at every depth (the client within 0.96-1.04 of it at 12, 48 and
/// 200 studs; this lobe would read 0.68 at 200).
const FOIL_LOBE: (f32, f32) = (0.1817, 0.00078);

/// [`FOIL_LOBE`], or `R_OBJECT_TUNE_FOIL_ROUGHNESS=<roughness at depth 0>,<growth of α per stud>` (2022 Foil) for fits.
fn foil_lobe() -> (f32, f32) {
	static TUNE: std::sync::OnceLock<(f32, f32)> = std::sync::OnceLock::new();
	*TUNE.get_or_init(|| {
		let tuned = std::env::var("R_OBJECT_TUNE_FOIL_ROUGHNESS").ok().and_then(|text| {
			let numbers: Vec<f32> = text.split(',').map(|number| number.trim().parse().ok()).collect::<Option<_>>()?;
			match numbers[..] {
				[roughness, growth] => Some((roughness, growth)),
				_ => None,
			}
		});
		tuned.unwrap_or(FOIL_LOBE)
	})
}

fn tune_plastic_normal() -> Option<f32> {
	static TUNE: std::sync::OnceLock<Option<f32>> = std::sync::OnceLock::new();
	*TUNE.get_or_init(|| std::env::var("R_OBJECT_TUNE_PLASTIC_NORMAL").ok()?.trim().parse().ok())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn every_textured_2022_material_has_one_pack() {
		let mut materials: Vec<u32> = PACKS_2022.iter().map(|(material, ..)| *material).collect();
		materials.sort();
		materials.dedup();
		assert_eq!(materials.len(), PACKS_2022.len());
		assert!(built_in_textures(272, true).is_none());
		assert_eq!(built_in_textures(848, true).map(|textures| textures.pack), Some("9920482992"));
		// 2022 Plastic's pack needs the account; its normal map does not
		assert_eq!(public_maps(built_in_textures(256, true).unwrap().pack).and_then(|maps| maps[1]), Some("9475362634"));
		assert_eq!(public_maps("9920482992"), None);
	}

	#[test]
	fn organic_materials_carry_their_noise_frequency() {
		assert_eq!(PACKS_2022.iter().filter(|(.., noise)| *noise > 0.0).count(), 17);
		let rock = built_in_textures(896, true).unwrap();
		assert_eq!(rock.organic, Some(0.045));
		assert!(rock.random_offset);
		assert_eq!(built_in_textures(848, true).unwrap().organic, None);
		let granite = built_in_textures(832, true).unwrap();
		assert_eq!(granite.organic, None);
		assert!(granite.random_offset);
		// Leather and Plaster: Organic at frequency 0, deterministic, in both generations
		for generation in [true, false] {
			let leather = built_in_textures(2309, generation).unwrap();
			assert_eq!((leather.organic, leather.random_offset), (Some(0.0), false));
		}
		assert_eq!(built_in_textures(2311, true).unwrap().organic, None);
	}

	#[test]
	fn every_textured_pre2022_material_has_one_pack() {
		let mut materials: Vec<u32> = PACKS_PRE2022.iter().map(|(material, _)| *material).collect();
		materials.sort();
		materials.dedup();
		assert_eq!(materials.len(), PACKS_PRE2022.len());
		for untextured in [256, 272, 288, 1584] {
			assert!(built_in_textures(untextured, false).is_none());
		}
		let brick = built_in_textures(848, false).unwrap();
		assert_eq!((brick.pack, brick.studs_per_tile, brick.wang, brick.random_offset), ("7546650097", 8.0, true, true));
		// the newer materials look the same in both generations
		assert_eq!(built_in_textures(2306, false), built_in_textures(2306, true));
		assert_eq!(built_in_textures(800, false).and_then(|slate| slate.far).map(|far| far.scale), Some(0.25));
		// pre-2022 DiamondPlate keeps its colour map
		assert_eq!(built_in_textures(1056, false).map(|textures| textures.skip_color), Some(false));
	}

	/// 2022 DiamondPlate and Foil draw without a colour map, their part colour at a texture's level (a client's slabs
	/// 0.974-0.975 of SmoothPlastic's); every other pack keeps its colour map, or the part's colour, at full level.
	#[test]
	fn diamondplate_and_foil_draw_their_part_colour_at_a_texture_s_level() {
		for material in [1056, 1072] {
			assert_eq!(untextured_level(material, true), TEXTURE_ALBEDO);
		}
		assert!((0.976..=0.978).contains(&TEXTURE_ALBEDO));
		for (material, generation) in [(1056, false), (1072, false), (1088, true), (848, true), (256, true)] {
			assert_eq!(untextured_level(material, generation), 1.0, "{material} {generation}");
		}
	}

	/// Pre-2022 Glass shows less relief than its normal map holds, as the engine draws it (materials-generation);
	/// DiamondPlate, which matches at 1, keeps its map's, and so does pre-2022 Foil, whose relief only seemed to fall
	/// with depth while its far tiles blended in.
	#[test]
	fn pre2022_glass_flattens_its_normal_map() {
		let strength = |material| built_in_textures(material, false).unwrap().normal_strength;
		assert_eq!((strength(1568), strength(1072), strength(1056)), (0.1, 1.0, 1.0));
	}

	/// 2022 Foil's relief grows nearer the camera (material-zoom); pre-2022 Foil's and every other material's keep their
	/// strength at every depth.
	#[test]
	fn foil_relief_grows_up_close() {
		let falloff = |material, generation| built_in_textures(material, generation).unwrap().normal_falloff;
		assert_eq!(falloff(1072, true), (40.0, -0.15));
		assert_eq!(falloff(1072, false).1, 0.0);
		for material in [256, 1056, 848, 800] {
			assert_eq!(falloff(material, true).1, 0.0);
		}
	}

	/// Foil's normal map blends into 4 x larger tiles over 340 studs (2022) and 300 (pre-2022), as a client draws it
	/// (fixtures/material-statistics.luau "relief" and "survey"); no other pack's normal map has a far tiling.
	#[test]
	fn foil_far_tiles_its_relief() {
		let normal_far = |material, generation| built_in_textures(material, generation).unwrap().normal_far;
		assert_eq!(normal_far(1072, true), Some(FarTiling { scale: 0.25, depth: 340.0 }));
		assert_eq!(normal_far(1072, false), Some(FarTiling { scale: 0.25, depth: 300.0 }));
		for (material, _, _) in PACKS_2022.iter().filter(|(material, ..)| *material != 1072) {
			assert_eq!(normal_far(*material, true), None, "{material}");
		}
		for (material, _) in PACKS_PRE2022.iter().filter(|(material, _)| *material != 1072) {
			assert_eq!(normal_far(*material, false), None, "{material}");
		}
		// Foil's pack is a normal map alone: no colour map takes a far tiling
		assert_eq!((built_in_textures(1072, true).unwrap().far, built_in_textures(1072, false).unwrap().far), (None, None));
	}

	/// 2022 Foil's lobe widens with the view depth as the client's does (sharp glints at 12 studs, roughness ~0.21;
	/// ~0.26 at 48; a sheen at 200, ~0.44); pre-2022 Foil and the other packs keep their roughness at every depth.
	#[test]
	fn foil_lobe_widens_with_depth() {
		let lobe = |material, generation| built_in_textures(material, generation).unwrap().lobe;
		let (roughness, growth) = lobe(1072, true);
		let at = |depth: f32| (roughness * roughness + growth * depth).sqrt();
		for (depth, client) in [(12.0, 0.205), (48.0, 0.26), (200.0, 0.44)] {
			assert!((at(depth) - client).abs() < 0.01, "{depth} studs: {} against the client's {client}", at(depth));
		}
		assert_eq!(lobe(1072, false).1, 0.0);
		for material in [256, 1056, 1088, 800] {
			assert_eq!(lobe(material, true).1, 0.0);
		}
	}

	/// The sky specular reflects the sky in its own colour: through the client's tone curve the stored Studio
	/// runs (which the client draws to the pixel) score higher without the blue cut r-object took before.
	#[test]
	fn the_sky_specular_keeps_the_sky_colour() {
		assert_eq!(SKY_SPECULAR_COLOUR, [1.0; 3]);
	}

	/// 2022 Fabric, Salt and Cobblestone blend into 0.6 x tiles over Granite's depth, pre-2022 Salt as 2022 Salt, pre-2022
	/// Granite and CorrodedMetal over Granite's depth too (material-statistics "tiles" in the engine).
	#[test]
	fn far_tilings_follow_the_engine() {
		let far = |material, generation| built_in_textures(material, generation).unwrap().far;
		for material in [880, 1312, 1392] {
			assert_eq!(far(material, true), Some(FarTiling { scale: 0.6, depth: 122.0 }));
		}
		assert_eq!(far(832, true), Some(FarTiling { scale: 0.25, depth: 122.0 }));
		assert_eq!(far(1392, false), Some(FarTiling { scale: 0.6, depth: 122.0 }));
		assert_eq!((far(832, false).map(|far| far.depth), far(1040, false).map(|far| far.depth)), (Some(122.0), Some(122.0)));
		assert_eq!((far(800, false).map(|far| far.depth), far(816, false).map(|far| far.depth)), (Some(72.0), Some(75.0)));
		// pre-2022 Fabric and Cobblestone repeat as one tiling in the engine
		assert_eq!((far(1312, false), far(880, false)), (None, None));
	}

	/// Pre-2022 Plastic, Concrete, Slate and Wood show a detail normal map over their relief at the tile and strength the
	/// engine shows (fixtures/materials-generation.luau "detail"): Plastic the install's grain, the others a pack each;
	/// no other material and no 2022 one has one.
	#[test]
	fn pre2022_detail_normal_maps_follow_the_engine() {
		for (material, layer, studs, strength) in [(256, 0, 0.769, 0.5), (816, 1, 0.667, 1.0), (800, 2, 2.0, 1.0), (512, 3, 0.714, 0.56)] {
			let detail = detail_normal(material, false).unwrap();
			assert_eq!((detail.layer, detail.strength), (layer, strength), "{material}");
			assert!((detail.studs_per_tile - studs).abs() < 0.001, "{material}: {} studs a tile", detail.studs_per_tile);
			assert!(detail_normal(material, true).is_none());
		}
		assert_eq!(DETAIL_MAPS[0], "rbxasset://textures/plastic/normaldetail.dds");
		for material in [272, 1536, 1088, 832, 848, 528, 1056, 1072] {
			assert!(detail_normal(material, false).is_none(), "{material}");
		}
	}

	/// Plastic's normal map draws at half its relief, its levels mixed linearly (`meshpart-relief` and `surfaces` against
	/// Studio); every other pack's mixes as Studio mixes its maps.
	#[test]
	fn plastic_relief_mixes_its_levels_linearly() {
		let plastic = built_in_textures(PLASTIC, true).unwrap();
		assert_eq!((plastic.normal_strength, plastic.normal_linear), (0.5, true));
		for (material, generation) in [(848, true), (800, true), (1072, true), (2306, true), (816, false), (800, false), (512, false), (1088, false)] {
			assert!(!built_in_textures(material, generation).unwrap().normal_linear, "{material} {generation}");
		}
	}
}
