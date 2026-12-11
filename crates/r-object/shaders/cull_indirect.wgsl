// GPU frustum culling and deterministic-order indirect command compaction.
// Preserves exact scene draw order across all buckets so coplanar depth ties match CPU draws bit-for-bit.

const WG_SIZE: u32 = 256u;
const NUM_BUCKETS: u32 = 24u;
const SQRT_2: f32 = 1.4142135623730951;

// Bucket layout:
//  0..2:  opaque (single, double)
//  2..4:  ao_opaque (single, double)
//  4..6:  coverage (single, double)
//  6..8:  depth_cutout (single, double)
//  8..16: sun_depth[cascade 0..4][single, double]
// 16..24: sun_cutout[cascade 0..4][single, double]

struct CullUniforms {
	view_planes: array<vec4<f32>, 6>,
	sun_planes: array<vec4<f32>, 24>,
	sun_spheres: array<vec4<f32>, 4>,
	// xyz = sun direction, w = bitcast<f32>(active_cascade_mask)
	sun_dir_mask: vec4<f32>,
	// x = draw_count, y = num_wgs, z = bucket_stride, w = active_cascade_mask
	counts: vec4<u32>,
}

struct GpuDrawMeta {
	// xyz = drawn_bounds.center, w = bound_sphere_radius
	drawn_center_bound_r: vec4<f32>,
	// xyz = drawn_bounds.extent, w = unused
	drawn_extent_pad: vec4<f32>,
	// xyz = bound_sphere_center, w = unused
	bound_center_pad: vec4<f32>,
	// View draw args: x = index_count, y = first_index, z = bitcast<u32>(base_vertex), w = instance_index
	mesh_args: vec4<u32>,
	// Sun-shadow caster draw args (full detail LOD0): x = index_count, y = first_index, z = bitcast<u32>(base_vertex), w = instance_index
	caster_args: vec4<u32>,
	// x = view_bucket_mask (bits 0..8), y = cull_flags (bit0=bounded, bit1=casts_shadow, bit2=shadow_cutout, bit3=double_sided), z = material_id, w = unused
	flags_buckets: vec4<u32>,
}

struct DrawIndexedIndirectArgs {
	index_count: u32,
	instance_count: u32,
	first_index: u32,
	base_vertex: i32,
	first_instance: u32,
}

@group(0) @binding(0) var<uniform> uniforms: CullUniforms;
@group(0) @binding(1) var<storage, read> draws: array<GpuDrawMeta>;
@group(0) @binding(2) var<storage, read_write> vis_masks: array<u32>;
@group(0) @binding(3) var<storage, read_write> wg_counts: array<u32>;
@group(0) @binding(4) var<storage, read_write> wg_offsets: array<u32>;
@group(0) @binding(5) var<storage, read_write> draw_counts: array<u32>;
@group(0) @binding(6) var<storage, read_write> indirect_args: array<DrawIndexedIndirectArgs>;

var<workgroup> s_bucket_counts: array<atomic<u32>, 24>;
var<workgroup> s_scan: array<u32, 256>;
var<workgroup> s_scan_alt: array<u32, 256>;

fn intersects_view_frustum(center: vec3<f32>, extent: vec3<f32>) -> bool {
	for (var i = 0u; i < 6u; i++) {
		let p = uniforms.view_planes[i];
		if (dot(p.xyz, center) + p.w + dot(abs(p.xyz), extent) < 0.0) {
			return false;
		}
	}
	return true;
}

fn intersects_sun_frustum(cascade: u32, center: vec3<f32>, extent: vec3<f32>) -> bool {
	let base = cascade * 6u;
	for (var i = 0u; i < 6u; i++) {
		let p = uniforms.sun_planes[base + i];
		if (dot(p.xyz, center) + p.w + dot(abs(p.xyz), extent) < 0.0) {
			return false;
		}
	}
	return true;
}

fn sun_cascade_reaches(cascade: u32, bound_center: vec3<f32>, bound_radius: f32) -> bool {
	let sphere = uniforms.sun_spheres[cascade];
	let sun = uniforms.sun_dir_mask.xyz;
	let radius = bound_radius * 2.0;
	let offset = bound_center - sphere.xyz;
	let along = dot(offset, sun);
	return along >= -(sphere.w + radius) && length(offset - sun * along) <= sphere.w * SQRT_2 + radius;
}

