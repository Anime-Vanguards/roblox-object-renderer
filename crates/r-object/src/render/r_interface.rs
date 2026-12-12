//! r-interface, the offline Roblox UI renderer, draws SurfaceGui and BillboardGui content for render::guis
//! (notes/render.md "GUIs"). The GUIs a render misses go into one atlas model per GUI scale and glyph
//! scale (SurfaceGuis are laid out at their canvas's pixels: `--glyph-scale`, render::guis): a
//! ScreenGui per GUI (keeping its ZIndexBehavior) holding a Frame the size of its canvas at whole
//! device pixels of the atlas, with the GUI's children in it. r-interface draws the atlas with a transparent
//! background, and it is cut back into one image per GUI.
//!
//! r-interface is found through `R_OBJECT_R_INTERFACE`, then `R_INTERFACE_HOME` (each a checkout directory or its `cli/r-interface.mjs`),
//! then beside this checkout (`../r-interface`), then `r-interface` / `r-interface.mjs` on `PATH`; Node through
//! `R_OBJECT_NODE`, else `node` on the PATH. An atlas goes straight
//! to r-interface's render service (`r-interface serve`, the same engine arguments `r-interface render --model` sends
//! it) once an `r-interface render` through Node has started that service and it answers as this checkout's,
//! running the current engine build: Node's start-up and r-interface.mjs's checks cost 170-870 ms a call,
//! the service's draw of an atlas 30-650 ms (2026-10-10). Each call draws into one of a few work directories kept
//! between calls, so r-interface's service finds the images it decoded for the last atlas at the same paths
//! (its decoded images are keyed by file path).

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use parking_lot::Mutex;
use rbx_dom_weak::types::{Attributes, ContentType, Enum, UDim, UDim2, Variant};
use rbx_dom_weak::{InstanceBuilder, WeakDom};

use super::gui_fit::Fit;
use crate::scene::chrome::Timing;

/// A path without Windows' verbatim prefix ([`crate::output::plain_path`]): r-interface.mjs runs only when
/// Node's resolved argument equals its own path.
fn plain(path: &Path) -> PathBuf {
	crate::output::plain_path(path)
}

/// A path as r-interface names itself by it (its cli/paths.mjs `ROOT`, the path Node loaded r-interface.mjs from: absolute,
/// `..` taken out, then symbolic links resolved). r-interface's service has its ports from that name and answers
/// `/health` with it ([`direct::ports`], `direct::owns`), so a checkout named any other way finds no
/// service and every atlas goes through Node. Windows' absolute path ([`plain`]) has no `..` already;
/// elsewhere `std::path::absolute` keeps it, and the checkout beside r-object's is found through one
/// (`<r-object>/../r-interface`).
fn named(path: &Path) -> PathBuf {
	let path = plain(path);
	#[cfg(not(windows))]
	{
		let mut direct = PathBuf::new();
		for component in path.components() {
			match component {
				std::path::Component::CurDir => {}
				std::path::Component::ParentDir => {
					direct.pop();
				}
				other => direct.push(other),
			}
		}
		std::fs::canonicalize(&direct).unwrap_or(direct)
	}
	#[cfg(windows)]
	path
}

/// Resolves a candidate checkout directory or `.../cli/r-interface.mjs` path to its r-interface checkout root, named as
/// r-interface names itself ([`named`]).
fn checkout_root(path: &Path) -> Option<PathBuf> {
	let candidate = named(path);
	if candidate.join("cli").join("r-interface.mjs").is_file() {
		return Some(candidate);
	}
	if candidate.is_file()
		&& candidate.file_name().is_some_and(|name| name.eq_ignore_ascii_case("r-interface.mjs"))
		&& candidate.parent().is_some_and(|parent| parent.file_name().is_some_and(|name| name.eq_ignore_ascii_case("cli")))
	{
		return candidate.parent().and_then(Path::parent).map(plain);
	}
	None
}

/// Checks whether an executable or script in a `PATH` folder lives inside (or symlinks into) an r-interface
/// checkout.
fn checkout_from_path_entry(dir: &Path) -> Option<PathBuf> {
	let names: &[&str] = if cfg!(windows) { &["r-interface.mjs", "r-interface.cmd", "r-interface.bat", "r-interface.exe", "r-interface"] } else { &["r-interface", "r-interface.mjs"] };
	for name in names {
		let entry = dir.join(name);
		if !entry.is_file() {
			continue;
		}
		let resolved = std::fs::canonicalize(&entry).unwrap_or(entry);
		if let Some(root) = checkout_root(&resolved) {
			return Some(root);
		}
		for ancestor in resolved.ancestors().skip(1).take(3) {
			if let Some(root) = checkout_root(ancestor) {
				return Some(root);
			}
		}
	}
	None
}

fn locate_with_diagnosed(
	r_object_r_interface: Option<std::ffi::OsString>,
	r_interface_home: Option<std::ffi::OsString>,
	checkout: Option<PathBuf>,
	path_env: Option<std::ffi::OsString>,
	cwd: Option<&Path>,
) -> std::result::Result<Option<PathBuf>, String> {
	if let Some(value) = r_object_r_interface.filter(|value| !value.is_empty()) {
		return match checkout_root(Path::new(&value)) {
			Some(root) => Ok(Some(root)),
			None => Err(format!("R_OBJECT_R_INTERFACE points at {}, which is not an r-interface checkout (expected cli/r-interface.mjs)", Path::new(&value).display())),
		};
	}
	if let Some(value) = r_interface_home.filter(|value| !value.is_empty())
		&& let Some(root) = checkout_root(Path::new(&value))
	{
		return Ok(Some(root));
	}
	if let Some(sibling) = checkout.map(|dir| dir.join("..").join("r-interface"))
		&& let Some(root) = checkout_root(&sibling)
	{
		return Ok(Some(root));
	}
	if let Some(paths) = path_env {
		for dir in std::env::split_paths(&paths) {
			// Skip empty PATH segments (such as a trailing `;` / `:`) so we never probe cwd.
			if dir.as_os_str().is_empty() {
				continue;
			}
			let dir = if dir.is_relative() {
				match cwd {
					Some(base) => base.join(&dir),
					None => dir,
				}
			} else {
				dir
			};
			if let Some(root) = checkout_from_path_entry(&dir) {
				return Ok(Some(root));
			}
		}
	}
	Ok(None)
}

/// The r-interface checkout to use, if there is one: `R_OBJECT_R_INTERFACE`, then `R_INTERFACE_HOME`, then a sibling
/// `../r-interface` beside an `r-object` checkout, then `r-interface` / `r-interface.mjs` on `PATH`.
/// Returns `Err` when `R_OBJECT_R_INTERFACE` is explicitly set to a path that is not an r-interface checkout instead of
/// silently falling through to another installation.
pub fn locate_diagnosed() -> std::result::Result<Option<PathBuf>, String> {
	if let Some(drawer) = IN_PROCESS.get() {
		return Ok(Some(PathBuf::from(drawer.name())));
	}
	locate_with_diagnosed(std::env::var_os("R_OBJECT_R_INTERFACE"), std::env::var_os("R_INTERFACE_HOME"), crate::output::checkout_dir(), std::env::var_os("PATH"), None)
}

/// The r-interface checkout to use, if there is one (`None` when absent or when `R_OBJECT_R_INTERFACE` is invalid).
pub fn locate() -> Option<PathBuf> {
	locate_diagnosed().ok().flatten()
}

/// One world GUI handed directly from `r-object` to an in-process `r-interface` without cloning its [`WeakDom`] into an
/// intermediate atlas DOM ([`InProcess::render_guis_into`]).
pub struct DirectGui<'a> {
	pub dom: &'a WeakDom,
	pub root: rbx_dom_weak::types::Ref,
	pub canvas: [f32; 2],
	pub margin: [u32; 2],
	pub cell: [u32; 2],
	pub z_index_behavior: u32,
	pub world: Option<&'static str>,
}

/// How an in-process `r-interface` draws an atlas handed over directly as a [`WeakDom`] ([`InProcess::render_dom_texture`],
/// [`InProcess::render_dom_into`], [`InProcess::render_guis_into`]): its logical viewport in GUI pixels, device scale,
/// optional glyph scale, empty project root, and offline mode.
#[derive(Clone, Copy, Debug)]
pub struct AtlasSpec<'a> {
	pub width: f64,
	pub height: f64,
	pub scale: f32,
	pub glyph_scale: Option<f32>,
	pub roots: &'a Path,
	pub offline: bool,
}

