//! Beams (notes/render.md "Beams"): a ribbon along a cubic Bézier curve between two attachments,
//! built on the CPU for every view (FaceCamera and ZOffset depend on the camera) and drawn with the
//! transparent geometry into the √-space scene target.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use glam::{Quat, Vec3};
use wgpu::util::DeviceExt;

use super::camera::Camera;
use super::pipelines::{DEPTH_FORMAT, HDR_FORMAT, Maker, SAMPLE_COUNTS};
use super::resources::TextureUse;
use crate::scene::{Beam, Scene};

const COMMON: &str = include_str!("../../shaders/common.wgsl");
const BEAM: &str = include_str!("../../shaders/beam.wgsl");

/// An unlit beam shows Color² · Brightness at this radiance, like a sky texel (beam-shape: a white
/// Brightness-1 beam displays 223 of 255).
pub const BEAM_RADIANCE: f32 = 1.935;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct BeamVertex {
	pub position: [f32; 3],
	/// (u, v) times q, and q (the local width): u runs along the beam (the image's y), v across it
	/// (the image's x), projectively over each segment's trapezoid (beam-texture: taper)
	pub uvq: [f32; 3],
	/// sRGB Color and opacity (1 - Transparency) here
	pub color: [f32; 4],
	/// the ribbon's normal, for LightInfluence
	pub normal: [f32; 3],
	/// x emission (Brightness · BEAM_RADIANCE), y LightInfluence, z LightEmission, w unused
	pub params: [f32; 4],
}

impl BeamVertex {
	const ATTRIBUTES: [wgpu::VertexAttribute; 5] = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x4, 3 => Float32x3, 4 => Float32x4];

	fn layout() -> wgpu::VertexBufferLayout<'static> {
		wgpu::VertexBufferLayout { array_stride: std::mem::size_of::<BeamVertex>() as u64, step_mode: wgpu::VertexStepMode::Vertex, attributes: &Self::ATTRIBUTES }
	}
}

/// The beam pipelines (per MSAA sample count, each made the first time a beam or a trail draws with
/// it), their texture bind group layout and sampler.
pub struct BeamPipelines {
	maker: Maker,
	layout: wgpu::BindGroupLayout,
	sampler: wgpu::Sampler,
	module: wgpu::ShaderModule,
	pipeline_layout: wgpu::PipelineLayout,
	pipelines: [std::sync::OnceLock<wgpu::RenderPipeline>; SAMPLE_COUNTS.len()],
	strip_ib: std::sync::OnceLock<wgpu::Buffer>,
}

impl BeamPipelines {
	pub fn new(maker: Maker, frame_layout: &wgpu::BindGroupLayout) -> Self {
		let device = &maker.device;
		let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
			label: Some("beam texture"),
			entries: &[
				wgpu::BindGroupLayoutEntry {
					binding: 0,
					visibility: wgpu::ShaderStages::FRAGMENT,
					ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
					count: None,
				},
				wgpu::BindGroupLayoutEntry { binding: 1, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
			],
		});
		// repeats both ways: the image's first row shows along the far edge (beam-texture: stretch-1);
		// trilinear without anisotropy: a texture squeezed across the beam blurs along it too
		// (beam-texture: grid)
		let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
			label: Some("beam"),
			address_mode_u: wgpu::AddressMode::Repeat,
			address_mode_v: wgpu::AddressMode::Repeat,
			mag_filter: wgpu::FilterMode::Linear,
			min_filter: wgpu::FilterMode::Linear,
			mipmap_filter: wgpu::FilterMode::Linear,
			..Default::default()
		});
		let source = format!("{}\n{}\n{}", super::pipelines::shader_source("common.wgsl", COMMON), super::pipelines::shader_source("beam.wgsl", BEAM), super::pipelines::shader_source("voxel_read.wgsl", super::pipelines::VOXEL_READ));
		let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("beam"), source: wgpu::ShaderSource::Wgsl(source.into()) });
		let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("beam"), bind_group_layouts: &[frame_layout, &layout], push_constant_ranges: &[] });
		Self { layout, sampler, module, pipeline_layout, pipelines: Default::default(), strip_ib: std::sync::OnceLock::new(), maker }
	}

	/// Shared static quad-strip `u32` index buffer covering up to 1024 beam segments (`6,144` indices = 24 KB).
	/// Exact triangle vertex order per segment `s`: `(2s, 2s+1, 2s+3)` and `(2s, 2s+3, 2s+2)` matching `[a, b, d, a, d, c]`.
	pub fn strip_ib(&self) -> &wgpu::Buffer {
		self.strip_ib.get_or_init(|| {
			let mut indices = Vec::with_capacity(1024 * 6);
			for s in 0..1024u32 {
				let base = s * 2;
				indices.extend_from_slice(&[base, base + 1, base + 3, base, base + 3, base + 2]);
			}
			self.maker.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
				label: Some("beam strip ib"),
				contents: bytemuck::cast_slice(&indices),
				usage: wgpu::BufferUsages::INDEX,
			})
		})
	}

	pub fn pipeline(&self, samples: u32) -> &wgpu::RenderPipeline {
		// (a sample count the pipelines are not made for draws with the first's)
		let index = SAMPLE_COUNTS.iter().position(|&count| count == samples).unwrap_or(0);
		self.maker.once(&self.pipelines[index], &"beam", || {
			// premultiplied in √x; the alpha written is opacity · (1 - LightEmission): 0 adds the beam
			let blend = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add };
			self.maker.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
				label: Some("beam"),
				layout: Some(&self.pipeline_layout),
				vertex: wgpu::VertexState { module: &self.module, entry_point: Some("vs_beam"), buffers: &[BeamVertex::layout()], compilation_options: Default::default() },
				primitive: wgpu::PrimitiveState { cull_mode: None, ..Default::default() },
				depth_stencil: Some(wgpu::DepthStencilState {
					format: DEPTH_FORMAT,
					depth_write_enabled: false,
					depth_compare: wgpu::CompareFunction::GreaterEqual,
					stencil: Default::default(),
					bias: Default::default(),
				}),
				multisample: wgpu::MultisampleState { count: SAMPLE_COUNTS[index], mask: !0, alpha_to_coverage_enabled: false },
				fragment: Some(wgpu::FragmentState {
					module: &self.module,
					entry_point: Some("fs_beam"),
					targets: &[Some(wgpu::ColorTargetState { format: HDR_FORMAT, blend: Some(wgpu::BlendState { color: blend, alpha: blend }), write_mask: wgpu::ColorWrites::ALL })],
					compilation_options: Default::default(),
				}),
				multiview: None,
				cache: self.maker.cache.as_ref(),
			})
		})
	}

	/// A texture's bind group for beams and trails.
	pub fn texture_group(&self, device: &wgpu::Device, view: &wgpu::TextureView) -> wgpu::BindGroup {
		device.create_bind_group(&wgpu::BindGroupDescriptor {
			label: Some("beam texture"),
			layout: &self.layout,
			entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(view) }, wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) }],
		})
	}
}

