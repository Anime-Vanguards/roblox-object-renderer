# Materials and shading rules

This page documents how `ror` reproduces Roblox materials, `SurfaceAppearance`, vertex colors, special materials (`Neon`, `Glass`, `ForceField`), decals, characters, and `Highlight`s.

Implementation: `crates/ror/src/render/materials.rs`, `render/texels.rs`, and `shaders/mesh.wgsl`. For general lighting, tone mapping, and the color pipeline, see [rendering.md](rendering.md).

## Built-in materials

- **Material generations:** `ror` supports both 2022 and pre-2022 materials, controlled by `MaterialService.Use2022Materials` (load a place's setting and `MaterialVariant`s with `--materials-from <place>`). A place file without a `MaterialService` draws the pre-2022 materials, as Roblox loads such a file, and `ror` says so in its warnings; a model, a script's scene and a place whose service has `Use2022Materials` on draw the 2022 ones. Pre-2022 packs are listed in `render::materials::PACKS_PRE2022`.
  - *Verification:* Measured in a Roblox 0.747 client with `fixtures/materials-generation.luau` (floors under a `PointLight`, slabs under the sun and the sky, large slabs at several distances, other shapes), in places written with and without the service.
- **Texture packs:** Built-in materials, `SurfaceAppearance.TexturePack`, and `MaterialVariant.TexturePack` are defined by XML texture pack assets containing `texturepack_version`, `usage`, `alphamode`, `tiling`, and optional asset IDs for `color`, `normal`, `metalness`, `roughness`, and `emissive`. Built-in 2022 packs are listed in `render::materials::PACKS_2022`.
- **KTX2 transcodes:** Like Studio, `ror` renders Roblox's KTX2 transcodes (BC1/BC3 with Roblox mips) rather than raw uploaded PNGs (`ROR_TRANSCODES=0` forces raw uploads; `ROR_TRANSCODE_VERSION=7rdo` the transcodes Studio 0.741 drew instead of the version 8 clients draw).
- **Textureless materials:** `SmoothPlastic`, `Neon`, and `ForceField` use no texture maps; `Plastic` and `Foil` use only a normal map.
- **Plastic's relief:** half its normal map's, its two mip levels around the level of detail mixed linearly by its fraction (the other maps narrow that mix to the middle half of each level). Pre-2022 `Plastic` has no pack: its relief is a fine grain, Roblox's own `plastic/normaldetail.dds` from the local install every 1/1.3 studs, read through that file's own mip levels (they keep the grain to level 3 and drop it from level 4, so it fades out between about 9 and 18 studs) and without anisotropic filtering.
- **Pre-2022 detail normal maps:** pre-2022 `Concrete`, `Slate` and `Wood` lay a second, finer normal map over their own (normal-only packs 7546654144 every 2/3 stud, 7547298323 every 2 studs and 7547298786 every 5/7 stud, at 1, 1 and 0.56 of their relief), from the part's random texture offset (`render::materials::DETAIL_PRE2022`). Without a Roblox install or those packs these surfaces draw without them, and say so in the render's warnings.
  - *Verification:* Measured in a Roblox 0.747 client with `fixtures/materials-generation.luau` (phase `detail`: white slabs seen straight down from 1.5 to 200 studs under a low sun from two sides, and at 45 degrees): each close-up's fine relief repeats at those periods and matches those maps; in two sessions `ror`'s contrast in each band is 0.94-1.11 of the client's where it was 1.2-3.7 x lower (and Plastic's 7-215 x lower).
