//! Legacy effects (notes/render.md "Legacy effects"): Fire, Smoke, Sparkles, Explosion and the
//! ForceField instance are Studio's built-in particle effects. Each becomes the ParticleEmitters
//! that draw it, with Studio's textures (`content/textures/particles`) and the measured rates,
//! sizes, motion and light, scaled by the instance's properties; the renderer simulates and draws
//! them as any emitter's.

use glam::{Affine3A, Vec2, Vec3};
use rbx_dom_weak::Instance;
use rbx_dom_weak::types::Ref;

use super::load::Document;
use super::particles::{NumberKeys, ParticleEmitter};
use super::props;

/// One particle system of a legacy effect at the effect's reference settings (Fire Size 5 and Heat
/// 9, Smoke Size 1 and RiseVelocity 1, ...); `read` scales it by the instance's properties.
#[derive(Clone, Debug, PartialEq)]
pub struct System {
	pub name: &'static str,
	pub texture: &'static str,
	/// Particles per second (0: only emitted, as an Explosion's).
	pub rate: f32,
	/// Particles an emit sends (an Explosion going off).
	pub count: u32,
	pub lifetime: (f32, f32),
	/// Studs per second along the emitter's up axis, spread within ±`spread` degrees.
	pub speed: (f32, f32),
	pub spread: f32,
	/// Spawn: a cube of this half-side about the emitter (0: its point), or a box of these half-sides
	/// (`spawn`, when not zero).
	pub radius: f32,
	pub spawn: Vec3,
	/// Studs the spawn sits along the emitter's up axis.
	pub offset: f32,
	/// Studs per second² along the emitter's up axis, and Drag.
	pub rise: f32,
	pub drag: f32,
	/// Half the quad's side (ParticleEmitter Size) over the particle's life: (time 0..1, size), and its
	/// Squash (negative: wider than tall).
	pub size: Vec<(f32, f32)>,
	pub squash: f32,
	/// The Size sequence runs over this many seconds of age instead of the particle's life (Fire).
	pub size_seconds: Option<f32>,
	/// Transparency over life.
	pub transparency: Vec<(f32, f32)>,
	/// Emitted light: Brightness (x = 1.935 · Brightness · colour² · texel²), LightEmission,
	/// LightInfluence.
	pub brightness: f32,
	pub light_emission: f32,
	pub light_influence: f32,
	/// Degrees, and degrees per second.
	pub rotation: (f32, f32),
	pub rot_speed: (f32, f32),
	/// Particles leave outwards, across the emitter's up axis (a ring), instead of along it, or in
	/// every direction (`sphere`).
	pub outwards: bool,
	pub sphere: bool,
	/// Colour over life (time 0..1, sRGB), times the effect's colour; none: the effect's colour.
	pub colors: Vec<(f32, Vec3)>,
	/// The share by which the texel's colour is mixed towards white (Fire's sparks).
	pub white_share: f32,
	/// Texels show above this alpha threshold, over this width (width 0: the alpha as is).
	pub alpha_ramp: (f32, f32),
	/// Blends in linear light in the legacy effects' layer (the Explosion, the ForceField's rings and
	/// stars); else in the √ space with the ParticleEmitters (Fire, Smoke, Sparkles and the ForceField's
	/// shield: a client's ring-coded flames, legacy-smoke-cover, legacy-sparkles-panel,
	/// legacy-forcefield-panel).
	pub linear: bool,
	/// The spin turns the texture within the quad, which stays upright.
	pub spin_texture: bool,
	/// Draws the particles of the system of this name (its random stream: the same births, places and
	/// turns), as Sparkles' white cores draw over their stars.
	pub stream: Option<&'static str>,
}

impl System {
	fn new(name: &'static str, texture: &'static str) -> Self {
		Self {
			name,
			texture,
			rate: 0.0,
			count: 0,
			lifetime: (1.0, 1.0),
			speed: (0.0, 0.0),
			spread: 0.0,
			radius: 0.0,
			spawn: Vec3::ZERO,
			offset: 0.0,
			rise: 0.0,
			drag: 0.0,
			size: vec![(0.0, 1.0), (1.0, 1.0)],
			squash: 0.0,
			size_seconds: None,
			transparency: vec![(0.0, 0.0), (1.0, 0.0)],
			brightness: 1.0,
			light_emission: 0.0,
			light_influence: 0.0,
			rotation: (0.0, 360.0),
			rot_speed: (0.0, 0.0),
			outwards: false,
			sphere: false,
			colors: Vec::new(),
			white_share: 0.0,
			alpha_ramp: (0.0, 0.0),
			linear: true,
			spin_texture: false,
			stream: None,
		}
	}
}

