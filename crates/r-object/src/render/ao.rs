//! Roblox's screen-space ambient occlusion (notes/render.md "Ambient occlusion"): the opaque parts' depths
//! and face normals taken with 4 samples a pixel and resolved to the farthest, halved, the occlusion of
//! each half-resolution pixel by a disk of 28 samples as a client's frames turn and move it and accumulate
//! it in a still view, blurred at half resolution, then each pixel's of the four results round it by their
//! distance and depth; the forward pass multiplies the flat ambient and the sky's diffuse light by its
//! square. Measured in a Roblox client (0.747, quality 21) from what its passes write, and checked on the
//! ao-* experiments and the parity close-ups (tools/analysis/ao_fit.py).

use bytemuck::{Pod, Zeroable};
use parking_lot::Mutex;
use wgpu::util::DeviceExt;

use super::camera::Camera;
use super::pipelines::{AO_FORMAT, AO_HALF_FORMAT, AO_NORMAL_FORMAT, AO_SURFACE_FORMAT, AO_SAMPLES, DEPTH_FORMAT, Key, Pipelines, Wanted};
use super::reuse::Lease;

/// The disk's rings lie this many half-resolution pixels apart, 7 of them from the middle: 18.3 half-resolution
/// (36.7 render) pixels at every distance and at every render size (read off the disk's 8-bit result over
/// one-pixel occluders at 1280 x 720, 1644 x 1116 and 2560 x 1440).
const STEP: f32 = 2.62;
/// The AO runs at about this many pixels tall (an integer fraction of the render), whatever the
/// render's size: every pixel of the capture's view; the disk keeps its size in the render's pixels.
const WORKING_HEIGHT: f32 = 1116.0;
/// A = max(0, 1 - STRENGTH mean(sine max(0, 1 - distance^2 / RANGE^2))) over a frame's 28 samples whose sine
/// over the pixel's plane passes SINE (below it a sample counts nothing), the pixel's own point BIAS of
/// device depth nearer the camera (z^2 / 10,000 studs: 0.04 at 20, 1 at 100).
const STRENGTH: f32 = 1.22;
const SINE: f32 = 0.18;
const RANGE: f32 = 4.0;
const BIAS: f32 = 1e-5;
/// The half-resolution results are blurred with those within REACH of their device depth (0.8 studs at 20, 5
/// at 50). A pixel takes the four round it by their distance over OWN + d, d the studs between its depth and
/// theirs (1e-6 of the 500 its depth is stored over), all of it over 1 + MISMATCH times d weighted the same.
const REACH: f32 = 2.1e-4;
const OWN: f32 = 5e-4;
const MISMATCH: f32 = 2.2;
/// How far the last pass and the blur reach: a result round the pixel's, two more round that.
const GATHER: f32 = 3.0;
/// The tiles a clip's kept occlusion is compared and made again in (ao.wgsl `HISTORY_TILE`)
const HISTORY_TILE: u32 = 16;
/// Where the disk's and the blur's list of tiles starts in a kept occlusion's lists (ao.wgsl `DISK_LIST`, words)
const DISK_LIST: u64 = 64;

/// The model's parameters: `R_OBJECT_TUNE_AO="step=2.62,strength=1.22,..."` (keys step, strength, sine, range,
/// bias, reach, mismatch, samples) overrides them; tools/analysis/ao_fit.py fits through it.
#[derive(Clone, Copy)]
struct Tune {
	step: f32,
	strength: f32,
	sine: f32,
	range: f32,
	bias: f32,
	reach: f32,
	mismatch: f32,
	/// the prepass's samples per pixel: AO_SAMPLES resolved to the farthest, or 1
	samples: f32,
}

fn tune() -> Tune {
	static TUNE: std::sync::OnceLock<Tune> = std::sync::OnceLock::new();
	*TUNE.get_or_init(|| {
		let mut tune = Tune { step: STEP, strength: STRENGTH, sine: SINE, range: RANGE, bias: BIAS, reach: REACH, mismatch: MISMATCH, samples: AO_SAMPLES as f32 };
		for pair in std::env::var("R_OBJECT_TUNE_AO").unwrap_or_default().split(',') {
			let Some((key, value)) = pair.split_once('=') else {
				continue;
			};
			let Ok(value) = value.trim().parse::<f32>() else {
				continue;
			};
			match key.trim() {
				"step" => tune.step = value,
				"strength" => tune.strength = value,
				"sine" => tune.sine = value,
				"range" => tune.range = value,
				"bias" => tune.bias = value,
				"reach" => tune.reach = value,
				"mismatch" => tune.mismatch = value,
				"samples" => tune.samples = value,
				_ => {}
			}
		}
		tune
	})
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct AoUniform {
	/// xyz the camera's forward, w its near plane
	forward: [f32; 4],
	/// xyz what a unit of ndc x adds to a ray one stud deep, w the rings' spacing (half-resolution pixels)
	right: [f32; 4],
	/// xyz what a unit of ndc y adds, w the strength
	up: [f32; 4],
	/// x the bias, y the least sine, z the range
	params: [f32; 4],
	/// x the blur's reach in device depth, y the mismatch's factor, z the difference in depth that counts as none
	extra: [f32; 4],
}

/// A clip's occlusion kept from one frame to the next while its camera holds still (video.rs), so that
/// a frame makes again only what changed: the last kept frame's surface depths and normals, its final
/// occlusion and the AO's parameters it was made with (the camera's among them).
///
/// A pixel's occlusion is a function of those parameters, of the half-resolution results round it and
/// their depths, and they of the surface depths within the disk's reach (28 samples, at most 7 rings off)
/// and their own normal: where none of those changed, the kept occlusion is this frame's. A
/// frame made with the same parameters compares its depths and normals with the kept ones bit for bit,
/// in tiles of 16 x 16 AO pixels (ao.wgsl `cs_ao_changed`), and runs the last pass on the tiles within the
/// disk's and the blur's reach of a changed one, the disk and the blur on those and the ones next to them, each listed on
/// the GPU (`cs_ao_tiles`) and drawn indirectly by the same shaders as the whole frame's, on tile quads:
/// the same arithmetic on the same values, the rest of the occlusion as the last frame left it. A still camera's clip whose unit moves
/// makes the disk and the blur again round the unit alone.
///
/// Held in memory while a clip runs: the kept depths (R32Float), normals (Rgba16Float) and occlusion
/// (R8), 13 bytes an AO pixel (48 MB at 2560 x 1440), the inputs only once a frame keeps them (the next
/// frame's camera is this one's). `R_OBJECT_AO_HISTORY=off` makes every frame whole.
#[derive(Default)]
pub struct AoHistory {
	kept: Mutex<Option<Kept>>,
}

/// What a clip keeps of its last frame's occlusion ([`AoHistory`]).
struct Kept {
	size: (u32, u32),
	/// Tiles across and down
	tiles: (u32, u32),
	/// The parameters the kept occlusion was made with, while the kept inputs are that frame's
	uniform: Option<[u8; std::mem::size_of::<AoUniform>()]>,
	/// That frame's surface depths and normals (made the first time a frame keeps them)
	inputs: Option<(wgpu::Texture, wgpu::Texture)>,
	occlusion: wgpu::Texture,
	/// A word a tile: whether its inputs changed
	changed: wgpu::Buffer,
	/// The indirect arguments, then the disk's and the blur's tiles, then (from `up_start`, a word) the last pass's
	lists: wgpu::Buffer,
	up_start: u32,
	/// ao.wgsl `History`: keeping the changed tiles' inputs, and every tile's
	params: wgpu::Buffer,
	params_all: wgpu::Buffer,
}

impl AoHistory {
	pub fn new() -> Self {
		Self::default()
	}

	/// Whether clips keep their occlusion between frames (`R_OBJECT_AO_HISTORY=off`: not).
	pub fn enabled() -> bool {
		static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
		*ENABLED.get_or_init(|| std::env::var("R_OBJECT_AO_HISTORY").map_or(true, |value| value != "off"))
	}
}

/// A frame's use of its clip's [`AoHistory`]: `keep` when the next frame's camera is this one's (its
/// inputs are worth keeping).
#[derive(Clone, Copy)]
pub struct HistoryUse<'a> {
	pub history: &'a AoHistory,
	pub keep: bool,
}

