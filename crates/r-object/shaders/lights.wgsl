// Local lights per pixel, shared by the part and GUI passes (notes/render.md "Local lights"): how far a light
// reaches, its cone, its shadow and its grazing darkening, the view's light clusters, and what one light brings to a
// surface point before the surface's own shading (mesh.wgsl `direct_light`, gui.wgsl's Lambert). Needs the frame,
// `lights` and shadow.wgsl's `shadow_sampler` declared.

// local lights with Shadows: six depth faces each (+X, -X, +Y, -Y, +Z, -Z) and their view-projections
@group(0) @binding(13) var light_shadow_maps: texture_depth_2d_array;
@group(0) @binding(14) var<storage, read> light_shadow_matrices: array<mat4x4<f32>>;
// the view's lights by cluster (render::light_clusters): a bit per light, frame.light_clusters.w u32s a
// cluster
@group(0) @binding(20) var<storage, read> light_clusters: array<u32>;
// pre-filtered box moments (E[d - near], E[(d - near)^2], min(d), max(d)) for SurfaceLight shadow faces
@group(0) @binding(21) var light_shadow_moments: texture_2d_array<f32>;
// point and spot lights' warped moments (E[w], E[w²]) at half their faces' texels (point_light_shadow)
@group(0) @binding(22) var light_point_moments: texture_2d_array<f32>;

// Local lights (notes/render.md "Local lights"). No inverse square: full strength out to 0.71 ·
// Range, then (1 - smoothstep(0.71 R, R, d)) / (1 + ((d - 0.71 R) / 10.5)²), steeper the longer the
// Range (light-range: Range 4-120 within 0.005 of the plateau).
const LIGHT_FADE_START: f32 = 0.71;
const LIGHT_FADE_LENGTH: f32 = 10.5;

fn light_fade(distance: f32, range: f32) -> f32 {
	let start = LIGHT_FADE_START * range;
	let beyond = max(distance - start, 0.0) / LIGHT_FADE_LENGTH;
	return (1.0 - smoothstep(start, range, distance)) / (1.0 + beyond * beyond);
}

// SpotLight and SurfaceLight cones: t², t = (cos θ - cos(Angle / 2)) / (1 - cos(Angle / 2)) (light-spot:
// Angle 30-180)
fn light_cone(cos_angle: f32, cos_half: f32) -> f32 {
	if (cos_half >= 1.0) {
		return 0.0;
	}
	let t = saturate((cos_angle - cos_half) / (1.0 - cos_half));
	return t * t;
}

// The share of a shadowed light reaching `world_position`: its shadow face by the major axis from
// the light (a SurfaceLight's: from light.shadow.z behind its face, render::light_data). A point or spot
// light's shadow is a warped variance shadow map's (point_light_shadow). A SurfaceLight's is a variance
// shadow map's (surface_light_shadow), read at the position pushed off the surface by a texel and a half
// where it faces the light, not towards it (its variance keeps a grazed floor whole, and a push lifted the
// floor behind a board out of the board's shadow, lit where a Roblox client leaves it black); a surface
// turned away from it (its size term lights it) is not pushed either: what stands between it and the light
// shadows it by how thick it is (fixtures/local-lights.luau "backs": the far side of a board 1 or 2 studs
// thick before a SurfaceLight keeps none of the light in a Roblox client; one 0.2 thick keeps 0.58 at Angle
// 0, 0.26 at 30 and 0.10 at 90 and 180)
const LIGHT_SHADOW_TEXELS: f32 = 1024.0;

