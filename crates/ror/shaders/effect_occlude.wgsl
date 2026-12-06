// Exact-parity GPU 256xH effect occlusion compute pipeline (zero render passes, 0.00 ms CPU):
// 1. cs_init_occlude: clears depth_buf (+Inf), reads bitmask (0), dispatch_args, and effect envelope.
// 2. cs_mark_effects: projects z_offset > 0 effect AABBs into the 256xH reads bitmask + envelope.
// 3. cs_cull_occluders: filters scene occluders matching cost::ranked_occluders + may_hide_bounded
//    and appends surviving occluder indices + indirect workgroup dispatch count.
// 4. cs_build_fills: 1 workgroup per surviving occluder; transforms triangles from GeometryMegabuffer
//    to camera space, backface-culls, near-plane clips, projects, rejects against effect envelope &
//    max_limit, inline-rasterizes small triangles (<= 32 px) via atomicMin on positive IEEE-754 depth
//    bits, and appends only large (> 32 px) triangles to fills[].
// 5. cs_raster_tiles: 16x16 pixel-tile workgroups skipping unread tiles via reads bitmask and
//    rasterizing only the small set of large (> 32 px) fills using exact cost::cull::Fill math.
// 6. cs_test_effects + cs_gate_effects: tests effect AABBs against depth_buf (hiding_limit) and
//    writes DrawIndirect / DrawIndexedIndirect + target_cap args directly with zero CPU readback.

const OCCLUDER_MIN_PIXELS: f32 = 2.0;
const OCCLUDER_POSITIONS_PER_PIXEL: f32 = 0.67;
const EDGE: f32 = 1e-5;
const VERTEX_STRIDE_FLOATS: u32 = 13u; // sizeof(geometry::Vertex) == 52 bytes
const MAX_FILLS: u32 = 131072u;
const INF_DEPTH: f32 = 1e38;
const INF_DEPTH_BITS: u32 = 0x7F800000u; // +Inf in IEEE-754 f32
const INLINE_RASTER_MAX_PIXELS: i32 = 32;

// Layout of occ_meta:
//   [0] = fill_count
//   [1] = env_min_x
//   [2] = env_max_x
//   [3] = env_min_y
//   [4] = env_max_y
//   [5] = env_max_limit_bits (positive IEEE-754 f32 bits)
//   [6] = reserved
//   [7] = env_has_tests (0 or 1)
//   [8..] = 1-bit-per-pixel reads bitmask covering width * height pixels
const META_HEADER_WORDS: u32 = 8u;

struct OccludeUniforms {
	// Finite RH perspective matching cost::cull::Culler::projection (near..100000)
	cull_proj: mat4x4<f32>,
	// Rows 0..3 of culler.view (world -> camera space, looking down -Z)
	view_row0: vec4<f32>,
	view_row1: vec4<f32>,
	view_row2: vec4<f32>,
	// Frustum planes matching cost::cull::Culler::planes
	planes: array<vec4<f32>, 6>,
	// xyz = camera.eye, w = near (camera.near.max(0.01))
	eye_near: vec4<f32>,
	// xyz = camera.forward (-world.z_axis), w = farthest_effect_depth
	forward_far: vec4<f32>,
	// x = width (256), y = height, z = occluder_count, w = effect_count
	dims_counts: vec4<u32>,
	// x = gate_count, yzw = pad
	extra_counts: vec4<u32>,
}

struct GpuOccluder {
	// Model matrix transforming mesh/unit-cube vertices into world space
	model: mat4x4<f32>,
	// Inverse part CFrame rows (world -> part local space, for camera-inside-part check)
	inv_row0: vec4<f32>,
	inv_row1: vec4<f32>,
	inv_row2: vec4<f32>,
	// xyz = world AABB min, w = part.size.x * 0.5
	box_min_hx: vec4<f32>,
	// xyz = world AABB max, w = part.size.y * 0.5
	box_max_hy: vec4<f32>,
	// x = index_count, y = first_index, z = bitcast<u32>(base_vertex), w = distinct_positions (0 for primitives)
	mesh_pos: vec4<u32>,
	// x = part.size.z * 0.5, yzw = pad
	half_z_pad: vec4<f32>,
}

