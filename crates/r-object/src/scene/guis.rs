//! SurfaceGuis and BillboardGuis (notes/render.md "GUIs"): where each one draws and how it is lit;
//! and the ScreenGuis of a PlayerGui, drawn over the finished image ("ScreenGuis"). Their 2D content
//! is the GUI's own subtree, which r-interface lays out and rasterises (render::guis).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use glam::{Affine3A, Vec3};
use rbx_dom_weak::types::{BrickColor, ContentType, Ref, Variant};
use rbx_dom_weak::{Instance, InstanceBuilder, WeakDom};
use serde::Serialize;

/// A GUI skipped during extraction, view planning, or rendering, with the reason why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkippedGui {
	pub path: String,
	pub reason: String,
}

/// Which GUIs a render or clip drew and which it skipped (recorded in `summary.json`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GuiReport {
	pub drawn: Vec<String>,
	pub skipped: Vec<SkippedGui>,
}

impl GuiReport {
	/// Marks `path` as drawn; removes any earlier skipped entry for the same path (a GUI drawn in
	/// at least one view or frame is reported under `drawn`).
	pub fn record_drawn(&mut self, path: impl Into<String>) {
		let path = path.into();
		self.skipped.retain(|entry| entry.path != path);
		if !self.drawn.contains(&path) {
			self.drawn.push(path);
		}
	}

	/// Marks `path` as skipped with `reason`, unless it was already drawn or already recorded as skipped.
	pub fn record_skipped(&mut self, path: impl Into<String>, reason: impl Into<String>) {
		let path = path.into();
		if self.drawn.contains(&path) || self.skipped.iter().any(|entry| entry.path == path) {
			return;
		}
		self.skipped.push(SkippedGui { path, reason: reason.into() });
	}

	/// Merges another view's or frame's report into this one (`drawn` takes precedence over `skipped`).
	pub fn merge(&mut self, other: &Self) {
		for path in &other.drawn {
			self.record_drawn(path.clone());
		}
		for entry in &other.skipped {
			self.record_skipped(entry.path.clone(), entry.reason.clone());
		}
	}
}

use super::environment::ViewportLighting;
use super::load::Document;
use super::{Scene, beams, props};

/// Per `Enum.NormalId`: the face's normal and the canvas's right and down directions in the part's
/// space. The side faces run like decals; Top and Bottom are turned a quarter, their canvas's right
/// along -Z (gui-surface-basics: block-face0..5, turned-face1).
pub const FACE_NORMAL: [Vec3; 6] = [Vec3::X, Vec3::Y, Vec3::Z, Vec3::NEG_X, Vec3::NEG_Y, Vec3::NEG_Z];
pub const FACE_RIGHT: [Vec3; 6] = [Vec3::NEG_Z, Vec3::NEG_Z, Vec3::X, Vec3::Z, Vec3::NEG_Z, Vec3::NEG_X];
pub const FACE_DOWN: [Vec3; 6] = [Vec3::NEG_Y, Vec3::X, Vec3::NEG_Y, Vec3::NEG_Y, Vec3::NEG_X, Vec3::NEG_Y];

/// A GUI's pruned 2D DOM subtree held in memory beside [`Gui::content`]: its `WeakDom` and root GUI
/// referent, so an in-process `r-interface` can assemble its atlas directly from the DOM without decoding
/// [`Gui::content`]'s `.rbxm` bytes back. Transparent to `PartialEq` and `Debug` because [`Gui::content`]
/// already identifies the exact same subtree bytes.
#[derive(Clone)]
pub struct GuiDom {
	pub dom: Arc<WeakDom>,
	pub root: Ref,
}

impl PartialEq for GuiDom {
	fn eq(&self, _other: &Self) -> bool {
		true
	}
}

impl std::fmt::Debug for GuiDom {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str("GuiDom(..)")
	}
}

#[derive(Clone, Debug, PartialEq)]
pub struct Gui {
	pub path: String,
	pub kind: GuiKind,
	/// The GUI instance and its descendants as a binary model (references outside it cleared): what
	/// r-interface draws.
	pub content: Arc<Vec<u8>>,
	/// The pruned 2D GUI subtree (`subtree_gui_only`) kept in memory beside `content` so an
	/// in-process `r-interface` can assemble its atlas directly from the DOM without decoding `.rbxm` bytes.
	pub dom: Option<GuiDom>,
	/// FNV-1a of `content` alone, before folding local-file stamps.
	pub base_content_hash: u64,
	/// FNV-1a of `content`, folded with the stamps of every local image or font file in `local_files`.
	pub content_hash: u64,
	/// Local files referenced by the GUI's encoded subtree (images, sprite sheets, local fonts),
	/// sorted and deduplicated, so cached scenes re-stamp them live on every draw.
	pub local_files: Vec<PathBuf>,
	pub light_influence: f32,
	pub brightness: f32,
	pub always_on_top: bool,
	/// Not drawn farther than this from the camera (studs); 0 or less: no limit.
	pub max_distance: f32,
	/// `ClipsDescendants`.
	pub clips: bool,
	/// `Enum.ZIndexBehavior`: 0 Global, 1 Sibling.
	pub z_index_behavior: u32,
	/// Its ViewportFrames that draw a world (render::guis draws them with r-interface's image of the rest):
	/// windows first, then the framed ones in the order the GUI draws them.
	pub viewports: Vec<Viewport>,
	/// When the GUI's 2D content (after stripping ViewportFrame worlds) is guaranteed to rasterise
	/// to one uniform straight-alpha RGBA pixel across the whole canvas (e.g. a ViewportFrame-only
	/// portal with `BackgroundTransparency = 1`, or a full-screen solid fade `Frame`), avoiding r-interface,
	/// disk I/O and multi-megabyte GPU staging uploads.
	pub solid: Option<[u8; 4]>,
	/// Whether a clipping `BillboardGui`'s 2D subtree is pure scale-only (no pixel offsets, text,
	/// borders, strokes or rotations) so its texture is scale-invariant and can be bucketed in
	/// resolution instead of re-rasterised on every single camera step.
	pub scale_invariant: bool,
}

/// A GUI's ViewportFrame that draws a world.
#[derive(Clone, Debug, PartialEq)]
pub struct Viewport {
	/// The frame's place in its GUI: each GuiObject's Size, Position and AnchorPoint from the GUI's child
	/// down to the frame ([`Viewport::rect`] lays them out in a canvas).
	pub placement: Vec<Placement>,
	/// `ImageColor3` (sRGB 0..1) and the image's opacity, 1 - `ImageTransparency`.
	pub tint: [f32; 4],
	/// Its world as the frame draws it ([`Scene::in_viewport_frame`]: the frame's own light).
	pub scene: Arc<Scene>,
	pub kind: ViewportKind,
	/// Its UICorner's CornerRadius (scale, offset), which rounds its world's corners as it rounds its
	/// background; `None` without one.
	pub corner_radius: Option<[f32; 2]>,
	/// Its Rotation (degrees, clockwise): a Roblox client turns its picture with its background, as one
	/// layer, about the frame's centre (fixtures/screen-guis.luau "vp-rotation").
	pub rotation: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ViewportKind {
	/// A SurfaceGui's window into another space: a world posed round the part the GUI lies on, whose
	/// camera follows the player's every frame so that the face shows that world as if seen through it
	/// (a rift or a portal; EgoMoose's ViewportWindow is a public example). Drawn so: its world as the view's own camera sees it,
	/// inside the frame's rect, over the GUI's image.
	Window,
	/// What Roblox's ViewportFrame draws: its world through its own camera, fitted to the frame and
	/// clipped to it, at the frame's place among what the GUI draws (an emote's portrait of the player in a
	/// BillboardGui behind them, eyes and smoke over it; a ScreenGui's frame over the whole screen whose
	/// camera follows the player's).
	Framed(Framed),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Framed {
	/// Its camera: the CurrentCamera's CFrame (files keep it as CameraCFrame) as components, x y z
	/// R00 R01 R02 ... R22, and its vertical field of view (CameraFieldOfView), degrees.
	pub camera: [f32; 12],
	pub fov: f32,
	/// What the GUI draws over the frame: its content with everything drawn up to and including the
	/// frame drawing none of its own (where each is and what it holds kept), and that content's base
	/// FNV-1a (before local-file stamps); `None` when nothing draws after the frame.
	pub over: Option<(Arc<Vec<u8>>, u64)>,
	/// Local files referenced by `over`'s encoded subtree, sorted and deduplicated.
	pub over_local_files: Vec<PathBuf>,
	/// Its UIGradient, which shades its picture as it shades an image.
	pub gradient: Option<Gradient>,
}

/// A UIGradient: its colour and transparency across the object (r-interface's gradient_plane: `t` 0 to 1 along
/// Rotation's direction over the object's span that way, its middle moved by Offset).
#[derive(Clone, Debug, PartialEq)]
pub struct Gradient {
	pub rotation: f32,
	pub offset: [f32; 2],
	/// Color's keypoints (time, sRGB) and Transparency's (time, value), at most [`GRADIENT_KEYS`] each.
	pub colors: Vec<(f32, [f32; 3])>,
	pub transparency: Vec<(f32, f32)>,
}

/// The keypoints a sequence holds at most (Roblox's limit).
pub const GRADIENT_KEYS: usize = 20;

impl Gradient {
	/// `t` across an object of `size` (any unit) as `a · x + b · y + c`, x and y its fractions right and
	/// down (r-interface's gradient_plane over its rect).
	pub fn plane(&self, size: [f32; 2]) -> [f32; 3] {
		let angle = self.rotation.to_radians();
		let (dx, dy) = (angle.cos(), angle.sin());
		let [width, height] = size.map(|side| side.max(1e-6));
		let span = (if dx.abs() > 1e-9 { width / dx.abs() } else { f32::INFINITY }).min(if dy.abs() > 1e-9 { height / dy.abs() } else { f32::INFINITY });
		let (cx, cy) = ((0.5 + self.offset[0]) * width, (0.5 + self.offset[1]) * height);
		[dx * width / span, dy * height / span, 0.5 - (cx * dx + cy * dy) / span]
	}
}

/// A GuiObject's Size, Position and AnchorPoint.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
	pub size: [f32; 4],
	pub position: [f32; 4],
	pub anchor: [f32; 2],
}

impl Placement {
	fn of(instance: &Instance) -> Self {
		// (a GuiObject's default Size is 100 x 100 pixels)
		Self { size: props::udim2(instance, "Size").unwrap_or([0.0, 100.0, 0.0, 100.0]), position: props::udim2(instance, "Position").unwrap_or([0.0; 4]), anchor: props::vec2(instance, "AnchorPoint", [0.0, 0.0]) }
	}

	/// Its rect (x, y, width, height) inside its parent's.
	fn layout(&self, parent: [f32; 4]) -> [f32; 4] {
		let [size_x, offset_x, size_y, offset_y] = self.size;
		let [position_x, position_offset_x, position_y, position_offset_y] = self.position;
		let (width, height) = (size_x * parent[2] + offset_x, size_y * parent[3] + offset_y);
		let x = parent[0] + position_x * parent[2] + position_offset_x - self.anchor[0] * width;
		let y = parent[1] + position_y * parent[3] + position_offset_y - self.anchor[1] * height;
		[x, y, width, height]
	}
}

impl Viewport {
	/// The frame's rect (x, y, width, height) in a canvas of `canvas` GUI pixels.
	pub fn pixels(&self, canvas: [f32; 2]) -> [f32; 4] {
		self.pixels_within([0.0, 0.0, canvas[0], canvas[1]])
	}

	/// The frame's rect (x, y, width, height) when its GUI is laid out in `layout` (x, y, width, height in
	/// GUI pixels of a larger canvas: a ScreenGui's inset canvas within the view).
	pub fn pixels_within(&self, layout: [f32; 4]) -> [f32; 4] {
		self.placement.iter().fold(layout, |rect, placement| placement.layout(rect))
	}

	/// The frame's rect in canvas fractions: left, top, right, bottom.
	pub fn rect(&self, canvas: [f32; 2]) -> [f32; 4] {
		self.rect_within([0.0, 0.0, canvas[0], canvas[1]], canvas)
	}

	/// [`Viewport::rect`] with the GUI laid out in `layout` within `canvas` ([`Viewport::pixels_within`]).
	pub fn rect_within(&self, layout: [f32; 4], canvas: [f32; 2]) -> [f32; 4] {
		let [x, y, width, height] = self.pixels_within(layout);
		[x / canvas[0], y / canvas[1], (x + width) / canvas[0], (y + height) / canvas[1]]
	}

	/// Its corners' radius in canvas fractions (across, down), as r-interface rounds the background: the scale of
	/// the frame's shorter side plus the offset, at most half that side; zero without a UICorner.
	pub fn corner(&self, canvas: [f32; 2]) -> [f32; 2] {
		self.corner_within([0.0, 0.0, canvas[0], canvas[1]], canvas)
	}

	/// [`Viewport::corner`] with the GUI laid out in `layout` within `canvas` ([`Viewport::pixels_within`]).
	pub fn corner_within(&self, layout: [f32; 4], canvas: [f32; 2]) -> [f32; 2] {
		let Some([scale, offset]) = self.corner_radius else {
			return [0.0, 0.0];
		};
		let [_, _, width, height] = self.pixels_within(layout);
		let shortest = width.min(height).max(0.0);
		let radius = (scale * shortest + offset).clamp(0.0, shortest / 2.0);
		[radius / canvas[0].max(1e-6), radius / canvas[1].max(1e-6)]
	}
}

#[derive(Clone, Debug, PartialEq)]
pub enum GuiKind {
	Surface(SurfaceGui),
	Billboard(BillboardGui),
	Screen(ScreenGui),
	/// A Humanoid's name and health over its head ([`NameTag`]).
	NameTag(NameTag),
	/// Roblox's own GUI over a recording of play (top bar, player list, health bar: [`super::chrome`]), drawn over every
	/// ScreenGui; its content is the fixture r-interface runs to draw it.
	Chrome(super::chrome::Chrome),
}

/// A Humanoid's name, and its health bar, over its head as a Roblox client draws them (0.747,
/// fixtures/name-tags.luau; notes/render.md "Names over heads"): SourceSans in white with a dark edge, 24,
/// 18 or 12 pixels by the camera's distance, its line ending two pixels above a point 1.5 studs over the
/// head's centre, the bar under that point; over the finished image (no light, no post effect, nearer over
/// farther), fading out over the last tenth of its distance from the [`Viewer`], and not at all while a
/// part a ray can hit stands between the camera and the head.
#[derive(Clone, Debug, PartialEq)]
pub struct NameTag {
	/// Its head's centre.
	pub head: Vec3,
	/// Drawn within this distance (studs): its own NameDisplayDistance with DisplayDistanceType Subject,
	/// else the viewer's (without a [`Viewer`], a default Humanoid's 100).
	pub name_distance: f32,
	/// The bar within this distance (HealthDisplayDistance, as `name_distance`).
	pub health_distance: f32,
	/// DisplayDistanceType Subject: shown within its own distances, whatever the viewer's.
	pub subject: bool,
	/// The local player the scene was recorded for ([`viewer`]); `None`: no local player known (a
	/// model, a place, an older recording or a server's), and the camera stands in for one.
	pub viewer: Option<Arc<Viewer>>,
	/// The bar's share, Health / MaxHealth, when its HealthDisplayType shows one (AlwaysOn, or
	/// DisplayWhenDamaged below MaxHealth).
	pub health: Option<f32>,
	/// The model holding the Humanoid: its own parts never hide its name.
	pub model: Ref,
	/// Its canvas at each text size ([`NAME_SIZES`]), GUI pixels; the point over the head is its centre.
	pub canvases: [[f32; 2]; 3],
	/// What r-interface draws at each text size, without the bar then with it (when `health` is some): each
	/// content and its FNV-1a.
	pub contents: Vec<(Arc<Vec<u8>>, u64)>,
	/// Its text and the colour it is drawn in: white, or a player's TeamColor while on a team ([`tag_team`]).
	pub text: String,
	pub color: [f32; 3],
	/// The parts a ray can hit (CanCollide or CanQuery) in the scene, shared by its name tags.
	pub occluders: Arc<Vec<Occluder>>,
}

/// The local player a client draws name tags for (a recording's `~Players`: a root Players holding the
/// Player, its Character a reference a playback sets over time; [`viewer`]). A client measures each
/// tag's distances from its character's Head, takes the viewer's NameDisplayDistance and
/// HealthDisplayDistance for DisplayDistanceType Viewer, hides names behind parts as its Humanoid's
/// NameOcclusion says ([`Occlusion`]), and never shows its character's own name (0.747,
/// fixtures/name-tags.luau "viewer"; notes/render.md "Names over heads").
#[derive(Clone, Debug, PartialEq)]
pub struct Viewer {
	/// Its character (`Ref::none()`: no character in the world).
	pub model: Ref,
	/// Its character's Head's centre; `None` (no character, or one without a Head): the client
	/// measures from the camera.
	pub head: Option<Vec3>,
	/// Its Humanoid's NameDisplayDistance and HealthDisplayDistance (a default Humanoid's 100 without one).
	pub name_distance: f32,
	pub health_distance: f32,
	/// Its Humanoid's NameOcclusion (OccludeAll, the default, without one).
	pub occlusion: Occlusion,
	/// Its team ([`Side`]).
	pub side: Side,
	/// The other players' characters in the world and their teams (a recording keeps every player since r-engine R1).
	pub others: Vec<(Ref, Side)>,
}

/// Which names a viewer's NameOcclusion hides behind a part a ray can hit (fixtures/name-tags.luau "viewer").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Occlusion {
	/// NoOcclusion: none.
	None,
	/// EnemyOcclusion: an enemy's character's ([`Side::enemies`]); a rig no player has stands on the Neutral side
	/// ([`Side::NOBODY`]): an enemy of a viewer on a team, not of a Neutral one.
	Enemies,
	/// OccludeAll: every name.
	All,
}

/// A player's team as a client tells enemies and names' colours by: Neutral, else its TeamColor (a BrickColor number).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Side {
	pub neutral: bool,
	pub team_color: u16,
}

impl Side {
	/// A rig no player has: a 0.747 client hides its name under EnemyOcclusion from a viewer on a team (Bright red,
	/// Bright blue, or a TeamColor no Team has) and shows it to a Neutral one, as a Neutral player's.
	pub const NOBODY: Side = Side { neutral: true, team_color: 194 };

	/// Whether two players are enemies (a 0.747 client, the other player a second client that joined, and one made by a
	/// script alike): TeamColors that differ; or one Neutral and one not; not two Neutral ones, nor two of one TeamColor.
	/// The colours decide, not the Teams: two players whose TeamColors no Team has (Team nil, Neutral false) are enemies
	/// when the colours differ.
	pub fn enemies(self, other: Side) -> bool {
		self.neutral != other.neutral || (!self.neutral && self.team_color != other.team_color)
	}

	/// Its team's colour (0..1 components) in a name; none while Neutral.
	pub fn color(self) -> Option<[f32; 3]> {
		if self.neutral {
			return None;
		}
		let rgb = BrickColor::from_number(self.team_color)?.to_color3uint8();
		Some([rgb.r, rgb.g, rgb.b].map(|value| value as f32 / 255.0))
	}

	fn of(player: &Instance) -> Side {
		let team_color = match player.properties.get(&rbx_dom_weak::ustr("TeamColor")) {
			Some(Variant::BrickColor(color)) => *color as u16,
			Some(Variant::Int32(number)) => *number as u16,
			Some(Variant::Int64(number)) => *number as u16,
			// (a playback sets it as a number)
			Some(Variant::Float32(number)) => *number as u16,
			Some(Variant::Float64(number)) => *number as u16,
			_ => 194,
		};
		Side { neutral: props::bool(player, "Neutral", true), team_color }
	}
}

/// The Players under a root Players (a client's recording: its first the local one).
fn recorded_players(document: &Document) -> Vec<&Instance> {
	let dom = &document.dom;
	let players = dom.root().children().iter().copied().find(|&child| dom.get_by_ref(child).is_some_and(|instance| instance.class == "Players"));
	let children = players.and_then(|players| dom.get_by_ref(players)).map(|players| players.children().to_vec()).unwrap_or_default();
	children.into_iter().filter_map(|child| dom.get_by_ref(child)).filter(|instance| instance.class == "Player").collect()
}

/// The team of the player whose character `model` is.
fn player_side(document: &Document, model: Ref) -> Option<Side> {
	recorded_players(document).into_iter().find(|player| props::reference(player, "Character") == Some(model)).map(Side::of)
}

