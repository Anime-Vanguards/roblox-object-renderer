//! Per-part ids drawn into integer targets (`shaders/ids.wgsl`): each instance writes the id a
//! storage buffer gives it. Highlights use 8-bit ids at twice the output resolution
//! ([`super::highlights`]); `ViewRequest::ids` reads back which part is in front at every pixel.

use wgpu::util::DeviceExt;

use super::geometry::Vertex;
use super::pipelines::DEPTH_FORMAT;

const COMMON: &str = include_str!("../../shaders/common.wgsl");
const IDS: &str = include_str!("../../shaders/ids.wgsl");
pub const MASK_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Uint;
pub const PART_ID_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Uint;

/// A pair of id/depth pipelines matching the main pass's culling: back-face culled for single-sided
/// parts, unculled for `DoubleSided` ones (measured on Roblox client 0.748: cameras inside a
/// single-sided part see through its back faces in the main pass, in Highlights, and in Highlight
/// occlusion; `DoubleSided = true` MeshParts draw and occlude from inside).
pub struct CullPair {
	pub single: wgpu::RenderPipeline,
	pub double: wgpu::RenderPipeline,
}

impl CullPair {
	pub fn get(&self, double_sided: bool) -> &wgpu::RenderPipeline {
		if double_sided { &self.double } else { &self.single }
	}
}

pub struct IdPipelines {
	ids_layout: wgpu::BindGroupLayout,
	/// every opaque part's depth (for Highlights' DepthMode Occluded), no ids
	pub highlight_depth: CullPair,
	/// Highlight ids where nothing nearer covers them
	pub highlight_occluded: CullPair,
	/// Highlight ids over everything
	pub highlight_on_top: CullPair,
	/// the frontmost part's id
	pub part_ids: CullPair,
}

impl IdPipelines {
	pub fn new(device: &wgpu::Device, frame_layout: &wgpu::BindGroupLayout, cache: Option<&wgpu::PipelineCache>) -> Self {
		let ids_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
			label: Some("ids"),
			entries: &[wgpu::BindGroupLayoutEntry {
				binding: 0,
				visibility: wgpu::ShaderStages::VERTEX,
				ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: true }, has_dynamic_offset: false, min_binding_size: None },
				count: None,
			}],
		});
		let source = format!("{}\n{}", super::pipelines::shader_source("common.wgsl", COMMON), super::pipelines::shader_source("ids.wgsl", IDS));
		let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("ids"), source: wgpu::ShaderSource::Wgsl(source.into()) });
		let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("ids"), bind_group_layouts: &[frame_layout, &ids_layout], push_constant_ranges: &[] });
		let pipeline = |label: &str, format: wgpu::TextureFormat, write_depth: bool, compare: wgpu::CompareFunction, write_ids: bool, cull_mode: Option<wgpu::Face>| {
			device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
				label: Some(label),
				layout: Some(&layout),
				vertex: wgpu::VertexState { module: &module, entry_point: Some("vs_ids"), buffers: &[Vertex::layout()], compilation_options: Default::default() },
				primitive: wgpu::PrimitiveState { cull_mode, ..Default::default() },
				depth_stencil: Some(wgpu::DepthStencilState { format: DEPTH_FORMAT, depth_write_enabled: write_depth, depth_compare: compare, stencil: Default::default(), bias: Default::default() }),
				multisample: Default::default(),
				fragment: Some(wgpu::FragmentState {
					module: &module,
					entry_point: Some("fs_ids"),
					targets: &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: if write_ids { wgpu::ColorWrites::ALL } else { wgpu::ColorWrites::empty() } })],
					compilation_options: Default::default(),
				}),
				multiview: None,
				cache,
			})
		};
		let pair = |label: &str, format: wgpu::TextureFormat, write_depth: bool, compare: wgpu::CompareFunction, write_ids: bool| CullPair {
			single: pipeline(label, format, write_depth, compare, write_ids, Some(wgpu::Face::Back)),
			double: pipeline(&format!("{label} double-sided"), format, write_depth, compare, write_ids, None),
		};
		// reversed depth (cleared to 0, nearer is greater), as the main pass
		Self {
			highlight_depth: pair("highlight depth", MASK_FORMAT, true, wgpu::CompareFunction::GreaterEqual, false),
			highlight_occluded: pair("highlight occluded", MASK_FORMAT, false, wgpu::CompareFunction::GreaterEqual, true),
			highlight_on_top: pair("highlight on top", MASK_FORMAT, false, wgpu::CompareFunction::Always, true),
			part_ids: pair("part ids", PART_ID_FORMAT, true, wgpu::CompareFunction::GreaterEqual, true),
			ids_layout,
		}
	}

	/// A bind group of per-instance ids.
	pub fn bind_group(&self, device: &wgpu::Device, ids: &[u32]) -> wgpu::BindGroup {
		let contents: &[u32] = if ids.is_empty() { &[0] } else { ids };
		let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("ids"), contents: bytemuck::cast_slice(contents), usage: wgpu::BufferUsages::STORAGE });
		device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("ids"), layout: &self.ids_layout, entries: &[wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() }] })
	}
}