struct EffectBox {
	box_min: vec4<f32>,
	box_max: vec4<f32>,
}

struct GpuFill {
	// (a.x, a.y, b.x, b.y)
	ab: vec4<f32>,
	// (c.x, c.y, area, inv0)
	c_area_inv0: vec4<f32>,
	// (inv1, inv2, 0.0, 0.0)
	inv12_pad: vec4<f32>,
	// (min_x, max_x, min_y, max_y)
	rect: vec4<i32>,
}

// Indirect workgroup dispatch args for cs_build_fills = (visible_occluders, 1, 1).
// Stored in its own buffer separate from `occ_meta` so `dispatch_workgroups_indirect`
// never conflicts with `STORAGE_READ_WRITE`.
struct DispatchArgs {
	wg_x: atomic<u32>,
	wg_y: u32,
	wg_z: u32,
}

@group(0) @binding(0) var<uniform> u_occ: OccludeUniforms;
@group(0) @binding(1) var<storage, read> occluders: array<GpuOccluder>;
@group(0) @binding(2) var<storage, read> mega_vb: array<f32>;
@group(0) @binding(3) var<storage, read> mega_ib: array<u32>;
@group(0) @binding(4) var<storage, read> effect_boxes: array<EffectBox>;

// Group 1 for cs_init_occlude / cs_mark_effects / cs_cull_occluders.
@group(1) @binding(0) var<storage, read_write> dispatch_args: DispatchArgs;
@group(1) @binding(1) var<storage, read_write> visible_occs: array<u32>;
@group(1) @binding(2) var<storage, read_write> occ_meta: array<atomic<u32>>;

struct DrawIndirectArgs {
	vertex_count: u32,
	instance_count: u32,
	first_vertex: u32,
	first_instance: u32,
}

// 20-byte slot carrying either DrawIndexedIndirectArgs (indexed) or DrawIndirectArgs (first 16 bytes).
struct GateDrawOut {
	d0: u32,
	d1: u32,
	d2: u32,
	d3: u32,
	d4: u32,
}

struct EffectGateIn {
	// base_vertex (as u32) when indexed, first_vertex when non-indexed
	first_or_base: u32,
	// index_count when indexed, vertex_count when non-indexed
	count: u32,
	// low 31 bits = occ_slot (0x7FFFFFFFu = always visible), bit 31 = indexed flag
	occ_slot_flags: u32,
	cap_slot: u32,
}

// Group 1 for cs_build_fills / cs_raster_tiles / cs_test_effects (dispatch_args is NOT bound here).
@group(1) @binding(3) var<storage, read_write> fills: array<GpuFill>;
@group(1) @binding(4) var<storage, read_write> depth_buf: array<atomic<u32>>;
@group(1) @binding(5) var<storage, read_write> effect_visible: array<u32>;

// Group 1 for cs_gate_effects (writes indirect draw args directly from effect_visible with zero readback).
@group(1) @binding(6) var<storage, read> gate_in: array<EffectGateIn>;
@group(1) @binding(7) var<storage, read> gate_visible: array<u32>;
@group(1) @binding(8) var<storage, read_write> draw_indirect_out: array<GateDrawOut>;
@group(1) @binding(9) var<storage, read_write> cap_indirect_out: array<DrawIndirectArgs>;

fn view_transform(p: vec3<f32>) -> vec3<f32> {
	return vec3<f32>(
		dot(u_occ.view_row0.xyz, p) + u_occ.view_row0.w,
		dot(u_occ.view_row1.xyz, p) + u_occ.view_row1.w,
		dot(u_occ.view_row2.xyz, p) + u_occ.view_row2.w,
	);
}