fn light_shadow(light: Light, world_position: vec3<f32>, geometric_normal: vec3<f32>) -> f32 {
	let from_light = world_position - (light.position.xyz - light.direction.xyz * light.shadow.z);
	let a = abs(from_light);
	var face = 4u + select(1u, 0u, from_light.z > 0.0);
	if (a.x >= a.y && a.x >= a.z) {
		face = select(1u, 0u, from_light.x > 0.0);
	} else if (a.y >= a.z) {
		face = 2u + select(1u, 0u, from_light.y > 0.0);
	}
	if (u32(light.position.w) != 2u) {
		return point_light_shadow(light, world_position, max(a.x, max(a.y, a.z)), face);
	}
	// a texel at this distance: 2 tan(50°) / size (the faces' 100° field of view), and one of 1024;
	// a narrow SurfaceLight's one face aimed down its normal, 2 tan(its half-angle) (render::light_data)
	var reach = max(a.x, max(a.y, a.z)) * 2.3835;
	if (light.extra.z > 0.0) {
		face = 0u;
		reach = max(dot(from_light, light.direction.xyz), 1e-3) * 2.0 * light.extra.z;
	}
	let texel = reach / light.shadow.w;
	let layer = u32(light.shadow.x) + face;
	let facing = dot(geometric_normal, -from_light / max(length(from_light), 1e-4));
	let lifted = world_position + geometric_normal * select(0.0, texel * 1.5, facing >= 0.0);
	let clip = light_shadow_matrices[layer] * vec4<f32>(lifted, 1.0);
	let ndc = clip.xyz / clip.w;
	let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
	return surface_light_shadow(light, uv, ndc.z, layer, face);
}

// A point or spot light's shadow (a Roblox client, 0.748, quality 21, fixtures/local-lights.luau "extent" and
// "parts", notes/render.md "Local lights"): a variance shadow map of the negatively warped depth, w = -e^(-c z),
// z the planar depth along the face's axis over the light's Range (the longest of the shadowed lights at its
// very position, render::shared_graze_ranges; what the map leaves empty reads 1), its moments averaged over a
// box 7 texels wide of a 90-degree face of 512 (shadow_blur.wgsl `fs_point_shadow_rows`), read bilinearly:
// whole where their mean lies at or past the point's own w, else Chebyshev's bound σ² / (σ² + (w - μ)²) less
// POINT_SHADOW_BLEED of light bleeding. That is what darkens a floor the light grazes: across the box the
// floor's warped depth curves below its mean, the more the more grazing and the shorter the Range, to 0.79 of
// the light at most, in squares round the light (by the face's planar depth, alike along the diagonals), and
// only where the floor goes on in the map: near where it ends (a floor 80 across under a Range 120 light, a
// strip 10 studs wide) or after a gap the box spans, it keeps its light, and what lies beyond adds nothing.
const POINT_SHADOW_WARP: f32 = 16.7;
const POINT_SHADOW_BLEED: f32 = 0.043;
// The variance's floor, as this share of the Range in depth: behind a board 0.02 studs thick the light is gone
const POINT_SHADOW_FLOOR: f32 = 0.0002;

fn point_light_shadow(light: Light, world_position: vec3<f32>, planar: f32, face: u32) -> f32 {
	let clip = light_shadow_matrices[u32(light.shadow.x) + face] * vec4<f32>(world_position, 1.0);
	let ndc = clip.xy / clip.w;
	let z = min(planar / max(light.extra.y, 1e-3), 1.0);
	let t = -exp(-POINT_SHADOW_WARP * z);
	let size = vec2<f32>(textureDimensions(light_point_moments).xy);
	let at = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5) * size - 0.5;
	let first = floor(at);
	let part = at - first;
	let last = size - 1.0;
	let layer = i32(light.extra.w) + i32(face);
	let m00 = textureLoad(light_point_moments, vec2<i32>(clamp(first, vec2<f32>(0.0), last)), layer, 0).xy;
	let m10 = textureLoad(light_point_moments, vec2<i32>(clamp(first + vec2<f32>(1.0, 0.0), vec2<f32>(0.0), last)), layer, 0).xy;
	let m01 = textureLoad(light_point_moments, vec2<i32>(clamp(first + vec2<f32>(0.0, 1.0), vec2<f32>(0.0), last)), layer, 0).xy;
	let m11 = textureLoad(light_point_moments, vec2<i32>(clamp(first + vec2<f32>(1.0, 1.0), vec2<f32>(0.0), last)), layer, 0).xy;
	let moments = mix(mix(m00, m10, part.x), mix(m01, m11, part.x), part.y);
	if (t <= moments.x) {
		return 1.0;
	}
	let floor_w = POINT_SHADOW_WARP * -t * POINT_SHADOW_FLOOR;
	let variance = max(moments.y - moments.x * moments.x, floor_w * floor_w);
	let p = variance / (variance + (t - moments.x) * (t - moments.x));
	return saturate((p - POINT_SHADOW_BLEED) / (1.0 - POINT_SHADOW_BLEED));
}