/// The box the vertices with LightInfluence span (beams and trails read the voxels where they are).
pub(super) fn lit_bounds(vertices: &[BeamVertex]) -> Option<(Vec3, Vec3)> {
	super::voxel_field::bounds(vertices.iter().filter(|vertex| vertex.params[1] > 0.0).map(|vertex| Vec3::from(vertex.position)), 0.0)
}

/// A view's beam geometry: one vertex buffer, each beam's vertex range and the point it sorts by.
pub struct ViewBeams {
	pub(super) buffer: Option<wgpu::Buffer>,
	pub draws: Vec<BeamDraw>,
	/// The box where its beams with LightInfluence read the lights' voxels (render::voxel_field).
	pub lit: Option<(Vec3, Vec3)>,
}

pub struct BeamDraw {
	pub beam: usize,
	pub vertices: Range<u32>,
	/// When `indexed`, draw `0..index_count` from `BeamPipelines::strip_ib()` with `base_vertex`.
	pub indexed: bool,
	pub base_vertex: i32,
	pub index_count: u32,
	pub center: Vec3,
	/// As `ParticleDraw`'s: whether it adds light (LightEmission above 0), whether it blends over what is there
	/// (below 1), and the box it covers in clip space, for the scene target's cap
	pub adds: bool,
	pub over: bool,
	pub screen: [f32; 4],
	/// Indirect draw slot in `GatedEffectsGpu::draw_indirect` when GPU occlusion gates this `z_offset > 0` draw.
	pub indirect_slot: Option<u32>,
	/// Indirect cap-quad slot in `GatedEffectsGpu::cap_indirect` when GPU occlusion gates this `adds && z_offset > 0` draw.
	pub cap_slot: Option<u32>,
}

impl super::Renderer {
	/// Each beam's texture bind group: white without a texture (a solid ribbon), `None` while its
	/// texture cannot be loaded, as Studio then draws no ribbon (texture-missing "beam-*": a texture
	/// missing, refused (HTTP 403) or no image).
	pub(super) fn beam_textures(&self, scene: &Scene, missing: &mut Vec<String>) -> Vec<Option<Arc<wgpu::BindGroup>>> {
		self.beam_textures_with(scene, &HashMap::new(), missing)
	}

	pub(super) fn beam_textures_with(&self, scene: &Scene, preloaded: &HashMap<String, Arc<super::resources::GpuTexture>>, missing: &mut Vec<String>) -> Vec<Option<Arc<wgpu::BindGroup>>> {
		let mut groups: HashMap<Option<String>, Option<Arc<wgpu::BindGroup>>> = HashMap::new();
		scene
			.beams
			.iter()
			.map(|beam| {
				groups
					.entry(beam.texture.clone())
					.or_insert_with(|| {
						let texture = match beam.texture.as_ref().map(|uri| {
							let key = super::transcode::image_key(uri);
							match preloaded.get(&key) {
								Some(tex) => Ok(tex.clone()),
								None => self.load_whole(&key, TextureUse::Color),
							}
						}) {
							None => None,
							Some(Ok(texture)) => {
								// an upload drawn for a transcode not to be had now: drawn, and reported
								missing.extend(texture.stand_in.as_deref().map(|why| format!("{}: {why}", beam.path)));
								Some(texture)
							}
							Some(Err(error)) => {
								missing.push(format!("{}: {error:#} (not drawn)", beam.path));
								return None;
							}
						};
						let view = texture.as_ref().map_or_else(|| self.defaults.white.view.clone(), |texture| texture.view());
						Some(Arc::new(self.beams.texture_group(&self.gpu.device, &view)))
					})
					.clone()
			})
			.collect()
	}

