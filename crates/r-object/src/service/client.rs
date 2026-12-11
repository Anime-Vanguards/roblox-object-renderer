//! Talking to the render service: find the one running this build through
//! `<state dir>/services/<build>.json`, start it (once, under a lock, detached from the caller) when
//! it is missing, send jobs.

use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result, anyhow, bail};

use super::{GENERATION, ServiceInfo, UNASKED, build_id, build_info_path, build_of, generation_of, http, service_id, services_dir, token};
use crate::job::Job;

const START_TIMEOUT: Duration = Duration::from_secs(90);

/// How often a start is looked at while it is waited for: by those told the moment it is up ([`ready`]),
/// in case that never comes, and by everyone where there is no telling (other systems than Windows).
const LOOK_EVERY: Duration = if cfg!(windows) { Duration::from_millis(200) } else { Duration::from_millis(10) };

/// The variable a starting service finds the name of its start's event in ([`ready`]).
const READY_EVENT: &str = "R_OBJECT_READY_EVENT";

/// What the names of those events begin with.
#[cfg(windows)]
const READY_PREFIX: &str = r"Local\r-object-ready-";

/// A starting service telling the process that started it, and those waiting for that start, the
/// moment it is up: a named event (manual reset: set once, seen by every waiter from then on) that the
/// starter makes and names to the service (`R_OBJECT_READY_EVENT`) and to the others (in the lock file it
/// holds). Looking instead, every 10 ms at the record and then at `/health`, was 30-100 looks of a
/// start on a GPU and thousands on a software adapter, by every waiting client.
#[cfg(windows)]
mod ready {
	use std::time::Duration;

	use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
	use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects};

	pub struct Event(HANDLE);

	// SAFETY: an event's handle may be used from any thread
	unsafe impl Send for Event {}
	unsafe impl Sync for Event {}

	impl Event {
		/// The event called `name`, made (not set) unless it exists.
		pub fn named(name: &str) -> Option<Event> {
			let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
			// SAFETY: a NUL-terminated name, default security; the handle is closed when this drops
			let handle = unsafe { CreateEventW(std::ptr::null(), 1, 0, wide.as_ptr()) };
			(!handle.is_null()).then_some(Event(handle))
		}

		pub fn set(&self) {
			// SAFETY: this event's own handle
			unsafe { SetEvent(self.0) };
		}

		/// Waits until the event is set, `process` (a process's handle) has ended or `timeout` has
		/// passed; whether the event is set.
		pub fn wait(&self, process: Option<HANDLE>, timeout: Duration) -> bool {
			let handles = [self.0, process.unwrap_or(std::ptr::null_mut())];
			let count = if process.is_some() { 2 } else { 1 };
			// SAFETY: `count` handles that live through the call
			unsafe { WaitForMultipleObjects(count, handles.as_ptr(), 0, timeout.as_millis().min(60_000) as u32) == WAIT_OBJECT_0 }
		}
	}

	impl Drop for Event {
		fn drop(&mut self) {
			// SAFETY: the handle this owns
			unsafe { CloseHandle(self.0) };
		}
	}
}

/// The name of the event the service this process starts now sets once it is up: the state dir and
/// build, this process and which start of its this is.
#[cfg(windows)]
fn ready_name(state_dir: &Path, build: &str) -> String {
	static STARTS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
	let mut hasher = blake3::Hasher::new();
	hasher.update(state_dir.as_os_str().as_encoded_bytes());
	hasher.update(&[0]);
	hasher.update(build.as_bytes());
	format!("{READY_PREFIX}{}-{}-{}", &hasher.finalize().to_hex()[..16], std::process::id(), STARTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
}

/// A service that is up (its records name it and it is about to take connections) says so to whoever
/// waits for its start ([`ready`]).
pub(super) fn signal_ready() {
	#[cfg(windows)]
	{
		if let Ok(name) = std::env::var(READY_EVENT)
			&& name.starts_with(READY_PREFIX)
			&& let Some(event) = ready::Event::named(&name)
		{
			event.set();
		}
	}
}

/// How long a client waits for a render's answer: a dormant service makes its GPU device and every
/// pipeline for the job first, and the first draws on a renderer prepare more (30-63 s, then 7 s, on a
/// software adapter given 4 CPUs).
pub(crate) const RENDER_TIMEOUT: Duration = Duration::from_secs(600);

fn read_info(path: &Path) -> Option<ServiceInfo> {
	let text = std::fs::read_to_string(path).ok()?;
	serde_json::from_str(&text).ok()
}

/// Whether the recorded service process is definitely gone (or its PID was reused by a much newer
/// process). Returns `false` when unsure (e.g. access denied), so live records are never pruned.
#[cfg(windows)]
fn process_dead(info: &ServiceInfo) -> bool {
	use windows_sys::Win32::Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, FILETIME, GetLastError};
	use windows_sys::Win32::System::Threading::{GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
	const STILL_ACTIVE: u32 = 259;
	if info.pid == 0 {
		return true;
	}
	unsafe {
		let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, info.pid);
		if handle.is_null() {
			return GetLastError() == ERROR_INVALID_PARAMETER;
		}
		let mut code = 0u32;
		let dead = if GetExitCodeProcess(handle, &mut code) != 0 && code != STILL_ACTIVE {
			true
		} else if info.started > 0 {
			let mut created = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
			let mut exit = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
			let mut kernel = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
			let mut user = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
			if GetProcessTimes(handle, &mut created, &mut exit, &mut kernel, &mut user) != 0 {
				let ticks = ((created.dwHighDateTime as u64) << 32) | (created.dwLowDateTime as u64);
				// Windows FILETIME epoch is 1601-01-01; Unix epoch offset is 11,644,473,600 s.
				let created_unix = (ticks / 10_000_000).saturating_sub(11_644_473_600);
				created_unix > info.started.saturating_add(60)
			} else {
				false
			}
		} else {
			false
		};
		CloseHandle(handle);
		dead
	}
}

/// Whether the recorded service process is definitely gone: no process has its id (`kill(pid, 0)`
/// finds none). A process that cannot be signalled (another user's) or any other answer counts as
/// alive, as does one that took a dead service's id since: what such a record names is then asked who
/// it is ([`ready`]) and sent jobs for the recorded service alone ([`GENERATION`]).
#[cfg(unix)]
fn process_dead(info: &ServiceInfo) -> bool {
	unsafe extern "C" {
		fn kill(pid: i32, signal: i32) -> i32;
	}
	const ESRCH: i32 = 3;
	// 0 and negative ids name process groups to `kill`, never a service
	let Ok(pid) = i32::try_from(info.pid) else {
		return true;
	};
	if pid <= 0 {
		return true;
	}
	// SAFETY: signal 0 sends nothing: it only asks whether the process can be signalled
	unsafe { kill(pid, 0) != 0 && std::io::Error::last_os_error().raw_os_error() == Some(ESRCH) }
}

#[cfg(not(any(windows, unix)))]
fn process_dead(_info: &ServiceInfo) -> bool {
	false
}

/// Removes `path` only if it still names the same service record (`pid`, `started`, `build`),
/// closing the race where a newly started service replaces the record between read and unlink.
fn prune_if_same(path: &Path, expected: &ServiceInfo) -> bool {
	let Some(current) = read_info(path) else {
		return false;
	};
	if current.pid == expected.pid && current.started == expected.started && current.build == expected.build {
		std::fs::remove_file(path).is_ok()
	} else {
		false
	}
}

/// Whether `build` currently has a live, ready (non-shutting-down) service recorded in `state_dir`.
pub(super) fn is_live_ready(state_dir: &Path, build: &str) -> bool {
	let record = build_info_path(state_dir, build);
	read_info(&record).is_some_and(|info| !process_dead(&info) && ready(state_dir, &info, build))
}

/// Every recorded service of the state dir whose process is still alive (or cannot be proved dead);
/// records of exited processes are removed so `status` and `stop` never stall probing dead ports.
fn recorded(state_dir: &Path) -> Vec<ServiceInfo> {
	let Ok(entries) = std::fs::read_dir(services_dir(state_dir)) else {
		return Vec::new();
	};
	entries
		.flatten()
		.filter(|entry| entry.path().extension().is_some_and(|extension| extension == "json"))
		.filter_map(|entry| {
			let path = entry.path();
			let info = read_info(&path)?;
			if process_dead(&info) {
				if prune_if_same(&path, &info) {
					return None;
				}
				let fresh = read_info(&path)?;
				return (!process_dead(&fresh)).then_some(fresh);
			}
			Some(info)
		})
		.collect()
}

/// The header lines of a request to the service `info` records: `X-R-Object: 1` and its proof made from
/// the state dir's token ([`token`]); none for a service from before tokens (its record has no
/// nonce), or when the state dir holds no token this account can read. The proof is good for that
/// one service: whatever listens at a stale record's port learns nothing it could use.
fn header(state_dir: &Path, info: &ServiceInfo) -> String {
	let proof = (!info.nonce.is_empty()).then(|| token::read(&services_dir(state_dir))).flatten().map(|token| token::proof(&token, info.port, &info.nonce));
	match proof {
		Some(proof) => format!("X-R-Object: 1\r\n{}: {proof}", token::HEADER),
		None => "X-R-Object: 1".into(),
	}
}