/// An id target being copied out: its buffer and row pitch in bytes.
pub struct Readback {
	pub buffer: wgpu::Buffer,
	pub bytes_per_row: u32,
}

/// An integer target and a depth buffer of the given size, and a readback buffer for the target.
pub fn targets(device: &wgpu::Device, label: &str, format: wgpu::TextureFormat, width: u32, height: u32) -> (wgpu::Texture, wgpu::TextureView, wgpu::TextureView, Readback) {
	let size = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
	let texture = device.create_texture(&wgpu::TextureDescriptor {
		label: Some(label),
		size,
		mip_level_count: 1,
		sample_count: 1,
		dimension: wgpu::TextureDimension::D2,
		format,
		usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
		view_formats: &[],
	});
	let depth = device.create_texture(&wgpu::TextureDescriptor {
		label: Some(label),
		size,
		mip_level_count: 1,
		sample_count: 1,
		dimension: wgpu::TextureDimension::D2,
		format: DEPTH_FORMAT,
		usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
		view_formats: &[],
	});
	let bytes_per_texel = format.block_copy_size(None).unwrap_or(4);
	let bytes_per_row = (width * bytes_per_texel).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
	let buffer = device.create_buffer(&wgpu::BufferDescriptor {
		label: Some(label),
		size: bytes_per_row as u64 * height as u64,
		usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
		mapped_at_creation: false,
	});
	let view = texture.create_view(&Default::default());
	let depth_view = depth.create_view(&Default::default());
	(texture, view, depth_view, Readback { buffer, bytes_per_row })
}

/// Copies an id target into its readback buffer.
pub fn copy_out(encoder: &mut wgpu::CommandEncoder, texture: &wgpu::Texture, readback: &Readback, width: u32, height: u32) {
	encoder.copy_texture_to_buffer(
		wgpu::TexelCopyTextureInfo { texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
		wgpu::TexelCopyBufferInfo { buffer: &readback.buffer, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(readback.bytes_per_row), rows_per_image: Some(height) } },
		wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
	);
}

const LAYERS: &str = include_str!("../../shaders/layers.wgsl");

/// The see-through layers' pipelines (`shaders/layers.wgsl`), made the first time a view asks for
/// them ([`super::ViewRequest::layers`]).
pub struct LayerPipelines {
	layout: wgpu::BindGroupLayout,
	/// single-sided see-through parts and decals (back faces culled, as the main pass draws them)
	single: wgpu::RenderPipeline,
	/// DoubleSided ones
	double: wgpu::RenderPipeline,
}