// A SurfaceLight's shadow is a variance shadow map's (a Roblox client, 0.748, quality 21): the mean μ
// and the variance σ² of the depth its map holds over a box of SURFACE_SHADOW_BOX texels each way of
// a face's 1024 (as wide in the light's view at 512 and 256), read bilinearly, against the point's
// depth d: whole where μ lies at or past it, else Chebyshev's bound σ² / (σ² + (d - μ)²), σ² no
// smaller than m² (surface_light_through_width), less 0.205 of light bleeding. Where the box holds only
// what is in front, the far side of a board Δ thick keeps (p - 0.205) / 0.795, p = m² / (m² + Δ²): a
// board a twentieth of a 214-stud face thick most of the light, a block of 20 studs none. Near what
// casts, the box mixes in what lies beyond it, and the variance lights the point: a board's sides lit
// whole and its far side lit along a rim 4 texels wide, sharp, a block's sides lit from the edge
// facing the light fading over 2-4 texels of the map, nothing drawn counting as SURFACE_SHADOW_BEYOND
// m past the point (a Roblox client, 0.748, quality 21: boards and blocks before faces of 8, 25
// and 100 studs at Angle 0, 90 and 180, seen from behind and from the side, and over floors).
const SURFACE_SHADOW_BOX: f32 = 4.0;
const SURFACE_SHADOW_BEYOND: f32 = 12.0;
const SURFACE_THROUGH_BLEED: f32 = 0.205;
const SIX_FACES_NEAR: f32 = 0.99 / 1.7320508;

