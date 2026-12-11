//! What a Roblox client draws of a Visible constraint, as parts made in code: pieces on its attachments, or
//! a rod, rope or spring between them, in its Color, lit as a part is without its specular ([`is_piece`]) and casting
//! no shadow
//! (telephoto captures of every class on a 0.747 client, the same in Studio 0.749's edit view;
//! notes/render.md "Constraints"). A disabled constraint, one without both attachments, and the classes
//! a client draws nothing of (Universal, TorsionSpring, SlidingBall, Plane, NoCollision and the movers)
//! draw nothing.

use glam::{Affine3A, Quat, Vec3};
use rbx_dom_weak::Instance;
use rbx_dom_weak::types::Ref;

use super::load::Document;
use super::{Geometry, Part, props};

/// `Enum.Material.SmoothPlastic`
const SMOOTH_PLASTIC: u32 = 272;
/// Tube segments along a rope, and per turn of a spring (at most [`MAX_SEGMENTS`] in one spring)
const ROPE_SEGMENTS: usize = 40;
const SPRING_SEGMENTS_PER_COIL: f32 = 24.0;
const MAX_SEGMENTS: usize = 2048;
/// A tube bends over a ball where its segments turn more than this (radians), so it shows no notch
const BEND_BALL: f32 = 0.1;
/// A RigidConstraint's link from each attachment to its part: a ball at each end, a rod between
const RIGID_BALL: f32 = 0.2;
const RIGID_ROD: f32 = 0.1;

/// The classes a client draws pieces of
const DRAWN: [&str; 8] = ["RopeConstraint", "RodConstraint", "SpringConstraint", "HingeConstraint", "BallSocketConstraint", "PrismaticConstraint", "CylindricalConstraint", "RigidConstraint"];

/// Whether `class` is a constraint subclass a Roblox client can ever draw pieces for.
pub(super) fn is_drawn_class(class: &str) -> bool {
	DRAWN.contains(&class)
}

/// Whether `part` is a constraint's piece ([`parts`]: its class the constraint's). A client lights them as
/// SmoothPlastic without its specular, and they neither cast nor take ambient occlusion
/// (render::Renderer::prepare_part, mesh.wgsl SHADING_ADORN).
pub(crate) fn is_piece(part: &Part) -> bool {
	DRAWN.contains(&part.class.as_str())
}