fn project_cull(view_pt: vec3<f32>) -> vec3<f32> {
	let clip = u_occ.cull_proj * vec4<f32>(view_pt, 1.0);
	let ndc = clip.xyz / clip.w;
	let w = f32(u_occ.dims_counts.x);
	let h = f32(u_occ.dims_counts.y);
	return vec3<f32>((ndc.x * 0.5 + 0.5) * w, (0.5 - ndc.y * 0.5) * h, -view_pt.z);
}

fn box_in_frustum(bmin: vec3<f32>, bmax: vec3<f32>) -> bool {
	for (var i = 0u; i < 6u; i++) {
		let p = u_occ.planes[i];
		let corner = vec3<f32>(
			select(bmin.x, bmax.x, p.x >= 0.0),
			select(bmin.y, bmax.y, p.y >= 0.0),
			select(bmin.z, bmax.z, p.z >= 0.0),
		);
		if (dot(p.xyz, corner) + p.w < 0.0) {
			return false;
		}
	}
	return true;
}

@compute @workgroup_size(256)
fn cs_init_occlude(@builtin(global_invocation_id) gid: vec3<u32>) {
	let idx = gid.x;
	let pixels = u_occ.dims_counts.x * u_occ.dims_counts.y;
	if (idx == 0u) {
		atomicStore(&dispatch_args.wg_x, 0u);
		dispatch_args.wg_y = 1u;
		dispatch_args.wg_z = 1u;
		atomicStore(&occ_meta[0u], 0u);
		atomicStore(&occ_meta[1u], 0x7FFFFFFFu);
		atomicStore(&occ_meta[2u], 0u);
		atomicStore(&occ_meta[3u], 0x7FFFFFFFu);
		atomicStore(&occ_meta[4u], 0u);
		atomicStore(&occ_meta[5u], 0u);
		atomicStore(&occ_meta[6u], 0u);
		atomicStore(&occ_meta[7u], 0u);
	}
	if (idx < pixels) {
		atomicStore(&depth_buf[idx], INF_DEPTH_BITS);
	}
	let reads_words = (pixels + 31u) >> 5u;
	if (idx < reads_words) {
		atomicStore(&occ_meta[META_HEADER_WORDS + idx], 0u);
	}
}

@compute @workgroup_size(64)
fn cs_mark_effects(@builtin(global_invocation_id) gid: vec3<u32>) {
	let idx = gid.x;
	if (idx >= u_occ.dims_counts.w) {
		return;
	}
	let eb = effect_boxes[idx];
	let bmin = eb.box_min.xyz;
	let bmax = eb.box_max.xyz;
	let near = u_occ.eye_near.w;
	let wi = i32(u_occ.dims_counts.x);
	let hi = i32(u_occ.dims_counts.y);
	let wu = u_occ.dims_counts.x;

	var nearest = 1e30;
	var low_x = 1e30;
	var low_y = 1e30;
	var high_x = -1e30;
	var high_y = -1e30;
	for (var c = 0u; c < 8u; c++) {
		let pt = vec3<f32>(
			select(bmax.x, bmin.x, (c & 1u) == 0u),
			select(bmax.y, bmin.y, (c & 2u) == 0u),
			select(bmax.z, bmin.z, (c & 4u) == 0u),
		);
		let vp = view_transform(pt);
		if (-vp.z <= near) {
			return;
		}
		let proj = project_cull(vp);
		nearest = min(nearest, proj.z);
		low_x = min(low_x, proj.x);
		low_y = min(low_y, proj.y);
		high_x = max(high_x, proj.x);
		high_y = max(high_y, proj.y);
	}

	let x0 = i32(clamp(floor(low_x), 0.0, f32(wi - 1)));
	let x1 = max(i32(clamp(ceil(high_x) - 1.0, 0.0, f32(wi - 1))), x0);
	let y0 = i32(clamp(floor(low_y), 0.0, f32(hi - 1)));
	let y1 = max(i32(clamp(ceil(high_y) - 1.0, 0.0, f32(hi - 1))), y0);
	let limit = nearest * (1.0 - 1e-4) - 1e-3;

	atomicMin(&occ_meta[1u], u32(x0));
	atomicMax(&occ_meta[2u], u32(x1));
	atomicMin(&occ_meta[3u], u32(y0));
	atomicMax(&occ_meta[4u], u32(y1));
	if (limit > 0.0) {
		atomicMax(&occ_meta[5u], bitcast<u32>(limit));
	}
	atomicStore(&occ_meta[7u], 1u);

	for (var y = y0; y <= y1; y++) {
		let p0 = u32(y) * wu + u32(x0);
		let p1 = u32(y) * wu + u32(x1);
		let w0 = p0 >> 5u;
		let w1 = p1 >> 5u;
		for (var w = w0; w <= w1; w++) {
			let base = w << 5u;
			let lo = select(0u, p0 - base, p0 > base);
			let hi_bit = min(p1 - base, 31u);
			let mask = (0xFFFFFFFFu >> (31u - hi_bit)) & (0xFFFFFFFFu << lo);
			atomicOr(&occ_meta[META_HEADER_WORDS + w], mask);
		}
	}
}