fn surface_light_shadow(light: Light, uv: vec2<f32>, ndc_depth: f32, layer: u32, face: u32) -> f32 {
	// render::shadow_light: the aimed face's near plane on the face, six faces' just short of 1 / √3 of
	// the way to it (SIX_FACES_NEAR)
	let near = select(max(light.shadow.z * SIX_FACES_NEAR, 0.05), max(light.shadow.z, 0.05), light.extra.z > 0.0);
	let far = max(light.color.w + light.shadow.z, near + 0.1);
	let far_near = far * near;
	let far_minus_near = far - near;
	let depth = far_near / (far - ndc_depth * far_minus_near);
	let m = surface_light_through_width(light);
	let size = vec2<f32>(textureDimensions(light_shadow_maps));
	let at = uv * size - 0.5;
	let first = floor(at);
	let part = at - first;
	let last = size - 1.0;
	let beyond = SURFACE_SHADOW_BEYOND * m;
	// Fast path from pre-filtered separable box moments (shadow_blur.wgsl): algebraically identical
	// to the full 2D box loop whenever no texel in the box hits the `beyond` clamp (~99% of pixels).
	let m_dims = vec2<f32>(textureDimensions(light_shadow_moments));
	if (light.extra.w >= 0.0 && m_dims.x == size.x) {
		let moment_layer = i32(light.extra.w) + i32(face);
		let c00 = vec2<i32>(clamp(first, vec2<f32>(0.0), last));
		let c10 = vec2<i32>(clamp(first + vec2<f32>(1.0, 0.0), vec2<f32>(0.0), last));
		let c01 = vec2<i32>(clamp(first + vec2<f32>(0.0, 1.0), vec2<f32>(0.0), last));
		let c11 = vec2<i32>(clamp(first + vec2<f32>(1.0, 1.0), vec2<f32>(0.0), last));
		let m00 = textureLoad(light_shadow_moments, c00, moment_layer, 0);
		let m10 = textureLoad(light_shadow_moments, c10, moment_layer, 0);
		let m01 = textureLoad(light_shadow_moments, c01, moment_layer, 0);
		let m11 = textureLoad(light_shadow_moments, c11, moment_layer, 0);
		let box_min = min(min(m00.z, m10.z), min(m01.z, m11.z));
		if (box_min >= depth) {
			return 1.0;
		}
		let box_max = max(max(m00.w, m10.w), max(m01.w, m11.w));
		if (box_max <= depth + beyond) {
			let wx0 = 1.0 - part.x;
			let wy0 = 1.0 - part.y;
			let r0 = m00.xy * wx0 + m10.xy * part.x;
			let r1 = m01.xy * wx0 + m11.xy * part.x;
			let moments = r0 * wy0 + r1 * part.y;
			let mean = moments.x + near - depth;
			if (mean >= 0.0) {
				return 1.0;
			}
			let variance = max(moments.y - moments.x * moments.x, m * m);
			let p = variance / (variance + mean * mean);
			return saturate((p - SURFACE_THROUGH_BLEED) / (1.0 - SURFACE_THROUGH_BLEED));
		}
	}
	// Exact fallback for silhouette-edge pixels straddling `depth + beyond`
	let reach = i32(max(round(SURFACE_SHADOW_BOX * light.shadow.w / LIGHT_SHADOW_TEXELS), 1.0));
	let wx0 = 1.0 - part.x;
	let wx1 = part.x;
	let last_x = i32(last.x);
	let last_y = i32(last.y);
	let base_x = i32(first.x);
	let base_y = i32(first.y);
	let x_lo = clamp(base_x - reach, 0, last_x);
	let x_hi = clamp(base_x + reach + 1, 0, last_x);
	var mean = 0.0;
	var square = 0.0;
	for (var y = -reach; y <= reach + 1; y++) {
		let wy = select(select(1.0, part.y, y == reach + 1), 1.0 - part.y, y == -reach);
		let py = clamp(base_y + y, 0, last_y);
		let s_lo = textureLoad(light_shadow_maps, vec2<i32>(x_lo, py), i32(layer), 0);
		let z_lo = min(far_near / (far - s_lo * far_minus_near) - depth, beyond);
		let s_hi = textureLoad(light_shadow_maps, vec2<i32>(x_hi, py), i32(layer), 0);
		let z_hi = min(far_near / (far - s_hi * far_minus_near) - depth, beyond);
		var row_mean = wx0 * z_lo + wx1 * z_hi;
		var row_sq = wx0 * z_lo * z_lo + wx1 * z_hi * z_hi;
		for (var x = -reach + 1; x <= reach; x++) {
			let px = clamp(base_x + x, 0, last_x);
			let stored = textureLoad(light_shadow_maps, vec2<i32>(px, py), i32(layer), 0);
			let z = min(far_near / (far - stored * far_minus_near) - depth, beyond);
			row_mean += z;
			row_sq += z * z;
		}
		mean += wy * row_mean;
		square += wy * row_sq;
	}
	let count = f32(2 * reach + 1) * f32(2 * reach + 1);
	mean /= count;
	if (mean >= 0.0) {
		return 1.0;
	}
	let variance = max(square / count - mean * mean, m * m);
	let p = variance / (variance + mean * mean);
	return saturate((p - SURFACE_THROUGH_BLEED) / (1.0 - SURFACE_THROUGH_BLEED));
}

