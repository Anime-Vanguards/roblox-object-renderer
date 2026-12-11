//! `r-object video` of a ScreenGui whose properties change mid-run, drawn through r-interface and held to
//! pixel boxes read from a Roblox client's capture of the same cells (a rendered 0.747 client;
//! notes/render.md "NaN and infinity"). Skips without an r-interface checkout (`R_OBJECT_R_INTERFACE`, `R_INTERFACE_HOME` or a
//! sibling `r-interface`).

use std::path::Path;
use std::process::Command;

use rbx_dom_weak::InstanceBuilder;
use rbx_dom_weak::types::{Color3, UDim, UDim2, Vector2};
use r_object::scene::build::ModelBuilder;
use serde_json::{Value, json};

const CELL: u32 = 200;
const COLUMNS: u32 = 6;
const SIZE: (u32, u32) = (CELL * COLUMNS, CELL * 5);

const RED: [u8; 3] = [255, 0, 0];
const BLUE: [u8; 3] = [0, 0, 255];
const GREEN: [u8; 3] = [0, 255, 0];
const BLACK: [u8; 3] = [0, 0, 0];
const YELLOW: [u8; 3] = [255, 255, 0];

/// What a UICorner's radius is held and recorded as.
const CORNERS: [&str; 4] = ["TopLeftRadius", "TopRightRadius", "BottomRightRadius", "BottomLeftRadius"];

/// A colour's pixels in a cell: their bounds (left, top, right, bottom) and how many there are.
type Drawn = Option<([u32; 4], u32)>;

/// What a cell holds: red, blue, green, black and yellow.
type Cell = [Drawn; 5];

const NOTHING: Cell = [None; 5];
const BLUE_AT_CORNER: Drawn = Some(([20, 20, 40, 32], 240));
const GREEN_BAR: Drawn = Some(([20, 48, 50, 56], 240));
const BOX: [u32; 4] = [20, 20, 80, 60];
const PLAIN: Cell = [Some((BOX, 1920)), BLUE_AT_CORNER, GREEN_BAR, None, None];
const NO_CONTENT: Cell = [Some((BOX, 2400)), None, None, None, None];

/// A cell's modifier, what a playback sets in it at 0.5 s and what the cell draws after.
struct Case {
	name: &'static str,
	modifier: Option<&'static str>,
	/// The set's target under the box ("" the box itself), property and value.
	sets: Vec<(&'static str, &'static str, Value)>,
	before: Cell,
	after: Cell,
}

fn case(name: &'static str, modifier: Option<&'static str>, target: &'static str, property: &'static str, value: Value, after: Cell) -> Case {
	let before = match modifier {
		// a list stacks the two children, whatever their positions say
		Some("UIListLayout") => [Some((BOX, 1920)), BLUE_AT_CORNER, Some(([20, 32, 50, 40], 240)), None, None],
		_ => PLAIN,
	};
	Case { name, modifier, sets: vec![(target, property, value)], before, after }
}

/// Every corner of a case's UICorner set to one scale.
fn corners(name: &'static str, scale: Value, after: Cell) -> Case {
	Case { name, modifier: Some("UICorner"), sets: CORNERS.map(|corner| ("UICorner", corner, json!([scale, 0]))).to_vec(), before: PLAIN, after }
}