@compute @workgroup_size(64)
fn cs_cull_occluders(@builtin(global_invocation_id) gid: vec3<u32>) {
	let idx = gid.x;
	if (idx >= u_occ.dims_counts.z) {
		return;
	}
	if (atomicLoad(&occ_meta[7u]) == 0u) {
		return;
	}
	let occ = occluders[idx];
	if (occ.mesh_pos.x == 0u) {
		return;
	}
	let bmin = occ.box_min_hx.xyz;
	let bmax = occ.box_max_hy.xyz;
	if (!box_in_frustum(bmin, bmax)) {
		return;
	}
	let eye = u_occ.eye_near.xyz;
	let local_eye = abs(vec3<f32>(
		dot(occ.inv_row0.xyz, eye) + occ.inv_row0.w,
		dot(occ.inv_row1.xyz, eye) + occ.inv_row1.w,
		dot(occ.inv_row2.xyz, eye) + occ.inv_row2.w,
	));
	let half_size = vec3<f32>(occ.box_min_hx.w, occ.box_max_hy.w, occ.half_z_pad.x);
	if (all(local_eye <= half_size)) {
		return;
	}
	let fwd = u_occ.forward_far.xyz;
	let near_corner = vec3<f32>(
		select(bmax.x, bmin.x, fwd.x >= 0.0),
		select(bmax.y, bmin.y, fwd.y >= 0.0),
		select(bmax.z, bmin.z, fwd.z >= 0.0),
	);
	if (dot(near_corner - eye, fwd) >= u_occ.forward_far.w) {
		return;
	}
	let w = f32(u_occ.dims_counts.x);
	let h = f32(u_occ.dims_counts.y);
	let near = u_occ.eye_near.w;
	var nearest_occ = 1e30;
	var low_x = 1e30;
	var low_y = 1e30;
	var high_x = -1e30;
	var high_y = -1e30;
	var covers_whole = false;
	for (var c = 0u; c < 8u; c++) {
		let pt = vec3<f32>(
			select(bmax.x, bmin.x, (c & 1u) == 0u),
			select(bmax.y, bmin.y, (c & 2u) == 0u),
			select(bmax.z, bmin.z, (c & 4u) == 0u),
		);
		let vp = view_transform(pt);
		if (-vp.z <= near) {
			covers_whole = true;
			break;
		}
		let proj = project_cull(vp);
		nearest_occ = min(nearest_occ, proj.z);
		low_x = min(low_x, proj.x);
		low_y = min(low_y, proj.y);
		high_x = max(high_x, proj.x);
		high_y = max(high_y, proj.y);
	}
	var pixels: f32;
	var side: f32;
	if (covers_whole) {
		pixels = w * h;
		side = max(w, h);
	} else {
		let env_x0 = i32(atomicLoad(&occ_meta[1u]));
		let env_x1 = i32(atomicLoad(&occ_meta[2u]));
		let env_y0 = i32(atomicLoad(&occ_meta[3u]));
		let env_y1 = i32(atomicLoad(&occ_meta[4u]));
		let max_limit = bitcast<f32>(atomicLoad(&occ_meta[5u]));
		let left = i32(floor(low_x)) - 1;
		let right = i32(ceil(high_x)) + 1;
		let top = i32(floor(low_y)) - 1;
		let bottom = i32(ceil(high_y)) + 1;
		let eye_max = max(max(abs(eye.x), abs(eye.y)), abs(eye.z));
		let box_abs = max(abs(bmin), abs(bmax));
		let box_max = max(max(box_abs.x, box_abs.y), box_abs.z);
		let slack = 1e-5 * (eye_max + box_max) + 1e-3;
		let floor_d = nearest_occ * (1.0 - 1e-4) - slack;
		if (left > env_x1 || right < env_x0 || top > env_y1 || bottom < env_y0 || (max_limit > 0.0 && floor_d >= max_limit)) {
			return;
		}
		let pw = max(min(high_x, w) - max(low_x, 0.0), 0.0);
		let ph = max(min(high_y, h) - max(low_y, 0.0), 0.0);
		pixels = pw * ph;
		side = max(high_x - low_x, high_y - low_y);
	}
	if (side < OCCLUDER_MIN_PIXELS) {
		return;
	}
	let positions = occ.mesh_pos.w;
	if (positions > 0u && f32(positions) > OCCLUDER_POSITIONS_PER_PIXEL * pixels) {
		return;
	}
	let slot = atomicAdd(&dispatch_args.wg_x, 1u);
	visible_occs[slot] = idx;
}