// m, the variance's floor: 0.0037 of the depth the map spans, the apex of the face's frustum (light.shadow.z:
// its longer half side over the tangent of half its Angle, no narrower than 10 degrees, past 120 as at 90,
// render::light_data) and the Range, at most 120 (the client's far sides of boards 0.02-21 studs thick before
// faces of 8-214 studs, Angle 0-180, Range 40-250, 2-54 studs out)
const SURFACE_THROUGH_SCALE: f32 = 0.0037;
const SURFACE_THROUGH_MAX_RANGE: f32 = 120.0;

fn surface_light_through_width(light: Light) -> f32 {
	return SURFACE_THROUGH_SCALE * (light.shadow.z + min(light.color.w, SURFACE_THROUGH_MAX_RANGE));
}

// What a shadowed SurfaceLight of six faces keeps of itself on a surface it grazes (a point or spot light's
// own shadow darkens what it grazes: point_light_shadow), the rule first fitted to PointLights (light-graze,
// -graze-more, -graze-kinds, -graze-pairs: PointLights
// 0.05-4 studs over floors at Range 4-120, shadowed over unshadowed, rings at least a fifth of their
// radius in from the floor's edge, where the darkening thins): a function of u = (d / Range)^1.5 tan θ
// alone, θ from the surface's normal to the light, 1 - 0.258 x^1.84 / (1 + x^1.84), x = max(u -
// 0.59, 0) / 7.96 (rms 0.008 over 660 rings, Brightness 1-100 alike; whole to u 0.6, 0.95 at 4.4,
// 0.86 at 9, 0.78 at 20). `range` is the longest of the shadowed lights at the light's position
// (render::shared_graze_ranges). A SpotLight's u is 1.63 times a PointLight's (light-graze-kinds:
// Angle 90 and 150 along a floor 0.5 and 2 studs up, rms 0.037 -> 0.014). A SurfaceLight's goes by
// the point its shadow is cast from, behind the face (render::light_data), its u 0.26 times a
// PointLight's (light-graze-kinds: 2-stud faces of Angle 180 along a floor with their centre 0.5 and 2
// studs up, the first's face crossing the floor: 0.98 of the unshadowed 8 studs out to 0.90 at 15,
// rms 0.058 -> 0.027 over its floor, 0.012 -> 0.011 at 2 up; facing down 0.5 and 2 up, 0.0015 and
// 0.006 either way; the rule at the face's nearest point gave 0.74 everywhere).
const LIGHT_GRAZE_SURFACE: f32 = 0.26;

fn light_graze(range: f32, distance: f32, n_dot_l: f32, scale: f32) -> f32 {
	let c = max(n_dot_l, 1e-3);
	let u = scale * pow(distance / range, 1.5) * sqrt(max(1.0 - c * c, 0.0)) / c;
	let x = pow(max(u - 0.59, 0.0) / 7.96, 1.84);
	return 1.0 - 0.258 * x / (1.0 + x);
}

// render::light_clusters' depth slices (SLICES, FIRST_DEPTH 1 stud)
const LIGHT_CLUSTER_SLICES: f32 = 32.0;

// The cluster of the view's pixel `pixel` (in the target's pixels) at `world_position`: its tile, and
// its slice by the logarithm of its view depth, as render::light_clusters finds it (that marks a light
// one cluster further each way, for the rounding)
fn light_cluster(world_position: vec3<f32>, pixel: vec2<f32>) -> u32 {
	let grid = frame.light_clusters;
	let depth = dot(world_position - frame.camera_position.xyz, frame.light_cluster_view.xyz);
	let slice = u32(clamp(floor(log(max(depth, 1e-6)) * frame.light_cluster_view.w), 0.0, LIGHT_CLUSTER_SLICES - 1.0));
	let tile = vec2<u32>(min(floor(pixel / grid.x), grid.yz - 1.0));
	return (slice * u32(grid.z) + tile.y) * u32(grid.y) + tile.x;
}

// Whether every surface takes its local light from the lights' voxels, near and far (LightingStyle
// Soft, a graphics quality level lighting none per pixel; render::lights_from_voxels decides it,
// frame.counts.w bit 1)
fn lights_from_voxels() -> bool {
	return (frame.counts.w & 1u) != 0u;
}

