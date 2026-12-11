// Particles (notes/render.md "Particles"): CPU-built quads, textured (with flipbook frames
// cross-faded), tinted, emitting Color² · Brightness, blended over the √-space scene target (alpha
// or additive by LightEmission), like beams.

@group(0) @binding(0) var<uniform> frame: Frame;
// the sky chain the Atmosphere's fog fades into
@group(0) @binding(19) var faded_map: texture_cube<f32>;
@group(0) @binding(5) var linear_sampler: sampler;
// the view's local lights (their voxels light particles, render::voxel_lights)
@group(0) @binding(7) var<storage, read> lights: array<Light>;
// the opaque scene's depth, single-sampled (soft particles)
@group(0) @binding(8) var scene_depth: texture_depth_2d;

@group(1) @binding(0) var particle_texture: texture_2d<f32>;
@group(1) @binding(1) var particle_sampler: sampler;
// the emitter's Detail and Warp textures (white and a flat normal where it has none), repeating
@group(1) @binding(2) var detail_texture: texture_2d<f32>;
@group(1) @binding(3) var warp_texture: texture_2d<f32>;
@group(1) @binding(4) var layer_sampler: sampler;

struct ParticleInput {
	@location(0) position: vec3<f32>,
	// this corner in the current flipbook frame (xy) and the next (zw)
	@location(1) uv: vec4<f32>,
	@location(2) color: vec4<f32>,
	// towards the camera (xyz) and the depth the particle fades over (w)
	@location(3) normal: vec4<f32>,
	@location(4) params: vec4<f32>,
	// x the most light emitted per channel, y the share by which the texel's colour is mixed towards
	// white (Fire's sparks), z and w the width and threshold of the texel alpha that shows (z 0: the
	// alpha as is)
	@location(5) extra: vec4<f32>,
	// the emitter's ZOffset
	@location(6) z_offset: f32,
}

// A particle's layers at this corner (render::particles::LayerVertex, a buffer of their own): where it reads the detail
// (xy) and the warp (zw); the corner in its flipbook frame (xy) and the frame's size in the sheet (zw); the matrices from
// a warp vector to the move of the frame's read and of the detail's, by columns; AlphaErosion, and 1 where the detail
// and the warp draw
struct LayerInput {
	@location(7) layer_uv: vec4<f32>,
	@location(8) local: vec4<f32>,
	@location(9) warp_base: vec4<f32>,
	@location(10) warp_detail: vec4<f32>,
	@location(11) layer: vec4<f32>,
}

struct ParticleOutput {
	@builtin(position) clip: vec4<f32>,
	@location(0) uv: vec4<f32>,
	@location(1) color: vec4<f32>,
	@location(2) normal: vec4<f32>,
	@location(3) @interpolate(flat) params: vec4<f32>,
	@location(4) world_position: vec3<f32>,
	@location(5) @interpolate(flat) extra: vec4<f32>,
	// the light that is the same over the whole particle (`particle_lit`)
	@location(6) @interpolate(flat) lit: vec3<f32>,
}

// A particle with layers: `ParticleOutput`'s fields, then its layers' (`LayerInput`), which plain particles never carry
struct LayeredOutput {
	@builtin(position) clip: vec4<f32>,
	@location(0) uv: vec4<f32>,
	@location(1) color: vec4<f32>,
	@location(2) normal: vec4<f32>,
	@location(3) @interpolate(flat) params: vec4<f32>,
	@location(4) world_position: vec3<f32>,
	@location(5) @interpolate(flat) extra: vec4<f32>,
	@location(6) @interpolate(flat) lit: vec3<f32>,
	@location(7) layer_uv: vec4<f32>,
	@location(8) local: vec4<f32>,
	@location(9) @interpolate(flat) warp_base: vec4<f32>,
	@location(10) @interpolate(flat) warp_detail: vec4<f32>,
	@location(11) @interpolate(flat) layer: vec4<f32>,
}