fn load_vertex_pos(base_vertex: i32, index: u32) -> vec3<f32> {
	let v_idx = u32(base_vertex + i32(index));
	let off = v_idx * VERTEX_STRIDE_FLOATS;
	return vec3<f32>(mega_vb[off], mega_vb[off + 1u], mega_vb[off + 2u]);
}

fn emit_fill(
	a: vec3<f32>,
	b: vec3<f32>,
	c: vec3<f32>,
	w_f: f32,
	h_f: f32,
	wu: u32,
	env_x0: i32,
	env_x1: i32,
	env_y0: i32,
	env_y1: i32,
	max_limit: f32,
) {
	let area = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
	if (abs(area) < 1e-9) {
		return;
	}
	let min_x = i32(clamp(floor(min(min(a.x, b.x), c.x)), 0.0, w_f));
	let max_x = i32(clamp(ceil(max(max(a.x, b.x), c.x)), -1.0, w_f - 1.0));
	let min_y = i32(clamp(floor(min(min(a.y, b.y), c.y)), 0.0, h_f));
	let max_y = i32(clamp(ceil(max(max(a.y, b.y), c.y)), -1.0, h_f - 1.0));
	if (min_x > max_x || min_y > max_y) {
		return;
	}
	let rx0 = max(min_x, env_x0);
	let rx1 = min(max_x, env_x1);
	let ry0 = max(min_y, env_y0);
	let ry1 = min(max_y, env_y1);
	if (rx0 > rx1 || ry0 > ry1) {
		return;
	}
	let tri_min_z = min(min(a.z, b.z), c.z);
	if (max_limit > 0.0 && tri_min_z * (1.0 - 1e-4) - 1e-3 >= max_limit) {
		return;
	}
	let inv0 = 1.0 / max(a.z, 1e-6);
	let inv1 = 1.0 / max(b.z, 1e-6);
	let inv2 = 1.0 / max(c.z, 1e-6);

	// Small triangles (95%+ of mesh geometry): rasterize inline via atomicMin on positive float bits,
	// avoiding fills[] write/read traffic completely.
	let area_px = (rx1 - rx0 + 1) * (ry1 - ry0 + 1);
	if (area_px <= INLINE_RASTER_MAX_PIXELS) {
		for (var y = ry0; y <= ry1; y++) {
			let py = f32(y) + 0.5;
			let row = u32(y) * wu;
			for (var x = rx0; x <= rx1; x++) {
				let pix = row + u32(x);
				if ((atomicLoad(&occ_meta[META_HEADER_WORDS + (pix >> 5u)]) & (1u << (pix & 31u))) == 0u) {
					continue;
				}
				let px = f32(x) + 0.5;
				let w0 = ((b.x - px) * (c.y - py) - (b.y - py) * (c.x - px)) / area;
				let w1 = ((c.x - px) * (a.y - py) - (c.y - py) * (a.x - px)) / area;
				let w2 = 1.0 - w0 - w1;
				if (w0 < -EDGE || w1 < -EDGE || w2 < -EDGE) {
					continue;
				}
				let depth = 1.0 / (w0 * inv0 + w1 * inv1 + w2 * inv2);
				let d_bits = select(0u, bitcast<u32>(depth), depth > 0.0);
				atomicMin(&depth_buf[pix], d_bits);
			}
		}
		return;
	}

	let slot = atomicAdd(&occ_meta[0u], 1u);
	if (slot < MAX_FILLS) {
		fills[slot] = GpuFill(
			vec4<f32>(a.x, a.y, b.x, b.y),
			vec4<f32>(c.x, c.y, area, inv0),
			vec4<f32>(inv1, inv2, 0.0, 0.0),
			vec4<i32>(rx0, rx1, ry0, ry1),
		);
	}
}

