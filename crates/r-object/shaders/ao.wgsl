// Roblox's ambient occlusion as a still view shows it (notes/render.md "Ambient occlusion"; measured in a
// Roblox client, 0.747, from what its passes write: the resolved depth, the half-resolution depth and
// normals, the disk's 8-bit result, the accumulated one and the full-resolution one the surfaces read).
// The opaque parts' depth, the farthest of a pixel's 4 samples, halved to the farthest of 2 x 2 pixels;
// a disk of 28 samples a half-resolution pixel, turned and moved out from frame to frame, its results
// accumulated over the frames (a still view is their mean); the results blurred at half resolution; then
// each pixel's of the four round it, by their distance and depth. The surfaces' flat ambient and sky light
// take its square (mesh.wgsl).

struct AoParams {
	// xyz the camera's forward, w its near plane
	forward: vec4<f32>,
	// xyz what a unit of ndc x adds to the ray through a pixel (one stud deep), w the rings' spacing
	// (half-resolution pixels)
	right: vec4<f32>,
	// xyz what a unit of ndc y adds, w the strength
	up: vec4<f32>,
	// x the pixel's bias towards the camera (device depth), y the least sine a sample counts from, z the
	// range (studs)
	params: vec4<f32>,
	// x how far off a result's depth the ones it is blurred with lie (device depth), y how much a stud between
	// a pixel's depth and a result's takes of its occlusion, z the difference in depth (studs) that counts as none
	extra: vec4<f32>,
}

// each pixel's surface depth (the prepass's, the farthest covered sample's with several; 0: none)
@group(0) @binding(0) var depths: texture_2d<f32>;
// the normals at the pass's resolution (fs_ao_half: the surfaces'; fs_ao: the half-resolution ones)
@group(0) @binding(1) var normals: texture_2d<f32>;
@group(0) @binding(2) var<uniform> ao: AoParams;
// the half-resolution results: the disk's (fs_ao_blur), or the blurred ones (fs_ao_up)
@group(0) @binding(3) var occlusion: texture_2d<f32>;
@group(0) @binding(4) var half_sampler: sampler;
// the multisampled prepass (fs_ao_resolve)
@group(0) @binding(5) var depth_samples: texture_depth_multisampled_2d;
@group(0) @binding(6) var normal_samples: texture_multisampled_2d<f32>;
// the half-resolution depth, as a client's depth buffer holds it (device_depth)
@group(0) @binding(7) var half_depths: texture_2d<f32>;

// A client's depth buffer: reversed, its near plane 0.1 and its far one 100,000 studs off (a surface 20
// studs off reads 0.0049990)
const DEVICE_SCALE: f32 = 0.1000001;
const DEVICE_OFFSET: f32 = 1e-6;
// its linear depth targets hold studs over 500, in half floats
const LINEAR_SCALE: f32 = 500.0;

// a value as a half-float target takes it: cut to its 10 bits (the client's depths are, every pixel)
fn half_float(value: f32) -> f32 {
	return bitcast<f32>(bitcast<u32>(value) & 0xffffe000u);
}

fn device_depth(depth: f32) -> f32 {
	return DEVICE_SCALE / depth - DEVICE_OFFSET;
}

fn depth_of(device: f32) -> f32 {
	return DEVICE_SCALE / (device + DEVICE_OFFSET);
}

// a view depth as the client's linear depth targets hold it
fn linear_depth(depth: f32) -> f32 {
	return half_float(depth / LINEAR_SCALE) * LINEAR_SCALE;
}

// The half-resolution depth and normal: the farthest of the 2 x 2 pixels a pixel down and right of the
// half-resolution pixel's own, and the normal made from the depth there, as a client makes it ("Gen Normals"): along
// each axis the difference to the next pixel or from the one before, whichever changes less in depth, so that at a
// crease the two axes may each keep to another face and the normal lies between the faces' (95 % of a client's
// half-resolution normals on the occlusion-contacts shelves, 94 % on the lattice's near views). Where both neighbours
// along an axis lie across a step (more than SLIVER_STEP of the depth: a sliver a pixel wide, such as a wall seen
// through a gap) a client's normal is not that rule's; r-object keeps the face's own there.
struct AoHalf {
	@location(0) depth: vec4<f32>,
	@location(1) normal: vec4<f32>,
}