fn plain_output(input: LayeredOutput) -> ParticleOutput {
	return ParticleOutput(input.clip, input.uv, input.color, input.normal, input.params, input.world_position, input.extra, input.lit);
}

@vertex
fn vs_particle(input: ParticleInput) -> ParticleOutput {
	return particle_vertex(input);
}

fn particle_vertex(input: ParticleInput) -> ParticleOutput {
	var output: ParticleOutput;
	output.clip = frame.view_proj * vec4<f32>(input.position, 1.0);
	// ZOffset (a negative one alike, draw-order "zstrip") keeps the corner where it is on screen and gives it the depth of its own depth along the
	// view less the offset (the reversed projection's near / (w - ZOffset)), so the GPU clips the quad where
	// that depth reaches the near plane or passes it, between corners as it clips any triangle: a square
	// facing the camera shows once ZOffset leaves its middle 0.1 studs or more in front of the eye
	// (particle-zoffset-near: 10 studs off at ZOffset 9.88, not 9.9), and a flat or tilted one only the
	// share its corners' depths leave between those bounds (`fixtures/draw-order.luau` "zcut", "zcut2"
	// in a Roblox client: Size 3 squares lying flat with ZOffset 30 show their far part from 2.5 studs
	// short of it to 1.5 past, nothing from 2 past; Size 1.5 ones whole from 2 studs past, nothing at 1)
	if (input.z_offset != 0.0) {
		let moved = output.clip.w - input.z_offset;
		output.clip.z = output.clip.z * output.clip.w / select(moved, -1e-6, abs(moved) < 1e-6);
	}
	output.uv = input.uv;
	output.color = input.color;
	output.normal = input.normal;
	output.params = input.params;
	output.world_position = input.position;
	output.extra = input.extra;
	output.lit = particle_lit(input.normal.xyz);
	return output;
}

// A particle with layers: its corner as `vs_particle` places it, and its layers
@vertex
fn vs_particle_layered(input: ParticleInput, layers: LayerInput) -> LayeredOutput {
	let plain = particle_vertex(input);
	return LayeredOutput(plain.clip, plain.uv, plain.color, plain.normal, plain.params, plain.world_position, plain.extra, plain.lit, layers.layer_uv, layers.local, layers.warp_base, layers.warp_detail, layers.layer);
}

// Particles take the sun at full strength, flat ambient at 1.947 times the squared colour, and the
// sky's irradiance by the particle's normal. The ambient factor converts the parts' 1.9815 scale
// (Roblox 0.748, quality 21: white particles at Ambient or OutdoorAmbient 0.6 and 0.8 read 158 and 199).
// The sky's light is the same at the four corners:
// per vertex, not per pixel (an aura at 1650 px: its particles 2.67 -> 2.25 ms a view). The
// corners' own normal, where a pixel's interpolated one could differ in its last bit: of 94 match-map
// views 3 had a pixel 1 / 255 off, the light-particle and particle calibrations none
fn particle_lit(normal: vec3<f32>) -> vec3<f32> {
	let n = normalize(normal);
	return frame.sun_color.rgb / PI + max(frame.ambient.rgb, frame.outdoor_ambient.rgb) * (1.947 / 1.9815) + max(sh_irradiance(frame, n), vec3<f32>(0.0)) / PI * frame.environment.x;
}

// A particle at this pixel: its emitted radiance, its opacity (the particle's times its texel's) and
// the particle's own (its fade over life and the soft fade, without the texel's).
struct ParticleLight {
	radiance: vec3<f32>,
	alpha: f32,
	opacity: f32,
}

// Whether the draw's flipbook cross-fades its frames (render::particles::ParticleDraw::cross_fades): a
// draw whose particles all show one frame reads only it, which is what the cross-fade gives at 0 (Ant
// King's particles 2.25 -> 2.19 ms a view)
override CROSS_FADE: bool = true;

