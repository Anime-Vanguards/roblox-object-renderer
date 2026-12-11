// Image-space post effects (notes/render.md "Post effects"): DepthOfFieldEffect and BlurEffect on the
// scene's radiance before the bloom. Their blurs run at reduced resolution with few taps a pixel and are
// sampled back bilinearly, so no pass grows long on large renders.

struct PostParams {
	// x Gaussian sigma in input texels, y direction (0 horizontal, 1 vertical), z kernel radius;
	// fs_post_blur_down: x the most a channel holds, y what a glow's light is of the scene's; fs_post_blur_out:
	// x the blurred level's share; fs_dof_*: x the field's side (0 behind, 1 before), y its intensity, z the disc's
	// rings
	blur: vec4<f32>,
	// depth of field: x FocusDistance, y InFocusRadius, z FarIntensity, w NearIntensity
	focus: vec4<f32>,
	// depth of field: x the camera's near plane (reversed-Z depth → view depth), y tan of half the vertical field
	// of view, z the view's aspect, w the disc's radius at share 1 (texels of the field's level)
	lens: vec4<f32>,
	// x the blurred level's texel size in render pixels in fs_post_over, the supersamples a pixel's side in
	// fs_post_blur_down, the field's level's texel in fs_dof_down
	texels: vec4<f32>,
}

@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var<uniform> post: PostParams;
@group(0) @binding(2) var post_sampler: sampler;
@group(0) @binding(3) var level_mid: texture_2d<f32>;
@group(0) @binding(4) var level_wide: texture_2d<f32>;
@group(0) @binding(5) var scene_depth: texture_depth_2d;
@group(0) @binding(6) var level_near: texture_2d<f32>;

// A 2 x 2 box down to the next level, the frame's edge repeated
@fragment
fn fs_post_down(input: FullscreenOutput) -> @location(0) vec4<f32> {
	let size = vec2<i32>(textureDimensions(source));
	let origin = vec2<i32>(input.clip.xy) * 2;
	var sum = vec4<f32>(0.0);
	for (var y = 0; y < 2; y++) {
		for (var x = 0; x < 2; x++) {
			sum += textureLoad(source, min(origin + vec2<i32>(x, y), size - 1), 0);
		}
	}
	return sum * 0.25;
}

// One direction of a Gaussian, the frame's edge repeated
@fragment
fn fs_post_blur(input: FullscreenOutput) -> @location(0) vec4<f32> {
	let center = vec2<i32>(input.clip.xy);
	let size = vec2<i32>(textureDimensions(source));
	let sigma = post.blur.x;
	let radius = i32(post.blur.z);
	let step = select(vec2<i32>(1, 0), vec2<i32>(0, 1), post.blur.y > 0.5);
	var sum = vec4<f32>(0.0);
	var total = 0.0;
	for (var i = -radius; i <= radius; i++) {
		let weight = exp(-f32(i * i) / (2.0 * sigma * sigma));
		sum += textureLoad(source, clamp(center + step * i, vec2<i32>(0), size - 1), 0) * weight;
		total += weight;
	}
	return sum / total;
}

// BlurEffect as a Roblox client's passes make it (render::post `Blur`; notes/render.md "Post effects"). First
// the scene target (premultiplied √x, what a channel can hold: post.blur.x) at a quarter of the picture's size:
// each texel the mean of the 4 x 4 pixels round it (of their supersamples, texels.x a pixel's side), by its share
// of the picture where the size does not divide, then with the glow there (the bloom's first level, `level_wide`,
// times post.blur.y) over it in light
@fragment
fn fs_post_blur_down(input: FullscreenOutput) -> @location(0) vec4<f32> {
	let taps = i32(post.texels.x) * 2;
	let texel = 1.0 / vec2<f32>(textureDimensions(level_mid));
	let size = max(floor(vec2<f32>(textureDimensions(level_mid)) / (post.texels.x * 4.0)), vec2<f32>(1.0));
	let middle = input.clip.xy / size;
	var sum = vec4<f32>(0.0);
	for (var y = 0; y < taps; y++) {
		for (var x = 0; x < taps; x++) {
			// between four pixels: their mean
			let at = (vec2<f32>(f32(x), f32(y)) * 2.0 - f32(taps) + 1.0) * texel;
			let value = textureSampleLevel(level_mid, post_sampler, middle + at, 0.0);
			sum += vec4<f32>(min(value.rgb, vec3<f32>(post.blur.x)), value.a);
		}
	}
	let mean = sum / f32(taps * taps);
	let glow = textureSampleLevel(level_wide, post_sampler, middle, 0.0).rgb * post.blur.y;
	return vec4<f32>(min(sqrt(mean.rgb * mean.rgb + glow), vec3<f32>(post.blur.x)), mean.a);
}

