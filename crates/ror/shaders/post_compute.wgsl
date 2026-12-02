// Compute fast paths for post effects on hardware GPUs (post.rs): shared-memory downsampling for
// DepthOfFieldEffect (`cs_dof_down_2`, `cs_dof_down_4`), workgroup-shared ring table bokeh
// (`cs_dof_bokeh`), fused small-radius Gaussian blur (`cs_post_blur_hv_small`, radius <= 3), and
// two-pass separable shared-memory Gaussian blur (`cs_post_blur_h`, `cs_post_blur_v`, radius <= 14).
// Matches the fragment shaders in post.wgsl bit-for-bit; software adapters (WARP, llvmpipe) keep
// the fragment passes.

struct PostParams {
	blur: vec4<f32>,
	focus: vec4<f32>,
	lens: vec4<f32>,
	texels: vec4<f32>,
}

@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var<uniform> post: PostParams;
@group(0) @binding(2) var post_sampler: sampler;
@group(0) @binding(3) var scene_depth: texture_depth_2d;
@group(0) @binding(4) var out_tex: texture_storage_2d<rgba16float, write>;

fn dof_distance(pixel: vec2<i32>, size: vec2<f32>) -> f32 {
	let depth_value = textureLoad(scene_depth, pixel, 0);
	if (depth_value <= 0.0) {
		return 1e9;
	}
	let ndc = vec2<f32>((f32(pixel.x) + 0.5) / size.x * 2.0 - 1.0, 1.0 - (f32(pixel.y) + 0.5) / size.y * 2.0);
	let ray = ndc * vec2<f32>(post.lens.y * post.lens.z, post.lens.y);
	return post.lens.x / depth_value * sqrt(1.0 + dot(ray, ray));
}

fn dof_share(distance: f32) -> f32 {
	if (post.blur.x > 0.5) {
		return saturate((min(post.focus.x - post.focus.y, 200.0) + 0.5 - distance) / max(distance, 1e-3));
	}
	let reach = min(distance, 500.0);
	return saturate((reach - (post.focus.x + post.focus.y + 0.5)) / reach);
}

fn dof_radius(share: f32) -> f32 {
	if (post.blur.x > 0.5) {
		return post.lens.w;
	}
	return post.lens.w * share * share * post.blur.y;
}

fn premultiplied_radiance(texel: vec4<f32>) -> vec3<f32> {
	if (texel.a == 1.0) {
		return texel.rgb * texel.rgb;
	}
	let straight = select(vec3<f32>(0.0), texel.rgb / texel.a, texel.a > 1e-5);
	return straight * straight * texel.a;
}

// Half-resolution DoF downsample (factor = 2): loads each source pixel and depth once per 34x18 tile
// (4x fewer texture/depth loads and radiance/distance evaluations than fs_dof_down).
var<workgroup> dof_tile_2: array<vec4<f32>, 612>; // 34 * 18

@compute @workgroup_size(16, 8, 1)
fn cs_dof_down_2(
	@builtin(workgroup_id) wg_id: vec3<u32>,
	@builtin(local_invocation_id) lid: vec3<u32>,
	@builtin(global_invocation_id) gid: vec3<u32>,
) {
	let bounds = vec2<i32>(textureDimensions(source));
	let size = vec2<f32>(bounds);
	let near = post.blur.x > 0.5;
	let base = vec2<i32>(wg_id.xy * vec2<u32>(16u, 8u)) * 2 - 1;
	let tid = lid.y * 16u + lid.x;
	for (var idx = tid; idx < 612u; idx += 128u) {
		let lx = i32(idx % 34u);
		let ly = i32(idx / 34u);
		let pixel = clamp(base + vec2<i32>(lx, ly), vec2<i32>(0), bounds - 1);
		let rad = premultiplied_radiance(textureLoad(source, pixel, 0));
		let dist = dof_distance(pixel, size);
		dof_tile_2[idx] = vec4<f32>(rad, dist);
	}
	workgroupBarrier();

	let out_dim = textureDimensions(out_tex);
	if (gid.x >= out_dim.x || gid.y >= out_dim.y) {
		return;
	}
	var light = vec3<f32>(0.0);
	var extreme = select(0.0, 1e10, near);
	let lx0 = lid.x * 2u;
	let ly0 = lid.y * 2u;
	for (var y = 0u; y < 4u; y++) {
		let wy = select(0.08, 0.42, y == 1u || y == 2u);
		let row = (ly0 + y) * 34u + lx0;
		for (var x = 0u; x < 4u; x++) {
			let wx = select(0.08, 0.42, x == 1u || x == 2u);
			let s = dof_tile_2[row + x];
			light += s.rgb * wx * wy;
			extreme = select(max(extreme, s.a), min(extreme, s.a), near);
		}
	}
	textureStore(out_tex, vec2<i32>(gid.xy), vec4<f32>(light, dof_share(extreme)));
}

