//! Decodes the real meshes on this machine: Roblox's content cache (`rbx-storage` files and the
//! blobs inline in `rbx-storage.db`) and the newest Studio install. Skips (passes) when they are
//! absent. Nothing from these locations is committed.
//!
//! A file (or the database) this decoder already passed, unchanged in size and time since, is not
//! read again ([`Passed`]): the whole sweep, 2.9 GB in 22,731 files and a 169 MB database, took 155 s
//! of every workspace test run, a decoder change or not (2026-11-02). A change to r-object-mesh's code checks
//! everything again; a rebuild of the same code in another target directory does not.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use r_object_mesh::validate::{self, Severity};
use r_object_mesh::{Kind, MeshError, rbx_storage, sniff};

#[derive(Default)]
struct Outcome {
	decoded: usize,
	failures: Vec<String>,
	errors: Vec<String>,
	/// Files that passed before and were skipped
	skipped: usize,
}

/// The files this decoder has passed: path, size and modification time a line, in
/// `%LOCALAPPDATA%\r-object\tests` under [`decoder_key`]. Every target directory and temp dir (agents give
/// each job its own) shares it, so a relinked binary of the same code reads none of the cache again.
struct Passed {
	file: Option<PathBuf>,
	known: HashSet<String>,
	now: Vec<String>,
}

impl Passed {
	fn load() -> Self {
		let dir = std::env::var_os("LOCALAPPDATA").map(|dir| PathBuf::from(dir).join("r-object").join("tests"));
		let file = dir.zip(decoder_key()).map(|(dir, key)| dir.join(format!("r-object-mesh-local-cache-{key:016x}.txt")));
		let known = file.as_ref().and_then(|file| std::fs::read_to_string(file).ok()).map(|text| text.lines().map(str::to_string).collect()).unwrap_or_default();
		Self { file, known, now: Vec::new() }
	}

	/// The line `path` passes under, unless it was passed before (`None`).
	fn unseen(&self, path: &Path) -> Option<String> {
		let line = format!("{}\t{}", path.display(), stamp(path)?);
		(!self.known.contains(&line)).then_some(line)
	}

	fn save(&mut self, outcome: &Outcome) {
		if let Some(file) = &self.file
			&& outcome.failures.is_empty()
			&& outcome.errors.is_empty()
			&& !self.now.is_empty()
		{
			self.known.extend(self.now.drain(..));
			let mut lines: Vec<&String> = self.known.iter().collect();
			lines.sort();
			// Written beside and renamed over, so a run reading it at the same time sees a whole list.
			let temp = file.with_extension(format!("{}.tmp", std::process::id()));
			let written = file.parent().is_some_and(|dir| std::fs::create_dir_all(dir).is_ok())
				&& std::fs::write(&temp, lines.into_iter().map(|line| format!("{line}\n")).collect::<String>()).is_ok();
			if !(written && std::fs::rename(&temp, file).is_ok()) {
				let _ = std::fs::remove_file(&temp);
			}
		}
	}
}

/// A hash of what decides this test's outcome: r-object-mesh's sources and manifest, this test, the locked
/// versions of the crates it uses (not the workspace's own version, which every release bumps) and the
/// build profile. `None` when a source is newer than this binary (edited since it was built), so a
/// stale binary records nothing.
fn decoder_key() -> Option<u64> {
	let root = Path::new(env!("CARGO_MANIFEST_DIR"));
	let built = std::fs::metadata(std::env::current_exe().ok()?).ok()?.modified().ok()?;
	let mut sources = vec![root.join("tests").join("local_cache.rs")];
	let mut dirs = vec![root.join("src")];
	while let Some(dir) = dirs.pop() {
		for entry in std::fs::read_dir(dir).ok()?.flatten() {
			let path = entry.path();
			if path.is_dir() {
				dirs.push(path);
			} else {
				sources.push(path);
			}
		}
	}
	sources.sort();
	let mut hash = Fnv::default();
	for source in &sources {
		if std::fs::metadata(source).ok()?.modified().ok()? > built {
			return None;
		}
		hash.write(source.strip_prefix(root).ok()?.to_string_lossy().as_bytes());
		hash.write(&std::fs::read(source).ok()?);
	}
	hash.write(&std::fs::read(root.join("Cargo.toml")).ok()?);
	let lock = std::fs::read_to_string(root.join("../../Cargo.lock")).ok()?;
	for package in lock.split("[[package]]") {
		let external = package.contains("\nsource = ");
		for line in package.lines().filter(|line| external || !line.starts_with("version = ")) {
			hash.write(line.as_bytes());
		}
	}
	hash.write(&[u8::from(cfg!(debug_assertions))]);
	Some(hash.0)
}

/// FNV-1a, 64-bit: the same on every Rust version, so the key only moves when its inputs do.
struct Fnv(u64);

impl Default for Fnv {
	fn default() -> Self {
		Self(0xcbf2_9ce4_8422_2325)
	}
}

impl Fnv {
	fn write(&mut self, bytes: &[u8]) {
		for &byte in bytes.iter().chain(&[0xff]) {
			self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
		}
	}
}