/// r-interface drawing in this process: a program that is r-interface itself and draws with r-object (r-interface's `play`) has r-object's GUIs drawn by its
/// own engine and renderer instead of through an r-interface checkout. Set once, before the first GUI is drawn ([`draw_in_process`]).
pub trait InProcess: Send + Sync {
	/// What it is called in r-object's messages (where a checkout's path goes).
	fn name(&self) -> String;
	/// Which build draws, as [`revision`] gives a checkout's: images cached on disk follow it.
	fn revision(&self) -> String;
	/// One render as r-interface's render service does a `/render` with `"pixels": "rgba"` and `"files": false`: `argv` the engine
	/// arguments (`--repo`, `--roots`, `--model` or `--fixture`, the view, `--background transparent`), `out` its output
	/// directory, `offline` no downloads. Its result as the service answers it (`width`, `height`, `summary`,
	/// `renderErrors`, `phases`) and the straight-alpha RGBA rows.
	fn render(&self, argv: &[String], out: &Path, offline: bool) -> Result<(serde_json::Value, Vec<u8>)>;
	/// [`InProcess::render`] left on the GPU of the device r-object draws with: its result and a texture of what it drew, the
	/// premultiplied RGBA8 its frame target held, in a texture of its own the next render does not draw over (bound and
	/// copied from), so r-object's GUI textures are made of it there without the pixels coming back (render::guis); None when
	/// it cannot.
	fn render_texture(&self, _argv: &[String], _out: &Path, _offline: bool) -> Option<Result<(serde_json::Value, wgpu::Texture)>> {
		None
	}
	/// [`InProcess::render_texture`] of an atlas model held in memory, with nothing on disk: `model` the rbxm bytes a
	/// `--model` file would hold, `args` the engine arguments but `--repo` and `--model` (`--roots`, the view, the time,
	/// the background). The same result and texture as `render_texture` of the model written to a file; None when it
	/// cannot (the model then goes through a file).
	fn render_model_texture(&self, _model: &[u8], _args: &[String], _offline: bool) -> Option<Result<(serde_json::Value, wgpu::Texture)>> {
		None
	}
	/// [`InProcess::render_model_texture`] of an atlas already built as a [`WeakDom`] whose top-level `ScreenGui`s are
	/// `roots`: no `.rbxm` encoding or decoding. Returns `None` when not supported (falls back to
	/// [`InProcess::render_model_texture`]).
	fn render_dom_texture(&self, _dom: &WeakDom, _roots: &[rbx_dom_weak::types::Ref], _spec: &AtlasSpec<'_>) -> Option<Result<(serde_json::Value, wgpu::Texture)>> {
		None
	}
	/// [`InProcess::render_dom_texture`], borrowing the renderer's own frame target texture inside `consume` while it is
	/// held, so `r-object` can read its cells straight into its GUI textures on the same queue without copying the atlas
	/// texture first. Returns `None` when not supported (falls back to [`InProcess::render_dom_texture`] or
	/// [`InProcess::render_model_texture`]).
	fn render_dom_into(&self, _dom: &WeakDom, _roots: &[rbx_dom_weak::types::Ref], _spec: &AtlasSpec<'_>, _consume: &mut dyn FnMut(&wgpu::Texture) -> Result<()>) -> Option<Result<serde_json::Value>> {
		None
	}
	/// [`InProcess::render_dom_into`] taking each GUI's pruned [`WeakDom`] directly (zero `WeakDom` cloning) and
	/// sharing `r-interface`'s open [`wgpu::CommandEncoder`] with `consume` (single queue submission, oversized frame target
	/// allowed). Returns `None` when not supported (falls back to [`InProcess::render_dom_into`]).
	fn render_guis_into(
		&self,
		_guis: &[DirectGui<'_>],
		_spec: &AtlasSpec<'_>,
		_pixel_size: (u32, u32),
		_consume: &mut dyn FnMut(&mut wgpu::CommandEncoder, &wgpu::Texture) -> Result<()>,
	) -> Option<Result<serde_json::Value>> {
		None
	}
}

/// Whether an in-process r-interface receives world-GUI atlases directly as a [`WeakDom`] and borrows its frame target
/// ([`InProcess::render_dom_into`] / [`InProcess::render_dom_texture`]): unless `R_OBJECT_WORLD_GUI_DIRECT=0`, which falls
/// back to encoding `.rbxm` bytes and calling [`InProcess::render_model_texture`].
pub(crate) fn world_gui_direct() -> bool {
	static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
	*ON.get_or_init(|| std::env::var("R_OBJECT_WORLD_GUI_DIRECT").map_or(true, |value| value != "0"))
}

/// Whether an in-process r-interface is given its atlases through files (`R_OBJECT_WORLD_GUI_DISK=1`: the model written into a work
/// directory and named on its command line, as before [`InProcess::render_model_texture`]) rather than in memory.
pub(crate) fn world_guis_through_disk() -> bool {
	static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
	*ON.get_or_init(|| std::env::var("R_OBJECT_WORLD_GUI_DISK").is_ok_and(|value| value == "1"))
}

/// Whether an in-process r-interface draws this process's GUIs in memory and leaves them on the GPU
/// ([`InProcess::render_model_texture`]): none of them is then read from or kept in the disk cache. Not under
/// `R_OBJECT_WORLD_GUI_DISK=1` or `R_OBJECT_LIVE_GUI_GPU=0`.
pub(crate) fn drawn_in_memory() -> bool {
	IN_PROCESS.get().is_some() && gui_textures_on_gpu() && !world_guis_through_disk()
}

/// Whether an in-process r-interface's GUIs stay on the GPU ([`InProcess::render_texture`]): unless `R_OBJECT_LIVE_GUI_GPU=0`, which
/// has their pixels read back as r-interface's render service answers them.
fn gui_textures_on_gpu() -> bool {
	static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
	*ON.get_or_init(|| std::env::var("R_OBJECT_LIVE_GUI_GPU").map_or(true, |value| value != "0"))
}

static IN_PROCESS: std::sync::OnceLock<Arc<dyn InProcess>> = std::sync::OnceLock::new();

/// Has r-object's GUIs drawn by `drawer` in this process from now on ([`InProcess`]); false when one was set already.
pub fn draw_in_process(drawer: Arc<dyn InProcess>) -> bool {
	IN_PROCESS.set(drawer).is_ok()
}

/// r-interface's state dir as its CLI resolves it (cli/paths.mjs): R_INTERFACE_STATE_DIR, R_INTERFACE_CACHE_DIR, else the
/// checkout's `.cache`.
fn state_dir(r_interface: &Path) -> PathBuf {
	let given = ["R_INTERFACE_STATE_DIR", "R_INTERFACE_CACHE_DIR"].into_iter().find_map(|name| std::env::var_os(name).filter(|value| !value.is_empty())).map(PathBuf::from);
	plain(&given.unwrap_or_else(|| r_interface.join(".cache")))
}

/// The native app's manifest (`native-app/manifest.json` in r-interface's state dir, R_INTERFACE_STATE_DIR or its
/// checkout's `.cache`), when there is one.
fn native_manifest(r_interface: &Path) -> Option<serde_json::Value> {
	let state_dir = ["R_INTERFACE_STATE_DIR", "R_INTERFACE_CACHE_DIR"].into_iter().find_map(|name| std::env::var_os(name).filter(|value| !value.is_empty())).map(PathBuf::from);
	state_dir.into_iter().chain([r_interface.join(".cache")]).find_map(|directory| {
		let manifest = std::fs::read_to_string(directory.join("native-app").join("manifest.json")).ok()?;
		serde_json::from_str(&manifest).ok()
	})
}

/// Which r-interface draws: its native app's build fingerprint (`native-app/manifest.json` in r-interface's state dir,
/// R_INTERFACE_STATE_DIR or its checkout's `.cache`), so images cached on disk follow r-interface's updates; "unbuilt"
/// before its first build.
pub fn revision(r_interface: &Path) -> String {
	if let Some(drawer) = IN_PROCESS.get() {
		return drawer.revision();
	}
	match native_manifest(r_interface).and_then(|manifest| manifest["buildFingerprint"].as_str().map(str::to_string)) {
		Some(fingerprint) => fingerprint.chars().take(16).collect(),
		None => "unbuilt".into(),
	}
}

fn node() -> PathBuf {
	match std::env::var_os("R_OBJECT_NODE") {
		Some(path) if !path.is_empty() => PathBuf::from(path),
		_ => PathBuf::from("node"),
	}
}

/// A GUI to draw: its subtree (a binary model whose root holds the GUI instance) and canvas.
pub struct Request {
	pub content: Arc<Vec<u8>>,
	/// The GUI's pruned 2D DOM subtree beside `content`, when available (avoids `.rbxm` decoding in [`atlas_dom`]).
	pub dom: Option<crate::scene::guis::GuiDom>,
	/// Canvas size in GUI pixels.
	pub canvas: [f32; 2],
	/// Device pixels kept around the canvas for content that overflows it (a GUI that does not clip): left, top, right, bottom.
	pub margins: [u32; 4],
	/// `Enum.ZIndexBehavior` of the GUI.
	pub z_index_behavior: u32,
	/// Live local-file snapshots captured when this request's [`GuiKey`] was built.
	pub local_snaps: Arc<[(PathBuf, Option<r_object_assets::FileSnapshot>)]>,
	/// The world GUI whose content this is ("BillboardGui", "SurfaceGui"; None: a ScreenGui's or a name tag's): r-interface
	/// draws it as a client draws that kind's content ([`WORLD_ATTRIBUTE`]).
	pub world: Option<&'static str>,
}

/// The attribute of an atlas ScreenGui naming the world GUI whose content it holds: r-interface (R11b on) draws a Path2D there
/// as a solid strip at 4 samples a pixel and a BillboardGui's TextScaled text by its own size rule, as a client does
/// (r-interface docs/render.md "World GUIs"); an older r-interface ignores it ([`OLD_R_INTERFACE_WORLD`]).
pub const WORLD_ATTRIBUTE: &str = "RInterfaceWorldGui";

/// The attribute of an atlas cell's Frame that stands for the canvas of a world GUI that does not clip: an r-interface that
/// knows it leaves out what lies wholly past the canvas, as a client does, and says how far the rest reaches
/// ([`Report::reaches`]); an older one ignores it, and the GUI is drawn as before.
pub const CANVAS_ATTRIBUTE: &str = "RInterfaceWorldCanvas";

/// What a render's report says when the r-interface it found ignores [`WORLD_ATTRIBUTE`]: world GUIs' Path2Ds and billboards'
/// TextScaled text are drawn as a ScreenGui's, as before.
pub const OLD_R_INTERFACE_WORLD: &str = "draws world GUIs as ScreenGuis (r-interface without R11b's RInterfaceWorldGui): Path2Ds in SurfaceGuis and BillboardGuis are drawn with a ScreenGui's soft edge, and BillboardGui TextScaled text at a ScreenGui's whole size, where a Roblox client draws them otherwise (update r-interface)";

/// Whether r-interface drew world GUIs' content as such: an r-interface that reads [`WORLD_ATTRIBUTE`] reports its world layers
/// (`worldGuis` in the service's summary, `world` on the scene's layers); an older one neither.
fn drew_world_guis(summary: &serde_json::Value, scene: impl FnOnce() -> Option<Vec<u8>>) -> bool {
	#[derive(serde::Deserialize)]
	struct Scene {
		#[serde(default)]
		layers: Vec<Layer>,
	}
	#[derive(serde::Deserialize)]
	struct Layer {
		world: Option<String>,
	}
	summary.get("worldGuis").and_then(serde_json::Value::as_u64).is_some_and(|count| count > 0)
		|| scene().and_then(|scene| serde_json::from_slice::<Scene>(&scene).ok()).is_some_and(|scene| scene.layers.iter().any(|layer| layer.world.is_some()))
}

/// A GUI's pixels: straight-alpha RGBA8 (display values), the canvas covering `canvas · scale` device
/// pixels from `margin`; or, drawn by an in-process r-interface that leaves them on the GPU, where they lie there (`texture`,
/// `rgba` then empty).
pub struct Image {
	pub width: u32,
	pub height: u32,
	pub rgba: Vec<u8>,
	pub texture: Option<AtlasCell>,
	/// True when every local file read for this GUI matched the snapshot taken when its key was
	/// built; false when any local file moved, so the image is drawn once and not kept under that key.
	pub stable: bool,
}

impl Image {
	/// This image of a canvas drawn with `from`, cut to the smaller margins of `to` at the same scale.
	pub(super) fn cut(mut self, from: &Fit, to: &Fit, canvas: [f32; 2]) -> Image {
		let (width, height) = to.size(canvas);
		let (left, top) = (from.margins[0] - to.margins[0], from.margins[1] - to.margins[1]);
		match &mut self.texture {
			Some(cell) => cell.at = [cell.at[0] + left, cell.at[1] + top],
			None => {
				let bytes = |pixels: u32| pixels as usize * 4;
				let rows = self.rgba.chunks_exact(bytes(self.width)).skip(top as usize).take(height as usize);
				self.rgba = rows.flat_map(|row| row[bytes(left)..bytes(left + width)].iter().copied()).collect();
			}
		}
		Image { width, height, ..self }
	}
}

/// Where a GUI's image lies in an atlas an in-process r-interface left on the GPU ([`InProcess::render_texture`]): the atlas (the
/// premultiplied RGBA8 r-interface's frame target held) and the cell's top-left texel.
#[derive(Clone)]
pub struct AtlasCell {
	pub atlas: Arc<wgpu::Texture>,
	pub at: [u32; 2],
}

/// What r-interface reported besides the pixels (missing images and fonts, script errors).
#[derive(Default)]
pub struct Report {
	pub warnings: Vec<String>,
	pub milliseconds: f64,
	/// How far each request's content draws past its canvas (left, top, right, bottom in GUI pixels), in their order: none of
	/// one that clips, nor from an r-interface that does not say.
	pub(super) reaches: Vec<Option<[f32; 4]>>,
}

/// Device pixels of a GUI's image: its canvas at `scale` and the margins on both sides.
pub fn image_size(canvas: [f32; 2], scale: f32, margin: [u32; 2]) -> (u32, u32) {
	cell_size(canvas, scale, [margin[0], margin[1], margin[0], margin[1]])
}

/// [`image_size`] with margins of their own (left, top, right, bottom).
pub(super) fn cell_size(canvas: [f32; 2], scale: f32, [left, top, right, bottom]: [u32; 4]) -> (u32, u32) {
	let size = |value: f32, margins: u32| ((value * scale - 0.01).ceil() as u32).max(1) + margins;
	(size(canvas[0], left + right), size(canvas[1], top + bottom))
}

/// How far past their canvases an atlas's GUIs draw ([`CANVAS_ATTRIBUTE`]), by their index (their ScreenGui's DisplayOrder):
/// the service's summary says (`worldReach`), else the scene's layers do (`reach`).
fn reaches(summary: &serde_json::Value, count: usize, scene: impl FnOnce() -> Option<Vec<u8>>) -> Vec<Option<[f32; 4]>> {
	#[derive(serde::Deserialize)]
	#[serde(rename_all = "camelCase")]
	struct Layer {
		display_order: f64,
		#[serde(default)]
		reach: Option<[f32; 4]>,
	}
	#[derive(serde::Deserialize)]
	struct Scene {
		#[serde(default)]
		layers: Vec<Layer>,
	}
	let layers = match summary.get("worldReach").filter(|reach| !reach.is_null()) {
		Some(told) => serde_json::from_value::<Vec<Layer>>(told.clone()).ok(),
		None => scene().and_then(|scene| serde_json::from_slice::<Scene>(&scene).ok()).map(|scene| scene.layers),
	};
	let mut reaches = vec![None; count];
	for layer in layers.into_iter().flatten() {
		if let Some(reach) = reaches.get_mut(layer.display_order as usize).filter(|_| layer.display_order >= 0.0) {
			*reach = layer.reach;
		}
	}
	reaches
}

/// The children of a GUI root that only shape a GuiObject: under a LayerCollector they do nothing,
/// under the atlas's canvas Frame they would pad, scale, constrain or outline it.
pub const ROOT_ONLY: [&str; 9] = ["UIPadding", "UIScale", "UIAspectRatioConstraint", "UISizeConstraint", "UITextSizeConstraint", "UICorner", "UIStroke", "UIGradient", "UIFlexItem"];

/// Empty space between atlas cells (device pixels).
const GAP: u32 = 2;
/// The atlas's width limit (device pixels); wider canvases get a row of their own.
const ATLAS_WIDTH: u32 = 4096;
/// A taller atlas is split in two (r-interface draws its frame on the GPU in one go).
const ATLAS_HEIGHT: u32 = 4096;

/// A whole-and-fraction UDim for a logical length: the fraction as scale of `parent`.
fn udim(length: f64, parent: f64) -> UDim {
	let whole = length.floor();
	UDim::new(((length - whole) / parent) as f32, whole as i32)
}

/// The step in device pixels at which a GUI drawn at `scale` and laid out at `glyph_scale` starts on a whole pixel of its
/// layout: the smallest whole number of device pixels that is a whole number of layout pixels (scale 6 at glyph scale 1:
/// 6; 1.5: 3), else 1 (none up to 1024, or no glyph scale). r-interface lays an atlas out on the layout's pixel grid from its
/// origin, so a canvas starting between two of its pixels has its text's pens and rasters off its own grid (at 6 device
/// pixels a canvas pixel, a canvas two device pixels in: its text a third of a canvas pixel off and brighter than a
/// client's, fixtures/world-guis.luau "text" rows 0.11 rms against 0.008 on the grid).
pub fn alignment(scale: f32, glyph_scale: Option<f32>) -> u32 {
	glyph_scale.and_then(|glyph_scale| layout_step(scale, glyph_scale)).unwrap_or(1)
}

/// [`alignment`]'s step for a glyph scale; `None` when no step up to 1024 device pixels is a whole number of layout
/// pixels (a scale capped to a texture in 1/1024 steps: render::guis keeps glyph-scaled keys off those).
pub fn layout_step(scale: f32, glyph_scale: f32) -> Option<u32> {
	if !(glyph_scale > 0.0 && scale > 0.0) {
		return None;
	}
	let per_pixel = glyph_scale as f64 / scale as f64;
	(1..=1024u32).find(|&step| {
		let layout = step as f64 * per_pixel;
		(layout - layout.round()).abs() < 1e-6
	})
}

/// Shelf packing, tallest first: each image's top-left corner and the atlas's size; corners on multiples of `align`
/// device pixels ([`alignment`]).
fn pack(sizes: &[(u32, u32)], align: u32) -> (Vec<(u32, u32)>, u32, u32) {
	let up = |value: u32| value.div_ceil(align) * align;
	let mut order: Vec<usize> = (0..sizes.len()).collect();
	order.sort_by_key(|&index| std::cmp::Reverse(sizes[index].1));
	let mut cells = vec![(0u32, 0u32); sizes.len()];
	let start = up(GAP);
	let (mut x, mut y, mut row_height, mut width) = (start, start, 0u32, 0u32);
	for &index in &order {
		let (w, h) = sizes[index];
		if x > start && x + w + GAP > ATLAS_WIDTH {
			x = start;
			y = up(y + row_height + GAP);
			row_height = 0;
		}
		cells[index] = (x, y);
		x = up(x + w + GAP);
		width = width.max(x);
		row_height = row_height.max(h);
	}
	(cells, width, y + row_height + GAP)
}

/// Work directories kept between r-interface calls: `<base>/work/<pid>-<slot>`, one per call running at once.
/// r-interface's service keys the images it decoded by their path in the output directory, so an atlas drawn
/// in the same directory as the last finds them decoded (a game mode's telegraphs: 130 ms of a
/// 320 ms call went to decoding the same images again in a new directory).
static SLOTS: Mutex<Vec<bool>> = Mutex::new(Vec::new());

struct Slot(usize);

impl Slot {
	fn take() -> Self {
		let mut slots = SLOTS.lock();
		let index = slots.iter().position(|taken| !taken).unwrap_or_else(|| {
			slots.push(false);
			slots.len() - 1
		});
		slots[index] = true;
		Slot(index)
	}

	fn directory(&self, base: &Path) -> PathBuf {
		base.join("work").join(format!("{}-{}", std::process::id(), self.0))
	}
}

impl Drop for Slot {
	fn drop(&mut self) {
		SLOTS.lock()[self.0] = false;
	}
}

/// One rendered GUI from [`render_with`]: either already converted into a GPU texture `T` directly from an
/// in-process `r-interface`'s borrowed frame target (zero atlas texture copy), or a regular [`Image`].
pub(super) enum Rendered<T> {
	Direct { texture: T, stable: bool },
	Image(Image),
}

type DirectConsumer<'a, T> = &'a mut dyn FnMut(Option<&mut wgpu::CommandEncoder>, &wgpu::Texture, usize, &[(u32, u32)], &[(u32, u32)]) -> Result<Vec<T>>;

/// Draws `requests` at `scale` device pixels per GUI pixel in one r-interface render (or, when they do not
/// fit one atlas, in several one after another); one image per request. With a `glyph_scale`, r-interface lays
/// the GUIs out and rasterises their text at that scale and draws the text magnified to `scale`, frames
/// sharp at it (`--glyph-scale`), as a Roblox client draws a SurfaceGui; an r-interface without the option draws
/// as without it, and the report says so ([`OLD_R_INTERFACE_GLYPHS`]). `base` holds the work directories
/// (`<base>/work`).
pub fn render(r_interface: &Path, requests: &[Request], scale: f32, glyph_scale: Option<f32>, base: &Path, offline: bool) -> Result<(Vec<Image>, Report)> {
	let mut none: Option<DirectConsumer<'_, ()>> = None;
	let (rendered, report) = render_with_offset(r_interface, requests, 0, scale, glyph_scale, base, offline, &mut none)?;
	let images = rendered
		.into_iter()
		.map(|item| match item {
			Rendered::Image(image) => image,
			Rendered::Direct { .. } => unreachable!("direct GPU consumer was not provided"),
		})
		.collect();
	Ok((images, report))
}

/// [`render`], letting `consume` read each atlas's cells straight from an in-process `r-interface`'s borrowed frame target
/// when [`InProcess::render_guis_into`] or [`InProcess::render_dom_into`] is supported.
pub(super) fn render_with<T>(
	r_interface: &Path,
	requests: &[Request],
	scale: f32,
	glyph_scale: Option<f32>,
	base: &Path,
	offline: bool,
	mut consume: impl FnMut(Option<&mut wgpu::CommandEncoder>, &wgpu::Texture, usize, &[(u32, u32)], &[(u32, u32)]) -> Result<Vec<T>>,
) -> Result<(Vec<Rendered<T>>, Report)> {
	let mut consumer: Option<DirectConsumer<'_, T>> = Some(&mut consume);
	render_with_offset(r_interface, requests, 0, scale, glyph_scale, base, offline, &mut consumer)
}

#[allow(clippy::too_many_arguments)]
fn render_with_offset<T>(
	r_interface: &Path,
	requests: &[Request],
	offset: usize,
	scale: f32,
	glyph_scale: Option<f32>,
	base: &Path,
	offline: bool,
	consume: &mut Option<DirectConsumer<'_, T>>,
) -> Result<(Vec<Rendered<T>>, Report)> {
	let sizes: Vec<(u32, u32)> = requests.iter().map(|request| cell_size(request.canvas, scale, request.margins)).collect();
	let (cells, width, height) = pack(&sizes, alignment(scale, glyph_scale));
	if height > ATLAS_HEIGHT && requests.len() > 1 {
		let (first, second) = requests.split_at(requests.len() / 2);
		let (mut images, mut report) = render_with_offset(r_interface, first, offset, scale, glyph_scale, base, offline, consume)?;
		let (more, more_report) = render_with_offset(r_interface, second, offset + first.len(), scale, glyph_scale, base, offline, consume)?;
		images.extend(more);
		for warning in more_report.warnings {
			if !report.warnings.contains(&warning) {
				report.warnings.push(warning);
			}
		}
		report.milliseconds += more_report.milliseconds;
		report.reaches.extend(more_report.reaches);
		return Ok((images, report));
	}
	let slot = Slot::take();
	render_atlas_with(r_interface, requests, offset, &sizes, &cells, (width, height), (scale, glyph_scale), &slot.directory(base), offline, consume)
}

/// What a render's report says when the r-interface it found has no `--glyph-scale` (r-interface v0.14.0 and older):
/// SurfaceGuis' text is then laid out and rasterised at the image's scale, as before.
pub const OLD_R_INTERFACE_GLYPHS: &str = "has no --glyph-scale (r-interface v0.14.0 or older): SurfaceGui text is laid out and rasterised at the image's scale rather than at the canvas's, as a Roblox client draws it (update r-interface)";

/// Whether the scene r-interface wrote for a call (its `scene.json`) was laid out at a glyph scale: an r-interface with
/// `--glyph-scale` writes `viewport.glyphScale` beside `scale`; an older one skips the unknown option
/// and writes none.
fn laid_out_at_glyph_scale(scene: &[u8]) -> bool {
	#[derive(serde::Deserialize)]
	struct Scene {
		viewport: Option<Viewport>,
	}
	#[derive(serde::Deserialize)]
	struct Viewport {
		#[serde(rename = "glyphScale")]
		glyph_scale: Option<f64>,
	}
	serde_json::from_slice::<Scene>(scene).ok().and_then(|scene| scene.viewport).and_then(|viewport| viewport.glyph_scale).is_some_and(|scale| scale > 0.0)
}

/// Stages every unique local file referenced by `requests` into `<work>/local/<len>-<hex>.<ext>`
/// after reading its bytes and verifying each request's snapshot against the bytes read.
///
/// Rewriting local URIs in the atlas model to content-addressed copies under `<work>/local/`
/// accomplishes two things at once:
/// 1. What r-interface reads is guaranteed to be the exact bytes whose snapshot we verified (never a later
///    mutation, even while r-interface runs).
/// 2. r-interface's warm service caches decoded images by `(path, len, mtime)`; pointing r-interface at an
///    immutable content-addressed path prevents r-interface from returning stale decoded pixels on same-tick
///    or mtime-restored saves, while still hitting r-interface's decoded-image cache across repeated draws
///    of unchanged files.
pub(super) fn stage_local_files(requests: &[Request], work: &Path) -> (HashMap<PathBuf, String>, Vec<bool>) {
	let mut unique: Vec<PathBuf> = Vec::new();
	for request in requests {
		for (path, _) in request.local_snaps.iter() {
			if !unique.contains(path) {
				unique.push(path.clone());
			}
		}
	}
	if unique.is_empty() {
		return (HashMap::new(), vec![true; requests.len()]);
	}
	let local_dir = plain(&work.join("local"));
	let _ = std::fs::create_dir_all(&local_dir);
	let mut read_bytes: HashMap<PathBuf, Option<Vec<u8>>> = HashMap::with_capacity(unique.len());
	let mut staged_uris: HashMap<PathBuf, String> = HashMap::with_capacity(unique.len());
	let mut keep_names: std::collections::HashSet<String> = std::collections::HashSet::new();
	// Stage non-JSON files first so any FontFace .json referencing local faces can rewrite them too.
	unique.sort_by_key(|path| path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("json")));
	for path in &unique {
		crate::render::run_test_read_hook(path);
		match std::fs::read(path) {
			Ok(bytes) => {
				let write_bytes = if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("json")) {
					rewrite_font_json(&bytes, path.parent(), &staged_uris).unwrap_or_else(|| bytes.clone())
				} else {
					bytes.clone()
				};
				let stamp = r_object_assets::FileStamp::of_bytes(&write_bytes);
				let suffix = stamp.key_suffix().replace(':', "-");
				let ext = path.extension().and_then(|ext| ext.to_str()).filter(|ext| ext.bytes().all(|b| b.is_ascii_alphanumeric())).unwrap_or("bin");
				let file_name = format!("{suffix}.{ext}");
				let target = local_dir.join(&file_name);
				if !target.is_file() {
					let _ = r_object_assets::store::write(&target, &write_bytes);
				}
				keep_names.insert(file_name);
				let uri = format!("file:///{}", target.display().to_string().replace('\\', "/").replace('%', "%25").replace(' ', "%20"));
				staged_uris.insert(path.clone(), uri);
				read_bytes.insert(path.clone(), Some(bytes));
			}
			Err(_) => {
				read_bytes.insert(path.clone(), None);
			}
		}
	}
	// Keep `<work>/local` bounded across many edits.
	if let Ok(entries) = std::fs::read_dir(&local_dir) {
		let mut files: Vec<(std::time::SystemTime, PathBuf, String)> = entries
			.flatten()
			.filter_map(|entry| {
				let name = entry.file_name().to_string_lossy().into_owned();
				let modified = entry.metadata().ok()?.modified().ok()?;
				Some((modified, entry.path(), name))
			})
			.collect();
		if files.len() > 128 {
			files.sort_by_key(|(modified, _, _)| *modified);
			let excess = files.len() - 64;
			for (_, path, name) in files.into_iter().take(excess) {
				if !keep_names.contains(&name) {
					let _ = std::fs::remove_file(path);
				}
			}
		}
	}
	let stable = requests
		.iter()
		.map(|request| {
			request.local_snaps.iter().all(|(path, snap)| match (snap, read_bytes.get(path).and_then(|bytes| bytes.as_deref())) {
				(Some(snap), Some(bytes)) => snap.verify_read(path, bytes),
				(None, None) => !path.exists(),
				_ => false,
			})
		})
		.collect();
	(staged_uris, stable)
}