- **Tiling:** Per-material `StudsPerTile`, Organic per-part offsets, and Wang tiling parameters are measured from Studio and stored alongside each pack table.
- **Far tiles:** a few materials blend a map into larger tiles linearly with the view depth, from the camera on: the colour maps of 2022 `Granite` (4 x larger) and `Fabric`, `Salt` and `Cobblestone` (1 / 0.6 x) over 122 studs, and some pre-2022 ones; `Foil`'s normal map, in both generations, into 4 x larger tiles over 340 studs (2022) and 300 (pre-2022), so its crumples stay visible far away. Pre-2022 `Foil` shows its normal map at the strength it is stored with.
  - *Verification:* Measured in a Roblox 0.747 client with `fixtures/material-statistics.luau` (white 600-stud slabs straight down from 12 to 400 studs under a low sun, at fields of view 15 to 60 and 45 degrees off, every textured material at 200 and 400 studs): `Foil` repeats every 32 (2022) and 40 studs (pre-2022) from 200 studs out, and `ror`'s contrast in each band of detail is 0.85-1.05 (2022) and 0.95-1.08 (pre-2022) of the client's where it was up to 21 times lower. No other material's relief takes a far tiling.

## SurfaceAppearance and MaterialVariant

- **`SurfaceAppearance` override:** When present, `ColorMap`, `NormalMap`, `MetalnessMap`, and `RoughnessMap` completely override the part's base `Material` and `TextureID`. `AlphaMode` (`Overlay`, `Transparency`, `TintMask`) determines how `ColorMap` alpha is interpreted.
- **A map that cannot be loaded:** In Studio's edit mode a `SurfaceAppearance` with a map that is missing, refused or not an image hides its part. A running game (a recording of play, `"play": true` in a playback) draws the part instead in one flat grey, a `Color` of 0.49, times the appearance's own `Color`, whatever the part's `Color` and `Material`: no material texture, `Neon` without its glow, its `Transparency` kept. *Verification:* a game's foliage mesh in a Roblox 0.747 client (quality level 21) with a refused `MetalnessMap` and with a missing `ColorMap` or `MetalnessMap`: grey, red, white and dark parts alike within 2/255 under flat light and the sun, a tinted appearance at its tint, `Plastic`, `SmoothPlastic`, `Brick`, `Wood` and `Neon` within a few levels of one another.
- **`AlphaMode = TintMask`:** Blends the part `Color` in stored (gamma-encoded) space before decoding: `texel * (1 - a + a * Color)`. At `a = 0`, the texel is untouched; at `a = 1`, it multiplies by `Color`.
  - Measured on 8-step alpha ramps (`tintmask-ramp`): averages within 2.1/255 of Studio per cell (vs. 3.4/255 for gamma-2 mixing and 6.8/255 for linear mixing). Built-in materials using TintMask mix in gamma 2 instead.
  - **Emission:** TintMask surfaces emit using the tinted color rather than the raw texel, scaled by the emissive mask red channel, `EmissiveTint`, and `EmissiveStrength` (`tintmask-emission`). Recoloring a part shifts its glow accordingly.
