// Hardware-rasterized 256xH effect occlusion pipeline (0.00 ms CPU, ~0.02 ms GPU):
// 1. cs_init_occlude: resets draw_count (0) and effect envelope metadata.
// 2. cs_mark_effects: projects z_offset > 0 effect AABBs into the screen envelope + max_limit.
// 3. cs_cull_occluders: filters scene occluders matching cost::ranked_occluders + may_hide_bounded
//    and writes DrawIndexedIndirectArgs directly for hardware multi_draw_indexed_indirect_count.
// 4. vs_occlude_depth (hardware 256xH Depth32Float reversed-Z render pass, Greater compare,
//    CullMode::Back, FrontFace::Ccw): rasterizes surviving occluders from GeometryMegabuffer
//    with exact linear 1/(-view_z) depth (z_ndc = near / (-view_z) in [0, 1]).
// 5. cs_test_effects + cs_gate_effects: reads occ_depth_tex via textureLoad, tests effect AABBs
//    against hiding_limit, and writes DrawIndirect / DrawIndexedIndirect + target_cap args
//    directly with zero CPU readback.

const OCCLUDER_MIN_PIXELS: f32 = 2.0;
const OCCLUDER_POSITIONS_PER_PIXEL: f32 = 0.67;

// Layout of occ_meta (8 u32s):
//   [0] = reserved
//   [1] = env_min_x
//   [2] = env_max_x
//   [3] = env_min_y
//   [4] = env_max_y
//   [5] = env_max_limit_bits (positive IEEE-754 f32 bits)
//   [6] = reserved
//   [7] = env_has_tests (0 or 1)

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

struct DrawIndexedIndirectArgs {
	index_count: u32,
	instance_count: u32,
	first_index: u32,
	base_vertex: i32,
	first_instance: u32,
}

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

// Group 0 (shared by compute passes and vs_occlude_depth render pass).
@group(0) @binding(0) var<uniform> u_occ: OccludeUniforms;
@group(0) @binding(1) var<storage, read> occluders: array<GpuOccluder>;
@group(0) @binding(2) var<storage, read> effect_boxes: array<EffectBox>;

// Group 1 for cs_init_occlude / cs_mark_effects / cs_cull_occluders.
@group(1) @binding(0) var<storage, read_write> draw_count: array<atomic<u32>>;
@group(1) @binding(1) var<storage, read_write> draw_indirect: array<DrawIndexedIndirectArgs>;
@group(1) @binding(2) var<storage, read_write> occ_meta: array<atomic<u32>>;

// Group 1 for cs_test_effects (reads hardware 256xH Depth32Float texture).
@group(1) @binding(3) var occ_depth_tex: texture_depth_2d;
@group(1) @binding(4) var<storage, read_write> effect_visible: array<u32>;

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

@compute @workgroup_size(1)
fn cs_init_occlude() {
	atomicStore(&draw_count[0u], 0u);
	atomicStore(&occ_meta[0u], 0u);
	atomicStore(&occ_meta[1u], 0x7FFFFFFFu);
	atomicStore(&occ_meta[2u], 0u);
	atomicStore(&occ_meta[3u], 0x7FFFFFFFu);
	atomicStore(&occ_meta[4u], 0u);
	atomicStore(&occ_meta[5u], 0u);
	atomicStore(&occ_meta[6u], 0u);
	atomicStore(&occ_meta[7u], 0u);
}

var<workgroup> wg_mark_min_x: atomic<u32>;
var<workgroup> wg_mark_max_x: atomic<u32>;
var<workgroup> wg_mark_min_y: atomic<u32>;
var<workgroup> wg_mark_max_y: atomic<u32>;
var<workgroup> wg_mark_max_limit: atomic<u32>;
var<workgroup> wg_mark_has_tests: atomic<u32>;