	/// The beams' triangles seen from `camera`, of those the view holds where they stand ([`extent`]).
	pub(super) fn beam_geometry(&self, scene: &Scene, camera: &Camera, aspect: f32, lease: &super::reuse::Lease) -> ViewBeams {
		let view_proj = camera.view_projection(aspect);
		let mut vertices = Vec::new();
		let mut draws = Vec::new();
		let back = Vec3::from(camera.world.z_axis).normalize_or(Vec3::Z);
		let frustum = super::culling::Frustum::new(view_proj);
		for (index, beam) in scene.beams.iter().enumerate() {
			// a Roblox client tests a beam against the view where it stands, before its ZOffset moves it: one off the
			// view's side or behind the eye that a negative ZOffset would bring into view is not drawn
			// (`fixtures/draw-order.luau` "zoff", "zedge" in a client: beams 1 wide 8 studs out at ZOffset -24 whose
			// near end lies 0.2, 0.4 and 0.6 studs past the view's side draw 32 out, one 1 past does not, as the box
			// round its ends and half its width puts them against the view's tilted side, which it leaves at 0.84)
			if !frustum.intersects(super::culling::Bounds::new(extent(beam), glam::Affine3A::IDENTITY)) {
				continue;
			}
			let start = vertices.len() as u32;
			let center = triangles(beam, camera.eye, back, &mut vertices);
			if vertices.len() as u32 > start {
				let screen = super::particles::clip_box(vertices[start as usize..].iter().map(|vertex| Vec3::from(vertex.position)), &view_proj);
				draws.push(BeamDraw {
					beam: index,
					vertices: start..vertices.len() as u32,
					indexed: false,
					base_vertex: 0,
					index_count: 0,
					center,
					adds: beam.light_emission > 0.0,
					over: beam.light_emission < 1.0,
					screen,
					indirect_slot: None,
					cap_slot: None,
				});
			}
		}
		let buffer = (!vertices.is_empty()).then(|| lease.buffer("beams", wgpu::BufferUsages::VERTEX, bytemuck::cast_slice(&vertices)));
		ViewBeams { buffer, draws, lit: lit_bounds(&vertices) }
	}