/// Rewrites local `faces[].assetId` references in a FontFace JSON to their staged URIs.
fn rewrite_font_json(bytes: &[u8], parent: Option<&Path>, staged: &HashMap<PathBuf, String>) -> Option<Vec<u8>> {
	let mut value = serde_json::from_slice::<serde_json::Value>(bytes).ok()?;
	let faces = value.get_mut("faces")?.as_array_mut()?;
	let mut changed = false;
	for face in faces {
		let Some(asset_id) = face.get("assetId").and_then(|v| v.as_str()).map(str::to_string) else {
			continue;
		};
		let path = if let Some(path) = crate::scene::guis::local_file_from_uri(&asset_id) {
			if path.is_relative() { parent.map(|dir| dir.join(&path)).unwrap_or(path) } else { path }
		} else if !asset_id.contains("://")
			&& let Some(dir) = parent
		{
			dir.join(asset_id.trim())
		} else {
			continue;
		};
		if let Some(uri) = staged.get(&path) {
			face["assetId"] = serde_json::Value::String(uri.clone());
			changed = true;
		}
	}
	changed.then(|| serde_json::to_vec(&value).ok()).flatten()
}

/// Rewrites any local URI inside `dom` under `root` whose path is in `staged` to its immutable
/// staged URI (keeping any `#fragment`).
fn rewrite_staged_uris(dom: &mut WeakDom, root: rbx_dom_weak::types::Ref, staged: &HashMap<PathBuf, String>) {
	if staged.is_empty() {
		return;
	}
	let rewrite = |uri: &str| -> Option<String> {
		let (base, fragment) = match uri.trim().split_once('#') {
			Some((base, fragment)) => (base, Some(fragment)),
			None => (uri.trim(), None),
		};
		let path = crate::scene::guis::local_file_from_uri(base)?;
		let mut out = staged.get(&path)?.clone();
		if let Some(fragment) = fragment {
			out.push('#');
			out.push_str(fragment);
		}
		Some(out)
	};
	let referents: Vec<rbx_dom_weak::types::Ref> = dom.descendants_of(root).map(|instance| instance.referent()).collect();
	for referent in referents {
		let Some(instance) = dom.get_by_ref_mut(referent) else {
			continue;
		};
		for value in instance.properties.values_mut() {
			match value {
				Variant::Content(content) => {
					if let ContentType::Uri(uri) = content.value()
						&& let Some(new_uri) = rewrite(uri)
					{
						*value = rbx_dom_weak::types::Content::from_uri(new_uri).into();
					}
				}
				Variant::ContentId(id) => {
					if let Some(new_uri) = rewrite(id.as_str()) {
						*value = rbx_dom_weak::types::ContentId::from(new_uri).into();
					}
				}
				Variant::Font(font) => {
					let family = rewrite(&font.family);
					let cached = font.cached_face_id.as_deref().and_then(&rewrite);
					if family.is_some() || cached.is_some() {
						let mut updated = font.clone();
						if let Some(uri) = family {
							updated.family = uri;
						}
						if let Some(uri) = cached {
							updated.cached_face_id = Some(uri);
						}
						*value = Variant::Font(updated);
					}
				}
				_ => {}
			}
		}
	}
}

/// A GUI's content (a model whose root holds the GUI) with what its GUI holds laid out in `layout` (x,
/// y, width, height in GUI pixels of a canvas of `canvas`) and drawn wherever it reaches in the canvas:
/// its children moved into a Frame of that rect that draws nothing and does not clip. A ScreenGui below
/// the top bar or in its band is laid out so and drawn over the whole view, as a Roblox client draws it
/// (render::guis). Children that only shape their parent ([`ROOT_ONLY`]) stay on the GUI, where the
/// atlas leaves them out as before.
pub fn inset_content(content: &[u8], layout: [f32; 4], canvas: [f32; 2]) -> Result<Vec<u8>> {
	let mut dom = rbx_binary::from_reader(content).map_err(|error| anyhow!("GUI content: {error}"))?;
	let gui = dom.root().children().first().copied().context("GUI content without the GUI")?;
	let children: Vec<_> = dom
		.get_by_ref(gui)
		.context("GUI content")?
		.children()
		.iter()
		.copied()
		.filter(|&child| dom.get_by_ref(child).is_some_and(|instance| !ROOT_ONLY.contains(&instance.class.as_str())))
		.collect();
	// per axis: its start as whole GUI pixels, its length to the canvas's far edge by scale (a view's
	// width in GUI pixels need not be whole) or else as whole GUI pixels
	let axis = |start: f32, length: f32, side: f32| {
		let start = start.round();
		let size = if (start + length - side).abs() < 1.0 / 1024.0 { UDim::new(1.0, -(start as i32)) } else { UDim::new(0.0, length.round() as i32) };
		(UDim::new(0.0, start as i32), size)
	};
	let (x, width) = axis(layout[0], layout[2], canvas[0]);
	let (y, height) = axis(layout[1], layout[3], canvas[1]);
	let inset = dom.insert(
		gui,
		InstanceBuilder::new("Frame")
			.with_name("RObjectInset")
			.with_property("Position", UDim2::new(x, y))
			.with_property("Size", UDim2::new(width, height))
			.with_property("BackgroundTransparency", 1.0f32)
			.with_property("BorderSizePixel", 0i32)
			.with_property("ClipsDescendants", false),
	);
	for child in children {
		dom.transfer_within(child, inset);
	}
	let mut model = Vec::new();
	rbx_binary::to_writer(&mut model, &dom, &[gui]).map_err(|error| anyhow!("writing the GUI content: {error}"))?;
	Ok(model)
}

/// The atlas DOM: a ScreenGui per request at its cell, holding the GUI's children. When `use_dom` is true and a
/// request carries its pruned [`crate::scene::guis::GuiDom`], its children are cloned straight from memory without
/// decoding `request.content`.
fn atlas_dom(requests: &[Request], cells: &[(u32, u32)], (width, height): (u32, u32), scale: f32, staged: &HashMap<PathBuf, String>, use_dom: bool) -> Result<(WeakDom, Vec<rbx_dom_weak::types::Ref>)> {
	let (logical_width, logical_height) = (width as f64 / scale as f64, height as f64 / scale as f64);
	let mut atlas = WeakDom::new(InstanceBuilder::new("DataModel"));
	let root = atlas.root_ref();
	let mut roots = Vec::with_capacity(requests.len());
	for (index, request) in requests.iter().enumerate() {
		let decoded;
		let (content, gui): (&WeakDom, rbx_dom_weak::types::Ref) = match request.dom.as_ref().filter(|_| use_dom || request.content.is_empty()) {
			Some(held) => (held.dom.as_ref(), held.root),
			None => {
				decoded = rbx_binary::from_reader(request.content.as_slice()).map_err(|error| anyhow!("GUI content: {error}"))?;
				let gui = decoded.root().children().first().copied().context("GUI content without the GUI")?;
				(&decoded, gui)
			}
		};
		let mut builder = InstanceBuilder::new("ScreenGui")
			.with_name(format!("RObjectGui{index}"))
			.with_property("IgnoreGuiInset", true)
			.with_property("ResetOnSpawn", false)
			.with_property("DisplayOrder", index as i32)
			.with_property("ZIndexBehavior", Enum::from_u32(request.z_index_behavior));
		// (a world GUI's content: its kind, for r-interface to draw it as a client draws that kind's)
		if let Some(world) = request.world {
			builder = builder.with_property("Attributes", Attributes::new().with(WORLD_ATTRIBUTE, Variant::String(world.into())));
		}
		let screen = atlas.insert(root, builder);
		roots.push(screen);
		let scale = scale as f64;
		let (cell_x, cell_y) = cells[index];
		let frame = |name: &str, position: UDim2, size: UDim2, clips: bool| {
			InstanceBuilder::new("Frame")
				.with_name(name)
				.with_property("Position", position)
				.with_property("Size", size)
				.with_property("BackgroundTransparency", 1.0f32)
				.with_property("BorderSizePixel", 0i32)
				.with_property("ClipsDescendants", clips)
		};
		let [canvas_width, canvas_height] = request.canvas.map(f64::from);
		let canvas = if request.margins == [0; 4] {
			// the canvas is the cell, clipping its content
			let position = UDim2::new(udim(cell_x as f64 / scale, logical_width), udim(cell_y as f64 / scale, logical_height));
			atlas.insert(screen, frame("Canvas", position, UDim2::new(udim(canvas_width, logical_width), udim(canvas_height, logical_height)), true))
		} else {
			// a clipping cell around a canvas that does not clip (margins on every side)
			let [left, top, right, bottom] = request.margins.map(|margin| margin as f64 / scale);
			let (cell_width, cell_height) = (canvas_width + (left + right), canvas_height + (top + bottom));
			let position = UDim2::new(udim(cell_x as f64 / scale, logical_width), udim(cell_y as f64 / scale, logical_height));
			let cell = atlas.insert(screen, frame("Cell", position, UDim2::new(udim(cell_width, logical_width), udim(cell_height, logical_height)), true));
			let inner = UDim2::new(udim(left, cell_width), udim(top, cell_height));
			let mut canvas = frame("Canvas", inner, UDim2::new(udim(canvas_width, cell_width), udim(canvas_height, cell_height)), false);
			if request.world.is_some() {
				canvas = canvas.with_property("Attributes", Attributes::new().with(CANVAS_ATTRIBUTE, Variant::Bool(true)));
			}
			atlas.insert(cell, canvas)
		};
		let gui_instance = content.get_by_ref(gui).context("GUI content")?;
		for &child in gui_instance.children() {
			let Some(instance) = content.get_by_ref(child) else {
				continue;
			};
			if ROOT_ONLY.contains(&instance.class.as_str()) {
				continue;
			}
			let clone = content.clone_into_external(child, &mut atlas);
			atlas.transfer_within(clone, canvas);
		}
		rewrite_staged_uris(&mut atlas, screen, staged);
	}
	Ok((atlas, roots))
}

/// The atlas model: a ScreenGui per request at its cell, holding the GUI's children. r-interface draws an
/// atlas's GUIs a little differently by where they fall in it (an edge pixel 2-9 levels off here and
/// there: its sizes and places are fractions of the atlas, and its vertices are scaled into the
/// atlas's viewport), so a GUI's image depends on what shared its atlas.
fn atlas_model(requests: &[Request], cells: &[(u32, u32)], (width, height): (u32, u32), scale: f32, staged: &HashMap<PathBuf, String>) -> Result<Vec<u8>> {
	let (atlas, roots) = atlas_dom(requests, cells, (width, height), scale, staged, world_gui_direct())?;
	let mut model = Vec::new();
	rbx_binary::to_writer(&mut model, &atlas, &roots).map_err(|error| anyhow!("writing the GUI atlas: {error}"))?;
	Ok(model)
}

/// The empty project an atlas is drawn in (no story roots, no Studio snapshots), the same directory every time: r-interface keeps a
/// preloaded VM per startup configuration. Made once per state directory.
fn empty_project() -> Result<PathBuf> {
	static MADE: Mutex<Option<PathBuf>> = Mutex::new(None);
	let empty = plain(&crate::output::state_dir().join("guis").join("project"));
	let mut made = MADE.lock();
	if made.as_ref() != Some(&empty) {
		std::fs::create_dir_all(&empty)?;
		*made = Some(empty.clone());
	}
	Ok(empty)
}

enum InMemory<T> {
	Direct { summary: serde_json::Value, textures: Vec<T>, built: Duration },
	Atlas { summary: serde_json::Value, texture: Arc<wgpu::Texture>, built: Duration },
}

