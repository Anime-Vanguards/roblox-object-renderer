//! A Luau script as the input of `render` and `video` (docs/scripts.md): the engine emulator (r-engine,
//! r-engine) runs it and records what it puts in the Workspace over time, and r-object draws
//! that recording, its `scene.rbxm` with its `playback.json`. The script is an r-engine harness: a
//! ModuleScript returning `function(Context)` that parents what it builds to the Workspace.
//!
//! r-engine is found through `R_OBJECT_R_ENGINE` (its checkout), else beside this checkout
//! (`../r-engine`); its release build is run as it is (`cargo build --release` there).

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

/// Whether an input names a script rather than a model, a place or an asset.
pub fn is_script(input: &str) -> bool {
	let lower = input.to_ascii_lowercase();
	lower.ends_with(".luau") || lower.ends_with(".lua")
}

/// r-engine's release binary, if there is one.
pub fn locate() -> Option<PathBuf> {
	let checkout = match std::env::var_os("R_OBJECT_R_ENGINE") {
		Some(path) if !path.is_empty() => PathBuf::from(path),
		_ => crate::output::checkout_dir()?.join("..").join("r-engine"),
	};
	let binary = crate::output::plain_path(&checkout).join("target").join("release").join(if cfg!(windows) { "r-engine.exe" } else { "r-engine" });
	binary.is_file().then_some(binary)
}

/// What a script's run is given: `--context` (its Context fields, JSON) and `--mount`
/// (`Service/Name=<dir|file>`, for its requires).
#[derive(Default)]
pub struct Options<'a> {
	pub context: Option<&'a str>,
	pub mounts: &'a [String],
	pub offline: bool,
}

/// A recorded run: the files r-object draws and what the run reported.
pub struct Recording {
	pub scene: PathBuf,
	pub playback: PathBuf,
	/// r-engine's summary (status, frames, instances, errors) with the error lines of `events.json`
	pub report: Value,
	pub errors: Vec<String>,
}

/// Runs `script` in r-engine for `seconds` of play-mode time (60 frames a second) and records it into `out`.
/// Errors when the run put nothing in the Workspace; error lines of a run that did are in `errors`.
pub fn record(script: &Path, seconds: f32, options: &Options, out: &Path) -> Result<Recording> {
	if !seconds.is_finite() || seconds <= 0.0 {
		bail!("a script's recording duration must be finite and positive (got {seconds})");
	}
	if !script.is_file() {
		bail!("{}: no such script", script.display());
	}
	let r_engine = locate().context(
		"a .luau input runs in the engine emulator, which was not found: set R_OBJECT_R_ENGINE to an r-engine checkout built with `cargo build --release`, or put one beside this checkout",
	)?;
	let mut command = Command::new(&r_engine);
	// r-engine finds its credentials itself, through the env files' paths it inherits: never the API key's value
	r_object_assets::hide_api_key(&mut command);
	command.arg("record").arg("--harness").arg(crate::output::plain_path(script)).arg("--out").arg(out).arg(format!("--seconds={seconds}"));
	// An explicit service mount keeps r-engine from loading its unrelated default project or snapshots.
	// A class mount at the service itself is a no-op (the service already exists).
	if options.mounts.is_empty() {
		command.arg("--instance").arg("ReplicatedStorage=ReplicatedStorage");
	}
	if options.offline {
		command.arg("--offline");
	}
	if let Some(context) = options.context {
		command.arg("--context").arg(context);
	}
	for mount in options.mounts {
		command.arg("--mount").arg(mount);
	}
	let output = command.output().with_context(|| format!("running {}", r_engine.display()))?;
	let summary = summary_of(&String::from_utf8_lossy(&output.stdout));
	if !finished(output.status.code(), summary.as_ref()) {
		bail!("r-engine record {} ({}): {}", script.display(), output.status, String::from_utf8_lossy(&output.stderr).trim());
	}
	let summary = summary.with_context(|| format!("r-engine record {}: {}", script.display(), String::from_utf8_lossy(&output.stderr).trim()))?;

	let events_file = out.join("events.json");
	let events: Value = serde_json::from_slice(&std::fs::read(&events_file).with_context(|| format!("reading {}", events_file.display()))?).with_context(|| format!("reading {}", events_file.display()))?;
	let errors: Vec<String> = events["output"]
		.as_array()
		.into_iter()
		.flatten()
		.filter(|line| line["kind"] == "error")
		.filter_map(|line| line["message"].as_str().map(str::to_string))
		.collect();
	if summary["instances"].as_u64().unwrap_or(0) == 0 {
		let why = summary["failure"].as_str().map(str::to_string).or_else(|| errors.first().cloned());
		match why {
			Some(why) => bail!("{}: {why}", script.display()),
			None => bail!("{}: the script put nothing in the Workspace (parent what it builds to workspace)", script.display()),
		}
	}
	let report = json!({
		"script": crate::output::plain_path(script).display().to_string(),
		"status": summary["status"],
		"frames": summary["frames"],
		"instances": summary["instances"],
		"errors": errors,
		"record": crate::output::plain_path(out).display().to_string(),
	});
	crate::output::write_json_atomic(&out.join("script.json"), &report, true)?;
	Ok(Recording { scene: out.join("scene.rbxm"), playback: out.join("playback.json"), report, errors })
}

/// The JSON summary `r-engine record` printed on stdout, if it printed one.
fn summary_of(stdout: &str) -> Option<Value> {
	stdout.find('{').and_then(|start| serde_json::from_str(&stdout[start..]).ok())
}

/// Whether `r-engine record` ran its script to an end: exit 0, or exit 1 with a summary whose status is `error` (r-engine exits 1
/// when the script or a frame failed, its summary printed and the recording written as for any run). Anything else is
/// r-engine failing.
fn finished(code: Option<i32>, summary: Option<&Value>) -> bool {
	code == Some(0) || (code == Some(1) && summary.is_some_and(|summary| summary["status"] == "error"))
}

#[cfg(test)]
mod tests {
	use super::*;

	/// A script that errors after building something is drawn with its errors listed, whether r-engine exits 0 or, as it
	/// does since its failed runs exit 1, 1 with status `error`; an exit 1 without that summary is still a failure.
	#[test]
	fn a_run_that_ended_in_error_is_a_finished_recording() {
		let failed = summary_of("r-engine: record error; 31 frames\n{\"status\":\"error\",\"instances\":3,\"failure\":\"boom\"}\n").unwrap();
		assert_eq!(failed["instances"], 3);
		assert!(finished(Some(1), Some(&failed)));
		assert!(finished(Some(0), Some(&failed)));
		assert!(finished(Some(0), Some(&json!({ "status": "ok" }))));
		assert!(!finished(Some(1), None));
		assert!(!finished(Some(1), Some(&json!({ "status": "ok" }))));
		assert!(!finished(Some(126), Some(&failed)));
		assert!(!finished(None, Some(&failed)));
		assert_eq!(summary_of("r-engine record: --harness is required\n"), None);
	}
}