// The particle's texel at this pixel
fn particle_texel(input: ParticleOutput) -> vec4<f32> {
	return frame_texel(input, input.uv);
}

// The texel of the frames read at `uv` (the current frame's xy, the next's zw), cross-faded. A client weighs
// each frame's colour by its alpha as it fades between them, so the colour under a transparent frame's texels
// counts for nothing (fixtures/playback-timing.luau "crossfade", a 0.747 client: a white frame fading into a
// transparent one reads 223 / 204 / 174 / 130 at blends 0, 1/6, 1/3 and 1/2 whether black or white lies
// under the transparent one, Normal and additive alike; mixed straight, the black one read 179 / 112 / 46).
fn frame_texel(input: ParticleOutput, uv: vec4<f32>) -> vec4<f32> {
	if (CROSS_FADE) {
		let shown = textureSample(particle_texture, particle_sampler, uv.xy);
		let next = textureSample(particle_texture, particle_sampler, uv.zw);
		let blend = input.params.w;
		let alpha = mix(shown.a, next.a, blend);
		let weighted = mix(shown.rgb * shown.a, next.rgb * next.a, blend) / max(alpha, 1e-6);
		let colour = select(mix(shown.rgb, next.rgb, blend), weighted, alpha > 1e-6);
		return vec4<f32>(colour, alpha);
	}
	return textureSample(particle_texture, particle_sampler, uv.xy);
}

// The texel of a particle with layers (crate::scene::particles::Layers): the warp moves where it reads its frame,
// clamped to the frame, and where it reads the detail; AlphaErosion eats its alpha from the faintest up; a detail
// lies over the texture's colour by its own alpha, the texture keeping its alpha (any texture draws white under an
// opaque white detail)
fn layered_texel(input: LayeredOutput, plain: ParticleOutput) -> vec4<f32> {
	let vector = textureSample(warp_texture, layer_sampler, input.layer_uv.zw).rg * 2.0 - 1.0;
	let warped = input.layer.z > 0.5;
	let cell = input.local.zw;
	let moved = clamp(input.local.xy + mat2x2<f32>(input.warp_base.xy, input.warp_base.zw) * vector, vec2<f32>(0.0), vec2<f32>(1.0));
	let shift = (moved - input.local.xy) * cell;
	let uv = select(input.uv, input.uv + vec4<f32>(shift, shift), warped);
	let detail_uv = input.layer_uv.xy + select(vec2<f32>(0.0), mat2x2<f32>(input.warp_detail.xy, input.warp_detail.zw) * vector, warped);
	let detail = textureSample(detail_texture, layer_sampler, detail_uv);
	var texel = frame_texel(plain, uv);
	let erosion = input.layer.x;
	if (erosion > 0.0) {
		texel.a = select(0.0, saturate((texel.a - erosion) / (1.0 - erosion)), erosion < 1.0);
	}
	if (input.layer.y > 0.5) {
		texel = vec4<f32>(mix(texel.rgb, detail.rgb, detail.a), texel.a);
	}
	return texel;
}

// How much of the pixel the texel covers: its alpha, or a legacy effect's above a threshold of it over a
// width (`extra.w`, `extra.z`)
fn particle_coverage(input: ParticleOutput, texel: vec4<f32>) -> f32 {
	return select(texel.a, saturate((texel.a - input.extra.w) / max(input.extra.z, 1e-4)), input.extra.z > 0.0);
}