/// [`render_atlas_with`]'s atlas handed to an in-process r-interface in memory: prefers [`InProcess::render_dom_into`] (zero
/// `.rbxm` encode/decode and zero atlas texture copy), then [`InProcess::render_dom_texture`], then
/// [`InProcess::render_model_texture`] (and falls straight to `render_model_texture` when `R_OBJECT_WORLD_GUI_DIRECT=0`).
/// None when there is no such r-interface, when a request reads local files (they are staged into the work directory) or when
/// the r-interface cannot (the file path then).
#[allow(clippy::too_many_arguments)]
fn render_atlas_in_memory_with<T>(
	requests: &[Request],
	offset: usize,
	sizes: &[(u32, u32)],
	cells: &[(u32, u32)],
	(width, height): (u32, u32),
	(scale, glyph_scale): (f32, Option<f32>),
	offline: bool,
	consume: &mut Option<DirectConsumer<'_, T>>,
) -> Option<Result<InMemory<T>>> {
	if world_guis_through_disk() || !gui_textures_on_gpu() || requests.iter().any(|request| !request.local_snaps.is_empty()) {
		return None;
	}
	let drawer = IN_PROCESS.get()?;
	let started = Instant::now();
	let (logical_width, logical_height) = (width as f64 / scale as f64, height as f64 / scale as f64);
	let empty = match empty_project() {
		Ok(empty) => empty,
		Err(error) => return Some(Err(error)),
	};
	let direct = world_gui_direct();
	if direct {
		let spec = AtlasSpec { width: logical_width, height: logical_height, scale, glyph_scale, roots: &empty, offline };
		if let Some(consume) = consume.as_deref_mut()
			// (a GUI that does not clip goes through an atlas of its own making: its cell's margins may differ side by side)
			&& requests.iter().all(|request| request.dom.is_some() && request.margins == [0; 4])
		{
			let guis: Vec<DirectGui<'_>> = requests
				.iter()
				.zip(cells)
				.map(|(request, &(x, y))| {
					let held = request.dom.as_ref().expect("checked above");
					DirectGui {
						dom: held.dom.as_ref(),
						root: held.root,
						canvas: request.canvas,
						margin: [0, 0],
						cell: [x, y],
						z_index_behavior: request.z_index_behavior,
						world: request.world,
					}
				})
				.collect();
			let built = started.elapsed();
			let mut direct_textures: Option<Vec<T>> = None;
			let mut cb = |encoder: &mut wgpu::CommandEncoder, atlas_tex: &wgpu::Texture| -> Result<()> {
				if atlas_tex.width() < width || atlas_tex.height() < height {
					bail!("r-interface drew the GUI atlas at {}x{}, expected at least {width}x{height}", atlas_tex.width(), atlas_tex.height());
				}
				let made = consume(Some(encoder), atlas_tex, offset, sizes, cells)?;
				anyhow::ensure!(made.len() == requests.len(), "direct GPU consumer returned {} textures for {} requests", made.len(), requests.len());
				direct_textures = Some(made);
				Ok(())
			};
			if let Some(drawn) = drawer.render_guis_into(&guis, &spec, (width, height), &mut cb) {
				return Some(drawn.and_then(|result| {
					let size = (result["width"].as_u64(), result["height"].as_u64());
					let summary = direct::drawn_summary(&result, started.elapsed().as_secs_f64())
						.filter(|_| size == (Some(u64::from(width)), Some(u64::from(height))))
						.with_context(|| format!("{} drew no transparent image of the expected size", drawer.name()))?;
					let textures = direct_textures.with_context(|| format!("{} returned without handing over its frame target", drawer.name()))?;
					Ok(InMemory::Direct { summary, textures, built })
				}));
			}
		}
	}
	let (dom, roots) = match atlas_dom(requests, cells, (width, height), scale, &HashMap::new(), direct) {
		Ok(built) => built,
		Err(error) => return Some(Err(error)),
	};
	if direct {
		let built = started.elapsed();
		let spec = AtlasSpec { width: logical_width, height: logical_height, scale, glyph_scale, roots: &empty, offline };
		if let Some(consume) = consume.as_deref_mut() {
			let mut direct_textures: Option<Vec<T>> = None;
			let mut cb = |atlas_tex: &wgpu::Texture| -> Result<()> {
				if atlas_tex.width() < width || atlas_tex.height() < height {
					bail!("r-interface drew the GUI atlas at {}x{}, expected at least {width}x{height}", atlas_tex.width(), atlas_tex.height());
				}
				let made = consume(None, atlas_tex, offset, sizes, cells)?;
				anyhow::ensure!(made.len() == requests.len(), "direct GPU consumer returned {} textures for {} requests", made.len(), requests.len());
				direct_textures = Some(made);
				Ok(())
			};
			if let Some(drawn) = drawer.render_dom_into(&dom, &roots, &spec, &mut cb) {
				return Some(drawn.and_then(|result| {
					let size = (result["width"].as_u64(), result["height"].as_u64());
					let summary = direct::drawn_summary(&result, started.elapsed().as_secs_f64())
						.filter(|_| size == (Some(u64::from(width)), Some(u64::from(height))))
						.with_context(|| format!("{} drew no transparent image of the expected size", drawer.name()))?;
					let textures = direct_textures.with_context(|| format!("{} returned without handing over its frame target", drawer.name()))?;
					Ok(InMemory::Direct { summary, textures, built })
				}));
			}
		}
		if let Some(drawn) = drawer.render_dom_texture(&dom, &roots, &spec) {
			return Some(drawn.and_then(|(result, texture)| {
				let size = (result["width"].as_u64(), result["height"].as_u64());
				let summary = direct::drawn_summary(&result, started.elapsed().as_secs_f64())
					.filter(|_| size == (Some(u64::from(texture.width())), Some(u64::from(texture.height()))))
					.with_context(|| format!("{} drew no transparent image of the expected size", drawer.name()))?;
				Ok(InMemory::Atlas { summary, texture: Arc::new(texture), built })
			}));
		}
	}
	let mut model = Vec::new();
	if let Err(error) = rbx_binary::to_writer(&mut model, &dom, &roots).map_err(|error| anyhow!("writing the GUI atlas: {error}")) {
		return Some(Err(error));
	}
	// (the arguments the file's call has, but --repo and --model: the same view, time and background)
	let atlas = Atlas { model: Path::new(""), viewport: format!("{logical_width}x{logical_height}"), scale: format!("{scale}"), glyph_scale: glyph_scale.map(|glyph_scale| format!("{glyph_scale}")), empty: &empty, out: Path::new(""), offline, play: None };
	let mut args = vec!["--roots".to_string(), empty.to_string_lossy().into_owned()];
	args.extend(atlas.draw_args());
	let built = started.elapsed();
	let drawn = drawer.render_model_texture(&model, &args, offline)?;
	Some(drawn.and_then(|(result, texture)| {
		let size = (result["width"].as_u64(), result["height"].as_u64());
		let summary = direct::drawn_summary(&result, started.elapsed().as_secs_f64())
			.filter(|_| size == (Some(u64::from(texture.width())), Some(u64::from(texture.height()))))
			.with_context(|| format!("{} drew no transparent image of the expected size", drawer.name()))?;
		Ok(InMemory::Atlas { summary, texture: Arc::new(texture), built })
	}))
}

/// An atlas an in-process r-interface left on the GPU cut into its GUIs' images: each its cell of the atlas ([`AtlasCell`]).
fn atlas_cells(texture: Arc<wgpu::Texture>, sizes: &[(u32, u32)], cells: &[(u32, u32)], stable: &[bool], (width, height): (u32, u32), mut report: Report, started: Instant) -> Result<(Vec<Image>, Report)> {
	if (texture.width(), texture.height()) != (width, height) {
		bail!("r-interface drew the GUI atlas at {}x{}, expected {width}x{height}", texture.width(), texture.height());
	}
	let images = sizes
		.iter()
		.zip(cells)
		.zip(stable)
		.map(|((&(w, h), &(cell_x, cell_y)), &stable)| Image { width: w, height: h, rgba: Vec::new(), texture: Some(AtlasCell { atlas: texture.clone(), at: [cell_x, cell_y] }), stable })
		.collect();
	report.milliseconds = started.elapsed().as_secs_f64() * 1000.0;
	Ok((images, report))
}

#[allow(clippy::too_many_arguments)]
fn render_atlas_with<T>(
	r_interface: &Path,
	requests: &[Request],
	offset: usize,
	sizes: &[(u32, u32)],
	cells: &[(u32, u32)],
	(width, height): (u32, u32),
	(scale, glyph_scale): (f32, Option<f32>),
	work: &Path,
	offline: bool,
	consume: &mut Option<DirectConsumer<'_, T>>,
) -> Result<(Vec<Rendered<T>>, Report)> {
	let started = Instant::now();
	let profile = std::env::var_os("R_OBJECT_PROFILE").is_some();
	// (an in-process r-interface takes the atlas in memory: nothing is written)
	if let Some(drawn) = render_atlas_in_memory_with(requests, offset, sizes, cells, (width, height), (scale, glyph_scale), offline, consume) {
		let drawn = drawn?;
		let (summary, built, how) = match &drawn {
			InMemory::Direct { summary, built, .. } => (summary, *built, "in process, direct, on the GPU"),
			InMemory::Atlas { summary, built, .. } => (summary, *built, "in process, in memory, on the GPU"),
		};
		if profile {
			// (the lines the call through a file prints, the model's build and the call apart)
			eprintln!("profile: r-interface atlas {width}x{height} of {} GUIs built in {:.1} ms (in memory)", requests.len(), built.as_secs_f64() * 1000.0);
			let line = format!("profile: r-interface call {:.1} ms ({how}) seconds {} phases {} steps {}", started.elapsed().saturating_sub(built).as_secs_f64() * 1000.0, summary["seconds"], summary["phases"], summary["pngSteps"]);
			eprintln!("{line}");
		}
		let mut report = Report::default();
		if glyph_scale.is_some() && summary.get("glyphScale").is_none_or(|v| v.as_f64().is_none()) {
			report.warnings.push(format!("r-interface at {} {OLD_R_INTERFACE_GLYPHS}", r_interface.display()));
		}
		if requests.iter().any(|request| request.world.is_some()) && !drew_world_guis(summary, || None) {
			report.warnings.push(format!("r-interface at {} {OLD_R_INTERFACE_WORLD}", r_interface.display()));
		}
		report_problems(summary, &mut report, "");
		report.reaches = reaches(summary, requests.len(), || None);
		return match drawn {
			InMemory::Direct { textures, .. } => {
				report.milliseconds = started.elapsed().as_secs_f64() * 1000.0;
				Ok((textures.into_iter().map(|texture| Rendered::Direct { texture, stable: true }).collect(), report))
			}
			InMemory::Atlas { texture, .. } => {
				let (images, report) = atlas_cells(texture, sizes, cells, &vec![true; requests.len()], (width, height), report, started)?;
				Ok((images.into_iter().map(Rendered::Image).collect(), report))
			}
		};
	}
	let (logical_width, logical_height) = (width as f64 / scale as f64, height as f64 / scale as f64);
	std::fs::create_dir_all(work).with_context(|| format!("creating {}", work.display()))?;
	let work = plain(work);
	let staging = Instant::now();
	let (staged, stable) = stage_local_files(requests, &work);
	let modelling = Instant::now();
	let model = atlas_model(requests, cells, (width, height), scale, &staged)?;
	let model_path = work.join("atlas.rbxm");
	let writing = Instant::now();
	std::fs::write(&model_path, &model)?;
	let wrote = Instant::now();
	let out = work.join("out");
	// the directory is kept between calls: an earlier atlas's image must never be read as this one's
	for stale in ["render.png", "scene.json", "manifest.json"] {
		let _ = std::fs::remove_file(out.join(stale));
	}
	let empty = empty_project()?;
	if profile {
		let ms = |from: Instant, to: Instant| (to - from).as_secs_f64() * 1000.0;
		eprintln!("profile: r-interface atlas {width}x{height} of {} GUIs built in {:.1} ms (directory {:.1}, staging {:.1}, model {:.1}, write {:.1}, clear {:.1})", requests.len(), started.elapsed().as_secs_f64() * 1000.0, ms(started, staging), ms(staging, modelling), ms(modelling, writing), ms(writing, wrote), ms(wrote, Instant::now()));
	}
	let call = Instant::now();
	let atlas = Atlas { model: &model_path, viewport: format!("{logical_width}x{logical_height}"), scale: format!("{scale}"), glyph_scale: glyph_scale.map(|glyph_scale| format!("{glyph_scale}")), empty: &empty, out: &out, offline, play: None };
	// (an in-process r-interface leaves what it drew on the GPU)
	let on_gpu = if gui_textures_on_gpu() { direct::render_on_gpu(r_interface, &atlas) } else { None };
	let (summary, pixels, texture, how) = match on_gpu {
		Some(drawn) => {
			let (summary, texture) = drawn?;
			(summary, None, Some(texture), "in process, on the GPU")
		}
		None => {
			let (summary, pixels, how) = direct::render_or_node(r_interface, &atlas)?;
			(summary, pixels, None, how)
		}
	};
	if profile {
		// (formatted whole first: stderr is unbuffered, and a JSON value writes itself a token at a time)
		let line = format!("profile: r-interface call {:.1} ms ({how}) seconds {} phases {} steps {}", call.elapsed().as_secs_f64() * 1000.0, summary["seconds"], summary["phases"], summary["pngSteps"]);
		eprintln!("{line}");
	}
	let mut report = Report::default();
	// an r-interface without --glyph-scale skips it (its service and its CLI alike) and draws as without it
	if atlas.glyph_scale.is_some() && !(summary.get("glyphScale").is_some_and(|v| v.as_f64().is_some()) || std::fs::read(out.join("scene.json")).is_ok_and(|scene| laid_out_at_glyph_scale(&scene))) {
		report.warnings.push(format!("r-interface at {} {OLD_R_INTERFACE_GLYPHS}", r_interface.display()));
	}
	// (only a render that sent world GUIs reads the scene for it)
	if requests.iter().any(|request| request.world.is_some()) && !drew_world_guis(&summary, || std::fs::read(out.join("scene.json")).ok()) {
		report.warnings.push(format!("r-interface at {} {OLD_R_INTERFACE_WORLD}", r_interface.display()));
	}
	report_problems(&summary, &mut report, "");
	report.reaches = if requests.iter().any(|request| request.world.is_some() && request.margins != [0; 4]) { reaches(&summary, requests.len(), || std::fs::read(out.join("scene.json")).ok()) } else { vec![None; requests.len()] };
	if let Some(texture) = texture {
		let (images, report) = atlas_cells(texture, sizes, cells, &stable, (width, height), report, started)?;
		return Ok((images.into_iter().map(Rendered::Image).collect(), report));
	}
	// the service's pixels as they came (r-interface 261164e on), else its render.png
	let (atlas_width, atlas_height, pixels) = match pixels {
		Some(pixels) => pixels,
		None => {
			let decode_start = Instant::now();
			let decoded = crate::output::decode_png(&out.join("render.png")).context("r-interface's render.png")?;
			if profile {
				eprintln!("profile: r-interface atlas decode {:.1} ms", decode_start.elapsed().as_secs_f64() * 1000.0);
			}
			decoded
		}
	};
	if (atlas_width, atlas_height) != (width, height) {
		bail!("r-interface drew the GUI atlas at {atlas_width}x{atlas_height}, expected {width}x{height}");
	}
	let mut images = Vec::with_capacity(requests.len());
	for (index, &(w, h)) in sizes.iter().enumerate() {
		let (cell_x, cell_y) = cells[index];
		let mut rgba = Vec::with_capacity((w * h * 4) as usize);
		// (cut back into its GUIs' images below)
		for row in cell_y..cell_y + h {
			let start = ((row * width + cell_x) * 4) as usize;
			rgba.extend_from_slice(&pixels[start..start + (w * 4) as usize]);
		}
		images.push(Image { width: w, height: h, rgba, texture: None, stable: stable[index] });
	}
	report.milliseconds = started.elapsed().as_secs_f64() * 1000.0;
	if profile {
		eprintln!("profile: r-interface atlas done in {:.1} ms, {:.1} after its call", report.milliseconds, call.elapsed().as_secs_f64() * 1000.0);
	}
	Ok((images.into_iter().map(Rendered::Image).collect(), report))
}

/// Roblox's own GUI over a recording of play, for r-interface to draw ([`render_chrome`]): the fixture that puts the
/// recording's state in a play-mode client (scene::chrome::Chrome::drawn_by), the view in GUI pixels, the device pixels
/// per GUI pixel and the client's device.
pub struct Chrome<'a> {
	pub fixture: &'a [u8],
	pub canvas: [f32; 2],
	pub scale: f32,
	pub device: &'a str,
}

/// What a render's report says when the r-interface it found draws no Roblox GUI in play mode (r-interface v0.14.0 and older): the
/// recording's picture is drawn without it, as before.
pub const OLD_R_INTERFACE_CHROME: &str = "draws no Roblox GUI in play mode (r-interface v0.14.0 or older): the top bar, player list and health bar a Roblox client shows over a game are left out of recordings of play (update r-interface)";

/// [`OLD_R_INTERFACE_CHROME`] of an r-interface.
pub(crate) fn old_r_interface_chrome(r_interface: &Path) -> String {
	format!("r-interface at {} {OLD_R_INTERFACE_CHROME}", r_interface.display())
}

/// What [`chrome_timing`] found of the r-interface builds asked in this process, by their [`revision`].
static TIMINGS: Mutex<Vec<(String, Option<Timing>)>> = Mutex::new(Vec::new());

/// The run [`chrome_timing`] asks an r-interface: a character hurt (a run's first hit, over by its 60th frame), then in its Heartbeats
/// chat turned off, the player list off and on, chat on and off in two frames running, a later hit, and one in its fade with
/// another three frames after.
const TIMING_FIXTURE: &str = r#"-- what an r-interface does with a run's calls and hits (r-object render::r_interface::chrome_timing)
return function()
	local StarterGui = game:GetService("StarterGui")
	local Character = Instance.new("Model")
	local Humanoid = Instance.new("Humanoid")
	Humanoid.Parent = Character
	Character.Parent = workspace
	game:GetService("Players").LocalPlayer.Character = Character
	local Drawn = Instance.new("IntValue")
	local Changes = {
		[2] = function() Humanoid.Health = 90 end,
		[62] = function() StarterGui:SetCoreGuiEnabled(Enum.CoreGuiType.Chat, false) end,
		[80] = function() StarterGui:SetCoreGuiEnabled(Enum.CoreGuiType.PlayerList, false) end,
		[90] = function() StarterGui:SetCoreGuiEnabled(Enum.CoreGuiType.PlayerList, true) end,
		[102] = function() StarterGui:SetCoreGuiEnabled(Enum.CoreGuiType.Chat, true) end,
		[103] = function() StarterGui:SetCoreGuiEnabled(Enum.CoreGuiType.Chat, false) end,
		[114] = function() Humanoid.Health = 70 end,
		[134] = function() Humanoid.Health = 50 end,
		[137] = function() Humanoid.Health = 30 end,
	}
	local Frame = 0
	local Connection = game:GetService("RunService").Heartbeat:Connect(function()
		Frame += 1
		Drawn.Value = Frame
		local Change = Changes[Frame]
		if Change then Change() end
	end)
	return function() Connection:Disconnect() end
end
"#;

/// The frames it draws, from the 60th on.
const TIMING_FRAMES: u32 = 83;

/// An r-interface's timing from the frames of [`TIMING_FIXTURE`] drawn (the first is the 60th) that show the same as the frame before
/// them; `None` when all do: Roblox's own GUI is not drawn.
fn timing_of(repeats: &[u32]) -> Option<Timing> {
	let changes = |frame: u32| !repeats.contains(&(frame - 60));
	if !(61..60 + TIMING_FRAMES).any(changes) {
		return None;
	}
	Some(Timing {
		// its first step, the frame of the call or the one after
		chat: !changes(62) && changes(63),
		// the list comes back
		calls: !changes(90) && changes(91),
		// the flash comes up over six frames, then shows the same in two more: they end a frame later
		hits: changes(120) && !changes(122),
		// the second hit of two starts it again, or the first one's comes up to its end (then shows the same in two more)
		bursts: changes(140) && !changes(141),
		// chat off has eight steps from where it settles; those of on and off a frame apart are nearly one another's, over by the
		// seventh
		adds: changes(104) && !changes(110),
	})
}

