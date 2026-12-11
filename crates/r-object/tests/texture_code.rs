//! `R_OBJECT_TEXTURE_CODE` covers the code that makes a kept texture (build.rs, render/texels.rs): this reads
//! the files build.rs hashed and fails when one of them uses code that is neither hashed nor listed
//! below as unable to change a kept file's bytes. A file left out means another build's textures
//! standing in for this one's.

use std::collections::BTreeSet;
use std::path::Path;

/// What the hashed files may use from outside them, none of which can change a kept file's bytes.
const OUTSIDE: &[&str] = &[
	// types
	"MaterialKey",
	"Renderer",
	"ClipStandIns",
	// what to download ahead of a render, and which textures a material has (transcode.rs): names, not texels
	"materials::built_in_textures",
	"materials::public_maps",
	"scene::Geometry",
	"scene::Scene",
	"scene::particles",
	"self.load_texture_in",
	"self.texture_pack",
	// the row alignment and extent of the file's layout: wgpu's constants
	"wgpu::COPY_BYTES_PER_ROW_ALIGNMENT",
	"wgpu::Extent3d",
	// errors
	"anyhow",
	// the sources' bytes: an asset's downloads never change, and which transcode version one is of is
	// checked before anything made of it is kept (texels::Made)
	"r_object_assets",
	"self.assets.config",
	"self.assets.fetch",
	"self.assets.fetch_original",
	"self.assets.fetch_transcode_versioned",
	// in the file's name
	"self.gpu.supports_bc",
];

/// `source` without its tests, comments and string literals.
fn code(source: &str) -> String {
	let source = source.replace('\r', "");
	let source = source.split("#[cfg(test)]\nmod tests").next().unwrap_or_default();
	let mut out = String::new();
	let mut chars = source.chars().peekable();
	while let Some(c) = chars.next() {
		match c {
			'/' if chars.peek() == Some(&'/') => {
				while chars.peek().is_some_and(|&c| c != '\n') {
					chars.next();
				}
			}
			'"' => {
				while let Some(c) = chars.next() {
					match c {
						'\\' => {
							chars.next();
						}
						'"' => break,
						_ => {}
					}
				}
			}
			c => out.push(c),
		}
	}
	out
}

/// Names, `::`, `.` and single punctuation.
fn tokens(code: &str) -> Vec<String> {
	let mut out: Vec<String> = Vec::new();
	let mut word = String::new();
	let mut chars = code.chars().peekable();
	while let Some(c) = chars.next() {
		if c.is_alphanumeric() || c == '_' {
			word.push(c);
			continue;
		}
		if !word.is_empty() {
			out.push(std::mem::take(&mut word));
		}
		if c == ':' && chars.peek() == Some(&':') {
			chars.next();
			out.push("::".into());
		} else if !c.is_whitespace() {
			out.push(c.to_string());
		}
	}
	out.push(word);
	out
}

/// r-object's dependencies by the name code calls them.
fn dependencies() -> BTreeSet<String> {
	let manifest = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")).expect("Cargo.toml");
	let mut names = BTreeSet::new();
	let mut dependencies = false;
	for line in manifest.lines().map(str::trim) {
		if line.starts_with('[') {
			dependencies = line.ends_with("dependencies]") && !line.contains("dev-") && !line.contains("build-");
		} else if dependencies && !line.starts_with('#') && line.contains('=') {
			let name = line.split(['=', '.']).next().unwrap_or_default().trim();
			names.insert(name.replace('-', "_"));
		}
	}
	names
}