impl LayerPipelines {
	pub fn new(device: &wgpu::Device, frame_layout: &wgpu::BindGroupLayout, cache: Option<&wgpu::PipelineCache>) -> Self {
		let storage = |binding: u32, read_only: bool, visibility: wgpu::ShaderStages| wgpu::BindGroupLayoutEntry {
			binding,
			visibility,
			ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only }, has_dynamic_offset: false, min_binding_size: None },
			count: None,
		};
		let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
			label: Some("layers"),
			entries: &[
				storage(0, true, wgpu::ShaderStages::VERTEX),
				storage(1, false, wgpu::ShaderStages::FRAGMENT),
				storage(2, false, wgpu::ShaderStages::FRAGMENT),
				wgpu::BindGroupLayoutEntry {
					binding: 3,
					visibility: wgpu::ShaderStages::FRAGMENT,
					ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Depth, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
					count: None,
				},
			],
		});
		let source = format!("{}\n{}", super::pipelines::shader_source("common.wgsl", COMMON), super::pipelines::shader_source("layers.wgsl", LAYERS));
		let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("layers"), source: wgpu::ShaderSource::Wgsl(source.into()) });
		let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("layers"), bind_group_layouts: &[frame_layout, &layout], push_constant_ranges: &[] });
		let pipeline = |label: &str, cull_mode: Option<wgpu::Face>| {
			device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
				label: Some(label),
				layout: Some(&pipeline_layout),
				vertex: wgpu::VertexState { module: &module, entry_point: Some("vs_layers"), buffers: &[Vertex::layout()], compilation_options: Default::default() },
				primitive: wgpu::PrimitiveState { cull_mode, ..Default::default() },
				depth_stencil: None,
				multisample: Default::default(),
				// the pass's one attachment, the opaque ids, left as it is: the counts are the output
				fragment: Some(wgpu::FragmentState {
					module: &module,
					entry_point: Some("fs_layers"),
					targets: &[Some(wgpu::ColorTargetState { format: PART_ID_FORMAT, blend: None, write_mask: wgpu::ColorWrites::empty() })],
					compilation_options: Default::default(),
				}),
				multiview: None,
				cache,
			})
		};
		Self { single: pipeline("layers single-sided", Some(wgpu::Face::Back)), double: pipeline("layers double-sided", None), layout }
	}
}

/// A view's layers being copied out ([`encode_layers`]).
pub struct LayersReadback {
	pub opaque: Readback,
	pub depth: Readback,
	pub pixels: Readback,
	pub parts: Readback,
	pub part_count: u32,
}

/// What lies at every pixel of a view, for the cost of drawing it ([`super::ViewRequest::layers`]).
#[derive(Clone, Debug, Default)]
pub struct Layers {
	pub width: u32,
	pub height: u32,
	/// Per pixel, row by row: the frontmost opaque part's index in `Scene::parts` + 1 (0: none, the sky).
	pub opaque: Vec<u32>,
	/// Per pixel: that surface's depth as drawn, reversed infinite Z (`near / distance along the view`,
	/// 1 at the near plane; 0 where no opaque part is).
	pub depth: Vec<f32>,
	/// Per pixel: fragments of see-through parts and of decals in front of the opaque surface (or of
	/// the sky), each shaded and blended once.
	pub blended: Vec<u32>,
	/// Per part (index in `Scene::parts`): the fragments counted in `blended` that it and its decals
	/// shade.
	pub part_blended: Vec<u32>,
}

