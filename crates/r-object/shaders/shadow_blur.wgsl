// The sun's shadow cascades as Studio builds them (notes/render.md "Shadows"): a cascade's depth
// from the sun turned into exponentially warped moments (EVSM: e^(c z), e^(2 c z), -e^(-c z),
// e^(-2 c z)) and blurred by a separable Gaussian, horizontally from the depth map, then vertically
// into the cascade's place in the moment atlas. Both passes draw only the texels the cascade's casters
// can reach through the blur (render::SunPlace), from targets that hold no more.

struct SunBlur {
	// x the Gaussian's sigma (texels; 0: the binomial row), y taps on each side (render::SunCascade::blur; [1, 4, 1] / 6
	// for one), z the warp exponent c, w unused
	params: vec4<f32>,
	// x the depth pass's far plane (studs), y its eye's distance from the cascade's centre, z half the
	// cascade's depth range (its radius and render::SUN_DEPTH_MARGIN), w unused
	depth: vec4<f32>,
	// x the cascade's side (texels), y unused, zw the square's texel the row target's first texel holds
	region: vec4<f32>,
	// xy the square's texel the atlas's first texel would hold (a cascade's texels are drawn from its
	// place in the atlas on), zw unused
	place: vec4<f32>,
}

@group(0) @binding(0) var<uniform> blur: SunBlur;
@group(0) @binding(1) var sun_depth: texture_depth_2d;
@group(0) @binding(2) var sun_rows: texture_2d<f32>;
@group(0) @binding(3) var light_depth_array: texture_depth_2d_array;

// The warped moments of a depth (0..1 over the depth pass's range): relative to the cascade's
// centre, -1 at its depth range's sunward end and +1 at the far one; casters in front of it flatten onto
// its sunward end (Studio's "pancaking")
fn warped_moments(depth: f32) -> vec4<f32> {
	let z = clamp((depth * blur.depth.x - blur.depth.y) / blur.depth.z, -1.0, 1.0);
	let positive = exp(blur.params.z * z);
	let negative = -exp(-blur.params.z * z);
	return vec4<f32>(positive, positive * positive, negative, negative * negative);
}

// The weight of the tap `offset` texels out, as a Roblox client blurs its maps (read from its targets): [1, 4, 1] for
// one tap a side, the binomial row of 2 taps + 1 (C(2 taps, taps + offset)) without a sigma, else the Gaussian
fn sun_tap(offset: i32, taps: i32) -> f32 {
	if (taps == 1) {
		return select(1.0, 4.0, offset == 0);
	}
	let sigma = blur.params.x;
	if (sigma > 0.0) {
		return exp(-0.5 * f32(offset * offset) / (sigma * sigma));
	}
	var weight = 1.0;
	for (var k = 0; k < offset + taps; k++) {
		weight *= f32(2 * taps - k) / f32(k + 1);
	}
	return weight;
}

@fragment
fn fs_sun_moments(input: FullscreenOutput) -> @location(0) vec4<f32> {
	let texel = vec2<i32>(floor(input.clip.xy)) + vec2<i32>(blur.region.zw);
	let last = i32(blur.region.x) - 1;
	let taps = i32(blur.params.y);
	var sum = vec4<f32>(0.0);
	var weights = 0.0;
	for (var offset = -taps; offset <= taps; offset++) {
		let weight = sun_tap(offset, taps);
		let depth = textureLoad(sun_depth, vec2<i32>(clamp(texel.x + offset, 0, last), texel.y), 0);
		sum += weight * warped_moments(depth);
		weights += weight;
	}
	return sum / weights;
}

@fragment
fn fs_sun_moments_array(input: FullscreenOutput) -> @location(0) vec4<f32> {
	let texel = vec2<i32>(floor(input.clip.xy)) + vec2<i32>(blur.region.zw);
	let layer = i32(blur.place.z);
	let last = i32(blur.region.x) - 1;
	let taps = i32(blur.params.y);
	var sum = vec4<f32>(0.0);
	var weights = 0.0;
	for (var offset = -taps; offset <= taps; offset++) {
		let weight = sun_tap(offset, taps);
		let depth = textureLoad(light_depth_array, vec2<i32>(clamp(texel.x + offset, 0, last), texel.y), layer, 0);
		sum += weight * warped_moments(depth);
		weights += weight;
	}
	return sum / weights;
}