@compute @workgroup_size(64)
fn cs_mark_effects(
	@builtin(global_invocation_id) gid: vec3<u32>,
	@builtin(local_invocation_index) lid: u32,
) {
	if (lid == 0u) {
		atomicStore(&wg_mark_min_x, 0x7FFFFFFFu);
		atomicStore(&wg_mark_max_x, 0u);
		atomicStore(&wg_mark_min_y, 0x7FFFFFFFu);
		atomicStore(&wg_mark_max_y, 0u);
		atomicStore(&wg_mark_max_limit, 0u);
		atomicStore(&wg_mark_has_tests, 0u);
	}
	workgroupBarrier();

	let idx = gid.x;
	if (idx < u_occ.dims_counts.w) {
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
		var clipped = false;
		for (var c = 0u; c < 8u; c++) {
			let pt = vec3<f32>(
				select(bmax.x, bmin.x, (c & 1u) == 0u),
				select(bmax.y, bmin.y, (c & 2u) == 0u),
				select(bmax.z, bmin.z, (c & 4u) == 0u),
			);
			let vp = view_transform(pt);
			if (-vp.z <= near) {
				clipped = true;
				break;
			}
			let proj = project_cull(vp);
			nearest = min(nearest, proj.z);
			low_x = min(low_x, proj.x);
			low_y = min(low_y, proj.y);
			high_x = max(high_x, proj.x);
			high_y = max(high_y, proj.y);
		}
		if (!clipped) {
			let x0 = i32(clamp(floor(low_x), 0.0, f32(wi - 1)));
			let x1 = max(i32(clamp(ceil(high_x) - 1.0, 0.0, f32(wi - 1))), x0);
			let y0 = i32(clamp(floor(low_y), 0.0, f32(hi - 1)));
			let y1 = max(i32(clamp(ceil(high_y) - 1.0, 0.0, f32(hi - 1))), y0);
			let limit = nearest * (1.0 - 1e-4) - 1e-3;

			atomicMin(&wg_mark_min_x, u32(x0));
			atomicMax(&wg_mark_max_x, u32(x1));
			atomicMin(&wg_mark_min_y, u32(y0));
			atomicMax(&wg_mark_max_y, u32(y1));
			if (limit > 0.0) {
				atomicMax(&wg_mark_max_limit, bitcast<u32>(limit));
			}
			atomicStore(&wg_mark_has_tests, 1u);
		}
	}

	workgroupBarrier();
	if (lid == 0u && atomicLoad(&wg_mark_has_tests) != 0u) {
		atomicMin(&occ_meta[1u], atomicLoad(&wg_mark_min_x));
		atomicMax(&occ_meta[2u], atomicLoad(&wg_mark_max_x));
		atomicMin(&occ_meta[3u], atomicLoad(&wg_mark_min_y));
		atomicMax(&occ_meta[4u], atomicLoad(&wg_mark_max_y));
		let lim = atomicLoad(&wg_mark_max_limit);
		if (lim != 0u) {
			atomicMax(&occ_meta[5u], lim);
		}
		atomicStore(&occ_meta[7u], 1u);
	}
}

var<workgroup> wg_cull_env_x0: i32;
var<workgroup> wg_cull_env_x1: i32;
var<workgroup> wg_cull_env_y0: i32;
var<workgroup> wg_cull_env_y1: i32;
var<workgroup> wg_cull_max_limit: f32;
var<workgroup> wg_cull_has_tests: u32;

