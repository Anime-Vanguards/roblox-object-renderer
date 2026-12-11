//! ParticleEmitters (notes/render.md "Particles"): a deterministic, seeded snapshot of each emitter's
//! steady state (Studio's own particles are random), turned into quads for every view on the CPU
//! (their orientation depends on the camera) and drawn with the transparent geometry into the
//! √-space scene target.

use std::collections::{HashMap, VecDeque};
use std::ops::Range;
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Quat, Vec3};
use wgpu::util::DeviceExt;

use super::camera::Camera;
use super::pipelines::{DEPTH_FORMAT, HDR_FORMAT, Maker, SAMPLE_COUNTS};
use super::resources::TextureUse;
use crate::scene::particles::{ParticleEmitter, color_at, cylinder_beyond, number_at, number_integral};
use crate::scene::Scene;

const COMMON: &str = include_str!("../../shaders/common.wgsl");
const PARTICLE: &str = include_str!("../../shaders/particle.wgsl");
const LEGACY: &str = include_str!("../../shaders/legacy.wgsl");

/// Unlit particles emit Color² · Brightness at this radiance, like beams and sky texels.
pub const PARTICLE_RADIANCE: f32 = 1.935;

/// No emitter keeps more particles than this in a snapshot.
const MAX_PARTICLES: usize = 4096;

/// A VelocityParallel or VelocityPerpendicular particle moving at most this many studs a second draws
/// nothing (particle-slow-orient: at Speed 0 Studio shows nothing, at 0.0635 they turn as faster ones;
/// particle-slow-speeds: arrows at 0.0005 draw; `fixtures/particle-probes.luau` "slow" in a Roblox
/// client, 0.747: none at 1e-4 or below and every one from 1.1e-4, along the world's axes, (1, 1, 1),
/// towards the camera and across it, flying or frozen, parallel and perpendicular alike; along (1, 1, 0)
/// one at 1e-4 a rounding over. By the speed it has then: ones slowed by Drag from 1 stud a second go
/// once under it, Drag 13 kept at 1.06e-4 a second in, 13.3 gone at 8.6e-5). Effects in models scaled
/// down keep their tiny speeds: a game's black hole, at Scale 0.01, has three Brightness-22 flipbooks
/// at 1.8e-5 to 2.8e-5 studs a second that the client never draws, and r-object drew them.
const SLOWEST_ORIENTED: f32 = 1e-4;

/// A Random flipbook's phase for each of an emitter's first 256 particles, in 120ths of a step (its
/// particle `index`: [`flipbook`]): a Roblox client steps particle `index` at floor(age · FlipbookFramerate +
/// phase), the phase the same for that index in every emitter and session (0.747 on the sim's exact
/// 60-frames-a-second clock, `fixtures/playback-timing.luau` "random": 64 emitters at once per index,
/// framerate 1, each index in two sessions alike to the 60th of a step; a held-out session of fresh
/// emitters and other indices alike). The middles of the measured 60ths are kept, and 0 where a particle
/// stepped as if its phase were none (indices 9, 11 and 118: a step at a whole frame shows the step
/// before, as an unblended Loop's does). Indices 128-255 are their own, not 0-127's again (in two
/// sessions, 128 indices alike to the 60th); a particle's other random draws leave its phase as it is
/// (emitters with a random Lifetime, Speed and SpreadAngle step indices 0-3 and 128-131 at these). The
/// phases are not random: consecutive indices lie about 29/60 of a step apart and every other one
/// within a few 60ths, but no generator gives them (xorshift, murmur, Wang, PCG and other hashes of the
/// index with any 17-bit salt, read as top, low or modular bits; xorshift and sine hashes, mt19937,
/// minstd and PCG streams). Past index 255 the phase is the particle's own random draw.
const RANDOM_PHASES: [u8; 256] = [
	51, 97, 35, 13, 71, 117, 53, 17, 75, 0, 57, 0, 57, 115, 51, 3, //
	61, 119, 55, 23, 79, 17, 75, 27, 83, 21, 79, 79, 9, 73, 3, 81, //
	13, 77, 7, 101, 33, 95, 27, 105, 37, 99, 31, 53, 113, 47, 107, 87, //
	27, 81, 21, 1, 61, 117, 55, 37, 95, 31, 89, 9, 67, 3, 61, 43, //
	101, 39, 95, 79, 15, 73, 9, 113, 49, 107, 43, 23, 79, 21, 79, 57, //
	115, 55, 113, 91, 29, 89, 27, 5, 63, 3, 61, 101, 33, 99, 31, 15, //
	67, 13, 65, 49, 101, 47, 99, 83, 15, 81, 13, 9, 69, 113, 51, 21, //
	79, 3, 63, 79, 17, 61, 0, 89, 29, 73, 11, 85, 23, 69, 5, 97, //
	35, 81, 17, 35, 91, 17, 75, 45, 103, 29, 85, 95, 33, 89, 27, 107, //
	43, 101, 39, 43, 101, 39, 95, 55, 113, 49, 107, 53, 105, 47, 99, 65, //
	117, 59, 111, 1, 53, 117, 47, 13, 65, 7, 59, 73, 21, 81, 31, 83, //
	33, 93, 41, 81, 29, 89, 39, 91, 41, 101, 49, 33, 95, 41, 105, 43, //
	107, 53, 117, 41, 103, 49, 113, 51, 115, 61, 3, 105, 47, 119, 61, 117, //
	59, 9, 73, 113, 55, 5, 69, 3, 67, 17, 81, 63, 3, 77, 17, 75, //
	15, 87, 29, 71, 11, 83, 25, 81, 23, 95, 37, 21, 89, 19, 87, 25, //
	93, 23, 91, 29, 97, 27, 95, 33, 101, 31, 99, 101, 43, 99, 41, 105, //
];

/// Marsaglia's xorshift32 (shifts 13, 17, 5): a Random flipbook's frame is this of its particle's key
/// ([`flipbook`]) modulo the frame count.
fn xorshift32(mut x: u32) -> u32 {
	x ^= x << 13;
	x ^= x >> 17;
	x ^= x << 5;
	x
}

/// Seconds within which a particle's age counts as reaching its Lifetime ([`particle`]): f32 frame times
/// land a few microseconds either side of a whole frame, and a client's 0.0667 s Lifetime ends at 4 frames
/// (66.667 ms), as if it counted in coarser steps (whole milliseconds would do).
const AGE_EDGE: f32 = 1e-4;

/// The longest a particle lives, whatever its emitter's Lifetime (seconds): a Roblox client draws a particle
/// of a longer Lifetime as one of 20 s, its sequences over life, its OneShot sheet and its end alike, though
/// the property keeps its value (fixtures/particle-probes.luau "life20" in a 0.747 client on its exact frame
/// clock: sheets of Lifetime 20.5, 21, 25, 30 and 1000 show Lifetime 20's frame at 3 s, 19.5 its own;
/// Transparency 0 -> 1 over a Lifetime of 1000 half faded at 10 s, as over 20; Lifetimes 30 and 1000 drawn at
/// 19.8 s and gone at 20.2; a Lifetime read back as the file or a script set it, 1000 or 30-40).
pub(crate) const LONGEST_LIFE: f32 = 20.0;

/// Seconds within which a frozen particle's spawning-clock age still counts as within its Lifetime
/// ([`particle`]).
const LIFE_EDGE: f32 = 1e-5;

/// How far past a whole frame an unblended OneShot, Loop or PingPong flipbook's position must be to show
/// that frame: a Roblox client shows the frame before at a whole one (render::particles::flipbook).
const FRAME_REACHED: f32 = 1e-4;

/// Soft particles: a particle's opacity fades in over this many times its Size of view depth in front
/// of the surface behind it (particle-soft, particle-soft-size: linear, exactly one Size).
const SOFT_DEPTH: f32 = 1.0;

/// A flat quad (VelocityPerpendicular, VelocityParallel) does not fade that way, or only within this many studs: an attack's
/// ground ring or scorch mark a fraction of a stud over the floor draws plainly in the engine, where fading over its Size
/// left almost nothing (notes/render.md).
const FLAT_SOFT_DEPTH: f32 = 1e-3;

/// Huge particles fade by their Size alone (vfx-particle-cover, -cover2: a white square covering the
/// view, 6, 60 or 600 studs off, shows 0.99 / 0.94 / 0.83 / 0.65 / 0.50 / 0.30 / 0.11 / 0.01 of itself
/// at Size 1,000 / 3,000 / 10,000 / 20,000 / 30,000 / 45,000 / 60,000 / 70,000 and none beyond;
/// 1 - (Size / 67,441)^0.883 within 0.010 rms. One effect's Flares1 grows to 124,113 studs:
/// r-object drew it over the whole view, Studio nothing).
fn huge_fade(size: f32) -> f32 {
	(1.0 - (size.max(0.0) / 67_441.0).powf(0.883)).clamp(0.0, 1.0)
}

/// The most a view's particles may cover, in viewports' worth of blended pixels: beyond it every
/// emitter is thinned evenly, so that no render pass runs long (a GPU pass of seconds can reset the
/// driver for every application). Studio thins nothing (particle-overdraw: 50 to 600 faint particles
/// over the whole view add up in full), so the cap only guards the driver: 4,096 views is 0.35 s of
/// blending at 4K on a 16 GB GPU. A character's aura covers about 6, an orb 1.2, a cutscene's
/// explosion 200-280, its steady emitters 730.
pub const MAX_OVERDRAW: f32 = 4096.0;
/// The seeds of each particle's fixed draws against the thinnings' shares (`thinned`), mixed with its
/// emitter's: the overdraw cap's, the far Rate's.
const OVERDRAW_SEED: u64 = 0x6F76_6572_6472_6177;
const RATE_SEED: u64 = 0x7261_7465_5F6C_6F64;
/// The share of a thinning's kept particles that fade (`thinned`).
const THIN_MARGIN: f32 = 0.2;

/// How many evenly spaced values Size, Squash, Transparency and Color are sampled into.
const SEQUENCE_SAMPLES: usize = 32;

/// A VelocityPerpendicular particle moving within this angle (radians) of straight up or down takes
/// its image's turn from its emitter's frame (`quads`): an effect's portal, 4.4e-8 off, draws nothing in
/// Studio, a copy turned 1e-6 off draws as one tilted by that (vfx-tilt).
const VERTICAL: f32 = 2.5e-7;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct ParticleVertex {
	pub position: [f32; 3],
	/// This corner's texture coordinates in the current flipbook frame (xy) and the next (zw).
	pub uv: [f32; 4],
	/// sRGB Color and opacity (1 - Transparency).
	pub color: [f32; 4],
	/// Towards the camera, for LightInfluence (xyz), and the depth over which the particle fades
	/// in front of what is behind it (w, studs: soft particles).
	pub normal: [f32; 4],
	/// x emission (Brightness · PARTICLE_RADIANCE), y LightInfluence, z LightEmission, w the blend
	/// towards the next flipbook frame.
	pub params: [f32; 4],
	/// x the most light emitted per channel (the emitter's cap), y the share by which the texel's colour
	/// is mixed towards white (Fire's sparks), z and w the width and threshold of the texel alpha that
	/// shows (z 0: the alpha as is).
	pub extra: [f32; 4],
	/// The emitter's ZOffset: how far towards the camera, along its axis, the shader moves this
	/// corner's depth (`vs_particle`), the corner staying where it is on screen.
	pub z_offset: f32,
}

impl ParticleVertex {
	const ATTRIBUTES: [wgpu::VertexAttribute; 7] = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4, 5 => Float32x4, 6 => Float32];

	fn layout() -> wgpu::VertexBufferLayout<'static> {
		wgpu::VertexBufferLayout { array_stride: std::mem::size_of::<ParticleVertex>() as u64, step_mode: wgpu::VertexStepMode::Vertex, attributes: &Self::ATTRIBUTES }
	}
}

/// A [`ParticleVertex`]'s layers ([`QuadLayers`]), in a buffer of their own that only emitters with layers fill, one for
/// one with their particle vertices: where the corner reads the detail (xy) and the warp (zw); the corner in its
/// flipbook frame (xy) and the frame's size in the sheet (zw); the matrices (by columns) from a warp vector to the move
/// of the frame's read and of the detail's; AlphaErosion, and 1 where the detail and the warp draw.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct LayerVertex {
	pub layer_uv: [f32; 4],
	pub local: [f32; 4],
	pub warp_base: [f32; 4],
	pub warp_detail: [f32; 4],
	pub layer: [f32; 4],
}

impl LayerVertex {
	const ATTRIBUTES: [wgpu::VertexAttribute; 5] = wgpu::vertex_attr_array![7 => Float32x4, 8 => Float32x4, 9 => Float32x4, 10 => Float32x4, 11 => Float32x4];

	fn layout() -> wgpu::VertexBufferLayout<'static> {
		wgpu::VertexBufferLayout { array_stride: std::mem::size_of::<LayerVertex>() as u64, step_mode: wgpu::VertexStepMode::Vertex, attributes: &Self::ATTRIBUTES }
	}
}

/// One particle of a snapshot.
#[derive(Clone, Copy, Debug)]
pub struct Particle {
	pub position: Vec3,
	/// How far it moved since it spawned.
	pub moved: Vec3,
	pub velocity: Vec3,
	pub age: f32,
	/// Side of the square, studs, and Squash.
	pub size: f32,
	pub squash: f32,
	/// Degrees, clockwise on screen.
	pub rotation: f32,
	/// sRGB.
	pub color: Vec3,
	pub opacity: f32,
	/// Flipbook frame, the next one and the blend towards it.
	pub frames: (u32, u32, f32),
	/// Emitted by Rate, not by Emit (`quads` thins those far off).
	pub rate: bool,
	/// Its emission's stream (Rate's count up from 1, bursts from 2^40): which particle it is from frame
	/// to frame, whatever dies around it (`quads` thins by it).
	pub stream: u64,
}

/// A particle's layers at its age (crate::scene::particles::Layers): each drawn layer's pose, the warp's strengths and
/// AlphaErosion ([`particle_layers`]).
#[derive(Clone, Copy, Debug, Default)]
pub struct ParticleLayers {
	pub detail: Option<LayerPose>,
	pub warp: Option<LayerPose>,
	pub base_warp: f32,
	pub detail_warp: f32,
	pub erosion: f32,
}

/// How a layer lies over its particle's quad: its Size and Squash, its clockwise turn in degrees and how far it has
/// scrolled, in its texture's widths.
#[derive(Clone, Copy, Debug, Default)]
pub struct LayerPose {
	pub size: f32,
	pub squash: f32,
	pub turn: f32,
	pub scroll: glam::Vec2,
}

impl LayerPose {
	/// The layer's texture coordinates as a function of a point of the unturned quad (0..1 across, 0..1 down, its middle
	/// at 0.5): its linear part (columns) and where the middle lands. Squashed as a particle is ([`squash_stretch`]),
	/// turned clockwise on screen, scaled about the middle, then scrolled.
	fn mapping(&self) -> (glam::Mat2, glam::Vec2) {
		let stretch = squash_stretch(self.squash);
		// Size 0 reads the texture's smallest mip, its mean colour (particle-layers' detail-size0)
		let size = self.size.max(1e-4);
		let (sin, cos) = self.turn.to_radians().sin_cos();
		// the texture point a screen point shows, the image turned clockwise (y down): its transpose turns back
		let unturn = glam::Mat2::from_cols(glam::Vec2::new(cos, -sin), glam::Vec2::new(sin, cos));
		let scale = glam::Mat2::from_diagonal(glam::Vec2::new(stretch / size, 1.0 / (size * stretch)));
		(scale * unturn, glam::Vec2::splat(0.5) + self.scroll)
	}

	/// A vector of the layer's texture turned onto the screen with it (y down).
	fn turned(&self) -> glam::Mat2 {
		let (sin, cos) = self.turn.to_radians().sin_cos();
		glam::Mat2::from_cols(glam::Vec2::new(cos, sin), glam::Vec2::new(-sin, cos))
	}
}

/// How much Squash s stretches a quad's height and narrows its width: by 1 + s, or for s < 0 squashed to 1 / (1 - s)
/// (particle-basic: arrow-squash 0.5 is 1.52 tall and 0.65 wide; particle-orient: -0.5 the reverse, 1 and 2 stretch 2
/// and 3 times)
fn squash_stretch(squash: f32) -> f32 {
	if squash >= 0.0 { 1.0 + squash } else { 1.0 / (1.0 - squash) }
}

/// SplitMix64: a small, fast, seedable generator (the snapshot only needs to be repeatable).
struct Rng(u64);

impl Rng {
	fn new(seed: u64, stream: u64) -> Self {
		let mut rng = Rng(seed ^ stream.wrapping_mul(0x9E37_79B9_7F4A_7C15));
		rng.next();
		rng
	}

	fn next(&mut self) -> u64 {
		self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
		let mut z = self.0;
		z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
		z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
		z ^ (z >> 31)
	}

	/// Uniform in [0, 1).
	fn unit(&mut self) -> f32 {
		(self.next() >> 40) as f32 / (1u64 << 24) as f32
	}

	fn range(&mut self, (min, max): (f32, f32)) -> f32 {
		min + (max - min) * self.unit()
	}
}

/// The face normals of `Enum.NormalId`.
const NORMALS: [Vec3; 6] = [Vec3::X, Vec3::Y, Vec3::Z, Vec3::NEG_X, Vec3::NEG_Y, Vec3::NEG_Z];

/// A Cylinder's and a Disc's frame in the part for each EmissionDirection (`Enum.NormalId` order):
/// its X axis, the Cylinder's (from its full end to the one ShapePartial scales), and its Y axis, the
/// direction itself, across the Disc (particle-shape-partial: cones from each face; Top keeps the
/// part's axes, Bottom turns them about X, the four sides put Z up).
const SHAPE_FRAMES: [[Vec3; 3]; 6] = [
	[Vec3::Z, Vec3::X, Vec3::Y],
	[Vec3::X, Vec3::Y, Vec3::Z],
	[Vec3::NEG_X, Vec3::Z, Vec3::Y],
	[Vec3::NEG_Z, Vec3::NEG_X, Vec3::Y],
	[Vec3::X, Vec3::NEG_Y, Vec3::NEG_Z],
	[Vec3::X, Vec3::NEG_Z, Vec3::Y],
];

/// Where along a Cylinder's axis a particle starts (0 at its full end, 1 at the end ShapePartial
/// scales) and the radius's scale there, for a uniform `u`: the scale runs linearly from 1 to
/// ShapePartial, through 0 and out again for a negative one (particle-shape-taper: -0.5 closes two
/// thirds along and opens to 0.3 of the radius by the end).
///
/// From ShapePartial 0 to 1 Studio does not spread them evenly: it takes a scale σ evenly between
/// ShapePartial and 1 and puts the particle as far along the axis as the share of the volume (the
/// side's area for the surface style) between the narrow end and the scale σ, so
/// t = (σ³ - p³) / (1 - p³), (σ² - p²) / (1 - p²) on the side: a cone (0) crowds its full end as u³
/// (a fifth of its particles in the first 1 % of its length, the rest thinning towards the tip but
/// never gone; particle-cylinder-axis: 2000 faint particles per Cylinder, their light along the axis
/// read as counts, Studio's quantiles of the cone 0.002 / 0.020 / 0.100 / 0.316 / 0.728 at 0.1 / 0.3 /
/// 0.5 / 0.7 / 0.9 where u³ gives 0.001 / 0.027 / 0.125 / 0.343 / 0.729 and an even spread 0.035 /
/// 0.112 / 0.206 / 0.331 / 0.536; the side's u²: 0.013 / 0.085 / 0.239 / 0.470 / 0.811 against
/// 0.01 / 0.09 / 0.25 / 0.49 / 0.81), and near 1 it is all but even (0.75 and 0.9 within 0.02 of an
/// even spread's quantiles). Past 1 and below 0 a client carries the Cylinder on past its wider end,
/// the radius still growing linearly, and crowds particles there, densest at the far side
/// ([`cylinder_beyond`]'s measured quantiles; 14 of one game's Cylinders are above 1, none below
/// 0): ShapePartial 2 puts 39 % of them up to a tenth of the length past its wide end, where an even
/// spread over the volume kept them all inside.
fn taper(partial: f32, surface: bool, u: f32) -> (f32, f32) {
	if (partial - 1.0).abs() < 1e-3 {
		return (u, 1.0);
	}
	if (0.0..1.0).contains(&partial) {
		let power = if surface { 2 } else { 3 };
		let sigma = partial + (1.0 - partial) * u;
		let along = (sigma.powi(power) - partial.powi(power)) / (1.0 - partial.powi(power));
		return (along, 1.0 + (partial - 1.0) * along);
	}
	let along = cylinder_beyond(partial, surface, u);
	(along, 1.0 + (partial - 1.0) * along)
}

/// Rings and segments of a Sphere shape's polygon ball.
const SPHERE_STEPS: usize = 15;

/// A Sphere shape's polygon ball in part space, scaled to the part: its vertices ring by ring from the
/// emission direction's pole, and the running area of the one triangle each cell is drawn from.
struct SphereMesh {
	vertices: [[Vec3; SPHERE_STEPS + 1]; SPHERE_STEPS + 1],
	running: [f32; SPHERE_STEPS * SPHERE_STEPS],
}

impl SphereMesh {
	fn new(partial: f32, direction: u32, half: Vec3) -> Self {
		let [x, y, z] = SHAPE_FRAMES[direction.min(5) as usize];
		let mut vertices = [[Vec3::ZERO; SPHERE_STEPS + 1]; SPHERE_STEPS + 1];
		for (ring, row) in vertices.iter_mut().enumerate() {
			let polar = std::f32::consts::PI * partial * ring as f32 / SPHERE_STEPS as f32;
			for (segment, vertex) in row.iter_mut().enumerate() {
				let azimuth = (12.0 + 24.0 * segment as f32).to_radians();
				*vertex = (x * (polar.sin() * azimuth.cos()) + y * polar.cos() + z * (polar.sin() * azimuth.sin())) * half;
			}
		}
		let mut running = [0.0; SPHERE_STEPS * SPHERE_STEPS];
		let mut total = 0.0;
		for (cell, sum) in running.iter_mut().enumerate() {
			let (ring, segment) = (cell / SPHERE_STEPS, cell % SPHERE_STEPS);
			let [a, b, c] = Self::triangle(&vertices, ring, segment);
			total += (b - a).cross(c - a).length();
			*sum = total;
		}
		SphereMesh { vertices, running }
	}

	/// The triangle drawn from in a cell: its first vertex on the ring nearer the pole, the other two on
	/// the next ring, along the azimuth.
	fn triangle(vertices: &[[Vec3; SPHERE_STEPS + 1]; SPHERE_STEPS + 1], ring: usize, segment: usize) -> [Vec3; 3] {
		[vertices[ring][segment], vertices[ring + 1][segment], vertices[ring + 1][segment + 1]]
	}
}

thread_local! {
	/// Sphere shapes' balls by ShapePartial, EmissionDirection and part size (each particle's start is
	/// drawn again every frame), with a 1-slot hot cache so consecutive particles skip hashing.
	static SPHERE_MESHES: std::cell::RefCell<(Option<([u32; 5], std::rc::Rc<SphereMesh>)>, HashMap<[u32; 5], std::rc::Rc<SphereMesh>>)> = Default::default();
}

/// Where a Sphere shape starts a particle in its part (scaled by `half`, the part's half size) and how
/// far out along it the Volume style puts it.
///
/// A Roblox client's Sphere is not a smooth ball but a polygon one (a Roblox client, 0.748,
/// quality 21: single zero-speed particles from 144 emitters at once, each found in two views at 0.02
/// studs, 25,000 of them over every EmissionDirection, ShapePartial 1, 0.5 and 0.25, both styles and a 40
/// x 20 x 10 part): 15 rings from the emission direction's pole to ShapePartial's cap (a ring every 12
/// degrees at 1, 6 at 0.5), each of 15 vertices at 12 + 24·k degrees round the direction's frame
/// ([`SHAPE_FRAMES`], its first axis at 0, its second at 90), and of each cell's two triangles only the
/// one with a vertex on the nearer ring and two on the farther, picked by its area in the part (a flat
/// part's ball crowds its broad faces). The point in it is A + u (B - A) + v (C - A) for even u and v,
/// u cut to 1 - v where they sum past 1: half the particles even over the triangle, half on its edge
/// along the farther ring, thicker towards C, so that the client's spheres show rows of particles along
/// 15 rings, 0.972 of the radius between their vertices. One that would lie on the cap's own rim is
/// drawn again (none there at 0.5 and 0.25). The Volume style takes the point 1 - (1 - u)³ of the way
/// out, not ∛u as an even ball would: a quarter of them within 0.47 of the radius but a third beyond
/// 0.95, a bright centre and a bright rim (Kolmogorov-Smirnov 0.011 over 5,184 particles, an even
/// ball's 0.20). Box, Cylinder and Disc are smooth (no rim polygon in the same probe).
fn sphere_point(partial: f32, direction: u32, half: Vec3, surface: bool, rng: &mut Rng) -> (Vec3, f32) {
	let partial = partial.clamp(0.0, 1.0);
	let key = [partial.to_bits(), direction.min(5), half.x.to_bits(), half.y.to_bits(), half.z.to_bits()];
	SPHERE_MESHES.with(|cell| {
		let mut cache = cell.borrow_mut();
		let mesh = if let Some((last_key, ref last_mesh)) = cache.0
			&& last_key == key
		{
			last_mesh.clone()
		} else {
			if cache.1.len() > 256 {
				cache.1.clear();
			}
			let entry = cache.1.entry(key).or_insert_with(|| std::rc::Rc::new(SphereMesh::new(partial, direction, half))).clone();
			cache.0 = Some((key, entry.clone()));
			entry
		};
		drop(cache);
		let total = mesh.running[SPHERE_STEPS * SPHERE_STEPS - 1];
		let mut point = mesh.vertices[0][0];
		if total > 0.0 {
			for _ in 0..64 {
				let pick = rng.unit() * total;
				let cell = mesh.running.partition_point(|&sum| sum <= pick).min(SPHERE_STEPS * SPHERE_STEPS - 1);
				let (ring, segment) = (cell / SPHERE_STEPS, cell % SPHERE_STEPS);
				let [a, b, c] = SphereMesh::triangle(&mesh.vertices, ring, segment);
				let (mut u, v) = (rng.unit(), rng.unit());
				if u + v > 1.0 {
					if ring == SPHERE_STEPS - 1 {
						continue;
					}
					u = 1.0 - v;
				}
				point = a + (b - a) * u + (c - a) * v;
				break;
			}
		}
		(point, if surface { 1.0 } else { 1.0 - (1.0 - rng.unit()).powi(3) })
	})
}

/// Where a particle starts (emitter space) and the direction it leaves in, before the spread.
fn spawn(emitter: &ParticleEmitter, size: Vec3, rng: &mut Rng) -> (Vec3, Vec3) {
	let normal = NORMALS[emitter.emission_direction.min(5) as usize];
	let half = size * 0.5;
	let sign = match emitter.shape_in_out {
		1 => -1.0,
		2 if rng.unit() < 0.5 => -1.0,
		_ => 1.0,
	};
	if emitter.attachment {
		return (Vec3::ZERO, normal * sign);
	}
	let surface = emitter.shape_style == 1;
	match emitter.shape {
		// Sphere: a point on the client's polygon ball ([`sphere_point`]), the Volume style's pulled
		// towards the centre; its particles leave along the radius through it (particle-shape-ellipse
		// leaving-sphere: a 2 x 1 x 8 part's ball sends them mostly along its 8-stud axis)
		1 => {
			let (point, radius) = sphere_point(emitter.shape_partial, emitter.emission_direction, half, surface, rng);
			(point * radius, point.normalize_or(normal) * sign)
		}
		// Cylinder: along its frame's X axis through the part, round across it, emitting away from the
		// axis; ShapePartial scales the radius from 1 at the axis's start to ShapePartial at its end
		// (particle-shape-partial: 0 a cone, 2 twice as wide at the end), even over the volume or the
		// surface style's slanted side. Across a part that is not square the round stretches to the
		// part's extents and "away from the axis" stretches with it: along the stretched radius, so
		// a flat part sends its particles mostly along its wide side (particle-shape-ellipse leaving:
		// a 2 x 1 x 8 part's Cylinder at 10 studs a second for 0.5 s spreads 6.49 / 1.98 studs along
		// its 8 / 1-stud sides in Studio, 6.55 / 1.87 so, 5.47 / 3.77 by the round's own angle)
		2 => {
			let [axis, across, other] = SHAPE_FRAMES[emitter.emission_direction.min(5) as usize];
			let (along, scale) = taper(emitter.shape_partial, surface, rng.unit());
			let along = along * 2.0 - 1.0;
			let radius = scale.abs() * if surface { 1.0 } else { rng.unit().sqrt() };
			let angle = rng.unit() * std::f32::consts::TAU;
			let stretched = across * (angle.cos() * across.abs().dot(half)) + other * (angle.sin() * other.abs().dot(half));
			let round = stretched.normalize_or(across * angle.cos() + other * angle.sin());
			let point = axis * (along * axis.abs().dot(half)) + stretched * radius;
			(point, round * sign)
		}
		// Disc: round across EmissionDirection, through the part along it, or for the surface style on
		// that face, emitting along it; between |1 - ShapePartial| and 1 of the radius, even over the
		// area (particle-shape-partial: 1 a full disc, 0 and 2 the rim, 0.5 a ring from half the
		// radius, -0.5 one from the radius out to 1.5 times it)
		3 => {
			let [first, across, second] = SHAPE_FRAMES[emitter.emission_direction.min(5) as usize];
			let inner = (1.0 - emitter.shape_partial).powi(2);
			let radius = (inner + (1.0 - inner) * rng.unit()).sqrt();
			let angle = rng.unit() * std::f32::consts::TAU;
			let height = if surface { 1.0 } else { rng.unit() * 2.0 - 1.0 };
			let point = across * (height * across.abs().dot(half)) + (first * (angle.cos() * first.abs().dot(half)) + second * (angle.sin() * second.abs().dot(half))) * radius;
			(point, normal * sign)
		}
		// Box: its volume, or for Surface the face EmissionDirection names (particle-shapes:
		// box-surface leaves as one sheet)
		_ => {
			let mut point = Vec3::new(rng.unit(), rng.unit(), rng.unit()) * 2.0 - 1.0;
			if surface {
				let axis = emitter.emission_direction.min(5) as usize % 3;
				point[axis] = normal[axis];
			}
			(point * half, normal * sign)
		}
	}
}

/// The direction turned by random angles within ±SpreadAngle (degrees): X about the emitter's X axis
/// (its Z for a direction along X), Y about the axis across both (particle-shapes: (30, 0) fans across
/// Z from Top and across Y from Front, (30, 30) fills a square). With both angles set the direction
/// is uniform over the solid angle they bound, the first angle a latitude (its sine uniform, up to
/// 90 degrees) and the second a longitude, where independent angles crowd it towards the poles
/// across both axes (particle-spread-sphere: 300 particles per spread seen from above and the front;
/// Studio's (90, 90) to (360, 360) clouds are even, anisotropy -0.16 to 0 and 13.8-16.8 % of their
/// light within half their radius from the front, r-object's +0.29 to +0.44 and 29-46 %, now -0.08 to
/// +0.06 and 13-16 %; a single angle still fans evenly in its plane).
fn spread(direction: Vec3, angles: glam::Vec2, rng: &mut Rng) -> Vec3 {
	let first = if direction.x.abs() > 0.9 { Vec3::Z } else { Vec3::X };
	let second = direction.cross(first).normalize_or(direction.any_orthonormal_vector());
	let (a, b) = if angles.x != 0.0 && angles.y != 0.0 {
		let limit = angles.x.abs().min(90.0).to_radians().sin();
		(((rng.unit() * 2.0 - 1.0) * limit).asin(), (rng.unit() * 2.0 - 1.0) * angles.y.to_radians())
	} else {
		((rng.unit() * 2.0 - 1.0) * angles.x.to_radians(), (rng.unit() * 2.0 - 1.0) * angles.y.to_radians())
	};
	Quat::from_axis_angle(second, b) * (Quat::from_axis_angle(first, a) * direction)
}

/// Studio's particle step under Drag (seconds): a frame at 60 a second.
const DRAG_STEP: f32 = 1.0 / 60.0;

/// Position and velocity after `age` seconds from `start` with velocity `velocity`, under world
/// acceleration and Drag (the speed halves every 1 / Drag seconds). Studio moves a particle a frame at
/// its speed before the drag takes that frame's share, so it goes k·dt / (1 - e^(-k·dt)) as far as
/// the smooth decay would (particle-drag: 300 particles at 20 studs a second in every direction,
/// frozen 0.4 s after the emit, lie on a shell 0.98, 1.045 and 1.10 times r-object's at Drag 3, 10 and 20,
/// where these factors are 1.017, 1.059 and 1.120, and 0.96 at Drag 0: the rest is a frame less of
/// motion in that experiment's protocol; 1.39 and 1.80 times at Drag 60 and 115.2, now 1.005 and
/// 0.992). The pull towards the terminal velocity keeps the smooth law (particle-drag-accel: particles
/// at rest pulled up at 40 studs a second² rise 2.467 / 0.953 / 0.361 studs in 0.4 s at Drag 3 / 20 /
/// 60, the smooth law's 2.470 / 0.947 / 0.362; stepped as their speed, 2.421 / 1.033 / 0.489). A
/// legacy effect's systems (`stepped` false) keep the smooth decay their Drag was fitted with.
///
/// With WindAffectsDrag the Drag pulls the velocity towards Workspace.GlobalWind (`wind`) instead of
/// to rest: the velocity relative to the wind decays as the speed does, stepped alike (in a Roblox
/// client, GlobalWind 20 studs a second along X: particles at rest drift 2.86 / 5.16 / 8.55 / 13.62
/// studs in 0.969 s at Drag 0.5 / 1 / 2 / 5 and 10.88 / 17.96 / 25.98 / 33.70 in 1.985 s, this law's
/// 2.87 / 5.19 / 8.61 / 13.67 and 10.91 / 18.01 / 26.03 / 33.77, the smooth law's 2.92 / 5.28 / 8.73 /
/// 13.83; none at Drag 0 or without WindAffectsDrag; one leaving upwards at 5 studs a second and one
/// pulled up at 4 studs a second² rise as without wind and drift as one at rest).
#[cfg(test)]
fn motion(start: Vec3, velocity: Vec3, acceleration: Vec3, drag: f32, wind: Vec3, age: f32, stepped: bool) -> (Vec3, Vec3) {
	let k = drag * std::f32::consts::LN_2;
	if k.abs() < 1e-5 {
		return (start + velocity * age + acceleration * (0.5 * age * age), velocity + acceleration * age);
	}
	let terminal = acceleration / k;
	let decay = (-k * age).exp();
	let steps = if stepped { k * DRAG_STEP / (1.0 - (-k * DRAG_STEP).exp()) } else { 1.0 };
	let position = start + wind * age + terminal * (age - (1.0 - decay) / k) + (velocity - wind) * ((1.0 - decay) / k * steps);
	(position, wind + terminal + (velocity - wind - terminal) * decay)
}

