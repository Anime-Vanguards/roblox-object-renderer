//! The render service: one warm process per state dir that keeps the GPU device, pipelines,
//! meshes, textures and parsed models loaded while jobs come, and runs many callers' render jobs at
//! once. Quiet `R_OBJECT_QUIET_RELEASE` s (default 10 s), it hands over to a dormant copy of itself,
//! which holds the GPU's instance and adapter but no device, and makes the device again for the
//! next job ([`State::go_dormant`]).
//!
//! `r-object serve` listens on 127.0.0.1 (a port the OS assigns) and records it in
//! `<state dir>/services/<build>.json` and, as the latest service, `<state dir>/service.json`;
//! [`client`] finds the service of its own build, starts it when missing, and sends jobs. Builds
//! sharing a state dir (several checkouts) keep a service each; a rebuild of the same checkout
//! replaces its predecessor's. Requests need an `X-R-Object: 1` header, a local Host and an `X-R-Object-Token`
//! made for the service from this account's token ([`token`]), all told from the request's head.
//!
//! - `GET /health`: version, pid, uptime, job counters, cache sizes
//! - `POST /render`: a [`Job`](crate::job::Job) → its [`JobResult`](crate::job::JobResult)
//! - `POST /video`: a [`VideoJob`](crate::video::VideoJob) → its [`VideoResult`](crate::video::VideoResult)
//! - `POST /batch`: `{"jobs": [Job, ...]}` → `{"results": [JobResult or {"error": ...}, ...]}`,
//!   run side by side as far as the service's job limit has room ([`side_by_side`])
//! - `POST /shutdown`: exits once running jobs finish
//!
//! Jobs run side by side, so many at once ([`job_threads`]; the rest wait their turn): each draw (a
//! still's group of views, a clip's frame) starts once the GPU has the memory its targets add free
//! ([`crate::budget::GpuGate`]), and the hot path takes no lock another render holds (the renderer is
//! read-shared, [`State::awake`]). What asks about the service itself (`/health`, `/shutdown`, `/warm`)
//! is answered on a thread of its own, never behind a job. Connections past what may wait
//! ([`job_queue`], [`CONTROL_QUEUE`]) are refused, not kept.

pub mod client;
pub mod http;
pub mod token;
mod warm;

use std::collections::VecDeque;
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};

use crate::job::{self, Job, SceneCache};
use crate::output;
use crate::render::Renderer;
use crate::render::gpu::{Gpu, GpuAdapter};

/// The header of a job its client sent without asking `/health` first (the service a state dir records
/// is sent its jobs unasked, `client::post`). A service that is leaving does not run such a job: it
/// answers 503 with `"leaving": true`, and the client finds or starts the service that stays. A job
/// sent after `/health` (another program's) it runs to its end, as before.
pub(crate) const UNASKED: &str = "X-R-Object-Unasked";

/// The header of a job naming the service its client means to send it to ([`generation_of`]): the
/// build, process and start a state dir's record gave it. A service that is not that one answers 409
/// with `"stale": true` before it runs anything of the job, and the client finds or starts the
/// service of its build. A record outlives its service when the process is killed, and its port is the
/// next listener's: another build's service, or another state dir's, then drew the job with its own
/// rules and caches.
pub(crate) const GENERATION: &str = "X-R-Object-Generation";

/// What [`GENERATION`] carries for the service a record names.
pub(crate) fn generation_of(build: &str, pid: u32, started: u64) -> String {
	format!("{build}/{pid}/{started}")
}

/// When this process's service started, as its records say (seconds since 1970).
fn started_at() -> u64 {
	static STARTED: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
	*STARTED.get_or_init(unix_now)
}

/// What `service.json` records about a running service.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceInfo {
	pub port: u16,
	pub pid: u32,
	/// The binary the service runs (see [`build_id`]); clients built differently replace it.
	pub build: String,
	pub started: u64,
	/// The executable the starting client ran (the service runs a copy): a newer build of the same
	/// executable replaces this service.
	#[serde(default)]
	pub source: Option<String>,
	/// What a request's [`token::proof`] is made for, with the port (none in the record of a service
	/// from before tokens).
	#[serde(default)]
	pub nonce: String,
}

/// The latest service started for this state dir (for HTTP clients that just want a port).
pub fn info_path(state_dir: &Path) -> PathBuf {
	state_dir.join("service.json")
}

/// The services of every build, one record each.
pub fn services_dir(state_dir: &Path) -> PathBuf {
	state_dir.join("services")
}

pub fn build_info_path(state_dir: &Path, build: &str) -> PathBuf {
	services_dir(state_dir).join(format!("{build}.json"))
}

/// Identifies the running binary: version, size and modification time of the executable.
pub fn build_id() -> String {
	let exe = std::env::current_exe().ok();
	let meta = exe.as_ref().and_then(|exe| std::fs::metadata(exe).ok());
	let modified = meta.as_ref().and_then(|meta| meta.modified().ok()).and_then(|time| time.duration_since(UNIX_EPOCH).ok()).map(|time| time.as_millis()).unwrap_or(0);
	format!("{}-{}-{}", env!("CARGO_PKG_VERSION"), meta.map(|meta| meta.len()).unwrap_or(0), modified)
}

/// What a service is: its binary and the environment settings its pictures and counts depend on.
/// Online and `--offline` clients of the same build share one service; offline requests pass
/// `X-R-Object-Offline: 1` and run on an offline handle sharing the GPU device, pipelines and caches.
pub fn service_id(build: &str, offline: bool) -> String {
	id_of(build, offline, std::env::vars())
}

/// The binary of a [`service_id`].
pub fn build_of(id: &str) -> &str {
	id.split('+').next().unwrap_or(id)
}

/// If `build` carries a legacy `+offline` tag (e.g. spawned as a successor by a pre-unification
/// `--offline` service after a rebuild), returns the unified service build id without that tag.
fn unified_build_for_legacy_offline(build: &str) -> Option<String> {
	let mut parts = build.split('+');
	let base = parts.next()?;
	let mut had_offline = false;
	let mut kept = vec![base];
	for part in parts {
		if part == "offline" {
			had_offline = true;
		} else {
			kept.push(part);
		}
	}
	had_offline.then(|| kept.join("+"))
}

/// Whether `build` is a legacy `+offline` service whose unified service is already live and ready.
fn legacy_offline_superseded(state_dir: &Path, build: &str) -> bool {
	let Some(unified) = unified_build_for_legacy_offline(build) else {
		return false;
	};
	client::is_live_ready(state_dir, &unified)
}

fn id_of(build: &str, _offline: bool, environment: impl Iterator<Item = (String, String)>) -> String {
	let mut id = build.to_string();
	let mut settings: Vec<(String, String)> = environment.filter(|(name, _)| changes_output(name)).collect();
	if !settings.is_empty() {
		settings.sort();
		let hash = settings.iter().flat_map(|(name, value)| name.bytes().chain([b'=']).chain(value.bytes()).chain([0])).fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| (hash ^ byte as u64).wrapping_mul(0x100_0000_01b3));
		id.push_str(&format!("+{hash:016x}"));
	}
	id
}

/// The settings that change what a service draws or counts. Those for the command alone (where it finds
/// things, how long a service lasts, what it logs) leave a service shareable; a job's own go with the job
/// ([`crate::CALLER_SETTINGS`], `R_OBJECT_PARTICLE_SALT`).
fn changes_output(name: &str) -> bool {
	const NAMES: [&str; 14] = ["R_OBJECT_BACKEND", "R_OBJECT_CALIBRATE_SOURCE", "R_OBJECT_CLIP_GEOMETRY", "R_OBJECT_FRAME_REUSE", "R_OBJECT_GPU_ROOM_PERCENT", "R_OBJECT_MAIN_DEPTH", "R_OBJECT_MESH_LODS", "R_OBJECT_ORGANIC_OFFSETS", "R_OBJECT_RESIDENCY", "R_OBJECT_SCENE_REUSE", "R_OBJECT_TRANSCODES", "R_OBJECT_TRANSCODE_VERSION", "R_OBJECT_VIDEO_ENCODER", "R_OBJECT_VIDEO_X264"];
	NAMES.contains(&name) || (name != "R_OBJECT_NO_SERVICE" && ["R_OBJECT_TUNE_", "R_OBJECT_NO_", "R_OBJECT_AO_", "R_OBJECT_COST_"].iter().any(|prefix| name.starts_with(prefix)))
}

pub struct ServeOptions {
	pub state_dir: PathBuf,
	/// The build the service reports (the client's, when it runs from a copy of the binary).
	pub build: Option<String>,
	/// The executable of the client that started this copy (see [`ServiceInfo::source`]).
	pub source: Option<String>,
	/// Exit after this long without requests.
	pub idle: Duration,
	pub offline: bool,
	/// Start without a GPU device, made for the first job (the copy a quiet service hands over to)
	pub dormant: bool,
}

struct State {
	/// Itself, for the device-lost callback of each device it makes
	me: std::sync::Weak<State>,
	/// The GPU's instance and adapter, kept while dormant: the next device skips the Vulkan loader's
	/// and the driver's start
	adapter: GpuAdapter,
	adapter_info: wgpu::AdapterInfo,
	assets: r_object_assets::Assets,
	/// The renderer and its device while awake, none while dormant ([`State::awake`]): read by every job
	/// at once, written only as a wake ends or the service goes dormant
	awake: RwLock<Option<Arc<Awake>>>,
	/// Held while a wake makes the device (one at a time; jobs coming meanwhile wait for that one)
	waking: Mutex<()>,
	/// Devices made (the first included), the last one's milliseconds, and when it was made
	wakes: AtomicU64,
	wake_ms: AtomicU64,
	last_wake: Mutex<Instant>,
	scenes: SceneCache,
	/// The draws admitted within the GPU's free memory
	gpu: crate::budget::GpuGate,
	started: Instant,
	last_activity: Mutex<Instant>,
	/// When the last job ended (requests that run no job, `/health`, leave it)
	last_job: Mutex<Instant>,
	running: AtomicU64,
	done: AtomicU64,
	failed: AtomicU64,
	shutting_down: AtomicBool,
	build: String,
	/// A warm-up burst runs (`POST /warm`, [`warm::burst`]): one at a time
	warming: AtomicBool,
	/// What a dormant copy of this service is started with ([`State::go_dormant`])
	state_dir: PathBuf,
	offline: bool,
	source: Option<String>,
	idle: Duration,
	/// A dormant copy took over: this one exits once its last request is a moment past
	handed_over: AtomicBool,
	/// What a request's proof is made for, with the port ([`token`]), and the proof expected
	nonce: String,
	proof: String,
}

/// What lives on one device: dropped whole when the service goes dormant.
struct Awake {
	renderer: Renderer,
	/// Shares the GPU device, pipelines and every GPU/disk/memory cache with `renderer`, with network
	/// access forbidden for `X-R-Object-Offline: 1` requests.
	offline: Renderer,
	warmer: std::sync::OnceLock<warm::Warmer>,
}

impl State {
	/// The renderer, its device made again on the kept adapter when the service is dormant (the first
	/// job's waits for it; jobs arriving meanwhile wait for the same one). Awake, a read that every job
	/// shares; a wake holds `waking`, never the renderer's lock, while it makes the device.
	fn awake(&self) -> Result<Arc<Awake>> {
		if let Some(awake) = self.awake.read().as_ref() {
			return Ok(awake.clone());
		}
		let _waking = self.waking.lock();
		if let Some(awake) = self.awake.read().as_ref() {
			return Ok(awake.clone());
		}
		let start = Instant::now();
		let gpu = Arc::new(Gpu::on_adapter(&self.adapter)?);
		let device_ms = start.elapsed().as_secs_f64() * 1000.0;
		let renderer = Renderer::new(gpu, self.assets.clone())?;
		let offline = renderer.with_assets(self.assets.with_offline(true));
		let total_ms = start.elapsed().as_secs_f64() * 1000.0;
		eprintln!("r-object: GPU device and renderer made in {total_ms:.0} ms (device {device_ms:.0}, renderer {:.0} ms)", total_ms - device_ms);
		// a lost device (a GPU driver reset) fails every later render: finish the running jobs and exit,
		// so the next request starts a fresh service
		let lost = self.me.clone();
		renderer.gpu.device.set_device_lost_callback(move |reason, message| {
			eprintln!("r-object: the GPU device was lost ({reason:?}: {message}); exiting once the running jobs end");
			if let Some(state) = lost.upgrade() {
				state.shutting_down.store(true, Ordering::SeqCst);
			}
		});
		let made = Arc::new(Awake { renderer, offline, warmer: std::sync::OnceLock::new() });
		*self.awake.write() = Some(made.clone());
		self.wakes.fetch_add(1, Ordering::SeqCst);
		self.wake_ms.store(start.elapsed().as_millis() as u64, Ordering::SeqCst);
		*self.last_wake.lock() = Instant::now();
		Ok(made)
	}

	/// The renderer if awake, without waking it.
	fn awake_now(&self) -> Option<Arc<Awake>> {
		self.awake.read().clone()
	}

	/// Awake, no job running, and neither a job nor a wake (a warm-up's) for `quiet`.
	fn quiet(&self, awake: &Option<Arc<Awake>>, quiet: Duration) -> bool {
		awake.is_some() && self.running.load(Ordering::SeqCst) == 0 && self.last_job.lock().elapsed() >= quiet && self.last_wake.lock().elapsed() >= quiet
	}

	/// Goes dormant once quiet for `quiet` ([`State::quiet`]): hands over to a dormant copy of itself
	/// and exits, else drops its renderer itself ([`State::sleep`]). A process gives everything back
	/// when it ends; one that only drops its device kept 130-200 MB of commit (mimalloc's pages of
	/// threads gone, freed and never purged; 13 MB of it live), a fresh dormant copy holds ~30 MB.
	/// Returns what it did, for the log.
	fn go_dormant(&self, quiet: Duration) -> Option<String> {
		self.go_dormant_with(quiet, std::env::var("R_OBJECT_SERVICE_HANDOVER").map_or(true, |value| value != "0"))
	}

	fn go_dormant_with(&self, quiet: Duration, handover: bool) -> Option<String> {
		if !self.quiet(&self.awake.read(), quiet) || self.handed_over.load(Ordering::SeqCst) || self.shutting_down.load(Ordering::SeqCst) {
			return None;
		}
		let left = self.idle.saturating_sub(self.last_job.lock().elapsed());
		if handover && !left.is_zero() {
			match client::start_dormant(&self.state_dir, self.offline, &self.build, self.source.clone(), left) {
				Ok(port) => {
					// its records name the copy: new clients go there, this one's last jobs finish here
					self.handed_over.store(true, Ordering::SeqCst);
					self.shutting_down.store(true, Ordering::SeqCst);
					return Some(format!("handed over to a dormant copy on port {port}"));
				}
				Err(error) => eprintln!("r-object: starting a dormant copy: {error:#}; dropping the device here instead"),
			}
		}
		let before = crate::process_commit().unwrap_or(0) >> 20;
		self.sleep(quiet).then(|| format!("dormant, the GPU device and every cache on it let go of ({before} -> {} MB)", crate::process_commit().unwrap_or(0) >> 20))
	}

	/// Goes dormant in this process once quiet for `quiet` ([`State::quiet`]): drops the renderer, its
	/// device and every cache on them, the parsed scenes and the downloads held in memory. The process,
	/// the GPU's instance and adapter and the disk caches stay. Returns whether it went dormant now.
	fn sleep(&self, quiet: Duration) -> bool {
		// no wake making a device meanwhile, and no job taking the renderer: a fresh one is never dropped,
		// and a job counted running before it reads the renderer finds it here or wakes it again
		let waking = self.waking.lock();
		let mut awake = self.awake.write();
		if !self.quiet(&awake, quiet) {
			return false;
		}
		let Some(dropped) = awake.take() else {
			return false;
		};
		drop((awake, waking));
		// what renders keep outside the renderer goes too (the preparations' part keys); then the device,
		// once the GPU is done with it (Gpu's drop), unless a warm-up still holds it
		dropped.renderer.release_idle();
		drop(dropped);
		self.scenes.release_all();
		self.assets.release_memory();
		crate::release_free_memory();
		true
	}
}