/// What `r-interface` does with a run's calls and hits, `None` when it draws no Roblox GUI in play mode (v0.14.0 and older:
/// [`OLD_R_INTERFACE_CHROME`]). r-interface's builds differ in it and its version and scene.json do not say so: one short run does, once a
/// build (kept in `base` and by this process).
pub(crate) fn chrome_timing(r_interface: &Path, base: &Path, offline: bool) -> Result<Option<Timing>> {
	let mut known = TIMINGS.lock();
	let find = |known: &[(String, Option<Timing>)], build: &str| known.iter().find(|(of, _)| of == build).map(|(_, timing)| *timing);
	let build = revision(r_interface);
	if let Some(timing) = find(&known, &build) {
		return Ok(timing);
	}
	let file = base.join("chrome-timing.json");
	if build != "unbuilt"
		&& let Some(timing) = std::fs::read(&file).ok().and_then(|bytes| serde_json::from_slice::<Option<Timing>>(&bytes).ok())
	{
		known.push((build, timing));
		return Ok(timing);
	}
	let slot = Slot::take();
	let work = plain(&slot.directory(base));
	std::fs::create_dir_all(&work).with_context(|| format!("creating {}", work.display()))?;
	let fixture = work.join("chrome-timing.luau");
	std::fs::write(&fixture, TIMING_FIXTURE)?;
	let out = work.join("chrome-timing");
	let empty = plain(&crate::output::state_dir().join("guis").join("project"));
	std::fs::create_dir_all(&empty)?;
	let play = Play { device: "desktop", sequence: Some(Sequence { frames: TIMING_FRAMES, images: false }) };
	let run = Atlas { model: &fixture, viewport: "640x360".into(), scale: "1".into(), glyph_scale: None, empty: &empty, out: &out, offline, play: Some(play) };
	let call = Instant::now();
	let (summary, how) = match direct::sequence(r_interface, &run) {
		Some(summary) => (summary, "service"),
		None => {
			let summary = through_node(r_interface, &run)?;
			direct::found_after_node(r_interface);
			(summary, "node")
		}
	};
	let _ = std::fs::remove_dir_all(&out);
	let repeats: Vec<u32> = summary["repeats"].as_array().context("r-interface's sequence said nothing of its frames")?.iter().filter_map(|index| Some(index.as_u64()? as u32)).collect();
	let timing = timing_of(&repeats);
	if std::env::var_os("R_OBJECT_PROFILE").is_some() {
		eprintln!("profile: r-interface chrome timing {timing:?} {:.1} ms ({how})", call.elapsed().as_secs_f64() * 1000.0);
	}
	// (r-interface may have rebuilt itself for it)
	let drawn_by = revision(r_interface);
	if drawn_by == build && build != "unbuilt" {
		let _ = crate::output::write_atomic(&file, &serde_json::to_vec(&timing)?);
	}
	known.push((drawn_by, timing));
	Ok(timing)
}

/// What a call's summary says went wrong, as a report's warnings (`of`: in what, after script errors).
fn report_problems(summary: &serde_json::Value, report: &mut Report, of: &str) {
	for (key, label) in [("missingImages", "missing image"), ("missingFonts", "missing font"), ("renderErrors", "render error")] {
		for entry in summary[key].as_array().into_iter().flatten() {
			report.warnings.push(format!("r-interface: {label}: {}", entry.as_str().map(str::to_string).unwrap_or_else(|| entry.to_string())));
		}
	}
	if summary["scriptErrors"].as_u64().unwrap_or(0) > 0 {
		report.warnings.push(format!("r-interface: {} script errors{of}", summary["scriptErrors"]));
	}
}

/// Roblox's own GUI drawn by r-interface as a play-mode client running `chrome`'s fixture draws it, alone over a transparent
/// background: the image of the view (`canvas` at `scale`, straight alpha). `base` holds the work directories
/// (`<base>/work`).
pub fn render_chrome(r_interface: &Path, chrome: &Chrome, base: &Path, offline: bool) -> Result<(Image, Report)> {
	let started = Instant::now();
	let mut report = Report::default();
	let slot = Slot::take();
	let work = plain(&slot.directory(base));
	std::fs::create_dir_all(&work).with_context(|| format!("creating {}", work.display()))?;
	let fixture = work.join("chrome.luau");
	std::fs::write(&fixture, chrome.fixture)?;
	let out = work.join("chrome");
	for stale in ["render.png", "scene.json", "manifest.json"] {
		let _ = std::fs::remove_file(out.join(stale));
	}
	let empty = plain(&crate::output::state_dir().join("guis").join("project"));
	std::fs::create_dir_all(&empty)?;
	let (width, height) = image_size(chrome.canvas, chrome.scale, [0, 0]);
	let scale = chrome.scale as f64;
	let run = Atlas {
		model: &fixture,
		viewport: format!("{}x{}", width as f64 / scale, height as f64 / scale),
		scale: format!("{}", chrome.scale),
		glyph_scale: None,
		empty: &empty,
		out: &out,
		offline,
		play: Some(Play { device: chrome.device, sequence: None }),
	};
	let call = Instant::now();
	let (summary, pixels, how) = direct::render_or_node(r_interface, &run)?;
	if std::env::var_os("R_OBJECT_PROFILE").is_some() {
		eprintln!("profile: r-interface chrome {width}x{height} {:.1} ms ({how}) seconds {}", call.elapsed().as_secs_f64() * 1000.0, summary["seconds"]);
	}
	report_problems(&summary, &mut report, " in Roblox's own GUI");
	let (drawn_width, drawn_height, rgba) = match pixels {
		Some(pixels) => pixels,
		None => crate::output::decode_png(&out.join("render.png")).context("r-interface's render.png")?,
	};
	if (drawn_width, drawn_height) != (width, height) {
		bail!("r-interface drew Roblox's own GUI at {drawn_width}x{drawn_height}, expected {width}x{height}");
	}
	report.milliseconds = started.elapsed().as_secs_f64() * 1000.0;
	Ok((Image { width, height, rgba, texture: None, stable: true }, report))
}

/// Several states of Roblox's own GUI for r-interface to draw in one run ([`render_chrome_run`]): the fixture that goes through them
/// (scene::chrome::Run), the view in GUI pixels, the device pixels per GUI pixel, the client's device, the frames the run
/// draws, and those of them wanted.
pub(crate) struct ChromeRun<'a> {
	pub fixture: &'a [u8],
	pub canvas: [f32; 2],
	pub scale: f32,
	pub device: &'a str,
	pub frames: u32,
	pub wanted: &'a [u32],
}

/// Whether r-interface draws a view of this size frame by frame ([`render_chrome_run`]): its frames have an even width and height.
pub(crate) fn draws_runs(canvas: [f32; 2], scale: f32) -> bool {
	let (width, height) = image_size(canvas, scale, [0, 0]);
	width % 2 == 0 && height % 2 == 0
}

/// Roblox's own GUI in several states, drawn by one `r-interface sequence` of a run that goes through them: the wanted frames'
/// images, each as [`render_chrome`] of its state draws it (r-interface's frames are its renders of their moments).
pub(crate) fn render_chrome_run(r_interface: &Path, chrome: &ChromeRun, base: &Path, offline: bool) -> Result<(Vec<Image>, Report)> {
	let started = Instant::now();
	let mut report = Report::default();
	let slot = Slot::take();
	let work = plain(&slot.directory(base));
	std::fs::create_dir_all(&work).with_context(|| format!("creating {}", work.display()))?;
	let fixture = work.join("chrome-run.luau");
	std::fs::write(&fixture, chrome.fixture)?;
	let out = work.join("chrome-run");
	let _ = std::fs::remove_dir_all(&out);
	let empty = plain(&crate::output::state_dir().join("guis").join("project"));
	std::fs::create_dir_all(&empty)?;
	let (width, height) = image_size(chrome.canvas, chrome.scale, [0, 0]);
	let scale = chrome.scale as f64;
	let run = Atlas {
		model: &fixture,
		viewport: format!("{}x{}", width as f64 / scale, height as f64 / scale),
		scale: format!("{}", chrome.scale),
		glyph_scale: None,
		empty: &empty,
		out: &out,
		offline,
		play: Some(Play { device: chrome.device, sequence: Some(Sequence { frames: chrome.frames, images: true }) }),
	};
	let call = Instant::now();
	let (summary, how) = match direct::sequence(r_interface, &run) {
		Some(summary) => (summary, "service"),
		None => {
			let summary = through_node(r_interface, &run)?;
			direct::found_after_node(r_interface);
			(summary, "node")
		}
	};
	let profile = std::env::var_os("R_OBJECT_PROFILE").is_some();
	if profile {
		eprintln!("profile: r-interface chrome run of {} frames, {} wanted, {width}x{height} {:.1} ms ({how}) seconds {}", chrome.frames, chrome.wanted.len(), call.elapsed().as_secs_f64() * 1000.0, summary["seconds"]);
	}
	if summary["size"] != serde_json::json!([width, height]) {
		bail!("r-interface drew Roblox's own GUI at {}, expected {width}x{height}", summary["size"]);
	}
	report_problems(&summary, &mut report, " in Roblox's own GUI");
	let decode = Instant::now();
	use rayon::prelude::*;
	let images: Vec<Result<Image>> = chrome
		.wanted
		.par_iter()
		.map(|frame| {
			let file = out.join("frames").join(format!("{frame:05}.png"));
			let (drawn_width, drawn_height, rgba) = crate::output::decode_png(&file).with_context(|| format!("r-interface's {}", file.display()))?;
			if (drawn_width, drawn_height) != (width, height) {
				bail!("r-interface drew Roblox's own GUI at {drawn_width}x{drawn_height}, expected {width}x{height}");
			}
			Ok(Image { width, height, rgba, texture: None, stable: true })
		})
		.collect();
	let _ = std::fs::remove_dir_all(&out);
	if profile {
		eprintln!("profile: r-interface chrome run's {} frames decoded in {:.1} ms", chrome.wanted.len(), decode.elapsed().as_secs_f64() * 1000.0);
	}
	report.milliseconds = started.elapsed().as_secs_f64() * 1000.0;
	Ok((images.into_iter().collect::<Result<Vec<_>>>()?, report))
}

/// Keeps the r-interface services this process drew GUIs with from going idle while it runs (the render
/// service calls this every few minutes): r-interface's service exits after 15 minutes without a request,
/// and the GUIs of a render after that waited 4-5 s for a new one.
pub fn keep_alive() {
	direct::keep_alive();
}

/// One atlas for r-interface: the model, its logical viewport, scale and glyph scale, the empty project and the
/// output directory; or, with `play`, a play-mode run of a fixture ([`render_chrome`]).
struct Atlas<'a> {
	/// The model (`--model`), or with `play` the fixture (`--fixture`).
	model: &'a Path,
	viewport: String,
	scale: String,
	/// `--glyph-scale`: the scale its GUIs are laid out and their text rasterised at (none: `scale`).
	glyph_scale: Option<String>,
	empty: &'a Path,
	out: &'a Path,
	offline: bool,
	play: Option<Play<'a>>,
}

/// A play-mode run (Roblox's own GUI over a recording of play): the client's device, and whether it draws its frames
/// ([`render_chrome_run`]) rather than one.
#[derive(Clone, Copy)]
struct Play<'a> {
	device: &'a str,
	sequence: Option<Sequence>,
}

/// The frames a run draws from [`CHROME_TIME`] on, 60 a second, and whether it writes their images.
#[derive(Clone, Copy)]
struct Sequence {
	frames: u32,
	images: bool,
}

/// The fixture's frame a play-mode run draws ([`render_chrome`]): `--time 1`, 60 frames after its mount
/// (scene::chrome::WINDOW).
const CHROME_TIME: &str = "1";

impl Atlas<'_> {
	/// The arguments that say how it is drawn, the same through Node (`r-interface render`) and to the service
	/// (`engine`): its viewport, scale and glyph scale, at time 0 over a transparent background; a play-mode
	/// run at [`CHROME_TIME`] as a client of its device.
	fn draw_args(&self) -> Vec<String> {
		let mut args = vec!["--viewport".to_string(), self.viewport.clone(), "--scale".to_string(), self.scale.clone()];
		if let Some(glyph_scale) = &self.glyph_scale {
			args.extend(["--glyph-scale".to_string(), glyph_scale.clone()]);
		}
		match self.play {
			None => args.extend(["--time", "0"].map(str::to_string)),
			Some(play) if play.sequence.is_none() => args.extend(["--time", CHROME_TIME].map(str::to_string)),
			Some(_) => {}
		}
		args.extend(["--background", "transparent"].map(str::to_string));
		if let Some(play) = self.play {
			args.extend(["--mode", "play", "--device", play.device].map(str::to_string));
		}
		args
	}

	/// The frames it draws, when it draws more than one.
	fn sequence(&self) -> Option<Sequence> {
		self.play.and_then(|play| play.sequence)
	}

	/// How r-interface takes its source: a model, or a play-mode run's fixture.
	fn source_flag(&self) -> &'static str {
		if self.play.is_some() { "--fixture" } else { "--model" }
	}
}

/// [`through_node`], after checking that it drew a transparent background.
fn render_through_node(r_interface: &Path, atlas: &Atlas) -> Result<serde_json::Value> {
	let summary = through_node(r_interface, atlas)?;
	// an r-interface without transparent backgrounds paints its default colour behind everything (the scene
	// is written compact, keys sorted)
	let scene = std::fs::read_to_string(atlas.out.join("scene.json")).context("r-interface's scene.json")?;
	if !scene.contains("\"background\":null") {
		bail!("r-interface at {} has no transparent backgrounds (update it)", r_interface.display());
	}
	Ok(summary)
}

/// `r-interface render --model` (or a run's `r-interface sequence`) through Node (which starts or replaces r-interface's render service as
/// needed); the summary it prints.
fn through_node(r_interface: &Path, atlas: &Atlas) -> Result<serde_json::Value> {
	let mut command = Command::new(node());
	// r-interface finds its credentials itself, through the env files' paths it inherits: never the API key's value
	r_object_assets::hide_api_key(&mut command);
	command
		.arg(r_interface.join("cli").join("r-interface.mjs"))
		.arg(if atlas.sequence().is_some() { "sequence" } else { "render" })
		.arg(atlas.source_flag())
		.arg(atlas.model)
		.args(atlas.draw_args())
		.arg("--roots")
		.arg(atlas.empty)
		.arg("--no-snapshots")
		.arg("--out")
		.arg(atlas.out)
		.arg("--json")
		.current_dir(r_interface)
		.stdin(Stdio::null())
		.stdout(Stdio::piped())
		.stderr(Stdio::piped());
	if let Some(sequence) = atlas.sequence() {
		command.args(["--from", CHROME_TIME, "--fps", "60", "--no-video", "--frames"]).arg(sequence.frames.to_string());
		if !sequence.images {
			command.arg("--no-png");
		}
	}
	if atlas.offline {
		command.arg("--offline");
	}
	// the Vulkan drivers a render service was started with are its own (service::RememberedGpu): r-interface
	// chooses its GPU among all of them, as always
	if std::env::var_os("R_OBJECT_VULKAN_ADAPTER").is_some() {
		command.env_remove("VK_LOADER_DRIVERS_SELECT").env_remove("R_OBJECT_VULKAN_ADAPTER");
	}
	// and the layers r-object turned off for its own device (render::gpu) are r-interface's to choose
	for name in super::gpu::own_loader_settings() {
		command.env_remove(name);
	}
	// r-interface reads the account cookie itself; only the path of r-object's cookie file is passed on
	if std::env::var_os("R_INTERFACE_COOKIE_ENV").is_none()
		&& let Some(path) = std::env::var_os("R_OBJECT_COOKIE_ENV")
	{
		command.env("R_INTERFACE_COOKIE_ENV", path);
	}
	// the render service has no console: without this every Node gets a new one (400-500 ms a call)
	#[cfg(windows)]
	{
		use std::os::windows::process::CommandExt;
		const CREATE_NO_WINDOW: u32 = 0x0800_0000;
		command.creation_flags(CREATE_NO_WINDOW);
	}
	// r-interface's native helper outlives the call: it must not take this process's stdout along
	crate::private_std_handles();
	let mut child = command.spawn().with_context(|| format!("starting {} for r-interface", node().display()))?;
	// a first run after an r-interface update builds its native app (minutes)
	let deadline = Instant::now() + Duration::from_secs(600);
	let mut stdout = child.stdout.take().context("r-interface stdout")?;
	let mut stderr = child.stderr.take().context("r-interface stderr")?;
	let reader = std::thread::spawn(move || {
		let mut text = String::new();
		let _ = stdout.read_to_string(&mut text);
		text
	});
	let errors = std::thread::spawn(move || {
		let mut text = String::new();
		let _ = stderr.read_to_string(&mut text);
		text
	});
	let status = loop {
		if let Some(status) = child.try_wait()? {
			break status;
		}
		if Instant::now() > deadline {
			let _ = child.kill();
			bail!("r-interface did not finish within 10 minutes");
		}
		std::thread::sleep(Duration::from_millis(5));
	};
	let stdout = reader.join().unwrap_or_default();
	let stderr = errors.join().unwrap_or_default();
	let tail = |text: &str| text.lines().rev().take(6).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join(" | ");
	if !status.success() {
		bail!("r-interface failed ({status}): {}", tail(&stderr));
	}
	let Some(summary) = stdout.lines().rev().find_map(|line| serde_json::from_str::<serde_json::Value>(line).ok()) else {
		bail!("r-interface printed no summary: {} {}", tail(&stdout), tail(&stderr));
	};
	Ok(summary)
}