fn health(state_dir: &Path, info: &ServiceInfo) -> Option<serde_json::Value> {
	let (status, body) = http::request_as(info.port, "GET", "/health", &header(state_dir, info), b"", Duration::from_secs(3)).ok()?;
	(status == 200).then(|| serde_json::from_slice(&body).ok()).flatten()
}

/// Up and taking jobs: the service recorded, of `build`, answers at its port as itself. A port is
/// the next listener's once its service is gone: what answers there under another build or process id
/// is another service (another build's, another state dir's), not this record's.
fn ready(state_dir: &Path, info: &ServiceInfo, build: &str) -> bool {
	info.build == build && health(state_dir, info).is_some_and(|health| answers_as(&health, info) && !health.get("shuttingDown").and_then(|value| value.as_bool()).unwrap_or(false))
}

/// Whether a `/health` answer is the recorded service's: its build and process id, where the answer
/// names them.
fn answers_as(health: &serde_json::Value, info: &ServiceInfo) -> bool {
	let build = health.get("build").and_then(|build| build.as_str());
	let pid = health.get("pid").and_then(|pid| pid.as_u64());
	build.is_none_or(|build| build == info.build) && pid.is_none_or(|pid| pid == info.pid as u64)
}

/// The executable this process runs, as services record their starter's (see [`ServiceInfo::source`]).
fn source() -> Option<String> {
	let exe = std::env::current_exe().ok()?;
	Some(std::fs::canonicalize(&exe).unwrap_or(exe).display().to_string())
}

/// The running services of the state dir (one per build) with their health.
pub fn status(state_dir: &Path) -> Vec<(ServiceInfo, serde_json::Value)> {
	recorded(state_dir)
		.into_iter()
		.filter_map(|info| {
			let health = health(state_dir, &info)?;
			Some((info, health))
		})
		.collect()
}

/// Asks every service of the state dir to exit once its jobs finish; returns how many were asked.
pub fn stop(state_dir: &Path) -> Result<usize> {
	Ok(recorded(state_dir)
		.iter()
		.filter(|info| {
			let header = format!("{}\r\n{GENERATION}: {}", header(state_dir, info), generation_of(&info.build, info.pid, info.started));
			http::request_as(info.port, "POST", "/shutdown", &header, b"{}", Duration::from_secs(3)).is_ok_and(|(status, _)| status == 200)
		})
		.count())
}

/// The port of a service running this build, starting one if needed.
/// Online and `--offline` callers share one service; offline jobs pass `X-R-Object-Offline: 1`.
pub fn ensure(state_dir: &Path, offline: bool) -> Result<u16> {
	ensure_service(state_dir, offline).map(|info| info.port)
}

/// [`ensure`], with the record of the service found or started (the one a job is then sent for,
/// [`GENERATION`]).
fn ensure_service(state_dir: &Path, _offline: bool) -> Result<ServiceInfo> {
	let build = service_id(&build_id(), false);
	let record = build_info_path(state_dir, &build);
	if let Some(info) = read_info(&record) {
		if process_dead(&info) {
			if !prune_if_same(&record, &info)
				&& let Some(fresh) = read_info(&record)
				&& !process_dead(&fresh)
				&& ready(state_dir, &fresh, &build)
			{
				return Ok(fresh);
			}
		} else if ready(state_dir, &info, &build) {
			return Ok(info);
		}
	}
	std::fs::create_dir_all(services_dir(state_dir))?;
	let lock = services_dir(state_dir).join(format!("{build}.lock"));
	let deadline = Instant::now() + START_TIMEOUT;
	let mut other = OtherStart::default();
	loop {
		match OpenOptions::new().write(true).create_new(true).open(&lock) {
			Ok(_) => break,
			Err(_) => {
				// someone else is starting it: wait for theirs, or take over a stale lock. A start that
				// said it is up is believed without asking how it is, when the record is that start's: of
				// this build and no older than the lock (a record a killed service left behind is older,
				// and is asked who answers at its port)
				if let Some(info) = read_info(&record)
					&& !process_dead(&info)
					&& ((other.up && info.build == build && started_under(&info, &lock)) || ready(state_dir, &info, &build))
				{
					return Ok(info);
				}
				let stale = std::fs::metadata(&lock).and_then(|meta| meta.modified()).map(|time| SystemTime::now().duration_since(time).unwrap_or_default() > START_TIMEOUT).unwrap_or(true);
				if stale {
					let _ = std::fs::remove_file(&lock);
					continue;
				}
				if Instant::now() > deadline {
					bail!("timed out waiting for another process to start the render service");
				}
				other.wait(&lock, Duration::from_millis(100));
			}
		}
	}
	// the previous holder may have started one just before releasing the lock
	if let Some(info) = read_info(&record)
		&& !process_dead(&info)
		&& ready(state_dir, &info, &build)
	{
		let _ = std::fs::remove_file(&lock);
		return Ok(info);
	}
	let result = start(state_dir, false, &build, Some(&lock));
	let _ = std::fs::remove_file(&lock);
	result
}

/// Whether the service `info` records started under the start that holds `lock`: no earlier than the
/// lock was made (to the second both are kept by, and one more for clocks read apart). False when
/// the lock cannot be read (its start is over: the record is asked instead).
fn started_under(info: &ServiceInfo, lock: &Path) -> bool {
	let Ok(meta) = std::fs::metadata(lock) else {
		return false;
	};
	let Some(made) = meta.created().or_else(|_| meta.modified()).ok().and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok()) else {
		return false;
	};
	info.started.saturating_add(1) >= made.as_secs()
}

/// Another process's start of the service, waited for by one that found its lock held.
#[derive(Default)]
struct OtherStart {
	/// That start said it is up (its event is set): from then on its record is looked at, the event
	/// no longer waited for
	up: bool,
}

impl OtherStart {
	/// Waits for the start whose lock is `lock`: until it says it is up (the event its starter named in
	/// the lock, [`ready`]) or `look` has passed.
	fn wait(&mut self, lock: &Path, look: Duration) {
		#[cfg(windows)]
		{
			if !self.up
				&& let Ok(name) = std::fs::read_to_string(lock)
				&& name.starts_with(READY_PREFIX)
				&& let Some(event) = ready::Event::named(name.trim())
			{
				self.up = event.wait(None, look);
				return;
			}
		}
		let _ = lock;
		std::thread::sleep(look);
	}
}

/// The executable a service of this one runs ([`service_binary_of`]).
fn service_binary(state_dir: &Path, build: &str) -> Result<PathBuf> {
	service_binary_of(&std::env::current_exe().context("locating r-object")?, state_dir, build)
}

/// How a service gets the executable it runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Staging {
	/// The executable itself: nothing is copied and nothing kept in the state dir.
	Direct,
	/// A copy of it (`<state dir>/bin/r-object-<build>.exe`), so that the original can be written again
	/// while the service runs.
	Copy,
}

/// Whether `exe` is where cargo left it: its folder (or, for a test or an example, the one above) is a
/// profile's, holding cargo's `deps` and `.fingerprint`, whatever the target folder is called.
fn cargo_built(exe: &Path) -> bool {
	let profile = |folder: &Path| folder.join("deps").is_dir() && folder.join(".fingerprint").is_dir();
	let Some(folder) = exe.parent() else {
		return false;
	};
	profile(folder) || (folder.file_name().is_some_and(|name| name == "deps" || name == "examples") && folder.parent().is_some_and(profile))
}

/// How the service of `exe` gets its executable: `setting` (`R_OBJECT_SERVICE_BINARY`: `copy` or `direct`),
/// else a copy for a cargo build and the executable itself for any other. A build is written again in
/// place, by the next `cargo build` or by a copy over it, and a running executable cannot be written
/// (Windows refuses the linker's output and the copy; Linux a copy over it), so its service runs a
/// copy. An installed release is replaced by renaming it aside, which a running one allows, so it
/// runs as it is: its copy was the 31 MB that made 91 % of what a first render on a new state dir
/// kept on disk, 83 % of what it wrote and 97 % of what it read.
fn staging_of(exe: &Path, setting: Option<&str>) -> Staging {
	match setting.map(str::trim) {
		Some("copy") => Staging::Copy,
		Some("direct") => Staging::Direct,
		_ if cargo_built(exe) => Staging::Copy,
		_ => Staging::Direct,
	}
}

/// The executable the service of `exe` runs ([`staging_of`]): `exe` itself, or its copy in
/// `<state dir>/bin`, made once a build. The copies of other builds are removed once they no longer
/// run (every copy, when `exe` runs as it is).
fn service_binary_of(exe: &Path, state_dir: &Path, build: &str) -> Result<PathBuf> {
	service_binary_staged(exe, state_dir, build, staging_of(exe, std::env::var("R_OBJECT_SERVICE_BINARY").ok().as_deref()))
}