fn cases() -> Vec<Case> {
	let black: Cell = [None, BLUE_AT_CORNER, GREEN_BAR, Some((BOX, 1920)), None];
	let no_background: Cell = [None, BLUE_AT_CORNER, GREEN_BAR, None, None];
	let rounded: Cell = [Some((BOX, 1651)), BLUE_AT_CORNER, GREEN_BAR, None, None];
	let padding = |name, property, value: &str, after| case(name, Some("UIPadding"), "UIPadding", property, json!([value, 0]), after);
	vec![
		// a NaN or an infinity, one case for each measured row
		case("pos_nan", None, "", "Position", json!(["nan", 20, 0, 20]), NOTHING),
		case("pos_inf", None, "", "Position", json!(["inf", 20, 0, 20]), NOTHING),
		case("size_nan", None, "", "Size", json!(["nan", 60, 0, 40]), NOTHING),
		case("size_inf", None, "", "Size", json!(["inf", 60, 0, 40]), NOTHING),
		case("anchor_nan", None, "", "AnchorPoint", json!(["nan", 0]), NOTHING),
		case("rotation_nan", None, "", "Rotation", json!("nan"), NOTHING),
		case("scale_nan", Some("UIScale"), "UIScale", "Scale", json!("nan"), NOTHING),
		case("transparency_nan", None, "", "BackgroundTransparency", json!("nan"), no_background),
		case("transparency_ninf", None, "", "BackgroundTransparency", json!("-inf"), PLAIN),
		case("color_nan", None, "", "BackgroundColor3", json!(["nan", "nan", "nan"]), black),
		corners("corner_nan", json!("nan"), rounded),
		corners("corner_ninf", json!("-inf"), PLAIN),
		case("stroke_nan", Some("UIStroke"), "UIStroke", "Thickness", json!("nan"), PLAIN),
		padding("left_nan", "PaddingLeft", "nan", [Some((BOX, 2400)), Some(([80, 20, 100, 32], 240)), None, None, None]),
		padding("top_nan", "PaddingTop", "nan", [Some((BOX, 2400)), Some(([20, 60, 40, 72], 240)), Some(([20, 88, 50, 96], 240)), None, None]),
		padding("right_nan", "PaddingRight", "nan", NO_CONTENT),
		padding("bottom_nan", "PaddingBottom", "nan", NO_CONTENT),
		padding("left_inf", "PaddingLeft", "inf", NO_CONTENT),
		// finite changes of each modifier, drawn from the moment they are made
		case("padding", Some("UIPadding"), "UIPadding", "PaddingLeft", json!([0, 10]), [Some((BOX, 1920)), Some(([30, 20, 50, 32], 240)), Some(([30, 48, 55, 56], 200)), None, None]),
		case("scale", Some("UIScale"), "UIScale", "Scale", json!(2), [Some(([20, 20, 140, 100], 7680)), Some(([20, 20, 60, 44], 960)), Some(([20, 76, 80, 92], 960)), None, None]),
		case("gradient", Some("UIGradient"), "UIGradient", "Enabled", json!(true), black),
		case("list", Some("UIListLayout"), "UIListLayout", "Padding", json!([0, 10]), [Some((BOX, 1920)), BLUE_AT_CORNER, Some(([20, 42, 50, 50], 240)), None, None]),
		case("stroke", Some("UIStroke"), "UIStroke", "Thickness", json!(4), [Some((BOX, 1920)), BLUE_AT_CORNER, GREEN_BAR, None, Some(([16, 16, 84, 64], 832))]),
		corners("corner", json!(1), rounded),
	]
}

fn write_model(path: &Path, cases: &[Case]) {
	let offset = |x: i32, y: i32| UDim2::new(UDim::new(0.0, x), UDim::new(0.0, y));
	let frame = |name: &str, position: UDim2, size: UDim2, color: Color3| {
		InstanceBuilder::new("Frame")
			.with_name(name)
			.with_property("Position", position)
			.with_property("Size", size)
			.with_property("AnchorPoint", Vector2::new(0.0, 0.0))
			.with_property("Rotation", 0.0f32)
			.with_property("Visible", true)
			.with_property("BorderSizePixel", 0i32)
			.with_property("BackgroundTransparency", 0.0f32)
			.with_property("BackgroundColor3", color)
	};
	let mut model = ModelBuilder::new("GuiScene");
	let player = model.child(model.model, InstanceBuilder::new("PlayerGui").with_name("PlayerGui"));
	let screen = model.child(player, InstanceBuilder::new("ScreenGui").with_name("G").with_property("IgnoreGuiInset", true));
	for (index, case) in cases.iter().enumerate() {
		let (column, row) = (index as u32 % COLUMNS, index as u32 / COLUMNS);
		let cell = model.child(screen, frame(case.name, offset((column * CELL) as i32, (row * CELL) as i32), offset(CELL as i32, CELL as i32), Color3::new(0.5, 0.5, 0.5)));
		let held = model.child(cell, frame("Box", offset(20, 20), offset(60, 40), Color3::new(1.0, 0.0, 0.0)));
		let green = UDim2::new(UDim::new(0.5, 0), UDim::new(0.0, 8));
		model.child(held, frame("A", offset(0, 0), offset(20, 12), Color3::new(0.0, 0.0, 1.0)).with_property("LayoutOrder", 1i32));
		model.child(held, frame("B", offset(0, 28), green, Color3::new(0.0, 1.0, 0.0)).with_property("LayoutOrder", 2i32));
		let none = UDim::new(0.0, 0);
		let modifier = match case.modifier {
			Some("UIPadding") => InstanceBuilder::new("UIPadding").with_property("PaddingLeft", none).with_property("PaddingRight", none).with_property("PaddingTop", none).with_property("PaddingBottom", none),
			Some("UIScale") => InstanceBuilder::new("UIScale").with_property("Scale", 1.0f32),
			Some("UICorner") => CORNERS.iter().fold(InstanceBuilder::new("UICorner"), |corner, &radius| corner.with_property(radius, none)),
			Some("UIStroke") => InstanceBuilder::new("UIStroke").with_property("Color", Color3::new(1.0, 1.0, 0.0)).with_property("Thickness", 0.0f32),
			Some("UIGradient") => {
				let black = rbx_dom_weak::types::ColorSequenceKeypoint::new(0.0, Color3::new(0.0, 0.0, 0.0));
				let end = rbx_dom_weak::types::ColorSequenceKeypoint::new(1.0, Color3::new(0.0, 0.0, 0.0));
				InstanceBuilder::new("UIGradient").with_property("Enabled", false).with_property("Color", rbx_dom_weak::types::ColorSequence { keypoints: vec![black, end] })
			}
			Some("UIListLayout") => InstanceBuilder::new("UIListLayout").with_property("Padding", none).with_property("SortOrder", rbx_dom_weak::types::Enum::from_u32(2)),
			_ => continue,
		};
		model.child(held, modifier);
	}
	let document = model.into_document();
	let mut bytes = Vec::new();
	// (as a recording holds it: the PlayerGui at the file's root)
	rbx_binary::to_writer(&mut bytes, &document.dom, &[player]).unwrap();
	std::fs::write(path, bytes).unwrap();
}

