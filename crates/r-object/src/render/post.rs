//! Image-space post effects (shaders/post.wgsl, sun_rays.wgsl; notes/render.md "Post effects"):
//! DepthOfFieldEffect blurs the scene's radiance before the bloom (discs at a half and a quarter of the picture's
//! size, as a Roblox client's passes draw them), BlurEffect the scene with its glow at a quarter of the picture's
//! size, SunRaysEffect adds to it from a quarter of the resolution. The Gaussians of what blends under a depth of
//! field run on a level boxed down until their sigma is at most [`MAX_SIGMA`] texels and are read back bilinearly,
//! so no pass takes many taps a pixel however large the render (long passes can reset the driver).

use bytemuck::{Pod, Zeroable};

use super::pipelines::{HDR_FORMAT, Lazy, Maker};
use super::reuse::Lease;
use crate::scene::environment::PostEffect;

/// The most texels a blur's sigma spans on its level: 2 · ceil(3.5 · 4) + 1 = 29 taps a pass.
const MAX_SIGMA: f32 = 4.0;

/// Studio's capture viewport height, where the effects' sizes were measured.
const REFERENCE_HEIGHT: f32 = 1116.0;

/// BlurEffect's kernels, [the most sigma (texels of the quarter-size picture) it serves, its radius]: read in a
/// Roblox client's targets, its Gaussian cut there (0.94 to 2; 1.18, 1.25, 1.33, 1.41 to 4; 1.88-2.92 to 6; 3.76,
/// 4.0, 4.7 to 10; 5.65-9.3 to 14)
const BLUR_RADII: [(f32, u32); 4] = [(1.0, 2), (1.5, 4), (3.0, 6), (5.0, 10)];
const BLUR_RADIUS_LARGEST: u32 = 14;

/// DepthOfFieldEffect's largest disc: its radius in render pixels at 1116 px (the client's far disc reaches half its
/// light 8.72 texels of its half-size level out at share 1 and FarIntensity 1, the radius going as share² ·
/// FarIntensity: 5.43 / 6.59 / 7.89 / 8.23 / 8.43 texels at shares 0.80 / 0.88 / 0.96 / 0.98 / 0.99, 5.83 / 3.84 /
/// 2.26 at 0.96 and FarIntensity 0.75 / 0.5 / 0.25).
const DOF_RADIUS: f32 = 17.44;
/// The Gaussian (texels of the field's level) its disc is smoothed by: the client's small blurs before and after it.
const DOF_SMOOTHING: f32 = 1.0;
/// The near disc's radius in texels of its level, whatever the share and the picture's size: of a quarter-size level
/// for a NearIntensity over 0.25 (the client's isolated dots reach half their light 8.3-9.9 px out at NearIntensity
/// 0.5 and 1 alike, at shares 0 to 1, at 1644 x 1116 and at 2466 x 1674 alike), of a half-size one for 0.25 (3.2-3.5
/// px). The far disc grows with the picture (15.8 px at 1116 px, 23.7 at 1674).
const DOF_NEAR_RADIUS: [f32; 2] = [2.25, 1.7];

/// SunRaysEffect in open sky: what it adds per unit Intensity by the angle from the sun
/// ([`SUN_RAYS_ANGLES`] degrees), relative to Spread 1 at 6 degrees, per Spread (post-sunrays-sky,
/// post-sunrays-time: the sun hidden or shown, over black, white and the default skies, at 25, 50
/// and 90 degree views alike; tools/analysis/post_fit.py). Past 40 degrees (61 at Spread 1) a power
/// law of the last measured ten. Several effects: their Intensities add, the strongest one's Spread.
const SUN_RAYS_ANGLES: [f32; 22] = [0.0, 2.0, 4.0, 6.0, 8.0, 10.0, 12.0, 14.0, 16.0, 18.0, 20.0, 25.0, 30.0, 35.0, 40.0, 50.0, 60.0, 70.0, 80.0, 90.0, 120.0, 180.0];
const SUN_RAYS_PROFILE: [(f32, [f32; 22]); 8] = [
	(0.0, [2.045, 2.045, 2.072, 2.085, 1.666, 1.162, 0.735, 0.4643, 0.31, 0.217, 0.1579, 0.07991, 0.04542, 0.02832, 0.02118, 0.01108, 0.006528, 0.004173, 0.002832, 0.002012, 0.0008728, 0.000269]),
	(0.05, [5.608, 5.608, 5.882, 6.017, 4.731, 3.287, 2.082, 1.339, 0.9054, 0.6424, 0.4687, 0.2474, 0.1416, 0.1059, 0.07039, 0.03786, 0.02281, 0.01486, 0.01026, 0.007393, 0.003324, 0.001077]),
	(0.1, [10.22, 10.22, 10.15, 9.476, 7.263, 4.892, 3.094, 2.038, 1.4, 0.9976, 0.7297, 0.3712, 0.208, 0.1272, 0.08382, 0.041, 0.02286, 0.01395, 0.009093, 0.006235, 0.00248, 0.0006764]),
	(0.15, [13.69, 13.69, 13.82, 12.25, 8.574, 5.556, 3.673, 2.534, 1.797, 1.319, 0.9868, 0.5267, 0.3059, 0.1946, 0.1416, 0.07441, 0.04399, 0.02821, 0.01919, 0.01367, 0.005963, 0.001853]),
	(0.25, [12.91, 12.91, 12.72, 9.647, 7.31, 5.324, 3.927, 2.915, 2.193, 1.672, 1.297, 0.7292, 0.4335, 0.2749, 0.1886, 0.09724, 0.05661, 0.03583, 0.0241, 0.01699, 0.007236, 0.002172]),
	(0.5, [4.291, 4.291, 4.119, 3.838, 3.429, 3.003, 2.596, 2.234, 1.904, 1.62, 1.376, 0.9256, 0.6297, 0.4371, 0.3171, 0.1835, 0.1174, 0.08046, 0.058, 0.04346, 0.02147, 0.007949]),
	(0.75, [1.84, 1.84, 1.863, 1.824, 1.717, 1.615, 1.5, 1.388, 1.274, 1.163, 1.056, 0.8184, 0.6275, 0.4792, 0.3724, 0.246, 0.1753, 0.1317, 0.1027, 0.08253, 0.04836, 0.02276]),
	(1.0, [1.029, 1.024, 1.013, 1.012, 0.9848, 0.9555, 0.9183, 0.8777, 0.8362, 0.7923, 0.7466, 0.6371, 0.5339, 0.4414, 0.3639, 0.2359, 0.1529, 0.1067, 0.07738, 0.0583, 0.02919, 0.01101]),
];