@fragment
fn fs_ao_half(input: FullscreenOutput) -> AoHalf {
	let at = vec2<i32>(input.clip.xy) * 2 + 1;
	let last = vec2<i32>(textureDimensions(depths)) - 1;
	// reversed depth: 0 uncovered, smaller further
	var farthest = 2.0;
	var chosen = at;
	for (var y = 0; y < 2; y++) {
		for (var x = 0; x < 2; x++) {
			let q = min(at + vec2<i32>(x, y), last);
			let d = textureLoad(depths, q, 0).x;
			if (d < farthest) {
				farthest = d;
				chosen = q;
			}
		}
	}
	var output: AoHalf;
	output.depth = vec4<f32>(0.0);
	output.normal = vec4<f32>(0.0);
	if (farthest > 0.0) {
		output.depth.x = half_float(max(device_depth(ao.forward.w / farthest), 0.0));
		output.normal = textureLoad(normals, chosen, 0);
		let size = vec2<f32>(textureDimensions(depths));
		let p = surface_point(chosen, size).xyz;
		let across = one_side(p, surface_point(min(chosen + vec2<i32>(1, 0), last), size), surface_point(max(chosen - vec2<i32>(1, 0), vec2<i32>(0)), size));
		let up = one_side(p, surface_point(max(chosen - vec2<i32>(0, 1), vec2<i32>(0)), size), surface_point(min(chosen + vec2<i32>(0, 1), last), size));
		let n = cross(across, up);
		let limit = SLIVER_STEP * dot(p, ao.forward.xyz);
		if (dot(n, n) > 0.0 && abs(dot(across, ao.forward.xyz)) < limit && abs(dot(up, ao.forward.xyz)) < limit) {
			output.normal = vec4<f32>(normalize(n), 1.0);
		}
	}
	return output;
}

const SLIVER_STEP: f32 = 0.02;

// a full-resolution pixel's surface point from the camera (w 0: no surface)
fn surface_point(q: vec2<i32>, size: vec2<f32>) -> vec4<f32> {
	let d = textureLoad(depths, q, 0).x;
	if (d <= 0.0) {
		return vec4<f32>(0.0);
	}
	return vec4<f32>(ray(vec2<f32>(q) + 0.5, size) * (ao.forward.w / d), 1.0);
}

// the difference from `p` to the next pixel's point along an axis (`after`) or from the one before's (`before`),
// whichever changes less in depth (a missing one: the other; neither: none)
fn one_side(p: vec3<f32>, after: vec4<f32>, before: vec4<f32>) -> vec3<f32> {
	if (after.w == 0.0 && before.w == 0.0) {
		return vec3<f32>(0.0);
	}
	if (before.w == 0.0 || (after.w != 0.0 && abs(dot(after.xyz - p, ao.forward.xyz)) < abs(dot(p - before.xyz, ao.forward.xyz)))) {
		return after.xyz - p;
	}
	return p - before.xyz;
}

const PHASES: i32 = 8;
const RINGS: i32 = 7;
const TURN: f32 = 0.0472;
// the accumulation's weight of a frame: 1 / 41 (the least under it: a step of exactly one half-float step
// does not count)
const FRAME_WEIGHT: f32 = 0.024388;

// The 4 places of the rings a client's frames go through (8 frames, each twice; x), and with each the
// middle of the turns it takes there (y): its frames turn the disk by 0 to 5 times TURN of a quarter turn,
// 24 frames a cycle. Two turns of the 6 (1 and 4) stand for their thirds: 0.15 of 255 further off a client's
// accumulated results than all 24 in 10 views (1.09 against 0.93).
fn place(phase: i32) -> vec2<f32> {
	var places = array<vec2<f32>, 8>(
		vec2<f32>(0.5, 1.0), vec2<f32>(0.25, 4.0), vec2<f32>(0.0, 1.0), vec2<f32>(0.75, 4.0),
		vec2<f32>(0.25, 1.0), vec2<f32>(0.5, 4.0), vec2<f32>(0.75, 1.0), vec2<f32>(0.0, 4.0),
	);
	return places[phase];
}

