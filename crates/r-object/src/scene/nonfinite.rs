//! NaN and infinity in properties: how a playback carries them (docs/playback.md, "NaN and
//! infinity") and what a Roblox client draws with them (measured on a rendered 0.747 client).
//! r-interface is handed finite values alone ([`sanitize_gui`]).

use rbx_dom_weak::types::{Color3, ColorSequence, ColorSequenceKeypoint, NumberSequence, NumberSequenceKeypoint, Ref, UDim, UDim2, Variant, Vector2};
use rbx_dom_weak::{Instance, Ustr, WeakDom, ustr};
use serde_json::Value;

use super::props;

/// A number as a playback writes it: JSON's own, or `"nan"`, `"inf"` and `"-inf"` for what JSON
/// has no number for.
pub(crate) fn number(value: &Value) -> Option<f64> {
	match value {
		Value::Number(number) => number.as_f64(),
		Value::String(text) => word(text),
		_ => None,
	}
}

pub(crate) fn word(text: &str) -> Option<f64> {
	match text {
		"nan" => Some(f64::NAN),
		"inf" => Some(f64::INFINITY),
		"-inf" => Some(f64::NEG_INFINITY),
		_ => None,
	}
}

/// [`number`]'s inverse (`json!` makes a NaN or an infinity `null`).
pub(crate) fn json(number: f64) -> Value {
	if number.is_finite() {
		serde_json::json!(number)
	} else if number.is_nan() {
		"nan".into()
	} else if number > 0.0 {
		"inf".into()
	} else {
		"-inf".into()
	}
}

/// Whether a playback value holds one of the three words, alone or among its numbers.
fn spelled(value: &Value) -> bool {
	match value {
		Value::String(text) => word(text).is_some(),
		Value::Array(items) => items.iter().any(spelled),
		Value::Object(map) => map.values().any(spelled),
		_ => false,
	}
}

/// An infinite field of view as Roblox's setter clamps it (to 1..120). A NaN stays one: a written
/// NaN is ignored, so what reads it holds the value before.
pub(crate) fn field_of_view(fov: f32) -> f32 {
	match fov {
		f32::INFINITY => 120.0,
		f32::NEG_INFINITY => 1.0,
		fov => fov,
	}
}

/// Roblox limits the property on an instance. Renderer camera keys keep their finite values.
pub(crate) fn instance_field_of_view(fov: f32) -> f32 {
	fov.clamp(1.0, 120.0)
}

pub(super) fn is_field_of_view(property: &str) -> bool {
	matches!(property, "FieldOfView" | "CameraFieldOfView")
}

/// What a playback's set of `property` on `instance` takes: the value itself, or `None` for one
/// left as it was. Only GUI objects and their modifiers draw a NaN or an infinity here; a field of
/// view is clamped as Roblox clamps it (a NaN left as it was); elsewhere (the 3D scene) the property keeps the value it
/// had. Text that reads "nan" stays text.
pub(crate) fn taken(instance: Option<&Instance>, property: &str, value: &Value) -> Option<Value> {
	if !(spelled(value) || value.is_number() && is_field_of_view(property)) {
		return Some(value.clone());
	}
	let Some(instance) = instance else {
		return Some(value.clone());
	};
	match props::get(instance, property) {
		Some(Variant::String(_) | Variant::Content(_) | Variant::ContentId(_)) => return Some(value.clone()),
		Some(Variant::Int32(_) | Variant::Int64(_) | Variant::Enum(_) | Variant::EnumItem(_) | Variant::BrickColor(_) | Variant::Bool(_)) => return None,
		_ => {}
	}
	if is_field_of_view(property) {
		return number(value).filter(|fov| !fov.is_nan()).map(|fov| json(instance_field_of_view(fov as f32) as f64));
	}
	let class = instance.class.as_str();
	(props::class_is_a(class, "GuiObject") || props::class_is_a(class, "UIBase")).then(|| value.clone())
}