	/// Fast bit-exact indexed CPU beam builder: locks `IndirectScene` ONCE per frame, reuses cached
	/// camera-independent curve rows + pre-built static strip vertices + static screen-rect cache,
	/// emitting indexed ribbon vertices (`2*(segs+1)` instead of `6*segs`, 3x smaller upload) into a
	/// persistent GPU vertex buffer with literal 0-ULP parity vs `beam_geometry`.
	pub(super) fn beam_geometry_fast(&self, scene: &Scene, indirect_scene: &super::indirect::IndirectScene, camera: &Camera, aspect: f32) -> ViewBeams {
		if scene.beams.is_empty() {
			return ViewBeams { buffer: None, draws: Vec::new(), lit: None };
		}
		let view_proj = camera.view_projection(aspect);
		let vp_bits: [u32; 16] = bytemuck::cast(view_proj.to_cols_array());
		let back = Vec3::from(camera.world.z_axis).normalize_or(Vec3::Z);
		let planes: [(Vec3, Vec3, f32); 6] = super::indirect::frustum_planes(view_proj).map(|p| {
			let n = Vec3::new(p[0], p[1], p[2]);
			(n, n.abs(), p[3])
		});
		let mut draws: Vec<BeamDraw> = Vec::with_capacity(scene.beams.len());
		let mut lit_min = Vec3::splat(f32::INFINITY);
		let mut lit_max = Vec3::splat(f32::NEG_INFINITY);
		let mut any_lit = false;

		let (_, buffer) = indirect_scene.build_beams(&self.gpu, |curves, vertices| {
			for (index, beam) in scene.beams.iter().enumerate() {
				let (low, high) = extent(beam);
				let center = (low + high) * 0.5;
				let half = (high - low) * 0.5;
				let margin = 1e-4 + (center.abs().max_element() + half.max_element()) * 2e-6;
				let ext = half + Vec3::splat(margin);
				if planes.iter().any(|&(n, abs_n, w)| n.dot(center) + w + abs_n.dot(ext) < 0.0) {
					continue;
				}
				let start_pt = Vec3::from(beam.attachment0.translation);
				let end_pt = Vec3::from(beam.attachment1.translation);
				let segs = lod_segments(beam.segments, start_pt, end_pt, camera.eye);
				let key = beam_curve_hash(beam, segs as u32);
				let curve = curves.entry(key).or_insert_with(|| build_cached_beam_curve(beam, segs));
				if curve.empty {
					continue;
				}
				let v_start = vertices.len() as u32;
				let z_shift = back * beam.z_offset;
				let z_zero = beam.z_offset == 0.0;
				let tex_off = beam.texture_offset;
				let params = curve.params;
				let has_lit = params[1] > 0.0;
				let seg_count = (curve.rows.len() - 1) as u32;

				let (screen, screen_behind) = if !beam.face_camera {
					// Pre-built static ribbon: copy `base_verts` and patch only `position` (if z_offset != 0) & `uvq[0]` (if tex_off != 0).
					let base_len = curve.base_verts.len();
					vertices.extend_from_slice(&curve.base_verts);
					let dst = &mut vertices[v_start as usize..v_start as usize + base_len];
					if !z_zero {
						for v in dst.iter_mut() {
							v.position[0] += z_shift.x;
							v.position[1] += z_shift.y;
							v.position[2] += z_shift.z;
						}
					}
					if tex_off != 0.0 {
						for (ri, row) in curve.rows.iter().enumerate() {
							let uq = (row.u_base - tex_off) * row.q;
							dst[ri * 2].uvq[0] = uq;
							dst[ri * 2 + 1].uvq[0] = uq;
						}
					}
					if has_lit && let Some((lmin, lmax)) = curve.lit_bounds {
						if z_zero {
							lit_min = lit_min.min(lmin);
							lit_max = lit_max.max(lmax);
						} else {
							for v in dst.iter() {
								let p = Vec3::from(v.position);
								lit_min = lit_min.min(p);
								lit_max = lit_max.max(p);
							}
						}
						any_lit = true;
					}
					let z_bits = beam.z_offset.to_bits();
					if let Some((c_vp, c_z, c_scr, c_beh)) = curve.screen_cache
						&& c_vp == vp_bits
						&& c_z == z_bits
					{
						(c_scr, c_beh)
					} else {
						let mut scr = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
						let mut beh = false;
						for v in dst.iter() {
							let clip = view_proj * Vec3::from(v.position).extend(1.0);
							if clip.w <= 1e-4 {
								beh = true;
								break;
							}
							let inv_w = 1.0 / clip.w;
							let nx = clip.x * inv_w;
							let ny = clip.y * inv_w;
							scr[0] = scr[0].min(nx);
							scr[1] = scr[1].min(ny);
							scr[2] = scr[2].max(nx);
							scr[3] = scr[3].max(ny);
						}
						curve.screen_cache = Some((vp_bits, z_bits, scr, beh));
						(scr, beh)
					}
				} else {
					// FaceCamera ribbon: emit 2*(segs+1) indexed vertices directly (zero `dyn FnMut`, 3x fewer verts).
					let mut scr = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
					let mut beh = false;
					let y0 = curve.y0;
					for row in &curve.rows {
						let side = (camera.eye - row.point).cross(row.tangent).normalize_or(y0);
						let normal = row.tangent.cross(side).normalize_or(Vec3::Y);
						let half = side * row.half_width;
						let pos_a = (row.point + half) + z_shift;
						let pos_b = (row.point - half) + z_shift;
						if has_lit {
							lit_min = lit_min.min(pos_a).min(pos_b);
							lit_max = lit_max.max(pos_a).max(pos_b);
							any_lit = true;
						}
						if !beh {
							let ca = view_proj * pos_a.extend(1.0);
							let cb = view_proj * pos_b.extend(1.0);
							if ca.w <= 1e-4 || cb.w <= 1e-4 {
								beh = true;
							} else {
								let ax = ca.x / ca.w;
								let ay = ca.y / ca.w;
								let bx = cb.x / cb.w;
								let by = cb.y / cb.w;
								scr[0] = scr[0].min(ax).min(bx);
								scr[1] = scr[1].min(ay).min(by);
								scr[2] = scr[2].max(ax).max(bx);
								scr[3] = scr[3].max(ay).max(by);
							}
						}
						let uq = (row.u_base - tex_off) * row.q;
						let q = row.q;
						let n: [f32; 3] = normal.into();
						vertices.push(BeamVertex { position: pos_a.into(), uvq: [uq, 0.0, q], color: row.color, normal: n, params });
						vertices.push(BeamVertex { position: pos_b.into(), uvq: [uq, q, q], color: row.color, normal: n, params });
					}
					(scr, beh)
				};

				let center = (start_pt + end_pt) * 0.5 + z_shift;
				draws.push(BeamDraw {
					beam: index,
					vertices: v_start..vertices.len() as u32,
					indexed: true,
					base_vertex: v_start as i32,
					index_count: seg_count * 6,
					center,
					adds: beam.light_emission > 0.0,
					over: beam.light_emission < 1.0,
					screen: if screen_behind { [-1.0, -1.0, 1.0, 1.0] } else { screen },
					indirect_slot: None,
					cap_slot: None,
				});
			}
		});
		let lit = any_lit.then_some((lit_min, lit_max));
		ViewBeams { buffer, draws, lit }
	}

	/// Draws one beam of `view` into the main pass (the frame bind group is set).
	#[allow(dead_code)]
	pub(super) fn draw_beam(&self, pass: &mut wgpu::RenderPass<'_>, view: &ViewBeams, draw: &BeamDraw, groups: &[Option<Arc<wgpu::BindGroup>>], samples: u32) {
		let (Some(buffer), Some(group)) = (&view.buffer, &groups[draw.beam]) else {
			return;
		};
		pass.set_pipeline(self.beams.pipeline(samples));
		pass.set_vertex_buffer(0, buffer.slice(..));
		pass.set_bind_group(1, group.as_ref(), &[]);
		pass.draw(draw.vertices.clone(), 0..1);
	}
}

fn beam_curve_hash(beam: &Beam, segs: u32) -> u64 {
	#[inline]
	fn mix(h: &mut u64, v: u32) {
		*h ^= v as u64;
		*h = h.wrapping_mul(0x0100_0000_01b3);
	}
	let mut h = 0xcbf2_9ce4_8422_2325u64;
	for cf in [&beam.attachment0, &beam.attachment1] {
		for f in cf.to_cols_array() {
			mix(&mut h, f.to_bits());
		}
	}
	mix(&mut h, segs);
	mix(&mut h, beam.texture_mode);
	mix(&mut h, u32::from(beam.face_camera));
	mix(&mut h, beam.curve_size0.to_bits());
	mix(&mut h, beam.curve_size1.to_bits());
	mix(&mut h, beam.width0.to_bits());
	mix(&mut h, beam.width1.to_bits());
	mix(&mut h, beam.texture_length.to_bits());
	mix(&mut h, beam.brightness.to_bits());
	mix(&mut h, beam.light_influence.to_bits());
	mix(&mut h, beam.light_emission.to_bits());
	mix(&mut h, beam.color.len() as u32);
	for &(t, c) in &beam.color {
		mix(&mut h, t.to_bits());
		mix(&mut h, c.x.to_bits());
		mix(&mut h, c.y.to_bits());
		mix(&mut h, c.z.to_bits());
	}
	mix(&mut h, beam.transparency.len() as u32);
	for &(t, v, e) in &beam.transparency {
		mix(&mut h, t.to_bits());
		mix(&mut h, v.to_bits());
		mix(&mut h, e.to_bits());
	}
	h
}