/// Atlases straight to r-interface's render service (native/src/serve.rs), as cli/client.mjs sends a
/// `r-interface render`: `POST /render {argv, out, png, offline, env}` with the engine arguments cli/r-interface.mjs
/// builds for `--model`, then the summary cli/r-interface.mjs would print, made from the scene and manifest
/// the service wrote. Used only once a Node call started or confirmed the service: it must answer
/// as this checkout's with r-interface's state dir, running the native app its manifest names (a rebuilt
/// engine goes back through Node, which replaces the service).
mod direct {
	use super::*;

	/// An image's width, height and straight-alpha RGBA rows.
	type Rows = (u32, u32, Vec<u8>);
	use crate::service::{http, token};

	/// Environment variables r-interface's engine reads (cli/client.mjs ENGINE_ENV): sent as they are in this
	/// process, as Node sends its own.
	const ENGINE_ENV: [&str; 20] = [
		"R_INTERFACE_CAMERA",
		"R_INTERFACE_CLOCK",
		"R_INTERFACE_ENGINE_DUMP",
		"R_INTERFACE_ENGINE_TIMINGS",
		"R_INTERFACE_EPOCH",
		"R_INTERFACE_FONT_ROOT",
		"R_INTERFACE_HINTED_MAX_SIZE",
		"R_INTERFACE_LAYOUT_STATS",
		"R_INTERFACE_LUAU_PROFILE",
		"R_INTERFACE_ASSET_MB",
		"R_INTERFACE_ORDER",
		"R_INTERFACE_PLACE_ID",
		"R_INTERFACE_PLAYER",
		"R_INTERFACE_PLAYER_DISPLAY",
		"R_INTERFACE_PLAYER_ID",
		"R_INTERFACE_PROFILE_CALLBACKS",
		"R_INTERFACE_REAL_CLOCK",
		"R_INTERFACE_ROBLOX_CONTENT",
		"R_INTERFACE_ROTATION_CLIPPING",
		"R_INTERFACE_VERBOSE",
	];

	/// The service found for a checkout: its port, the native app build it runs, and its nonce (what a
	/// request's proof is made for, learned from its first refusal; none from a service before tokens).
	#[derive(Clone)]
	struct Found {
		port: u16,
		build: String,
		nonce: Option<String>,
	}

	/// The header r-interface's render service wants a proof in (native/src/serve.rs, as r-object's, service::token).
	const TOKEN_HEADER: &str = "X-R-Interface-Token";

	/// The header lines of a request to r-interface's service at `port`: `X-R-Interface: 1`, and with the service's
	/// `nonce` the proof made from r-interface's token (`<r-interface state dir>/services/service.token`, readable by this
	/// account alone): the token itself never leaves its file.
	pub(super) fn r_interface_header(r_interface: &Path, port: u16, nonce: Option<&str>) -> String {
		let proof = nonce.and_then(|nonce| token::read(&state_dir(r_interface).join("services")).map(|token| token::proof(&token, port, nonce)));
		match proof {
			Some(proof) => format!("X-R-Interface: 1\r\n{TOKEN_HEADER}: {proof}"),
			None => "X-R-Interface: 1".into(),
		}
	}

	/// A request to r-interface's service at `port`, with the proof for `nonce`. A service that refuses it for
	/// want of a good proof names its nonce (a service before tokens never does): the request is sent
	/// once more with the proof for that one, and `nonce` keeps it for the requests after.
	pub(super) fn ask(r_interface: &Path, port: u16, nonce: &mut Option<String>, method: &str, target: &str, body: &[u8], timeout: Duration) -> Result<(u16, Option<String>, Vec<u8>)> {
		let answer = http::request_typed(port, method, target, &r_interface_header(r_interface, port, nonce.as_deref()), body, timeout)?;
		let named = (answer.0 == 403).then(|| serde_json::from_slice::<serde_json::Value>(&answer.2).ok()).flatten().and_then(|json| json["nonce"].as_str().map(str::to_string));
		match named {
			Some(named) if nonce.as_deref() != Some(named.as_str()) => {
				*nonce = Some(named);
				http::request_typed(port, method, target, &r_interface_header(r_interface, port, nonce.as_deref()), body, timeout)
			}
			_ => Ok(answer),
		}
	}

	static FOUND: Mutex<Option<HashMap<PathBuf, Found>>> = Mutex::new(None);
	/// Serializes initial service discovery / cold Node startup so concurrent GUI workers never
	/// spawn multiple Node processes simultaneously when a fresh r-object process first talks to r-interface.
	static STARTUP: Mutex<()> = Mutex::new(());

	fn lookup_or_discover(r_interface: &Path) -> Option<Found> {
		if let Some(found) = FOUND.lock().as_ref().and_then(|known| known.get(r_interface).cloned()) {
			return Some(found);
		}
		let _guard = STARTUP.lock();
		if let Some(found) = FOUND.lock().as_ref().and_then(|known| known.get(r_interface).cloned()) {
			return Some(found);
		}
		let found = find(r_interface)?;
		FOUND.lock().get_or_insert_with(HashMap::new).insert(r_interface.to_path_buf(), found.clone());
		Some(found)
	}

	/// Renders via r-interface's running service (discovering an already-running one on first call without
	/// spawning Node), falling back to a single serialized Node invocation to start or replace it.
	pub(super) fn render_or_node(r_interface: &Path, atlas: &Atlas) -> Result<(serde_json::Value, Option<(u32, u32, Vec<u8>)>, &'static str)> {
		if let Some(drawer) = super::IN_PROCESS.get() {
			if atlas.sequence().is_some() {
				bail!("{} draws no sequences", drawer.name());
			}
			let started = Instant::now();
			let argv: Vec<String> = engine_argv(r_interface, atlas).into_iter().skip(1).collect();
			let (result, rows) = drawer.render(&argv, atlas.out, atlas.offline)?;
			let (summary, pixels) = pixel_summary(&result, rows, started.elapsed().as_secs_f64()).with_context(|| format!("{} drew no transparent image of the expected size", drawer.name()))?;
			return Ok((summary, Some(pixels), "in process"));
		}
		if let Some((summary, pixels)) = render(r_interface, atlas) {
			return Ok((summary, pixels, "service"));
		}
		if disabled() {
			let summary = render_through_node(r_interface, atlas)?;
			return Ok((summary, None, "node"));
		}
		let _guard = STARTUP.lock();
		// Another worker may have started the service while we waited.
		let known = FOUND.lock().as_ref().and_then(|map| map.get(r_interface).cloned());
		if let Some(found) = known
			&& let Some((summary, pixels)) = render_with_found(r_interface, atlas, found)
		{
			return Ok((summary, pixels, "service"));
		}
		let summary = render_through_node(r_interface, atlas)?;
		found_after_node(r_interface);
		Ok((summary, None, "node"))
	}

	fn disabled() -> bool {
		std::env::var("R_OBJECT_R_INTERFACE_DIRECT").is_ok_and(|value| value == "0") || ["R_INTERFACE_ISOLATED", "R_INTERFACE_NO_SERVICE"].iter().any(|name| std::env::var(name).is_ok_and(|value| !value.is_empty() && value != "0"))
	}

	/// Node's `path.resolve` of a directory compared on Windows: case-insensitively.
	fn normalized(path: &Path) -> String {
		let text = plain(path).to_string_lossy().trim_end_matches(['\\', '/']).to_string();
		if cfg!(windows) { text.to_lowercase() } else { text }
	}