// Quarter-resolution DoF downsample (factor = 4): loads each source pixel and depth once per 36x20 tile
// (fits within WebGPU's 16 KiB baseline workgroup storage limit: 720 * 16 = 11,520 bytes).
var<workgroup> dof_tile_4: array<vec4<f32>, 720>; // 36 * 20

fn dof_tap_4(index: u32) -> f32 {
	let from_middle = abs(f32(index) - 3.5);
	return select(select(select(0.02, 0.06, from_middle < 3.0), 0.17, from_middle < 2.0), 0.25, from_middle < 1.0);
}

@compute @workgroup_size(8, 4, 1)
fn cs_dof_down_4(
	@builtin(workgroup_id) wg_id: vec3<u32>,
	@builtin(local_invocation_id) lid: vec3<u32>,
	@builtin(global_invocation_id) gid: vec3<u32>,
) {
	let bounds = vec2<i32>(textureDimensions(source));
	let size = vec2<f32>(bounds);
	let near = post.blur.x > 0.5;
	let base = vec2<i32>(wg_id.xy * vec2<u32>(8u, 4u)) * 4 - 2;
	let tid = lid.y * 8u + lid.x;
	for (var idx = tid; idx < 720u; idx += 32u) {
		let lx = i32(idx % 36u);
		let ly = i32(idx / 36u);
		let pixel = clamp(base + vec2<i32>(lx, ly), vec2<i32>(0), bounds - 1);
		let rad = premultiplied_radiance(textureLoad(source, pixel, 0));
		let dist = dof_distance(pixel, size);
		dof_tile_4[idx] = vec4<f32>(rad, dist);
	}
	workgroupBarrier();

	let out_dim = textureDimensions(out_tex);
	if (gid.x >= out_dim.x || gid.y >= out_dim.y) {
		return;
	}
	var light = vec3<f32>(0.0);
	var extreme = select(0.0, 1e10, near);
	let lx0 = lid.x * 4u;
	let ly0 = lid.y * 4u;
	for (var y = 0u; y < 8u; y++) {
		let wy = dof_tap_4(y);
		let row = (ly0 + y) * 36u + lx0;
		for (var x = 0u; x < 8u; x++) {
			let wx = dof_tap_4(x);
			let s = dof_tile_4[row + x];
			light += s.rgb * wx * wy;
			extreme = select(max(extreme, s.a), min(extreme, s.a), near);
		}
	}
	textureStore(out_tex, vec2<i32>(gid.xy), vec4<f32>(light, dof_share(extreme)));
}

// Bokeh disc gather: precomputes the exact (cos, sin) ring direction table once per 16x16 workgroup
// using the GPU's own cos/sin, splits near/far outside the loop, and preserves exact sample order.
var<workgroup> bokeh_dirs: array<vec2<f32>, 816>; // sum_{r=1..16} 6*r

@compute @workgroup_size(16, 16, 1)
fn cs_dof_bokeh(
	@builtin(local_invocation_id) lid: vec3<u32>,
	@builtin(global_invocation_id) gid: vec3<u32>,
) {
	let rings = i32(post.blur.z);
	let total_samples = rings * (rings + 1) * 3;
	let tid = i32(lid.y * 16u + lid.x);
	for (var idx = tid; idx < total_samples; idx += 256) {
		let s = idx / 6;
		var r = i32(floor((sqrt(8.0 * f32(s) + 1.0) - 1.0) * 0.5)) + 1;
		while (r * (r + 1) / 2 <= s) {
			r += 1;
		}
		while ((r - 1) * r / 2 > s) {
			r -= 1;
		}
		let index = idx - (r - 1) * r * 3;
		let count = r * 6;
		let turn = 6.2831853 / f32(count);
		let offset = select(0.0, 0.5, (r & 1) == 1);
		let angle = (f32(index) + offset) * turn;
		bokeh_dirs[idx] = vec2<f32>(cos(angle), sin(angle));
	}
	workgroupBarrier();

	let dim = textureDimensions(source);
	if (gid.x >= dim.x || gid.y >= dim.y) {
		return;
	}
	let pixel = vec2<i32>(gid.xy);
	let size = vec2<f32>(dim);
	let clip = vec2<f32>(gid.xy) + 0.5;
	let middle = textureLoad(source, pixel, 0);
	let near = post.blur.x > 0.5;
	if (!near && middle.a <= 0.0) {
		textureStore(out_tex, pixel, vec4<f32>(0.0));
		return;
	}
	let reach = dof_radius(middle.a);
	if (reach < 0.5) {
		textureStore(out_tex, pixel, middle);
		return;
	}
	if (near) {
		var accum = middle * 0.75;
		var cursor = 0;
		for (var ring = 1; ring <= rings; ring++) {
			let radius = reach * f32(ring) / f32(rings);
			let count = ring * 6;
			for (var index = 0; index < count; index++) {
				let at = clip + bokeh_dirs[cursor] * radius;
				cursor += 1;
				accum += textureSampleLevel(source, post_sampler, at / size, 0.0);
			}
		}
		let total = 0.75 + f32(total_samples);
		textureStore(out_tex, pixel, accum / total);
		return;
	}
	var light = middle.rgb * 0.75;
	var total = 0.75;
	var cursor = 0;
	for (var ring = 1; ring <= rings; ring++) {
		let radius = reach * f32(ring) / f32(rings);
		let count = ring * 6;
		for (var index = 0; index < count; index++) {
			let at = clip + bokeh_dirs[cursor] * radius;
			cursor += 1;
			let s = textureSampleLevel(source, post_sampler, at / size, 0.0);
			let weight = saturate(min(reach, post.lens.w * s.a * s.a * post.blur.y) - radius + 0.5);
			light += s.rgb * weight;
			total += weight;
		}
	}
	textureStore(out_tex, pixel, vec4<f32>(light / total, middle.a));
}

