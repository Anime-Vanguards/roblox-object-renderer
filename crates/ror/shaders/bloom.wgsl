// The bloom a Roblox client draws (notes/render.md "Bloom"; its parameters: render/bloom.rs), read from what
// its passes write: the resolved scene, as a client keeps it (√ of the exposed light over the cap, 10 bits a
// channel, dithered), then a chain of half-resolution levels down and back up. Going down, a texel is nine
// bilinear reads of the finer level round its centre, 0.72 of its own side apart; the first level's are of the
// square root and squared, and keep their brightest channel's excess over the threshold. Going up, each level
// adds a 3 x 3 tent of the coarser one. Every level is stored as a client stores it, in R11G11B10 floats. The
// resolve reads the first level bilinearly.

struct BloomParams {
	// x the exposure multiplier over the cap (fs_extract), y the threshold (a client's light: 4 at the cap,
	// LIGHT_AT_CAP), z what the excess over it is multiplied by (fs_down)
	source: vec4<f32>,
	// x render pixels per source pixel (fs_extract), y (fs_up) the coarser level's weight, z (fs_down) 1 for
	// the first level, which reads the source
	step: vec4<f32>,
}

@group(0) @binding(0) var input: texture_2d<f32>;
@group(0) @binding(1) var<uniform> bloom: BloomParams;
// fs_up: the level the coarser one is added to
@group(0) @binding(2) var addend: texture_2d<f32>;
@group(0) @binding(3) var bloom_sampler: sampler;

// A client's light where the scene target's channel is full: it keeps √(light / 4)
const LIGHT_AT_CAP: f32 = 4.0;
// fs_down: what the first level divides by besides the light's brightest channel
const FAINT: f32 = 0.001;
// the nine reads' places, in texels of the level being made, and their weights: the middle one's, the sides',
// the corners' (5, 6 and 4 of 48)
const DOWN_STEP: f32 = 0.72;
const DOWN_MIDDLE: f32 = 4.0 / 48.0;
const DOWN_SIDE: f32 = 6.0 / 48.0;
const DOWN_CORNER: f32 = 5.0 / 48.0;

// what a client's bloom textures keep of a texel: R11G11B10 floats, rounded towards zero (6 mantissa bits for
// red and green, 5 for blue)
fn stored(color: vec3<f32>) -> vec4<f32> {
	let bits = bitcast<vec3<u32>>(max(color, vec3<f32>(0.0)));
	return vec4<f32>(bitcast<vec3<f32>>(bits & vec3<u32>(0xfffe0000u, 0xfffe0000u, 0xfffc0000u)), 1.0);
}

// Interleaved gradient noise of a pixel: what a client dithers its scene target's 10 bits with
fn gradient_noise(pixel: vec2<f32>) -> f32 {
	return fract(52.9829189 * fract(dot(pixel, vec2<f32>(0.06711056, 0.00583715))));
}

@fragment
fn fs_extract(input_position: FullscreenOutput) -> @location(0) vec4<f32> {
	// the pixel's supersamples averaged in the scene target's √x as the client's MSAA resolve averages its
	// samples. The scene target holds premultiplied √x, light that covers nothing included: what shows over
	// black (an opaque background's alpha is 1), so over a transparent background what glows is what glows
	// over black (notes/render.md "Transparent backgrounds")
	let factor = i32(bloom.step.x);
	let origin = vec2<i32>(input_position.clip.xy) * factor;
	var sum = vec3<f32>(0.0);
	for (var y = 0; y < factor; y++) {
		for (var x = 0; x < factor; x++) {
			sum += textureLoad(input, origin + vec2<i32>(x, y), 0).rgb;
		}
	}
	let encoded = min(sum * (sqrt(bloom.source.x) / f32(factor * factor)), vec3<f32>(1.0));
	return vec4<f32>(floor(encoded * 1023.0 + gradient_noise(input_position.clip.xy)) / 1023.0, 1.0);
}

@fragment
fn fs_down(input_position: FullscreenOutput) -> @location(0) vec4<f32> {
	// the target's size is half the input's, rounded down: the reads go by the share of the picture
	let size = max(floor(vec2<f32>(textureDimensions(input)) * 0.5), vec2<f32>(1.0));
	let first = bloom.step.z > 0.5;
	var color = vec3<f32>(0.0);
	for (var y = -1; y <= 1; y++) {
		for (var x = -1; x <= 1; x++) {
			let at = (input_position.clip.xy + vec2<f32>(f32(x), f32(y)) * DOWN_STEP) / size;
			var texel = textureSampleLevel(input, bloom_sampler, at, 0.0).rgb;
			if (first) {
				texel = texel * texel * LIGHT_AT_CAP;
			}
			let sides = abs(x) + abs(y);
			color += texel * select(select(DOWN_CORNER, DOWN_SIDE, sides == 1), DOWN_MIDDLE, sides == 0);
		}
	}
	if (!first) {
		// (a hair over: a level area keeps its value through the nine weights' rounding)
		return stored(color * 1.000001);
	}
	// the brightest channel's excess over the threshold, the colour's ratios kept; nothing under it glows
	let peak = max(color.r, max(color.g, color.b));
	let excess = max(peak - bloom.source.y, 0.0);
	// the faintest light keeps less than its excess (a client's levels at Threshold 0: 0.20, 0.36, 0.49, 0.68,
	// 0.80 and 0.89 of light 0.00025, 0.00056, 0.001, 0.0023, 0.004 and 0.009), a full channel a hair under its
	// own (1.984 of 2 stored)
	return stored(color * (excess / (peak + FAINT)) * bloom.source.z);
}

@fragment
fn fs_up(input_position: FullscreenOutput) -> @location(0) vec4<f32> {
	// this level's texel and a tent of the coarser level, 1 2 1 by the column and the row a texel of it apart
	let texel = 1.0 / vec2<f32>(textureDimensions(input));
	let middle = input_position.clip.xy / vec2<f32>(textureDimensions(addend));
	var color = vec3<f32>(0.0);
	for (var y = -1; y <= 1; y++) {
		for (var x = -1; x <= 1; x++) {
			let weight = f32(2 - abs(x)) * f32(2 - abs(y)) / 16.0;
			color += textureSampleLevel(input, bloom_sampler, middle + vec2<f32>(f32(x), f32(y)) * texel, 0.0).rgb * weight;
		}
	}
	return stored(textureLoad(addend, vec2<i32>(input_position.clip.xy), 0).rgb + color * bloom.step.y);
}