fn service_binary_staged(exe: &Path, state_dir: &Path, build: &str, staging: Staging) -> Result<PathBuf> {
	service_binary_kept(exe, state_dir, build, staging, STAGED_KEPT)
}

/// How long what another start may be using stays in `<state dir>/bin` whatever the records say: a
/// copy just made, whose service is not recorded yet ([`START_TIMEOUT`] and as much again), and a
/// temporary file a copy is being written to (a 30 MB copy takes a fraction of a second; ten minutes
/// is a copy that died).
#[derive(Clone, Copy)]
struct StagedKept {
	binary: Duration,
	temporary: Duration,
}

const STAGED_KEPT: StagedKept = StagedKept { binary: Duration::from_secs(180), temporary: Duration::from_secs(600) };

/// How long ago `file` came to be under its name here, when the system tells: a copy keeps its
/// source's modified time (the build's), so its creation is asked (Windows) or its last status change,
/// the rename that named it (Unix).
fn staged_for(file: &Path) -> Option<Duration> {
	let meta = std::fs::metadata(file).ok()?;
	#[cfg(unix)]
	let since = {
		use std::os::unix::fs::MetadataExt;
		SystemTime::UNIX_EPOCH + Duration::from_secs(meta.ctime().max(0) as u64)
	};
	#[cfg(not(unix))]
	let since = meta.created().ok()?;
	Some(SystemTime::now().duration_since(since).unwrap_or_default())
}

/// [`service_binary_staged`], keeping what another start may be using for `kept`. Of the other files
/// in `<state dir>/bin` only those nothing can be using are removed: a temporary file past its keep
/// (never a younger one: another process's copy under way, which lost its file to this cleanup and
/// failed its start), and the copy of another build once no recorded service runs it and it is past
/// its keep (a start under way has made its copy and not yet its record; where a running executable
/// can be unlinked, that removal took a live service's binary, and its dormant copy could not start).
fn service_binary_kept(exe: &Path, state_dir: &Path, build: &str, staging: Staging, kept: StagedKept) -> Result<PathBuf> {
	static COPIES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
	let directory = state_dir.join("bin");
	let extension = exe.extension().map(|extension| format!(".{}", extension.to_string_lossy())).unwrap_or_default();
	let staged = match staging {
		Staging::Direct => None,
		Staging::Copy => {
			std::fs::create_dir_all(&directory)?;
			// one copy of a binary, whichever kinds of service run it
			let name = format!("r-object-{}{extension}", build_of(build));
			let target = directory.join(&name);
			if !target.exists() {
				// a temporary of this copy's own: another process's, or another thread's, has its own
				let temporary = directory.join(format!("{name}.{}.{}.tmp", std::process::id(), COPIES.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
				if let Err(error) = std::fs::copy(exe, &temporary) {
					let _ = std::fs::remove_file(&temporary);
					return Err(error).context("copying the service binary");
				}
				if std::fs::rename(&temporary, &target).is_err() {
					let _ = std::fs::remove_file(&temporary);
				}
			}
			Some((name, target))
		}
	};
	if let Ok(entries) = std::fs::read_dir(&directory) {
		// the builds whose services run (asked only once something is there to remove)
		let mut running: Option<Vec<String>> = None;
		for entry in entries.flatten() {
			let file_name = entry.file_name();
			let file_name = file_name.to_string_lossy();
			if staged.as_ref().is_some_and(|(name, _)| file_name == *name) {
				continue;
			}
			// how long it has been here; unknown counts as just made
			let age = staged_for(&entry.path());
			if file_name.ends_with(".tmp") {
				if age.is_some_and(|age| age >= kept.temporary) {
					let _ = std::fs::remove_file(entry.path());
				}
				continue;
			}
			if !age.is_some_and(|age| age >= kept.binary) {
				continue;
			}
			let of_build = file_name.strip_prefix("r-object-").map(|rest| rest.strip_suffix(extension.as_str()).filter(|_| !extension.is_empty()).unwrap_or(rest));
			let running = running.get_or_insert_with(|| recorded(state_dir).into_iter().map(|info| build_of(&info.build).to_string()).collect());
			if of_build.is_some_and(|of_build| running.iter().any(|build| build == of_build)) {
				continue;
			}
			// (fails where a running executable cannot be removed and one runs unrecorded; it goes on a later start)
			let _ = std::fs::remove_file(entry.path());
		}
	}
	Ok(match staged {
		Some((_, target)) => target,
		// plain, not verbatim: the service's own path, which what it starts inherits (output::work_from)
		None => crate::output::plain_path(exe),
	})
}

/// Starts this build's service; `lock`: the lock this process holds for the start, where those waiting
/// for it find how they hear that it is up.
fn start(state_dir: &Path, offline: bool, build: &str, lock: Option<&Path>) -> Result<ServiceInfo> {
	let exe = service_binary(state_dir, build)?;
	start_from(state_dir, offline, build, exe, source(), None, lock)
}

/// The dormant copy a service hands over to as it goes quiet (service::State::go_dormant): this
/// executable with its build and source, started `--dormant` (the GPU's adapter found, no device) with
/// `idle` left before it exits. Its port once it answers and its records name it.
pub(super) fn start_dormant(state_dir: &Path, offline: bool, build: &str, source: Option<String>, idle: Duration) -> Result<u16> {
	start_from(state_dir, offline, build, std::env::current_exe().context("locating r-object")?, source, Some(idle), None).map(|info| info.port)
}

/// The service of a rebuilt executable `source` (its build `build`), started by the service of the
/// build before it (service::successor): from its own copy, so that `source` is open only while copied
/// (a rebuild then removes it as usual), and recorded as started from `source`, so that the one before
/// it exits once it is up and a later rebuild is noticed. Its executable is started once beforehand,
/// for the virus scanner to see it before the next call of it waits on that.
pub fn start_successor(state_dir: &Path, source: &Path, build: &str, offline: bool) -> Result<u16> {
	let mut scan = std::process::Command::new(source);
	r_object_assets::hide_api_key(&mut scan);
	scan.arg("--version").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
	hide_window(&mut scan);
	scan.status().context("starting the rebuilt executable")?;
	let exe = service_binary_of(source, state_dir, build)?;
	start_from(state_dir, offline, build, exe, Some(std::fs::canonicalize(source).unwrap_or_else(|_| source.to_path_buf()).display().to_string()), None, None).map(|info| info.port)
}

#[cfg(windows)]
fn hide_window(command: &mut std::process::Command) {
	use std::os::windows::process::CommandExt;
	command.creation_flags(0x0800_0000);
}

#[cfg(not(windows))]
fn hide_window(_: &mut std::process::Command) {}

/// Starts `exe` as the service; `dormant_idle`: as a dormant copy with that long left before it exits;
/// `lock`: the lock held for this start ([`start`]). Returns once the service is up: it says so the
/// moment its records name it ([`ready`]), and is looked at every [`LOOK_EVERY`] besides.
fn start_from(state_dir: &Path, offline: bool, build: &str, exe: PathBuf, source: Option<String>, dormant_idle: Option<Duration>, lock: Option<&Path>) -> Result<ServiceInfo> {
	let log = OpenOptions::new().create(true).append(true).open(state_dir.join("serve.log")).context("opening serve.log")?;
	// the service is r-object itself and downloads for its callers: it keeps the API key, as it keeps the cookie
	let mut command = std::process::Command::new(&exe);
	command.arg("serve").arg("--state-dir").arg(state_dir).arg("--build").arg(build);
	if let Some(source) = &source {
		command.arg("--source").arg(source);
	}
	if offline {
		command.arg("--offline");
	}
	// the settings a command gives its own job reach the service with each job (job_header), never as
	// the service's own: a service started by a command at R_OBJECT_MEMORY_FLOOR_GB=200 held every later
	// command's job to that floor
	for name in crate::CALLER_SETTINGS {
		command.env_remove(name);
	}
	// how long it waits for the next job before exiting (`r-object serve --idle`)
	if let Some(idle) = dormant_idle {
		command.arg("--dormant").arg("--idle").arg(idle.as_secs().max(1).to_string());
	} else if let Some(idle) = std::env::var("R_OBJECT_SERVICE_IDLE").ok().filter(|value| value.trim().parse::<u64>().is_ok()) {
		command.arg("--idle").arg(idle.trim());
	}
	// the Vulkan driver of the GPU the last service started on, alone (super::RememberedGpu), unless
	// the caller chose drivers or a backend itself
	let gpu = super::remembered_gpu(state_dir);
	let filtered = if ["VK_LOADER_DRIVERS_SELECT", "R_OBJECT_BACKEND"].iter().all(|name| std::env::var_os(name).is_none())
		&& std::env::var("R_OBJECT_VULKAN_FILTER").map_or(true, |value| value != "0")
		&& let Some(gpu) = gpu.as_ref().filter(|gpu| !gpu.drivers.is_empty())
	{
		command.env("VK_LOADER_DRIVERS_SELECT", &gpu.drivers).env("R_OBJECT_VULKAN_ADAPTER", &gpu.adapter);
		true
	} else {
		false
	};
	// started in its state dir: a process holds the folder it runs in, and the caller's may be a worktree about to be removed
	// (plain, not verbatim: what it starts before it moves there inherits it, see output::work_from)
	command.current_dir(crate::output::plain_path(state_dir));
	command.stdin(std::process::Stdio::null()).stdout(log.try_clone()?).stderr(log);
	// how this start is heard to be up: its own event, never the one this process was started with
	command.env_remove(READY_EVENT);
	#[cfg(windows)]
	let ready = {
		let name = ready_name(state_dir, build);
		let event = ready::Event::named(&name);
		if event.is_some() {
			command.env(READY_EVENT, &name);
			if let Some(lock) = lock {
				let _ = std::fs::write(lock, &name);
			}
		}
		event
	};
	#[cfg(not(windows))]
	let _ = lock;
	let mut child = spawn_detached(&mut command).context("starting the render service")?;
	let pid = child.id();
	let deadline = Instant::now() + START_TIMEOUT;
	let record = build_info_path(state_dir, build);
	// the service said it is up: its record is believed without asking it how it is
	let mut up = false;
	while Instant::now() < deadline {
		let exit_status = child.try_wait().ok().flatten();
		let ended = exit_status.is_some();
		// the remembered GPU was not what its drivers gave (exit code 3 from service::remember_gpu):
		// record an explicit fallback tombstone and retry with every driver; other early exits (crashes,
		// kills) must not poison gpu.json
		if filtered && exit_status.and_then(|status| status.code()) == Some(3) {
			if let Some(gpu) = &gpu {
				super::write_remembered_gpu(
					state_dir,
					&super::RememberedGpu {
						adapter: gpu.adapter.clone(),
						drivers: String::new(),
						fallback: true,
					},
				);
			}
			return start(state_dir, offline, build, lock);
		}
		if let Some(info) = read_info(&record)
			&& info.pid == pid
			&& (up || health(state_dir, &info).is_some())
		{
			// earlier builds (and legacy `+offline` splits) of the same executable are superseded: let them finish and exit
			for old in recorded(state_dir) {
				let legacy_offline = old.build != build && old.build.split('+').any(|part| part == "offline");
				if (build_of(&old.build) != build_of(build) || legacy_offline) && old.source.is_some() && old.source == source {
					let header = format!("{}\r\n{GENERATION}: {}", header(state_dir, &old), generation_of(&old.build, old.pid, old.started));
					let _ = http::request_as(old.port, "POST", "/shutdown", &header, b"{}", Duration::from_secs(3));
				}
			}
			return Ok(info);
		}
		// a service that ended as it started comes up no more (its log says why): not waited out
		if ended {
			bail!("the render service exited as it started (see {})", state_dir.join("serve.log").display());
		}
		// the device takes ~0.2 s and the pipelines ~0.03 s: heard of the moment it is up, so the first
		// job does not wait out a sleep; once heard (or where nothing tells), looked at
		#[cfg(windows)]
		{
			use std::os::windows::io::AsRawHandle;
			match &ready {
				Some(event) if !up => up = event.wait(Some(child.as_raw_handle() as _), LOOK_EVERY),
				Some(_) => std::thread::sleep(LOOK_EVERY),
				None => std::thread::sleep(Duration::from_millis(10)),
			}
		}
		#[cfg(not(windows))]
		std::thread::sleep(LOOK_EVERY);
	}
	bail!("the render service did not come up (see {})", state_dir.join("serve.log").display())
}

#[cfg(windows)]
fn spawn_detached(command: &mut std::process::Command) -> std::io::Result<std::process::Child> {
	use std::os::windows::process::CommandExt;
	const DETACHED_PROCESS: u32 = 0x0000_0008;
	const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
	const CREATE_NO_WINDOW: u32 = 0x0800_0000;
	const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
	use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
	use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE};
	// The child would otherwise inherit this process's stdout / stderr: a caller reading them
	// through a pipe (an agent's shell) would never see them close while the service lives.
	let handles: Vec<_> = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE].iter().map(|&which| unsafe { GetStdHandle(which) }).filter(|handle| !handle.is_null()).collect();
	for &handle in &handles {
		unsafe {
			SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0);
		}
	}
	// Outlive the caller's job object (agent shells kill their process trees) when allowed.
	command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB);
	let child = match command.spawn() {
		Ok(child) => Ok(child),
		Err(_) => {
			command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
			command.spawn()
		}
	};
	for &handle in &handles {
		unsafe {
			SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT);
		}
	}
	child
}