impl Viewer {
	/// Whether a part on the camera's line hides the name of the Humanoid in `model`.
	pub fn occludes(&self, model: Ref) -> bool {
		match self.occlusion {
			Occlusion::None => false,
			Occlusion::All => true,
			Occlusion::Enemies => {
				let side = self.others.iter().find(|&&(character, _)| character == model).map_or(Side::NOBODY, |&(_, side)| side);
				side.enemies(self.side)
			}
		}
	}
}

/// The local player's viewer at the document's moment, if the document names one: the first Player in
/// a root Players (a client's recording keeps it as `~Players`), its Character if drawn in the world,
/// and the other Players' characters with their teams.
pub fn viewer(document: &Document) -> Option<Viewer> {
	let dom = &document.dom;
	let mut all = recorded_players(document).into_iter();
	let player = all.next()?;
	let character = props::reference(player, "Character").filter(|&model| beams::drawn(document, model));
	let holder = character.and_then(|model| dom.get_by_ref(model));
	let child = |test: &dyn Fn(&Instance) -> bool| holder.and_then(|holder| holder.children().iter().filter_map(|&child| dom.get_by_ref(child)).find(|child| test(child)));
	let head = child(&|child| child.name == "Head" && props::is_a(child, "BasePart")).and_then(part_box).map(|(centre, _)| centre);
	let humanoid = child(&|child| child.class == "Humanoid");
	// Enum.NameOcclusion: NoOcclusion 0, EnemyOcclusion 1, OccludeAll 2
	let (name_distance, health_distance, occlusion) = match humanoid {
		Some(humanoid) => (
			props::f32(humanoid, "NameDisplayDistance", 100.0),
			props::f32(humanoid, "HealthDisplayDistance", 100.0),
			match props::enum_value(humanoid, "NameOcclusion", 2) {
				0 => Occlusion::None,
				1 => Occlusion::Enemies,
				_ => Occlusion::All,
			},
		),
		None => (100.0, 100.0, Occlusion::All),
	};
	let others = all.filter_map(|other| Some((props::reference(other, "Character").filter(|&model| beams::drawn(document, model))?, Side::of(other)))).collect();
	Some(Viewer { model: character.unwrap_or_else(Ref::none), head, name_distance, health_distance, occlusion, side: Side::of(player), others })
}

/// What of a name tag a draw shows ([`NameTag::content`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TagPart {
	Name,
	NameAndBar,
	/// The bar alone (a client shows it within HealthDisplayDistance when the name is past its own).
	Bar,
}

/// A part a ray can hit, as a box (a ball as a sphere), and the character model it belongs to.
#[derive(Clone, Debug, PartialEq)]
pub struct Occluder {
	pub frame: Affine3A,
	pub half: Vec3,
	pub ball: bool,
	pub owner: Ref,
}

/// A name's text sizes (GUI pixels) nearer than 20 studs, than 50, and farther (fixtures/name-tags.luau:
/// SourceSans's widths at 24, 18 and 12; the bar 4 times the size plus 6 wide).
pub const NAME_SIZES: [f32; 3] = [24.0, 18.0, 12.0];

/// How far over the head's centre the name's point lies (studs).
pub const NAME_RISE: f32 = 1.5;

impl NameTag {
	/// Its text size ([`NAME_SIZES`]) at a camera `distance` from the head.
	pub fn size(distance: f32) -> usize {
		if distance < 20.0 {
			0
		} else if distance < 50.0 {
			1
		} else {
			2
		}
	}

	/// Its opacity at `distance` from the camera within `limit`, with no local player known: whole, then
	/// fading out over the last tenth (fixtures/name-tags.luau, the client's local character two studs
	/// behind the camera: at a limit of 100 the text's white reads 212 / 135 / 54 of 255 at 91 / 94 / 97
	/// studs, at 50 163 at 46: (limit - 0.8 - distance) / (0.1 · limit)).
	pub fn fade(distance: f32, limit: f32) -> f32 {
		if limit <= 0.0 {
			return 0.0;
		}
		((limit - 0.8 - distance) / (0.1 * limit)).clamp(0.0, 1.0)
	}

	/// Its opacity at `distance` from a [`Viewer`]'s Head (or from the camera when the viewer has no
	/// character) within `limit`: (limit - distance) / (0.1 · limit) (fixtures/name-tags.luau "viewer":
	/// the local character 88-102 studs from a rig 15 studs before the camera, upright, laid with its head
	/// towards the rig and away from it: from its Head the three poses agree within 0.02, from its root
	/// they lie 2.4 studs apart; limits 100 and 50, Subject and HealthDisplayDistance alike; without a
	/// character the same from the camera at 80-100 studs).
	pub fn viewer_fade(distance: f32, limit: f32) -> f32 {
		if limit <= 0.0 {
			return 0.0;
		}
		((limit - distance) / (0.1 * limit)).clamp(0.0, 1.0)
	}

	/// What r-interface draws at text size `size`: the name, the name with its bar, or the bar alone.
	pub fn content(&self, size: usize, part: TagPart) -> Option<&(Arc<Vec<u8>>, u64)> {
		match (part, self.health.is_some()) {
			(TagPart::Name, false) => self.contents.get(size),
			(TagPart::Name, true) => self.contents.get(size * 3),
			(TagPart::NameAndBar, true) => self.contents.get(size * 3 + 1),
			(TagPart::Bar, true) => self.contents.get(size * 3 + 2),
			_ => None,
		}
	}

	/// Whether a part a ray can hit (not its own model's) stands between `eye` and the head
	/// (fixtures/name-tags.luau: a board over the line to the head hides the name, one over the name
	/// alone does not; half transparent it still hides, CanCollide and CanQuery off it does not).
	pub fn hidden(&self, eye: Vec3) -> bool {
		let span = self.head - eye;
		let length = span.length();
		if length <= 1e-4 {
			return false;
		}
		let direction = span / length;
		self.occluders.iter().filter(|occluder| occluder.owner != self.model).any(|occluder| {
			let inverse = occluder.frame.inverse();
			let origin = inverse.transform_point3(eye);
			let towards = inverse.transform_vector3(direction);
			let hit = if occluder.ball {
				let radius = occluder.half.min_element();
				let b = origin.dot(towards);
				let c = origin.length_squared() - radius * radius;
				let disc = b * b - c;
				(disc >= 0.0).then(|| -b - disc.sqrt())
			} else {
				let mut near = f32::NEG_INFINITY;
				let mut far = f32::INFINITY;
				let mut missed = false;
				for axis in 0..3 {
					if towards[axis].abs() < 1e-9 {
						missed |= origin[axis].abs() > occluder.half[axis];
						continue;
					}
					let (a, b) = ((-occluder.half[axis] - origin[axis]) / towards[axis], (occluder.half[axis] - origin[axis]) / towards[axis]);
					near = near.max(a.min(b));
					far = far.min(a.max(b));
				}
				(!missed && near <= far && far > 0.0).then_some(near.max(0.0))
			};
			hit.is_some_and(|at| at < length)
		})
	}
}

/// Health's colour on the bar (display values): green over 80 %, red under 10 %, between them Shepard's
/// inverse-square interpolation of red at 10 %, yellow at 50 % and green at 80 % (fixtures/name-tags.luau:
/// (36, 251, 102) at 75 %, (250, 235, 0) at 50 %, (242, 91, 5) at 25 %, (255, 28, 0) at 10 % and 0).
pub fn health_colour(share: f32) -> [f32; 3] {
	const POINTS: [(f32, [f32; 3]); 3] = [(0.1, [255.0, 28.0, 0.0]), (0.5, [250.0, 235.0, 0.0]), (0.8, [27.0, 252.0, 107.0])];
	if share < 0.1 {
		return POINTS[0].1;
	}
	if share > 0.8 {
		return POINTS[2].1;
	}
	let mut sum = [0.0f32; 3];
	let mut weights = 0.0;
	for (at, colour) in POINTS {
		let distance = share - at;
		if distance == 0.0 {
			return colour;
		}
		let weight = 1.0 / (distance * distance);
		for channel in 0..3 {
			sum[channel] += weight * colour[channel];
		}
		weights += weight;
	}
	sum.map(|value| value / weights)
}

/// A name tag's canvas at a text size: wide enough for the name, the point over the head at its centre.
fn name_canvas(name: &str, size: f32) -> [f32; 2] {
	let width = (size * (0.6 * name.chars().count() as f32 + 2.0)).max(4.0 * size + 16.0);
	[(width / 2.0).ceil() * 2.0, 2.0 * (2.0 * size + 10.0)]
}

/// The name's edge: a text stroke at half transparency (fixtures/name-tags.luau). In a 0.747 client one stroke copy
/// over a white wall reads 152 and two overlapping ones 100 (grey 49 at alpha 0.5: 152.0 and 100.5), the light edge
/// over black 114 and 171 (227 at 0.5: 113.5 and 170.3). A joined player's name at 24, 18 and 12 pixels, white and
/// in five TeamColors, before black, white and grey walls (54 cases, two sessions alike to the byte): every pixel of
/// the name within 2 of 255 (0.45, fitted on 18-pixel names before, left up to 12 where the edge meets a wall unlike it).
const NAME_STROKE_TRANSPARENCY: f32 = 0.5;
const NAME_STROKE_GREY: f32 = 49.0 / 255.0;

/// A name's edge: a dark grey one ([`NAME_STROKE_GREY`]), or a light one (227 of 255) under a dark text, its team's
/// colour: where R + 0.8 G + 0.3 B (0..1) is under 0.794. Weights and bound were fitted on the 128 colours of
/// BrickColor.palette in a 0.747 client and then told the edge of all 80 other BrickColors too; the client's own formula
/// is not known.
fn name_edge(color: [f32; 3]) -> f32 {
	if color[0] + 0.8 * color[1] + 0.3 * color[2] < 0.794 { NAME_EDGE_LIGHT } else { NAME_STROKE_GREY }
}

const NAME_EDGE_LIGHT: f32 = 227.0 / 255.0;

/// How far above the point over the head the name's line ends (GUI pixels): its baseline lands 6 / 5 / 4
/// pixels above the point at 24 / 18 / 12 (fixtures/name-tags.luau), the bar's top a pixel above it.
const NAME_LINE_GAP: i32 = 2;

/// What r-interface draws of a name tag at a text size: the name in SourceSans, white with a dark edge, its line
/// ending two pixels above the point over the head, and the health bar from there down (8 pixels: a
/// health-coloured rim with rounded ends, a dark inside with grey ends, the health's share of it filled
/// two pixels tall; fixtures/name-tags.luau, the same pixels at every size but its width, 4 x size + 6);
/// without `text`, the bar alone on the same canvas.
fn name_content(name: &str, size: f32, health: Option<f32>, text: bool, color: [f32; 3]) -> Result<Vec<u8>, rbx_binary::EncodeError> {
	use rbx_dom_weak::types::{Color3, Enum, Font, FontStyle, FontWeight, UDim, UDim2, Vector2};
	let canvas = name_canvas(name, size);
	let mut dom = WeakDom::new(InstanceBuilder::new("DataModel"));
	let root = dom.root_ref();
	let edge = name_edge(color);
	let gui = dom.insert(root, InstanceBuilder::new("BillboardGui").with_name("NameTag").with_property("Size", UDim2::new(UDim::new(0.0, canvas[0] as i32), UDim::new(0.0, canvas[1] as i32))));
	let middle = (canvas[1] / 2.0) as i32;
	if text {
		dom.insert(
			gui,
			InstanceBuilder::new("TextLabel")
				.with_name("Name")
				.with_property("AnchorPoint", Vector2::new(0.5, 1.0))
				.with_property("Position", UDim2::new(UDim::new(0.5, 0), UDim::new(0.0, middle - NAME_LINE_GAP)))
				.with_property("Size", UDim2::new(UDim::new(1.0, 0), UDim::new(0.0, (2.0 * size) as i32)))
				.with_property("BackgroundTransparency", 1.0f32)
				.with_property("Text", name.to_string())
				.with_property("FontFace", Font::new("rbxasset://fonts/families/SourceSansPro.json", FontWeight::Regular, FontStyle::Normal))
				.with_property("TextSize", size)
				.with_property("TextColor3", Color3::new(color[0], color[1], color[2]))
				.with_property("TextStrokeColor3", Color3::new(edge, edge, edge))
				.with_property("TextStrokeTransparency", NAME_STROKE_TRANSPARENCY)
				// Enum.TextYAlignment.Bottom
				.with_property("TextYAlignment", Enum::from_u32(2)),
		);
	}
	if let Some(share) = health {
		let width = (4.0 * size + 6.0) as i32;
		let left = canvas[0] as i32 / 2 - width / 2;
		let top = middle - 1;
		let colour = health_colour(share).map(|value| value / 255.0);
		let rim = Color3::new(colour[0], colour[1], colour[2]);
		let filled = (share.clamp(0.0, 1.0) * (width - 6) as f32).round() as i32;
		let dark = Color3::new(51.0 / 255.0, 50.0 / 255.0, 50.0 / 255.0);
		let grey = Color3::new(100.0 / 255.0, 100.0 / 255.0, 100.0 / 255.0);
		// (x, y, width, height, colour) in the bar's pixels, drawn in this order
		let mut pieces = vec![(3, 1, width - 6, 6, dark), (3, 0, width - 6, 1, rim), (3, 7, width - 6, 1, rim)];
		for (x, inner) in [(0, 1), (width - 1, width - 3)] {
			pieces.extend([(x, 1, 1, 6, rim), (inner, 1, 2, 1, rim), (inner, 6, 2, 1, rim), (inner, 2, 2, 4, grey)]);
		}
		pieces.push((3, 3, filled, 2, rim));
		for (index, (x, y, w, h, colour)) in pieces.into_iter().enumerate() {
			if w <= 0 || h <= 0 {
				continue;
			}
			dom.insert(
				gui,
				InstanceBuilder::new("Frame")
					.with_name(format!("Bar{index}"))
					.with_property("Position", UDim2::new(UDim::new(0.0, left + x), UDim::new(0.0, top + y)))
					.with_property("Size", UDim2::new(UDim::new(0.0, w), UDim::new(0.0, h)))
					.with_property("BackgroundColor3", colour)
					.with_property("BorderSizePixel", 0i32)
					.with_property("ZIndex", index as i32 + 1),
			);
		}
	}
	let mut bytes = Vec::new();
	rbx_binary::to_writer(&mut bytes, &dom, &[gui])?;
	Ok(bytes)
}

/// A name tag's contents ([`NameTag::contents`]) at each text size.
fn tag_contents(name: &str, share: Option<f32>, color: [f32; 3]) -> Result<Vec<(Arc<Vec<u8>>, u64)>, rbx_binary::EncodeError> {
	let mut contents = Vec::new();
	for size in NAME_SIZES {
		// the name, then with the bar, then the bar alone ([`NameTag::content`])
		let parts: &[(Option<f32>, bool)] = if share.is_some() { &[(None, true), (share, true), (share, false)] } else { &[(None, true)] };
		for &(bar, text) in parts {
			let bytes = name_content(name, size, bar, text, color)?;
			let hash = fnv1a(&bytes);
			contents.push((Arc::new(bytes), hash));
		}
	}
	Ok(contents)
}

/// Draws a player's name in its team's colour ([`Side::color`]): the tags of the scene's characters whose player the
/// document names, at the document's moment (the players' roots are read apart from the characters': the tags are
/// recoloured once extracted).
pub fn tag_team(document: &Document, gui: &mut Gui, warnings: &mut Vec<String>) {
	let GuiKind::NameTag(tag) = &mut gui.kind else {
		return;
	};
	let color = player_side(document, tag.model).and_then(Side::color).unwrap_or([1.0; 3]);
	if color == tag.color {
		return;
	}
	match tag_contents(&tag.text, tag.health, color) {
		Ok(contents) => {
			(gui.content, gui.base_content_hash) = contents[0].clone();
			gui.content_hash = gui.base_content_hash;
			tag.color = color;
			tag.contents = contents;
		}
		Err(error) => warnings.push(format!("{}: could not make its name tag in its team's colour: {error}", gui.path)),
	}
}

/// A Humanoid's name tag, as a client draws one over its head ([`NameTag`]), or `None` when it shows
/// none: DisplayDistanceType None, no Head part beside it, a model outside the world.
pub fn name_tag(document: &Document, referent: Ref, instance: &Instance, warnings: &mut Vec<String>) -> Option<Gui> {
	// Viewer 0, Subject 1, None 2
	let kind = props::enum_value(instance, "DisplayDistanceType", 0);
	if kind == 2 {
		return None;
	}
	let model = instance.parent();
	let holder = document.dom.get_by_ref(model)?;
	if !beams::drawn(document, model) {
		return None;
	}
	let head = holder.children().iter().filter_map(|&child| document.dom.get_by_ref(child)).find(|child| child.name == "Head" && props::is_a(child, "BasePart"))?;
	let (centre, _) = part_box(head)?;
	// a Viewer is shown within the viewer's distances (a default Humanoid's without a local player;
	// render::guis takes the Viewer's own when the scene names one)
	let subject = kind == 1;
	let (name_distance, health_distance) = if subject { (props::f32(instance, "NameDisplayDistance", 100.0), props::f32(instance, "HealthDisplayDistance", 100.0)) } else { (100.0, 100.0) };
	let display = props::string(instance, "DisplayName").filter(|name| !name.is_empty()).unwrap_or_else(|| holder.name.to_string());
	let max_health = props::f32(instance, "MaxHealth", 100.0);
	// Health as the file keeps it (a place or model saved by Studio: Health_XML) or a playback sets it (Health): a
	// client's recording keeps the live Health (Health_XML the Health at its first frame, a set of Health where it
	// changes) since it keeps a root ~StarterGui (r-engine R1); an older one wrote the engine's default 0 whatever a script set,
	// and its Humanoids are drawn at full health
	let held = |name: &str| match instance.properties.get(&rbx_dom_weak::ustr(name)) {
		Some(Variant::Float32(value)) => Some(*value),
		Some(Variant::Float64(value)) => Some(*value as f32),
		_ => None,
	};
	let live = !document.play || super::chrome::keeps_live_health(document);
	let health = if live { held("Health").or_else(|| held("Health_XML")).unwrap_or(max_health) } else { max_health };
	// DisplayWhenDamaged 0, AlwaysOn 1, AlwaysOff 2
	let shown = match props::enum_value(instance, "HealthDisplayType", 0) {
		1 => true,
		2 => false,
		_ => health < max_health,
	};
	let share = shown.then(|| if max_health > 0.0 { (health / max_health).clamp(0.0, 1.0) } else { 0.0 });
	let path = document.path_of(referent);
	// (white; its team's colour once it is known whose it is: [`tag_team`])
	let color = [1.0; 3];
	let contents = match tag_contents(&display, share, color) {
		Ok(contents) => contents,
		Err(error) => {
			warnings.push(format!("{path}: could not make its name tag (not drawn): {error}"));
			return None;
		}
	};
	let canvases = NAME_SIZES.map(|size| name_canvas(&display, size));
	let (content, base_content_hash) = contents[0].clone();
	Some(Gui {
		path,
		kind: GuiKind::NameTag(NameTag { head: centre, name_distance, health_distance, subject, viewer: None, health: share, model, canvases, contents, text: display.clone(), color, occluders: Arc::new(Vec::new()) }),
		content,
		dom: None,
		base_content_hash,
		content_hash: base_content_hash,
		local_files: Vec::new(),
		light_influence: 0.0,
		brightness: 1.0,
		always_on_top: true,
		max_distance: 0.0,
		clips: true,
		z_index_behavior: 1,
		viewports: Vec::new(),
		solid: None,
		scale_invariant: false,
	})
}

/// Roblox's own GUI as a GUI the view draws over every other ([`GuiKind::Chrome`]): its content what it shows
/// ([`super::chrome::Chrome::picture`]).
pub fn chrome(chrome: super::chrome::Chrome) -> Gui {
	let content = chrome.picture().into_bytes();
	let hash = fnv1a(&content);
	Gui {
		path: "CoreGui".into(),
		kind: GuiKind::Chrome(chrome),
		content: Arc::new(content),
		dom: None,
		base_content_hash: hash,
		content_hash: hash,
		local_files: Vec::new(),
		light_influence: 0.0,
		brightness: 1.0,
		always_on_top: true,
		max_distance: 0.0,
		clips: true,
		z_index_behavior: 1,
		viewports: Vec::new(),
		solid: None,
		scale_invariant: false,
	}
}