/// Encodes a view's [`Layers`]: the opaque parts' ids and depth (decals and see-through parts left
/// out), then every see-through part and decal counted where it lies in front of them. `owners`
/// gives each instance's part index + 1 (0: none).
#[allow(clippy::too_many_arguments)]
pub fn encode_layers(
	device: &wgpu::Device,
	encoder: &mut wgpu::CommandEncoder,
	ids: &IdPipelines,
	layers: &LayerPipelines,
	owners: &[u32],
	part_count: usize,
	frame_group: &wgpu::BindGroup,
	draws: &[super::DrawItem],
	width: u32,
	height: u32,
	profile: &super::profile::Profile,
) -> LayersReadback {
	let size = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
	let (ids_texture, ids_view, _, opaque) = targets(device, "layers opaque ids", PART_ID_FORMAT, width, height);
	let depth = device.create_texture(&wgpu::TextureDescriptor {
		label: Some("layers depth"),
		size,
		mip_level_count: 1,
		sample_count: 1,
		dimension: wgpu::TextureDimension::D2,
		format: DEPTH_FORMAT,
		usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
		view_formats: &[],
	});
	let depth_view = depth.create_view(&Default::default());
	let owners_group = ids.bind_group(device, owners);
	{
		let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
			label: Some("layers opaque"),
			color_attachments: &[Some(wgpu::RenderPassColorAttachment {
				view: &ids_view,
				depth_slice: None,
				resolve_target: None,
				ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
			})],
			depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
				view: &depth_view,
				depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0.0), store: wgpu::StoreOp::Store }),
				stencil_ops: None,
			}),
			timestamp_writes: profile.pass("layers opaque"),
			occlusion_query_set: None,
		});
		pass.set_bind_group(0, frame_group, &[]);
		pass.set_bind_group(1, &owners_group, &[]);
		for item in draws.iter().filter(|item| !item.decal && !item.highlight_only && !item.transparent) {
			pass.set_pipeline(ids.part_ids.get(item.double_sided));
			pass.set_vertex_buffer(0, item.mesh.vertex_buffer.slice(..));
			pass.set_index_buffer(item.mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
			pass.draw_indexed(item.indices.clone(), 0, item.instance..item.instance + 1);
		}
	}
	let counts = |label: &str, count: u64| {
		device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: count.max(1) * 4, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false })
	};
	let parts = counts("layers parts", part_count as u64);
	let pixels = counts("layers pixels", width as u64 * height as u64);
	encoder.clear_buffer(&parts, 0, None);
	encoder.clear_buffer(&pixels, 0, None);
	let owners_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
		label: Some("layers owners"),
		contents: bytemuck::cast_slice(if owners.is_empty() { &[0u32] } else { owners }),
		usage: wgpu::BufferUsages::STORAGE,
	});
	let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
		label: Some("layers"),
		layout: &layers.layout,
		entries: &[
			wgpu::BindGroupEntry { binding: 0, resource: owners_buffer.as_entire_binding() },
			wgpu::BindGroupEntry { binding: 1, resource: parts.as_entire_binding() },
			wgpu::BindGroupEntry { binding: 2, resource: pixels.as_entire_binding() },
			wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&depth_view) },
		],
	});
	{
		let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
			label: Some("layers see-through"),
			color_attachments: &[Some(wgpu::RenderPassColorAttachment {
				view: &ids_view,
				depth_slice: None,
				resolve_target: None,
				ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
			})],
			depth_stencil_attachment: None,
			timestamp_writes: profile.pass("layers see-through"),
			occlusion_query_set: None,
		});
		pass.set_bind_group(0, frame_group, &[]);
		pass.set_bind_group(1, &group, &[]);
		for item in draws.iter().filter(|item| !item.highlight_only && (item.transparent || item.decal)) {
			pass.set_pipeline(if item.double_sided { &layers.double } else { &layers.single });
			pass.set_vertex_buffer(0, item.mesh.vertex_buffer.slice(..));
			pass.set_index_buffer(item.mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
			match &item.runs {
				Some(runs) => {
					for run in runs.iter() {
						pass.draw_indexed(run.clone(), 0, item.instance..item.instance + 1);
					}
				}
				None => pass.draw_indexed(item.indices.clone(), 0, item.instance..item.instance + 1),
			}
		}
	}
	copy_out(encoder, &ids_texture, &opaque, width, height);
	let depth = copy_depth_out(device, encoder, "layers depth", &depth, width, height);
	let read = |label: &str, source: &wgpu::Buffer, bytes: u64, encoder: &mut wgpu::CommandEncoder| {
		let buffer = device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: bytes, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
		encoder.copy_buffer_to_buffer(source, 0, &buffer, 0, bytes);
		buffer
	};
	let pixel_bytes = width as u64 * height as u64 * 4;
	let part_bytes = part_count.max(1) as u64 * 4;
	let pixels = Readback { buffer: read("layers pixels readback", &pixels, pixel_bytes, encoder), bytes_per_row: width * 4 };
	let parts = Readback { buffer: read("layers parts readback", &parts, part_bytes, encoder), bytes_per_row: part_bytes as u32 };
	LayersReadback { opaque, depth, pixels, parts, part_count: part_count as u32 }
}

/// The part ids pass being copied out ([`encode_part_ids`]): its ids, and the depth they were kept by.
pub struct PartIdsReadback {
	pub ids: Readback,
	pub depth: Readback,
}

/// Copies a depth buffer into a readback buffer of its own, 4 bytes a texel.
fn copy_depth_out(device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, label: &str, depth: &wgpu::Texture, width: u32, height: u32) -> Readback {
	let bytes_per_row = (width * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
	let buffer = device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: bytes_per_row as u64 * height as u64, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
	encoder.copy_texture_to_buffer(
		wgpu::TexelCopyTextureInfo { texture: depth, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::DepthOnly },
		wgpu::TexelCopyBufferInfo { buffer: &buffer, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(bytes_per_row), rows_per_image: Some(height) } },
		wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
	);
	Readback { buffer, bytes_per_row }
}

