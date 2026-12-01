// Finished display RGB to limited-range BT.709. Each invocation owns one packed word;
// no two invocations write different bytes of the same storage-buffer word.
struct Settings {
	width: u32,
	height: u32,
	flatten: u32,
	measure: u32,
}

struct Stats {
	sum: atomic<u32>,
	bright: atomic<u32>,
	near_white: atomic<u32>,
	pad: atomic<u32>,
}

@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(1) var<storage, read_write> output: array<u32>;
@group(0) @binding(2) var<uniform> settings: Settings;
@group(0) @binding(3) var<storage, read_write> stats: Stats;

var<workgroup> wg_sum: atomic<u32>;
var<workgroup> wg_bright: atomic<u32>;
var<workgroup> wg_white: atomic<u32>;

fn rgb(position: vec2<u32>) -> vec3<f32> {
	let pixel = vec4<u32>(round(textureLoad(image, vec2<i32>(position), 0) * 255.0));
	if settings.flatten != 0u {
		// Preserve the integer alpha flattening used by the RGBA MP4 path.
		return vec3<f32>((pixel.rgb * pixel.a + vec3<u32>(127u)) / 255u);
	}
	return vec3<f32>(pixel.rgb);
}

fn luma(value: vec3<f32>) -> f32 {
	return dot(value, vec3<f32>(0.2126, 0.7152, 0.0722));
}

fn byte(value: f32) -> u32 {
	return u32(clamp(floor(value + 0.5), 0.0, 255.0));
}

fn near_white_yuv(y: u32, u: u32, v: u32) -> bool {
	if u == 128u && v == 128u {
		return y >= 214u;
	}
	let l = (f32(y) - 16.0) * (255.0 / 219.0);
	let blue = l + (f32(u) - 128.0) * (255.0 * 1.8556 / 224.0);
	let red = l + (f32(v) - 128.0) * (255.0 * 1.5748 / 224.0);
	let green = (l - 0.2126 * red - 0.0722 * blue) / 0.7152;
	return red >= 229.5 && green >= 229.5 && blue >= 229.5;
}

fn account_pixel(c: vec3<f32>, u: u32, v: u32, sum: ptr<function, u32>, bright: ptr<function, u32>, white: ptr<function, u32>) {
	let y = byte(16.0 + luma(c) * (219.0 / 255.0));
	*sum += clamp(y, 16u, 235u);
	if y >= 192u {
		*bright += 1u;
		if y >= 214u && near_white_yuv(y, u, v) {
			*white += 1u;
		}
	}
}

fn chroma(pair: u32, sum: ptr<function, u32>, bright: ptr<function, u32>, white: ptr<function, u32>) -> u32 {
	if pair >= settings.width * settings.height / 4u {
		return 0u;
	}
	let position = vec2<u32>(pair % (settings.width / 2u), pair / (settings.width / 2u)) * 2u;
	let c00 = rgb(position);
	let c10 = rgb(position + vec2<u32>(1u, 0u));
	let c01 = rgb(position + vec2<u32>(0u, 1u));
	let c11 = rgb(position + vec2<u32>(1u, 1u));
	let average = (c00 + c10 + c01 + c11) * 0.25;
	let y = luma(average);
	let u = byte(128.0 + (average.b - y) * (224.0 / (255.0 * 1.8556)));
	let v = byte(128.0 + (average.r - y) * (224.0 / (255.0 * 1.5748)));
	if settings.measure != 0u {
		account_pixel(c00, u, v, sum, bright, white);
		account_pixel(c10, u, v, sum, bright, white);
		account_pixel(c01, u, v, sum, bright, white);
		account_pixel(c11, u, v, sum, bright, white);
	}
	return u | (v << 8u);
}

@compute @workgroup_size(64)
fn convert(@builtin(global_invocation_id) invocation: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
	// Both barriers stand outside any branch: the software adapter (WARP) crashes in its own code when the one
	// after the conversion is inside the `measure` branch, uniform as that branch is. Without `measure` the
	// counts stay 0, so nothing is added.
	if lane == 0u {
		atomicStore(&wg_sum, 0u);
		atomicStore(&wg_bright, 0u);
		atomicStore(&wg_white, 0u);
	}
	workgroupBarrier();
	var local_sum = 0u;
	var local_bright = 0u;
	var local_white = 0u;
	// Dispatch in rows of at most 256 workgroups, also supporting large output sizes.
	let word = invocation.x + invocation.y * 16384u;
	let pixels = settings.width * settings.height;
	if word < (pixels * 3u / 2u + 3u) / 4u {
		if word < pixels / 4u {
			var packed = 0u;
			for (var index = 0u; index < 4u; index++) {
				let pixel = word * 4u + index;
				let value = rgb(vec2<u32>(pixel % settings.width, pixel / settings.width));
				packed |= byte(16.0 + luma(value) * (219.0 / 255.0)) << (index * 8u);
			}
			output[word] = packed;
		} else {
			let pair = (word - pixels / 4u) * 2u;
			let first = chroma(pair, &local_sum, &local_bright, &local_white);
			let second = chroma(pair + 1u, &local_sum, &local_bright, &local_white);
			output[word] = first | (second << 16u);
		}
	}
	if local_sum != 0u {
		atomicAdd(&wg_sum, local_sum);
	}
	if local_bright != 0u {
		atomicAdd(&wg_bright, local_bright);
	}
	if local_white != 0u {
		atomicAdd(&wg_white, local_white);
	}
	workgroupBarrier();
	if lane == 0u {
		let s = atomicLoad(&wg_sum);
		if s != 0u {
			atomicAdd(&stats.sum, s);
		}
		let b = atomicLoad(&wg_bright);
		if b != 0u {
			atomicAdd(&stats.bright, b);
		}
		let w = atomicLoad(&wg_white);
		if w != 0u {
			atomicAdd(&stats.near_white, w);
		}
	}
}