/// SunRaysEffect's colour (radiance per unit Intensity at the profile's 1) follows the sun's elevation
/// alone (post-sunrays-clock: the same at 16:00 40 degrees south as at 17:00 on the equator; nothing
/// from Brightness, ColorShift_Top, the Atmosphere, the sky or the sun's texture and size): blue-grey
/// above 23.5 degrees, orange below 14.3, between the two linear in √ space; from 5.75 degrees down to
/// the horizon it fades linearly to nothing; no rays from the moon.
const SUN_RAYS_DAY: [f32; 3] = [6.17, 7.05, 10.78];
const SUN_RAYS_LOW: [f32; 3] = [11.01, 4.25, 0.0];
const SUN_RAYS_LOW_BELOW: f32 = 14.3;
const SUN_RAYS_DAY_ABOVE: f32 = 23.5;
const SUN_RAYS_FADE_BELOW: f32 = 5.75;

/// A sun away from the view's axis gives weaker rays and bends their profile (a Roblox client,
/// fixtures/post-effects.luau "rays": the sun at 15 to 55 degrees off the axis, on the view and past its
/// edges, at Spreads 0, 0.1, 0.25 and 1, through 50 and 90 degree fields of view). Beside the sun the rays
/// are the open-sky profile times the cosine of the sun's angle from the axis, whatever the field of view
/// (0.966 / 0.927 / 0.866 / 0.742 at 15 / 22 / 30 / 42 degrees); towards the view's centre the profile
/// reads a smaller angle and away from it a larger one, θ (1 - SUN_RAYS_TOWARD α θ cos φ) with α the
/// sun's angle from the axis, θ the pixel's from the sun (radians) and φ the angle on the view between
/// the way to the pixel and the way to the centre from the sun (sun_rays.wgsl): 30 degrees off the axis a
/// Spread 1 wash is 1.12 times as strong 55 degrees towards the centre as beside the sun. A sun past the
/// view's edge loses SUN_RAYS_OFF_VIEW of its rays a half height it lies outside. Mean |log| error of the
/// rays against the client's over the in-view suns: Spread 1 0.004-0.112 → 0.004-0.009, Spread 0.25
/// 0.013-0.212 → 0.013-0.052, Spread 0.1 0.025-0.260 → 0.025-0.098 (r-object faded by exp(-0.09 r²) with r
/// the sun's distance from the centre in half heights, right at 50 degrees beside the sun alone).
const SUN_RAYS_TOWARD: f32 = 0.221;
const SUN_RAYS_OFF_VIEW: f32 = 0.285;

#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
struct PostUniform {
	blur: [f32; 4],
	focus: [f32; 4],
	lens: [f32; 4],
	texels: [f32; 4],
}

/// shaders/sun_rays.wgsl's uniform: `sun.w` the sun's angle from the view's axis (radians), `color.w`
/// the view's aspect, `screen.z` the rays' fade, `screen.w` SUN_RAYS_TOWARD.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct SunRaysUniform {
	rays: [[f32; 4]; 4],
	sun: [f32; 4],
	screen: [f32; 4],
	color: [f32; 4],
	angles: [[f32; 4]; 6],
	profile: [[f32; 4]; 6],
}

/// The post effects' passes ([`PostPipelines::pipeline`]).
#[derive(Clone, Copy, Debug)]
enum Pass {
	Down,
	Blur,
	/// DepthOfFieldEffect: the scene at its level with each texel's share, the disc, and back over the sharp scene
	DofDown,
	DofBokeh,
	DofResolve,
	/// A premultiplied layer (the level binding) over the source
	Over,
	/// Up to three premultiplied late layers over the source in one pass (`level_mid`, `level_wide`, `level_near`)
	OverBatch,
	/// BlurEffect: the scene at a quarter of its size, and back with the blurred level laid over it
	BlurDown,
	BlurOut,
	SunRays,
}

/// Hardware compute fast paths matching [`Pass`] bit-for-bit (`shaders/post_compute.wgsl`).
#[derive(Clone, Copy, Debug)]
enum ComputePass {
	DofDown2,
	DofDown4,
	DofBokeh,
	BlurHvSmall,
	BlurH,
	BlurV,
}

pub struct PostPipelines {
	maker: Maker,
	layout: wgpu::BindGroupLayout,
	pipeline_layout: wgpu::PipelineLayout,
	compute: bool,
	compute_layout: wgpu::BindGroupLayout,
	compute_pipeline_layout: wgpu::PipelineLayout,
	common: &'static str,
	fullscreen: &'static str,
	/// The effects' module (post.wgsl) and SunRaysEffect's (sun_rays.wgsl), each read the first time a
	/// pass of its is made
	modules: [std::sync::OnceLock<wgpu::ShaderModule>; 2],
	compute_module: std::sync::OnceLock<wgpu::ShaderModule>,
	/// Each [`Pass`]'s pipeline, made the first time an effect draws with it
	pipelines: [std::sync::OnceLock<wgpu::RenderPipeline>; 10],
	compute_pipelines: [std::sync::OnceLock<wgpu::ComputePipeline>; 6],
	sampler: wgpu::Sampler,
}

