// Composites the premultiplied RGBA8 AlwaysOnTop / ScreenGui overlay layer onto the finished
// straight-alpha display image on the GPU, matching `guis::composite_overlays` bit for bit so
// frames without CPU-composited Highlights stay on the GPU NV12 video path without an extra
// full-frame RGBA readback.
@group(0) @binding(0) var base_tex: texture_2d<f32>;
@group(0) @binding(1) var over_tex: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
	let x = f32((index & 1u) << 2u) - 1.0;
	let y = f32((index & 2u) << 1u) - 1.0;
	return vec4<f32>(x, y, 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
	let coord = vec2<i32>(pos.xy);
	let base = textureLoad(base_tex, coord, 0);
	let over = textureLoad(over_tex, coord, 0);
	let over_u = vec4<u32>(floor(over * 255.0 + 0.5));
	if over_u.a == 0u {
		return base;
	}
	let base_u = vec4<u32>(floor(base * 255.0 + 0.5));
	let below = base_u.a * (255u - over_u.a);
	let den = over_u.a * 255u + below;
	let num = over_u.rgb * 65025u + base_u.rgb * below;
	let rgb = min((num + (den >> 1u)) / den, vec3<u32>(255u));
	let a = min((den + 127u) / 255u, 255u);
	return vec4<f32>(vec3<f32>(rgb), f32(a)) / 255.0;
}