/// A file's size and modification time.
fn stamp(path: &Path) -> Option<String> {
	let metadata = std::fs::metadata(path).ok()?;
	let modified = metadata.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
	Some(format!("{}\t{modified}", metadata.len()))
}

fn visit(origin: &str, bytes: &[u8], outcome: &mut Outcome) {
	let content = rbx_storage::parse_rbxh(bytes).map_or(bytes, |entry| entry.content);
	match sniff(content) {
		Kind::Unknown => return,
		Kind::Model if !content.windows(8).any(|window| window == b"MeshData") => return,
		_ => {}
	}
	match r_object_mesh::decode_any(content) {
		Ok(mesh) => {
			outcome.decoded += 1;
			for issue in validate::check(&mesh) {
				if issue.severity == Severity::Error {
					outcome.errors.push(format!("{origin}: {} {}", issue.check, issue.detail));
				}
			}
		}
		Err(MeshError::NoUnionData) => {}
		Err(error) => outcome.failures.push(format!("{origin}: {error}")),
	}
}

fn walk(path: &Path, outcome: &mut Outcome, passed: &mut Passed) {
	if path.is_dir() {
		let Ok(entries) = std::fs::read_dir(path) else {
			return;
		};
		for entry in entries.flatten() {
			walk(&entry.path(), outcome, passed);
		}
		return;
	}
	let wanted = match path.extension().and_then(|extension| extension.to_str()) {
		None => true,
		Some(extension) => extension.eq_ignore_ascii_case("mesh"),
	};
	if !wanted {
		return;
	}
	let Some(line) = passed.unseen(path) else {
		outcome.skipped += 1;
		return;
	};
	if let Ok(bytes) = std::fs::read(path) {
		let failed = outcome.failures.len() + outcome.errors.len();
		visit(&path.display().to_string(), &bytes, outcome);
		if outcome.failures.len() + outcome.errors.len() == failed {
			passed.now.push(line);
		}
	}
}

fn read_db(db: &Path, outcome: &mut Outcome, passed: &mut Passed) {
	let Some(line) = passed.unseen(db) else {
		outcome.skipped += 1;
		return;
	};
	let failed = outcome.failures.len() + outcome.errors.len();
	read_db_copy(db, outcome);
	if outcome.failures.len() + outcome.errors.len() == failed {
		passed.now.push(line);
	}
}

fn read_db_copy(db: &Path, outcome: &mut Outcome) {
	// Read a copy so the live database (possibly open in Studio) is never touched.
	let temp = std::env::temp_dir().join(format!("r-object-mesh-test-{}", std::process::id()));
	if std::fs::create_dir_all(&temp).is_err() {
		return;
	}
	let copy = temp.join("rbx-storage.db");
	if std::fs::copy(db, &copy).is_ok() {
		for suffix in ["-wal", "-shm"] {
			let mut from = db.as_os_str().to_owned();
			from.push(suffix);
			let mut to = copy.as_os_str().to_owned();
			to.push(suffix);
			let _ = std::fs::copy(PathBuf::from(from), PathBuf::from(to));
		}
		if let Ok(connection) = rusqlite::Connection::open(&copy)
			&& let Ok(mut statement) =
				connection.prepare("select id, content from files where content is not null and length(content) > 0")
			&& let Ok(mut rows) = statement.query([])
		{
			while let Ok(Some(row)) = rows.next() {
				let (Ok(id), Ok(content)) = (row.get::<_, Vec<u8>>(0), row.get::<_, Vec<u8>>(1)) else {
					continue;
				};
				let origin = format!("db:{}", id.iter().map(|byte| format!("{byte:02x}")).collect::<String>());
				visit(&origin, &content, outcome);
			}
		}
	}
	let _ = std::fs::remove_dir_all(&temp);
}

fn studio_install() -> Option<PathBuf> {
	let versions = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Roblox").join("Versions");
	std::fs::read_dir(versions)
		.ok()?
		.flatten()
		.map(|entry| entry.path())
		.filter(|path| path.join("RobloxStudioBeta.exe").is_file() && path.join("content").is_dir())
		.max_by_key(|path| {
			std::fs::metadata(path.join("RobloxStudioBeta.exe")).and_then(|metadata| metadata.modified()).ok()
		})
}

#[test]
fn local_meshes_decode_cleanly() {
	let mut outcome = Outcome::default();
	let mut passed = Passed::load();
	if let Some(dir) = rbx_storage::default_dir() {
		walk(&dir, &mut outcome, &mut passed);
		let db = dir.with_extension("db");
		if db.is_file() {
			read_db(&db, &mut outcome, &mut passed);
		}
	}
	if let Some(install) = studio_install() {
		walk(&install.join("content"), &mut outcome, &mut passed);
	}
	passed.save(&outcome);
	if outcome.decoded == 0 && outcome.failures.is_empty() && outcome.skipped == 0 {
		eprintln!("no local Roblox data; skipping");
		return;
	}
	eprintln!("decoded {} local meshes, {} files passed before skipped", outcome.decoded, outcome.skipped);
	assert!(outcome.failures.is_empty(), "{} failures:\n{}", outcome.failures.len(), outcome.failures.join("\n"));
	assert!(outcome.errors.is_empty(), "{} sanity errors:\n{}", outcome.errors.len(), outcome.errors.join("\n"));
}