/// The textures of one view's occlusion.
pub struct AoTargets<'a> {
	surfaces: wgpu::TextureView,
	normals: wgpu::TextureView,
	/// The single-sampled prepass's depth (without `samples`)
	depth: Option<wgpu::TextureView>,
	/// The half-resolution depth (as a client's depth buffer holds it) and normals the disk reads, and its
	/// results
	half_depths: wgpu::TextureView,
	half_normals: wgpu::TextureView,
	settled: wgpu::TextureView,
	/// Those blurred
	blurred: wgpu::TextureView,
	/// The occlusion the forward pass reads (and squares).
	pub occlusion: wgpu::TextureView,
	/// The multisampled prepass (normals, depth), resolved into `surfaces` and `normals`
	samples: Option<(wgpu::TextureView, wgpu::TextureView)>,
	/// That depth's texture ([`AoTargets::depth`])
	samples_depth: Option<wgpu::Texture>,
	/// Every texture but the occlusion's: no pass after [`AoTargets::encode`] reads them
	textures: Vec<wgpu::Texture>,
	/// The rings' spacing in half-resolution pixels, the view's aspect
	step: f32,
	aspect: f32,
	/// The clip's kept occlusion, `occlusion` its texture
	history: Option<HistoryUse<'a>>,
}

/// The prepass's pipeline for the opaque parts of a side, into one sample per pixel or several.
fn prepass_key(multisampled: bool, double_sided: bool) -> Key {
	if multisampled { Key::AoPrepassSamples(double_sided) } else { Key::AoPrepass(double_sided) }
}

/// The same for the parts drawn by coverage.
fn prepass_coverage_key(multisampled: bool, double_sided: bool) -> Key {
	if multisampled { Key::AoPrepassCoverageSamples(double_sided) } else { Key::AoPrepassCoverage(double_sided) }
}

fn color(view: &wgpu::TextureView) -> wgpu::RenderPassColorAttachment<'_> {
	wgpu::RenderPassColorAttachment {
		view,
		depth_slice: None,
		resolve_target: None,
		ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
	}
}

/// A target of the occlusion's, its texture kept in `textures`. Its uses are the main pass's of the
/// same kind (render::Renderer::render_view), so a view of the AO's size draws its scene into these
/// once the occlusion is encoded ([`AoTargets::release`]): the normals' 4 samples and depth's are the
/// main pass's colour and depth, the resolved normals its single-sampled colour (copy source too).
fn target(lease: &Lease, textures: &mut Vec<wgpu::Texture>, label: &str, width: u32, height: u32, format: wgpu::TextureFormat, samples: u32) -> wgpu::TextureView {
	let copy = if format == AO_NORMAL_FORMAT && samples == 1 { wgpu::TextureUsages::COPY_SRC } else { wgpu::TextureUsages::empty() };
	let texture = lease.scratch(&wgpu::TextureDescriptor {
		label: Some(label),
		size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
		mip_level_count: 1,
		sample_count: samples,
		dimension: wgpu::TextureDimension::D2,
		format,
		usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | copy,
		view_formats: &[],
	});
	let view = texture.create_view(&Default::default());
	textures.push(texture);
	view
}

/// One full-screen triangle into `outputs`
fn fullscreen(encoder: &mut wgpu::CommandEncoder, profile: &super::profile::Profile, label: &str, pipeline: &wgpu::RenderPipeline, bind_group: &wgpu::BindGroup, outputs: &[Option<wgpu::RenderPassColorAttachment<'_>>]) {
	let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
		label: Some(label),
		color_attachments: outputs,
		depth_stencil_attachment: None,
		timestamp_writes: profile.pass(label),
		occlusion_query_set: None,
	});
	pass.set_pipeline(pipeline);
	pass.set_bind_group(0, bind_group, &[]);
	pass.draw(0..3, 0..1);
}

/// How far a pixel's occlusion reaches in AO pixels: the disk's rings (a sample's four texels past the last)
/// in half-resolution pixels and the 2 x 2 pixels those stand for, then the results round the pixel.
fn reach(step: f32) -> (f32, f32) {
	((step * 7.0 + 2.0).ceil() * 2.0 + 2.0, (GATHER + 1.0) * 2.0)
}

/// Whether a clip drawn on an adapter of `kind` keeps its occlusion between frames ([`AoHistory`]): on one
/// that draws on a GPU. The passes that compare a frame's tiles and list them are compute passes, whose
/// compiling on an adapter that draws on the CPU (Windows' WARP, llvmpipe) takes longer than they save
/// there: its clips make each frame's whole, the same bytes.
pub fn keeps(kind: wgpu::DeviceType) -> bool {
	kind != wgpu::DeviceType::Cpu
}

/// Half a size, as a client halves it
fn half((width, height): (u32, u32)) -> (u32, u32) {
	((width / 2).max(1), (height / 2).max(1))
}

impl<'a> AoTargets<'a> {
	/// The prepass's size and samples for a view of `render_width` x `render_height`: a whole fraction
	/// of it, about [`WORKING_HEIGHT`] tall (or its own size when smaller).
	pub fn size(render_width: u32, render_height: u32) -> ((u32, u32), u32) {
		let working = std::env::var("R_OBJECT_AO_HEIGHT").ok().and_then(|value| value.parse::<f32>().ok()).unwrap_or(WORKING_HEIGHT);
		let factor = (render_height as f32 / working).round().max(1.0);
		let width = (render_width as f32 / factor).ceil() as u32;
		let height = (render_height as f32 / factor).ceil() as u32;
		((width, height), if tune().samples > 1.0 { AO_SAMPLES } else { 1 })
	}