/// `R_OBJECT_TUNE_LEGACY="fire.flame.rate=50,..."` overrides a system's numbers (keys `<class>.<system>.
/// <field>`: rate, count, lifetime (both ends), lifetime0, lifetime1, speed, speed0, speed1, spread,
/// radius, spawnx, spawny, spawnz, offset, rise, drag, brightness, emission, influence, size (scales
/// every key), start and grow (a two-key size's first value and growth), squash, opacity (scales
/// every key's opacity), spin, white, threshold, width, linear); the calibration fits read
/// through it.
fn tune(class: &str, mut system: System) -> System {
	let Ok(list) = std::env::var("R_OBJECT_TUNE_LEGACY") else {
		return system;
	};
	let prefix = format!("{class}.{}.", system.name);
	for pair in list.split(',') {
		let Some((key, value)) = pair.split_once('=') else {
			continue;
		};
		let Some(field) = key.trim().strip_prefix(prefix.as_str()) else {
			continue;
		};
		let Ok(value) = value.trim().parse::<f32>() else {
			continue;
		};
		match field {
			"rate" => system.rate = value,
			"count" => system.count = value.max(0.0) as u32,
			"lifetime" => system.lifetime = (value, value),
			"lifetime0" => system.lifetime.0 = value,
			"lifetime1" => system.lifetime.1 = value,
			"speed" => system.speed = (value, value),
			"speed0" => system.speed.0 = value,
			"speed1" => system.speed.1 = value,
			"spread" => system.spread = value,
			"radius" => system.radius = value,
			"rise" => system.rise = value,
			"drag" => system.drag = value,
			"brightness" => system.brightness = value,
			"emission" => system.light_emission = value,
			"influence" => system.light_influence = value,
			"size" => system.size.iter_mut().for_each(|key| key.1 *= value),
			"opacity" => system.transparency.iter_mut().for_each(|key| key.1 = 1.0 - (1.0 - key.1) * value),
			"spin" => system.rot_speed = (-value, value),
			"white" => system.white_share = value,
			"threshold" => system.alpha_ramp.0 = value,
			"width" => system.alpha_ramp.1 = value,
			"linear" => system.linear = value > 0.5,
			"squash" => system.squash = value,
			"spawnx" => system.spawn.x = value,
			"spawny" => system.spawn.y = value,
			"spawnz" => system.spawn.z = value,
			"offset" => system.offset = value,
			"grow" => {
				let first = system.size.first().map_or(0.0, |key| key.1);
				system.size = vec![(0.0, first), (1.0, first + value)];
			}
			"start" => {
				let growth = system.size.last().map_or(0.0, |key| key.1) - system.size.first().map_or(0.0, |key| key.1);
				system.size = vec![(0.0, value), (1.0, value + growth)];
			}
			_ => {}
		}
	}
	system
}

/// Fire's systems at Size 5, Heat 9, as a Roblox client draws them (0.747 on its exact frame clock, its
/// own textures swapped for flat and ring-coded ones so each quad shows whole: notes/render.md "Legacy
/// effects"): one flame (fire_main.dds) and one spark (fire_sparks_main.dds) a
/// frame, both blending in the √ space as ParticleEmitters do, the spark after the flame. The flame, of
/// Color: its texel's stored colour times its alpha gives the light (31.2 (g a)² of Color² at 0 EV for
/// a white one; the texture's colour is not unpremultiplied), it covers 0.394 a in the √ space
/// (LightEmission 0.606); its life 0.95-1.5 s, its opacity up over the first 0.16 of it and down over
/// the last 0.25; it shrinks by its age, 0.645 Size across at birth less 0.46 Size a second, turning
/// at up to 70 degrees a second either way. The spark, of SecondaryColor, adds its light (7.8 at 0 EV for
/// a white texel) with its texel's colour mixed halfway towards white (its black texels give 0.24 of
/// white ones' light), its life 1.55-2.6 s, its opacity holding 0.89 from 0.58 of it, falling from
/// 0.69 to 0.27 at its end; 0.185 Size across less 0.061 Size a second, turning on its own. Both leave
/// from within 0.04 Size (the spark 0.06) of the emitter at 0.0894 Heat + 0.0069 Size² studs a second,
/// rising 0.28 Heat + 0.008 Size² a second² (`fire_motion`).
fn fire_systems() -> Vec<System> {
	// the flame's half side by age over 1.5 s (zero from 1.40 s), its opacity over its life
	let flame = System {
		rate: 60.0,
		lifetime: (0.95, 1.5),
		speed: (FIRE_SPEED, FIRE_SPEED),
		spread: 5.0,
		radius: 0.175,
		rise: FIRE_RISE,
		size: vec![(0.0, 1.6125), (0.9348, 0.0), (1.0, 0.0)],
		size_seconds: Some(1.5),
		transparency: vec![(0.0, 0.83), (0.075, 0.32), (0.125, 0.10), (0.175, 0.0), (0.725, 0.0), (0.775, 0.024), (0.825, 0.088), (0.875, 0.262), (0.925, 0.563), (0.975, 0.755), (1.0, 0.85)],
		brightness: 31.19 / crate::render::particles::PARTICLE_RADIANCE,
		light_emission: 0.606,
		rot_speed: (-70.0, 70.0),
		linear: false,
		..System::new("flame", "rbxasset://textures/particles/fire_main.dds")
	};
	// the spark's half side by age over 2.6 s; its colour cools a little at mid-life (red and green 0.82
	// and 0.87 of blue)
	let sparks = System {
		rate: 60.0,
		lifetime: (1.55, 2.6),
		speed: (0.8 * FIRE_SPEED, 0.8 * FIRE_SPEED),
		spread: 5.0,
		radius: 0.3,
		rise: 1.24 * FIRE_RISE,
		drag: 0.397,
		size: vec![(0.0, 0.4625), (1.0, 0.0681)],
		size_seconds: Some(2.6),
		transparency: vec![(0.0, 0.62), (0.075, 0.16), (0.125, 0.044), (0.175, 0.0), (0.3, 0.0), (0.375, 0.036), (0.475, 0.076), (0.575, 0.109), (0.675, 0.109), (0.725, 0.142), (0.775, 0.264), (0.825, 0.377), (0.875, 0.465), (0.925, 0.578), (0.975, 0.673), (1.0, 0.72)],
		colors: vec![(0.0, Vec3::ONE), (0.2, Vec3::ONE), (0.65, Vec3::new(0.82, 0.87, 1.0)), (1.0, Vec3::new(0.92, 0.93, 1.0))],
		brightness: 7.8 / crate::render::particles::PARTICLE_RADIANCE,
		light_emission: 1.0,
		white_share: 0.49,
		rot_speed: (-65.0, 65.0),
		linear: false,
		..System::new("sparks", "rbxasset://textures/particles/fire_sparks_main.dds")
	};
	vec![flame, sparks]
}