/// The pieces a client draws of the constraint `instance` (none when it draws none).
pub(super) fn parts(document: &Document, referent: Ref, instance: &Instance) -> Vec<Part> {
	let class = instance.class.as_str();
	if !DRAWN.contains(&class) || !props::bool(instance, "Visible", false) || !props::bool(instance, "Enabled", true) {
		return Vec::new();
	}
	let attachment = |name: &str| props::reference(instance, name).and_then(|target| Some((target, super::beams::world_cframe(document, target)?)));
	let (Some((ref0, a0)), Some((ref1, a1))) = (attachment("Attachment0"), attachment("Attachment1")) else {
		return Vec::new();
	};
	let path = document.path_of(referent);
	let mut pieces = Pieces { path: &path, class, color: props::color(instance, "Color", Vec3::ONE), parts: Vec::new() };
	let (p0, p1) = (Vec3::from(a0.translation), Vec3::from(a1.translation));
	match class {
		"RopeConstraint" => pieces.tube(&rope(p0, p1, props::f32(instance, "Length", 5.0)), props::f32(instance, "Thickness", 0.1)),
		"RodConstraint" => pieces.rod(p0, p1, props::f32(instance, "Thickness", 0.1)),
		"SpringConstraint" => {
			let coil = spring(a0, p1, props::f32(instance, "Radius", 0.4), props::f32(instance, "Coils", 3.0));
			pieces.tube(&coil, props::f32(instance, "Thickness", 0.1));
		}
		// a cylinder along each attachment's X axis: attachment 0's of radius Radius and four long,
		// attachment 1's 0.8 of that
		"HingeConstraint" => {
			let radius = props::f32(instance, "Radius", 0.15);
			pieces.on(a0, Geometry::Cylinder, Vec3::new(4.0, 2.0, 2.0) * radius);
			pieces.on(a1, Geometry::Cylinder, Vec3::new(4.0, 2.0, 2.0) * radius * 0.8);
		}
		// a ball of radius Radius on attachment 0, of 0.75 of that on attachment 1
		"BallSocketConstraint" => {
			let radius = props::f32(instance, "Radius", 0.15);
			pieces.on(a0, Geometry::Ball, Vec3::splat(2.0 * radius));
			pieces.on(a1, Geometry::Ball, Vec3::splat(1.5 * radius));
		}
		// a bar along each attachment's X axis, in its frame: attachment 0's ten Size long and two across,
		// attachment 1's 0.8 of that
		"PrismaticConstraint" => {
			let size = props::f32(instance, "Size", 0.15);
			pieces.on(a0, Geometry::Block, Vec3::new(10.0, 2.0, 2.0) * size);
			pieces.on(a1, Geometry::Block, Vec3::new(10.0, 2.0, 2.0) * size * 0.8);
		}
		// a rod of diameter Size from attachment 0 along its X axis, as far as attachment 1 lies along it
		"CylindricalConstraint" => {
			let axis = Vec3::from(a0.matrix3.x_axis).normalize_or_zero();
			pieces.rod(p0, p0 + axis * (p1 - p0).dot(axis), props::f32(instance, "Size", 0.15));
		}
		// from each attachment to its part's origin
		"RigidConstraint" => {
			for (target, world) in [(ref0, a0), (ref1, a1)] {
				let Some(origin) = document.dom.get_by_ref(target).and_then(|attachment| super::beams::parent_frame(document, attachment.parent())) else {
					continue;
				};
				let (from, to) = (Vec3::from(world.translation), Vec3::from(origin.translation));
				pieces.rod(from, to, RIGID_ROD);
				pieces.ball(from, RIGID_BALL);
				pieces.ball(to, RIGID_BALL);
			}
		}
		_ => {}
	}
	pieces.parts
}

/// A rope's curve from `p0` to `p1`: when `length` is longer than the distance between them, the catenary of
/// that length hanging under gravity (-Y) in the upright plane through them, evenly along it; else the
/// straight line (a client draws a rope shorter than the distance straight too).
fn rope(p0: Vec3, p1: Vec3, length: f32) -> Vec<Vec3> {
	let d = p1 - p0;
	if length.is_nan() || length <= d.length() * 1.0001 {
		return vec![p0, p1];
	}
	let across = Vec3::new(d.x, 0.0, d.z);
	let (h, v, l) = (across.length() as f64, d.y as f64, length as f64);
	if h < 1e-4 {
		// straight up and down: it folds below the lower end
		let bottom = Vec3::new(p0.x, p0.y.min(p1.y) - ((l - v.abs()) * 0.5) as f32, p0.z);
		return vec![p0, bottom, p1];
	}
	// y = c cosh((x - x0) / c) + k through (0, 0) and (h, v), of arc length l: 2c sinh(h / 2c) = sqrt(l² - v²),
	// which falls as c grows
	let chord = (l * l - v * v).sqrt();
	let (mut low, mut high) = (h * 1e-6, h * 1e6);
	for _ in 0..200 {
		let c = (low * high).sqrt();
		if 2.0 * c * (h / (2.0 * c)).min(700.0).sinh() > chord {
			low = c;
		} else {
			high = c;
		}
	}
	let c = (low * high).sqrt();
	let x0 = h / 2.0 - c * (v / l).atanh();
	let k = -c * (-x0 / c).cosh();
	let start = (-x0 / c).sinh();
	let toward = across / h as f32;
	(0..=ROPE_SEGMENTS)
		.map(|i| {
			// the arc length from p0 is c (sinh((x - x0) / c) - sinh(-x0 / c))
			let s = l * i as f64 / ROPE_SEGMENTS as f64;
			let x = (x0 + c * (s / c + start).asinh()).clamp(0.0, h);
			let y = c * ((x - x0) / c).cosh() + k;
			p0 + toward * x as f32 + Vec3::Y * y as f32
		})
		.collect()
}

