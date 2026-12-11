// Lays a view's Highlights over its finished straight-alpha display image on the GPU, as
// `highlights::composite` does after a readback, pixel for pixel: a view kept on the GPU
// (ViewRequest::texture, r-interface play's window) is never read back. The mask is the parts' Highlight ids
// at twice the image's size; `styles` holds each Highlight's fill and band as `highlights::style_table`
// makes them: `blend`'s result for every opaque pixel value and for a clear pixel, then the colour
// and opacity for a see-through pixel's blend, worked out here as `blend` does.
@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(1) var mask: texture_2d<u32>;
@group(0) @binding(2) var<storage, read> styles: array<u32>;

// the u32s of one Highlight's fill or band (highlights::REGION)
const REGION: u32 = 261u;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
	let x = f32((index & 1u) << 2u) - 1.0;
	let y = f32((index & 2u) << 1u) - 1.0;
	return vec4<f32>(x, y, 0.0, 1.0);
}

// the Highlight owning pixel (x, y): the id two of its four samples hold, the first such in sample order
fn owner(x: i32, y: i32, size: vec2<i32>) -> u32 {
	if x < 0 || y < 0 || x >= size.x || y >= size.y {
		return 0u;
	}
	var samples = array<u32, 4>(
		textureLoad(mask, vec2<i32>(2 * x, 2 * y), 0).r,
		textureLoad(mask, vec2<i32>(2 * x + 1, 2 * y), 0).r,
		textureLoad(mask, vec2<i32>(2 * x, 2 * y + 1), 0).r,
		textureLoad(mask, vec2<i32>(2 * x + 1, 2 * y + 1), 0).r,
	);
	var best = 0u;
	var best_count = 0u;
	for (var i = 0u; i < 4u; i++) {
		let id = samples[i];
		if id == 0u {
			continue;
		}
		var count = 0u;
		for (var j = 0u; j < 4u; j++) {
			count += u32(samples[j] == id);
		}
		if count > best_count {
			best = id;
			best_count = count;
		}
	}
	return select(0u, best, best_count >= 2u);
}

// f32::round for a value >= 0 (half away from zero)
fn round_half_up(value: f32) -> f32 {
	let whole = floor(value);
	return select(whole, whole + 1.0, value - whole >= 0.5);
}

fn channel(entry: u32, index: u32) -> f32 {
	return f32((entry >> (8u * index)) & 255u);
}

@fragment
fn fs_main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
	let xy = vec2<i32>(pos.xy);
	let size = vec2<i32>(textureDimensions(image));
	let base = textureLoad(image, xy, 0);
	let own = owner(xy.x, xy.y, size);
	var neighbours = array<u32, 4>(owner(xy.x - 1, xy.y, size), owner(xy.x + 1, xy.y, size), owner(xy.x, xy.y - 1, size), owner(xy.x, xy.y + 1, size));
	// the outline: the mask's edge pixels and the ones just outside them
	var outline = 0u;
	if own != 0u && (neighbours[0] != own || neighbours[1] != own || neighbours[2] != own || neighbours[3] != own) {
		outline = own;
	} else {
		for (var i = 0u; i < 4u; i++) {
			if neighbours[i] != 0u && neighbours[i] != own {
				outline = neighbours[i];
				break;
			}
		}
	}
	var at = 0u;
	if outline != 0u {
		at = ((outline - 1u) * 2u + 1u) * REGION;
	} else if own != 0u {
		at = (own - 1u) * 2u * REGION;
	} else {
		return base;
	}
	let color = vec3<f32>(bitcast<f32>(styles[at + 257u]), bitcast<f32>(styles[at + 258u]), bitcast<f32>(styles[at + 259u]));
	let opacity = bitcast<f32>(styles[at + 260u]);
	if opacity <= 0.0 {
		return base;
	}
	let pixel = vec4<u32>(floor(base * 255.0 + 0.5));
	if pixel.a == 255u {
		let red = styles[at + pixel.r];
		return vec4<f32>(channel(red, 0u), channel(styles[at + pixel.g], 1u), channel(styles[at + pixel.b], 2u), channel(red, 3u)) / 255.0;
	}
	if pixel.a == 0u {
		let clear = styles[at + 256u];
		return vec4<f32>(channel(clear, 0u), channel(clear, 1u), channel(clear, 2u), channel(clear, 3u)) / 255.0;
	}
	let alpha = f32(pixel.a) / 255.0;
	let total = opacity + alpha * (1.0 - opacity);
	let over = color * 255.0 * opacity + vec3<f32>(pixel.rgb) * alpha * (1.0 - opacity);
	let value = over / max(total, 1e-6);
	let rgb = clamp(vec3<f32>(round_half_up(value.r), round_half_up(value.g), round_half_up(value.b)), vec3<f32>(0.0), vec3<f32>(255.0));
	return vec4<f32>(rgb, clamp(round_half_up(total * 255.0), 0.0, 255.0)) / 255.0;
}