/// The parts a ray can hit at and under `roots` (CanCollide, or CanQuery), for the scene's name tags
/// ([`NameTag::occluders`]), each with the Humanoid's model it belongs to (none: `Ref::none()`).
pub fn occluders(document: &Document, roots: &[Ref]) -> Vec<Occluder> {
	let mut found = Vec::new();
	let mut stack: Vec<(Ref, Ref)> = roots.iter().map(|&root| (root, Ref::none())).collect();
	while let Some((referent, owner)) = stack.pop() {
		let Some(instance) = document.dom.get_by_ref(referent) else {
			continue;
		};
		let owner = if instance.class == "Model" && instance.children().iter().any(|&child| document.dom.get_by_ref(child).is_some_and(|child| child.class == "Humanoid")) { referent } else { owner };
		if props::is_a(instance, "BasePart")
			&& instance.class != "Terrain"
			&& (props::bool(instance, "CanCollide", true) || props::bool(instance, "CanQuery", true))
			&& let Some(cframe) = props::cframe(instance, "CFrame")
		{
			let size = props::vec3(instance, "Size", Vec3::new(4.0, 1.0, 2.0)).abs();
			// Enum.PartType.Ball 0
			let ball = instance.class == "Part" && props::enum_value(instance, "Shape", 1) == 0;
			found.push(Occluder { frame: cframe, half: size * 0.5, ball, owner });
		}
		stack.extend(instance.children().iter().map(|&child| (child, owner)));
	}
	found
}

/// A ScreenGui of a PlayerGui: drawn over the finished image, post effects included, at the view's
/// size (notes/render.md "ScreenGuis").
#[derive(Clone, Debug, PartialEq)]
pub struct ScreenGui {
	pub display_order: i32,
	/// The part of the view its canvas covers (ScreenInsets).
	pub area: ScreenArea,
}

/// The part of the view a ScreenGui's canvas covers, by its ScreenInsets (a Roblox client, 0.747 and
/// 0.748: fixtures/screen-guis.luau "screen", AbsolutePosition and AbsoluteSize read in the client). The
/// canvas is where the GUI is laid out; what lies outside it still draws, over the whole view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenArea {
	/// None and DeviceSafeInsets (IgnoreGuiInset on): the whole view (a desktop has no device insets).
	Whole,
	/// CoreUISafeInsets (IgnoreGuiInset off, the default): below the top bar.
	BelowTopBar,
	/// TopbarSafeInsets: inside the top bar's free band (GuiService.TopbarInset), right of Roblox's buttons.
	TopBar,
}

/// The top bar's height in GUI pixels a ScreenGui below it leaves free: GuiService:GetGuiInset() in a
/// running game (58 in a client running Roblox's core scripts, whatever CoreGui a script turns off or
/// TopbarEnabled; 0.748, fixtures/screen-guis.luau "screen"), 0 in Studio's edit viewport
/// (screen-gui-inset: GetGuiInset 0, 0 and a frame at (0, 0) drawn at the top edge).
pub fn top_bar_inset(play: bool) -> f32 {
	if play { 58.0 } else { 0.0 }
}

/// Where the top bar's free band starts across, in GUI pixels: GuiService.TopbarInset's left edge, the
/// right edge of Roblox's menu button and Unibar. A Roblox client running its core scripts (0.748, at
/// any view size and device scale) reads TopbarInset (164, 0) to (the view's width, 58): the menu button
/// 44 wide at 16, the Unibar 96 wide at 68 holding the menu and chat buttons. With chat turned off
/// (SetCoreGuiEnabled Chat or All false) the Unibar holds one button and the band starts at 120; a
/// recording does not say so, and the default is taken. 0 in Studio's edit viewport, which has no top bar.
pub fn top_bar_buttons_end(play: bool) -> f32 {
	if play { 164.0 } else { 0.0 }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SurfaceGui {
	/// The part the canvas lies on: its CFrame and size (the canvas covers a face of its box, whatever
	/// the part's shape; gui-surface-basics: shapes).
	pub cframe: Affine3A,
	pub size: Vec3,
	/// `Enum.NormalId`.
	pub face: u32,
	/// Canvas size in GUI pixels: CanvasSize, or the face's size times PixelsPerStud.
	pub canvas: [f32; 2],
	pub z_offset: f32,
}

impl SurfaceGui {
	/// The face's width and height in studs (along the canvas's right and down).
	pub fn face_size(&self) -> [f32; 2] {
		face_size(self.size, self.face)
	}

	/// World position of a canvas point (fractions of the canvas, 0..1 right and down).
	pub fn point(&self, u: f32, v: f32) -> Vec3 {
		let face = self.face.min(5) as usize;
		let [width, height] = self.face_size();
		let center = FACE_NORMAL[face] * (self.size.abs().dot(FACE_NORMAL[face].abs()) * 0.5);
		let local = center + FACE_RIGHT[face] * (u - 0.5) * width + FACE_DOWN[face] * (v - 0.5) * height;
		self.cframe.transform_point3(local)
	}

	pub fn normal(&self) -> Vec3 {
		self.cframe.transform_vector3(FACE_NORMAL[self.face.min(5) as usize]).normalize_or_zero()
	}
}

fn face_size(size: Vec3, face: u32) -> [f32; 2] {
	let face = face.min(5) as usize;
	[size.abs().dot(FACE_RIGHT[face].abs()), size.abs().dot(FACE_DOWN[face].abs())]
}

#[derive(Clone, Debug, PartialEq)]
pub struct BillboardGui {
	/// World position of the adornee: a part's centre, an attachment, a model's box's centre (`model_box`).
	pub anchor: Vec3,
	/// The adornee's box as three half axes in world space: its own axes (a part's, a model's box's) times half
	/// its size; zero for attachments (the ExtentsOffset unit, [`BillboardGui::offset`]).
	pub half_axes: [Vec3; 3],
	/// `Size`: x studs, x pixels, y studs, y pixels.
	pub size: [f32; 4],
	/// `SizeOffset`: the billboard moves by these fractions of its size, right and up.
	pub size_offset: [f32; 2],
	/// `StudsOffset`: in the camera's axes (x right, y up, z towards the camera), studs.
	pub camera_offset: Vec3,
	/// `ExtentsOffset`: in the camera's axes, in units of the adornee's box along each ([`BillboardGui::offset`]).
	pub extents_offset: Vec3,
	/// StudsOffsetWorldSpace plus ExtentsOffsetWorldSpace times the box's half size, both in the adornee's own
	/// axes, turned into the world's (studs).
	pub world_offset: Vec3,
}

impl BillboardGui {
	/// Its offset in studs along the camera's axes: StudsOffset, plus ExtentsOffset times how far the adornee's
	/// box reaches along each axis from its centre (the sum of its half axes' lengths along it). A Roblox 0.747
	/// client places a 10 x 1 x 4 part's billboard so: ExtentsOffset (1, 0, 0) 2 studs right when the camera
	/// looks down the part's x axis, (0, 1, 0) 2.57 studs up with the camera 25 degrees down that axis and 4.15
	/// at 50, (0, 0, 1) 5 studs nearer, the part turned about either axis too (30 billboards, within 1.3 px of
	/// this; half the world box, as r-object used, missed by up to 47 px).
	pub fn offset(&self, right: Vec3, up: Vec3, back: Vec3) -> Vec3 {
		let reach = |axis: Vec3| self.half_axes.iter().map(|half| axis.dot(*half).abs()).sum::<f32>();
		self.camera_offset + self.extents_offset * Vec3::new(reach(right), reach(up), reach(back))
	}
}

fn fnv1a(bytes: &[u8]) -> u64 {
	fnv1a_extend(0xcbf29ce484222325u64, bytes)
}

fn fnv1a_extend(mut hash: u64, bytes: &[u8]) -> u64 {
	for &byte in bytes {
		hash ^= byte as u64;
		hash = hash.wrapping_mul(0x100000001b3);
	}
	hash
}

/// If `uri` names a local file (`file://` or a local filesystem path, with optional `#fragment`),
/// returns that file's path.
pub(crate) fn local_file_from_uri(uri: &str) -> Option<PathBuf> {
	let base = uri.trim().split('#').next().unwrap_or("").trim();
	if base.is_empty()
		|| base.starts_with("rbxassetid://")
		|| base.starts_with("rbxasset://")
		|| base.starts_with("http://")
		|| base.starts_with("https://")
	{
		return None;
	}
	match r_object_assets::ContentId::parse(base) {
		Ok(r_object_assets::ContentId::File(path)) => Some(path),
		_ => None,
	}
}

/// Local face files referenced by a local FontFace `.json` (`{"faces":[{"assetId":"..."}]}`).
fn collect_font_json_files(json_path: &Path, out: &mut Vec<PathBuf>) {
	if !json_path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("json")) {
		return;
	}
	let Ok(meta) = std::fs::metadata(json_path) else {
		return;
	};
	if !meta.is_file() || meta.len() > 256 * 1024 {
		return;
	}
	let Ok(bytes) = std::fs::read(json_path) else {
		return;
	};
	let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
		return;
	};
	let parent = json_path.parent();
	for face in value["faces"].as_array().into_iter().flatten() {
		let Some(asset_id) = face["assetId"].as_str() else {
			continue;
		};
		if let Some(path) = local_file_from_uri(asset_id) {
			let resolved = if path.is_relative() {
				parent.map(|dir| dir.join(&path)).unwrap_or(path)
			} else {
				path
			};
			out.push(resolved);
		} else if !asset_id.contains("://")
			&& let Some(dir) = parent
		{
			let candidate = dir.join(asset_id.trim());
			if candidate.is_file() {
				out.push(candidate);
			}
		}
	}
}

/// Walks an already-pruned GUI DOM subtree and returns every local file path referenced by any
/// `Content`, `ContentId`, or `Font` property (images, sprite sheets, local fonts), sorted and
/// deduplicated.
fn collect_local_files(dom: &WeakDom, root: Ref) -> Vec<PathBuf> {
	let mut files = Vec::new();
	let mut stack = vec![root];
	while let Some(current) = stack.pop() {
		let Some(instance) = dom.get_by_ref(current) else {
			continue;
		};
		for value in instance.properties.values() {
			match value {
				Variant::Content(content) => {
					if let ContentType::Uri(uri) = content.value()
						&& let Some(path) = local_file_from_uri(uri)
					{
						files.push(path);
					}
				}
				Variant::ContentId(id) => {
					if let Some(path) = local_file_from_uri(id.as_str()) {
						files.push(path);
					}
				}
				Variant::Font(font) => {
					for uri in std::iter::once(font.family.as_str()).chain(font.cached_face_id.as_deref()) {
						if let Some(path) = local_file_from_uri(uri) {
							collect_font_json_files(&path, &mut files);
							files.push(path);
						}
					}
				}
				_ => {}
			}
		}
		stack.extend(instance.children().iter().copied());
	}
	files.sort();
	files.dedup();
	files
}

/// Folds live [`r_object_assets::FileSnapshot`] stamps for every path in `local_files` into `base_hash`,
/// returning the stamped hash and the snapshots captured for verification before caching r-interface's output.
/// When `local_files` is empty, returns `(base_hash, Vec::new())` without touching the filesystem.
pub fn stamp_gui_hash(base_hash: u64, local_files: &[PathBuf]) -> (u64, Vec<(PathBuf, Option<r_object_assets::FileSnapshot>)>) {
	if local_files.is_empty() {
		return (base_hash, Vec::new());
	}
	let mut hash = fnv1a_extend(base_hash, b"\0gui-local-stamps\0");
	let mut snaps = Vec::with_capacity(local_files.len());
	for path in local_files {
		hash = fnv1a_extend(hash, path.to_string_lossy().as_bytes());
		hash = fnv1a_extend(hash, &[0xff]);
		match r_object_assets::FileStamp::snapshot_file(path) {
			Some(snap) => {
				hash = fnv1a_extend(hash, snap.stamp.key_suffix().as_bytes());
				hash = fnv1a_extend(hash, &[0]);
				snaps.push((path.clone(), Some(snap)));
			}
			None => {
				hash = fnv1a_extend(hash, b"missing\0");
				snaps.push((path.clone(), None));
			}
		}
	}
	(hash, snaps)
}

/// Whether an instance is part of a GUI's 2D content (a GUI object, a UI component, a LayerCollector),
/// not of a ViewportFrame's world.
fn is_gui(instance: &Instance) -> bool {
	props::class_is_a(instance.class.as_str(), "GuiBase") || props::class_is_a(instance.class.as_str(), "UIComponent")
}

/// Inspects a stripped 2D GUI subtree (`subtree_gui_only`, where ViewportFrames are plain Frames
/// without their 3D worlds) for two exact fast paths:
/// 1. `solid`: the entire canvas is guaranteed to rasterise to one uniform straight-alpha RGBA
///    colour (either fully transparent `[0,0,0,0]` or a single full-canvas solid `Frame`).
/// 2. `scale_invariant`: every visible descendant is a pure scale-sized, non-rotated `Frame` or
///    `ImageLabel` with no pixel offsets, borders, strokes, text or layout modifiers.
fn analyze_gui_2d(dom: &WeakDom, root: Ref, allow_solid_fill: bool, allow_scale_invariant: bool) -> (Option<[u8; 4]>, bool) {
	fn has_ui_component(dom: &WeakDom, id: Ref) -> bool {
		dom.get_by_ref(id)
			.is_some_and(|inst| inst.children().iter().any(|&c| dom.get_by_ref(c).is_some_and(|ci| props::class_is_a(ci.class.as_str(), "UIComponent"))))
	}
	// Collect all visible GuiObjects in the subtree (skipping branches with Visible == false).
	let mut visible = Vec::new();
	let mut stack = Vec::new();
	if let Some(root_inst) = dom.get_by_ref(root) {
		stack.extend(root_inst.children().iter().copied());
	}
	let mut root_has_component = false;
	while let Some(id) = stack.pop() {
		let Some(inst) = dom.get_by_ref(id) else {
			continue;
		};
		if props::class_is_a(inst.class.as_str(), "UIComponent") {
			root_has_component = true;
			continue;
		}
		if props::class_is_a(inst.class.as_str(), "GuiObject") {
			if !props::bool(inst, "Visible", true) {
				continue;
			}
			visible.push(id);
			stack.extend(inst.children().iter().copied());
		} else if inst.class == "Folder" {
			stack.extend(inst.children().iter().copied());
		}
	}
	if root_has_component {
		return (None, false);
	}
	// Check if every visible GuiObject draws nothing at all (transparent plain Frame, no border/stroke).
	let all_transparent = visible.iter().all(|&id| {
		let Some(inst) = dom.get_by_ref(id) else {
			return false;
		};
		inst.class == "Frame"
			&& props::f32(inst, "BackgroundTransparency", 0.0) >= 1.0
			&& !has_ui_component(dom, id)
	});
	if all_transparent {
		return (Some([0, 0, 0, 0]), false);
	}
	// Check for a single full-canvas solid-fill Frame (e.g. fullscreen fade Transition.LOADING).
	if allow_solid_fill && visible.len() == 1 {
		if let Some(inst) = dom.get_by_ref(visible[0]) {
			let bg_t = props::f32(inst, "BackgroundTransparency", 0.0);
			let size = props::udim2(inst, "Size").unwrap_or([0.0, 100.0, 0.0, 100.0]);
			let pos = props::udim2(inst, "Position").unwrap_or([0.0; 4]);
			let anchor = props::vec2(inst, "AnchorPoint", [0.0, 0.0]);
			let rot = props::f32(inst, "Rotation", 0.0);
			let border = props::i32(inst, "BorderSizePixel", 1);
			let style = props::enum_value(inst, "Style", 0);
			let auto_size = props::enum_value(inst, "AutomaticSize", 0);
			if inst.class == "Frame"
				&& (0.0..1.0).contains(&bg_t)
				&& size == [1.0, 0.0, 1.0, 0.0]
				&& pos == [0.0, 0.0, 0.0, 0.0]
				&& anchor == [0.0, 0.0]
				&& rot == 0.0
				&& border == 0
				&& style == 0
				&& auto_size == 0
				&& !has_ui_component(dom, visible[0])
			{
				let c = props::color(inst, "BackgroundColor3", glam::Vec3::new(163.0 / 255.0, 162.0 / 255.0, 165.0 / 255.0));
				let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
				return (Some([byte(c.x), byte(c.y), byte(c.z), byte(1.0 - bg_t)]), false);
			}
		}
	}
	// Check if a clipping BillboardGui is pure scale-only (Frame / Stretch ImageLabel, zero pixel offsets).
	let scale_invariant = allow_scale_invariant
		&& !visible.is_empty()
		&& visible.iter().all(|&id| {
			let Some(inst) = dom.get_by_ref(id) else {
				return false;
			};
			if !matches!(inst.class.as_str(), "Frame" | "ImageLabel") {
				return false;
			}
			let size = props::udim2(inst, "Size").unwrap_or([0.0, 100.0, 0.0, 100.0]);
			let pos = props::udim2(inst, "Position").unwrap_or([0.0; 4]);
			let rot = props::f32(inst, "Rotation", 0.0);
			let border = props::i32(inst, "BorderSizePixel", 1);
			let bg_t = props::f32(inst, "BackgroundTransparency", 0.0);
			let auto_size = props::enum_value(inst, "AutomaticSize", 0);
			let size_constraint = props::enum_value(inst, "SizeConstraint", 0);
			let scale_type_ok = inst.class != "ImageLabel" || props::enum_value(inst, "ScaleType", 0) == 0;
			let border_ok = border == 0 || bg_t >= 1.0;
			size[1] == 0.0
				&& size[3] == 0.0
				&& pos[1] == 0.0
				&& pos[3] == 0.0
				&& rot == 0.0
				&& border_ok
				&& auto_size == 0
				&& size_constraint == 0
				&& scale_type_ok
				&& !has_ui_component(dom, id)
		});
	(None, scale_invariant)
}

/// Incremental in-place property patch state for a plain direct-DOM world GUI (`SurfaceGui` or
/// `BillboardGui` with no `ViewportFrame`s, no local files, no nested `LayerCollector`/3D nodes,
/// and `solid.is_none()`). Lets `KeptWalk` patch changed descendant properties directly in `GuiDom`
/// and recompute the exact FNV-1a `base_content_hash` from the earliest dirty DFS node without
/// cloning `WeakDom` or running `replace()`.
pub(crate) struct GuiPatchCache {
	/// Maps each original document descendant `Ref` to `(cloned_ref_in_gui_dom, dfs_order_index)`.
	pub doc_to_order: std::collections::HashMap<Ref, (Ref, usize), foldhash::fast::RandomState>,
	/// Cloned `Ref`s in canonical DFS order.
	order: Vec<Ref>,
	/// DFS ordinals (1-based) for internal `Variant::Ref` / `ContentType::Object` hashing.
	ordinals: std::collections::HashMap<Ref, u32, foldhash::fast::RandomState>,
	/// Running FNV-1a hash state immediately BEFORE hashing `order[i]`.
	prefix_hashes: Vec<u64>,
	allow_solid_fill: bool,
	allow_scale_invariant: bool,
}

#[inline]
fn is_patch_unsafe_variant(val: &Variant) -> bool {
	matches!(val, Variant::Ref(_) | Variant::Content(_) | Variant::ContentId(_) | Variant::Font(_))
}

#[inline]
fn prop_affects_analyze_2d(name: &str) -> bool {
	matches!(
		name,
		"Visible"
			| "BackgroundTransparency"
			| "BackgroundColor3"
			| "Size"
			| "Position"
			| "AnchorPoint"
			| "Rotation"
			| "BorderSizePixel"
			| "Style"
			| "AutomaticSize"
			| "SizeConstraint"
			| "ScaleType"
	)
}

#[inline]
fn hash_f32_gui(h: u64, v: f32) -> u64 {
	let bits = if v == 0.0 { 0u32 } else { v.to_bits() };
	fnv1a_extend(h, &bits.to_le_bytes())
}

#[inline]
fn hash_f64_gui(h: u64, v: f64) -> u64 {
	let bits = if v == 0.0 { 0u64 } else { v.to_bits() };
	fnv1a_extend(h, &bits.to_le_bytes())
}

#[inline]
fn hash_str_gui(h: u64, s: &str) -> u64 {
	let h = fnv1a_extend(h, &(s.len() as u32).to_le_bytes());
	fnv1a_extend(h, s.as_bytes())
}