#[cfg(not(windows))]
fn spawn_detached(command: &mut std::process::Command) -> std::io::Result<std::process::Child> {
	command.spawn()
}

fn absolute(path: &Path) -> PathBuf {
	std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// A file the service opens, made absolute when it is one here (the service runs in its state dir);
/// an asset id or URI is kept as it is.
fn file_here(value: &str) -> String {
	if Path::new(value).exists() { absolute(Path::new(value)).display().to_string() } else { value.to_string() }
}

/// The folder a job's relative local paths are read from: the one it names, else this working
/// directory (the service, in its state dir, cannot tell it).
fn relative_here(named: Option<PathBuf>) -> Option<PathBuf> {
	named.map(|folder| absolute(&folder)).or_else(|| std::env::current_dir().ok())
}

/// The local render service refused or could not handle the request; the caller should fall back to
/// rendering in-process.
#[derive(Debug)]
pub struct ServiceRefused(pub String);

impl std::fmt::Display for ServiceRefused {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str(&self.0)
	}
}

impl std::error::Error for ServiceRefused {}

/// Whether `error` came from the render service refusing or failing to handle the request (as
/// opposed to a bad input/job error returned by the job itself, or a timeout where the job may
/// still be running in the service).
pub fn is_refused(error: &anyhow::Error) -> bool {
	error.downcast_ref::<ServiceRefused>().is_some()
}

fn refused(message: impl Into<String>) -> anyhow::Error {
	anyhow::Error::new(ServiceRefused(message.into()))
}

/// Sends a job to the service (starting it if needed) and returns its result JSON.
pub fn render(state_dir: &Path, job: &Job, offline: bool) -> Result<serde_json::Value> {
	let mut job = job.clone();
	job.relative_to = relative_here(job.relative_to);
	job.input = file_here(&job.input);
	job.materials_from = job.materials_from.as_deref().map(file_here);
	job.lighting_from = job.lighting_from.as_deref().map(file_here);
	if let Some(map) = &mut job.map {
		map.file = file_here(&map.file);
	}
	job.playback_file = job.playback_file.as_deref().map(absolute);
	job.out = job.out.as_deref().map(absolute);
	post(state_dir, "/render", &serde_json::to_vec(&job)?, offline, RENDER_TIMEOUT)
}

/// Starts this build's service if it is not running and asks it to bring the GPU up to its working
/// clocks for a job about to come ([`super::warm`]); returns its port and whether a burst began.
pub fn warm(state_dir: &Path, offline: bool) -> Result<(u16, bool)> {
	let info = ensure_service(state_dir, offline)?;
	let (_, response) = http::request_as(info.port, "POST", "/warm", &header(state_dir, &info), b"{}", Duration::from_secs(3))?;
	let value: serde_json::Value = serde_json::from_slice(&response).map_err(|error| anyhow!("service reply: {error}"))?;
	Ok((info.port, value.get("warming").and_then(|warming| warming.as_bool()).unwrap_or(false)))
}

/// Sends a video job to the service (starting it if needed) and returns its result JSON.
pub fn video(state_dir: &Path, job: &crate::video::VideoJob, offline: bool) -> Result<serde_json::Value> {
	let mut job = job.clone();
	job.relative_to = relative_here(job.relative_to);
	job.input = file_here(&job.input);
	job.materials_from = job.materials_from.as_deref().map(file_here);
	job.lighting_from = job.lighting_from.as_deref().map(file_here);
	if let Some(map) = &mut job.map {
		map.file = file_here(&map.file);
	}
	job.playback_file = job.playback_file.as_deref().map(absolute);
	job.ffmpeg = job.ffmpeg.map(|ffmpeg| if ffmpeg.exists() { absolute(&ffmpeg) } else { ffmpeg });
	job.out = job.out.as_deref().map(absolute);
	post(state_dir, "/video", &serde_json::to_vec(&job)?, offline, Duration::from_secs(3600))
}

/// The job's own header lines (after the service's, [`header`]): notes wanted (what the job says while
/// it waits is printed on stderr as it comes, service::Reply), per-request offline mode
/// (`X-R-Object-Offline: 1`), and this command's settings for its job ([`crate::CALLER_SETTINGS`]).
fn job_header(offline: bool) -> String {
	let mut header = "X-R-Object-Notes: 1".to_string();
	if offline {
		header.push_str("\r\nX-R-Object-Offline: 1");
	}
	for name in crate::CALLER_SETTINGS {
		if let Ok(value) = std::env::var(name) {
			header.push_str(&format!("\r\nX-R-Object-Setting: {name}={}", value.trim()));
		}
	}
	header
}

fn check_body_size(len: usize, limit: usize) -> Result<()> {
	if len > limit {
		return Err(refused(format!(
			"request body is {len} bytes, over the {limit}-byte service limit (pass large playbacks via playbackFile instead of inline)"
		)));
	}
	Ok(())
}