// The blurred quarter (`level_mid`, read back bilinearly) over the sharp scene by its share (post.blur.x), in
// radiance (the blur itself is of its square root), back to premultiplied √x
@fragment
fn fs_post_blur_out(input: FullscreenOutput) -> @location(0) vec4<f32> {
	let sharp = textureLoad(source, vec2<i32>(input.clip.xy), 0);
	let blurred = textureSampleLevel(level_mid, post_sampler, input.clip.xy / vec2<f32>(textureDimensions(source)), 0.0);
	let mixed = mix(vec4<f32>(sharp.rgb * sharp.rgb, sharp.a), vec4<f32>(blurred.rgb * blurred.rgb, blurred.a), post.blur.x);
	return vec4<f32>(sqrt(mixed.rgb), mixed.a);
}

// Depth of field as a Roblox client's passes draw it (0.747; notes/render.md "Post effects"). A pixel's blur goes
// by its distance from the camera, not its view depth: behind the field its share of the largest is
// far = (min(L, 500) - (FocusDistance + InFocusRadius + 0.5)) / min(L, 500), before it
// near = (min(FocusDistance - InFocusRadius, 200) + 0.5 - L) / L, each held to 0-1. The far blur is a disc of
// radius far² · FarIntensity times the largest, drawn at half the picture's size; the near blur a disc of one
// radius over the whole picture at a quarter of its size (a half for a NearIntensity of 0.25 or less), laid over
// the pixels by their own share and by how much of the near blur's disc round them lies before the field.

// The distance from the camera of what `pixel` shows (post.lens: x the near plane, y tan of half the vertical
// field of view, z the aspect), 1e9 for the sky
fn dof_distance(pixel: vec2<i32>, size: vec2<f32>) -> f32 {
	let depth_value = textureLoad(scene_depth, pixel, 0);
	if (depth_value <= 0.0) {
		return 1e9;
	}
	let ndc = vec2<f32>((f32(pixel.x) + 0.5) / size.x * 2.0 - 1.0, 1.0 - (f32(pixel.y) + 0.5) / size.y * 2.0);
	let ray = ndc * vec2<f32>(post.lens.y * post.lens.z, post.lens.y);
	return post.lens.x / depth_value * sqrt(1.0 + dot(ray, ray));
}

// The field's share of its largest blur at a distance, behind (post.blur.x 0) or before it (1)
fn dof_share(distance: f32) -> f32 {
	if (post.blur.x > 0.5) {
		return saturate((min(post.focus.x - post.focus.y, 200.0) + 0.5 - distance) / max(distance, 1e-3));
	}
	let reach = min(distance, 500.0);
	return saturate((reach - (post.focus.x + post.focus.y + 0.5)) / reach);
}

// The disc's radius in texels of the field's level at a share (post.lens.w the largest, post.blur.y the intensity);
// the near disc's is post.lens.w whatever the share
fn dof_radius(share: f32) -> f32 {
	if (post.blur.x > 0.5) {
		return post.lens.w;
	}
	return post.lens.w * share * share * post.blur.y;
}

fn premultiplied_radiance(texel: vec4<f32>) -> vec3<f32> {
	// the scene target holds premultiplied √x
	if (texel.a == 1.0) {
		return texel.rgb * texel.rgb;
	}
	let straight = select(vec3<f32>(0.0), texel.rgb / texel.a, texel.a > 1e-5);
	return straight * straight * texel.a;
}

// The scene's light at the field's level (texels.x render pixels a side, 2 or 4): a 2 x 2 or 4 x 4 texel footprint
// filtered by the client's taps (0.08, 0.42, 0.42, 0.08 at a half), and the largest share of its pixels in a
fn dof_tap(index: i32, factor: i32) -> f32 {
	let from_middle = abs(f32(index) - f32(factor) + 0.5);
	if (factor == 2) {
		return select(0.08, 0.42, from_middle < 1.0);
	}
	return select(select(select(0.02, 0.06, from_middle < 3.0), 0.17, from_middle < 2.0), 0.25, from_middle < 1.0);
}