/// Canonical per-instance FNV-1a step shared by [`hash_gui_dom_and_local_files`] and
/// [`GuiPatchCache::patch_props`] so incremental hashes are guaranteed bit-identical.
#[allow(clippy::too_many_arguments)]
fn hash_gui_node<'a>(
	mut h: u64,
	inst: &'a Instance,
	ordinals: &std::collections::HashMap<Ref, u32, foldhash::fast::RandomState>,
	props_buf: &mut Vec<(&'a str, &'a Variant)>,
	fmt_buf: &mut String,
	mut local_files: Option<&mut Vec<PathBuf>>,
) -> u64 {
	use std::fmt::Write as _;

	h = hash_str_gui(h, inst.class.as_str());
	h = hash_str_gui(h, inst.name.as_str());
	h = fnv1a_extend(h, &(inst.children().len() as u32).to_le_bytes());
	props_buf.clear();
	props_buf.extend(inst.properties.iter().map(|(k, v)| (k.as_str(), v)));
	props_buf.sort_unstable_by(|a, b| a.0.cmp(b.0));
	h = fnv1a_extend(h, &(props_buf.len() as u32).to_le_bytes());
	for &(k, val) in props_buf.iter() {
		h = hash_str_gui(h, k);
		match val {
			Variant::Bool(b) => {
				h = fnv1a_extend(h, &[1, u8::from(*b)]);
			}
			Variant::Int32(n) => {
				h = fnv1a_extend(h, &[2]);
				h = fnv1a_extend(h, &n.to_le_bytes());
			}
			Variant::Int64(n) => {
				h = fnv1a_extend(h, &[3]);
				h = fnv1a_extend(h, &n.to_le_bytes());
			}
			Variant::Float32(v) => {
				h = fnv1a_extend(h, &[4]);
				h = hash_f32_gui(h, *v);
			}
			Variant::Float64(v) => {
				h = fnv1a_extend(h, &[5]);
				h = hash_f64_gui(h, *v);
			}
			Variant::String(s) => {
				h = fnv1a_extend(h, &[6]);
				h = hash_str_gui(h, s.as_str());
			}
			Variant::ContentId(c) => {
				h = fnv1a_extend(h, &[7]);
				h = hash_str_gui(h, c.as_str());
				if let Some(files) = local_files.as_deref_mut()
					&& let Some(path) = local_file_from_uri(c.as_str())
				{
					files.push(path);
				}
			}
			Variant::Content(c) => {
				h = fnv1a_extend(h, &[8]);
				match c.value() {
					ContentType::None => h = fnv1a_extend(h, &[0]),
					ContentType::Uri(u) => {
						h = fnv1a_extend(h, &[1]);
						h = hash_str_gui(h, u);
						if let Some(files) = local_files.as_deref_mut()
							&& let Some(path) = local_file_from_uri(u)
						{
							files.push(path);
						}
					}
					ContentType::Object(r) => {
						h = fnv1a_extend(h, &[2]);
						let ord = ordinals.get(r).copied().unwrap_or(0);
						h = fnv1a_extend(h, &ord.to_le_bytes());
					}
					other => {
						fmt_buf.clear();
						let _ = write!(fmt_buf, "{other:?}");
						h = fnv1a_extend(h, &[3]);
						h = hash_str_gui(h, fmt_buf);
					}
				}
			}
			Variant::Enum(e) => {
				h = fnv1a_extend(h, &[9]);
				h = fnv1a_extend(h, &e.to_u32().to_le_bytes());
			}
			Variant::UDim(u) => {
				h = fnv1a_extend(h, &[10]);
				h = hash_f32_gui(h, u.scale);
				h = fnv1a_extend(h, &u.offset.to_le_bytes());
			}
			Variant::UDim2(u) => {
				h = fnv1a_extend(h, &[11]);
				h = hash_f32_gui(h, u.x.scale);
				h = fnv1a_extend(h, &u.x.offset.to_le_bytes());
				h = hash_f32_gui(h, u.y.scale);
				h = fnv1a_extend(h, &u.y.offset.to_le_bytes());
			}
			Variant::Vector2(v) => {
				h = fnv1a_extend(h, &[12]);
				h = hash_f32_gui(h, v.x);
				h = hash_f32_gui(h, v.y);
			}
			Variant::Vector3(v) => {
				h = fnv1a_extend(h, &[13]);
				h = hash_f32_gui(h, v.x);
				h = hash_f32_gui(h, v.y);
				h = hash_f32_gui(h, v.z);
			}
			Variant::Color3(c) => {
				h = fnv1a_extend(h, &[14]);
				h = hash_f32_gui(h, c.r);
				h = hash_f32_gui(h, c.g);
				h = hash_f32_gui(h, c.b);
			}
			Variant::Color3uint8(c) => {
				h = fnv1a_extend(h, &[15, c.r, c.g, c.b]);
			}
			Variant::Rect(r) => {
				h = fnv1a_extend(h, &[16]);
				h = hash_f32_gui(h, r.min.x);
				h = hash_f32_gui(h, r.min.y);
				h = hash_f32_gui(h, r.max.x);
				h = hash_f32_gui(h, r.max.y);
			}
			Variant::Font(f) => {
				h = fnv1a_extend(h, &[17]);
				h = hash_str_gui(h, &f.family);
				h = fnv1a_extend(h, &(f.weight.as_u16()).to_le_bytes());
				h = fnv1a_extend(h, &[f.style as u8]);
				if let Some(cached) = &f.cached_face_id {
					h = fnv1a_extend(h, &[1]);
					h = hash_str_gui(h, cached);
				} else {
					h = fnv1a_extend(h, &[0]);
				}
				if let Some(files) = local_files.as_deref_mut() {
					for uri in std::iter::once(f.family.as_str()).chain(f.cached_face_id.as_deref()) {
						if let Some(path) = local_file_from_uri(uri) {
							collect_font_json_files(&path, files);
							files.push(path);
						}
					}
				}
			}
			Variant::ColorSequence(seq) => {
				h = fnv1a_extend(h, &[18]);
				h = fnv1a_extend(h, &(seq.keypoints.len() as u32).to_le_bytes());
				for kp in &seq.keypoints {
					h = hash_f32_gui(h, kp.time);
					h = hash_f32_gui(h, kp.color.r);
					h = hash_f32_gui(h, kp.color.g);
					h = hash_f32_gui(h, kp.color.b);
				}
			}
			Variant::NumberSequence(seq) => {
				h = fnv1a_extend(h, &[19]);
				h = fnv1a_extend(h, &(seq.keypoints.len() as u32).to_le_bytes());
				for kp in &seq.keypoints {
					h = hash_f32_gui(h, kp.time);
					h = hash_f32_gui(h, kp.value);
					h = hash_f32_gui(h, kp.envelope);
				}
			}
			Variant::NumberRange(r) => {
				h = fnv1a_extend(h, &[20]);
				h = hash_f32_gui(h, r.min);
				h = hash_f32_gui(h, r.max);
			}
			Variant::Ref(r) => {
				h = fnv1a_extend(h, &[21]);
				let ord = ordinals.get(r).copied().unwrap_or(0);
				h = fnv1a_extend(h, &ord.to_le_bytes());
			}
			Variant::BrickColor(bc) => {
				h = fnv1a_extend(h, &[22]);
				h = fnv1a_extend(h, &(*bc as u16).to_le_bytes());
			}
			Variant::BinaryString(b) => {
				let bytes: &[u8] = b.as_ref();
				h = fnv1a_extend(h, &[23]);
				h = fnv1a_extend(h, &(bytes.len() as u32).to_le_bytes());
				h = fnv1a_extend(h, bytes);
			}
			other => {
				fmt_buf.clear();
				let _ = write!(fmt_buf, "{other:?}");
				h = fnv1a_extend(h, &[255]);
				h = hash_str_gui(h, fmt_buf);
			}
		}
	}
	h
}

impl GuiPatchCache {
	/// Patches changed descendant properties directly in `gui`'s `GuiDom` (in place when uniquely
	/// owned) and incrementally recomputes `base_content_hash`/`content_hash` from the earliest
	/// modified DFS node. Returns `false` if any property requires a full GUI re-extract.
	pub(crate) fn patch_props(&mut self, document: &Document, gui: &mut Gui, props: &[(Ref, rbx_dom_weak::Ustr)]) -> bool {
		if !gui.viewports.is_empty() || gui.solid.is_some() || !gui.local_files.is_empty() {
			return false;
		}
		let Some(gui_dom) = gui.dom.as_mut() else {
			return false;
		};
		// Validate all properties before mutating so fallback leaves no half-patched state.
		let mut min_dirty = usize::MAX;
		let mut need_analyze = false;
		for &(doc_ref, name) in props {
			if name.as_str() == "Name" {
				return false;
			}
			let Some(&(clone_ref, ord_idx)) = self.doc_to_order.get(&doc_ref) else {
				return false;
			};
			if ord_idx == 0 {
				return false;
			}
			let Some(src_inst) = document.dom.get_by_ref(doc_ref) else {
				return false;
			};
			let Some(dst_inst) = gui_dom.dom.get_by_ref(clone_ref) else {
				return false;
			};
			if src_inst.properties.get(&name).is_some_and(|value| super::nonfinite::matters(src_inst.class.as_str(), name.as_str(), value))
				|| src_inst.properties.get(&name).is_some_and(is_patch_unsafe_variant)
				|| dst_inst.properties.get(&name).is_some_and(is_patch_unsafe_variant)
			{
				return false;
			}
			if prop_affects_analyze_2d(name.as_str()) {
				need_analyze = true;
			}
			min_dirty = min_dirty.min(ord_idx);
		}
		if min_dirty == usize::MAX {
			return true;
		}
		let Some(dom) = Arc::get_mut(&mut gui_dom.dom) else {
			return false;
		};
		let mut any_changed = false;
		for &(doc_ref, name) in props {
			let &(clone_ref, _) = self.doc_to_order.get(&doc_ref).expect("validated above");
			let src_val = document.dom.get_by_ref(doc_ref).and_then(|inst| inst.properties.get(&name));
			let dst_inst = dom.get_by_ref_mut(clone_ref).expect("validated above");
			if dst_inst.properties.get(&name) != src_val {
				any_changed = true;
				match src_val {
					Some(val) => {
						dst_inst.properties.insert(name, val.clone());
					}
					None => {
						dst_inst.properties.remove(&name);
					}
				}
			}
		}
		if !any_changed {
			return true;
		}
		if need_analyze {
			let (solid, scale_invariant) = analyze_gui_2d(dom, gui_dom.root, self.allow_solid_fill, self.allow_scale_invariant);
			if solid.is_some() {
				return false;
			}
			gui.scale_invariant = scale_invariant;
		}
		let mut h = self.prefix_hashes[min_dirty];
		let mut props_buf: Vec<(&str, &Variant)> = Vec::with_capacity(32);
		let mut fmt_buf = String::new();
		for idx in min_dirty..self.order.len() {
			self.prefix_hashes[idx] = h;
			if let Some(inst) = dom.get_by_ref(self.order[idx]) {
				h = hash_gui_node(h, inst, &self.ordinals, &mut props_buf, &mut fmt_buf, None);
			}
		}
		gui.base_content_hash = h;
		gui.content_hash = h;
		true
	}
}

/// Fast canonical 64-bit FNV-1a hash of a pruned GUI [`WeakDom`] subtree rooted at `root`,
/// simultaneously collecting all referenced local file paths (avoiding a separate DOM traversal).
/// Independent of arbitrary `Ref` IDs (internal `Ref` targets are hashed by DFS ordinal),
/// matching identical GUI trees deterministically without running `rbx_binary::to_writer` LZ4
/// compression.
fn hash_gui_dom_and_local_files(dom: &WeakDom, root: Ref) -> (u64, Vec<PathBuf>) {
	let (h, local_files, _, _, _) = hash_gui_dom_full(dom, root, false);
	(h, local_files)
}

#[allow(clippy::type_complexity)]
fn hash_gui_dom_full(
	dom: &WeakDom,
	root: Ref,
	keep_prefix: bool,
) -> (u64, Vec<PathBuf>, Vec<Ref>, std::collections::HashMap<Ref, u32, foldhash::fast::RandomState>, Vec<u64>) {
	// First assign stable DFS ordinals so internal Ref properties hash identically across clones.
	let mut order: Vec<Ref> = Vec::with_capacity(64);
	let mut ordinals: std::collections::HashMap<Ref, u32, foldhash::fast::RandomState> = std::collections::HashMap::with_capacity_and_hasher(64, Default::default());
	let mut stack = Vec::with_capacity(64);
	stack.push(root);
	while let Some(id) = stack.pop() {
		let Some(inst) = dom.get_by_ref(id) else {
			continue;
		};
		let ord = (order.len() as u32) + 1;
		ordinals.insert(id, ord);
		order.push(id);
		for &child in inst.children().iter().rev() {
			stack.push(child);
		}
	}

	// Domain tag so direct-DOM hashes never collide with `.rbxm` byte hashes.
	let mut h = fnv1a_extend(0xcbf29ce484222325u64, b"R_OBJECT_GUI_DOM_V1\0");
	let mut props_buf: Vec<(&str, &Variant)> = Vec::with_capacity(32);
	let mut fmt_buf = String::new();
	let mut local_files: Vec<PathBuf> = Vec::new();
	let mut prefix_hashes = if keep_prefix { Vec::with_capacity(order.len()) } else { Vec::new() };

	for &id in &order {
		if keep_prefix {
			prefix_hashes.push(h);
		}
		let Some(inst) = dom.get_by_ref(id) else {
			continue;
		};
		h = hash_gui_node(h, inst, &ordinals, &mut props_buf, &mut fmt_buf, Some(&mut local_files));
	}
	if local_files.len() > 1 {
		local_files.sort();
		local_files.dedup();
	}
	(h, local_files, order, ordinals, prefix_hashes)
}

struct GuiContent {
	bytes: Vec<u8>,
	base_hash: u64,
	dom: Option<GuiDom>,
	local_files: Vec<PathBuf>,
	solid: Option<[u8; 4]>,
	scale_invariant: bool,
	patch: Option<GuiPatchCache>,
}

/// The GUI's subtree as a binary model of its own (references to instances outside it cleared) and
/// the local files referenced inside it: what r-interface draws. A ViewportFrame's world is left out: r-interface
/// draws a ViewportFrame's background alone (render::guis draws the world), and a world that moves
/// would otherwise make a new image (a new r-interface call) every frame. When `direct_dom_only` is true,
/// skips `rbx_binary::to_writer` LZ4 serialization and hashes the pruned [`WeakDom`] directly.
fn content(
	document: &Document,
	referent: Ref,
	allow_solid_fill: bool,
	allow_scale_invariant: bool,
	direct_dom_only: bool,
	build_patch: bool,
) -> Result<GuiContent, rbx_binary::EncodeError> {
	let (dom, clone, doc_map, patch_safe_tree) = subtree_gui_only_mapped(document, referent, build_patch);
	let (solid, scale_invariant) = analyze_gui_2d(&dom, clone, allow_solid_fill, allow_scale_invariant);
	let want_patch = build_patch && direct_dom_only && solid.is_none() && patch_safe_tree;
	let (bytes, base_hash, local_files, patch) = if direct_dom_only {
		let (hash, local_files, order, ordinals, prefix_hashes) = hash_gui_dom_full(&dom, clone, want_patch);
		let patch = if want_patch && local_files.is_empty() {
			let mut doc_to_order = std::collections::HashMap::with_capacity_and_hasher(doc_map.len(), Default::default());
			for (doc_ref, clone_ref) in doc_map {
				if let Some(&ord) = ordinals.get(&clone_ref) {
					doc_to_order.insert(doc_ref, (clone_ref, (ord - 1) as usize));
				}
			}
			Some(GuiPatchCache { doc_to_order, order, ordinals, prefix_hashes, allow_solid_fill, allow_scale_invariant })
		} else {
			None
		};
		(Vec::new(), hash, local_files, patch)
	} else {
		let local_files = collect_local_files(&dom, clone);
		let mut bytes = Vec::new();
		rbx_binary::to_writer(&mut bytes, &dom, &[clone])?;
		let hash = fnv1a(&bytes);
		(bytes, hash, local_files, None)
	};
	let gui_dom = solid.is_none().then(|| GuiDom { dom: Arc::new(dom), root: clone });
	Ok(GuiContent { bytes, base_hash, dom: gui_dom, local_files, solid, scale_invariant, patch })
}

/// A world GUI in the form a kept scene holds it, for comparing a kept scene with one read anew: a SurfaceGui or
/// BillboardGui with no ViewportFrame is kept by its pruned DOM's hash, without serialised bytes ([`content`]'s
/// `direct_dom_only`), where a scene read anew serialises it. A GUI drawn as a solid fill has no DOM to hash and is
/// compared by its fill alone.
pub(crate) fn kept_world_form(gui: &mut Gui) {
	if !gui.viewports.is_empty() || !matches!(gui.kind, GuiKind::Surface(_) | GuiKind::Billboard(_)) {
		return;
	}
	let base = gui.dom.as_ref().map_or(0, |dom| hash_gui_dom_and_local_files(&dom.dom, dom.root).0);
	gui.base_content_hash = base;
	gui.content_hash = if gui.dom.is_some() { stamp_gui_hash(base, &gui.local_files).0 } else { 0 };
	gui.content = Arc::new(Vec::new());
}

/// Copies a GUI subtree directly without ViewportFrame worlds and with ViewportFrames rewritten to
/// plain Frames (omitting [`VIEWPORT_ONLY`] properties), matching [`subtree`] + [`encode`] without
/// cloning and immediately destroying potentially large 3D worlds on every frame. Also returns the
/// `doc_ref -> clone_ref` map and whether every descendant is pure 2D (no nested `LayerCollector`,
/// `ViewportFrame`, `BasePart`, `Model`, `Light`, `Bone`, `Decal`, `Texture`, `DataModelMesh`, or
/// `SurfaceAppearance`) so incremental GUI property patching is 100% sound.
#[allow(clippy::type_complexity)]
fn subtree_gui_only_mapped(
	document: &Document,
	referent: Ref,
	check_patch_safe: bool,
) -> (WeakDom, Ref, std::collections::HashMap<Ref, Ref, foldhash::fast::RandomState>, bool) {
	let mut dom = WeakDom::new(InstanceBuilder::new("DataModel"));
	let mut map: std::collections::HashMap<Ref, Ref, foldhash::fast::RandomState> = std::collections::HashMap::with_capacity_and_hasher(64, Default::default());
	let mut patch_safe = check_patch_safe;
	if patch_safe {
		// Ensure no ancestor above the GUI root is another LayerCollector or Lighting/MaterialService.
		let mut anc = document.dom.get_by_ref(referent).map_or(Ref::none(), |i| i.parent());
		while let Some(inst) = document.dom.get_by_ref(anc) {
			if props::class_is_a(inst.class.as_str(), "LayerCollector")
				|| Some(anc) == document.lighting
				|| Some(anc) == document.material_service
			{
				patch_safe = false;
				break;
			}
			anc = inst.parent();
		}
	}
	fn copy(
		src: &WeakDom,
		dst: &mut WeakDom,
		id: Ref,
		parent: Ref,
		is_root: bool,
		map: &mut std::collections::HashMap<Ref, Ref, foldhash::fast::RandomState>,
		patch_safe: &mut bool,
	) -> Option<Ref> {
		let inst = src.get_by_ref(id)?;
		let class = inst.class.as_str();
		let viewport = class == "ViewportFrame";
		if *patch_safe
			&& !is_root
			&& (viewport
				|| props::class_is_a(class, "LayerCollector")
				|| props::is_a(inst, "BasePart")
				|| props::is_a(inst, "Model")
				|| props::is_a(inst, "Light")
				|| props::is_a(inst, "DataModelMesh")
				|| matches!(class, "Bone" | "Attachment" | "Decal" | "Texture" | "SurfaceAppearance" | "Humanoid" | "Clouds" | "Highlight" | "Beam" | "Trail" | "ParticleEmitter"))
		{
			*patch_safe = false;
		}
		let mut builder = InstanceBuilder::new(if viewport { "Frame" } else { class }).with_name(inst.name.as_str());
		for (&k, v) in &inst.properties {
			if viewport && VIEWPORT_ONLY.contains(&k.as_str()) {
				continue;
			}
			builder = builder.with_property(k, v.clone());
		}
		let cloned = dst.insert(parent, builder);
		map.insert(id, cloned);
		for &child in inst.children() {
			if viewport && src.get_by_ref(child).is_some_and(|c| !is_gui(c)) {
				continue;
			}
			copy(src, dst, child, cloned, false, map, patch_safe);
		}
		Some(cloned)
	}
	let root = dom.root_ref();
	let clone = copy(&document.dom, &mut dom, referent, root, true, &mut map, &mut patch_safe).expect("GUI referent exists in document");
	let mut stack = vec![clone];
	while let Some(id) = stack.pop() {
		let Some(inst) = dom.get_by_ref_mut(id) else {
			continue;
		};
		for value in inst.properties.values_mut() {
			if let Variant::Ref(target) = value {
				*target = map.get(target).copied().unwrap_or_else(Ref::none);
			}
		}
		stack.extend_from_slice(inst.children());
	}
	// (what a NaN or an infinity rewrote cannot be patched one property at a time)
	if super::nonfinite::sanitize_gui(&mut dom, clone) {
		patch_safe = false;
	}
	(dom, clone, map, patch_safe)
}