// Exact f32 -> f16 round-toward-zero matching hardware Rgba16Float render-target writes (WGSL's
// pack2x16float rounds to nearest-even, which drifts by 1 f16 ULP from an intermediate RT pass).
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

// Fused horizontal + vertical Gaussian blur (small kernel, radius <= 3; 6,704 bytes <= 16 KiB):
// precomputes Gaussian weights once per 16x16 workgroup, keeps packed f16 tiles in shared memory
// (matching the intermediate Rgba16Float render target bit-for-bit via RTZ packing), and eliminates
// the intermediate target write/read/barrier.
var<workgroup> blur_w_s: array<f32, 4>;
var<workgroup> blur_in_s: array<vec2<u32>, 484>; // 22 * 22
var<workgroup> blur_h_s: array<vec2<u32>, 352>;  // 16 * 22

@compute @workgroup_size(16, 16, 1)
fn cs_post_blur_hv_small(
	@builtin(workgroup_id) wg_id: vec3<u32>,
	@builtin(local_invocation_id) lid: vec3<u32>,
	@builtin(global_invocation_id) gid: vec3<u32>,
) {
	let r = i32(post.blur.z);
	let sigma = post.blur.x;
	let dim = vec2<i32>(textureDimensions(source));
	let tid = lid.y * 16u + lid.x;
	// Precompute Gaussian weights in a single loop so the compiler matches fs_post_blur's exact loop codegen.
	if (tid == 0u) {
		for (var i = 0; i <= r; i++) {
			blur_w_s[u32(i)] = exp(-f32(i * i) / (2.0 * sigma * sigma));
		}
	}
	let in_w = u32(16 + 2 * r);
	let total_in = in_w * in_w;
	let base = vec2<i32>(wg_id.xy * 16u) - vec2<i32>(r, r);
	for (var idx = tid; idx < total_in; idx += 256u) {
		let lx = i32(idx % in_w);
		let ly = i32(idx / in_w);
		let p = clamp(base + vec2<i32>(lx, ly), vec2<i32>(0), dim - 1);
		let v = textureLoad(source, p, 0);
		blur_in_s[idx] = vec2<u32>(pack2x16float(v.xy), pack2x16float(v.zw));
	}
	workgroupBarrier();

	var total = 0.0;
	for (var i = -r; i <= r; i++) {
		total += blur_w_s[u32(abs(i))];
	}
	let total_h = 16u * in_w;
	for (var idx = tid; idx < total_h; idx += 256u) {
		let ox = idx & 15u;
		let ly = idx >> 4u;
		let center_x = i32(ox) + r;
		let row = ly * in_w;
		var sum = vec4<f32>(0.0);
		for (var i = -r; i <= r; i++) {
			let packed = blur_in_s[row + u32(center_x + i)];
			let val = vec4<f32>(unpack2x16float(packed.x), unpack2x16float(packed.y));
			sum += val * blur_w_s[u32(abs(i))];
		}
		let res = sum / total;
		blur_h_s[idx] = vec2<u32>(pack_f16_rtz(res.xy), pack_f16_rtz(res.zw));
	}
	workgroupBarrier();

	if (i32(gid.x) < dim.x && i32(gid.y) < dim.y) {
		let center_y = i32(lid.y) + r;
		var sum = vec4<f32>(0.0);
		for (var i = -r; i <= r; i++) {
			let packed = blur_h_s[u32(center_y + i) * 16u + lid.x];
			let val = vec4<f32>(unpack2x16float(packed.x), unpack2x16float(packed.y));
			sum += val * blur_w_s[u32(abs(i))];
		}
		textureStore(out_tex, vec2<i32>(gid.xy), sum / total);
	}
}