@fragment
fn fs_sun_blur(input: FullscreenOutput) -> @location(0) vec4<f32> {
	// drawn into the cascade's place in the atlas, from the rows the row target holds
	let texel = vec2<i32>(floor(input.clip.xy)) + vec2<i32>(blur.place.xy);
	let rows = vec2<i32>(blur.region.zw);
	let last = i32(blur.region.x) - 1;
	let taps = i32(blur.params.y);
	var sum = vec4<f32>(0.0);
	var weights = 0.0;
	for (var offset = -taps; offset <= taps; offset++) {
		let weight = sun_tap(offset, taps);
		sum += weight * textureLoad(sun_rows, vec2<i32>(texel.x, clamp(texel.y + offset, 0, last)) - rows, 0);
		weights += weight;
	}
	return sum / weights;
}

// Separable box pre-filter for SurfaceLight variance shadow maps (lights.wgsl `surface_light_shadow`):
// turns the 2D (2*reach+2)^2 per-pixel loop into 2 passes of 2*reach+1 taps once per rendered shadow
// face, storing (E[d - near], E[(d - near)^2], min(d), max(d)). Reuses `SunBlur`:
//   params = (near, far, reach, layer)
//   region = (size, 0, 0, 0)
@fragment
fn fs_surface_shadow_rows(input: FullscreenOutput) -> @location(0) vec4<f32> {
	let texel = vec2<i32>(floor(input.clip.xy));
	let last = i32(blur.region.x) - 1;
	let reach = i32(blur.params.z);
	let layer = i32(blur.params.w);
	let near = blur.params.x;
	let far = blur.params.y;
	let far_near = far * near;
	let far_minus_near = far - near;
	var sum = 0.0;
	var sum_sq = 0.0;
	var d_min = 1e30;
	var d_max = -1e30;
	for (var offset = -reach; offset <= reach; offset++) {
		let stored = textureLoad(light_depth_array, vec2<i32>(clamp(texel.x + offset, 0, last), texel.y), layer, 0);
		let d = far_near / (far - stored * far_minus_near);
		let ds = d - near;
		sum += ds;
		sum_sq += ds * ds;
		d_min = min(d_min, d);
		d_max = max(d_max, d);
	}
	let inv = 1.0 / f32(2 * reach + 1);
	return vec4<f32>(sum * inv, sum_sq * inv, d_min, d_max);
}

@fragment
fn fs_surface_shadow_cols(input: FullscreenOutput) -> @location(0) vec4<f32> {
	let texel = vec2<i32>(floor(input.clip.xy));
	let last = i32(blur.region.x) - 1;
	let reach = i32(blur.params.z);
	var sum = 0.0;
	var sum_sq = 0.0;
	var d_min = 1e30;
	var d_max = -1e30;
	for (var offset = -reach; offset <= reach; offset++) {
		let row = textureLoad(sun_rows, vec2<i32>(texel.x, clamp(texel.y + offset, 0, last)), 0);
		sum += row.x;
		sum_sq += row.y;
		d_min = min(d_min, row.z);
		d_max = max(d_max, row.w);
	}
	let inv = 1.0 / f32(2 * reach + 1);
	return vec4<f32>(sum * inv, sum_sq * inv, d_min, d_max);
}

// Point and spot lights' shadow moments (lights.wgsl `point_light_shadow`): a Roblox client's shadow of a point
// or spot light is a variance shadow map of the negatively warped depth, w = -e^(-c z), z the face's planar
// depth over the light's Range (1 where the map holds nothing), and w², averaged over a box
// POINT_SHADOW_BOX wide in a face's tangent (7 texels of a 90-degree face of 512) at each moment texel's
// centre, rows then columns. Reuses `SunBlur`:
//   params = (near, far, Range, layer), depth = (the face's tangent span, 0, 0, 0), region = (map size, moment size, 0, 0)
const POINT_SHADOW_WARP: f32 = 16.7;
const POINT_SHADOW_BOX: f32 = 0.02734;