/// A copy of the GUI's subtree in a model of its own, and the copy's referent.
fn subtree(document: &Document, referent: Ref) -> (WeakDom, Ref) {
	let mut dom = WeakDom::new(InstanceBuilder::new("DataModel"));
	let clone = document.dom.clone_into_external(referent, &mut dom);
	let root = dom.root_ref();
	dom.transfer_within(clone, root);
	super::nonfinite::sanitize_gui(&mut dom, clone);
	(dom, clone)
}

/// What only a ViewportFrame has: its world's light and camera, and its image's tint.
const VIEWPORT_ONLY: [&str; 8] = ["Ambient", "LightColor", "LightDirection", "ImageColor3", "ImageTransparency", "CurrentCamera", "CameraCFrame", "CameraFieldOfView"];

/// [`subtree`]'s model as rbx_binary writes it, its ViewportFrames as plain Frames without their
/// worlds: what r-interface draws of them is their background (and what they hold of GUI), the same pixels as
/// a ViewportFrame's, and render::guis draws their worlds. Given a ViewportFrame, r-interface can ask an r-object
/// worker for a picture of each new state of it (its `r-interface-viewport://` images), which nothing here uses.
fn encode(mut dom: WeakDom, clone: Ref) -> Result<(Vec<u8>, Vec<PathBuf>), rbx_binary::EncodeError> {
	let mut worlds = Vec::new();
	let mut frames = Vec::new();
	let mut stack = vec![clone];
	while let Some(current) = stack.pop() {
		let Some(instance) = dom.get_by_ref(current) else {
			continue;
		};
		let viewport = instance.class == "ViewportFrame";
		if viewport {
			frames.push(current);
		}
		for &child in instance.children() {
			if viewport && dom.get_by_ref(child).is_some_and(|child| !is_gui(child)) {
				worlds.push(child);
			} else {
				stack.push(child);
			}
		}
	}
	for world in worlds {
		dom.destroy(world);
	}
	for frame in frames {
		if let Some(instance) = dom.get_by_ref_mut(frame) {
			instance.class = rbx_dom_weak::ustr("Frame");
			for name in VIEWPORT_ONLY {
				instance.properties.remove(&rbx_dom_weak::ustr(name));
			}
		}
	}
	let local_files = collect_local_files(&dom, clone);
	let mut bytes = Vec::new();
	rbx_binary::to_writer(&mut bytes, &dom, &[clone])?;
	Ok((bytes, local_files))
}

/// The GuiObjects under a GUI in the order it draws them, as r-interface draws them (its export's walk): with
/// Sibling ZIndexBehavior each object and then what it holds, siblings by ZIndex then child order;
/// with Global all of them by ZIndex, then that order. A Folder holds its objects where it stands; a
/// hidden object (Visible off) draws nothing of itself or what it holds and is left out.
fn draw_order(dom: &WeakDom, gui: Ref, global: bool) -> Vec<Ref> {
	fn children(dom: &WeakDom, referent: Ref, out: &mut Vec<Ref>) {
		for &child in dom.get_by_ref(referent).map(Instance::children).unwrap_or_default() {
			match dom.get_by_ref(child) {
				Some(instance) if props::class_is_a(instance.class.as_str(), "GuiObject") => out.push(child),
				Some(instance) if instance.class == "Folder" => children(dom, child, out),
				_ => {}
			}
		}
	}
	let z_index = |referent: &Ref| dom.get_by_ref(*referent).map_or(1, |instance| props::i32(instance, "ZIndex", 1));
	fn walk(dom: &WeakDom, referent: Ref, global: bool, z_index: &dyn Fn(&Ref) -> i32, out: &mut Vec<Ref>) {
		let mut list = Vec::new();
		children(dom, referent, &mut list);
		list.retain(|child| dom.get_by_ref(*child).is_some_and(|instance| props::bool(instance, "Visible", true)));
		if !global {
			list.sort_by_key(|child| z_index(child));
		}
		for child in list {
			out.push(child);
			walk(dom, child, global, z_index, out);
		}
	}
	let mut order = Vec::new();
	walk(dom, gui, global, &z_index, &mut order);
	if global {
		order.sort_by_key(|referent| z_index(referent));
	}
	order
}

/// Has a GuiObject draw none of its own, its place and what it holds kept (no layout moves): its
/// background and border, image, text, scroll bars and strokes. A ViewportFrame draws only its
/// background in r-interface, so what draws over two frames with nothing shown between them (an emote
/// portrait's rim and bust) is one content, one image.
fn clear_own(dom: &mut WeakDom, referent: Ref) {
	let strokes: Vec<Ref> = dom.get_by_ref(referent).map(Instance::children).unwrap_or_default().iter().copied().filter(|&child| dom.get_by_ref(child).is_some_and(|child| child.class == "UIStroke")).collect();
	for stroke in strokes {
		if let Some(stroke) = dom.get_by_ref_mut(stroke) {
			stroke.properties.insert(rbx_dom_weak::ustr("Enabled"), Variant::Bool(false));
		}
	}
	let Some(instance) = dom.get_by_ref_mut(referent) else {
		return;
	};
	let clear: &[&str] = match instance.class.as_str() {
		"ImageLabel" | "ImageButton" => &["BackgroundTransparency", "ImageTransparency"],
		"TextLabel" | "TextButton" | "TextBox" => &["BackgroundTransparency", "TextTransparency", "TextStrokeTransparency"],
		"ScrollingFrame" => &["BackgroundTransparency", "ScrollBarImageTransparency"],
		_ => &["BackgroundTransparency"],
	};
	for name in clear {
		instance.properties.insert(rbx_dom_weak::ustr(name), Variant::Float32(1.0));
	}
}

/// What a GUI draws over one of its ViewportFrames (`frame`), as content of its own ([`Framed::over`]):
/// what the GUI draws up to and including the frame draws none of its own. `None` when nothing draws
/// after the frame.
fn over_content(document: &Document, gui: Ref, frame: Ref, global: bool) -> Option<Result<(Vec<u8>, Vec<PathBuf>), rbx_binary::EncodeError>> {
	// the frame's copy, found by its child indices from the GUI
	let mut path = Vec::new();
	let mut current = frame;
	while current != gui {
		let parent = document.dom.get_by_ref(current)?.parent();
		path.push(document.dom.get_by_ref(parent)?.children().iter().position(|&child| child == current)?);
		current = parent;
	}
	let (mut dom, clone) = subtree(document, gui);
	let copy = path.iter().rev().try_fold(clone, |at, &index| dom.get_by_ref(at)?.children().get(index).copied())?;
	let order = draw_order(&dom, clone, global);
	let at = order.iter().position(|&referent| referent == copy)?;
	if at + 1 == order.len() {
		return None;
	}
	for &referent in &order[..=at] {
		clear_own(&mut dom, referent);
	}
	Some(encode(dom, clone))
}

/// A ViewportFrame's UIGradient (an enabled one), as it shades the frame's picture.
fn gradient(document: &Document, frame: &Instance) -> Option<Gradient> {
	let gradient = frame.children().iter().filter_map(|&child| document.dom.get_by_ref(child)).find(|child| child.class == "UIGradient" && props::bool(child, "Enabled", true))?;
	let colors = super::particles::color_keys(gradient, "Color").into_iter().take(GRADIENT_KEYS).map(|(time, color)| (time, color.to_array())).collect();
	let transparency = match props::get(gradient, "Transparency") {
		Some(Variant::NumberSequence(sequence)) => sequence.keypoints.iter().take(GRADIENT_KEYS).map(|key| (key.time, key.value)).collect(),
		_ => vec![(0.0, 0.0)],
	};
	Some(Gradient { rotation: props::f32(gradient, "Rotation", 0.0), offset: props::vec2(gradient, "Offset", [0.0, 0.0]), colors, transparency })
}

/// A ViewportFrame's own camera: its CurrentCamera's CFrame and FieldOfView when the file keeps the
/// reference, else CameraCFrame and CameraFieldOfView, as Roblox files keep the CurrentCamera's (a
/// recording's follow it as the camera moves). `None` without either: Roblox draws a ViewportFrame's
/// world only through a camera.
fn frame_camera(document: &Document, frame: &Instance) -> Option<([f32; 12], f32)> {
	let camera = props::reference(frame, "CurrentCamera").and_then(|camera| document.dom.get_by_ref(camera)).filter(|camera| camera.class == "Camera");
	let (cframe, fov) = match camera {
		Some(camera) => (props::cframe(camera, "CFrame")?, props::f32(camera, "FieldOfView", 70.0)),
		None => (props::cframe(frame, "CameraCFrame")?, props::f32(frame, "CameraFieldOfView", 70.0)),
	};
	let fov = super::nonfinite::instance_field_of_view(fov);
	let m = cframe.matrix3;
	let p = cframe.translation;
	Some(([p.x, p.y, p.z, m.x_axis.x, m.y_axis.x, m.z_axis.x, m.x_axis.y, m.y_axis.y, m.z_axis.y, m.x_axis.z, m.y_axis.z, m.z_axis.z], fov))
}


/// Whether a ViewportFrame's world is a window's: a portal window built the common way (EgoMoose's
/// ViewportWindow) gives its camera a skewed CFrame each frame (its CameraCFrame), whose axes are no
/// longer unit and square, so that the frame shows its world as the player's camera would see it
/// through the face.
fn is_window(document: &Document, frame: Ref) -> bool {
	if skewed_camera(document, frame) {
		return true;
	}
	false
}

/// Whether a ViewportFrame's camera has a skewed CFrame (axes off unit length or square): its
/// CameraCFrame, as files keep the CurrentCamera's (the reference itself is not saved).
fn skewed_camera(document: &Document, frame: Ref) -> bool {
	document.dom.get_by_ref(frame).and_then(|frame| props::cframe(frame, "CameraCFrame")).is_some_and(|cframe| super::playback::skewed(&cframe))
}

/// A GUI's visible ViewportFrames that draw a world ([`Viewport`]), each with its world extracted and
/// lit as the frame lights it (Roblox's defaults: Ambient 200, LightColor 140, LightDirection (-1, -1,
/// -1)): windows (a SurfaceGui's alone, `windows`; another GUI's window is left to r-interface), then the
/// framed ones in the order the GUI draws them, each with what the GUI draws over it. A framed one
/// drawing nothing (no camera, no parts, its image transparent) is left to r-interface, which draws its
/// background.
fn viewports(document: &Document, gui: Ref, windows: bool, global: bool, warnings: &mut Vec<String>) -> Vec<Viewport> {
	let mut found = Vec::new();
	let mut framed = Vec::new();
	let mut stack = vec![(gui, Vec::new())];
	while let Some((referent, placement)) = stack.pop() {
		let Some(instance) = document.dom.get_by_ref(referent) else {
			continue;
		};
		for &child in instance.children() {
			let Some(item) = document.dom.get_by_ref(child) else {
				continue;
			};
			// GUI objects lay out inside their parent's rect; a Folder holds them where it is
			if item.class == "Folder" {
				stack.push((child, placement.clone()));
				continue;
			}
			if !props::class_is_a(item.class.as_str(), "GuiObject") || !props::bool(item, "Visible", true) {
				continue;
			}
			let mut own = placement.clone();
			own.push(Placement::of(item));
			if item.class != "ViewportFrame" {
				stack.push((child, own));
				continue;
			}
			let color = props::color(item, "ImageColor3", Vec3::ONE);
			let opacity = 1.0 - props::f32(item, "ImageTransparency", 0.0).clamp(0.0, 1.0);
			// a window, else the frame's own camera (what draws over it is found once its world draws)
			let window = is_window(document, child);
			let camera = if window {
				if !windows {
					continue;
				}
				None
			} else {
				let Some(camera) = frame_camera(document, item).filter(|_| opacity > 0.0) else {
					continue;
				};
				Some(camera)
			};
			let lighting = ViewportLighting {
				ambient: props::color(item, "Ambient", Vec3::splat(200.0 / 255.0)),
				light_color: props::color(item, "LightColor", Vec3::splat(140.0 / 255.0)),
				light_direction: props::vec3(item, "LightDirection", Vec3::NEG_ONE),
				// a Sky child: the sky's light and reflections in its world (fixtures/screen-guis.luau
				// "vp-sky": in a Roblox client balls under a sky white above read up to 38 levels brighter
				// than without its light)
				sky: super::environment::Environment::from_lighting(&document.dom, item).sky,
			};
			let roots: Vec<Ref> = item.children().iter().copied().filter(|&root| document.dom.get_by_ref(root).is_some_and(|root| !is_gui(root))).collect();
			let mut scene = super::extract::extract_roots(document, &roots);
			scene.in_viewport_frame(lighting);
			warnings.append(&mut scene.warnings);
			// Glass draws as in the world, opaque at Transparency 0 (Studio captures: Glass, Plastic,
			// Neon and five more materials alike in a window). What hides the walls of an
			// effect's rift and crater is their meshes' vertex alpha 0: a hole through the frame's
			// background that still hides what is behind it, their decals drawn over it (render::guis)
			scene.parts.retain(|part| part.transparency < 1.0 || !part.decals.is_empty());
			let (placement, tint, scene) = (own, [color.x, color.y, color.z, opacity], Arc::new(scene));
			let corner_radius = corner_radius(document, item);
			let rotation = props::f32(item, "Rotation", 0.0);
			let Some((camera, fov)) = camera else {
				found.push(Viewport { placement, tint, scene, kind: ViewportKind::Window, corner_radius, rotation });
				continue;
			};
			if scene.parts.is_empty() {
				continue;
			}
			let (over, over_local_files) = match over_content(document, gui, child, global) {
				Some(Ok((bytes, local_files))) => (Some((Arc::new(bytes.clone()), fnv1a(&bytes))), local_files),
				Some(Err(error)) => {
					warnings.push(format!("{}: could not serialise what draws over its ViewportFrame (drawn under its world): {error}", document.path_of(child)));
					(None, Vec::new())
				}
				None => (None, Vec::new()),
			};
			let kind = ViewportKind::Framed(Framed { camera, fov, over, over_local_files, gradient: gradient(document, item) });
			framed.push((child, Viewport { placement, tint, scene, kind, corner_radius, rotation }));
		}
	}
	if !framed.is_empty() {
		let order = draw_order(&document.dom, gui, global);
		framed.sort_by_key(|(frame, _)| order.iter().position(|referent| referent == frame));
		found.extend(framed.into_iter().map(|(_, viewport)| viewport));
	}
	found
}

/// A ViewportFrame's first UICorner's radius (scale, offset): its TopLeftRadius, which files from a
/// current engine keep the radius in (r-interface reads the four corners), else its CornerRadius, else Roblox's
/// default (0, 8).
fn corner_radius(document: &Document, frame: &Instance) -> Option<[f32; 2]> {
	let corner = frame.children().iter().filter_map(|&child| document.dom.get_by_ref(child)).find(|child| child.class == "UICorner")?;
	// what the file holds (props::udim falls back to the reflection database's default)
	let held = |name: &str| match corner.properties.get(&rbx_dom_weak::ustr(name)) {
		Some(rbx_dom_weak::types::Variant::UDim(value)) => Some([value.scale, value.offset as f32]),
		_ => None,
	};
	Some(held("TopLeftRadius").or_else(|| held("CornerRadius")).unwrap_or([0.0, 8.0]))
}

/// A world-space bounding box's half size and centre of a part.
fn part_box(instance: &Instance) -> Option<(Vec3, Vec3)> {
	let cframe = props::cframe(instance, "CFrame")?;
	let size = props::vec3(instance, "Size", Vec3::new(4.0, 1.0, 2.0));
	let extent = Vec3::from(cframe.matrix3.abs() * glam::Vec3A::from(size * 0.5));
	Some((Vec3::from(cframe.translation), extent))
}

/// A Model's box as a Roblox client's `Model:GetBoundingBox()` gives it: turned as the model's pivot
/// ([`beams::model_pivot`]), centred on the box its parts' Size boxes fill in those axes; and its half
/// size. Without parts, the pivot and no size.
fn model_box(document: &Document, referent: Ref) -> (Affine3A, Vec3) {
	let pivot = beams::model_pivot(document, referent);
	let to_pivot = pivot.matrix3.transpose();
	let (mut low, mut high) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
	let mut stack = vec![referent];
	while let Some(current) = stack.pop() {
		let Some(instance) = document.dom.get_by_ref(current) else {
			continue;
		};
		stack.extend(instance.children().iter().copied());
		if !props::is_a(instance, "BasePart") {
			continue;
		}
		let Some(cframe) = props::cframe(instance, "CFrame") else {
			continue;
		};
		// the part's centre in the pivot's axes and how far its box reaches along each
		let half = glam::Vec3A::from(props::vec3(instance, "Size", Vec3::new(4.0, 1.0, 2.0)) * 0.5);
		let centre = Vec3::from(to_pivot * cframe.translation);
		let reach = Vec3::from((to_pivot * cframe.matrix3).abs() * half);
		low = low.min(centre - reach);
		high = high.max(centre + reach);
	}
	if low.x > high.x {
		return (pivot, Vec3::ZERO);
	}
	(Affine3A { matrix3: pivot.matrix3, translation: pivot.matrix3 * glam::Vec3A::from((low + high) * 0.5) }, (high - low) * 0.5)
}

/// Where a BillboardGui sits: its Adornee, else its parent: a part (its CFrame and half its Size), an
/// attachment (its world CFrame, no size) or a model (its box, [`model_box`]). Returns that frame and
/// half size, its offsets' axes and units ([`BillboardGui`]). A Roblox 0.747 client places a billboard
/// on a Model whether the Model is its Adornee or its parent (Adornee nil): at the centre of the box
/// `GetBoundingBox` gives, turned as the pivot (the PrimaryPart's CFrame times its PivotOffset, else
/// WorldPivot), not at the pivot, the PrimaryPart or the parts' world box; at the pivot when the model
/// has no parts; nested models' and Folders' parts count; it follows the parts as they move. Its
/// StudsOffsetWorldSpace and ExtentsOffsetWorldSpace (times half the size) are in the adornee's own
/// axes, a part's, an attachment's or the box's, not the world's; ExtentsOffset counts the box's half
/// axes. Sim probes, two takes each to the pixel: 17 models (turned by their WorldPivot, a PrimaryPart
/// or a turned PivotOffset, pivots moved off the parts, nested, in a Folder, empty, moved by a part, by
/// PivotTo and by WorldPivot) seen from two sides, the anchor within 0.02 studs of the box's centre (the
/// world box missed a turned model's by up to 1.6); offsets on three turned models, a turned part and an
/// attachment within 0.7 px (in world axes, off by 27 to 151 px).
fn billboard_anchor(document: &Document, instance: &Instance) -> Option<(Affine3A, Vec3)> {
	let target = props::reference(instance, "Adornee").unwrap_or_else(|| instance.parent());
	let adornee = document.dom.get_by_ref(target)?;
	if props::is_a(adornee, "BasePart") {
		return Some((props::cframe(adornee, "CFrame")?, props::vec3(adornee, "Size", Vec3::new(4.0, 1.0, 2.0)) * 0.5));
	}
	if props::is_a(adornee, "Attachment") {
		return beams::world_cframe(document, target).map(|cframe| (cframe, Vec3::ZERO));
	}
	// Workspace is a Model by class (unmeasured: not drawn)
	if props::is_a(adornee, "Model") && adornee.class != "Workspace" {
		return Some(model_box(document, target));
	}
	None
}

