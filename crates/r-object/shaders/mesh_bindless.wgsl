// Bindless @group(1) material table bindings (GPU-driven indirect path).

const MAT_COLOR: u32 = 0u;
const MAT_NORMAL: u32 = 1u;
const MAT_METALNESS: u32 = 2u;
const MAT_ROUGHNESS: u32 = 3u;
const MAT_EMISSIVE: u32 = 4u;

struct BindlessMaterial {
	tex0: vec4<u32>,
	tex1: vec4<u32>,
	sizes: array<vec4<f32>, 3>,
	ids: array<vec4<u32>, 2>,
}

@group(1) @binding(0) var bindless_textures: binding_array<texture_2d<f32>>;
@group(1) @binding(1) var<storage, read> bindless_materials: array<BindlessMaterial>;
@group(1) @binding(2) var<storage, read> instance_materials: array<u32>;
@group(1) @binding(3) var sampler_repeat: sampler;
@group(1) @binding(4) var sampler_clamped: sampler;
@group(1) @binding(5) var own_sampler_repeat: sampler;
@group(1) @binding(6) var own_sampler_clamped: sampler;

fn mat_tex_idx(mat: BindlessMaterial, slot: u32) -> u32 {
	switch (slot) {
		case 0u: { return mat.tex0.x; }
		case 1u: { return mat.tex0.y; }
		case 2u: { return mat.tex0.z; }
		case 3u: { return mat.tex0.w; }
		default: { return mat.tex1.x; }
	}
}

fn mat_size(inst: u32, slot: u32) -> vec2<f32> {
	let mat = bindless_materials[instance_materials[inst]];
	switch (slot) {
		case 0u: { return mat.sizes[0].xy; }
		case 1u: { return mat.sizes[0].zw; }
		case 2u: { return mat.sizes[1].xy; }
		case 3u: { return mat.sizes[1].zw; }
		default: { return mat.sizes[2].xy; }
	}
}

fn mat_id(inst: u32, slot: u32) -> u32 {
	let mat = bindless_materials[instance_materials[inst]];
	switch (slot) {
		case 0u: { return mat.ids[0].x; }
		case 1u: { return mat.ids[0].y; }
		case 2u: { return mat.ids[0].z; }
		case 3u: { return mat.ids[0].w; }
		default: { return mat.ids[1].x; }
	}
}

fn mat_sample_grad(inst: u32, slot: u32, uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> vec4<f32> {
	let mat = bindless_materials[instance_materials[inst]];
	let idx = mat_tex_idx(mat, slot);
	if (mat.tex1.y != 0u) {
		return textureSampleGrad(bindless_textures[idx], sampler_clamped, uv, dx, dy);
	}
	return textureSampleGrad(bindless_textures[idx], sampler_repeat, uv, dx, dy);
}

fn mat_sample_own(inst: u32, uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> vec4<f32> {
	let mat = bindless_materials[instance_materials[inst]];
	let idx = mat.tex0.x;
	if (mat.tex1.y != 0u) {
		return textureSampleGrad(bindless_textures[idx], own_sampler_clamped, uv, dx, dy);
	}
	return textureSampleGrad(bindless_textures[idx], own_sampler_repeat, uv, dx, dy);
}

fn mat_sample_organic(inst: u32, uv: vec2<f32>) -> f32 {
	let mat = bindless_materials[instance_materials[inst]];
	if (mat.tex1.y != 0u) {
		return textureSampleLevel(organic_noise, sampler_clamped, uv, 0.0).r;
	}
	return textureSampleLevel(organic_noise, sampler_repeat, uv, 0.0).r;
}

fn mat_sample_surface_albedo(inst: u32, uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> f32 {
	let mat = bindless_materials[instance_materials[inst]];
	if (mat.tex1.y != 0u) {
		return textureSampleGrad(surface_albedo, sampler_clamped, uv, dx, dy).r;
	}
	return textureSampleGrad(surface_albedo, sampler_repeat, uv, dx, dy).r;
}

fn mat_sample_surface_normal(inst: u32, uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> vec4<f32> {
	let mat = bindless_materials[instance_materials[inst]];
	if (mat.tex1.y != 0u) {
		return textureSampleGrad(surface_normal, sampler_clamped, uv, dx, dy);
	}
	return textureSampleGrad(surface_normal, sampler_repeat, uv, dx, dy);
}

fn mat_sample_detail_iso(inst: u32, uv: vec2<f32>, layer: i32, level: f32) -> vec2<f32> {
	let mat = bindless_materials[instance_materials[inst]];
	if (mat.tex1.y != 0u) {
		return textureSampleLevel(detail_maps, own_sampler_clamped, uv, layer, level).rg;
	}
	return textureSampleLevel(detail_maps, own_sampler_repeat, uv, layer, level).rg;
}

fn mat_sample_detail_aniso(inst: u32, uv: vec2<f32>, layer: i32, dx: vec2<f32>, dy: vec2<f32>) -> vec2<f32> {
	let mat = bindless_materials[instance_materials[inst]];
	if (mat.tex1.y != 0u) {
		return textureSampleGrad(detail_maps, sampler_clamped, uv, layer, dx, dy).rg;
	}
	return textureSampleGrad(detail_maps, sampler_repeat, uv, layer, dx, dy).rg;
}
