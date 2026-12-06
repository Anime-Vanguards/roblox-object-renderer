// Point and spot lights' shadow moments (lights.wgsl `point_light_shadow`), fused into one streaming
// compute pass over all faces in parallel using workgroup shared memory: each workgroup walks down a
// 32x64 moment tile four depth rows at a time, warping each depth texel once into a small row buffer,
// row-blurring into a 16-row ring buffer, and column-blurring finished moment rows straight into the
// output array layer. Matches shadow_blur.wgsl's `fs_point_shadow_rows` + `fs_point_shadow_cols`
// bit-for-bit without intermediate row-target VRAM traffic or per-face render-pass barriers.

const POINT_SHADOW_WARP: f32 = 16.7;
const POINT_SHADOW_BOX: f32 = 0.02734;
const TILE_W: u32 = 32u;
const TILE_H: u32 = 64u;
const STEP_Y: u32 = 4u;
const MAX_SRC_W: u32 = 80u;
const RING_H: u32 = 16u;

struct PointShadowFace {
	// near, far, range, face tangent span
	params: vec4<f32>,
	// map_size, moment_size, depth_layer, out_layer
	layers: vec4<u32>,
	// xy the tile (TILE_W x TILE_H moment texels) the dispatch's first workgroup takes: a live view's kept face
	// computes again only the tiles its changed depth reaches (render::kept_shadows), each texel as the whole
	// face's dispatch computes it
	tile: vec4<u32>,
}

@group(0) @binding(0) var<storage, read> faces: array<PointShadowFace>;
@group(0) @binding(1) var light_depth_array: texture_depth_2d_array;
@group(0) @binding(2) var point_moments: texture_storage_2d_array<rg32float, write>;

var<workgroup> row_w: array<vec2<f32>, 320>;  // STEP_Y * MAX_SRC_W (2.5 KB)
var<workgroup> ring: array<vec2<f32>, 512>;   // RING_H * TILE_W (4.0 KB)

