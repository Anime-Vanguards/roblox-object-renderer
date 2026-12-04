// The forward pass for parts: PBR shading with the sun (shadow-mapped), sky ambient (SH) and
// specular (prefiltered cube), local lights, and Roblox's material shading models.

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var<storage, read> instances: array<Instance>;
// bindings 2 and 3, the sun's shadow map: shadow.wgsl
@group(0) @binding(4) var environment_map: texture_cube<f32>;
// the sky chain the Atmosphere's fog fades into (the skybox unturned by SkyboxOrientation)
@group(0) @binding(19) var faded_map: texture_cube<f32>;
@group(0) @binding(5) var linear_sampler: sampler;
@group(0) @binding(6) var brdf_lut: texture_2d<f32>;
@group(0) @binding(7) var<storage, read> lights: array<Light>;
// the opaque parts' depth (ForceField's contact glow; a 1x1 placeholder without ForceField)
@group(0) @binding(8) var scene_depth: texture_depth_2d;
@group(0) @binding(9) var organic_noise: texture_2d<f32>;
// Roblox's surface atlas (Studs, Inlet, ...): albedo (DXT1) and normal (DXT5nm) tiles
@group(0) @binding(10) var surface_albedo: texture_2d<f32>;
@group(0) @binding(11) var surface_normal: texture_2d<f32>;
// Studio's wang index (pre-2022 Wang-tiled materials)
@group(0) @binding(12) var wang_index: texture_2d<f32>;
// the pre-2022 materials' detail normal maps, x in red and y in green, a layer each (render::detail)
@group(0) @binding(23) var detail_maps: texture_2d_array<f32>;
// bindings 13, 14 and 20, the local lights' shadows and clusters: lights.wgsl
// binding 15, the light grid: shadow.wgsl
// the screen-space ambient occlusion of the opaque surfaces (render::ao; 1 x 1 white without)
@group(0) @binding(16) var ambient_occlusion: texture_2d<f32>;
// the opaque scene (√x) before the transparent parts, single-sampled: what Glass shows through it
// (1 x 1 black without Glass)
@group(0) @binding(17) var scene_color: texture_2d<f32>;

// Glass's shading normal (its normal map in), n·v, the sky it reflects (the prefiltered sky at the
// sky specular's level, without its Fresnel, tinted by its colour), the sun's and local lights' glint,
// the sky's diffuse light on its surface, its sky specular, the share of the sky it reflects when opaque
// and its Reflectance's mirror image, left by shade_surface for fs_glass
var<private> glass_normal: vec3<f32>;
var<private> glass_facing: f32;
var<private> glass_sky: vec3<f32>;
var<private> glass_glint: vec3<f32>;
var<private> glass_sky_diffuse: vec3<f32>;
var<private> glass_specular: vec3<f32>;
var<private> glass_reflected: vec3<f32>;
var<private> glass_mirror: vec3<f32>;

// what of the open sky's specular the grid's share takes from 0 (lg-terms: 0.13 under a roof; Studio's own reading
// under the roof changed between capture sessions, lg-sky), and the sky a surface reflects where the grid is closed
// (the light-grid fixture's "sky": the engine's is the closed grid's grey, LIGHT_GRID_SKY_CLOSED's colour)
const LIGHT_GRID_SPECULAR_FLOOR: f32 = 0.12;
const LIGHT_GRID_SPECULAR_CLOSED: vec3<f32> = LIGHT_GRID_SKY_CLOSED * 1.4;
// How much of Realistic's ambient occlusion LightingStyle Soft keeps, channel by channel: 1 - SOFT_OCCLUSION_SCALE x^
// SOFT_OCCLUSION_POWER of its darkening, x the channel's light the occlusion darkens (the flat ambient's and the sky's
// together, unoccluded, exposed) in the client's scene-target units (SCENE_LIGHT). A 0.747 client's scene target and final
// occlusion under each style (RenderDoc, 2026-12-02; the light-grid fixture's "contacts": Ambient, OutdoorAmbient, the
// sky, Ambient with the sky, at EV -1, 0 and +1): one law of the channel's own light, its exposure counted, the terms'
// sum when both light it, the surface's colour in it (a white part keeps less than a grey floor under one Ambient);
// 0.47 of a scene-target step off a client's pixels held out, against 1.93 for P11's single 0.874 / 0.80.
const SOFT_OCCLUSION_SCALE: f32 = 0.383;
const SOFT_OCCLUSION_POWER: f32 = 0.569;
// exposed radiance per unit of a client scene target's light (√(light / 4) in its 10 bits; mesh.wgsl EXPOSED_CAP / 4)
const SCENE_LIGHT: f32 = 1.9375;

@group(1) @binding(0) var color_map: texture_2d<f32>;
@group(1) @binding(1) var normal_map: texture_2d<f32>;
@group(1) @binding(2) var metalness_map: texture_2d<f32>;
@group(1) @binding(3) var roughness_map: texture_2d<f32>;
@group(1) @binding(4) var material_sampler: sampler;
@group(1) @binding(7) var own_sampler: sampler;
@group(1) @binding(5) var emissive_map: texture_2d<f32>;
// The material maps' full sizes (texels): the mips are chosen by these, whatever levels of a map the
// GPU holds (render::texture_files: a map whose finest levels no view samples is held without them)
struct MaterialInfo {
	// xy colour, zw normal; xy metalness, zw roughness; xy emissive
	sizes: array<vec4<f32>, 3>,
	// their slots in the residency feedback (fs_residency): colour, normal, metalness, roughness;
	// emissive
	ids: array<vec4<u32>, 2>,
}
@group(1) @binding(6) var<uniform> material_info: MaterialInfo;

struct VertexInput {
	@location(0) position: vec3<f32>,
	@location(1) normal: vec3<f32>,
	@location(2) uv: vec2<f32>,
	@location(3) tangent: vec4<f32>,
	@location(4) color: vec4<f32>,
}

struct VertexOutput {
	@builtin(position) clip: vec4<f32>,
	@location(0) world_position: vec3<f32>,
	@location(1) world_normal: vec3<f32>,
	@location(2) uv: vec2<f32>,
	@location(3) world_tangent: vec4<f32>,
	@location(4) color: vec4<f32>,
	@location(5) object_position: vec3<f32>,
	@location(6) object_normal: vec3<f32>,
	@location(7) @interpolate(flat) instance: u32,
	// the lowest shading's direct specular, lit by vertex (`vertex_glint`), or a joint's light (`joint_light`); zero elsewhere
	@location(8) vertex_glint: vec3<f32>,
}

// What a white part facing the sun reaches at Brightness 1, its specular taken off: read in a Roblox client's scene
// target (0.747; white, grey 188, 128 and 64 SmoothPlastic under the sun alone, 1.0037 of the albedo within 0.0003,
// whatever the angles). Not a beam's light (beam-color lit-sun-back: 0.38 of 255 off without, 0.55 with it).
const SURFACE_SUN: f32 = 1.0037;
// What a joint takes of the closed grid's grey per EnvironmentDiffuseScale (SHADING_JOINT; fixtures/joint-surfaces.luau
// "ambsky", "halfsky", "eastsky", "easthalfsky", "outdoorsky": half of it at 0.5, the same at 8 and 14.5 o'clock)
const JOINT_SKY_SHARE: f32 = 0.84;

// The direct light's specular, the sun's and local lights' alike (`direct_light`; notes/render.md "Direct specular"):
// the part of it the surface's reflectance multiplies, per unit of radiance and of n·l
fn direct_lobe(n_dot_h: f32, v_dot_h: f32, roughness: f32) -> f32 {
	let r = mix(ROUGHNESS_FLOOR, 1.0, roughness);
	let alpha = r * r;
	return distribution_ggx(n_dot_h, alpha) * (1.0 + alpha * alpha) * DIRECT_SPECULAR / ((1.0 + 3.0 * n_dot_h) * (1.0 + 6.0 * v_dot_h));
}

// Schlick's rise, (1 - v·h)⁵
fn schlick_rise(v_dot_h: f32) -> f32 {
	let m = 1.0 - v_dot_h;
	let m2 = m * m;
	return m2 * m2 * m;
}

// The sun's direct specular on a dielectric at one point (`direct_light`'s)
fn sun_glint(n: vec3<f32>, v: vec3<f32>, roughness: f32, f0: f32) -> vec3<f32> {
	let l = frame.sun_direction.xyz;
	let n_dot_l = dot(n, l);
	if (n_dot_l <= 0.0) {
		return vec3<f32>(0.0);
	}
	let h = normalize(v + l);
	let v_dot_h = max(dot(v, h), 0.0);
	let f = f0 + (1.0 - f0) * schlick_rise(v_dot_h);
	return vec3<f32>(direct_lobe(max(dot(n, h), 0.0), v_dot_h, clamp(roughness, 0.0, 1.0)) * f * n_dot_l) * frame.sun_color.rgb;
}

// The lowest shading lights by vertex (notes/render.md "Graphics quality levels": a client's floor shows no sun glare
// at levels 1-4 where small plates on it do, a plate 4 studs wide 0.95 of the glare lit per pixel at its middle and
// one 8 wide 0.92): the sun's glint at this vertex, unshadowed (the fragment takes the sun's shade at its own point),
// for parts that take that shading (`shading_tier`, frame.quality_shading bit 256); metals' share does not glint
// (a Metal plate in the glare 119 of 255 by vertex, 212 per pixel)
fn vertex_glint(world: vec3<f32>, normal: vec3<f32>, instance: Instance) -> vec3<f32> {
	if (frame.quality_shading.z > 1e8 || (u32(frame.quality_shading.w) & 256u) == 0u || instance.flags.x != SHADING_STANDARD) {
		return vec3<f32>(0.0);
	}
	if (shading_tier(world, instance).y < 0.5) {
		return vec3<f32>(0.0);
	}
	let v = normalize(frame.camera_position.xyz - world);
	return sun_glint(normal, v, instance.params.x, instance.specular.x) * (1.0 - saturate(instance.params.y));
}

// The light a Hinge's or Motor's pin and disc (render::Renderer::push_joints) take, by vertex, at a vertex's normal: the
// light a part's albedo takes, Ambient's (not OutdoorAmbient's), JOINT_SKY_SHARE of the closed grid's grey for the
// sky's, the sun's or the moon's by n·l, and by -n·l its back light without ColorShift_Top's tint; no specular, sky
// reflection, shadow, occlusion or local light (fixtures/joint-surfaces.luau in a 0.747 client). The pixel shows their
// colour as shown, √albedo, times it (SHADING_JOINT).
fn joint_light(normal: vec3<f32>) -> vec3<f32> {
	let towards = dot(normal, frame.sun_direction.xyz);
	let sun = (frame.sun_color.rgb * max(towards, 0.0) + frame.sun_untinted.rgb * sun_back_share(towards)) / PI;
	return frame.ambient.rgb + LIGHT_GRID_SKY_CLOSED * (JOINT_SKY_SHARE * frame.environment.x) + sun;
}

fn vertex_output(input: VertexInput, instance_index: u32) -> VertexOutput {
	let instance = instances[instance_index];
	let world = instance.model * vec4<f32>(input.position, 1.0);
	var output: VertexOutput;
	output.clip = frame.view_proj * world;
	output.world_position = world.xyz;
	output.world_normal = normalize((instance.normal_matrix * vec4<f32>(input.normal, 0.0)).xyz);
	output.world_tangent = vec4<f32>(normalize((instance.model * vec4<f32>(input.tangent.xyz, 0.0)).xyz), input.tangent.w);
	output.uv = input.uv;
	output.color = input.color;
	output.object_position = input.position;
	output.object_normal = input.normal;
	output.instance = instance_index;
	output.vertex_glint = vertex_glint(world.xyz, output.world_normal, instance);
	if (instance.flags.x == SHADING_JOINT) {
		output.vertex_glint = joint_light(output.world_normal);
	}
	return output;
}

@vertex
fn vs_main(input: VertexInput, @builtin(instance_index) instance_index: u32) -> VertexOutput {
	return vertex_output(input, instance_index);
}

// A posed skinned mesh's bind pose: the same vertex of its unposed copy (render::skinning)
struct BindInput {
	@location(5) position: vec3<f32>,
	@location(6) normal: vec3<f32>,
}

// A decal on a posed skinned mesh (TEX_DECAL_BIND): drawn on the posed surface, projected from where
// the bind pose puts it, on the faces whose bind-pose normal points most nearly the decal's way in
// the part, so it sticks to the surface as the bones move it (notes/render.md "Decals": skin-pose's
// posed character with a glow and blockUpperLeft as Front, Right, Left and Back decals, orange pixels'
// IoU 0.55 / 0.44 projected as posed, 0.52 / 0.49 from the bind pose on every face turned that way,
// 0.83 / 0.86 so)
@vertex
fn vs_decal_bind(input: VertexInput, bind: BindInput, @builtin(instance_index) instance_index: u32) -> VertexOutput {
	var output = vertex_output(input, instance_index);
	output.object_position = bind.position;
	output.object_normal = bind.normal;
	return output;
}

struct Surface {
	albedo: vec3<f32>,
	alpha: f32,
	normal: vec3<f32>,
	roughness: f32,
	metalness: f32,
	emissive: vec3<f32>,
	// dielectric F0 (instance.specular.x)
	f0: f32,
	// the specular's F0: the dielectric's mixed into the surface's own colour by the metalness
	specular_f0: vec3<f32>,
	// the share of the diffuse light a unit of Fresnel takes (EnvironmentSpecularScale times the fade)
	sky_share: f32,
	// how much of the albedo light that asks no half vector keeps (the lights' voxels, faces turned from the sun)
	diffuse_weight: vec3<f32>,
	// 1, or 0 where the lights give no specular (SHADING_ADORN)
	glossy: f32,
}

// Image-based lighting (notes/render.md "Sky", "Metals"; ibl-spheres, ibl-scale): the sky specular is
// its Fresnel times the prefiltered sky (whose levels lose what Studio's storage cuts,
// render::environment::stored), metalness and the sky specular both fading with the view depth
// (`specular_fade`), and the prefiltered sky's level for a roughness, 5 mix(0.089, 1, r) (ROUGHNESS_FLOOR)
const SPECULAR_LOD_BIAS: f32 = 0.445;
const SPECULAR_LOD_SCALE: f32 = 4.555;

// A roughness r shades as mix(0.089, 1, r), GGX's width that squared: the direct specular's (`direct_lobe`) and the
// split-sum table's the sky specular's Fresnel reads (notes/render.md "Direct specular", "Sky specular"). Read in a
// Roblox client's scene target: 0.0890 + 0.9110 r fits eleven roughnesses' lobes within 0.0003.
const ROUGHNESS_FLOOR: f32 = 0.089;