/// The flipbook frame at `age` (of `lifetime`) of an emitter's particle `index` (its place among the
/// emitter's spawns, from 0: a Random sheet's frames follow it), the next one and the blend towards it.
fn flipbook(emitter: &ParticleEmitter, age: f32, lifetime: f32, index: u64, rng: &mut Rng) -> (u32, u32, f32) {
	let (columns, rows) = emitter.flipbook_grid();
	let count = (columns * rows).max(1);
	let framerate = rng.range(emitter.flipbook_framerate).max(0.0);
	let start = if emitter.flipbook_start_random { (rng.unit() * count as f32).floor() } else { 0.0 };
	if count == 1 {
		return (0, 0, 0.0);
	}
	let (frame, next, blend) = match emitter.flipbook_mode {
		// OneShot: the frames spread evenly over the lifetime; with FlipbookStartRandom from a random
		// one, the rest of the sheet spread over the life, ending on the last frame (particle-startrandom:
		// the swirl sheet's frames at 0.25, 0.5, 0.75 and 0.95 of the life, χ² 17 / 6 / 3 / 0 against 41 /
		// 66 / 188 / 448 for running on round the sheet; particle-flipbook-random: every first frame)
		// Cross-faded, the sheet runs to its last frame at the end of the life, (frames - 1) of them, not
		// frames: a Roblox client shows a 4 x 4 sheet at 15 · age / Lifetime, 2 x 2 at 3 and 8 x 8 at 63,
		// from a random first frame s + (15 - s) · age / Lifetime (fixtures/playback-timing.luau "sheet",
		// "sheet2": frames read from coded test sheets frozen at 1-9 frames of age, Lifetimes 0.03-0.15 s,
		// client / r-object 0.7500, 0.9375, 0.9844 on the sim's exact 60-frames-a-second clock, two sessions);
		// without the cross-fade each frame keeps 1 / frames of the life, and a frame reached exactly
		// still shows the one before (16 · age / Lifetime = 8.0: frame 7 in both sessions, where every
		// reading off a whole frame is floor(16 · age / Lifetime))
		1 => {
			let life = (age / lifetime.max(1e-6)).clamp(0.0, 1.0);
			if emitter.flipbook_blend_frames {
				let position = start + (count as f32 - 1.0 - start).max(0.0) * life;
				let frame = (position.floor() as u32).min(count - 1);
				(frame, (frame + 1).min(count - 1), position.fract())
			} else {
				let position = start + (count as f32 - start).max(0.0) * life;
				let frame = ((position - FRAME_REACHED).floor().max(0.0) as u32).min(count - 1);
				(frame, (frame + 1).min(count - 1), 0.0)
			}
		}
		// PingPong: first to last and back; unblended, a step reached exactly shows the one before, as a
		// OneShot's frame and a Loop's do
		2 => {
			let period = 2 * (count - 1);
			let position = start + age * framerate;
			let reached = if emitter.flipbook_blend_frames { position } else { (position - FRAME_REACHED).max(0.0) };
			let step = reached.floor() as u32 % period;
			let frame = if step < count { step } else { period - step };
			let next = if step + 1 < count { step + 1 } else { period - (step + 1) % period };
			(frame, next.min(count - 1), position.fract())
		}
		// Random: not random. A client keys particle `index`'s step n = floor(age · framerate + phase)
		// as (index << 16) + n and shows xorshift32(key) mod count (fixtures/playback-timing.luau
		// "random", 0.747 on the sim's exact clock: 4 x 4, 2 x 2 and 8 x 8 sheets at framerates 1 to 120
		// frozen 0-63 frames old, 64 emitters a capture, indices 0-127, 1000-1003; two sessions alike cell
		// for cell, 0 of 1,546 apart; a held-out session of fresh emitters fits as well). Masked to four
		// bits that is (n mod 16) xor (n / 16 mod 16) xor (index / 2 mod 16): an emitter's first particle
		// runs 0, 1, 2, 3... as Studio's swirl frames near 1 s did (particle-random-frames), its later
		// ones another order (the twelfth 0, 1, 3, 2, 6, 7, 5, 4, 12, 12, 15, 15 at 0-11 frames). The
		// phase is the same for an index in every emitter ([`RANDOM_PHASES`]). FlipbookStartRandom adds
		// a whole random step from 0 to count - 1 to each particle's and keeps its phase (8 x 8 sheets
		// at framerates 60, 20 and 7.5 followed frame by frame, 56 particles at each of indices 0-2 in two
		// sessions: every one the sheet's own sequence that many steps on, shifts 0-62). Cross-faded, a
		// particle blends the step's frame into the next one's by the step's fraction, the same phase
		// (2 x 2 red, green, blue and white sheets frozen 0-63 frames old at indices 0 and 3, framerates
		// 1 and 2, two sessions alike: each pixel the stored values' mix within 0.013)
		3 => {
			let phase = match RANDOM_PHASES.get(index as usize) {
				Some(&sixtieths) => sixtieths as f32 / 120.0,
				None => rng.unit(),
			};
			let position = age * framerate + phase;
			// a step reached exactly shows the one before, as a Loop's frame does (phase 0: indices 9 and
			// 11 at 60 frames a second step a frame late), but none before the first (index 118 at age 0)
			let reached = if emitter.flipbook_blend_frames { position } else { (position - FRAME_REACHED).max(0.0) };
			let step = (reached.floor() as i64).wrapping_add(start as i64);
			let key = ((index as u32) << 16).wrapping_add(step as u32);
			let pick = |key: u32| xorshift32(key) % count;
			(pick(key), pick(key.wrapping_add(1)), position.fract())
		}
		// Loop; unblended, a frame reached exactly shows the one before (fixtures/playback-timing.luau
		// "edges", a 0.747 client on its exact 60-frames-a-second clock, two sessions: 4 x 4 sheets at 30,
		// 40, 60 and 120 frames a second frozen 0-11 frames old show floor(position) off whole positions
		// and the frame before at whole ones, 15 at 16.0 and 1 at 18.0 at 120; PingPong alike, 15 at 16.0
		// and 13 at 18.0)
		_ => {
			let position = start + age * framerate;
			let reached = if emitter.flipbook_blend_frames { position } else { (position - FRAME_REACHED).max(0.0) };
			let frame = reached.floor() as u32 % count;
			(frame, (frame + 1) % count, position.fract())
		}
	};
	(frame, next, if emitter.flipbook_blend_frames { blend } else { 0.0 })
}

/// A particle emitted `age` seconds ago by the emitter at `frame` (its part's or attachment's world
/// CFrame then, the part of `size` then) moving at `inherited` (its share of the emitter's velocity),
/// or `None` once its lifetime is over: its age reaching it, or `lived` (the spawning clock's age, longer
/// in the frame a TimeScale changes in) past it.
///
/// A Roblox client draws a particle while its age is under its Lifetime, an age on it gone: on its exact
/// 60-frames-a-second clock running Rate 60 emitters of 2.4, 3, 4.5, 6 and 7.5 frames' Lifetime draw ages
/// 0-2, 0-2, 0-4, 0-5 and 0-7, and one of 0.0667 s (0.03 ms over 4 frames) ages 0-3, so an age within
/// [`AGE_EDGE`] of the Lifetime counts as on it (`fixtures/playback-timing.luau` "alive"; r-object drew the
/// whole-frame ones a frame longer where f32 frame times came out at or under the Lifetime). Frozen, the
/// freezing frame's step counts for dying, not ageing, and a spawning clock exactly at the Lifetime keeps
/// the particle: sheets of 3 and 6 frames' Lifetime frozen 3 and 6 frames after their emission still
/// draw, 2 and 5 frames old ("edges"; r-object dropped the 3-frame one, its lived time a hair over 0.05 s).
#[cfg(test)]
fn particle(emitter: &ParticleEmitter, frame: &glam::Affine3A, size: Vec3, inherited: Vec3, age: f32, lived: f32, index: u64, rng: &mut Rng) -> Option<Particle> {
	let sim = EmitterSim::new(emitter, false);
	particle_with(emitter, &sim, SpawnSample { frame, size, inherited, age, lived, index }, rng)
}

/// A particle's Lifetime: the first draw of its stream ([`particle_with`]; [`particle_layers`] draws it again).
fn draw_lifetime(emitter: &ParticleEmitter, rng: &mut Rng) -> f32 {
	rng.range(emitter.lifetime).min(LONGEST_LIFE)
}

/// Where a life (0..1) falls among a sequence's 32 samples (k / 31), which a particle's sequences are read at and
/// interpolated between.
#[derive(Clone, Copy)]
struct SequenceSample {
	index: usize,
	t0: f32,
	t1: f32,
	fraction: f32,
}

impl SequenceSample {
	fn at(life: f32) -> Self {
		let position = life * (SEQUENCE_SAMPLES - 1) as f32;
		let index = (position.floor() as usize).min(SEQUENCE_SAMPLES - 2);
		Self { index, t0: index as f32 / (SEQUENCE_SAMPLES - 1) as f32, t1: (index + 1) as f32 / (SEQUENCE_SAMPLES - 1) as f32, fraction: position - index as f32 }
	}

	/// `keys` here, each keypoint moved by a particle's envelope `share` within (`low`, `high`).
	fn read(self, keys: &[(f32, f32, f32)], low: f32, high: f32, share: f32) -> f32 {
		with_envelope_offsets(keys, low, high, share, |offsets| {
			let (a, b) = (number_at(keys, self.t0, offsets), number_at(keys, self.t1, offsets));
			a + (b - a) * self.fraction
		})
	}
}

/// `read` given each keypoint's move by a particle's envelope share: value ± envelope cut to the property's range
/// (`low`, `high`), at that share of it. Stack-buffered for <= 24 keypoints, so reading a particle's sequence makes no
/// heap allocation.
fn with_envelope_offsets(keys: &[(f32, f32, f32)], low: f32, high: f32, share: f32, read: impl FnOnce(&[f32]) -> f32) -> f32 {
	let offset = |&(_, value, envelope): &(f32, f32, f32)| {
		let envelope = envelope.abs();
		let (from, to) = ((value - envelope).max(low), (value + envelope).min(high));
		from + (to - from) * share - value
	};
	let mut stack = [0.0f32; 24];
	if keys.len() <= stack.len() {
		for (dst, key) in stack.iter_mut().zip(keys) {
			*dst = offset(key);
		}
		read(&stack[..keys.len()])
	} else {
		read(&keys.iter().map(offset).collect::<Vec<_>>())
	}
}

/// The salt of a particle's layers' random stream, apart from its own ([`particle_layers`]).
const LAYER_DRAWS: u64 = 0x4C41_5945_5253;

/// A particle's layers at its age, for an emitter with `layers`, leaving out a layer that did not load (`loaded`).
/// Drawn when its quad is, from a stream of their own keyed by the particle's (`stream`), so they are the same each
/// frame, a plain particle carries none of them and its own draws are as they were. Its Lifetime is drawn again from
/// its own stream ([`draw_lifetime`]).
pub(super) fn particle_layers(emitter: &ParticleEmitter, layers: &crate::scene::particles::Layers, particle: &Particle, loaded: LayersLoaded) -> ParticleLayers {
	let lifetime = draw_lifetime(emitter, &mut Rng::new(emitter.seed, particle.stream));
	let life = (particle.age / lifetime).clamp(0.0, 1.0);
	let mut rng = Rng::new(emitter.seed ^ LAYER_DRAWS, particle.stream);
	let at = SequenceSample::at(life);
	let sampled = |keys: &[(f32, f32, f32)], low: f32, high: f32, share: f32| at.read(keys, low, high, share);
	let mut pose = |layer: &crate::scene::particles::Layer| {
		let turn = rng.range(layer.rotation) + rng.range(layer.rot_speed) * particle.age;
		let (size_share, squash_share, x_share, y_share) = (rng.unit(), rng.unit(), rng.unit(), rng.unit());
		// scrolled by the speed's integral over the age, in seconds (lives times the Lifetime)
		let scrolled = |keys: &[(f32, f32, f32)], share: f32| with_envelope_offsets(keys, f32::NEG_INFINITY, f32::INFINITY, share, |offsets| number_integral(keys, life, offsets)) * lifetime;
		LayerPose {
			size: sampled(&layer.size, 0.0, f32::INFINITY, size_share),
			squash: sampled(&layer.squash, f32::NEG_INFINITY, f32::INFINITY, squash_share),
			turn,
			scroll: glam::Vec2::new(scrolled(&layer.scroll_x, x_share), scrolled(&layer.scroll_y, y_share)),
		}
	};
	let detail = layers.detail.as_ref().map(&mut pose);
	let warp = layers.warp.as_ref().map(&mut pose);
	let (base_share, detail_share, erosion_share) = (rng.unit(), rng.unit(), rng.unit());
	ParticleLayers {
		detail: detail.filter(|_| loaded.detail),
		warp: warp.filter(|_| loaded.warp),
		base_warp: sampled(&layers.base_warp, f32::NEG_INFINITY, f32::INFINITY, base_share),
		detail_warp: sampled(&layers.detail_warp, f32::NEG_INFINITY, f32::INFINITY, detail_share),
		erosion: sampled(&layers.erosion, 0.0, 1.0, erosion_share),
	}
}

/// A ParticleEmitter's particle keeps its opacity (1 - Transparency) in whole 255ths, cut down
/// (particle-faint-stack: white additive squares of opacity 0.99 / 1.01 / 1.5 / 1.99 / 2.01 / 3.5
/// 255ths, 40 at one place, show 0 / 24 / 24 / 24 / 73 / 125 over black, nothing below one 255th
/// however many are stacked, where summing them r-object showed 24 / 25 / 47 / 72 / 74 / 149; over a lit gray
/// wall alike). A stack of faint particles drew a glow where Studio draws nothing: a
/// cutscene's flare, 40 quads of Transparency 0.97 to 1, its lobes 1.5 times Studio's light.
/// Legacy effects' systems (a `mount`) keep their fitted opacities.
fn whole_255ths(emitter: &ParticleEmitter, opacity: f32) -> f32 {
	if emitter.mount.is_some() {
		return opacity;
	}
	// (a hair over, so that an exact 255th computed in floats keeps itself)
	(opacity * 255.0 + 1e-3).floor() / 255.0
}

/// Every emitter's particles (`simulate`): each on its own core (each seeded by itself: the same
/// snapshot in any order; one after another, a recorded fight's 368 emitters took 1.6 ms of each
/// frame's draws). A live scene keeps to its thread, as its parts do (render::each_part).
pub fn simulate_all(scene: &Scene) -> Vec<Vec<Particle>> {
	if scene.live || scene.particles.len() < 8 || !crate::par::spread(scene.particles.len(), crate::par::CLIP_EMITTERS) {
		scene.particles.iter().map(simulate).collect()
	} else {
		use rayon::prelude::*;
		scene.particles.par_iter().map(simulate).collect()
	}
}

/// An emitter's particles in the snapshot, oldest first: a playback's (each where and when it was
/// emitted), or its steady state (one particle every 1 / Rate seconds of particle time, at a phase
/// from its seed) and the calibration bursts.
/// Emitter-constant simulation state hoisted out of per-particle loops while keeping bit-identical `f32` results.
struct EmitterSim {
	k: f32,
	has_drag: bool,
	steps: f32,
	terminal_world: Vec3,
	size_lut: Option<[f32; SEQUENCE_SAMPLES]>,
	squash_lut: Option<[f32; SEQUENCE_SAMPLES]>,
	transparency_lut: Option<[f32; SEQUENCE_SAMPLES]>,
	color_lut: Option<[Vec3; SEQUENCE_SAMPLES]>,
}

impl EmitterSim {
	fn new(emitter: &ParticleEmitter, use_luts: bool) -> Self {
		let k = emitter.drag * std::f32::consts::LN_2;
		let has_drag = k.abs() >= 1e-5;
		let steps = if has_drag && emitter.mount.is_none() { k * DRAG_STEP / (1.0 - (-k * DRAG_STEP).exp()) } else { 1.0 };
		let terminal_world = if has_drag && !emitter.locked_to_part { emitter.acceleration / k } else { Vec3::ZERO };
		let make_lut = |keys: &[(f32, f32, f32)], low: f32, high: f32| -> Option<[f32; SEQUENCE_SAMPLES]> {
			if !use_luts || keys.len() > 24 || !keys.iter().all(|&(_, value, envelope)| envelope == 0.0 && value.is_finite() && value >= low && value <= high) {
				return None;
			}
			let zeros = [0.0f32; 24];
			let offsets = &zeros[..keys.len()];
			Some(std::array::from_fn(|index| number_at(keys, index as f32 / (SEQUENCE_SAMPLES - 1) as f32, offsets)))
		};
		let size_lut = if emitter.size_seconds.is_none() { make_lut(&emitter.size_keys, 0.0, f32::INFINITY) } else { None };
		let squash_lut = make_lut(&emitter.squash, f32::NEG_INFINITY, f32::INFINITY);
		let transparency_lut = make_lut(&emitter.transparency, 0.0, 1.0);
		let color_lut = use_luts.then(|| std::array::from_fn(|index| color_at(&emitter.color, index as f32 / (SEQUENCE_SAMPLES - 1) as f32)));
		Self { k, has_drag, steps, terminal_world, size_lut, squash_lut, transparency_lut, color_lut }
	}

	#[inline]
	fn motion(&self, start: Vec3, velocity: Vec3, acceleration: Vec3, wind: Vec3, age: f32, locked_to_part: bool) -> (Vec3, Vec3) {
		if !self.has_drag {
			return (start + velocity * age + acceleration * (0.5 * age * age), velocity + acceleration * age);
		}
		let k = self.k;
		let terminal = if locked_to_part { acceleration / k } else { self.terminal_world };
		let decay = (-k * age).exp();
		let position = start + wind * age + terminal * (age - (1.0 - decay) / k) + (velocity - wind) * ((1.0 - decay) / k * self.steps);
		(position, wind + terminal + (velocity - wind - terminal) * decay)
	}

	#[inline]
	fn motion_with_terminal(&self, start: Vec3, velocity: Vec3, acceleration: Vec3, terminal: Vec3, wind: Vec3, age: f32) -> (Vec3, Vec3) {
		if !self.has_drag {
			return (start + velocity * age + acceleration * (0.5 * age * age), velocity + acceleration * age);
		}
		let k = self.k;
		let decay = (-k * age).exp();
		let position = start + wind * age + terminal * (age - (1.0 - decay) / k) + (velocity - wind) * ((1.0 - decay) / k * self.steps);
		(position, wind + terminal + (velocity - wind - terminal) * decay)
	}
}

#[inline]
fn affine_bits_eq_p(a: glam::Affine3A, b: glam::Affine3A) -> bool {
	let cols = |u: glam::Vec3A, v: glam::Vec3A| u.x.to_bits() == v.x.to_bits() && u.y.to_bits() == v.y.to_bits() && u.z.to_bits() == v.z.to_bits();
	cols(a.matrix3.x_axis, b.matrix3.x_axis)
		&& cols(a.matrix3.y_axis, b.matrix3.y_axis)
		&& cols(a.matrix3.z_axis, b.matrix3.z_axis)
		&& cols(a.translation, b.translation)
}

#[inline]
fn vec3_bits_eq_p(a: Vec3, b: Vec3) -> bool {
	a.x.to_bits() == b.x.to_bits() && a.y.to_bits() == b.y.to_bits() && a.z.to_bits() == b.z.to_bits()
}

/// Bit-exact key of every emitter-level property that enters [`EmitterSim`] or birth-time RNG draws.
#[derive(PartialEq, Eq)]
struct EmitterSimKey {
	seed: u64,
	lifetime: [u32; 2],
	speed: [u32; 2],
	spread_angle: [u32; 2],
	acceleration: [u32; 3],
	drag: u32,
	wind: [u32; 3],
	locked_to_part: bool,
	emission_direction: u32,
	attachment: bool,
	shape: u32,
	shape_in_out: u32,
	shape_style: u32,
	shape_partial: u32,
	rotation: [u32; 2],
	rot_speed: [u32; 2],
	has_mount: bool,
	flipbook_grid: (u32, u32),
	flipbook_mode: u32,
	flipbook_framerate: [u32; 2],
	flipbook_start_random: bool,
	flipbook_blend_frames: bool,
	size_seconds: Option<u32>,
	size_keys: Vec<[u32; 3]>,
	squash: Vec<[u32; 3]>,
	transparency: Vec<[u32; 3]>,
	color: Vec<[u32; 4]>,
}

impl EmitterSimKey {
	fn of(e: &ParticleEmitter) -> Self {
		Self {
			seed: e.seed,
			lifetime: [e.lifetime.0.to_bits(), e.lifetime.1.to_bits()],
			speed: [e.speed.0.to_bits(), e.speed.1.to_bits()],
			spread_angle: [e.spread_angle.x.to_bits(), e.spread_angle.y.to_bits()],
			acceleration: [e.acceleration.x.to_bits(), e.acceleration.y.to_bits(), e.acceleration.z.to_bits()],
			drag: e.drag.to_bits(),
			wind: [e.wind.x.to_bits(), e.wind.y.to_bits(), e.wind.z.to_bits()],
			locked_to_part: e.locked_to_part,
			emission_direction: e.emission_direction,
			attachment: e.attachment,
			shape: e.shape,
			shape_in_out: e.shape_in_out,
			shape_style: e.shape_style,
			shape_partial: e.shape_partial.to_bits(),
			rotation: [e.rotation.0.to_bits(), e.rotation.1.to_bits()],
			rot_speed: [e.rot_speed.0.to_bits(), e.rot_speed.1.to_bits()],
			has_mount: e.mount.is_some(),
			flipbook_grid: e.flipbook_grid(),
			flipbook_mode: e.flipbook_mode,
			flipbook_framerate: [e.flipbook_framerate.0.to_bits(), e.flipbook_framerate.1.to_bits()],
			flipbook_start_random: e.flipbook_start_random,
			flipbook_blend_frames: e.flipbook_blend_frames,
			size_seconds: e.size_seconds.map(f32::to_bits),
			size_keys: e.size_keys.iter().map(|&(t, v, env)| [t.to_bits(), v.to_bits(), env.to_bits()]).collect(),
			squash: e.squash.iter().map(|&(t, v, env)| [t.to_bits(), v.to_bits(), env.to_bits()]).collect(),
			transparency: e.transparency.iter().map(|&(t, v, env)| [t.to_bits(), v.to_bits(), env.to_bits()]).collect(),
			color: e.color.iter().map(|&(t, c)| [t.to_bits(), c.x.to_bits(), c.y.to_bits(), c.z.to_bits()]).collect(),
		}
	}

	fn matches(&self, e: &ParticleEmitter) -> bool {
		self.seed == e.seed
			&& self.lifetime == [e.lifetime.0.to_bits(), e.lifetime.1.to_bits()]
			&& self.speed == [e.speed.0.to_bits(), e.speed.1.to_bits()]
			&& self.spread_angle == [e.spread_angle.x.to_bits(), e.spread_angle.y.to_bits()]
			&& self.acceleration == [e.acceleration.x.to_bits(), e.acceleration.y.to_bits(), e.acceleration.z.to_bits()]
			&& self.drag == e.drag.to_bits()
			&& self.wind == [e.wind.x.to_bits(), e.wind.y.to_bits(), e.wind.z.to_bits()]
			&& self.locked_to_part == e.locked_to_part
			&& self.emission_direction == e.emission_direction
			&& self.attachment == e.attachment
			&& self.shape == e.shape
			&& self.shape_in_out == e.shape_in_out
			&& self.shape_style == e.shape_style
			&& self.shape_partial == e.shape_partial.to_bits()
			&& self.rotation == [e.rotation.0.to_bits(), e.rotation.1.to_bits()]
			&& self.rot_speed == [e.rot_speed.0.to_bits(), e.rot_speed.1.to_bits()]
			&& self.has_mount == e.mount.is_some()
			&& self.flipbook_grid == e.flipbook_grid()
			&& self.flipbook_mode == e.flipbook_mode
			&& self.flipbook_framerate == [e.flipbook_framerate.0.to_bits(), e.flipbook_framerate.1.to_bits()]
			&& self.flipbook_start_random == e.flipbook_start_random
			&& self.flipbook_blend_frames == e.flipbook_blend_frames
			&& self.size_seconds == e.size_seconds.map(f32::to_bits)
			&& self.size_keys.len() == e.size_keys.len()
			&& self.squash.len() == e.squash.len()
			&& self.transparency.len() == e.transparency.len()
			&& self.color.len() == e.color.len()
			&& self.size_keys.iter().zip(&e.size_keys).all(|(a, &(t, v, env))| *a == [t.to_bits(), v.to_bits(), env.to_bits()])
			&& self.squash.iter().zip(&e.squash).all(|(a, &(t, v, env))| *a == [t.to_bits(), v.to_bits(), env.to_bits()])
			&& self.transparency.iter().zip(&e.transparency).all(|(a, &(t, v, env))| *a == [t.to_bits(), v.to_bits(), env.to_bits()])
			&& self.color.iter().zip(&e.color).all(|(a, &(t, c))| *a == [t.to_bits(), c.x.to_bits(), c.y.to_bits(), c.z.to_bits()])
	}
}

/// Birth-time invariant draws and transforms for one living particle (`Birth`), eliminating
/// per-frame `Rng`, `spawn`, `spread`, `flipbook` birth draws, and `birth.cframe.inverse()`.
struct CachedBirth {
	stream: u64,
	index: u64,
	cframe: glam::Affine3A,
	size: Vec3,
	lifetime: f32,
	start: Vec3,
	init_vel: Vec3,
	acceleration: Vec3,
	terminal: Vec3,
	rot_base: f32,
	rot_speed: f32,
	size_share: f32,
	transparency_share: f32,
	squash_share: f32,
	fb_count: u32,
	fb_framerate: f32,
	fb_start: f32,
	fb_phase: f32,
	inv_cframe: glam::Affine3A,
}

impl CachedBirth {
	fn build(emitter: &ParticleEmitter, sim: &EmitterSim, birth: &crate::scene::playback::Birth) -> Self {
		let mut rng = Rng::new(emitter.seed, birth.stream);
		let lifetime = rng.range(emitter.lifetime).min(LONGEST_LIFE);
		if lifetime <= 0.0 {
			return Self {
				stream: birth.stream,
				index: birth.index,
				cframe: birth.cframe,
				size: birth.size,
				lifetime,
				start: Vec3::ZERO,
				init_vel: Vec3::ZERO,
				acceleration: Vec3::ZERO,
				terminal: Vec3::ZERO,
				rot_base: 0.0,
				rot_speed: 0.0,
				size_share: 0.0,
				transparency_share: 0.0,
				squash_share: 0.0,
				fb_count: 1,
				fb_framerate: 0.0,
				fb_start: 0.0,
				fb_phase: 0.0,
				inv_cframe: glam::Affine3A::IDENTITY,
			};
		}
		let speed = rng.range(emitter.speed);
		let (local, direction) = spawn(emitter, birth.size, &mut rng);
		let direction = spread(direction, emitter.spread_angle, &mut rng);
		let rotation = birth.cframe.matrix3;
		let start = Vec3::from(birth.cframe.translation) + Vec3::from(rotation * glam::Vec3A::from(local));
		let init_vel = Vec3::from(rotation * glam::Vec3A::from(direction)).normalize_or_zero() * speed + Vec3::ZERO;
		let acceleration = if emitter.locked_to_part { Vec3::from(rotation * glam::Vec3A::from(emitter.acceleration)) } else { emitter.acceleration };
		let terminal = if sim.has_drag { if emitter.locked_to_part { acceleration / sim.k } else { sim.terminal_world } } else { Vec3::ZERO };
		let rot_base = rng.range(emitter.rotation);
		let rot_speed = rng.range(emitter.rot_speed);
		let size_share = rng.unit();
		let transparency_share = rng.unit();
		let squash_share = rng.unit();
		let (columns, rows) = emitter.flipbook_grid();
		let fb_count = (columns * rows).max(1);
		let fb_framerate = rng.range(emitter.flipbook_framerate).max(0.0);
		let fb_start = if emitter.flipbook_start_random { (rng.unit() * fb_count as f32).floor() } else { 0.0 };
		let fb_phase = if fb_count > 1 && emitter.flipbook_mode == 3 {
			match RANDOM_PHASES.get(birth.index as usize) {
				Some(&sixtieths) => sixtieths as f32 / 120.0,
				None => rng.unit(),
			}
		} else {
			0.0
		};
		let inv_cframe = if emitter.locked_to_part { birth.cframe.inverse() } else { glam::Affine3A::IDENTITY };
		Self {
			stream: birth.stream,
			index: birth.index,
			cframe: birth.cframe,
			size: birth.size,
			lifetime,
			start,
			init_vel,
			acceleration,
			terminal,
			rot_base,
			rot_speed,
			size_share,
			transparency_share,
			squash_share,
			fb_count,
			fb_framerate,
			fb_start,
			fb_phase,
			inv_cframe,
		}
	}

	#[inline]
	fn matches_birth(&self, birth: &crate::scene::playback::Birth) -> bool {
		self.stream == birth.stream
			&& self.index == birth.index
			&& affine_bits_eq_p(self.cframe, birth.cframe)
			&& vec3_bits_eq_p(self.size, birth.size)
	}

	#[inline]
	fn eval(&self, emitter: &ParticleEmitter, sim: &EmitterSim, age: f32, lived: f32) -> Option<Particle> {
		let lifetime = self.lifetime;
		if lifetime <= 0.0 || age >= lifetime - AGE_EDGE || lived > lifetime + LIFE_EDGE {
			return None;
		}
		let (position, velocity) = sim.motion_with_terminal(self.start, self.init_vel, self.acceleration, self.terminal, emitter.wind, age);
		let turned = if emitter.mount.is_none() { lifetime - age } else { age };
		let spin = self.rot_base + self.rot_speed * turned;
		let life = (age / lifetime).clamp(0.0, 1.0);
		let frames = eval_flipbook_cached(emitter, age, lifetime, self.index, self.fb_count, self.fb_framerate, self.fb_start, self.fb_phase);
		let position_seq = life * (SEQUENCE_SAMPLES - 1) as f32;
		let seq_index = (position_seq.floor() as usize).min(SEQUENCE_SAMPLES - 2);
		let seq_frac = position_seq - seq_index as f32;
		let t0 = seq_index as f32 / (SEQUENCE_SAMPLES - 1) as f32;
		let t1 = (seq_index + 1) as f32 / (SEQUENCE_SAMPLES - 1) as f32;
		let sample_seq = |keys: &[(f32, f32, f32)], lut: &Option<[f32; SEQUENCE_SAMPLES]>, low: f32, high: f32, share: f32| -> f32 {
			if let Some(table) = lut {
				let a = table[seq_index];
				let b = table[seq_index + 1];
				return a + (b - a) * seq_frac;
			}
			let mut stack = [0.0f32; 24];
			let mut heap = Vec::new();
			let offsets: &[f32] = if keys.len() <= stack.len() {
				for (dst, &(_, value, envelope)) in stack.iter_mut().zip(keys.iter()) {
					let envelope = envelope.abs();
					let (from, to) = ((value - envelope).max(low), (value + envelope).min(high));
					*dst = from + (to - from) * share - value;
				}
				&stack[..keys.len()]
			} else {
				heap.extend(keys.iter().map(|&(_, value, envelope)| {
					let envelope = envelope.abs();
					let (from, to) = ((value - envelope).max(low), (value + envelope).min(high));
					from + (to - from) * share - value
				}));
				&heap
			};
			let a = number_at(keys, t0, offsets);
			let b = number_at(keys, t1, offsets);
			a + (b - a) * seq_frac
		};
		let color = match &sim.color_lut {
			Some(table) => table[seq_index].lerp(table[seq_index + 1], seq_frac),
			None => color_at(&emitter.color, t0).lerp(color_at(&emitter.color, t1), seq_frac),
		};
		Some(Particle {
			position,
			moved: position - self.start,
			velocity,
			age,
			size: match emitter.size_seconds {
				Some(span) => number_at(&emitter.size_keys, (age / span).clamp(0.0, 1.0), &[]),
				None => sample_seq(&emitter.size_keys, &sim.size_lut, 0.0, f32::INFINITY, self.size_share),
			}
			.max(0.0),
			squash: sample_seq(&emitter.squash, &sim.squash_lut, f32::NEG_INFINITY, f32::INFINITY, self.squash_share),
			rotation: spin,
			color,
			opacity: whole_255ths(emitter, 1.0 - sample_seq(&emitter.transparency, &sim.transparency_lut, 0.0, 1.0, self.transparency_share).clamp(0.0, 1.0)),
			frames,
			rate: self.stream < (1 << 40),
			stream: self.stream,
		})
	}
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn eval_flipbook_cached(emitter: &ParticleEmitter, age: f32, lifetime: f32, index: u64, count: u32, framerate: f32, start: f32, phase: f32) -> (u32, u32, f32) {
	if count == 1 {
		return (0, 0, 0.0);
	}
	let (frame, next, blend) = match emitter.flipbook_mode {
		1 => {
			let life = (age / lifetime.max(1e-6)).clamp(0.0, 1.0);
			if emitter.flipbook_blend_frames {
				let position = start + (count as f32 - 1.0 - start).max(0.0) * life;
				let frame = (position.floor() as u32).min(count - 1);
				(frame, (frame + 1).min(count - 1), position.fract())
			} else {
				let position = start + (count as f32 - start).max(0.0) * life;
				let frame = ((position - FRAME_REACHED).floor().max(0.0) as u32).min(count - 1);
				(frame, (frame + 1).min(count - 1), 0.0)
			}
		}
		2 => {
			let period = 2 * (count - 1);
			let position = start + age * framerate;
			let reached = if emitter.flipbook_blend_frames { position } else { (position - FRAME_REACHED).max(0.0) };
			let step = reached.floor() as u32 % period;
			let frame = if step < count { step } else { period - step };
			let next = if step + 1 < count { step + 1 } else { period - (step + 1) % period };
			(frame, next.min(count - 1), position.fract())
		}
		3 => {
			let position = age * framerate + phase;
			let reached = if emitter.flipbook_blend_frames { position } else { (position - FRAME_REACHED).max(0.0) };
			let step = (reached.floor() as i64).wrapping_add(start as i64);
			let key = ((index as u32) << 16).wrapping_add(step as u32);
			let pick = |key: u32| xorshift32(key) % count;
			(pick(key), pick(key.wrapping_add(1)), position.fract())
		}
		_ => {
			let position = start + age * framerate;
			let reached = if emitter.flipbook_blend_frames { position } else { (position - FRAME_REACHED).max(0.0) };
			let frame = reached.floor() as u32 % count;
			(frame, (frame + 1) % count, position.fract())
		}
	};
	(frame, next, if emitter.flipbook_blend_frames { blend } else { 0.0 })
}

struct CachedEmitterSlot {
	referent: Option<rbx_dom_weak::types::Ref>,
	seed: u64,
	path: String,
	key: Option<EmitterSimKey>,
	sim: Option<EmitterSim>,
	bursts: Vec<CachedBirth>,
	rate: VecDeque<CachedBirth>,
}

impl CachedEmitterSlot {
	fn new(emitter: &ParticleEmitter) -> Self {
		Self {
			referent: emitter.referent,
			seed: emitter.seed,
			path: emitter.path.clone(),
			key: None,
			sim: None,
			bursts: Vec::new(),
			rate: VecDeque::new(),
		}
	}

	fn is(&self, emitter: &ParticleEmitter) -> bool {
		self.referent == emitter.referent && self.seed == emitter.seed && self.path == emitter.path
	}