impl PostPipelines {
	/// The layout the effects' passes bind by and their sampler: no pipeline yet
	/// ([`PostPipelines::pipeline`]). `compute` enables shared-memory compute fast paths on hardware GPUs.
	pub fn new(maker: Maker, common: &'static str, fullscreen: &'static str, compute: bool) -> Self {
		let device = &maker.device;
		let float = wgpu::TextureSampleType::Float { filterable: true };
		let texture = |binding: u32, sample_type: wgpu::TextureSampleType| wgpu::BindGroupLayoutEntry {
			binding,
			visibility: wgpu::ShaderStages::FRAGMENT,
			ty: wgpu::BindingType::Texture { sample_type, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
			count: None,
		};
		let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
			label: Some("post"),
			entries: &[
				texture(0, float),
				wgpu::BindGroupLayoutEntry {
					binding: 1,
					visibility: wgpu::ShaderStages::FRAGMENT,
					ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
					count: None,
				},
				wgpu::BindGroupLayoutEntry { binding: 2, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
				texture(3, float),
				texture(4, float),
				texture(5, wgpu::TextureSampleType::Depth),
				texture(6, float),
			],
		});
		let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("post"), bind_group_layouts: &[&layout], push_constant_ranges: &[] });
		let compute_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
			label: Some("post compute"),
			entries: &[
				wgpu::BindGroupLayoutEntry {
					binding: 0,
					visibility: wgpu::ShaderStages::COMPUTE,
					ty: wgpu::BindingType::Texture { sample_type: float, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
					count: None,
				},
				wgpu::BindGroupLayoutEntry {
					binding: 1,
					visibility: wgpu::ShaderStages::COMPUTE,
					ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
					count: None,
				},
				wgpu::BindGroupLayoutEntry { binding: 2, visibility: wgpu::ShaderStages::COMPUTE, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
				wgpu::BindGroupLayoutEntry {
					binding: 3,
					visibility: wgpu::ShaderStages::COMPUTE,
					ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Depth, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
					count: None,
				},
				wgpu::BindGroupLayoutEntry {
					binding: 4,
					visibility: wgpu::ShaderStages::COMPUTE,
					ty: wgpu::BindingType::StorageTexture { access: wgpu::StorageTextureAccess::WriteOnly, format: HDR_FORMAT, view_dimension: wgpu::TextureViewDimension::D2 },
					count: None,
				},
			],
		});
		let compute_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("post compute"), bind_group_layouts: &[&compute_layout], push_constant_ranges: &[] });
		let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
			label: Some("post"),
			mag_filter: wgpu::FilterMode::Linear,
			min_filter: wgpu::FilterMode::Linear,
			..Default::default()
		});
		Self {
			layout,
			pipeline_layout,
			compute,
			compute_layout,
			compute_pipeline_layout,
			common,
			fullscreen,
			modules: Default::default(),
			compute_module: Default::default(),
			pipelines: Default::default(),
			compute_pipelines: Default::default(),
			sampler,
			maker,
		}
	}

	/// Pre-compiles the blur pipelines commonly needed on the first live frame.
	pub(super) fn prewarm_live(&self) {
		let _ = self.pipeline(Pass::BlurDown);
		let _ = self.pipeline(Pass::BlurOut);
		if self.compute {
			let _ = self.compute_pipeline(ComputePass::BlurH);
			let _ = self.compute_pipeline(ComputePass::BlurV);
		} else {
			let _ = self.pipeline(Pass::Blur);
		}
	}

	fn pipeline(&self, pass: Pass) -> &wgpu::RenderPipeline {
		self.maker.once(&self.pipelines[pass as usize], &pass, || {
			let device = &self.maker.device;
			let rays = matches!(pass, Pass::SunRays);
			let module = self.modules[rays as usize].get_or_init(|| {
				let (label, source) = if rays {
					("sun rays", format!("{}\n{}", super::pipelines::shader_source("fullscreen.wgsl", self.fullscreen), super::pipelines::shader_source("sun_rays.wgsl", include_str!("../../shaders/sun_rays.wgsl"))))
				} else {
					("post", format!("{}\n{}\n{}", super::pipelines::shader_source("common.wgsl", self.common), super::pipelines::shader_source("fullscreen.wgsl", self.fullscreen), super::pipelines::shader_source("post.wgsl", include_str!("../../shaders/post.wgsl"))))
				};
				device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(label), source: wgpu::ShaderSource::Wgsl(source.into()) })
			});
			let entry = match pass {
				Pass::Down => "fs_post_down",
				Pass::Blur => "fs_post_blur",
				Pass::DofDown => "fs_dof_down",
				Pass::DofBokeh => "fs_dof_bokeh",
				Pass::DofResolve => "fs_dof_resolve",
				Pass::Over => "fs_post_over",
				Pass::OverBatch => "fs_post_over_batch",
				Pass::BlurDown => "fs_post_blur_down",
				Pass::BlurOut => "fs_post_blur_out",
				Pass::SunRays => "fs_sun_rays",
			};
			device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
				label: Some(entry),
				layout: Some(&self.pipeline_layout),
				vertex: wgpu::VertexState { module, entry_point: Some("vs_fullscreen"), buffers: &[], compilation_options: Default::default() },
				primitive: Default::default(),
				depth_stencil: None,
				multisample: Default::default(),
				fragment: Some(wgpu::FragmentState {
					module,
					entry_point: Some(entry),
					targets: &[Some(wgpu::ColorTargetState { format: HDR_FORMAT, blend: None, write_mask: wgpu::ColorWrites::ALL })],
					compilation_options: Default::default(),
				}),
				multiview: None,
				cache: self.maker.cache.as_ref(),
			})
		})
	}

	fn compute_pipeline(&self, pass: ComputePass) -> &wgpu::ComputePipeline {
		self.maker.once(&self.compute_pipelines[pass as usize], &pass, || {
			let device = &self.maker.device;
			let module = self.compute_module.get_or_init(|| {
				let source = super::pipelines::shader_source("post_compute.wgsl", include_str!("../../shaders/post_compute.wgsl"));
				device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("post compute"), source: wgpu::ShaderSource::Wgsl(source) })
			});
			let entry = match pass {
				ComputePass::DofDown2 => "cs_dof_down_2",
				ComputePass::DofDown4 => "cs_dof_down_4",
				ComputePass::DofBokeh => "cs_dof_bokeh",
				ComputePass::BlurHvSmall => "cs_post_blur_hv_small",
				ComputePass::BlurH => "cs_post_blur_h",
				ComputePass::BlurV => "cs_post_blur_v",
			};
			device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
				label: Some(entry),
				layout: Some(&self.compute_pipeline_layout),
				module,
				entry_point: Some(entry),
				compilation_options: Default::default(),
				cache: self.maker.cache.as_ref(),
			})
		})
	}
}

/// The scene's SunRaysEffects as one: (Intensity, Spread), None without any.
pub fn sun_rays(effects: &[PostEffect]) -> Option<(f32, f32)> {
	let mut intensity = 0.0f32;
	let mut strongest = (0.0f32, 1.0f32);
	for effect in effects {
		if let PostEffect::SunRays { intensity: own, spread } = effect {
			intensity += own.max(0.0);
			if *own > strongest.0 {
				strongest = (*own, *spread);
			}
		}
	}
	(intensity > 0.0).then_some((intensity, strongest.1.clamp(0.0, 1.0)))
}

/// The open-sky profile at `spread`, between the measured Spreads.
fn sun_rays_profile(spread: f32) -> [f32; 22] {
	let mut profile = SUN_RAYS_PROFILE[SUN_RAYS_PROFILE.len() - 1].1;
	for pair in SUN_RAYS_PROFILE.windows(2) {
		let ((s0, p0), (s1, p1)) = (pair[0], pair[1]);
		if spread <= s1 {
			let t = ((spread - s0) / (s1 - s0)).clamp(0.0, 1.0);
			profile = std::array::from_fn(|index| p0[index] + (p1[index] - p0[index]) * t);
			break;
		}
	}
	profile
}