/// Whether a value holds a NaN or an infinity.
pub(crate) fn holds(value: &Variant) -> bool {
	let udim = |value: &UDim| !value.scale.is_finite();
	match value {
		Variant::Float32(value) => !value.is_finite(),
		Variant::Float64(value) => !value.is_finite(),
		Variant::Vector2(value) => !value.x.is_finite() || !value.y.is_finite(),
		Variant::Color3(value) => ![value.r, value.g, value.b].iter().all(|channel| channel.is_finite()),
		Variant::UDim(value) => udim(value),
		Variant::UDim2(value) => udim(&value.x) || udim(&value.y),
		Variant::NumberSequence(value) => value.keypoints.iter().any(|key| !key.value.is_finite() || !key.envelope.is_finite()),
		Variant::ColorSequence(value) => value.keypoints.iter().any(|key| ![key.color.r, key.color.g, key.color.b].iter().all(|channel| channel.is_finite())),
		_ => false,
	}
}

/// Whether a property of a GUI instance holds one that changes what is drawn: a UISizeConstraint's
/// MaxSize is infinite as it is made.
pub(crate) fn matters(class: &str, property: &str, value: &Variant) -> bool {
	holds(value) && !(class == "UISizeConstraint" && property == "MaxSize" && matches!(value, Variant::Vector2(size) if !size.x.is_nan() && !size.y.is_nan() && size.x > 0.0 && size.y > 0.0))
}

/// -inf as 0, NaN and +inf as 1: how a background, image, group or scroll bar transparency draws.
fn clamped_unit(value: f32) -> f32 {
	match value {
		value if value.is_finite() => value,
		f32::NEG_INFINITY => 0.0,
		_ => 1.0,
	}
}

#[derive(Default)]
struct Edits {
	set: Vec<(Ref, &'static str, Variant)>,
}

impl Edits {
	fn set(&mut self, referent: Ref, property: &'static str, value: impl Into<Variant>) {
		self.set.push((referent, property, value.into()));
	}

	/// Nothing of it or of what it holds draws.
	fn hide(&mut self, referent: Ref) {
		self.set(referent, "Visible", Variant::Bool(false));
	}

	fn hide_children(&mut self, dom: &WeakDom, parent: Ref) {
		for &child in dom.get_by_ref(parent).map(Instance::children).unwrap_or_default() {
			if is_object(dom, child) {
				self.hide(child);
			}
		}
	}