	/// `keeps`: whether the renderer's adapter keeps a clip's occlusion ([`keeps`]).
	pub fn new(lease: &Lease, render_width: u32, render_height: u32, history: Option<HistoryUse<'a>>, keeps: bool) -> Self {
		let working = std::env::var("R_OBJECT_AO_HEIGHT").ok().and_then(|value| value.parse::<f32>().ok()).unwrap_or(WORKING_HEIGHT);
		let factor = (render_height as f32 / working).round().max(1.0);
		let ((width, height), _) = Self::size(render_width, render_height);
		let tune = tune();
		let mut textures = Vec::new();
		let samples = (tune.samples > 1.0).then(|| (target(lease, &mut textures, "ao normal samples", width, height, AO_NORMAL_FORMAT, AO_SAMPLES), target(lease, &mut textures, "ao depth samples", width, height, DEPTH_FORMAT, AO_SAMPLES)));
		let samples_depth = samples.as_ref().and_then(|_| textures.last().cloned());
		let surfaces = target(lease, &mut textures, "ao surface depths", width, height, AO_SURFACE_FORMAT, 1);
		let normals = target(lease, &mut textures, "ao normals", width, height, AO_NORMAL_FORMAT, 1);
		let depth = samples.is_none().then(|| target(lease, &mut textures, "ao depth", width, height, DEPTH_FORMAT, 1));
		let (half_width, half_height) = half((width, height));
		let half_depths = target(lease, &mut textures, "ao half depths", half_width, half_height, AO_HALF_FORMAT, 1);
		let half_normals = target(lease, &mut textures, "ao half normals", half_width, half_height, AO_NORMAL_FORMAT, 1);
		let settled = target(lease, &mut textures, "ao settled", half_width, half_height, AO_HALF_FORMAT, 1);
		let blurred = target(lease, &mut textures, "ao blurred", half_width, half_height, AO_HALF_FORMAT, 1);
		let step = tune.step / factor;
		// read by the main pass: not released; a clip's kept one when it keeps its occlusion
		let history = history.filter(|_| keeps && AoHistory::enabled());
		let occlusion = match history {
			Some(HistoryUse { history, .. }) => history.occlusion(lease.device(), (width, height), step),
			None => target(lease, &mut Vec::new(), "ao", width, height, AO_FORMAT, 1),
		};
		Self { surfaces, normals, depth, half_depths, half_normals, settled, blurred, occlusion, samples, samples_depth, textures, step, aspect: render_width as f32 / render_height as f32, history }
	}

	/// The multisampled prepass's depth once [`AoTargets::encode`] drew it: each sample's frontmost
	/// of the opaque draws and of the coverage draws on all 4 samples, as `vs_main` places them. A
	/// main pass given this texture as its depth (a view of the AO's size and samples) loads it
	/// instead of clearing it: its own opaque and coverage draws reach each of those depths with the
	/// same vertex shader, so each sample still ends with the last fragment at its frontmost depth,
	/// and the fragments behind are rejected before they shade (notes/render.md "Ambient occlusion").
	pub fn depth(&self) -> Option<&wgpu::Texture> {
		self.samples_depth.as_ref()
	}

	/// Gives `lease` back every target but the occlusion, for the passes it records after
	/// [`AoTargets::encode`] (`Lease::release`).
	pub fn release(&self, lease: &Lease) {
		for texture in &self.textures {
			lease.release(texture);
		}
	}

	/// Whether the multisampled prepass is drawn at `size`, the view's: its first samples then lie where
	/// the view's single-sampled depth pass draws its pixels' middles ([`AoTargets::encode`]'s `first_samples`).
	pub fn samples_at(&self, size: (u32, u32)) -> bool {
		self.samples.is_some() && Self::size(size.0, size.1).0 == size
	}