@fragment
fn fs_dof_down(input: FullscreenOutput) -> @location(0) vec4<f32> {
	let factor = i32(post.texels.x);
	let bounds = vec2<i32>(textureDimensions(source));
	let size = vec2<f32>(bounds);
	let origin = vec2<i32>(input.clip.xy) * factor - factor / 2;
	let near = post.blur.x > 0.5;
	var light = vec3<f32>(0.0);
	var extreme = select(0.0, 1e10, near);
	for (var y = 0; y < factor * 2; y++) {
		let wy = dof_tap(y, factor);
		let py = clamp(origin.y + y, 0, bounds.y - 1);
		for (var x = 0; x < factor * 2; x++) {
			let pixel = vec2<i32>(clamp(origin.x + x, 0, bounds.x - 1), py);
			light += premultiplied_radiance(textureLoad(source, pixel, 0)) * dof_tap(x, factor) * wy;
			let d = dof_distance(pixel, size);
			extreme = select(max(extreme, d), min(extreme, d), near);
		}
	}
	return vec4<f32>(light, dof_share(extreme));
}

// The disc: each texel gathers the texels within its own radius whose own radius reaches it (the smaller of the
// two decides), on rings of 6, 12, ... samples (post.blur.z rings), so a sharper foreground keeps its edge and
// lends little light to a blurrier background behind it. The near disc gathers every texel alike, its share too
// (how much of the disc lies before the field)
@fragment
fn fs_dof_bokeh(input: FullscreenOutput) -> @location(0) vec4<f32> {
	let size = vec2<f32>(textureDimensions(level_mid));
	let middle = textureLoad(level_mid, vec2<i32>(input.clip.xy), 0);
	let near = post.blur.x > 0.5;
	// what lies in the field is none of the far blur's (the client's level holds black there, so the Gaussian after
	// spreads none of its light into the blurred background beside it)
	if (!near && middle.a <= 0.0) {
		return vec4<f32>(0.0);
	}
	let reach = dof_radius(middle.a);
	if (reach < 0.5) {
		return middle;
	}
	let rings = i32(post.blur.z);
	// light and share times weight, and the weight; the middle sample stands for a disc of half a ring's width
	var light = middle.rgb * 0.75;
	var share = middle.a * 0.75;
	var total = 0.75;
	for (var ring = 1; ring <= rings; ring++) {
		let radius = reach * f32(ring) / f32(rings);
		let count = ring * 6;
		let turn = 6.2831853 / f32(count);
		let offset = select(0.0, 0.5, ring % 2 == 1);
		for (var index = 0; index < count; index++) {
			let angle = (f32(index) + offset) * turn;
			let at = input.clip.xy + vec2<f32>(cos(angle), sin(angle)) * radius;
			let sample = textureSampleLevel(level_mid, post_sampler, at / size, 0.0);
			let weight = select(saturate(min(reach, dof_radius(sample.a)) - radius + 0.5), 1.0, near);
			light += sample.rgb * weight;
			share += sample.a * weight;
			total += weight;
		}
	}
	return vec4<f32>(light / total, select(middle.a, share / total, near));
}

// The near disc's spread over what lies round a near blur: saturate(x share)^y of its disc's share (the client's
// near pictures, fitted over isolated dots and squares)
const DOF_NEAR_SPREAD = vec2<f32>(1.42, 1.68);

// The field's level (`level_mid`, read back bilinearly) over the sharp scene by saturate(1.5 share)² of each
// pixel's own share (the client's resolve), or before the field by the near disc's spread where that is more,
// back to premultiplied √x
@fragment
fn fs_dof_resolve(input: FullscreenOutput) -> @location(0) vec4<f32> {
	let pixel = vec2<i32>(input.clip.xy);
	let size = vec2<f32>(textureDimensions(source));
	let near = post.blur.x > 0.5;
	let own = saturate(1.5 * dof_share(dof_distance(pixel, size)));
	let sharp = premultiplied_radiance(textureLoad(source, pixel, 0));
	if (!near && own <= 0.0) {
		return vec4<f32>(sqrt(max(sharp, vec3<f32>(0.0))), 1.0);
	}
	let blurred = textureSampleLevel(level_mid, post_sampler, input.clip.xy / size, 0.0);
	// before the field the blur also spreads over what lies round it, by the near disc's share there
	let spread = select(0.0, pow(saturate(DOF_NEAR_SPREAD.x * blurred.a), DOF_NEAR_SPREAD.y), near && blurred.a > 0.0);
	let color = mix(sharp, blurred.rgb, max(own * own, spread));
	return vec4<f32>(sqrt(max(color, vec3<f32>(0.0))), 1.0);
}