	/// What has no size or place: under a layout every item goes with it; a GUI itself keeps
	/// nothing of what it holds.
	fn lose(&mut self, dom: &WeakDom, referent: Ref) {
		if !is_object(dom, referent) {
			self.hide_children(dom, referent);
			return;
		}
		let parent = dom.get_by_ref(referent).map_or(Ref::none(), Instance::parent);
		if has_layout(dom, parent) {
			self.hide_children(dom, parent);
		} else {
			self.hide(referent);
		}
	}
}

fn is_object(dom: &WeakDom, referent: Ref) -> bool {
	dom.get_by_ref(referent).is_some_and(|instance| props::class_is_a(instance.class.as_str(), "GuiObject"))
}

fn has_layout(dom: &WeakDom, parent: Ref) -> bool {
	dom.get_by_ref(parent).is_some_and(|parent| parent.children().iter().any(|&child| dom.get_by_ref(child).is_some_and(|child| props::class_is_a(child.class.as_str(), "UILayout"))))
}

fn udim_of(instance: &Instance, property: &str) -> UDim {
	match instance.properties.get(&ustr(property)) {
		Some(Variant::UDim(value)) => *value,
		_ => UDim::new(0.0, 0),
	}
}

/// Rewrites a GUI's own copy (`root` and everything under it) so that finite values draw what a
/// Roblox client draws with the NaNs and infinities it holds. Whether it held any.
pub(crate) fn sanitize_gui(dom: &mut WeakDom, root: Ref) -> bool {
	let mut found: Vec<(Ref, Ustr)> = Vec::new();
	let mut stack = vec![root];
	while let Some(referent) = stack.pop() {
		let Some(instance) = dom.get_by_ref(referent) else {
			continue;
		};
		let class = instance.class.as_str();
		for (&name, value) in &instance.properties {
			if matters(class, name.as_str(), value) {
				found.push((referent, name));
			}
		}
		stack.extend_from_slice(instance.children());
	}
	if found.is_empty() {
		return false;
	}
	// a stable order, and one visit per instance
	found.sort_by(|a, b| a.0.to_string().cmp(&b.0.to_string()).then_with(|| a.1.as_str().cmp(b.1.as_str())));
	let mut edits = Edits::default();
	let mut previous = Ref::none();
	for &(referent, _) in &found {
		if referent == previous {
			continue;
		}
		previous = referent;
		sanitize_instance(dom, referent, &mut edits);
	}
	for (referent, property, value) in edits.set {
		if let Some(instance) = dom.get_by_ref_mut(referent) {
			instance.properties.insert(ustr(property), value);
		}
	}
	true
}

fn sanitize_instance(dom: &WeakDom, referent: Ref, edits: &mut Edits) {
	let Some(instance) = dom.get_by_ref(referent) else {
		return;
	};
	let class = instance.class.as_str();
	let parent = instance.parent();
	let held = |name: &str| instance.properties.get(&ustr(name)).filter(|value| matters(class, name, value));
	match class {
		"UIScale" => {
			if let Some(&Variant::Float32(scale)) = held("Scale") {
				if scale.is_nan() {
					edits.lose(dom, parent);
				}
				edits.set(referent, "Scale", Variant::Float32(if scale.is_nan() { 1.0 } else if scale > 0.0 { 1000.0 } else { 0.0 }));
			}
		}
		// fully rounded, but for -inf: square
		"UICorner" => {
			for name in ["CornerRadius", "TopLeftRadius", "TopRightRadius", "BottomLeftRadius", "BottomRightRadius"] {
				if let Some(Variant::UDim(radius)) = held(name) {
					edits.set(referent, name, UDim::new(if radius.scale == f32::NEG_INFINITY { 0.0 } else { 1.0 }, 0));
				}
			}
		}
		"UIStroke" => {
			if held("Thickness").is_some() {
				edits.set(referent, "Thickness", Variant::Float32(0.0));
				edits.set(referent, "Enabled", Variant::Bool(false));
			}
			if held("Transparency").is_some() {
				edits.set(referent, "Transparency", Variant::Float32(1.0));
			}
			channels_zeroed(instance, referent, edits);
		}
		// a bad rotation or offset leaves the first keypoint's colour and transparency all over
		"UIGradient" => {
			let flat = held("Rotation").is_some() || held("Offset").is_some();
			if flat {
				edits.set(referent, "Rotation", Variant::Float32(0.0));
				edits.set(referent, "Offset", Vector2::new(0.0, 0.0));
			}
			if let Some(Variant::ColorSequence(sequence)) = instance.properties.get(&ustr("Color")) {
				// (here an infinity is clamped, where a Color3 property's draws black)
				let channel = |value: f32| if value.is_finite() { value } else if value == f32::INFINITY { 1.0 } else { 0.0 };
				let color = |key: &ColorSequenceKeypoint| Color3::new(channel(key.color.r), channel(key.color.g), channel(key.color.b));
				let first = sequence.keypoints.first().map(color);
				let keypoints = sequence.keypoints.iter().map(|key| ColorSequenceKeypoint::new(key.time, first.filter(|_| flat).unwrap_or_else(|| color(key)))).collect();
				edits.set(referent, "Color", ColorSequence { keypoints });
			}
			if let Some(Variant::NumberSequence(sequence)) = instance.properties.get(&ustr("Transparency")) {
				let first = sequence.keypoints.first().map(|key| clamped_unit(key.value));
				let keypoints = sequence
					.keypoints
					.iter()
					.map(|key| NumberSequenceKeypoint::new(key.time, first.filter(|_| flat).unwrap_or_else(|| clamped_unit(key.value)), if key.envelope.is_finite() { key.envelope } else { 0.0 }))
					.collect();
				edits.set(referent, "Transparency", NumberSequence { keypoints });
			}
		}
		"UIPadding" => sanitize_padding(dom, referent, instance, parent, edits),
		"UIListLayout" | "UIPageLayout" | "UITableLayout" | "UIGridLayout" => {
			if held("Padding").is_some() {
				edits.hide_children(dom, parent);
				let zero: Variant = if class == "UITableLayout" { UDim2::new(UDim::new(0.0, 0), UDim::new(0.0, 0)).into() } else { UDim::new(0.0, 0).into() };
				edits.set(referent, "Padding", zero);
			}
			if held("CellPadding").is_some() {
				edits.hide_children(dom, parent);
				edits.set(referent, "CellPadding", UDim2::new(UDim::new(0.0, 0), UDim::new(0.0, 0)));
			}
			// a NaN cell side is one pixel, an infinite one draws no cells
			if let Some(Variant::UDim2(cell)) = held("CellSize") {
				if cell.x.scale.is_infinite() || cell.y.scale.is_infinite() {
					edits.hide_children(dom, parent);
				}
				let side = |side: UDim| if side.scale.is_finite() { side } else { UDim::new(0.0, 1) };
				edits.set(referent, "CellSize", UDim2::new(side(cell.x), side(cell.y)));
			}
		}
		"UIAspectRatioConstraint" => {
			if let Some(&Variant::Float32(ratio)) = held("AspectRatio") {
				if ratio.is_nan() {
					edits.lose(dom, parent);
				}
				// an infinite ratio leaves the height nothing
				edits.set(referent, "AspectRatio", Variant::Float32(if ratio == f32::INFINITY { 1e9 } else { 1.0 }));
			}
		}
		// a NaN limit is none; an infinite minimum leaves nothing to draw
		"UISizeConstraint" => {
			if let Some(&Variant::Vector2(minimum)) = held("MinSize") {
				if minimum.x == f32::INFINITY || minimum.y == f32::INFINITY {
					edits.lose(dom, parent);
				}
				let side = |value: f32| if value.is_finite() { value } else { 0.0 };
				edits.set(referent, "MinSize", Vector2::new(side(minimum.x), side(minimum.y)));
			}
			if let Some(&Variant::Vector2(maximum)) = held("MaxSize") {
				let side = |value: f32| if value > 0.0 { value } else { f32::INFINITY };
				edits.set(referent, "MaxSize", Vector2::new(side(maximum.x), side(maximum.y)));
			}
		}
		_ if props::class_is_a(class, "GuiObject") => sanitize_object(dom, referent, instance, parent, edits),
		_ => zeroed(instance, referent, edits),
	}
}

/// A modifier with no measured rule of its own (UIShadow, UIFlexItem): what is not finite reads 0.
fn zeroed(instance: &Instance, referent: Ref, edits: &mut Edits) {
	let finite = |value: f32| if value.is_finite() { value } else { 0.0 };
	let udim = |value: UDim| UDim::new(finite(value.scale), value.offset);
	for (name, value) in &instance.properties {
		if !matters(instance.class.as_str(), name.as_str(), value) {
			continue;
		}
		let value: Variant = match value {
			Variant::Float32(value) => Variant::Float32(finite(*value)),
			Variant::Float64(value) => Variant::Float64(if value.is_finite() { *value } else { 0.0 }),
			Variant::Vector2(value) => Vector2::new(finite(value.x), finite(value.y)).into(),
			Variant::Color3(value) => Color3::new(finite(value.r), finite(value.g), finite(value.b)).into(),
			Variant::UDim(value) => udim(*value).into(),
			Variant::UDim2(value) => UDim2::new(udim(value.x), udim(value.y)).into(),
			_ => continue,
		};
		edits.set(referent, name.as_str(), value);
	}
}

/// A colour channel that is not finite draws as 0.
fn channels_zeroed(instance: &Instance, referent: Ref, edits: &mut Edits) {
	for (name, value) in &instance.properties {
		if let Variant::Color3(color) = value
			&& holds(value)
		{
			let channel = |value: f32| if value.is_finite() { value } else { 0.0 };
			edits.set(referent, name.as_str(), Color3::new(channel(color.r), channel(color.g), channel(color.b)));
		}
	}
}

/// A NaN left or top pads by the parent's width or height less the other side's padding; a NaN
/// right or bottom, or an infinity on any side, leaves no content drawn.
fn sanitize_padding(dom: &WeakDom, referent: Ref, instance: &Instance, parent: Ref, edits: &mut Edits) {
	let mut lost = false;
	for (near, far) in [("PaddingLeft", "PaddingRight"), ("PaddingTop", "PaddingBottom")] {
		let (first, second) = (udim_of(instance, near), udim_of(instance, far));
		if !second.scale.is_finite() || first.scale.is_infinite() {
			lost = true;
		} else if first.scale.is_nan() {
			edits.set(referent, near, UDim::new(1.0 - second.scale, -second.offset));
		}
	}
	if !lost {
		return;
	}
	for side in ["PaddingLeft", "PaddingRight", "PaddingTop", "PaddingBottom"] {
		edits.set(referent, side, UDim::new(0.0, 0));
	}
	edits.hide_children(dom, parent);
	if dom.get_by_ref(parent).is_some_and(|parent| matches!(parent.class.as_str(), "TextLabel" | "TextButton" | "TextBox")) {
		edits.set(parent, "TextTransparency", Variant::Float32(1.0));
		edits.set(parent, "TextStrokeTransparency", Variant::Float32(1.0));
	}
}

fn sanitize_object(dom: &WeakDom, referent: Ref, instance: &Instance, parent: Ref, edits: &mut Edits) {
	let class = instance.class.as_str();
	let laid_out = has_layout(dom, parent);
	let nothing = UDim2::new(UDim::new(0.0, 0), UDim::new(0.0, 0));
	channels_zeroed(instance, referent, edits);
	for (name, value) in &instance.properties {
		if !holds(value) {
			continue;
		}
		match (name.as_str(), value) {
			("Size", _) => {
				edits.lose(dom, referent);
				edits.set(referent, "Size", nothing);
			}
			// (a layout places its items itself)
			("Position", _) => {
				if !laid_out {
					edits.hide(referent);
				}
				edits.set(referent, "Position", nothing);
			}
			// clamped to 0..1, NaN draws nothing
			("AnchorPoint", Variant::Vector2(anchor)) => {
				if !laid_out && (anchor.x.is_nan() || anchor.y.is_nan()) {
					edits.hide(referent);
				}
				let side = |value: f32| if value.is_finite() { value } else if value == f32::INFINITY { 1.0 } else { 0.0 };
				edits.set(referent, "AnchorPoint", Vector2::new(side(anchor.x), side(anchor.y)));
			}
			("Rotation", _) => {
				if !laid_out {
					edits.hide(referent);
				}
				edits.set(referent, "Rotation", Variant::Float32(0.0));
			}
			("BackgroundTransparency" | "ImageTransparency" | "GroupTransparency" | "ScrollBarImageTransparency", &Variant::Float32(value)) => {
				let name = ["BackgroundTransparency", "ImageTransparency", "GroupTransparency", "ScrollBarImageTransparency"].into_iter().find(|known| *known == name.as_str()).unwrap_or("BackgroundTransparency");
				edits.set(referent, name, Variant::Float32(clamped_unit(value)));
			}
			// text with any of the three is not drawn
			("TextTransparency", _) => edits.set(referent, "TextTransparency", Variant::Float32(1.0)),
			("TextStrokeTransparency", _) => edits.set(referent, "TextStrokeTransparency", Variant::Float32(1.0)),
			("TextSize", _) => edits.set(referent, "TextSize", Variant::Float32(1.0)),
			("LineHeight", _) => edits.set(referent, "LineHeight", Variant::Float32(1.0)),
			("CanvasPosition", _) if class == "ScrollingFrame" => edits.set(referent, "CanvasPosition", Vector2::new(0.0, 0.0)),
			("CanvasSize", _) if class == "ScrollingFrame" => edits.set(referent, "CanvasSize", nothing),
			_ => {}
		}
	}
}