/// Fire's flames and sparks leave at this many studs a second and rise at this many a second² at Size 5
/// and Heat 9 (`fire_motion`).
const FIRE_SPEED: f32 = 0.0894 * 9.0 + 0.0069 * 25.0;
const FIRE_RISE: f32 = 0.28 * 9.0 + 0.008 * 25.0;

/// A Fire's speed and rise for its Size and Heat, as shares of the reference's (a Roblox client, single
/// particles at Size 2, 5 and 10 and Heat 9, 18 and 25: within 5 % of 0.0894 Heat + 0.0069 Size² studs a
/// second and 0.28 Heat + 0.008 Size² a second²).
fn fire_motion(size: f32, heat: f32) -> (f32, f32) {
	((0.0894 * heat + 0.0069 * size * size) / FIRE_SPEED, (0.28 * heat + 0.008 * size * size) / FIRE_RISE)
}

/// Sparkles' systems (legacy-sparkles-mean): stars thrown outwards from the emitter, mostly across its
/// up axis (from above the cloud is round, 2.1 studs of spread; from the front 1.4 tall, centred 1.5
/// studs up), slowing and rising, adding their light in the √ space as ParticleEmitters do
/// (legacy-sparkles-panel: over a panel as bright as a daytime sky Studio's add 2.0 to 2.4 times what
/// linear light would), their opacities the square roots of the linear fit's (a star's light goes as
/// its opacity squared), SparkleColor's (`sparkle_color`); and a small white core over each star that
/// does not take the colour (the same particles: `System::stream`). In a Roblox client (Sparkles of
/// SparkleColor white, (144, 25, 255), red and green 12 studs from the camera and legacy-sparkles-mean's
/// runs, 24 frames each): red and green ones keep 0.051-0.055 of white Sparkles' light in their other
/// channels, black ones show the whole field of stars as small white stars (35 a frame above 6 of 255
/// against white's 50, 5 % of the light, peaks 2 / 3 of white ones').
fn sparkles_systems() -> Vec<System> {
	// 36 a second (a client's frames show 50 stars above 6 of 255 at exposure -3 where 22 gave 30),
	// faster and rising more than first fitted (legacy-sparkles-mean from the front: the light's spread
	// 0.80-0.85 of Studio's and its centre 0.4 studs low, now 0.89-0.97 and within 0.13)
	let stars = System {
		rate: 36.0,
		lifetime: (1.0, 1.6),
		speed: (5.2, 9.2),
		spread: 30.0,
		rise: 10.5,
		drag: 1.5,
		outwards: true,
		size: vec![(0.0, 0.6), (0.3, 1.0), (1.0, 0.8)],
		transparency: vec![(0.0, 0.29), (0.2, 0.0), (0.8, 0.16), (1.0, 1.0)],
		brightness: 0.43,
		light_emission: 1.0,
		rot_speed: (-90.0, 90.0),
		linear: false,
		..System::new("stars", "rbxasset://textures/particles/sparkles_main.dds")
	};
	let cores = System { name: "cores", stream: Some("stars"), size: stars.size.iter().map(|&(time, size)| (time, size * 0.35)).collect(), brightness: 0.37, ..stars.clone() };
	vec![stars, cores]
}