// Separable 1D horizontal Gaussian blur (radius <= 14; 2,556 bytes <= 16 KiB): precomputes weights
// once per 128-wide row tile and writes directly to the Rgba16Float target so hardware RTZ matches
// fs_post_blur bit-for-bit with zero redundant blurs.
var<workgroup> blur_w_h: array<f32, 15>;
var<workgroup> blur_row_h: array<vec4<f32>, 156>; // 128 + 2 * 14

@compute @workgroup_size(128, 1, 1)
fn cs_post_blur_h(
	@builtin(workgroup_id) wg_id: vec3<u32>,
	@builtin(local_invocation_id) lid: vec3<u32>,
	@builtin(global_invocation_id) gid: vec3<u32>,
) {
	let r = i32(post.blur.z);
	let sigma = post.blur.x;
	let dim = vec2<i32>(textureDimensions(source));
	let tid = lid.x;
	if (tid == 0u) {
		for (var i = 0; i <= r; i++) {
			blur_w_h[u32(i)] = exp(-f32(i * i) / (2.0 * sigma * sigma));
		}
	}
	let in_w = u32(128 + 2 * r);
	let base_x = i32(wg_id.x * 128u) - r;
	let y = min(i32(gid.y), dim.y - 1);
	for (var idx = tid; idx < in_w; idx += 128u) {
		let x = clamp(base_x + i32(idx), 0, dim.x - 1);
		blur_row_h[idx] = textureLoad(source, vec2<i32>(x, y), 0);
	}
	workgroupBarrier();

	if (i32(gid.x) < dim.x && i32(gid.y) < dim.y) {
		var total = 0.0;
		var sum = vec4<f32>(0.0);
		let center = i32(tid) + r;
		for (var i = -r; i <= r; i++) {
			let w = blur_w_h[u32(abs(i))];
			sum += blur_row_h[u32(center + i)] * w;
			total += w;
		}
		textureStore(out_tex, vec2<i32>(gid.xy), sum / total);
	}
}

// Separable 1D vertical Gaussian blur (radius <= 14; 7,740 bytes <= 16 KiB): 16x16 threads output
// a 16x32 tile (2 rows per thread) with 128-byte coalesced reads/writes and lossless f16 packing of
// the Rgba16Float intermediate input.
var<workgroup> blur_w_v: array<f32, 15>;
var<workgroup> blur_col_v: array<vec2<u32>, 960>; // 16 * (32 + 2 * 14)

@compute @workgroup_size(16, 16, 1)
fn cs_post_blur_v(
	@builtin(workgroup_id) wg_id: vec3<u32>,
	@builtin(local_invocation_id) lid: vec3<u32>,
	@builtin(global_invocation_id) gid: vec3<u32>,
) {
	let r = i32(post.blur.z);
	let sigma = post.blur.x;
	let dim = vec2<i32>(textureDimensions(source));
	let tid = lid.y * 16u + lid.x;
	if (tid == 0u) {
		for (var i = 0; i <= r; i++) {
			blur_w_v[u32(i)] = exp(-f32(i * i) / (2.0 * sigma * sigma));
		}
	}
	let in_h = u32(32 + 2 * r);
	let base_x = i32(wg_id.x * 16u);
	let base_y = i32(wg_id.y * 32u) - r;
	let px = min(base_x + i32(lid.x), dim.x - 1);
	for (var ly = lid.y; ly < in_h; ly += 16u) {
		let py = clamp(base_y + i32(ly), 0, dim.y - 1);
		let v = textureLoad(source, vec2<i32>(px, py), 0);
		blur_col_v[ly * 16u + lid.x] = vec2<u32>(pack2x16float(v.xy), pack2x16float(v.zw));
	}
	workgroupBarrier();

	let gx = base_x + i32(lid.x);
	if (gx >= dim.x) {
		return;
	}
	var total = 0.0;
	for (var i = -r; i <= r; i++) {
		total += blur_w_v[u32(abs(i))];
	}
	for (var row = 0u; row < 2u; row++) {
		let oy = lid.y + row * 16u;
		let gy = i32(wg_id.y * 32u + oy);
		if (gy < dim.y) {
			let center = i32(oy) + r;
			var sum = vec4<f32>(0.0);
			for (var i = -r; i <= r; i++) {
				let packed = blur_col_v[u32(center + i) * 16u + lid.x];
				let val = vec4<f32>(unpack2x16float(packed.x), unpack2x16float(packed.y));
				sum += val * blur_w_v[u32(abs(i))];
			}
			textureStore(out_tex, vec2<i32>(gx, gy), sum / total);
		}
	}
}