/// After the last job ends: the allocator's free memory and the GPU's dropped resources go back to
/// the system ([`crate::release_free_memory`]).
const QUIET_COLLECT: Duration = Duration::from_secs(2);
/// After the last job ends: the service goes dormant ([`State::go_dormant`]), its renderer and GPU
/// device dropped (handing over to a ~30 MB dormant copy) and made again on the kept adapter for
/// the next job. `R_OBJECT_QUIET_RELEASE` (seconds) sets it.
fn quiet_release() -> Duration {
	quiet("R_OBJECT_QUIET_RELEASE", 10.0)
}

fn quiet(name: &str, default: f64) -> Duration {
	quiet_from(std::env::var(name).ok().as_deref(), default)
}

fn quiet_from(value: Option<&str>, default: f64) -> Duration {
	let seconds = value.and_then(|value| value.parse::<f64>().ok()).unwrap_or(default);
	Duration::from_secs_f64(seconds.max(0.0))
}

/// How long any request keeps an otherwise idle service from exiting.
const REQUEST_GRACE: Duration = Duration::from_secs(10);

/// How long a service that handed over to its dormant copy waits after its last request before it
/// exits.
const HANDOVER_GRACE: Duration = Duration::from_secs(2);

/// The least time between two reliefs of a service short of memory while jobs run.
const RELIEVE_EVERY: Duration = Duration::from_secs(3);

/// How often the service asks r-interface's render service how it is ([`crate::render::r_interface::keep_alive`]).
const R_INTERFACE_KEEP_ALIVE: Duration = Duration::from_secs(300);

fn unix_now() -> u64 {
	SystemTime::now().duration_since(UNIX_EPOCH).map(|time| time.as_secs()).unwrap_or(0)
}

/// The GPU a service of this state dir started on (`<state dir>/gpu.json`): its Vulkan adapter and the
/// Vulkan loader's driver manifests of its vendor. The next service is started with only those
/// drivers loaded (`VK_LOADER_DRIVERS_SELECT`, [`client`]): the loader otherwise starts every GPU's
/// driver to list its devices, an integrated GPU's for 1.4-2.1 s of a 2.3-3.1 s start beside a
/// discrete one (`examples/gpu_start.rs`, 2026-10-10; 0.5-1.1 s with the discrete GPU's alone).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct RememberedGpu {
	pub adapter: String,
	pub drivers: String,
	#[serde(default)]
	pub fallback: bool,
}

/// Its file in a state dir (and the content store's, which a state dir without one starts from:
/// output::read_state_file).
pub(crate) const REMEMBERED_GPU: &str = "gpu.json";

/// The GPU remembered for `state_dir` (else the content store's), if any.
pub(crate) fn remembered_gpu(state_dir: &Path) -> Option<RememberedGpu> {
	serde_json::from_slice(&output::read_state_file(state_dir, REMEMBERED_GPU)?).ok()
}

/// Remembers `gpu` for `state_dir` and the content store.
pub(crate) fn write_remembered_gpu(state_dir: &Path, gpu: &RememberedGpu) {
	if let Ok(text) = serde_json::to_string_pretty(gpu) {
		let _ = output::write_state_file(state_dir, REMEMBERED_GPU, text.as_bytes());
	}
}

/// The driver manifests of a vendor's Vulkan driver on Windows (NVIDIA's nv-vk64.json, AMD's
/// amd-vulkan64.json, Intel's igvk64.json), as the loader's globs take them: a `*` only at the ends
/// ("nv-vk*.json" matched nothing, "*nv-vk*" NVIDIA's alone).
pub(crate) fn vendor_drivers(vendor: u32) -> Option<&'static str> {
	match vendor {
		0x10de => Some("*nv-vk*"),
		0x1002 => Some("*amd-vulkan*"),
		0x8086 => Some("*igvk*"),
		_ => None,
	}
}

/// Remembers a discrete Vulkan adapter for `state_dir` so future processes load only its driver
/// manifest. Repairs legacy entries that recorded an empty `drivers` string without marking
/// `fallback = true`, while respecting explicit filter-mismatch tombstones (`fallback = true`).
pub(crate) fn remember_discrete_gpu(state_dir: &Path, adapter: &wgpu::AdapterInfo) {
	if remembered_gpu(state_dir).is_some_and(|known| known.adapter == adapter.name && (!known.drivers.is_empty() || known.fallback)) {
		return;
	}
	if adapter.backend == wgpu::Backend::Vulkan
		&& adapter.device_type == wgpu::DeviceType::DiscreteGpu
		&& let Some(drivers) = vendor_drivers(adapter.vendor)
	{
		write_remembered_gpu(
			state_dir,
			&RememberedGpu {
				adapter: adapter.name.clone(),
				drivers: drivers.into(),
				fallback: false,
			},
		);
	}
}

/// A service started with the remembered GPU's drivers alone (`R_OBJECT_VULKAN_ADAPTER` names the adapter
/// expected) exits with 3 when it is not what they gave: the client starts it again with every driver.
/// One started with every driver remembers its GPU for the next.
fn remember_gpu(state_dir: &Path, adapter: &wgpu::AdapterInfo) {
	if let Ok(expected) = std::env::var("R_OBJECT_VULKAN_ADAPTER") {
		if adapter.backend != wgpu::Backend::Vulkan || adapter.name != expected {
			eprintln!("r-object: the remembered GPU ({expected}) is not the one the Vulkan drivers it was started with gave ({}, {:?}): starting again with every driver", adapter.name, adapter.backend);
			std::process::exit(3);
		}
		return;
	}
	remember_discrete_gpu(state_dir, adapter);
}

pub fn serve(options: ServeOptions) -> Result<()> {
	let listener = TcpListener::bind(("127.0.0.1", 0)).context("binding the service port")?;
	let port = listener.local_addr()?.port();
	// (a service whose token cannot be kept private does not start: its clients draw in their own process)
	let secret = token::ensure(&services_dir(&options.state_dir)).map_err(anyhow::Error::msg)?;
	let nonce = token::nonce().map_err(anyhow::Error::msg)?;
	let proof = token::proof(&secret, port, &nonce);
	drop(secret);
	let starting = Instant::now();
	let adapter = GpuAdapter::find()?;
	let adapter_info = adapter.adapter.get_info();
	let adapter_ms = starting.elapsed().as_secs_f64() * 1000.0;
	remember_gpu(&options.state_dir, &adapter_info);
	let draws = crate::budget::GpuGate::for_adapter(adapter_info.device_type);
	let assets = r_object_assets::Assets::new(output::asset_config(options.state_dir.clone(), options.offline));
	// a process holds the folder it runs in (Windows will not delete it): never the caller's, a worktree say, for the service's lifetime
	// (in its plain form: every process it starts inherits it, see output::work_from)
	if let Err(error) = output::work_from(&options.state_dir) {
		eprintln!("r-object serve: working from {}: {error}", options.state_dir.display());
	}
	let state = Arc::new_cyclic(|me| State {
		me: me.clone(),
		adapter,
		adapter_info,
		assets,
		awake: RwLock::new(None),
		waking: Mutex::new(()),
		wakes: AtomicU64::new(0),
		wake_ms: AtomicU64::new(0),
		last_wake: Mutex::new(Instant::now()),
		scenes: SceneCache::default(),
		gpu: draws,
		started: Instant::now(),
		last_activity: Mutex::new(Instant::now()),
		last_job: Mutex::new(Instant::now()),
		running: AtomicU64::new(0),
		done: AtomicU64::new(0),
		failed: AtomicU64::new(0),
		shutting_down: AtomicBool::new(false),
		build: options.build.clone().unwrap_or_else(|| service_id(&build_id(), options.offline)),
		warming: AtomicBool::new(false),
		state_dir: options.state_dir.clone(),
		offline: options.offline,
		source: options.source.clone(),
		idle: options.idle,
		handed_over: AtomicBool::new(false),
		nonce: nonce.clone(),
		proof,
	});
	// the device the client's first job draws on (a dormant copy makes it for its first job), on a thread
	// of its own: memory a thread allocated and another freed goes back only when the allocating thread
	// runs the allocator again or ends, and this one waits for connections from here on
	if !options.dormant {
		std::thread::scope(|scope| scope.spawn(|| state.awake().map(drop)).join()).map_err(|_| anyhow::anyhow!("making the GPU device panicked"))??;
	}
	let info = ServiceInfo { port, pid: std::process::id(), build: state.build.clone(), started: started_at(), source: options.source.clone(), nonce };
	let mut successor = Successor::watching(options.source.clone(), &options.state_dir);
	let mut info_files = vec![build_info_path(&options.state_dir, &info.build)];
	// Avoid clobbering `service.json` when a legacy `+offline` successor is already superseded by a live unified service.
	if !legacy_offline_superseded(&options.state_dir, &info.build) {
		info_files.push(info_path(&options.state_dir));
	}
	std::fs::create_dir_all(services_dir(&options.state_dir))?;
	for file in &info_files {
		output::write_atomic(file, serde_json::to_string_pretty(&info)?.as_bytes())?;
	}
	// its records name it and connections wait at its port from here on: whoever waits for this start
	// hears it
	client::signal_ready();
	let device = if options.dormant { "dormant until a job".to_string() } else { format!("device and renderer {} ms", state.wake_ms.load(Ordering::SeqCst)) };
	eprintln!("r-object: service on 127.0.0.1:{port} (pid {}, {} on {:?}; adapter {adapter_ms:.0} ms, {device})", info.pid, state.adapter_info.name, state.adapter_info.backend);

	// the threads its jobs run on, so many at once
	let workers = {
		let state = state.clone();
		Workers::new(job_threads(), job_queue(), WORKER_KEPT, move |stream: TcpStream| answer(&state, &stream))
	};
	{
		let state = state.clone();
		let workers = workers.clone();
		let idle = options.idle;
		std::thread::spawn(move || {
			let mut kept_r_interface = Instant::now();
			// the job end whose leftovers were collected
			let mut collected = None;
			let quiet_release = quiet_release();
			let mut relieved = None;
			loop {
				std::thread::sleep(Duration::from_millis(250));
				// the executable that started this service, rebuilt: its service starts
				if let Some(watched) = &mut successor {
					watched.look(&state);
				}
				let last_job = *state.last_job.lock();
				let since_job = last_job.elapsed();
				if state.running.load(Ordering::SeqCst) == 0 {
					if let Some(done) = state.go_dormant(quiet_release) {
						eprintln!("r-object: {:.0} s without jobs: {done}", quiet_release.as_secs_f64());
					} else if since_job > QUIET_COLLECT
						&& collected != Some(last_job)
						&& let Some(awake) = state.awake_now()
					{
						collected = Some(last_job);
						// the targets kept past their budget while the jobs drew (reuse::IN_USE_FOR) go
						awake.renderer.trim();
						let _ = awake.renderer.gpu.poll(wgpu::PollType::Poll);
						crate::release_free_memory();
					}
				}
				// the machine short of memory while jobs run (theirs or others'): what the caches keep goes,
				// whatever the quiet steps above would keep (a busy service never goes quiet)
				if state.running.load(Ordering::SeqCst) > 0
					&& relieved.is_none_or(|at: Instant| at.elapsed() > RELIEVE_EVERY)
					&& let Some(free) = crate::available_memory()
				{
					let floor = crate::budget::floor();
					if free < floor
						&& let Some(awake) = state.awake_now()
					{
						relieved = Some(Instant::now());
						let freed = job::relieve(&awake.renderer, &state.scenes, floor - free);
						eprintln!("r-object: {} MB free, under the floor of {} MB: let go of {} MB of caches while jobs run", free >> 20, floor >> 20, freed >> 20);
					}
				}
				// r-interface's render service is kept up while this one has jobs, never by a quiet or dormant one: a
				// keep-alive is a request, and r-interface held 409 MB for as long as r-object lived
				if kept_r_interface.elapsed() > R_INTERFACE_KEEP_ALIVE {
					kept_r_interface = Instant::now();
					if state.running.load(Ordering::SeqCst) > 0 || since_job < quiet_release {
						crate::render::r_interface::keep_alive();
					}
				}
				// idle means no jobs (a status poller must not keep it up); a recent request still holds it for the job it precedes
				let quiet = state.last_activity.lock().elapsed();
				let running = state.running.load(Ordering::SeqCst);
				// A legacy `+offline` successor spawned by an older service retires once the unified service is live.
				if running == 0
					&& !state.shutting_down.load(Ordering::SeqCst)
					&& state.started.elapsed() >= Duration::from_secs(2)
					&& legacy_offline_superseded(&state.state_dir, &state.build)
				{
					eprintln!("r-object: unified service for {} is already up; retiring legacy offline service", build_of(&state.build));
					state.shutting_down.store(true, Ordering::SeqCst);
				}
				// handed over: a client that asked this one's health a moment before still sends its job here
				let leaving = state.shutting_down.load(Ordering::SeqCst) && (!state.handed_over.load(Ordering::SeqCst) || quiet > HANDOVER_GRACE);
				// no job running, and none waiting its turn or being read on a job thread
				if running == 0 && workers.resting() && (leaving || (since_job > idle && quiet > REQUEST_GRACE)) {
					// leave the records to a newer service that already replaced them
					for file in &info_files {
						if let Ok(text) = std::fs::read_to_string(file)
							&& let Ok(current) = serde_json::from_str::<ServiceInfo>(&text)
							&& current.pid == std::process::id()
						{
							let _ = std::fs::remove_file(file);
						}
					}
					std::process::exit(0);
				}
			}
		});
	}

	// what asks about the service itself is answered on a thread of its own, whatever the jobs do
	let control = control_thread(&state);
	let mut refused = Refused::default();
	for stream in listener.incoming() {
		let Ok(stream) = stream else {
			continue;
		};
		let stream = if control_request(&stream) {
			match control.try_send(stream) {
				Ok(()) => continue,
				// more asking about the service than its thread answers in time: this one is let go (its
				// asker reads a closed connection as a service that did not answer, and asks again)
				Err(std::sync::mpsc::TrySendError::Full(_)) => continue,
				Err(std::sync::mpsc::TrySendError::Disconnected(unsent)) => unsent,
			}
		} else {
			stream
		};
		if let Err(stream) = workers.take(stream) {
			refused.refuse(stream, workers.queue);
		}
	}
	Ok(())
}

/// Connections refused because as many as may wait already do ([`job_queue`]): each is answered 503
/// at once, without reading its job, and kept a moment so that its client reads the answer (a
/// connection closed with its request unread is reset, and the answer lost with it). At most
/// [`Refused::KEPT`] are kept, the oldest closed first.
#[derive(Default)]
struct Refused {
	kept: VecDeque<(Instant, TcpStream)>,
}

impl Refused {
	const KEPT: usize = 64;
	const FOR: Duration = Duration::from_secs(2);

	fn refuse(&mut self, stream: TcpStream, queue: usize) {
		while self.kept.front().is_some_and(|(since, _)| since.elapsed() > Self::FOR) || self.kept.len() >= Self::KEPT {
			self.kept.pop_front();
		}
		eprintln!("r-object: refused a job (503): {queue} already wait their turn");
		let _ = stream.set_nodelay(true);
		let _ = stream.set_write_timeout(Some(Duration::from_millis(50)));
		let body = serde_json::json!({ "error": format!("the render service has {queue} jobs waiting their turn already (R_OBJECT_SERVICE_QUEUE)"), "busy": true }).to_string();
		if http::write_response(&stream, 503, "application/json", body.as_bytes()).is_ok() {
			let _ = stream.shutdown(std::net::Shutdown::Write);
			self.kept.push_back((Instant::now(), stream));
		}
	}
}

/// Answers one connection: its request handled, and a failure of the handling itself answered 500.
fn answer(state: &State, stream: &TcpStream) {
	let _ = stream.set_nodelay(true);
	if let Err(error) = handle(state, stream) {
		eprintln!("r-object: refused request (500): {error:#}");
		let body = serde_json::json!({"error": format!("{error:#}")}).to_string();
		let _ = http::write_response_and_close(stream, 500, "application/json", body.as_bytes());
	}
}

/// How long the first bytes of a connection are waited for to tell what it asks ([`control_request`]).
const CONTROL_LOOK: Duration = Duration::from_millis(100);

/// How a request that asks about the service itself begins.
const CONTROL_STARTS: [&[u8]; 3] = [b"GET ", b"POST /shutdown", b"POST /warm"];