/// The colour (sRGB) Sparkles' stars take from SparkleColor, times a warm tint (white ones read
/// 1 : 0.90 : 0.84 in a Roblox client, their white cores neutral).
fn sparkle_color(color: Vec3) -> Vec3 {
	color * Vec3::new(1.0, 0.947, 0.912)
}

/// Smoke's puffs at RiseVelocity 1 for `size` and `opacity`: white (Color tints them), lit, blending
/// as ParticleEmitters do (legacy-smoke-cover: the √-space blend, inverted per pixel, gives the same
/// coverage for white puffs over a dark wall and black ones over a lit panel; in linear light a black
/// puff would hide 1.9 stud² where it hides 16). In a Roblox client (0.747 on its exact frame clock,
/// smoke_main.dds swapped for a ring-coded texture, three emitters at RiseVelocity 0, 1, 5 and 10 and Size
/// 1 and 5 followed puff by puff): a puff leaves at about RiseVelocity studs a second (0.9-1.0 of it)
/// spread about the emitter's up axis (sideways up to 0.4 of its rise at RiseVelocity 5, 0.69 at 10: the
/// plume's width) with no rise, turning at up to 10 degrees a second; its spread and slowing are fitted
/// to the client's steady plumes (solid puffs at RiseVelocity 1 and 5, 8 frames 8 s in: 20 degrees,
/// Drag 0.2 and 0.95 RiseVelocity give their light 1.04 and 0.99, width 1.01 and 0.96, centre within
/// 3 and 8 px of 1280 x 720; with r-object's former still puffs rising by Drag 0.79 and 0.86, and 35 degrees
/// without slowing 1.06 and 1.31 as wide, a stud too high); single puffs at RiseVelocity 1 slow less
/// than that Drag gives (0.95 studs a second for 4 s);
/// it starts 2 Size - 0.64 studs across and grows 4.1 studs a second, a little less as it ages (0.05 t²),
/// whatever its Size and RiseVelocity; its texel's colour times its alpha gives its light, its cover
/// Opacity times its alpha. Its coverage over life (legacy-smoke-single): 0.52 of its peak at 0.145
/// s, 0.88 at 0.445 s and all of it from 0.85 to 3.35 s, then fading linearly to none at 5.3 s (0.78,
/// 0.51 and 0.24 at 3.85, 4.35 and 4.85 s; the client's ring texture 0.43 at 0.12 s, 0.77 at 3.9 s).
/// Seven a second (legacy-smoke-late: the cover built up over 2 to 6 s within 5 %).
fn smoke_system(size: f32, opacity: f32) -> System {
	let alpha = (1.04 * opacity).min(1.0);
	let fade = |share: f32| 1.0 - alpha * share;
	// half its side over its 5.3 s: Size - 0.32 + 2.05 t - 0.025 t² (Size 1: 1.36 studs across at birth)
	let start = (size - 0.32).max(0.5 * size);
	let grown = |u: f32| start + 2.05 * 5.3 * u - 0.025 * 5.3 * 5.3 * u * u;
	System {
		rate: 7.0,
		lifetime: (5.3, 5.3),
		speed: (0.95, 0.95),
		spread: 20.0,
		drag: 0.2,
		size: [0.0, 0.25, 0.5, 0.75, 1.0].iter().map(|&u| (u, grown(u))).collect(),
		transparency: vec![(0.0, 1.0), (0.0274, fade(0.61)), (0.084, fade(0.91)), (0.1594, fade(1.0)), (0.649, fade(1.0)), (1.0, 1.0)],
		rot_speed: (-10.0, 10.0),
		light_influence: 1.0,
		linear: false,
		..System::new("puffs", "rbxasset://textures/particles/smoke_main.dds")
	}
}