/// Recomputes only the world placement (`GuiKind::Surface` or `GuiKind::Billboard`) for an
/// already-extracted world GUI when only its adornee/parent transform changed (skipping `.rbxm`
/// serialization, hashing, and `GuiDom` reconstruction). Returns `None` if disabled, invalid, or
/// not a `SurfaceGui`/`BillboardGui` (caller falls back to full [`read`]).
pub(super) fn world_gui_kind(document: &Document, instance: &Instance) -> Option<GuiKind> {
	if !props::bool(instance, "Enabled", true) {
		return None;
	}
	match instance.class.as_str() {
		"SurfaceGui" => {
			let target = props::reference(instance, "Adornee").unwrap_or_else(|| instance.parent());
			let part = document.dom.get_by_ref(target).filter(|part| props::is_a(part, "BasePart"))?;
			if !beams::drawn(document, target) {
				return None;
			}
			let cframe = props::cframe(part, "CFrame")?;
			let size = props::vec3(part, "Size", Vec3::new(4.0, 1.0, 2.0));
			let face = props::enum_value(instance, "Face", 5).min(5);
			let canvas = if props::enum_value(instance, "SizingMode", 0) == 1 {
				let pixels_per_stud = props::f32(instance, "PixelsPerStud", 50.0);
				face_size(size, face).map(|studs| studs * pixels_per_stud)
			} else {
				props::vec2(instance, "CanvasSize", [800.0, 600.0])
			};
			if canvas[0] <= 0.0 || canvas[1] <= 0.0 {
				return None;
			}
			Some(GuiKind::Surface(SurfaceGui { cframe, size, face, canvas, z_offset: props::f32(instance, "ZOffset", 0.0) }))
		}
		"BillboardGui" => {
			let (frame, half) = billboard_anchor(document, instance)?;
			let size = props::udim2(instance, "Size").unwrap_or([0.0; 4]);
			let world_offset = props::vec3(instance, "StudsOffsetWorldSpace", Vec3::ZERO) + props::vec3(instance, "ExtentsOffsetWorldSpace", Vec3::ZERO) * half;
			Some(GuiKind::Billboard(BillboardGui {
				anchor: Vec3::from(frame.translation),
				half_axes: [Vec3::from(frame.matrix3.x_axis) * half.x, Vec3::from(frame.matrix3.y_axis) * half.y, Vec3::from(frame.matrix3.z_axis) * half.z],
				size,
				size_offset: props::vec2(instance, "SizeOffset", [0.0; 2]),
				camera_offset: props::vec3(instance, "StudsOffset", Vec3::ZERO),
				extents_offset: props::vec3(instance, "ExtentsOffset", Vec3::ZERO),
				world_offset: frame.transform_vector3(world_offset),
			}))
		}
		_ => None,
	}
}

/// A SurfaceGui, BillboardGui or ScreenGui as drawn, or `None` when Studio draws nothing for it
/// (recording why in `skipped`).
pub fn read(document: &Document, referent: Ref, instance: &Instance, warnings: &mut Vec<String>, skipped: &mut Vec<SkippedGui>) -> Option<Gui> {
	read_inner(document, referent, instance, warnings, skipped, false, false).map(|(gui, _)| gui)
}

/// Like [`read`], skipping `.rbxm` LZ4 serialization for world GUIs (`SurfaceGui` / `BillboardGui`)
/// with no `ViewportFrame`s when an in-process `r-interface` draws them directly from [`GuiDom`].
pub(crate) fn read_direct(document: &Document, referent: Ref, instance: &Instance, warnings: &mut Vec<String>, skipped: &mut Vec<SkippedGui>) -> Option<Gui> {
	read_inner(document, referent, instance, warnings, skipped, true, false).map(|(gui, _)| gui)
}

/// Like [`read_direct`], also returning an incremental [`GuiPatchCache`] for pure 2D world GUIs
/// so subsequent descendant property changes patch `GuiDom` and `base_content_hash` in place.
pub(crate) fn read_direct_with_patch(
	document: &Document,
	referent: Ref,
	instance: &Instance,
	warnings: &mut Vec<String>,
	skipped: &mut Vec<SkippedGui>,
) -> Option<(Gui, Option<GuiPatchCache>)> {
	read_inner(document, referent, instance, warnings, skipped, true, true)
}

fn read_inner(
	document: &Document,
	referent: Ref,
	instance: &Instance,
	warnings: &mut Vec<String>,
	skipped: &mut Vec<SkippedGui>,
	direct_world: bool,
	build_patch: bool,
) -> Option<(Gui, Option<GuiPatchCache>)> {
	let path = document.path_of(referent);
	if !props::bool(instance, "Enabled", true) {
		skipped.push(SkippedGui { path, reason: "disabled".into() });
		return None;
	}
	let kind = match instance.class.as_str() {
		// only a PlayerGui's (a place's StarterGui's are its copies there): a ScreenGui anywhere else (the
		// Workspace, a model) draws nothing
		"ScreenGui" => {
			if !document.dom.get_by_ref(instance.parent()).is_some_and(|parent| parent.class == "PlayerGui" || (parent.class == "StarterGui" && document.starter_guis().contains(&referent))) {
				skipped.push(SkippedGui { path, reason: "ScreenGui outside PlayerGui".into() });
				return None;
			}
			// IgnoreGuiInset is a view of ScreenInsets: off is CoreUISafeInsets (2), on DeviceSafeInsets (1)
			// (a file without ScreenInsets, an older one, keeps IgnoreGuiInset alone)
			let fallback = if props::bool(instance, "IgnoreGuiInset", false) { 1 } else { 2 };
			let insets = match instance.properties.get(&rbx_dom_weak::ustr("ScreenInsets")) {
				Some(Variant::Enum(value)) => value.to_u32(),
				_ => fallback,
			};
			let area = match insets {
				2 => ScreenArea::BelowTopBar,
				3 => ScreenArea::TopBar,
				_ => ScreenArea::Whole,
			};
			GuiKind::Screen(ScreenGui { display_order: props::i32(instance, "DisplayOrder", 0), area })
		}
		"SurfaceGui" => {
			let target = props::reference(instance, "Adornee").unwrap_or_else(|| instance.parent());
			let part = document.dom.get_by_ref(target).filter(|part| props::is_a(part, "BasePart"));
			let Some(part) = part else {
				warnings.push(format!("{path}: SurfaceGui without a part to draw on (not drawn)"));
				skipped.push(SkippedGui { path, reason: "no BasePart adornee".into() });
				return None;
			};
			if !beams::drawn(document, target) {
				skipped.push(SkippedGui { path, reason: "adornee not in world".into() });
				return None;
			}
			let Some(cframe) = props::cframe(part, "CFrame") else {
				skipped.push(SkippedGui { path, reason: "adornee has no CFrame".into() });
				return None;
			};
			let size = props::vec3(part, "Size", Vec3::new(4.0, 1.0, 2.0));
			let face = props::enum_value(instance, "Face", 5).min(5);
			// FixedSize: CanvasSize; PixelsPerStud: the face's size in studs times PixelsPerStud
			// (a 5.3 x 3.7 face at 50 reads AbsoluteSize 265, 185)
			let canvas = if props::enum_value(instance, "SizingMode", 0) == 1 {
				let pixels_per_stud = props::f32(instance, "PixelsPerStud", 50.0);
				face_size(size, face).map(|studs| studs * pixels_per_stud)
			} else {
				props::vec2(instance, "CanvasSize", [800.0, 600.0])
			};
			if canvas[0] <= 0.0 || canvas[1] <= 0.0 {
				skipped.push(SkippedGui { path, reason: "zero canvas size".into() });
				return None;
			}
			GuiKind::Surface(SurfaceGui { cframe, size, face, canvas, z_offset: props::f32(instance, "ZOffset", 0.0) })
		}
		_ => {
			let Some((frame, half)) = billboard_anchor(document, instance) else {
				warnings.push(format!("{path}: BillboardGui without a part, attachment or model to follow (not drawn)"));
				skipped.push(SkippedGui { path, reason: "no part, attachment or model adornee".into() });
				return None;
			};
			let size = props::udim2(instance, "Size").unwrap_or([0.0; 4]);
			let world_offset = props::vec3(instance, "StudsOffsetWorldSpace", Vec3::ZERO) + props::vec3(instance, "ExtentsOffsetWorldSpace", Vec3::ZERO) * half;
			GuiKind::Billboard(BillboardGui {
				anchor: Vec3::from(frame.translation),
				half_axes: [Vec3::from(frame.matrix3.x_axis) * half.x, Vec3::from(frame.matrix3.y_axis) * half.y, Vec3::from(frame.matrix3.z_axis) * half.z],
				size,
				size_offset: props::vec2(instance, "SizeOffset", [0.0; 2]),
				camera_offset: props::vec3(instance, "StudsOffset", Vec3::ZERO),
				extents_offset: props::vec3(instance, "ExtentsOffset", Vec3::ZERO),
				world_offset: frame.transform_vector3(world_offset),
			})
		}
	};
	let clips = props::bool(instance, "ClipsDescendants", false);
	let allow_solid_fill = match &kind {
		GuiKind::Screen(screen) => screen.area == ScreenArea::Whole,
		GuiKind::Surface(_) | GuiKind::Billboard(_) => clips,
		_ => false,
	};
	let z_index_behavior = props::enum_value(instance, "ZIndexBehavior", 0);
	// windows are a SurfaceGui's alone; a ScreenGui's frames are framed as a billboard's are, its world
	// through the frame's own camera (a portal arm drawn over the screen by a camera that follows the
	// player's)
	let viewports = viewports(document, referent, matches!(kind, GuiKind::Surface(_)), z_index_behavior == 0, warnings);
	let allow_scale_invariant = viewports.is_empty() && clips && matches!(&kind, GuiKind::Billboard(bb) if bb.size[1] == 0.0 && bb.size[3] == 0.0);
	let direct_dom_only = direct_world && viewports.is_empty() && matches!(kind, GuiKind::Surface(_) | GuiKind::Billboard(_));
	let GuiContent { bytes: content, base_hash: base_content_hash, dom, local_files, solid, scale_invariant, patch } =
		match content(document, referent, allow_solid_fill, allow_scale_invariant, direct_dom_only, build_patch) {
		Ok(result) => result,
		Err(error) => {
			warnings.push(format!("{path}: could not serialise the GUI (not drawn): {error}"));
			skipped.push(SkippedGui { path, reason: format!("serialization failed: {error}") });
			return None;
		}
	};
	let (content_hash, _) = stamp_gui_hash(base_content_hash, &local_files);
	Some((
		Gui {
			viewports,
			path,
			kind,
			base_content_hash,
			content_hash,
			local_files,
			content: Arc::new(content),
			dom,
			light_influence: props::f32(instance, "LightInfluence", 0.0).clamp(0.0, 1.0),
			brightness: props::f32(instance, "Brightness", 1.0).max(0.0),
			always_on_top: props::bool(instance, "AlwaysOnTop", false),
			max_distance: props::f32(instance, "MaxDistance", 0.0),
			clips,
			z_index_behavior,
			solid,
			scale_invariant,
		},
		patch,
	))
}

#[cfg(test)]
mod tests {
	use glam::{Affine3A, Vec3};
	use rbx_dom_weak::InstanceBuilder;
	use rbx_dom_weak::types::{Enum, UDim, UDim2, Vector2, Vector3};

	use super::{GuiKind, NAME_EDGE_LIGHT, NAME_STROKE_GREY, Occlusion, Side, Viewer, name_edge};
	use crate::scene::build::{ModelBuilder, PartSpec, cframe};
	use std::sync::Arc;

	fn extract(model: ModelBuilder) -> crate::scene::Scene {
		crate::scene::extract::extract(&model.into_document())
	}

	#[test]
	fn surface_canvas_and_basis() {
		let mut model = ModelBuilder::new("Gui");
		let part = model.part(&PartSpec { size: Vec3::new(8.0, 6.0, 4.0), transparency: 1.0, ..Default::default() });
		model.child(part, InstanceBuilder::new("SurfaceGui").with_property("Face", Enum::from_u32(1)).with_property("SizingMode", Enum::from_u32(1)).with_property("PixelsPerStud", 50.0f32));
		model.child(part, InstanceBuilder::new("SurfaceGui").with_property("Face", Enum::from_u32(5)).with_property("CanvasSize", Vector2::new(320.0, 240.0)));
		let scene = extract(model);
		// an invisible part still holds its GUIs
		assert!(scene.parts.is_empty());
		assert_eq!(scene.guis.len(), 2);
		let GuiKind::Surface(top) = &scene.guis[0].kind else {
			panic!("not a SurfaceGui");
		};
		// Top: the canvas runs along -Z (4 studs) and down along +X (8 studs)
		assert_eq!(top.canvas, [200.0, 400.0]);
		assert!(top.point(0.0, 0.0).distance(Vec3::new(-4.0, 3.0, 2.0)) < 1e-5);
		assert!(top.point(1.0, 1.0).distance(Vec3::new(4.0, 3.0, -2.0)) < 1e-5);
		assert!(top.normal().distance(Vec3::Y) < 1e-5);
		let GuiKind::Surface(front) = &scene.guis[1].kind else {
			panic!("not a SurfaceGui");
		};
		// Front: right is -X, down is -Y, as for decals
		assert_eq!(front.canvas, [320.0, 240.0]);
		assert!(front.point(0.0, 0.0).distance(Vec3::new(4.0, 3.0, -2.0)) < 1e-5);
	}

	#[test]
	fn billboard_anchors_and_offsets() {
		let mut model = ModelBuilder::new("Gui");
		let part = model.part(&PartSpec { cframe: Affine3A::from_translation(Vec3::new(10.0, 0.0, 0.0)), size: Vec3::new(2.0, 4.0, 6.0), ..Default::default() });
		let attachment = model.child(part, InstanceBuilder::new("Attachment").with_property("CFrame", cframe(Affine3A::from_translation(Vec3::new(0.0, 3.0, 0.0)))));
		let size = UDim2::new(UDim::new(4.0, 10), UDim::new(1.0, 0));
		model.child(attachment, InstanceBuilder::new("BillboardGui").with_property("Size", size));
		model.child(
			part,
			InstanceBuilder::new("BillboardGui")
				.with_property("Size", size)
				.with_property("StudsOffset", Vector3::new(0.0, 2.0, 0.0))
				.with_property("ExtentsOffset", Vector3::new(0.0, 1.0, 0.0))
				.with_property("ExtentsOffsetWorldSpace", Vector3::new(1.0, 0.0, 0.0)),
		);
		// a disabled one draws nothing
		model.child(part, InstanceBuilder::new("BillboardGui").with_property("Enabled", false));
		let mut scene = extract(model);
		assert_eq!(scene.guis.len(), 2);
		let GuiKind::Billboard(on_attachment) = scene.guis.remove(0).kind else {
			panic!("not a BillboardGui");
		};
		assert_eq!(on_attachment.anchor, Vec3::new(10.0, 3.0, 0.0));
		assert_eq!(on_attachment.half_axes, [Vec3::ZERO; 3]);
		assert_eq!(on_attachment.size, [4.0, 10.0, 1.0, 0.0]);
		let GuiKind::Billboard(on_part) = scene.guis.remove(0).kind else {
			panic!("not a BillboardGui");
		};
		// StudsOffset y 2 plus ExtentsOffset y times the part's reach along the camera's up: 2 seen level, 1 with
		// its x axis up; ExtentsOffsetWorldSpace in its world box (x 1)
		assert_eq!(on_part.offset(Vec3::X, Vec3::Y, Vec3::Z), Vec3::new(0.0, 4.0, 0.0));
		assert_eq!(on_part.offset(Vec3::Y, -Vec3::X, Vec3::Z), Vec3::new(0.0, 3.0, 0.0));
		assert_eq!(on_part.world_offset, Vec3::new(1.0, 0.0, 0.0));
	}

	/// A BillboardGui on a Model, its parent with Adornee nil or its Adornee, sits where a 0.747 client draws it
	/// (sim probes, two takes; [`super::billboard_anchor`]): at the centre of the model's box turned as its pivot,
	/// at the pivot without parts; its world-space offsets turn with the adornee, a part's too. Before, a
	/// billboard whose parent was the Model was not drawn, and one adorned to it sat on the world box.
	#[test]
	fn billboards_on_models_sit_on_the_box_turned_as_the_pivot() {
		use glam::{EulerRot, Quat};
		use rbx_dom_weak::types::Variant;

		// the probe's turns: CFrame.fromEulerAnglesYXZ(20, 35, -25) and (-30, 50, 15) degrees
		let turn = |x: f32, y: f32, z: f32| Affine3A::from_quat(Quat::from_euler(EulerRot::YXZ, y.to_radians(), x.to_radians(), z.to_radians()));
		let (r, q) = (turn(20.0, 35.0, -25.0), turn(-30.0, 50.0, 15.0));
		let mut model = ModelBuilder::new("Scene");
		let probes = model.child(model.model, InstanceBuilder::new("Folder").with_name("Adorned"));
		// a 2-stud cube A at `origin` and a 2 x 6 x 2 block B at origin + r(8, 2, 0), both turned by r
		let group = |model: &mut ModelBuilder, name: &str, origin: Vec3| {
			let group = model.child(model.model, InstanceBuilder::new("Model").with_name(name));
			let at = Affine3A::from_translation(origin) * r;
			let a = model.child(group, InstanceBuilder::new("Part").with_name("A").with_property("CFrame", cframe(at)).with_property("Size", Vector3::new(2.0, 2.0, 2.0)));
			let b = model.child(group, InstanceBuilder::new("Part").with_name("B").with_property("CFrame", cframe(at * Affine3A::from_translation(Vec3::new(8.0, 2.0, 0.0)))).with_property("Size", Vector3::new(2.0, 6.0, 2.0)));
			model.child(group, InstanceBuilder::new("BillboardGui").with_name("Bar").with_property("StudsOffsetWorldSpace", Vector3::new(0.0, 3.0, 0.0)).with_property("ExtentsOffsetWorldSpace", Vector3::new(1.0, 0.0, 0.0)));
			(group, a, b)
		};
		let pivot = |at: Affine3A| Variant::OptionalCFrame(Some(cframe(at)));
		let (turned, _, _) = group(&mut model, "Turned", Vec3::new(2800.0, 60.0, 0.0));
		model.set(turned, "WorldPivotData", pivot(Affine3A::from_translation(Vec3::new(2800.0, 60.0, 0.0)) * r));
		model.child(probes, InstanceBuilder::new("BillboardGui").with_name("OnTurned").with_property("Adornee", Variant::Ref(turned)));
		let (offset, a, _) = group(&mut model, "PivotOffset", Vec3::new(5600.0, 60.0, 0.0));
		model.set(offset, "PrimaryPart", Variant::Ref(a));
		model.set(a, "PivotOffset", cframe(Affine3A::from_translation(Vec3::new(1.0, -2.0, 3.0)) * q));
		let (off_parts, _, _) = group(&mut model, "PivotOff", Vec3::new(6000.0, 60.0, 0.0));
		model.set(off_parts, "WorldPivotData", pivot(Affine3A::from_translation(Vec3::new(5997.0, 61.0, 2.0)) * q));
		let empty = model.child(model.model, InstanceBuilder::new("Model").with_name("Empty").with_property("WorldPivotData", pivot(Affine3A::from_translation(Vec3::new(5200.0, 63.0, 0.0)))));
		model.child(empty, InstanceBuilder::new("BillboardGui").with_name("Bar"));
		let part = model.part(&PartSpec { cframe: Affine3A::from_translation(Vec3::new(9600.0, 60.0, 0.0)) * r, size: Vec3::new(10.0, 1.0, 4.0), ..Default::default() });
		model.child(part, InstanceBuilder::new("BillboardGui").with_name("Bar").with_property("StudsOffsetWorldSpace", Vector3::new(0.0, 3.0, 0.0)));
		let scene = extract(model);
		assert!(scene.skipped_guis.is_empty(), "{:?}", scene.skipped_guis);
		let billboard = |path: &str| {
			let gui = scene.guis.iter().find(|gui| gui.path.ends_with(path)).unwrap_or_else(|| panic!("{path} is drawn"));
			let GuiKind::Billboard(billboard) = &gui.kind else {
				panic!("{path} is not a BillboardGui");
			};
			billboard.clone()
		};
		// the anchors the client's billboards were triangulated at from two views, within 0.02 studs of its
		// GetBoundingBox (the world box: 1.59, 0.66 and 0.44 studs off)
		for (path, client) in [
			("Turned.Bar", Vec3::new(2803.684, 60.116, -2.538)),
			("Adorned.OnTurned", Vec3::new(2803.684, 60.116, -2.538)),
			("PivotOffset.Bar", Vec3::new(5603.649, 58.511, -2.991)),
			("PivotOff.Bar", Vec3::new(6003.84, 59.145, -2.704)),
			("Empty.Bar", Vec3::new(5199.997, 62.991, -0.002)),
		] {
			let anchor = billboard(path).anchor;
			assert!(anchor.distance(client) < 0.03, "{path}: {anchor} against the client's {client}");
		}
		// the box's half axes: the pivot's axes times half its size (5, 3, 1); the world-space offsets in them
		let turned = billboard("Turned.Bar");
		let axes = [Vec3::from(r.matrix3.x_axis) * 5.0, Vec3::from(r.matrix3.y_axis) * 3.0, Vec3::from(r.matrix3.z_axis)];
		assert!(turned.half_axes.iter().zip(axes).all(|(got, want)| got.distance(want) < 1e-4), "{:?}", turned.half_axes);
		assert!(turned.world_offset.distance(r.transform_vector3(Vec3::new(5.0, 3.0, 0.0))) < 1e-4, "{}", turned.world_offset);
		assert!(billboard("Part.Bar").world_offset.distance(r.transform_vector3(Vec3::new(0.0, 3.0, 0.0))) < 1e-4);
	}