/// The service the state dir records for `build`, its process still running: not asked how it is.
fn recorded_running(state_dir: &Path, build: &str) -> Option<ServiceInfo> {
	read_info(&build_info_path(state_dir, build)).filter(|info| info.build == build && !process_dead(info))
}

/// Sends a job; every way it fails says why. The service the state dir records is sent it unasked
/// ([`UNASKED`]): asking `/health` before every job was a connection more and the service's whole
/// status put together, to learn what the job's own answer says. A service that is leaving says so
/// instead of running a job sent that way; then, and when nothing takes the job there, the service is
/// found or started as before ([`ensure`]).
///
/// Every job names the service it is sent for ([`GENERATION`]: the record's build, process and start).
/// What listens at a recorded port may no longer be that service (it was killed, and the port is
/// another service's now); such a one answers that the job is not its own, before running any of it,
/// and the service is found or started as when nothing answers.
///
/// The service may have exited between the health check and the request, or crashed on it: a request
/// not sent, or one whose connection closed unanswered, is sent again once. One sent and unanswered
/// within `timeout` is not: its job may still run there (a job sent twice was drawn twice, once for
/// nobody).
fn post(state_dir: &Path, route: &str, body: &[u8], offline: bool, timeout: Duration) -> Result<serde_json::Value> {
	check_body_size(body.len(), http::MAX_BODY)?;
	let log = state_dir.join("serve.log");
	let header = job_header(offline);
	let sent_for = |info: &ServiceInfo| format!("{}\r\n{header}\r\n{GENERATION}: {}", self::header(state_dir, info), generation_of(&info.build, info.pid, info.started));
	// how often the job went out and may have reached a service
	let mut attempt = 0;
	if let Some(info) = recorded_running(state_dir, &service_id(&build_id(), false)) {
		let expected = generation_of(&info.build, info.pid, info.started);
		match post_once(info.port, route, &format!("{}\r\n{UNASKED}: 1", sent_for(&info)), Some(&expected), body, timeout, &log) {
			PostAttempt::Ok(value) => return Ok(value),
			// nothing took it there, the service is leaving, or another one answers there: one is found or
			// started
			PostAttempt::Unsent(_) | PostAttempt::Leaving | PostAttempt::Stale(_) => {}
			PostAttempt::Retry(message) => {
				attempt += 1;
				eprintln!("r-object: {message}; sending the job again");
			}
			PostAttempt::Refused(message) => return Err(refused(message)),
			PostAttempt::JobError(error) => return Err(error),
		}
	}
	loop {
		attempt += 1;
		let info = ensure_service(state_dir, offline).map_err(|error| refused(format!("{error:#}")))?;
		let expected = generation_of(&info.build, info.pid, info.started);
		match post_once(info.port, route, &sent_for(&info), Some(&expected), body, timeout, &log) {
			PostAttempt::Ok(value) => return Ok(value),
			PostAttempt::Retry(message) | PostAttempt::Unsent(message) | PostAttempt::Stale(message) if attempt < 2 => eprintln!("r-object: {message}; sending the job again"),
			PostAttempt::Retry(message) | PostAttempt::Unsent(message) | PostAttempt::Stale(message) => return Err(refused(message)),
			// asked for after `/health`, a job is run by a service that is leaving too
			PostAttempt::Leaving => return Err(refused("the render service is leaving")),
			PostAttempt::Refused(message) => return Err(refused(message)),
			PostAttempt::JobError(error) => return Err(error),
		}
	}
}

enum PostAttempt {
	Ok(serde_json::Value),
	/// The connection closed without an answer: the service may have had the job
	Retry(String),
	/// The job did not go out: no connection, or it broke on the way
	Unsent(String),
	/// The service is leaving and did not run the job, which was sent unasked ([`UNASKED`])
	Leaving,
	/// What answered is not the service the job was sent for ([`GENERATION`]), and ran none of it
	Stale(String),
	Refused(String),
	JobError(anyhow::Error),
}