	/// The prepass, its depth cleared (`load` false) or going on from the pass before it.
	fn begin_prepass<'e>(&self, encoder: &'e mut wgpu::CommandEncoder, frame_group: &wgpu::BindGroup, profile: &super::profile::Profile, load: bool) -> wgpu::RenderPass<'e> {
		// one sample per pixel: depths and normals; several: normals and depth, resolved after
		let (mut colors, depth) = match &self.samples {
			Some((normals, depth)) => (vec![Some(color(normals))], depth),
			None => (vec![Some(color(&self.surfaces)), Some(color(&self.normals))], self.depth.as_ref().expect("the single-sampled prepass's depth")),
		};
		if load {
			for attachment in colors.iter_mut().flatten() {
				attachment.ops.load = wgpu::LoadOp::Load;
			}
		}
		let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
			label: Some("ao prepass"),
			color_attachments: &colors,
			depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
				view: depth,
				depth_ops: Some(wgpu::Operations {
					load: if load { wgpu::LoadOp::Load } else { wgpu::LoadOp::Clear(0.0) },
					store: if self.samples.is_some() { wgpu::StoreOp::Store } else { wgpu::StoreOp::Discard },
				}),
				stencil_ops: None,
			}),
			timestamp_writes: profile.pass("ao prepass"),
			occlusion_query_set: None,
		});
		pass.set_bind_group(0, frame_group, &[]);
		pass
	}

	/// The prepass of the opaque draws `(vertex buffer, index buffer, indices, instance, double-sided)`
	/// and of the draws by coverage (the same and their material) through `frame_group`, then the
	/// occlusion of the view from `camera`. With `first_samples` (on a view the multisampled prepass is
	/// drawn at, [`AoTargets::samples_at`]) each pixel's first sample of the opaque draws' depth goes
	/// into that single-sampled target before the draws by coverage join them: the depth the view's own
	/// pass of the same draws makes, its picture moved so that a pixel's middle lies where its first
	/// sample does (`render::first_sample`), the same vertex shader rasterized at the same places, though
	/// the moved picture's rounding can set a rare pixel's depth a bit apart. That pass then draws only the
	/// parts this one does not (render::Renderer::render_view, "scene depth"; with R_OBJECT_SCENE_DEPTH_COPY=1).
	#[allow(clippy::too_many_arguments)]
	pub fn encode<'d>(
		&self,
		lease: &Lease,
		encoder: &mut wgpu::CommandEncoder,
		pipelines: &Pipelines,
		frame_group: &wgpu::BindGroup,
		camera: &Camera,
		draws: impl Iterator<Item = (&'d wgpu::Buffer, &'d wgpu::Buffer, std::ops::Range<u32>, u32, bool)> + Clone,
		coverage: impl Iterator<Item = (&'d wgpu::Buffer, &'d wgpu::Buffer, std::ops::Range<u32>, u32, bool, &'d wgpu::BindGroup)> + Clone,
		first_samples: Option<&wgpu::TextureView>,
		profile: &super::profile::Profile,
	) {
		let device = lease.device();
		let tune = tune();
		let matrix = camera.world.matrix3;
		let tan = (camera.fov.to_radians() * 0.5).tan();
		let axis = |axis: glam::Vec3A, w: f32| [axis.x, axis.y, axis.z, w];
		let uniform = AoUniform {
			forward: axis(-matrix.z_axis, camera.near),
			right: axis(matrix.x_axis * (tan * self.aspect), self.step),
			up: axis(matrix.y_axis * tan, tune.strength),
			params: [tune.bias, tune.sine, tune.range, 0.0],
			extra: [tune.reach, tune.mismatch, OWN, 0.0],
		};
		let buffer = lease.buffer("ao params", wgpu::BufferUsages::UNIFORM, bytemuck::bytes_of(&uniform));
		let resolve_group = self.samples.as_ref().map(|(normals, depth)| {
			device.create_bind_group(&wgpu::BindGroupDescriptor {
				label: Some("ao resolve"),
				layout: &pipelines.ao_resolve_layout,
				entries: &[
					wgpu::BindGroupEntry { binding: 2, resource: buffer.as_entire_binding() },
					wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(depth) },
					wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::TextureView(normals) },
				],
			})
		});
		{
			let multisampled = self.samples.is_some();
			let draw_coverage = |pass: &mut wgpu::RenderPass<'_>| {
				for double_sided in [false, true] {
					let mut sided = coverage.clone().filter(|draw| draw.4 == double_sided).peekable();
					if sided.peek().is_none() {
						continue;
					}
					pass.set_pipeline(pipelines.get(prepass_coverage_key(multisampled, double_sided)));
					let mut runs = super::runs::Runs::new(1);
					for (vertices, indices, range, instance, _, material) in sided {
						runs.draw(pass, vertices, indices, range, instance, Some(material));
					}
					runs.finish(pass);
				}
			};
			let first_samples = first_samples.zip(resolve_group.as_ref());
			let mut pass = self.begin_prepass(encoder, frame_group, profile, false);
			for double_sided in [false, true] {
				// (a pipeline none of them draws with is not made: Pipelines::get)
				let mut sided = draws.clone().filter(|draw| draw.4 == double_sided).peekable();
				if sided.peek().is_none() {
					continue;
				}
				pass.set_pipeline(pipelines.get(prepass_key(multisampled, double_sided)));
				let mut runs = super::runs::Runs::new(1);
				for (vertices, indices, range, instance, _) in sided {
					runs.draw(&mut pass, vertices, indices, range, instance, None);
				}
				runs.finish(&mut pass);
			}
			if first_samples.is_none() {
				draw_coverage(&mut pass);
			}
			drop(pass);
			if let Some((target, group)) = first_samples {
				let mut copy = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
					label: Some("scene depth"),
					color_attachments: &[],
					depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
						view: target,
						depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0.0), store: wgpu::StoreOp::Store }),
						stencil_ops: None,
					}),
					timestamp_writes: profile.pass("scene depth"),
					occlusion_query_set: None,
				});
				copy.set_pipeline(pipelines.get(Key::AoFirstSample));
				copy.set_bind_group(0, group, &[]);
				copy.draw(0..3, 0..1);
				drop(copy);
				// the draws by coverage, when there are any, in a pass going on from the first
				if coverage.clone().next().is_some() {
					draw_coverage(&mut self.begin_prepass(encoder, frame_group, profile, true));
				}
			}
		}
		self.encode_after_prepass(device, encoder, pipelines, &buffer, uniform, resolve_group.as_ref(), profile);
	}

	/// GPU-driven indirect variant of [`AoTargets::encode`]: issues 2-4 `multi_draw_indexed_indirect_count`
	/// calls from the shared megabuffer (plus any rare fallback draws not in the megabuffer) and runs the
	/// exact same AO resolve/history/blur passes.
	#[allow(clippy::too_many_arguments)]
	pub fn encode_indirect<'d>(
		&self,
		lease: &Lease,
		encoder: &mut wgpu::CommandEncoder,
		pipelines: &Pipelines,
		frame_group: &wgpu::BindGroup,
		bindless_group: &wgpu::BindGroup,
		camera: &Camera,
		mega_vb: &wgpu::Buffer,
		mega_ib: &wgpu::Buffer,
		synced: &super::indirect::SyncedIndirect,
		fallback_opaque: impl Iterator<Item = (&'d wgpu::Buffer, &'d wgpu::Buffer, std::ops::Range<u32>, u32, bool)> + Clone,
		fallback_coverage: impl Iterator<Item = (&'d wgpu::Buffer, &'d wgpu::Buffer, std::ops::Range<u32>, u32, bool, &'d wgpu::BindGroup)> + Clone,
		first_samples: Option<&wgpu::TextureView>,
		profile: &super::profile::Profile,
	) {
		let device = lease.device();
		let tune = tune();
		let matrix = camera.world.matrix3;
		let tan = (camera.fov.to_radians() * 0.5).tan();
		let axis = |axis: glam::Vec3A, w: f32| [axis.x, axis.y, axis.z, w];
		let uniform = AoUniform {
			forward: axis(-matrix.z_axis, camera.near),
			right: axis(matrix.x_axis * (tan * self.aspect), self.step),
			up: axis(matrix.y_axis * tan, tune.strength),
			params: [tune.bias, tune.sine, tune.range, 0.0],
			extra: [tune.reach, tune.mismatch, OWN, 0.0],
		};
		let buffer = lease.buffer("ao params", wgpu::BufferUsages::UNIFORM, bytemuck::bytes_of(&uniform));
		let resolve_group = self.samples.as_ref().map(|(normals, depth)| {
			device.create_bind_group(&wgpu::BindGroupDescriptor {
				label: Some("ao resolve"),
				layout: &pipelines.ao_resolve_layout,
				entries: &[
					wgpu::BindGroupEntry { binding: 2, resource: buffer.as_entire_binding() },
					wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(depth) },
					wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::TextureView(normals) },
				],
			})
		});
		{
			let multisampled = self.samples.is_some();
			let stride_bytes = synced.bucket_stride as u64 * super::indirect::INDIRECT_INDEXED_STRIDE;
			let draw_coverage = |pass: &mut wgpu::RenderPass<'_>| {
				if synced.side.has_coverage {
					pass.set_bind_group(1, bindless_group, &[]);
					pass.set_vertex_buffer(0, mega_vb.slice(..));
					pass.set_index_buffer(mega_ib.slice(..), wgpu::IndexFormat::Uint32);
					for (double_sided, bucket) in [(false, super::indirect::BUCKET_COVERAGE_SINGLE), (true, super::indirect::BUCKET_COVERAGE_DOUBLE)] {
						if !synced.side.has_coverage_sided[double_sided as usize] {
							continue;
						}
						pass.set_pipeline(pipelines.ao_prepass_coverage_bindless(multisampled, double_sided));
						pass.multi_draw_indexed_indirect_count(
							&synced.indirect_args_buf,
							bucket as u64 * stride_bytes,
							&synced.draw_counts_buf,
							bucket as u64 * 4,
							synced.draw_count,
						);
					}
					for double_sided in [false, true] {
						let mut sided = fallback_coverage.clone().filter(|draw| draw.4 == double_sided).peekable();
						if sided.peek().is_none() {
							continue;
						}
						pass.set_pipeline(pipelines.get(prepass_coverage_key(multisampled, double_sided)));
						let mut runs = super::runs::Runs::new(1);
						for (vertices, indices, range, instance, _, material) in sided {
							runs.draw(pass, vertices, indices, range, instance, Some(material));
						}
						runs.finish(pass);
					}
				}
			};
			let first_samples = first_samples.zip(resolve_group.as_ref());
			let mut pass = self.begin_prepass(encoder, frame_group, profile, false);
			pass.set_vertex_buffer(0, mega_vb.slice(..));
			pass.set_index_buffer(mega_ib.slice(..), wgpu::IndexFormat::Uint32);
			for (double_sided, bucket) in [(false, super::indirect::BUCKET_AO_SINGLE), (true, super::indirect::BUCKET_AO_DOUBLE)] {
				if !synced.side.has_ao[double_sided as usize] {
					continue;
				}
				pass.set_pipeline(pipelines.get(prepass_key(multisampled, double_sided)));
				pass.multi_draw_indexed_indirect_count(
					&synced.indirect_args_buf,
					bucket as u64 * stride_bytes,
					&synced.draw_counts_buf,
					bucket as u64 * 4,
					synced.draw_count,
				);
			}
			for double_sided in [false, true] {
				let mut sided = fallback_opaque.clone().filter(|draw| draw.4 == double_sided).peekable();
				if sided.peek().is_none() {
					continue;
				}
				pass.set_pipeline(pipelines.get(prepass_key(multisampled, double_sided)));
				let mut runs = super::runs::Runs::new(1);
				for (vertices, indices, range, instance, _) in sided {
					runs.draw(&mut pass, vertices, indices, range, instance, None);
				}
				runs.finish(&mut pass);
			}
			if first_samples.is_none() {
				draw_coverage(&mut pass);
			}
			drop(pass);
			if let Some((target, group)) = first_samples {
				let mut copy = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
					label: Some("scene depth"),
					color_attachments: &[],
					depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
						view: target,
						depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0.0), store: wgpu::StoreOp::Store }),
						stencil_ops: None,
					}),
					timestamp_writes: profile.pass("scene depth"),
					occlusion_query_set: None,
				});
				copy.set_pipeline(pipelines.get(Key::AoFirstSample));
				copy.set_bind_group(0, group, &[]);
				copy.draw(0..3, 0..1);
				drop(copy);
				if synced.side.has_coverage {
					draw_coverage(&mut self.begin_prepass(encoder, frame_group, profile, true));
				}
			}
		}
		self.encode_after_prepass(device, encoder, pipelines, &buffer, uniform, resolve_group.as_ref(), profile);
	}

	#[allow(clippy::too_many_arguments)]
	fn encode_after_prepass(
		&self,
		device: &wgpu::Device,
		encoder: &mut wgpu::CommandEncoder,
		pipelines: &Pipelines,
		buffer: &wgpu::Buffer,
		uniform: AoUniform,
		resolve_group: Option<&wgpu::BindGroup>,
		profile: &super::profile::Profile,
	) {
		if let Some(bind_group) = resolve_group {
			let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
				label: Some("ao resolve"),
				color_attachments: &[Some(color(&self.surfaces)), Some(color(&self.normals))],
				depth_stencil_attachment: None,
				timestamp_writes: profile.pass("ao resolve"),
				occlusion_query_set: None,
			});
			pass.set_pipeline(pipelines.get(Key::AoResolve));
			pass.set_bind_group(0, bind_group, &[]);
			pass.draw(0..3, 0..1);
		}
		if let Some(use_) = self.history {
			let mut kept = use_.history.kept.lock();
			let kept = kept.as_mut().expect("a kept occlusion (AoHistory::occlusion)");
			let bytes: [u8; std::mem::size_of::<AoUniform>()] = bytemuck::cast(uniform);
			if kept.uniform == Some(bytes) && kept.inputs.is_some() {
				self.encode_changed(device, encoder, pipelines, buffer, kept, use_.keep, profile);
				kept.uniform = use_.keep.then_some(bytes);
				return;
			}
			kept.uniform = None;
			if use_.keep {
				kept.uniform = Some(bytes);
				// after the whole frame's passes, which the inputs' copies do not change
				self.encode_whole(device, encoder, pipelines, buffer, profile);
				self.keep_inputs(device, encoder, pipelines, kept, true, profile);
				return;
			}
		}
		self.encode_whole(device, encoder, pipelines, buffer, profile);
	}

	/// What [`AoTargets::encode`] draws with, the opaque parts and those drawn by coverage being of these
	/// sides (single-sided, double-sided): for [`Pipelines::ensure`]. Not what a clip's kept occlusion
	/// draws with ([`AoHistory`]), whose passes are chosen as they are encoded.
	pub fn wanted(&self, wanted: &mut Wanted, opaque: [bool; 2], coverage: [bool; 2]) {
		let multisampled = self.samples.is_some();
		for (index, double_sided) in [false, true].into_iter().enumerate() {
			if opaque[index] {
				wanted.keys.push(prepass_key(multisampled, double_sided));
			}
			if coverage[index] {
				wanted.keys.push(prepass_coverage_key(multisampled, double_sided));
			}
		}
		if multisampled {
			wanted.keys.push(Key::AoResolve);
		}
		if self.history.is_none() {
			wanted.keys.extend([Key::AoHalf, Key::Ao, Key::AoBlur, Key::AoUp]);
		}
	}

	/// The bind group of the passes over the AO's textures: `normals` at the pass's resolution, `results` what
	/// it reads as binding 3, `half_depths` the half-resolution depth (a stand-in for the pass that makes it).
	#[allow(clippy::too_many_arguments)]
	fn group(&self, device: &wgpu::Device, pipelines: &Pipelines, layout: &wgpu::BindGroupLayout, buffer: &wgpu::Buffer, normals: &wgpu::TextureView, results: &wgpu::TextureView, half_depths: &wgpu::TextureView, history: Option<&wgpu::Buffer>) -> wgpu::BindGroup {
		let mut entries = vec![
			texture(0, &self.surfaces),
			texture(1, normals),
			wgpu::BindGroupEntry { binding: 2, resource: buffer.as_entire_binding() },
			texture(3, results),
			wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::Sampler(&pipelines.ao_sampler) },
			texture(7, half_depths),
		];
		entries.extend(history.map(|params| wgpu::BindGroupEntry { binding: 12, resource: params.as_entire_binding() }));
		device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("ao"), layout, entries: &entries })
	}

	/// The half-resolution depth and normals of every pixel.
	fn encode_half(&self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, pipelines: &Pipelines, buffer: &wgpu::Buffer, profile: &super::profile::Profile) {
		// it reads the surfaces and their normals alone: the occlusion stands in for what it makes
		let group = self.group(device, pipelines, &pipelines.ao_layout, buffer, &self.normals, &self.occlusion, &self.occlusion, None);
		fullscreen(encoder, profile, "ao half", pipelines.get(Key::AoHalf), &group, &[Some(color(&self.half_depths)), Some(color(&self.half_normals))]);
	}

	/// The occlusion of every pixel.
	fn encode_whole(&self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, pipelines: &Pipelines, buffer: &wgpu::Buffer, profile: &super::profile::Profile) {
		self.encode_half(device, encoder, pipelines, buffer, profile);
		let group = |normals: &wgpu::TextureView, results: &wgpu::TextureView| self.group(device, pipelines, &pipelines.ao_layout, buffer, normals, results, &self.half_depths, None);
		// the disk reads no results (it writes them): the occlusion stands in for binding 3
		fullscreen(encoder, profile, "ao disk", pipelines.get(Key::Ao), &group(&self.half_normals, &self.occlusion), &[white(&self.settled)]);
		fullscreen(encoder, profile, "ao blur", pipelines.get(Key::AoBlur), &group(&self.half_normals, &self.settled), &[white(&self.blurred)]);
		fullscreen(encoder, profile, "ao up", pipelines.get(Key::AoUp), &group(&self.half_normals, &self.blurred), &[white(&self.occlusion)]);
	}

	/// The kept occlusion made again where this frame's inputs changed ([`AoHistory`]); this frame's
	/// inputs kept for the next where they changed, when `keep`.
	#[allow(clippy::too_many_arguments)]
	fn encode_changed(&self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, pipelines: &Pipelines, buffer: &wgpu::Buffer, kept: &mut Kept, keep: bool, profile: &super::profile::Profile) {
		let history = pipelines.ao_history(device);
		let view = |texture: &wgpu::Texture| texture.create_view(&Default::default());
		let (kept_depths, kept_normals) = kept.inputs.as_ref().expect("kept inputs");
		let (kept_depths_view, kept_normals_view) = (view(kept_depths), view(kept_normals));
		{
			let changed = device.create_bind_group(&wgpu::BindGroupDescriptor {
				label: Some("ao changed"),
				layout: &history.changed_layout,
				entries: &[
					texture(0, &self.surfaces),
					texture(1, &self.normals),
					texture(9, &kept_depths_view),
					texture(10, &kept_normals_view),
					wgpu::BindGroupEntry { binding: 11, resource: kept.changed.as_entire_binding() },
				],
			});
			let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("ao changed"), timestamp_writes: profile.compute_pass("ao changed") });
			pass.set_pipeline(&history.changed);
			pass.set_bind_group(0, &changed, &[]);
			pass.dispatch_workgroups(kept.tiles.0, kept.tiles.1, 1);
		}
		if keep {
			self.keep_inputs(device, encoder, pipelines, kept, false, profile);
		}
		encoder.clear_buffer(&kept.lists, 0, Some(64));
		{
			let tiles = device.create_bind_group(&wgpu::BindGroupDescriptor {
				label: Some("ao tiles"),
				layout: &history.tiles_layout,
				entries: &[
					wgpu::BindGroupEntry { binding: 12, resource: kept.params.as_entire_binding() },
					wgpu::BindGroupEntry { binding: 15, resource: kept.changed.as_entire_binding() },
					wgpu::BindGroupEntry { binding: 16, resource: kept.lists.as_entire_binding() },
				],
			});
			let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("ao tiles"), timestamp_writes: profile.compute_pass("ao tiles") });
			pass.set_pipeline(&history.tiles);
			pass.set_bind_group(0, &tiles, &[]);
			pass.dispatch_workgroups((kept.tiles.0 * kept.tiles.1).div_ceil(64), 1, 1);
		}
		let count = (kept.tiles.0 * kept.tiles.1) as u64;
		self.encode_half(device, encoder, pipelines, buffer, profile);
		// the disk and the blur on their tiles (the rest of their targets is read by no tile made again), then
		// the last pass on its own into the kept occlusion, the rest of it as it was
		let keeping = || Some(wgpu::RenderPassColorAttachment { view: &self.occlusion, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store } });
		let (near, up) = (DISK_LIST * 4, kept.up_start as u64 * 4);
		for (label, pipeline, results, attachment, list, arguments) in [
			("ao disk", &history.disk, &self.half_depths, white(&self.settled), near, 0),
			("ao blur", &history.blur, &self.settled, white(&self.blurred), near, 0),
			("ao up", &history.up, &self.blurred, keeping(), up, 16),
		] {
			let group = self.group(device, pipelines, &history.tile_layout, buffer, &self.half_normals, results, &self.half_depths, Some(&kept.params));
			let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
				label: Some(label),
				color_attachments: &[attachment],
				depth_stencil_attachment: None,
				timestamp_writes: profile.pass(label),
				occlusion_query_set: None,
			});
			pass.set_pipeline(pipeline);
			pass.set_bind_group(0, &group, &[]);
			pass.set_vertex_buffer(0, kept.lists.slice(list..list + count * 4));
			pass.draw_indirect(&kept.lists, arguments);
		}
	}

	/// This frame's depths and normals kept for the next: every tile's (`all`) or the changed ones'.
	fn keep_inputs(&self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, pipelines: &Pipelines, kept: &mut Kept, all: bool, profile: &super::profile::Profile) {
		let history = pipelines.ao_history(device);
		let (width, height) = kept.size;
		let (depths, normals) = kept.inputs.get_or_insert_with(|| {
			let texture = |label: &str, format: wgpu::TextureFormat| {
				device.create_texture(&wgpu::TextureDescriptor {
					label: Some(label),
					size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
					mip_level_count: 1,
					sample_count: 1,
					dimension: wgpu::TextureDimension::D2,
					format,
					usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING,
					view_formats: &[],
				})
			};
			(texture("ao kept depths", AO_SURFACE_FORMAT), texture("ao kept normals", AO_NORMAL_FORMAT))
		});
		let (depths_view, normals_view) = (depths.create_view(&Default::default()), normals.create_view(&Default::default()));
		let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
			label: Some("ao keep"),
			layout: &history.keep_layout,
			entries: &[
				texture(0, &self.surfaces),
				texture(1, &self.normals),
				wgpu::BindGroupEntry { binding: 12, resource: if all { kept.params_all.as_entire_binding() } else { kept.params.as_entire_binding() } },
				texture(13, &depths_view),
				texture(14, &normals_view),
				wgpu::BindGroupEntry { binding: 15, resource: kept.changed.as_entire_binding() },
			],
		});
		let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("ao keep"), timestamp_writes: profile.compute_pass("ao keep") });
		pass.set_pipeline(&history.keep);
		pass.set_bind_group(0, &group, &[]);
		pass.dispatch_workgroups(kept.tiles.0, kept.tiles.1, 1);
	}
}