/// The rays' colour per unit Intensity with the sun `elevation` degrees up.
fn sun_rays_color(elevation: f32) -> glam::Vec3 {
	if elevation <= 0.0 {
		return glam::Vec3::ZERO;
	}
	let day = glam::Vec3::from(SUN_RAYS_DAY).map(f32::sqrt);
	let low = glam::Vec3::from(SUN_RAYS_LOW).map(f32::sqrt);
	let shown = low.lerp(day, ((elevation - SUN_RAYS_LOW_BELOW) / (SUN_RAYS_DAY_ABOVE - SUN_RAYS_LOW_BELOW)).clamp(0.0, 1.0));
	shown * shown * (elevation / SUN_RAYS_FADE_BELOW).min(1.0)
}

/// SunRaysEffect's uniform for a view, None when it adds nothing (the sun down or behind the camera).
/// `view_proj` is the camera's, `rays` its [`crate::render::camera::Camera::ray_unprojection`],
/// `aspect` width / height.
pub fn sun_rays_uniform((intensity, spread): (f32, f32), sun: glam::Vec3, view_proj: glam::Mat4, rays: glam::Mat4, aspect: f32) -> Option<SunRaysUniform> {
	let color = sun_rays_color(sun.y.clamp(-1.0, 1.0).asin().to_degrees()) * intensity;
	let clip = view_proj * sun.extend(0.0);
	if color.max_element() <= 0.0 || clip.w <= 1e-6 {
		return None;
	}
	let ndc = glam::Vec2::new(clip.x, clip.y) / clip.w;
	// clip.w is the sun's share along the view's axis: the cosine of its angle from it
	let cos_alpha = clip.w.min(1.0);
	// how far the sun lies past the view's edges, in half heights
	let outside = glam::Vec2::new((ndc.x.abs() - 1.0).max(0.0) * aspect, (ndc.y.abs() - 1.0).max(0.0)).length();
	let fade = cos_alpha * (1.0 - SUN_RAYS_OFF_VIEW * outside).max(0.0);
	if fade <= 0.0 {
		return None;
	}
	let profile = sun_rays_profile(spread);
	// 22 values in 6 vec4s, the last two repeating the last
	let rows = |values: &[f32; 22]| std::array::from_fn(|row| std::array::from_fn(|column| values[(row * 4 + column).min(21)]));
	Some(SunRaysUniform {
		rays: rays.to_cols_array_2d(),
		sun: sun.extend(cos_alpha.acos()).to_array(),
		screen: [ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5, fade, SUN_RAYS_TOWARD],
		color: color.extend(aspect).to_array(),
		angles: rows(&SUN_RAYS_ANGLES),
		profile: rows(&profile),
	})
}

/// What a BlurEffect does to a view: the scene's √x at a quarter of the picture's size through a Gaussian of
/// `sigma` of its texels, cut at `radius`, laid over the sharp picture by `share` in radiance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Blur {
	pub sigma: f32,
	pub radius: u32,
	pub share: f32,
}

/// The scene's BlurEffect for a picture of `width` x `height` pixels (the largest Size of the scene's
/// BlurEffects: two of Size 8 blur as one, post-blur "two"), None without one. Read in a Roblox client (0.747,
/// quality 21) from what its passes write (Sizes 1-56 at 1644 x 1116, 2-56 at 800 x 450 and 2560 x 1440): sigma
/// is Size / 8 quarter-size texels, Sizes under 8 as 8, in a picture as large as 1920 x 1080 (by the root of its
/// area; 0.1176 Size at 1644 x 1116, 0.0521 at 800 x 450, 0.1667 at 2560 x 1440, this gives 0.1176, 0.0521 and
/// 0.1667), and the blurred picture's share Size / 12, at most 1 (0.083, 0.167, 0.250, 0.334, 0.500 and 0.666 at
/// 1, 2, 3, 4, 6 and 8).
pub fn blur(effects: &[PostEffect], (width, height): (u32, u32)) -> Option<Blur> {
	let size = effects.iter().filter_map(|effect| if let PostEffect::Blur { size } = effect { Some(*size) } else { None }).reduce(f32::max)?.clamp(0.0, 56.0);
	let sigma = size.max(8.0) / 8.0 * (width.max(1) as f32 * height.max(1) as f32).sqrt() / 1440.0;
	let radius = BLUR_RADII.iter().find(|(most, _)| sigma <= *most).map_or(BLUR_RADIUS_LARGEST, |(_, radius)| *radius);
	(size > 0.0).then(|| Blur { sigma, radius, share: (size / 12.0).min(1.0) })
}

/// The steps what blends takes its far blur in (render::mod: one layer each that a frame uses).
pub const FAR_STEPS: u32 = 6;

/// The far blur at a distance from the camera as a share of the largest disc, as post.wgsl's dof_share and
/// dof_radius have it for the opaque scene (focus: FocusDistance, InFocusRadius, FarIntensity, NearIntensity): the
/// client's share (min(L, 500) - (FocusDistance + InFocusRadius + 0.5)) / min(L, 500), squared, times FarIntensity.
pub fn far_blur_share(focus: [f32; 4], distance: f32) -> f32 {
	let reach = distance.clamp(1e-3, 500.0);
	let share = ((reach - (focus[0] + focus[1] + 0.5)) / reach).clamp(0.0, 1.0);
	share * share * focus[2]
}

/// The scene's DepthOfFieldEffect (the first one).
pub fn depth_of_field(effects: &[PostEffect]) -> Option<[f32; 4]> {
	effects.iter().find_map(|effect| match effect {
		PostEffect::DepthOfField { far_intensity, focus_distance, in_focus_radius, near_intensity } => Some([*focus_distance, in_focus_radius.max(0.0), far_intensity.clamp(0.0, 1.0), near_intensity.clamp(0.0, 1.0)]),
		_ => None,
	})
}

/// One render or compute pass recorded into [`PostPasses`].
enum EncodedPass<'a> {
	Render { group: wgpu::BindGroup, pipeline: &'a wgpu::RenderPipeline, target: usize },
	Compute { group: wgpu::BindGroup, pipeline: &'a wgpu::ComputePipeline, workgroups: [u32; 3] },
}

/// Render targets and passes of the post effects, encoded in order.
pub struct PostPasses<'a> {
	/// Made by the first effect a view draws ([`Lazy`])
	pipelines: &'a Lazy<PostPipelines>,
	views: Vec<wgpu::TextureView>,
	passes: Vec<EncodedPass<'a>>,
}