/// Encodes which part is in front at every pixel (`part ids`: each drawn part's index + 1, 0 for none)
/// at `width` x `height`, opaque and transparent parts alike, decals not, and that surface's depth
/// (reversed infinite Z as [`Layers::depth`]; 0 where the pass drew nothing).
pub fn encode_part_ids(
	device: &wgpu::Device,
	encoder: &mut wgpu::CommandEncoder,
	pipelines: &IdPipelines,
	(frame_group, ids): (&wgpu::BindGroup, &wgpu::BindGroup),
	draws: &[super::DrawItem],
	(width, height): (u32, u32),
	profile: &super::profile::Profile,
) -> PartIdsReadback {
	let (texture, view, _, readback) = targets(device, "part ids", PART_ID_FORMAT, width, height);
	// a depth buffer of its own: this one is copied out
	let depth = device.create_texture(&wgpu::TextureDescriptor {
		label: Some("part ids depth"),
		size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
		mip_level_count: 1,
		sample_count: 1,
		dimension: wgpu::TextureDimension::D2,
		format: DEPTH_FORMAT,
		usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
		view_formats: &[],
	});
	let depth_view = depth.create_view(&Default::default());
	{
		let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
			label: Some("part ids"),
			color_attachments: &[Some(wgpu::RenderPassColorAttachment {
				view: &view,
				depth_slice: None,
				resolve_target: None,
				ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
			})],
			depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
				view: &depth_view,
				depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0.0), store: wgpu::StoreOp::Store }),
				stencil_ops: None,
			}),
			timestamp_writes: profile.pass("part ids"),
			occlusion_query_set: None,
		});
		pass.set_bind_group(0, frame_group, &[]);
		pass.set_bind_group(1, ids, &[]);
		for item in draws.iter().filter(|item| !item.decal && !item.highlight_only) {
			pass.set_pipeline(pipelines.part_ids.get(item.double_sided));
			pass.set_vertex_buffer(0, item.mesh.vertex_buffer.slice(..));
			pass.set_index_buffer(item.mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
			pass.draw_indexed(item.indices.clone(), 0, item.instance..item.instance + 1);
		}
	}
	copy_out(encoder, &texture, &readback, width, height);
	PartIdsReadback { ids: readback, depth: copy_depth_out(device, encoder, "part ids depth", &depth, width, height) }
}


#[cfg(test)]
mod tests {
	use std::sync::Arc;

	use glam::{Affine3A, Vec3};

	use crate::render::camera::CameraSpec;
	use crate::render::{Background, Renderer, ViewRequest};
	use crate::scene::build::{ModelBuilder, PartSpec};