/// What a cell of a frame holds of each colour.
fn read(pixels: &[u8], channels: usize, width: u32, index: u32) -> Cell {
	let (left, top) = (index % COLUMNS * CELL, index / COLUMNS * CELL);
	[RED, BLUE, GREEN, BLACK, YELLOW].map(|color| {
		let mut bounds = [CELL, CELL, 0, 0];
		let mut count = 0;
		for y in 0..CELL {
			for x in 0..CELL {
				let at = (((top + y) * width + left + x) as usize) * channels;
				if (0..3).all(|channel| pixels[at + channel].abs_diff(color[channel]) <= 8) {
					bounds = [bounds[0].min(x), bounds[1].min(y), bounds[2].max(x + 1), bounds[3].max(y + 1)];
					count += 1;
				}
			}
		}
		(count > 0).then_some((bounds, count))
	})
}

/// Bounds within a pixel and counts within 5 % (rounded corners and edges).
fn close(drawn: Cell, expected: Cell) -> bool {
	drawn.iter().zip(expected).all(|(drawn, expected)| match (drawn, expected) {
		(None, None) => true,
		(Some((bounds, count)), Some((wanted, total))) => bounds.iter().zip(wanted).all(|(a, b)| a.abs_diff(b) <= 1) && count.abs_diff(total) * 20 <= total,
		_ => false,
	})
}

#[test]
fn a_recording_draws_each_change_from_its_moment_as_a_client_draws_it() {
	let root = std::env::temp_dir().join(format!("r-object-gui-nonfinite-test-{}", std::process::id()));
	let _ = std::fs::remove_dir_all(&root);
	std::fs::create_dir_all(&root).unwrap();
	let cases = cases();
	let model = root.join("guis.rbxm");
	write_model(&model, &cases);
	let actions: Vec<Value> = cases
		.iter()
		.flat_map(|case| {
			case.sets.iter().map(|(target, property, value)| {
				let dot = if target.is_empty() { "" } else { "." };
				json!({ "at": 0.5, "target": format!("PlayerGui.G.{}.Box{dot}{target}", case.name), "set": { *property: value } })
			})
		})
		.collect();
	let playback = root.join("playback.json");
	std::fs::write(&playback, json!({ "actions": actions }).to_string()).unwrap();

	let out = root.join("out");
	let output = Command::new(env!("CARGO_BIN_EXE_r-object"))
		.env("R_OBJECT_STATE_DIR", root.join("state"))
		.env("R_OBJECT_STORE", "0")
		.env_remove("R_OBJECT_NO_GUIS")
		.args(["video"])
		.arg(&model)
		.arg("--playback")
		.arg(&playback)
		.args(["--camera", r#"{"mode":"lookAt","eye":[0,50,0],"target":[0,50,10],"fov":50}"#, "--times", "0.2,1.0", "--format", "png", "--sheet", "0"])
		.args(["--size", &format!("{}x{}@1", SIZE.0, SIZE.1), "--no-bloom", "--no-service", "--offline"])
		.arg("--out")
		.arg(&out)
		.output()
		.unwrap();
	assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
	let summary: Value = serde_json::from_slice(&std::fs::read(out.join("summary.json")).unwrap()).unwrap();
	if summary["guis"]["skipped"].to_string().contains("r-interface not found") {
		eprintln!("skipped: no r-interface checkout");
		let _ = std::fs::remove_dir_all(&root);
		return;
	}

	let mut frames: Vec<_> = std::fs::read_dir(out.join("frames")).unwrap().map(|entry| entry.unwrap().path()).collect();
	frames.sort();
	assert_eq!(frames.len(), 2, "{frames:?}");
	let mut wrong = Vec::new();
	for (frame, moment) in frames.iter().zip(["before", "after"]) {
		let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(frame).unwrap()));
		let mut reader = decoder.read_info().unwrap();
		let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
		let info = reader.next_frame(&mut pixels).unwrap();
		assert_eq!((info.width, info.height), SIZE);
		let channels = info.color_type.samples();
		for (index, case) in cases.iter().enumerate() {
			let expected = if moment == "before" { case.before } else { case.after };
			let drawn = read(&pixels, channels, info.width, index as u32);
			if !close(drawn, expected) {
				wrong.push(format!("{} {moment}: drew {drawn:?}, a client draws {expected:?}", case.name));
			}
		}
	}
	assert!(wrong.is_empty(), "{} (frames kept in {}):\n{}", wrong.len(), out.display(), wrong.join("\n"));
	let _ = std::fs::remove_dir_all(&root);
}