	fn simulate_live(&mut self, emitter: &ParticleEmitter) -> Vec<Particle> {
		let Some(births) = &emitter.births else {
			return simulate(emitter);
		};
		if births.is_empty() {
			self.bursts.clear();
			self.rate.clear();
			return Vec::new();
		}
		if !self.key.as_ref().is_some_and(|k| k.matches(emitter)) {
			self.key = Some(EmitterSimKey::of(emitter));
			self.sim = Some(EmitterSim::new(emitter, true));
			self.bursts.clear();
			self.rate.clear();
		}
		let sim = self.sim.as_ref().expect("populated above");
		let mut particles = Vec::with_capacity(births.len().min(MAX_PARTICLES));
		let mut burst_cursor = 0usize;
		let mut rate_cursor = 0usize;
		let mut hit_cap = false;
		for birth in births.iter() {
			let cached: &CachedBirth = if birth.stream < (1 << 40) {
				if rate_cursor == 0 {
					while self.rate.front().is_some_and(|c| c.stream < birth.stream) {
						self.rate.pop_front();
					}
				}
				if let Some(slot) = self.rate.get_mut(rate_cursor) {
					if slot.stream == birth.stream {
						if !slot.matches_birth(birth) {
							*slot = CachedBirth::build(emitter, sim, birth);
						}
					} else {
						self.rate.truncate(rate_cursor);
						self.rate.push_back(CachedBirth::build(emitter, sim, birth));
					}
				} else {
					self.rate.push_back(CachedBirth::build(emitter, sim, birth));
				}
				let idx = rate_cursor;
				rate_cursor += 1;
				&self.rate[idx]
			} else {
				if let Some(slot) = self.bursts.get_mut(burst_cursor) {
					if slot.stream == birth.stream {
						if !slot.matches_birth(birth) {
							*slot = CachedBirth::build(emitter, sim, birth);
						}
					} else {
						self.bursts.truncate(burst_cursor);
						self.bursts.push(CachedBirth::build(emitter, sim, birth));
					}
				} else {
					self.bursts.push(CachedBirth::build(emitter, sim, birth));
				}
				let idx = burst_cursor;
				burst_cursor += 1;
				&self.bursts[idx]
			};
			let Some(mut particle) = cached.eval(emitter, sim, emitter.age(birth), emitter.lived(birth)) else {
				continue;
			};
			if emitter.locked_to_part {
				let moved = birth.follow.unwrap_or(emitter.cframe) * cached.inv_cframe;
				particle.position = moved.transform_point3(particle.position);
				particle.velocity = moved.transform_vector3(particle.velocity);
			}
			particles.push(particle);
			if particles.len() >= MAX_PARTICLES {
				hit_cap = true;
				break;
			}
		}
		if !hit_cap {
			self.bursts.truncate(burst_cursor);
			self.rate.truncate(rate_cursor);
		}
		if !particles.windows(2).all(|pair| pair[0].age.total_cmp(&pair[1].age) != std::cmp::Ordering::Less) {
			particles.sort_by(|a, b| b.age.total_cmp(&a.age));
		}
		particles
	}
}

/// Persistent per-clip live particle simulation cache: caches emitter LUTs and per-birth RNG/spawn/
/// spread/flipbook/inverse invariants across frames for bit-identical `simulate()` output in O(living) FMAs.
#[derive(Default)]
pub(super) struct LiveParticleSimCache {
	slots: Vec<CachedEmitterSlot>,
}

impl LiveParticleSimCache {
	fn align(&mut self, emitters: &[ParticleEmitter]) {
		if self.slots.len() == emitters.len() && self.slots.iter().zip(emitters).all(|(slot, emitter)| slot.is(emitter)) {
			return;
		}
		let mut old: HashMap<(Option<rbx_dom_weak::types::Ref>, u64, String), CachedEmitterSlot> = HashMap::with_capacity(self.slots.len());
		for mut slot in self.slots.drain(..) {
			let path = std::mem::take(&mut slot.path);
			old.insert((slot.referent, slot.seed, path), slot);
		}
		self.slots = emitters
			.iter()
			.map(|emitter| match old.remove(&(emitter.referent, emitter.seed, emitter.path.clone())) {
				Some(mut slot) => {
					slot.path.clone_from(&emitter.path);
					slot
				}
				None => CachedEmitterSlot::new(emitter),
			})
			.collect();
	}

	#[cfg(test)]
	pub(super) fn simulate_filtered(
		&mut self,
		emitters: &[ParticleEmitter],
		should_simulate: impl Fn(usize, &ParticleEmitter) -> bool + Sync,
	) -> Vec<Vec<Particle>> {
		self.align(emitters);
		if emitters.len() >= 16 {
			use rayon::prelude::*;
			self.slots
				.par_iter_mut()
				.zip(emitters.par_iter())
				.enumerate()
				.map(|(idx, (slot, emitter))| if should_simulate(idx, emitter) { slot.simulate_live(emitter) } else { Vec::new() })
				.collect()
		} else {
			self.slots
				.iter_mut()
				.zip(emitters.iter())
				.enumerate()
				.map(|(idx, (slot, emitter))| if should_simulate(idx, emitter) { slot.simulate_live(emitter) } else { Vec::new() })
				.collect()
		}
	}

	/// Fused parallel simulation + camera-independent trig/fade/summary precomputation across all
	/// emitters, preserving exact emitter ordering and bit-identical results to `prepare_particles`.
	pub(super) fn prepare_filtered(
		&mut self,
		emitters: &[ParticleEmitter],
		groups: &[ParticleGroup],
		should_simulate: impl Fn(usize, &ParticleEmitter) -> bool + Sync,
	) -> PreparedParticles {
		self.align(emitters);
		let run_one = |(idx, (slot, emitter)): (usize, (&mut CachedEmitterSlot, &ParticleEmitter))| {
			let list = if groups[idx].texture && should_simulate(idx, emitter) {
				slot.simulate_live(emitter)
			} else {
				Vec::new()
			};
			let (pre, summary, drawn) = precompute_emitter(emitter, &list);
			(list, pre, summary, drawn)
		};
		let results: Vec<(Vec<Particle>, Vec<PrecomputedParticle>, EmitterSummary, usize)> = if emitters.len() >= 16 {
			use rayon::prelude::*;
			self.slots.par_iter_mut().zip(emitters.par_iter()).enumerate().map(run_one).collect()
		} else {
			self.slots.iter_mut().zip(emitters.iter()).enumerate().map(run_one).collect()
		};
		let n = results.len();
		let mut particles = Vec::with_capacity(n);
		let mut pre = Vec::with_capacity(n);
		let mut summaries = Vec::with_capacity(n);
		let mut drawn_count = 0usize;
		for (list, p, summary, drawn) in results {
			particles.push(list);
			pre.push(p);
			summaries.push(summary);
			drawn_count += drawn;
		}
		PreparedParticles { particles, pre, groups: groups.to_vec(), summaries, drawn_count }
	}
}

struct SpawnSample<'a> {
	frame: &'a glam::Affine3A,
	size: Vec3,
	inherited: Vec3,
	age: f32,
	lived: f32,
	index: u64,
}

fn particle_with(emitter: &ParticleEmitter, sim: &EmitterSim, sample: SpawnSample<'_>, rng: &mut Rng) -> Option<Particle> {
	let SpawnSample { frame, size, inherited, age, lived, index } = sample;
	let lifetime = draw_lifetime(emitter, rng);
	if lifetime <= 0.0 || age >= lifetime - AGE_EDGE || lived > lifetime + LIFE_EDGE {
		return None;
	}
	let speed = rng.range(emitter.speed);
	let (local, direction) = spawn(emitter, size, rng);
	let direction = spread(direction, emitter.spread_angle, rng);
	let rotation = frame.matrix3;
	let start = Vec3::from(frame.translation) + Vec3::from(rotation * glam::Vec3A::from(local));
	let velocity = Vec3::from(rotation * glam::Vec3A::from(direction)).normalize_or_zero() * speed + inherited;
	let acceleration = if emitter.locked_to_part { Vec3::from(rotation * glam::Vec3A::from(emitter.acceleration)) } else { emitter.acceleration };
	let (position, velocity) = sim.motion(start, velocity, acceleration, emitter.wind, age, emitter.locked_to_part);
	let turned = if emitter.mount.is_none() { lifetime - age } else { age };
	let spin = rng.range(emitter.rotation) + rng.range(emitter.rot_speed) * turned;
	let size_share = rng.unit();
	let transparency_share = rng.unit();
	let squash_share = rng.unit();
	let life = (age / lifetime).clamp(0.0, 1.0);
	let frames = flipbook(emitter, age, lifetime, index, rng);
	let at = SequenceSample::at(life);
	let sample_seq = |keys: &[(f32, f32, f32)], lut: &Option<[f32; SEQUENCE_SAMPLES]>, low: f32, high: f32, share: f32| -> f32 {
		if let Some(table) = lut {
			let a = table[at.index];
			let b = table[at.index + 1];
			return a + (b - a) * at.fraction;
		}
		at.read(keys, low, high, share)
	};
	let color = match &sim.color_lut {
		Some(table) => table[at.index].lerp(table[at.index + 1], at.fraction),
		None => color_at(&emitter.color, at.t0).lerp(color_at(&emitter.color, at.t1), at.fraction),
	};
	Some(Particle {
		position,
		moved: position - start,
		velocity,
		age,
		size: match emitter.size_seconds {
			Some(span) => number_at(&emitter.size_keys, (age / span).clamp(0.0, 1.0), &[]),
			None => sample_seq(&emitter.size_keys, &sim.size_lut, 0.0, f32::INFINITY, size_share),
		}
		.max(0.0),
		squash: sample_seq(&emitter.squash, &sim.squash_lut, f32::NEG_INFINITY, f32::INFINITY, squash_share),
		rotation: spin,
		color,
		opacity: whole_255ths(emitter, 1.0 - sample_seq(&emitter.transparency, &sim.transparency_lut, 0.0, 1.0, transparency_share).clamp(0.0, 1.0)),
		frames,
		rate: false,
		stream: 0,
	})
}

pub fn simulate(emitter: &ParticleEmitter) -> Vec<Particle> {
	let mut particles = Vec::new();
	if let Some(births) = &emitter.births {
		if births.is_empty() {
			return particles;
		}
		let sim = EmitterSim::new(emitter, births.len() >= 4);
		particles.reserve(births.len().min(MAX_PARTICLES));
		for birth in births.iter() {
			let mut rng = Rng::new(emitter.seed, birth.stream);
			// a part moved by its CFrame lends its particles no velocity, whatever VelocityInheritance
			// (particle-moving inherit: the same still line as without it)
			let Some(mut particle) = particle_with(
				emitter,
				&sim,
				SpawnSample { frame: &birth.cframe, size: birth.size, inherited: Vec3::ZERO, age: emitter.age(birth), lived: emitter.lived(birth), index: birth.index },
				&mut rng,
			) else {
				continue;
			};
			// a burst's streams start at 2^40 (scene::playback), Rate's count up from 1
			particle.rate = birth.stream < 1 << 40;
			particle.stream = birth.stream;
			// LockedToPart: the particles move with the emitter since their emission (not as physics moves it)
			if emitter.locked_to_part {
				let moved = birth.follow.unwrap_or(emitter.cframe) * birth.cframe.inverse();
				particle.position = moved.transform_point3(particle.position);
				particle.velocity = moved.transform_vector3(particle.velocity);
			}
			particles.push(particle);
			if particles.len() >= MAX_PARTICLES {
				break;
			}
		}
		if !particles.windows(2).all(|pair| pair[0].age.total_cmp(&pair[1].age) != std::cmp::Ordering::Less) {
			particles.sort_by(|a, b| b.age.total_cmp(&a.age));
		}
		return particles;
	}
	let sim = EmitterSim::new(emitter, true);
	// each burst's particles' places among the emitter's spawns, the oldest burst's first
	let mut oldest_first: Vec<usize> = (0..emitter.bursts.len()).collect();
	oldest_first.sort_by(|&a, &b| emitter.bursts[b].0.total_cmp(&emitter.bursts[a].0));
	let mut first_index = vec![0u64; emitter.bursts.len()];
	let mut spawned = 0u64;
	for burst in oldest_first {
		first_index[burst] = spawned;
		spawned += emitter.bursts[burst].1 as u64;
	}
	for (burst, &(age, count)) in emitter.bursts.iter().enumerate() {
		for index in 0..count {
			let stream = (1 << 40) + ((burst as u64) << 20) + index as u64;
			let mut rng = Rng::new(emitter.seed, stream);
			if let Some(particle) = particle_with(
				emitter,
				&sim,
				SpawnSample { frame: &emitter.cframe, size: emitter.size, inherited: Vec3::ZERO, age, lived: age, index: first_index[burst] + index as u64 },
				&mut rng,
			) {
				particles.push(Particle { stream, ..particle });
			}
		}
	}
	if emitter.enabled && emitter.rate > 0.0 {
		let longest = emitter.lifetime.0.max(emitter.lifetime.1).min(LONGEST_LIFE);
		let phase = Rng::new(emitter.seed, 0).unit();
		let mut index = 0u64;
		loop {
			let age = (index as f32 + phase) / emitter.rate;
			if age > longest || particles.len() >= MAX_PARTICLES {
				break;
			}
			let mut rng = Rng::new(emitter.seed, index + 1);
			// (a steady emitter's history is not known: its particles counted from the youngest)
			if let Some(particle) = particle_with(
				emitter,
				&sim,
				SpawnSample { frame: &emitter.cframe, size: emitter.size, inherited: Vec3::ZERO, age, lived: age, index },
				&mut rng,
			) {
				particles.push(Particle { rate: true, stream: index + 1, ..particle });
			}
			index += 1;
		}
	}
	if !particles.windows(2).all(|pair| pair[0].age.total_cmp(&pair[1].age) != std::cmp::Ordering::Less) {
		particles.sort_by(|a, b| b.age.total_cmp(&a.age));
	}
	particles
}

/// The particle pipelines (per MSAA sample count, whether the draw's flipbook cross-fades and whether its emitter has
/// layers), their texture bind group layout and samplers (the layers' repeat); the legacy effects' linear-light
/// pipelines, the composite of their layer over the scene and the layer of what blends after them laid over that. Each
/// pipeline is made the first time an emitter draws with it.
pub struct ParticlePipelines {
	maker: Maker,
	layout: wgpu::BindGroupLayout,
	sampler: wgpu::Sampler,
	layer_sampler: wgpu::Sampler,
	module: wgpu::ShaderModule,
	pipeline_layout: wgpu::PipelineLayout,
	/// [into the legacy effects' linear-light layer?][sample count][cross-fades?][layers?]
	pipelines: [[[[std::sync::OnceLock<wgpu::RenderPipeline>; 2]; 2]; SAMPLE_COUNTS.len()]; 2],
	pub composite_layout: wgpu::BindGroupLayout,
	composite_module: wgpu::ShaderModule,
	composite_pipeline_layout: wgpu::PipelineLayout,
	/// `fs_legacy_composite`, `fs_blended_over`
	composites: [std::sync::OnceLock<wgpu::RenderPipeline>; 2],
	/// `fs_target_cap` (the frame's group alone) for each sample count
	cap_layout: wgpu::PipelineLayout,
	caps: [std::sync::OnceLock<wgpu::RenderPipeline>; SAMPLE_COUNTS.len()],
	/// `vs_target_cap_quad` + `fs_target_cap` for GPU-driven indirect cap quads
	cap_quads: [std::sync::OnceLock<wgpu::RenderPipeline>; SAMPLE_COUNTS.len()],
	/// Shared static `u32` quad index buffer covering `MAX_PARTICLES` quads (`[0,2,3, 0,3,1, ...]`).
	quad_ib: std::sync::OnceLock<wgpu::Buffer>,
}

impl ParticlePipelines {
	pub fn new(maker: Maker, frame_layout: &wgpu::BindGroupLayout) -> Self {
		let device = &maker.device;
		let filtered = |binding: u32| wgpu::BindGroupLayoutEntry {
			binding,
			visibility: wgpu::ShaderStages::FRAGMENT,
			ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
			count: None,
		};
		let sampling = |binding: u32| wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None };
		// the particle's texture and sampler, its detail's and warp's textures and their repeating sampler
		let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("particle texture"), entries: &[filtered(0), sampling(1), filtered(2), filtered(3), sampling(4)] });
		let sampler = |label: &str, address_mode: wgpu::AddressMode| {
			device.create_sampler(&wgpu::SamplerDescriptor {
				label: Some(label),
				address_mode_u: address_mode,
				address_mode_v: address_mode,
				mag_filter: wgpu::FilterMode::Linear,
				min_filter: wgpu::FilterMode::Linear,
				mipmap_filter: wgpu::FilterMode::Linear,
				..Default::default()
			})
		};
		let (sampler, layer_sampler) = (sampler("particle", wgpu::AddressMode::ClampToEdge), sampler("particle layers", wgpu::AddressMode::Repeat));
		let particle_source = format!("{}\n{}\n{}", super::pipelines::shader_source("common.wgsl", COMMON), super::pipelines::shader_source("particle.wgsl", PARTICLE), super::pipelines::shader_source("voxel_read.wgsl", super::pipelines::VOXEL_READ));
		let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("particle"), source: wgpu::ShaderSource::Wgsl(particle_source.into()) });
		let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("particle"), bind_group_layouts: &[frame_layout, &layout], push_constant_ranges: &[] });
		let texture = |binding: u32| wgpu::BindGroupLayoutEntry {
			binding,
			visibility: wgpu::ShaderStages::FRAGMENT,
			ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: false }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
			count: None,
		};
		let composite_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("legacy composite"), entries: &[texture(0), texture(1)] });
		let composite_source = format!("{}\n{}", super::pipelines::shader_source("fullscreen.wgsl", super::pipelines::FULLSCREEN), super::pipelines::shader_source("legacy.wgsl", LEGACY));
		let composite_module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("legacy composite"), source: wgpu::ShaderSource::Wgsl(composite_source.into()) });
		let composite_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("legacy composite"), bind_group_layouts: &[&composite_layout], push_constant_ranges: &[] });
		let cap_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("target cap"), bind_group_layouts: &[frame_layout], push_constant_ranges: &[] });
		Self { layout, sampler, layer_sampler, module, pipeline_layout, pipelines: Default::default(), composite_layout, composite_module, composite_pipeline_layout, composites: Default::default(), cap_layout, caps: Default::default(), cap_quads: Default::default(), quad_ib: std::sync::OnceLock::new(), maker }
	}

	/// Shared static quad `u32` index buffer covering up to `MAX_PARTICLES` quads per emitter (`24,576` indices = 96 KB).
	/// Exact triangle vertex order for `[tl, tr, bl, br]`: `(0, 2, 3)` and `(0, 3, 1)` matching `[tl, bl, br, tl, br, tr]`.
	pub fn quad_ib(&self) -> &wgpu::Buffer {
		self.quad_ib.get_or_init(|| {
			let mut indices = Vec::with_capacity(MAX_PARTICLES * 6);
			for q in 0..MAX_PARTICLES as u32 {
				let b = q * 4;
				indices.extend_from_slice(&[b, b + 2, b + 3, b, b + 3, b + 1]);
			}
			self.maker.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
				label: Some("particle quad ib"),
				contents: bytemuck::cast_slice(&indices),
				usage: wgpu::BufferUsages::INDEX,
			})
		})
	}

	/// The scene target's cap drawn as an indirect GPU-computed pixel-snapped NDC quad
	/// (`vs_target_cap_quad` + `fs_target_cap`): identical pixel coverage to `target_cap` + scissor,
	/// with 0 vertices drawn when an effect is GPU-occluded or off-view.
	pub fn target_cap_quad(&self, samples: u32) -> &wgpu::RenderPipeline {
		let index = SAMPLE_COUNTS.iter().position(|&count| count == samples).unwrap_or(0);
		self.maker.once(&self.cap_quads[index], &"fs_target_cap_quad", || {
			const ATTRS: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![0 => Float32x2];
			let min = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Min };
			self.maker.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
				label: Some("fs_target_cap_quad"),
				layout: Some(&self.cap_layout),
				vertex: wgpu::VertexState {
					module: &self.module,
					entry_point: Some("vs_target_cap_quad"),
					buffers: &[wgpu::VertexBufferLayout { array_stride: 8, step_mode: wgpu::VertexStepMode::Vertex, attributes: &ATTRS }],
					compilation_options: Default::default(),
				},
				primitive: Default::default(),
				depth_stencil: Some(wgpu::DepthStencilState { format: DEPTH_FORMAT, depth_write_enabled: false, depth_compare: wgpu::CompareFunction::Always, stencil: Default::default(), bias: Default::default() }),
				multisample: wgpu::MultisampleState { count: SAMPLE_COUNTS[index], mask: !0, alpha_to_coverage_enabled: false },
				fragment: Some(wgpu::FragmentState {
					module: &self.module,
					entry_point: Some("fs_target_cap"),
					targets: &[Some(wgpu::ColorTargetState { format: HDR_FORMAT, blend: Some(wgpu::BlendState { color: min, alpha: min }), write_mask: wgpu::ColorWrites::COLOR })],
					compilation_options: Default::default(),
				}),
				multiview: None,
				cache: self.maker.cache.as_ref(),
			})
		})
	}

	/// The scene target's cap (particle.wgsl `fs_target_cap`): the target's colour down to it, the Min of the
	/// two, over the whole view (the pass's scissor bounds it), what is below it and the depth kept.
	pub fn target_cap(&self, samples: u32) -> &wgpu::RenderPipeline {
		let index = SAMPLE_COUNTS.iter().position(|&count| count == samples).unwrap_or(0);
		self.maker.once(&self.caps[index], &"fs_target_cap", || {
			let min = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Min };
			self.maker.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
				label: Some("fs_target_cap"),
				layout: Some(&self.cap_layout),
				vertex: wgpu::VertexState { module: &self.module, entry_point: Some("vs_target_cap"), buffers: &[], compilation_options: Default::default() },
				primitive: Default::default(),
				depth_stencil: Some(wgpu::DepthStencilState { format: DEPTH_FORMAT, depth_write_enabled: false, depth_compare: wgpu::CompareFunction::Always, stencil: Default::default(), bias: Default::default() }),
				multisample: wgpu::MultisampleState { count: SAMPLE_COUNTS[index], mask: !0, alpha_to_coverage_enabled: false },
				fragment: Some(wgpu::FragmentState {
					module: &self.module,
					entry_point: Some("fs_target_cap"),
					targets: &[Some(wgpu::ColorTargetState { format: HDR_FORMAT, blend: Some(wgpu::BlendState { color: min, alpha: min }), write_mask: wgpu::ColorWrites::COLOR })],
					compilation_options: Default::default(),
				}),
				multiview: None,
				cache: self.maker.cache.as_ref(),
			})
		})
	}

	pub fn pipeline(&self, samples: u32, cross_fade: bool, layers: bool) -> &wgpu::RenderPipeline {
		self.made(samples, cross_fade, layers, false)
	}

	/// The legacy effects' pipeline into their linear-light layer.
	pub fn linear(&self, samples: u32, cross_fade: bool) -> &wgpu::RenderPipeline {
		self.made(samples, cross_fade, false, true)
	}

	fn made(&self, samples: u32, cross_fade: bool, layers: bool, linear: bool) -> &wgpu::RenderPipeline {
		// (a sample count the pipelines are not made for draws with the first's)
		let index = SAMPLE_COUNTS.iter().position(|&count| count == samples).unwrap_or(0);
		// the fragment entry point, which names the pipeline in profiles too
		let entry = match (linear, layers) {
			(true, _) => "fs_particle_linear",
			(false, false) => "fs_particle",
			(false, true) => "fs_particle_layered",
		};
		self.maker.once(&self.pipelines[linear as usize][index][cross_fade as usize][layers as usize], &entry, || {
			// premultiplied in √x; the alpha written is opacity · (1 - LightEmission)
			let blend = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add };
			// legacy effects' layer: premultiplied linear light over the layer, its alpha the transmittance
			// of what is behind (cleared to 1)
			let transmittance = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add };
			let blend = if linear { wgpu::BlendState { color: blend, alpha: transmittance } } else { wgpu::BlendState { color: blend, alpha: blend } };
			let constants = [("CROSS_FADE", if cross_fade { 1.0 } else { 0.0 })];
			// an emitter with layers reads them from a second buffer
			let buffers = [ParticleVertex::layout(), LayerVertex::layout()];
			let (vertex_entry, buffers) = if layers { ("vs_particle_layered", &buffers[..]) } else { ("vs_particle", &buffers[..1]) };
			self.maker.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
				label: Some(entry),
				layout: Some(&self.pipeline_layout),
				vertex: wgpu::VertexState { module: &self.module, entry_point: Some(vertex_entry), buffers, compilation_options: Default::default() },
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
					entry_point: Some(entry),
					targets: &[Some(wgpu::ColorTargetState { format: HDR_FORMAT, blend: Some(blend), write_mask: wgpu::ColorWrites::ALL })],
					compilation_options: wgpu::PipelineCompilationOptions { constants: &constants, ..Default::default() },
				}),
				multiview: None,
				cache: self.maker.cache.as_ref(),
			})
		})
	}

	/// The legacy effects' layer composited over the scene.
	pub fn composite(&self) -> &wgpu::RenderPipeline {
		self.composited(0, "fs_legacy_composite")
	}

	/// The layer of what blends after the legacy effects laid over the scene with theirs.
	pub fn over(&self) -> &wgpu::RenderPipeline {
		self.composited(1, "fs_blended_over")
	}

	fn composited(&self, index: usize, entry: &str) -> &wgpu::RenderPipeline {
		self.maker.once(&self.composites[index], &entry, || {
			self.maker.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
				label: Some(entry),
				layout: Some(&self.composite_pipeline_layout),
				vertex: wgpu::VertexState { module: &self.composite_module, entry_point: Some("vs_fullscreen"), buffers: &[], compilation_options: Default::default() },
				primitive: Default::default(),
				depth_stencil: None,
				multisample: Default::default(),
				fragment: Some(wgpu::FragmentState {
					module: &self.composite_module,
					entry_point: Some(entry),
					targets: &[Some(wgpu::ColorTargetState { format: HDR_FORMAT, blend: None, write_mask: wgpu::ColorWrites::ALL })],
					compilation_options: Default::default(),
				}),
				multiview: None,
				cache: self.maker.cache.as_ref(),
			})
		})
	}
}

/// Precomputed camera-independent per-emitter summaries so `encode` never scans all particles.
#[derive(Clone, Copy, Debug)]
pub(super) struct EmitterSummary {
	/// Exact `particles_box` (`position +/- size.max(0)`) for effect occlusion testing.
	pub occlusion_box: Option<(Vec3, Vec3)>,
	/// Tight AABB of particle center positions alone (before `follow_offset`).
	pub pos_bounds: Option<(Vec3, Vec3)>,
	/// Maximum corner reach `size * (1 + |squash|) * sqrt(2)` across particles.
	pub corner_reach: f32,
	/// Average `particle.moved` across particles (`moved_along_view = avg_moved.dot(forward)`).
	pub avg_moved: Vec3,
	/// Maximum particle `size` across particles.
	pub max_size: f32,
	/// Cached `emitter.largest_size()` for O(1) transparent tie-break sorting.
	pub largest_size: f32,
	/// Whether any particle is a burst (`!particle.rate`).
	pub has_non_rate: bool,
}

/// Precomputed camera-independent CPU IEEE-754 trig/fade/velocity data per particle so
/// `encode: particles` does zero trig/pow/sqrt while remaining bit-identical to the reference path.
#[derive(Clone, Copy)]
struct PrecomputedParticle {
	vel_norm: Vec3,
	sin_r: f32,
	cos_r: f32,
	huge_fade: f32,
	stretch: f32,
	vel_ok: bool,
}

/// Every emitter's particles (camera-independent) and texture bind group.
pub struct PreparedParticles {
	particles: Vec<Vec<Particle>>,
	pre: Vec<Vec<PrecomputedParticle>>,
	groups: Vec<ParticleGroup>,
	summaries: Vec<EmitterSummary>,
	drawn_count: usize,
}

impl PreparedParticles {
	/// One emitter's particles.
	pub(super) fn of(&self, emitter: usize) -> &[Particle] {
		self.particles.get(emitter).map_or(&[], Vec::as_slice)
	}

	/// Precomputed summary for one emitter.
	pub(super) fn summary(&self, emitter: usize) -> Option<&EmitterSummary> {
		self.summaries.get(emitter)
	}

	/// Texture bind group for one emitter.
	pub(super) fn group(&self, emitter: usize) -> &wgpu::BindGroup {
		self.groups[emitter].group.as_ref()
	}

	/// How many particles draw (any opacity).
	pub(super) fn drawn(&self) -> usize {
		self.drawn_count
	}

	/// The box the live particles fill at this moment (each a square of its size round its place).
	pub(super) fn bounds(&self) -> Option<(Vec3, Vec3)> {
		self.particles.iter().flatten().filter(|particle| particle.opacity > 0.0).fold(None, |bounds, particle| {
			let half = Vec3::splat(particle.size.max(0.0) * 0.5);
			let (low, high) = (particle.position - half, particle.position + half);
			Some(bounds.map_or((low, high), |(min, max): (Vec3, Vec3)| (min.min(low), max.max(high))))
		})
	}
}

/// A view's particle quads: one vertex buffer, the layers' of the emitters with layers, each emitter's vertex range and
/// the point it sorts by.
pub struct ViewParticles {
	pub(super) buffer: Option<wgpu::Buffer>,
	layer_buffer: Option<wgpu::Buffer>,
	pub draws: Vec<ParticleDraw>,
	/// The box where its particles with LightInfluence read the lights' voxels (render::voxel_field).
	pub lit: Option<(Vec3, Vec3)>,
}

pub struct ParticleDraw {
	pub emitter: usize,
	pub vertices: Range<u32>,
	/// When `indexed`, draw `0..index_count` from `ParticlePipelines::quad_ib()` with `base_vertex`.
	pub indexed: bool,
	pub base_vertex: i32,
	pub index_count: u32,
	/// Whether any of its particles shows two flipbook frames cross-faded (the others read one)
	pub cross_fades: bool,
	/// Where its [`LayerVertex`]es start in the view's layer buffer, for an emitter with layers (Detail, Warp or
	/// AlphaErosion): drawn by the pipeline that reads them
	pub layers: Option<u32>,
	pub center: Vec3,
	/// How far its particles moved along the view since they spawned, on average (away from the
	/// camera positive): what orders emitters at one place before their sizes.
	pub moved: f32,
	/// Whether it adds light (LightEmission above 0: what it leaves of the target and adds may pass the
	/// target's cap) and whether it blends over what is there (below 1), and the box its quads cover in
	/// clip space (x and y from, x and y to; the whole view where a corner is behind the eye): where the
	/// target's cap goes before what blends over it (`Renderer` transparent draws, particle.wgsl
	/// `fs_target_cap`)
	pub adds: bool,
	pub over: bool,
	pub screen: [f32; 4],
	/// Indirect draw slot in `GatedEffectsGpu::draw_indirect` when GPU occlusion gates this `z_offset > 0` draw.
	pub indirect_slot: Option<u32>,
	/// Indirect cap-quad slot in `GatedEffectsGpu::cap_indirect` when GPU occlusion gates this `adds && z_offset > 0` draw.
	pub cap_slot: Option<u32>,
}

/// The box `positions` cover in clip space (x and y from, x and y to), the whole view where one is behind
/// the eye: where what adds light takes the target down to its cap (`ParticleDraw::screen`).
pub(super) fn clip_box(positions: impl Iterator<Item = Vec3>, view_proj: &glam::Mat4) -> [f32; 4] {
	positions
		.into_iter()
		.try_fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |[x0, y0, x1, y1], position| {
			let clip = *view_proj * position.extend(1.0);
			(clip.w > 1e-4).then(|| [x0.min(clip.x / clip.w), y0.min(clip.y / clip.w), x1.max(clip.x / clip.w), y1.max(clip.y / clip.w)])
		})
		.unwrap_or([-1.0, -1.0, 1.0, 1.0])
}

/// An emitter's texture bind group and what of it loaded.
#[derive(Clone)]
pub(super) struct ParticleGroup {
	pub group: Arc<wgpu::BindGroup>,
	/// Its texture loaded: one that did not draws no particle.
	pub texture: bool,
	/// Which of its layers draw.
	pub layers: LayersLoaded,
	/// Why its texture or a layer of it is not drawn, or is drawn from a stand-in, each by what it was loaded as: a
	/// render reports each once, with the first emitter it is met on, and keeps them here for every emitter of the
	/// group (the live fast path's cached entries, live_gpu::FastEffectBindings).
	pub reasons: Arc<[(LoadedAs, String)]>,
}

/// What a particle texture was loaded as: an emitter's own by its key (None), a layer's by its key and use.
pub(super) type LoadedAs = (Option<TextureUse>, String);

/// Whether an emitter's detail and warp did not fail to load (true where it has none): one that did draws as none, the
/// texture's own colour kept and its reads unmoved.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct LayersLoaded {
	pub detail: bool,
	pub warp: bool,
}

fn precompute_emitter(emitter: &ParticleEmitter, list: &[Particle]) -> (Vec<PrecomputedParticle>, EmitterSummary, usize) {
	if list.is_empty() {
		return (
			Vec::new(),
			EmitterSummary {
				occlusion_box: None,
				pos_bounds: None,
				corner_reach: 0.0,
				avg_moved: Vec3::ZERO,
				max_size: 0.0,
				largest_size: emitter.largest_size(),
				has_non_rate: false,
			},
			0,
		);
	}
	let mut occ_min = Vec3::splat(f32::INFINITY);
	let mut occ_max = Vec3::splat(f32::NEG_INFINITY);
	let mut pos_min = Vec3::splat(f32::INFINITY);
	let mut pos_max = Vec3::splat(f32::NEG_INFINITY);
	let mut moved_sum = Vec3::ZERO;
	let mut max_size = 0.0f32;
	let mut corner_reach = 0.0f32;
	let mut has_non_rate = false;
	let mut drawn_count = 0usize;
	let mut emitter_pre = Vec::with_capacity(list.len());
	let slow_sq = SLOWEST_ORIENTED * SLOWEST_ORIENTED;
	let needs_vel = matches!(emitter.orientation, 2 | 3);
	let mut last_rot_bits = 0u32;
	let mut last_sin_cos = (0.0f32, 1.0f32);
	for p in list {
		if p.opacity > 0.0 {
			drawn_count += 1;
		}
		let sz = p.size.max(0.0);
		let half = Vec3::splat(sz);
		occ_min = occ_min.min(p.position - half);
		occ_max = occ_max.max(p.position + half);
		pos_min = pos_min.min(p.position);
		pos_max = pos_max.max(p.position);
		moved_sum += p.moved;
		max_size = max_size.max(sz);
		let stretch: f32 = if p.squash >= 0.0 { 1.0 + p.squash } else { 1.0 / (1.0 - p.squash) };
		corner_reach = corner_reach.max(sz * stretch.max(1.0 / stretch) * std::f32::consts::SQRT_2);
		has_non_rate |= !p.rate;
		let pre_p = if p.opacity <= 0.0 || p.size <= 0.0 {
			PrecomputedParticle {
				vel_norm: Vec3::ZERO,
				sin_r: 0.0,
				cos_r: 1.0,
				huge_fade: 0.0,
				stretch,
				vel_ok: false,
			}
		} else {
			let rot_bits = p.rotation.to_bits();
			let (sin_r, cos_r) = if rot_bits == 0 {
				(0.0, 1.0)
			} else if rot_bits == last_rot_bits {
				last_sin_cos
			} else {
				let sc = p.rotation.to_radians().sin_cos();
				last_rot_bits = rot_bits;
				last_sin_cos = sc;
				sc
			};
			let (vel_norm, vel_ok) = if needs_vel {
				let len_sq = p.velocity.length_squared();
				if len_sq > slow_sq { (p.velocity.normalize_or_zero(), true) } else { (Vec3::ZERO, false) }
			} else {
				(Vec3::ZERO, false)
			};
			PrecomputedParticle {
				vel_norm,
				sin_r,
				cos_r,
				huge_fade: huge_fade(p.size),
				stretch,
				vel_ok,
			}
		};
		emitter_pre.push(pre_p);
	}
	(
		emitter_pre,
		EmitterSummary {
			occlusion_box: Some((occ_min, occ_max)),
			pos_bounds: Some((pos_min, pos_max)),
			corner_reach,
			avg_moved: moved_sum / list.len() as f32,
			max_size,
			largest_size: emitter.largest_size(),
			has_non_rate,
		},
		drawn_count,
	)
}