/// Whether the request arriving on `stream` asks about the service itself (`GET /health`,
/// `POST /shutdown`, `POST /warm`) and not for a job: told from the start of its first line, looked at
/// without being taken. A first read may hold only a part of that line (`POST /shu`): while what has
/// come may still become one of them it is looked at again, within [`CONTROL_LOOK`] in all. (One look
/// took such a part for a job's, and `/shutdown` waited behind every job.) A connection that has sent
/// nothing by then counts as a job's.
fn control_request(stream: &TcpStream) -> bool {
	let deadline = Instant::now() + CONTROL_LOOK;
	let mut start = [0u8; 16];
	loop {
		let left = deadline.saturating_duration_since(Instant::now());
		if left.is_zero() {
			return false;
		}
		let _ = stream.set_read_timeout(Some(left));
		let read = match stream.peek(&mut start) {
			Ok(0) | Err(_) => return false,
			Ok(read) => read,
		};
		let seen = &start[..read];
		if CONTROL_STARTS.iter().any(|control| seen.starts_with(control)) {
			return true;
		}
		// nothing that begins so asks about the service
		if !CONTROL_STARTS.iter().any(|control| control.starts_with(seen)) {
			return false;
		}
		// a part of such a line: the rest is on its way (a peek returns what is there at once)
		std::thread::sleep(Duration::from_millis(1));
	}
}

/// The requests about the service itself that may wait for its thread; past them a connection is let
/// go unanswered.
const CONTROL_QUEUE: usize = 64;

/// The thread that answers what asks about the service itself, one request after the other (each is
/// short): a status asked for while every job thread is taken is not kept waiting for a job's end.
fn control_thread(state: &Arc<State>) -> std::sync::mpsc::SyncSender<TcpStream> {
	let (control, requests) = std::sync::mpsc::sync_channel::<TcpStream>(CONTROL_QUEUE);
	let state = state.clone();
	let _ = std::thread::Builder::new().name("r-object-control".into()).spawn(move || {
		for stream in requests {
			let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| answer(&state, &stream)));
		}
	});
	control
}

/// The jobs a service runs at once: twice a pool's threads ([`crate::worker_threads`]: a job waits for
/// the GPU and for its files as much as it works), at least 4 and at most 16; `R_OBJECT_SERVICE_JOBS` sets
/// it. A crowd past that waits its turn in the order it came. Every connection had a thread of its
/// own before: 24 clients at once loaded, recorded and encoded side by side, each with its buffers.
fn job_threads() -> usize {
	job_threads_from(std::env::var("R_OBJECT_SERVICE_JOBS").ok().as_deref(), crate::worker_threads())
}

fn job_threads_from(setting: Option<&str>, pool: usize) -> usize {
	setting.and_then(|value| value.trim().parse::<usize>().ok()).filter(|&jobs| jobs > 0).unwrap_or_else(|| (pool * 2).clamp(4, 16))
}

/// The connections that may wait their turn for a job thread: 1024, `R_OBJECT_SERVICE_QUEUE` sets it. One
/// more is refused with a 503 its client reads at once ([`Refused`]) and draws in its own process, as
/// when no service answers. A waiting connection is a socket and a few hundred bytes; without a
/// bound, a caller starting clients faster than their jobs end grew the list without end.
fn job_queue() -> usize {
	job_queue_from(std::env::var("R_OBJECT_SERVICE_QUEUE").ok().as_deref())
}

fn job_queue_from(setting: Option<&str>) -> usize {
	setting.and_then(|value| value.trim().parse::<usize>().ok()).filter(|&queue| queue > 0).unwrap_or(1024)
}

/// How long a job thread stays for the next job: under the quiet a service collects its free memory
/// after (QUIET_COLLECT), so that the threads' own heaps are gone by then.
const WORKER_KEPT: Duration = Duration::from_secs(1);

/// The jobs waiting their turn for a job thread now (the service's health).
static JOBS_WAITING: AtomicUsize = AtomicUsize::new(0);

/// Threads that run what comes (`run` on each item), at most `limit` at once; what comes while all
/// are taken waits its turn in the order it came, at most `queue` of them. A thread stays for the next
/// item while one comes within `kept` and ends once none does: a thread and its heap for every
/// connection was a crowd's worth of both at once, and threads kept for good held the memory their
/// last jobs freed (mimalloc gives a thread's free pages back when that thread allocates again or
/// ends).
///
/// An item that is many jobs (a `/batch`) runs them through [`side_by_side`]: on its own thread and
/// on helpers lent from the same limit, so the threads running jobs, helpers included, are never more
/// than `limit`.
#[doc(hidden)]
pub struct Workers<T> {
	limit: usize,
	queue: usize,
	kept: Duration,
	run: Box<dyn Fn(T) + Send + Sync>,
	inner: Mutex<Working<T>>,
	wake: parking_lot::Condvar,
}

struct Working<T> {
	waiting: VecDeque<T>,
	/// Threads waiting for an item, and threads in all
	idle: usize,
	threads: usize,
	/// Helper threads lent to the items that are many jobs ([`side_by_side`])
	lent: usize,
}

impl<T> Working<T> {
	/// The threads running something now: the pool's that hold an item, and the helpers lent.
	fn running(&self) -> usize {
		self.threads - self.idle + self.lent
	}
}

/// What lends an item's jobs their helper threads ([`side_by_side`]): the pool whose thread the item
/// runs on, or a count of its own for one that runs on no pool's thread.
trait Lender: Send + Sync {
	/// One more thread may run a job now: counted until [`Lender::give_back`].
	fn lend(&self) -> bool;
	fn give_back(&self);
}

thread_local! {
	/// The pool whose thread this is, while it runs an item.
	static JOB_THREADS: std::cell::RefCell<Option<Arc<dyn Lender>>> = const { std::cell::RefCell::new(None) };
}

impl<T: Send + 'static> Workers<T> {
	pub fn new(limit: usize, queue: usize, kept: Duration, run: impl Fn(T) + Send + Sync + 'static) -> Arc<Self> {
		Arc::new(Self { limit: limit.max(1), queue: queue.max(1), kept, run: Box::new(run), inner: Mutex::new(Working { waiting: VecDeque::new(), idle: 0, threads: 0, lent: 0 }), wake: parking_lot::Condvar::new() })
	}

	/// Has `item` run: by a thread waiting for one, else by a new thread while fewer than the limit
	/// run, else by the first thread to finish what it has. Given back when `queue` items wait already.
	pub fn take(self: &Arc<Self>, item: T) -> std::result::Result<(), T> {
		let mut inner = self.inner.lock();
		if inner.waiting.len() >= self.queue {
			return Err(item);
		}
		inner.waiting.push_back(item);
		JOBS_WAITING.fetch_add(1, Ordering::Relaxed);
		self.staff(inner);
		Ok(())
	}

	/// A thread for what waits: one waiting for an item, else one more thread while the threads and
	/// the helpers lent are fewer than the limit.
	fn staff(self: &Arc<Self>, mut inner: parking_lot::MutexGuard<'_, Working<T>>) {
		if inner.waiting.is_empty() {
			return;
		}
		if inner.waiting.len() <= inner.idle {
			self.wake.notify_one();
		} else if inner.threads + inner.lent < self.limit {
			inner.threads += 1;
			drop(inner);
			let workers = self.clone();
			if std::thread::Builder::new().name("r-object-job".into()).spawn(move || workers.work()).is_err() {
				// no thread to be had: the threads there are take it in turn; with none, this one runs it
				let mut inner = self.inner.lock();
				inner.threads -= 1;
				if inner.threads == 0
					&& inner.lent == 0
					&& let Some(item) = inner.waiting.pop_front()
				{
					JOBS_WAITING.fetch_sub(1, Ordering::Relaxed);
					drop(inner);
					(self.run)(item);
				}
			}
		}
	}

	fn work(self: Arc<Self>) {
		let lender: Arc<dyn Lender> = self.clone();
		JOB_THREADS.set(Some(lender));
		let mut inner = self.inner.lock();
		loop {
			// within the limit, the helpers lent to other items counted (this thread counts as running)
			let room = inner.running() <= self.limit;
			if room && let Some(item) = inner.waiting.pop_front() {
				JOBS_WAITING.fetch_sub(1, Ordering::Relaxed);
				drop(inner);
				// a panic fails what it ran, never the thread's place among the threads
				let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (self.run)(item)));
				inner = self.inner.lock();
				continue;
			}
			inner.idle += 1;
			let timed_out = self.wake.wait_for(&mut inner, self.kept).timed_out();
			inner.idle -= 1;
			// nothing it may run within its keep: it ends (what waits for room has a thread again once a
			// helper is given back, `staff`)
			if timed_out && (inner.waiting.is_empty() || inner.running() > self.limit) {
				inner.threads -= 1;
				JOB_THREADS.set(None);
				return;
			}
		}
	}

	/// Nothing waits its turn and no thread runs anything.
	pub fn resting(&self) -> bool {
		let inner = self.inner.lock();
		inner.waiting.is_empty() && inner.idle == inner.threads && inner.lent == 0
	}

	/// The threads running something now, the helpers lent included.
	pub fn running(&self) -> usize {
		self.inner.lock().running()
	}
}

impl<T: Send + 'static> Lender for Workers<T> {
	fn lend(&self) -> bool {
		let mut inner = self.inner.lock();
		// nothing that came before waits for the room, and the limit has it
		if inner.waiting.is_empty() && inner.running() < self.limit {
			inner.lent += 1;
			return true;
		}
		false
	}

	fn give_back(&self) {
		let mut inner = self.inner.lock();
		inner.lent -= 1;
		// what waited for the room: a thread waiting for an item takes it; without one, the next thread
		// to end its item does, or the next that comes makes one (`take`)
		if !inner.waiting.is_empty() && inner.idle > 0 {
			self.wake.notify_one();
		}
	}
}

/// The helpers of an item that runs on no pool's thread (a request handled by a test, or by a
/// caller of its own): its own thread and so many helpers that `limit` run in all.
struct Alone {
	limit: usize,
	lent: AtomicUsize,
}

impl Lender for Alone {
	fn lend(&self) -> bool {
		let mut lent = self.lent.load(Ordering::Acquire);
		loop {
			if lent + 1 >= self.limit {
				return false;
			}
			match self.lent.compare_exchange_weak(lent, lent + 1, Ordering::AcqRel, Ordering::Acquire) {
				Ok(_) => return true,
				Err(now) => lent = now,
			}
		}
	}

	fn give_back(&self) {
		self.lent.fetch_sub(1, Ordering::AcqRel);
	}
}

/// Runs the `count` jobs of one request (`run(index)`), side by side as far as the service's job
/// limit has room: the first on this thread, which holds the request's place among the job threads
/// already, the others on helper threads lent from the same limit ([`Workers`]) while it has room and
/// nothing that came before waits for it, else on this thread in turn. A `/batch` of a hundred jobs so
/// runs at most `R_OBJECT_SERVICE_JOBS` of them at once, beside the other requests' jobs, where it started
/// a thread for each before: a hundred loads, draws and encodes side by side whatever the limit said.
/// It never waits for a thread it holds itself: with no helper to be had, its own thread runs every
/// job. The results in the jobs' order; `None` for a job that panicked.
#[doc(hidden)]
pub fn side_by_side<R: Send>(count: usize, run: impl Fn(usize) -> R + Sync) -> Vec<Option<R>> {
	let lender: Arc<dyn Lender> = JOB_THREADS.with_borrow(|pool| pool.clone()).unwrap_or_else(|| Arc::new(Alone { limit: job_threads(), lent: AtomicUsize::new(0) }));
	let results: Vec<Mutex<Option<R>>> = (0..count).map(|_| Mutex::new(None)).collect();
	let (next, helpers) = (AtomicUsize::new(0), AtomicUsize::new(0));
	let one = |index: usize| {
		if let Ok(result) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(index))) {
			*results[index].lock() = Some(result);
		}
	};
	/// A helper's place in the limit, given back however the helper ends.
	struct Lent<'a>(&'a dyn Lender, &'a AtomicUsize);
	impl Drop for Lent<'_> {
		fn drop(&mut self) {
			self.1.fetch_sub(1, Ordering::AcqRel);
			self.0.give_back();
		}
	}
	std::thread::scope(|scope| {
		loop {
			let index = next.fetch_add(1, Ordering::AcqRel);
			if index >= count {
				break;
			}
			// a helper for each job after this one that has none yet, as far as the limit has room now
			// (asked again before each job of this thread's: other requests' jobs end meanwhile)
			while helpers.load(Ordering::Acquire) < count.saturating_sub(next.load(Ordering::Acquire)) && lender.lend() {
				helpers.fetch_add(1, Ordering::AcqRel);
				let lent = Lent(lender.as_ref(), &helpers);
				let (next, one) = (&next, &one);
				let helper = std::thread::Builder::new().name("r-object-batch".into()).spawn_scoped(scope, move || {
					let _lent = lent;
					loop {
						let index = next.fetch_add(1, Ordering::AcqRel);
						if index >= count {
							break;
						}
						one(index);
					}
				});
				// no thread to be had: its place is given back (the closure's drop), and this thread goes on
				if helper.is_err() {
					break;
				}
			}
			one(index);
		}
	});
	results.into_iter().map(Mutex::into_inner).collect()
}

/// Watches the executable that started this service: once a rebuild has replaced it (another build,
/// unchanged for two looks two seconds apart), starts the new build's service
/// (client::start_successor), which has this one exit once it is ready (earlier builds of one
/// executable are superseded). The next call of the new build then finds its service up and its executable
/// already opened once (Windows Defender scans a new executable at its first start, ~0.25 s, and the
/// service's copy of it at its own): the first call after a rebuild 0.9-1.1 s, instead of a call's
/// usual 0.02-0.2 s. Once per service; `R_OBJECT_SERVICE_SUCCESSOR=0` turns it off. The looks are the
/// service's housekeeping's (no thread of their own sleeps between them); the start, once, has one.
struct Successor {
	source: String,
	state_dir: PathBuf,
	/// The other build seen at the last look
	seen: Option<(u64, u128)>,
	looked: Instant,
	/// Started, or the service is leaving: nothing more to look for
	over: bool,
}

impl Successor {
	/// How far apart the looks are.
	const EVERY: Duration = Duration::from_secs(2);

	fn watching(source: Option<String>, state_dir: &Path) -> Option<Self> {
		if std::env::var("R_OBJECT_SERVICE_SUCCESSOR").is_ok_and(|value| value == "0") {
			return None;
		}
		Some(Self { source: source?, state_dir: state_dir.to_path_buf(), seen: None, looked: Instant::now(), over: false })
	}

	/// A look, if one is due: the build's service is started once the executable has been another
	/// build for two looks.
	fn look(&mut self, state: &State) {
		if self.over || self.looked.elapsed() < Self::EVERY {
			return;
		}
		self.looked = Instant::now();
		if state.shutting_down.load(Ordering::SeqCst) {
			self.over = true;
			return;
		}
		let Some(build) = self.rebuilt(build_of(&state.build)) else {
			return;
		};
		self.over = true;
		let (source, state_dir) = (self.source.clone(), self.state_dir.clone());
		let _ = std::thread::Builder::new().name("r-object-successor".into()).spawn(move || match client::start_successor(&state_dir, Path::new(&source), &build, false) {
			Ok(port) => eprintln!("r-object: {source} was rebuilt: its service is on port {port}"),
			Err(error) => eprintln!("r-object: {source} was rebuilt; starting its service: {error:#}"),
		});
	}

	/// The service id of the build the executable now is, once it has been that build, other than
	/// `running`, at two looks in a row (a build being written is looked at again).
	fn rebuilt(&mut self, running: &str) -> Option<String> {
		let stamp = |path: &str| -> Option<(u64, u128)> {
			let meta = std::fs::metadata(path).ok()?;
			let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_millis();
			Some((meta.len(), modified))
		};
		let Some(now) = stamp(&self.source) else {
			self.seen = None;
			return None;
		};
		let build = format!("{}-{}-{}", env!("CARGO_PKG_VERSION"), now.0, now.1);
		if build == running {
			self.seen = None;
			return None;
		}
		if self.seen != Some(now) {
			self.seen = Some(now);
			return None;
		}
		Some(service_id(&build, false))
	}
}

fn handle(state: &State, stream: &TcpStream) -> Result<()> {
	handle_with_limit(state, stream, http::MAX_BODY)
}