// What blends laid over the depth of field's image: the layer `level_mid` (its texels texels.x render
// pixels, at least 1) holds it premultiplied in √x over transparent black, as the scene would have
// taken it, read back bilinearly
@fragment
fn fs_post_over(input: FullscreenOutput) -> @location(0) vec4<f32> {
	let pixel = vec2<i32>(input.clip.xy);
	let below = textureLoad(source, pixel, 0);
	let layer = textureSampleLevel(level_mid, post_sampler, input.clip.xy / (vec2<f32>(textureDimensions(level_mid)) * max(post.texels.x, 1.0)), 0.0);
	return vec4<f32>(layer.rgb + below.rgb * (1.0 - layer.a), layer.a + below.a * (1.0 - layer.a));
}

// Exact f32 -> f16 round-toward-zero matching hardware Rgba16Float render-target writes.
fn f32_to_f16_rtz(x: f32) -> u32 {
	let b = bitcast<u32>(x);
	let sign = (b >> 16u) & 0x8000u;
	let abs_b = b & 0x7FFFFFFFu;
	if (abs_b >= 0x38800000u && abs_b < 0x47800000u) {
		return sign | ((abs_b - 0x38000000u) >> 13u);
	}
	if (abs_b < 0x33800000u) {
		return sign;
	}
	if (abs_b < 0x38800000u) {
		let exp = abs_b >> 23u;
		let mant = (abs_b & 0x007FFFFFu) | 0x00800000u;
		return sign | (mant >> (126u - exp));
	}
	return pack2x16float(vec2<f32>(x, 0.0)) & 0xFFFFu;
}

fn pack_f16_rtz(v: vec2<f32>) -> u32 {
	return f32_to_f16_rtz(v.x) | (f32_to_f16_rtz(v.y) << 16u);
}

fn f16_round(v: vec4<f32>) -> vec4<f32> {
	return vec4<f32>(unpack2x16float(pack_f16_rtz(v.xy)), unpack2x16float(pack_f16_rtz(v.zw)));
}

// Composites up to three late transparent layers (`level_mid`, `level_wide`, `level_near`, with
// per-layer texel scales in `texels.xyz`; 0 disables a slot) in one pass, matching separate
// `Rgba16Float` `fs_post_over` passes bit-for-bit via intermediate f16 rounding.
@fragment
fn fs_post_over_batch(input: FullscreenOutput) -> @location(0) vec4<f32> {
	let pixel = vec2<i32>(input.clip.xy);
	var acc = textureLoad(source, pixel, 0);
	let l0 = textureSampleLevel(level_mid, post_sampler, input.clip.xy / (vec2<f32>(textureDimensions(level_mid)) * max(post.texels.x, 1.0)), 0.0);
	acc = vec4<f32>(l0.rgb + acc.rgb * (1.0 - l0.a), l0.a + acc.a * (1.0 - l0.a));
	if (post.texels.y > 0.0) {
		acc = f16_round(acc);
		let l1 = textureSampleLevel(level_wide, post_sampler, input.clip.xy / (vec2<f32>(textureDimensions(level_wide)) * max(post.texels.y, 1.0)), 0.0);
		acc = vec4<f32>(l1.rgb + acc.rgb * (1.0 - l1.a), l1.a + acc.a * (1.0 - l1.a));
	}
	if (post.texels.z > 0.0) {
		acc = f16_round(acc);
		let l2 = textureSampleLevel(level_near, post_sampler, input.clip.xy / (vec2<f32>(textureDimensions(level_near)) * max(post.texels.z, 1.0)), 0.0);
		acc = vec4<f32>(l2.rgb + acc.rgb * (1.0 - l2.a), l2.a + acc.a * (1.0 - l2.a));
	}
	return acc;
}