fn post_once(port: u16, route: &str, header: &str, expect_generation: Option<&str>, body: &[u8], timeout: Duration, log: &Path) -> PostAttempt {
	match http::request_hearing_tagged(port, "POST", route, header, body, timeout, &mut |note| eprintln!("r-object: {note}")) {
		Ok((status, answered_generation, response)) => {
			let value: serde_json::Value = match serde_json::from_slice(&response) {
				Ok(value) => value,
				Err(error) => return PostAttempt::Refused(format!("the render service's answer ({status}) is not JSON ({error}): {}", String::from_utf8_lossy(&response))),
			};
			if status != 200 {
				let message = match value.get("error").and_then(|error| error.as_str()).filter(|error| !error.trim().is_empty()) {
					Some(error) => error.to_string(),
					None => format!("the render service answered {status} without saying why: {value} (its log: {})", log.display()),
				};
				if status == 503 && value.get("leaving").and_then(|leaving| leaving.as_bool()) == Some(true) {
					return PostAttempt::Leaving;
				}
				if status == 409 && value.get("stale").and_then(|stale| stale.as_bool()) == Some(true) {
					return PostAttempt::Stale(format!("the render service recorded on port {port} is gone and another answers there ({message})"));
				}
				// the proof is not that service's (a service started since on the record's port, or a token
				// file that changed since it started): none of the job ran there, and the service is found or
				// started as when nothing answers
				if status == 403 && value.get("nonce").is_some() {
					return PostAttempt::Stale(format!("the render service on port {port} refused the job's proof ({message})"));
				}
				// Only real service refusals (payload too large, throttled, unavailable) trigger
				// in-process fallback. HTTP 400 job failures, 500 panics/internal errors, and other
				// non-refusal statuses surface directly with the service's message.
				return match status {
					413 | 429 | 503 => PostAttempt::Refused(format!("HTTP {status}: {message}")),
					400 => PostAttempt::JobError(anyhow!("{message}")),
					_ => PostAttempt::JobError(anyhow!("render service HTTP {status}: {message}")),
				};
			}
			if let Some(expected) = expect_generation
				&& answered_generation.as_deref() != Some(expected)
			{
				return PostAttempt::Stale(format!(
					"the render service recorded on port {port} answered with generation {:?} instead of {expected}",
					answered_generation
				));
			}
			PostAttempt::Ok(value)
		}
		Err(http::Unanswered::NotSent(error)) => PostAttempt::Unsent(format!("could not send the job to the render service on port {port}: {error:#} (its log: {})", log.display())),
		Err(http::Unanswered::Closed(why)) => PostAttempt::Retry(format!("the render service on port {port} closed the connection without an answer ({why}): it exited or crashed (its log: {})", log.display())),
		Err(http::Unanswered::TimedOut) => PostAttempt::JobError(anyhow!(
			"the render service on port {port} gave no answer in {:.0} s; the job may still be running there (its log: {}). `r-object service status` shows its jobs and memory",
			timeout.as_secs_f64(),
			log.display()
		)),
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	/// A job sent to the service reads its relative local paths from the folder it names, made
	/// absolute, else from this working directory, never the service's state dir.
	#[test]
	fn a_job_names_where_its_relative_paths_are_read_from() {
		let here = std::env::current_dir().unwrap();
		assert_eq!(relative_here(None), Some(here.clone()));
		assert_eq!(relative_here(Some(PathBuf::from("project"))), Some(here.join("project")));
		let named = std::env::temp_dir().join("named");
		assert_eq!(relative_here(Some(named.clone())), Some(named));
	}

	#[test]
	fn job_header_carries_offline_only_when_requested() {
		assert!(!job_header(false).contains("X-R-Object-Offline"));
		assert!(job_header(true).contains("X-R-Object-Offline: 1"));
	}

	/// A cargo build's service runs a copy of it, made once a build under `<state dir>/bin` (the next
	/// build writes the executable again); any other executable runs as it is and keeps nothing there.
	/// `R_OBJECT_SERVICE_BINARY` chooses either way.
	#[test]
	fn a_build_is_copied_for_its_service_and_an_installed_executable_runs_as_it_is() {
		let root = std::env::temp_dir().join(format!("r-object-service-binary-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&root);
		let profile = root.join("out").join("release");
		for folder in ["deps", ".fingerprint", "examples"] {
			std::fs::create_dir_all(profile.join(folder)).unwrap();
		}
		let installed = root.join("install");
		std::fs::create_dir_all(&installed).unwrap();
		let built = profile.join("r-object.exe");
		let plain = installed.join("r-object.exe");
		for exe in [&built, &plain] {
			std::fs::write(exe, b"first").unwrap();
		}

		// where cargo leaves an executable, a test's and an example's too, whatever the target folder is called
		assert!(cargo_built(&built));
		assert!(cargo_built(&profile.join("deps").join("service-0123.exe")));
		assert!(cargo_built(&profile.join("examples").join("probe.exe")));
		assert!(!cargo_built(&plain));
		assert!(!cargo_built(&root.join("out").join("r-object.exe")), "the folder above a profile is not one");
		assert_eq!(staging_of(&built, None), Staging::Copy);
		assert_eq!(staging_of(&plain, None), Staging::Direct);
		assert_eq!(staging_of(&built, Some("direct")), Staging::Direct);
		assert_eq!(staging_of(&plain, Some(" copy ")), Staging::Copy);
		assert_eq!(staging_of(&built, Some("")), Staging::Copy, "an unknown setting leaves the choice as it was");
		assert_eq!(staging_of(&plain, Some("1")), Staging::Direct);

		// a copy named by the binary's build, whichever kind of service runs it, made once
		let state = root.join("state");
		let copy = service_binary_staged(&built, &state, "0.1.0-7-1+tuned", Staging::Copy).unwrap();
		assert_eq!(copy, state.join("bin").join("r-object-0.1.0-7-1.exe"));
		assert_eq!(std::fs::read(&copy).unwrap(), b"first");
		std::fs::write(&built, b"second").unwrap();
		assert_eq!(service_binary_staged(&built, &state, "0.1.0-7-1", Staging::Copy).unwrap(), copy);
		assert_eq!(std::fs::read(&copy).unwrap(), b"first", "a build's copy is not made again");
		// another build's copy replaces it, once the one before is no start's any more (here: at once)
		let at_once = StagedKept { binary: Duration::ZERO, temporary: Duration::ZERO };
		let next = service_binary_kept(&built, &state, "0.1.0-7-2", Staging::Copy, at_once).unwrap();
		assert_eq!(std::fs::read(&next).unwrap(), b"second");
		assert!(!copy.exists(), "the copy of a build that no longer runs is removed");

		// the executable itself: no copy, and the copies kept before go
		let direct = service_binary_kept(&plain, &state, "0.1.0-7-3", Staging::Direct, at_once).unwrap();
		assert_eq!(std::fs::canonicalize(&direct).unwrap(), std::fs::canonicalize(&plain).unwrap());
		assert_eq!(std::fs::read_dir(state.join("bin")).unwrap().count(), 0, "nothing stays staged");
		let fresh = root.join("fresh");
		std::fs::create_dir_all(&fresh).unwrap();
		service_binary_staged(&plain, &fresh, "0.1.0-7-3", Staging::Direct).unwrap();
		assert!(!fresh.join("bin").exists(), "an executable run as it is makes no folder for copies");
		let _ = std::fs::remove_dir_all(&root);
	}

	/// Staging a build's copy removes from `<state dir>/bin` only what nothing can be using: never the
	/// temporary file another start's copy is being written to, never a copy just made (its service not
	/// recorded yet), never the copy a recorded service runs.
	#[test]
	fn staging_leaves_what_another_start_may_be_using() {
		let root = std::env::temp_dir().join(format!("r-object-service-staging-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&root);
		let state = root.join("state");
		let bin = state.join("bin");
		std::fs::create_dir_all(&bin).unwrap();
		let exe = root.join("r-object.exe");
		std::fs::write(&exe, b"this build").unwrap();
		// another process's copy under way, another build's copy just made, and a running service's
		let under_way = bin.join("r-object-0.1.0-9-9.exe.4242.0.tmp");
		let just_made = bin.join("r-object-0.1.0-8-8.exe");
		let running = bin.join("r-object-0.1.0-5-5.exe");
		for file in [&under_way, &just_made, &running] {
			std::fs::write(file, b"another start's").unwrap();
		}
		std::fs::create_dir_all(services_dir(&state)).unwrap();
		let started = SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
		let record = ServiceInfo { port: 9, pid: std::process::id(), build: "0.1.0-5-5+tuned".into(), started, source: None, nonce: String::new() };
		std::fs::write(build_info_path(&state, &record.build), serde_json::to_string(&record).unwrap()).unwrap();

		let mine = service_binary_staged(&exe, &state, "0.1.0-7-7", Staging::Copy).unwrap();
		assert_eq!(std::fs::read(&mine).unwrap(), b"this build");
		for file in [&under_way, &just_made, &running] {
			assert!(file.exists(), "{} was removed under another start", file.display());
		}
		let left: Vec<_> = std::fs::read_dir(&bin).unwrap().flatten().map(|entry| entry.file_name().to_string_lossy().to_string()).filter(|name| name.contains("0.1.0-7-7") && name.ends_with(".tmp")).collect();
		assert!(left.is_empty(), "this copy's own temporary stayed: {left:?}");

		// past their keep: the dead copy's temporary and the unrecorded build's copy go, the running
		// service's copy stays
		let at_once = StagedKept { binary: Duration::ZERO, temporary: Duration::ZERO };
		service_binary_kept(&exe, &state, "0.1.0-7-7", Staging::Copy, at_once).unwrap();
		assert!(!under_way.exists() && !just_made.exists(), "what no start uses any more goes");
		assert!(running.exists(), "the copy a recorded service runs stays");
		assert!(mine.exists());
		// a temporary's keep is its own: one past it goes while a copy just made stays
		std::fs::write(&under_way, b"a copy that died").unwrap();
		std::fs::write(&just_made, b"another start's").unwrap();
		service_binary_kept(&exe, &state, "0.1.0-7-7", Staging::Copy, StagedKept { binary: Duration::from_secs(3600), temporary: Duration::ZERO }).unwrap();
		assert!(!under_way.exists() && just_made.exists());
		let _ = std::fs::remove_dir_all(&root);
	}

	/// A record that outlived its service names a port another service may have taken: the job says
	/// which service it is for, an answer that it is another's is told from a refusal, and what answers
	/// `/health` there under another build or process is not the record's service.
	#[test]
	fn a_job_names_its_service_and_another_s_answer_is_stale() {
		// the job carries the record's build, process and start, beside the mark of a job sent unasked
		let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
		let port = listener.local_addr().unwrap().port();
		let server = std::thread::spawn(move || {
			let (stream, _) = listener.accept().unwrap();
			let request = http::read_request(&stream).unwrap();
			let header = request.header(GENERATION).map(|value| format!("{GENERATION}: {value}"));
			let _ = http::write_response_with_header(&stream, 200, "application/json", header.as_deref(), br#"{"ok":true}"#);
			(request.header(GENERATION).map(str::to_string), request.header(UNASKED).map(str::to_string))
		});
		let state = recorded_on("generation", port);
		let build = service_id(&build_id(), false);
		let info = read_info(&build_info_path(&state, &build)).unwrap();
		post(&state, "/render", b"{}", false, Duration::from_secs(10)).unwrap();
		assert_eq!(server.join().unwrap(), (Some(generation_of(&build, std::process::id(), info.started)), Some("1".to_string())));
		let _ = std::fs::remove_dir_all(&state);

		// another service's answer: stale, neither a refusal (no drawing in this process for it) nor the job's error
		let (port, server) = fake_service(1, |_| (409, r#"{"error":"the job was sent for the render service a, and this one is b","stale":true}"#));
		assert!(matches!(post_once(port, "/render", "X-R-Object: 1", None, b"{}", Duration::from_secs(5), Path::new("serve.log")), PostAttempt::Stale(message) if message.contains("another answers there")));
		server.join().unwrap();
		// a 409 that is not about that is the job's error, as before
		let (port, server) = fake_service(1, |_| (409, r#"{"error":"conflict"}"#));
		assert!(matches!(post_once(port, "/render", "X-R-Object: 1", None, b"{}", Duration::from_secs(5), Path::new("serve.log")), PostAttempt::JobError(_)));
		server.join().unwrap();
		// a 200 JSON answer without the expected X-R-Object-Generation (e.g. an unrelated server on a recycled port) is stale
		let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
		let port = listener.local_addr().unwrap().port();
		let server = std::thread::spawn(move || {
			let (stream, _) = listener.accept().unwrap();
			let _ = http::read_request(&stream);
			let _ = http::write_response_and_close(&stream, 200, "application/json", br#"{"ok":true}"#);
			let (stream, _) = listener.accept().unwrap();
			let _ = http::read_request(&stream);
			let _ = http::write_response_with_header(&stream, 200, "application/json", Some("X-R-Object-Generation: wrong"), br#"{"ok":true}"#);
		});
		assert!(matches!(post_once(port, "/render", "X-R-Object: 1", Some("expected-gen"), b"{}", Duration::from_secs(5), Path::new("serve.log")), PostAttempt::Stale(_)));
		assert!(matches!(post_once(port, "/render", "X-R-Object: 1", Some("expected-gen"), b"{}", Duration::from_secs(5), Path::new("serve.log")), PostAttempt::Stale(_)));
		server.join().unwrap();

		// who answers at the recorded port: the record's build and process, or a service that names neither
		let record = ServiceInfo { port: 1, pid: 77, build: "0.1.0-1-1".into(), started: 5, source: None, nonce: String::new() };
		assert!(answers_as(&serde_json::json!({ "build": "0.1.0-1-1", "pid": 77 }), &record));
		assert!(answers_as(&serde_json::json!({ "shuttingDown": false }), &record), "an answer that names no service is taken as before");
		assert!(!answers_as(&serde_json::json!({ "build": "0.1.0-1-2", "pid": 77 }), &record), "another build's service");
		assert!(!answers_as(&serde_json::json!({ "build": "0.1.0-1-1", "pid": 78 }), &record), "another process's service");
		let (port, server) = fake_service(2, |_| (200, r#"{"build":"0.1.0-1-1","pid":78,"shuttingDown":false}"#));
		assert!(!ready(Path::new("unused"), &ServiceInfo { port, ..record.clone() }, "0.1.0-1-1"), "another process answers at the record's port");
		assert!(ready(Path::new("unused"), &ServiceInfo { port, pid: 78, ..record.clone() }, "0.1.0-1-1"));
		server.join().unwrap();

		// a waiter at another's start believes a record no older than that start's lock
		let folder = std::env::temp_dir().join(format!("r-object-started-under-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&folder);
		std::fs::create_dir_all(&folder).unwrap();
		let lock = folder.join("build.lock");
		std::fs::write(&lock, b"").unwrap();
		let now = SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
		assert!(started_under(&ServiceInfo { started: now, ..record.clone() }, &lock), "the start's own record");
		assert!(!started_under(&ServiceInfo { started: now - 30, ..record.clone() }, &lock), "a record left by a service before it");
		assert!(!started_under(&ServiceInfo { started: now, ..record.clone() }, &folder.join("gone.lock")), "no lock: the record is asked");
		let _ = std::fs::remove_dir_all(&folder);
	}

	/// Where Windows' calls are not: a process that ended is told from one that runs by its id.
	#[cfg(unix)]
	#[test]
	fn a_recorded_process_that_ended_is_dead() {
		let record = |pid: u32| ServiceInfo { port: 1, pid, build: "0.1.0-1-1".into(), started: 1, source: None, nonce: String::new() };
		assert!(!process_dead(&record(std::process::id())), "this process runs");
		let mut child = std::process::Command::new("true").spawn().unwrap();
		let pid = child.id();
		child.wait().unwrap();
		assert!(process_dead(&record(pid)), "a process that ended and was waited for");
		assert!(process_dead(&record(0)), "no service has the id 0");
	}

	#[cfg(windows)]
	#[test]
	fn stale_dead_pid_records_are_pruned_and_live_records_stay() {
		let state = std::env::temp_dir().join(format!("r-object-prune-records-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&state);
		let dir = services_dir(&state);
		std::fs::create_dir_all(&dir).unwrap();
		let now = SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
		let write = |name: &str, value: serde_json::Value| {
			std::fs::write(dir.join(format!("{name}.json")), value.to_string()).unwrap();
		};
		// Dead PID (including an old-format record without `source` and a legacy `+offline` record).
		write("old-no-source", serde_json::json!({ "port": 1, "pid": 999996, "build": "0.1.0-1-1", "started": now }));
		write("dead-offline", serde_json::json!({ "port": 2, "pid": 999992, "build": "0.1.0-1-2+offline", "started": now, "source": "C:/old/r-object.exe" }));
		// PID reuse: current live PID, but the record claims it started long before this process was created.
		write("reused-pid", serde_json::json!({ "port": 3, "pid": std::process::id(), "build": "0.1.0-1-3", "started": 1 }));
		// Live record: current process PID with current timestamp must stay.
		write("live", serde_json::json!({ "port": 4, "pid": std::process::id(), "build": "0.1.0-1-4", "started": now }));

		let kept = recorded(&state);
		assert_eq!(kept.len(), 1, "only the live record should remain: {kept:?}");
		assert_eq!(kept[0].build, "0.1.0-1-4");
		assert!(!dir.join("old-no-source.json").exists());
		assert!(!dir.join("dead-offline.json").exists());
		assert!(!dir.join("reused-pid.json").exists());
		assert!(dir.join("live.json").exists());
		let _ = std::fs::remove_dir_all(&state);
	}

	#[test]
	fn prune_if_same_preserves_record_replaced_by_newer_service() {
		let state = std::env::temp_dir().join(format!("r-object-prune-race-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&state);
		let dir = services_dir(&state);
		std::fs::create_dir_all(&dir).unwrap();
		let path = dir.join("0.1.0-1-1.json");
		let stale = ServiceInfo { port: 10001, pid: 999996, build: "0.1.0-1-1".into(), started: 100, source: None, nonce: String::new() };
		std::fs::write(&path, serde_json::to_string(&stale).unwrap()).unwrap();
		// A freshly started service replaces the record at the same path before the stale reader unlinks.
		let fresh = ServiceInfo { port: 10002, pid: std::process::id(), build: "0.1.0-1-1".into(), started: 200, source: None, nonce: String::new() };
		std::fs::write(&path, serde_json::to_string(&fresh).unwrap()).unwrap();
		assert!(!prune_if_same(&path, &stale), "must not delete a record replaced by a newer service");
		assert_eq!(read_info(&path).map(|info| (info.pid, info.port)), Some((fresh.pid, fresh.port)));
		// Same PID with a newer `started` timestamp is also a different service instance.
		let newer_start = ServiceInfo { started: 201, ..fresh.clone() };
		std::fs::write(&path, serde_json::to_string(&newer_start).unwrap()).unwrap();
		assert!(!prune_if_same(&path, &fresh), "must not delete a record with a newer started timestamp");
		assert!(path.exists());
		// When the record still matches the stale snapshot, pruning removes it.
		let unchanged = dir.join("0.1.0-1-2.json");
		std::fs::write(&unchanged, serde_json::to_string(&stale).unwrap()).unwrap();
		assert!(prune_if_same(&unchanged, &stale), "matching stale record should be pruned");
		assert!(!unchanged.exists());
		let _ = std::fs::remove_dir_all(&state);
	}

	/// A fake service on a port of its own: each request it gets is noted (its first line and whether
	/// it came unasked) and answered by `answer` (a status and a JSON body), `count` of them.
	fn fake_service(count: usize, answer: impl Fn(&http::Request) -> (u16, &'static str) + Send + 'static) -> (u16, std::thread::JoinHandle<Vec<(String, bool)>>) {
		let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
		let port = listener.local_addr().unwrap().port();
		let server = std::thread::spawn(move || {
			let mut seen = Vec::new();
			for _ in 0..count {
				let (stream, _) = listener.accept().unwrap();
				let request = http::read_request(&stream).unwrap();
				seen.push((format!("{} {}", request.method, request.path), request.header(UNASKED) == Some("1")));
				let (status, body) = answer(&request);
				let header = request.header(GENERATION).map(|value| format!("{GENERATION}: {value}"));
				let _ = http::write_response_with_header(&stream, status, "application/json", header.as_deref(), body.as_bytes());
			}
			seen
		});
		(port, server)
	}

	/// A state dir whose record names a service of this build on `port`, run by this process.
	fn recorded_on(name: &str, port: u16) -> PathBuf {
		let state = std::env::temp_dir().join(format!("r-object-{name}-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&state);
		let build = service_id(&build_id(), false);
		let record = build_info_path(&state, &build);
		std::fs::create_dir_all(record.parent().unwrap()).unwrap();
		let started = SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
		std::fs::write(&record, serde_json::to_string(&ServiceInfo { port, pid: std::process::id(), build, started, source: None, nonce: String::new() }).unwrap()).unwrap();
		state
	}

	/// The recorded service is sent a job without being asked how it is: one request, the job's.
	#[test]
	fn a_job_goes_to_the_recorded_service_unasked() {
		let (port, server) = fake_service(1, |_| (200, r#"{"ok":true}"#));
		let state = recorded_on("unasked", port);
		let answer = post(&state, "/render", b"{}", false, Duration::from_secs(10)).unwrap();
		assert_eq!(answer, serde_json::json!({ "ok": true }));
		assert_eq!(server.join().unwrap(), [("POST /render".to_string(), true)], "the job alone, marked as sent unasked");
		let _ = std::fs::remove_dir_all(&state);
	}

	/// A service that checks proofs as the render service does: `nonce` is its own, and a request without
	/// the proof made from the state dir's token for its port and nonce is refused with 403 and the nonce.
	/// Each request's proof (or none) is noted.
	fn proving_service(state: &Path, count: usize, nonce: &'static str) -> (u16, std::thread::JoinHandle<Vec<Option<String>>>) {
		let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
		let port = listener.local_addr().unwrap().port();
		let expected = token::proof(&token::ensure(&services_dir(state)).unwrap(), port, nonce);
		let server = std::thread::spawn(move || {
			let mut seen = Vec::new();
			for _ in 0..count {
				let (stream, _) = listener.accept().unwrap();
				let request = http::read_request(&stream).unwrap();
				let proof = request.header(token::HEADER).map(str::to_string);
				let header = request.header(GENERATION).map(|value| format!("{GENERATION}: {value}"));
				let (status, body) = if proof.as_deref().is_some_and(|proof| token::same(proof, &expected)) {
					(200, r#"{"ok":true}"#.to_string())
				} else {
					(403, serde_json::json!({ "error": "the X-R-Object-Token header is not this render service's", "nonce": nonce }).to_string())
				};
				let _ = http::write_response_with_header(&stream, status, "application/json", header.as_deref(), body.as_bytes());
				seen.push(proof);
			}
			seen
		});
		(port, server)
	}

	/// A job carries the proof made for the service its record names, from the state dir's token: the
	/// token itself is never sent, and the proof is good for that service alone.
	#[test]
	fn a_job_carries_the_proof_made_for_its_record() {
		let state = std::env::temp_dir().join(format!("r-object-proof-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&state);
		let (port, server) = proving_service(&state, 1, "n1");
		let build = service_id(&build_id(), false);
		let started = SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
		let info = ServiceInfo { port, pid: std::process::id(), build: build.clone(), started, source: None, nonce: "n1".into() };
		std::fs::write(build_info_path(&state, &build), serde_json::to_string(&info).unwrap()).unwrap();
		assert_eq!(post(&state, "/render", b"{}", false, Duration::from_secs(10)).unwrap(), serde_json::json!({ "ok": true }));
		let secret = token::read(&services_dir(&state)).unwrap();
		let seen = server.join().unwrap();
		assert_eq!(seen, [Some(token::proof(&secret, port, "n1"))]);
		assert!(!seen[0].as_deref().unwrap().contains(&secret));
		let _ = std::fs::remove_dir_all(&state);
	}

	/// A record left by a killed service names a port another service listens at now: the proof made for
	/// the record is refused there before any of the job runs, which the client takes as a stale record
	/// (it then finds or starts its own service). A record from before tokens (no nonce) is sent no
	/// proof, and a service that checks proofs refuses it.
	#[test]
	fn a_stale_records_proof_is_refused_and_taken_as_stale() {
		let state = std::env::temp_dir().join(format!("r-object-proof-stale-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&state);
		let (port, server) = proving_service(&state, 3, "fresh");
		let stale = ServiceInfo { port, pid: 1, build: "0.1.0-1-1".into(), started: 1, source: None, nonce: "stale".into() };
		let log = Path::new("serve.log");
		assert!(matches!(post_once(port, "/render", &header(&state, &stale), None, b"{}", Duration::from_secs(5), log), PostAttempt::Stale(message) if message.contains("refused the job's proof")));
		let old = ServiceInfo { nonce: String::new(), ..stale.clone() };
		assert_eq!(header(&state, &old), "X-R-Object: 1", "no proof for a service from before tokens");
		assert!(matches!(post_once(port, "/render", &header(&state, &old), None, b"{}", Duration::from_secs(5), log), PostAttempt::Stale(_)));
		let fresh = ServiceInfo { nonce: "fresh".into(), ..stale };
		assert!(matches!(post_once(port, "/render", &header(&state, &fresh), None, b"{}", Duration::from_secs(5), log), PostAttempt::Ok(_)));
		let seen = server.join().unwrap();
		assert_eq!(seen.iter().map(Option::is_some).collect::<Vec<_>>(), [true, false, true]);
		let _ = std::fs::remove_dir_all(&state);
	}

	/// A service that is leaving says so to a job sent unasked: the client then asks how the recorded
	/// service is, as it did before every job, and sends the job as one asked for.
	#[test]
	fn a_job_refused_by_a_leaving_service_is_sent_as_before() {
		let (port, server) = fake_service(3, |request| match (request.path.as_str(), request.header(UNASKED)) {
			("/health", _) => (200, r#"{"shuttingDown":false}"#),
			(_, Some("1")) => (503, r#"{"error":"the render service is leaving","leaving":true}"#),
			_ => (200, r#"{"ok":true}"#),
		});
		let state = recorded_on("leaving", port);
		let answer = post(&state, "/video", b"{}", false, Duration::from_secs(10)).unwrap();
		assert_eq!(answer, serde_json::json!({ "ok": true }));
		assert_eq!(server.join().unwrap(), [("POST /video".to_string(), true), ("GET /health".to_string(), false), ("POST /video".to_string(), false)]);
		let _ = std::fs::remove_dir_all(&state);

		// what a single send makes of the answers
		let (port, server) = fake_service(1, |_| (503, r#"{"error":"the render service is leaving","leaving":true}"#));
		assert!(matches!(post_once(port, "/render", "X-R-Object: 1", None, b"{}", Duration::from_secs(5), Path::new("serve.log")), PostAttempt::Leaving));
		server.join().unwrap();
		// nothing listens there any more: not sent
		assert!(matches!(post_once(port, "/render", "X-R-Object: 1", None, b"{}", Duration::from_secs(5), Path::new("serve.log")), PostAttempt::Unsent(_)));
	}

	/// A start is heard to be up through its event the moment the service sets it, by the process that
	/// started it and by one that waits at its lock.
	#[cfg(windows)]
	#[test]
	fn a_start_is_heard_to_be_up() {
		let state = std::env::temp_dir().join(format!("r-object-ready-{}", std::process::id()));
		let name = ready_name(&state, "0.1.0-1-1");
		assert!(name.starts_with(READY_PREFIX) && name != ready_name(&state, "0.1.0-1-1"), "a name for each start: {name}");
		let event = ready::Event::named(&name).unwrap();
		assert!(!event.wait(None, Duration::from_millis(30)), "not set until the service is up");
		// one waiting at the lock the starter named the event in
		let _ = std::fs::remove_dir_all(&state);
		std::fs::create_dir_all(&state).unwrap();
		let lock = state.join("build.lock");
		std::fs::write(&lock, &name).unwrap();
		let waiter = std::thread::spawn({
			let lock = lock.clone();
			move || {
				let mut other = OtherStart::default();
				let started = Instant::now();
				while !other.up && started.elapsed() < Duration::from_secs(20) {
					other.wait(&lock, Duration::from_secs(5));
				}
				(other.up, started.elapsed())
			}
		});
		std::thread::sleep(Duration::from_millis(150));
		// the service's side: the event it was named, set
		ready::Event::named(&name).unwrap().set();
		assert!(event.wait(None, Duration::from_secs(5)));
		let (up, waited) = waiter.join().unwrap();
		assert!(up && waited < Duration::from_secs(4), "heard as it was set, not at the next look: {waited:?}");
		// a lock that names no event is waited at for the look's time
		std::fs::write(&lock, b"").unwrap();
		let mut other = OtherStart::default();
		let started = Instant::now();
		other.wait(&lock, Duration::from_millis(60));
		assert!(!other.up && started.elapsed() >= Duration::from_millis(50));
		let _ = std::fs::remove_dir_all(&state);
	}

	/// Only real refusals (413, 429, 503, non-JSON) classify as `Refused` for in-process fallback;
	/// HTTP 500 panics/internal errors, 400 job failures, and 403/404 surface directly as `JobError`.
	#[test]
	fn service_refusal_is_distinguished_from_job_error() {
		let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
		let port = listener.local_addr().unwrap().port();
		let server = std::thread::spawn(move || {
			let replies: [(u16, &[u8]); 6] = [
				(500, br#"{"error":"the render panicked"}"#),
				(403, br#"{"error":"forbidden"}"#),
				(400, br#"{"error":"no such file"}"#),
				(413, br#"{"error":"payload too large"}"#),
				(429, br#"{"error":"busy"}"#),
				(503, b"not json"),
			];
			for (status, body) in replies {
				let (stream, _) = listener.accept().unwrap();
				let _ = http::read_request(&stream);
				let _ = http::write_response_and_close(&stream, status, "application/json", body);
			}
		});
		let log = PathBuf::from("serve.log");
		let header = "X-R-Object: 1";
		assert!(matches!(post_once(port, "/render", header, None, b"{}", Duration::from_secs(5), &log), PostAttempt::JobError(err) if !is_refused(&err) && err.to_string().contains("HTTP 500") && err.to_string().contains("the render panicked")));
		assert!(matches!(post_once(port, "/render", header, None, b"{}", Duration::from_secs(5), &log), PostAttempt::JobError(err) if !is_refused(&err) && err.to_string().contains("HTTP 403")));
		assert!(matches!(post_once(port, "/render", header, None, b"{}", Duration::from_secs(5), &log), PostAttempt::JobError(err) if !is_refused(&err) && err.to_string().contains("no such file")));
		assert!(matches!(post_once(port, "/render", header, None, b"{}", Duration::from_secs(5), &log), PostAttempt::Refused(msg) if msg.contains("HTTP 413")));
		assert!(matches!(post_once(port, "/render", header, None, b"{}", Duration::from_secs(5), &log), PostAttempt::Refused(msg) if msg.contains("HTTP 429")));
		assert!(matches!(post_once(port, "/render", header, None, b"{}", Duration::from_secs(5), &log), PostAttempt::Refused(msg) if msg.contains("not JSON")));
		server.join().unwrap();

		// Pre-flight body size check refuses over-limit bodies before opening a socket.
		assert!(check_body_size(1024, 1024).is_ok());
		let err = check_body_size(http::MAX_BODY + 1, http::MAX_BODY).unwrap_err();
		assert!(is_refused(&err), "over-limit pre-flight must classify as refused: {err:#}");
		assert!(err.to_string().contains("playbackFile"), "pre-flight error should name playbackFile: {err:#}");
	}
}