/// Why a request is refused from its head, if it is: a web page's (no `X-R-Object: 1`, which a page cannot
/// send unasked, or a Host that is not this machine's), or one without this service's proof of the
/// account's token ([`token`]: another program's or account's, which can reach the port but not read
/// the token). That refusal gives the service's nonce, so that a client that has none from a record
/// can make its proof.
fn refusal(state: &State, head: &http::Head) -> Option<serde_json::Value> {
	let local_host = head.header("host").is_some_and(|host| host.starts_with("127.0.0.1:") || host.starts_with("localhost:"));
	if head.header("x-r-object") != Some("1") || !local_host {
		return Some(serde_json::json!({ "error": "requests need the X-R-Object: 1 header and a local Host" }));
	}
	let error = match head.header(token::HEADER) {
		Some(proof) if token::same(proof, &state.proof) => return None,
		Some(_) => "the X-R-Object-Token header is not this render service's: it was made with another token, or for another service",
		None => "requests need an X-R-Object-Token header made from this account's service token (docs/service.md): an r-object older than its render service sends none, so update it",
	};
	Some(serde_json::json!({ "error": error, "nonce": state.nonce }))
}

fn handle_with_limit(state: &State, stream: &TcpStream, limit: usize) -> Result<()> {
	let head = match http::read_head(stream) {
		Ok(head) => head,
		Err(http::ReadError::HeadTooLarge { limit }) => {
			let message = format!("the request's head is over the {limit}-byte limit");
			eprintln!("r-object: refused request (431): {message}");
			let body = serde_json::json!({ "error": message }).to_string();
			return http::write_response_and_close(stream, 431, "application/json", body.as_bytes());
		}
		Err(error) => return Err(error.into_anyhow()),
	};
	// who sent it is told from the head: the body of a request refused here is never read (a web page's
	// plain POST, which cannot carry X-R-Object, had the service take in up to MAX_BODY before its refusal)
	if let Some(refusal) = refusal(state, &head) {
		eprintln!("r-object: refused {} {} (403): {}", head.method, head.path, refusal["error"].as_str().unwrap_or_default());
		return http::write_response_and_close(stream, 403, "application/json", refusal.to_string().as_bytes());
	}
	let request = match head.read_body(limit) {
		Ok(request) => request,
		Err(http::ReadError::TooLarge { length, limit, unread }) => {
			let message = format!("request body is {length} bytes, over the {limit}-byte limit (pass large playbacks via playbackFile instead of inline)");
			eprintln!("r-object: refused request (413): {message}");
			let body = serde_json::json!({ "error": message }).to_string();
			return http::write_response_and_drain(stream, 413, "application/json", body.as_bytes(), Some(unread));
		}
		Err(error) => return Err(error.into_anyhow()),
	};
	*state.last_activity.lock() = Instant::now();
	// a job sent unasked is not for a service that is leaving ([`UNASKED`]): its client goes to the one
	// that stays
	if request.method == "POST" && matches!(request.path.as_str(), "/render" | "/video" | "/batch") && request.header(UNASKED) == Some("1") && state.shutting_down.load(Ordering::SeqCst) {
		return http::write_response(stream, 503, "application/json", br#"{"error":"the render service is leaving","leaving":true}"#);
	}
	// a job or shutdown for the service a record named ([`GENERATION`]) is not for another: refused before anything
	// of it runs
	let mine = generation_of(&state.build, std::process::id(), started_at());
	if request.method == "POST"
		&& matches!(request.path.as_str(), "/render" | "/video" | "/batch" | "/shutdown")
		&& let Some(meant) = request.header(GENERATION)
	{
		if meant != mine {
			eprintln!("r-object: refused {} (409): sent for the service {meant}, this one is {mine}", request.path);
			let body = serde_json::json!({ "error": format!("the job was sent for the render service {meant}, and this one is {mine}"), "stale": true }).to_string();
			return http::write_response(stream, 409, "application/json", body.as_bytes());
		}
	}
	let gen_header = format!("{GENERATION}: {mine}");
	match (request.method.as_str(), request.path.as_str()) {
		("GET", "/health") => {
			// never waits for a wake, nor wakes a dormant service
			let awake = state.awake_now();
			let (awake, caches, free) = match awake {
				Some(awake) => ("awake", awake.renderer.cache_stats(), awake.renderer.gpu.free_memory()),
				None if state.waking.is_locked() => ("waking", serde_json::Value::Null, None),
				None => ("dormant", serde_json::Value::Null, None),
			};
			let body = serde_json::json!({
				"ok": true,
				"build": state.build,
				"offline": state.offline,
				"pid": std::process::id(),
				"uptimeSeconds": state.started.elapsed().as_secs_f64(),
				"adapter": state.adapter_info.name,
				// dormant: no GPU device, nothing cached; the next job makes them again ("wakes", "wakeMs")
				"state": awake,
				"wakes": state.wakes.load(Ordering::SeqCst),
				"wakeMs": state.wake_ms.load(Ordering::SeqCst),
				"jobs": {
					"running": state.running.load(Ordering::SeqCst),
					"done": state.done.load(Ordering::SeqCst),
					"failed": state.failed.load(Ordering::SeqCst),
					// waiting their turn for a job thread, and how many of those there are at most
					"waiting": JOBS_WAITING.load(Ordering::Relaxed),
					"atOnce": job_threads(),
					// those that took the images of another job's draw of the same views, under way as they asked
					"sharedDraws": state.scenes.draws_shared(),
				},
				// loads within the machine's free memory (crate::budget)
				"loads": {
					"inFlight": crate::budget::in_flight().0,
					"reservedBytes": crate::budget::in_flight().1,
					"floorBytes": crate::budget::floor(),
					"availableBytes": crate::available_memory(),
				},
				// jobs admitted within it, and queued (crate::budget::admit)
				"admission": crate::budget::jobs(),
				// draws admitted within the GPU's free memory (crate::budget::GpuGate), and what it has free
				"draws": state.gpu.status(),
				"gpuFreeBytes": free.map(|free| free.free),
				"gpuTotalBytes": free.map(|free| free.total),
				"commitBytes": crate::process_commit(),
				"caches": caches,
				"shuttingDown": state.shutting_down.load(Ordering::SeqCst),
			});
			http::write_response(stream, 200, "application/json", body.to_string().as_bytes())
		}
		("POST", "/render") => {
			let job: Job = serde_json::from_slice(&request.body).context("job JSON")?;
			let offline = request_offline(state, &request);
			let reply = Reply::new(stream, &request, gen_header)?;
			let (status, body) = crate::for_caller(reply.clone(), || run_job(state, &job, offline));
			reply.answer(status, body.to_string().as_bytes())
		}
		("POST", "/video") => {
			let job: crate::video::VideoJob = serde_json::from_slice(&request.body).context("video job JSON")?;
			let offline = request_offline(state, &request);
			let reply = Reply::new(stream, &request, gen_header)?;
			// a sheet-first clip answers once its sheet is written, and finishes on this thread
			let mut answered: Option<std::path::PathBuf> = None;
			let mut early = |result: &crate::video::VideoResult| {
				if let Ok(body) = serde_json::to_vec(result)
					&& reply.answer(200, &body).is_ok()
				{
					let _ = stream.shutdown(std::net::Shutdown::Both);
				}
				answered = result.pending.clone();
			};
			let (status, body) = crate::for_caller(reply.clone(), || {
				counted(state, offline, |renderer| crate::video::run_with(renderer, &state.scenes, &job, Some(&state.gpu), Some(&mut early)).and_then(|result| Ok(serde_json::to_value(result)?)))
			});
			match answered {
				Some(pending) => {
					if status != 200 {
						let error = body.get("error").and_then(|error| error.as_str()).unwrap_or("the clip failed");
						eprintln!("r-object: a sheet-first clip failed after its sheet ({}): {error}", pending.display());
						crate::video::fail_pending(&pending, error);
					}
					Ok(())
				}
				None => reply.answer(status, body.to_string().as_bytes()),
			}
		}
		("POST", "/batch") => {
			#[derive(Deserialize)]
			struct Batch {
				jobs: Vec<Job>,
			}
			let batch: Batch = serde_json::from_slice(&request.body).context("batch JSON")?;
			let offline = request_offline(state, &request);
			// within the service's job limit, this request's own place in it included ([`side_by_side`])
			let results: Vec<serde_json::Value> = side_by_side(batch.jobs.len(), |index| run_job(state, &batch.jobs[index], offline).1).into_iter().map(|result| result.unwrap_or_else(|| serde_json::json!({"error": "job panicked"}))).collect();
			http::write_response_with_header(stream, 200, "application/json", Some(&gen_header), serde_json::json!({ "results": results }).to_string().as_bytes())
		}
		("POST", "/warm") => {
			let warming = begin_warm(state, |warming| http::write_response(stream, 200, "application/json", serde_json::json!({ "ok": true, "warming": warming }).to_string().as_bytes()))?;
			let _ = stream.shutdown(std::net::Shutdown::Both);
			// the ffmpeg the clip this comes before encodes with, readied meanwhile (once a service: one
			// that hears of no clip starts no ffmpeg)
			crate::video::warm_ffmpeg();
			if warming {
				// on a thread of its own: this one answers for the service, and a dormant service's device
				// takes its time
				match state.me.upgrade() {
					Some(owned) => {
						if std::thread::Builder::new().name("r-object-warm".into()).spawn(move || warm_up(&owned)).is_err() {
							state.warming.store(false, Ordering::SeqCst);
						}
					}
					None => warm_up(state),
				}
			}
			Ok(())
		}
		("POST", "/shutdown") => {
			state.shutting_down.store(true, Ordering::SeqCst);
			http::write_response(stream, 200, "application/json", br#"{"ok":true}"#)
		}
		_ => {
			eprintln!("r-object: refused {} {} (404): not found", request.method, request.path);
			http::write_response_and_close(stream, 404, "application/json", br#"{"error":"not found"}"#)
		}
	}
}

/// Begins a warm-up burst unless one runs or a job draws (it is at working clocks then), and tells the
/// caller which through `answer`; whether one begins. An answer that fails (its caller gone) begins
/// none: the service's `warming` was left set by it, and no later `/warm` began a burst again.
fn begin_warm(state: &State, answer: impl FnOnce(bool) -> Result<()>) -> Result<bool> {
	// one burst at a time
	let warming = state.running.load(Ordering::SeqCst) == 0 && !state.shutting_down.load(Ordering::SeqCst) && !state.warming.swap(true, Ordering::SeqCst);
	if let Err(error) = answer(warming) {
		if warming {
			state.warming.store(false, Ordering::SeqCst);
		}
		return Err(error);
	}
	Ok(warming)
}

/// A warm-up (`POST /warm`): a dormant service makes its device now, while the caller exports or
/// records, and the GPU is brought to its working clocks ([`warm::burst`]).
fn warm_up(state: &State) {
	struct Reset<'a>(&'a AtomicBool);
	impl Drop for Reset<'_> {
		fn drop(&mut self) {
			self.0.store(false, Ordering::SeqCst);
		}
	}
	let _reset = Reset(&state.warming);
	match state.awake() {
		Ok(awake) => {
			let (batches, took) = warm::burst(&awake.renderer.gpu, &awake.warmer, || state.running.load(Ordering::SeqCst) > 0 || state.shutting_down.load(Ordering::SeqCst));
			if std::env::var_os("R_OBJECT_WARM_LOG").is_some() {
				let times: Vec<String> = batches.iter().map(|batch| format!("{:.1}", batch.as_secs_f64() * 1000.0)).collect();
				eprintln!("r-object: warm-up {:.0} ms, {} batches (ms): {}", took.as_secs_f64() * 1000.0, batches.len(), times.join(" "));
			}
		}
		Err(error) => eprintln!("r-object: making the GPU device for a warm-up: {error:#}"),
	}
}

/// A job request's answer and what its job says before it ([`crate::say`]). A client that asks for notes
/// (`X-R-Object-Notes: 1`) hears each as it is said, in an answer of [`http::NOTES`] begun with the first
/// (a job that says nothing is answered as before); the client's `X-R-Object-Setting: NAME=value` lines are
/// its job's settings ([`crate::CALLER_SETTINGS`]: a command's R_OBJECT_MEMORY_FLOOR_GB reaches the service
/// it sends its job to). A job waiting for memory 5-29 minutes said so only to serve.log (2026-10-23).
struct Reply {
	stream: TcpStream,
	notes: bool,
	settings: Vec<(String, String)>,
	generation: String,
	/// The notes' answer has begun: its status goes in its last line
	begun: std::cell::Cell<bool>,
}

impl Reply {
	fn new(stream: &TcpStream, request: &http::Request, generation: String) -> Result<std::rc::Rc<Self>> {
		let settings = request
			.headers
			.iter()
			.filter(|(key, _)| key.eq_ignore_ascii_case("x-r-object-setting"))
			.filter_map(|(_, value)| value.split_once('='))
			.filter(|(name, _)| crate::CALLER_SETTINGS.contains(&name.trim()))
			.map(|(name, value)| (name.trim().to_string(), value.trim().to_string()))
			.collect();
		Ok(std::rc::Rc::new(Self { stream: stream.try_clone()?, notes: request.header("x-r-object-notes") == Some("1"), settings, generation, begun: std::cell::Cell::new(false) }))
	}

	fn answer(&self, status: u16, body: &[u8]) -> Result<()> {
		if self.begun.get() { http::end_notes(&self.stream, status, body) } else { http::write_response_with_header(&self.stream, status, "application/json", Some(&self.generation), body) }
	}
}

impl crate::Caller for Reply {
	fn hear(&self, text: &str) {
		if !self.notes {
			return;
		}
		if !self.begun.replace(true) {
			let _ = http::begin_notes_with_header(&self.stream, Some(&self.generation));
		}
		let _ = http::write_note(&self.stream, text);
	}

	fn gone(&self) -> bool {
		http::closed(&self.stream)
	}

	fn setting(&self, name: &str) -> Option<String> {
		self.settings.iter().find(|(key, _)| key == name).map(|(_, value)| value.clone())
	}
}

/// Whether a request forbids network access: either the service itself was started `--offline`
/// (backwards compatibility with older clients) or the request carries `X-R-Object-Offline: 1`.
fn request_offline(state: &State, request: &http::Request) -> bool {
	state.offline || request.header("x-r-object-offline") == Some("1")
}

fn run_job(state: &State, job: &Job, offline: bool) -> (u16, serde_json::Value) {
	counted(state, offline, |renderer| Ok(serde_json::to_value(job::run_gated(renderer, &state.scenes, job, Some(&state.gpu))?)?))
}

/// Runs one job on the renderer (made again if the service is dormant), counting it running, done or
/// failed; a panic fails it alone.
fn counted(state: &State, offline: bool, run: impl FnOnce(&Renderer) -> Result<serde_json::Value>) -> (u16, serde_json::Value) {
	// counted running before it takes the renderer: the service does not go dormant under it
	state.running.fetch_add(1, Ordering::SeqCst);
	let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
		let awake = state.awake()?;
		let renderer = if offline { &awake.offline } else { &awake.renderer };
		// within the GPU memory the system gives the service before the job adds to it
		renderer.fit_vram();
		run(renderer)
	}));
	*state.last_job.lock() = Instant::now();
	state.running.fetch_sub(1, Ordering::SeqCst);
	*state.last_activity.lock() = Instant::now();
	match result {
		Ok(Ok(result)) => {
			state.done.fetch_add(1, Ordering::SeqCst);
			(200, result)
		}
		Ok(Err(error)) => {
			state.failed.fetch_add(1, Ordering::SeqCst);
			eprintln!("r-object: job failed (400): {error:#}");
			(400, serde_json::json!({"error": format!("{error:#}")}))
		}
		Err(_) => {
			state.failed.fetch_add(1, Ordering::SeqCst);
			eprintln!("r-object: job failed (500): the render panicked");
			(500, serde_json::json!({"error": "the render panicked"}))
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	/// What every test service's requests must prove ([`token`]): its nonce and the proof expected.
	const TEST_NONCE: &str = "test";
	const TEST_PROOF: &str = "test-proof";

	/// One request answered on a thread of its own as the service answers a job: the job says `notes`
	/// and reads its caller's R_OBJECT_MEMORY_WAIT (the thread's result), then the answer goes.
	fn serve_once(notes: &'static [&'static str]) -> (u16, std::thread::JoinHandle<Option<String>>) {
		let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
		let port = listener.local_addr().unwrap().port();
		let server = std::thread::spawn(move || {
			let (stream, _) = listener.accept().unwrap();
			let request = http::read_request(&stream).unwrap();
			let reply = Reply::new(&stream, &request, format!("{GENERATION}: test")).unwrap();
			let wait = crate::for_caller(reply.clone(), || {
				for note in notes {
					crate::say(note);
				}
				reply.settings.iter().find(|(name, _)| name == "R_OBJECT_MEMORY_WAIT").map(|(_, value)| value.clone())
			});
			reply.answer(200, br#"{"ok":true}"#).unwrap();
			wait
		});
		(port, server)
	}

	/// The answer (status and body) or how it went unanswered.
	type Answer = std::result::Result<(u16, Vec<u8>), http::Unanswered>;

	/// A job request; its answer and the notes heard before it.
	fn send(port: u16, header: &str, timeout: Duration) -> (Answer, Vec<String>) {
		let mut heard = Vec::new();
		let result = http::request_hearing(port, "POST", "/render", header, b"{}", timeout, &mut |note| heard.push(note.to_string()));
		(result, heard)
	}

	#[test]
	fn a_service_id_holds_what_the_service_answers_for() {
		let none = || std::iter::empty();
		let (online, offline) = (id_of("0.1.0-1-2", false, none()), id_of("0.1.0-1-2", true, none()));
		assert_eq!(online, "0.1.0-1-2", "a plain service keeps the id older clients know");
		assert_eq!(online, offline, "online and offline clients share one service per build");
		assert_eq!(build_of(&offline), "0.1.0-1-2");
		let set = |name: &str, value: &str| vec![(name.to_string(), value.to_string())].into_iter();
		let tuned = id_of("0.1.0-1-2", true, set("R_OBJECT_NO_AO", "1"));
		assert_ne!(tuned, offline);
		assert_ne!(tuned, id_of("0.1.0-1-2", true, set("R_OBJECT_NO_AO", "2")));
		assert_eq!(build_of(&tuned), "0.1.0-1-2");
		// the command's own business leaves a service shareable
		assert_eq!(id_of("0.1.0-1-2", false, set("R_OBJECT_STATE_DIR", "x")), online);
		assert_eq!(id_of("0.1.0-1-2", false, set("R_OBJECT_NO_SERVICE", "1")), online);
	}

	/// One online service answers `X-R-Object-Offline: 1` requests without touching the network, serves
	/// older clients omitting `X-R-Object-Offline` as before, and shares one `SceneCache` and `Renderer`
	/// across online and offline jobs.
	#[test]
	fn one_service_handles_online_and_offline_requests_and_old_clients() {
		let dir = std::env::temp_dir().join(format!("r-object-unified-service-test-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&dir);
		std::fs::create_dir_all(&dir).unwrap();
		let mut model = crate::scene::build::ModelBuilder::new("Block");
		model.part(&crate::scene::build::PartSpec { name: "Block".into(), size: glam::Vec3::splat(2.0), ..Default::default() });
		let doc = model.into_document();
		let rbxm = dir.join("block.rbxm");
		let mut file = std::fs::File::create(&rbxm).unwrap();
		rbx_binary::to_writer(&mut file, &doc.dom, doc.dom.root().children()).unwrap();
		drop(file);

		let adapter = GpuAdapter::find().expect("a GPU (or software adapter)");
		let adapter_info = adapter.adapter.get_info();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig::new(&dir));
		let state = Arc::new_cyclic(|me| State {
			me: me.clone(),
			adapter,
			adapter_info,
			assets,
			awake: RwLock::new(None),
			waking: Mutex::new(()),
			wakes: AtomicU64::new(0),
			wake_ms: AtomicU64::new(0),
			last_wake: Mutex::new(Instant::now()),
			scenes: SceneCache::default(),
			gpu: crate::budget::GpuGate::default(),
			started: Instant::now(),
			last_activity: Mutex::new(Instant::now()),
			last_job: Mutex::new(Instant::now()),
			running: AtomicU64::new(0),
			done: AtomicU64::new(0),
			failed: AtomicU64::new(0),
			shutting_down: AtomicBool::new(false),
			build: "test-build".into(),
			warming: AtomicBool::new(false),
			state_dir: dir.clone(),
			offline: false,
			source: None,
			idle: Duration::from_secs(60),
			handed_over: AtomicBool::new(false),
			nonce: TEST_NONCE.into(),
			proof: TEST_PROOF.into(),
		});

		let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
		let port = listener.local_addr().unwrap().port();
		let server_state = state.clone();
		let server = std::thread::spawn(move || {
			for _ in 0..3 {
				let (stream, _) = listener.accept().unwrap();
				handle(&server_state, &stream).unwrap();
			}
		});

		// Each request waits as long as r-object's client gives a render: the first wakes the dormant service, which
		// makes its GPU device and every pipeline (longer than 30 s on CI's software adapter).

		// 1. Offline request on an uncached asset id is refused locally with an offline error.
		let missing_job = serde_json::json!({
			"input": "rbxassetid://999999999999",
			"views": [{ "name": "front", "width": 32, "height": 32, "msaa": 1, "bloom": false, "background": { "color": [0.0, 0.0, 0.0] } }],
			"noPng": true,
		});
		let (status, body) = http::request_as(port, "POST", "/render", "X-R-Object: 1\r\nX-R-Object-Token: test-proof\r\nX-R-Object-Offline: 1", missing_job.to_string().as_bytes(), client::RENDER_TIMEOUT).unwrap();
		assert_eq!(status, 400, "uncached asset under X-R-Object-Offline must fail: {}", String::from_utf8_lossy(&body));
		assert!(String::from_utf8_lossy(&body).to_ascii_lowercase().contains("offline"), "error should mention offline: {}", String::from_utf8_lossy(&body));

		// 2. Old-client request (X-R-Object: 1 only, no X-R-Object-Offline) renders a local scene and caches it.
		let local_job = serde_json::json!({
			"input": rbxm,
			"views": [{ "name": "front", "width": 32, "height": 32, "msaa": 1, "bloom": false, "background": { "color": [0.0, 0.0, 0.0] } }],
			"noPng": true,
		});
		let (status, body) = http::request_as(port, "POST", "/render", "X-R-Object: 1\r\nX-R-Object-Token: test-proof", local_job.to_string().as_bytes(), client::RENDER_TIMEOUT).unwrap();
		assert_eq!(status, 200, "old-client online render failed: {}", String::from_utf8_lossy(&body));
		let first: serde_json::Value = serde_json::from_slice(&body).unwrap();
		assert_eq!(first["timings"]["sceneCached"], false);

		// 3. Offline request on the same local scene hits the exact same SceneCache and Renderer.
		let (status, body) = http::request_as(port, "POST", "/render", "X-R-Object: 1\r\nX-R-Object-Token: test-proof\r\nX-R-Object-Offline: 1", local_job.to_string().as_bytes(), client::RENDER_TIMEOUT).unwrap();
		assert_eq!(status, 200, "offline render failed: {}", String::from_utf8_lossy(&body));
		let second: serde_json::Value = serde_json::from_slice(&body).unwrap();
		assert_eq!(second["timings"]["sceneCached"], true, "online and offline must share SceneCache: {second}");
		assert_eq!(state.wakes.load(Ordering::SeqCst), 1, "the first job's wake made the device every later job drew on");

		server.join().unwrap();
		drop(state);
		let _ = std::fs::remove_dir_all(&dir);
	}

	/// Jobs run on so many threads at once and the rest wait their turn, in the order they came; a
	/// thread stays for the next job, and ends once none comes within its keep.
	#[test]
	fn jobs_past_the_job_threads_wait_their_turn() {
		assert_eq!(job_threads_from(None, 8), 16);
		assert_eq!((job_threads_from(None, 1), job_threads_from(None, 2), job_threads_from(None, 4), job_threads_from(None, 32)), (4, 4, 8, 16));
		assert_eq!((job_threads_from(Some(" 3 "), 8), job_threads_from(Some("0"), 8), job_threads_from(Some("many"), 2)), (3, 16, 4));

		// three jobs for two threads: two run side by side, the third only once one of them ends
		let open = Arc::new((Mutex::new(false), parking_lot::Condvar::new()));
		let (running, most, started, ended) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
		let workers = {
			let (open, running, most, started, ended) = (open.clone(), running.clone(), most.clone(), started.clone(), ended.clone());
			Workers::new(2, usize::MAX, Duration::from_millis(150), move |_: usize| {
				started.fetch_add(1, Ordering::SeqCst);
				most.fetch_max(running.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
				let mut opened = open.0.lock();
				while !*opened {
					open.1.wait(&mut opened);
				}
				drop(opened);
				running.fetch_sub(1, Ordering::SeqCst);
				ended.fetch_add(1, Ordering::SeqCst);
			})
		};
		let until = |what: &dyn Fn() -> bool| {
			let deadline = Instant::now() + Duration::from_secs(20);
			while !what() {
				assert!(Instant::now() < deadline, "waited 20 s");
				std::thread::sleep(Duration::from_millis(2));
			}
		};
		for job in 0..3 {
			workers.take(job).unwrap();
		}
		until(&|| running.load(Ordering::SeqCst) == 2);
		std::thread::sleep(Duration::from_millis(100));
		assert_eq!(started.load(Ordering::SeqCst), 2, "the third job started beside the two the threads take");
		assert_eq!(JOBS_WAITING.load(Ordering::Relaxed).min(1), 1, "the third job waits its turn");
		assert!(!workers.resting());
		*open.0.lock() = true;
		open.1.notify_all();
		until(&|| ended.load(Ordering::SeqCst) == 3);
		assert_eq!(most.load(Ordering::SeqCst), 2);
		// the threads stay for the next job, then end; a job after that has a thread again
		until(&|| workers.resting());
		until(&|| workers.inner.lock().threads == 0);
		workers.take(3).unwrap();
		until(&|| ended.load(Ordering::SeqCst) == 4);

		// one thread: every job in the order it came
		let order = Arc::new(Mutex::new(Vec::new()));
		let one = {
			let order = order.clone();
			Workers::new(1, usize::MAX, Duration::from_millis(50), move |job: usize| {
				std::thread::sleep(Duration::from_millis(5));
				order.lock().push(job);
			})
		};
		for job in 0..8 {
			one.take(job).unwrap();
		}
		until(&|| order.lock().len() == 8);
		assert_eq!(*order.lock(), (0..8).collect::<Vec<_>>());
		// a job that panics fails alone: the thread goes on to the next
		let ran = Arc::new(AtomicUsize::new(0));
		let fails = {
			let ran = ran.clone();
			Workers::new(1, usize::MAX, Duration::from_millis(50), move |job: usize| {
				ran.fetch_add(1, Ordering::SeqCst);
				assert!(job != 0, "the first job fails");
			})
		};
		fails.take(0).unwrap();
		fails.take(1).unwrap();
		until(&|| ran.load(Ordering::SeqCst) == 2 && fails.resting());
	}

	/// A service that is leaving does not run a job its client sent unasked ([`UNASKED`]): it says it
	/// is leaving, before it reads the job at all, and the client goes to the service that stays. A job
	/// asked for it takes as before, and a service that stays takes both.
	#[test]
	fn a_leaving_service_refuses_a_job_sent_unasked() {
		let dir = std::env::temp_dir().join(format!("r-object-service-leaving-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&dir);
		std::fs::create_dir_all(&dir).unwrap();
		let adapter = GpuAdapter::find().expect("a GPU (or software adapter)");
		let adapter_info = adapter.adapter.get_info();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig::new(&dir));
		let state = Arc::new_cyclic(|me| State {
			me: me.clone(),
			adapter,
			adapter_info,
			assets,
			awake: RwLock::new(None),
			waking: Mutex::new(()),
			wakes: AtomicU64::new(0),
			wake_ms: AtomicU64::new(0),
			last_wake: Mutex::new(Instant::now()),
			scenes: SceneCache::default(),
			gpu: crate::budget::GpuGate::default(),
			started: Instant::now(),
			last_activity: Mutex::new(Instant::now()),
			last_job: Mutex::new(Instant::now()),
			running: AtomicU64::new(0),
			done: AtomicU64::new(0),
			failed: AtomicU64::new(0),
			shutting_down: AtomicBool::new(true),
			build: "test-build".into(),
			warming: AtomicBool::new(false),
			state_dir: dir.clone(),
			offline: false,
			source: None,
			idle: Duration::from_secs(60),
			handed_over: AtomicBool::new(false),
			nonce: TEST_NONCE.into(),
			proof: TEST_PROOF.into(),
		});
		let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
		let port = listener.local_addr().unwrap().port();
		let server_state = state.clone();
		let server = std::thread::spawn(move || {
			for _ in 0..4 {
				let (stream, _) = listener.accept().unwrap();
				answer(&server_state, &stream);
			}
		});
		// a batch of no jobs: taken or refused without a GPU device
		let batch = br#"{"jobs":[]}"#;
		let unasked = format!("X-R-Object: 1\r\nX-R-Object-Token: test-proof\r\n{UNASKED}: 1");
		let send = |header: &str, route: &str, body: &[u8]| {
			let (status, answer) = http::request_as(port, "POST", route, header, body, Duration::from_secs(20)).unwrap();
			(status, serde_json::from_slice::<serde_json::Value>(&answer).unwrap())
		};
		let (status, refusal) = send(&unasked, "/batch", batch);
		assert_eq!((status, &refusal["leaving"]), (503, &serde_json::Value::Bool(true)), "{refusal}");
		// refused before it is read: what follows the header need not even be a job
		let (status, refusal) = send(&unasked, "/render", b"not a job");
		assert_eq!((status, &refusal["leaving"]), (503, &serde_json::Value::Bool(true)), "{refusal}");
		assert_eq!(send("X-R-Object: 1\r\nX-R-Object-Token: test-proof", "/batch", batch), (200, serde_json::json!({ "results": [] })), "a job asked for is taken by a service that is leaving");
		state.shutting_down.store(false, Ordering::SeqCst);
		assert_eq!(send(&unasked, "/batch", batch), (200, serde_json::json!({ "results": [] })), "a service that stays takes a job sent unasked");
		server.join().unwrap();
		assert_eq!(state.wakes.load(Ordering::SeqCst), 0);
		drop(state);
		let _ = std::fs::remove_dir_all(&dir);
	}

	/// What asks about the service itself is told from a job by the start of its first line.
	#[test]
	fn a_request_about_the_service_is_told_from_a_job() {
		let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
		let port = listener.local_addr().unwrap().port();
		let asks = |first_line: &str| {
			let mut client = TcpStream::connect(("127.0.0.1", port)).unwrap();
			if !first_line.is_empty() {
				std::io::Write::write_all(&mut client, format!("{first_line} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").as_bytes()).unwrap();
			}
			let (stream, _) = listener.accept().unwrap();
			let control = control_request(&stream);
			// looked at, not taken: the request is still there to read
			if !first_line.is_empty() {
				let request = http::read_request(&stream).unwrap();
				assert_eq!(format!("{} {}", request.method, request.path), first_line);
			}
			control
		};
		assert!(asks("GET /health") && asks("POST /shutdown") && asks("POST /warm"));
		assert!(!asks("POST /render") && !asks("POST /video") && !asks("POST /batch"));
		// a connection that says nothing for now is a job's: it is read on a job thread
		let silent = Instant::now();
		assert!(!asks(""));
		assert!(silent.elapsed() < Duration::from_secs(2), "{:?}", silent.elapsed());
		// a first read that holds a part of the line is looked at again: the rest tells
		let in_parts = |first: &'static str, rest: &'static str| {
			let mut client = TcpStream::connect(("127.0.0.1", port)).unwrap();
			client.set_nodelay(true).unwrap();
			std::io::Write::write_all(&mut client, first.as_bytes()).unwrap();
			let (stream, _) = listener.accept().unwrap();
			// synchronize thread startup before starting CONTROL_LOOK so OS scheduling jitter
			// under parallel test load does not expire the peek window before the writer wakes
			let ready = Arc::new(std::sync::Barrier::new(2));
			let writer_ready = ready.clone();
			let writer = std::thread::spawn(move || {
				writer_ready.wait();
				std::thread::sleep(Duration::from_millis(10));
				std::io::Write::write_all(&mut client, format!("{rest} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").as_bytes()).unwrap();
				client
			});
			ready.wait();
			let control = control_request(&stream);
			let _client = writer.join().unwrap();
			let request = http::read_request(&stream).unwrap();
			assert_eq!(format!("{} {}", request.method, request.path), format!("{first}{rest}"));
			control
		};
		assert!(in_parts("POST /shu", "tdown") && in_parts("G", "ET /health") && in_parts("POST /w", "arm"));
		assert!(!in_parts("POST /", "render") && !in_parts("POST /v", "ideo") && !in_parts("P", "OST /batch"));
	}

	/// A dormant test service: no device until a job, `build` its build.
	fn dormant_state(dir: &Path, build: &str) -> Arc<State> {
		let adapter = GpuAdapter::find().expect("a GPU (or software adapter)");
		let adapter_info = adapter.adapter.get_info();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(dir) });
		Arc::new_cyclic(|me| State {
			me: me.clone(),
			adapter,
			adapter_info,
			assets,
			awake: RwLock::new(None),
			waking: Mutex::new(()),
			wakes: AtomicU64::new(0),
			wake_ms: AtomicU64::new(0),
			last_wake: Mutex::new(Instant::now()),
			scenes: SceneCache::default(),
			gpu: crate::budget::GpuGate::default(),
			started: Instant::now(),
			last_activity: Mutex::new(Instant::now()),
			last_job: Mutex::new(Instant::now()),
			running: AtomicU64::new(0),
			done: AtomicU64::new(0),
			failed: AtomicU64::new(0),
			shutting_down: AtomicBool::new(false),
			build: build.into(),
			warming: AtomicBool::new(false),
			state_dir: dir.to_path_buf(),
			offline: true,
			source: None,
			idle: Duration::from_secs(60),
			handed_over: AtomicBool::new(false),
			nonce: TEST_NONCE.into(),
			proof: TEST_PROOF.into(),
		})
	}

	/// A `/batch` runs its jobs within the service's job limit, its own place in it included: with two
	/// job threads, eight jobs of one batch never run more than two at once, and every one is answered
	/// in its place. (A thread for each started before: all eight counted running while the first made
	/// the device.)
	#[test]
	fn a_batch_runs_within_the_job_limit() {
		let dir = std::env::temp_dir().join(format!("r-object-service-batch-limit-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&dir);
		std::fs::create_dir_all(&dir).unwrap();
		let mut model = crate::scene::build::ModelBuilder::new("Block");
		model.part(&crate::scene::build::PartSpec { name: "Block".into(), size: glam::Vec3::splat(2.0), ..Default::default() });
		let rbxm = dir.join("block.rbxm");
		std::fs::write(&rbxm, model.to_rbxm().unwrap()).unwrap();
		let state = dormant_state(&dir, "test-batch-limit");
		let workers = {
			let state = state.clone();
			Workers::new(2, usize::MAX, Duration::from_millis(200), move |stream: TcpStream| answer(&state, &stream))
		};
		let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
		let port = listener.local_addr().unwrap().port();
		let accepting = {
			let workers = workers.clone();
			std::thread::spawn(move || {
				let (stream, _) = listener.accept().unwrap();
				workers.take(stream).ok().unwrap();
			})
		};
		// the most jobs counted running at once, and the most threads of the pool running anything
		let over = Arc::new(AtomicBool::new(false));
		let watching = {
			let (state, workers, over) = (state.clone(), workers.clone(), over.clone());
			std::thread::spawn(move || {
				let (mut jobs, mut threads) = (0, 0);
				while !over.load(Ordering::SeqCst) {
					jobs = jobs.max(state.running.load(Ordering::SeqCst));
					threads = threads.max(workers.running());
					std::thread::sleep(Duration::from_micros(200));
				}
				(jobs, threads)
			})
		};
		let jobs: Vec<serde_json::Value> = (0..8)
			.map(|index| {
				serde_json::json!({
					"input": rbxm,
					"out": dir.join(format!("out-{index}")),
					"views": [{ "name": "front", "width": 32 + index, "height": 32, "msaa": 1, "bloom": false, "background": { "color": [0.0, 0.0, 0.0] } }],
					"noPng": true,
				})
			})
			.collect();
		let body = serde_json::json!({ "jobs": jobs }).to_string();
		let (status, answer) = http::request_as(port, "POST", "/batch", "X-R-Object: 1\r\nX-R-Object-Token: test-proof\r\nX-R-Object-Offline: 1", body.as_bytes(), client::RENDER_TIMEOUT).unwrap();
		over.store(true, Ordering::SeqCst);
		let (most_jobs, most_threads) = watching.join().unwrap();
		accepting.join().unwrap();
		assert_eq!(status, 200, "{}", String::from_utf8_lossy(&answer));
		let answer: serde_json::Value = serde_json::from_slice(&answer).unwrap();
		let results = answer["results"].as_array().unwrap();
		assert_eq!(results.len(), 8);
		for (index, result) in results.iter().enumerate() {
			assert_eq!(result["views"][0]["width"], 32 + index as u64, "each job answered in its place: {result}");
		}
		assert_eq!(state.done.load(Ordering::SeqCst), 8);
		assert!(most_jobs <= 2 && most_threads <= 2, "{most_jobs} jobs on {most_threads} threads ran at once past the limit of 2");
		assert_eq!(most_jobs, 2, "the batch's jobs ran side by side on the room the limit had");
		let deadline = Instant::now() + Duration::from_secs(20);
		while !workers.resting() {
			assert!(Instant::now() < deadline, "the pool never came to rest");
			std::thread::sleep(Duration::from_millis(2));
		}
		drop(workers);
		drop(state);
		let _ = std::fs::remove_dir_all(&dir);
	}

	/// The helpers of an item that is many jobs come out of the pool's limit, and what came before
	/// keeps its turn: never more threads running than the limit, no job run twice or left out, and a
	/// pool of one thread runs a batch's jobs one after the other on that thread.
	#[test]
	fn a_batch_s_helpers_are_lent_from_the_limit() {
		let (running, most, ran) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)), Arc::new(Mutex::new(Vec::new())));
		let job = {
			let (running, most, ran) = (running.clone(), most.clone(), ran.clone());
			move |id: usize| {
				most.fetch_max(running.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
				std::thread::sleep(Duration::from_millis(25));
				ran.lock().push(id);
				running.fetch_sub(1, Ordering::SeqCst);
				id
			}
		};
		for limit in [1usize, 2, 3, 5] {
			most.store(0, Ordering::SeqCst);
			ran.lock().clear();
			let answers = Arc::new(Mutex::new(Vec::new()));
			let workers = {
				let (job, answers) = (job.clone(), answers.clone());
				// an item under 100 is a job; one from 100 a batch of twelve jobs
				Workers::new(limit, usize::MAX, Duration::from_millis(100), move |item: usize| {
					if item < 100 {
						job(item);
					} else {
						let results = side_by_side(12, |index| job(item * 100 + index));
						answers.lock().push((item, results));
					}
				})
			};
			// two batches at once (each holds a thread and may wait for no other) among plain jobs
			for item in [0, 100, 1, 101, 2, 3] {
				workers.take(item).unwrap();
			}
			let deadline = Instant::now() + Duration::from_secs(60);
			while !(workers.resting() && ran.lock().len() == 4 + 24) {
				assert!(Instant::now() < deadline, "limit {limit}: {} of 28 jobs ran", ran.lock().len());
				std::thread::sleep(Duration::from_millis(2));
			}
			assert!(most.load(Ordering::SeqCst) <= limit, "limit {limit}: {} ran at once", most.load(Ordering::SeqCst));
			if limit > 1 {
				assert_eq!(most.load(Ordering::SeqCst), limit, "limit {limit}: the room there was is used");
			}
			let mut all = ran.lock().clone();
			all.sort();
			all.dedup();
			assert_eq!(all.len(), 28, "limit {limit}: every job once");
			for (item, results) in answers.lock().iter() {
				assert_eq!(*results, (0..12).map(|index| Some(item * 100 + index)).collect::<Vec<_>>(), "limit {limit}: the answers in the jobs' order");
			}
		}
		// on no pool's thread: within the count it is given, and a job that panics fails alone
		let results = side_by_side(5, |index| {
			assert!(index != 3, "the fourth job fails");
			index
		});
		assert_eq!(results, [Some(0), Some(1), Some(2), None, Some(4)]);
		assert!(side_by_side(0, |index| index).is_empty());
	}

	/// As many connections wait for a job thread as the queue holds; one more is given back, to be
	/// refused, and the refusal is an answer its client reads.
	#[test]
	fn connections_past_the_queue_are_refused() {
		assert_eq!((job_queue_from(None), job_queue_from(Some(" 7 ")), job_queue_from(Some("0")), job_queue_from(Some("x"))), (1024, 7, 1024, 1024));
		let open = Arc::new((Mutex::new(false), parking_lot::Condvar::new()));
		let workers = {
			let open = open.clone();
			Workers::new(1, 2, Duration::from_millis(50), move |_: usize| {
				let mut opened = open.0.lock();
				while !*opened {
					open.1.wait(&mut opened);
				}
			})
		};
		let deadline = Instant::now() + Duration::from_secs(20);
		workers.take(0).unwrap();
		while workers.running() != 1 || !workers.inner.lock().waiting.is_empty() {
			assert!(Instant::now() < deadline);
			std::thread::sleep(Duration::from_millis(1));
		}
		// one runs, two wait, the fourth is given back
		assert_eq!((workers.take(1), workers.take(2), workers.take(3)), (Ok(()), Ok(()), Err(3)));
		*open.0.lock() = true;
		open.1.notify_all();
		while !workers.resting() {
			assert!(Instant::now() < deadline);
			std::thread::sleep(Duration::from_millis(1));
		}
		assert_eq!(workers.take(4), Ok(()));

		// the refusal: a 503 the client reads though its job was never read, taken by r-object's client as a
		// service that does not take the job (it draws in its own process)
		let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
		let port = listener.local_addr().unwrap().port();
		let server = std::thread::spawn(move || {
			let mut refused = Refused::default();
			for _ in 0..3 {
				let (stream, _) = listener.accept().unwrap();
				refused.refuse(stream, 2);
			}
			refused
		});
		let body = vec![b'{'; 1 << 16];
		for _ in 0..3 {
			let (status, answer) = http::request_hearing(port, "POST", "/render", "X-R-Object: 1\r\nX-R-Object-Token: test-proof", &body, Duration::from_secs(10), &mut |_| {}).expect("the refusal is read");
			let answer: serde_json::Value = serde_json::from_slice(&answer).unwrap();
			assert_eq!((status, &answer["busy"]), (503, &serde_json::Value::Bool(true)), "{answer}");
		}
		assert!(server.join().unwrap().kept.len() <= Refused::KEPT);
	}

	/// A job that names the service it was sent for ([`GENERATION`]) is run by that service alone:
	/// another (the next listener on a dead service's port) answers 409 before it reads the job as
	/// one. A job that names none is taken as before.
	#[test]
	fn a_job_sent_for_another_service_is_refused_unrun() {
		let dir = std::env::temp_dir().join(format!("r-object-service-generation-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&dir);
		std::fs::create_dir_all(&dir).unwrap();
		let state = dormant_state(&dir, "test-generation");
		let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
		let port = listener.local_addr().unwrap().port();
		let server_state = state.clone();
		let server = std::thread::spawn(move || {
			for _ in 0..6 {
				let (stream, _) = listener.accept().unwrap();
				answer(&server_state, &stream);
			}
		});
		let send = |generation: Option<String>, route: &str, body: &[u8]| {
			let header = match generation {
				Some(generation) => format!("X-R-Object: 1\r\nX-R-Object-Token: test-proof\r\n{GENERATION}: {generation}"),
				None => "X-R-Object: 1\r\nX-R-Object-Token: test-proof".to_string(),
			};
			let (status, answer) = http::request_as(port, "POST", route, &header, body, Duration::from_secs(20)).unwrap();
			(status, serde_json::from_slice::<serde_json::Value>(&answer).unwrap())
		};
		let batch = br#"{"jobs":[]}"#;
		let mine = generation_of("test-generation", std::process::id(), started_at());
		// another build's, another process's, another start's: each refused, whatever follows the header
		for other in [generation_of("other-build", std::process::id(), started_at()), generation_of("test-generation", std::process::id() + 1, started_at()), generation_of("test-generation", std::process::id(), started_at() + 5)] {
			let (status, refusal) = send(Some(other), "/render", b"not a job");
			assert_eq!((status, &refusal["stale"]), (409, &serde_json::Value::Bool(true)), "{refusal}");
		}
		assert_eq!(state.running.load(Ordering::SeqCst) + state.done.load(Ordering::SeqCst) + state.failed.load(Ordering::SeqCst), 0, "nothing of a refused job ran");
		assert_eq!(send(Some(mine), "/batch", batch), (200, serde_json::json!({ "results": [] })), "the service meant takes the job");
		assert_eq!(send(None, "/batch", batch), (200, serde_json::json!({ "results": [] })), "a job that names no service is taken");
		// what asks about the service is answered whatever it names
		let (status, _) = http::request_as(port, "GET", "/health", &format!("X-R-Object: 1\r\nX-R-Object-Token: test-proof\r\n{GENERATION}: other"), b"", Duration::from_secs(20)).unwrap();
		assert_eq!(status, 200);
		server.join().unwrap();
		assert_eq!(state.wakes.load(Ordering::SeqCst), 0);
		drop(state);
		let _ = std::fs::remove_dir_all(&dir);
	}

	/// Who sent a request is told from its head, before any of its body is read: a web page's plain POST
	/// (no X-R-Object: a page cannot send it unasked), a job whose Host is not this machine's (a page's own
	/// name rebound to 127.0.0.1) and a stranger's over-limit body are each refused with nothing of
	/// their body sent. A head that does not end within MAX_HEAD bytes is refused once that much came,
	/// and a job nested deeper than serde_json follows is answered with an error.
	#[test]
	fn a_request_is_judged_by_its_head_before_its_body_is_read() {
		let dir = std::env::temp_dir().join(format!("r-object-service-head-first-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&dir);
		std::fs::create_dir_all(&dir).unwrap();
		let state = dormant_state(&dir, "test-head-first");
		let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
		let port = listener.local_addr().unwrap().port();
		let server_state = state.clone();
		let server = std::thread::spawn(move || {
			for _ in 0..7 {
				let (stream, _) = listener.accept().unwrap();
				answer(&server_state, &stream);
			}
		});
		// `head` sent, and nothing more: the status the service answers with (0: none within 10 s, as a
		// service that waits for the body announced)
		let send_head = |head: &str| -> (u16, String) {
			let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
			stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
			let _ = std::io::Write::write_all(&mut stream, head.as_bytes());
			let mut answer = Vec::new();
			let _ = std::io::Read::read_to_end(&mut stream, &mut answer);
			let answer = String::from_utf8_lossy(&answer).into_owned();
			(answer.split_whitespace().nth(1).and_then(|code| code.parse().ok()).unwrap_or(0), answer)
		};
		let huge = 400usize << 20;
		let page = format!("POST /render HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://page.example\r\nSec-Fetch-Site: cross-site\r\nContent-Type: text/plain\r\nContent-Length: {huge}\r\n\r\n");
		let rebound = format!("POST /render HTTP/1.1\r\nHost: rebound.example:{port}\r\nX-R-Object: 1\r\nX-R-Object-Token: test-proof\r\nContent-Length: {huge}\r\n\r\n");
		let over = format!("POST /video HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: {}\r\n\r\n", http::MAX_BODY + 1);
		for (what, head) in [("a web page's POST", &page), ("a job for another host", &rebound), ("a stranger's body over the limit", &over)] {
			let (status, answer) = send_head(head);
			assert_eq!(status, 403, "{what} is refused from its head, its body unsent: {answer:?}");
		}
		// a request line that never ends, and headers that together run past the limit
		let (status, answer) = send_head(&format!("POST /{} HTTP/1.1", "a".repeat(http::MAX_HEAD + 1024)));
		assert_eq!(status, 431, "{answer:?}");
		let padding: String = (0..70).map(|index| format!("X-Pad-{index}: {}\r\n", "b".repeat(1000))).collect();
		let (status, answer) = send_head(&format!("GET /health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-R-Object: 1\r\nX-R-Object-Token: test-proof\r\n{padding}\r\n"));
		assert_eq!(status, 431, "{answer:?}");
		// a job nested past serde_json's recursion limit is an error, not a stack overflow
		let nested = format!(r#"{{"input":"x","playback":{{"actions":[{{"at":0,"target":"x","set":{{"Transparency":{}{}}}}}]}}}}"#, "[".repeat(100_000), "]".repeat(100_000));
		let (status, body) = http::request_as(port, "POST", "/render", "X-R-Object: 1\r\nX-R-Object-Token: test-proof", nested.as_bytes(), Duration::from_secs(20)).unwrap();
		assert_eq!(status, 500, "{}", String::from_utf8_lossy(&body));
		assert!(String::from_utf8_lossy(&body).contains("recursion limit exceeded"), "{}", String::from_utf8_lossy(&body));
		let (status, _) = http::request_as(port, "GET", "/health", "X-R-Object: 1\r\nX-R-Object-Token: test-proof", b"", Duration::from_secs(20)).unwrap();
		assert_eq!(status, 200, "the service answers on");
		server.join().unwrap();
		assert_eq!((state.running.load(Ordering::SeqCst), state.done.load(Ordering::SeqCst), state.wakes.load(Ordering::SeqCst)), (0, 0, 0), "nothing of a refused request ran");
		drop(state);
		let _ = std::fs::remove_dir_all(&dir);
	}

	/// A request needs the service's proof of this account's token ([`token`]), told from its head: one
	/// without it (a client older than its service) or with another (made with another token, or for
	/// another service) is refused before any of its body is read, here a job of 400 MiB that never
	/// comes, with the service's nonce; a web page's is refused as before, the proof notwithstanding,
	/// and without the nonce. With the proof, it is answered.
	#[test]
	fn a_request_needs_the_services_proof_told_from_its_head() {
		let dir = std::env::temp_dir().join(format!("r-object-service-proof-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&dir);
		std::fs::create_dir_all(&dir).unwrap();
		let state = dormant_state(&dir, "test-proof");
		let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
		let port = listener.local_addr().unwrap().port();
		let server_state = state.clone();
		let server = std::thread::spawn(move || {
			for _ in 0..5 {
				let (stream, _) = listener.accept().unwrap();
				answer(&server_state, &stream);
			}
		});
		let send_head = |head: &str| -> (u16, serde_json::Value) {
			let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
			stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
			let _ = std::io::Write::write_all(&mut stream, head.as_bytes());
			let mut answer = Vec::new();
			let _ = std::io::Read::read_to_end(&mut stream, &mut answer);
			let answer = String::from_utf8_lossy(&answer).into_owned();
			let status = answer.split_whitespace().nth(1).and_then(|code| code.parse().ok()).unwrap_or(0);
			(status, answer.split_once("\r\n\r\n").and_then(|(_, body)| serde_json::from_str(body).ok()).unwrap_or_default())
		};
		let huge = 400usize << 20;
		let job = |proof: &str| format!("POST /render HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-R-Object: 1\r\n{proof}Content-Type: application/json\r\nContent-Length: {huge}\r\n\r\n");
		let (status, answer) = send_head(&job(""));
		assert_eq!(status, 403, "{answer}");
		assert!(answer["error"].as_str().unwrap().contains("so update it"), "{answer}");
		assert_eq!(answer["nonce"], TEST_NONCE);
		for wrong in [token::proof(&"ab".repeat(32), port, TEST_NONCE), "test-proo".to_string()] {
			let (status, answer) = send_head(&job(&format!("{}: {wrong}\r\n", token::HEADER)));
			assert_eq!(status, 403, "{answer}");
			assert!(answer["error"].as_str().unwrap().contains("not this render service's"), "{answer}");
		}
		let page = format!("POST /render HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://page.example\r\n{}: {TEST_PROOF}\r\nContent-Type: text/plain\r\nContent-Length: {huge}\r\n\r\n", token::HEADER);
		let (status, answer) = send_head(&page);
		assert_eq!(status, 403, "{answer}");
		assert!(answer.get("nonce").is_none(), "a page learns nothing: {answer}");
		let (status, answer) = send_head(&format!("GET /health HTTP/1.1\r\nHost: localhost:{port}\r\nX-R-Object: 1\r\n{}: {TEST_PROOF}\r\n\r\n", token::HEADER));
		assert_eq!(status, 200, "{answer}");
		assert_eq!(answer["build"], "test-proof");
		server.join().unwrap();
		assert_eq!((state.running.load(Ordering::SeqCst), state.done.load(Ordering::SeqCst), state.wakes.load(Ordering::SeqCst)), (0, 0, 0), "nothing of a refused request ran");
		drop(state);
		let _ = std::fs::remove_dir_all(&dir);
	}

	/// A `/warm` whose answer cannot be written begins no burst and leaves the service free to begin
	/// the next one asked for.
	#[test]
	fn a_warm_up_whose_answer_fails_leaves_the_next_one_free() {
		let dir = std::env::temp_dir().join(format!("r-object-service-warm-flag-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&dir);
		std::fs::create_dir_all(&dir).unwrap();
		let state = dormant_state(&dir, "test-warm-flag");
		let told = std::cell::Cell::new(None);
		assert!(begin_warm(&state, |warming| Err(anyhow::anyhow!("the caller is gone ({warming})"))).is_err());
		assert!(!state.warming.load(Ordering::SeqCst), "a burst that never began is not under way");
		// the next one begins, and one asked for while it runs does not
		let tell = |warming: bool| -> anyhow::Result<()> {
			told.set(Some(warming));
			Ok(())
		};
		assert!(begin_warm(&state, tell).unwrap());
		assert_eq!(told.get(), Some(true));
		assert!(!begin_warm(&state, tell).unwrap());
		assert_eq!(told.get(), Some(false));
		// an answer that fails for a burst that did not begin leaves the one under way alone
		assert!(begin_warm(&state, |_| Err(anyhow::anyhow!("gone"))).is_err());
		assert!(state.warming.load(Ordering::SeqCst));
		state.warming.store(false, Ordering::SeqCst);
		// none while a job draws
		state.running.store(1, Ordering::SeqCst);
		assert!(!begin_warm(&state, |_| Ok(())).unwrap());
		assert!(!state.warming.load(Ordering::SeqCst));
		drop(state);
		let _ = std::fs::remove_dir_all(&dir);
	}

	#[test]
	fn what_a_job_says_reaches_its_client_ahead_of_the_answer() {
		// a job waiting for memory said so only to serve.log, while its caller saw nothing for minutes
		let (port, server) = serve_once(&["render of a waits for memory: ...", "render of a starts after 3.0 s in the queue"]);
		let (answer, heard) = send(port, "X-R-Object: 1\r\nX-R-Object-Token: test-proof\r\nX-R-Object-Notes: 1\r\nX-R-Object-Setting: R_OBJECT_MEMORY_WAIT=5\r\nX-R-Object-Setting: PATH=x", Duration::from_secs(10));
		assert_eq!(answer.unwrap(), (200, br#"{"ok":true}"#.to_vec()));
		assert_eq!(heard, ["render of a waits for memory: ...", "render of a starts after 3.0 s in the queue"]);
		// the client's settings are its job's (only those a caller may give)
		assert_eq!(server.join().unwrap().as_deref(), Some("5"));
		// a client that asks for no notes, or a job that says nothing, gets the plain answer
		for (notes, header) in [(&["unheard"][..], "X-R-Object: 1\r\nX-R-Object-Token: test-proof"), (&[][..], "X-R-Object: 1\r\nX-R-Object-Token: test-proof\r\nX-R-Object-Notes: 1")] {
			let (port, server) = serve_once(notes);
			let (answer, heard) = send(port, header, Duration::from_secs(10));
			assert_eq!(answer.unwrap(), (200, br#"{"ok":true}"#.to_vec()));
			assert!(heard.is_empty());
			assert_eq!(server.join().unwrap(), None);
		}
	}

	#[test]
	fn an_unanswered_request_says_how() {
		// sent, then the service went away (a crash) or gave no answer in time
		let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
		let port = listener.local_addr().unwrap().port();
		let server = std::thread::spawn(move || {
			let (stream, _) = listener.accept().unwrap();
			http::read_request(&stream).unwrap();
			drop(stream);
			let (stream, _) = listener.accept().unwrap();
			http::read_request(&stream).unwrap();
			std::thread::sleep(Duration::from_millis(1500));
		});
		assert!(matches!(send(port, "X-R-Object: 1\r\nX-R-Object-Token: test-proof", Duration::from_secs(10)).0, Err(http::Unanswered::Closed(_))));
		assert!(matches!(send(port, "X-R-Object: 1\r\nX-R-Object-Token: test-proof", Duration::from_millis(300)).0, Err(http::Unanswered::TimedOut)));
		server.join().unwrap();
		// nothing listening: not sent, which may be sent again
		assert!(matches!(send(port, "X-R-Object: 1\r\nX-R-Object-Token: test-proof", Duration::from_secs(1)).0, Err(http::Unanswered::NotSent(_))));
	}

	#[test]
	fn a_service_sees_its_client_go() {
		let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
		let port = listener.local_addr().unwrap().port();
		let client = std::thread::spawn(move || {
			let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
			std::io::Write::write_all(&mut stream, b"POST /render HTTP/1.1\r\nHost: 127.0.0.1\r\nX-R-Object: 1\r\nX-R-Object-Token: test-proof\r\nContent-Length: 2\r\n\r\n{}").unwrap();
			std::thread::sleep(Duration::from_millis(300));
		});
		let (stream, _) = listener.accept().unwrap();
		http::read_request(&stream).unwrap();
		assert!(!http::closed(&stream), "the client is there");
		client.join().unwrap();
		let deadline = Instant::now() + Duration::from_secs(5);
		while !http::closed(&stream) {
			assert!(Instant::now() < deadline, "the client's end was never seen");
			std::thread::sleep(Duration::from_millis(20));
		}
	}

	/// A service started with `--offline` keeps every request offline even without `X-R-Object-Offline: 1`,
	/// exercising `request_offline`'s `state.offline ||` branch through `counted`.
	#[test]
	fn service_started_offline_keeps_requests_offline_without_header() {
		let dir = std::env::temp_dir().join(format!("r-object-service-offline-flag-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&dir);
		std::fs::create_dir_all(&dir).unwrap();
		let adapter = GpuAdapter::find().expect("a GPU (or software adapter)");
		let adapter_info = adapter.adapter.get_info();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: false, ..r_object_assets::AssetConfig::new(&dir) });
		let state = Arc::new_cyclic(|me| State {
			me: me.clone(),
			adapter,
			adapter_info,
			assets,
			awake: RwLock::new(None),
			waking: Mutex::new(()),
			wakes: AtomicU64::new(0),
			wake_ms: AtomicU64::new(0),
			last_wake: Mutex::new(Instant::now()),
			scenes: SceneCache::default(),
			gpu: crate::budget::GpuGate::default(),
			started: Instant::now(),
			last_activity: Mutex::new(Instant::now()),
			last_job: Mutex::new(Instant::now()),
			running: AtomicU64::new(0),
			done: AtomicU64::new(0),
			failed: AtomicU64::new(0),
			shutting_down: AtomicBool::new(false),
			build: "test-offline-build".into(),
			warming: AtomicBool::new(false),
			state_dir: dir.clone(),
			offline: true,
			source: None,
			idle: Duration::from_secs(60),
			handed_over: AtomicBool::new(false),
			nonce: TEST_NONCE.into(),
			proof: TEST_PROOF.into(),
		});
		let plain_request = http::Request { method: "POST".into(), path: "/render".into(), headers: vec![("x-r-object".into(), "1".into())], body: Vec::new() };
		let offline = request_offline(&state, &plain_request);
		assert!(offline, "service started with offline=true must treat requests without X-R-Object-Offline as offline");
		let (status, body) = counted(&state, offline, |renderer| Ok(serde_json::json!({ "offline": renderer.assets.offline() })));
		assert_eq!(status, 200);
		assert_eq!(body["offline"], true, "counted must dispatch to the offline renderer when state.offline is true");
		drop(state);
		let _ = std::fs::remove_dir_all(&dir);
	}

	/// A legacy `+offline` successor detects when the unified service for its build is live and ready,
	/// and does not mistake a shutting-down or unified service as superseded.
	#[test]
	fn legacy_offline_successor_detects_live_unified_service() {
		assert_eq!(unified_build_for_legacy_offline("0.1.0-1-2+offline").as_deref(), Some("0.1.0-1-2"));
		assert_eq!(unified_build_for_legacy_offline("0.1.0-1-2+deadbeef+offline").as_deref(), Some("0.1.0-1-2+deadbeef"));
		assert_eq!(unified_build_for_legacy_offline("0.1.0-1-2"), None);

		let state_dir = std::env::temp_dir().join(format!("r-object-legacy-offline-retire-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&state_dir);
		std::fs::create_dir_all(services_dir(&state_dir)).unwrap();

		let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
		let port = listener.local_addr().unwrap().port();
		let server = std::thread::spawn(move || {
			for body in [br#"{"ok":true,"shuttingDown":false}"#.as_slice(), br#"{"ok":true,"shuttingDown":true}"#.as_slice()] {
				let (stream, _) = listener.accept().unwrap();
				let _ = http::read_request(&stream);
				let _ = http::write_response(&stream, 200, "application/json", body);
			}
		});
		let info = ServiceInfo { port, pid: std::process::id(), build: "0.1.0-1-2".into(), started: unix_now(), source: None, nonce: String::new() };
		std::fs::write(build_info_path(&state_dir, &info.build), serde_json::to_string(&info).unwrap()).unwrap();

		assert!(legacy_offline_superseded(&state_dir, "0.1.0-1-2+offline"), "live unified service must supersede legacy +offline");
		assert!(!legacy_offline_superseded(&state_dir, "0.1.0-1-2"), "unified service must never supersede itself");
		assert!(!legacy_offline_superseded(&state_dir, "0.1.0-1-2+offline"), "shutting-down unified service must not supersede legacy +offline");

		server.join().unwrap();
		let _ = std::fs::remove_dir_all(&state_dir);
	}

	/// Request bodies over the old 64 MiB limit stream cleanly through `http::read_request`, and
	/// early server refusals deliver their HTTP error response cleanly without dropping the client
	/// with a reset while body bytes are still in flight.
	#[test]
	fn large_bodies_stream_and_early_refusals_deliver_their_reason() {
		let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
		let port = listener.local_addr().unwrap().port();
		let large_len = (65 << 20) + 123;
		let server = std::thread::spawn(move || {
			let (stream, _) = listener.accept().unwrap();
			let req = http::read_request(&stream).expect("65 MiB body must be accepted");
			assert_eq!(req.body.len(), large_len);
			assert_eq!(req.body[0], b'a');
			assert_eq!(req.body[large_len - 1], b'z');
			http::write_response(&stream, 200, "application/json", br#"{"ok":true}"#).unwrap();

			// Second request: reject early with 413 without reading the body and close cleanly.
			let (stream, _) = listener.accept().unwrap();
			http::write_response_and_close(&stream, 413, "application/json", br#"{"error":"refused for test"}"#).unwrap();
		});

		let mut payload = vec![b'x'; large_len];
		payload[0] = b'a';
		payload[large_len - 1] = b'z';
		let (status, body) = http::request_hearing(port, "POST", "/video", "X-R-Object: 1\r\nX-R-Object-Token: test-proof", &payload, Duration::from_secs(30), &mut |_| {}).expect("65 MiB request must succeed");
		assert_eq!(status, 200);
		assert_eq!(body, br#"{"ok":true}"#);

		let big_rejected = vec![b'y'; 4 << 20];
		let (status, body) = http::request_hearing(port, "POST", "/video", "X-R-Object: 1\r\nX-R-Object-Token: test-proof", &big_rejected, Duration::from_secs(10), &mut |_| {}).expect("client must read early refusal response");
		assert_eq!(status, 413);
		assert!(String::from_utf8_lossy(&body).contains("refused for test"), "{}", String::from_utf8_lossy(&body));
		server.join().unwrap();
	}

	/// Jobs passing `playbackFile` (with optional `playbackOverlay` / `playbackTime`) send only a
	/// small path payload over HTTP and load the playback file on the service side for both `/render`
	/// and `/video`.
	#[test]
	fn service_loads_playback_file_by_path_for_render_and_video() {
		let dir = std::env::temp_dir().join(format!("r-object-service-playback-file-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&dir);
		std::fs::create_dir_all(&dir).unwrap();
		let mut model = crate::scene::build::ModelBuilder::new("Scene");
		model.part(&crate::scene::build::PartSpec { name: "Block".into(), size: glam::Vec3::splat(2.0), color: [255, 0, 0], ..Default::default() });
		let rbxm = dir.join("scene.rbxm");
		std::fs::write(&rbxm, model.to_rbxm().unwrap()).unwrap();
		let playback_path = dir.join("playback.json");
		let playback_json = serde_json::json!({
			"time": 0.5,
			"actions": [{ "at": 0.25, "target": "Scene.Block", "set": { "Transparency": 1.0 } }]
		});
		std::fs::write(&playback_path, playback_json.to_string()).unwrap();

		let adapter = GpuAdapter::find().expect("a GPU (or software adapter)");
		let adapter_info = adapter.adapter.get_info();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(&dir) });
		let state = Arc::new_cyclic(|me| State {
			me: me.clone(),
			adapter,
			adapter_info,
			assets,
			awake: RwLock::new(None),
			waking: Mutex::new(()),
			wakes: AtomicU64::new(0),
			wake_ms: AtomicU64::new(0),
			last_wake: Mutex::new(Instant::now()),
			scenes: SceneCache::default(),
			gpu: crate::budget::GpuGate::default(),
			started: Instant::now(),
			last_activity: Mutex::new(Instant::now()),
			last_job: Mutex::new(Instant::now()),
			running: AtomicU64::new(0),
			done: AtomicU64::new(0),
			failed: AtomicU64::new(0),
			shutting_down: AtomicBool::new(false),
			build: "test-playback-file".into(),
			warming: AtomicBool::new(false),
			state_dir: dir.clone(),
			offline: true,
			source: None,
			idle: Duration::from_secs(60),
			handed_over: AtomicBool::new(false),
			nonce: TEST_NONCE.into(),
			proof: TEST_PROOF.into(),
		});

		let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
		let port = listener.local_addr().unwrap().port();
		let server_state = state.clone();
		let server = std::thread::spawn(move || {
			for _ in 0..3 {
				let (stream, _) = listener.accept().unwrap();
				handle(&server_state, &stream).unwrap();
			}
			// Fourth and fifth requests test explicit over-limit body refusals through `handle_with_limit`
			// (a burst 16 MiB body and a slow paced 4 MiB body spanning > 600 ms).
			for _ in 0..2 {
				let (stream, _) = listener.accept().unwrap();
				handle_with_limit(&server_state, &stream, 64 * 1024).unwrap();
			}
		});

		// 1. `/render` with `playbackFile` alone preserves the file's `time: 0.5` (block becomes hidden).
		let render_hidden = serde_json::json!({
			"input": rbxm,
			"playbackFile": playback_path,
			"views": [{ "name": "front", "width": 32, "height": 32, "msaa": 1, "bloom": false, "background": { "color": [0.0, 0.0, 0.0] } }],
			"noPng": true,
		});
		let (status, body) = http::request_as(port, "POST", "/render", "X-R-Object: 1\r\nX-R-Object-Token: test-proof\r\nX-R-Object-Offline: 1", render_hidden.to_string().as_bytes(), client::RENDER_TIMEOUT).unwrap();
		assert_eq!(status, 200, "render with playbackFile failed: {}", String::from_utf8_lossy(&body));
		let hidden: serde_json::Value = serde_json::from_slice(&body).unwrap();
		assert_eq!(hidden["parts"], 0, "at t=0.5 from playbackFile, block must be hidden: {hidden}");

		// 2. `/render` with `playbackFile` + `playbackTime: 0.0` overrides the file's `time` (block visible).
		let render_visible = serde_json::json!({
			"input": rbxm,
			"playbackFile": playback_path,
			"playbackTime": 0.0,
			"views": [{ "name": "front", "width": 32, "height": 32, "msaa": 1, "bloom": false, "background": { "color": [0.0, 0.0, 0.0] } }],
			"noPng": true,
		});
		let (status, body) = http::request_as(port, "POST", "/render", "X-R-Object: 1\r\nX-R-Object-Token: test-proof\r\nX-R-Object-Offline: 1", render_visible.to_string().as_bytes(), client::RENDER_TIMEOUT).unwrap();
		assert_eq!(status, 200, "render with playbackTime override failed: {}", String::from_utf8_lossy(&body));
		let visible: serde_json::Value = serde_json::from_slice(&body).unwrap();
		assert_eq!(visible["parts"], 1, "at overridden t=0.0, block must be visible: {visible}");

		// 3. `/video` with `playbackFile` and no inline `playback` loads the file on the server side.
		let video_job = serde_json::json!({
			"input": rbxm,
			"out": dir.join("video"),
			"view": { "width": 32, "height": 32, "msaa": 1, "bloom": false, "background": { "color": [0.0, 0.0, 0.0] } },
			"playbackFile": playback_path,
			"start": 0.0,
			"duration": 0.5,
			"fps": 4.0,
			"format": "png",
			"sheet": 0,
		});
		let (status, body) = http::request_as(port, "POST", "/video", "X-R-Object: 1\r\nX-R-Object-Token: test-proof\r\nX-R-Object-Offline: 1", video_job.to_string().as_bytes(), client::RENDER_TIMEOUT).unwrap();
		assert_eq!(status, 200, "video with playbackFile failed: {}", String::from_utf8_lossy(&body));
		let video: serde_json::Value = serde_json::from_slice(&body).unwrap();
		assert_eq!(video["frames"], 2);
		assert_eq!(video["stats"]["parts"], 1);

		// 4. An over-limit request body well above Windows' TCP socket buffers (16 MiB against a
		//    64 KiB server limit) must still return HTTP 413 with a clear refusal naming `playbackFile`.
		let oversized = vec![b'a'; 16 * 1024 * 1024];
		let (status, body) = http::request_hearing(port, "POST", "/video", "X-R-Object: 1\r\nX-R-Object-Token: test-proof", &oversized, Duration::from_secs(15), &mut |_| {}).expect("client must read 413 refusal even for 16 MiB body");
		assert_eq!(status, 413, "expected 413 Payload Too Large, got {status}: {}", String::from_utf8_lossy(&body));
		let refusal: serde_json::Value = serde_json::from_slice(&body).unwrap();
		let error = refusal["error"].as_str().unwrap_or("");
		assert!(error.contains("16777216") && error.contains("65536") && error.contains("playbackFile"), "unexpected 413 message: {error}");

		// 5. A paced oversized body (4 MiB sent over ~750 ms, far past the old 250 ms drain cap)
		//    must still be drained cleanly without a TCP RST so the client reads HTTP 413.
		{
			use std::io::{BufRead, BufReader, Read, Write};
			let total = 4 * 1024 * 1024usize;
			let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
			stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
			stream.set_nodelay(true).unwrap();
			let head = format!("POST /video HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-R-Object: 1\r\nX-R-Object-Token: test-proof\r\nContent-Type: application/json\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n");
			stream.write_all(head.as_bytes()).unwrap();
			let chunk = vec![b'b'; 64 * 1024];
			let chunks = total / chunk.len();
			for i in 0..chunks {
				stream.write_all(&chunk).unwrap_or_else(|err| panic!("server reset connection before draining paced 413 body at chunk {i}/{chunks}: {err}"));
				if i + 1 < chunks {
					std::thread::sleep(Duration::from_millis(12));
				}
			}
			stream.flush().unwrap();
			let mut reader = BufReader::new(stream);
			let mut status_line = String::new();
			reader.read_line(&mut status_line).expect("client must read 413 status line after slow paced body");
			assert!(status_line.contains(" 413 "), "expected HTTP 413 status line, got {status_line:?}");
			let mut content_len = 0usize;
			loop {
				let mut line = String::new();
				reader.read_line(&mut line).unwrap();
				let trimmed = line.trim_end();
				if trimmed.is_empty() {
					break;
				}
				if let Some((k, v)) = trimmed.split_once(':')
					&& k.trim().eq_ignore_ascii_case("content-length")
				{
					content_len = v.trim().parse().unwrap_or(0);
				}
			}
			let mut body = vec![0u8; content_len];
			reader.read_exact(&mut body).unwrap();
			let refusal: serde_json::Value = serde_json::from_slice(&body).unwrap();
			let error = refusal["error"].as_str().unwrap_or("");
			assert!(error.contains("4194304") && error.contains("65536") && error.contains("playbackFile"), "unexpected paced 413 message: {error}");
		}

		server.join().unwrap();
		drop(state);
		let _ = std::fs::remove_dir_all(&dir);
	}

	/// Idle lifecycle preserves `main`'s 10 s `R_OBJECT_QUIET_RELEASE` default and releases the GPU
	/// device in-process when handover is disabled (without spawning a child process).
	#[test]
	fn quiet_release_defaults_to_10s_and_drops_device_in_process() {
		assert_eq!(quiet_from(None, 10.0), Duration::from_secs(10));
		assert_eq!(quiet_from(Some("1"), 10.0), Duration::from_secs(1));
		assert_eq!(quiet_from(Some("-5"), 10.0), Duration::ZERO);
		if std::env::var_os("R_OBJECT_QUIET_RELEASE").is_none() {
			assert_eq!(quiet_release(), Duration::from_secs(10));
		}

		let dir = std::env::temp_dir().join(format!("r-object-quiet-release-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&dir);
		std::fs::create_dir_all(&dir).unwrap();
		let adapter = GpuAdapter::find().expect("a GPU (or software adapter)");
		let adapter_info = adapter.adapter.get_info();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(&dir) });
		let state = Arc::new_cyclic(|me| State {
			me: me.clone(),
			adapter,
			adapter_info,
			assets,
			awake: RwLock::new(None),
			waking: Mutex::new(()),
			wakes: AtomicU64::new(0),
			wake_ms: AtomicU64::new(0),
			last_wake: Mutex::new(Instant::now()),
			scenes: SceneCache::default(),
			gpu: crate::budget::GpuGate::default(),
			started: Instant::now(),
			last_activity: Mutex::new(Instant::now()),
			last_job: Mutex::new(Instant::now()),
			running: AtomicU64::new(0),
			done: AtomicU64::new(0),
			failed: AtomicU64::new(0),
			shutting_down: AtomicBool::new(false),
			build: "test-quiet-release".into(),
			warming: AtomicBool::new(false),
			state_dir: dir.clone(),
			offline: true,
			source: None,
			idle: Duration::from_secs(600),
			handed_over: AtomicBool::new(false),
			nonce: TEST_NONCE.into(),
			proof: TEST_PROOF.into(),
		});
		let awake = state.awake().unwrap();
		assert_eq!(state.wakes.load(Ordering::SeqCst), 1);
		// Simulate 5 s idle (before 10 s `R_OBJECT_QUIET_RELEASE`): stays awake.
		let five_ago = Instant::now() - Duration::from_secs(5);
		*state.last_job.lock() = five_ago;
		*state.last_wake.lock() = five_ago;
		assert!(state.go_dormant_with(Duration::from_secs(10), false).is_none(), "must stay awake before quiet_release elapses");
		assert!(state.awake_now().is_some());
		drop(awake);
		// Once `quiet_release` elapses, `go_dormant_with(..., false)` drops the GPU device in-process
		// immediately (no child process spawned, no 90 s handover wait).
		let started = Instant::now();
		let note = state.go_dormant_with(Duration::from_secs(1), false).expect("must drop awake device once quiet_release elapses");
		assert!(started.elapsed() < Duration::from_secs(5), "in-process dormant release took too long: {:?}", started.elapsed());
		assert!(note.contains("dormant, the GPU device"), "unexpected dormant note: {note}");
		assert!(!state.handed_over.load(Ordering::SeqCst), "handover=false must not spawn a dormant copy");
		assert!(state.awake_now().is_none(), "device should be released once quiet_release elapses");
		drop(state);
		let _ = std::fs::remove_dir_all(&dir);
	}

	/// `POST /shutdown` carrying a mismatched `X-R-Object-Generation` header is rejected with 409 and
	/// leaves the running service untouched; a matching generation shuts it down cleanly.
	#[test]
	fn shutdown_rejects_stale_generation() {
		let dir = std::env::temp_dir().join(format!("r-object-shutdown-gen-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&dir);
		std::fs::create_dir_all(&dir).unwrap();
		let adapter = GpuAdapter::find().expect("a GPU (or software adapter)");
		let adapter_info = adapter.adapter.get_info();
		let assets = r_object_assets::Assets::new(r_object_assets::AssetConfig { offline: true, ..r_object_assets::AssetConfig::new(&dir) });
		let state = Arc::new_cyclic(|me| State {
			me: me.clone(),
			adapter,
			adapter_info,
			assets,
			awake: RwLock::new(None),
			waking: Mutex::new(()),
			wakes: AtomicU64::new(0),
			wake_ms: AtomicU64::new(0),
			last_wake: Mutex::new(Instant::now()),
			scenes: SceneCache::default(),
			gpu: crate::budget::GpuGate::default(),
			started: Instant::now(),
			last_activity: Mutex::new(Instant::now()),
			last_job: Mutex::new(Instant::now()),
			running: AtomicU64::new(0),
			done: AtomicU64::new(0),
			failed: AtomicU64::new(0),
			shutting_down: AtomicBool::new(false),
			build: "test-shutdown-gen".into(),
			warming: AtomicBool::new(false),
			state_dir: dir.clone(),
			offline: true,
			source: None,
			idle: Duration::from_secs(60),
			handed_over: AtomicBool::new(false),
			nonce: TEST_NONCE.into(),
			proof: TEST_PROOF.into(),
		});
		let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
		let port = listener.local_addr().unwrap().port();
		let server_state = state.clone();
		let server = std::thread::spawn(move || {
			for _ in 0..2 {
				let (stream, _) = listener.accept().unwrap();
				handle(&server_state, &stream).unwrap();
			}
		});
		let stale_header = format!("X-R-Object: 1\r\nX-R-Object-Token: test-proof\r\n{GENERATION}: wrong-build-0-0");
		let (status, body) = http::request_as(port, "POST", "/shutdown", &stale_header, b"{}", Duration::from_secs(5)).unwrap();
		assert_eq!(status, 409, "stale shutdown must be refused: {}", String::from_utf8_lossy(&body));
		let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
		assert_eq!(json["stale"], true);
		assert!(!state.shutting_down.load(Ordering::SeqCst), "stale shutdown must not stop this service");

		let mine = generation_of(&state.build, std::process::id(), started_at());
		let good_header = format!("X-R-Object: 1\r\nX-R-Object-Token: test-proof\r\n{GENERATION}: {mine}");
		let (status, _) = http::request_as(port, "POST", "/shutdown", &good_header, b"{}", Duration::from_secs(5)).unwrap();
		assert_eq!(status, 200);
		assert!(state.shutting_down.load(Ordering::SeqCst));
		server.join().unwrap();
		drop(state);
		let _ = std::fs::remove_dir_all(&dir);
	}

	/// A poisoned legacy `gpu.json` with `"drivers": ""` (no `fallback: true` tombstone) is repaired
	/// when a discrete Vulkan adapter starts, while an explicit `fallback: true` tombstone is kept.
	#[test]
	fn gpu_json_repairs_empty_drivers_field() {
		let dir = std::env::temp_dir().join(format!("r-object-gpu-json-repair-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&dir);
		std::fs::create_dir_all(&dir).unwrap();
		let adapter = wgpu::AdapterInfo {
			name: "Test Discrete GPU".into(),
			vendor: 0x10de,
			device: 0x2705,
			device_type: wgpu::DeviceType::DiscreteGpu,
			driver: "NVIDIA".into(),
			driver_info: "560".into(),
			backend: wgpu::Backend::Vulkan,
		};
		// Legacy poisoned file without `fallback`
		std::fs::write(dir.join(REMEMBERED_GPU), r#"{"adapter":"Test Discrete GPU","drivers":""}"#).unwrap();
		remember_discrete_gpu(&dir, &adapter);
		let repaired = remembered_gpu(&dir).expect("repaired gpu.json");
		assert_eq!(repaired.adapter, "Test Discrete GPU");
		assert_eq!(repaired.drivers, "*nv-vk*");
		assert!(!repaired.fallback);

		// Explicit exit-code-3 fallback tombstone is preserved
		write_remembered_gpu(
			&dir,
			&RememberedGpu {
				adapter: adapter.name.clone(),
				drivers: String::new(),
				fallback: true,
			},
		);
		remember_discrete_gpu(&dir, &adapter);
		let kept = remembered_gpu(&dir).expect("tombstone preserved");
		assert!(kept.drivers.is_empty());
		assert!(kept.fallback);

		// Software / non-Vulkan adapter writes nothing
		let software_dir = dir.join("software");
		std::fs::create_dir_all(&software_dir).unwrap();
		let sw = wgpu::AdapterInfo {
			device_type: wgpu::DeviceType::Cpu,
			backend: wgpu::Backend::Dx12,
			..adapter
		};
		remember_discrete_gpu(&software_dir, &sw);
		assert!(remembered_gpu(&software_dir).is_none());

		let _ = std::fs::remove_dir_all(&dir);
	}
}