// the ray through a position in the half-resolution picture (pixels), one stud deep
fn ray(at: vec2<f32>, size: vec2<f32>) -> vec3<f32> {
	return ao.forward.xyz + ao.right.xyz * (at.x / size.x * 2.0 - 1.0) + ao.up.xyz * (1.0 - at.y / size.y * 2.0);
}

// One frame's disk: 28 samples in 4 arms a quarter turn apart and 7 rings, the rings moved out by `noise`
// of their spacing, the arms turned by that much of a quarter turn and `turn`. A sample counts from a least
// sine over the pixel's plane, by its sine and its distance.
fn disk(at: vec2<f32>, size: vec2<f32>, centre: vec3<f32>, n: vec3<f32>, noise: f32, turn: f32) -> f32 {
	let angle = (noise + turn) * 1.5707963;
	let range2 = ao.params.z * ao.params.z;
	let direction = vec2<f32>(cos(angle), sin(angle));
	var sum = 0.0;
	for (var ring = 0; ring < RINGS; ring++) {
		var offset = direction * (ao.right.w * (f32(ring) + noise));
		for (var arm = 0; arm < 4; arm++) {
			// a sample past the picture's edge is the point on it
			let p = clamp(at + offset, vec2<f32>(0.0), size);
			let d = textureSampleLevel(half_depths, half_sampler, p / size, 0.0).x;
			let v = ray(p, size) * depth_of(d) - centre;
			let distance2 = dot(v, v);
			let sine = dot(v, n) * inverseSqrt(max(distance2, 1e-12));
			if (sine > ao.params.y) {
				sum += sine * max(0.0, 1.0 - distance2 / range2);
			}
			offset = vec2<f32>(-offset.y, offset.x);
		}
	}
	// into an 8-bit target
	return floor(max(0.0, 1.0 - ao.up.w * sum / f32(RINGS * 4)) * 255.0 + 0.5) / 255.0;
}

// The occlusion of a half-resolution pixel as the client accumulates it over the frames of a still view
// (a half float a frame, cut: it settles 0.005-0.01 under the frames' mean)
@fragment
fn fs_ao(input: FullscreenOutput) -> @location(0) vec4<f32> {
	let pixel = vec2<i32>(input.clip.xy);
	let at = input.clip.xy;
	let size = vec2<f32>(textureDimensions(half_depths));
	let device = textureLoad(half_depths, pixel, 0).x;
	if (device <= 0.0) {
		return vec4<f32>(1.0);
	}
	let n = textureLoad(normals, pixel, 0).xyz;
	// the pixel's own point, a little towards the camera
	let centre = ray(at, size) * depth_of(device + ao.params.x);
	// the noise of a frame: the diagonals of a 4 x 4 tile (0 to 0.75), and a ramp over the screen from -0.25
	// to 0.25 (interleaved gradient noise of the position from 0 to 1, not of the pixel), so -0.25 to 1: the
	// innermost ring passes through the middle where it is below 0
	let ramp = 0.5 * fract(0.5 * 52.9829189 * dot(at / size, vec2<f32>(0.06711056, 0.00583715))) - 0.25;
	let cell = 0.25 * f32((pixel.y - pixel.x) & 3) + 0.25;
	var frames: array<f32, 8>;
	var mean = 0.0;
	var open = true;
	for (var i = 0; i < PHASES; i++) {
		let at_phase = place(i);
		let a = disk(at, size, centre, n, fract(cell + at_phase.x) + ramp, at_phase.y * TURN);
		frames[i] = a;
		mean += a;
		open = open && a > 0.9999;
	}
	if (open) {
		return vec4<f32>(1.0);
	}
	// the half floats' rounding settles it under the mean: from about there, three cycles of the frames
	var settled = half_float(max(mean / f32(PHASES) - 0.008, 0.0));
	for (var i = 0; i < 3 * PHASES; i++) {
		settled = half_float(settled + (frames[i % PHASES] - settled) * FRAME_WEIGHT);
	}
	return vec4<f32>(settled, 0.0, 0.0, 1.0);
}