/// The ForceField's systems (legacy-forcefield-mean, Studio's mean over 24 frames of a shield around
/// an invisible Torso, from the front and above): the shield, forcefield_glow_main's rim-lit blue
/// disc, its colour its light (the rim's G / B 0.25 is the texture's own; its alpha, under 0.06,
/// only marks the disc), steady (2 % frame to frame), as two sprites (the mean rim: 0.40 at 3.2 studs
/// from the centre, none past 4.7; the outer 5.1 studs, the inner 4.4); spinning rings
/// (forcefield_vortex_main, its light at 0.8 of the quad: flattened 4 : 1, wider than tall from
/// every side, their light gathering at the ends 2.3 studs out), white above the middle and pink
/// under it (what the mean adds over the shield: red, green and blue 1 : 0.87 : 1.1 in the upper
/// half, 1 : 0.48 : 0.47 in the lower); and warm stars rising out of the rings (1 : 0.83 : 0.57).
/// Their colours: FORCEFIELD_COLORS.
fn forcefield_systems() -> Vec<System> {
	// its light added in the √ space over the disc its alpha marks (legacy-forcefield-panel: over a
	// panel as bright as a daytime sky the shield adds 3 times what linear light gives)
	let glow = |name: &'static str, size: f32, brightness: f32| System {
		rate: 10.0,
		lifetime: (0.1, 0.1),
		size: vec![(0.0, size), (1.0, size)],
		brightness,
		light_emission: 1.0,
		alpha_ramp: (0.003, 0.002),
		linear: false,
		..System::new(name, "rbxasset://textures/particles/forcefield_glow_main.dds")
	};
	let rings = |name: &'static str, offset: f32| System {
		rate: 10.0,
		lifetime: (1.0, 1.4),
		spawn: Vec3::new(0.15, 0.35, 0.15),
		offset,
		size: vec![(0.0, 1.44), (1.0, 1.44)],
		squash: -1.0,
		transparency: vec![(0.0, 0.0), (0.6, 0.0), (0.85, 1.0), (1.0, 1.0)],
		brightness: 0.18,
		light_emission: 1.0,
		rot_speed: (-180.0, 180.0),
		spin_texture: true,
		..System::new(name, "rbxasset://textures/particles/forcefield_vortex_main.dds")
	};
	let stars = System {
		rate: 8.0,
		lifetime: (1.5, 2.0),
		// from inside the rings (over a character, only those above it show)
		spawn: Vec3::new(0.5, 0.5, 0.5),
		speed: (1.0, 2.0),
		spread: 10.0,
		size: vec![(0.0, 0.2), (1.0, 0.2)],
		transparency: vec![(0.0, 0.3), (0.7, 0.3), (1.0, 1.0)],
		brightness: 1.5,
		light_emission: 1.0,
		..System::new("stars", "rbxasset://textures/particles/sparkles_main.dds")
	};
	vec![glow("glow", 5.1, 0.29), glow("inner", 4.4, 0.12), rings("rings", 0.2), rings("pink", -0.5), stars]
}

/// The colours of `forcefield_systems` (sRGB: the square roots of the measured light's ratios).
const FORCEFIELD_COLORS: [Vec3; 5] = [Vec3::ONE, Vec3::ONE, Vec3::new(0.96, 0.9, 1.0), Vec3::new(1.0, 0.69, 0.68), Vec3::new(1.0, 0.91, 0.75)];