impl AoHistory {
	/// The kept occlusion's texture for AO targets of `size` (made, or made again for another size),
	/// with the tiles' reaches for rings `step` half-resolution pixels apart.
	fn occlusion(&self, device: &wgpu::Device, size: (u32, u32), step: f32) -> wgpu::TextureView {
		let mut kept = self.kept.lock();
		if kept.as_ref().is_none_or(|kept| kept.size != size) {
			let (width, height) = size;
			let tiles = (width.div_ceil(HISTORY_TILE), height.div_ceil(HISTORY_TILE));
			let count = tiles.0 * tiles.1;
			// a pixel's occlusion reads the depths within the disk's reach and the results' (reach); a tile k
			// tiles off another is at least (k - 1) 16 + 1 pixels off it
			let (disk, gather) = reach(step.max(0.0));
			let reach = disk as u32 + gather as u32;
			let up_reach = (reach - 1) / HISTORY_TILE + 1;
			// the disk's and the blur's tiles: those the last pass and the blur read round its own (their
			// reach under a tile)
			let disk_reach = up_reach + 1;
			let up_start = DISK_LIST as u32 + count;
			let params = |all: u32| {
				let (half_width, half_height) = half(size);
				let words: [u32; 12] = [all, tiles.0, disk_reach, up_reach, (width as f32).to_bits(), (height as f32).to_bits(), (half_width as f32).to_bits(), (half_height as f32).to_bits(), up_start, count, 0, 0];
				device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("ao history"), contents: bytemuck::cast_slice(&words), usage: wgpu::BufferUsages::UNIFORM })
			};
			let occlusion = device.create_texture(&wgpu::TextureDescriptor {
				label: Some("ao kept"),
				size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
				mip_level_count: 1,
				sample_count: 1,
				dimension: wgpu::TextureDimension::D2,
				format: AO_FORMAT,
				usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
				view_formats: &[],
			});
			let buffer = |label: &str, words: u32, usage: wgpu::BufferUsages| device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: words as u64 * 4, usage, mapped_at_creation: false });
			*kept = Some(Kept {
				size,
				tiles,
				uniform: None,
				inputs: None,
				occlusion,
				changed: buffer("ao changed tiles", count, wgpu::BufferUsages::STORAGE),
				lists: buffer("ao tile lists", up_start + count, wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::INDIRECT | wgpu::BufferUsages::COPY_DST),
				up_start,
				params: params(0),
				params_all: params(1),
			});
		}
		kept.as_ref().map(|kept| kept.occlusion.create_view(&Default::default())).expect("made above")
	}
}