// The half-resolution results blurred: the mean of the 5 x 5 round each, 1 2 2 2 1 by the column and the row
// (a box of 4 read between texels), of those near its depth
@fragment
fn fs_ao_blur(input: FullscreenOutput) -> @location(0) vec4<f32> {
	let pixel = vec2<i32>(input.clip.xy);
	let device = textureLoad(half_depths, pixel, 0).x;
	if (device <= 0.0) {
		return vec4<f32>(1.0);
	}
	let last = vec2<i32>(textureDimensions(half_depths)) - 1;
	var sum = 0.0;
	var weights = 0.0;
	for (var dy = -2; dy <= 2; dy++) {
		for (var dx = -2; dx <= 2; dx++) {
			let q = clamp(pixel + vec2<i32>(dx, dy), vec2<i32>(0), last);
			if (abs(textureLoad(half_depths, q, 0).x - device) < ao.extra.x) {
				let w = select(2.0, 1.0, abs(dx) == 2) * select(2.0, 1.0, abs(dy) == 2);
				sum += w * textureLoad(occlusion, q, 0).x;
				weights += w;
			}
		}
	}
	return vec4<f32>(sum / weights, 0.0, 0.0, 1.0);
}

// A pixel's occlusion: of the four half-resolution results round it, by their distance (9 3 3 1) over the
// difference between their depth and its own, so at a step in depth its own side's alone; all of it over
// 1 + MISMATCH studs of that difference, weighted the same
@fragment
fn fs_ao_up(input: FullscreenOutput) -> @location(0) vec4<f32> {
	let pixel = vec2<i32>(input.clip.xy);
	let surface = textureLoad(depths, pixel, 0).x;
	if (surface <= 0.0) {
		return vec4<f32>(1.0);
	}
	let own = linear_depth(ao.forward.w / surface);
	let last = vec2<i32>(textureDimensions(half_depths)) - 1;
	let texel = pixel / 2;
	let side = (pixel & vec2<i32>(1)) * 2 - 1;
	var sum = 0.0;
	var studs = 0.0;
	var weights = 0.0;
	for (var i = 0; i < 4; i++) {
		let step = vec2<i32>(i & 1, i >> 1u);
		let q = clamp(texel + step * side, vec2<i32>(0), last);
		let difference = abs(linear_depth(depth_of(textureLoad(half_depths, q, 0).x)) - own);
		let near = vec2<f32>(3.0) - 2.0 * vec2<f32>(step);
		let w = near.x * near.y / (ao.extra.z + difference);
		sum += w * (1.0 - textureLoad(occlusion, q, 0).x);
		studs += w * difference;
		weights += w;
	}
	return vec4<f32>(1.0 - sum / (weights + ao.extra.y * studs), 0.0, 0.0, 1.0);
}

// The multisampled prepass resolved to one sample per pixel: the farthest sample's depth and normal; a
// pixel with a sample no surface covers stays empty (depth 0), the background the farthest of all
struct Resolved {
	@location(0) depth: vec4<f32>,
	@location(1) normal: vec4<f32>,
}

@fragment
fn fs_ao_resolve(input: FullscreenOutput) -> Resolved {
	let pixel = vec2<i32>(input.clip.xy);
	var resolved: Resolved;
	resolved.depth = vec4<f32>(0.0);
	resolved.normal = vec4<f32>(0.0);
	// reversed depth: 0 uncovered, smaller further
	var farthest = 2.0;
	for (var s = 0; s < i32(textureNumSamples(depth_samples)); s++) {
		let d = textureLoad(depth_samples, pixel, s);
		if (d < farthest) {
			farthest = d;
			resolved.normal = vec4<f32>(textureLoad(normal_samples, pixel, s).xyz, 1.0);
		}
	}
	if (farthest <= 0.0) {
		resolved.normal = vec4<f32>(0.0);
		return resolved;
	}
	resolved.depth = vec4<f32>(farthest, 0.0, 0.0, 0.0);
	return resolved;
}