/// An Explosion's systems (whatever its BlastRadius), all sent at once when it goes off
/// (legacy-explosion-live: three explosions' frames at 0.02 to 0.6 s at exposure -3, as they play:
/// frozen with TimeScale 0, Studio draws more than there was, legacy-explosion-ages). A fireball
/// (explosion01_core_main, its colour straight: the centre 26.6 : 6.9 : 2.0 red, green and blue at
/// 0.02 s, its edge 3.2 studs out, 4.6 at 0.155 s and fading), a hollow orange shell after it (its
/// light in a ring 3 to 5 studs out from 0.2 s, peaking 5.7 red, gone by 0.6 s), a bluish halo
/// (0.54 : 0.84 : 1 at 5 studs, out to 10, gone by 0.15 s), debris thrown out in every direction
/// (on screen 4, 7 and 11 studs out at 0.067, 0.155 and 0.3 s: 80 to 110 studs a second slowed by
/// Drag 7.2) and a faint ring rushing out (11 studs at 0.155 s, 14 at 0.2 s).
fn explosion_systems() -> Vec<System> {
	let opacity = |keys: &[(f32, f32)]| keys.iter().map(|&(time, value)| (time, 1.0 - value)).collect::<Vec<_>>();
	// texels under 0.01 alpha drop out (the textures keep 0.001 to 0.004 out to their corners, which at
	// these brightnesses would show each quad's edge; Studio's show none)
	let cutoff = (0.01, 0.99);
	// four overlapping (the centre flat at 0.155 s), drawn over the rest (its dark rim hides the halo)
	let core = System {
		count: 4,
		lifetime: (0.55, 0.55),
		radius: 0.8,
		size: vec![(0.0, 5.0), (0.042, 5.3), (0.12, 6.7), (0.18, 7.8), (0.28, 10.0), (0.55, 11.0), (1.0, 12.0)],
		// the four sprites' cover 1 - (1 - 0.655 o)^4 through the centre's light: 0.97, 0.76, 0.27, 0.12,
		// 0.034 and 0.007 of the first at 0.067, 0.1, 0.155, 0.2, 0.3 and 0.5 s
		transparency: opacity(&[(0.0, 1.0), (0.042, 1.0), (0.12, 0.83), (0.18, 0.45), (0.28, 0.113), (0.36, 0.047), (0.45, 0.025), (0.55, 0.013), (0.73, 0.008), (0.91, 0.003), (1.0, 0.0)]),
		brightness: 21.0,
		alpha_ramp: cutoff,
		..System::new("core", "rbxasset://textures/particles/explosion01_core_main.dds")
	};
	let shell = System {
		count: 1,
		lifetime: (0.65, 0.65),
		size: vec![(0.0, 6.0), (0.31, 8.5), (0.38, 9.6), (0.46, 10.5), (0.62, 11.2), (0.77, 12.5), (1.0, 13.0)],
		transparency: opacity(&[(0.0, 0.0), (0.23, 0.3), (0.31, 1.0), (0.38, 0.6), (0.46, 0.65), (0.62, 0.19), (0.77, 0.06), (0.92, 0.02), (1.0, 0.0)]),
		brightness: 12.9,
		light_emission: 1.0,
		alpha_ramp: cutoff,
		..System::new("shell", "rbxasset://textures/particles/explosion01_shockwave_main.dds")
	};
	let halo = System {
		count: 1,
		lifetime: (0.15, 0.15),
		size: vec![(0.0, 15.0), (1.0, 20.6)],
		transparency: opacity(&[(0.0, 1.0), (0.45, 0.8), (0.67, 0.4), (1.0, 0.0)]),
		brightness: 3.75,
		light_emission: 1.0,
		alpha_ramp: cutoff,
		..System::new("halo", "rbxasset://textures/particles/explosion01_implosion_main.dds")
	};
	let debris = System {
		count: 40,
		lifetime: (0.4, 0.5),
		speed: (80.0, 110.0),
		drag: 7.2,
		sphere: true,
		size: vec![(0.0, 0.7), (1.0, 0.7)],
		transparency: opacity(&[(0.0, 0.0), (0.12, 1.0), (0.5, 0.8), (1.0, 0.0)]),
		brightness: 1.8,
		// adding their light (Studio's show bright over the fireball, never dark)
		light_emission: 1.0,
		alpha_ramp: cutoff,
		..System::new("debris", "rbxasset://textures/particles/explosion01_core_main.dds")
	};
	let wave = System {
		count: 1,
		lifetime: (0.25, 0.25),
		size: vec![(0.0, 10.0), (1.0, 45.0)],
		transparency: opacity(&[(0.0, 0.0), (0.4, 0.0), (0.6, 1.0), (1.0, 0.0)]),
		brightness: 0.25,
		light_emission: 1.0,
		alpha_ramp: cutoff,
		..System::new("wave", "rbxasset://textures/particles/explosion01_shockwave_main.dds")
	};
	// in drawing order (the same centre: back to front as listed)
	vec![halo, wave, debris, shell, core]
}

/// The colours of `explosion_systems` (sRGB; the debris their texture's own, the fireball a little
/// redder: its centre's green and blue 0.24 and 0.07 of its red).
const EXPLOSION_COLORS: [Vec3; 5] = [Vec3::new(0.73, 0.92, 1.0), Vec3::new(1.0, 0.95, 0.92), Vec3::ONE, Vec3::new(1.0, 0.47, 0.24), Vec3::new(1.0, 0.92, 0.8)];

/// Where a ForceField draws (legacy-forcefield-where): about the Torso (R6) or UpperTorso (R15) of
/// the Humanoid model it is in, 0.3 studs under its centre (legacy-forcefield-mean: the shield's
/// centre 0.25 to 0.4 below, in step left and right); else at the world's origin (a ForceField in a
/// model without a Humanoid, or in a part). The torso, or none.
fn forcefield_mount(document: &Document, parent: Ref) -> (Vec3, Ref) {
	let torso = document.dom.get_by_ref(parent).filter(|model| props::is_a(model, "Model")).and_then(|model| {
		let children: Vec<&Instance> = model.children().iter().filter_map(|child| document.dom.get_by_ref(*child)).collect();
		if !children.iter().any(|child| child.class == "Humanoid") {
			return None;
		}
		children.into_iter().find(|child| matches!(child.name.as_str(), "Torso" | "UpperTorso") && props::is_a(child, "BasePart")).map(|torso| torso.referent())
	});
	match torso.and_then(|torso| Some((props::cframe(document.dom.get_by_ref(torso)?, "CFrame")?, torso))) {
		Some((cframe, torso)) => (Vec3::from(cframe.translation) - Vec3::Y * 0.3, torso),
		None => (Vec3::ZERO, Ref::none()),
	}
}