fn build_cached_beam_curve(beam: &Beam, segments: usize) -> super::indirect::CachedBeamCurve {
	let (a0, a1) = (&beam.attachment0, &beam.attachment1);
	let ctrl = control(beam);
	let (rotation0, rotation1) = (rotation(a0), rotation(a1));
	let y0 = rotation0 * Vec3::Y;
	let points: Vec<Vec3> = (0..=segments).map(|index| bezier(ctrl, index as f32 / segments as f32)).collect();
	let mut along = Vec::with_capacity(points.len());
	let mut length = 0.0f32;
	for (index, point) in points.iter().enumerate() {
		if index > 0 {
			length += point.distance(points[index - 1]);
		}
		along.push(length);
	}
	let emission = beam.brightness.max(0.0) * BEAM_RADIANCE;
	let params = [emission, beam.light_influence.clamp(0.0, 1.0), beam.light_emission, 0.0];
	if length < 1e-5 {
		return super::indirect::CachedBeamCurve {
			empty: true,
			y0,
			params,
			rows: Vec::new(),
			base_verts: Vec::new(),
			lit_bounds: None,
			screen_cache: None,
		};
	}
	let texture_length = if beam.texture_length.abs() > 1e-6 { beam.texture_length } else { 1e-6 };
	let max_width = beam.width0.max(beam.width1);
	let colors: [Vec3; SEQUENCE_SAMPLES] = std::array::from_fn(|k| beam.color_at(k as f32 / (SEQUENCE_SAMPLES - 1) as f32));
	let transparencies: [f32; SEQUENCE_SAMPLES] = std::array::from_fn(|k| beam.transparency_at(k as f32 / (SEQUENCE_SAMPLES - 1) as f32));
	let mut rows = Vec::with_capacity(points.len());
	let mut base_verts = if beam.face_camera { Vec::new() } else { Vec::with_capacity(points.len() * 2) };
	let mut lit_min = Vec3::splat(f32::INFINITY);
	let mut lit_max = Vec3::splat(f32::NEG_INFINITY);
	for (index, &point) in points.iter().enumerate() {
		let t = index as f32 / segments as f32;
		let f = if length > 1e-6 { along[index] / length } else { t };
		let mut tangent = bezier_tangent(ctrl, t);
		if tangent.length_squared() < 1e-10 {
			tangent = if index + 1 < points.len() { points[index + 1] - point } else { point - points[index - 1] };
		}
		let tangent = tangent.normalize_or(Vec3::X);
		let half_width = (beam.width0 + (beam.width1 - beam.width0) * f).max(0.0) * 0.5;
		let (pos_a_base, pos_b_base, normal) = if beam.face_camera {
			(Vec3::ZERO, Vec3::ZERO, Vec3::Y)
		} else {
			let side = twist(rotation0, rotation1, f);
			let normal = tangent.cross(side).normalize_or(Vec3::Y);
			(point + side * half_width, point - side * half_width, normal)
		};
		let u_base = match beam.texture_mode {
			0 => f * beam.texture_length,
			_ => along[index] / texture_length,
		};
		let color = resampled(&colors, f, |a, b, w| a.lerp(b, w));
		let opacity = 1.0 - resampled(&transparencies, f, |a, b, w| a + (b - a) * w).clamp(0.0, 1.0);
		let q = (half_width * 2.0).max(max_width * 1e-3).max(1e-6);
		let col = [color.x, color.y, color.z, opacity];
		if !beam.face_camera {
			let uq = u_base * q;
			let n: [f32; 3] = normal.into();
			base_verts.push(BeamVertex { position: pos_a_base.into(), uvq: [uq, 0.0, q], color: col, normal: n, params });
			base_verts.push(BeamVertex { position: pos_b_base.into(), uvq: [uq, q, q], color: col, normal: n, params });
			lit_min = lit_min.min(pos_a_base).min(pos_b_base);
			lit_max = lit_max.max(pos_a_base).max(pos_b_base);
		}
		rows.push(super::indirect::CachedBeamRow {
			point,
			tangent,
			half_width,
			u_base,
			color: col,
			q,
		});
	}
	let lit_bounds = (!beam.face_camera && !rows.is_empty()).then_some((lit_min, lit_max));
	super::indirect::CachedBeamCurve { empty: false, y0, params, rows, base_verts, lit_bounds, screen_cache: None }
}

/// A beam's box for the occlusion culling, where it stands before its ZOffset: its ends, widened by half its width
/// and half its CurveSize either way (cost::Analysis's).
pub(super) fn bounds(beam: &Beam) -> (Vec3, Vec3) {
	let (a, b) = (Vec3::from(beam.attachment0.translation), Vec3::from(beam.attachment1.translation));
	let reach = (beam.width0.abs().max(beam.width1.abs()) + beam.curve_size0.abs().max(beam.curve_size1.abs())) * 0.5;
	(a.min(b) - Vec3::splat(reach), a.max(b) + Vec3::splat(reach))
}