// The view's single-sampled depth of its opaque parts (render::Renderer::render_view's "scene depth"), from
// the prepass's draws of them: each pixel's first sample, where that pass would draw its middle
// (render::first_sample)
@fragment
fn fs_ao_first_sample(input: FullscreenOutput) -> @builtin(frag_depth) f32 {
	return textureLoad(depth_samples, vec2<i32>(input.clip.xy), 0);
}

// A clip's occlusion kept from frame to frame while its camera holds still (render::ao::AoHistory). A
// pixel's occlusion is a function of the AO's parameters, the surface depths within the disk's reach
// and its own normal, then of the occlusion and view depths within the blur's: where none of those
// changed, the kept occlusion is this frame's. Tiles of 16 x 16 AO pixels whose depths or normals
// changed bit for bit (`cs_ao_changed`, against the copies `cs_ao_keep` keeps) are listed with every
// tile within the blur's reach of them and the disk's reach of those (`cs_ao_tiles`); the disk and the
// blur run on those alone (`vs_ao_tile_half` places `fs_ao`'s and `fs_ao_blur`'s quads, `vs_ao_tile`
// `fs_ao_up`'s), the same arithmetic on the same values.

const HISTORY_TILE: u32 = 16u;
// where the disk's list of tiles starts in `tile_lists` (words)
const DISK_LIST: u32 = 64u;

// the last kept frame's surface depths and normals
@group(0) @binding(9) var kept_depths: texture_2d<f32>;
@group(0) @binding(10) var kept_normals: texture_2d<f32>;
// one word a tile: whether its depths or normals changed
@group(0) @binding(11) var<storage, read_write> tile_changed: array<u32>;
var<workgroup> group_changed: atomic<u32>;

@compute @workgroup_size(16, 16)
fn cs_ao_changed(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>, @builtin(local_invocation_index) index: u32, @builtin(num_workgroups) groups: vec3<u32>) {
	if (index == 0u) {
		atomicStore(&group_changed, 0u);
	}
	workgroupBarrier();
	let size = vec2<u32>(textureDimensions(depths));
	let pixel = group.xy * HISTORY_TILE + local.xy;
	if (all(pixel < size)) {
		let at = vec2<i32>(pixel);
		let depth = bitcast<u32>(textureLoad(depths, at, 0).x) != bitcast<u32>(textureLoad(kept_depths, at, 0).x);
		let normal = any(bitcast<vec4<u32>>(textureLoad(normals, at, 0)) != bitcast<vec4<u32>>(textureLoad(kept_normals, at, 0)));
		if (depth || normal) {
			atomicOr(&group_changed, 1u);
		}
	}
	workgroupBarrier();
	if (index == 0u) {
		tile_changed[group.y * groups.x + group.x] = atomicLoad(&group_changed);
	}
}

// this frame's depths and normals kept for the next: the changed tiles' (`keep_all` in `history.x`: all)
struct History {
	// x 1: keep every tile; y the tiles across; z the disk's reach and w the last pass's, in tiles
	params: vec4<u32>,
	// xy the AO targets' size in pixels, zw the half-resolution ones'
	size: vec4<f32>,
	// x where the last pass's list starts in `tile_lists` (a word), y the tiles
	lists: vec4<u32>,
}
@group(0) @binding(12) var<uniform> history: History;
@group(0) @binding(13) var keep_depths: texture_storage_2d<r32float, write>;
@group(0) @binding(14) var keep_normals: texture_storage_2d<rgba16float, write>;
@group(0) @binding(15) var<storage, read> changed_tiles: array<u32>;