	/// An opaque wall with two see-through sheets in front of it (one over its left half, one over all
	/// of it) and one behind it: the wall is the opaque part where it is, the sheets in front count once
	/// per pixel they cover, the one behind never, and the sky past the wall's edges has no opaque part.
	#[test]
	fn layers_count_the_see_through_fragments_in_front_of_the_opaque_part() {
		let state = std::env::temp_dir().join(format!("r-object-layers-test-{}", std::process::id()));
		let gpu = crate::render::test_gpu();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(&state) });
		let renderer = Renderer::new(gpu, assets).expect("a renderer");
		let mut model = ModelBuilder::new("Layers");
		let at = |x: f32, z: f32| Affine3A::from_translation(Vec3::new(x, 0.0, z));
		let wall_ref = model.part(&PartSpec { name: "Wall".into(), size: Vec3::new(8.0, 8.0, 1.0), ..Default::default() });
		// a decal on the wall's face toward the camera (Back, +Z): a blended layer of the wall's own, at
		// its depth; one on the face away from it (Front) is hidden
		std::fs::create_dir_all(&state).unwrap();
		let image = state.join("decal.png");
		crate::output::write_png(&image, 4, 4, &[255u8; 64], true).unwrap();
		for face in [2, 5] {
			model.child(wall_ref, rbx_dom_weak::InstanceBuilder::new("Decal").with_property("Texture", rbx_dom_weak::types::ContentId::from(image.display().to_string())).with_property("Face", rbx_dom_weak::types::Enum::from_u32(face)));
		}
		model.part(&PartSpec { name: "Left".into(), cframe: at(-2.0, 2.0), size: Vec3::new(4.0, 8.0, 0.2), transparency: 0.5, ..Default::default() });
		model.part(&PartSpec { name: "All".into(), cframe: at(0.0, 3.0), size: Vec3::new(8.0, 8.0, 0.2), transparency: 0.8, ..Default::default() });
		model.part(&PartSpec { name: "Behind".into(), cframe: at(0.0, -3.0), size: Vec3::new(8.0, 8.0, 0.2), transparency: 0.5, ..Default::default() });
		let scene = crate::scene::extract::extract(&model.into_document());
		let index = |name: &str| scene.parts.iter().position(|part| part.path.ends_with(name)).unwrap_or_else(|| panic!("{name} in the scene"));
		let (wall, left, all, behind) = (index("Wall"), index("Left"), index("All"), index("Behind"));
		let view = ViewRequest { width: 96, height: 64, msaa: 1, bloom: false, layers: true, background: Background::Sky, camera: CameraSpec::LookAt { eye: [0.0, 0.0, 30.0], target: [0.0; 3], fov: 30.0 }, ..Default::default() };
		let (images, _) = renderer.render(&scene, std::slice::from_ref(&view)).expect("a render");
		let layers = images[0].layers.as_ref().expect("the layers");
		assert_eq!((layers.width, layers.height, layers.opaque.len(), layers.depth.len(), layers.blended.len()), (96, 64, 96 * 64, 96 * 64, 96 * 64));
		let at_pixel = |x: u32, y: u32| (y * 96 + x) as usize;
		// the wall's left half (behind both sheets), right half (behind one), and the sky beside it
		let (left_half, right_half, sky) = (at_pixel(40, 32), at_pixel(56, 32), at_pixel(2, 32));
		assert_eq!(layers.opaque[left_half], wall as u32 + 1);
		assert_eq!(layers.opaque[right_half], wall as u32 + 1);
		assert_eq!(layers.opaque[sky], 0);
		assert!(layers.depth[left_half] > 0.0 && layers.depth[sky] == 0.0, "depth {} at the wall, {} at the sky", layers.depth[left_half], layers.depth[sky]);
		// the decal on the wall's face, one sheet or two
		assert_eq!((layers.blended[left_half], layers.blended[right_half], layers.blended[sky]), (3, 2, 0));
		assert_eq!(layers.part_blended[behind], 0, "the sheet behind the wall is hidden");
		let wall_pixels = layers.opaque.iter().filter(|&&id| id == wall as u32 + 1).count() as u32;
		assert_eq!(layers.part_blended[wall], wall_pixels, "the wall's decal over its whole face toward the camera, the other hidden");
		let total: u32 = layers.blended.iter().sum();
		assert_eq!(layers.part_blended[left] + layers.part_blended[all] + layers.part_blended[wall], total, "each part's fragments add up to the pixels' layers");
		assert!(layers.part_blended[all] > layers.part_blended[left] * 3 / 2, "the full sheet covers about twice the half one");
		// the layers alone (ViewRequest::layers_only: no image drawn) are the same numbers, at this camera, one
		// inside the scene, under levels of detail, and with a part moved between the two
		let same = |scene: &crate::scene::Scene, view: &ViewRequest, what: &str| {
			let (whole, _) = renderer.render(scene, std::slice::from_ref(view)).expect("a render");
			let alone = ViewRequest { layers_only: true, ..view.clone() };
			let (images, _) = renderer.render(scene, std::slice::from_ref(&alone)).expect("a render of the layers alone");
			assert!(images[0].rgba.is_empty() && !whole[0].rgba.is_empty(), "{what}: no image with the layers alone");
			let (a, b) = (whole[0].layers.as_ref().expect("the layers"), images[0].layers.as_ref().expect("the layers alone"));
			assert_eq!((a.width, a.height), (b.width, b.height), "{what}");
			assert!(a.opaque == b.opaque, "{what}: the opaque parts differ");
			assert!(a.depth.iter().map(|depth| depth.to_bits()).eq(b.depth.iter().map(|depth| depth.to_bits())), "{what}: the depths differ");
			assert!(a.blended == b.blended && a.part_blended == b.part_blended, "{what}: the see-through layers differ");
			a.opaque.iter().filter(|id| **id > 0).count()
		};
		assert!(same(&scene, &view, "the wall") > 500);
		let inside = ViewRequest { camera: CameraSpec::LookAt { eye: [1.0, 0.5, 2.5], target: [-3.0, 0.0, -8.0], fov: 70.0 }, width: 128, height: 72, ..view.clone() };
		same(&scene, &inside, "between the sheets");
		let detailed = ViewRequest { lod: Some(crate::lod::Lod { quality: 3, cull: true }), ..view.clone() };
		same(&scene, &detailed, "under levels of detail");
		let orbit = ViewRequest { camera: CameraSpec::default(), ..view.clone() };
		same(&scene, &orbit, "the default orbit");
		let mut moved = scene.clone();
		Arc::make_mut(&mut moved.parts[left]).cframe.translation.x += 3.0;
		same(&moved, &view, "a sheet moved");
		let _ = std::fs::remove_dir_all(&state);
	}

	/// A camera inside a single-sided Part sees through its back faces in `part_ids` (`--ids`) and
	/// `layers` just as it does in the main pass; a `DoubleSided` part keeps its back faces in both.
	#[test]
	fn camera_inside_single_sided_part_culls_back_faces_in_ids_and_layers() {
		let state = std::env::temp_dir().join(format!("r-object-inside-ids-test-{}", std::process::id()));
		let gpu = crate::render::test_gpu();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(&state) });
		let renderer = Renderer::new(gpu, assets).expect("a renderer");
		let mut model = ModelBuilder::new("Inside");
		model.part(&PartSpec { name: "Enclosure".into(), size: Vec3::splat(4.0), color: [0, 0, 255], ..Default::default() });
		model.part(&PartSpec { name: "Backdrop".into(), cframe: Affine3A::from_translation(Vec3::new(0.0, 0.0, -10.0)), size: Vec3::new(40.0, 40.0, 1.0), color: [255, 0, 0], ..Default::default() });
		let mut scene = crate::scene::extract::extract(&model.into_document());
		let enclosure = scene.parts.iter().position(|part| part.path.ends_with("Enclosure")).unwrap();
		let backdrop = scene.parts.iter().position(|part| part.path.ends_with("Backdrop")).unwrap();
		let view = ViewRequest {
			width: 64,
			height: 64,
			msaa: 1,
			bloom: false,
			ids: true,
			layers: true,
			background: Background::Sky,
			camera: CameraSpec::LookAt { eye: [0.0, 0.0, 0.0], target: [0.0, 0.0, -10.0], fov: 70.0 },
			..Default::default()
		};
		let (images, _) = renderer.render(&scene, std::slice::from_ref(&view)).expect("single-sided render");
		let center = 32 * 64 + 32;
		assert_eq!(images[0].ids.as_ref().unwrap()[center], backdrop as u32 + 1, "single-sided enclosure back faces must not claim part_ids");
		assert_eq!(images[0].layers.as_ref().unwrap().opaque[center], backdrop as u32 + 1, "single-sided enclosure back faces must not claim opaque layers");
		let pixel = &images[0].rgba[center * 4..center * 4 + 3];
		assert!(pixel[0] > 120 && pixel[2] < 60, "expected red backdrop through single-sided enclosure, got {pixel:?}");

		// A DoubleSided enclosure draws its back faces in RGBA, part_ids, and layers.
		Arc::make_mut(&mut scene.parts[enclosure]).double_sided = true;
		let (images, _) = renderer.render(&scene, std::slice::from_ref(&view)).expect("double-sided render");
		assert_eq!(images[0].ids.as_ref().unwrap()[center], enclosure as u32 + 1, "DoubleSided enclosure back faces must appear in part_ids");
		assert_eq!(images[0].layers.as_ref().unwrap().opaque[center], enclosure as u32 + 1, "DoubleSided enclosure back faces must appear in opaque layers");
		let pixel = &images[0].rgba[center * 4..center * 4 + 3];
		assert!(pixel[2] > 100 && pixel[0] < 60, "expected blue DoubleSided enclosure interior, got {pixel:?}");
		let _ = std::fs::remove_dir_all(&state);
	}
}
