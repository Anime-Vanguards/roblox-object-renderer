// The local lights' voxels baked for a view (render::voxel_field, notes/render.md "Local lights"):
// each voxel of the field holds Σ over the lights of voxel_color · its 27 neighbours' fade / 27, the
// blurred voxel `voxel_light` reads four of along each axis. Read trilinearly between two of them
// (voxel_read.wgsl) it gives what `voxel_light`'s 64 voxels give, in one filtered sample a pixel
// whatever the lights. Under LightingStyle Soft a SurfaceLight's voxels behind its face's plane hold
// none of it, and a shadowed light's neighbours each keep their share of it past the parts round it
// (render::voxel_field::visibility) before the blur.

struct FieldInfo {
	// the first voxel's index (voxel i's centre at 4i + 2 studs), w bit 1 with the lights' visibility, bit 2
	// LightingStyle Soft (a SurfaceLight's voxels end at its face)
	origin: vec4<i32>,
	// voxels along x, y and z, w the lights
	size: vec4<u32>,
}

// a light's visibility: its box's first voxel, w its first byte in `visibility` (-1: it keeps all of it); its
// voxels along x, y and z
struct Seen {
	origin: vec4<i32>,
	size: vec4<i32>,
}

@group(0) @binding(0) var<uniform> info: FieldInfo;
@group(0) @binding(1) var<storage, read> lights: array<Light>;
@group(0) @binding(2) var field: texture_storage_3d<rgba16float, write>;
@group(0) @binding(3) var<storage, read> seen: array<Seen>;
@group(0) @binding(4) var<storage, read> visibility: array<u32>;

// what of its light the voxel `voxel` keeps (its box `box`)
fn kept(box: Seen, voxel: vec3<i32>) -> f32 {
	let at = voxel - box.origin.xyz;
	if (any(at < vec3<i32>(0)) || any(at >= box.size.xyz)) {
		return 1.0;
	}
	let byte = u32(box.origin.w + at.x + box.size.x * (at.z + box.size.z * at.y));
	return f32((visibility[byte / 4u] >> ((byte % 4u) * 8u)) & 255u) / 255.0;
}

@compute @workgroup_size(64)
fn bake(@builtin(global_invocation_id) id: vec3<u32>) {
	let index = id.x;
	let size = info.size.xyz;
	if (index >= size.x * size.y * size.z) {
		return;
	}
	let voxel = info.origin.xyz + vec3<i32>(vec3<u32>(index % size.x, (index / size.x) % size.y, index / (size.x * size.y)));
	let centre = vec3<f32>(voxel) * 4.0 + 2.0;
	var light_sum = vec3<f32>(0.0);
	for (var l = 0u; l < info.size.w; l++) {
		let light = lights[l];
		let kind = u32(light.position.w);
		var nearest = light.position.xyz;
		if (kind == 2u) {
			let offset = centre - light.position.xyz;
			// under Soft behind the face's plane none, though the voxels in front of it hold some
			// (fixtures/lighting-style.luau "faces": faces of Angle 30 to 180 on a voxel's boundary leave the
			// voxels behind them dark in a Roblox client, a face through voxels' centres the voxels it passes
			// through lit; Studio's Realistic particles behind a face, light-particle-cones, take the blur)
			if ((info.origin.w & 2) != 0 && dot(offset, light.direction.xyz) < 0.0) {
				continue;
			}
			nearest += light.right.xyz * clamp(dot(offset, light.right.xyz), -light.right.w, light.right.w);
			nearest += light.up.xyz * clamp(dot(offset, light.up.xyz), -light.up.w, light.up.w);
		}
		// past its reach (1.007 R + 8√3) every neighbour's centre is past 1.007 R: none holds any
		if (distance(centre, nearest) >= light.voxel_color.w) {
			continue;
		}
		var box = Seen(vec4<i32>(0, 0, 0, -1), vec4<i32>(0));
		if ((info.origin.w & 1) != 0) {
			box = seen[l];
		}
		var sum = 0.0;
		for (var k = -1; k <= 1; k++) {
			for (var j = -1; j <= 1; j++) {
				for (var i = -1; i <= 1; i++) {
					let value = voxel_inject(light, kind, centre + vec3<f32>(f32(i), f32(j), f32(k)) * 4.0);
					if (box.origin.w >= 0 && value > 0.0) {
						sum += value * kept(box, voxel + vec3<i32>(i, j, k));
					} else {
						sum += value;
					}
				}
			}
		}
		light_sum += light.voxel_color.rgb * (sum / 27.0);
	}
	textureStore(field, voxel - info.origin.xyz, vec4<f32>(light_sum, 0.0));
}