/// The box holding every point of a beam where it stands, before its ZOffset: its curve's control points (the curve
/// stays within them), widened by half its width; for a straight beam its ends and half its width.
fn extent(beam: &Beam) -> (Vec3, Vec3) {
	let points = control(beam);
	let reach = Vec3::splat(beam.width0.abs().max(beam.width1.abs()) * 0.5);
	let (low, high) = points.iter().fold((points[0], points[0]), |(low, high), point| (low.min(*point), high.max(*point)));
	(low - reach, high + reach)
}

/// A beam's cubic Bézier: P1 CurveSize0 along Attachment0's X axis, P2 CurveSize1 against Attachment1's (beam-shape:
/// curve); a straight beam is cut evenly (beam-color: gradient3-s10 keeps a vertex at 0.3).
fn control(beam: &Beam) -> [Vec3; 4] {
	let (a0, a1) = (&beam.attachment0, &beam.attachment1);
	let (start, end) = (Vec3::from(a0.translation), Vec3::from(a1.translation));
	if beam.curve_size0 == 0.0 && beam.curve_size1 == 0.0 {
		[start, start.lerp(end, 1.0 / 3.0), start.lerp(end, 2.0 / 3.0), end]
	} else {
		[start, start + Vec3::from(a0.matrix3.x_axis).normalize_or_zero() * beam.curve_size0, end - Vec3::from(a1.matrix3.x_axis).normalize_or_zero() * beam.curve_size1, end]
	}
}

/// The width direction a fraction `f` of the way from Attachment0 to Attachment1: the Y axis of
/// their rotations slerped, not a normalised lerp of the axes (beam-shape: twist), nor a slerp of
/// the Y axes alone (beam-misc: twist-diagonal, Attachment1 turned about the diagonal).
fn twist(rotation0: Quat, rotation1: Quat, f: f32) -> Vec3 {
	rotation0.slerp(rotation1, f) * Vec3::Y
}

/// An attachment's rotation (its CFrame may carry scale from an odd parent; only the axes count).
fn rotation(cframe: &glam::Affine3A) -> Quat {
	let m = cframe.matrix3;
	let x = Vec3::from(m.x_axis).normalize_or(Vec3::X);
	let y = Vec3::from(m.y_axis);
	let z = x.cross(y).normalize_or(Vec3::Z);
	Quat::from_mat3(&glam::Mat3::from_cols(x, z.cross(x), z))
}

fn bezier(p: [Vec3; 4], t: f32) -> Vec3 {
	let u = 1.0 - t;
	p[0] * (u * u * u) + p[1] * (3.0 * u * u * t) + p[2] * (3.0 * u * t * t) + p[3] * (t * t * t)
}

fn bezier_tangent(p: [Vec3; 4], t: f32) -> Vec3 {
	let u = 1.0 - t;
	(p[1] - p[0]) * (3.0 * u * u) + (p[2] - p[1]) * (6.0 * u * t) + (p[3] - p[2]) * (3.0 * t * t)
}

/// How many evenly spaced values a beam's Color and Transparency sequences are sampled into.
const SEQUENCE_SAMPLES: usize = 32;

/// A resampled sequence at `f` (0..1), linear between its samples.
fn resampled<T: Copy>(samples: &[T], f: f32, lerp: impl Fn(T, T, f32) -> T) -> T {
	let position = f.clamp(0.0, 1.0) * (samples.len() - 1) as f32;
	let index = (position.floor() as usize).min(samples.len() - 2);
	lerp(samples[index], samples[index + 1], position - index as f32)
}

/// The segments a beam is drawn with from `eye`: all of them while its farther attachment is within
/// 200 studs, then Segments · (1000 - d) / 800 rounded down (`super::distance_lod`), d that
/// attachment's distance, at least a tenth of them and at least one. Its Color and Transparency are
/// taken at those vertices only, so a beam transparent at both ends vanishes once it is down to one
/// segment (an effect's sky beams).
/// beam-lod-grid (faded beams, Segments 2 to 12, 40 to 2,350 studs; a beam's middle shows its count,
/// opaque for an even one, 1 - 1 / n for an odd one): every count, odd and even, where the rule puts
/// it, FaceCamera on or off, and a curved beam's polyline loses its corners alike; beam-lod-edges:
/// Segments 2, 3, 4 and 5 vanish between 199 and 202, 465 and 470, 597 and 603, 677 and 683 studs
/// (200, 467, 600 and 680 by the rule), at 2,000 studs Segments 18 is gone and 20 shows (the tenth),
/// beams reaching from 300 to 900 studs vanish whichever end is Attachment0 (the midpoint, 600, would
/// keep 2), and the same with the camera turned 25 degrees (the distance, not the depth);
/// beam-lod-few: a beam four times as wide alike.
pub fn lod_segments(segments: u32, start: Vec3, end: Vec3, eye: Vec3) -> usize {
	let distance = eye.distance(start).max(eye.distance(end));
	let factor = super::distance_lod(distance).max(0.1);
	((segments.clamp(1, 1024) as f32 * factor).floor() as usize).max(1)
}