/// What `sources` (each a file, as build.rs names it, and its code) use that neither they, the hashed crates nor
/// [`OUTSIDE`] account for.
fn left_out(sources: &[(String, String)]) -> BTreeSet<String> {
	// r-object's own modules among them: another crate's file of the same name stands for none of them
	let modules: BTreeSet<&str> = sources.iter().filter_map(|(file, _)| file.strip_prefix("src/")?.strip_suffix(".rs")?.rsplit('/').next()).collect();
	let crates: BTreeSet<String> = env!("R_OBJECT_TEXTURE_CRATES").split(';').chain(["r-object-image"]).map(|name| name.replace('-', "_")).collect();
	let dependencies = dependencies();
	let sources: Vec<Vec<String>> = sources.iter().map(|(_, source)| tokens(&code(source))).collect();
	let defined: BTreeSet<&str> = sources.iter().flat_map(|tokens| tokens.windows(2).filter(|pair| pair[0] == "fn").map(|pair| pair[1].as_str())).collect();
	let mut out = BTreeSet::new();
	let mut found = |what: String| {
		let allowed = OUTSIDE.iter().any(|&outside| what == outside || what.starts_with(&format!("{outside}::")));
		if !allowed {
			out.insert(what);
		}
	};
	for tokens in &sources {
		let at = |index: usize| tokens.get(index).map_or("", String::as_str);
		let name = |token: &str| token.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_');
		for index in 0..tokens.len() {
			let token = at(index);
			// `self.method(` and `self.field.method(`
			if token == "self" && at(index + 1) == "." && name(at(index + 2)) {
				if at(index + 3) == "(" && !defined.contains(at(index + 2)) {
					found(format!("self.{}", at(index + 2)));
				}
				if at(index + 3) == "." && at(index + 5) == "(" && ["gpu", "assets"].contains(&at(index + 2)) {
					found(format!("self.{}.{}", at(index + 2), at(index + 4)));
				}
				continue;
			}
			// the start of a path
			if at(index + 1) != "::" || (index > 0 && at(index - 1) == "::") {
				continue;
			}
			let local = token == "super" || token == "crate";
			if !local && !dependencies.contains(token) {
				continue;
			}
			let mut next = index;
			if local {
				while ["super", "crate", "render"].contains(&at(next)) && at(next + 1) == "::" {
					next += 2;
				}
			}
			let root = at(next).to_string();
			if local && modules.contains(root.as_str()) || !local && crates.contains(&root) {
				continue;
			}
			// `use super::{a, b::c}`: each module or item of the group
			if root == "{" {
				let mut depth = 0;
				for inner in next..tokens.len() {
					match at(inner) {
						"{" => depth += 1,
						"}" => depth -= 1,
						item if depth == 1 && ["{", ","].contains(&at(inner - 1)) && !modules.contains(item) && name(item) => found(item.to_string()),
						_ => {}
					}
					if depth == 0 {
						break;
					}
				}
				continue;
			}
			// each item named after it: `root::item` or `root::{a, b}`
			if at(next + 1) != "::" {
				found(root);
			} else if at(next + 2) != "{" {
				found(format!("{root}::{}", at(next + 2)));
			} else {
				let group = tokens[next + 3..].iter().take_while(|token| *token != "}");
				for item in group.filter(|token| name(token)) {
					found(format!("{root}::{item}"));
				}
			}
		}
	}
	out
}

fn hashed() -> Vec<(String, String)> {
	env!("R_OBJECT_TEXTURE_SOURCES")
		.split(';')
		.map(|file| (file.to_string(), std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(file)).expect(file)))
		.collect()
}

#[test]
fn the_texture_code_covers_what_makes_a_texture() {
	let missing = left_out(&hashed());
	assert!(missing.is_empty(), "the code that makes a kept texture uses {missing:?}, which R_OBJECT_TEXTURE_CODE does not cover: move it into a file build.rs hashes (render/texels.rs), add its file to build.rs' list, or, only if it cannot change a kept file's bytes, name it in OUTSIDE with why");
}

#[test]
fn code_left_out_of_the_texture_code_is_found() {
	let with = |more: &str| {
		let mut sources = hashed();
		sources[0].1.insert_str(0, more);
		left_out(&sources)
	};
	let names = |names: &[&str]| names.iter().map(|name| name.to_string()).collect::<BTreeSet<_>>();
	assert_eq!(with("use super::composite::{blend, tint};\n"), names(&["composite::blend", "composite::tint"]));
	assert_eq!(with("fn f() { crate::render::detail::sharpen(); }\n"), names(&["detail::sharpen"]));
	assert_eq!(with("fn f(&self) { self.upscale(); self.gpu.compress_blocks(); }\n"), names(&["self.upscale", "self.gpu.compress_blocks"]));
	assert_eq!(with("fn f() { rayon::join(a, b); }\n"), names(&["rayon::join"]));
	assert_eq!(with("// super::composite::blend\nconst A: &str = \"super::composite::blend\";\n"), BTreeSet::new());
	// a hashed file that left the list: what the others use of it is found
	let without: Vec<(String, String)> = hashed().into_iter().filter(|(file, _)| file != "src/render/transcode.rs").collect();
	assert!(left_out(&without).iter().any(|used| used.starts_with("transcode::")));
}
