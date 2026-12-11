# Contributing to r-object

Thanks for contributing. This guide explains how changes are accepted, how to set up a local build, and what we cannot accept.

## How pull requests are merged

This public repository is published from an internal repository via an automated sync tool, so `main` only advances through sync commits.

You still open pull requests here and go through normal review. Once approved, a maintainer imports your diff into the internal repo. The next sync pushes it back to public `main` with you preserved as the commit author, and closes your PR with a link to that commit. A closed PR with a `"Landed in ..."` comment means it was merged.

## Before you open a PR

- **Small fixes** (typos, clear bugs with a test): open a PR directly.
- **Larger changes** (new features, CLI flags, behavior changes, refactors): open an issue first to align on the design. Unsolicited large PRs may be closed to avoid wasted effort.
- **Visual differences from Studio:** use the "Looks different from Studio" issue template and attach side-by-side Studio output. See [Measuring against Studio](#measuring-against-studio).
- **Security vulnerabilities:** never report publicly. Follow [SECURITY.md](SECURITY.md).

Search open issues before filing a new one.

## Development setup

1. Install **Rust 1.90+** (on Windows, use the MSVC toolchain; `.cargo/config.toml` links with `rust-lld`, which comes with the Rust toolchain) and clone this repository.
2. Build and test:
   ```sh
   cargo build --release --workspace --all-targets
   cargo test --release --workspace -- --test-threads=1
   cargo clippy --release --workspace --all-targets
   ```
   (Run `cargo test --release -p r-object -- --test-threads=1` to test just the `r-object` crate.)
3. **What different test suites need:**
   - **No extra dependencies:** `r-object-image`, synthetic `r-object-mesh` tests, `r-object-assets` unit/mock-server tests, and most `r-object` scene, playback, lint, budget, and cost tests.
   - **GPU or software adapter:** `r-object` render, video, service, and job tests (falls back to WARP on Windows if no hardware GPU is available). Tests that only draw share one device and its compiled pipelines (`render::test_gpu`): a software adapter compiles them on the CPU once per test process, 30-50 s on a CI runner. A test that checks the device's memory, its counters or what happens at its end makes a device of its own.
   - **Installed Roblox Player or Studio:** one `r-object-assets` test (auto-skips if absent) and renders relying on built-in skies, avatar meshes, or fonts.
   - **Local Roblox client cache:** `r-object-mesh`'s `local_cache` test (auto-skips if absent).
   - **Running Studio + MCP bridge:** not required by `cargo test`; only needed for parity work. [docs/parity.md](docs/parity.md) describes the bridge, which this repository does not include.
4. **Optional sibling tools:**
   - [r-interface](https://github.com/Anime-Vanguards/r-interface) for GUI rendering and [r-engine](https://github.com/Anime-Vanguards/r-engine) for `.luau` inputs, checked out beside this repo as `../r-interface` and `../r-engine` (r-engine built with `cargo build --release`), or named by `R_OBJECT_R_INTERFACE` and `R_OBJECT_R_ENGINE`.
   - `ffmpeg` on `PATH` for WebM, GIF, and default MP4 encoding, or the optional `x264` feature ([docs/building.md](docs/building.md)).
5. **Analysis scripts in `tools/`:** require Python 3.10+ with `numpy`, `scipy`, `Pillow`, and `opencv-python` (`tools/perf_suite.py` also needs `psutil` and `pywin32`).

## Pull request guidelines

- **One focused change per PR.** Split unrelated fixes into separate PRs.
- **Include tests for behavior changes.** Run the full build, test, and clippy commands above before pushing, and note what you ran in the PR description.
- **Match existing code style.** This repo uses hard tabs and long lines with no `rustfmt` config; do **not** run `cargo fmt`, as it will reformat the entire tree. Existing Clippy warnings are tolerated, but do not introduce new ones. Write doc comments explaining what code does, the Studio rule it implements, and the calibration experiment that measured it if applicable (an `r-object studio calibrate` experiment or a `fixtures/*.luau` script, with the Studio version).
- **Update documentation.** Keep `README.md` and `docs/` in sync when flags, outputs, or behavior change.
- **Clear titles and commit messages.** Use one plain sentence describing the change (e.g., `"Offset particle depth sorting by ZOffset"`).
- **Keep the tree clean.** Do not commit build artifacts, renders, logs, or generated files.

### Measuring against Studio

Because `r-object` aims to match Roblox Studio directly, parity PRs must include:

- The Roblox Studio version and graphics settings used for comparison (`r-object` targets quality level 21 with `Future` lighting).
- A minimal, self-contained scene or script built from scratch (primitive parts, a small `.rbxm`, or a short script) that reproduces the difference.
- Before-and-after metrics (such as `r-object compare`'s share of pixels within 2/255 and 8/255 of Studio) or images compared side by side against Studio.

Never copy code, shaders, lookup tables, or assets from Roblox binaries or installation directories. Fit constants from black-box measurements instead.

## What we cannot accept

- Models, places, images, meshes, audio, fonts, or text you do not have the right to distribute, including assets from Roblox games (the maintainers' own included) or Roblox's built-in content. Tests and fixtures must construct their own scenes.
- Code copied, decompiled, or reverse-engineered from Roblox binaries, or code under licenses incompatible with GPL-2.0-or-later.
- Telemetry or outbound network requests to hosts other than the Roblox endpoints `r-object` already uses.
- Secrets or credentials anywhere in code, tests, logs, or screenshots (never paste a `.ROBLOSECURITY` cookie).

## AI-assisted contributions

AI coding tools are welcome (the maintainers use them heavily as well) under these rules:

- **Disclose AI use.** Fill out the PR template section noting which tools you used and how.
- **No drive-by bulk PRs.** Unattended agent PRs touching many files or opened in batches without a backing issue will be closed without review.
- **Point agents at [AGENTS.md](AGENTS.md).**
- **Tests are mandatory for changes in behavior.** Generated fixes without a test that fails before the fix will not be merged.

## Review process

Issues and pull requests receive an initial automated triage and review (usually within an hour). Anything requiring judgment is escalated to a maintainer. If you file a bug or feature request as an issue, you don't need to submit a PR; maintainers handle fixes directly.

PRs undergo security screening first, then code review. Push requested changes to the same PR branch to trigger re-review. Edits to build scripts, CI workflows, dependencies, or agent instructions always require direct maintainer sign-off.

## License and conduct

`r-object` is licensed under GPL-2.0-or-later ([LICENSE](LICENSE)). By submitting a contribution, you confirm you have the right to contribute it under those terms.

All participants must follow the [Code of Conduct](CODE_OF_CONDUCT.md).