@compute @workgroup_size(64)
fn cs_build_fills(@builtin(workgroup_id) wg_id: vec3<u32>, @builtin(local_invocation_id) local_id: vec3<u32>) {
	let occ = occluders[visible_occs[wg_id.x]];
	let tri_count = occ.mesh_pos.x / 3u;
	let first_index = occ.mesh_pos.y;
	let base_vertex = bitcast<i32>(occ.mesh_pos.z);
	let near = -u_occ.eye_near.w;
	let wu = u_occ.dims_counts.x;
	let w_f = f32(wu);
	let h_f = f32(u_occ.dims_counts.y);
	let env_x0 = i32(atomicLoad(&occ_meta[1u]));
	let env_x1 = i32(atomicLoad(&occ_meta[2u]));
	let env_y0 = i32(atomicLoad(&occ_meta[3u]));
	let env_y1 = i32(atomicLoad(&occ_meta[4u]));
	let max_limit = bitcast<f32>(atomicLoad(&occ_meta[5u]));

	for (var t = local_id.x; t < tri_count; t += 64u) {
		let i0 = mega_ib[first_index + t * 3u + 0u];
		let i1 = mega_ib[first_index + t * 3u + 1u];
		let i2 = mega_ib[first_index + t * 3u + 2u];
		let wp0 = (occ.model * vec4<f32>(load_vertex_pos(base_vertex, i0), 1.0)).xyz;
		let wp1 = (occ.model * vec4<f32>(load_vertex_pos(base_vertex, i1), 1.0)).xyz;
		let wp2 = (occ.model * vec4<f32>(load_vertex_pos(base_vertex, i2), 1.0)).xyz;
		let p0 = view_transform(wp0);
		let p1 = view_transform(wp1);
		let p2 = view_transform(wp2);
		// Exact cost::cull::Culler::screen backface cull.
		if (dot(cross(p1 - p0, p2 - p0), p0) >= 0.0) {
			continue;
		}
		var pts = array<vec3<f32>, 3>(p0, p1, p2);
		var poly: array<vec3<f32>, 4>;
		var corners = 0u;
		for (var k = 0u; k < 3u; k++) {
			let a = pts[k];
			let b = pts[(k + 1u) % 3u];
			let a_in = a.z <= near;
			let b_in = b.z <= near;
			if (a_in) {
				poly[corners] = a;
				corners += 1u;
			}
			if (a_in != b_in) {
				let frac = (near - a.z) / (b.z - a.z);
				poly[corners] = a + (b - a) * frac;
				corners += 1u;
			}
		}
		if (corners < 3u) {
			continue;
		}
		var proj: array<vec3<f32>, 4>;
		for (var k = 0u; k < corners; k++) {
			proj[k] = project_cull(poly[k]);
		}
		for (var k = 1u; k + 1u < corners; k++) {
			emit_fill(proj[0], proj[k], proj[k + 1u], w_f, h_f, wu, env_x0, env_x1, env_y0, env_y1, max_limit);
		}
	}
}