	#[test]
	fn screen_guis_draw_from_a_player_gui_alone() {
		// a recording's PlayerGui (r-engine keeps the ScreenGuis the player's PlayerGui shows in one): a
		// cutscene's fade over the whole view, a HUD below the top bar; a ScreenGui elsewhere draws nothing
		let mut model = ModelBuilder::new("Scene");
		let player_gui = model.child(model.model, InstanceBuilder::new("PlayerGui").with_name("PlayerGui"));
		let fade = model.child(player_gui, InstanceBuilder::new("ScreenGui").with_name("Transition").with_property("DisplayOrder", 3i32).with_property("ScreenInsets", Enum::from_u32(1)));
		model.child(fade, InstanceBuilder::new("Frame").with_name("LOADING").with_property("Size", UDim2::new(UDim::new(1.0, 0), UDim::new(1.0, 0))));
		model.child(player_gui, InstanceBuilder::new("ScreenGui").with_name("Hud").with_property("IgnoreGuiInset", false));
		model.child(player_gui, InstanceBuilder::new("ScreenGui").with_name("Off").with_property("Enabled", false));
		model.child(model.model, InstanceBuilder::new("ScreenGui").with_name("Stray"));
		let scene = extract(model);
		let screens: Vec<(&str, &super::ScreenGui)> = scene
			.guis
			.iter()
			.filter_map(|gui| match &gui.kind {
				GuiKind::Screen(screen) => Some((gui.path.as_str(), screen)),
				_ => None,
			})
			.collect();
		assert_eq!(screens.len(), 2, "{:?}", scene.guis.iter().map(|gui| &gui.path).collect::<Vec<_>>());
		assert!(screens[0].0.ends_with("PlayerGui.Transition") && screens[0].1 == &super::ScreenGui { display_order: 3, area: super::ScreenArea::Whole });
		assert!(screens[1].0.ends_with("PlayerGui.Hud") && screens[1].1 == &super::ScreenGui { display_order: 0, area: super::ScreenArea::BelowTopBar });
		assert!(scene.skipped_guis.iter().any(|entry| entry.path.ends_with("PlayerGui.Off") && entry.reason == "disabled"), "{:?}", scene.skipped_guis);
		assert!(scene.skipped_guis.iter().any(|entry| entry.path.ends_with("Stray") && entry.reason == "ScreenGui outside PlayerGui"), "{:?}", scene.skipped_guis);
		assert!(scene.warnings.is_empty(), "{:?}", scene.warnings);
		assert_eq!((super::top_bar_inset(true), super::top_bar_inset(false)), (58.0, 0.0));
	}

	/// A player's name is in its team's colour, white while Neutral and for a rig no player has; its edge is light for a
	/// dark colour, dark else; and which names EnemyOcclusion hides is told by the teams (0.747 client).
	#[test]
	fn a_players_name_takes_its_teams_colour() {
		use rbx_dom_weak::types::Variant;
		// the two palette colours nearest the bound on either side
		assert_eq!(name_edge([108.0, 88.0, 75.0].map(|value| value / 255.0)), NAME_EDGE_LIGHT);
		assert_eq!(name_edge([136.0, 62.0, 62.0].map(|value| value / 255.0)), NAME_STROKE_GREY);
		assert_eq!(name_edge([13.0, 105.0, 172.0].map(|value| value / 255.0)), NAME_EDGE_LIGHT);
		assert_eq!(name_edge([1.0; 3]), NAME_STROKE_GREY);
		let mut model = ModelBuilder::new("Scene");
		let rig = model.child(model.model, InstanceBuilder::new("Model").with_name("Seen"));
		let head = model.part(&PartSpec { name: "Head".into(), ..Default::default() });
		model.dom.transfer_within(head, rig);
		model.child(rig, InstanceBuilder::new("Humanoid"));
		let root = model.dom.root_ref();
		let players = model.dom.insert(root, InstanceBuilder::new("Players").with_name("~Players"));
		model.dom.insert(players, InstanceBuilder::new("Player").with_name("Me"));
		let team = |neutral: bool, color: u16| InstanceBuilder::new("Player").with_name("Rival").with_property("Character", Variant::Ref(rig)).with_property("Neutral", neutral).with_property("TeamColor", Variant::BrickColor(rbx_dom_weak::types::BrickColor::from_number(color).unwrap()));
		let rival = model.dom.insert(players, team(false, 23));
		let mut document = model.into_document();
		document.play = true;
		let color_of = |document: &crate::scene::load::Document| -> [f32; 3] {
			let scene = crate::scene::extract::extract(document);
			let tag = scene.guis.iter().find_map(|gui| match &gui.kind {
				GuiKind::NameTag(tag) => Some(tag),
				_ => None,
			});
			tag.expect("its tag").color
		};
		assert_eq!(color_of(&document), [13.0 / 255.0, 105.0 / 255.0, 172.0 / 255.0], "the team's Bright blue");
		document.dom.get_by_ref_mut(rival).unwrap().properties.insert(rbx_dom_weak::ustr("Neutral"), Variant::Bool(true));
		assert_eq!(color_of(&document), [1.0; 3], "white while Neutral");
		// the enemy rule: teams of different colours, or one Neutral; not two Neutral ones, nor two of one colour
		let side = |neutral: bool, team_color: u16| Side { neutral, team_color };
		assert!(side(false, 21).enemies(side(false, 23)) && side(true, 21).enemies(side(false, 23)) && side(false, 21).enemies(side(true, 23)));
		assert!(!side(true, 21).enemies(side(true, 23)) && !side(false, 21).enemies(side(false, 21)));
		let viewer = |occlusion: Occlusion, other: Side| Viewer { model: rbx_dom_weak::types::Ref::none(), head: None, name_distance: 100.0, health_distance: 100.0, occlusion, side: side(false, 21), others: vec![(rig, other)] };
		assert!(viewer(Occlusion::Enemies, side(false, 23)).occludes(rig) && !viewer(Occlusion::Enemies, side(false, 21)).occludes(rig));
		assert!(!viewer(Occlusion::None, side(false, 23)).occludes(rig) && viewer(Occlusion::All, side(false, 21)).occludes(rig));
		// a rig no player has stands on the Neutral side: hidden from a viewer on a team, shown to a Neutral one (a 0.747
		// client with a second client joined, two sessions alike)
		let nobody = rbx_dom_weak::types::Ref::none();
		assert!(viewer(Occlusion::Enemies, side(false, 23)).occludes(nobody), "a rig no player has, seen from a team");
		let neutral = Viewer { side: side(true, 21), ..viewer(Occlusion::Enemies, side(false, 23)) };
		assert!(!neutral.occludes(nobody), "a rig no player has, seen by a Neutral viewer");
		// the colours decide: off every team (Team nil, Neutral false) two TeamColors that differ are enemies
		assert!(side(false, 37).enemies(side(false, 9)) && !side(false, 37).enemies(side(false, 37)));
	}

	/// The name's edge as r-interface gets it, composited one and two copies deep over a wall in display values, reads what a
	/// 0.747 client draws within a level: the dark edge over white 152 and 100, the light one over black 114 and 171
	/// (24, 18 and 12 pixels alike; notes/render.md "Names over heads").
	#[test]
	fn a_names_edge_is_as_strong_as_a_clients() {
		use rbx_dom_weak::types::Variant;
		for (color, wall, one, two) in [([1.0f32; 3], 255.0f32, 152.0f32, 100.0f32), ([13.0 / 255.0, 105.0 / 255.0, 172.0 / 255.0], 0.0, 114.0, 171.0)] {
			for size in super::NAME_SIZES {
				let bytes = super::name_content("Alpha", size, None, true, color).unwrap();
				let dom = rbx_binary::from_reader(bytes.as_slice()).unwrap();
				let label = dom.descendants().find(|instance| instance.class == "TextLabel").expect("the name");
				let transparency = match label.properties.get(&rbx_dom_weak::ustr("TextStrokeTransparency")) {
					Some(Variant::Float32(value)) => *value,
					other => panic!("{other:?}"),
				};
				let edge = match label.properties.get(&rbx_dom_weak::ustr("TextStrokeColor3")) {
					Some(Variant::Color3(value)) => value.r * 255.0,
					other => panic!("{other:?}"),
				};
				let alpha = 1.0 - transparency;
				let over = |coverage: f32| wall + coverage * (edge - wall);
				let (read_one, read_two) = (over(alpha), over(1.0 - (1.0 - alpha) * (1.0 - alpha)));
				assert!((read_one - one).abs() <= 1.0 && (read_two - two).abs() <= 1.0, "{size} px over {wall}: {read_one}, {read_two} against {one}, {two}");
			}
		}
	}

	#[test]
	fn humanoids_show_their_names_as_a_client_does() {
		// rigs with a Head beside their Humanoid: a default one (a Viewer's distance, 100), one at DisplayDistanceType
		// None, a Subject at NameDisplayDistance 20 with a DisplayName, one at half health (DisplayWhenDamaged: a
		// bar), one AlwaysOff at half health, and a Humanoid without a Head (fixtures/name-tags.luau in a client)
		let mut model = ModelBuilder::new("Scene");
		let rig = |model: &mut ModelBuilder, name: &str, x: f32, humanoid: InstanceBuilder, head: bool| {
			let holder = model.child(model.model, InstanceBuilder::new("Model").with_name(name));
			if head {
				let part = model.part(&PartSpec { name: "Head".into(), cframe: Affine3A::from_translation(Vec3::new(x, 4.5, 0.0)), size: Vec3::new(2.0, 1.0, 1.0), ..Default::default() });
				model.dom.transfer_within(part, holder);
			}
			model.child(holder, humanoid);
		};
		let enum_of = |value: u32| Enum::from_u32(value);
		rig(&mut model, "Plain", 0.0, InstanceBuilder::new("Humanoid"), true);
		rig(&mut model, "Hidden", 5.0, InstanceBuilder::new("Humanoid").with_property("DisplayDistanceType", enum_of(2)), true);
		rig(&mut model, "Own", 10.0, InstanceBuilder::new("Humanoid").with_property("DisplayDistanceType", enum_of(1)).with_property("NameDisplayDistance", 20.0f32).with_property("DisplayName", "Shown Name"), true);
		rig(&mut model, "Hurt", 15.0, InstanceBuilder::new("Humanoid").with_property("Health_XML", 50.0f32), true);
		rig(&mut model, "Quiet", 20.0, InstanceBuilder::new("Humanoid").with_property("Health_XML", 50.0f32).with_property("HealthDisplayType", enum_of(2)), true);
		rig(&mut model, "Headless", 25.0, InstanceBuilder::new("Humanoid"), false);
		let scene = extract(model);
		let tags: Vec<(&str, &super::NameTag)> = scene
			.guis
			.iter()
			.filter_map(|gui| match &gui.kind {
				GuiKind::NameTag(tag) => Some((gui.path.as_str(), tag)),
				_ => None,
			})
			.collect();
		let names: Vec<&str> = tags.iter().map(|(path, _)| *path).collect();
		assert_eq!(tags.len(), 4, "{names:?}");
		let tag = |name: &str| tags.iter().find(|(path, _)| path.contains(&format!("{name}."))).map(|(_, tag)| *tag).unwrap_or_else(|| panic!("{name} in {names:?}"));
		assert!((tag("Plain").head - Vec3::new(0.0, 4.5, 0.0)).length() < 1e-4 && tag("Plain").name_distance == 100.0 && tag("Plain").health.is_none() && tag("Plain").contents.len() == 3);
		assert_eq!(tag("Own").name_distance, 20.0);
		assert!(tag("Own").canvases[0][0] > tag("Plain").canvases[0][0], "a longer name, a wider canvas");
		assert_eq!((tag("Hurt").health, tag("Hurt").contents.len()), (Some(0.5), 9));
		assert!(tag("Quiet").health.is_none());
		// text sizes and the fade (24 nearer than 20 studs, 18 nearer than 50, then 12; whole to the last tenth)
		assert_eq!([19.9, 20.0, 49.9, 50.0].map(super::NameTag::size), [0, 1, 1, 2]);
		for (distance, limit, opacity) in [(80.0, 100.0, 1.0), (91.0, 100.0, 0.82), (97.0, 100.0, 0.22), (46.0, 50.0, 0.64), (99.5, 100.0, 0.0)] {
			assert!((super::NameTag::fade(distance, limit) - opacity).abs() < 0.005, "{distance} of {limit}");
		}
		// the bar's colours (the client's, within a level)
		for (share, colour) in [(1.0, [27.0, 252.0, 107.0]), (0.75, [36.0, 251.0, 102.0]), (0.5, [250.0, 235.0, 0.0]), (0.25, [242.0, 91.0, 5.0]), (0.1, [255.0, 28.0, 0.0]), (0.0, [255.0, 28.0, 0.0])] {
			let found = super::health_colour(share);
			assert!(found.iter().zip(colour).all(|(a, b)| (a - b).abs() <= 1.0), "{share}: {found:?}");
		}
		// what hides it: a part a ray hits between the camera and the head, not its own model's; a ball as a ball
		let mut hidden = tag("Plain").clone();
		let board = |at: Vec3, ball: bool, owner: rbx_dom_weak::types::Ref| super::Occluder { frame: Affine3A::from_translation(at), half: Vec3::new(1.0, 1.0, 0.1), ball, owner };
		hidden.occluders = Arc::new(vec![board(Vec3::new(0.0, 4.5, 5.0), false, rbx_dom_weak::types::Ref::none())]);
		assert!(hidden.hidden(Vec3::new(0.0, 4.5, 10.0)) && !hidden.hidden(Vec3::new(0.0, 4.5, -10.0)), "before the head, not behind it");
		hidden.occluders = Arc::new(vec![board(Vec3::new(0.0, 4.5, 5.0), false, hidden.model)]);
		assert!(!hidden.hidden(Vec3::new(0.0, 4.5, 10.0)), "its own model's part");
		hidden.occluders = Arc::new(vec![board(Vec3::new(0.95, 5.45, 5.0), true, rbx_dom_weak::types::Ref::none())]);
		assert!(!hidden.hidden(Vec3::new(0.0, 4.5, 10.0)), "a ball's corner of its box is open");
	}

	#[test]
	fn a_places_starter_gui_draws_as_a_clients_player_gui() {
		// a place's StarterGui, which a client copies into its PlayerGui once its character spawns
		// (fixtures/screen-guis.luau's places in a client): its enabled ScreenGuis draw, a disabled one and a
		// loose Frame not; with CharacterAutoLoads off, or the place's Workspace part selected, none
		let place = |loads: bool| {
			let mut dom = rbx_dom_weak::WeakDom::new(InstanceBuilder::new("DataModel"));
			let root = dom.root_ref();
			let workspace = dom.insert(root, InstanceBuilder::new("Workspace").with_name("Workspace"));
			dom.insert(workspace, InstanceBuilder::new("Part").with_name("Floor").with_property("Anchored", true));
			dom.insert(root, InstanceBuilder::new("Players").with_name("Players").with_property("CharacterAutoLoads", loads));
			let starter = dom.insert(root, InstanceBuilder::new("StarterGui").with_name("StarterGui").with_property("ShowDevelopmentGui", false));
			let hud = dom.insert(starter, InstanceBuilder::new("ScreenGui").with_name("Hud"));
			dom.insert(hud, InstanceBuilder::new("Frame").with_name("Bar"));
			dom.insert(starter, InstanceBuilder::new("ScreenGui").with_name("Fade").with_property("IgnoreGuiInset", true).with_property("DisplayOrder", 2i32));
			dom.insert(starter, InstanceBuilder::new("ScreenGui").with_name("Off").with_property("Enabled", false));
			dom.insert(starter, InstanceBuilder::new("Frame").with_name("Loose"));
			crate::scene::load::Document::new(dom)
		};
		let screens = |document: &crate::scene::load::Document| -> Vec<(String, super::ScreenGui)> {
			crate::scene::extract::extract(document)
				.guis
				.into_iter()
				.filter_map(|gui| match gui.kind {
					GuiKind::Screen(screen) => Some((gui.path, screen)),
					_ => None,
				})
				.collect()
		};
		let drawn = screens(&place(true));
		assert_eq!(drawn.len(), 2, "{drawn:?}");
		assert!(drawn[0].0.ends_with("StarterGui.Hud") && drawn[0].1 == super::ScreenGui { display_order: 0, area: super::ScreenArea::BelowTopBar }, "{drawn:?}");
		assert!(drawn[1].0.ends_with("StarterGui.Fade") && drawn[1].1 == super::ScreenGui { display_order: 2, area: super::ScreenArea::Whole }, "{drawn:?}");
		assert!(screens(&place(false)).is_empty());
		let mut selected = place(true);
		selected.select("Workspace.Floor").unwrap();
		assert!(screens(&selected).is_empty());
	}

	/// A BillboardGui as an emote builds its portrait: a backdrop, a ViewportFrame holding a
	/// WorldModel and a camera, its UIGradient, a label over it.
	fn portrait(frame_transparency: f32, label: bool) -> crate::scene::Scene {
		use rbx_dom_weak::types::{CFrame, Color3, Matrix3, NumberSequence, NumberSequenceKeypoint, Vector2};
		let mut model = ModelBuilder::new("Portrait");
		let holder = model.part(&PartSpec { transparency: 1.0, ..Default::default() });
		let gui = model.child(holder, InstanceBuilder::new("BillboardGui").with_name("Billboard").with_property("Size", UDim2::new(UDim::new(8.0, 0), UDim::new(6.0, 0))).with_property("ZIndexBehavior", Enum::from_u32(1)));
		model.child(gui, InstanceBuilder::new("Frame").with_name("Backdrop").with_property("Size", UDim2::new(UDim::new(1.0, 0), UDim::new(1.0, 0))).with_property("BackgroundTransparency", 0.0f32).with_property("ZIndex", 1i32));
		let camera = CFrame::new(Vector3::new(0.0, 1.0, 8.0), Matrix3::identity());
		let frame = model.child(
			gui,
			InstanceBuilder::new("ViewportFrame")
				.with_name("Portrait")
				.with_property("AnchorPoint", Vector2::new(0.5, 0.5))
				.with_property("Position", UDim2::new(UDim::new(0.5, 0), UDim::new(0.5, 0)))
				.with_property("Size", UDim2::new(UDim::new(0.9, 0), UDim::new(0.8, 0)))
				.with_property("BackgroundTransparency", 1.0f32)
				.with_property("ImageColor3", Color3::new(1.0, 0.5, 0.25))
				.with_property("ImageTransparency", frame_transparency)
				.with_property("Ambient", Color3::new(0.5, 0.5, 0.5))
				.with_property("CameraCFrame", camera)
				.with_property("CameraFieldOfView", 40.0f32)
				.with_property("ZIndex", 2i32),
		);
		model.child(
			frame,
			InstanceBuilder::new("UIGradient").with_property("Rotation", 90.0f32).with_property("Transparency", NumberSequence { keypoints: vec![NumberSequenceKeypoint::new(0.0, 0.0, 0.0), NumberSequenceKeypoint::new(1.0, 1.0, 0.0)] }),
		);
		let world = model.child(frame, InstanceBuilder::new("WorldModel"));
		model.child(world, InstanceBuilder::new("Part").with_name("Head").with_property("Size", Vector3::new(2.0, 2.0, 2.0)).with_property("CFrame", CFrame::new(Vector3::new(0.0, 0.0, 0.0), Matrix3::identity())));
		if label {
			model.child(gui, InstanceBuilder::new("ImageLabel").with_name("Eye").with_property("ZIndex", 6i32));
		}
		extract(model)
	}