@compute @workgroup_size(256)
fn cs_cull(@builtin(workgroup_id) wg_id: vec3<u32>, @builtin(local_invocation_id) local_id: vec3<u32>) {
	let tid = local_id.x;
	let gid = wg_id.x * WG_SIZE + tid;
	if (tid < NUM_BUCKETS) {
		atomicStore(&s_bucket_counts[tid], 0u);
	}
	workgroupBarrier();

	var mask = 0u;
	if (gid < uniforms.counts.x) {
		let draw_info = draws[gid];
		let view_indices = draw_info.mesh_args.x;
		let caster_indices = draw_info.caster_args.x;
		if (view_indices > 0u || caster_indices > 0u) {
			let center = draw_info.drawn_center_bound_r.xyz;
			let extent = draw_info.drawn_extent_pad.xyz;
			let flags = draw_info.flags_buckets.y;
			let bounded = (flags & 1u) != 0u;
			let view_buckets = draw_info.flags_buckets.x & 0xFFu;
			if (view_indices > 0u && view_buckets != 0u && (!bounded || intersects_view_frustum(center, extent))) {
				mask |= view_buckets;
			}
			let cascade_mask = uniforms.counts.w;
			if (caster_indices > 0u && (flags & 2u) != 0u && cascade_mask != 0u) {
				let bound_center = draw_info.bound_center_pad.xyz;
				let bound_radius = draw_info.drawn_center_bound_r.w;
				let cutout = (flags >> 2u) & 1u;
				let ds = (flags >> 3u) & 1u;
				let base_bucket = select(8u, 16u, cutout != 0u) + ds;
				for (var c = 0u; c < 4u; c++) {
					if ((cascade_mask & (1u << c)) != 0u) {
						if (sun_cascade_reaches(c, bound_center, bound_radius) && (!bounded || intersects_sun_frustum(c, center, extent))) {
							mask |= (1u << (base_bucket + c * 2u));
						}
					}
				}
			}
		}
		vis_masks[gid] = mask;
	}

	var bits = mask;
	while (bits != 0u) {
		let b = countTrailingZeros(bits);
		bits = bits & (bits - 1u);
		atomicAdd(&s_bucket_counts[b], 1u);
	}
	workgroupBarrier();

	if (tid < NUM_BUCKETS) {
		wg_counts[tid * uniforms.counts.y + wg_id.x] = atomicLoad(&s_bucket_counts[tid]);
	}
}

@compute @workgroup_size(256)
fn cs_scan_wgs(@builtin(workgroup_id) wg_id: vec3<u32>, @builtin(local_invocation_id) local_id: vec3<u32>) {
	let bucket = wg_id.x;
	let tid = local_id.x;
	let num_wgs = uniforms.counts.y;
	let val = select(0u, wg_counts[bucket * num_wgs + tid], tid < num_wgs);
	s_scan[tid] = val;
	workgroupBarrier();

	// Inclusive Hillis-Steele prefix sum in shared memory (ping-pong buffers avoid write hazards).
	var use_alt = false;
	for (var step = 1u; step < WG_SIZE; step <<= 1u) {
		if (!use_alt) {
			let cur = s_scan[tid];
			let add = select(0u, s_scan[tid - step], tid >= step);
			s_scan_alt[tid] = cur + add;
		} else {
			let cur = s_scan_alt[tid];
			let add = select(0u, s_scan_alt[tid - step], tid >= step);
			s_scan[tid] = cur + add;
		}
		use_alt = !use_alt;
		workgroupBarrier();
	}
	// After 8 iterations (1,2,4,8,16,32,64,128 -> even count), result is back in s_scan.
	let inclusive = s_scan[tid];
	let exclusive = inclusive - val;
	if (tid < num_wgs) {
		wg_offsets[bucket * num_wgs + tid] = exclusive;
	}
	if (tid == WG_SIZE - 1u) {
		draw_counts[bucket] = inclusive;
	}
}

@compute @workgroup_size(256)
fn cs_scatter(@builtin(workgroup_id) wg_id: vec3<u32>, @builtin(local_invocation_id) local_id: vec3<u32>) {
	let tid = local_id.x;
	let gid = wg_id.x * WG_SIZE + tid;
	let draw_count = uniforms.counts.x;
	let num_wgs = uniforms.counts.y;
	let stride = uniforms.counts.z;
	let mask = select(0u, vis_masks[gid], gid < draw_count);
	var draw_info: GpuDrawMeta;
	if (mask != 0u) {
		draw_info = draws[gid];
	}

	let cascade_mask = uniforms.counts.w;
	for (var b = 0u; b < NUM_BUCKETS; b++) {
		// Skip inactive sun cascade buckets uniformly (uniforms.counts.w is uniform across workgroup).
		if (b >= 8u) {
			let c = ((b - 8u) % 8u) >> 1u;
			if ((cascade_mask & (1u << c)) == 0u) {
				continue;
			}
		}
		let bit = (mask >> b) & 1u;
		s_scan[tid] = bit;
		workgroupBarrier();

		var use_alt = false;
		for (var step = 1u; step < WG_SIZE; step <<= 1u) {
			if (!use_alt) {
				let cur = s_scan[tid];
				let add = select(0u, s_scan[tid - step], tid >= step);
				s_scan_alt[tid] = cur + add;
			} else {
				let cur = s_scan_alt[tid];
				let add = select(0u, s_scan_alt[tid - step], tid >= step);
				s_scan[tid] = cur + add;
			}
			use_alt = !use_alt;
			workgroupBarrier();
		}

		if (bit != 0u) {
			let local_excl = s_scan[tid] - 1u;
			let out_idx = b * stride + wg_offsets[b * num_wgs + wg_id.x] + local_excl;
			let args = select(draw_info.mesh_args, draw_info.caster_args, b >= 8u);
			indirect_args[out_idx] = DrawIndexedIndirectArgs(
				args.x,
				1u,
				args.y,
				bitcast<i32>(args.z),
				args.w,
			);
		}
		workgroupBarrier();
	}
}