/// A spring's coil: `coils` turns of `radius` about the line from attachment 0 (`a0`, its world CFrame) to
/// `p1`, starting on the side of attachment 0's up axis (its X axis when the up axis lies along the line)
/// and turning from there toward up × along.
fn spring(a0: Affine3A, p1: Vec3, radius: f32, coils: f32) -> Vec<Vec3> {
	let p0 = Vec3::from(a0.translation);
	let along = p1 - p0;
	let length = along.length();
	if length < 1e-5 || !coils.is_finite() {
		return Vec::new();
	}
	let axis = along / length;
	let across = |v: Vec3| (v - axis * v.dot(axis)).try_normalize().filter(|_| (v - axis * v.dot(axis)).length() > 1e-4);
	let up = across(a0.matrix3.y_axis.into()).or_else(|| across(a0.matrix3.x_axis.into())).unwrap_or_else(|| axis.any_orthonormal_vector());
	let side = up.cross(axis);
	let coils = coils.max(0.0);
	let segments = ((coils * SPRING_SEGMENTS_PER_COIL).ceil() as usize).clamp(8, MAX_SEGMENTS);
	(0..=segments)
		.map(|i| {
			let t = i as f32 / segments as f32;
			let angle = std::f32::consts::TAU * coils * t;
			p0 + along * t + radius * (angle.cos() * up + angle.sin() * side)
		})
		.collect()
}

struct Pieces<'a> {
	path: &'a str,
	class: &'a str,
	color: Vec3,
	parts: Vec<Part>,
}