- **`EmissiveMask` images:** a `SurfaceAppearance`'s `EmissiveMask` without a `TexturePack` glows by the image's red channel, its smaller mip levels box-filtered from the full-size image's stored values, as a client builds the layer it makes of the appearance's maps (not the image transcode's own levels).
  - *Verification:* Measured in a Roblox 0.747 client on flat quads of a see-through atlas mask under a white map, straight on at 0.5 to 8 texels a pixel, in darkness: the glow is 0.997-0.998 of the image's box-filtered red at mip levels 1-3; `ror`'s is 0.998-1.012 of the client's (1.039 at level 3 before, 1.14 in its dimmest fifth).
- **`MaterialVariant`:** Loaded from `MaterialService` via the part's `MaterialVariant` property or `MaterialService` base-material overrides, bringing its own maps, `StudsPerTile`, pattern, and emissive mask.
- **Metallic diffuse conservation:** When `EnvironmentSpecularScale` (`s`) is enabled, diffuse light scales by `(1 - metalness)(1 - k * s * F)` so diffuse + specular on a white cube matches diffuse alone. Metalness, the sky's reflection and a normal map's relief fade by `k = 1 - depth / 1200` with the view depth in studs.
- **Normal maps:** `normalize(mix((0, 0, 1), 2 * texel - 1, k))`. A `SurfaceAppearance` without a `NormalMap`, or whose texture pack holds a constant normal layer, wears a flat `(128, 128, 255)`, a lean of 1/255 along `u` and up the image. An `EditableImage` normal map's blue channel is its normal's z as it is, whatever it holds: a map of `(200, 128, 64)` leans its surface past 90 degrees and is lit by that normal, and one whose blue is under 128 below a flat x and y faces into its surface and takes no light. Other normal maps keep x and y and draw the z that makes the normal whole. Measured in a Roblox 0.747 client with `fixtures/sky-reflections.luau` (`normal-z`: blue from 255 to 0 under x 200, 128 and 60, three sessions alike): `ror` matches within 2 of 255 on every quad, where it drew them all as though the blue were whole (39 % of the quads' pixels within 2).

## MeshPart color and vertex colors

How `Part.Color`, mesh vertex colors (`FileMesh` or `EditableMesh` `AddColor`/`SetFaceColors`), textures, and `SurfaceAppearance` combine:

| Setup | Resulting albedo |
|---|---|
| Untextured `MeshPart` | `Color² * v²` per channel (vertex colors multiply `Color` before gamma-2 decode) |
| `TextureID` or `TextureContent` | `texel² * 0.977 * v²` (`0.977`, 1 / 1.02367, is a color texture's level against a part's own color). `Part.Color` shows nowhere, under any texture alpha; a white texture reveals vertex colors directly. |
| `SurfaceAppearance` (`Overlay`) | Vertex colors multiply `Part.Color` in areas revealed by `ColorMap` alpha (or everywhere if `ColorMap` is empty), never the `ColorMap` itself. |
| `SurfaceAppearance` (`Transparency` or `TintMask`) | Vertex colors have no effect. |

*Verification:* Measured in a Roblox 0.747 client using `fixtures/vertex-colour-maps.luau` under flat ambient light across white and `(204, 153, 102)` `EditableImage`s, a white built-in `TextureID`, two part colors, and `Transparency` 0 / 0.5. `ror` matches within 1/255 on textured/corner-colored quads and within 4/255 on `Overlay` at alpha 0.5.

### Texture alpha on MeshParts and SpecialMeshes

A `MeshPart`'s `TextureID` / `TextureContent` and a `SpecialMesh`'s `TextureId` replace the part's color. Their alpha is not coverage up to `Transparency` 0.01: the part draws opaque, showing the texture's stored color under any alpha (alpha 0 included), and casts its whole shadow. Past 0.01 (0.0101 already) the part's opacity is `(1 - Transparency) * alpha`, times a `MeshPart`'s vertex alpha, and its shadow is cut where that is 0.252 or less, as a `SurfaceAppearance` in `AlphaMode` Transparency cuts it ([rendering.md](rendering.md)). Image files, `EditableImage`s and uploaded images behave alike. A `SpecialMesh`'s `FileMesh` vertex colors and vertex alpha do nothing, textured or not.

*Verification:* Measured in a Roblox 0.747 client (quality level 21) with `fixtures/texture-alpha.luau`: `(204, 153, 102)` images at alpha 0, 64, 128, 192 and 255 as files, `EditableImage`s and an uploaded image on red quads at `Transparency` 0, 0.01, 0.02 and 0.5 before a green wall, under flat light, the sun and shadowed point lights, in two sessions that agree exactly. `ror` matches within 1/255 on every colour reading and on every shadow. Where the opaque range ends was measured apart: cards at 16 values from 0 to 0.5 (0.01, 0.0101, 0.0105, 0.011 and on to 0.015 among them) draw opaque up to 0.01 and blend from 0.0101, under a texture at alpha 64, with vertex alpha, and untextured, `Neon` and `Plastic` alike, in two sessions.

On a character (a part anywhere in a `Model` that holds a `Humanoid`: its `Head` and limbs, an `Accessory`'s `Handle`, any other part in it) the 0.01 allowance is gone: from any `Transparency` above 0, `0.00001` included, the part's opacity is `(1 - Transparency) * alpha` and its shadow is cut the same way. At `Transparency` 0 an R15 character's `Head`, a `MeshPart` or a `Part` with a `SpecialMesh`, shows its texture over its `Color` by the alpha, as a `SurfaceAppearance` in `AlphaMode` Overlay does, so a face image that is mostly clear shows the skin colour around the features. An R6 `Head`, an `Accessory`'s `Handle` and the model's other parts show the stored color at 0 as a part alone does; R15 limbs draw their texture over their color through the character's composite at any `Transparency`.

*Verification:* Measured in a Roblox 0.747 client with `fixtures/texture-alpha-avatars.luau`: images at alpha 0 (white, black and tan under it), 16, 128 and 255 on parts alone, on R15 and R6 `Head`s (the head mesh, the quad mesh, a `SpecialMesh`, the `Head` of a full R15 rig), an R15 `UpperTorso`, parts in a character and a `Model` inside it, and `Accessory` `Handle`s on a character and outside one, at nine `Transparency` values from 0 to 0.5, in `Plastic`, `SmoothPlastic` and `Metal` and two colors, from `TextureID` and `TextureContent`, and their sun shadows, in six sessions that agree within 0.2/255; a client of version 0.748 gives the same within 0.1/255. `ror` matches within 2/255 on every reading it can render.

In a `ViewportFrame`'s world there is no allowance either, for parts alone as for characters: from any `Transparency` above 0 a part's own texture alpha is its coverage over the frame's background. Under a `SurfaceAppearance` in `AlphaMode` Transparency a `MeshPart`'s vertex alpha cuts its shadow at `Transparency` 0 too (alpha times the map's alpha over 0.252), though its color takes the vertex alpha only past 0.01; in `Overlay`, and untextured, the part casts its whole shadow there. Character parts at a `Transparency` above 0 neither cast nor take ambient occlusion, as see-through parts don't.

*Verification:* Measured in a Roblox 0.747 client with `fixtures/character-transparency.luau`: images at alpha 0, 128 and 255 on `MeshPart`s and `SpecialMesh`es alone, character `Head`s, cards and `Accessory` `Handle`s, and a character in a `WorldModel`, in `ViewportFrame`s at eight `Transparency` values from 0 to 0.5; a four-cell vertex-alpha quad (255 / 128 / 64 / 0) untextured, textured and under `SurfaceAppearance`s in every `AlphaMode`, alone and in a character, and its sun shadow in `Plastic`, `Brick`, `Slate` and `WoodPlanks`; black bars and white cards casting and taking ambient occlusion. Three sessions agree within 2/255 (the last two within 0.1). `ror` matches within 2/255 on all but the vertex-alpha holes a `ViewportFrame` cuts through its own background at `Transparency` 0 (open) and three shadow cells at the cut's edge.

## Neon

- Unlit by sun or ambient light, but still affected by `Lighting.ExposureCompensation`.
- Emissive radiance is `25.75 * c⁴` per channel (`c` in `0..1`), clamped at `7.75` before blending like all surfaces. Saturated colors shift toward white/yellow as channels clip (e.g., bright orange looks yellow).
- Feeds into the bloom pass ([rendering.md](rendering.md#post-effects-and-bloom)).

## Glass

- **Refraction:** Samples only the opaque scene buffer, offset by `P - k * cos^p(θ) * n⊥` (where `n⊥` is the view-plane component of the shading normal and `θ` is the angle to the view axis; `k` decreases as `Transparency` rises). Transparent parts, particles, and beams behind Glass do not refract through it.
- **Surface:** Composites tint, Fresnel sky reflection, and sun specular glint over the refracted background.
- **Transparency > 1:** Draws nothing unless inside a `Highlight` (even a disabled one), where Studio still renders faint glass rim rings.

## ForceField

- **Material:** Unlit procedural pattern animated over time (`shaders/mesh.wgsl`, `forcefield-*` experiments), strongest at grazing angles and scaled by `Color` and `Transparency`.
- **Shadows:** Cast by `Transparency` as for any other material: full below 0.748, none from it up ([rendering.md](rendering.md#lighting-and-shadows)).
- **`ForceField` instance:** On a character, draws Studio's legacy shield particles instead ([particles.md](particles.md)).

## Decals and Textures

- Rendered on their assigned face using the host part's lighting, tinted by `Color3` and `Transparency`, and ordered per face by `ZIndex`. `Texture` tiles via `StudsPerTileU` / `StudsPerTileV` and offsets.
- **Filtering:** Material, `SurfaceAppearance`, `Decal` and `Texture` maps are read with up to 8 times anisotropy, a pixel's footprint being the ellipse its derivatives span; a `MeshPart`'s `TextureID` and a `SpecialMesh`'s `TextureId` without anisotropy, as the Roblox engine does. `Decal`s and `Texture`s take no ambient occlusion. *Verification:* `fixtures/oblique-textures.luau` in a Roblox 0.747 client (quality level 21): panels tilted 50 to 78 degrees every way under a fine noise texture, 88-89 % of pixels within 2 of 255 for `Decal`s and `Texture`s (28.7-29.0 % before) and 69 % for `SpecialMesh`es, 97-99 % within 8; what remains is the GPU's own choice of level on such surfaces.
- **`Decal.UVOffset` and `UVScale`:** Map face UVs as `uv * UVScale + UVOffset`, clipped to the face bounds (e.g., `UVScale = (2, 2)` confines the image to the top-left quarter; `UVOffset = (0.25, 0)` shifts it left by a quarter).
- On `MeshPart`s and `SpecialMesh`es, decals follow per-mesh projection rules implemented in `fs_decal` (`shaders/mesh.wgsl`) and `render/mod.rs`.

## Characters and skinned meshes

- R6 and R15 characters load base rigs from `rbxasset://avatar/...`, apply `CharacterMesh`es, and composite `BodyColors` beneath `Shirt`, `Pants`, and `ShirtGraphic` on classic clothing templates (`render::composite`, `scene::character`).
- An R15 limb group (the torso, an arm, a leg) draws as one texture: the first part from the upper one down with a `TextureID` gives every part of the group its colour and that texture, drawn over the clothing at the composite's resolution; without one, the upper part's colour. A part with a `SurfaceAppearance` shows it alone, without clothing.
- Skinned meshes are posed by their `Bone` hierarchy on the CPU before drawing with their assigned materials. A part's Bones are its `Bone` children and theirs (not those under a nested part); among joined parts a `WeldConstraint`'s Bones win over a `Weld`'s and a `Weld`'s over a `Motor6D`'s. A vertex without weights lands on the world origin, as in a Roblox client.

## Highlights

Renders fill and outline passes over the `Adornee` (or parent) hierarchy respecting `DepthMode` (`AlwaysOnTop` or `Occluded`), `FillTransparency`, and `OutlineTransparency` (`render::highlights`).

- Which parts take it: those that draw opaque (`Transparency` up to 0.01; 0.0101 takes none) and `Glass` at any `Transparency`, 1 included. A part of a character (anywhere in a `Model` holding a `Humanoid`, the `HumanoidRootPart` too) takes it at any `Transparency` under 1, whatever its `Material`, even where its texture's alpha leaves it unseen, and none at 1, `Glass` included (a Roblox 0.747 client, `fixtures/character-transparency.luau`: cards from 0 to 0.999, filled and outlined, under a `Model`'s `Highlight`, their character's own and an `AlwaysOnTop` one).
- The outline is a two-pixel band across the silhouette's edge. It holds one layer of the fill and the outline together, as opaque as the more opaque of the two, their colors mixed in linear light by the outline's share of that opacity, as a Roblox client draws it: a nearly transparent outline over an opaque fill shows mostly the fill (a white outline at `OutlineTransparency` 0.9 over a red fill reads (255, 81, 81)), and with `OutlineTransparency` 1 the fill covers the band.