/// A texture's entry in a bind group.
fn texture(binding: u32, view: &wgpu::TextureView) -> wgpu::BindGroupEntry<'_> {
	wgpu::BindGroupEntry { binding, resource: wgpu::BindingResource::TextureView(view) }
}

/// A colour attachment cleared to white.
fn white(view: &wgpu::TextureView) -> Option<wgpu::RenderPassColorAttachment<'_>> {
	Some(wgpu::RenderPassColorAttachment {
		view,
		depth_slice: None,
		resolve_target: None,
		ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::WHITE), store: wgpu::StoreOp::Store },
	})
}

#[cfg(test)]
mod tests {
	use glam::{Affine3A, Vec3};

	use super::super::camera::CameraSpec;
	use super::super::{Renderer, ViewRequest};

	/// The light-grid fixture's "contacts" (fixtures/light-grid.luau) seen straight down from 30 studs through 50 degrees
	/// under Ambient alone, as a strip 160 pixels wide and a client's 1,116 tall, so that its rows are the client's: the
	/// occlusion down the middle across the wall's foot, where the wall is seen almost edge on and the normals made from
	/// the depth lie between the wall's and the floor's. A 0.747 client's own final occlusion there (its compute pass's
	/// result, RenderDoc, 2026-12-02, two sessions alike); r-object read 4-10 of 255 over it on the crease's darkest rows with
	/// the faces' own normals.
	#[test]
	fn a_crease_takes_the_normals_its_depth_makes() {
		const CLIENT: [(usize, f32); 17] = [
			(230, 233.0), (231, 229.0), (232, 224.0), (233, 217.0), (234, 209.0), (235, 201.0), (236, 190.0), (237, 191.0), (238, 177.0),
			(239, 174.0), (240, 176.0), (241, 180.0), (242, 185.0), (243, 190.0), (244, 195.0), (245, 199.0), (246, 204.0),
		];
		let state = std::env::temp_dir().join(format!("r-object-ao-crease-test-{}", std::process::id()));
		std::fs::create_dir_all(&state).unwrap();
		let gpu = crate::render::test_gpu();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(&state) });
		let renderer = Renderer::new(gpu, assets).expect("a renderer");
		let mut model = crate::scene::build::ModelBuilder::new("Contacts");
		let grey = [200; 3];
		let part = |name: &str, at: Vec3, size: Vec3, color: [u8; 3], shape: Option<u32>| crate::scene::build::PartSpec { name: name.into(), cframe: Affine3A::from_translation(at), size, color, shape, ..Default::default() };
		model.part(&part("Floor", Vec3::new(0.0, -0.5, 0.0), Vec3::new(60.0, 1.0, 60.0), grey, None));
		model.part(&part("Wall", Vec3::new(0.0, 4.0, 10.5), Vec3::new(30.0, 8.0, 1.0), grey, None));
		model.part(&part("Ball", Vec3::new(-8.0, 2.0, 0.0), Vec3::splat(4.0), [255; 3], Some(0)));
		model.part(&part("Cube", Vec3::new(0.0, 2.0, 0.0), Vec3::splat(4.0), [255; 3], None));
		model.part(&part("Plate", Vec3::new(8.0, 3.0, 0.0), Vec3::new(6.0, 0.5, 6.0), [255; 3], None));
		model.part(&part("Pole", Vec3::new(0.0, 4.0, 6.0), Vec3::new(1.0, 8.0, 1.0), [255; 3], None));
		let mut scene = crate::scene::extract::extract(&model.into_document());
		let environment = &mut scene.environment;
		(environment.ambient, environment.outdoor_ambient, environment.environment_diffuse_scale, environment.environment_specular_scale, environment.brightness) = (Vec3::splat(0.5), Vec3::ZERO, 0.0, 0.0, 0.0);
		environment.global_shadows = false;
		let (width, height) = (160usize, 1116usize);
		let draw = |linear_scale: f32| -> Vec<f32> {
			let request = ViewRequest { width: width as u32, height: height as u32, camera: CameraSpec::LookAt { eye: [0.0, 30.0, 1.95], target: [0.0, 0.0, 2.0], fov: 50.0 }, bloom: false, linear_scale: Some(linear_scale), ..Default::default() };
			let (images, _) = renderer.render(&scene, std::slice::from_ref(&request)).unwrap();
			// the middle column's red: the square root of the exposed radiance times the scale
			(0..height).map(|y| images[0].rgba[(y * width + width / 2) * 4] as f32).collect()
		};
		// the open floor near the top of the 8 bits (its rows at the bottom of the strip, 12 studs from every part)
		let open = draw(1.0)[1100];
		assert!(open > 1.0, "the open floor reads ({open})");
		let column = draw((240.0 / open).powi(2));
		let floor = column[1100];
		assert!((235.0..=245.0).contains(&floor), "the open floor near the top of the range ({floor})");
		// the occlusion: its square takes the flat ambient, so a pixel's square root of radiance over the open floor's
		let worst = CLIENT.iter().map(|&(row, client)| (column[row] / floor * 255.0 - client).abs()).fold(0.0f32, f32::max);
		let rows: Vec<_> = CLIENT.iter().map(|&(row, client)| format!("{row}: {:.0} (client {client})", column[row] / floor * 255.0)).collect();
		assert!(worst <= 3.0, "the occlusion across the wall's foot is a client's within 3 of 255 (worst {worst}): {rows:?}");
		drop(renderer);
		let _ = std::fs::remove_dir_all(&state);
	}

	/// A clip's kept occlusion is its frames drawn whole, as those of an adapter that keeps none.
	#[test]
	fn a_clip_s_kept_occlusion_is_its_frames_drawn_whole() {
		use std::sync::atomic::Ordering;
		assert!(!super::keeps(wgpu::DeviceType::Cpu) && super::keeps(wgpu::DeviceType::DiscreteGpu) && super::keeps(wgpu::DeviceType::IntegratedGpu));
		let state = std::env::temp_dir().join(format!("r-object-ao-history-test-{}", std::process::id()));
		std::fs::create_dir_all(&state).unwrap();
		let gpu = crate::render::test_gpu();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(&state) });
		let renderer = Renderer::new(gpu, assets).expect("a renderer");
		// kept, whatever the adapter the tests draw on (a runner's draws on the CPU)
		renderer.ao_keeps.store(true, Ordering::Relaxed);
		// a floor and a wall, and a block moving along the crease between them, from a still camera
		let scene_at = |x: f32| {
			let mut model = crate::scene::build::ModelBuilder::new("Crease");
			let part = |name: &str, at: Vec3, size: Vec3| crate::scene::build::PartSpec { name: name.into(), cframe: Affine3A::from_translation(at), size, smooth: true, ..Default::default() };
			model.part(&part("Floor", Vec3::new(0.0, -0.5, 0.0), Vec3::new(40.0, 1.0, 40.0)));
			model.part(&part("Wall", Vec3::new(0.0, 5.0, 4.5), Vec3::new(40.0, 10.0, 1.0)));
			model.part(&part("Block", Vec3::new(x, 1.0, 2.0), Vec3::new(2.0, 2.0, 2.0)));
			crate::scene::extract::extract(&model.into_document())
		};
		let request = ViewRequest { width: 320, height: 180, camera: CameraSpec::LookAt { eye: [0.0, 6.0, -14.0], target: [0.0, 1.0, 2.0], fov: 70.0 }, ..Default::default() };
		let history = crate::render::ClipKept::new();
		let frame = |x: f32, kept: Option<&crate::render::ClipKept>| {
			let scene = scene_at(x);
			let sky = renderer.prepare_environment(&scene);
			let (mut views, mut stats) = renderer.submit_frame(&scene, std::slice::from_ref(&request), sky, None, Default::default(), None, kept.map(|history| (history, true))).unwrap();
			views.pop().unwrap().finish(&mut stats).unwrap().rgba
		};
		let mut last = None;
		for x in [-6.0, -6.0, -3.5, 0.0, 0.0, 4.0] {
			let kept = frame(x, Some(&history));
			assert!(kept == frame(x, None), "the kept occlusion's frame at {x} is the one drawn whole");
			if let Some(last) = last.replace(kept.clone())
				&& x != -6.0
				&& x != 0.0
			{
				assert!(last != kept, "the block moved");
			}
		}
		assert!(history.ao.kept.lock().as_ref().is_some_and(|kept| kept.uniform.is_some() && kept.inputs.is_some()), "frames were made from the kept occlusion");
		// the same frame, whole or as a clip's (which then keeps nothing)
		renderer.ao_keeps.store(false, Ordering::Relaxed);
		let unkept = crate::render::ClipKept::new();
		assert!(Some(frame(4.0, Some(&unkept))) == last, "a clip's frame without keeping is the kept one's");
		assert!(unkept.ao.kept.lock().is_none(), "an occlusion was kept");
		drop(renderer);
		let _ = std::fs::remove_dir_all(&state);
	}

	/// The opaque parts' single-sampled depth the effects read (render::Renderer::render_view's "scene depth") taken from the
	/// occlusion's 4-sample prepass, each pixel's first sample (R_OBJECT_SCENE_DEPTH_COPY=1), gives the picture its own pass
	/// does: views at 4 samples a pixel with the occlusion on, of parts at slants and curves (a turned slab, a ball, a
	/// cylinder) with ForceField (its contact glow reads that depth), Glass (bent through it) and a half-transparent part
	/// among them, each drawn both ways. (Not every view everywhere: a 1080p lobby frame has a pixel a level apart.)
	#[test]
	fn the_scene_depth_from_the_prepass_draws_as_its_own_pass() {
		let state = std::env::temp_dir().join(format!("r-object-scene-depth-test-{}", std::process::id()));
		std::fs::create_dir_all(&state).unwrap();
		let gpu = crate::render::test_gpu();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(&state) });
		let renderer = Renderer::new(gpu, assets).expect("a renderer");
		let mut model = crate::scene::build::ModelBuilder::new("SceneDepth");
		let part = |name: &str, cframe: Affine3A, size: Vec3, material: u32, transparency: f32, shape: Option<u32>| crate::scene::build::PartSpec { name: name.into(), cframe, size, color: [200, 180, 160], material, transparency, shape, ..Default::default() };
		let turned = |angle: f32, at: Vec3| Affine3A::from_rotation_translation(glam::Quat::from_euler(glam::EulerRot::YXZ, angle, angle * 0.7, angle * 0.3), at);
		model.part(&part("Floor", Affine3A::from_translation(Vec3::new(0.0, -0.5, 0.0)), Vec3::new(60.0, 1.0, 60.0), 272, 0.0, None));
		model.part(&part("Slab", turned(0.6, Vec3::new(-4.0, 2.0, 0.0)), Vec3::new(8.0, 1.0, 5.0), 272, 0.0, None));
		model.part(&part("Ball", Affine3A::from_translation(Vec3::new(3.0, 2.5, -2.0)), Vec3::splat(5.0), 272, 0.0, Some(0)));
		model.part(&part("Rod", turned(1.1, Vec3::new(5.0, 3.0, 4.0)), Vec3::new(1.0, 9.0, 1.0), 272, 0.0, Some(2)));
		model.part(&part("Field", turned(0.3, Vec3::new(-1.0, 2.0, 1.0)), Vec3::new(5.0, 4.0, 4.0), 1584, 0.0, None));
		model.part(&part("Pane", turned(-0.4, Vec3::new(1.0, 3.0, 6.0)), Vec3::new(7.0, 5.0, 0.4), 1568, 0.3, None));
		model.part(&part("Veil", turned(0.9, Vec3::new(-6.0, 3.0, -5.0)), Vec3::new(4.0, 4.0, 0.5), 272, 0.5, None));
		let mut scene = crate::scene::extract::extract(&model.into_document());
		let environment = &mut scene.environment;
		(environment.ambient, environment.outdoor_ambient) = (Vec3::splat(0.4), Vec3::splat(0.3));
		let views: Vec<ViewRequest> = [([14.0, 10.0, 12.0], [0.0, 2.0, 0.0], 50.0), ([-9.0, 4.0, 11.0], [1.0, 2.5, 0.0], 70.0), ([0.0, 25.0, 0.5], [0.0, 0.0, 0.0], 40.0), ([3.0, 2.0, -12.0], [0.0, 3.0, 2.0], 60.0)]
			.into_iter()
			.map(|(eye, target, fov)| ViewRequest { width: 320, height: 200, camera: CameraSpec::LookAt { eye, target, fov }, bloom: false, ..Default::default() })
			.collect();
		let draw = |own_pass: bool| {
			renderer.scene_depth_pass.store(own_pass, std::sync::atomic::Ordering::Relaxed);
			renderer.render(&scene, &views).unwrap().0
		};
		let (copied, drawn) = (draw(false), draw(true));
		renderer.scene_depth_pass.store(true, std::sync::atomic::Ordering::Relaxed);
		for (index, (copied, drawn)) in copied.iter().zip(&drawn).enumerate() {
			let differing = copied.rgba.chunks(4).zip(drawn.rgba.chunks(4)).filter(|(a, b)| a != b).count();
			assert_eq!(differing, 0, "view {index}: {differing} pixels differ between the prepass's first samples and the depth pass");
		}
		drop(renderer);
		let _ = std::fs::remove_dir_all(&state);
	}
}