impl Pieces<'_> {
	fn piece(&mut self, cframe: Affine3A, size: Vec3, geometry: Geometry) {
		if !size.is_finite() || size.min_element() <= 0.0 || !cframe.is_finite() {
			return;
		}
		self.parts.push(Part {
			path: self.path.to_string(),
			class: self.class.to_string(),
			cframe,
			size,
			geometry,
			color: self.color,
			material: SMOOTH_PLASTIC,
			material_variant: String::new(),
			transparency: 0.0,
			reflectance: 0.0,
			cast_shadow: false,
			shadow_only: false,
			double_sided: false,
			texture: None,
			vertex_color: Vec3::ONE,
			surface_appearance: None,
			decals: Vec::new(),
			surfaces: [0; 6],
			skeleton: None,
			body_part: None,
			composite: None,
			in_character: false,
			seed: super::part_seed(Vec3::from(cframe.translation), size),
			collision: None,
			referent: None,
		});
	}

	/// A piece centred on an attachment, in its frame (a cylinder along its X axis).
	fn on(&mut self, attachment: Affine3A, geometry: Geometry, size: Vec3) {
		self.piece(Affine3A { matrix3: attachment.matrix3, translation: attachment.translation }, size, geometry);
	}

	fn ball(&mut self, at: Vec3, diameter: f32) {
		self.piece(Affine3A::from_translation(at), Vec3::splat(diameter), Geometry::Ball);
	}

	/// A cylinder from `a` to `b`, its ends flat.
	fn rod(&mut self, a: Vec3, b: Vec3, diameter: f32) {
		let Some(direction) = (b - a).try_normalize() else {
			return;
		};
		let turn = Quat::from_rotation_arc(Vec3::X, direction);
		self.piece(Affine3A::from_rotation_translation(turn, (a + b) * 0.5), Vec3::new((b - a).length(), diameter, diameter), Geometry::Cylinder);
	}

	/// A tube through `points`: a rod between each two, its ends flat, a ball where it bends sharply. Where it bends
	/// gently each rod reaches past the bend by r tan(turn / 2), so the two rods' outer edges meet on the bend's
	/// outside (flush, they left a hairline wedge there that showed the wall through a thick rope; inside the bend
	/// the longer end stays within its neighbour).
	fn tube(&mut self, points: &[Vec3], diameter: f32) {
		let turn = |i: usize| {
			let into = i.checked_sub(1).and_then(|before| (points[i] - points[before]).try_normalize());
			let out = points.get(i + 1).and_then(|after| (*after - points[i]).try_normalize());
			into.zip(out).map_or(0.0, |(into, out)| into.dot(out).clamp(-1.0, 1.0).acos())
		};
		let reach = |i: usize| 0.5 * diameter * (0.5 * turn(i).min(BEND_BALL)).tan();
		for i in 1..points.len() {
			let (a, b) = (points[i - 1], points[i]);
			let Some(along) = (b - a).try_normalize() else {
				continue;
			};
			self.rod(a - along * reach(i - 1), b + along * reach(i), diameter);
		}
		for (i, &point) in points.iter().enumerate().take(points.len().saturating_sub(1)).skip(1) {
			if turn(i) > BEND_BALL {
				self.ball(point, diameter);
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use glam::{Affine3A, Vec3};
	use rbx_dom_weak::InstanceBuilder;
	use rbx_dom_weak::types::{BrickColor, Variant};

	use super::{rope, spring};
	use crate::scene::Geometry;
	use crate::scene::build::{ModelBuilder, PartSpec, cframe};

	fn close(a: Vec3, b: Vec3) -> bool {
		(a - b).length() < 2e-3
	}

	/// Over a gentle bend two rods' end faces meet at the bend's outside (a thick rope showed the wall through
	/// a hairline wedge there when they ended flush at the bend)
	#[test]
	fn a_tube_has_no_gap_outside_a_gentle_bend() {
		let turn = 0.08f32;
		let points = [Vec3::new(-1.0, 0.0, 0.0), Vec3::ZERO, Vec3::new(turn.cos(), -turn.sin(), 0.0)];
		let path = String::new();
		let mut pieces = super::Pieces { path: &path, class: "RopeConstraint", color: Vec3::ONE, parts: Vec::new() };
		pieces.tube(&points, 0.3);
		assert_eq!(pieces.parts.len(), 2, "no ball at a turn under BEND_BALL");
		// the outer edge (+Y, the bend turns down) of the first rod's far face and of the second's near face
		let edge = |part: &crate::scene::Part, end: f32| part.cframe.transform_point3(Vec3::new(end * 0.5 * part.size.x, 0.5 * part.size.y, 0.0));
		let (first, second) = (&pieces.parts[0], &pieces.parts[1]);
		let (a, b) = (edge(first, 1.0), edge(second, -1.0));
		assert!((a - b).length() < 1e-5, "{a} {b}");
		// and the inner edge of each longer end stays inside the other rod
		let inner = first.cframe.transform_point3(Vec3::new(0.5 * first.size.x, -0.5 * first.size.y, 0.0));
		let axis = Vec3::new(turn.cos(), -turn.sin(), 0.0);
		assert!(inner.cross(axis).length() < 0.15, "{inner}");
	}

	/// constraint-visuals ms-rope: 3 apart, Length 5: sags 1.811 at its middle (the catenary's 1.813)
	#[test]
	fn ropes_hang_as_catenaries() {
		let points = rope(Vec3::new(-1.5, 0.0, 0.0), Vec3::new(1.5, 0.0, 0.0), 5.0);
		assert!(close(points[0], Vec3::new(-1.5, 0.0, 0.0)) && close(*points.last().unwrap(), Vec3::new(1.5, 0.0, 0.0)));
		let lowest = points.iter().map(|p| p.y).fold(f32::MAX, f32::min);
		assert!((lowest + 1.813).abs() < 0.01, "{lowest}");
		let length: f32 = points.windows(2).map(|pair| (pair[1] - pair[0]).length()).sum();
		assert!((length - 5.0).abs() < 0.01, "{length}");
		// ms-rope-rise: the far end 1.5 higher, lowest 1.04 below the near one, nearer it
		let points = rope(Vec3::new(-1.5, 0.0, 0.0), Vec3::new(1.5, 1.5, 0.0), 5.0);
		assert!(close(*points.last().unwrap(), Vec3::new(1.5, 1.5, 0.0)));
		let low = points.iter().copied().min_by(|a, b| a.y.total_cmp(&b.y)).unwrap();
		assert!((low.y + 1.048).abs() < 0.02 && low.x < 0.0, "{low}");
		// no longer than the distance (ms-rope-taut, ms-rope-short): straight
		assert_eq!(rope(Vec3::ZERO, Vec3::X * 3.0, 3.0), [Vec3::ZERO, Vec3::X * 3.0]);
		assert_eq!(rope(Vec3::ZERO, Vec3::X * 3.0, 2.0), [Vec3::ZERO, Vec3::X * 3.0]);
		// straight up and down: folded below the lower end
		assert_eq!(rope(Vec3::ZERO, Vec3::Y * 2.0, 4.0), [Vec3::ZERO, Vec3::new(0.0, -1.0, 0.0), Vec3::Y * 2.0]);
	}

	/// ms-spring, ms-spring-turned, ms-spring-a0up: the coil starts on attachment 0's up side (its X axis when up
	/// lies along the spring) and turns toward up × along
	#[test]
	fn springs_coil_from_attachment_zero() {
		let coil = spring(Affine3A::from_translation(Vec3::new(-1.5, 0.0, 0.0)), Vec3::new(1.5, 0.0, 0.0), 0.4, 3.0);
		assert!(close(coil[0], Vec3::new(-1.5, 0.4, 0.0)));
		assert!(close(*coil.last().unwrap(), Vec3::new(1.5, 0.4, 0.0)));
		// a quarter turn in: toward -Z
		assert!(close(coil[coil.len() / 12], Vec3::new(-1.25, 0.0, -0.4)), "{}", coil[coil.len() / 12]);
		let turned = Affine3A::from_rotation_translation(glam::Quat::from_rotation_x(std::f32::consts::FRAC_PI_2), Vec3::new(-1.5, 0.0, 0.0));
		assert!(close(spring(turned, Vec3::new(1.5, 0.0, 0.0), 1.0, 2.5)[0], Vec3::new(-1.5, 0.0, 1.0)));
		let up = Affine3A::from_rotation_translation(glam::Quat::from_rotation_z(std::f32::consts::FRAC_PI_2), Vec3::new(-1.5, 0.0, 0.0));
		assert!(close(spring(up, Vec3::new(1.5, 0.0, 0.0), 0.8, 2.0)[0], Vec3::new(-1.5, 0.8, 0.0)));
	}

	fn scene_of(class: &str, properties: &[(&str, Variant)], a1_turn: Affine3A) -> crate::scene::Scene {
		let mut model = ModelBuilder::new("Rig");
		let a = model.part(&PartSpec { name: "A".into(), cframe: Affine3A::from_translation(Vec3::new(-2.0, 0.0, 0.0)), size: Vec3::ONE, ..Default::default() });
		let b = model.part(&PartSpec { name: "B".into(), cframe: Affine3A::from_translation(Vec3::new(2.0, 0.0, 0.0)), size: Vec3::ONE, ..Default::default() });
		let at = |x: f32, turn: Affine3A| cframe(Affine3A::from_translation(Vec3::new(x, 0.0, 0.0)) * turn);
		let a0 = model.child(a, InstanceBuilder::new("Attachment").with_name("A0").with_property("CFrame", at(0.5, Affine3A::IDENTITY)));
		let a1 = model.child(b, InstanceBuilder::new("Attachment").with_name("A1").with_property("CFrame", at(-0.5, a1_turn)));
		let mut constraint = InstanceBuilder::new(class).with_property("Attachment0", Variant::Ref(a0)).with_property("Attachment1", Variant::Ref(a1));
		for (name, value) in properties {
			constraint = constraint.with_property(*name, value.clone());
		}
		model.child(a, constraint);
		crate::scene::extract::extract(&model.into_document())
	}

	fn pieces(scene: &crate::scene::Scene) -> Vec<&crate::scene::Part> {
		scene.parts.iter().map(|part| part.as_ref()).filter(|part| part.referent.is_none()).collect()
	}

	#[test]
	fn hinges_draw_a_cylinder_on_each_attachment() {
		let visible = ("Visible", Variant::Bool(true));
		let scene = scene_of("HingeConstraint", &[visible.clone(), ("Radius", Variant::Float32(0.5))], Affine3A::IDENTITY);
		let drawn = pieces(&scene);
		assert_eq!(drawn.len(), 2);
		assert_eq!((&drawn[0].geometry, drawn[0].size, Vec3::from(drawn[0].cframe.translation)), (&Geometry::Cylinder, Vec3::new(2.0, 1.0, 1.0), Vec3::new(-1.5, 0.0, 0.0)));
		assert!(close(drawn[1].size, Vec3::new(1.6, 0.8, 0.8)) && close(drawn[1].cframe.translation.into(), Vec3::new(1.5, 0.0, 0.0)));
		// New Yeller, no shadow
		assert!(close(drawn[0].color, Vec3::new(1.0, 1.0, 0.0)) && !drawn[0].cast_shadow);
		// not Visible, disabled, or without an attachment: nothing
		assert!(pieces(&scene_of("HingeConstraint", &[], Affine3A::IDENTITY)).is_empty());
		assert!(pieces(&scene_of("HingeConstraint", &[visible.clone(), ("Enabled", Variant::Bool(false))], Affine3A::IDENTITY)).is_empty());
		assert!(pieces(&scene_of("HingeConstraint", &[visible.clone(), ("Attachment1", Variant::Ref(rbx_dom_weak::types::Ref::none()))], Affine3A::IDENTITY)).is_empty());
		// classes a client draws nothing of
		for class in ["UniversalConstraint", "TorsionSpringConstraint", "PlaneConstraint", "AlignPosition"] {
			assert!(pieces(&scene_of(class, std::slice::from_ref(&visible), Affine3A::IDENTITY)).is_empty(), "{class}");
		}
	}

	#[test]
	fn ropes_rods_and_springs_draw_tubes_in_their_colour() {
		let visible = ("Visible", Variant::Bool(true));
		let red = ("Color", Variant::BrickColor(BrickColor::ReallyRed));
		let rod = scene_of("RodConstraint", &[visible.clone(), red.clone(), ("Thickness", Variant::Float32(0.3))], Affine3A::IDENTITY);
		let drawn = pieces(&rod);
		assert_eq!(drawn.len(), 1);
		assert!(close(drawn[0].size, Vec3::new(3.0, 0.3, 0.3)) && close(drawn[0].color, Vec3::new(1.0, 0.0, 0.0)));
		let rope = scene_of("RopeConstraint", &[visible.clone(), ("Length", Variant::Float32(5.0))], Affine3A::IDENTITY);
		let drawn = pieces(&rope);
		assert!(drawn.len() >= 40 && drawn.iter().all(|part| part.size.y == 0.1 && !part.cast_shadow));
		// Earth orange
		assert!(close(drawn[0].color, Vec3::new(98.0, 71.0, 50.0) / 255.0));
		let coil = scene_of("SpringConstraint", std::slice::from_ref(&visible), Affine3A::IDENTITY);
		assert!(pieces(&coil).len() > 72);
		// the cylindrical's rod runs along attachment 0's X axis as far as attachment 1 lies along it
		let cylindrical = scene_of("CylindricalConstraint", std::slice::from_ref(&visible), Affine3A::IDENTITY);
		assert!(close(pieces(&cylindrical)[0].size, Vec3::new(3.0, 0.15, 0.15)));
	}
}