fn particle_light(input: ParticleOutput, texel: vec4<f32>) -> ParticleLight {
	// colours decode with a square, like part colours and decal textures; Fire's sparks mix their
	// texel's colour towards white first (`extra.y`: in a Roblox client their black texels give 0.24
	// of white ones' light, scene::legacy)
	let tint = mix(texel.rgb, vec3<f32>(1.0), input.extra.y);
	let albedo = input.color.rgb * input.color.rgb * tint * tint;
	// soft: opacity fades in over the particle's Size in front of the surface behind it, by view depth
	// (particle-soft: 0.13 / 0.33 / 0.68 / 1 at 0.1 / 0.25 / 0.5 / 0.75 studs for Size 0.75;
	// particle-soft-size: 0.25 and 0.5 at 0.5 and 1 for Size 2, 0.40 and 0.82 at 0.1 and 0.2 for 0.25)
	let behind = textureLoad(scene_depth, vec2<i32>(input.clip.xy), 0);
	let near = frame.camera_position.w;
	let gap = near / max(behind, 1e-9) - near / max(input.clip.z, 1e-9);
	// by the distance to that surface either side of it: a particle behind a SurfaceAppearance in
	// AlphaMode Transparency shows in the samples it leaves open, faded by how far behind it is
	// (particle-sa-coverage: 0.5, 1 and 2 studs behind a quad covering 2-3 of the 4 samples, the panel
	// 2.5, 2 and 1 behind them, it shows 0.18, 0.48 and 2.2 times as much as faded by the panel)
	let soft = saturate(abs(gap) / max(input.normal.w, 1e-4));
	let alpha = saturate(input.color.a * particle_coverage(input, texel)) * soft;
	let opacity = saturate(input.color.a) * soft;
	// lit like beams (`particle_lit`), and by the local lights' voxels read 6 studs towards the camera
	// (light-particle-field)
	var lit = input.lit;
	let read_at = input.world_position + normalize(frame.camera_position.xyz - input.world_position) * 6.0;
	if (input.params.y > 0.0 && distance(read_at, frame.camera_position.xyz) < VOXEL_LIGHT_REACH) {
		lit += voxel_lights(read_at) * VOXEL_LIGHT_PARTICLES;
	}
	let weight = sqrt(input.params.y);
	// capped per channel like transparent Neon once the texture's alpha is in, before Transparency: √x
	// times the texel's alpha at most √7.75 once exposed, as surfaces are (particle-bright: faint red
	// squares stop brightening at Brightness 4, x = 7.74, alpha and additive alike; in a Roblox client
	// at -2 EV they brighten to Brightness 15-25 and at +2 EV stop at Brightness 1, each EV's plateau
	// as this cap gives it; particle-sheets: an effect's soft blue sheets at Brightness 10-25 keep their
	// hue and read 0.68-0.77 of Studio's light under a plain cap, 0.90-1.02 with this one, 46-73 % of
	// their pixels within 8 against 9-35 %); a legacy effect's cap is beyond any (its emitter's
	// `extra.x`). The lit share alone passes it: particles near a bright light (light-particle-voxels
	// b10: LightInfluence 1 at 0.96 of 19.8 shows 253 at -2 EV where the cap gave 223), while the mix
	// stays capped (vfx-lit: orange at Brightness 15, LightInfluence 0.25-0.75 in daylight)
	let cap = input.extra.x / frame.environment.z / max(texel.a * texel.a, 1e-4);
	let lit_share = albedo * lit * weight;
	let radiance = max(min(albedo * input.params.x * (1.0 - weight) + lit_share, vec3<f32>(cap)), lit_share);
	return ParticleLight(radiance, alpha, opacity);
}

// Where the texel covers nothing the particle's alpha is 0 and both its outputs are exact zeros, which
// blending (One / OneMinusSrcAlpha, the legacy layer's Zero / OneMinusSrcAlpha) leaves the target as it
// was: such pixels return them before the light, the soft depth and the fog (an aura at 1650
// px, its textures' clear corners: its particles 3.28 -> 2.67 ms a view, a map's at 4K 1.45 ->
// 1.17)
@fragment
fn fs_particle(input: ParticleOutput) -> @location(0) vec4<f32> {
	return particle_shade(input, particle_texel(input));
}