// The direct specular's level, 8 per unit of the light a texture's white reflects (the sun's 0.98045 Brightness); a
// part's own colour is PART_ALBEDO times as bright, and ror's lights are in a white part's units
const PART_ALBEDO: f32 = 1.02367;
const DIRECT_SPECULAR: f32 = 8.0 / PART_ALBEDO;

// Material texture coordinates in studs (notes/materials.md "Mapping"). Every face counts from its
// top-left corner as seen from outside, u to the right and v down.
struct MaterialFrame {
	studs: vec2<f32>,
	// the material face (box faces in NormalId order, 6 the wedge's slope, 7 / 8 the corner wedge's)
	face: u32,
	// part-space directions of +u and of up the texture (-v) for normal mapping; zero: the vertex
	// tangent frame follows the uv already
	u_axis: vec3<f32>,
	up_axis: vec3<f32>,
}

// The box face (NormalId order) of a direction's dominant axis.
fn box_face(direction: vec3<f32>) -> u32 {
	let a = abs(direction);
	if (a.x >= a.y && a.x >= a.z) {
		return select(3u, 0u, direction.x > 0.0);
	}
	if (a.y >= a.z) {
		return select(4u, 1u, direction.y > 0.0);
	}
	return select(5u, 2u, direction.z > 0.0);
}

fn material_frame(input: VertexOutput, instance: Instance) -> MaterialFrame {
	let size = instance.size.xyz;
	var frame: MaterialFrame;
	let mode = instance.flags.w;
	if (mode == UV_PLANAR) {
		let code = min(u32(round(input.color.a * 255.0)), 8u);
		frame.face = code;
		let u_edge = MATERIAL_FACE_U[code] * size;
		let v_edge = MATERIAL_FACE_V[code] * size;
		frame.studs = input.uv * vec2<f32>(length(u_edge), length(v_edge));
		if ((instance.flags.y & TEX_ORGANIC) != 0u && code >= 6u) {
			// Organic slopes count v along the box axes: 0.99 (|y| + |z|) of the edge, not its length
			// (organic-slopes: 0.9897-0.9900 on four wedges, from the top edge)
			frame.studs.y = input.uv.y * ORGANIC_SLOPE_SCALE * dot(abs(v_edge), vec3<f32>(1.0));
		}
		return frame;
	}
	// a part-space point relative to the box centre (studs) and the face it projects onto
	var p: vec3<f32>;
	var face: u32;
	if (mode == UV_BALL) {
		// the unit sphere's point pushed out along its ray onto the cube face
		let o = input.object_position;
		face = box_face(o);
		let g = o * (0.5 / max(abs(dot(o, FACE_NORMAL[face])), 1e-4));
		p = g * size / BALL_UV_SCALE;
	} else {
		p = (instance.part_inverse * vec4<f32>(input.world_position, 1.0)).xyz * size;
		let n = (instance.part_inverse * vec4<f32>(normalize(input.world_normal), 0.0)).xyz * size;
		face = box_face(n);
	}
	frame.face = face;
	let u_axis = MATERIAL_FACE_U[face];
	let v_axis = MATERIAL_FACE_V[face];
	// box faces count from their top-left corner, meshes from the face's centre (meshpart-relief:
	// R15's torso mesh at 4x and 1x, NCC 0.93-0.98 from the centre against -0.01 from the corner)
	let corner = select(0.5 * vec2<f32>(abs(dot(size, u_axis)), abs(dot(size, v_axis))), vec2<f32>(0.0), mode == UV_BOX);
	frame.studs = vec2<f32>(dot(p, u_axis), dot(p, v_axis)) + corner;
	frame.u_axis = u_axis;
	frame.up_axis = -v_axis;
	return frame;
}

// The Organic pattern (notes/materials.md "Organic pattern"): Roblox's noise texture, read at 0.03
// noise uv per tile on MaterialVariants (per material on built-in ones), gives k; level
// i = floor(8 k) picks two copies of the maps, shifted by sin(3 i, 7 i) and sin(3 (i + 1), 7 (i + 1))
// tiles, cross-faded linearly by fract(8 k) (organic-variant).
struct OrganicLayers {
	on: bool,
	a: vec2<f32>,
	b: vec2<f32>,
	fade: f32,
	// derivatives of the unshifted coordinate (the shifts jump where the level changes)
	dx: vec2<f32>,
	dy: vec2<f32>,
}

// `uv` already carries the part's texture offset (instance.tiling.xy); the noise reads the face's own
// tiles, shifted by the part's noise offset (instance.tiling.zw; both random per part on built-in
// materials, none on MaterialVariants).
fn organic_layers(uv: vec2<f32>, tiles: vec2<f32>, instance: Instance) -> OrganicLayers {
	var layers: OrganicLayers;
	layers.dx = dpdx(uv);
	layers.dy = dpdy(uv);
	layers.on = (instance.flags.y & TEX_ORGANIC) != 0u;
	if (layers.on) {
		let k = textureSampleLevel(organic_noise, material_sampler, tiles * instance.material.w + instance.tiling.zw, 0.0).r;
		let level = k * ORGANIC_LEVELS;
		let i = floor(level);
		layers.fade = level - i;
		layers.a = uv + sin(vec2<f32>(3.0, 7.0) * i);
		layers.b = uv + sin(vec2<f32>(3.0, 7.0) * (i + 1.0));
	}
	return layers;
}

// A pre-2022 Wang-tiled material's texture coordinate: the texture is a 4 x 4 atlas of quarter-tile
// cells, and the wang index (128 x 128, wrapping) names the atlas cell of every quarter-tile cell of
// the surface: column in red, row in alpha, 0..3 stored as multiples of 64 (material-swatches:
// Brick 280 of 280 indices, Cobblestone 68 of 70; whole-frame NCC 0.83-0.97).
fn wang_uv(uv: vec2<f32>) -> vec2<f32> {
	let cells = uv * 4.0;
	let cell = floor(cells);
	let texel = vec2<i32>(cell - 128.0 * floor(cell / 128.0));
	let index = textureLoad(wang_index, texel, 0);
	let atlas = round(vec2<f32>(index.r, index.a) * (255.0 / 64.0));
	return (atlas + cells - cell) * 0.25;
}

// The LOD of a read of a map of `size` texels with the derivatives `dx`, `dy`: the pixel's footprint is the
// ellipse they span. A read along its long axis (anisotropic) takes its short axis' LOD, unless the long one
// is more than ANISOTROPY times it (the sampler's clamp; render::ANISOTROPY); an `isotropic` one (a
// MeshPart's or SpecialMesh's own texture, `own_texture`) the longer derivative's. The derivatives' own
// lengths are that ellipse's axes only where they stand square to each other, on surfaces turned away along
// the screen's axes (fixtures/oblique-textures.luau).
const ANISOTROPY: f32 = 8.0;
fn sampled_lod(size: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>, isotropic: bool) -> f32 {
	let x = dx * size;
	let y = dy * size;
	let sum = dot(x, x) + dot(y, y);
	if (isotropic) {
		return 0.5 * log2(max(max(dot(x, x), dot(y, y)), 1e-16));
	}
	let area = abs(x.x * y.y - x.y * y.x);
	let long = sqrt(max(0.5 * (sum + sqrt(max(sum * sum - 4.0 * area * area, 0.0))), 1e-16));
	let short = max(area / long, 1e-8);
	return log2(max(long / min(long / short, ANISOTROPY), 1e-8));
}