	#[test]
	fn a_billboards_viewport_frame_draws_its_world_through_its_own_camera() {
		let scene = portrait(0.25, true);
		assert!(scene.parts.is_empty(), "the world is the frame's, not the Workspace's");
		let [viewport] = scene.guis[0].viewports.as_slice() else {
			panic!("one ViewportFrame: {:?}", scene.guis[0].viewports.len());
		};
		let super::ViewportKind::Framed(framed) = &viewport.kind else {
			panic!("not framed");
		};
		assert_eq!(framed.camera, [0.0, 1.0, 8.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]);
		assert_eq!(framed.fov, 40.0);
		assert_eq!(viewport.tint, [1.0, 0.5, 0.25, 0.75]);
		assert!(viewport.rect([800.0, 600.0]).iter().zip([0.05, 0.1, 0.95, 0.9]).all(|(a, b)| (a - b).abs() < 1e-6));
		// lit by the frame's own light, its one part
		assert_eq!(viewport.scene.parts.len(), 1);
		assert!(viewport.scene.environment.viewport.is_some());
		let gradient = framed.gradient.as_ref().expect("its UIGradient");
		assert_eq!((gradient.rotation, gradient.transparency.as_slice()), (90.0, &[(0.0, 0.0), (1.0, 1.0)][..]));
		// r-interface draws the frame as a plain Frame without its world (its background alone), and what draws
		// over it is the GUI with the backdrop and the frame drawing none of their own, the label as it is
		let names = |bytes: &[u8]| -> Vec<(String, String, Option<f32>)> {
			let dom = rbx_binary::from_reader(bytes).unwrap();
			dom.descendants()
				.filter(|instance| instance.class != "DataModel")
				.map(|instance| {
					let background = match instance.properties.get(&rbx_dom_weak::ustr("BackgroundTransparency")) {
						Some(rbx_dom_weak::types::Variant::Float32(value)) => Some(*value),
						_ => None,
					};
					(instance.class.to_string(), instance.name.clone(), background)
				})
				.collect()
		};
		let content = names(&scene.guis[0].content);
		assert!(content.iter().any(|(class, name, _)| class == "Frame" && name == "Portrait"), "{content:?}");
		assert!(content.iter().all(|(class, _, _)| !matches!(class.as_str(), "ViewportFrame" | "WorldModel" | "Part" | "Camera")), "{content:?}");
		assert!(content.iter().any(|(_, name, background)| name == "Backdrop" && *background == Some(0.0)));
		let (over, hash) = framed.over.as_ref().expect("the label draws over it");
		assert_eq!(*hash, super::fnv1a(over));
		let over = names(over);
		assert!(over.iter().any(|(_, name, background)| name == "Backdrop" && *background == Some(1.0)), "{over:?}");
		assert!(over.iter().any(|(class, name, _)| class == "ImageLabel" && name == "Eye"));
	}

	#[test]
	fn viewport_field_of_view_is_limited_with_or_without_a_current_camera() {
		use rbx_dom_weak::types::Variant;
		for current in [false, true] {
			let read = |fov: f32| {
				let mut model = ModelBuilder::new("Scene");
				let pose = cframe(Affine3A::from_translation(Vec3::Z));
				let frame = model.child(model.model, InstanceBuilder::new("ViewportFrame").with_property("CameraCFrame", pose).with_property("CameraFieldOfView", if current { 40.0 } else { fov }));
				if current {
					let camera = model.child(frame, InstanceBuilder::new("Camera").with_property("CFrame", pose).with_property("FieldOfView", fov));
					model.set(frame, "CurrentCamera", Variant::Ref(camera));
				}
				let document = model.into_document();
				super::frame_camera(&document, document.dom.get_by_ref(frame).unwrap()).unwrap()
			};
			assert_eq!(read(130.0), read(120.0));
			assert_eq!(read(0.5), read(1.0));
			assert_eq!(read(70.0).1, 70.0);
		}
	}

	#[test]
	fn a_screen_guis_viewport_frame_draws_its_world_through_its_current_camera() {
		// a portal arm in a ScreenGui ViewportFrame: the whole screen, no background, its own light, a
		// Camera child as its CurrentCamera (followed by a script every frame); a part and a mask in its
		// WorldModel
		use rbx_dom_weak::types::{CFrame, Color3, Matrix3, Variant};
		let mut model = ModelBuilder::new("Scene");
		let player_gui = model.child(model.model, InstanceBuilder::new("PlayerGui").with_name("PlayerGui"));
		let gui = model.child(player_gui, InstanceBuilder::new("ScreenGui").with_name("ArmView").with_property("ScreenInsets", Enum::from_u32(1)).with_property("DisplayOrder", -5i32));
		let frame = model.child(
			gui,
			InstanceBuilder::new("ViewportFrame")
				.with_property("Size", UDim2::new(UDim::new(1.0, 0), UDim::new(1.0, 0)))
				.with_property("BackgroundTransparency", 1.0f32)
				.with_property("Ambient", Color3::new(0.25, 0.5, 0.75))
				.with_property("LightColor", Color3::new(1.0, 1.0, 1.0))
				.with_property("LightDirection", Vector3::new(0.0, -1.0, 0.0))
				// what a file without the reference keeps; the CurrentCamera wins where it is kept
				.with_property("CameraCFrame", CFrame::new(Vector3::new(0.0, 20.0, 20.0), Matrix3::identity()))
				.with_property("CameraFieldOfView", 70.0f32),
		);
		let world = model.child(frame, InstanceBuilder::new("WorldModel"));
		model.child(world, InstanceBuilder::new("Part").with_name("Arm").with_property("Size", Vector3::new(2.0, 2.0, 6.0)));
		model.child(world, InstanceBuilder::new("Part").with_name("Mask").with_property("Size", Vector3::new(8.0, 8.0, 0.1)).with_property("CFrame", CFrame::new(Vector3::new(0.0, 0.0, -1.0), Matrix3::identity())));
		let camera = model.child(frame, InstanceBuilder::new("Camera").with_property("CFrame", CFrame::new(Vector3::new(1.0, 2.0, 12.0), Matrix3::identity())).with_property("FieldOfView", 35.0f32));
		model.set(frame, "CurrentCamera", Variant::Ref(camera));
		let scene = extract(model);
		assert!(scene.parts.is_empty(), "the world is the frame's, not the Workspace's");
		let [gui] = scene.guis.as_slice() else {
			panic!("one GUI: {:?}", scene.guis.iter().map(|gui| &gui.path).collect::<Vec<_>>());
		};
		assert_eq!(gui.kind, GuiKind::Screen(super::ScreenGui { display_order: -5, area: super::ScreenArea::Whole }));
		let [viewport] = gui.viewports.as_slice() else {
			panic!("one ViewportFrame: {}", gui.viewports.len());
		};
		let super::ViewportKind::Framed(framed) = &viewport.kind else {
			panic!("not framed");
		};
		assert_eq!((framed.camera, framed.fov), ([1.0, 2.0, 12.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0], 35.0));
		assert_eq!(viewport.rect([1323.0, 744.0]), [0.0, 0.0, 1.0, 1.0]);
		assert_eq!(viewport.tint, [1.0; 4]);
		assert!(framed.over.is_none() && framed.gradient.is_none());
		assert_eq!(viewport.scene.parts.len(), 2);
		let lighting = viewport.scene.environment.viewport.as_ref().expect("lit by the frame");
		assert_eq!((lighting.ambient, lighting.light_color, lighting.light_direction), (Vec3::new(0.25, 0.5, 0.75), Vec3::ONE, Vec3::NEG_Y));
		// r-interface draws the ScreenGui with the frame as a plain Frame, its world left out
		let content = rbx_binary::from_reader(gui.content.as_slice()).unwrap();
		assert!(content.descendants().all(|instance| !matches!(instance.class.as_str(), "ViewportFrame" | "WorldModel" | "Part" | "Camera")));
	}

	#[test]
	fn a_viewport_frames_ui_corner_rounds_its_world() {
		let corner = |radius: Option<UDim>, top_left: Option<UDim>| {
			let mut model = ModelBuilder::new("Rounded");
			let holder = model.part(&PartSpec { transparency: 1.0, ..Default::default() });
			let gui = model.child(holder, InstanceBuilder::new("BillboardGui").with_property("Size", UDim2::new(UDim::new(8.0, 0), UDim::new(6.0, 0))));
			let frame = model.child(
				gui,
				InstanceBuilder::new("ViewportFrame")
					.with_property("Size", UDim2::new(UDim::new(0.5, 0), UDim::new(0.5, 0)))
					.with_property("CameraCFrame", rbx_dom_weak::types::CFrame::new(Vector3::new(0.0, 0.0, 8.0), rbx_dom_weak::types::Matrix3::identity())),
			);
			let mut builder = InstanceBuilder::new("UICorner");
			if let Some(radius) = radius {
				builder = builder.with_property("CornerRadius", radius);
			}
			if let Some(radius) = top_left {
				builder = builder.with_property("TopLeftRadius", radius);
			}
			model.child(frame, builder);
			model.child(frame, InstanceBuilder::new("Part").with_property("Size", Vector3::new(2.0, 2.0, 2.0)));
			extract(model).guis[0].viewports[0].clone()
		};
		// r-interface's radius: the scale of the shorter side plus the offset, at most half that side; 400 x 300
		// in an 800 x 600 canvas
		let circle = corner(Some(UDim::new(0.5, 0)), None);
		assert_eq!(circle.corner_radius, Some([0.5, 0.0]));
		assert_eq!(circle.corner([800.0, 600.0]), [150.0 / 800.0, 150.0 / 600.0]);
		assert_eq!(corner(Some(UDim::new(0.1, 20)), None).corner([800.0, 600.0]), [50.0 / 800.0, 50.0 / 600.0]);
		assert_eq!(corner(Some(UDim::new(1.0, 0)), None).corner([800.0, 600.0]), [150.0 / 800.0, 150.0 / 600.0]);
		// a UICorner the file leaves at its default: 8 pixels
		assert_eq!(corner(None, None).corner([800.0, 600.0]), [8.0 / 800.0, 8.0 / 600.0]);
		// a current engine's file: the radius in the corners, CornerRadius left at its default
		assert_eq!(corner(Some(UDim::new(0.0, 8)), Some(UDim::new(0.5, 0))).corner_radius, Some([0.5, 0.0]));
	}

	#[test]
	fn a_viewport_frame_drawing_nothing_is_left_to_r_interface() {
		// nothing drawn after it: no image of what draws over it
		let scene = portrait(0.0, false);
		let super::ViewportKind::Framed(framed) = &scene.guis[0].viewports[0].kind else {
			panic!("not framed");
		};
		assert!(framed.over.is_none());
		// its image transparent: no world to draw
		assert!(portrait(1.0, true).guis[0].viewports.is_empty());
	}

	#[test]
	fn guis_draw_their_objects_in_r_interfaces_order() {
		// A (ZIndex 2) holding A1 (1), B (1), a Folder holding C (3), D hidden holding D1
		let mut model = ModelBuilder::new("Order");
		let gui = model.child(model.model, InstanceBuilder::new("ScreenGui").with_name("Gui"));
		let frame = |name: &str, z: i32| InstanceBuilder::new("Frame").with_name(name).with_property("ZIndex", z);
		let a = model.child(gui, frame("A", 2));
		model.child(a, frame("A1", 1));
		model.child(gui, frame("B", 1));
		let folder = model.child(gui, InstanceBuilder::new("Folder"));
		model.child(folder, frame("C", 3));
		let d = model.child(gui, frame("D", 1).with_property("Visible", false));
		model.child(d, frame("D1", 1));
		let document = model.into_document();
		let gui = document.dom.descendants().find(|instance| instance.name == "Gui").unwrap().referent();
		let names = |global: bool| -> Vec<String> { super::draw_order(&document.dom, gui, global).iter().map(|&referent| document.dom.get_by_ref(referent).unwrap().name.clone()).collect() };
		// Sibling: siblings by ZIndex, each followed by what it holds
		assert_eq!(names(false), ["B", "A", "A1", "C"]);
		// Global: everything by ZIndex, ties in tree order
		assert_eq!(names(true), ["A1", "B", "A", "C"]);
	}

	#[test]
	fn a_gradient_runs_across_its_object_as_r_interfaces() {
		// r-interface's gradient_plane: t at a point of a rect (x, y, width, height) in pixels
		let r_interface = |rotation: f32, offset: [f32; 2], rect: [f32; 4], point: [f32; 2]| {
			let angle = rotation.to_radians();
			let (dx, dy) = (angle.cos(), angle.sin());
			let span = (rect[2] / dx.abs().max(1e-12)).min(rect[3] / dy.abs().max(1e-12));
			let (cx, cy) = (rect[0] + rect[2] / 2.0 + offset[0] * rect[2], rect[1] + rect[3] / 2.0 + offset[1] * rect[3]);
			(dx * point[0] + dy * point[1]) / span - (cx * dx + cy * dy) / span + 0.5
		};
		for (rotation, offset) in [(0.0, [0.0, 0.0]), (90.0, [0.0, 0.0]), (45.0, [0.1, -0.2]), (200.0, [0.0, 0.3])] {
			let gradient = super::Gradient { rotation, offset, colors: Vec::new(), transparency: Vec::new() };
			let rect = [30.0, 40.0, 300.0, 120.0];
			let [a, b, c] = gradient.plane([rect[2], rect[3]]);
			for (x, y) in [(0.0, 0.0), (1.0, 0.0), (0.25, 0.75), (1.0, 1.0)] {
				let ours = a * x + b * y + c;
				let theirs = r_interface(rotation, offset, rect, [rect[0] + x * rect[2], rect[1] + y * rect[3]]);
				assert!((ours - theirs).abs() < 1e-4, "{rotation} {offset:?} ({x}, {y}): {ours} against {theirs}");
			}
		}
	}

	#[test]
	fn a_gui_that_cannot_be_written_says_why() {
		// a property holding a value of another type than its class gives it (text in a UDim2 Size, as
		// --set's "[0.3,0,0.3,0]" left one): rbx_binary refuses the GUI's model, r-interface cannot draw it,
		// and the warning names the property
		let mut model = ModelBuilder::new("Gui");
		let part = model.part(&PartSpec { transparency: 1.0, ..Default::default() });
		let gui = model.child(part, InstanceBuilder::new("SurfaceGui").with_name("Sign"));
		model.child(gui, InstanceBuilder::new("ImageLabel").with_name("Ring").with_property("Size", rbx_dom_weak::types::Variant::String("[0.3,0,0.3,0]".into())));
		let scene = extract(model);
		assert!(scene.guis.is_empty());
		assert_eq!(scene.warnings.len(), 1, "{:?}", scene.warnings);
		let warning = &scene.warnings[0];
		assert!(warning.contains("Sign: could not serialise the GUI (not drawn): ") && warning.contains("ImageLabel.Size to be of type UDim2"), "{warning}");
	}

	#[test]
	fn local_gui_images_spritesheets_fonts_and_map_guis_fold_stamps_into_content_hash() {
		use rbx_dom_weak::types::{Content, Font, FontStyle, FontWeight, Vector2};

		let dir = std::env::temp_dir().join(format!("r-object-gui-local-stamp-test-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&dir);
		std::fs::create_dir_all(&dir).unwrap();

		let sign = dir.join("sign.png");
		let sprite = dir.join("sheet.png");
		let font_ttf = dir.join("custom.ttf");
		let font_json = dir.join("custom_font.json");
		let map_sign = dir.join("map_sign.png");
		std::fs::write(&sign, b"PNG_RED_A_123456").unwrap();
		std::fs::write(&sprite, b"SPRITE_SHEET_V1_").unwrap();
		std::fs::write(&font_ttf, b"TTF_FONT_DATA_V1").unwrap();
		let font_ttf_uri = format!("file:///{}", font_ttf.display().to_string().replace('\\', "/"));
		std::fs::write(&font_json, format!("{{\"name\":\"Custom\",\"faces\":[{{\"name\":\"Regular\",\"weight\":400,\"style\":\"normal\",\"assetId\":\"{font_ttf_uri}\"}}]}}")).unwrap();
		std::fs::write(&map_sign, b"MAP_SIGN_IMG_V1_").unwrap();

		let uri = |p: &std::path::Path| format!("file:///{}", p.display().to_string().replace('\\', "/"));

		// 1. SurfaceGui + BillboardGui + ImageRectOffset sprite sheet + local FontFace JSON (relative path)
		let build_scene = || {
			let mut model = ModelBuilder::new("GuiStamps");
			let part = model.part(&PartSpec::default());
			let surface = model.child(part, InstanceBuilder::new("SurfaceGui").with_name("SurfaceSign"));
			model.child(surface, InstanceBuilder::new("ImageLabel").with_property("ImageContent", Content::from_uri(uri(&sign))));

			let billboard = model.child(part, InstanceBuilder::new("BillboardGui").with_name("BillboardSign").with_property("Size", UDim2::new(UDim::new(4.0, 0), UDim::new(2.0, 0))));
			model.child(
				billboard,
				InstanceBuilder::new("ImageLabel")
					.with_property("ImageContent", Content::from_uri(uri(&sprite)))
					.with_property("ImageRectOffset", Vector2::new(64.0, 0.0))
					.with_property("ImageRectSize", Vector2::new(64.0, 64.0)),
			);

			let text_gui = model.child(part, InstanceBuilder::new("SurfaceGui").with_name("FontSign"));
			let font = Font { family: "custom_font.json".into(), weight: FontWeight::Regular, style: FontStyle::Normal, cached_face_id: None };
			model.child(text_gui, InstanceBuilder::new("TextLabel").with_property("FontFace", font));

			let mut document = model.into_document();
			document.read_relative_to(&dir);

			// Also attach a lending map (--map) carrying its own SurfaceGui with a local image.
			let mut map = ModelBuilder::new("Setting");
			let map_part = map.part(&PartSpec::default());
			let map_gui = map.child(map_part, InstanceBuilder::new("SurfaceGui").with_name("MapSign"));
			map.child(map_gui, InstanceBuilder::new("ImageLabel").with_property("ImageContent", Content::from_uri(uri(&map_sign))));
			document.add_setting(&map.into_document(), None);
			crate::scene::extract::extract(&document)
		};

		let first = build_scene();
		assert_eq!(first.guis.len(), 4);
		let hash_of = |scene: &crate::scene::Scene, suffix: &str| scene.guis.iter().find(|gui| gui.path.ends_with(suffix)).unwrap().content_hash;

		// Same files -> identical hashes.
		let same = build_scene();
		for name in ["SurfaceSign", "BillboardSign", "FontSign", "MapSign"] {
			assert_eq!(hash_of(&first, name), hash_of(&same, name), "{name} unchanged");
		}

		// Rewrite each file with same length, different bytes -> only that GUI's hash changes.
		std::fs::write(&sign, b"PNG_BLUE_B_12345").unwrap();
		let after_sign = build_scene();
		assert_ne!(hash_of(&first, "SurfaceSign"), hash_of(&after_sign, "SurfaceSign"), "SurfaceGui local image must change hash");
		assert_eq!(hash_of(&first, "BillboardSign"), hash_of(&after_sign, "BillboardSign"));

		std::fs::write(&sprite, b"SPRITE_SHEET_V2_").unwrap();
		let after_sprite = build_scene();
		assert_ne!(hash_of(&first, "BillboardSign"), hash_of(&after_sprite, "BillboardSign"), "BillboardGui ImageRectOffset sheet must change hash");

		// Rewrite the local .ttf referenced inside custom_font.json (without changing the JSON itself).
		std::fs::write(&font_ttf, b"TTF_FONT_DATA_V2").unwrap();
		let after_ttf = build_scene();
		assert_ne!(hash_of(&first, "FontSign"), hash_of(&after_ttf, "FontSign"), "local FontFace .ttf referenced by font JSON must change hash");

		// Rewrite the local image in the --map GUI.
		std::fs::write(&map_sign, b"MAP_SIGN_IMG_V2_").unwrap();
		let after_map = build_scene();
		assert_ne!(hash_of(&first, "MapSign"), hash_of(&after_map, "MapSign"), "GUI under --map must change hash");

		let _ = std::fs::remove_dir_all(&dir);
	}
}