/// Appends a beam's triangles (a list) seen from `eye` (`back`: the camera's backward axis); returns
/// the point it sorts by among transparent geometry: midway between its attachments, not the curve's
/// middle (beam-sort: a U-shaped beam sorts behind glass in front of its bulge), moved by ZOffset.
pub fn triangles(beam: &Beam, eye: Vec3, back: Vec3, out: &mut Vec<BeamVertex>) -> Vec3 {
	let (a0, a1) = (&beam.attachment0, &beam.attachment1);
	let start = Vec3::from(a0.translation);
	let end = Vec3::from(a1.translation);
	let control = control(beam);
	let (rotation0, rotation1) = (rotation(a0), rotation(a1));
	let y0 = rotation0 * Vec3::Y;
	let segments = lod_segments(beam.segments, start, end, eye);
	let points: Vec<Vec3> = (0..=segments).map(|index| bezier(control, index as f32 / segments as f32)).collect();
	// distance along the polyline from Attachment0
	let mut along = Vec::with_capacity(points.len());
	let mut length = 0.0;
	for (index, point) in points.iter().enumerate() {
		if index > 0 {
			length += point.distance(points[index - 1]);
		}
		along.push(length);
	}
	// a beam with both attachments on one point and no curve draws nothing (vfx-beam-zero: facing the
	// camera, flat and with its second attachment turned, where r-object's rows took their directions from
	// rounding and drew a diamond or a pinwheel; an effect's chain; 0.001 studs apart Studio draws
	// a speck, a curved one its loop)
	if length < 1e-5 {
		return (start + end) * 0.5 + back * beam.z_offset;
	}
	let emission = beam.brightness.max(0.0) * BEAM_RADIANCE;
	let params = [emission, beam.light_influence.clamp(0.0, 1.0), beam.light_emission, 0.0];
	let texture_length = if beam.texture_length.abs() > 1e-6 { beam.texture_length } else { 1e-6 };
	let max_width = beam.width0.max(beam.width1);
	// Color and Transparency as Studio samples them: 32 values at k / 31, linear in between
	// (beam-sequence: keypoints between those times lose their corners)
	let colors: Vec<Vec3> = (0..SEQUENCE_SAMPLES).map(|k| beam.color_at(k as f32 / (SEQUENCE_SAMPLES - 1) as f32)).collect();
	let transparencies: Vec<f32> = (0..SEQUENCE_SAMPLES).map(|k| beam.transparency_at(k as f32 / (SEQUENCE_SAMPLES - 1) as f32)).collect();
	let mut rows = Vec::with_capacity(points.len());
	for (index, &point) in points.iter().enumerate() {
		let t = index as f32 / segments as f32;
		// width, twist, Color and Transparency follow the distance along the beam, not the curve's
		// parameter (beam-shape: pitch's twist; beam-color: curve-gradient)
		let f = if length > 1e-6 { along[index] / length } else { t };
		let mut tangent = bezier_tangent(control, t);
		if tangent.length_squared() < 1e-10 {
			// a zero CurveSize at an end: the direction to the neighbouring point
			tangent = if index + 1 < points.len() { points[index + 1] - point } else { point - points[index - 1] };
		}
		let tangent = tangent.normalize_or(Vec3::X);
		// the width runs along the attachments' Y axes, slerped, not made perpendicular to the curve
		// (beam-shape: pitch, twist); FaceCamera turns it across the view, v = 0 on the side of
		// (camera - point) x tangent (beam-texture: facecamera from the front, back and top)
		let side = if beam.face_camera { (eye - point).cross(tangent).normalize_or(y0) } else { twist(rotation0, rotation1, f) };
		let half_width = (beam.width0 + (beam.width1 - beam.width0) * f).max(0.0) * 0.5;
		let normal = tangent.cross(side).normalize_or(Vec3::Y);
		// ZOffset moves the whole beam towards the camera along its view axis, so it also grows on
		// screen (beam-order: zoffset-oblique, 3 studs at 42 studs is 7.5 % larger)
		let toward = |position: Vec3| position + back * beam.z_offset;
		// along the beam from Attachment0: Stretch repeats the image TextureLength times over the whole
		// length, Wrap and Static every TextureLength studs (beam-texture: stretch-3, wrap-3; Static
		// equals Wrap at rest, also when the beam is moved along its line); TextureSpeed moves the
		// image towards Attachment1 by its offset in repeats
		let u = match beam.texture_mode {
			0 => f * beam.texture_length,
			_ => along[index] / texture_length,
		} - beam.texture_offset;
		let color = resampled(&colors, f, |a, b, w| a.lerp(b, w));
		let opacity = 1.0 - resampled(&transparencies, f, |a, b, w| a + (b - a) * w).clamp(0.0, 1.0);
		let q = (half_width * 2.0).max(max_width * 1e-3).max(1e-6);
		let vertex = |position: Vec3, v: f32| BeamVertex { position: toward(position).into(), uvq: [u * q, v * q, q], color: [color.x, color.y, color.z, opacity], normal: normal.into(), params };
		rows.push((vertex(point + side * half_width, 0.0), vertex(point - side * half_width, 1.0)));
	}
	for pair in rows.windows(2) {
		let ((a, b), (c, d)) = (pair[0], pair[1]);
		out.extend_from_slice(&[a, b, d, a, d, c]);
	}
	(start + end) * 0.5 + back * beam.z_offset
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn sequences_lose_corners_between_samples() {
		// a transparency spike down to 0 at 0.5 (1 at 0.45 and 0.55), between the samples at 15 / 31
		// and 16 / 31: Studio tops out at 0.318 (beam-sequence)
		let spike = |t: f32| ((t - 0.5).abs() * 20.0).min(1.0);
		let samples: Vec<f32> = (0..SEQUENCE_SAMPLES).map(|k| spike(k as f32 / (SEQUENCE_SAMPLES - 1) as f32)).collect();
		let lerp = |a: f32, b: f32, w: f32| a + (b - a) * w;
		let tip = resampled(&samples, 0.5, lerp);
		assert!((tip - 0.3226).abs() < 1e-3, "{tip}");
		assert_eq!(resampled(&samples, 0.0, lerp), 1.0);
		assert_eq!(resampled(&samples, 1.0, lerp), 1.0);
	}

	/// A Roblox client tests a beam against the view where it stands, before its ZOffset (`fixtures/draw-order.luau`
	/// "zoff" in a client: of three red beams 1.5 long at ZOffset -24 and -20, the one in view 8 studs out draws 32 out,
	/// one past the view's side 8 out and one 4 studs behind the eye, which the offset would bring into view, draw
	/// nothing).
	#[test]
	fn a_beam_out_of_view_where_it_stands_is_not_drawn_for_its_zoffset() {
		use crate::render::camera::CameraSpec;
		use crate::render::{Background, Renderer, ViewRequest};
		use crate::scene::build::{ModelBuilder, PartSpec};
		use rbx_dom_weak::InstanceBuilder;
		use rbx_dom_weak::types::{Color3, ColorSequence, ColorSequenceKeypoint};
		let state = std::env::temp_dir().join(format!("r-object-beam-view-test-{}", std::process::id()));
		std::fs::create_dir_all(&state).unwrap();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(&state) });
		let renderer = Renderer::new(crate::render::test_gpu(), assets).expect("a renderer");
		const SIZE: (u32, u32) = (160, 120);
		let spec = CameraSpec::LookAt { eye: [0.0, 0.0, 0.0], target: [0.0, 0.0, 1.0], fov: 50.0 };
		let project = spec.place(None, SIZE.0, SIZE.1).view_projection(SIZE.0 as f32 / SIZE.1 as f32);
		// (where the beam's middle stands, its ZOffset)
		let beams = [(Vec3::new(3.0, 1.0, 8.0), -24.0), (Vec3::new(7.25, -1.0, 8.0), -24.0), (Vec3::new(0.0, -1.0, -4.0), -20.0)];
		let mut model = ModelBuilder::new("Beams");
		let red = Color3::new(1.0, 0.0, 0.0);
		for (middle, z_offset) in beams {
			let holder = model.part(&PartSpec { name: "Holder".into(), cframe: glam::Affine3A::from_translation(middle), size: Vec3::splat(0.2), transparency: 1.0, cast_shadow: false, ..Default::default() });
			let end = |x: f32| InstanceBuilder::new("Attachment").with_property("CFrame", crate::scene::build::cframe(glam::Affine3A::from_translation(Vec3::new(x, 0.0, 0.0))));
			let (a, b) = (model.child(holder, end(-0.75)), model.child(holder, end(0.75)));
			model.child(
				holder,
				InstanceBuilder::new("Beam")
					.with_property("Attachment0", a)
					.with_property("Attachment1", b)
					.with_property("Color", ColorSequence { keypoints: vec![ColorSequenceKeypoint::new(0.0, red), ColorSequenceKeypoint::new(1.0, red)] })
					.with_property("FaceCamera", true)
					.with_property("Segments", 1i32)
					.with_property("LightInfluence", 0.0f32)
					.with_property("ZOffset", z_offset),
			);
		}
		let scene = crate::scene::extract::extract(&model.into_document());
		let view = ViewRequest { width: SIZE.0, height: SIZE.1, camera: spec.clone(), background: Background::Color([0.0, 0.0, 0.0]), bloom: false, ..Default::default() };
		let (images, _) = renderer.render(&scene, &[view]).unwrap();
		// each beam's middle where its offset puts it: 24 or 20 studs further along the view
		let red_at = |(middle, z_offset): (Vec3, f32)| {
			let clip = project * (middle - Vec3::Z * z_offset).extend(1.0);
			let (column, row) = (((clip.x / clip.w * 0.5 + 0.5) * SIZE.0 as f32) as usize, ((0.5 - clip.y / clip.w * 0.5) * SIZE.1 as f32) as usize);
			let pixel = &images[0].rgba[(row * SIZE.0 as usize + column) * 4..][..3];
			pixel[0] > 120 && pixel[1] < 60
		};
		assert!(red_at(beams[0]), "the beam in view, drawn where its offset puts it");
		assert!(!red_at(beams[1]), "the beam past the view's side where it stands");
		assert!(!red_at(beams[2]), "the beam behind the eye where it stands");
		drop(renderer);
		let _ = std::fs::remove_dir_all(&state);
	}

	#[test]
	fn far_beams_lose_segments() {
		// beam-lod-edges: the last distance each count kept 2 segments at and the first it had one
		let eye = Vec3::ZERO;
		let at = |distance: f32| Vec3::new(0.0, 0.0, distance);
		for (segments, kept, lost) in [(2, 199.2, 202.1), (3, 465.0, 470.0), (4, 596.7, 603.3), (5, 676.7, 683.3)] {
			assert_eq!(lod_segments(segments, at(kept), at(10.0), eye), 2, "Segments {segments} at {kept}");
			assert_eq!(lod_segments(segments, at(10.0), at(lost), eye), 1, "Segments {segments} at {lost}");
		}
		// a tenth of them however far
		assert_eq!(lod_segments(20, at(2000.0), at(2000.0), eye), 2);
		assert_eq!(lod_segments(18, at(2000.0), at(2000.0), eye), 1);
		assert_eq!(lod_segments(10, at(150.0), at(190.0), eye), 10);
	}
}