/// The world CFrame an effect parented to `parent` emits from: a part's CFrame or an attachment's
/// (bone's) world CFrame; None elsewhere.
fn emitter_frame(document: &Document, parent: Ref) -> Option<Affine3A> {
	let instance = document.dom.get_by_ref(parent)?;
	if props::is_a(instance, "Attachment") {
		super::beams::world_cframe(document, parent)
	} else if props::is_a(instance, "BasePart") {
		props::cframe(instance, "CFrame")
	} else {
		None
	}
}

fn keys(points: &[(f32, f32)]) -> NumberKeys {
	points.iter().map(|&(time, value)| (time, value, 0.0)).collect()
}

/// Where and how an effect's systems emit: the frame (its up axis the emission direction), what it
/// follows in a playback, its quads `scale` times the reference size, its speed and rise those
/// factors times the reference's, and its switches.
#[derive(Clone, Copy)]
struct Placement {
	frame: Affine3A,
	mount: Ref,
	scale: f32,
	speed: f32,
	rise: f32,
	enabled: bool,
	time_scale: f32,
}

/// A ParticleEmitter drawing `system` of the effect `referent` at `placement` in `color` (sRGB).
fn emitter(document: &Document, referent: Ref, class: &str, system: System, placement: &Placement, color: Vec3) -> ParticleEmitter {
	let system = tune(class, system);
	let path = format!("{}#{}", document.path_of(referent), system.name);
	let Placement { frame, mount, scale, speed, rise, enabled, time_scale } = *placement;
	let up = Vec3::from(frame.matrix3.y_axis).normalize_or(Vec3::Y);
	let frame = frame * Affine3A::from_translation(Vec3::Y * system.offset);
	// outwards: a cylinder about the frame's up axis (a ParticleEmitter's cylinder runs along its
	// part's X axis) of no size, its particles leaving radially
	let frame = if system.outwards { frame * Affine3A::from_rotation_z(std::f32::consts::FRAC_PI_2) } else { frame };
	let stream = system.stream.map_or(path.clone(), |name| format!("{}#{name}", document.path_of(referent)));
	let seed = stream.bytes().fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| (hash ^ byte as u64).wrapping_mul(0x100_0000_01b3));
	ParticleEmitter {
		path,
		cframe: frame,
		size: if system.outwards || system.sphere {
			Vec3::splat(1e-3)
		} else if system.spawn != Vec3::ZERO {
			2.0 * system.spawn * scale
		} else {
			Vec3::splat(2.0 * system.radius * scale)
		},
		attachment: system.radius <= 0.0 && system.spawn == Vec3::ZERO && !system.outwards && !system.sphere,
		enabled,
		rate: system.rate,
		lifetime: system.lifetime,
		speed: (system.speed.0 * speed, system.speed.1 * speed),
		spread_angle: Vec2::splat(system.spread),
		acceleration: up * system.rise * rise,
		drag: system.drag,
		velocity_inheritance: 0.0,
		locked_to_part: false,
		emission_direction: 1,
		shape: if system.sphere {
			1
		} else if system.outwards {
			2
		} else {
			0
		},
		shape_in_out: 0,
		shape_style: 0,
		shape_partial: 1.0,
		rotation: system.rotation,
		rot_speed: system.rot_speed,
		size_keys: system.size.iter().map(|&(time, value)| (time, value * scale, 0.0)).collect(),
		squash: keys(&[(0.0, system.squash), (1.0, system.squash)]),
		transparency: keys(&system.transparency),
		color: if system.colors.is_empty() { vec![(0.0, color)] } else { system.colors.iter().map(|&(time, value)| (time, value * color)).collect() },
		light_emission: system.light_emission,
		light_influence: system.light_influence,
		brightness: system.brightness,
		texture: Some(system.texture.to_string()),
		orientation: 0,
		z_offset: 0.0,
		time_scale,
		flipbook_layout: 0,
		flipbook_mode: 0,
		flipbook_framerate: (1.0, 1.0),
		flipbook_start_random: false,
		flipbook_blend_frames: false,
		flipbook_size: (1, 1),
		bursts: Vec::new(),
		referent: Some(referent),
		births: None,
		clocks: (0.0, 0.0),
		follow: None,
		seed,
		emit_count: (system.count > 0).then_some(system.count),
		mount: Some(mount),
		cap: f32::MAX,
		linear: system.linear,
		white_share: system.white_share,
		size_seconds: system.size_seconds,
		alpha_ramp: system.alpha_ramp,
		spin_texture: system.spin_texture,
		first_pack: false,
		wind: Vec3::ZERO,
		layers: None,
	}
}