// Whether the view's LightingStyle is Soft (frame.counts.w bit 2): a SurfaceLight's voxels behind its face's plane hold
// none of it (`voxel_light`)
fn soft_style() -> bool {
	return (frame.counts.w & 2u) != 0u;
}

// Whether a SurfaceLight lights its own face (frame.counts.w bit 5; render::surface_light_own_face)
fn surface_light_own_face() -> bool {
	return (frame.counts.w & 16u) != 0u;
}

// How near its face's plane, in studs, a point inside the face takes a SurfaceLight as its own face does
// (`local_light_share`): the face's own pixels, whose positions come back within a few millionths of a stud of it
const SURFACE_LIGHT_ON_FACE: f32 = 1e-3;

// What one light brings to a surface point before the surface's own shading: `voxels`, what its voxels give the
// far surfaces (the reader scales it, VOXEL_LIGHT_SURFACES); per pixel the direction `l` to it, its colour times its
// strength (`radiance`: fade, cone, shadow and grazing darkening; 0 beyond its Range, or where its voxels alone light
// the point) and `wrap`, how far a SurfaceLight's size raises the diffuse n·l. `far`: how far the surface is into the
// voxels' handover, `distant`: into 580-600 studs (`local_light_reach`)
struct LightShare {
	voxels: vec3<f32>,
	l: vec3<f32>,
	radiance: vec3<f32>,
	wrap: f32,
}