// A particle with layers (render::particles::ParticleDraw::layers), shaded as `fs_particle` shades the texel its layers give
@fragment
fn fs_particle_layered(input: LayeredOutput) -> @location(0) vec4<f32> {
	let plain = plain_output(input);
	return particle_shade(plain, layered_texel(input, plain));
}

fn particle_shade(input: ParticleOutput, texel: vec4<f32>) -> vec4<f32> {
	if (particle_coverage(input, texel) == 0.0) {
		discard;
	}
	let light = particle_light(input, texel);
	// fog fades what it shows and covers alike (fog_kept)
	let alpha = light.alpha * fog_kept(frame, input.world_position);
	// the background keeps 1 - min(1, opacity · (1 - LightEmission)): negative LightEmission makes a
	// particle more opaque, never darker than its own colour (particle-basic: negative-half is 129
	// over black and white)
	return vec4<f32>(target_steps(sqrt(max(light.radiance, vec3<f32>(0.0))) * alpha), saturate(alpha * (1.0 - input.params.z)));
}

// What one particle adds lands on Studio's target in whole steps: its scene target keeps √(x / 7.74)
// of the exposed x in 10 bits (particle-quantize: stacks of 50 faint additive squares add their light in
// multiples of √7.74 / 1023, each particle's rounded to the nearest, at Brightness 0.25-4 alike; the
// 7.74 is the cap particle-bright found; in a Roblox client the same stacks at -2, +1 and +2 EV step as
// finely as the exposed light, √(7.74 / exposure) / 1023 of √x). r-object's target is float and unexposed:
// the particle's own light is rounded so.
const TARGET_STEP: f32 = 2.7821 / 1023.0;

fn target_steps(light: vec3<f32>) -> vec3<f32> {
	let step = TARGET_STEP / sqrt(frame.environment.z);
	return round(light / step) * step;
}

// Legacy effects (notes/render.md "Legacy effects") blend in linear light: premultiplied radiance over
// a layer of their own (rgb their light, a the transmittance of what is behind), composited over the
// scene (shaders/legacy.wgsl). They take the surfaces' fog, additive light fading (not measured).
@fragment
fn fs_particle_linear(input: ParticleOutput) -> @location(0) vec4<f32> {
	let texel = particle_texel(input);
	if (particle_coverage(input, texel) == 0.0) {
		return vec4<f32>(0.0);
	}
	let light = particle_light(input, texel);
	var radiance = light.radiance;
	if (frame.atmosphere.w > 0.0) {
		radiance = atmosphere_fog(frame, faded_map, linear_sampler, input.world_position, radiance, saturate(input.params.z));
	} else if (frame.fog.z > 0.5) {
		radiance = linear_fog(frame, input.world_position, radiance, saturate(input.params.z));
	}
	return vec4<f32>(max(radiance, vec3<f32>(0.0)) * light.alpha, saturate(light.alpha * (1.0 - input.params.z)));
}

// The scene target's cap (render::Renderer's transparent draws, `TargetCap`): a Roblox client's scene target
// keeps √(x / 7.75) of the exposed light in 10 bits, so whatever blends there stops at 7.75 each time it
// blends, where r-object's float target adds on. Over the place of what added past it, before what blends over
// that and once at the end, a triangle covering the view takes the target down to the cap (blended with
// Min): a stack of additive white squares under a black one of Transparency 0.5 reads 224 of 255 in the
// client (half the cap), 255 in r-object before; at Transparency 0.2, 97 against 254.
@vertex
fn vs_target_cap(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
	let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
	return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

@vertex
fn vs_target_cap_quad(@location(0) ndc: vec2<f32>) -> @builtin(position) vec4<f32> {
	return vec4<f32>(ndc, 0.0, 1.0);
}

@fragment
fn fs_target_cap() -> @location(0) vec4<f32> {
	return vec4<f32>(vec3<f32>(sqrt(TARGET_CAP / frame.environment.z)), 1.0);
}

const TARGET_CAP: f32 = 7.75;