@compute @workgroup_size(32, 4, 1)
fn cs_point_shadow_moments(
	@builtin(workgroup_id) wg_id: vec3<u32>,
	@builtin(local_invocation_id) lid: vec3<u32>,
) {
	let face = faces[wg_id.z];
	let map_size_i = i32(face.layers.x);
	let moment_size_i = i32(face.layers.y);
	let map_size = f32(face.layers.x);
	let moment_size = f32(face.layers.y);
	let scale = map_size / moment_size;
	let last = map_size_i - 1;
	let depth_layer = i32(face.layers.z);
	let out_layer = i32(face.layers.w);
	let width = POINT_SHADOW_BOX * map_size / face.params.w;
	let half_w = 0.5 * width;

	let mx0 = i32((wg_id.x + face.tile.x) * TILE_W);
	let my0 = i32((wg_id.y + face.tile.y) * TILE_H);
	let mx_last = min(mx0 + i32(TILE_W) - 1, moment_size_i - 1);
	let my_end = min(my0 + i32(TILE_H), moment_size_i);
	let my_last = my_end - 1;

	let x_base = i32(floor((f32(mx0) + 0.5) * scale - half_w));
	let x_end = i32(floor((f32(mx_last) + 0.5) * scale + half_w));
	let y_base = i32(floor((f32(my0) + 0.5) * scale - half_w));
	let y_end = i32(floor((f32(my_last) + 0.5) * scale + half_w));
	let src_w = u32(x_end - x_base + 1);
	let src_h = u32(y_end - y_base + 1);

	let mx = mx0 + i32(lid.x);
	let mx_valid = mx < moment_size_i;
	let cx = (f32(mx) + 0.5) * scale;
	let lo_x = cx - half_w;
	let hi_x = cx + half_w;
	let x0 = i32(floor(lo_x));
	let x1 = i32(floor(hi_x));
	let sx0 = u32(x0 - x_base);
	let sx1 = u32(x1 - x_base);
	let wx0 = f32(x0 + 1) - lo_x;
	let wx1 = hi_x - f32(x1);
	let single_x = x0 == x1;
	let single_wx = max(min(hi_x, f32(x0 + 1)) - max(lo_x, f32(x0)), 0.0);

	let near = face.params.x;
	let far = face.params.y;
	let range = face.params.z;
	let row_off = lid.y * MAX_SRC_W;
	let steps = (src_h + STEP_Y - 1u) / STEP_Y;
	var next_my = my0;

	for (var step = 0u; step < steps; step++) {
		let sy_base = step * STEP_Y;
		let sy = sy_base + lid.y;
		if (sy < src_h) {
			let py = clamp(y_base + i32(sy), 0, last);
			for (var sx = lid.x; sx < src_w; sx += TILE_W) {
				let px = clamp(x_base + i32(sx), 0, last);
				let stored = textureLoad(light_depth_array, vec2<i32>(px, py), depth_layer, 0);
				let z = select(min(far * near / (far - stored * (far - near)) / range, 1.0), 1.0, stored >= 1.0);
				let w = -exp(-POINT_SHADOW_WARP * z);
				row_w[row_off + sx] = vec2<f32>(w, w * w);
			}
		}
		workgroupBarrier();

		if (sy < src_h && mx_valid) {
			var sum = vec2<f32>(0.0);
			if (single_x) {
				sum = single_wx * row_w[row_off + sx0];
			} else {
				sum = wx0 * row_w[row_off + sx0];
				for (var s = sx0 + 1u; s < sx1; s++) {
					sum += row_w[row_off + s];
				}
				sum += wx1 * row_w[row_off + sx1];
			}
			ring[(sy & (RING_H - 1u)) * TILE_W + lid.x] = sum / width;
		}
		workgroupBarrier();

		let y_hi_done = y_base + i32(min(sy_base + STEP_Y, src_h)) - 1;
		let my = next_my + i32(lid.y);
		if (my < my_end) {
			let cy = (f32(my) + 0.5) * scale;
			let lo_y = cy - half_w;
			let hi_y = cy + half_w;
			let y0 = i32(floor(lo_y));
			let y1 = i32(floor(hi_y));
			if (y1 <= y_hi_done && mx_valid) {
				let sy0 = u32(y0 - y_base);
				let sy1 = u32(y1 - y_base);
				var sum = vec2<f32>(0.0);
				if (y0 == y1) {
					let weight = max(min(hi_y, f32(y0 + 1)) - max(lo_y, f32(y0)), 0.0);
					sum = weight * ring[(sy0 & (RING_H - 1u)) * TILE_W + lid.x];
				} else {
					let wy0 = f32(y0 + 1) - lo_y;
					let wy1 = hi_y - f32(y1);
					sum = wy0 * ring[(sy0 & (RING_H - 1u)) * TILE_W + lid.x];
					for (var s = sy0 + 1u; s < sy1; s++) {
						sum += ring[(s & (RING_H - 1u)) * TILE_W + lid.x];
					}
					sum += wy1 * ring[(sy1 & (RING_H - 1u)) * TILE_W + lid.x];
				}
				textureStore(point_moments, vec2<i32>(mx, my), out_layer, vec4<f32>(sum / width, 0.0, 0.0));
			}
		}
		for (var r = 0; r < 4; r++) {
			if (next_my < my_end && i32(floor((f32(next_my) + 0.5) * scale + half_w)) <= y_hi_done) {
				next_my += 1;
			}
		}
	}
}

@compute @workgroup_size(16, 8, 1)
fn cs_point_shadow_empty(@builtin(global_invocation_id) gid: vec3<u32>) {
	let face = faces[gid.z];
	if (gid.x < face.layers.y && gid.y < face.layers.y) {
		let w = -exp(-POINT_SHADOW_WARP);
		textureStore(point_moments, vec2<i32>(gid.xy), i32(face.layers.w), vec4<f32>(w, w * w, 0.0, 0.0));
	}
}