fn local_light_share(index: u32, world_position: vec3<f32>, geometric_normal: vec3<f32>, far: f32, distant: f32, read_at: vec3<f32>) -> LightShare {
	var share = LightShare(vec3<f32>(0.0), vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(0.0), 0.0);
	let light = lights[index];
	if (lights_from_voxels()) {
		// LightingStyle Soft, a level lighting none per pixel: the voxels alone, near and far; a light
		// placed with a playback lights the near surfaces only, as it lights particles near the camera at
		// once (light-latency)
		share.voxels = voxel_light(light, read_at, soft_style()) * select(1.0 - distant, 1.0, light.extra.x > 0.0);
		return share;
	}
	if (far > 0.0) {
		if (light.extra.x > 0.0) {
			share.voxels = voxel_light(light, read_at, soft_style());
		} else if (frame.local_light_far.y > 0.0 && distant < 1.0) {
			// past a lower level's per-pixel reach a placed light's voxels light what is short of 580-600
			// studs (the client's `lightline` at levels 13-18: a script's lamps lit along the whole rail)
			share.voxels = voxel_light(light, read_at, soft_style()) * (1.0 - distant);
		}
	}
	if (far >= 1.0) {
		return share;
	}
	let kind = u32(light.position.w);
	var source = light.position.xyz;
	var straight = false;
	if (kind == 2u) {
		// a SurfaceLight shines from the point of its face nearest the surface (light-surface)
		let offset = world_position - light.position.xyz;
		let across = vec2<f32>(dot(offset, light.right.xyz), dot(offset, light.up.xyz));
		source += light.right.xyz * clamp(across.x, -light.right.w, light.right.w);
		source += light.up.xyz * clamp(across.y, -light.up.w, light.up.w);
		straight = abs(across.x) <= light.right.w && abs(across.y) <= light.up.w && dot(offset, light.direction.xyz) > 0.0;
		// its own face takes the light whole, as a point straight ahead of it at no distance does: a Roblox client lights
		// it (0.747, the scene board's lights/surface-face-Top: a grey plate's face 231 under its own light of Brightness
		// 3, where r-object drew it 3; lighting-style/night-*-Realistic: a wall green-yellow under its green SurfaceLight and
		// an orange lamp, orange in r-object), whatever its Angle, Shadows, Range or Brightness (notes/render.md "Local
		// lights"), where the face's nearest point is the point itself and left the light no direction. Its shadow and
		// grazing darkening, cast from behind the face, never reach it.
		let on_plane = abs(dot(offset, light.direction.xyz)) <= SURFACE_LIGHT_ON_FACE;
		let inside = abs(across.x) <= light.right.w + SURFACE_LIGHT_ON_FACE && abs(across.y) <= light.up.w + SURFACE_LIGHT_ON_FACE;
		if (surface_light_own_face() && on_plane && inside) {
			if (light.color.w > 0.0) {
				share.l = light.direction.xyz;
				share.radiance = light.color.xyz * light_fade(0.0, light.color.w);
			}
			return share;
		}
	}
	let to_light = source - world_position;
	let distance = length(to_light);
	let range = light.color.w;
	if (distance >= range || distance < 1e-4) {
		return share;
	}
	let l = to_light / distance;
	var strength = light_fade(distance, range);
	if (kind != 0u) {
		// straight ahead of a SurfaceLight's face the cone is whole at any Angle, 0 included (light-angle-small)
		strength *= select(light_cone(dot(-l, light.direction.xyz), light.direction.w), 1.0, straight);
	}
	if (light.shadow.x >= 0.0 && strength > 0.0) {
		strength *= light_shadow(light, world_position, geometric_normal);
		if (kind == 2u && light.extra.z > 0.0) {
			// a face of Angle up to 120, its one shadow face aimed down the normal (render::light_data), darkens
			// nothing it grazes: balls 6-24 studs across beside faces of 8, 40 and 214 studs at Angle 0, 30
			// and 90 read the unshadowed light where their surface turns from the face, in a Roblox client
			// (notes/render.md "Local lights", aimed faces), where this rule from the apex had taken up to
			// 0.26 of it
		} else if (kind == 2u) {
			// (a surface turned away from that point casts nothing there to shadow itself with: the size
			// term lights it whole, light-attack's floor-level face of Angle 180 over a unit)
			let to_apex = light.position.xyz - light.direction.xyz * light.shadow.z - world_position;
			let apart = max(length(to_apex), 1e-4);
			let facing = dot(geometric_normal, to_apex / apart);
			strength *= select(1.0, light_graze(light.extra.y, apart, facing, LIGHT_GRAZE_SURFACE), facing > 0.0);
		}
	}
	// a SurfaceLight's diffuse n·l (to the nearest point) is raised by the face's size over the
	// distance, at most 1: r / d, r half the square root of its area (light-surface, -floor,
	// -rect: per case r 1.02-1.07 times that for faces of 1, 6 and 12 studs, 2.50-2.53 for 12 x 2
	// faces whichever way round, against 2.45; walls parallel to large faces show no n·l, small
	// ones far away nearly all of it, a floor at right angles reads n·l times the face centre's
	// height over the nearest edge's, and Angle 180 falls off beyond 55 degrees)
	var wrap = 0.0;
	if (kind == 2u) {
		wrap = sqrt(light.right.w * light.up.w) / distance;
	}
	share.l = l;
	share.radiance = light.color.xyz * strength;
	share.wrap = wrap;
	return share;
}

// How far a surface point is into the local lights' handover to their voxels: x `far`, from 580 to 600 studs from
// the camera (a graphics quality level lighting them per pixel nearer: its own, render::local_light_far), y
// `distant`, from 580 to 600 studs, past which a light placed with a playback lights nothing (light-latency)
fn local_light_reach(world_position: vec3<f32>) -> vec2<f32> {
	let distant = saturate((distance(world_position, frame.camera_position.xyz) - LOCAL_LIGHT_FAR_START) / (LOCAL_LIGHT_FAR_END - LOCAL_LIGHT_FAR_START));
	var far = distant;
	if (frame.local_light_far.y > 0.0) {
		// a graphics quality level lighting them per pixel nearer (render::local_light_far)
		far = saturate((distance(world_position, frame.camera_position.xyz) - frame.local_light_far.x) / (frame.local_light_far.y - frame.local_light_far.x));
	}
	return vec2<f32>(far, distant);
}