impl super::Renderer {
	/// Simulates every emitter and loads its texture; one without a texture draws no particles, as
	/// Studio's (particle-orient-texture: TextureContent none or an empty URI, or the old Texture empty,
	/// in every Orientation, where r-object drew solid quads), nor one whose texture cannot be loaded
	/// (an attack run: an emitter whose flipbook the account may not download).
	/// Each emitter's texture bind group and what of it loaded.
	/// `preloaded`: the colour textures loaded ahead (the particles' own, their details); `warps`: the warps, loaded as data.
	pub(super) fn particle_groups_with(&self, scene: &Scene, preloaded: &HashMap<String, Arc<super::resources::GpuTexture>>, warps: &HashMap<String, Arc<super::resources::GpuTexture>>, missing: &mut Vec<String>) -> Vec<ParticleGroup> {
		type Texture = Arc<super::resources::GpuTexture>;
		// a texture (which says why it stands in, if it does), or why it is not drawn
		type Load = Result<Texture, String>;
		let reason = |load: &Load| match load {
			Ok(texture) => texture.stand_in.as_deref().map(str::to_string),
			Err(why) => Some(why.clone()),
		};
		// each texture loaded once and its failure or stand-in reported once, with the first emitter it is met on
		let mut loads: HashMap<LoadedAs, Load> = HashMap::new();
		let mut load = |loaded_as: LoadedAs, ahead: &HashMap<String, Texture>, emitter: &ParticleEmitter, not_drawn: &str| -> Load {
			loads
				.entry(loaded_as)
				.or_insert_with_key(|(usage, key)| {
					let loaded = match ahead.get(key) {
						Some(texture) => Ok(texture.clone()),
						None => self.load_whole(key, usage.unwrap_or(TextureUse::Color)),
					};
					let load: Load = loaded.map_err(|error| format!("{error:#} ({not_drawn} not drawn)"));
					missing.extend(reason(&load).map(|why| format!("{}: {why}", emitter.path)));
					load
				})
				.clone()
		};
		// the groups, by the emitter's texture, its detail's and its warp's
		type Key = (Option<String>, Option<String>, Option<String>);
		let mut cache: HashMap<Key, ParticleGroup> = HashMap::new();
		let layer_key = |emitter: &ParticleEmitter, detail: bool| {
			let (detail_texture, warp_texture) = emitter.layer_textures();
			Some(super::transcode::image_key(if detail { detail_texture } else { warp_texture }?))
		};
		let mut groups = Vec::with_capacity(scene.particles.len());
		for emitter in &scene.particles {
			let texture_key = super::transcode::emitter_key(emitter);
			// an upload drawn for a transcode not to be had now is drawn, and reported
			let texture = texture_key.clone().map(|key| ((None, key.clone()), load((None, key), preloaded, emitter, "its particles are")));
			let (detail_key, warp_key) = (layer_key(emitter, true), layer_key(emitter, false));
			let mut layer = |key: &Option<String>, usage: TextureUse| {
				let loaded_as = (Some(usage), key.clone()?);
				let ahead = if usage == TextureUse::Color { preloaded } else { warps };
				Some((loaded_as.clone(), load(loaded_as, ahead, emitter, "its layer is")))
			};
			let (detail, warp) = (layer(&detail_key, TextureUse::Color), layer(&warp_key, TextureUse::Data));
			let group = cache.entry((texture_key, detail_key, warp_key)).or_insert_with(|| {
				// a layer whose texture does not load draws as none (white for a detail its particles then leave out, a
				// flat warp)
				let view = |layer: &Option<(LoadedAs, Load)>, none: &wgpu::TextureView| match layer {
					Some((_, Ok(texture))) => texture.view(),
					_ => none.clone(),
				};
				let (detail_view, warp_view) = (view(&detail, &self.defaults.white.view), view(&warp, &self.defaults.normal.view));
				let texture_view = view(&texture, &self.defaults.white.view);
				let group = Arc::new(self.gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
					label: Some("particle texture"),
					layout: &self.particles.layout,
					entries: &[
						wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&texture_view) },
						wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.particles.sampler) },
						wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&detail_view) },
						wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&warp_view) },
						wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::Sampler(&self.particles.layer_sampler) },
					],
				}));
				let failed = |layer: &Option<(LoadedAs, Load)>| matches!(layer, Some((_, Err(_))));
				ParticleGroup {
					group,
					texture: matches!(texture, Some((_, Ok(_)))),
					layers: LayersLoaded { detail: !failed(&detail), warp: !failed(&warp) },
					reasons: [&texture, &detail, &warp].into_iter().flatten().filter_map(|(loaded_as, load)| Some((loaded_as.clone(), reason(load)?))).collect(),
				}
			});
			groups.push(group.clone());
		}
		groups
	}

	/// The particles of every emitter (made ahead, a clip's frames on its producer's threads: `ahead`;
	/// else here) with their bind groups (`particle_groups`): none for an emitter whose texture did not
	/// load.
	pub(super) fn prepare_particles(&self, scene: &Scene, groups: &[ParticleGroup], ahead: Option<Vec<Vec<Particle>>>, live_serial: bool) -> PreparedParticles {
		let particles: Vec<Vec<Particle>> = match ahead {
			Some(ahead) if ahead.len() == groups.len() => ahead.into_iter().zip(groups).map(|(particles, group)| if group.texture { particles } else { Vec::new() }).collect(),
			_ => {
				let simulated = |(emitter, group): (&ParticleEmitter, &ParticleGroup)| if group.texture { simulate(emitter) } else { Vec::new() };
				if live_serial || scene.live || scene.particles.len() < 8 || !crate::par::spread(scene.particles.len(), crate::par::CLIP_EMITTERS) {
					scene.particles.iter().zip(groups).map(simulated).collect()
				} else {
					use rayon::prelude::*;
					scene.particles.par_iter().zip(groups.par_iter()).map(simulated).collect()
				}
			}
		};
		let mut pre: Vec<Vec<PrecomputedParticle>> = Vec::with_capacity(particles.len());
		let mut drawn_count = 0usize;
		let summaries = scene
			.particles
			.iter()
			.zip(&particles)
			.map(|(emitter, list): (&ParticleEmitter, &Vec<Particle>)| {
				let (emitter_pre, summary, drawn) = precompute_emitter(emitter, list);
				drawn_count += drawn;
				pre.push(emitter_pre);
				summary
			})
			.collect();
		PreparedParticles { particles, pre, groups: groups.to_vec(), summaries, drawn_count }
	}

	/// The particles' quads seen from `camera` (a view of `aspect` width / height), the emitters making `rate`
	/// of what their Rate emits (the view's graphics quality). Particles that would cover more than
	/// [`MAX_OVERDRAW`] viewports are thinned evenly, noted in `missing`.
	#[allow(clippy::too_many_arguments)]
	pub(super) fn particle_geometry(&self, scene: &Scene, prepared: &PreparedParticles, camera: &Camera, aspect: f32, rate: f32, missing: &mut Vec<String>, lease: &super::reuse::Lease) -> ViewParticles {
		// emitters on parts following the camera stand under this one (`followed`)
		let moved: Vec<Option<(ParticleEmitter, Vec<Particle>)>> = scene.particles.iter().zip(&prepared.particles).map(|(emitter, particles)| followed(emitter, particles, camera)).collect();
		let emitters = || scene.particles.iter().zip(&prepared.particles).zip(&moved).map(|((emitter, particles), moved)| match moved {
			Some((emitter, particles)) => (emitter, particles.as_slice()),
			None => (emitter, particles.as_slice()),
		});
		let covered: f32 = emitters().map(|(emitter, particles)| coverage(emitter, particles, camera, aspect, rate)).sum();
		let keep = if covered > MAX_OVERDRAW { MAX_OVERDRAW / covered } else { 1.0 };
		if keep < 1.0 {
			missing.push(format!("particles: they would cover the view {covered:.0} times over; drawing {:.1} % of each emitter's", keep * 100.0));
		}
		let mut vertices = Vec::new();
		let mut layer_vertices = Vec::new();
		let mut draws = Vec::new();
		let forward = -Vec3::from(camera.world.matrix3.z_axis);
		// the frame's own projection (render_view's frame uniform): quads off the view are left out
		let view_proj = camera.view_projection(aspect);
		for (index, (emitter, particles)) in emitters().enumerate() {
			let start = vertices.len() as u32;
			let layer_start = layer_vertices.len() as u32;
			quads_at(emitter, particles, camera, rate, keep, Some(&view_proj), &mut vertices, emitter.layers.is_some().then_some((&mut layer_vertices, prepared.groups[index].layers)));
			if vertices.len() as u32 > start {
				let moved = particles.iter().map(|particle| particle.moved.dot(forward)).sum::<f32>() / particles.len().max(1) as f32;
				let cross_fades = vertices[start as usize..].iter().any(|vertex| vertex.params[3] != 0.0);
				let screen = clip_box(vertices[start as usize..].iter().map(|vertex| Vec3::from(vertex.position)), &view_proj);
				let light_emission = emitter.light_emission;
				draws.push(ParticleDraw {
					emitter: index,
					vertices: start..vertices.len() as u32,
					indexed: false,
					base_vertex: 0,
					index_count: 0,
					cross_fades,
					layers: emitter.layers.is_some().then_some(layer_start),
					center: Vec3::from(emitter.cframe.translation),
					moved,
					adds: light_emission > 0.0,
					over: light_emission < 1.0,
					screen,
					indirect_slot: None,
					cap_slot: None,
				});
			}
		}
		let buffer = (!vertices.is_empty()).then(|| lease.buffer("particles", wgpu::BufferUsages::VERTEX, bytemuck::cast_slice(&vertices)));
		let layer_buffer = (!layer_vertices.is_empty()).then(|| lease.buffer("particle layers", wgpu::BufferUsages::VERTEX, bytemuck::cast_slice(&layer_vertices)));
		// each corner read up to PARTICLE_READ studs towards the camera
		let lit = super::voxel_field::bounds(vertices.iter().filter(|vertex| vertex.params[1] > 0.0).map(|vertex| Vec3::from(vertex.position)), super::voxel_field::PARTICLE_READ);
		ViewParticles { buffer, layer_buffer, draws, lit }
	}

	/// Fast bit-exact CPU particle quad builder: O(emitters) conservative overdraw fast-path,
	/// O(emitters) 4-side-plane frustum cull, precomputed IEEE-754 trig/fade/stretch/velocity from
	/// `prepare_particles`, and single-pass `off_view` + `clip_box` + `lit` (0 ULP diff vs `particle_geometry`).
	#[allow(clippy::too_many_arguments)]
	pub(super) fn particle_geometry_fast(
		&self,
		scene: &Scene,
		prepared: &PreparedParticles,
		indirect_scene: &super::indirect::IndirectScene,
		camera: &Camera,
		aspect: f32,
		rate: f32,
		missing: &mut Vec<String>,
		lease: &super::reuse::Lease,
	) -> ViewParticles {
		if scene.particles.is_empty() {
			return ViewParticles { buffer: None, layer_buffer: None, draws: Vec::new(), lit: None };
		}
		let m = camera.world.matrix3;
		let (camera_right, camera_up, camera_back) = (Vec3::from(m.x_axis), Vec3::from(m.y_axis), Vec3::from(m.z_axis));
		let forward = -camera_back;
		let tan = (camera.fov.to_radians() * 0.5).tan();
		let aspect_safe = aspect.max(1e-3);
		let view_proj = camera.view_projection(aspect);
		let side_planes = super::indirect::frustum_planes(view_proj);

		// O(emitters) mathematically conservative upper bound on total viewport coverage + frustum cull.
		let mut upper_cov = 0.0f32;
		let mut visible: Vec<(usize, Vec3, f32)> = Vec::with_capacity(scene.particles.len().min(64));
		let mut est_particles = 0usize;
		for (index, emitter) in scene.particles.iter().enumerate() {
			let list = &prepared.particles[index];
			if list.is_empty() {
				continue;
			}
			let summary = &prepared.summaries[index];
			let Some((pmin, pmax)) = summary.pos_bounds else { continue };
			let follow_off = emitter.follow.filter(|_| emitter.births.is_none()).map_or(Vec3::ZERO, |f| f.offset(camera.eye, forward));
			let (pmin, pmax) = (pmin + follow_off, pmax + follow_off);
			let em_center = Vec3::from(emitter.cframe.translation) + follow_off;
			let rate_share = super::distance_lod(camera.eye.distance(em_center)) * rate;
			if rate_share <= 0.0 && !summary.has_non_rate {
				continue;
			}
			let near_c = Vec3::new(
				if forward.x >= 0.0 { pmin.x } else { pmax.x },
				if forward.y >= 0.0 { pmin.y } else { pmax.y },
				if forward.z >= 0.0 { pmin.z } else { pmax.z },
			);
			let far_c = Vec3::new(
				if forward.x >= 0.0 { pmax.x } else { pmin.x },
				if forward.y >= 0.0 { pmax.y } else { pmin.y },
				if forward.z >= 0.0 { pmax.z } else { pmin.z },
			);
			let min_depth = (near_c - camera.eye).dot(forward);
			let max_depth = (far_c - camera.eye).dot(forward);

			if summary.max_size > 0.0 && max_depth > -2.0 * summary.max_size && (emitter.orientation != 0 || max_depth >= camera.near) {
				let near = min_depth.max(camera.near);
				let ratio = summary.max_size / (near * tan).max(1e-6);
				let per_p = (ratio * ratio / aspect_safe).min(1.0);
				upper_cov += list.len() as f32 * per_p;
			}

			if max_depth <= 0.0 {
				continue;
			}
			let reach = Vec3::splat(summary.corner_reach);
			let (bmin, bmax) = (pmin - reach, pmax + reach);
			let mut outside = false;
			for p in &side_planes[0..4] {
				let corner = Vec3::new(if p[0] >= 0.0 { bmax.x } else { bmin.x }, if p[1] >= 0.0 { bmax.y } else { bmin.y }, if p[2] >= 0.0 { bmax.z } else { bmin.z });
				if p[0] * corner.x + p[1] * corner.y + p[2] * corner.z + p[3] < -1e-3 {
					outside = true;
					break;
				}
			}
			if !outside {
				est_particles += list.len();
				visible.push((index, follow_off, rate_share));
			}
		}

		let keep = if upper_cov > MAX_OVERDRAW {
			let covered: f32 = scene
				.particles
				.iter()
				.zip(&prepared.particles)
				.map(|(emitter, list)| {
					if let Some((em, moved)) = followed(emitter, list, camera) {
						coverage(&em, &moved, camera, aspect, rate)
					} else {
						coverage(emitter, list, camera, aspect, rate)
					}
				})
				.sum();
			if covered > MAX_OVERDRAW {
				let k = MAX_OVERDRAW / covered;
				missing.push(format!("particles: they would cover the view {covered:.0} times over; drawing {:.1} % of each emitter's", k * 100.0));
				k
			} else {
				1.0
			}
		} else {
			1.0
		};

		if visible.is_empty() {
			return ViewParticles { buffer: None, layer_buffer: None, draws: Vec::new(), lit: None };
		}

		let mut draws: Vec<ParticleDraw> = Vec::with_capacity(visible.len());
		let mut lit_min = Vec3::splat(f32::INFINITY);
		let mut lit_max = Vec3::splat(f32::NEG_INFINITY);
		let mut any_lit = false;
		let need_keep_rng = keep < 1.0;
		let mut layer_vertices = Vec::new();

		let (_, buffer) = indirect_scene.build_particles(&self.gpu, |vertices| {
			vertices.reserve(est_particles * 4);
			for (index, follow_off, rate_share) in visible {
				let emitter = &scene.particles[index];
				let list = &prepared.particles[index];
				let summary = &prepared.summaries[index];
				let em_center = Vec3::from(emitter.cframe.translation) + follow_off;
				let light_influence = emitter.light_influence.clamp(0.0, 1.0);
				let light_emission = emitter.light_emission;
				let start = vertices.len() as u32;

				// Legacy mounted effects sort per-particle back to front, and an emitter's layers have vertices of their
				// own: use exact `quads_at` (non-indexed).
				let layer_start = layer_vertices.len() as u32;
				if (emitter.mount.is_some() && list.len() > 1) || emitter.layers.is_some() {
					let layers = emitter.layers.is_some().then_some((&mut layer_vertices, prepared.groups[index].layers));
					if let Some((em, moved_list)) = followed(emitter, list, camera) {
						quads_at(&em, &moved_list, camera, rate, keep, Some(&view_proj), vertices, layers);
					} else {
						quads_at(emitter, list, camera, rate, keep, Some(&view_proj), vertices, layers);
					}
					if vertices.len() as u32 > start {
						let slice = &vertices[start as usize..];
						let cross_fades = slice.iter().any(|v| v.params[3] != 0.0);
						let screen = clip_box(slice.iter().map(|v| Vec3::from(v.position)), &view_proj);
						if light_influence > 0.0 {
							for v in slice {
								let p = Vec3::from(v.position);
								lit_min = lit_min.min(p);
								lit_max = lit_max.max(p);
							}
							any_lit = true;
						}
						draws.push(ParticleDraw {
							emitter: index,
							vertices: start..vertices.len() as u32,
							indexed: false,
							base_vertex: 0,
							index_count: 0,
							cross_fades,
							layers: emitter.layers.is_some().then_some(layer_start),
							center: em_center,
							moved: summary.avg_moved.dot(forward),
							adds: light_emission > 0.0,
							over: light_emission < 1.0,
							screen,
							indirect_slot: None,
							cap_slot: None,
						});
					}
					continue;
				}

				let pre_list = &prepared.pre[index];
				let grid = emitter.flipbook_grid();
				let params3 = [emitter.brightness.max(0.0) * PARTICLE_RADIANCE, light_influence, light_emission];
				let extra = [emitter.cap, emitter.white_share, emitter.alpha_ramp.1, emitter.alpha_ramp.0];
				let z_offset = emitter.z_offset;
				let orient = emitter.orientation;
				let spin_texture = emitter.spin_texture;
				let is_flat = matches!(orient, 2 | 3);
				let need_rate_rng = rate_share < 1.0;
				let use_indexed = list.len() <= MAX_PARTICLES;
				let mut cross_fades = false;
				let mut screen = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
				let mut screen_behind = false;
				let mut quad_count = 0u32;

				let em_m = emitter.cframe.matrix3;
				let (em_x, em_z, em_dir) = if orient == 3 {
					(
						Vec3::from(em_m.x_axis).normalize_or(Vec3::X),
						Vec3::from(em_m.z_axis).normalize_or(Vec3::Z),
						glam::Mat3::from(em_m) * NORMALS[emitter.emission_direction.min(5) as usize],
					)
				} else {
					(Vec3::X, Vec3::Z, Vec3::ZERO)
				};

				for (particle, pre) in list.iter().zip(pre_list) {
					let rate_val = if particle.rate && need_rate_rng { thinned(rate_share, draw(emitter, RATE_SEED, particle)) } else { 1.0 };
					let keep_val = if need_keep_rng { thinned(keep, draw(emitter, OVERDRAW_SEED, particle)) } else { 1.0 };
					let fade = pre.huge_fade * rate_val * keep_val;
					if particle.size <= 0.0 || particle.opacity <= 0.0 || fade <= 0.0 {
						continue;
					}
					let center = particle.position + follow_off;
					let size = particle.size;
					let depth = (center - camera.eye).dot(forward);
					if depth <= 0.0 {
						continue;
					}
					if is_flat && !pre.vel_ok {
						continue;
					}
					let velocity = pre.vel_norm;
					let (right, up) = match orient {
						1 => (Vec3::Y.cross(camera.eye - center).normalize_or(camera_right), Vec3::Y),
						2 => {
							let up = velocity.cross(camera_back);
							(velocity, if up.length_squared() > 1e-8 { up.normalize() } else { camera_right })
						}
						3 => {
							let residue = Vec3::Y - velocity * velocity.y;
							let residue = residue - velocity * velocity.dot(residue);
							let up = if residue.length_squared() > VERTICAL * VERTICAL {
								residue.normalize()
							} else {
								let emitted = em_dir.normalize_or(velocity);
								let across = |axis: Vec3| axis - velocity * velocity.dot(axis);
								let tilt = if across(em_z).length_squared() > 1e-6 {
									across(em_z)
								} else if emitted.dot(em_z) > 0.0 {
									across(-em_x)
								} else {
									continue;
								};
								(tilt * -emitted.y.signum()).normalize()
							};
							(velocity.cross(up), up)
						}
						_ => (camera_right, camera_up),
					};
					let (sin, cos) = (pre.sin_r, pre.cos_r);
					let (right, up) = if spin_texture { (right, up) } else { (right * cos + up * sin, up * cos - right * sin) };
					let stretch = pre.stretch;
					let (width, height) = (2.0 * size / stretch, 2.0 * size * stretch);
					let (half_right, half_up) = (right * (width * 0.5), up * (height * 0.5));
					let corners = [center - half_right + half_up, center + half_right + half_up, center - half_right - half_up, center + half_right - half_up];

					// Single projection shared by off_view cull and clip_box!
					let clips = [
						view_proj * corners[0].extend(1.0),
						view_proj * corners[1].extend(1.0),
						view_proj * corners[2].extend(1.0),
						view_proj * corners[3].extend(1.0),
					];
					let mut all_px = true;
					let mut all_nx = true;
					let mut all_py = true;
					let mut all_ny = true;
					for clip in &clips {
						let eps = 1e-4 * (clip.x.abs() + clip.y.abs() + clip.w.abs()) + 1e-6;
						all_px &= clip.x - clip.w > eps;
						all_nx &= -clip.x - clip.w > eps;
						all_py &= clip.y - clip.w > eps;
						all_ny &= -clip.y - clip.w > eps;
					}
					if all_px || all_nx || all_py || all_ny {
						continue;
					}
					let d0 = (corners[0] - camera.eye).dot(forward);
					let d1 = (corners[1] - camera.eye).dot(forward);
					let d2 = (corners[2] - camera.eye).dot(forward);
					let d3 = (corners[3] - camera.eye).dot(forward);
					if (d0 <= 0.0 && d1 <= 0.0 && d2 <= 0.0 && d3 <= 0.0) || (d0 - z_offset <= 0.0 && d1 - z_offset <= 0.0 && d2 - z_offset <= 0.0 && d3 - z_offset <= 0.0) {
						continue;
					}

					if !screen_behind {
						for clip in &clips {
							if clip.w <= 1e-4 {
								screen_behind = true;
								break;
							}
							let nx = clip.x / clip.w;
							let ny = clip.y / clip.w;
							screen[0] = screen[0].min(nx);
							screen[1] = screen[1].min(ny);
							screen[2] = screen[2].max(nx);
							screen[3] = screen[3].max(ny);
						}
					}
					if light_influence > 0.0 {
						for c in &corners {
							lit_min = lit_min.min(*c);
							lit_max = lit_max.max(*c);
						}
						any_lit = true;
					}

					let normal = (camera.eye - center).normalize_or(camera_back);
					let norm4 = [normal.x, normal.y, normal.z, if is_flat { FLAT_SOFT_DEPTH } else { size * SOFT_DEPTH }];
					let (frame, next, blend) = particle.frames;
					cross_fades |= blend != 0.0;
					let (a, b) = (cell(frame, grid), cell(next, grid));
					let color = [particle.color.x, particle.color.y, particle.color.z, particle.opacity * fade];
					let params = [params3[0], params3[1], params3[2], blend];
					let mk = |position: Vec3, u: f32, v: f32| {
						let (u, v) = if spin_texture { (0.5 + (u - 0.5) * cos - (v - 0.5) * sin, 0.5 + (u - 0.5) * sin + (v - 0.5) * cos) } else { (u, v) };
						ParticleVertex {
							position: position.into(),
							uv: [a[0] + (a[2] - a[0]) * u, a[1] + (a[3] - a[1]) * v, b[0] + (b[2] - b[0]) * u, b[1] + (b[3] - b[1]) * v],
							color,
							normal: norm4,
							params,
							extra,
							z_offset,
						}
					};
					let tl = mk(corners[0], 0.0, 0.0);
					let tr = mk(corners[1], 1.0, 0.0);
					let bl = mk(corners[2], 0.0, 1.0);
					let br = mk(corners[3], 1.0, 1.0);
					if use_indexed {
						vertices.extend_from_slice(&[tl, tr, bl, br]);
					} else {
						vertices.extend_from_slice(&[tl, bl, br, tl, br, tr]);
					}
					quad_count += 1;
				}

				if quad_count > 0 {
					draws.push(ParticleDraw {
						emitter: index,
						vertices: start..vertices.len() as u32,
						indexed: use_indexed,
						base_vertex: start as i32,
						index_count: quad_count * 6,
						cross_fades,
						layers: None,
						center: em_center,
						moved: summary.avg_moved.dot(forward),
						adds: light_emission > 0.0,
						over: light_emission < 1.0,
						screen: if screen_behind { [-1.0, -1.0, 1.0, 1.0] } else { screen },
						indirect_slot: None,
						cap_slot: None,
					});
				}
			}
		});

		let lit = any_lit.then(|| {
			let margin = Vec3::splat(super::voxel_field::PARTICLE_READ);
			(lit_min - margin, lit_max + margin)
		});
		let layer_buffer = (!layer_vertices.is_empty()).then(|| lease.buffer("particle layers", wgpu::BufferUsages::VERTEX, bytemuck::cast_slice(&layer_vertices)));
		ViewParticles { buffer, layer_buffer, draws, lit }
	}

	/// Draws one emitter of `view` into the main pass, or a legacy effect's into its linear-light layer
	/// (the frame bind group is set).
	#[allow(clippy::too_many_arguments)]
	pub(super) fn draw_particles(
		&self,
		pass: &mut wgpu::RenderPass<'_>,
		view: &ViewParticles,
		draw: &ParticleDraw,
		prepared: &PreparedParticles,
		samples: u32,
		linear: bool,
		gated: Option<&super::indirect::GatedEffectsGpu>,
	) {
		let Some(buffer) = &view.buffer else {
			return;
		};
		pass.set_bind_group(1, prepared.groups[draw.emitter].group.as_ref(), &[]);
		if let (Some(layer_start), Some(layer_buffer), false) = (draw.layers, &view.layer_buffer, linear) {
			// both buffers from the emitter's first vertex, drawn from 0 (its gate counts from 0 too)
			let stride = |size: usize, start: u32| start as u64 * size as u64;
			pass.set_pipeline(self.particles.pipeline(samples, draw.cross_fades, true));
			pass.set_vertex_buffer(0, buffer.slice(stride(std::mem::size_of::<ParticleVertex>(), draw.vertices.start)..));
			pass.set_vertex_buffer(1, layer_buffer.slice(stride(std::mem::size_of::<LayerVertex>(), layer_start)..));
			match (gated, draw.indirect_slot) {
				(Some(g), Some(slot)) => pass.draw_indirect(&g.draw_indirect, slot as u64 * super::indirect::GATE_STRIDE),
				_ => pass.draw(0..draw.vertices.len() as u32, 0..1),
			}
			return;
		}
		pass.set_pipeline(if linear { self.particles.linear(samples, draw.cross_fades) } else { self.particles.pipeline(samples, draw.cross_fades, false) });
		pass.set_vertex_buffer(0, buffer.slice(..));
		if draw.indexed {
			pass.set_index_buffer(self.particles.quad_ib().slice(..), wgpu::IndexFormat::Uint32);
			if let (Some(g), Some(slot)) = (gated, draw.indirect_slot) {
				pass.draw_indexed_indirect(&g.draw_indirect, slot as u64 * super::indirect::GATE_STRIDE);
			} else {
				pass.draw_indexed(0..draw.index_count, draw.base_vertex, 0..1);
			}
		} else if let (Some(g), Some(slot)) = (gated, draw.indirect_slot) {
			pass.draw_indirect(&g.draw_indirect, slot as u64 * super::indirect::GATE_STRIDE);
		} else {
			pass.draw(draw.vertices.clone(), 0..1);
		}
	}
}

/// An emitter on a part a game keeps under the camera (scene::follow), as seen from `camera`: its
/// steady state moved to where the part stands for it. None for any other emitter, and for one a
/// playback emitted (its births were made where the part moved, frame by frame).
pub(crate) fn followed(emitter: &ParticleEmitter, particles: &[Particle], camera: &Camera) -> Option<(ParticleEmitter, Vec<Particle>)> {
	let follow = emitter.follow.filter(|_| emitter.births.is_none())?;
	let offset = follow.offset(camera.eye, -Vec3::from(camera.world.matrix3.z_axis));
	let mut moved = emitter.clone();
	moved.cframe.translation += glam::Vec3A::from(offset);
	let particles = particles.iter().map(|particle| Particle { position: particle.position + offset, ..*particle }).collect();
	Some((moved, particles))
}

/// The corners of a frame's cell in the flipbook grid (left-to-right, top-to-bottom).
fn cell(frame: u32, (columns, rows): (u32, u32)) -> [f32; 4] {
	let (column, row) = (frame % columns, (frame / columns) % rows);
	[column as f32 / columns as f32, row as f32 / rows as f32, (column + 1) as f32 / columns as f32, (row + 1) as f32 / rows as f32]
}

/// How many viewports' worth of pixels an emitter's `particles` cover seen from `camera` (each quad at
/// most one): the size of the blended work they make. A quad counts the part of it on screen (a map's
/// mist, beside and behind a first-person camera as much as before it, counted 160-345 views where
/// the view showed a fraction of that), less what the far Rate thins.
/// The emitter makes `rate` of what its Rate emits (a graphics quality level's share,
/// crate::quality::Quality::particle_rate).
pub(crate) fn coverage(emitter: &ParticleEmitter, particles: &[Particle], camera: &Camera, aspect: f32, rate: f32) -> f32 {
	let m = camera.world.matrix3;
	let (right, up, forward) = (Vec3::from(m.x_axis), Vec3::from(m.y_axis), -Vec3::from(m.z_axis));
	let tan = (camera.fov.to_radians() * 0.5).tan();
	let aspect = aspect.max(1e-3);
	let rate_share = super::distance_lod(camera.eye.distance(Vec3::from(emitter.cframe.translation))) * rate;
	particles
		.iter()
		.map(|particle| {
			let drawn = if particle.rate { thinned(rate_share, draw(emitter, RATE_SEED, particle)) } else { 1.0 };
			// ZOffset and Squash keep the area on screen
			let offset = particle.position - camera.eye;
			let depth = offset.dot(forward);
			let size = particle.size;
			if drawn <= 0.0 || depth <= -2.0 * size {
				return 0.0;
			}
			// a quad facing the camera lies at one depth: behind the near plane none of it shows
			if emitter.orientation == 0 && depth < camera.near {
				return 0.0;
			}
			let near = depth.max(camera.near);
			// turned otherwise, a quad reaching past the eye may cover the view from beside it
			if emitter.orientation != 0 && depth < size {
				let view_height = 2.0 * near * tan;
				return drawn * (4.0 * size * size / (view_height * view_height * aspect)).min(1.0);
			}
			// its square on screen (half extents in the view's -1..1), clipped to the view
			let (scale_x, scale_y) = (1.0 / (near * tan * aspect), 1.0 / (near * tan));
			let (x, y, half_x, half_y) = (offset.dot(right) * scale_x, offset.dot(up) * scale_y, size * scale_x, size * scale_y);
			let across = ((x + half_x).min(1.0) - (x - half_x).max(-1.0)).max(0.0);
			let tall = ((y + half_y).min(1.0) - (y - half_y).max(-1.0)).max(0.0);
			drawn * across * tall * 0.25
		})
		.sum()
}

/// How many viewports' worth of pixels `triangles` shade from `view`, overlaps counted each time: each
/// one clipped to the view and measured as it lands on screen. [`coverage`] takes a particle for a
/// square facing the camera, which is cheap and enough to bound a render; a ring lying flat or a quad
/// seen edge-on shades a fraction of that (one effect's peak: 101 viewports by the square, 24 by
/// the engine's pixel-shader count), so what the GPU really does is priced here.
pub(crate) fn shaded_area(view: &Mat4, triangles: impl Iterator<Item = [Vec3; 3]>) -> f32 {
	let inside: [fn(glam::Vec4) -> f32; 5] = [|c| c.w + c.x, |c| c.w - c.x, |c| c.w + c.y, |c| c.w - c.y, |c| c.w - 1e-4];
	let mut area = 0.0;
	let (mut polygon, mut next): (Vec<glam::Vec4>, Vec<glam::Vec4>) = (Vec::with_capacity(9), Vec::with_capacity(9));
	for triangle in triangles {
		polygon.clear();
		polygon.extend(triangle.iter().map(|corner| *view * corner.extend(1.0)));
		for side in inside {
			next.clear();
			for (index, &a) in polygon.iter().enumerate() {
				let b = polygon[(index + 1) % polygon.len()];
				let (from, to) = (side(a), side(b));
				if from >= 0.0 {
					next.push(a);
				}
				if (from >= 0.0) != (to >= 0.0) {
					next.push(a + (b - a) * (from / (from - to)));
				}
			}
			std::mem::swap(&mut polygon, &mut next);
			if polygon.is_empty() {
				break;
			}
		}
		if polygon.len() < 3 {
			continue;
		}
		let (mut twice, first) = (0.0, polygon[0]);
		let first = (first.x / first.w, first.y / first.w);
		for pair in polygon[1..].windows(2) {
			let (a, b) = ((pair[0].x / pair[0].w - first.0, pair[0].y / pair[0].w - first.1), (pair[1].x / pair[1].w - first.0, pair[1].y / pair[1].w - first.1));
			twice += a.0 * b.1 - a.1 * b.0;
		}
		// the view is 2 by 2 in these units
		area += twice.abs() * 0.125;
	}
	area
}

/// The pixels an emitter's particles really shade, in viewports: their quads as drawn.
pub(crate) fn shaded(emitter: &ParticleEmitter, particles: &[Particle], camera: &Camera, aspect: f32) -> f32 {
	let view = camera.view_projection(aspect);
	let mut vertices = Vec::new();
	quads(emitter, particles, camera, 1.0, Some(&view), &mut vertices);
	shaded_area(&view, vertices.chunks_exact(3).map(|t| [Vec3::from(t[0].position), Vec3::from(t[1].position), Vec3::from(t[2].position)]))
}

/// A particle's fixed draw in [0, 1) against a thinning's share, by its emission (`stream`): which
/// particle it is whatever dies around it, from frame to frame.
fn draw(emitter: &ParticleEmitter, seed: u64, particle: &Particle) -> f32 {
	Rng::new(emitter.seed ^ seed, particle.stream).unit()
}

/// How much of a particle a thinning to `share` draws (its opacity scaled), by its `draw`: all of
/// those well below the share, none above, and a margin of THIN_MARGIN of the share between fading
/// out, placed so that the share's worth is drawn (and at most 1.1 times the share's quads). As the
/// share moves with the view, a particle at the margin fades over frames instead of popping in and
/// out (a map's mist, cut to 37-79 % of its particles by the overdraw cap as a camera turned, its
/// clouds popping in a frame and out the next).
fn thinned(share: f32, draw: f32) -> f32 {
	if share >= 1.0 {
		return 1.0;
	}
	if share <= 0.0 {
		return 0.0;
	}
	let margin = THIN_MARGIN * share;
	// the ramp's top: the share drawn is the area under clamp((top - draw) / margin, 0, 1) over [0, 1)
	let top = if 1.0 - share <= margin * 0.5 { 1.0 + margin - (2.0 * margin * (1.0 - share)).sqrt() } else { share + margin * 0.5 };
	((top - draw) / margin).clamp(0.0, 1.0)
}

/// Appends an emitter's particles as quads (triangle lists) seen from `camera`, in draw order; `keep`
/// below 1 draws that share of them (`thinned`).
/// The particles' quads seen from `camera`, as two triangles each, in their order; with `view` (the
/// frame's view-projection) leaving out those no pixel of the view can show ([`off_view`]).
pub fn quads(emitter: &ParticleEmitter, particles: &[Particle], camera: &Camera, keep: f32, view: Option<&Mat4>, out: &mut Vec<ParticleVertex>) {
	quads_at(emitter, particles, camera, 1.0, keep, view, out, None);
}