/// The ParticleEmitters drawing a Fire, Smoke, Sparkles, Explosion or ForceField instance (none for
/// one Studio does not draw).
pub fn read(document: &Document, referent: Ref, instance: &Instance, warnings: &mut Vec<String>) -> Vec<ParticleEmitter> {
	let class = instance.class.as_str();
	match class {
		"Fire" => {
			let parent = instance.parent();
			let Some(frame) = emitter_frame(document, parent) else {
				warnings.push(format!("{}: Fire outside a part or attachment (not drawn)", document.path_of(referent)));
				return Vec::new();
			};
			// Size scales the particles and where they leave from; Heat and Size their speed and rise
			// (`fire_motion`)
			let size = props::f32(instance, "Size", 5.0).clamp(2.0, 30.0);
			let heat = props::f32(instance, "Heat", 9.0).clamp(-25.0, 25.0);
			let (speed, rise) = fire_motion(size, heat);
			let placement = Placement {
				frame,
				mount: parent,
				scale: size / 5.0,
				speed,
				rise,
				enabled: props::bool(instance, "Enabled", true),
				time_scale: props::f32(instance, "TimeScale", 1.0),
			};
			let colors = [props::color(instance, "Color", Vec3::new(236.0, 139.0, 70.0) / 255.0), props::color(instance, "SecondaryColor", Vec3::new(139.0, 80.0, 55.0) / 255.0)];
			fire_systems().into_iter().zip(colors).map(|(system, color)| emitter(document, referent, "fire", system, &placement, color)).collect()
		}
		"Sparkles" => {
			let parent = instance.parent();
			let Some(frame) = emitter_frame(document, parent) else {
				warnings.push(format!("{}: Sparkles outside a part or attachment (not drawn)", document.path_of(referent)));
				return Vec::new();
			};
			let placement = Placement {
				frame,
				mount: parent,
				scale: 1.0,
				speed: 1.0,
				rise: 1.0,
				enabled: props::bool(instance, "Enabled", true),
				time_scale: props::f32(instance, "TimeScale", 1.0),
			};
			// SparkleColor tints the stars; their cores stay white
			let colors = [sparkle_color(props::color(instance, "SparkleColor", Vec3::new(144.0, 25.0, 255.0) / 255.0)), Vec3::ONE];
			sparkles_systems().into_iter().zip(colors).map(|(system, color)| emitter(document, referent, "sparkles", system, &placement, color)).collect()
		}
		"Smoke" => {
			let parent = instance.parent();
			let Some(frame) = emitter_frame(document, parent) else {
				warnings.push(format!("{}: Smoke outside a part or attachment (not drawn)", document.path_of(referent)));
				return Vec::new();
			};
			// RiseVelocity is the puffs' speed (`smoke_system`)
			let rise = props::f32(instance, "RiseVelocity", 1.0).clamp(-25.0, 25.0);
			let placement = Placement {
				frame,
				mount: parent,
				scale: 1.0,
				speed: rise,
				rise: 0.0,
				enabled: props::bool(instance, "Enabled", true),
				time_scale: props::f32(instance, "TimeScale", 1.0),
			};
			let system = smoke_system(props::f32(instance, "Size", 1.0).clamp(0.1, 100.0), props::f32(instance, "Opacity", 0.5).clamp(0.0, 1.0));
			vec![emitter(document, referent, "smoke", system, &placement, props::color(instance, "Color", Vec3::ONE))]
		}
		"ForceField" => {
			// Visible false draws nothing (legacy-forcefield-look invisible)
			if !props::bool(instance, "Visible", true) {
				return Vec::new();
			}
			let (center, mount) = forcefield_mount(document, instance.parent());
			let placement = Placement { frame: Affine3A::from_translation(center), mount, scale: 1.0, speed: 1.0, rise: 1.0, enabled: true, time_scale: 1.0 };
			forcefield_systems().into_iter().zip(FORCEFIELD_COLORS).map(|(system, color)| emitter(document, referent, "forcefield", system, &placement, color)).collect()
		}
		"Explosion" => {
			// Visible false shows nothing (it still pushes and breaks joints)
			if !props::bool(instance, "Visible", true) {
				return Vec::new();
			}
			// the same whatever the BlastRadius (legacy-explosion-radius1, -radius16: at 1 and 16 the light
			// per stud² within 10 % of 4's, the fireball as wide), where it went off
			let position = props::vec3(instance, "Position", Vec3::ZERO);
			let placement = Placement {
				frame: Affine3A::from_translation(position),
				mount: Ref::none(),
				scale: 1.0,
				speed: 1.0,
				rise: 1.0,
				enabled: false,
				time_scale: props::f32(instance, "TimeScale", 1.0),
			};
			explosion_systems().into_iter().zip(EXPLOSION_COLORS).map(|(system, color)| emitter(document, referent, "explosion", system, &placement, color)).collect()
		}
		_ => Vec::new(),
	}
}