impl<'a> PostPasses<'a> {
	pub fn new(pipelines: &'a Lazy<PostPipelines>) -> Self {
		Self { pipelines, views: Vec::new(), passes: Vec::new() }
	}

	fn target(&mut self, lease: &Lease, label: &str, (width, height): (u32, u32), format: wgpu::TextureFormat) -> usize {
		self.target_with(lease, label, (width, height), format, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING)
	}

	fn target_storage(&mut self, lease: &Lease, label: &str, (width, height): (u32, u32), format: wgpu::TextureFormat) -> usize {
		self.target_with(lease, label, (width, height), format, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING)
	}

	fn target_with(&mut self, lease: &Lease, label: &str, (width, height): (u32, u32), format: wgpu::TextureFormat, usage: wgpu::TextureUsages) -> usize {
		let view = lease.scratch_view(&wgpu::TextureDescriptor {
			label: Some(label),
			size: wgpu::Extent3d { width: width.max(1), height: height.max(1), depth_or_array_layers: 1 },
			mip_level_count: 1,
			sample_count: 1,
			dimension: wgpu::TextureDimension::D2,
			format,
			usage,
			view_formats: &[],
		});
		self.views.push(view);
		self.views.len() - 1
	}

	pub fn view(&self, index: usize) -> &wgpu::TextureView {
		&self.views[index]
	}

	#[allow(clippy::too_many_arguments)]
	fn pass(&mut self, lease: &Lease, pipeline: &'a wgpu::RenderPipeline, source: &wgpu::TextureView, uniform: PostUniform, mid: &wgpu::TextureView, wide: &wgpu::TextureView, depth: &wgpu::TextureView, target: usize) {
		self.pass_near(lease, pipeline, source, uniform, [mid, wide, mid], depth, target);
	}

