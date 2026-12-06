// Per-draw @group(1) material bindings (legacy / non-bindless path).

const MAT_COLOR: u32 = 0u;
const MAT_NORMAL: u32 = 1u;
const MAT_METALNESS: u32 = 2u;
const MAT_ROUGHNESS: u32 = 3u;
const MAT_EMISSIVE: u32 = 4u;

@group(1) @binding(0) var color_map: texture_2d<f32>;
@group(1) @binding(1) var normal_map: texture_2d<f32>;
@group(1) @binding(2) var metalness_map: texture_2d<f32>;
@group(1) @binding(3) var roughness_map: texture_2d<f32>;
@group(1) @binding(4) var material_sampler: sampler;
@group(1) @binding(7) var own_sampler: sampler;
@group(1) @binding(5) var emissive_map: texture_2d<f32>;
// The material maps' full sizes (texels): the mips are chosen by these, whatever levels of a map the
// GPU holds (render::texture_files: a map whose finest levels no view samples is held without them)
struct MaterialInfo {
	// xy colour, zw normal; xy metalness, zw roughness; xy emissive
	sizes: array<vec4<f32>, 3>,
	// their slots in the residency feedback (fs_residency): colour, normal, metalness, roughness;
	// emissive
	ids: array<vec4<u32>, 2>,
}
@group(1) @binding(6) var<uniform> material_info: MaterialInfo;

fn mat_size(_inst: u32, slot: u32) -> vec2<f32> {
	switch (slot) {
		case 0u: { return material_info.sizes[0].xy; }
		case 1u: { return material_info.sizes[0].zw; }
		case 2u: { return material_info.sizes[1].xy; }
		case 3u: { return material_info.sizes[1].zw; }
		default: { return material_info.sizes[2].xy; }
	}
}

fn mat_id(_inst: u32, slot: u32) -> u32 {
	switch (slot) {
		case 0u: { return material_info.ids[0].x; }
		case 1u: { return material_info.ids[0].y; }
		case 2u: { return material_info.ids[0].z; }
		case 3u: { return material_info.ids[0].w; }
		default: { return material_info.ids[1].x; }
	}
}

fn mat_sample_grad(_inst: u32, slot: u32, uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> vec4<f32> {
	switch (slot) {
		case 0u: { return textureSampleGrad(color_map, material_sampler, uv, dx, dy); }
		case 1u: { return textureSampleGrad(normal_map, material_sampler, uv, dx, dy); }
		case 2u: { return textureSampleGrad(metalness_map, material_sampler, uv, dx, dy); }
		case 3u: { return textureSampleGrad(roughness_map, material_sampler, uv, dx, dy); }
		default: { return textureSampleGrad(emissive_map, material_sampler, uv, dx, dy); }
	}
}

fn mat_sample_own(_inst: u32, uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> vec4<f32> {
	return textureSampleGrad(color_map, own_sampler, uv, dx, dy);
}

fn mat_sample_organic(_inst: u32, uv: vec2<f32>) -> f32 {
	return textureSampleLevel(organic_noise, material_sampler, uv, 0.0).r;
}

fn mat_sample_surface_albedo(_inst: u32, uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> f32 {
	return textureSampleGrad(surface_albedo, material_sampler, uv, dx, dy).r;
}

fn mat_sample_surface_normal(_inst: u32, uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> vec4<f32> {
	return textureSampleGrad(surface_normal, material_sampler, uv, dx, dy);
}

fn mat_sample_detail_iso(_inst: u32, uv: vec2<f32>, layer: i32, level: f32) -> vec2<f32> {
	return textureSampleLevel(detail_maps, own_sampler, uv, layer, level).rg;
}

fn mat_sample_detail_aniso(_inst: u32, uv: vec2<f32>, layer: i32, dx: vec2<f32>, dy: vec2<f32>) -> vec2<f32> {
	return textureSampleGrad(detail_maps, material_sampler, uv, layer, dx, dy).rg;
}