/// [`quads`] where the emitter makes `rate` of what its Rate emits: a graphics quality level's share
/// (crate::quality::Quality::particle_rate: the client's Rate 300 emitter made 0.100 of level 21's at levels 1
/// and 2, 0.240 at 5, 0.480 at 10, 0.765 at 16, within 1 % of max(level, 2) / 21, and `Emit(300)` 300 at every
/// level), thinned as the far Rate is (by each particle's fixed draw, bursts kept whole). With `layers`, for an emitter
/// with layers, each particle also writes its vertices' [`LayerVertex`] there, one for one with `out`'s, but for
/// a layer that did not load ([`particle_layers`]).
#[allow(clippy::too_many_arguments)]
pub(super) fn quads_at(emitter: &ParticleEmitter, particles: &[Particle], camera: &Camera, rate: f32, keep: f32, view: Option<&Mat4>, out: &mut Vec<ParticleVertex>, mut layers: Option<(&mut Vec<LayerVertex>, LayersLoaded)>) {
	let m = camera.world.matrix3;
	let (camera_right, camera_up, camera_back) = (Vec3::from(m.x_axis), Vec3::from(m.y_axis), Vec3::from(m.z_axis));
	let grid = emitter.flipbook_grid();
	let params3 = [emitter.brightness.max(0.0) * PARTICLE_RADIANCE, emitter.light_influence.clamp(0.0, 1.0), emitter.light_emission];
	// far off, an emitter shows that share of what its Rate emits, evenly over its particles' ages, by
	// the camera's distance to its centre (super::distance_lod), and all of a burst (particle-far-rate:
	// squares over boxes 50 to 2,000 studs off, the same size on screen, Rate 40 for 1 s against 40
	// emitted at once: Studio's Rate light 0.88 / 0.64 / 0.38 of the near boxes' at 300 / 500 / 700
	// studs, nothing from 1,000, its bursts alike at every distance; an effect's cloud anchor 1,100 studs
	// off; particle-far-box: 600-stud boxes reaching from 800 and 1,000 studs to 1,400 and 1,600 show
	// nothing, the one centred at 700 its share all along, so neither the nearest point nor each
	// particle's own distance). Legacy effects alike (legacy-far: Size 25 Fires 100 to 1,300 studs
	// off, Studio's light 0.98 / 0.82 / 0.59 / 0.22 of r-object's unthinned at 300 / 500 / 700 / 900 studs
	// and none from 1,100; legacy-far-fire: Size 8 ones dim more, by their size, from 200 studs, open)
	// Both thinnings pick particles by a fixed draw of their emission's (`thinned`), not by their place
	// among the living: as the oldest die each frame that place shifts, and picking by it swapped which
	// particles showed from frame to frame (a turning video's mist, vapor and far emitters flickering);
	// nor every 1 / share-th emitted, which swaps neighbours as the share moves with the camera
	let rate_share = super::distance_lod(camera.eye.distance(Vec3::from(emitter.cframe.translation))) * rate;
	// a legacy effect's system draws its particles back to front from the camera (a Roblox client's steady
	// Fire with ring-coded textures: each flame's rings show at its own height, as sorting gives; oldest
	// first, the newest flames' rings stack at the base and the light by height reads 0.75-1.56 of the
	// client's band by band, sorted 0.77-1.22); a ParticleEmitter's oldest first
	let mut sorted = Vec::new();
	let ordered: &[Particle] = if emitter.mount.is_some() && particles.len() > 1 {
		sorted.extend_from_slice(particles);
		sorted.sort_by(|a: &Particle, b: &Particle| (b.position - camera.eye).length_squared().total_cmp(&(a.position - camera.eye).length_squared()));
		&sorted
	} else {
		particles
	};
	for particle in ordered {
		let rate = if particle.rate { thinned(rate_share, draw(emitter, RATE_SEED, particle)) } else { 1.0 };
		let fade = huge_fade(particle.size) * rate * thinned(keep, draw(emitter, OVERDRAW_SEED, particle));
		if particle.size <= 0.0 || particle.opacity <= 0.0 || fade <= 0.0 {
			continue;
		}
		// ZOffset leaves the quad where it is (the same size and place on screen) and moves each corner's depth
		// along the camera's axis from z to z - ZOffset, the GPU clipping what that brings to the near plane or
		// past it (`vs_particle`; the corners are dropped below once all of them are behind the eye or past the
		// near plane), a negative one as a positive one (`fixtures/draw-order.luau` "zstrip" in a Roblox
		// client: 30-stud VelocityParallel strips from 3 to 33 studs out crossing a wall 14 out show up to 12.67,
		// 11.43 and 9.48 studs out at ZOffset -0.5, -1 and -2 and nothing at -3, where the corners' depths put
		// the cut at 12.57, 11.36, 9.43 and in front of the strip, and a move of the particle along its view ray
		// at 13.62, 13.26, 12.6 and 12.0; "zsq": squares facing the camera keep their size on screen and go
		// behind a wall 2 studs back from ZOffset -2.1; "znear": also where a corner behind the eye turns
		// depth - ZOffset negative, the client drawing a strip's near part over a wall at ZOffset -1 and -3 and
		// nothing at -6, as `vs_particle` does). A particle whose middle is behind the eye draws nothing.
		let center = particle.position;
		let size = particle.size;
		let depth = (center - camera.eye).dot(-camera_back);
		if depth <= 0.0 {
			continue;
		}
		let z_offset = emitter.z_offset;
		let velocity = particle.velocity.normalize_or_zero();
		// a velocity-oriented particle at rest has no orientation and draws nothing, nor one slower than
		// SLOWEST_ORIENTED
		if matches!(emitter.orientation, 2 | 3) && particle.velocity.length_squared() <= SLOWEST_ORIENTED * SLOWEST_ORIENTED {
			continue;
		}
		// the image's right (u) and up (-v) axes before the rotation
		let (right, up) = match emitter.orientation {
			// about the world's up axis only
			1 => {
				let right = Vec3::Y.cross(camera.eye - center).normalize_or(camera_right);
				(right, Vec3::Y)
			}
			// the image's u along the motion itself (particle-basic: parallel shows the arrow's right
			// edge pointing up the motion), its v across the motion and the camera's view axis: a flat quad
			// seen in perspective, edge-on where the motion and the view axis share a plane with the eye,
			// not turned to face the ray to the particle; moving along the view axis, it lies across the
			// camera's right (fixtures/particle-probes.luau "vp" in a 0.747 client on its exact frame
			// clock: 16 squares 2.7-8.0 studs off the screen's middle, leaving in the horizontal and the
			// vertical plane at 0-90 degrees from the view axis, at 1 and 1.5e-4 studs a second; their
			// areas 3 / 116 / 234 / 459 / 688 / 989 px where facing the ray drew 688 / 358 / 1034 / 569 /
			// 1218 / 1202, and within 1 % of the client's at every angle so)
			2 => {
				let up = velocity.cross(camera_back);
				(velocity, if up.length_squared() > 1e-8 { up.normalize() } else { camera_right })
			}
			// facing along the motion, up as near the world's up as it can be (particle-basic:
			// perpendicular, moving at the camera, shows the image mirrored). Moving straight up or down
			// (within VERTICAL), as if tilted towards its emitter's Z axis: up against that when emitted
			// upwards and along it when emitted downwards, by the face it leaves from whatever the sign of
			// its Speed (vfx-perpendicular-reversed: the thirteen frames at Speed -0.5, every image as its
			// face puts it; an effect's aura discs, Top at a negative Speed, keep -Z: the black hole's run at
			// 0.55 s 7.6 of 255 from Studio over the pixels taking the velocity's sign moved, 20.1 with it);
			// along the motion that axis gives way to -X for an emitter moving along its +Z, and one moving
			// along its look vector (-Z) draws nothing (vfx-perpendicular-frames:
			// arrows moving up and down off attachments in thirteen exact frames, every image turned as
			// this puts it, the two emitting Front missing; vfx-tilt: an effect's portal, on a part turned so
			// its Front is the world's up, 4.4e-8 off, draws nothing, 1e-6 off it does). Unturned that is
			// up along -Z either way (vfx-perpendicular-top: seen from above Studio's images point as when
			// tilted towards +Z going up and towards -Z going down), and the residue left along the motion
			// where its length rounds off 1 is taken out (an effect's Burn at 0.112 studs a second drew a
			// quad of no width; 5,984 of one game's emitters move straight up or down)
			3 => {
				let residue = Vec3::Y - velocity * velocity.y;
				let residue = residue - velocity * velocity.dot(residue);
				let up = if residue.length_squared() > VERTICAL * VERTICAL {
					residue.normalize()
				} else {
					// by the face it is emitted from, whichever way its Speed sends it
					let m = emitter.cframe.matrix3;
					let (x, z) = (Vec3::from(m.x_axis).normalize_or(Vec3::X), Vec3::from(m.z_axis).normalize_or(Vec3::Z));
					let emitted = (glam::Mat3::from(m) * NORMALS[emitter.emission_direction.min(5) as usize]).normalize_or(velocity);
					let across = |axis: Vec3| axis - velocity * velocity.dot(axis);
					let tilt = if across(z).length_squared() > 1e-6 {
						across(z)
					} else if emitted.dot(z) > 0.0 {
						across(-x)
					} else {
						continue;
					};
					(tilt * -emitted.y.signum()).normalize()
				};
				(velocity.cross(up), up)
			}
			_ => (camera_right, camera_up),
		};
		// Rotation turns the image counterclockwise on screen (particle-basic: arrow-rot45)
		let (sin, cos) = particle.rotation.to_radians().sin_cos();
		// the quad's axes before its turn: what its layers lie along
		let (upright_right, upright_up) = (right, up);
		// a legacy effect's spin turns the texture within the upright quad instead
		let (right, up) = if emitter.spin_texture { (right, up) } else { (right * cos + up * sin, up * cos - right * sin) };
		// the quad spans twice Size (particle-basic: square, Size 4 is 8 studs across), stretched by its Squash
		let stretch = squash_stretch(particle.squash);
		let (width, height) = (2.0 * size / stretch, 2.0 * size * stretch);
		let (half_right, half_up) = (right * (width * 0.5), up * (height * 0.5));
		let normal = (camera.eye - center).normalize_or(camera_back);
		let (frame, next, blend) = particle.frames;
		let (a, b) = (cell(frame, grid), cell(next, grid));
		let corner = |position: Vec3, u: f32, v: f32| ParticleVertex {
			position: position.into(),
			uv: {
				let (u, v) = if emitter.spin_texture { (0.5 + (u - 0.5) * cos - (v - 0.5) * sin, 0.5 + (u - 0.5) * sin + (v - 0.5) * cos) } else { (u, v) };
				[a[0] + (a[2] - a[0]) * u, a[1] + (a[3] - a[1]) * v, b[0] + (b[2] - b[0]) * u, b[1] + (b[3] - b[1]) * v]
			},
			color: [particle.color.x, particle.color.y, particle.color.z, particle.opacity * fade],
			// its Size before ZOffset's scaling (particle-soft zoffset-gap0.5 fades like gap0.5)
			normal: [normal.x, normal.y, normal.z, if matches!(emitter.orientation, 2 | 3) { FLAT_SOFT_DEPTH } else { particle.size * SOFT_DEPTH }],
			params: [params3[0], params3[1], params3[2], blend],
			extra: [emitter.cap, emitter.white_share, emitter.alpha_ramp.1, emitter.alpha_ramp.0],
			z_offset,
		};
		let corners = [center - half_right + half_up, center + half_right + half_up, center - half_right - half_up, center + half_right - half_up];
		if view.is_some_and(|view| off_view(view, &corners)) || behind(camera, z_offset, &corners) {
			continue;
		}
		let top_left = corner(corners[0], 0.0, 0.0);
		let top_right = corner(corners[1], 1.0, 0.0);
		let bottom_left = corner(corners[2], 0.0, 1.0);
		let bottom_right = corner(corners[3], 1.0, 1.0);
		out.extend_from_slice(&[top_left, bottom_left, bottom_right, top_left, bottom_right, top_right]);
		if let (Some((layers, loaded)), Some(spec)) = (layers.as_mut(), emitter.layers.as_deref()) {
			let pose = particle_layers(emitter, spec, particle, *loaded);
			let quad = quad_layers(&pose, &corners, center, (upright_right, upright_up), (width, height), [a[2] - a[0], a[3] - a[1]]);
			let corner = |index: usize, u: f32, v: f32| quad.vertex(corners[index], u, v);
			let (top_left, top_right, bottom_left, bottom_right) = (corner(0, 0.0, 0.0), corner(1, 1.0, 0.0), corner(2, 0.0, 1.0), corner(3, 1.0, 1.0));
			layers.extend_from_slice(&[top_left, bottom_left, bottom_right, top_left, bottom_right, top_right]);
		}
	}
}

/// How far a warp vector of length 1 moves where a particle reads its texture, in its quads (`particle-layers` warp, the
/// arrow as its own warp: 0.12 / 0.12 of its pixels within 8/255 of Studio 0.749's without the warp, 0.99 / 0.98 with
/// this reach; warp-flipbook, BaseWarpStrength 3 in a Grid2x2 frame: 0.01 / 0.12 → 0.97 / 1.00).
const WARP_REACH: f32 = 0.1;

/// A particle's layers over its quad, as its corners carry them to particle.wgsl `layered_texel`: where each corner
/// reads the detail and the warp, how a warp vector moves where the particle reads its frame (in the frame's 0..1) and
/// where the detail reads its texture, its AlphaErosion and which layers draw.
struct QuadLayers {
	center: Vec3,
	/// The quad's right and up before its turn, and its width and height.
	axes: (Vec3, Vec3),
	size: (f32, f32),
	/// Each layer's mapping of the unturned quad's middle-relative point ([`LayerPose::mapping`]).
	detail: (glam::Mat2, glam::Vec2),
	warp: (glam::Mat2, glam::Vec2),
	/// The flipbook frame's width and height in the sheet.
	cell: [f32; 2],
	/// The 2 x 2 matrices (by columns) from a warp vector to the move of the frame's read and of the detail's.
	warp_base: [f32; 4],
	warp_detail: [f32; 4],
	/// AlphaErosion, whether the detail draws, whether the warp does.
	layer: [f32; 4],
}

impl QuadLayers {
	/// A point of the quad on the unturned quad: 0..1 across its right, 0..1 down its up.
	fn upright(&self, position: Vec3) -> glam::Vec2 {
		let offset = position - self.center;
		glam::Vec2::new(offset.dot(self.axes.0) / self.size.0 + 0.5, 0.5 - offset.dot(self.axes.1) / self.size.1)
	}

	/// A corner's layer vertex: the corner at `position`, `u` and `v` in its frame.
	fn vertex(&self, position: Vec3, u: f32, v: f32) -> LayerVertex {
		let point = self.upright(position) - 0.5;
		let (detail, warp) = (self.detail.0 * point + self.detail.1, self.warp.0 * point + self.warp.1);
		LayerVertex { layer_uv: [detail.x, detail.y, warp.x, warp.y], local: [u, v, self.cell[0], self.cell[1]], warp_base: self.warp_base, warp_detail: self.warp_detail, layer: self.layer }
	}
}

/// A particle's [`QuadLayers`] for its quad: its corners (top left, top right, bottom left, bottom right), middle, axes
/// before its turn, width and height, and its flipbook frame's size in the sheet.
fn quad_layers(layers: &ParticleLayers, corners: &[Vec3; 4], center: Vec3, axes: (Vec3, Vec3), size: (f32, f32), cell: [f32; 2]) -> QuadLayers {
	let off = (glam::Mat2::ZERO, glam::Vec2::ZERO);
	let detail = layers.detail.map_or(off, |pose| pose.mapping());
	let warp = layers.warp.map_or(off, |pose| pose.mapping());
	let drawn = |layer: Option<LayerPose>| if layer.is_some() { 1.0 } else { 0.0 };
	let mut quad = QuadLayers { center, axes, size, detail, warp, cell, warp_base: [0.0; 4], warp_detail: [0.0; 4], layer: [layers.erosion.clamp(0.0, 1.0), drawn(layers.detail), drawn(layers.warp), 0.0] };
	if let Some(pose) = layers.warp {
		let moved = pose.turned() * WARP_REACH;
		// the frame's 0..1 as a function of the unturned quad's, from three corners: the particle's turn and its Squash
		let (origin, across, down) = (quad.upright(corners[0]), quad.upright(corners[1]), quad.upright(corners[2]));
		let to_frame = glam::Mat2::from_cols(across - origin, down - origin).inverse();
		let columns = |m: glam::Mat2| [m.x_axis.x, m.x_axis.y, m.y_axis.x, m.y_axis.y];
		quad.warp_base = columns(to_frame * moved * layers.base_warp);
		if layers.detail.is_some() {
			quad.warp_detail = columns(detail.0 * moved * layers.detail_warp);
		}
	}
	quad
}

/// Whether no pixel of a quad can show for its corners' depths (along `camera`'s axis): all of them at or
/// behind the eye, or all of them brought to it or past it by `z_offset` (`vs_particle` then clips the
/// whole quad). A quad some of whose corners reach in front draws the share the GPU's clipping leaves
/// (particle ZOffset in a Roblox client, `fixtures/draw-order.luau` "zcut", "zcut2").
fn behind(camera: &Camera, z_offset: f32, corners: &[Vec3; 4]) -> bool {
	let forward = -Vec3::from(camera.world.matrix3.z_axis);
	let depths = corners.map(|corner| (corner - camera.eye).dot(forward));
	depths.iter().all(|&depth| depth <= 0.0) || depths.iter().all(|&depth| depth - z_offset <= 0.0)
}

/// Whether a quad's corners all lie beyond one side of the view's clip volume (left, right, bottom or
/// top; in clip space, so corners behind the eye count too), by a margin far past the GPU's own
/// rounding of the same projection: its triangles then cover no pixel, and drawing it changes
/// nothing. SV's views drew all of its 4,800 particles each, 2.6 MB of vertices a view.
fn off_view(view: &Mat4, corners: &[Vec3; 4]) -> bool {
	let clips = corners.map(|corner| *view * corner.extend(1.0));
	let beyond = |side: &dyn Fn(glam::Vec4) -> f32| clips.iter().all(|clip| side(*clip) > 1e-4 * (clip.x.abs() + clip.y.abs() + clip.w.abs()) + 1e-6);
	beyond(&|clip| clip.x - clip.w) || beyond(&|clip| -clip.x - clip.w) || beyond(&|clip| clip.y - clip.w) || beyond(&|clip| -clip.y - clip.w)
}

#[cfg(test)]
mod tests {
	use super::*;

	/// A still white emitter on an attachment at the origin, emitting upwards.
	fn emitter() -> ParticleEmitter {
		ParticleEmitter {
			path: "Test.Emitter".into(),
			cframe: glam::Affine3A::IDENTITY,
			size: Vec3::ZERO,
			attachment: true,
			enabled: true,
			rate: 0.0,
			lifetime: (10.0, 10.0),
			speed: (0.0, 0.0),
			spread_angle: glam::Vec2::ZERO,
			acceleration: Vec3::ZERO,
			drag: 0.0,
			velocity_inheritance: 0.0,
			locked_to_part: false,
			emission_direction: 1,
			shape: 0,
			shape_in_out: 0,
			shape_style: 0,
			shape_partial: 1.0,
			rotation: (0.0, 0.0),
			rot_speed: (0.0, 0.0),
			size_keys: vec![(0.0, 1.0, 0.0), (1.0, 1.0, 0.0)],
			squash: vec![(0.0, 0.0, 0.0), (1.0, 0.0, 0.0)],
			transparency: vec![(0.0, 0.0, 0.0), (1.0, 0.0, 0.0)],
			color: vec![(0.0, Vec3::ONE)],
			light_emission: 0.0,
			light_influence: 0.0,
			brightness: 1.0,
			texture: None,
			orientation: 0,
			z_offset: 0.0,
			time_scale: 1.0,
			flipbook_layout: 0,
			flipbook_mode: 0,
			flipbook_framerate: (1.0, 1.0),
			flipbook_start_random: false,
			flipbook_blend_frames: true,
			flipbook_size: (1, 1),
			bursts: Vec::new(),
			referent: None,
			births: None,
			clocks: (0.0, 0.0),
			follow: None,
			seed: 7,
			emit_count: None,
			mount: None,
			cap: crate::scene::particles::EMISSION_CAP,
			linear: false,
			white_share: 0.0,
			size_seconds: None,
			alpha_ramp: (0.0, 0.0),
			spin_texture: false,
			first_pack: false,
			wind: Vec3::ZERO,
			layers: None,
		}
	}

	#[test]
	fn cylinders_and_discs_take_their_frame_and_shape_partial() {
		let part = |shape: u32, partial: f32, direction: u32| ParticleEmitter { attachment: false, shape, shape_partial: partial, emission_direction: direction, ..emitter() };
		let size = Vec3::splat(4.0);
		let mut rng = Rng::new(3, 1);
		// a cone (ShapePartial 0) emitting Right runs along the part's Z axis, its tip at +Z
		let cone = part(2, 0.0, 0);
		for _ in 0..200 {
			let (point, _) = spawn(&cone, size, &mut rng);
			let radius = glam::Vec2::new(point.x, point.y).length();
			assert!(radius <= (2.0 - point.z) * 0.5 + 1e-4, "{point}");
		}
		// a Disc at ShapePartial -0.5 emitting Top lies across Y, from the radius out to 1.5 times it
		let ring = part(3, -0.5, 1);
		for _ in 0..200 {
			let (point, direction) = spawn(&ring, size, &mut rng);
			let radius = glam::Vec2::new(point.x, point.z).length();
			assert!((2.0 - 1e-3..=3.0 + 1e-3).contains(&radius), "{point}");
			assert_eq!(direction, Vec3::Y);
		}
		// Studio's cone crowds its full end as u³: half of its particles within an eighth of its length
		let near = (0..2000).filter(|_| taper(0.0, false, rng.unit()).0 < 0.125).count();
		assert!((900..1100).contains(&near), "{near}");
		// near ShapePartial 1 the spread is all but even
		let (along, scale) = taper(0.999_9, false, 0.5);
		assert!((along - 0.5).abs() < 1e-3 && (scale - 1.0).abs() < 1e-3);
		// past 1 a client carries the Cylinder on past its wide end, the radius growing on: at 2, 39 % of
		// the particles up to 0.1 of the length out; below 0 past its full end: at -0.5, 57 % up to 0.12
		// (fixtures/particle-probes.luau "taper"), where an even spread over the volume kept them inside
		let draws: Vec<(f32, f32)> = (0..4000).map(|_| taper(2.0, false, rng.unit())).collect();
		let past = draws.iter().filter(|(along, _)| *along > 1.0).count();
		assert!((1470..1650).contains(&past), "{past}");
		assert!(draws.iter().all(|&(along, scale)| (0.0..=1.1).contains(&along) && (scale - (1.0 + along)).abs() < 1e-5));
		let draws: Vec<f32> = (0..4000).map(|_| taper(-0.5, false, rng.unit()).0).collect();
		let past = draws.iter().filter(|along| **along < 0.0).count();
		assert!((2180..2370).contains(&past), "{past}");
		assert!(draws.iter().all(|along| (-0.121..=1.0).contains(along)));
		// the surface style carries on less: at 3, 52 % up to 0.14 out
		let past = (0..4000).filter(|_| taper(3.0, true, rng.unit()).0 > 1.0).count();
		assert!((2000..2180).contains(&past), "{past}");
		// only such Cylinders start particles past their part (what a viewer's culling must allow): a 12 x 2 x
		// 2 one at ShapePartial 5 up to 1.18 lengths past its wide end, 9.7 studs from its axis there
		let size = Vec3::new(12.0, 2.0, 2.0);
		assert_eq!(part(2, 0.5, 1).spawn_spill(size), 0.0);
		assert_eq!(part(1, 5.0, 1).spawn_spill(size), 0.0);
		let spill = part(2, 5.0, 1).spawn_spill(size);
		assert!((spill - (20.21f32.hypot(9.736) - size.length() * 0.5)).abs() < 0.05, "{spill}");
		let reach = (0..2000).map(|_| spawn(&part(2, 5.0, 1), size, &mut rng).0.length()).fold(0.0, f32::max);
		assert!(reach <= size.length() * 0.5 + spill + 1e-3 && reach > size.length() * 0.5 + spill - 1.0, "{reach}");
		// across a flat part a Cylinder's particles leave along the stretched radius, mostly along its
		// wide side (a 2 x 1 x 8 part from Top: 92 % of them nearer Z than Y)
		let flat = part(2, 1.0, 1);
		let along_wide = (0..400)
			.filter(|_| {
				let (_, direction) = spawn(&flat, Vec3::new(2.0, 1.0, 8.0), &mut rng);
				direction.z.abs() > direction.y.abs()
			})
			.count();
		assert!(along_wide > 340, "{along_wide}");
	}

	#[test]
	fn spheres_spawn_on_the_clients_polygon_ball() {
		let ball = |style: u32, partial: f32, direction: u32| ParticleEmitter { attachment: false, shape: 1, shape_style: style, shape_partial: partial, emission_direction: direction, ..emitter() };
		let mut rng = Rng::new(5, 1);
		let rings: Vec<f32> = (0..=SPHERE_STEPS).map(|ring| (std::f32::consts::PI * ring as f32 / SPHERE_STEPS as f32).cos()).collect();
		// the Surface style: between 0.972 and 1 of the radius, half of it on the 15 rings about the
		// emission direction (Front: the part's -Z), leaving along the radius
		let (mut on_ring, mut nearest) = (0, 1.0f32);
		for _ in 0..4000 {
			let (point, direction) = spawn(&ball(1, 1.0, 5), Vec3::splat(2.0), &mut rng);
			assert!((0.9725..=1.0 + 1e-5).contains(&point.length()), "{point}");
			assert!((direction - point.normalize()).length() < 1e-5);
			on_ring += rings.iter().any(|&ring| (-point.z - ring).abs() < 1e-5) as u32;
			nearest = nearest.min(point.length());
		}
		assert!((1900..2250).contains(&on_ring), "{on_ring}");
		assert!(nearest < 0.98, "{nearest}");
		// the Volume style: 1 - (1 - u)³ of the way out, the client's quantiles 0.136 / 0.261 / 0.466 / 0.86 /
		// 0.988 of the radius at 0.05 / 0.1 / 0.2 / 0.5 / 0.9 (an even ball's 0.37 / 0.46 / 0.58 / 0.79 / 0.97)
		let mut radii: Vec<f32> = (0..8000).map(|_| spawn(&ball(0, 1.0, 1), Vec3::splat(2.0), &mut rng).0.length()).collect();
		radii.sort_by(f32::total_cmp);
		for (share, client) in [(0.05, 0.136), (0.1, 0.261), (0.2, 0.466), (0.5, 0.86), (0.9, 0.988)] {
			let r_object = radii[(share * radii.len() as f32) as usize];
			assert!((r_object - client).abs() < 0.03, "{share}: {r_object} against {client}");
		}
		// ShapePartial 0.5: the upper dome with its rings 6 degrees apart, none on its rim
		let half: Vec<Vec3> = (0..4000).map(|_| spawn(&ball(1, 0.5, 1), Vec3::splat(2.0), &mut rng).0).collect();
		assert!(half.iter().all(|point| point.y > 1e-4), "{:?}", half.iter().map(|point| point.y).fold(1.0, f32::min));
		let eighth = (48.0f32).to_radians().cos();
		let on_eighth = half.iter().filter(|point| (point.y - eighth).abs() < 1e-5).count();
		assert!((110..210).contains(&on_eighth), "{on_eighth}");
		// a flat part's ball is drawn by its faces' area there: a 40 x 20 x 10 part's crowds its broad
		// faces (the client: |z| over the radius 0.63 at the median, an even spread's 0.5)
		let size = Vec3::new(40.0, 20.0, 10.0);
		let mut across: Vec<f32> = (0..4000).map(|_| (spawn(&ball(1, 1.0, 1), size, &mut rng).0 / (size * 0.5)).normalize().z.abs()).collect();
		across.sort_by(f32::total_cmp);
		assert!((0.58..0.68).contains(&across[2000]), "{}", across[2000]);
	}

	#[test]
	fn steady_state_holds_rate_times_lifetime() {
		let emitter = ParticleEmitter { rate: 40.0, lifetime: (1.5, 1.5), ..emitter() };
		let count = simulate(&emitter).len();
		assert!((59..=61).contains(&count), "{count}");
		assert!(simulate(&ParticleEmitter { enabled: false, ..emitter }).is_empty());
	}

	#[test]
	fn opacity_keeps_whole_255ths() {
		// particle-faint-stack: opacities of 0.99, 1.01, 1.99 and 2.01 255ths draw as 0, 1, 1 and 2
		let opacity = |level: f32| {
			let emitter = ParticleEmitter { rate: 1.0, lifetime: (100.0, 100.0), transparency: vec![(0.0, 1.0 - level / 255.0, 0.0), (1.0, 1.0 - level / 255.0, 0.0)], ..emitter() };
			simulate(&emitter).first().map(|particle| particle.opacity * 255.0)
		};
		for (level, kept) in [(0.99f32, 0.0f32), (1.01, 1.0), (1.99, 1.0), (2.01, 2.0), (255.0, 255.0)] {
			let drawn = opacity(level).expect("a particle");
			assert!((drawn - kept).abs() < 1e-3, "{level} 255ths drew {drawn}");
		}
		// Transparency 0.5 and 0.8, exact in 255ths, keep themselves
		assert!((opacity(127.5).unwrap() - 127.0).abs() < 1e-3);
		assert!((opacity(51.0).unwrap() - 51.0).abs() < 1e-3);
		// a legacy effect's fitted opacities stay as they are
		let legacy = ParticleEmitter { mount: Some(rbx_dom_weak::types::Ref::none()), ..emitter() };
		assert!((whole_255ths(&legacy, 0.5 / 255.0) - 0.5 / 255.0).abs() < 1e-9);
	}

	#[test]
	fn drag_halves_the_speed_every_one_over_drag_seconds() {
		let (_, velocity) = motion(Vec3::ZERO, Vec3::new(8.0, 0.0, 0.0), Vec3::ZERO, 2.0, Vec3::ZERO, 0.5, true);
		assert!((velocity.x - 4.0).abs() < 1e-4, "{velocity}");
		// with acceleration the velocity tends to Acceleration / (Drag · ln 2)
		let (_, velocity) = motion(Vec3::ZERO, Vec3::ZERO, Vec3::new(0.0, -1.0, 0.0), 1.0, Vec3::ZERO, 100.0, true);
		assert!((velocity.y + 1.0 / std::f32::consts::LN_2).abs() < 1e-3, "{velocity}");
		// the distance as Studio's frames add it up: 24 steps of a sixtieth of a second at Drag 20
		let (position, _) = motion(Vec3::ZERO, Vec3::new(20.0, 0.0, 0.0), Vec3::ZERO, 20.0, Vec3::ZERO, 0.4, true);
		let step = (-20.0 * std::f32::consts::LN_2 / 60.0).exp();
		let frames: f32 = (0..24).map(|frame| 20.0 / 60.0 * step.powi(frame)).sum();
		assert!((position.x - frames).abs() < 1e-3, "{position} against {frames}");
	}