	/// [`Self::pass`] with the near level too: `levels` = middle, widest, near.
	#[allow(clippy::too_many_arguments)]
	fn pass_near(&mut self, lease: &Lease, pipeline: &'a wgpu::RenderPipeline, source: &wgpu::TextureView, uniform: PostUniform, levels: [&wgpu::TextureView; 3], depth: &wgpu::TextureView, target: usize) {
		let [mid, wide, near] = levels;
		let buffer = lease.buffer("post params", wgpu::BufferUsages::UNIFORM, bytemuck::bytes_of(&uniform));
		let group = lease.device().create_bind_group(&wgpu::BindGroupDescriptor {
			label: Some("post"),
			layout: &self.pipelines.layout,
			entries: &[
				wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(source) },
				wgpu::BindGroupEntry { binding: 1, resource: buffer.as_entire_binding() },
				wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.pipelines.sampler) },
				wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(mid) },
				wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(wide) },
				wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(depth) },
				wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::TextureView(near) },
			],
		});
		self.passes.push(EncodedPass::Render { group, pipeline, target });
	}

	#[allow(clippy::too_many_arguments)]
	fn compute_pass(&mut self, lease: &Lease, pass: ComputePass, source: &wgpu::TextureView, uniform: PostUniform, depth: &wgpu::TextureView, target: usize, workgroups: [u32; 3]) {
		let buffer = lease.buffer("post compute params", wgpu::BufferUsages::UNIFORM, bytemuck::bytes_of(&uniform));
		let out = &self.views[target];
		let group = lease.device().create_bind_group(&wgpu::BindGroupDescriptor {
			label: Some("post compute"),
			layout: &self.pipelines.compute_layout,
			entries: &[
				wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(source) },
				wgpu::BindGroupEntry { binding: 1, resource: buffer.as_entire_binding() },
				wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.pipelines.sampler) },
				wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(depth) },
				wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(out) },
			],
		});
		self.passes.push(EncodedPass::Compute { group, pipeline: self.pipelines.compute_pipeline(pass), workgroups });
	}

	/// Separable horizontal + vertical Gaussian blur of `source` (`size` texels): fused single-pass
	/// shared-memory compute for small radii (`radius <= 3`), two-pass 1D shared-memory compute for
	/// wider radii (`4..=14`) on hardware GPUs, two fragment passes otherwise.
	#[allow(clippy::too_many_arguments)]
	fn blur_hv(&mut self, lease: &Lease, source: &wgpu::TextureView, size: (u32, u32), sigma: f32, radius: u32, filler: &wgpu::TextureView, depth: &wgpu::TextureView, label: &str) -> usize {
		if self.pipelines.compute && radius <= BLUR_RADIUS_LARGEST {
			let uniform = PostUniform { blur: [sigma, 0.0, radius as f32, 0.0], ..Default::default() };
			if radius <= 3 {
				let target = self.target_storage(lease, label, size, HDR_FORMAT);
				self.compute_pass(lease, ComputePass::BlurHvSmall, source, uniform, depth, target, [size.0.div_ceil(16), size.1.div_ceil(16), 1]);
				return target;
			}
			let horizontal = self.target_storage(lease, label, size, HDR_FORMAT);
			self.compute_pass(lease, ComputePass::BlurH, source, uniform, depth, horizontal, [size.0.div_ceil(128), size.1, 1]);
			let vertical = self.target_storage(lease, label, size, HDR_FORMAT);
			let input = self.views[horizontal].clone();
			self.compute_pass(lease, ComputePass::BlurV, &input, uniform, depth, vertical, [size.0.div_ceil(16), size.1.div_ceil(32), 1]);
			return vertical;
		}
		let horizontal = self.target(lease, label, size, HDR_FORMAT);
		self.pass(lease, self.pipelines.pipeline(Pass::Blur), source, PostUniform { blur: [sigma, 0.0, radius as f32, 0.0], ..Default::default() }, filler, filler, depth, horizontal);
		let vertical = self.target(lease, label, size, HDR_FORMAT);
		let input = self.views[horizontal].clone();
		self.pass(lease, self.pipelines.pipeline(Pass::Blur), &input, PostUniform { blur: [sigma, 1.0, radius as f32, 0.0], ..Default::default() }, filler, filler, depth, vertical);
		vertical
	}

	/// A Gaussian of `sigma` texels of `source` (`size` texels), boxed down while sigma exceeds
	/// MAX_SIGMA; returns the blurred level and its texel size in source texels.
	#[allow(clippy::too_many_arguments)]
	fn gaussian(&mut self, lease: &Lease, source: &wgpu::TextureView, size: (u32, u32), sigma: f32, filler: &wgpu::TextureView, depth: &wgpu::TextureView, label: &str) -> (usize, f32) {
		let mut level = source.clone();
		let mut level_size = size;
		let mut texels = 1.0f32;
		while sigma / texels > MAX_SIGMA && level_size.0.min(level_size.1) > 8 {
			let next = (level_size.0.div_ceil(2), level_size.1.div_ceil(2));
			let target = self.target(lease, label, next, HDR_FORMAT);
			self.pass(lease, self.pipelines.pipeline(Pass::Down), &level, PostUniform::default(), filler, filler, depth, target);
			level = self.views[target].clone();
			level_size = next;
			texels *= 2.0;
		}
		// the boxes and the bilinear read back of a coarser level blur already: their variance comes off
		let upsampling = if texels > 1.0 { texels * texels / 6.0 } else { 0.0 };
		let remaining = ((sigma * sigma - (texels * texels - 1.0) / 12.0 - upsampling).max(0.0)).sqrt() / texels;
		let radius = (remaining * 3.5).ceil() as u32;
		let vertical = self.blur_hv(lease, &level, level_size, remaining.max(0.3), radius, filler, depth, label);
		(vertical, texels)
	}

	/// BlurEffect on `color` (the scene's premultiplied √x, `size` render pixels, `supersample` a picture
	/// pixel's side; `cap` the most its channels hold) with the `glow` over it (the bloom's first level and what
	/// its light is of the scene's), into a new target of the same kind without the glow's own share; returns its
	/// index.
	#[allow(clippy::too_many_arguments)]
	pub fn blur(&mut self, lease: &Lease, color: &wgpu::TextureView, size: (u32, u32), supersample: u32, blur: Blur, cap: f32, glow: (&wgpu::TextureView, f32), filler: &wgpu::TextureView, depth: &wgpu::TextureView) -> usize {
		let quarter = ((size.0 / supersample / 4).max(1), (size.1 / supersample / 4).max(1));
		let small = self.target(lease, "blur quarter", quarter, HDR_FORMAT);
		self.pass(lease, self.pipelines.pipeline(Pass::BlurDown), color, PostUniform { blur: [cap, glow.1, 0.0, 0.0], texels: [supersample as f32, 0.0, 0.0, 0.0], ..Default::default() }, color, glow.0, depth, small);
		let small_view = self.views[small].clone();
		let level = self.blur_hv(lease, &small_view, quarter, blur.sigma, blur.radius, filler, depth, "blur level");
		let blurred = self.views[level].clone();
		let output = self.target(lease, "blurred", size, HDR_FORMAT);
		self.pass(lease, self.pipelines.pipeline(Pass::BlurOut), color, PostUniform { blur: [blur.share, 0.0, 0.0, 0.0], ..Default::default() }, &blurred, filler, depth, output);
		output
	}

	/// One side of the field (behind it, or before it with `near`) on the scene target `color` (premultiplied √x,
	/// `size` render pixels) by its `depth`, as the client draws it: the scene at a half of its size (a quarter for a
	/// NearIntensity over 0.25) with each texel's largest share, the disc, a Gaussian of a texel, and the level over
	/// the sharp scene by saturate(1.5 share)² of each pixel's own share; into a new target of the same kind, its
	/// index.
	#[allow(clippy::too_many_arguments)]
	fn field(&mut self, lease: &Lease, color: &wgpu::TextureView, depth: &wgpu::TextureView, size: (u32, u32), focus: [f32; 4], lens: [f32; 3], near: bool, filler: &wgpu::TextureView) -> usize {
		let intensity = if near { focus[3] } else { focus[2] };
		// the level's texel and the disc's radius in its texels (the far one's at share 1); under NearIntensity 0.25
		// the near disc is taken to shrink with it (not measured)
		let (factor, largest, radius): (u32, f32, f32) = match (near, intensity > 0.25) {
			(false, _) => {
				let largest = DOF_RADIUS * size.1 as f32 / REFERENCE_HEIGHT / 2.0;
				(2, largest, largest * intensity)
			}
			(true, true) => (4, DOF_NEAR_RADIUS[0], DOF_NEAR_RADIUS[0]),
			(true, false) => (2, DOF_NEAR_RADIUS[1] * intensity / 0.25, DOF_NEAR_RADIUS[1] * intensity / 0.25),
		};
		let level = (size.0.div_ceil(factor), size.1.div_ceil(factor));
		// rings at most 1.5 texels apart
		let rings = (radius / 1.5).ceil().clamp(1.0, 16.0);
		let uniform = PostUniform { blur: [near as u32 as f32, intensity, rings, 0.0], focus, lens: [lens[0], lens[1], lens[2], largest], texels: [factor as f32, 0.0, 0.0, 0.0] };
		let disc_index = if self.pipelines.compute {
			let down = self.target_storage(lease, "dof level", level, HDR_FORMAT);
			let (down_pass, down_wg) = if factor == 2 {
				(ComputePass::DofDown2, [level.0.div_ceil(16), level.1.div_ceil(8), 1])
			} else {
				(ComputePass::DofDown4, [level.0.div_ceil(8), level.1.div_ceil(4), 1])
			};
			self.compute_pass(lease, down_pass, color, uniform, depth, down, down_wg);
			let down_view = self.views[down].clone();
			let disc = self.target_storage(lease, "dof disc", level, HDR_FORMAT);
			self.compute_pass(lease, ComputePass::DofBokeh, &down_view, uniform, depth, disc, [level.0.div_ceil(16), level.1.div_ceil(16), 1]);
			disc
		} else {
			let down = self.target(lease, "dof level", level, HDR_FORMAT);
			self.pass(lease, self.pipelines.pipeline(Pass::DofDown), color, uniform, filler, filler, depth, down);
			let down_view = self.views[down].clone();
			let disc = self.target(lease, "dof disc", level, HDR_FORMAT);
			self.pass(lease, self.pipelines.pipeline(Pass::DofBokeh), &down_view, uniform, &down_view, filler, depth, disc);
			disc
		};
		let disc_view = self.views[disc_index].clone();
		let level_index = self.blur_hv(lease, &disc_view, level, DOF_SMOOTHING, 3, filler, depth, "dof disc");
		let blurred = self.views[level_index].clone();
		let output = self.target(lease, "dof", size, HDR_FORMAT);
		self.pass(lease, self.pipelines.pipeline(Pass::DofResolve), color, uniform, &blurred, filler, depth, output);
		output
	}

	/// DepthOfFieldEffect on `color` (the scene's premultiplied √x, opaque) by the opaque scene's `depth` seen from
	/// `camera`, into a new target of the same kind: the far side, then `late` (what blends: layers of the same kind
	/// over transparent black, each with its far blur as a share of the largest disc, farthest first) blurred by
	/// that share and laid over it in turn, then the near side over all of it; returns its index.
	#[allow(clippy::too_many_arguments)]
	pub fn depth_of_field(&mut self, lease: &Lease, color: &wgpu::TextureView, depth: &wgpu::TextureView, size: (u32, u32), focus: [f32; 4], camera: &super::camera::Camera, filler: &wgpu::TextureView, late: &[(f32, &wgpu::TextureView)]) -> usize {
		let lens = [camera.near, (camera.fov.to_radians() * 0.5).tan(), size.0 as f32 / size.1.max(1) as f32];
		let scale = size.1 as f32 / REFERENCE_HEIGHT;
		let mut current = None;
		if focus[2] > 0.0 {
			current = Some(self.field(lease, color, depth, size, focus, lens, false, filler));
		}
		let mut prepared_late: Vec<(wgpu::TextureView, f32)> = Vec::with_capacity(late.len());
		for (share, layer) in late {
			let (level, texels) = if *share > 0.0 {
				// a disc of a radius has a Gaussian's spread of half of it
				let (index, texels) = self.gaussian(lease, layer, size, share * DOF_RADIUS * 0.5 * scale, filler, depth, "late level");
				(self.views[index].clone(), texels)
			} else {
				((*layer).clone(), 1.0)
			};
			prepared_late.push((level, texels));
		}
		for chunk in prepared_late.chunks(3) {
			let below = current.map_or_else(|| color.clone(), |index| self.views[index].clone());
			let over = self.target(lease, "dof and what blends", size, HDR_FORMAT);
			if chunk.len() == 1 {
				self.pass(lease, self.pipelines.pipeline(Pass::Over), &below, PostUniform { texels: [chunk[0].1, 0.0, 0.0, 0.0], ..Default::default() }, &chunk[0].0, filler, depth, over);
			} else {
				let l0 = &chunk[0].0;
				let l1 = &chunk[1].0;
				let l2 = chunk.get(2).map_or(filler, |(v, _)| v);
				let t2 = chunk.get(2).map_or(0.0, |(_, t)| *t);
				self.pass_near(lease, self.pipelines.pipeline(Pass::OverBatch), &below, PostUniform { texels: [chunk[0].1, chunk[1].1, t2, 0.0], ..Default::default() }, [l0, l1, l2], depth, over);
			}
			current = Some(over);
		}
		if focus[3] > 0.0 && focus[0] - focus[1] > -0.5 {
			let below = current.map_or_else(|| color.clone(), |index| self.views[index].clone());
			current = Some(self.field(lease, &below, depth, size, focus, lens, true, filler));
		}
		current.unwrap_or_else(|| {
			// nothing to blur (both intensities 0, or the near edge behind the camera): the scene as it is
			self.views.push(color.clone());
			self.views.len() - 1
		})
	}

	/// SunRaysEffect: what the rays add to the scene's radiance, at a quarter of the view's `size`
	/// (`depth`: the opaque parts', single-sampled); returns its index.
	pub fn sun_rays(&mut self, lease: &Lease, uniform: &SunRaysUniform, depth: &wgpu::TextureView, size: (u32, u32), filler: &wgpu::TextureView) -> usize {
		let target = self.target(lease, "sun rays", (size.0.div_ceil(4), size.1.div_ceil(4)), HDR_FORMAT);
		let buffer = lease.buffer("sun rays params", wgpu::BufferUsages::UNIFORM, bytemuck::bytes_of(uniform));
		let group = lease.device().create_bind_group(&wgpu::BindGroupDescriptor {
			label: Some("sun rays"),
			layout: &self.pipelines.layout,
			entries: &[
				wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(filler) },
				wgpu::BindGroupEntry { binding: 1, resource: buffer.as_entire_binding() },
				wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.pipelines.sampler) },
				wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(filler) },
				wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(filler) },
				wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(depth) },
				wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::TextureView(filler) },
			],
		});
		self.passes.push(EncodedPass::Render { group, pipeline: self.pipelines.pipeline(Pass::SunRays), target });
		target
	}

	/// Encodes every pass in order.
	pub fn encode(&self, encoder: &mut wgpu::CommandEncoder, profile: &super::profile::Profile) {
		for step in &self.passes {
			match step {
				EncodedPass::Render { group, pipeline, target } => {
					let view = &self.views[*target];
					let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
						label: Some("post"),
						color_attachments: &[Some(wgpu::RenderPassColorAttachment {
							view,
							depth_slice: None,
							resolve_target: None,
							ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
						})],
						depth_stencil_attachment: None,
						timestamp_writes: profile.pass("post"),
						occlusion_query_set: None,
					});
					pass.set_pipeline(pipeline);
					pass.set_bind_group(0, group, &[]);
					pass.draw(0..3, 0..1);
				}
				EncodedPass::Compute { group, pipeline, workgroups } => {
					let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
						label: Some("post"),
						timestamp_writes: profile.compute_pass("post"),
					});
					pass.set_pipeline(pipeline);
					pass.set_bind_group(0, group, &[]);
					pass.dispatch_workgroups(workgroups[0], workgroups[1], workgroups[2]);
				}
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use glam::{Affine3A, Vec3};
	use rbx_dom_weak::InstanceBuilder;
	use rbx_dom_weak::types::{Color3, ColorSequence, ColorSequenceKeypoint, NumberSequence, NumberSequenceKeypoint, Variant};

	use super::super::camera::CameraSpec;
	use super::super::{Renderer, ViewRequest};
	use crate::scene::build::{ModelBuilder, PartSpec};
	use crate::scene::environment::PostEffect;

	#[test]
	fn far_blur_share_follows_the_field() {
		let cutscene = [85.0, 30.0, 0.79, 0.0];
		assert_eq!(super::far_blur_share(cutscene, 100.0), 0.0, "in focus");
		assert!(super::far_blur_share(cutscene, 160.0) < 0.15, "just past the field's far edge");
		let default = [0.05, 10.0, 0.75, 0.75];
		// distances past 500 studs blur as 500 does: ((500 - 10.55) / 500)² · 0.75
		assert!((super::far_blur_share(default, 1e6) - 0.7187).abs() < 1e-3, "the share at 500 studs, squared, times FarIntensity");
		assert_eq!(super::far_blur_share(default, 1e6), super::far_blur_share(default, 500.0));
		assert!(super::far_blur_share(default, 50.0) > super::far_blur_share(default, 20.0));
	}

	/// A white Beam 60 studs out before a black backdrop 600 out: Roblox's default field blurs it by its own
	/// depth, a near-only field leaves it sharp (the backdrop behind it is far) (post-depth-blended).
	#[test]
	fn what_blends_takes_the_far_blur_of_its_own_depth() {
		let state = std::env::temp_dir().join(format!("r-object-dof-blended-test-{}", std::process::id()));
		std::fs::create_dir_all(&state).unwrap();
		let gpu = crate::render::test_gpu();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(&state) });
		let renderer = Renderer::new(gpu, assets).expect("a renderer");
		let mut model = ModelBuilder::new("BlendedField");
		model.part(&PartSpec { name: "Backdrop".into(), cframe: Affine3A::from_translation(Vec3::new(0.0, 0.0, 600.0)), size: Vec3::new(2000.0, 2000.0, 1.0), color: [0, 0, 0], material: 288, ..Default::default() });
		let anchor = model.part(&PartSpec { name: "Anchor".into(), cframe: Affine3A::from_translation(Vec3::new(0.0, 0.0, 60.0)), size: Vec3::splat(0.2), transparency: 1.0, ..Default::default() });
		let half = Vec3::new(0.0, 2.0, 0.0);
		let a0 = model.child(anchor, InstanceBuilder::new("Attachment").with_property("CFrame", crate::scene::build::cframe(Affine3A::from_translation(-half))));
		let a1 = model.child(anchor, InstanceBuilder::new("Attachment").with_property("CFrame", crate::scene::build::cframe(Affine3A::from_translation(half))));
		let white = Color3::new(1.0, 1.0, 1.0);
		model.child(
			anchor,
			InstanceBuilder::new("Beam")
				.with_property("Attachment0", Variant::Ref(a0))
				.with_property("Attachment1", Variant::Ref(a1))
				.with_property("Color", ColorSequence { keypoints: vec![ColorSequenceKeypoint::new(0.0, white), ColorSequenceKeypoint::new(1.0, white)] })
				.with_property("Transparency", NumberSequence { keypoints: vec![NumberSequenceKeypoint::new(0.0, 0.0, 0.0), NumberSequenceKeypoint::new(1.0, 0.0, 0.0)] })
				.with_property("Width0", 4.0f32)
				.with_property("Width1", 4.0f32)
				.with_property("FaceCamera", true)
				.with_property("LightInfluence", 0.0f32)
				.with_property("TextureSpeed", 0.0f32),
		);
		let document = model.into_document();
		// at the height the field was measured at, so its largest blur is 6.6 px
		let (width, height) = (600usize, 1116usize);
		let request = ViewRequest { width: width as u32, height: height as u32, camera: CameraSpec::LookAt { eye: [0.0, 0.0, 0.0], target: [0.0, 0.0, 10.0], fov: 20.0 }, ..Default::default() };
		let draw = |effects: Vec<PostEffect>| {
			let mut scene = crate::scene::extract::extract(&document);
			scene.environment.effects = effects;
			let sky = renderer.prepare_environment(&scene);
			let (mut views, mut stats) = renderer.submit_frame(&scene, std::slice::from_ref(&request), sky, None, Default::default(), None, None).unwrap();
			views.pop().unwrap().finish(&mut stats).unwrap().rgba
		};
		// the pixels of the middle row on the beam's edges, between dark and the beam's own light
		let spill = |rgba: &[u8]| {
			let row = height / 2 * width * 4;
			(0..width).map(|x| rgba[row + x * 4]).filter(|value| (16..200).contains(value)).count()
		};
		let field = |far: f32, focus: f32, radius: f32, near: f32| vec![PostEffect::DepthOfField { far_intensity: far, focus_distance: focus, in_focus_radius: radius, near_intensity: near }];
		let sharp = spill(&draw(Vec::new()));
		let default = spill(&draw(field(0.75, 0.05, 10.0, 0.75)));
		let near = spill(&draw(field(0.0, 300.0, 10.0, 1.0)));
		assert!(default >= sharp + 12, "the default field blurs the beam's edges: {default} ramp pixels against {sharp}");
		assert!(near.abs_diff(sharp) <= 1, "a near-only field leaves it sharp before the far backdrop: {near} ramp pixels against {sharp}");
		drop(renderer);
		let _ = std::fs::remove_dir_all(&state);
	}

	/// What a client's passes show: the blur's sigma (texels of the quarter-size picture) and radius by Size and
	/// picture, and its share; several BlurEffects blur as the largest.
	#[test]
	fn a_blur_goes_by_its_size_and_the_pictures() {
		let of = |sizes: &[f32], picture: (u32, u32)| super::blur(&sizes.iter().map(|&size| PostEffect::Blur { size }).collect::<Vec<_>>(), picture);
		let picture = (1644, 1116);
		for (size, sigma, radius, share) in [(1.0f32, 0.94f32, 2u32, 0.083f32), (2.0, 0.94, 2, 0.167), (4.0, 0.94, 2, 0.334), (8.0, 0.94, 2, 0.666), (12.0, 1.41, 4, 1.0), (16.0, 1.88, 6, 1.0), (24.0, 2.82, 6, 1.0), (32.0, 3.76, 10, 1.0), (40.0, 4.7, 10, 1.0), (48.0, 5.65, 14, 1.0), (56.0, 6.58, 14, 1.0)] {
			let blur = of(&[size], picture).expect("a blur");
			assert!((blur.sigma - sigma).abs() < 0.01 && blur.radius == radius && (blur.share - share).abs() < 0.001, "Size {size}: {blur:?}");
		}
		assert!((of(&[24.0], (800, 450)).expect("a blur").sigma - 1.25).abs() < 0.01);
		assert!((of(&[24.0], (2560, 1440)).expect("a blur").sigma - 4.0).abs() < 0.01);
		assert_eq!(of(&[8.0, 24.0, 4.0], picture), of(&[24.0], picture));
		assert_eq!(of(&[200.0], picture), of(&[56.0], picture));
		assert_eq!(of(&[0.0], picture), None);
		assert_eq!(of(&[], picture), None);
	}
}