@compute @workgroup_size(64)
fn cs_cull_occluders(
	@builtin(global_invocation_id) gid: vec3<u32>,
	@builtin(local_invocation_index) lid: u32,
) {
	if (lid == 0u) {
		let has = atomicLoad(&occ_meta[7u]);
		wg_cull_has_tests = has;
		if (has != 0u) {
			wg_cull_env_x0 = i32(atomicLoad(&occ_meta[1u]));
			wg_cull_env_x1 = i32(atomicLoad(&occ_meta[2u]));
			wg_cull_env_y0 = i32(atomicLoad(&occ_meta[3u]));
			wg_cull_env_y1 = i32(atomicLoad(&occ_meta[4u]));
			wg_cull_max_limit = bitcast<f32>(atomicLoad(&occ_meta[5u]));
		}
	}
	workgroupBarrier();
	if (wg_cull_has_tests == 0u) {
		return;
	}
	let idx = gid.x;
	if (idx >= u_occ.dims_counts.z) {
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
		let env_x0 = wg_cull_env_x0;
		let env_x1 = wg_cull_env_x1;
		let env_y0 = wg_cull_env_y0;
		let env_y1 = wg_cull_env_y1;
		let max_limit = wg_cull_max_limit;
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
	let slot = atomicAdd(&draw_count[0u], 1u);
	draw_indirect[slot] = DrawIndexedIndirectArgs(
		occ.mesh_pos.x,
		1u,
		occ.mesh_pos.y,
		bitcast<i32>(occ.mesh_pos.z),
		idx,
	);
}

@vertex
fn vs_occlude_depth(
	@location(0) pos: vec3<f32>,
	@builtin(instance_index) occ_idx: u32,
) -> @builtin(position) vec4<f32> {
	let occ = occluders[occ_idx];
	let wp = (occ.model * vec4<f32>(pos, 1.0)).xyz;
	let vp = view_transform(wp);
	let clip = u_occ.cull_proj * vec4<f32>(vp, 1.0);
	// Reversed-Z exact linear 1/(-vp.z): clip.w == -vp.z, so z_ndc = near / (-vp.z) in [0, 1]
	// for all -vp.z >= near. Hardware depth interpolation linearly interpolates 1/(-vp.z) across
	// triangles, matching cost::cull::Fill perspective-correct depth to full f32 precision.
	return vec4<f32>(clip.x, clip.y, u_occ.eye_near.w, clip.w);
}

var<workgroup> wg_test_shown: atomic<u32>;
var<workgroup> wg_test_x0: i32;
var<workgroup> wg_test_x1: i32;
var<workgroup> wg_test_y0: i32;
var<workgroup> wg_test_y1: i32;
var<workgroup> wg_test_limit: f32;
var<workgroup> wg_test_scan: u32;

@compute @workgroup_size(16, 8, 1)
fn cs_test_effects(
	@builtin(workgroup_id) wid: vec3<u32>,
	@builtin(local_invocation_id) lid: vec3<u32>,
) {
	let idx = wid.y * 65535u + wid.x;
	if (idx >= u_occ.dims_counts.w) {
		return;
	}
	if (lid.x == 0u && lid.y == 0u) {
		atomicStore(&wg_test_shown, 0u);
		wg_test_scan = 0u;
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
		var clipped = false;
		for (var c = 0u; c < 8u; c++) {
			let pt = vec3<f32>(
				select(bmax.x, bmin.x, (c & 1u) == 0u),
				select(bmax.y, bmin.y, (c & 2u) == 0u),
				select(bmax.z, bmin.z, (c & 4u) == 0u),
			);
			let vp = view_transform(pt);
			if (-vp.z <= near) {
				clipped = true;
				break;
			}
			let proj = project_cull(vp);
			nearest = min(nearest, proj.z);
			low_x = min(low_x, proj.x);
			low_y = min(low_y, proj.y);
			high_x = max(high_x, proj.x);
			high_y = max(high_y, proj.y);
		}
		if (clipped) {
			atomicStore(&wg_test_shown, 1u);
		} else {
			// Matches cost::cull::hiding_limit(nearest) = nearest * (1.0 - 1e-4) - 1e-3.
			// With reversed-Z z_ndc = near / depth, depth >= limit <=> z_ndc <= 0.0 || near >= limit * z_ndc.
			let limit = nearest * (1.0 - 1e-4) - 1e-3;
			if (limit <= 0.0) {
				atomicStore(&wg_test_shown, 1u);
			} else {
				let x0 = i32(clamp(floor(low_x), 0.0, f32(wi - 1)));
				let x1 = max(i32(clamp(ceil(high_x) - 1.0, 0.0, f32(wi - 1))), x0);
				let y0 = i32(clamp(floor(low_y), 0.0, f32(hi - 1)));
				let y1 = max(i32(clamp(ceil(high_y) - 1.0, 0.0, f32(hi - 1))), y0);
				wg_test_x0 = x0;
				wg_test_x1 = x1;
				wg_test_y0 = y0;
				wg_test_y1 = y1;
				wg_test_limit = limit;
				wg_test_scan = 1u;
			}
		}
	}
	workgroupBarrier();
	if (wg_test_scan != 0u) {
		let x0 = wg_test_x0;
		let x1 = wg_test_x1;
		let y0 = wg_test_y0;
		let y1 = wg_test_y1;
		let limit = wg_test_limit;
		let near = u_occ.eye_near.w;
		var hit = false;
		for (var y = y0 + i32(lid.y); y <= y1; y += 8) {
			if (hit || atomicLoad(&wg_test_shown) != 0u) {
				break;
			}
			for (var x = x0 + i32(lid.x); x <= x1; x += 16) {
				let z_ndc = textureLoad(occ_depth_tex, vec2<i32>(x, y), 0);
				if (z_ndc <= 0.0 || near >= limit * z_ndc) {
					atomicStore(&wg_test_shown, 1u);
					hit = true;
					break;
				}
			}
		}
	}
	workgroupBarrier();
	if (lid.x == 0u && lid.y == 0u) {
		effect_visible[idx] = atomicLoad(&wg_test_shown);
	}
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