	/// Particles cap their light once exposed, as surfaces do, and land in steps of the exposed light:
	/// particle-bright's faint red squares (Transparency 0.9, Brightness 1 / 4 / 15 / 25, over a black
	/// wall in the dark) and particle-quantize's 50 stacked gray ones of opacity 1.01 / 255 (Color 0.36),
	/// each experiment as captured, against a Roblox client's levels at -2, 0 and +2 EV (0.747;
	/// notes/render.md "Particles")
	#[test]
	fn particles_cap_and_step_their_light_once_exposed() {
		use crate::scene::build::{ModelBuilder, PartSpec};
		use glam::Affine3A;
		use rbx_dom_weak::InstanceBuilder;
		use rbx_dom_weak::types::{Color3, ColorSequence, ColorSequenceKeypoint, ContentId, NumberRange, NumberSequence, NumberSequenceKeypoint};
		let state = std::env::temp_dir().join(format!("r-object-particle-exposure-test-{}", std::process::id()));
		std::fs::create_dir_all(&state).unwrap();
		let white = state.join("white.png");
		crate::output::write_png(&white, 8, 8, &[255u8; 4].repeat(64), false).unwrap();
		let white = format!("file:///{}", white.display().to_string().replace('\\', "/"));
		let gpu = crate::render::test_gpu();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(&state) });
		let renderer = super::super::Renderer::new(gpu, assets).expect("a renderer");
		let constant = |value: f32| NumberSequence { keypoints: vec![NumberSequenceKeypoint::new(0.0, value, 0.0), NumberSequenceKeypoint::new(1.0, value, 0.0)] };
		// (wall, eye, field of view, ambient, then per emitter where, Size, colour, opacity, Brightness, count;
		// and the client's levels per EV)
		type Emitter = (Vec3, f32, [f32; 3], f32, f32, u32);
		type Case<'a> = (f32, Vec3, f32, f32, &'a [Emitter], [(f32, &'a [f32]); 3]);
		let red = [1.0, 0.0, 0.0];
		let bright: [Emitter; 4] = [(Vec3::new(6.0, 2.5, 0.0), 1.0, red, 0.1, 1.0, 1), (Vec3::new(2.0, 2.5, 0.0), 1.0, red, 0.1, 4.0, 1), (Vec3::new(-2.0, 2.5, 0.0), 1.0, red, 0.1, 15.0, 1), (Vec3::new(-6.0, 2.5, 0.0), 1.0, red, 0.1, 25.0, 1)];
		let quantize: [Emitter; 1] = [(Vec3::new(2.5, 1.0, 0.0), 1.2, [0.36; 3], 1.01 / 255.0, 1.0, 50)];
		let cases: [Case; 2] = [
			(10.0, Vec3::new(0.0, 0.0, -45.0), 30.0, 0.0, &bright, [(-2.0, &[3.0, 10.0, 31.0, 32.3]), (0.0, &[11.6, 35.5, 35.5, 35.5]), (2.0, &[42.0, 42.0, 42.0, 42.0])]),
			(6.0, Vec3::new(0.0, -4.0, -75.0), 25.0, 0.5, &quantize, [(-2.0, &[0.0]), (0.0, &[12.0]), (2.0, &[17.6])]),
		];
		for (wall, eye, fov, ambient, emitters, client) in cases {
			let mut model = ModelBuilder::new("Exposure");
			model.part(&PartSpec { name: "Wall".into(), cframe: Affine3A::from_translation(Vec3::new(0.0, 0.0, wall)), size: Vec3::new(200.0, 100.0, 1.0), color: [0, 0, 0], cast_shadow: false, ..Default::default() });
			for &(at, size, color, opacity, brightness, _) in emitters {
				let holder = model.part(&PartSpec { name: "Holder".into(), cframe: Affine3A::from_translation(at), size: Vec3::splat(0.2), transparency: 1.0, cast_shadow: false, ..Default::default() });
				let color = Color3::new(color[0], color[1], color[2]);
				model.child(
					holder,
					InstanceBuilder::new("ParticleEmitter")
						.with_property("Texture", ContentId::from(white.clone()))
						.with_property("Color", ColorSequence { keypoints: vec![ColorSequenceKeypoint::new(0.0, color), ColorSequenceKeypoint::new(1.0, color)] })
						.with_property("Size", constant(size))
						.with_property("Transparency", constant(1.0 - opacity))
						.with_property("Lifetime", NumberRange::new(10.0, 10.0))
						.with_property("Speed", NumberRange::new(0.0, 0.0))
						.with_property("Rate", 0.0f32)
						.with_property("LightEmission", 1.0f32)
						.with_property("Brightness", brightness),
				);
			}
			let mut scene = crate::scene::extract::extract(&model.into_document());
			for (emitter, &(.., count)) in scene.particles.iter_mut().zip(emitters) {
				emitter.bursts = vec![(0.0, count)];
			}
			let spec = super::super::CameraSpec::LookAt { eye: eye.into(), target: (eye + Vec3::Z * -eye.z).into(), fov };
			let (width, height) = (548u32, 372u32);
			let project = spec.place(None, width, height).view_projection(width as f32 / height as f32);
			for (exposure, levels) in client {
				scene.environment = crate::scene::Environment { brightness: 0.0, ambient: Vec3::splat(ambient), outdoor_ambient: Vec3::ZERO, environment_diffuse_scale: 0.0, environment_specular_scale: 0.0, global_shadows: false, exposure_compensation: exposure, ..Default::default() };
				let view = super::super::ViewRequest { width, height, camera: spec.clone(), background: super::super::Background::Sky, ..Default::default() };
				let (images, _) = renderer.render(&scene, &[view]).unwrap();
				for (&(at, ..), &level) in emitters.iter().zip(levels) {
					let clip = project * at.extend(1.0);
					let (x, y) = (((clip.x / clip.w * 0.5 + 0.5) * width as f32) as usize, ((0.5 - clip.y / clip.w * 0.5) * height as f32) as usize);
					let mut sum = 0.0;
					for dy in 0..5 {
						for dx in 0..5 {
							let index = ((y + dy - 2) * width as usize + x + dx - 2) * 4;
							sum += images[0].rgba[index..index + 3].iter().map(|&channel| channel as f32).fold(0.0, f32::max);
						}
					}
					let read = sum / 25.0;
					assert!((read - level).abs() <= 1.5, "EV {exposure}, the emitter at {at}: {read} where the client shows {level}");
				}
			}
		}
		let _ = std::fs::remove_dir_all(&state);
	}

	/// The scene target stops what blends at its cap each time (particle.wgsl `fs_target_cap`; a Roblox
	/// client, 0.748, quality 21): 4 and 16 additive white squares at Brightness 4 under a black one of
	/// Transparency 0.2 read 97 of 255, the black square over the cap (r-object's float target drew 254), and a
	/// lone white square at Brightness 1 under a black one of 0.5, below the cap, 132 as before.
	#[test]
	fn what_blends_stops_at_the_target_cap() {
		use crate::scene::build::{ModelBuilder, PartSpec};
		use rbx_dom_weak::InstanceBuilder;
		use rbx_dom_weak::types::{Color3, ColorSequence, ColorSequenceKeypoint, ContentId, NumberRange, NumberSequence, NumberSequenceKeypoint};
		let state = std::env::temp_dir().join(format!("r-object-particle-cap-test-{}", std::process::id()));
		std::fs::create_dir_all(&state).unwrap();
		let white = state.join("white.png");
		crate::output::write_png(&white, 8, 8, &[255u8; 4].repeat(64), false).unwrap();
		let white = format!("file:///{}", white.display().to_string().replace('\\', "/"));
		let gpu = crate::render::test_gpu();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(&state) });
		let renderer = super::super::Renderer::new(gpu, assets).expect("a renderer");
		let constant = |value: f32| NumberSequence { keypoints: vec![NumberSequenceKeypoint::new(0.0, value, 0.0), NumberSequenceKeypoint::new(1.0, value, 0.0)] };
		// (where, squares under, their Brightness, the black square's opacity, the client's level)
		let cases = [(Vec3::new(-3.5, 0.0, 0.0), 4u32, 4.0f32, 0.8f32, 97.0f32), (Vec3::new(0.0, 0.0, 0.0), 16, 4.0, 0.8, 97.0), (Vec3::new(3.5, 0.0, 0.0), 1, 1.0, 0.5, 132.0)];
		let mut model = ModelBuilder::new("TargetCap");
		model.part(&PartSpec { name: "Wall".into(), cframe: glam::Affine3A::from_translation(Vec3::new(0.0, 0.0, 10.0)), size: Vec3::new(200.0, 100.0, 1.0), color: [0, 0, 0], cast_shadow: false, ..Default::default() });
		let emitter = |color: Color3, size: f32, opacity: f32, light_emission: f32, brightness: f32, z_offset: f32| {
			InstanceBuilder::new("ParticleEmitter")
				.with_property("Texture", ContentId::from(white.clone()))
				.with_property("Color", ColorSequence { keypoints: vec![ColorSequenceKeypoint::new(0.0, color), ColorSequenceKeypoint::new(1.0, color)] })
				.with_property("Size", constant(size))
				.with_property("Transparency", constant(1.0 - opacity))
				.with_property("Lifetime", NumberRange::new(10.0, 10.0))
				.with_property("Speed", NumberRange::new(0.0, 0.0))
				.with_property("Rate", 0.0f32)
				.with_property("LightEmission", light_emission)
				.with_property("ZOffset", z_offset)
				.with_property("Brightness", brightness)
		};
		for &(at, _, brightness, opacity, _) in &cases {
			let holder = model.part(&PartSpec { name: "Holder".into(), cframe: glam::Affine3A::from_translation(at), size: Vec3::splat(0.05), transparency: 1.0, cast_shadow: false, ..Default::default() });
			model.child(holder, emitter(Color3::new(1.0, 1.0, 1.0), 2.0, 1.0, 1.0, brightness, 0.0));
			model.child(holder, emitter(Color3::new(0.0, 0.0, 0.0), 1.2, opacity, 0.0, 1.0, 1.0));
		}
		let mut scene = crate::scene::extract::extract(&model.into_document());
		for (index, emitter) in scene.particles.iter_mut().enumerate() {
			emitter.bursts = vec![(0.0, if index % 2 == 0 { cases[index / 2].1 } else { 1 })];
		}
		scene.environment = crate::scene::Environment { brightness: 0.0, ambient: Vec3::ZERO, outdoor_ambient: Vec3::ZERO, environment_diffuse_scale: 0.0, environment_specular_scale: 0.0, global_shadows: false, ..Default::default() };
		let spec = super::super::CameraSpec::LookAt { eye: [0.0, 0.0, -15.0], target: [0.0, 0.0, 0.0], fov: 30.0 };
		let (width, height) = (640u32, 360u32);
		let project = spec.place(None, width, height).view_projection(width as f32 / height as f32);
		let view = super::super::ViewRequest { width, height, camera: spec, background: super::super::Background::Sky, bloom: false, ..Default::default() };
		let (images, _) = renderer.render(&scene, &[view]).unwrap();
		for (at, count, _, opacity, level) in cases {
			let clip = project * at.extend(1.0);
			let (x, y) = (((clip.x / clip.w * 0.5 + 0.5) * width as f32) as usize, ((0.5 - clip.y / clip.w * 0.5) * height as f32) as usize);
			let index = (y * width as usize + x) * 4;
			let read = images[0].rgba[index] as f32;
			assert!((read - level).abs() <= 2.0, "{count} squares under a black one of opacity {opacity}: {read} where the client shows {level}");
		}
		let _ = std::fs::remove_dir_all(&state);
	}

	/// Beams that add light stop at the scene target's cap as particles do (a Roblox client, 0.748, quality
	/// 21): 4 and 16 solid white beams of LightEmission 1 stacked under a black square of Transparency 0.5
	/// read 224 of 255, as a lone one does (r-object drew 255 where no cap came before the square), and a lone
	/// beam at Brightness 1 under one of 0.5, below the cap, 132.
	#[test]
	fn beams_that_add_light_stop_at_the_target_cap() {
		use crate::scene::build::{ModelBuilder, PartSpec};
		use rbx_dom_weak::InstanceBuilder;
		use rbx_dom_weak::types::{Color3, ColorSequence, ColorSequenceKeypoint, ContentId, NumberRange, NumberSequence, NumberSequenceKeypoint, Variant};
		let state = std::env::temp_dir().join(format!("r-object-beam-cap-test-{}", std::process::id()));
		std::fs::create_dir_all(&state).unwrap();
		let white = state.join("white.png");
		crate::output::write_png(&white, 8, 8, &[255u8; 4].repeat(64), false).unwrap();
		let white = format!("file:///{}", white.display().to_string().replace('\\', "/"));
		let gpu = crate::render::test_gpu();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(&state) });
		let renderer = super::super::Renderer::new(gpu, assets).expect("a renderer");
		let constant = |value: f32| NumberSequence { keypoints: vec![NumberSequenceKeypoint::new(0.0, value, 0.0), NumberSequenceKeypoint::new(1.0, value, 0.0)] };
		let white_color = ColorSequence { keypoints: vec![ColorSequenceKeypoint::new(0.0, Color3::new(1.0, 1.0, 1.0)), ColorSequenceKeypoint::new(1.0, Color3::new(1.0, 1.0, 1.0))] };
		let black = ColorSequence { keypoints: vec![ColorSequenceKeypoint::new(0.0, Color3::new(0.0, 0.0, 0.0)), ColorSequenceKeypoint::new(1.0, Color3::new(0.0, 0.0, 0.0))] };
		// (where, beams stacked, the client's level)
		let cases = [(Vec3::new(-4.0, 0.0, 0.0), 4usize, 224.0f32), (Vec3::new(0.0, 0.0, 0.0), 16, 224.0), (Vec3::new(4.0, 0.0, 0.0), 1, 132.0)];
		let mut model = ModelBuilder::new("BeamCap");
		model.part(&PartSpec { name: "Wall".into(), cframe: glam::Affine3A::from_translation(Vec3::new(0.0, 0.0, 10.0)), size: Vec3::new(200.0, 100.0, 1.0), color: [0, 0, 0], cast_shadow: false, ..Default::default() });
		for &(at, beams, _) in &cases {
			let holder = model.part(&PartSpec { name: "Holder".into(), cframe: glam::Affine3A::from_translation(at), size: Vec3::splat(0.2), transparency: 1.0, cast_shadow: false, ..Default::default() });
			let end = |y: f32| InstanceBuilder::new("Attachment").with_property("CFrame", crate::scene::build::cframe(glam::Affine3A::from_translation(Vec3::new(0.0, y, 0.0))));
			let (a0, a1) = (model.child(holder, end(1.0)), model.child(holder, end(-1.0)));
			for _ in 0..beams {
				model.child(
					holder,
					InstanceBuilder::new("Beam")
						.with_property("Attachment0", Variant::Ref(a0))
						.with_property("Attachment1", Variant::Ref(a1))
						.with_property("Color", white_color.clone())
						.with_property("Transparency", constant(0.0))
						.with_property("Width0", 2.0f32)
						.with_property("Width1", 2.0f32)
						.with_property("FaceCamera", true)
						.with_property("LightEmission", 1.0f32)
						.with_property("LightInfluence", 0.0f32),
				);
			}
			model.child(
				holder,
				InstanceBuilder::new("ParticleEmitter")
					.with_property("Texture", ContentId::from(white.clone()))
					.with_property("Color", black.clone())
					.with_property("Size", constant(1.2))
					.with_property("Transparency", constant(0.5))
					.with_property("Lifetime", NumberRange::new(10.0, 10.0))
					.with_property("Speed", NumberRange::new(0.0, 0.0))
					.with_property("Rate", 0.0f32)
					.with_property("LightEmission", 0.0f32)
					.with_property("ZOffset", 1.0f32),
			);
		}
		let mut scene = crate::scene::extract::extract(&model.into_document());
		for emitter in scene.particles.iter_mut() {
			emitter.bursts = vec![(0.0, 1)];
		}
		scene.environment = crate::scene::Environment { brightness: 0.0, ambient: Vec3::ZERO, outdoor_ambient: Vec3::ZERO, environment_diffuse_scale: 0.0, environment_specular_scale: 0.0, global_shadows: false, ..Default::default() };
		let spec = super::super::CameraSpec::LookAt { eye: [0.0, 0.0, -15.0], target: [0.0, 0.0, 0.0], fov: 30.0 };
		let (width, height) = (640u32, 360u32);
		let project = spec.place(None, width, height).view_projection(width as f32 / height as f32);
		let view = super::super::ViewRequest { width, height, camera: spec, background: super::super::Background::Sky, bloom: false, ..Default::default() };
		let (images, _) = renderer.render(&scene, &[view]).unwrap();
		for (at, beams, level) in cases {
			let clip = project * at.extend(1.0);
			let (x, y) = (((clip.x / clip.w * 0.5 + 0.5) * width as f32) as usize, ((0.5 - clip.y / clip.w * 0.5) * height as f32) as usize);
			let read = images[0].rgba[(y * width as usize + x) * 4] as f32;
			assert!((read - level).abs() <= 2.0, "{beams} beams under a black square of Transparency 0.5: {read} where the client shows {level}");
		}
		let _ = std::fs::remove_dir_all(&state);
	}

	#[test]
	fn lit_particles_take_the_stronger_ambient_per_channel() {
		use crate::scene::build::{ModelBuilder, PartSpec};
		use rbx_dom_weak::InstanceBuilder;
		use rbx_dom_weak::types::{ContentId, NumberRange, NumberSequence, NumberSequenceKeypoint};

		let state = std::env::temp_dir().join(format!("r-object-particle-ambient-test-{}", std::process::id()));
		std::fs::create_dir_all(&state).unwrap();
		let white = state.join("white.png");
		crate::output::write_png(&white, 8, 8, &[255u8; 4].repeat(64), false).unwrap();
		let texture = format!("file:///{}", white.display().to_string().replace('\\', "/"));
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(&state) });
		let renderer = super::super::Renderer::new(crate::render::test_gpu(), assets).expect("a renderer");
		let mut model = ModelBuilder::new("Ambient");
		let anchor = model.part(&PartSpec { name: "Anchor".into(), transparency: 1.0, cast_shadow: false, ..Default::default() });
		model.child(
			anchor,
			InstanceBuilder::new("ParticleEmitter")
				.with_property("Texture", ContentId::from(texture))
				.with_property("Size", NumberSequence { keypoints: vec![NumberSequenceKeypoint::new(0.0, 8.0, 0.0), NumberSequenceKeypoint::new(1.0, 8.0, 0.0)] })
				.with_property("Speed", NumberRange::new(0.0, 0.0))
				.with_property("Rate", 0.0f32)
				.with_property("LightInfluence", 1.0f32),
		);
		let mut scene = crate::scene::extract::extract(&model.into_document());
		scene.particles[0].bursts = vec![(0.0, 1)];
		scene.environment = crate::scene::Environment {
			brightness: 0.0,
			ambient: Vec3::new(0.6, 0.0, 0.8),
			outdoor_ambient: Vec3::new(0.0, 0.8, 0.6),
			environment_diffuse_scale: 0.0,
			environment_specular_scale: 0.0,
			..Default::default()
		};
		let view = super::super::ViewRequest {
			width: 64,
			height: 64,
			camera: super::super::CameraSpec::LookAt { eye: [0.0, 0.0, 45.0], target: [0.0; 3], fov: 45.0 },
			background: super::super::Background::Color([0.0; 3]),
			bloom: false,
			..Default::default()
		};
		let (images, _) = renderer.render(&scene, &[view]).unwrap();
		let center = (32 * 64 + 32) * 4;
		for (&actual, expected) in images[0].rgba[center..center + 3].iter().zip([158, 199, 199]) {
			assert!(actual.abs_diff(expected) <= 1, "particle level {actual}, Roblox {expected}");
		}
		drop(renderer);
		let _ = std::fs::remove_dir_all(&state);
	}

	/// An image file's coarser levels keep what a Roblox client's keep: its texels averaged on the stored
	/// values, the colour under transparent ones as it is. 256-texel images of alternate columns at 4
	/// texels a pixel, white beside black under alpha 0 and white beside opaque black, read 51 and 130 in a
	/// client (0.747, fixtures/texture-mips.luau "chain", two sessions; r-object's levels in linear light by a
	/// tent read 91 and 188)
	#[test]
	fn minified_image_files_keep_the_clients_levels() {
		use crate::scene::build::{ModelBuilder, PartSpec};
		use glam::Affine3A;
		use rbx_dom_weak::InstanceBuilder;
		use rbx_dom_weak::types::{ContentId, NumberRange, NumberSequence, NumberSequenceKeypoint};
		let state = std::env::temp_dir().join(format!("r-object-particle-mips-test-{}", std::process::id()));
		std::fs::create_dir_all(&state).unwrap();
		let gpu = crate::render::test_gpu();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(&state) });
		let renderer = super::super::Renderer::new(gpu, assets).expect("a renderer");
		let constant = |value: f32| NumberSequence { keypoints: vec![NumberSequenceKeypoint::new(0.0, value, 0.0), NumberSequenceKeypoint::new(1.0, value, 0.0)] };
		// 256-texel images whose even columns are opaque white and odd ones `odd`; where each is drawn, and
		// the client's level there
		let cases: [([u8; 4], Vec3, f32); 2] = [([0, 0, 0, 0], Vec3::new(15.0, 0.0, 0.0), 51.0), ([0, 0, 0, 255], Vec3::new(-15.0, 0.0, 0.0), 130.0)];
		let (width, height, fov, distance) = (240u32, 120u32, 40.0f32, 60.0f32);
		// 64 px across at 4 texels a pixel: the quad spans twice Size
		let size = 64.0 * (fov.to_radians() * 0.5).tan() * distance / (height as f32 * 0.5) / 2.0;
		let mut model = ModelBuilder::new("Mips");
		model.part(&PartSpec { name: "Wall".into(), cframe: Affine3A::from_translation(Vec3::new(0.0, 0.0, 30.0)), size: Vec3::new(200.0, 100.0, 1.0), color: [0, 0, 0], cast_shadow: false, ..Default::default() });
		for (index, &(odd, at, _)) in cases.iter().enumerate() {
			let rgba: Vec<u8> = (0..256 * 256).flat_map(|texel| if texel % 2 == 0 { [255; 4] } else { odd }).collect();
			let path = state.join(format!("columns-{index}.png"));
			crate::output::write_png(&path, 256, 256, &rgba, false).unwrap();
			let uri = format!("file:///{}", path.display().to_string().replace('\\', "/"));
			let holder = model.part(&PartSpec { name: "Holder".into(), cframe: Affine3A::from_translation(at), size: Vec3::splat(0.2), transparency: 1.0, cast_shadow: false, ..Default::default() });
			model.child(
				holder,
				InstanceBuilder::new("ParticleEmitter")
					.with_property("Texture", ContentId::from(uri))
					.with_property("Size", constant(size))
					.with_property("Lifetime", NumberRange::new(10.0, 10.0))
					.with_property("Speed", NumberRange::new(0.0, 0.0))
					.with_property("Rate", 0.0f32)
					.with_property("LightEmission", 0.0f32)
					.with_property("LightInfluence", 0.0f32)
					.with_property("Brightness", 1.0f32),
			);
		}
		let mut scene = crate::scene::extract::extract(&model.into_document());
		for emitter in scene.particles.iter_mut() {
			emitter.bursts = vec![(0.0, 1)];
		}
		scene.environment = crate::scene::Environment { brightness: 0.0, ambient: Vec3::ZERO, outdoor_ambient: Vec3::ZERO, environment_diffuse_scale: 0.0, environment_specular_scale: 0.0, global_shadows: false, ..Default::default() };
		let spec = super::super::CameraSpec::LookAt { eye: [0.0, 0.0, -distance], target: [0.0; 3], fov };
		let project = spec.place(None, width, height).view_projection(width as f32 / height as f32);
		let view = super::super::ViewRequest { width, height, camera: spec, background: super::super::Background::Sky, ..Default::default() };
		let (images, _) = renderer.render(&scene, &[view]).unwrap();
		for &(odd, at, level) in &cases {
			let clip = project * at.extend(1.0);
			let (x, y) = (((clip.x / clip.w * 0.5 + 0.5) * width as f32) as usize, ((0.5 - clip.y / clip.w * 0.5) * height as f32) as usize);
			let mut sum = 0.0;
			for dy in 0..9 {
				for dx in 0..9 {
					sum += images[0].rgba[((y + dy - 4) * width as usize + x + dx - 4) * 4] as f32;
				}
			}
			let read = sum / 81.0;
			assert!((read - level).abs() <= 2.0, "white beside {odd:?}: {read} where the client shows {level}");
		}
		let _ = std::fs::remove_dir_all(&state);
	}

	/// A cross-fade weighs each frame's colour by its alpha: a white frame half faded into a transparent one
	/// reads the same whether black or white lies under the transparent texels (a Roblox client's 2 x 2 sheets,
	/// fixtures/playback-timing.luau "crossfade": 130 of 255 at blend 1/2 both; mixed straight, r-object drew the
	/// black one 46)
	#[test]
	fn cross_fades_weigh_each_frame_by_its_alpha() {
		use crate::scene::build::{ModelBuilder, PartSpec};
		use glam::Affine3A;
		use rbx_dom_weak::InstanceBuilder;
		use rbx_dom_weak::types::{ContentId, Enum, NumberRange, NumberSequence, NumberSequenceKeypoint};
		let state = std::env::temp_dir().join(format!("r-object-particle-crossfade-test-{}", std::process::id()));
		std::fs::create_dir_all(&state).unwrap();
		let gpu = crate::render::test_gpu();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(&state) });
		let renderer = super::super::Renderer::new(gpu, assets).expect("a renderer");
		let constant = |value: f32| NumberSequence { keypoints: vec![NumberSequenceKeypoint::new(0.0, value, 0.0), NumberSequenceKeypoint::new(1.0, value, 0.0)] };
		let (width, height, fov, distance) = (240u32, 120u32, 40.0f32, 30.0f32);
		let cases: [(u8, Vec3); 2] = [(0, Vec3::new(5.0, 0.0, 0.0)), (255, Vec3::new(-5.0, 0.0, 0.0))];
		let mut model = ModelBuilder::new("Fade");
		model.part(&PartSpec { name: "Wall".into(), cframe: Affine3A::from_translation(Vec3::new(0.0, 0.0, 30.0)), size: Vec3::new(200.0, 100.0, 1.0), color: [0, 0, 0], cast_shadow: false, ..Default::default() });
		for (index, &(under, at)) in cases.iter().enumerate() {
			// a 2 x 2 sheet: the left frames opaque white, the right ones transparent with `under` beneath
			let rgba: Vec<u8> = (0..64 * 64).flat_map(|texel| if texel % 64 < 32 { [255; 4] } else { [under, under, under, 0] }).collect();
			let path = state.join(format!("sheet-{index}.png"));
			crate::output::write_png(&path, 64, 64, &rgba, false).unwrap();
			let uri = format!("file:///{}", path.display().to_string().replace('\\', "/"));
			let holder = model.part(&PartSpec { name: "Holder".into(), cframe: Affine3A::from_translation(at), size: Vec3::splat(0.2), transparency: 1.0, cast_shadow: false, ..Default::default() });
			model.child(
				holder,
				InstanceBuilder::new("ParticleEmitter")
					.with_property("Texture", ContentId::from(uri))
					.with_property("Size", constant(1.5))
					.with_property("Lifetime", NumberRange::new(0.3, 0.3))
					.with_property("Speed", NumberRange::new(0.0, 0.0))
					.with_property("Rate", 0.0f32)
					.with_property("LightEmission", 0.0f32)
					.with_property("LightInfluence", 0.0f32)
					.with_property("Brightness", 1.0f32)
					// Grid2x2, OneShot, cross-faded
					.with_property("FlipbookLayout", Enum::from_u32(1))
					.with_property("FlipbookMode", Enum::from_u32(1))
					.with_property("FlipbookBlendFrames", true),
			);
		}
		let mut scene = crate::scene::extract::extract(&model.into_document());
		// 0.05 s old: 3 · 0.05 / 0.3, half way from the first frame to the transparent second
		for emitter in scene.particles.iter_mut() {
			emitter.bursts = vec![(0.05, 1)];
		}
		scene.environment = crate::scene::Environment { brightness: 0.0, ambient: Vec3::ZERO, outdoor_ambient: Vec3::ZERO, environment_diffuse_scale: 0.0, environment_specular_scale: 0.0, global_shadows: false, ..Default::default() };
		let spec = super::super::CameraSpec::LookAt { eye: [0.0, 0.0, -distance], target: [0.0; 3], fov };
		let project = spec.place(None, width, height).view_projection(width as f32 / height as f32);
		let view = super::super::ViewRequest { width, height, camera: spec, background: super::super::Background::Sky, ..Default::default() };
		let (images, _) = renderer.render(&scene, &[view]).unwrap();
		let mut reads = Vec::new();
		for &(_, at) in &cases {
			let clip = project * at.extend(1.0);
			let (x, y) = (((clip.x / clip.w * 0.5 + 0.5) * width as f32) as usize, ((0.5 - clip.y / clip.w * 0.5) * height as f32) as usize);
			let mut sum = 0.0;
			for dy in 0..5 {
				for dx in 0..5 {
					sum += images[0].rgba[((y + dy - 2) * width as usize + x + dx - 2) * 4] as f32;
				}
			}
			reads.push(sum / 25.0);
		}
		assert!(reads.iter().all(|read| (read - 130.0).abs() <= 3.0) && (reads[0] - reads[1]).abs() <= 1.0, "black beneath {}, white beneath {}: the client shows 130 for both", reads[0], reads[1]);
		let _ = std::fs::remove_dir_all(&state);
	}

	/// Two partly transparent frames of different colours cross-fade weighed by their alphas, as a white
	/// frame and a transparent one do (a Roblox client half way between them over black, 0.747,
	/// `fixtures/playback-timing.luau` "crossfade2", two sessions alike: red into blue at alphas 255 / 255,
	/// 128 / 128, 255 / 64 and 64 / 255 read (130, 0, 130), (49, 0, 49), (132, 0, 14) and (14, 0, 132))
	#[test]
	fn cross_fades_of_two_colours_weigh_each_frame_by_its_alpha() {
		use crate::scene::build::{ModelBuilder, PartSpec};
		use glam::Affine3A;
		use rbx_dom_weak::InstanceBuilder;
		use rbx_dom_weak::types::{ContentId, Enum, NumberRange, NumberSequence, NumberSequenceKeypoint};
		let state = std::env::temp_dir().join(format!("r-object-particle-crossfade2-test-{}", std::process::id()));
		std::fs::create_dir_all(&state).unwrap();
		let gpu = crate::render::test_gpu();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(&state) });
		let renderer = super::super::Renderer::new(gpu, assets).expect("a renderer");
		let constant = |value: f32| NumberSequence { keypoints: vec![NumberSequenceKeypoint::new(0.0, value, 0.0), NumberSequenceKeypoint::new(1.0, value, 0.0)] };
		let (width, height, fov, distance) = (320u32, 120u32, 40.0f32, 30.0f32);
		// (red's alpha, blue's alpha, where, the client's red and blue)
		let cases: [(u8, u8, Vec3, [f32; 2]); 4] = [(255, 255, Vec3::new(7.5, 0.0, 0.0), [130.0, 130.0]), (128, 128, Vec3::new(2.5, 0.0, 0.0), [49.0, 49.0]), (255, 64, Vec3::new(-2.5, 0.0, 0.0), [132.0, 14.0]), (64, 255, Vec3::new(-7.5, 0.0, 0.0), [14.0, 132.0])];
		let mut model = ModelBuilder::new("Fade");
		model.part(&PartSpec { name: "Wall".into(), cframe: Affine3A::from_translation(Vec3::new(0.0, 0.0, 30.0)), size: Vec3::new(200.0, 100.0, 1.0), color: [0, 0, 0], cast_shadow: false, ..Default::default() });
		for (index, &(red, blue, at, _)) in cases.iter().enumerate() {
			// a 2 x 2 sheet: the left frames red at one alpha, the right ones blue at another
			let rgba: Vec<u8> = (0..64 * 64).flat_map(|texel| if texel % 64 < 32 { [255, 0, 0, red] } else { [0, 0, 255, blue] }).collect();
			let path = state.join(format!("sheet-{index}.png"));
			crate::output::write_png(&path, 64, 64, &rgba, false).unwrap();
			let uri = format!("file:///{}", path.display().to_string().replace('\\', "/"));
			let holder = model.part(&PartSpec { name: "Holder".into(), cframe: Affine3A::from_translation(at), size: Vec3::splat(0.2), transparency: 1.0, cast_shadow: false, ..Default::default() });
			model.child(
				holder,
				InstanceBuilder::new("ParticleEmitter")
					.with_property("Texture", ContentId::from(uri))
					.with_property("Size", constant(1.5))
					.with_property("Lifetime", NumberRange::new(0.3, 0.3))
					.with_property("Speed", NumberRange::new(0.0, 0.0))
					.with_property("Rate", 0.0f32)
					.with_property("LightEmission", 0.0f32)
					.with_property("LightInfluence", 0.0f32)
					.with_property("Brightness", 1.0f32)
					.with_property("FlipbookLayout", Enum::from_u32(1))
					.with_property("FlipbookMode", Enum::from_u32(1))
					.with_property("FlipbookBlendFrames", true),
			);
		}
		let mut scene = crate::scene::extract::extract(&model.into_document());
		// 0.05 s old: half way from the first frame to the second
		for emitter in scene.particles.iter_mut() {
			emitter.bursts = vec![(0.05, 1)];
		}
		scene.environment = crate::scene::Environment { brightness: 0.0, ambient: Vec3::ZERO, outdoor_ambient: Vec3::ZERO, environment_diffuse_scale: 0.0, environment_specular_scale: 0.0, global_shadows: false, ..Default::default() };
		let spec = super::super::CameraSpec::LookAt { eye: [0.0, 0.0, -distance], target: [0.0; 3], fov };
		let project = spec.place(None, width, height).view_projection(width as f32 / height as f32);
		let view = super::super::ViewRequest { width, height, camera: spec, background: super::super::Background::Sky, ..Default::default() };
		let (images, _) = renderer.render(&scene, &[view]).unwrap();
		for &(red, blue, at, client) in &cases {
			let clip = project * at.extend(1.0);
			let (x, y) = (((clip.x / clip.w * 0.5 + 0.5) * width as f32) as usize, ((0.5 - clip.y / clip.w * 0.5) * height as f32) as usize);
			let mut sum = [0.0f32; 2];
			for dy in 0..5 {
				for dx in 0..5 {
					let pixel = ((y + dy - 2) * width as usize + x + dx - 2) * 4;
					sum[0] += images[0].rgba[pixel] as f32 / 25.0;
					sum[1] += images[0].rgba[pixel + 2] as f32 / 25.0;
				}
			}
			assert!((sum[0] - client[0]).abs() <= 2.0 && (sum[1] - client[1]).abs() <= 2.0, "red at {red} into blue at {blue}: {sum:?}, the client's {client:?}");
		}
		let _ = std::fs::remove_dir_all(&state);
	}

	/// WindAffectsDrag: Drag pulls the velocity towards Workspace.GlobalWind, the velocity relative to it
	/// decaying as the speed does (a Roblox client's particles at rest under GlobalWind 20 studs a second
	/// along X, measured at 0.969 and 1.985 s; fixtures/particle-probes.luau "wind")
	#[test]
	fn wind_pulls_particles_by_the_stepped_drag() {
		let wind = Vec3::new(20.0, 0.0, 0.0);
		for (drag, age, client) in [(0.5, 0.969, 2.86), (1.0, 0.969, 5.16), (2.0, 0.969, 8.55), (5.0, 0.969, 13.62), (0.5, 1.985, 10.88), (1.0, 1.985, 17.96), (2.0, 1.985, 25.98), (5.0, 1.985, 33.70)] {
			let (position, _) = motion(Vec3::ZERO, Vec3::ZERO, Vec3::ZERO, drag, wind, age, true);
			assert!((position.x - client).abs() < 0.08, "Drag {drag} at {age} s: {} against the client's {client}", position.x);
			assert_eq!((position.y, position.z), (0.0, 0.0));
		}
		// none without Drag; a particle leaving upwards rises as without wind and drifts as one at rest
		assert_eq!(motion(Vec3::ZERO, Vec3::ZERO, Vec3::ZERO, 0.0, wind, 1.0, true).0, Vec3::ZERO);
		let (rising, _) = motion(Vec3::ZERO, Vec3::new(0.0, 5.0, 0.0), Vec3::ZERO, 1.0, wind, 0.969, true);
		let (still, _) = motion(Vec3::ZERO, Vec3::new(0.0, 5.0, 0.0), Vec3::ZERO, 1.0, Vec3::ZERO, 0.969, true);
		assert!((rising.y - still.y).abs() < 1e-4 && (rising.y - 3.545).abs() < 0.02, "{rising}");
		assert!((rising.x - 5.16).abs() < 0.08, "{rising}");
		// the velocity tends to the wind
		let (_, velocity) = motion(Vec3::ZERO, Vec3::ZERO, Vec3::ZERO, 2.0, wind, 20.0, true);
		assert!((velocity - wind).length() < 1e-3, "{velocity}");
	}

	/// The wind is Workspace.GlobalWind of the place, for emitters with WindAffectsDrag only; a model file
	/// has none
	#[test]
	fn global_wind_reaches_wind_affected_emitters() {
		use rbx_dom_weak::InstanceBuilder;
		let place = |wind_affects: bool, with_workspace: bool| {
			let emitter = InstanceBuilder::new("ParticleEmitter").with_name("E").with_property("WindAffectsDrag", wind_affects).with_property("Drag", 1.0f32);
			let part = InstanceBuilder::new("Part").with_name("P").with_child(emitter);
			let root = if with_workspace {
				InstanceBuilder::new("DataModel").with_child(InstanceBuilder::new("Workspace").with_property("GlobalWind", rbx_dom_weak::types::Vector3::new(20.0, 0.0, -5.0)).with_child(part))
			} else {
				InstanceBuilder::new("DataModel").with_child(part)
			};
			let document = crate::scene::load::Document::new(rbx_dom_weak::WeakDom::new(root));
			let emitter = document.dom.descendants().find(|instance| instance.class == "ParticleEmitter").map(|instance| instance.referent()).unwrap();
			let instance = document.dom.get_by_ref(emitter).unwrap();
			crate::scene::particles::read(&document, emitter, instance, &mut Vec::new()).unwrap().wind
		};
		assert_eq!(place(true, true), Vec3::new(20.0, 0.0, -5.0));
		assert_eq!(place(false, true), Vec3::ZERO);
		assert_eq!(place(true, false), Vec3::ZERO);
	}

	#[test]
	fn flipbook_frames() {
		// OneShot: the 16 frames of a 4 x 4 sheet over the lifetime
		let emitter = ParticleEmitter { flipbook_layout: 2, flipbook_mode: 1, flipbook_blend_frames: false, ..emitter() };
		let mut rng = Rng::new(1, 1);
		assert_eq!(flipbook(&emitter, 0.0, 16.0, 0, &mut rng).0, 0);
		assert_eq!(flipbook(&emitter, 5.5, 16.0, 0, &mut rng).0, 5);
		assert_eq!(flipbook(&emitter, 16.0, 16.0, 0, &mut rng).0, 15);
		// Loop at 2 frames a second wraps after 8 seconds
		let looping = ParticleEmitter { flipbook_mode: 0, flipbook_framerate: (2.0, 2.0), ..emitter };
		assert_eq!(flipbook(&looping, 8.75, 100.0, 0, &mut rng).0, 1);
	}

	/// Unblended, Loop and PingPong sheets show the frame before at a whole frame, as OneShot ones do: a
	/// Roblox client's 4 x 4 sheets frozen whole frames old on its 60-frames-a-second clock
	/// (fixtures/playback-timing.luau "edges", two sessions)
	#[test]
	fn unblended_loops_show_the_frame_before_at_a_whole_frame() {
		let mut rng = Rng::new(1, 1);
		let sheet = |mode: u32, framerate: f32| ParticleEmitter { flipbook_layout: 2, flipbook_mode: mode, flipbook_blend_frames: false, flipbook_framerate: (framerate, framerate), ..emitter() };
		// (mode, framerate, frames of age, the client's frame); Loop 0, PingPong 2
		let cases = [(0, 30.0, 1, 0), (0, 30.0, 2, 0), (0, 30.0, 3, 1), (0, 30.0, 4, 1), (0, 40.0, 2, 1), (0, 40.0, 3, 1), (0, 40.0, 9, 5), (0, 40.0, 11, 7), (0, 60.0, 1, 0), (0, 60.0, 8, 7), (0, 120.0, 8, 15), (0, 120.0, 9, 1), (2, 30.0, 4, 1), (2, 60.0, 11, 10), (2, 120.0, 8, 15), (2, 120.0, 9, 13), (2, 120.0, 11, 9)];
		for (mode, framerate, frames, client) in cases {
			let (frame, _, blend) = flipbook(&sheet(mode, framerate), frames as f32 / 60.0, 5.0, 0, &mut rng);
			assert_eq!((frame, blend), (client, 0.0), "mode {mode} at {framerate} frames a second, {frames} frames old");
		}
		// cross-faded, a whole frame shows itself
		let blended = ParticleEmitter { flipbook_blend_frames: true, ..sheet(0, 60.0) };
		assert_eq!(flipbook(&blended, 8.0 / 60.0, 5.0, 0, &mut rng).0, 8);
	}

	/// Cross-faded, a OneShot sheet runs to its last frame at the end of the life: 15 · age / Lifetime on
	/// a 4 x 4 sheet, 3 on a 2 x 2 and 63 on an 8 x 8 (a Roblox client's frames, fixtures/
	/// playback-timing.luau "sheet" and "sheet2"), not 16, 4 and 64 as unblended sheets keep; unblended,
	/// a frame reached exactly still shows the one before (the client's frame 7 at 16 · age / Lifetime =
	/// 8.0).
	#[test]
	fn cross_faded_one_shot_sheets_end_on_their_last_frame() {
		let mut rng = Rng::new(1, 1);
		for (layout, count) in [(1u32, 4.0f32), (2, 16.0), (3, 64.0)] {
			let blended = ParticleEmitter { flipbook_layout: layout, flipbook_mode: 1, flipbook_blend_frames: true, ..emitter() };
			for life in [0.1f32, 0.3, 0.55, 0.9] {
				let (frame, next, blend) = flipbook(&blended, life * 0.15, 0.15, 0, &mut rng);
				let position = (count - 1.0) * life;
				assert_eq!(frame, position.floor() as u32, "{count} frames at {life}");
				assert_eq!(next, frame + 1);
				assert!((blend - position.fract()).abs() < 1e-4, "{count} frames at {life}: blend {blend}");
			}
			// the last frame whole at the end of the life
			let (frame, _, blend) = flipbook(&blended, 0.15, 0.15, 0, &mut rng);
			assert_eq!((frame, blend), (count as u32 - 1, 0.0));
		}
		// unblended, each frame keeps a sixteenth of the life, the one before at a whole frame (an age of 3
		// frames at Lifetime 0.1 s, as the client was frozen at)
		let unblended = ParticleEmitter { flipbook_layout: 2, flipbook_mode: 1, flipbook_blend_frames: false, ..emitter() };
		assert_eq!(flipbook(&unblended, 0.55 * 0.15, 0.15, 0, &mut rng), (8, 9, 0.0));
		assert_eq!(flipbook(&unblended, 3.0 / 60.0, 0.1, 0, &mut rng), (7, 8, 0.0));
		assert_eq!(flipbook(&unblended, 2.0 / 60.0, 0.1, 0, &mut rng), (5, 6, 0.0));
		assert_eq!(flipbook(&unblended, 0.0, 0.1, 0, &mut rng), (0, 1, 0.0));
		// from a random first frame s, s + (15 - s) · age / Lifetime
		let random = ParticleEmitter { flipbook_layout: 2, flipbook_mode: 1, flipbook_blend_frames: true, flipbook_start_random: true, ..emitter() };
		for stream in 0..16 {
			let start = {
				let mut rng = Rng::new(7, stream);
				rng.range(random.flipbook_framerate);
				(rng.unit() * 16.0).floor()
			};
			let (frame, _, blend) = flipbook(&random, 0.5 * 0.15, 0.15, 0, &mut Rng::new(7, stream));
			let position = start + (15.0 - start) * 0.5;
			assert_eq!(frame, position.floor() as u32);
			assert!((blend - position.fract()).abs() < 1e-4);
		}
	}

	/// A Random sheet's frames by particle: xorshift32((index << 16) + step) mod count, the step at the
	/// index's measured phase (a Roblox client's sheets frozen 0-63 frames old on its 60-frames-a-second
	/// clock, fixtures/playback-timing.luau "random": each row one capture half, 64 emitters' particles of
	/// that index; two sessions alike)
	#[test]
	fn random_sheets_follow_each_particles_place_in_its_emitter() {
		// (index, layout: 1 = 2 x 2, 2 = 4 x 4, 3 = 8 x 8, framerate, the client's frames at 0, 1, 2... frames old)
		let phase_zero: Vec<u32> = [vec![11; 61], vec![10; 3]].concat();
		let cases: [(u64, u32, f32, &[u32]); 15] = [
			(118, 2, 1.0, &phase_zero),
			(0, 2, 60.0, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 1, 0, 3, 2, 5, 4, 7, 6, 9, 8, 11, 10, 13, 12, 15, 14, 2, 3, 0, 1, 6, 7, 4, 5, 10, 11, 8, 9, 14, 15, 12, 13, 3, 2, 1, 0, 7, 6, 5, 4, 11, 10, 9, 8, 15, 14, 13, 12]),
			(0, 2, 30.0, &[0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13, 14, 14, 15, 15, 1, 1, 0, 0, 3, 3, 2, 2]),
			(11, 2, 60.0, &[5, 5, 4, 7, 6, 1, 0, 3, 2, 13, 12, 15, 14, 9, 8, 11, 10, 4, 5, 6, 7, 0, 1, 2, 3, 12, 13, 14, 15, 8, 9, 10, 11, 7, 6, 5, 4, 3, 2, 1, 0, 15, 14, 13, 12, 11, 10, 9, 8, 6, 7, 4, 5, 2, 3, 0, 1, 14, 15, 12, 13, 10, 11, 8]),
			(12, 2, 30.0, &[6, 6, 7, 7, 4, 4, 5, 5, 2, 2, 3, 3, 0, 0, 1, 1, 14, 14, 15, 15, 12, 12, 13, 13, 10, 10, 11, 11, 8, 8, 9, 9, 7, 7, 6, 6]),
			(7, 3, 60.0, &[35, 2, 33, 0, 39, 6, 37, 4, 43, 10, 41, 8, 47, 14, 45, 12, 18, 51, 16, 49, 22, 55, 20, 53, 26, 59, 24, 57, 30, 63, 28, 61, 1, 32, 3, 34, 5, 36, 7, 38, 9, 40, 11, 42, 13, 44, 15, 46, 48, 17, 50, 19, 52, 21, 54, 23, 56, 25, 58, 27, 60, 29, 62, 31]),
			(7, 1, 60.0, &[3, 2, 1, 0, 3, 2, 1, 0, 3, 2, 1, 0, 3, 2, 1, 0, 2, 3, 0, 1, 2, 3, 0, 1, 2, 3, 0, 1, 2, 3, 0, 1, 1, 0, 3, 2]),
			(2, 2, 120.0, &[1, 3, 5, 7, 9, 11, 13, 15, 0, 2, 4, 6, 8, 10, 12, 14, 3, 1, 7, 5, 11, 9, 15, 13, 2, 0, 6, 4, 10, 8, 14, 12]),
			(2, 2, 7.5, &[1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 3, 3, 3, 3, 3, 3, 3, 3, 2, 2, 2, 2, 2, 2, 2, 2, 5, 5, 5, 5, 5, 5, 5, 5, 4, 4]),
			(30, 3, 30.0, &[47, 47, 14, 14, 45, 45, 12, 12, 43, 43, 10, 10, 41, 41, 8, 8, 39, 39, 6, 6, 37, 37, 4, 4, 35, 35, 2, 2, 33, 33, 0, 0, 30, 30, 63, 63]),
			(31, 1, 12.0, &[3, 3, 2, 2, 2, 2, 2, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 3, 3, 3, 3, 3, 2, 2, 2, 2, 2, 1, 1, 1]),
			(56, 2, 7.5, &[12, 12, 13, 13, 13, 13, 13, 13, 13, 13, 14, 14, 14, 14, 14, 14, 14, 14, 15, 15, 15, 15, 15, 15, 15, 15, 8, 8, 8, 8]),
			(57, 2, 60.0, &[12, 13, 14, 15, 8, 9, 10, 11, 4, 5, 6, 7, 0, 1, 2, 3, 13, 12, 15, 14, 9, 8, 11, 10, 5, 4, 7, 6, 1, 0, 3, 2]),
			(103, 2, 90.0, &[3, 1, 0, 6, 5, 11, 10, 8, 15, 13, 12, 3, 0, 6, 7, 5, 10, 8, 9, 15, 12, 1, 0, 2, 5, 7, 6, 8, 11, 13, 12, 14]),
			(102, 3, 20.0, &[19, 50, 50, 50, 17, 17, 17, 48, 48, 48, 23, 23, 23, 54, 54, 54, 21, 21, 21, 52, 52, 52, 27, 27, 27, 58, 58, 58]),
		];
		for (index, layout, framerate, client) in cases {
			let sheet = ParticleEmitter { flipbook_layout: layout, flipbook_mode: 3, flipbook_blend_frames: false, flipbook_framerate: (framerate, framerate), lifetime: (5.0, 5.0), ..emitter() };
			let drawn: Vec<u32> = (0..client.len()).map(|frames| flipbook(&sheet, frames as f32 / 60.0, 5.0, index, &mut Rng::new(1, 1)).0).collect();
			assert_eq!(drawn, client, "particle {index} of a {layout} sheet at {framerate} frames a second");
		}
		// past index 127 each particle has its own phase too (8 x 8 sheets at framerate 1, 0-63 frames old;
		// two sessions alike): the first step at 52, 2, 59 and 8 frames, the second for 165 at 62
		let runs = |parts: &[(u32, usize)]| -> Vec<u32> { parts.iter().flat_map(|&(frame, count)| std::iter::repeat_n(frame, count)).collect() };
		let past: [(u64, Vec<u32>); 4] = [(130, runs(&[(33, 52), (0, 12)])), (165, runs(&[(18, 2), (51, 60), (16, 2)])), (202, runs(&[(5, 59), (36, 5)])), (255, runs(&[(31, 8), (62, 56)]))];
		for (index, client) in past {
			let sheet = ParticleEmitter { flipbook_layout: 3, flipbook_mode: 3, flipbook_blend_frames: false, flipbook_framerate: (1.0, 1.0), lifetime: (5.0, 5.0), ..emitter() };
			for seed in 1..4 {
				let drawn: Vec<u32> = (0..client.len()).map(|frames| flipbook(&sheet, frames as f32 / 60.0, 5.0, index, &mut Rng::new(seed, 1)).0).collect();
				assert_eq!(drawn, client, "particle {index} of an 8 x 8 sheet at framerate 1 (seed {seed})");
			}
		}
		// an emitter's twelfth particle twelve frames old, and so on (P25's coded sheets: one emitter caught
		// at 0-11 frames, a particle each): 0, 1, 3, 2, 6, 7, 5, 4, 12, 12, 15, 15 at 60, 0, 1, 0, 0, 0, 1, 0... at 30
		for (framerate, client) in [(60.0, [0, 1, 3, 2, 6, 7, 5, 4, 12, 12, 15, 15]), (30.0, [0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0])] {
			let sheet = ParticleEmitter { flipbook_layout: 2, flipbook_mode: 3, flipbook_blend_frames: false, flipbook_framerate: (framerate, framerate), lifetime: (5.0, 5.0), ..emitter() };
			let drawn: Vec<u32> = (0..12u64).map(|k| flipbook(&sheet, k as f32 / 60.0, 5.0, k, &mut Rng::new(1, 1)).0).collect();
			assert_eq!(drawn, client, "{framerate} frames a second");
		}
	}

	/// A Random sheet with FlipbookStartRandom runs its particle's own sequence a whole number of steps on,
	/// at the same phase; cross-faded it blends a step's frame into the next by the step's fraction (a Roblox
	/// client's coded 8 x 8 sheets followed frame by frame, and 2 x 2 red, green, blue and white sheets
	/// frozen 0-63 frames old, two sessions alike; fixtures/playback-timing.luau "random")
	#[test]
	fn random_sheets_start_whole_steps_on_and_cross_fade_by_the_step() {
		// (framerate, the client's frames of a first particle at 0, 1, 2... frames old)
		let started: [(f32, &[u32]); 3] = [
			(60.0, &[23, 54, 21, 52, 27, 58, 25, 56, 31, 62, 29, 60, 4, 37, 6, 39, 0, 33, 2, 35, 12, 45, 14, 47]),
			(20.0, &[11, 11, 40, 40, 40, 9, 9, 9, 46, 46, 46, 15, 15, 15, 44, 44, 44, 13, 13, 13, 19, 19, 19, 50]),
			(7.5, &[13, 13, 13, 13, 13, 19, 19, 19, 19, 19, 19, 19, 19, 50, 50, 50, 50, 50, 50, 50, 50, 17, 17, 17]),
		];
		for (framerate, client) in started {
			let plain = ParticleEmitter { flipbook_layout: 3, flipbook_mode: 3, flipbook_framerate: (framerate, framerate), lifetime: (5.0, 5.0), ..emitter() };
			let start = ParticleEmitter { flipbook_start_random: true, ..plain.clone() };
			let sequence = |sheet: &ParticleEmitter, seed: u64, shift: f32| -> Vec<u32> { (0..client.len()).map(|frames| flipbook(sheet, frames as f32 / 60.0 + shift / framerate, 5.0, 0, &mut Rng::new(seed, 1)).0).collect() };
			// the client's: the plain sequence some whole steps on, under the sheet's 64
			assert!((0..64).any(|steps| sequence(&plain, 1, steps as f32) == client), "{framerate}: {client:?}");
			// r-object's: likewise, a step drawn per particle
			for seed in 1..6 {
				let drawn = sequence(&start, seed, 0.0);
				assert!((0..64).any(|steps| sequence(&plain, seed, steps as f32) == drawn), "{framerate}, seed {seed}: {drawn:?}");
			}
		}
		// (index, framerate, age in frames, the client's frame, next and blend)
		type Blended = (u64, f32, u32, (u32, u32, f32));
		let blended: [Blended; 8] = [
			(0, 1.0, 8, (0, 1, 0.560)),
			(0, 1.0, 17, (0, 1, 0.714)),
			(0, 1.0, 44, (1, 2, 0.159)),
			(0, 1.0, 57, (1, 2, 0.376)),
			(3, 2.0, 5, (1, 0, 0.275)),
			(3, 2.0, 13, (1, 0, 0.544)),
			(3, 2.0, 33, (0, 3, 0.203)),
			(3, 2.0, 45, (0, 3, 0.612)),
		];
		for (index, framerate, frames, (frame, next, blend)) in blended {
			let sheet = ParticleEmitter { flipbook_layout: 1, flipbook_mode: 3, flipbook_blend_frames: true, flipbook_framerate: (framerate, framerate), lifetime: (5.0, 5.0), ..emitter() };
			let drawn = flipbook(&sheet, frames as f32 / 60.0, 5.0, index, &mut Rng::new(1, 1));
			assert!(drawn.0 == frame && drawn.1 == next && (drawn.2 - blend).abs() < 0.01, "particle {index} at {frames} frames: {drawn:?}, the client's {frame} -> {next} at {blend}");
		}
	}

	#[test]
	fn rot_speed_turns_by_the_lifetime_left() {
		// the particle's angle (degrees, counterclockwise on screen) at `age`, for one draw of the emitter; at
		// its death, just before it (an age on the Lifetime draws nothing)
		let angle = |emitter: &ParticleEmitter, age: f32, seed: u64| {
			let mut rng = Rng::new(seed, 1);
			let age = age.min(emitter.lifetime.0 - 2.0 * AGE_EDGE);
			particle(emitter, &glam::Affine3A::IDENTITY, Vec3::ZERO, Vec3::ZERO, age, age, 0, &mut rng).expect("alive").rotation
		};
		let fixed = |rotation: f32, rot_speed: f32, lifetime: f32| ParticleEmitter { rotation: (rotation, rotation), rot_speed: (rot_speed, rot_speed), lifetime: (lifetime, lifetime), ..emitter() };
		let near = |drawn: f32, measured: f32| ((drawn - measured + 180.0).rem_euclid(360.0) - 180.0).abs() < 2.5;
		// a client's angles (a line fitted to 18-60 frames of each particle's life, against an arrow at
		// Rotation 0) at birth, during the life and at death: (Rotation, RotSpeed, Lifetime, [(age, angle)])
		type Measured = (f32, f32, f32, &'static [(f32, f32)]);
		let measured: [Measured; 6] = [
			(0.0, 180.0, 1.0, &[(0.0, -178.9), (0.25, 135.9), (1.0, 0.5)]),
			(40.0, 90.0, 1.0, &[(0.0, 131.1), (1.0, 40.6)]),
			(-70.0, -120.0, 1.0, &[(0.0, 170.2), (1.0, -71.1)]),
			(0.0, 800.0, 0.3, &[(0.0, -118.5), (0.3, 1.9)]),
			(0.0, -800.0, 0.3, &[(0.0, 119.4), (0.3, -2.3)]),
			(0.0, 30.0, 10.0, &[(0.0, -59.8), (2.5, -134.6), (10.0, 1.4)]),
		];
		for (rotation, rot_speed, lifetime, points) in measured {
			let emitter = fixed(rotation, rot_speed, lifetime);
			for &(age, expected) in points {
				let drawn = angle(&emitter, age, 1);
				assert!(near(drawn, expected), "Rotation {rotation}, RotSpeed {rot_speed}, Lifetime {lifetime} at {age} s: {drawn}, measured {expected}");
			}
		}
		// ranges: each particle by its own draws; with RotSpeed -200..200 they all die at Rotation, born apart
		let ranged = ParticleEmitter { rotation: (20.0, 20.0), rot_speed: (-200.0, 200.0), lifetime: (1.0, 1.0), ..emitter() };
		let born: Vec<f32> = (1..40).map(|seed| angle(&ranged, 0.0, seed)).collect();
		assert!((1..40).all(|seed| near(angle(&ranged, 1.0, seed), 20.0)));
		assert!(born.iter().cloned().fold(f32::MIN, f32::max) - born.iter().cloned().fold(f32::MAX, f32::min) > 300.0, "{born:?}");
		// with Lifetime 0.5..1.5 a particle is born at RotSpeed times its own lifetime
		let lives = ParticleEmitter { rot_speed: (180.0, 180.0), lifetime: (0.5, 1.5), ..emitter() };
		let born: Vec<f32> = (1..40).map(|seed| angle(&lives, 0.0, seed)).collect();
		assert!(born.iter().all(|angle| (90.0 - 1e-3..=270.0 + 1e-3).contains(angle)), "{born:?}");
		assert!(born.iter().cloned().fold(f32::MIN, f32::max) - born.iter().cloned().fold(f32::MAX, f32::min) > 120.0, "{born:?}");
		// a legacy effect's systems keep turning by their age
		let legacy = ParticleEmitter { mount: Some(rbx_dom_weak::types::Ref::none()), ..fixed(0.0, 180.0, 1.0) };
		assert!(near(angle(&legacy, 0.25, 1), 45.0));
	}

	#[test]
	fn spread_stays_within_its_angles() {
		let mut rng = Rng::new(3, 3);
		for _ in 0..1000 {
			// (30, 0) from Top turns about X only: no X component, at most 30 degrees off Y
			let direction = spread(Vec3::Y, glam::Vec2::new(30.0, 0.0), &mut rng);
			assert!(direction.x.abs() < 1e-5 && direction.y >= 30f32.to_radians().cos() - 1e-5, "{direction}");
		}
	}

	#[test]
	fn quads_span_twice_the_size() {
		let emitter = ParticleEmitter { size_keys: vec![(0.0, 4.0, 0.0), (1.0, 4.0, 0.0)], bursts: vec![(0.0, 1)], ..emitter() };
		let camera = super::super::camera::CameraSpec::LookAt { eye: [0.0, 0.0, -40.0], target: [0.0, 0.0, 0.0], fov: 20.0 }.place(None, 100, 100);
		let mut vertices = Vec::new();
		quads(&emitter, &simulate(&emitter), &camera, 1.0, None, &mut vertices);
		let xs: Vec<f32> = vertices.iter().map(|vertex| vertex.position[0]).collect();
		let width = xs.iter().cloned().fold(f32::MIN, f32::max) - xs.iter().cloned().fold(f32::MAX, f32::min);
		assert!((width - 8.0).abs() < 1e-4, "{width}");
	}

	/// ZOffset, positive or negative, leaves a particle's quad where it is, the same size on screen, and hands the
	/// shader the offset for its corners' depths; a quad is dropped only once every corner is behind the eye or brought past
	/// it, a flat one whose middle the offset brings past the eye keeping the corners still in front
	/// (`fixtures/draw-order.luau` "zcut" in a Roblox client: such squares show their far part).
	#[test]
	fn zoffset_moves_only_the_corners_depth() {
		// the camera 10 studs above the emitter looking down at it 30 studs ahead
		let camera = super::super::camera::CameraSpec::LookAt { eye: [0.0, 10.0, -30.0], target: [0.0, 0.0, 0.0], fov: 40.0 }.place(None, 100, 100);
		let draw = |orientation: u32, z_offset: f32| {
			let emitter = ParticleEmitter { orientation, z_offset, speed: (0.01, 0.01), size_keys: vec![(0.0, 2.0, 0.0), (1.0, 2.0, 0.0)], bursts: vec![(0.0, 1)], ..emitter() };
			let mut vertices = Vec::new();
			quads(&emitter, &simulate(&emitter), &camera, 1.0, None, &mut vertices);
			vertices
		};
		let depth = camera.depth(Vec3::ZERO);
		let plain = draw(3, 0.0);
		let offset = draw(3, depth - 0.5);
		assert_eq!(plain.len(), 6);
		assert_eq!(plain.iter().map(|vertex| vertex.position).collect::<Vec<_>>(), offset.iter().map(|vertex| vertex.position).collect::<Vec<_>>());
		assert!(offset.iter().all(|vertex| vertex.z_offset == depth - 0.5));
		// a flat square (moving up, lying on the ground) whose middle goes 0.5 studs past the eye still draws:
		// its far corners stay in front; one facing the camera, all at one depth, does not
		assert_eq!(draw(3, depth + 0.5).len(), 6);
		assert!(draw(0, depth + 0.5).is_empty());
		// all four corners brought past the eye: nothing
		assert!(draw(3, depth + 5.0).is_empty());
		// a negative ZOffset alike, its quad where it is and its corners' depths pushed back (`fixtures/draw-order.luau`
		// "zstrip" in a Roblox client), whether it faces the camera or lies flat
		for orientation in [0, 3] {
			let pushed = draw(orientation, -3.0);
			assert_eq!(draw(orientation, 0.0).iter().map(|vertex| vertex.position).collect::<Vec<_>>(), pushed.iter().map(|vertex| vertex.position).collect::<Vec<_>>());
			assert!(pushed.iter().all(|vertex| vertex.z_offset == -3.0));
		}
	}

	#[test]
	fn flat_quads_do_not_fade_by_depth() {
		let camera = super::super::camera::CameraSpec::LookAt { eye: [0.0, 20.0, -40.0], target: [0.0, 0.0, 0.0], fov: 20.0 }.place(None, 100, 100);
		let fade_depth = |orientation| {
			let emitter = ParticleEmitter { orientation, speed: (1.0, 1.0), size_keys: vec![(0.0, 4.0, 0.0), (1.0, 4.0, 0.0)], bursts: vec![(0.0, 1)], ..emitter() };
			let mut vertices = Vec::new();
			quads(&emitter, &simulate(&emitter), &camera, 1.0, None, &mut vertices);
			assert!(!vertices.is_empty(), "orientation {orientation} drew nothing");
			vertices[0].normal[3]
		};
		// camera-facing quads fade in over their Size in front of what is behind them
		assert_eq!(fade_depth(0), 4.0 * SOFT_DEPTH);
		// flat ones, velocity-perpendicular and -parallel, do not: at Size 4 and a fraction of a stud off the floor
		// that fade would leave almost nothing of a ground ring, and the engine draws it plainly
		for orientation in [2, 3] {
			assert!(fade_depth(orientation) < 0.01, "orientation {orientation}");
		}
	}

	/// A Roblox client draws no velocity-oriented particle moving at 1e-4 studs a second or slower, by the
	/// speed it has then (fixtures/particle-probes.luau "slow"); camera-facing ones draw at any speed
	#[test]
	fn velocity_oriented_particles_slower_than_the_least_speed_draw_nothing() {
		let camera = super::super::camera::CameraSpec::LookAt { eye: [0.0, 20.0, -40.0], target: [0.0, 0.0, 0.0], fov: 20.0 }.place(None, 100, 100);
		let drawn = |orientation: u32, speed: f32, drag: f32| {
			// emitted a second before the render
			let emitter = ParticleEmitter { orientation, speed: (speed, speed), drag, lifetime: (5.0, 5.0), size_keys: vec![(0.0, 1.0, 0.0), (1.0, 1.0, 0.0)], bursts: vec![(1.0, 1)], ..emitter() };
			let mut vertices = Vec::new();
			quads(&emitter, &simulate(&emitter), &camera, 1.0, None, &mut vertices);
			!vertices.is_empty()
		};
		for orientation in [2, 3] {
			// a game's black hole's flipbooks, at 2.8e-5 studs a second, and the client's cut
			assert!(!drawn(orientation, 2.8e-5, 0.0) && !drawn(orientation, 1e-4, 0.0), "orientation {orientation}");
			assert!(drawn(orientation, 1.1e-4, 0.0) && drawn(orientation, 1.5e-4, 0.0), "orientation {orientation}");
		}
		// one slowed under it by Drag goes too (from 1 stud a second, a second on: 2^-12 and 2^-14 of it left)
		assert!(drawn(2, 1.0, 12.0) && !drawn(2, 1.0, 14.0));
		assert!(drawn(0, 2.8e-5, 0.0) && drawn(0, 0.0, 0.0));
	}

	#[test]
	fn shaded_area_is_what_lands_on_screen() {
		let camera = super::super::camera::CameraSpec::LookAt { eye: [0.0, 0.0, -40.0], target: [0.0, 0.0, 0.0], fov: 20.0 }.place(None, 100, 100);
		let view = camera.view_projection(1.0);
		let half = 40.0 * 10f32.to_radians().tan();
		let square = |depth: f32, shift: f32, size: f32| {
			let corner = |x: f32, y: f32| Vec3::new(x + shift, y, depth);
			[[corner(-size, -size), corner(size, -size), corner(size, size)], [corner(-size, -size), corner(size, size), corner(-size, size)]]
		};
		// a square a quarter of the view's height across, at the camera's target: 1/16 of the view
		let whole = shaded_area(&view, square(0.0, 0.0, half * 0.25).into_iter());
		assert!((whole - 1.0 / 16.0).abs() < 1e-3, "{whole}");
		// half off the view's right edge: half of it
		let cut = shaded_area(&view, square(0.0, half, half * 0.25).into_iter());
		assert!((cut - 1.0 / 32.0).abs() < 1e-3, "{cut}");
		// wider than the view: all of it, once
		let over = shaded_area(&view, square(0.0, 0.0, half * 5.0).into_iter());
		assert!((over - 1.0).abs() < 1e-3, "{over}");
		// lying flat, seen from 60 degrees off its face: half the area
		let flat = |x: f32, z: f32| {
			let angle = 60f32.to_radians();
			Vec3::new(x * 0.25 * half, z * angle.cos() * 0.25 * half, z * angle.sin() * 0.25 * half)
		};
		let tilted = shaded_area(&view, [[flat(-1.0, -1.0), flat(1.0, -1.0), flat(1.0, 1.0)], [flat(-1.0, -1.0), flat(1.0, 1.0), flat(-1.0, 1.0)]].into_iter());
		assert!((tilted - 1.0 / 32.0).abs() < 2e-3, "{tilted}");
		// edge on, and behind the eye: nothing
		let edge = |x: f32, z: f32| Vec3::new(x, 0.0, z);
		assert!(shaded_area(&view, [[edge(-1.0, -1.0), edge(1.0, -1.0), edge(1.0, 1.0)]].into_iter()) < 1e-6);
		assert!(shaded_area(&view, square(-60.0, 0.0, 1.0).into_iter()) < 1e-6);
	}

	#[test]
	fn overdraw_is_capped() {
		// 20000 particles each filling the view: thinned to about MAX_OVERDRAW of them
		let emitter = ParticleEmitter { size_keys: vec![(0.0, 50.0, 0.0), (1.0, 50.0, 0.0)], bursts: vec![(0.0, 20000)], ..emitter() };
		let camera = super::super::camera::CameraSpec::LookAt { eye: [0.0, 0.0, -40.0], target: [0.0, 0.0, 0.0], fov: 20.0 }.place(None, 100, 100);
		let particles = simulate(&emitter);
		let covered = coverage(&emitter, &particles, &camera, 1.0, 1.0);
		assert!((covered - 20000.0).abs() < 1e-2, "{covered}");
		let mut vertices = Vec::new();
		quads(&emitter, &particles, &camera, MAX_OVERDRAW / covered, None, &mut vertices);
		// their opacity summed: the cap's worth, in about a tenth more quads (each particle's draw is
		// random: within a few percent of the cap)
		let drawn = vertices.iter().map(|vertex| vertex.color[3]).sum::<f32>() / 6.0;
		assert!((drawn - MAX_OVERDRAW).abs() < MAX_OVERDRAW * 0.05, "{drawn}");
		assert!(vertices.len() / 6 <= (MAX_OVERDRAW * 1.12) as usize, "{}", vertices.len() / 6);
	}

	#[test]
	fn coverage_counts_what_is_on_screen() {
		let camera = super::super::camera::CameraSpec::LookAt { eye: [0.0, 0.0, -40.0], target: [0.0, 0.0, 0.0], fov: 20.0 }.place(None, 100, 100);
		let at = |x: f32, z: f32, size: f32| {
			let emitter = ParticleEmitter { cframe: glam::Affine3A::from_translation(Vec3::new(x, 0.0, z)), size_keys: vec![(0.0, size, 0.0), (1.0, size, 0.0)], bursts: vec![(0.0, 10)], ..emitter() };
			coverage(&emitter, &simulate(&emitter), &camera, 1.0, 1.0)
		};
		// in the middle of the view, 40 studs off: 10 quads a quarter of its height across
		let tan = 10f32.to_radians().tan();
		let quarter = 40.0 * tan * 0.25;
		assert!((at(0.0, 0.0, quarter) - 10.0 / 16.0).abs() < 1e-4, "{}", at(0.0, 0.0, quarter));
		// as big beside the view, half on it, and wholly off it
		let edge = 40.0 * tan;
		assert!((at(edge, 0.0, quarter) - 10.0 / 32.0).abs() < 1e-4, "{}", at(edge, 0.0, quarter));
		assert_eq!(at(edge + 2.0 * quarter, 0.0, quarter), 0.0);
		// a huge one beside the eye, and one behind it, show nothing
		assert_eq!(at(60.0, -38.0, 20.0), 0.0);
		assert_eq!(at(0.0, -50.0, 20.0), 0.0);
		// one round the eye fills the view
		assert!((at(0.0, -39.0, 20.0) - 10.0).abs() < 1e-4, "{}", at(0.0, -39.0, 20.0));
	}

	#[test]
	fn thinning_fades_a_margin_and_keeps_the_share() {
		let draws: Vec<f32> = (0..100_000).map(|index| (index as f32 + 0.5) / 100_000.0).collect();
		for share in [0.0, 0.01, 0.1, 0.3, 0.5, 0.8, 0.9, 0.93, 0.97, 0.999, 1.0] {
			let drawn = draws.iter().map(|&draw| thinned(share, draw)).sum::<f32>() / draws.len() as f32;
			let quads = draws.iter().filter(|&&draw| thinned(share, draw) > 0.0).count() as f32 / draws.len() as f32;
			assert!((drawn - share).abs() < 1e-3, "{share}: {drawn}");
			assert!(quads <= share * (1.0 + THIN_MARGIN * 0.5) + 1e-3, "{share}: {quads} of the quads");
		}
		// a particle draws more as the share grows, never less
		for &draw in draws.iter().step_by(997) {
			let mut last = 0.0;
			for step in 0..=200 {
				let now = thinned(step as f32 / 200.0, draw);
				assert!(now >= last - 1e-6, "{draw}");
				last = now;
			}
			assert_eq!(last, 1.0);
		}
	}

	#[test]
	fn thinning_keeps_the_same_particles_as_others_die() {
		// the oldest gone (as from one frame to the next) and the cap's share a little different: the
		// particles still drawn are the ones drawn before, but for the few at the share's margin
		let emitter = ParticleEmitter { size_keys: vec![(0.0, 50.0, 0.0), (1.0, 50.0, 0.0)], bursts: vec![(0.0, 2000)], ..emitter() };
		let camera = super::super::camera::CameraSpec::LookAt { eye: [0.0, 0.0, -40.0], target: [0.0, 0.0, 0.0], fov: 20.0 }.place(None, 100, 100);
		let particles = simulate(&emitter);
		let drawn = |list: &[Particle], keep: f32| -> std::collections::HashSet<u64> {
			list.iter()
				.filter(|particle| {
					let mut vertices = Vec::new();
					quads(&emitter, std::slice::from_ref(*particle), &camera, keep, None, &mut vertices);
					!vertices.is_empty()
				})
				.map(|particle| particle.stream)
				.collect()
		};
		let before = drawn(&particles, 0.30);
		let after = drawn(&particles[200..], 0.31);
		let survivors: std::collections::HashSet<u64> = before.iter().filter(|stream| particles[200..].iter().any(|particle| particle.stream == **stream)).copied().collect();
		let lost = survivors.difference(&after).count();
		let gained = after.difference(&survivors).count();
		assert_eq!(lost, 0, "particles that stopped drawing");
		assert!(gained < 40, "{gained} particles started drawing for a 0.01 change of the share");
	}

	/// Sparkles' white cores draw on their stars' particles: the same births, places and turns, the
	/// stars in SparkleColor (times the client's warm tint) and the cores white.
	#[test]
	fn sparkles_cores_share_their_stars_particles() {
		use crate::scene::build::{ModelBuilder, PartSpec};
		let mut model = ModelBuilder::new("Cores");
		let part = model.part(&PartSpec { name: "Holder".into(), size: Vec3::splat(0.2), ..Default::default() });
		model.child(part, rbx_dom_weak::InstanceBuilder::new("Sparkles").with_property("SparkleColor", rbx_dom_weak::types::Color3::new(1.0, 0.0, 0.0)));
		let scene = crate::scene::extract::extract(&model.into_document());
		let find = |name: &str| scene.particles.iter().find(|emitter| emitter.path.ends_with(name)).expect(name);
		let (stars, cores) = (find("#stars"), find("#cores"));
		assert_eq!(stars.seed, cores.seed);
		assert!((stars.color[0].1 - Vec3::new(1.0, 0.0, 0.0)).length() < 1e-6 && cores.color[0].1 == Vec3::ONE);
		let (a, b) = (simulate(stars), simulate(cores));
		assert!(!a.is_empty() && a.len() == b.len());
		for (star, core) in a.iter().zip(&b) {
			assert!(star.position.distance(core.position) < 1e-5 && star.rotation == core.rotation && (core.size - 0.35 * star.size).abs() < 1e-5);
		}
	}

	/// A legacy Fire's flames and sparks, as a Roblox client draws them (scene::legacy): a flame's size follows
	/// its age whatever its life (0.645 Size across at birth less 0.46 Size a second), its sparks leave
	/// slower and rise faster against a drag; the flame blends in the √ space, the sparks add, their texel's
	/// colour mixed halfway towards white.
	#[test]
	fn fire_flames_shrink_by_their_age_and_sparks_glow_from_black_texels() {
		use crate::scene::build::{ModelBuilder, PartSpec};
		let mut model = ModelBuilder::new("Torch");
		let part = model.part(&PartSpec { name: "Holder".into(), size: Vec3::splat(0.2), ..Default::default() });
		model.child(part, rbx_dom_weak::InstanceBuilder::new("Fire").with_property("Size", 10.0f32).with_property("Heat", 25.0f32));
		let scene = crate::scene::extract::extract(&model.into_document());
		let find = |name: &str| scene.particles.iter().find(|emitter| emitter.path.ends_with(name)).expect(name);
		let (flame, sparks) = (find("#flame"), find("#sparks"));
		assert!(!flame.linear && !sparks.linear && flame.white_share == 0.0 && (sparks.white_share - 0.49).abs() < 1e-6);
		assert!((flame.light_emission - 0.606).abs() < 1e-6 && sparks.light_emission == 1.0);
		let particles = simulate(flame);
		assert!(particles.len() > 40);
		for particle in &particles {
			let across = 2.0 * particle.size;
			let expected = (10.0 * (0.645 - 0.46 * particle.age)).max(0.0);
			assert!((across - expected).abs() < 0.03, "a flame {:.3} s old is {across} across, {expected} measured", particle.age);
		}
		// lives of 0.95-1.5 s, so particles of one age differ in their share of life but not in size
		let (speed, rise) = (flame.speed.0, flame.acceleration.length());
		assert!((speed - (0.0894 * 25.0 + 0.0069 * 100.0)).abs() < 1e-3 && (rise - (0.28 * 25.0 + 0.008 * 100.0)).abs() < 1e-3, "{speed} {rise}");
		assert!((sparks.speed.0 - 0.8 * speed).abs() < 1e-3 && (sparks.acceleration.length() - 1.24 * rise).abs() < 1e-3);
	}

	/// A legacy effect's system draws its particles back to front from the camera (a client's steady Fire
	/// with ring-coded textures shows each flame's rings at its own height), a ParticleEmitter's oldest first.
	#[test]
	fn legacy_systems_draw_back_to_front() {
		let camera = super::super::camera::CameraSpec::LookAt { eye: [0.0, 0.0, -10.0], target: [0.0, 0.0, 0.0], fov: 40.0 }.place(None, 640, 480);
		// three particles: the oldest nearest the camera, the newest farthest
		let particle = |z: f32, age: f32| Particle { position: Vec3::new(0.0, 0.0, z), moved: Vec3::ZERO, velocity: Vec3::ZERO, age, size: 0.5, squash: 0.0, rotation: 0.0, color: Vec3::ONE, opacity: 1.0, frames: (0, 0, 0.0), rate: false, stream: 0 };
		let particles = [particle(-2.0, 3.0), particle(0.0, 2.0), particle(2.0, 1.0)];
		let depths = |emitter: &ParticleEmitter| {
			let mut vertices = Vec::new();
			quads(emitter, &particles, &camera, 1.0, None, &mut vertices);
			vertices.chunks(6).map(|quad| quad[0].position[2]).collect::<Vec<f32>>()
		};
		assert_eq!(depths(&emitter()), vec![-2.0, 0.0, 2.0], "a ParticleEmitter's oldest first");
		let legacy = ParticleEmitter { mount: Some(rbx_dom_weak::types::Ref::none()), ..emitter() };
		assert_eq!(depths(&legacy), vec![2.0, 0.0, -2.0], "a legacy system's farthest first");
	}

	/// Smoke's puffs leave spread about the emitter's up axis at about RiseVelocity (a client's RiseVelocity 5
	/// plume is as wide as its puffs' spread, not 0.64 of it as when they rose straight up).
	#[test]
	fn smoke_puffs_spread_as_they_rise() {
		use crate::scene::build::{ModelBuilder, PartSpec};
		let mut model = ModelBuilder::new("Chimney");
		let part = model.part(&PartSpec { name: "Holder".into(), size: Vec3::splat(0.2), ..Default::default() });
		model.child(part, rbx_dom_weak::InstanceBuilder::new("Smoke").with_property("RiseVelocity", 5.0f32));
		let scene = crate::scene::extract::extract(&model.into_document());
		let emitter = scene.particles.iter().find(|emitter| emitter.path.ends_with("#puffs")).expect("puffs");
		let origin = Vec3::from(emitter.cframe.translation);
		let puffs = simulate(emitter);
		let old: Vec<&Particle> = puffs.iter().filter(|particle| particle.age > 3.0).collect();
		assert!(old.len() > 5);
		let sideways = old.iter().map(|particle| particle.position - origin).map(|offset| glam::Vec2::new(offset.x, offset.z).length() / offset.y).fold(0.0f32, f32::max);
		assert!(sideways > 0.15 && sideways < 0.4, "the widest puff's sideways share of its rise: {sideways}");
	}

	/// A VelocityParallel quad lies across its motion and the camera's view axis, not turned to face the ray to it:
	/// a square 8 studs off the screen's middle moving 10 degrees off the view axis lies in the vertical plane of
	/// its motion, which the eye nearly shares (a client draws it 3 px wide); one moving along the view axis lies
	/// across the camera's right (fixtures/particle-probes.luau "vp").
	#[test]
	fn velocity_parallel_quads_lie_across_the_view_axis() {
		let camera = super::super::camera::CameraSpec::LookAt { eye: [0.0, 4.0, -12.9], target: [0.0, 4.0, 0.0], fov: 50.0 }.place(None, 1644, 1116);
		let view_axis = Vec3::from(camera.world.matrix3.z_axis);
		// the quad's edges along its image's u and v
		let edges = |at: Vec3, direction: Vec3| -> (Vec3, Vec3) {
			let up = direction.normalize();
			let right = up.cross(if up.y.abs() < 0.9 { Vec3::Y } else { Vec3::X }).normalize();
			let frame = glam::Affine3A::from_mat3_translation(glam::Mat3::from_cols(right, up, right.cross(up)), at);
			let emitter = ParticleEmitter { cframe: frame, orientation: 2, speed: (1.0, 1.0), bursts: vec![(0.0, 1)], ..emitter() };
			let mut vertices = Vec::new();
			quads(&emitter, &simulate(&emitter), &camera, 1.0, None, &mut vertices);
			assert_eq!(vertices.len(), 6);
			let corner = |index: usize| Vec3::from(vertices[index].position);
			// top left, bottom left, bottom right, top left, bottom right, top right
			(corner(5) - corner(0), corner(0) - corner(1))
		};
		let angle = 10f32.to_radians();
		let motion = Vec3::new(angle.sin(), 0.0, -angle.cos());
		let (u, v) = edges(Vec3::new(-2.2, 8.5, 0.0), motion);
		assert!(u.normalize().dot(motion) > 0.9999, "u along the motion: {u}");
		assert!(v.normalize().dot(view_axis).abs() < 1e-5 && v.normalize().dot(motion).abs() < 1e-5, "v across the motion and the view axis: {v}");
		let (u, v) = edges(Vec3::new(-6.6, 8.5, 0.0), -view_axis);
		assert!(u.normalize().dot(-view_axis) > 0.9999, "u along the motion: {u}");
		assert!(v.normalize().dot(Vec3::from(camera.world.matrix3.x_axis)).abs() > 0.9999, "v along the camera's right: {v}");
	}

	/// A particle lives 20 s at most whatever its Lifetime: one of Lifetime 1000 is half through a Transparency of 0
	/// -> 1 at 10 s, gone at 20.2 s while 19.8 s still draws, and its cross-faded 4 x 4 sheet shows frame 0.75 at 1 s
	/// (fixtures/particle-probes.luau "life20" in a client).
	#[test]
	fn particles_live_twenty_seconds_at_most() {
		let long = ParticleEmitter { lifetime: (1000.0, 1000.0), transparency: vec![(0.0, 0.0, 0.0), (1.0, 1.0, 0.0)], bursts: vec![(10.0, 1), (19.8, 1), (20.2, 1)], ..emitter() };
		let particles = simulate(&long);
		assert_eq!(particles.iter().map(|particle| particle.age).collect::<Vec<_>>(), vec![19.8, 10.0]);
		assert!((particles[1].opacity - 0.5).abs() < 0.01, "half faded at 10 s: {}", particles[1].opacity);
		let sheet = ParticleEmitter { lifetime: (1000.0, 1000.0), flipbook_layout: 2, flipbook_mode: 1, flipbook_blend_frames: true, bursts: vec![(1.0, 1)], ..emitter() };
		let (frame, next, blend) = simulate(&sheet)[0].frames;
		assert_eq!((frame, next), (0, 1));
		assert!((blend - 0.75).abs() < 1e-4, "15 · 1 / 20: {blend}");
		// a steady emitter of that Lifetime holds 20 s of its Rate
		let steady = ParticleEmitter { lifetime: (1000.0, 1000.0), rate: 2.0, ..emitter() };
		let count = simulate(&steady).len();
		assert!((39..=41).contains(&count), "{count}");
	}

	#[test]
	fn live_particle_sim_cache_matches_simulate_bit_for_bit() {
		use crate::scene::playback::Birth;
		let assert_particles_bits_eq = |got: &[Particle], want: &[Particle], ctx: &str| {
			assert_eq!(got.len(), want.len(), "{ctx}: len mismatch");
			for (i, (a, b)) in got.iter().zip(want).enumerate() {
				assert!(vec3_bits_eq_p(a.position, b.position), "{ctx}[{i}] position {:?} != {:?}", a.position, b.position);
				assert!(vec3_bits_eq_p(a.moved, b.moved), "{ctx}[{i}] moved {:?} != {:?}", a.moved, b.moved);
				assert!(vec3_bits_eq_p(a.velocity, b.velocity), "{ctx}[{i}] velocity {:?} != {:?}", a.velocity, b.velocity);
				assert_eq!(a.age.to_bits(), b.age.to_bits(), "{ctx}[{i}] age");
				assert_eq!(a.size.to_bits(), b.size.to_bits(), "{ctx}[{i}] size");
				assert_eq!(a.squash.to_bits(), b.squash.to_bits(), "{ctx}[{i}] squash");
				assert_eq!(a.rotation.to_bits(), b.rotation.to_bits(), "{ctx}[{i}] rotation");
				assert!(vec3_bits_eq_p(a.color, b.color), "{ctx}[{i}] color");
				assert_eq!(a.opacity.to_bits(), b.opacity.to_bits(), "{ctx}[{i}] opacity");
				assert_eq!((a.frames.0, a.frames.1, a.frames.2.to_bits()), (b.frames.0, b.frames.1, b.frames.2.to_bits()), "{ctx}[{i}] frames");
				assert_eq!(a.rate, b.rate, "{ctx}[{i}] rate");
				assert_eq!(a.stream, b.stream, "{ctx}[{i}] stream");
			}
		};

		let mut cache = LiveParticleSimCache::default();
		let mut emitters = Vec::new();
		for shape in 0..4u32 {
			for fb_mode in 0..4u32 {
				let locked = (shape + fb_mode) % 2 == 1;
				let mut e = ParticleEmitter {
					path: format!("Workspace.E_{shape}_{fb_mode}"),
					seed: 100 + shape as u64 * 17 + fb_mode as u64,
					shape,
					shape_in_out: (shape + fb_mode) % 3,
					shape_style: fb_mode % 2,
					shape_partial: if shape == 2 { 0.35 } else { 0.75 },
					lifetime: (0.4, 1.2),
					speed: (2.0, 9.0),
					spread_angle: glam::Vec2::new(if shape % 2 == 0 { 35.0 } else { 0.0 }, 25.0),
					acceleration: Vec3::new(0.5, -9.8, 0.25),
					drag: if fb_mode % 2 == 0 { 0.0 } else { 4.5 },
					wind: Vec3::new(3.0, 0.0, -1.5),
					locked_to_part: locked,
					rotation: (-45.0, 45.0),
					rot_speed: (-90.0, 120.0),
					size_keys: vec![(0.0, 0.5, if shape == 1 { 0.2 } else { 0.0 }), (1.0, 2.0, 0.0)],
					squash: vec![(0.0, -0.3, if fb_mode == 2 { 0.1 } else { 0.0 }), (1.0, 0.4, 0.0)],
					transparency: vec![(0.0, 0.1, 0.0), (0.5, 0.4, if shape == 3 { 0.1 } else { 0.0 }), (1.0, 1.0, 0.0)],
					color: vec![(0.0, Vec3::new(1.0, 0.2, 0.1)), (1.0, Vec3::new(0.1, 0.5, 1.0))],
					flipbook_layout: 2,
					flipbook_mode: fb_mode,
					flipbook_framerate: (8.0, 24.0),
					flipbook_start_random: fb_mode % 2 == 1,
					flipbook_blend_frames: shape % 2 == 1,
					births: Some(Arc::new(VecDeque::new())),
					clocks: (0.0, 0.0),
					..emitter()
				};
				let mut q = VecDeque::new();
				// Include bursts (stream >= 1<<40) and rate spawns (including index >= 256 for Random flipbook rng draw)
				for b in 0..3u64 {
					q.push_back(Birth {
						born: 0.0,
						spawned: 0.0,
						cframe: glam::Affine3A::from_rotation_translation(Quat::from_rotation_y(0.2 * b as f32), Vec3::new(b as f32, 1.0, 0.0)),
						velocity: Vec3::ZERO,
						size: Vec3::new(2.0, 3.0, 4.0),
						follow: None,
						stream: (1 << 40) + b,
						index: 255 + b,
					});
				}
				for r in 1..=6u64 {
					q.push_back(Birth {
						born: r as f32 * 0.05,
						spawned: r as f32 * 0.05,
						cframe: glam::Affine3A::from_translation(Vec3::new(0.0, r as f32 * 0.1, 0.0)),
						velocity: Vec3::ZERO,
						size: Vec3::new(1.5, 2.5, 3.5),
						follow: None,
						stream: r,
						index: 254 + r,
					});
				}
				e.births = Some(Arc::new(q));
				emitters.push(e);
			}
		}

		for step in 1..=12usize {
			let t = step as f32 * 0.1;
			for (ei, e) in emitters.iter_mut().enumerate() {
				e.clocks = (t, t);
				e.cframe = glam::Affine3A::from_rotation_translation(Quat::from_rotation_z(t * 0.3), Vec3::new(t, 2.0, -t * 0.5));
				let q = Arc::make_mut(e.births.as_mut().unwrap());
				// Pop an old rate birth on even steps and push a new one every step
				if step.is_multiple_of(2)
					&& let Some(pos) = q.iter().position(|b| b.stream < (1 << 40))
				{
					q.remove(pos);
				}
				let next_stream = 6 + step as u64;
				q.push_back(Birth {
					born: t - 0.01,
					spawned: t - 0.01,
					cframe: e.cframe,
					velocity: Vec3::ZERO,
					size: Vec3::new(2.0, 2.0, 2.0),
					follow: None,
					stream: next_stream,
					index: 254 + next_stream,
				});
				// Mutate a birth's cframe in place on step 5 and an emitter property on step 8
				if step == 5 && let Some(first) = q.front_mut() {
					first.cframe = glam::Affine3A::from_translation(Vec3::new(9.0, 1.0, -2.0));
				}
				if step == 8 && ei % 3 == 0 {
					e.drag += 1.0;
				}
			}
			let cached = cache.simulate_filtered(&emitters, |_, _| true);
			for (ei, (got, e)) in cached.iter().zip(&emitters).enumerate() {
				let want = simulate(e);
				assert_particles_bits_eq(got, &want, &format!("step {step} emitter {ei}"));
			}
		}
	}

	/// A layer lies over its quad as Studio 0.749's beta lays it: once over the quad at Size 1, scaled about the middle
	/// (DetailSize 0.5 tiles it twice), turned clockwise on screen (DetailRotation 90 shows the texture's bottom left at
	/// the top left), squashed as a particle is (1: half as wide, twice as tall) and scrolled left and up for positive
	/// speeds (crate::scene::particles::Layers)
	#[test]
	fn layers_lie_over_the_quad_as_studio_lays_them() {
		let at = |size: f32, squash: f32, turn: f32, scroll: [f32; 2], point: [f32; 2]| {
			let (linear, middle) = LayerPose { size, squash, turn, scroll: scroll.into() }.mapping();
			linear * glam::Vec2::from(point) + middle
		};
		let near = |a: glam::Vec2, b: [f32; 2]| assert!(a.distance(b.into()) < 1e-5, "{a} where {b:?}");
		near(at(1.0, 0.0, 0.0, [0.0, 0.0], [-0.5, -0.5]), [0.0, 0.0]);
		near(at(1.0, 0.0, 0.0, [0.0, 0.0], [0.5, 0.5]), [1.0, 1.0]);
		near(at(0.5, 0.0, 0.0, [0.0, 0.0], [-0.25, -0.25]), [0.0, 0.0]);
		near(at(2.0, 0.0, 0.0, [0.0, 0.0], [-0.5, -0.5]), [0.25, 0.25]);
		near(at(1.0, 0.0, 90.0, [0.0, 0.0], [-0.25, -0.25]), [0.25, 0.75]);
		near(at(1.0, 1.0, 0.0, [0.0, 0.0], [-0.25, -0.25]), [0.0, 0.375]);
		near(at(1.0, -1.0, 0.0, [0.0, 0.0], [-0.25, -0.25]), [0.375, 0.0]);
		near(at(1.0, 0.0, 0.0, [0.25, -0.5], [0.0, 0.0]), [0.75, 0.0]);
		// a texture's vector turns with its layer: right becomes down at 90 degrees clockwise
		let turned = LayerPose { turn: 90.0, ..Default::default() }.turned() * glam::Vec2::X;
		assert!(turned.distance(glam::Vec2::Y) < 1e-6, "{turned}");
	}

	/// A particle's layers keep upright as its quad turns: at Rotation 90 (counterclockwise) the frame's top left lies
	/// at the layers' bottom left, and a warp's right moves the frame's read down the frame. A full warp moves the
	/// frame's read 0.1 of it, squashed or not, and a detail's at Size 0.5 twice as far in the detail's texture.
	#[test]
	fn quad_layers_keep_upright_as_the_quad_turns() {
		let upright = LayerPose { size: 1.0, ..Default::default() };
		let layers = |detail: LayerPose| ParticleLayers { detail: Some(detail), warp: Some(upright), base_warp: 1.0, detail_warp: 1.0, erosion: 0.0 };
		let near = |a: &[f32], b: &[f32]| assert!(a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-5), "{a:?} where {b:?}");
		// corners top left, top right, bottom left, bottom right, as the frame reads them
		let corners = |points: [[f32; 2]; 4]| points.map(|[x, y]| Vec3::new(x, y, 0.0));
		let axes = (Vec3::X, Vec3::Y);

		let square = corners([[-1.0, 1.0], [1.0, 1.0], [-1.0, -1.0], [1.0, -1.0]]);
		let quad = quad_layers(&layers(upright), &square, Vec3::ZERO, axes, (2.0, 2.0), [1.0, 1.0]);
		near(&quad.vertex(square[0], 0.0, 0.0).layer_uv[..2], &[0.0, 0.0]);
		near(&quad.warp_base, &[0.1, 0.0, 0.0, 0.1]);

		// the frame's right along the screen's up, its down along the screen's right
		let turned = corners([[-1.0, -1.0], [-1.0, 1.0], [1.0, -1.0], [1.0, 1.0]]);
		let quad = quad_layers(&layers(upright), &turned, Vec3::ZERO, axes, (2.0, 2.0), [1.0, 1.0]);
		near(&quad.vertex(turned[0], 0.0, 0.0).layer_uv[..2], &[0.0, 1.0]);
		near(&quad.warp_base, &[0.0, 0.1, -0.1, 0.0]);

		// Squash 1: half as wide, twice as tall
		let squashed = corners([[-0.5, 2.0], [0.5, 2.0], [-0.5, -2.0], [0.5, -2.0]]);
		let quad = quad_layers(&layers(LayerPose { size: 0.5, ..upright }), &squashed, Vec3::ZERO, axes, (1.0, 4.0), [1.0, 1.0]);
		near(&quad.vertex(squashed[0], 0.0, 0.0).layer_uv[..2], &[-0.5, -0.5]);
		near(&quad.warp_base, &[0.1, 0.0, 0.0, 0.1]);
		near(&quad.warp_detail, &[0.2, 0.0, 0.0, 0.2]);
	}

	/// A particle's layers turn by Rotation + RotSpeed · age and scroll by their speeds' integral over its age, and its
	/// strengths and AlphaErosion are its sequences at its life (particle-layers' detail-turn, DetailRotation 90 and
	/// DetailRotSpeed 45 a second at ages 0 and 2: 0.88 / 0.87 → 1.00 / 0.95; at age 0 it lies at its Rotation, where
	/// a turn by the life left, as a particle's own RotSpeed counts, would add 45 · 10)
	#[test]
	fn a_particles_layers_turn_and_scroll_by_its_age() {
		use crate::scene::particles::{Layer, Layers};
		let constant = |value: f32| vec![(0.0, value, 0.0), (1.0, value, 0.0)];
		let detail = Layer { texture: "rbxassetid://1".into(), size: constant(1.0), squash: constant(0.0), scroll_x: constant(0.1), scroll_y: vec![(0.0, 0.0, 0.0), (0.4, -0.4, 0.0), (1.0, -0.4, 0.0)], rotation: (10.0, 10.0), rot_speed: (90.0, 90.0) };
		let warp = Layer { texture: "rbxassetid://2".into(), rotation: (0.0, 0.0), rot_speed: (0.0, 0.0), ..detail.clone() };
		let layers = Layers { detail: Some(detail), warp: Some(warp), base_warp: constant(1.0), detail_warp: constant(0.5), erosion: vec![(0.0, 0.0, 0.0), (1.0, 1.0, 0.0)] };
		let layered = ParticleEmitter { bursts: vec![(2.0, 1)], layers: Some(Box::new(layers.clone())), ..emitter() };
		let particle = simulate(&layered)[0];
		let drawn = particle_layers(&layered, &layers, &particle, LayersLoaded { detail: true, warp: true });
		let pose = drawn.detail.expect("its detail");
		assert!((pose.turn - 190.0).abs() < 1e-3, "{}", pose.turn);
		// 0.1 a second for 2 s; Y ramps to -0.4 over 4 s of its 10 s life, so its first 2 s average -0.1
		assert!((pose.scroll - glam::Vec2::new(0.2, -0.2)).length() < 1e-4, "{}", pose.scroll);
		assert!(drawn.warp.is_some_and(|warp| warp.turn == 0.0), "{drawn:?}");
		assert!((drawn.detail_warp - 0.5).abs() < 1e-6 && (drawn.erosion - 0.2).abs() < 1e-3, "{drawn:?}");
		// a layer that did not load is left out, the rest kept
		let without = particle_layers(&layered, &layers, &particle, LayersLoaded { detail: false, warp: true });
		assert!(without.detail.is_none() && without.warp.is_some() && (without.erosion - drawn.erosion).abs() < 1e-6, "{without:?}");
		let without = particle_layers(&layered, &layers, &particle, LayersLoaded { detail: true, warp: false });
		assert!(without.warp.is_none() && without.detail.is_some(), "{without:?}");
		// the rest of the particle is drawn as without layers
		let plain = simulate(&ParticleEmitter { bursts: vec![(2.0, 1)], ..emitter() })[0];
		assert_eq!((plain.position, plain.size, plain.rotation, plain.opacity), (particle.position, particle.size, particle.rotation, particle.opacity));
	}

	/// A particle's layers read their sequences at the life its own sequences are read at, its Lifetime drawn again as
	/// the particle drew it: AlphaErosion and Transparency on one ramp erode a particle as much as it has faded, for a
	/// ranged Lifetime and particles from Rate and a burst
	#[test]
	fn a_particles_layers_read_its_own_life() {
		use crate::scene::particles::Layers;
		let ramp = vec![(0.0, 0.0, 0.0), (1.0, 1.0, 0.0)];
		let none = vec![(0.0, 0.0, 0.0), (1.0, 0.0, 0.0)];
		let layers = Layers { detail: None, warp: None, base_warp: none.clone(), detail_warp: none, erosion: ramp.clone() };
		let emitter = ParticleEmitter { lifetime: (1.0, 20.0), rate: 2.0, bursts: vec![(3.0, 16)], transparency: ramp, layers: Some(Box::new(layers.clone())), ..emitter() };
		let particles = simulate(&emitter);
		assert!(particles.iter().filter(|particle| particle.rate).count() > 8 && particles.iter().filter(|particle| !particle.rate).count() > 8, "{}", particles.len());
		for particle in &particles {
			let erosion = particle_layers(&emitter, &layers, particle, LayersLoaded { detail: true, warp: true }).erosion;
			// the particle's opacity is cut down to whole 255ths
			let faded = 1.0 - particle.opacity;
			assert!(erosion <= faded + 1e-4 && faded - erosion <= 1.0 / 255.0 + 1e-4, "age {}: eroded {erosion}, faded {faded}", particle.age);
		}
	}

	/// Particles with layers draw by the rules `particle-layers` measures (crate::scene::particles::Layers), each case
	/// one particle of a small texture made here: a detail lies over the texture by its own alpha (a red, green, blue and
	/// white quartered detail at DetailRotation 90 shows blue at the top left, at DetailSize 0.5 red a quarter in from
	/// the top left and white an eighth in; an orange texture under an opaque white detail draws white, under a
	/// half-clear one half way to white), unless it cannot be loaded (the orange kept); AlphaErosion 0.5 takes a texel's
	/// alpha 0.4 to nothing and 0.8 to what 0.6 shows uneroded; a full red warp moves a bar in the middle of the texture
	/// 0.1 of the quad to the left, and in a Grid2x2 sheet 0.1 of the frame, its reads kept to the frame (a red frame
	/// beside a green one stays red); a detail under a ZOffset draws the same through the effects' occlusion gate, and
	/// one wholly behind a plate is culled by it; a plain particle drawn after layered ones draws as plain
	#[test]
	fn particles_draw_their_detail_warp_and_erosion() {
		use crate::scene::build::{ModelBuilder, PartSpec};
		use rbx_dom_weak::InstanceBuilder;
		use rbx_dom_weak::types::{Content, ContentId, Enum, NumberRange, NumberSequence, NumberSequenceKeypoint};

		let state = std::env::temp_dir().join(format!("r-object-particle-layers-test-{}", std::process::id()));
		std::fs::create_dir_all(&state).unwrap();
		let image = |name: &str, width: u32, height: u32, texel: &dyn Fn(u32, u32) -> [u8; 4]| {
			let path = state.join(name);
			let pixels: Vec<u8> = (0..height).flat_map(|y| (0..width).flat_map(move |x| texel(x, y))).collect();
			crate::output::write_png(&path, width, height, &pixels, false).unwrap();
			format!("file:///{}", path.display().to_string().replace('\\', "/"))
		};
		let white = image("white.png", 8, 8, &|_, _| [255; 4]);
		let quarters = image("quarters.png", 8, 8, &|x, y| match (x < 4, y < 4) {
			(true, true) => [255, 0, 0, 255],
			(false, true) => [0, 255, 0, 255],
			(true, false) => [0, 0, 255, 255],
			(false, false) => [255; 4],
		});
		// alpha 0, 0.2, 0.4, 0.6, 0.8, 1 by column
		let steps = image("steps.png", 6, 1, &|x, _| [255, 255, 255, (x * 51) as u8]);
		// opaque columns 7 and 8 of 16
		let bar = image("bar.png", 16, 16, &|x, _| if (7..9).contains(&x) { [255; 4] } else { [255, 255, 255, 0] });
		// a full red warp, and an orange texture
		let right = image("right.png", 4, 4, &|_, _| [255, 128, 0, 255]);
		// white at half alpha
		let half = image("half.png", 8, 8, &|_, _| [255, 255, 255, 128]);
		// a Grid2x2 sheet: a red frame (the first), green beside it, blue and white below
		let sheet = image("sheet.png", 16, 16, &|x, y| match (x < 8, y < 8) {
			(true, true) => [255, 0, 0, 255],
			(false, true) => [0, 255, 0, 255],
			(true, false) => [0, 0, 255, 255],
			(false, false) => [255; 4],
		});
		let absent = format!("file:///{}", state.join("absent.png").display().to_string().replace('\\', "/"));
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(&state) });
		let renderer = super::super::Renderer::new(crate::render::test_gpu(), assets).expect("a renderer");
		let constant = |value: f32| NumberSequence { keypoints: vec![NumberSequenceKeypoint::new(0.0, value, 0.0), NumberSequenceKeypoint::new(1.0, value, 0.0)] };
		let mut model = ModelBuilder::new("Layers");
		// each case's texture and layer properties, at x = 6 studs apart (a property left out reads as a new emitter has
		// it: sizes and strengths 1; the warps here are uniform, so their size is moot)
		let cases: Vec<(&str, Vec<(&str, rbx_dom_weak::types::Variant)>)> = vec![
			(&white, vec![("DetailEnabled", true.into()), ("DetailContent", Content::from_uri(quarters.as_str()).into()), ("DetailRotation", NumberRange::new(90.0, 90.0).into())]),
			(&white, vec![("DetailEnabled", true.into()), ("DetailContent", Content::from_uri(quarters.as_str()).into()), ("DetailSize", constant(0.5).into())]),
			(&steps, vec![("AlphaErosion", constant(0.5).into())]),
			(&steps, vec![]),
			(&bar, vec![("WarpEnabled", true.into()), ("WarpContent", Content::from_uri(right.as_str()).into())]),
			(&right, vec![("DetailEnabled", true.into()), ("DetailContent", Content::from_uri(white.as_str()).into())]),
			(&right, vec![("DetailEnabled", true.into()), ("DetailContent", Content::from_uri(absent.as_str()).into())]),
			// Grid2x2, OneShot: its first frame at age 0
			(&sheet, vec![("FlipbookLayout", Enum::from_u32(1).into()), ("FlipbookMode", Enum::from_u32(1).into()), ("WarpEnabled", true.into()), ("WarpContent", Content::from_uri(right.as_str()).into())]),
			(&right, vec![("DetailEnabled", true.into()), ("DetailContent", Content::from_uri(half.as_str()).into())]),
			// the first case under a ZOffset, which draws through the effects' occlusion gate where the GPU has one
			(&white, vec![("DetailEnabled", true.into()), ("DetailContent", Content::from_uri(quarters.as_str()).into()), ("DetailRotation", NumberRange::new(90.0, 90.0).into()), ("ZOffset", 1.0f32.into())]),
			// a plain particle drawn after layered ones (4 to 8) that come after a plain one (3): the cases tie in depth, so
			// they draw in this order, the ZOffsets of cases 9 and 11 putting them after it
			(&white, vec![]),
			// a small layered particle under ZOffset 4 a stud behind a plate (below): the gate culls it, where drawn it
			// would be pulled over the plate
			(&white, vec![("DetailEnabled", true.into()), ("DetailContent", Content::from_uri(white.as_str()).into()), ("Size", constant(0.5).into()), ("ZOffset", 4.0f32.into())]),
		];
		let mut centers: Vec<Vec3> = (0..cases.len()).map(|index| Vec3::new((index as f32 - (cases.len() - 1) as f32 / 2.0) * 6.0, 0.0, 0.0)).collect();
		centers[11].z = -1.0;
		// the plate covers the particle's culling box (its place ± its size) as the camera sees it, off the view's axis;
		// the anchors draw nothing, and the GPU-driven path, which runs the effects' gate, needs a part to draw
		model.part(&PartSpec { name: "Plate".into(), cframe: glam::Affine3A::from_translation(Vec3::new(32.0, 0.0, 0.0)), size: Vec3::new(5.0, 5.0, 0.2), color: [0, 255, 255], material: 288, ..Default::default() });
		for ((texture, set), center) in cases.iter().zip(&centers) {
			// a speck of a part, so its particle starts where it stands
			let anchor = model.part(&PartSpec { name: "Anchor".into(), cframe: glam::Affine3A::from_translation(*center), size: Vec3::splat(0.01), transparency: 1.0, cast_shadow: false, ..Default::default() });
			let mut emitter = InstanceBuilder::new("ParticleEmitter")
				.with_property("Texture", ContentId::from(*texture))
				.with_property("Size", constant(2.0))
				.with_property("Speed", NumberRange::new(0.0, 0.0))
				.with_property("Rate", 0.0f32);
			for (name, value) in set {
				emitter = emitter.with_property(*name, value.clone());
			}
			model.child(anchor, emitter);
		}
		let mut scene = crate::scene::extract::extract(&model.into_document());
		for emitter in &mut scene.particles {
			emitter.bursts = vec![(0.0, 1)];
		}
		scene.environment = crate::scene::Environment { brightness: 0.0, ambient: Vec3::ZERO, outdoor_ambient: Vec3::ZERO, environment_diffuse_scale: 0.0, environment_specular_scale: 0.0, ..Default::default() };
		// 15 pixels a stud
		let spec = super::super::CameraSpec::LookAt { eye: [0.0, 0.0, 30.0], target: [0.0; 3], fov: 30.0 };
		let (width, height) = (1100u32, 240u32);
		let project = spec.place(None, width, height).view_projection(width as f32 / height as f32);
		let view = super::super::ViewRequest { width, height, camera: spec, background: super::super::Background::Color([0.0; 3]), bloom: false, ..Default::default() };
		let (images, stats) = renderer.render(&scene, &[view]).unwrap();
		assert!(stats.missing.iter().any(|reason| reason.contains("absent.png") && reason.ends_with("(its layer is not drawn)")), "the detail that cannot be loaded is reported: {:?}", stats.missing);
		// the pixel at a point of a case's 4-stud quad, 0..1 across and down it
		let read = |case: usize, u: f32, v: f32| {
			let at = centers[case] + Vec3::new((u - 0.5) * 4.0, (0.5 - v) * 4.0, 0.0);
			let clip = project * at.extend(1.0);
			let (x, y) = (((clip.x / clip.w * 0.5 + 0.5) * width as f32) as usize, ((0.5 - clip.y / clip.w * 0.5) * height as f32) as usize);
			let index = (y * width as usize + x) * 4;
			[images[0].rgba[index], images[0].rgba[index + 1], images[0].rgba[index + 2]]
		};
		let blue = read(0, 0.25, 0.25);
		assert!(blue[2] > 100 && blue[0] < 20 && blue[1] < 20, "DetailRotation 90's top left: {blue:?}");
		let red = read(1, 0.375, 0.375);
		assert!(red[0] > 100 && red[1] < 20 && red[2] < 20, "DetailSize 0.5 a quarter in: {red:?}");
		let tiled = read(1, 0.125, 0.125);
		assert!(tiled.iter().all(|&channel| channel > 100), "DetailSize 0.5 an eighth in: {tiled:?}");
		// the 0.4 and 0.8 columns' middles, eroded, against the 0.6 column's uneroded
		assert_eq!(read(2, 2.5 / 6.0, 0.5), [0, 0, 0], "alpha 0.4 eroded by 0.5");
		let (eroded, plain) = (read(2, 4.5 / 6.0, 0.5)[0], read(3, 3.5 / 6.0, 0.5)[0]);
		// (erosion doubles the alpha's slope across the column, so half a pixel off its middle reads a few levels apart)
		assert!(plain > 50 && eroded.abs_diff(plain) <= 5, "alpha 0.8 eroded by 0.5 reads {eroded}, alpha 0.6 {plain}");
		assert!(read(4, 0.4, 0.5)[0] > 100 && read(4, 0.53, 0.5)[0] < 20, "the bar warped left: {:?} at 0.4, {:?} at 0.53", read(4, 0.4, 0.5), read(4, 0.53, 0.5));
		let whitened = read(5, 0.5, 0.5);
		assert!(whitened[2] > 100 && whitened[0].abs_diff(whitened[2]) <= 2, "an orange texture under a white detail: {whitened:?}");
		let kept = read(6, 0.5, 0.5);
		assert!(kept[0] > 100 && kept[2] < 20, "an orange texture under a detail that cannot be loaded: {kept:?}");
		// 0.85 across the frame reads 0.95 of it (0.1 of the frame, not of the sheet); 0.97 would read 1.07, past the
		// frame, and reads its edge, at most half the green beside it
		let inside = read(7, 0.85, 0.5);
		assert!(inside[0] > 100 && inside[1] < 20, "a warp moves 0.1 of the frame: {inside:?}");
		let edge = read(7, 0.97, 0.5);
		assert!(edge[0] > 100, "a warp past the frame reads its edge: {edge:?}");
		// half a white detail over orange: half way to white, where taking the colour's place would draw it white
		let over = read(8, 0.5, 0.5);
		assert!(over[0] > 200 && over[2] > 40 && over[2] < 220, "an orange texture under a half-clear white detail: {over:?}");
		let offset = read(9, 0.25, 0.25);
		assert!(offset[2] > 100 && offset[0] < 20 && offset[1] < 20, "DetailRotation 90's top left under a ZOffset: {offset:?}");
		let after = read(10, 0.5, 0.5);
		assert!(after.iter().all(|&channel| channel > 200), "a plain particle after layered ones: {after:?}");
		let plate = read(11, 0.5, 0.5);
		assert!(plate[0] < 20 && plate[1] > 100 && plate[2] > 100, "a layered particle under ZOffset 4 behind a plate: {plate:?}");
		drop(renderer);
		let _ = std::fs::remove_dir_all(&state);
	}
}