	/// The ports r-interface's client tries for a checkout and state dir (cli/client.mjs servicePorts): the
	/// first 8 hex digits of sha256("<root>\0<state dir>"), 4180 + (hash + i · 97) mod 400.
	pub(super) fn ports(r_interface: &Path) -> Vec<u16> {
		if let Some(port) = std::env::var("R_INTERFACE_SERVE_PORT").ok().and_then(|value| value.trim().parse::<u16>().ok()).filter(|port| *port > 0) {
			return vec![port];
		}
		let digest = crate::service::token::sha256(format!("{}\0{}", normalized(r_interface), normalized(&state_dir(r_interface))).as_bytes());
		let hash = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]) as u64;
		(0..4).map(|index| (4180 + (hash + index * 97) % 400) as u16).collect()
	}

	/// The native app's executable file name and build fingerprint, from its manifest.
	fn current_build(r_interface: &Path) -> Option<(String, String)> {
		let manifest = native_manifest(r_interface)?;
		Some((manifest["executable"].as_str()?.to_string(), manifest["buildFingerprint"].as_str()?.to_string()))
	}

	/// Whether a service's answer is this checkout's, with r-interface's state dir.
	fn owns(json: &serde_json::Value, r_interface: &Path) -> bool {
		let same = |key: &str, path: &Path| json[key].as_str().is_some_and(|text| normalized(Path::new(text)) == normalized(path));
		same("root", r_interface) && same("stateDir", &state_dir(r_interface))
	}

	/// Looks for this checkout's service on its ports: one answering as this checkout's and running
	/// the native app the manifest names. Probes candidate ports in parallel so closed loopback
	/// ports do not stack connect timeouts sequentially when no service is running yet.
	fn find(r_interface: &Path) -> Option<Found> {
		let (executable, build) = current_build(r_interface)?;
		let candidates = ports(r_interface);
		let probe = |port: u16| -> Option<Found> {
			let mut nonce = None;
			let (200, _, body) = ask(r_interface, port, &mut nonce, "GET", "/health", b"", Duration::from_millis(1500)).ok()? else {
				return None;
			};
			let json = serde_json::from_slice::<serde_json::Value>(&body).ok()?;
			let runs = json["executable"].as_str().and_then(|path| Path::new(path).file_name().map(|name| name.to_string_lossy().to_string()));
			if json["service"] == "r-interface-serve" && owns(&json, r_interface) && runs.is_some_and(|name| name.eq_ignore_ascii_case(&executable)) {
				Some(Found { port, build: build.clone(), nonce })
			} else {
				None
			}
		};
		if candidates.len() <= 1 {
			return candidates.first().copied().and_then(probe);
		}
		std::thread::scope(|scope| {
			let handles: Vec<_> = candidates.into_iter().map(|port| scope.spawn(move || probe(port))).collect();
			handles.into_iter().filter_map(|handle| handle.join().ok().flatten()).next()
		})
	}

	/// After a call through Node (which starts or replaces the service): finds the service for the
	/// calls after it.
	pub(super) fn found_after_node(r_interface: &Path) {
		if disabled() {
			return;
		}
		let found = find(r_interface);
		let mut known = FOUND.lock();
		let known = known.get_or_insert_with(HashMap::new);
		match found {
			Some(found) => {
				known.insert(r_interface.to_path_buf(), found);
			}
			None => {
				known.remove(r_interface);
			}
		}
	}

	/// Asks the services found so far how they are, which keeps them from going idle (r-interface's exits
	/// after 15 minutes without a request, and a new one takes 4-5 s to start).
	pub(super) fn keep_alive() {
		let found: Vec<(PathBuf, Found)> = FOUND.lock().as_ref().map(|known| known.iter().map(|(r_interface, found)| (r_interface.clone(), found.clone())).collect()).unwrap_or_default();
		for (r_interface, mut service) in found {
			let _ = ask(&r_interface, service.port, &mut service.nonce, "GET", "/health", b"", Duration::from_millis(1500));
		}
	}

	fn forget(r_interface: &Path) {
		if let Some(known) = FOUND.lock().as_mut() {
			known.remove(r_interface);
		}
	}

	/// The atlas drawn by the service, with the summary cli/r-interface.mjs would print and, from a service that
	/// answers with them (`"pixels": "rgba"`), its straight-alpha RGBA rows (width, height, bytes: no
	/// PNG encoded there and decoded here; an older service writes render.png); `None` when the service
	/// cannot be used for it (not found yet, a newer engine build, an error): the caller goes through
	/// Node, which also renders without a service.
	pub(super) fn render(r_interface: &Path, atlas: &Atlas) -> Option<(serde_json::Value, Option<(u32, u32, Vec<u8>)>)> {
		if disabled() {
			return None;
		}
		let found = lookup_or_discover(r_interface)?;
		render_with_found(r_interface, atlas, found)
	}

	fn render_with_found(r_interface: &Path, atlas: &Atlas, found: Found) -> Option<(serde_json::Value, Option<(u32, u32, Vec<u8>)>)> {
		let body = serde_json::json!({"argv": engine_argv(r_interface, atlas), "out": atlas.out.to_string_lossy(), "png": true, "pixels": "rgba", "files": atlas.play.is_some(), "offline": atlas.offline, "env": engine_env()});
		let started = Instant::now();
		let (status, content_type, mut reply) = post_with(r_interface, "/render", &body, found)?;
		// the JSON line, then the rows
		let pixels = content_type.as_deref() == Some(PIXELS);
		let rows = if pixels {
			let line = reply.iter().position(|&byte| byte == b'\n')?;
			let rows = reply.split_off(line + 1);
			reply.truncate(line);
			rows
		} else {
			Vec::new()
		};
		let json: serde_json::Value = serde_json::from_slice(&reply).ok()?;
		if status != 200 || !owns(&json, r_interface) {
			forget(r_interface);
			return None;
		}
		let result = &json["result"];
		let seconds = started.elapsed().as_secs_f64();
		if !pixels {
			return summary(r_interface, atlas.out, result, seconds).ok().map(|summary| (summary, None));
		}
		pixel_summary(result, rows, seconds).map(|(summary, pixels)| (summary, Some(pixels)))
	}

	/// The summary and the pixels of a render answered with its pixels: none unless it drew `width` x `height` over a
	/// transparent background.
	/// [`render_or_node`] by an in-process r-interface that leaves what it drew on the GPU ([`super::InProcess::render_texture`]): the
	/// summary and the atlas texture; None without such a drawer.
	pub(super) fn render_on_gpu(r_interface: &Path, atlas: &Atlas) -> Option<Result<(serde_json::Value, std::sync::Arc<wgpu::Texture>)>> {
		let drawer = super::IN_PROCESS.get()?;
		if atlas.sequence().is_some() {
			return None;
		}
		let started = Instant::now();
		let argv: Vec<String> = engine_argv(r_interface, atlas).into_iter().skip(1).collect();
		let drawn = drawer.render_texture(&argv, atlas.out, atlas.offline)?;
		Some(drawn.and_then(|(result, texture)| {
			let size = (result["width"].as_u64(), result["height"].as_u64());
			let summary = drawn_summary(&result, started.elapsed().as_secs_f64())
				.filter(|_| size == (Some(u64::from(texture.width())), Some(u64::from(texture.height()))))
				.with_context(|| format!("{} drew no transparent image of the expected size", drawer.name()))?;
			Ok((summary, std::sync::Arc::new(texture)))
		}))
	}

	fn pixel_summary(result: &serde_json::Value, rows: Vec<u8>, seconds: f64) -> Option<(serde_json::Value, Rows)> {
		let (width, height) = (result["width"].as_u64()? as u32, result["height"].as_u64()? as u32);
		if rows.len() != width as usize * height as usize * 4 {
			return None;
		}
		Some((drawn_summary(result, seconds)?, (width, height, rows)))
	}

	/// The summary of an in-process render, as the service's: none of one not drawn over a transparent background.
	pub(super) fn drawn_summary(result: &serde_json::Value, seconds: f64) -> Option<serde_json::Value> {
		if result["summary"]["transparent"] != serde_json::Value::Bool(true) {
			return None;
		}
		let drawn = &result["summary"];
		let summary = serde_json::json!({
			"status": drawn["status"],
			"missingImages": drawn["missingImages"].as_array().cloned().unwrap_or_default(),
			"missingFonts": drawn["missingFonts"].as_array().cloned().unwrap_or_default(),
			"scriptErrors": drawn["scriptErrors"],
			"renderErrors": result["renderErrors"].as_array().cloned().unwrap_or_default(),
			"glyphScale": drawn["glyphScale"],
			"worldGuis": drawn["worldGuis"],
			"worldReach": drawn["worldReach"],
			"roblox": drawn["roblox"],
			"seconds": (seconds * 1000.0).round() / 1000.0,
			"phases": result["phases"],
			"pngSteps": result["pngSteps"],
		});
		Some(summary)
	}

	/// The engine's environment as Node sends it.
	fn engine_env() -> serde_json::Map<String, serde_json::Value> {
		ENGINE_ENV.iter().filter_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()).map(|value| (name.to_string(), value.into()))).collect()
	}

	/// The service's answer (status, content type, body) to a request; `None` when it cannot be used for it.
	fn post(r_interface: &Path, target: &str, body: &serde_json::Value) -> Option<(u16, Option<String>, Vec<u8>)> {
		if disabled() {
			return None;
		}
		let found = lookup_or_discover(r_interface)?;
		post_with(r_interface, target, body, found)
	}

	fn post_with(r_interface: &Path, target: &str, body: &serde_json::Value, found: Found) -> Option<(u16, Option<String>, Vec<u8>)> {
		// the engine was rebuilt since: Node replaces the service
		if current_build(r_interface).is_none_or(|(_, build)| build != found.build) {
			forget(r_interface);
			return None;
		}
		let mut nonce = found.nonce.clone();
		match ask(r_interface, found.port, &mut nonce, "POST", target, body.to_string().as_bytes(), Duration::from_secs(600)) {
			Ok(answer) => {
				// a service started since on the same port: its nonce for the requests after
				if nonce != found.nonce
					&& let Some(known) = FOUND.lock().as_mut().and_then(|known| known.get_mut(r_interface))
				{
					known.nonce = nonce;
				}
				Some(answer)
			}
			Err(_) => {
				// gone (idle for 15 minutes): Node starts it again
				forget(r_interface);
				None
			}
		}
	}

	/// A run's frames drawn by the service (`POST /sequence`, as cli/client.mjs sends an `r-interface sequence`) into its output
	/// directory, with what its summary would say of them; `None` as [`render`].
	pub(super) fn sequence(r_interface: &Path, atlas: &Atlas) -> Option<serde_json::Value> {
		let sequence = atlas.sequence()?;
		let frames = serde_json::json!({"from": CHROME_TIME, "fps": "60", "frames": sequence.frames.to_string(), "video": false, "png": sequence.images});
		let body = serde_json::json!({"argv": engine_argv(r_interface, atlas), "out": atlas.out.to_string_lossy(), "offline": atlas.offline, "sequence": frames, "env": engine_env()});
		let started = Instant::now();
		let (status, _, reply) = post(r_interface, "/sequence", &body)?;
		let json: serde_json::Value = serde_json::from_slice(&reply).ok()?;
		if status != 200 || !owns(&json, r_interface) {
			forget(r_interface);
			return None;
		}
		let result = &json["result"];
		let mut missing: Vec<serde_json::Value> = Vec::new();
		for entry in ["missingImages", "assetErrors"].into_iter().flat_map(|key| result[key].as_array().cloned().unwrap_or_default()) {
			if !missing.contains(&entry) {
				missing.push(entry);
			}
		}
		let diagnostics = &result["diagnostics"];
		let script_errors = diagnostics["output"].as_array().into_iter().flatten().filter(|entry| entry["kind"] == "error").count();
		Some(serde_json::json!({
			"status": result["status"],
			"size": result["size"],
			"repeats": result["repeats"],
			"missingImages": missing,
			"missingFonts": diagnostics["missingFontAssets"].as_array().cloned().unwrap_or_default(),
			"scriptErrors": script_errors,
			"seconds": (started.elapsed().as_secs_f64() * 1000.0).round() / 1000.0,
		}))
	}

	/// The engine arguments cli/r-interface.mjs builds for `r-interface render --model` of `atlas`.
	pub(super) fn engine_argv(r_interface: &Path, atlas: &Atlas) -> Vec<String> {
		let mut argv: Vec<String> = ["engine".to_string(), "--repo".to_string(), r_interface.to_string_lossy().into_owned(), "--roots".to_string(), atlas.empty.to_string_lossy().into_owned(), atlas.source_flag().to_string(), atlas.model.to_string_lossy().into_owned()].into();
		argv.extend(atlas.draw_args());
		argv
	}

	/// The Content-Type of a render answered with its pixels.
	const PIXELS: &str = "application/x-r-interface-pixels";

	/// cli/r-interface.mjs's summary of a render from the service's result and the files it wrote: missing
	/// images (the manifest's entries with an error), missing fonts and script errors (the scene's
	/// diagnostics), render errors. Fails, as Node does, on a scene drawn over a background.
	fn summary(r_interface: &Path, out: &Path, result: &serde_json::Value, seconds: f64) -> Result<serde_json::Value> {
		let scene: serde_json::Value = serde_json::from_slice(&std::fs::read(out.join("scene.json")).context("r-interface's scene.json")?).context("r-interface's scene.json")?;
		if !scene.get("background").is_some_and(serde_json::Value::is_null) {
			bail!("r-interface at {} has no transparent backgrounds (update it)", r_interface.display());
		}
		let manifest: serde_json::Value = std::fs::read(out.join("manifest.json")).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
		// JavaScript's truthiness, as r-interface.mjs filters the entries
		let truthy = |value: &serde_json::Value| match value {
			serde_json::Value::Null => false,
			serde_json::Value::Bool(flag) => *flag,
			serde_json::Value::Number(number) => number.as_f64().is_some_and(|number| number != 0.0),
			serde_json::Value::String(text) => !text.is_empty(),
			_ => true,
		};
		let missing_images: Vec<String> = manifest["images"]
			.as_object()
			.into_iter()
			.flatten()
			.filter_map(|(uri, entry)| entry.get("error").filter(|error| truthy(error)).map(|error| format!("{uri}: {}", error.as_str().map(str::to_string).unwrap_or_else(|| error.to_string()))))
			.collect();
		let diagnostics = &scene["diagnostics"];
		let script_errors = diagnostics["output"].as_array().into_iter().flatten().filter(|entry| entry["kind"] == "error").count();
		Ok(serde_json::json!({
			"status": scene["status"],
			"missingImages": missing_images,
			"missingFonts": diagnostics["missingFontAssets"].as_array().cloned().unwrap_or_default(),
			"scriptErrors": script_errors,
			"renderErrors": result["renderErrors"].as_array().cloned().unwrap_or_default(),
			"seconds": (seconds * 1000.0).round() / 1000.0,
			"phases": result["phases"],
		}))
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	/// What overflows a world GUI: its cell has the room its sides ask for, its canvas is marked, and what r-interface says of
	/// each GUI's reach comes back by the GUI's index, from the service's summary or from the scene; an older one says nothing.
	#[test]
	fn a_world_guis_cell_has_each_sides_room_and_its_reach_comes_back() {
		let mut dom = WeakDom::new(InstanceBuilder::new("DataModel"));
		let gui = dom.insert(dom.root_ref(), InstanceBuilder::new("BillboardGui"));
		let mut content = Vec::new();
		rbx_binary::to_writer(&mut content, &dom, &[gui]).unwrap();
		let request = |margins: [u32; 4], world| Request { content: Arc::new(content.clone()), dom: None, canvas: [40.0, 20.0], margins, z_index_behavior: 1, local_snaps: Arc::from(Vec::new()), world };
		let requests = [request([8, 4, 100, 0], Some("BillboardGui")), request([0; 4], Some("BillboardGui")), request([8, 8, 8, 8], None)];
		assert_eq!(cell_size([40.0, 20.0], 2.0, requests[0].margins), (80 + 108, 40 + 4));
		let (atlas, roots) = atlas_dom(&requests, &[(2, 2), (2, 60), (2, 110)], (256, 256), 2.0, &HashMap::new(), false).unwrap();
		let child = |parent: rbx_dom_weak::types::Ref| atlas.get_by_ref(parent).and_then(|instance| atlas.get_by_ref(instance.children()[0])).unwrap();
		// a UDim2 of `instance` in device pixels of a parent of the given size
		let pixels = |instance: &rbx_dom_weak::Instance, name: &str, parent: [f32; 2]| match &instance.properties[&rbx_dom_weak::ustr(name)] {
			Variant::UDim2(value) => [(value.x.scale * parent[0] + value.x.offset as f32) * 2.0, (value.y.scale * parent[1] + value.y.offset as f32) * 2.0].map(|value| (value * 100.0).round() / 100.0),
			other => panic!("{name}: {other:?}"),
		};
		let cell = child(roots[0]);
		assert_eq!((pixels(cell, "Position", [128.0; 2]), pixels(cell, "Size", [128.0; 2])), ([2.0, 2.0], [188.0, 44.0]));
		let canvas = atlas.get_by_ref(cell.children()[0]).unwrap();
		assert_eq!((pixels(canvas, "Position", [94.0, 22.0]), pixels(canvas, "Size", [94.0, 22.0])), ([8.0, 4.0], [80.0, 40.0]));
		let marked = |instance: &rbx_dom_weak::Instance| matches!(instance.properties.get(&rbx_dom_weak::ustr("Attributes")), Some(Variant::Attributes(attributes)) if attributes.get(CANVAS_ATTRIBUTE) == Some(&Variant::Bool(true)));
		assert!(marked(canvas) && !marked(cell), "the canvas of a world GUI that does not clip");
		assert!(!marked(child(roots[1])), "none of one that clips");
		assert!(!marked(atlas.get_by_ref(child(roots[2]).children()[0]).unwrap()), "none of another GUI");

		let told = serde_json::json!({"worldReach": [{"displayOrder": 2, "reach": [1.5, 0, 0, 0]}, {"displayOrder": 0, "reach": [0, 2, 3, 4]}, {"displayOrder": 9, "reach": [1, 1, 1, 1]}]});
		assert_eq!(reaches(&told, 3, || panic!("the summary says")), vec![Some([0.0, 2.0, 3.0, 4.0]), None, Some([1.5, 0.0, 0.0, 0.0])]);
		let scene = br#"{"layers":[{"displayOrder":0,"world":"BillboardGui","reach":[5,0,0,0]},{"displayOrder":1,"world":"BillboardGui"}]}"#;
		assert_eq!(reaches(&serde_json::json!({}), 2, || Some(scene.to_vec())), vec![Some([5.0, 0.0, 0.0, 0.0]), None]);
		assert_eq!(reaches(&serde_json::json!({"worldReach": null}), 2, || None), vec![None, None]);
	}

	/// An image drawn with more room than its content needs is cut to what it needs, its canvas where it was.
	#[test]
	fn an_image_is_cut_to_the_margins_it_needs() {
		let (from, to) = (Fit { scale: 1.0, margins: [3, 1, 2, 2] }, Fit { scale: 1.0, margins: [1, 0, 2, 1] });
		let canvas = [2.0, 1.0];
		let (width, height) = from.size(canvas);
		let rgba: Vec<u8> = (0..height).flat_map(|y| (0..width).flat_map(move |x| [x as u8, y as u8, 0, 255])).collect();
		let cut = Image { width, height, rgba, texture: None, stable: true }.cut(&from, &to, canvas);
		assert_eq!((cut.width, cut.height, cut.stable), (5, 2, true));
		let expected: Vec<u8> = (1..3u8).flat_map(|y| (2..7u8).flat_map(move |x| [x, y, 0, 255])).collect();
		assert_eq!(cut.rgba, expected);
	}

	/// A ScreenGui laid out in the top bar's band keeps its GUI objects in a Frame of the band that draws
	/// nothing and does not clip (a client draws what lies outside its canvas), its width to the canvas's
	/// right edge by scale; what shapes a GUI root alone stays on the ScreenGui.
	#[test]
	fn a_gui_laid_out_in_an_inset_keeps_its_objects_in_a_frame_of_the_inset() {
		let mut dom = WeakDom::new(InstanceBuilder::new("DataModel"));
		let root = dom.root_ref();
		let gui = dom.insert(root, InstanceBuilder::new("ScreenGui").with_name("Bar"));
		dom.insert(gui, InstanceBuilder::new("Frame").with_name("Icon"));
		dom.insert(gui, InstanceBuilder::new("UIListLayout"));
		dom.insert(gui, InstanceBuilder::new("UIPadding"));
		let mut content = Vec::new();
		rbx_binary::to_writer(&mut content, &dom, &[gui]).unwrap();
		let inset = inset_content(&content, [164.0, 0.0, 1001.5 - 164.0, 58.0], [1001.5, 700.25]).unwrap();
		let dom = rbx_binary::from_reader(inset.as_slice()).unwrap();
		let gui = dom.get_by_ref(dom.root().children()[0]).unwrap();
		let names = |instance: &rbx_dom_weak::Instance| instance.children().iter().map(|child| dom.get_by_ref(*child).unwrap().class.to_string()).collect::<Vec<_>>();
		assert_eq!(names(gui), ["UIPadding", "Frame"], "the padding stays on the ScreenGui");
		let frame = dom.get_by_ref(gui.children()[1]).unwrap();
		assert_eq!(frame.name.as_str(), "RObjectInset");
		assert_eq!(names(frame), ["Frame", "UIListLayout"], "the GUI's objects and their layout in the inset");
		assert_eq!(frame.properties.get(&rbx_dom_weak::ustr("Position")), Some(&Variant::UDim2(UDim2::new(UDim::new(0.0, 164), UDim::new(0.0, 0)))));
		assert_eq!(frame.properties.get(&rbx_dom_weak::ustr("Size")), Some(&Variant::UDim2(UDim2::new(UDim::new(1.0, -164), UDim::new(0.0, 58)))));
		assert_eq!(frame.properties.get(&rbx_dom_weak::ustr("ClipsDescendants")), Some(&Variant::Bool(false)));
	}

	/// A SurfaceGui atlas asks r-interface for its glyph scale the same way through Node and its service, beside the scale;
	/// other atlases ask for none.
	#[test]
	fn an_atlas_passes_its_glyph_scale_to_r_interface_both_ways() {
		let (model, empty, out) = (Path::new("atlas.rbxm"), Path::new("project"), Path::new("out"));
		let atlas = |glyph_scale: Option<&str>| Atlas { model, viewport: "64x40".into(), scale: "6".into(), glyph_scale: glyph_scale.map(str::to_string), empty, out, offline: false, play: None };
		let pairs = |args: &[String]| args.windows(2).map(|pair| (pair[0].clone(), pair[1].clone())).collect::<Vec<_>>();
		let glyphs = atlas(Some("1"));
		for args in [glyphs.draw_args(), direct::engine_argv(Path::new("r-interface"), &glyphs)] {
			let pairs = pairs(&args);
			assert!(pairs.contains(&("--scale".into(), "6".into())) && pairs.contains(&("--glyph-scale".into(), "1".into())), "{args:?}");
		}
		let plain = atlas(None);
		for args in [plain.draw_args(), direct::engine_argv(Path::new("r-interface"), &plain)] {
			assert!(!args.iter().any(|arg| arg == "--glyph-scale"), "{args:?}");
			assert!(pairs(&args).contains(&("--background".into(), "transparent".into())), "{args:?}");
		}
		assert_eq!(&direct::engine_argv(Path::new("r-interface"), &plain)[..7], ["engine", "--repo", "r-interface", "--roots", "project", "--model", "atlas.rbxm"]);
	}

	/// Roblox's own GUI is a play-mode run of its fixture as the recording's device, at the fixture's frame 60, through Node
	/// and the service alike.
	#[test]
	fn a_play_run_asks_r_interface_for_its_fixture_in_play_mode() {
		let (fixture, empty, out) = (Path::new("chrome.luau"), Path::new("project"), Path::new("out"));
		let run = Atlas { model: fixture, viewport: "1280x720".into(), scale: "1".into(), glyph_scale: None, empty, out, offline: false, play: Some(Play { device: "gamepad", sequence: None }) };
		let pairs = |args: &[String]| args.windows(2).map(|pair| (pair[0].clone(), pair[1].clone())).collect::<Vec<_>>();
		for args in [run.draw_args(), direct::engine_argv(Path::new("r-interface"), &run)] {
			let pairs = pairs(&args);
			for pair in [("--mode", "play"), ("--device", "gamepad"), ("--time", "1"), ("--background", "transparent")] {
				assert!(pairs.contains(&(pair.0.into(), pair.1.into())), "{pair:?} in {args:?}");
			}
		}
		assert_eq!(&direct::engine_argv(Path::new("r-interface"), &run)[5..7], ["--fixture", "chrome.luau"]);
		// a run of frames says its first one apart from the engine's arguments
		let frames = Atlas { play: Some(Play { device: "gamepad", sequence: Some(Sequence { frames: 40, images: true }) }), ..run };
		for args in [frames.draw_args(), direct::engine_argv(Path::new("r-interface"), &frames)] {
			assert!(!args.iter().any(|arg| arg == "--time") && args.iter().any(|arg| arg == "--mode"), "{args:?}");
		}
	}

	/// The frames of the timing run that show the same as the one before them, as r-interface v0.15.0, d828959 (chat late), 301350c
	/// (calls and hits late), 9817fc4 (bursts of hits, calls of chat that add up) and an r-interface with no Roblox GUI drew them.
	#[test]
	fn a_r_interfaces_timing_is_read_from_the_frames_that_change() {
		let repeats = |changes: &[std::ops::RangeInclusive<u32>]| (61..60 + TIMING_FRAMES).filter(|frame| !changes.iter().any(|range| range.contains(frame))).map(|frame| frame - 60).collect::<Vec<_>>();
		let early = [62..=69, 80..=80, 90..=96, 98..=98, 102..=110, 114..=119, 122..=142];
		assert_eq!(timing_of(&repeats(&early)), Some(Timing::default()));
		let chat = [63..=70, 80..=80, 90..=96, 98..=98, 103..=111, 114..=119, 122..=142];
		assert_eq!(timing_of(&repeats(&chat)), Some(Timing { chat: true, ..Timing::default() }));
		let late = [63..=70, 80..=80, 91..=97, 99..=99, 103..=111, 114..=120, 123..=142];
		let calls = Timing { chat: true, calls: true, hits: true, ..Timing::default() };
		assert_eq!(timing_of(&repeats(&late)), Some(calls));
		let client = [63..=70, 80..=80, 91..=97, 99..=99, 103..=106, 108..=109, 114..=120, 123..=140];
		assert_eq!(timing_of(&repeats(&client)), Some(Timing { bursts: true, adds: true, ..calls }));
		// without Roblox's textures there is no flash
		assert_eq!(timing_of(&repeats(&[63..=70, 80..=80, 91..=99, 103..=106, 108..=109])), Some(Timing { chat: true, calls: true, adds: true, ..Timing::default() }));
		assert_eq!(timing_of(&repeats(&[])), None);
	}

	/// A glyph-scaled atlas starts every GUI on a whole pixel of its layout (a SurfaceGui drawn at 6 at glyph scale 1: every
	/// 6 device pixels; at 1.5: every 3); other atlases pack as before.
	#[test]
	fn a_glyph_scaled_atlas_starts_each_gui_on_its_layout_grid() {
		assert_eq!([alignment(1.5, Some(1.0)), alignment(3.0, Some(1.0)), alignment(6.0, Some(1.0)), alignment(48.0, Some(1.0))], [3, 3, 6, 48]);
		assert_eq!(alignment(6.0, None), 1);
		// a scale capped to a texture (in 1/1024 steps) with no whole step up to 1024: as before
		assert_eq!(alignment(1535.0 / 1024.0, Some(1.0)), 1);
		let sizes = [(97, 61), (40, 40), (4000, 10), (13, 70)];
		for align in [3, 6, 48] {
			let (cells, width, height) = pack(&sizes, align);
			assert!(cells.iter().all(|(x, y)| x % align == 0 && y % align == 0), "{align}: {cells:?}");
			// apart by at least GAP, inside the atlas
			for (index, &(x, y)) in cells.iter().enumerate() {
				let (w, h) = sizes[index];
				assert!(x + w <= width && y + h <= height, "{align}: {cells:?} in {width} x {height}");
				for (other, &(ox, oy)) in cells.iter().enumerate().filter(|(other, _)| *other != index) {
					let (ow, oh) = sizes[other];
					assert!(x + w + GAP <= ox || ox + ow + GAP <= x || y + h + GAP <= oy || oy + oh + GAP <= y, "{align}: {cells:?} overlap");
				}
			}
		}
		// unaligned: the shelf packing as it was
		assert_eq!(pack(&sizes, 1), (vec![(17, 2), (116, 2), (2, 74), (2, 2)], 4004, 86));
	}

	/// r-interface with `--glyph-scale` says so in its scene's viewport; an older r-interface skips the option and writes no glyph scale
	/// there (a text's own raster scale is not the option's).
	#[test]
	fn a_render_tells_whether_r_interface_drew_world_guis_as_such() {
		let none = serde_json::json!({"status": "ok"});
		let scene = |bytes: &[u8]| {
			let bytes = bytes.to_vec();
			move || Some(bytes)
		};
		// (the service's summary answers without the scene being read)
		assert!(drew_world_guis(&serde_json::json!({"worldGuis": 2}), || -> Option<Vec<u8>> { panic!("read the scene") }));
		assert!(!drew_world_guis(&serde_json::json!({"worldGuis": 0}), || None));
		assert!(drew_world_guis(&none, scene(br#"{"layers":[{"root":1,"draw":[]},{"root":2,"world":"BillboardGui","draw":[]}]}"#)));
		assert!(!drew_world_guis(&none, scene(br#"{"layers":[{"root":1,"draw":[],"roblox":true}]}"#)));
		assert!(!drew_world_guis(&none, scene(b"not json")));
		assert!(!drew_world_guis(&none, || None));
	}

	/// The atlas holds each world GUI's kind on its ScreenGui, and nothing on a ScreenGui's or a name tag's.
	#[test]
	fn an_atlas_names_each_world_guis_kind() {
		let content = |class: &str| {
			let mut dom = WeakDom::new(InstanceBuilder::new("DataModel"));
			let root = dom.root_ref();
			let gui = dom.insert(root, InstanceBuilder::new(class));
			dom.insert(gui, InstanceBuilder::new("Frame").with_name("Back"));
			let mut bytes = Vec::new();
			rbx_binary::to_writer(&mut bytes, &dom, &[gui]).unwrap();
			(Arc::new(bytes), crate::scene::guis::GuiDom { dom: Arc::new(dom), root: gui })
		};
		let request = |class: &str, world: Option<&'static str>, keep_dom: bool| {
			let (bytes, gui_dom) = content(class);
			Request { content: bytes, dom: keep_dom.then_some(gui_dom), canvas: [40.0, 20.0], margins: [0; 4], z_index_behavior: 1, local_snaps: Arc::from(Vec::new()), world }
		};
		let requests_from_bytes = [request("BillboardGui", Some("BillboardGui"), false), request("SurfaceGui", Some("SurfaceGui"), false), request("ScreenGui", None, false)];
		let requests_from_dom = [request("BillboardGui", Some("BillboardGui"), true), request("SurfaceGui", Some("SurfaceGui"), true), request("ScreenGui", None, true)];
		let cells = [(0, 0), (0, 30), (0, 60)];
		let (dom_from_bytes, roots_from_bytes) = atlas_dom(&requests_from_bytes, &cells, (64, 96), 1.0, &HashMap::new(), false).unwrap();
		let (dom_from_mem, roots_from_mem) = atlas_dom(&requests_from_dom, &cells, (64, 96), 1.0, &HashMap::new(), true).unwrap();
		assert_eq!(roots_from_bytes.len(), 3);
		assert_eq!(roots_from_mem.len(), 3);
		let mut encoded_bytes = Vec::new();
		rbx_binary::to_writer(&mut encoded_bytes, &dom_from_bytes, &roots_from_bytes).unwrap();
		let mut encoded_mem = Vec::new();
		rbx_binary::to_writer(&mut encoded_mem, &dom_from_mem, &roots_from_mem).unwrap();
		assert_eq!(encoded_mem, encoded_bytes, "atlas_dom from GuiDom matches decoded rbxm bytes identically");
		let model = atlas_model(&requests_from_bytes, &cells, (64, 96), 1.0, &HashMap::new()).unwrap();
		let atlas = rbx_binary::from_reader(model.as_slice()).unwrap();
		let kinds: Vec<Option<String>> = atlas
			.root()
			.children()
			.iter()
			.map(|&screen| match atlas.get_by_ref(screen).unwrap().properties.get(&rbx_dom_weak::ustr("Attributes")) {
				// (a string attribute reads back as Roblox stores it: bytes)
				Some(Variant::Attributes(attributes)) => match attributes.get(WORLD_ATTRIBUTE) {
					Some(Variant::String(kind)) => Some(kind.clone()),
					Some(Variant::BinaryString(kind)) => Some(String::from_utf8_lossy(kind.as_ref()).into_owned()),
					_ => None,
				},
				_ => None,
			})
			.collect();
		assert_eq!(kinds, [Some("BillboardGui".to_string()), Some("SurfaceGui".to_string()), None]);
	}

	#[test]
	fn a_scene_tells_whether_r_interface_laid_it_out_at_a_glyph_scale() {
		assert!(laid_out_at_glyph_scale(br#"{"background":null,"nodes":[],"viewport":{"glyphScale":1,"height":40,"scale":6,"width":64}}"#));
		assert!(!laid_out_at_glyph_scale(br#"{"background":null,"nodes":[{"text":{"glyphScale":2}}],"viewport":{"height":40,"scale":6,"width":64}}"#));
		assert!(!laid_out_at_glyph_scale(br#"{"viewport":{"glyphScale":0,"scale":6}}"#));
		assert!(!laid_out_at_glyph_scale(b"not json"));
	}

	/// r-object's client of r-interface's render service makes its proof as r-interface's service checks it (native/src/serve.rs:
	/// HMAC-SHA256 of `<port>/<nonce>` keyed with r-interface's token, in `X-R-Interface-Token`). Without a nonce it asks
	/// once without one and learns the service's from the refusal; a service started since on the same
	/// port refuses the old nonce's proof and names its own, which is then used. The token itself is never
	/// sent.
	#[test]
	fn r_object_proves_r_interfaces_token_to_r_interfaces_service() {
		let r_interface = std::env::temp_dir().join(format!("r-object-r-interface-token-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&r_interface);
		if state_dir(&r_interface) != plain(&r_interface.join(".cache")) {
			eprintln!("R_INTERFACE_STATE_DIR or R_INTERFACE_CACHE_DIR is set: skipped");
			return;
		}
		let secret = crate::service::token::ensure(&r_interface.join(".cache").join("services")).unwrap();
		let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
		let port = listener.local_addr().unwrap().port();
		let server = std::thread::spawn(move || {
			let mut seen = Vec::new();
			for index in 0..5 {
				// the service at the port is started again after the third request: another nonce
				let nonce = if index < 3 { "first" } else { "second" };
				let (stream, _) = listener.accept().unwrap();
				let request = crate::service::http::read_request(&stream).unwrap();
				let proof = request.header("X-R-Interface-Token").map(str::to_string);
				let good = request.header("X-R-Interface") == Some("1") && proof.as_deref() == Some(crate::service::token::proof(&secret, port, nonce).as_str());
				let (status, body) = if good { (200, serde_json::json!({ "service": "r-interface-serve" })) } else { (403, serde_json::json!({ "error": "no proof", "nonce": nonce })) };
				let _ = crate::service::http::write_response(&stream, status, "application/json", body.to_string().as_bytes());
				seen.push((proof.is_some(), good));
			}
			(seen, secret)
		});
		let mut nonce = None;
		let (status, _, _) = direct::ask(&r_interface, port, &mut nonce, "GET", "/health", b"", Duration::from_secs(10)).unwrap();
		assert_eq!((status, nonce.as_deref()), (200, Some("first")));
		let (status, _, _) = direct::ask(&r_interface, port, &mut nonce, "POST", "/render", b"{}", Duration::from_secs(10)).unwrap();
		assert_eq!(status, 200);
		let (status, _, _) = direct::ask(&r_interface, port, &mut nonce, "POST", "/render", b"{}", Duration::from_secs(10)).unwrap();
		assert_eq!((status, nonce.as_deref()), (200, Some("second")));
		let (seen, secret) = server.join().unwrap();
		assert_eq!(seen, [(false, false), (true, true), (true, true), (true, false), (true, true)]);
		let header = direct::r_interface_header(&r_interface, port, Some("second"));
		assert!(header.starts_with("X-R-Interface: 1\r\nX-R-Interface-Token: ") && !header.contains(&secret), "{header}");
		let _ = std::fs::remove_dir_all(&r_interface);
	}

	#[test]
	fn sha256_matches_the_standard() {
		let hex = |digest: [u8; 32]| digest.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
		assert_eq!(hex(crate::service::token::sha256(b"")), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
		assert_eq!(hex(crate::service::token::sha256(b"abc")), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
		// two blocks
		assert_eq!(hex(crate::service::token::sha256(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq")), "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1");
	}

	#[test]
	fn slots_are_reused_and_never_shared() {
		let first = Slot::take();
		let second = Slot::take();
		assert_ne!(first.0, second.0);
		let index = first.0;
		drop(first);
		assert_eq!(Slot::take().0, index, "a free slot is taken again");
	}

	/// A checkout is named as r-interface names itself however it was found: the one beside r-object's is found through
	/// `..`, and r-interface's service is looked for by the name (its ports, its `/health` answer), so with the `..`
	/// kept no service was ever found off Windows and every atlas went through Node.
	#[test]
	fn a_located_checkout_is_named_as_r_interface_names_itself() {
		let root = std::env::temp_dir().join(format!("r-object-r-interface-named-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&root);
		let checkout = root.join("workspace").join("r-object");
		let r_interface = root.join("workspace").join("r-interface");
		std::fs::create_dir_all(&checkout).unwrap();
		std::fs::create_dir_all(r_interface.join("cli")).unwrap();
		std::fs::write(r_interface.join("cli").join("r-interface.mjs"), "").unwrap();
		// Node's name for it: off Windows the real path (the temporary folder is behind a symbolic link on macOS)
		let name = if cfg!(windows) { plain(&r_interface) } else { r_interface.canonicalize().unwrap() };
		let direct = |path: &Path| !path.components().any(|component| matches!(component, std::path::Component::ParentDir | std::path::Component::CurDir));

		// beside r-object's checkout
		let beside = locate_with_diagnosed(None, None, Some(checkout.clone()), None, None).unwrap().unwrap();
		assert!(direct(&beside), "{}", beside.display());
		assert_eq!(beside, name);
		// R_OBJECT_R_INTERFACE and R_INTERFACE_HOME given through `..` and `.`, as a directory or as cli/r-interface.mjs
		let through = checkout.join("..").join(".").join("r-interface");
		assert_eq!(locate_with_diagnosed(Some(through.clone().into_os_string()), None, None, None, None), Ok(Some(name.clone())));
		assert_eq!(locate_with_diagnosed(None, Some(through.join("cli").join("r-interface.mjs").into_os_string()), None, None, None), Ok(Some(name.clone())));
		// through a symbolic link, as Node resolves the path it loads r-interface.mjs from
		#[cfg(unix)]
		{
			let link = root.join("link");
			std::os::unix::fs::symlink(&r_interface, &link).unwrap();
			assert_eq!(locate_with_diagnosed(Some(link.clone().into_os_string()), None, None, None, None), Ok(Some(name.clone())));
			assert_eq!(locate_with_diagnosed(None, Some(link.join("cli").join("r-interface.mjs").into_os_string()), None, None, None), Ok(Some(name.clone())));
		}

		let _ = std::fs::remove_dir_all(&root);
	}

	#[test]
	fn locate_checks_r_object_r_interface_r_interface_home_sibling_and_path_in_order() {
		let root = std::env::temp_dir().join(format!("r-object-r-interface-locate-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&root);
		let make = |name: &str| {
			let dir = root.join(name);
			std::fs::create_dir_all(dir.join("cli")).unwrap();
			std::fs::write(dir.join("cli").join("r-interface.mjs"), "").unwrap();
			// (as r-interface names itself: the temporary folder is behind a symbolic link on macOS)
			named(&dir)
		};
		let env_r_object = make("from-r-object-r-interface");
		let env_home = make("from-r-interface-home");
		let parent = root.join("workspace");
		let checkout = parent.join("r-object");
		std::fs::create_dir_all(&checkout).unwrap();
		let sibling = make("workspace/r-interface");
		let on_path = make("from-path");
		let path_env = std::env::join_paths([on_path.join("cli")]).unwrap();

		// R_OBJECT_R_INTERFACE wins over R_INTERFACE_HOME, sibling, and PATH
		assert_eq!(locate_with_diagnosed(Some(env_r_object.as_os_str().to_os_string()), Some(env_home.as_os_str().to_os_string()), Some(checkout.clone()), Some(path_env.clone()), None), Ok(Some(env_r_object.clone())));
		// R_INTERFACE_HOME works when R_OBJECT_R_INTERFACE is unset (directory or direct cli/r-interface.mjs path)
		assert_eq!(locate_with_diagnosed(None, Some(env_home.as_os_str().to_os_string()), Some(checkout.clone()), Some(path_env.clone()), None), Ok(Some(env_home.clone())));
		assert_eq!(locate_with_diagnosed(None, Some(env_home.join("cli").join("r-interface.mjs").into_os_string()), None, None, None), Ok(Some(env_home.clone())));
		// Explicit stale/invalid R_OBJECT_R_INTERFACE must error loudly and NOT silently fall through to R_INTERFACE_HOME, sibling, or PATH
		let missing = root.join("missing");
		let err = locate_with_diagnosed(Some(missing.clone().into_os_string()), Some(env_home.as_os_str().to_os_string()), Some(checkout.clone()), Some(path_env.clone()), None).expect_err("stale R_OBJECT_R_INTERFACE must error");
		assert!(err.contains("R_OBJECT_R_INTERFACE") && err.contains("not an r-interface checkout"), "unexpected stale R_OBJECT_R_INTERFACE error: {err}");
		// Sibling beside checkout wins over PATH when env vars are unset
		let found_sibling = locate_with_diagnosed(None, None, Some(checkout), Some(path_env.clone()), None).unwrap().unwrap();
		assert_eq!(found_sibling.canonicalize().unwrap(), sibling.canonicalize().unwrap());
		// PATH resolves an r-interface checkout when env vars and sibling are absent
		assert_eq!(locate_with_diagnosed(None, None, None, Some(path_env), None).unwrap().unwrap().canonicalize().unwrap(), on_path.canonicalize().unwrap());
		// Empty PATH segments (e.g. a trailing `;` / `:`) must never probe cwd (passed explicitly so parallel tests never mutate process cwd).
		let cli_cwd = on_path.join("cli");
		let sep = if cfg!(windows) { ";" } else { ":" };
		assert_eq!(locate_with_diagnosed(None, None, None, Some(std::ffi::OsString::from(format!("{sep}{sep}"))), Some(&cli_cwd)), Ok(None), "empty PATH segments must not match an r-interface checkout in cwd");
		// Explicit `.` relative segment resolves against the provided cwd (proving empty segments were skipped, not the cwd lookup).
		assert_eq!(
			locate_with_diagnosed(None, None, None, Some(std::ffi::OsString::from(".")), Some(&cli_cwd)).unwrap().unwrap().canonicalize().unwrap(),
			on_path.canonicalize().unwrap()
		);
		// None when nothing provides r-interface
		assert_eq!(locate_with_diagnosed(None, None, None, None, None), Ok(None));

		let _ = std::fs::remove_dir_all(&root);
	}
}