@compute @workgroup_size(16, 16)
fn cs_ao_keep(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
	if (history.params.x == 0u && changed_tiles[group.y * history.params.y + group.x] == 0u) {
		return;
	}
	let size = vec2<u32>(textureDimensions(depths));
	let pixel = group.xy * HISTORY_TILE + local.xy;
	if (any(pixel >= size)) {
		return;
	}
	let at = vec2<i32>(pixel);
	textureStore(keep_depths, at, textureLoad(depths, at, 0));
	textureStore(keep_normals, at, textureLoad(normals, at, 0));
}

// the indirect arguments ([0, 4) the disk's and the blur's quads, [4, 8) the last pass's) and the lists of
// tiles (x | y << 16): the disk's and the blur's from word 64, the last pass's from `history.lists.x`
@group(0) @binding(16) var<storage, read_write> tile_lists: array<atomic<u32>>;

@compute @workgroup_size(64)
fn cs_ao_tiles(@builtin(global_invocation_id) id: vec3<u32>) {
	let across = history.params.y;
	let count = history.lists.y;
	let down = count / across;
	if (id.x == 0u) {
		atomicStore(&tile_lists[0], 6u);
		atomicStore(&tile_lists[2], 0u);
		atomicStore(&tile_lists[3], 0u);
		atomicStore(&tile_lists[4], 6u);
		atomicStore(&tile_lists[6], 0u);
		atomicStore(&tile_lists[7], 0u);
	}
	if (id.x >= count) {
		return;
	}
	let tile = vec2<i32>(i32(id.x % across), i32(id.x / across));
	let disk = i32(history.params.z);
	let up = i32(history.params.w);
	// the nearest changed tile, in tiles each way (the larger of the two), up to the disk's reach
	var nearest = disk + 1;
	for (var dy = -disk; dy <= disk; dy++) {
		for (var dx = -disk; dx <= disk; dx++) {
			let other = tile + vec2<i32>(dx, dy);
			if (any(other < vec2<i32>(0)) || other.x >= i32(across) || other.y >= i32(down)) {
				continue;
			}
			if (changed_tiles[u32(other.y) * across + u32(other.x)] != 0u) {
				nearest = min(nearest, max(abs(dx), abs(dy)));
			}
		}
	}
	let packed = u32(tile.x) | (u32(tile.y) << 16u);
	if (nearest <= disk) {
		let slot = atomicAdd(&tile_lists[1], 1u);
		atomicStore(&tile_lists[DISK_LIST + slot], packed);
	}
	if (nearest <= up) {
		let slot = atomicAdd(&tile_lists[5], 1u);
		atomicStore(&tile_lists[history.lists.x + slot], packed);
	}
}

// a tile's quad (two triangles over its 16 x 16 pixels, or its 8 x 8 half-resolution ones; the target's
// edge clips the last row and column)
fn tile_quad(index: u32, tile: u32, side: u32, size: vec2<f32>) -> FullscreenOutput {
	let corner = vec2<u32>(select(0u, 1u, index == 1u || index == 4u || index == 5u), select(0u, 1u, index == 2u || index == 3u || index == 5u));
	let pixel = vec2<f32>((vec2<u32>(tile & 0xffffu, tile >> 16u) + corner) * side);
	let x = pixel.x / size.x * 2.0 - 1.0;
	let y = 1.0 - pixel.y / size.y * 2.0;
	var output: FullscreenOutput;
	output.clip = vec4<f32>(x, y, 0.0, 1.0);
	output.ndc = vec2<f32>(x, y);
	return output;
}

@vertex
fn vs_ao_tile(@builtin(vertex_index) index: u32, @location(0) tile: u32) -> FullscreenOutput {
	return tile_quad(index, tile, HISTORY_TILE, history.size.xy);
}

@vertex
fn vs_ao_tile_half(@builtin(vertex_index) index: u32, @location(0) tile: u32) -> FullscreenOutput {
	return tile_quad(index, tile, HISTORY_TILE / 2u, history.size.zw);
}