var<workgroup> s_tile_fills: array<u32, 256>;
var<workgroup> s_tile_count: atomic<u32>;
var<workgroup> s_tile_needed: atomic<u32>;

@compute @workgroup_size(16, 16)
fn cs_raster_tiles(
	@builtin(workgroup_id) wg_id: vec3<u32>,
	@builtin(local_invocation_id) local_id: vec3<u32>,
	@builtin(local_invocation_index) tid: u32,
) {
	let total_fills = min(atomicLoad(&occ_meta[0u]), MAX_FILLS);
	if (total_fills == 0u) {
		return;
	}
	let wu = u_occ.dims_counts.x;
	let wi = i32(wu);
	let hi = i32(u_occ.dims_counts.y);
	let tx0 = i32(wg_id.x * 16u);
	let ty0 = i32(wg_id.y * 16u);
	let tx1 = min(tx0 + 15, wi - 1);
	let ty1 = min(ty0 + 15, hi - 1);
	let px_i = tx0 + i32(local_id.x);
	let py_i = ty0 + i32(local_id.y);
	let in_bounds = px_i < wi && py_i < hi;
	let pix = select(0u, u32(py_i) * wu + u32(px_i), in_bounds);
	let need_px = in_bounds && ((atomicLoad(&occ_meta[META_HEADER_WORDS + (pix >> 5u)]) & (1u << (pix & 31u))) != 0u);

	if (tid == 0u) {
		atomicStore(&s_tile_needed, 0u);
	}
	workgroupBarrier();
	if (need_px) {
		atomicStore(&s_tile_needed, 1u);
	}
	workgroupBarrier();
	if (atomicLoad(&s_tile_needed) == 0u) {
		return;
	}

	let px = f32(px_i) + 0.5;
	let py = f32(py_i) + 0.5;
	var best_depth = INF_DEPTH;

	// Scan only large (> 32 px) fills in batches of 256.
	var base = 0u;
	while (base < total_fills) {
		if (tid == 0u) {
			atomicStore(&s_tile_count, 0u);
		}
		workgroupBarrier();

		let f_idx = base + tid;
		if (f_idx < total_fills) {
			let r = fills[f_idx].rect;
			if (r.y >= tx0 && r.x <= tx1 && r.w >= ty0 && r.z <= ty1) {
				let slot = atomicAdd(&s_tile_count, 1u);
				s_tile_fills[slot] = f_idx;
			}
		}
		workgroupBarrier();

		let n = atomicLoad(&s_tile_count);
		if (need_px) {
			for (var i = 0u; i < n; i++) {
				let f = fills[s_tile_fills[i]];
				if (px_i < f.rect.x || px_i > f.rect.y || py_i < f.rect.z || py_i > f.rect.w) {
					continue;
				}
				let ax = f.ab.x;
				let ay = f.ab.y;
				let bx = f.ab.z;
				let by = f.ab.w;
				let cx = f.c_area_inv0.x;
				let cy = f.c_area_inv0.y;
				let area = f.c_area_inv0.z;
				let w0 = ((bx - px) * (cy - py) - (by - py) * (cx - px)) / area;
				let w1 = ((cx - px) * (ay - py) - (cy - py) * (ax - px)) / area;
				let w2 = 1.0 - w0 - w1;
				if (w0 < -EDGE || w1 < -EDGE || w2 < -EDGE) {
					continue;
				}
				let depth = 1.0 / (w0 * f.c_area_inv0.w + w1 * f.inv12_pad.x + w2 * f.inv12_pad.y);
				if (depth < best_depth) {
					best_depth = depth;
				}
			}
		}
		workgroupBarrier();
		base += 256u;
	}

	if (need_px && best_depth < INF_DEPTH) {
		let d_bits = select(0u, bitcast<u32>(best_depth), best_depth > 0.0);
		atomicMin(&depth_buf[pix], d_bits);
	}
}