// Mip filtering as Studio's renders show it: the two levels around the LOD, the upper weighted
// 2 (f - 0.25) clamped to 0..1 for the LOD's fraction f (a narrowed trilinear blend). material-zoom
// (slabs straight down from 6 to 96 studs) against ror's own levels: Studio shows level 0.60-0.71 at
// LOD 0.56, 0.96-1.07 at 1.06, 0.97-1.09 at 1.25 (material-swatches), 1.52-1.71 at 1.56 and
// 2.50-2.82 at 2.56 (Brick, Carpet, CeramicTiles, RoofShingles, WoodPlanks, ClayRoofTiles), with no
// LOD bias. The GPU's own blend here sits a quarter level higher (0.12 of the upper level at f =
// 0.06, all of it from 0.5 on), which the colour maps' former -0.5 bias half made up for; so each
// level is read at its whole LOD (gradients scaled to it, anisotropic filtering kept) and mixed by
// hand.
fn studio_mips(map: texture_2d<f32>, size: vec2<f32>, uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> vec4<f32> {
	return mixed_mips(map, size, uv, dx, dy, false);
}

// The two levels round the LOD, the upper weighted by its fraction where `linear` (Plastic's normal map, as a client
// reads it: render::materials::BuiltInTextures::normal_linear), else as `studio_mips` weights it.
fn mixed_mips(map: texture_2d<f32>, size: vec2<f32>, uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>, linear: bool) -> vec4<f32> {
	let lod = sampled_lod(size, dx, dy, false);
	if (lod <= 0.0) {
		return textureSampleGrad(map, material_sampler, uv, dx, dy);
	}
	let level = floor(lod);
	let scale = exp2(level - lod);
	let lower = textureSampleGrad(map, material_sampler, uv, dx * scale, dy * scale);
	let weight = select(saturate((lod - level - 0.25) * 2.0), lod - level, linear);
	// the upper level weighs nothing in the first quarter of a level: not read
	if (weight == 0.0) {
		return lower;
	}
	let upper = textureSampleGrad(map, material_sampler, uv, dx * scale * 2.0, dy * scale * 2.0);
	return mix(lower, upper, weight);
}

// A MeshPart's or SpecialMesh's own texture (TEX_ISOTROPIC) at `uv`: the sampler's own trilinear read, without
// anisotropy (fixtures/oblique-textures.luau as SpecialMeshes: 91.6 % of a client's pixels within 2 of 255 so,
// 69 % with `studio_mips`' levels and weights). Its colour map alone, so the other maps' reads carry none of it.
fn own_texture(uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> vec4<f32> {
	return textureSampleGrad(color_map, own_sampler, uv, dx, dy);
}

// A material map at `uv` (through the Wang atlas on Wang-tiled materials), or its two Organic layers
// cross-faded, filtered with the gradients of the unshifted coordinate: the Organic shifts and the
// Wang cells jump.
fn material_texel(map: texture_2d<f32>, size: vec2<f32>, uv: vec2<f32>, layers: OrganicLayers, wang: bool) -> vec4<f32> {
	return mixed_texel(map, size, uv, layers, wang, false);
}

// `material_texel`, its levels mixed linearly where `linear` (`mixed_mips`).
fn mixed_texel(map: texture_2d<f32>, size: vec2<f32>, uv: vec2<f32>, layers: OrganicLayers, wang: bool, linear: bool) -> vec4<f32> {
	if (!layers.on) {
		// the Wang index is read only for a Wang-tiled material
		var at = uv;
		if (wang) {
			at = wang_uv(uv);
		}
		return mixed_mips(map, size, at, layers.dx, layers.dy, linear);
	}
	let a = mixed_mips(map, size, layers.a, layers.dx, layers.dy, linear);
	let b = mixed_mips(map, size, layers.b, layers.dx, layers.dy, linear);
	return mix(a, b, layers.fade);
}

// A detail normal map's slopes at `uv` (render::materials::DetailNormal): layer `layer` of `detail_maps`, the two levels
// round the LOD mixed linearly by its fraction. A client reads them so, not as `studio_mips` mixes a material map's:
// fitted against Plastic's grain from 1.5 to 12 studs, the strength it takes is 0.41-0.50 so, and 0.37-0.74 through
// studio_mips' narrowed mix (at 9 and 12 studs, LOD 3.2 and 3.6, where level 4 is all but flat; 0.37-4.3 through the
// GPU's own mix). Plastic's grain (layer 0, the install's file) without anisotropy, at the longer footprint's LOD, as a
// MeshPart's own texture (`own_texture`); the packs' with it, as material maps: a slab 45 degrees off at 8 studs,
// client / ror in the finest band, Plastic 0.82-0.84 with anisotropy and 0.97-0.99 without, Slate 1.01 and 1.16,
// Concrete 1.03 and 1.18 (two sessions).
fn detail_slopes(uv: vec2<f32>, layer: i32, dx: vec2<f32>, dy: vec2<f32>) -> vec2<f32> {
	let size = vec2<f32>(textureDimensions(detail_maps).xy);
	let isotropic = layer == 0;
	let lod = max(sampled_lod(size, dx, dy, isotropic), 0.0);
	let level = floor(lod);
	var lower: vec2<f32>;
	var upper: vec2<f32>;
	if (isotropic) {
		lower = textureSampleLevel(detail_maps, own_sampler, uv, layer, level).rg;
		upper = textureSampleLevel(detail_maps, own_sampler, uv, layer, level + 1.0).rg;
	} else {
		let scale = select(exp2(level - lod), 1.0, lod <= 0.0);
		lower = textureSampleGrad(detail_maps, material_sampler, uv, layer, dx * scale, dy * scale).rg;
		upper = textureSampleGrad(detail_maps, material_sampler, uv, layer, dx * scale * 2.0, dy * scale * 2.0).rg;
	}
	return mix(lower, upper, lod - level) * 2.0 - 1.0;
}

// GGX of width α
fn distribution_ggx(n_dot_h: f32, alpha: f32) -> f32 {
	let a2 = alpha * alpha;
	let d = n_dot_h * n_dot_h * (a2 - 1.0) + 1.0;
	return a2 / (PI * d * d);
}


// What is left of a surface's sky specular (x) and metalness (y) at its view depth (notes/render.md
// "Specular fade"): Studio fades both linearly to none, at 1 / frame.specular_fade.x and .y studs
// (render::materials SPECULAR_FADE; a client's scene target, metalness and a white sky's reflection at 5-1150 studs of
// view depth, not of distance; ibl-fade: spheres as large on screen from 10 to 1000 studs, a
// white metal 1.26 x its 150-stud reflection at 10 studs, 0.09 x at 1000; ibl-distance; ibl-fade's row
// 40 deep across a 100-degree view reads as 40 at its ends, 72 studs away). The direct specular does
// not fade (sa-sun: black spheres alike from 60 and 150 studs), a normal map's relief does (shade_surface).
fn specular_fade(world_position: vec3<f32>) -> vec2<f32> {
	let depth = (frame.view_proj * vec4<f32>(world_position, 1.0)).w;
	return saturate(vec2<f32>(1.0) - depth * frame.specular_fade.xy) * frame.specular_fade.zw;
}

// The direct light, the sun's and local lights' (notes/render.md "Direct specular"), read in a Roblox client's scene
// target (0.747): the diffuse light Lambert's, (1 - m)(1 - s F) of the albedo; the specular D V F, D GGX of width
// α = mix(0.089, 1, roughness)² times (1 + α²), V = 8 / ((1 + 3 n·h)(1 + 6 v·h)) per unit of a texture's white
// (DIRECT_SPECULAR; no n·l nor n·v in it) and F = F0 + (1 - F0)(1 - v·h)⁵ with F0 = mix(0.04, albedo, m): one lobe for
// dielectrics and metals, m the metalness and s EnvironmentSpecularScale, both times the fade with the view depth.
// `wrap` raises the n·l both terms take (at most 1; a SurfaceLight's face, `local_lights`: its specular takes the
// size term as its diffuse does, notes/render.md "Local lights").
// With `bare` the same light on the surface with a black albedo comes beside it (`glint`: no diffuse, a
// metal's share rising from black; what Part.Reflectance and Glass keep on top of their mirror image,
// shade_surface).
struct Lit {
	light: vec3<f32>,
	glint: vec3<f32>,
}

fn direct_light(surface: Surface, n: vec3<f32>, v: vec3<f32>, l: vec3<f32>, radiance: vec3<f32>, wrap: f32, bare: bool) -> Lit {
	var lit: Lit;
	lit.light = vec3<f32>(0.0);
	lit.glint = vec3<f32>(0.0);
	let diffuse_cos = min(dot(n, l) + wrap, 1.0);
	// no light (in the sun's shadow, outside a cone): its terms times 0
	if (diffuse_cos <= 0.0 || all(radiance == vec3<f32>(0.0))) {
		return lit;
	}
	let between = v + l;
	let h = between / max(length(between), 1e-4);
	let v_dot_h = max(dot(v, h), 0.0);
	let rise = schlick_rise(v_dot_h);
	let f = surface.specular_f0 + (vec3<f32>(1.0) - surface.specular_f0) * rise;
	let diffuse = (1.0 - surface.metalness) * (vec3<f32>(1.0) - surface.sky_share * f) * surface.albedo / PI * diffuse_cos;
	let n_dot_l = diffuse_cos;
	if (n_dot_l <= 0.0) {
		lit.light = diffuse * radiance;
		return lit;
	}
	let lobe = direct_lobe(max(dot(n, h), 0.0), v_dot_h, surface.roughness) * n_dot_l;
	lit.light = (diffuse + lobe * f * surface.glossy) * radiance;
	if (bare) {
		let bare_f0 = surface.f0 * (1.0 - surface.metalness);
		lit.glint = (lobe * (bare_f0 + (1.0 - bare_f0) * rise)) * radiance;
	}
	return lit;
}

// What one light adds at a surface point, into the light's own share (`sum`: its light, and with `bare` its
// glint, `direct_light`) and the far surfaces' voxels (`voxels`); nothing at all beyond its Range and its
// voxels' reach (lights.wgsl `local_light_share`)
fn local_light(index: u32, surface: Surface, world_position: vec3<f32>, n: vec3<f32>, v: vec3<f32>, geometric_normal: vec3<f32>, far: f32, distant: f32, read_at: vec3<f32>, bare: bool, sum: ptr<function, Lit>, voxels: ptr<function, vec3<f32>>) {
	let share = local_light_share(index, world_position, geometric_normal, far, distant, read_at);
	*voxels += share.voxels;
	let lit = direct_light(surface, n, v, share.l, share.radiance, share.wrap, bare);
	(*sum).light += lit.light;
	(*sum).glint += lit.glint;
}

// The local lights' light on a surface, and with `bare` their glint (`direct_light`: the lights' voxels give a
// black albedo nothing)
fn local_lights(surface: Surface, world_position: vec3<f32>, n: vec3<f32>, v: vec3<f32>, geometric_normal: vec3<f32>, pixel: vec2<f32>, bare: bool) -> Lit {
	var sum: Lit;
	sum.light = vec3<f32>(0.0);
	sum.glint = vec3<f32>(0.0);
	// a view with no local light: nothing, without the reach, the cluster and the voxels (no field is baked
	// without lights, and the lights' own voxels are none)
	if (frame.counts.x == 0u) {
		return sum;
	}
	// far from the camera the lights' voxels light surfaces instead, read 6 studs out along the
	// geometric normal whichever way the surface faces, no shadows, the diffuse alone (light-far: walls
	// and a ball lit by PointLights of Range 8-60 1,000-2,400 studs off, rms 0.015 of full strength;
	// SurfaceLights from their face's nearest point), taking over linearly from 580 to 600 studs from
	// the camera (light-far switch, straddle: halfway at 590 whatever the light's own distance). A
	// light placed with a playback never gets there (light-latency: a wall 1,000 studs off stays dark
	// 0.1-4 s after its light is placed, while particles near the camera take theirs at once; the
	// benchmark's sky dome as drawn with no light). Under LightingStyle Soft (frame.counts.w 1) every
	// surface takes them the same way, whatever its distance (fixtures/lighting-style.luau: the engine's
	// frames of Point-, Spot- and SurfaceLights over floors, walls and a ball 40 studs from the camera,
	// with Shadows or not, 89-98 % of the lit pixels within 2 of 255 and 99.8-100 % within 8 where
	// nothing stands near the light; no shadow maps, no n·l, no specular)
	let reach = local_light_reach(world_position);
	let far = reach.x;
	let distant = reach.y;
	let read_at = world_position + geometric_normal * 6.0;
	// from the voxels, short of the far surfaces' distance (where a light placed with a playback still
	// counts in full), the view's baked field holds them all in one sample (render::voxel_field;
	// voxel_read.wgsl) where it holds the point; the lights' own voxels below otherwise
	if (lights_from_voxels() && far <= 0.0) {
		let field = voxel_field_light(read_at);
		if (field.w > 0.0) {
			sum.light = surface.diffuse_weight * surface.albedo * field.rgb * VOXEL_LIGHT_SURFACES;
			return sum;
		}
	}
	var voxels = vec3<f32>(0.0);
	// the cluster's lights, lowest first: the view's own order; a view without clusters walks every
	// light the same way (one copy of the light's code in the shader)
	let count = frame.counts.x;
	let clustered = frame.light_clusters.w > 0.0;
	let words = select((count + 31u) / 32u, u32(frame.light_clusters.w), clustered);
	let first = select(0u, light_cluster(world_position, pixel) * words, clustered);
	for (var word = 0u; word < words; word++) {
		let left = count - word * 32u;
		var bits = select(select(0xffffffffu, (1u << left) - 1u, left < 32u), light_clusters[first + word], clustered);
		while (bits != 0u) {
			let i = word * 32u + firstTrailingBit(bits);
			bits &= bits - 1u;
			local_light(i, surface, world_position, n, v, geometric_normal, far, distant, read_at, bare, &sum, &voxels);
		}
	}
	sum.light = sum.light * (1.0 - far) + surface.diffuse_weight * surface.albedo * voxels * (VOXEL_LIGHT_SURFACES * select(far, 1.0, lights_from_voxels()));
	sum.glint = sum.glint * (1.0 - far);
	return sum;
}

// ForceField (notes/render.md "ForceField"): unlit, radiance `radiance` · c² (albedo is c²), blended
// like other transparency in Roblox's gamma-2 space with an alpha of (1 - Transparency) times a glow,
// capped at 1: the square of the larger of a rim, 1 - 2 n·v, and a contact, 1 - 3 times the studs of view
// depth to the opaque surface behind, and 0.05 at the least. Read in a Roblox client's scene target (0.747):
// slabs turned 0-89 degrees over black and white (the square root of the alpha within 0.005 of 1 - 2 n·v), and
// blocks 0.005-0.5 studs in front of a wall at 15-100 studs (rms 0.0007 in the alpha; 0.0065 as the glow^1.7
// of 0.27 studs before). Both faces draw. TextureIDs only show as an animated band (forcefield-time), so the
// rest state drawn here is untextured.
const FORCEFIELD_ALPHA: f32 = 0.05;
const FORCEFIELD_RIM: f32 = 2.0;
const FORCEFIELD_CONTACT: f32 = 3.0;

fn forcefield(albedo: vec3<f32>, radiance: f32, opacity: f32, n_dot_v: f32, gap: f32) -> vec4<f32> {
	let glow = max(saturate(1.0 - n_dot_v * FORCEFIELD_RIM), saturate(1.0 - gap * FORCEFIELD_CONTACT));
	let alpha = min(opacity * max(FORCEFIELD_ALPHA, glow * glow), 1.0);
	return vec4<f32>(albedo * radiance, max(alpha, 0.0));
}

// The view-depth distance (studs) from a fragment to the opaque surface behind it: the projection is
// reversed-Z infinite, depth = near / view depth (camera_position.w is near; nothing behind reads 0). A
// client keeps the depth behind as a 65535th of 500 studs, to the nearest (a 0.0076-stud step).
const DEPTH_STEPS: f32 = 131.07;

fn depth_gap(position: vec4<f32>) -> f32 {
	let near = frame.camera_position.w;
	let behind = near / max(textureLoad(scene_depth, vec2<i32>(position.xy), 0), 1e-9);
	let kept = select(behind, floor(behind * DEPTH_STEPS + 0.5) / DEPTH_STEPS, behind < 500.0);
	return kept - near / max(position.z, 1e-9);
}

// Where a surface reads its material maps (shade_surface; the residency feedback, fs_residency): its
// material frame, the coordinate with its Organic layers (and their derivatives) and whether it goes
// through the Wang atlas, and a decal's face and own coordinate on it.
struct MaterialCoordinates {
	material: MaterialFrame,
	uv: vec2<f32>,
	organic: OrganicLayers,
	wang: bool,
	face: u32,
	bind_pose: bool,
	mesh_uv_decal: bool,
	face_only: bool,
	decal_uv: vec2<f32>,
}

fn material_coordinates(input: VertexOutput, instance: Instance, is_decal: bool) -> MaterialCoordinates {
	let flags = instance.flags.y;
	let material = material_frame(input, instance);
	let tiles = material.studs / max(instance.size.w, 1e-3);
	// plus the material's per-part offset (instance.tiling.xy on parts)
	let projected = tiles + select(vec2<f32>(0.0), instance.tiling.xy, (flags & TEX_DECAL) == 0u);
	var uv = select(input.uv, projected, (flags & TEX_MATERIAL) != 0u);
	// decals: project the part's box face onto the surface (a posed skinned mesh's from its bind pose:
	// `vs_decal_bind`)
	let face = min(instance.flags.z, 5u);
	let bind_pose = (flags & TEX_DECAL_BIND) != 0u;
	let decal_point = select(input.world_position, (instance.model * vec4<f32>(input.object_position, 1.0)).xyz, bind_pose);
	let box_position = (instance.part_inverse * vec4<f32>(decal_point, 1.0)).xyz;
	let face_u = dot(box_position, FACE_RIGHT[face]) + 0.5;
	let face_v = dot(box_position, FACE_DOWN[face]) + 0.5;
	let mesh_uv_decal = (flags & TEX_DECAL_MESH_UV) != 0u;
	let face_only = (flags & TEX_DECAL_FACE_ONLY) != 0u;
	var decal_uv = select(vec2<f32>(face_u, face_v), input.uv, mesh_uv_decal);
	if ((flags & TEX_DECAL_TILED) != 0u) {
		// studs across the face from its top-left corner (a MeshPart's: from its centre; a classic
		// head's: uv units) plus the offsets, per tile (decal-meshes: the offsets move the image up and
		// to the left)
		let width = abs(dot(instance.size.xyz, FACE_RIGHT[face]));
		let height = abs(dot(instance.size.xyz, FACE_DOWN[face]));
		var position = select(vec2<f32>(face_u * width, face_v * height), input.uv, mesh_uv_decal);
		if (face_only) {
			// a Ball's or Cylinder's face counts its studs before the push onto the round shape
			// (decal-shapes: 1-stud tiles 0.5 studs a square across a ball's middle, 0.3 at its face's rim)
			position = input.uv * vec2<f32>(width, height);
		}
		if ((flags & TEX_DECAL_CENTERED) != 0u) {
			position -= vec2<f32>(width, height) * 0.5;
		}
		decal_uv = (position + instance.tiling.zw) / max(instance.tiling.xy, vec2<f32>(1e-3));
	}
	// a Decal's UVOffset and UVScale map the face's uv to its image's: uv * UVScale + UVOffset (decals on
	// 4-stud blocks: at scale 2 the image shows at half size in the face's top-left quarter, at offset
	// 0.25 it moves left by a quarter of the face); the face's own extent still bounds it, the image's
	// edges held past its own
	var image_uv = decal_uv;
	if ((flags & TEX_DECAL_UV) != 0u) {
		image_uv = decal_uv * instance.tiling.xy + instance.tiling.zw;
	}
	uv = select(uv, image_uv, is_decal);
	let organic = organic_layers(uv, tiles, instance);
	let wang = (flags & TEX_WANG) != 0u;
	var coordinates: MaterialCoordinates;
	coordinates.material = material;
	coordinates.uv = uv;
	coordinates.organic = organic;
	coordinates.wang = wang;
	coordinates.face = face;
	coordinates.bind_pose = bind_pose;
	coordinates.mesh_uv_decal = mesh_uv_decal;
	coordinates.face_only = face_only;
	coordinates.decal_uv = decal_uv;
	return coordinates;
}

// Whether a decal leaves out this fragment of its part's surface (it draws nothing there): on a
// Ball's or Cylinder's face only where the shape's face is its own; else only where the surface
// faces the decal's side (the box face itself on blocks), and inside the face for a Decal; on a
// MeshPart only where its normal points most nearly that way in the part (its bind pose's on a posed
// skinned mesh: `vs_decal_bind`). Its image's texels decide none of it.
fn decal_left_out(input: VertexOutput, instance: Instance, coordinates: MaterialCoordinates) -> bool {
	let flags = instance.flags.y;
	let face = coordinates.face;
	if (coordinates.face_only && min(u32(round(input.color.a * 255.0)), 8u) != face) {
		return true;
	}
	if (!coordinates.mesh_uv_decal) {
		let part_normal = normalize((instance.part_inverse * vec4<f32>(normalize(input.world_normal), 0.0)).xyz);
		let outside = (flags & TEX_DECAL_TILED) == 0u && (any(coordinates.decal_uv < vec2<f32>(0.0)) || any(coordinates.decal_uv > vec2<f32>(1.0)));
		var turned_away = dot(part_normal, FACE_NORMAL[face]) <= 1e-3;
		if ((flags & TEX_DECAL_DOMINANT) != 0u) {
			let surface_normal = select(normalize(input.world_normal), (instance.normal_matrix * vec4<f32>(input.object_normal, 0.0)).xyz, coordinates.bind_pose);
			// the box's inverse divides each axis by the box's size: times it, the part's own axes
			turned_away = box_face((instance.part_inverse * vec4<f32>(surface_normal, 0.0)).xyz * instance.size.xyz) != face;
		}
		return turned_away || outside;
	}
	return false;
}

// `occluded`: opaque surfaces take the ambient occlusion (render::ao); transparent ones are not in it.
// The entry point fixes `is_decal`, so ordinary surfaces have no decal discard path and can
// reject hidden fragments before material sampling and lighting.
// How far the view's focus is from the box round the part's cluster (render::cluster_boxes): a Roblox client decides how a
// part is lit near the focus by its cluster, the parts whose middles share a 128 x 64 x 128-stud cell of the world
// (fixtures/quality-levels.luau `kinds` focus sweeps at levels 5-21: the clusters' boxes separate every plate, top and side
// lit per pixel or by vertex, the parts' own boxes 2-32 of 75-165 of them; `chunk`, `cluster`)
fn cluster_distance(instance: Instance) -> f32 {
	let focus = frame.quality_focus.xyz;
	return length(max(instance.cluster_low.xyz - focus, vec3<f32>(0.0)) + max(focus - instance.cluster_high.xyz, vec3<f32>(0.0)));
}

// The view's graphics quality shading at a surface (notes/render.md "Graphics quality levels", frame.quality_shading):
// x the share of the high-quality shading (1 within 3/4 of the level's radius from the camera, 0 past 5/4 of it), y 1
// where the surface's cluster is farther from the focus than the level lights per pixel, so it takes the lowest shading
// (no specular, the sky's light the same from every side)
fn shading_tier(world_position: vec3<f32>, instance: Instance) -> vec2<f32> {
	let q = frame.quality_shading;
	let distance = length(world_position - frame.camera_position.xyz);
	let high = saturate((q.y - distance) / max(q.y - q.x, 1e-3));
	var lowest = 0.0;
	if (q.z < 1e8) {
		lowest = select(0.0, 1.0, cluster_distance(instance) >= q.z);
	}
	return vec2<f32>(select(high, 0.0, lowest > 0.5), lowest);
}

// Whether a part takes the sun as the parts round the view's focus do, faces turned away from it unlit: its cluster within
// frame.quality_focus.w of the focus (crate::quality::Quality::back_light_radius; notes/render.md "Graphics quality
// levels", "Faces turned from the sun")
fn near_sun(instance: Instance) -> bool {
	return cluster_distance(instance) < frame.quality_focus.w;
}

// The sun's share on a face turned away from it, past the near sun's radius: shadow.wgsl `sun_back_share` through the light
// grid's voxel sun as the face reads it (a client's wall facing away from the sun on a floor reads darker near the floor's
// voxels, and evenly without GlobalShadows)
fn back_sun(position: vec3<f32>, geometric_normal: vec3<f32>, n: vec3<f32>, instance: Instance) -> f32 {
	let share = sun_back_share(dot(n, frame.sun_direction.xyz));
	if (share <= 0.0 || near_sun(instance)) {
		return 0.0;
	}
	return share * light_grid_sun(position, geometric_normal) * cloud_sun(position);
}

fn shading_term(bit: u32) -> bool {
	return (u32(frame.quality_shading.w) & bit) != 0u;
}

fn shade_surface(input: VertexOutput, front_facing: bool, occluded: bool, is_decal: bool) -> vec4<f32> {
	let instance = instances[input.instance];
	// the level's shading here: how much of the high-quality shading, and whether the lowest
	let tier = shading_tier(input.world_position, instance);
	let high = tier.x;
	let lowest = tier.y > 0.5;
	let flags = instance.flags.y;
	let shading = instance.flags.x;
	var surface: Surface;
	var base = instance.color.rgb;
	var alpha = instance.color.a;
	// in a ViewportFrame a MeshPart's vertex alpha is the image's (fs_opaque)
	if ((flags & TEX_VERTEX_ALPHA) != 0u) {
		alpha *= input.color.a;
	}
	// a MeshPart's FileMesh vertex colours multiply its colour before the decode, so its albedo by
	// their square (mesh-vertex-colors: gray 117 vertices darken lit Plastic to 0.21-0.23, Neon to
	// 0.044-0.054 = 0.21²); its own colour map's too, which replaces that colour (instance.color white)
	let vertex_tint = input.color.rgb * input.color.rgb;
	if ((flags & TEX_VERTEX_TINT) != 0u) {
		base *= vertex_tint;
	}
	// Keep the coordinate derivatives above the material branches; maps whose values are unused
	// need no reads, even though their bind slots still hold the defaults.
	let coordinates = material_coordinates(input, instance, is_decal);
	let material = coordinates.material;
	let uv = coordinates.uv;
	let organic = coordinates.organic;
	let wang = coordinates.wang;
	// where a decal leaves its part's surface out, before any map is read there (the reads take
	// explicit gradients, so the fragments left as helpers keep their quads' derivatives)
	if (is_decal && decal_left_out(input, instance, coordinates)) {
		discard;
	}
	var raw_texel = vec4<f32>(1.0);
	if ((flags & TEX_ISOTROPIC) != 0u) {
		raw_texel = own_texture(uv, organic.dx, organic.dy);
	} else if ((flags & TEX_COLOR) != 0u) {
		raw_texel = material_texel(color_map, material_info.sizes[0].xy, uv, organic, wang);
	}
	// far tiling (pre-2022 Slate, Concrete, Granite, CorrodedMetal, Salt; 2022 Granite, Fabric, Salt,
	// Cobblestone): the colour map blends into larger tiles linearly with view depth (material-far: the
	// same weight through 15, 30 and 60 degree fields of view and across the frame), in
	// stored values before decoding (it darkens the swatches as measured: Granite 0.932, predicted 0.945;
	// CorrodedMetal 0.977 / 0.975)
	let far = select(0.0, instance.texture.x, (flags & TEX_MATERIAL) != 0u);
	let view_depth = (frame.view_proj * vec4<f32>(input.world_position, 1.0)).w;
	if (far > 0.0 && (flags & TEX_COLOR) != 0u) {
		let far_texel = studio_mips(color_map, material_info.sizes[0].xy, uv * far, organic.dx * far, organic.dy * far);
		raw_texel = vec4<f32>(mix(raw_texel.rgb, far_texel.rgb, saturate(view_depth * instance.texture.y)), raw_texel.a);
	}
	// colour textures are stored raw; Roblox decodes them with a square (gamma 2.0), material colour
	// maps with the sRGB curve (material-swatches: flat-lit swatches against their packs)
	// and every colour texture lands 2.9 % darker than its decode (texture-decode: Decal, TextureID
	// and SpecialMesh textures 0.968 / 0.974 / 0.973 of ror's radiance per channel, constant over the
	// range; material-swatches: material maps 0.966-0.972)
	// (the sRGB curve's powers only for a map that takes it)
	var decoded = raw_texel.rgb * raw_texel.rgb;
	if ((flags & TEX_SRGB) != 0u) {
		decoded = srgb_to_linear(raw_texel.rgb);
	}
	let texel = vec4<f32>(decoded * TEXTURE_ALBEDO_SCALE, raw_texel.a);
	var normal_sample = vec4<f32>(0.5, 0.5, 1.0, 1.0);
	if ((flags & TEX_NORMAL) != 0u) {
		normal_sample = mixed_texel(normal_map, material_info.sizes[0].zw, uv, organic, wang, instance.specular.z > 0.5);
		// Foil's normal map blends into its far tiling (a negative instance.texture.x) linearly with view depth, as the
		// colour maps above (render::materials FOIL_FAR: crumples 4 x as large past a few hundred studs)
		if (far < 0.0) {
			let far_normal = studio_mips(normal_map, material_info.sizes[0].zw, uv * -far, organic.dx * -far, organic.dy * -far);
			normal_sample = mix(normal_sample, far_normal, saturate(view_depth * instance.texture.y));
		}
	}
	var normal_texel = normal_sample.xyz;
	if ((flags & (TEX_NORMAL_DXT5NM | TEX_NORMAL_RG)) != 0u) {
		let xy = select(normal_sample.rg, vec2<f32>(normal_sample.a, normal_sample.g), (flags & TEX_NORMAL_DXT5NM) != 0u) * 2.0 - 1.0;
		normal_texel = vec3<f32>(xy, sqrt(saturate(1.0 - dot(xy, xy)))) * 0.5 + 0.5;
	}
	// surface types (Plastic primitives): the face's group of the atlas, a tile per 2 x 2 studs from
	// the face's top-left corner (surfaces: map-odd2, map-rotated); on a Ball at its cube face's own scale,
	// not its textures' BALL_UV_SCALE (fixtures/screen-guis.luau "vp-studs" in a 0.747 client, the frame and the
	// same parts in the world alike: a ball's stud ring a mean 5.8 of 255 off over its 100 x 75 px, 2.7 at the
	// face's scale; blocks and cylinders unchanged)
	let surface_group = select((instance.flags.z >> (4u * SURFACE_FACE[min(material.face, 8u)])) & 15u, 0u, (flags & TEX_DECAL) != 0u);
	var surface_studs = material.studs;
	if (instance.flags.w == UV_BALL) {
		let corner = 0.5 * vec2<f32>(abs(dot(instance.size.xyz, MATERIAL_FACE_U[material.face])), abs(dot(instance.size.xyz, MATERIAL_FACE_V[material.face])));
		surface_studs = (material.studs - corner) * BALL_UV_SCALE + corner;
	}
	let surface_tiles = surface_studs * 0.5;
	let surface_uv = vec2<f32>(fract(surface_tiles.x), (f32(max(surface_group, 1u) - 1u) * 4.0 + 1.0 + fract(surface_tiles.y)) / SURFACE_ATLAS_TILES);
	let surface_scale = vec2<f32>(1.0, 1.0 / SURFACE_ATLAS_TILES);
	let surface_dx = dpdx(surface_tiles) * surface_scale;
	let surface_dy = dpdy(surface_tiles) * surface_scale;
	var surface_albedo_texel = 1.0;
	var surface_normal_texel = vec4<f32>(0.5);
	if (surface_group != 0u) {
		surface_albedo_texel = textureSampleGrad(surface_albedo, material_sampler, surface_uv, surface_dx, surface_dy).r;
		surface_normal_texel = textureSampleGrad(surface_normal, material_sampler, surface_uv, surface_dx, surface_dy);
	}
	var metalness_texel = 0.0;
	if ((flags & TEX_METALNESS) != 0u) {
		metalness_texel = material_texel(metalness_map, material_info.sizes[1].xy, uv, organic, wang).r;
	}
	var roughness_sample = vec4<f32>(1.0);
	if ((flags & TEX_ROUGHNESS) != 0u) {
		roughness_sample = material_texel(roughness_map, material_info.sizes[1].zw, uv, organic, wang);
	}
	let roughness_texel = select(roughness_sample.r, roughness_sample.g, (flags & TEX_ROUGHNESS_GREEN) != 0u);
	var emissive_sample = vec4<f32>(0.0);
	if ((flags & TEX_EMISSIVE) != 0u) {
		emissive_sample = material_texel(emissive_map, material_info.sizes[2].xy, uv, organic, wang);
	}
	var emissive_texel = select(emissive_sample.rgb, emissive_sample.bbb, (flags & TEX_EMISSIVE_BLUE) != 0u);
	if ((flags & TEX_EMISSIVE_RED) != 0u) {
		emissive_texel = emissive_sample.rrr;
	}
	// a union with UsePartColor off shows its source parts' colours, decoded with a square, instead of
	// the part's (union-sources "chair-partcolor-off-red", "suntemple")
	if ((flags & TEX_VERTEX_COLOR) != 0u) {
		base = input.color.rgb * input.color.rgb;
	}
	// the colour map as decoded, before the textures' 2.9 % loss; under a SurfaceAppearance's TintMask
	// with its Color mixed in (the glow takes it)
	var colour_map = texel.rgb / TEXTURE_ALBEDO_SCALE;
	if ((flags & TEX_COLOR) != 0u) {
		if ((flags & TEX_ALPHA_OVERLAY) != 0u) {
			// a SurfaceAppearance in AlphaMode Overlay (and a body part's composite): the part colour and
			// the tinted map mixed by the map's alpha in Roblox's gamma-2 colour space, then squared
			// (particle-sa-blend neon-overlay: a dark gray part under the cones' orange-tinted map, every
			// tenth of alpha within 1 of 255 of Studio's, where the linear mix read up to 15 over;
			// overlay-light: a light gray part under it tinted dark blue). The vertex colours tint only the
			// part colour the map reveals (fixtures/vertex-colour-maps.luau in a Roblox 0.747 client: an
			// Overlay map at alpha 0.5 as the gamma-2 mix of Color x colour and the map, within 3 %)
			let map = texel.rgb * instance.tint.rgb;
			let mixed = mix(sqrt(base), sqrt(map), texel.a);
			base = mixed * mixed;
		} else if ((flags & TEX_ALPHA_TINTMASK) != 0u && (flags & TEX_MATERIAL) != 0u) {
			// built-in packs: the part colour mixed towards white by the alpha in Roblox's gamma-2
			// colour space, then squared (material-tint: black, gray and blue Brick, CeramicTiles,
			// Carpet and WoodPlanks per pixel, rms 0.0095 against 0.071 for a linear mix)
			let tint = mix(vec3<f32>(1.0), sqrt(base), texel.a);
			base = texel.rgb * tint * tint;
		} else if ((flags & TEX_ALPHA_TINTMASK) != 0u) {
			// a SurfaceAppearance: the stored texel times Color mixed from white by the alpha, both as
			// stored, then decoded as the map is (tintmask-ramp: an 8-step alpha ramp of (0.8, 0.5, 0.3)
			// under Color (0.3, 0.6, 0.9) within 2.1 of 255 of that mix on average, the gamma-2 mix 3.4,
			// the linear mix 6.8)
			let stored = raw_texel.rgb * mix(vec3<f32>(1.0), sqrt(instance.color.rgb), texel.a);
			colour_map = stored * stored;
			if ((flags & TEX_SRGB) != 0u) {
				colour_map = srgb_to_linear(stored);
			}
			base = colour_map * TEXTURE_ALBEDO_SCALE;
		} else {
			// a MeshPart's or SpecialMesh's own texture replaces its colour (a MeshPart's vertex colours tint
			// it as they tint the colour: fixtures/vertex-colour-maps.luau in a Roblox 0.747 client, quads of
			// four vertex colours under white and (204, 153, 102) EditableImages and a white built-in
			// TextureID within 1 of 255 of texel² x 0.971 x colour², whatever the part's Color); a
			// SurfaceAppearance's map in AlphaMode Transparency multiplies the appearance's Color
			base *= texel.rgb;
			// a built-in pack's alpha is never coverage (Glass's colour map is 0.002 on average, and
			// Studio's glass panes show at every Transparency; material-glass), nor a part's own texture's up
			// to OPAQUE_TRANSPARENCY (TEX_ALPHA_IGNORED)
			alpha *= select(texel.a, 1.0, (flags & (TEX_MATERIAL | TEX_ALPHA_IGNORED)) != 0u);
		}
	}
	if (surface_group != 0u) {
		// decoded with a square, relative to the tile's flat background (128): stud tops 1.14x,
		// outlines 0.69x, Inlet floors 0.41x, whatever the part colour (surfaces: flat runs)
		let tile = surface_albedo_texel * (255.0 / 128.0);
		base *= tile * tile;
	}
	surface.albedo = base;
	surface.alpha = alpha;
	surface.roughness = instance.params.x;
	surface.metalness = instance.params.y;
	if ((flags & TEX_ROUGHNESS) != 0u) {
		surface.roughness = roughness_texel;
	}
	if ((flags & TEX_METALNESS) != 0u) {
		surface.metalness = metalness_texel;
	}
	// 2022 Foil's lobe widens with the view depth: α = roughness² grows from instance.lobe.y² by instance.lobe.x a
	// stud (render::materials FOIL_LOBE: sharp glints off its crumples up close, a wide sheen far away)
	if (instance.lobe.x > 0.0 && (flags & TEX_ROUGHNESS) == 0u) {
		surface.roughness = sqrt(instance.lobe.y * instance.lobe.y + instance.lobe.x * view_depth);
	}
	surface.roughness = clamp(surface.roughness, 0.0, 1.0);
	surface.f0 = instance.specular.x;
	// EnvironmentSpecularScale s makes metals metallic: a surface is metalness · s metallic times the
	// fade, for the sun's and the sky's specular and for its diffuse (ibl-scale at 150 studs, where the
	// fade leaves 0.88: a white metal's sky specular grows as s (0.04 + 0.96 · 0.88 s), metals keep 12 %
	// of their diffuse at s = 1; ibl-fade: none at 10 studs, 45 % at 700)
	// a constraint's pieces (SHADING_ADORN) show none of the sky's specular nor the lights' (constraint-visuals in a 0.747
	// client: Really red pieces read 216, 2, 2 where SmoothPlastic's specular gave ror's 217, 16, 20 before the sky), and
	// take no occlusion
	let adorn = shading == SHADING_ADORN;
	let specular_scale = select(frame.environment.y, 0.0, adorn);
	surface.glossy = select(1.0, 0.0, adorn);
	let fade = specular_fade(input.world_position);
	var map_metalness = surface.metalness;
	// below the high-quality shading metals are drawn as any surface, their colour maps alone (each lower shading's
	// change in a branch of its own: the high-quality shading's arithmetic stays as it is, to the bit)
	if (shading_term(64u) && high < 1.0) {
		map_metalness *= high;
	}
	surface.metalness = fade.y * map_metalness * specular_scale;
	// the sky specular's level: s and the fade
	let sky_specular = fade.x * specular_scale;
	// (a metal's F0 is its colour as a texture has it, which ror's albedo is PART_ALBEDO under)
	let f0 = mix(vec3<f32>(surface.f0), surface.albedo * PART_ALBEDO, surface.metalness);
	surface.specular_f0 = f0;
	// the sun's and local lights' diffuse gives up what the surface reflects of them (`direct_light`), s and the fade
	// of it; where there is no half vector what the sky specular reflects head-on
	surface.sky_share = sky_specular;
	surface.diffuse_weight = (1.0 - surface.metalness) * (vec3<f32>(1.0) - sky_specular * f0);

	var n = normalize(input.world_normal);
	if (!front_facing) {
		n = -n;
	}
	// a pre-2022 material's detail normal map, instance.lobe.z studs a tile in the material's face frame from its texture
	// offset (render::materials::DetailNormal)
	let detail = instance.lobe.z > 0.0 && !is_decal;
	if ((flags & (TEX_NORMAL | TEX_FLAT_NORMAL)) != 0u || surface_group != 0u || detail) {
		var t = normalize(input.world_tangent.xyz - n * dot(n, input.world_tangent.xyz));
		var b = cross(n, t) * input.world_tangent.w;
		if (((flags & TEX_MATERIAL) != 0u || surface_group != 0u) && dot(material.u_axis, material.u_axis) > 0.5) {
			// projected material textures and surface tiles (laid in the same face frame, also on a Plastic
			// without textures): the projection face's axes, onto the surface
			let u_world = (instance.model * vec4<f32>(material.u_axis, 0.0)).xyz;
			let up_world = (instance.model * vec4<f32>(material.up_axis, 0.0)).xyz;
			t = normalize(u_world - n * dot(n, u_world) + vec3<f32>(1e-6, 0.0, 0.0));
			b = cross(n, t) * select(-1.0, 1.0, dot(cross(n, t), up_world) >= 0.0);
		}
		var sample = select(vec3<f32>(0.0, 0.0, 1.0), normal_texel * 2.0 - 1.0, (flags & TEX_NORMAL) != 0u);
		// a SurfaceAppearance without a NormalMap has a client's flat one, whose 128 of 255 is not quite the middle
		// (its smooth lobes stand 1/255 off along u and up in the scene target, as an EditableImage of (128, 128, 255)'s)
		if ((flags & TEX_FLAT_NORMAL) != 0u) {
			sample = vec3<f32>(1.0 / 255.0, 1.0 / 255.0, 1.0);
		}
		// texture detail only in the high-quality shading
		if (shading_term(2u) && high < 1.0) {
			sample = vec3<f32>(sample.xy * high, sample.z);
		}
		if ((flags & TEX_MATERIAL) != 0u) {
			// a built-in pack's strength from the view depth instance.tint.w on; nearer, Foil's grows as (depth / that
			// depth) to the power instance.texture.w (render::materials::BuiltInTextures::normal_falloff)
			var strength = instance.specular.w;
			if (instance.texture.w != 0.0) {
				strength *= pow(clamp(view_depth, 1.0, instance.tint.w) / instance.tint.w, instance.texture.w);
			}
			sample = vec3<f32>(sample.xy * strength, sample.z);
		}
		if (detail) {
			// its slopes, times instance.lobe.w, over the material's relief (whiteout blend), texture detail as the rest
			let per_tile = instance.size.w / instance.lobe.z;
			var slopes = detail_slopes(material.studs / instance.lobe.z + instance.tiling.xy, i32(instance.specular.y), organic.dx * per_tile, organic.dy * per_tile) * instance.lobe.w;
			if (shading_term(2u) && high < 1.0) {
				slopes *= high;
			}
			sample = vec3<f32>(sample.xy + slopes, sample.z * sqrt(saturate(1.0 - dot(slopes, slopes))));
		}
		if (surface_group != 0u) {
			// the tile's relief over the material's (whiteout blend)
			let relief = vec2<f32>(surface_normal_texel.a, surface_normal_texel.g) * 2.0 - 1.0;
			sample = vec3<f32>(sample.xy + relief, sample.z * sqrt(saturate(1.0 - dot(relief, relief))));
		}
		// the relief flattens with the view depth as the metalness fades (a client's scene target, EditableImages of one
		// direction from 5 to 1260 studs: the texel mixed into (0, 0, 1) by 1 - depth / 1200, its blue channel with it)
		sample = mix(vec3<f32>(0.0, 0.0, 1.0), sample, fade.y);
		n = normalize(t * sample.x + b * sample.y + n * sample.z);
	}
	surface.normal = n;

	if (shading == SHADING_NEON) {
		// 25 · c⁴ per channel (albedo is c²; neon-colors), capped with every surface in `shade`; in a ViewportFrame's
		// world a share of it and the little light every surface there shows (frame.ambient.w; render::environment::viewport_floor)
		return vec4<f32>(surface.albedo * surface.albedo * instance.params.w + frame.ambient.w, alpha);
	}
	if (shading == SHADING_UNLIT) {
		return vec4<f32>(surface.albedo, alpha);
	}
	if (shading == SHADING_FORCEFIELD) {
		// both faces draw; the interpolated normal against the view ray (instance.color.a holds 1 -
		// Transparency unclamped)
		let view = normalize(frame.camera_position.xyz - input.world_position);
		return forcefield(surface.albedo, instance.params.w, alpha, abs(dot(normalize(input.world_normal), view)), depth_gap(input.clip));
	}
	if (shading == SHADING_JOINT) {
		// a Hinge's or Motor's pin and disc: their colour as shown times their light by vertex (`joint_light`)
		let shown = sqrt(surface.albedo) * input.vertex_glint;
		return vec4<f32>(shown * shown, alpha);
	}

	// Part.Reflectance (reflectance): a mirror image of the sky lit by half the diffuse light there,
	// blended over the diffuse shading (direct and sky specular stay on top); metals show none
	var reflectance = instance.params.z * (1.0 - map_metalness);
	if (shading_term(8u) && high < 1.0) {
		reflectance *= high;
	}
	// it and Glass keep the sun's and the local lights' specular on top: the lights give it beside their light
	let bare = reflectance > 0.0 || shading == SHADING_GLASS;
	let v = normalize(frame.camera_position.xyz - input.world_position);
	// the geometric normal of the side drawn (double-sided meshes show both)
	let geometric_normal = normalize(input.world_normal) * select(-1.0, 1.0, front_facing);
	// OutdoorAmbient only as far as the light grid sees the sky (Ambient everywhere: lightgrid)
	let light_grid_sky_sample = light_grid_sky(input.world_position, geometric_normal);
	let sky_open = light_grid_sky_sample.x;
	// past the sun's shadow maps the sun reaches as far as the grid lets it through
	let shadow = sun_shade(input.world_position, geometric_normal) * cloud_sun(input.world_position);
	let sun = direct_light(surface, n, v, frame.sun_direction.xyz, frame.sun_color.rgb * (shadow * SURFACE_SUN), 0.0, bare);
	var color = sun.light;
	if (lowest && shading_term(32u)) {
		// the lowest shading: diffuse light, and its glint lit by vertex, shaded here
		color = surface.diffuse_weight * surface.albedo / PI * max(dot(n, frame.sun_direction.xyz), 0.0) * frame.sun_color.rgb * (shadow * SURFACE_SUN);
		color += input.vertex_glint * shadow;
	}
	// faces turned from the sun, past the near sun's radius of the focus
	let back = back_sun(input.world_position, geometric_normal, n, instance);
	if (back > 0.0) {
		color += surface.diffuse_weight * surface.albedo / PI * back * frame.sun_color.rgb * SURFACE_SUN;
	}
	let local = local_lights(surface, input.world_position, n, v, geometric_normal, input.clip.xy, bare);
	color += local.light;
	let lit = color;

	// ambient: the flat Ambient / OutdoorAmbient terms plus the sky's irradiance
	let n_dot_v = max(dot(n, v), 1e-4);
	// flat ambient: no Fresnel or view dependence (ambient-cubes), the full albedo on metals whatever
	// the sky specular (material-swatches; ibl-scale: what it adds is the same at every s).
	let flat_ambient = flat_ambient_light(light_grid_sky_sample);
	// Studio's screen-space ambient occlusion darkens the flat ambient and the sky's diffuse light,
	// not the sun or local lights (ao-gap: identical profiles under Ambient, OutdoorAmbient and the
	// sky's light, none under the sun or a PointLight), nor Glass, which occludes what is behind it at
	// Transparency 0 but takes none itself (ao-sees: a bar half a stud in front of a Glass tile leaves
	// it at 1.01 of its unoccluded light where ror's halo dimmed it to 0.76)
	var occlusion = 1.0;
	if (occluded && shading != SHADING_GLASS && !adorn) {
		// its square: the client's surfaces show the square of its occlusion (flat light at 8 to 145 studs,
		// 0.2 % off where it darkens by a third)
		occlusion = textureSampleLevel(ambient_occlusion, linear_sampler, input.clip.xy * frame.viewport.zw, 0.0).r;
		occlusion *= occlusion;
	}
	let flat_light = surface.albedo * flat_ambient;
	// the sky specular keeps 0.12 of itself where the grid is closed; with GlobalShadows on the open grid
	// leaves it what it leaves OutdoorAmbient (ibl-near: spheres of every kind from 3 and 150 studs read
	// 0.989 of their sky specular with GlobalShadows on, with and without a Sky; 0.12 + 0.88 · 0.986 =
	// 0.988)
	let sky_reach = LIGHT_GRID_SPECULAR_FLOOR + (1.0 - LIGHT_GRID_SPECULAR_FLOOR) * sky_open * frame.light_grid_scale.w;
	// the sky specular's Fresnel (ibl-spheres): the split sum with Studio's table normalised by its
	// own energy, (F0 A + B) / (A + B): no loss with roughness (a white metal reflects the same at every
	// n·v and roughness), the Fresnel rise of dielectrics fading with roughness. The table is read at the
	// roughness a surface shades with, mix(0.089, 1, r) (a client's scene target under a white sky: black dielectrics
	// of nine roughnesses, n·v 0.15-1, within 0.0003 of it)
	let lod = min(SPECULAR_LOD_BIAS + SPECULAR_LOD_SCALE * surface.roughness, frame.environment.w);
	let brdf = textureSampleLevel(brdf_lut, linear_sampler, vec2<f32>(mix(ROUGHNESS_FLOOR, 1.0, surface.roughness), n_dot_v), 0.0).rg;
	let sky_fresnel = (f0 * brdf.x + brdf.y) / max(brdf.x + brdf.y, 1e-4);
	// sky light: the sky's ambient cube (common.wgsl `sky_light`), giving up what the sky specular
	// reflects (sky-light; ibl-scale, per n·v); towards the closed grid's grey linearly in the grid's
	// visibility (lg-edge: Studio's light across a roof's edge is grey + (sky - grey) v, rms 0.002-0.005)
	var sky_seen = sky_light(frame, n);
	if (lowest && shading_term(16u)) {
		// the same from every side: the mean of the six directions
		sky_seen = vec3<f32>(0.0);
		for (var face = 0u; face < 6u; face++) {
			sky_seen += frame.sky_cube[face].rgb;
		}
		sky_seen /= 6.0;
	}
	let sky_irradiance = mix(LIGHT_GRID_SKY_CLOSED, sky_seen, sky_open);
	// the share of the sky specular this shading draws: none below the high-quality shading
	let sky_drawn = select(1.0, high, shading_term(1u));
	var sky_loss = select(sky_drawn, 1.0, shading_term(4u));
	if (lowest && shading_term(128u)) {
		sky_loss = 0.0;
	}
	var sky_kd = (1.0 - surface.metalness) * (vec3<f32>(1.0) - sky_specular * sky_fresnel);
	if (sky_loss < 1.0) {
		sky_kd = (1.0 - surface.metalness) * (vec3<f32>(1.0) - sky_specular * sky_fresnel * sky_loss);
	}
	// LightingStyle Soft (frame.counts.w bit 2) darkens each channel by less, the more light the occlusion darkens there
	var occluded_by = vec3<f32>(occlusion);
	if ((frame.counts.w & 2u) != 0u && occlusion < 1.0) {
		let light = (flat_light + sky_kd * surface.albedo * sky_irradiance * frame.environment.x) * (frame.environment.z / SCENE_LIGHT);
		let share = clamp(1.0 - SOFT_OCCLUSION_SCALE * pow(light, vec3<f32>(SOFT_OCCLUSION_POWER)), vec3<f32>(0.0), vec3<f32>(1.0));
		occluded_by = 1.0 - share * (1.0 - occlusion);
	}
	// (in a ViewportFrame's world never less than frame.ambient.w in each channel, whatever the colour, as a Roblox client
	// shows a frame's surfaces: render::environment::viewport_floor; 0 elsewhere)
	color += max(flat_light * occluded_by, vec3<f32>(frame.ambient.w));
	let sky_diffuse = sky_kd * surface.albedo * sky_irradiance * (frame.environment.x * occluded_by);
	color += sky_diffuse;

	let r = reflect(-v, n);
	// Part.Reflectance's and Glass's direct specular (`bare`, above the lights)
	var direct_spec = vec3<f32>(0.0);
	if (bare) {
		direct_spec = sun.glint + local.glint;
	}
	// Glass reflects the sky by a Fresnel of its own (glass_reflection) whatever EnvironmentSpecularScale,
	// tinted by its colour, mix(GLASS_TINT_FLOOR, 1, albedo), giving up that share of the ambient and sky
	// light on it and GLASS_DIRECT_FRESNEL (1 - n·v)² of the sun's and local lights' (glass-client
	// "fresnel": black and white Glass Balls over a black wall at EnvironmentSpecularScale 0, 0.5 and 1
	// reflect the same, black 0.48 of white; "light": an opaque Glass floor beside a PointLight's mirror
	// image keeps 0.52 / 0.42 / 0.35 of a SmoothPlastic floor's light where it is seen at grazing angles,
	// the sun-lit slab 0.95)
	var glass_tint = vec3<f32>(1.0);
	var glass_env = vec3<f32>(0.0);
	var glass_share = 0.0;
	if (shading == SHADING_GLASS) {
		glass_tint = mix(vec3<f32>(GLASS_TINT_FLOOR), vec3<f32>(1.0), surface.albedo);
		glass_env = textureSampleLevel(environment_map, linear_sampler, r, lod).rgb * sky_reach * glass_tint;
		let grazing = (1.0 - n_dot_v) * (1.0 - n_dot_v);
		glass_share = glass_reflection(0.0) * grazing;
		color = (1.0 - glass_share) * (color - lit) + (1.0 - GLASS_DIRECT_FRESNEL * grazing) * max(lit - direct_spec, vec3<f32>(0.0)) + direct_spec + glass_share * glass_env;
	}
	if (reflectance > 0.0) {
		let mirror = textureSampleLevel(environment_map, linear_sampler, r, 0.0).rgb;
		var image = mirror;
		if (shading == SHADING_GLASS) {
			// Glass's mirror is the sky itself tinted as its Fresnel's is, whatever the light on it
			// (glass-client "reflectance": white, black and lavender Glass cubes read the same at every
			// Reflectance under flat light, the sun alone, the sky alone and the default lighting, the
			// rest (1 - Reflectance) of the cube without; white's the sky's own light, black's 0.5 of it)
			image = mirror * glass_tint;
		} else {
			let sun_light = frame.sun_color.rgb * (shadow * SURFACE_SUN) * max(dot(n, frame.sun_direction.xyz), 0.0) / PI;
			image = mirror * 0.5 * (flat_ambient + sky_irradiance * frame.environment.x + sun_light);
		}
		color = mix(color - direct_spec, image, reflectance) + direct_spec;
		if (shading == SHADING_GLASS) {
			glass_mirror = reflectance * image;
		}
	}
	// the sky specular: the prefiltered sky (render::environment::prefilter_specular) times its Fresnel,
	// s and the fade (ibl-spheres at 150 studs: a white mirror metal shows the default sky at 0.76, a
	// dielectric head-on at 0.034) in the sky's colour (frame.sky_specular_colour, for fits); the
	// closed grid leaves 0.12 of it (lg-terms)
	let prefiltered = textureSampleLevel(environment_map, linear_sampler, r, lod).rgb;
	var specular = prefiltered * frame.sky_specular_colour.rgb * sky_fresnel * sky_specular * sky_reach;
	// where the grid is closed the sky the surface reflects is the closed grid's grey, as its diffuse light is (the
	// light-grid fixture's "sky" in the engine, 0.747: under a roof a white floor reflects (1.01, 1, 0.92) times
	// 1.4 LIGHT_GRID_SKY_CLOSED in green, the same in two sessions; ror kept 0.12 of the blue sky): linear in v from the
	// open sky's share above (nothing changes where the grid is open)
	specular += (LIGHT_GRID_SPECULAR_CLOSED - LIGHT_GRID_SPECULAR_FLOOR * prefiltered * frame.sky_specular_colour.rgb) * (sky_fresnel * sky_specular * (1.0 - sky_open));
	// none of it below the high-quality shading (in a branch: the high-quality arithmetic as it is)
	if (sky_drawn < 1.0) {
		specular *= sky_drawn;
	}
	color += specular;
	if (shading == SHADING_GLASS) {
		glass_normal = n;
		glass_facing = n_dot_v;
		glass_sky = glass_env;
		glass_sky_diffuse = sky_diffuse * (1.0 - glass_share) * (1.0 - reflectance);
		glass_glint = direct_spec;
		glass_specular = specular;
		glass_reflected = glass_share * (1.0 - reflectance) * glass_env;
	}
	color += surface.albedo * instance.params.w;
	if ((flags & TEX_EMISSIVE) != 0u) {
		// an emissive mask glows in the part colour (instance.material, with the strength) times the
		// colour map (as decoded, before the textures' 2.9 % loss) times the mask as stored
		// (variant-emission: uniform masks of 76, 130 and 255 emit 0.299, 0.506 and 1 of the full mask; a
		// colour map of 130 cuts it to 0.223; CrackedLava's glow in material-glass); in AlphaMode
		// Transparency the map's alpha fades it with the surface (sa-emission-sweep); in TintMask it takes
		// the tinted colour, Color mixed in by the alpha as the surface's own colour is (tintmask-emission:
		// a texel O / C at alpha 1 under Color C glows as O at alpha 0 within 2 of 255 at strengths 0-4)
		colour_map = select(vec3<f32>(1.0), colour_map, (flags & TEX_COLOR) != 0u);
		// in AlphaMode Overlay the glow takes the overlaid colour: the part colour mixed with the map
		// in Color by the map's alpha (sa-emission-sweep: the portal atlas over black, gray and white
		// parts glows 12 / 42 / 67 of 255 in red, where ror's map alone read 18-21)
		if ((flags & (TEX_COLOR | TEX_ALPHA_OVERLAY)) == (TEX_COLOR | TEX_ALPHA_OVERLAY)) {
			let overlaid = mix(sqrt(instance.color.rgb), sqrt(colour_map * instance.tint.rgb), texel.a);
			colour_map = overlaid * overlaid;
		}
		color += instance.material.rgb * colour_map * emissive_texel;
	}
	return vec4<f32>(color, alpha);
}

// A surface's alpha alone, as `shade_surface` leaves it, for the passes that keep or drop a fragment by it and
// draw no colour (the depth, coverage and occlusion prepasses): the part's, its vertices' in a ViewportFrame,
// and its own colour map's where that map is coverage (not under a built-in pack, a TintMask, an Overlay or
// TEX_ALPHA_IGNORED), read at the same coordinate with the same gradients; ForceField's with its glow. None of
// the maps, lights, sky or fog those passes shaded before, for an alpha that is the same to the bit.
fn surface_alpha(input: VertexOutput) -> f32 {
	let instance = instances[input.instance];
	let flags = instance.flags.y;
	var alpha = instance.color.a;
	if ((flags & TEX_VERTEX_ALPHA) != 0u) {
		alpha *= input.color.a;
	}
	// the coordinate's derivatives above the branch, as in shade_surface
	let coordinates = material_coordinates(input, instance, false);
	if ((flags & TEX_COLOR) != 0u && (flags & (TEX_ALPHA_OVERLAY | TEX_ALPHA_TINTMASK | TEX_MATERIAL | TEX_ALPHA_IGNORED)) == 0u) {
		if ((flags & TEX_ISOTROPIC) != 0u) {
			alpha *= own_texture(coordinates.uv, coordinates.organic.dx, coordinates.organic.dy).a;
		} else {
			alpha *= material_texel(color_map, material_info.sizes[0].xy, coordinates.uv, coordinates.organic, coordinates.wang).a;
		}
	}
	if (instance.flags.x == SHADING_FORCEFIELD) {
		let view = normalize(frame.camera_position.xyz - input.world_position);
		return forcefield(vec3<f32>(0.0), 0.0, alpha, abs(dot(normalize(input.world_normal), view)), depth_gap(input.clip)).a;
	}
	return alpha;
}

// A surface's colour as seen through the Atmosphere or the fog (Neon and unlit surfaces too:
// atmosphere-explore's Neon tiles fade like any part), at most EXPOSED_CAP once exposed, before it
// blends or the MSAA resolve averages it (transparent Neon at 7.75: neon-transparency)
fn shade(input: VertexOutput, front_facing: bool, occluded: bool, is_decal: bool) -> vec4<f32> {
	var shaded = shade_surface(input, front_facing, occluded, is_decal);
	if (frame.atmosphere.w > 0.0) {
		shaded = vec4<f32>(atmosphere_fog(frame, faded_map, linear_sampler, input.world_position, shaded.rgb, 0.0), shaded.a);
	} else if (frame.fog.z > 0.5) {
		shaded = vec4<f32>(linear_fog(frame, input.world_position, shaded.rgb, 0.0), shaded.a);
	}
	return vec4<f32>(min(shaded.rgb, vec3<f32>(EXPOSED_CAP / frame.environment.z)), shaded.a);
}

// The scene target holds √x (Roblox blends in its gamma-2 space: a transparent surface over a
// background gives (a·√src + (1-a)·√dst)², neon-transparency); the resolve squares it back.
// In a ViewportFrame a MeshPart's FileMesh vertex alpha is the image's, premultiplied (render::guis
// windows; an effect's masks, Studio captures of its rift: geometry of vertex alpha 0 is a
// hole through the frame's own background that still hides what lies behind it there, its decals
// drawn over it).
@fragment
fn fs_opaque(input: VertexOutput, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
	let shaded = shade(input, front_facing, true, false);
	let alpha = select(1.0, input.color.a, (instances[input.instance].flags.y & TEX_VERTEX_ALPHA) != 0u);
	let color = glass_vertex_sky(input, shaded.rgb);
	return vec4<f32>(sqrt(max(color, vec3<f32>(0.0))) * alpha, alpha);
}

// A Glass MeshPart in the world shows the sky along the view in 1 - a of its place, a its FileMesh's vertex
// alpha, whatever lies behind it (render::TEX_GLASS_VERTEX_SKY)
fn glass_vertex_sky(input: VertexOutput, color: vec3<f32>) -> vec3<f32> {
	if ((instances[input.instance].flags.y & TEX_GLASS_VERTEX_SKY) == 0u || input.color.a >= 1.0) {
		return color;
	}
	let sky = textureSampleLevel(environment_map, linear_sampler, normalize(input.world_position - frame.camera_position.xyz), 0.0).rgb;
	return mix(sky, color, input.color.a);
}

// a decal's opacity, 1 - Transparency times its texel's alpha, stops at 1 (vfx-decal-negative)
@fragment
fn fs_decal(input: VertexOutput, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
	// drawn with the transparent surfaces: the occlusion of the part under it is not on it (a client's Decals stay
	// flat through contacts where their parts darken, fixtures/oblique-textures.luau)
	let shaded = shade(input, front_facing, false, true);
	let alpha = saturate(shaded.a);
	return vec4<f32>(sqrt(max(shaded.rgb, vec3<f32>(0.0))) * alpha, alpha);
}

@fragment
fn fs_transparent(input: VertexOutput, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
	let shaded = shade(input, front_facing, false, false);
	// premultiplied alpha, in √x
	return vec4<f32>(sqrt(max(shaded.rgb, vec3<f32>(0.0))) * shaded.a, shaded.a);
}

// Glass shows the opaque scene through it, moved against its normal: sampled at P - k cos^p(θ) n⊥,
// n⊥ the shading normal's part across the view's axis and θ its angle to that axis, at the glass's
// depth (glass-refraction-law: Balls 3, 6 and 12 studs across magnify what is behind them alike
// whatever their size, distance and how far behind the background is; per ring of the ball k 0.49
// at its centre falling to 0.40 at n⊥ 0.93 at Transparency 0.7, fitted k = 1.7 (1 - T), p = 0.25
// over T 0.6 / 0.7 / 0.8; panes turned 15, 35 and 55 degrees shift it by that times the sine of the
// turn; an inside-out sphere mesh draws its far half, whose inward normals shrink it). Off the view's
// axis GLASS_OFF_AXIS of what taking n⊥ across the direction to the camera adds on the screen is added,
// each screen coordinate times 1 - |x|³ of the pixel's own place x on that axis (glass-client "offaxis":
// 3-stud panes facing the camera 5-15 studs aside and 4.5-9 up or down from 30 studs move the stripes
// behind them outward, 4.4 / 6.3 / 2.4 px at 0.31 / 0.62 / 0.94 of the screen's half-width at T 0.6,
// 3.9 / 3.3 px at 0.41 / 0.83 of its half-height, as (1 - T); glass-refraction-law pane-offaxis 4.4 px in
// Studio, ror 0 before, 4.75 now). Below graphics quality level 16 nothing moves. Past
// Transparency 1 (a Highlight keeps such Glass drawn, scene::extract) it pushes what is behind
// outward, k = -2.36 (T - 1) min(1 + 0.32 (T - 1), sqrt(1 + 0.95 (T - 1))), p = 0.3 + 0.3 (T - 1)
// up to T 4 and 0.15 more per unit of T beyond, at most 3.5, θ then the normal's angle to the
// direction to the camera (glass-highlight: k -0.59 / -1.30 / -3.03 / -7.74 / -21, p 0.35 / 0.40 /
// 0.55 / 0.95 / 1.5 at T 1.25 / 1.5 / 2 / 3 / 5; glass-bubble-law, -mesh, -geometry and -scale,
// Balls and an inside-out bubble sphere before coded stripes: k 6.8 / 20 / 43 / 58 / 200 / 370 /
// 930 at T 3 / 5 / 7 / 10 / 15 / 30 / 55, a 6- and a 26-stud sphere's centres magnifying -20 and
// -4.1 times at T 10, k 65 both; the 26-stud one's push still falls past 90 degrees from the axis,
// to nothing at its silhouette, 17.6 / 13.0 / 7.7 / 2.5 studs at n·v 0.51 / 0.36 / 0.23 / 0.07).
// Each screen coordinate of the sample on its own: one off the screen takes the pixel's own; under
// the bubbles' law (past T 4) one on it is held within GLASS_REACH of the point GLASS_REACH_CENTRE
// of the way from the screen's centre to the pixel (glass-bubble-law and -mesh: the runs across
// fall back where those up and down do, turned by 90 degrees; glass-quirks' balls at T 3 closer
// without it; the inside-out sphere at T 5 lands 75 px of its middle on the one stripe 248-293 px
// out, 158-203 up and down; glass-bubble-scale's 26-stud sphere at T 10 at most 238-279 px out at
// 240 px from the centre, 279-320 at 140): so such bubbles show Studio's rings, the held samples
// sweeping to the window's edge between the rim and the middle, whose samples leave the screen. A
// sample on an opaque surface in front of the glass takes the pixel's own (glass-sides: the black
// ball inside an inside-out sphere never shows through its far half; the bubble attacks: the floor
// nearer than the far half where its samples pushed down land). Transparent parts, particles, beams
// and other Glass behind it do not show (glass-compose: each hidden on the half behind the pane, an
// opaque Neon block seen whole), so it replaces what is behind it.
const GLASS_REFRACTION: f32 = 1.7;
const GLASS_REFRACTION_FALLOFF: f32 = 0.25;
const GLASS_PAST: f32 = 2.36;
const GLASS_PAST_LOW_GROWTH: f32 = 0.32;
const GLASS_PAST_GROWTH: f32 = 0.95;
const GLASS_PAST_FALLOFF_FROM: f32 = 0.3;
const GLASS_PAST_LOW_FALLOFF: f32 = 0.3;
const GLASS_PAST_JOIN: f32 = 3.0;
const GLASS_PAST_FALLOFF: f32 = 0.15;
const GLASS_PAST_FALLOFF_MAX: f32 = 3.5;
const GLASS_REACH: f32 = 0.18;
const GLASS_REACH_CENTRE: f32 = 0.25;
const GLASS_OFF_AXIS: f32 = 0.82;

// From T = 0.5 up Glass multiplies the radiance behind by mix(c, 1, 2T - 1) per channel, c its
// colour (0..1 as stored), and adds no surface (material-glass: 5-stud panes over coloured stripes,
// the stripes seen through each pane against the same stripes beside it; white 0.99 x at 0.5, 0.7
// and 0.9; red's green 0.00 / 0.39 / 0.78 x; blue (13, 105, 172) at 0.5 0.05 / 0.40 / 0.66 x), and
// passes 1 - F of it, F = (1 - T²) 0.97 (1 - n·v)², none head-on (glass-fresnel: balls over a gray
// Neon panel pass 0.96 / 0.91 / 0.83 / 0.72 / 0.59 of it at r / R 0.6 / 0.75 / 0.85 / 0.925 / 0.97 at
// T 0.5, losses 1 - T² scales to T 0.8, fit rms 0.005 over T 0.5-0.9), reflecting the sky by
// glass_reflection (below), with the sun's and local lights' glint at full strength whatever T (the
// glint the same size at T 0.5 to 1; an effect's rings are a PointLight's glint on eight nested
// spheres). Below 0.5 it blends linearly: out = (1 - 2T)² s + (1 - 2T) spec + 2T (1 - F) c d + R sky +
// glint, s the surface as if opaque with the sky's diffuse light on it cut by a further 1 - 2T, spec its
// sky specular, R glass_reflection's share, d what is behind (glass-low: facing panes
// over gray Neon and black pass 0.200 / 0.407 / 0.604 / 0.806 / 0.903 of what is behind at T 0.1 /
// 0.2 / 0.3 / 0.4 / 0.45, 2T, balls 2T (1 - F) ring by ring, reflecting 0.4-1.2 F of the sky at
// their rims; glass-low-light: the opaque pane's light shows by 0.641 / 0.360 / 0.161 / 0.040 /
// 0.012 under flat Ambient, the sun or OutdoorAmbient alone, (1 - 2T)², and by 0.513 / 0.217 /
// 0.064 / 0.007 / 0.003 under the sky's diffuse light alone, (1 - 2T)³; material-glass's stripes
// through its T 0.3 pane in flat light 0.597 behind + 0.161 s, rms 0.0006 over six stripe colours,
// linear and not in √ space). Past Transparency 1 the tint stays white and the sky's reflection off
// (glass-quirks: balls at T 1 / 1.5 / 3 with disabled Highlights show only the glint over a black
// wall). The target holds √x.
const GLASS_FRESNEL: f32 = 0.97;
// The sky Glass reflects, by its own Fresnel, (1 - n·v)² times GLASS_REFLECTION (1 - T) from Transparency
// 0.5 and GLASS_REFLECTION / 2 below, opaque Glass too, whatever EnvironmentSpecularScale (glass-client
// "fresnel": white Glass Balls over a black wall from T 0.5 to 0.9 reflect 1.21 / 1.14 / 1.07 / 1.03 / 0.98
// times the old (1 - T²) law's sky, (1 - T) / (1 - T²) to 2 %; black ones' rims from T 0 to 0.4 as at 0.5;
// glass-fresnel and glass-low in Studio 1.07-1.14 times the old law at T 0.3-0.6), tinted by
// mix(GLASS_TINT_FLOOR, 1, albedo); what it passes still loses GLASS_FRESNEL (1 - T²) (1 - n·v)²
// (glass-fresnel). Nothing past 1.
const GLASS_REFLECTION: f32 = 1.6;
const GLASS_TINT_FLOOR: f32 = 0.5;
const GLASS_DIRECT_FRESNEL: f32 = 0.8;
const GLASS_MIRROR_FADE: f32 = 0.8;
fn glass_reflection(t: f32) -> f32 {
	return GLASS_REFLECTION * min(0.5, max(1.0 - t, 0.0));
}

@fragment
fn fs_glass(input: VertexOutput, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
	let instance = instances[input.instance];
	let t = 1.0 - instance.color.a;
	// shading the surface leaves its normal, reflection and glint (glass_normal and the rest)
	let surface = shade(input, front_facing, false, false);
	// the view's axis: the w row of the view-projection
	let forward = normalize(vec3<f32>(frame.view_proj[0].w, frame.view_proj[1].w, frame.view_proj[2].w));
	let across = glass_normal - forward * dot(glass_normal, forward);
	let past = max(t - 1.0, 0.0);
	var strength = GLASS_REFRACTION * (1.0 - t);
	var falloff = GLASS_REFRACTION_FALLOFF;
	if (t > 1.0) {
		// glass-highlight's law up to T 4, where the bubbles' meets it
		strength = -GLASS_PAST * past * min(1.0 + GLASS_PAST_LOW_GROWTH * past, sqrt(1.0 + GLASS_PAST_GROWTH * past));
		let low = GLASS_PAST_FALLOFF_FROM + GLASS_PAST_LOW_FALLOFF * min(past, GLASS_PAST_JOIN);
		falloff = min(low + GLASS_PAST_FALLOFF * max(past - GLASS_PAST_JOIN, 0.0), GLASS_PAST_FALLOFF_MAX);
	}
	// past Transparency 1 the falloff follows n·v, the normal against the direction to the camera
	let facing = select(abs(dot(glass_normal, forward)), glass_facing, t > 1.0);
	let moved = frame.view_proj * vec4<f32>(input.world_position - across * (strength * pow(max(facing, 1e-4), falloff)), 1.0);
	let size = vec2<f32>(textureDimensions(scene_color));
	let own = input.clip.xy / size;
	var uv = vec2<f32>(0.5, -0.5) * (moved.xy / max(moved.w, 1e-6)) + vec2<f32>(0.5);
	if (t <= 1.0) {
		// off the view's axis the push is partly across the direction to the camera: GLASS_OFF_AXIS of what
		// that adds on the screen, each coordinate less towards the screen's edges by 1 - |x|³ of the pixel's
		// own place x on that axis (-1 to 1)
		let to_camera = normalize(frame.camera_position.xyz - input.world_position);
		let across_view = glass_normal - to_camera * glass_facing;
		let moved_view = frame.view_proj * vec4<f32>(input.world_position - across_view * (strength * pow(max(glass_facing, 1e-4), falloff)), 1.0);
		let uv_view = vec2<f32>(0.5, -0.5) * (moved_view.xy / max(moved_view.w, 1e-6)) + vec2<f32>(0.5);
		let place = abs(own * 2.0 - vec2<f32>(1.0));
		uv += (uv_view - uv) * GLASS_OFF_AXIS * (vec2<f32>(1.0) - place * place * place);
	}
	// each screen coordinate that leaves the screen takes the pixel's own, the other kept; under the
	// bubbles' law (past T 4) one on it is held within GLASS_REACH of the point a quarter of the way
	// from the screen's centre to the pixel
	let off = (uv < vec2<f32>(0.0)) | (uv > vec2<f32>(1.0));
	if (past > GLASS_PAST_JOIN) {
		let centre = vec2<f32>(0.5) + GLASS_REACH_CENTRE * (own - vec2<f32>(0.5));
		uv = clamp(uv, centre - vec2<f32>(GLASS_REACH), centre + vec2<f32>(GLASS_REACH));
	}
	uv = select(uv, own, off);
	// below graphics quality level 16 nothing moves (frame.counts.w bit 3; render::quality::Quality::glass_refraction)
	if ((frame.counts.w & 4u) != 0u) {
		uv = own;
	}
	if (moved.w <= 0.0 || textureLoad(scene_depth, vec2<i32>(min(uv * size, size - 1.0)), 0) > input.clip.z) {
		uv = own;
	}
	let behind = textureSampleLevel(scene_color, linear_sampler, uv, 0.0);
	let d = behind.rgb * behind.rgb;
	let c = sqrt(instance.color.rgb);
	if ((frame.counts.w & 8u) != 0u) {
		// a ViewportFrame's world (frame.counts.w bit 4), whose Glass Roblox draws at its lowest quality: nothing
		// moves (bit 3), and in display values its lit surface at 1 - 2T, premultiplied before the square root
		// and with the little light every surface in a frame shows (frame.ambient.w), over what is behind it at 2T,
		// tinted by its colour mixed towards white from T 0.5 (fixtures/screen-guis.luau "vp-glass-grid" in a
		// 0.747 client: white, pale blue and red Glass at T 0 to 1 over black, grey, white, red and green, under
		// the frame's ambient alone and with its light: notes/render.md "ViewportFrames")
		// (its Transparency as a byte, cut down: T 0.5 is 127/255 there, a sliver of its surface still drawn)
		let byte = floor(t * 255.0 + 1e-3) / 255.0;
		let cover = saturate(1.0 - 2.0 * byte);
		let tint = mix(c, vec3<f32>(1.0), saturate(2.0 * byte - 1.0));
		return vec4<f32>(sqrt(cover * max(surface.rgb, vec3<f32>(0.0)) + frame.ambient.w) + (1.0 - cover) * tint * behind.rgb, max(behind.a, cover));
	}
	let grazing = (1.0 - glass_facing) * (1.0 - glass_facing);
	// what it passes loses F = GLASS_FRESNEL (1 - T²) (1 - n·v)²; the sky it reflects is glass_reflection(T) (1 - n·v)²
	let fresnel = GLASS_FRESNEL * grazing * max(1.0 - t * t, 0.0);
	let reflected = glass_reflection(t) * grazing;
	var color: vec3<f32>;
	if (t >= 0.5) {
		let tint = mix(c, vec3<f32>(1.0), saturate(2.0 * t - 1.0));
		color = (1.0 - fresnel) * tint * d + reflected * glass_sky + glass_glint;
	} else {
		// the surface's light by (1 - 2T)², the sky's diffuse light on it by a further 1 - 2T, its sky
		// specular by 1 - 2T, its Reflectance's mirror image by (1 - 2T)^GLASS_MIRROR_FADE (glass-client
		// "fresnel": the sky specular a black Ball's middle shows at EnvironmentSpecularScale 1 falls as
		// 1 - 2T, a white one's light under flat Ambient as (1 - 2T)²; "reflectance": lavender cubes at
		// Transparency 0.1 and 0.3 keep 0.89 and 0.43 of the mirror image at 0)
		let cover = (1.0 - 2.0 * t) * (1.0 - 2.0 * t);
		let body = surface.rgb - glass_glint - glass_specular - glass_mirror - glass_reflected;
		let shown = cover * max(body - 2.0 * t * glass_sky_diffuse, vec3<f32>(0.0));
		color = shown + (1.0 - 2.0 * t) * glass_specular + pow(1.0 - 2.0 * t, GLASS_MIRROR_FADE) * glass_mirror + 2.0 * t * (1.0 - fresnel) * c * d + reflected * glass_sky + glass_glint;
	}
	color = glass_vertex_sky(input, color);
	// at most EXPOSED_CAP once exposed, as every surface (`shade`)
	color = clamp(color, vec3<f32>(0.0), vec3<f32>(EXPOSED_CAP / frame.environment.z));
	return vec4<f32>(sqrt(color), max(behind.a, saturate(1.0 - 2.0 * t)));
}

// A part at Transparency 0 whose SurfaceAppearance is in AlphaMode Transparency covers round(4a) of
// the 4 samples of each pixel its texel of alpha a falls in, opaque and writing depth there, so what
// lies behind shows in the other samples whatever the order it is drawn in (particle-sa-coverage: the
// light through such a quad steps at alpha 0.125, 0.375, 0.625 and 0.875 and is flat in between, no
// dither as the hardware's alpha to coverage gives)
struct CoverageOutput {
	@location(0) color: vec4<f32>,
	@builtin(sample_mask) mask: u32,
}

fn coverage_samples(alpha: f32) -> u32 {
	return u32(clamp(floor(alpha * 4.0 + 0.5), 0.0, 4.0));
}

@fragment
fn fs_coverage(input: VertexOutput, @builtin(front_facing) front_facing: bool) -> CoverageOutput {
	let shaded = shade(input, front_facing, false, false);
	let samples = coverage_samples(shaded.a);
	if (samples == 0u) {
		discard;
	}
	var output: CoverageOutput;
	output.color = vec4<f32>(sqrt(max(shaded.rgb, vec3<f32>(0.0))), 1.0);
	output.mask = (1u << samples) - 1u;
	return output;
}

// The scene depth prepass for those parts, where soft particles fade: where they cover 2 or more of
// the 4 samples (particle-sa-coverage: behind a quad's texels on 1 sample a particle fades by the
// panel behind it as it does alone, on 2 or 3 by its distance to the quad)
@fragment
fn fs_coverage_prepass(input: VertexOutput) {
	if (coverage_samples(surface_alpha(input)) < 2u) {
		discard;
	}
}

// Depth alone (no colour) where a transparent part is mostly opaque, drawn right after its colour:
// what is drawn after it stays behind those texels (notes/render.md "Particles", occlusion)
// The scene depth prepass for parts that write depth only where their texels are opaque
@fragment
fn fs_cutout_prepass(input: VertexOutput) {
	if (surface_alpha(input) < 0.5) {
		discard;
	}
}

@fragment
fn fs_cutout_depth(input: VertexOutput) -> @location(0) vec4<f32> {
	if (surface_alpha(input) < 0.5) {
		discard;
	}
	return vec4<f32>(0.0);
}

// The ambient occlusion's input: opaque surfaces' world position and normal at the AO resolution
// (render::ao)
// the surface's depth (ao.wgsl makes its position from it) and normal
struct AoPrepassOutput {
	@location(0) depth: vec4<f32>,
	@location(1) normal: vec4<f32>,
}

fn ao_prepass_output(input: VertexOutput, front_facing: bool) -> AoPrepassOutput {
	var output: AoPrepassOutput;
	output.depth = vec4<f32>(input.clip.z, 0.0, 0.0, 0.0);
	var normal = normalize(input.world_normal) * select(-1.0, 1.0, front_facing);
	if (AO_FACE_NORMALS) {
		// the triangle's own normal, towards the camera
		let face = normalize(cross(dpdx(input.world_position), dpdy(input.world_position)));
		normal = face * select(-1.0, 1.0, dot(face, frame.camera_position.xyz - input.world_position) > 0.0);
	}
	output.normal = vec4<f32>(normal, 1.0);
	return output;
}

@fragment
fn fs_ao_prepass(input: VertexOutput, @builtin(front_facing) front_facing: bool) -> AoPrepassOutput {
	return ao_prepass_output(input, front_facing);
}

// The same into multisampled targets: the normal (the positions come from the depth, ao.wgsl
// `fs_ao_resolve`)
@fragment
fn fs_ao_prepass_samples(input: VertexOutput, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
	return ao_prepass_output(input, front_facing).normal;
}

@fragment
fn fs_ao_prepass_coverage_samples(input: VertexOutput, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
	let output = ao_prepass_output(input, front_facing);
	if (coverage_samples(surface_alpha(input)) < 4u) {
		discard;
	}
	return output.normal;
}

const AO_FACE_NORMALS: bool = true;

// The parts drawn by coverage, where they cover all 4 samples: Studio's occlusion leaves out texels
// covering 3 or fewer (particle-sa-coverage cover-white: around the cone map's blobs of alpha 0.44-0.51,
// none of it above 0.875, the panel 3 studs behind darkens 0.0-0.2 of 255 beyond Studio's panel offset,
// where taking the texels on 3 samples darkens it 3-5; ror's rings beside the dome map's opaque blobs
// then darken 10-14 against Studio's 13-18)
@fragment
fn fs_ao_prepass_coverage(input: VertexOutput, @builtin(front_facing) front_facing: bool) -> AoPrepassOutput {
	let output = ao_prepass_output(input, front_facing);
	if (coverage_samples(surface_alpha(input)) < 4u) {
		discard;
	}
	return output;
}

// Texture residency (render::residency): before a view draws, its surfaces drawn once more as its
// passes rasterise them, each fragment keeping per material map the finest whole level studio_mips
// picks there (its LOD's floor, 0 at or below 0), as 32 minus it, the most of all fragments (0: no
// fragment samples the map), at the map's slot in this buffer (MaterialInfo.ids; 0: a map always held
// whole)
@group(2) @binding(0) var<storage, read_write> residency: array<atomic<u32>>;

fn record_level(slot: u32, size: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>, isotropic: bool) {
	if (slot == 0u) {
		return;
	}
	let lod = sampled_lod(size, dx, dy, isotropic);
	// level 0 too where the LOD is no number
	let level = select(0u, u32(min(floor(lod), 31.0)), lod > 0.0);
	let code = 32u - level;
	if (atomicLoad(&residency[slot]) < code) {
		atomicMax(&residency[slot], code);
	}
}

// What shade_surface reads of each map, under the same flags: the five maps through material_texel
// with the unshifted coordinate's derivatives, the colour map (or Foil's normal map) also at its far tiling; none where a
// decal leaves its part's surface out (what it reads there is discarded)
fn record_surface(input: VertexOutput, is_decal: bool) {
	let instance = instances[input.instance];
	let flags = instance.flags.y;
	let coordinates = material_coordinates(input, instance, is_decal);
	if (is_decal && decal_left_out(input, instance, coordinates)) {
		return;
	}
	let dx = coordinates.organic.dx;
	let dy = coordinates.organic.dy;
	let isotropic = (flags & TEX_ISOTROPIC) != 0u;
	if ((flags & TEX_COLOR) != 0u) {
		record_level(material_info.ids[0].x, material_info.sizes[0].xy, dx, dy, isotropic);
		let far = select(0.0, instance.texture.x, (flags & TEX_MATERIAL) != 0u);
		if (far > 0.0) {
			record_level(material_info.ids[0].x, material_info.sizes[0].xy, dx * far, dy * far, isotropic);
		}
	}
	if ((flags & TEX_NORMAL) != 0u) {
		record_level(material_info.ids[0].y, material_info.sizes[0].zw, dx, dy, isotropic);
		// Foil's far tiling (a negative instance.texture.x)
		let far = select(0.0, instance.texture.x, (flags & TEX_MATERIAL) != 0u);
		if (far < 0.0) {
			record_level(material_info.ids[0].y, material_info.sizes[0].zw, dx * -far, dy * -far, isotropic);
		}
	}
	if ((flags & TEX_METALNESS) != 0u) {
		record_level(material_info.ids[0].z, material_info.sizes[1].xy, dx, dy, isotropic);
	}
	if ((flags & TEX_ROUGHNESS) != 0u) {
		record_level(material_info.ids[0].w, material_info.sizes[1].zw, dx, dy, isotropic);
	}
	if ((flags & TEX_EMISSIVE) != 0u) {
		record_level(material_info.ids[1].x, material_info.sizes[2].xy, dx, dy, isotropic);
	}
}

@fragment
fn fs_residency(input: VertexOutput) {
	record_surface(input, false);
}

@fragment
fn fs_residency_decal(input: VertexOutput) {
	record_surface(input, true);
}

// Shadow map pass: depth only, from the sun.
@vertex
fn vs_shadow(input: VertexInput, @builtin(instance_index) instance_index: u32) -> @builtin(position) vec4<f32> {
	let instance = instances[instance_index];
	let world = instance.model * vec4<f32>(input.position, 1.0);
	return frame.shadow_view_proj * world;
}

// A SurfaceLight's six shadow faces, drawn from its point behind the face (render::light_shadow_matrices_at):
// nothing behind the face's plane casts, frame.camera_position holding that plane in these passes (xyz
// the face's normal, w its offset). fixtures/local-lights.luau "carriers" in a Roblox client: an opaque
// carrier, at Angle 30 to 180, and a plate between the face and that point light the floor as an
// invisible carrier does, where ror had shadowed it whole. (A SurfaceLight of Angle up to 120 draws its
// one aimed face with its near plane at the face instead.)
struct ShadowClipOutput {
	@builtin(position) clip: vec4<f32>,
	@location(0) world: vec3<f32>,
}

@vertex
fn vs_shadow_clip(input: VertexInput, @builtin(instance_index) instance_index: u32) -> ShadowClipOutput {
	let world = instances[instance_index].model * vec4<f32>(input.position, 1.0);
	var output: ShadowClipOutput;
	output.clip = frame.shadow_view_proj * world;
	output.world = world.xyz;
	return output;
}

@fragment
fn fs_shadow_clip(input: ShadowClipOutput) {
	if (dot(input.world, frame.camera_position.xyz) + frame.camera_position.w < 0.0) {
		discard;
	}
}

// The same for a part whose colour map's alpha cuts its shadow (render::DrawItem::shadow_cutout): its
// texture coordinate too
struct ShadowCutoutOutput {
	@builtin(position) clip: vec4<f32>,
	@location(0) uv: vec2<f32>,
	@location(1) @interpolate(flat) instance: u32,
	@location(2) world: vec3<f32>,
	@location(3) vertex_alpha: f32,
}

@vertex
fn vs_shadow_cutout(input: VertexInput, @builtin(instance_index) instance_index: u32) -> ShadowCutoutOutput {
	var output: ShadowCutoutOutput;
	let world = instances[instance_index].model * vec4<f32>(input.position, 1.0);
	output.clip = frame.shadow_view_proj * world;
	output.uv = input.uv;
	output.instance = instance_index;
	output.world = world.xyz;
	output.vertex_alpha = input.color.a;
	return output;
}

// A part shadows where its opacity is over 1 - scene::SHADOW_CUT_TRANSPARENCY: under a SurfaceAppearance
// in AlphaMode Transparency, its colour map's alpha times 1 - Transparency (instance.texture.z), texel by
// texel, from the sun and from local lights (fixtures/leaf-shadows.luau in a Roblox 0.747 client: alpha
// 65 of 255 casts the full shadow and 64 none, 81 and 80 at Transparency 0.2, 92 and 91 at 0.3, 129 and
// 128 at 0.5, 215 and 214 at 0.7: one cut at 0.252 of opacity, where Transparency alone cuts at 0.748);
// a MeshPart's or SpecialMesh's own texture the same past scene::OPAQUE_TRANSPARENCY, and there a MeshPart's
// vertex alpha multiplies in (TEX_VERTEX_ALPHA), its material pack's alpha never (fixtures/texture-alpha.luau).
// Under a SurfaceAppearance in AlphaMode Transparency the vertex alpha multiplies in at any Transparency, 0
// included, though its colour takes it only past the opaque Transparency (fixtures/character-transparency.luau
// "vs" in a 0.747 client: the quad's cells at alpha 255 / 128 / 64 / 0 under an opaque map cast the first two
// alone at 0 and 0.005, where they all draw opaque; in Overlay, and untextured, all four cast there)
const SHADOW_CUT_OPACITY: f32 = 0.252;

// The cut reads the colour map's alpha two levels finer than the shadow map's texels pick (as far as level
// 0; render::residency holds them): checkerboards of alpha 0 and 255 on cards 3 studs over a floor
// (fixtures/sun-shadows.luau "patterns", a Roblox 0.747 client) shadow the floor as the same pattern built
// from Parts does, holes 134.5 of 153 against 135 under 1.5-stud squares in the cascade 150 studs out;
// ror's alpha at the texels' own level closed the holes to 121 (its Parts 132.5), now 133.5
const SHADOW_CUT_SHARPEN: f32 = 0.25;

// Whether a cut-out part's texel casts no shadow (its opacity at or under SHADOW_CUT_OPACITY)
fn shadow_cut(input: ShadowCutoutOutput) -> bool {
	let dx = dpdx(input.uv) * SHADOW_CUT_SHARPEN;
	let dy = dpdy(input.uv) * SHADOW_CUT_SHARPEN;
	let flags = instances[input.instance].flags.y;
	let map = select(studio_mips(color_map, material_info.sizes[0].xy, input.uv, dx, dy).a, 1.0, (flags & TEX_MATERIAL) != 0u);
	let alpha = map * select(1.0, input.vertex_alpha, (flags & (TEX_VERTEX_ALPHA | TEX_ALPHA_TRANSPARENCY)) != 0u);
	return alpha * instances[input.instance].texture.z <= SHADOW_CUT_OPACITY;
}

@fragment
fn fs_shadow_cutout(input: ShadowCutoutOutput) {
	// nothing behind a SurfaceLight's face casts (fs_shadow_clip; the plane is 0 in other shadow passes)
	let cut = shadow_cut(input);
	if (dot(input.world, frame.camera_position.xyz) + frame.camera_position.w < 0.0 || cut) {
		discard;
	}
}

// A point or spot light's shadow faces are drawn about the light (render::Pipelines::point_shadow:
// frame.camera_position its origin, frame.shadow_view_proj its face's view-projection from there), and hold
// the depth each fragment's own position gives: what the rasteriser interpolates over a floor's triangles
// clipped at the face's near plane lay in steps, and world positions thousands of studs out interpolated over
// them were off by a tenth of a stud, both of which the warped moments (lights.wgsl `point_light_shadow`) read
// as shadow
fn point_shadow_depth(relative: vec3<f32>) -> f32 {
	let clip = frame.shadow_view_proj * vec4<f32>(relative, 1.0);
	return clip.z / clip.w;
}

@vertex
fn vs_point_shadow(input: VertexInput, @builtin(instance_index) instance_index: u32) -> ShadowClipOutput {
	let relative = (instances[instance_index].model * vec4<f32>(input.position, 1.0)).xyz - frame.camera_position.xyz;
	var output: ShadowClipOutput;
	output.clip = frame.shadow_view_proj * vec4<f32>(relative, 1.0);
	output.world = relative;
	return output;
}

@vertex
fn vs_point_shadow_cutout(input: VertexInput, @builtin(instance_index) instance_index: u32) -> ShadowCutoutOutput {
	var output: ShadowCutoutOutput;
	let relative = (instances[instance_index].model * vec4<f32>(input.position, 1.0)).xyz - frame.camera_position.xyz;
	output.clip = frame.shadow_view_proj * vec4<f32>(relative, 1.0);
	output.uv = input.uv;
	output.instance = instance_index;
	output.world = relative;
	output.vertex_alpha = input.color.a;
	return output;
}

@fragment
fn fs_point_shadow(input: ShadowClipOutput) -> @builtin(frag_depth) f32 {
	return point_shadow_depth(input.world);
}

@fragment
fn fs_point_shadow_cutout(input: ShadowCutoutOutput) -> @builtin(frag_depth) f32 {
	if (shadow_cut(input)) {
		discard;
	}
	return point_shadow_depth(input.world);
}