// The box's width in the depth map's texels
fn point_shadow_width() -> f32 {
	return POINT_SHADOW_BOX * blur.region.x / blur.depth.x;
}

fn point_shadow_warp(stored: f32) -> vec2<f32> {
	let near = blur.params.x;
	let far = blur.params.y;
	let z = select(min(far * near / (far - stored * (far - near)) / blur.params.z, 1.0), 1.0, stored >= 1.0);
	let w = -exp(-POINT_SHADOW_WARP * z);
	return vec2<f32>(w, w * w);
}

// A row of the map into a moment texel's column: (moment column, map row)
@fragment
fn fs_point_shadow_rows(input: FullscreenOutput) -> @location(0) vec4<f32> {
	let texel = vec2<i32>(floor(input.clip.xy));
	let last = i32(blur.region.x) - 1;
	let layer = i32(blur.params.w);
	let width = point_shadow_width();
	let centre = (f32(texel.x) + 0.5) * blur.region.x / blur.region.y;
	let lo = centre - 0.5 * width;
	let hi = centre + 0.5 * width;
	var sum = vec2<f32>(0.0);
	for (var x = i32(floor(lo)); x <= i32(floor(hi)); x++) {
		let weight = max(min(hi, f32(x + 1)) - max(lo, f32(x)), 0.0);
		sum += weight * point_shadow_warp(textureLoad(light_depth_array, vec2<i32>(clamp(x, 0, last), texel.y), layer, 0));
	}
	return vec4<f32>(sum / width, 0.0, 0.0);
}

// A face no caster was drawn into: the moments of what it leaves empty
@fragment
fn fs_point_shadow_empty(input: FullscreenOutput) -> @location(0) vec4<f32> {
	return vec4<f32>(point_shadow_warp(1.0), 0.0, 0.0);
}

// The rows down into a moment texel
@fragment
fn fs_point_shadow_cols(input: FullscreenOutput) -> @location(0) vec4<f32> {
	let texel = vec2<i32>(floor(input.clip.xy));
	let last = i32(blur.region.x) - 1;
	let width = point_shadow_width();
	let centre = (f32(texel.y) + 0.5) * blur.region.x / blur.region.y;
	let lo = centre - 0.5 * width;
	let hi = centre + 0.5 * width;
	var sum = vec2<f32>(0.0);
	for (var y = i32(floor(lo)); y <= i32(floor(hi)); y++) {
		let weight = max(min(hi, f32(y + 1)) - max(lo, f32(y)), 0.0);
		sum += weight * textureLoad(sun_rows, vec2<i32>(texel.x, clamp(y, 0, last)), 0).xy;
	}
	return vec4<f32>(sum / width, 0.0, 0.0);
}

// A live view's kept local-light shadows (render::kept_shadows): a face's depth put back under a scissor from
// its static casters' depth (`light_depth_array`, the draw's instance its layer), or cleared there (depth 1)
struct KeptDepth {
	@builtin(position) clip: vec4<f32>,
	@location(0) @interpolate(flat) layer: u32,
}

@vertex
fn vs_kept_depth(@builtin(vertex_index) index: u32, @builtin(instance_index) layer: u32) -> KeptDepth {
	let x = f32(i32(index & 1u) * 4 - 1);
	let y = f32(i32(index & 2u) * 2 - 1);
	var output: KeptDepth;
	output.clip = vec4<f32>(x, y, 1.0, 1.0);
	output.layer = layer;
	return output;
}

@fragment
fn fs_kept_depth(input: KeptDepth) -> @builtin(frag_depth) f32 {
	return textureLoad(light_depth_array, vec2<i32>(floor(input.clip.xy)), i32(input.layer), 0);
}