@compute @workgroup_size(64)
fn cs_test_effects(@builtin(global_invocation_id) gid: vec3<u32>) {
	let idx = gid.x;
	if (idx >= u_occ.dims_counts.w) {
		return;
	}
	let eb = effect_boxes[idx];
	let bmin = eb.box_min.xyz;
	let bmax = eb.box_max.xyz;
	let near = u_occ.eye_near.w;
	let wi = i32(u_occ.dims_counts.x);
	let hi = i32(u_occ.dims_counts.y);

	var nearest = 1e30;
	var low_x = 1e30;
	var low_y = 1e30;
	var high_x = -1e30;
	var high_y = -1e30;
	for (var c = 0u; c < 8u; c++) {
		let pt = vec3<f32>(
			select(bmax.x, bmin.x, (c & 1u) == 0u),
			select(bmax.y, bmin.y, (c & 2u) == 0u),
			select(bmax.z, bmin.z, (c & 4u) == 0u),
		);
		let vp = view_transform(pt);
		if (-vp.z <= near) {
			effect_visible[idx] = 1u;
			return;
		}
		let proj = project_cull(vp);
		nearest = min(nearest, proj.z);
		low_x = min(low_x, proj.x);
		low_y = min(low_y, proj.y);
		high_x = max(high_x, proj.x);
		high_y = max(high_y, proj.y);
	}

	let x0 = i32(clamp(floor(low_x), 0.0, f32(wi - 1)));
	let x1 = max(i32(clamp(ceil(high_x) - 1.0, 0.0, f32(wi - 1))), x0);
	let y0 = i32(clamp(floor(low_y), 0.0, f32(hi - 1)));
	let y1 = max(i32(clamp(ceil(high_y) - 1.0, 0.0, f32(hi - 1))), y0);

	// Matches cost::cull::hiding_limit(nearest) = nearest * (1.0 - 1e-4) - 1e-3
	let limit = nearest * (1.0 - 1e-4) - 1e-3;
	var shown = 0u;
	let stride = u_occ.dims_counts.x;
	for (var y = y0; y <= y1; y++) {
		let row = u32(y) * stride;
		for (var x = x0; x <= x1; x++) {
			let d = bitcast<f32>(atomicLoad(&depth_buf[row + u32(x)]));
			if (d >= limit) {
				shown = 1u;
				break;
			}
		}
		if (shown != 0u) {
			break;
		}
	}
	effect_visible[idx] = shown;
}

@compute @workgroup_size(64)
fn cs_gate_effects(@builtin(global_invocation_id) gid: vec3<u32>) {
	let idx = gid.x;
	if (idx >= u_occ.extra_counts.x) {
		return;
	}
	let g = gate_in[idx];
	let occ_slot = g.occ_slot_flags & 0x7FFFFFFFu;
	let indexed = (g.occ_slot_flags & 0x80000000u) != 0u;
	let vis = select(0u, 1u, occ_slot == 0x7FFFFFFFu || gate_visible[occ_slot] != 0u);
	if (indexed) {
		draw_indirect_out[idx] = GateDrawOut(vis * g.count, 1u, 0u, g.first_or_base, 0u);
	} else {
		draw_indirect_out[idx] = GateDrawOut(vis * g.count, 1u, g.first_or_base, 0u, 0u);
	}
	if (g.cap_slot != 0xFFFFFFFFu) {
		cap_indirect_out[g.cap_slot] = DrawIndirectArgs(vis * 6u, 1u, g.cap_slot * 6u, 0u);
	}
}
