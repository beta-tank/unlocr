# Releasing unlocr

CLI + GUI ship from one `v*` tag. Follow this checklist; do not skip the gates.

## Version: one source of truth

Bump **only** `[workspace.package].version` in the root `Cargo.toml`:

```toml
[workspace.package]
version = "X.Y.Z"
```

Everything else derives from it. Do NOT edit a version anywhere else:

- **CLI** — clap `#[command(version)]` reads `CARGO_PKG_VERSION` (the root crate).
- **GUI crate** — `unlocr-gui` uses `version.workspace = true`.
- **GUI bundle** — `tauri.conf.json` has no `version`, so Tauri falls back to the gui
  crate's Cargo.toml version. This sets the dmg/msi filenames (`unlocr_X.Y.Z_<arch>.dmg`),
  which the Homebrew cask URLs depend on.
- `release.sh` and the `Makefile` read this line via `sed`.

After bumping, run a build so `Cargo.lock` updates, then commit the bump + lockfile.

## Pre-release gates (run from repo root, all must pass)

```bash
cargo fmt --all                                          # format
cargo clippy --workspace --all-targets -- -D warnings    # lint, warnings = errors
cargo test --workspace --locked                          # tests (CLI + gui crate)
cargo doc --workspace --no-deps                          # docs build clean
cargo build --workspace --locked                         # CLI + Tauri gui compile
cargo publish --dry-run --locked --manifest-path Cargo.toml   # crates.io metadata OK
node --check gui/src/main.js                             # cheap static-frontend gate
```

`cargo fmt --all -- --check` instead of `--all` if you want a no-write verification in CI.

## OCR2 engine identity and inference gates

The current runtime is **llama.cpp b11913**, commit
`7aca0d2ea8d92b56911233b822db01f9fbb1ae50`, with
`llama/unlimited-ocr2.patch`. The OCR1 PR #24975/R-SWA workflow
`build-llama.yml` is historical and must not produce current OCR2 pins.

1. Inspect `llama/README.md`, `llama/unlimited-ocr2.patch` and
   `.github/workflows/build-llama-ocr2.yml` together. Run **Actions → build-llama-ocr2**
   with a **fresh** `llama-ocr2-b11913-<suffix>` release tag. The workflow checks the
   fixed upstream commit, applies/reverse-checks the patch, and records the unlocr
   source revision and patch Git blob. Changing the base requires an intentional
   patch/workflow migration and renewed protocol validation.
2. Record each published asset URL and actual SHA256 in `src/tools/pins.rs`.
   Update the managed build identity (release tag, upstream commit and patch
   revision) with the pins. Current pins select `llama-ocr2-b11913-20261109` from
   `beta-tank/unlocr`; do not assume the application release repository hosts them.
   Verify release provenance/checksum against the downloaded immutable ZIP.
3. Inspect **all four** `LLAMA_PINS`, which compile under tests on every host.
   **macOS arm64 currently has an unpublished asset/zero digest** and is excluded
   from `downloadable()`. Keep it unavailable until a real asset/digest exists;
   never substitute a guessed hash. App installers can be published independently,
   but cannot imply supported managed inference on that platform. A release
   claiming it must first publish, pin and validate that build.
4. Verify upgrade/cache behavior: only release/patch/digest-versioned entries with
   matching manifest, pinned ZIP and executable are managed. An old OCR1 executable
   under the unversioned `tools/llama-server/` must not be reused as trusted OCR2.
   `doctor`/GUI status remain passive, including when the engine is missing.
5. Run `cargo check --workspace` and the gates above. For **every claimed inference
   configuration**, download through the managed resolver, load the pinned
   AtomicChat model/projector and run real OCR. `--version`, `/health`, successful
   pin validation and stub HTTP tests are not model/protocol acceptance.

Never change bytes under a published engine tag. Cut a new tag for every rebuild;
changing the digest/identity intentionally selects a new cache directory.

### Linux native launch regression and replacement gate

The **currently pinned** `llama-ocr2-b11913-20261109` Linux x64 asset requires
`GLIBC_2.43` from `libm.so.6`. Its native `--version` exits 1 on the measured
glibc 2.41 host. See [OCR2_LOCAL_ACCEPTANCE.md](OCR2_LOCAL_ACCEPTANCE.md) for the
exact archive/executable hashes and loader stderr. An integrity-valid managed cache
does not establish native launch compatibility. The report's isolated-loader run
is qualified inference evidence, not supported ordinary managed Linux launch.
**The published asset remains incompatible on that host; this code/workflow change
does not replace it or establish a supported Linux inference configuration.**

Run preflight now requires native `llama-server --version` to exit successfully
before model/projector download, for cached/downloaded managed builds and external
overrides/fallbacks. A loader failure reports the executable, native error and
host-compatible b11913 + in-repo patch guidance. A launchable PATH/Homebrew fallback
remains **External, unverified**; a build number or successful startup never promotes
protocol capabilities. `doctor` reports launch failures without downloading;
GUI/status discovery remains passive and cache integrity alone is not readiness.

For the **next, separately dispatched fresh engine tag**:

1. Build Linux on explicit `ubuntu-22.04` with GCC 11, rather than `ubuntu-latest`.
   GitHub's [runner-image documentation](https://github.com/actions/runner-images#available-images)
   lists 22.04, 24.04 and 26.04 labels; `-latest` migrates between OS versions.
   The workflow records the OS, compiler, libc and CMake versions. A fixed OS/compiler
   baseline avoids accidental newer-libc linkage; it is not a bit-reproducible image
   pin. Reassess runner availability before dispatch as 22.04 is being deprecated;
   preserve the chosen ABI baseline via an explicit build environment if retired.
2. Require the exact packaged Linux ZIP to pass SHA256 verification and bounded native
   `--version`/`--help` checks on hosted Ubuntu 22.04 and 24.04, without custom
   loaders or library-path overrides. All release uploads wait for these jobs.
   These gates establish executable/userspace launch only, **not kernel portability,
   model loading, inference quality, GPU support or OCR2 protocol acceptance**.
3. Publish only under a new immutable tag. Only after actual new assets and digests
   exist may a separate pin/managed-identity update select them. Keep the current
   b11913 base, patch identity, URLs and digests until that release is validated;
   never repair this by changing bytes under the existing tag or shipping a loader hack.
4. Repeat native managed-resolver launch and real stream/nonstream/template/overflow
   acceptance on every claimed configuration. Keep Auto unverified/Pages until the
   protocol gates pass; hosted executable smoke checks cannot close stage 0.

### Evidence required before expanding OCR2 claims

**Stage 0 engine acceptance remains incomplete.**
[OCR2_PROTOCOL_VALIDATION.md](OCR2_PROTOCOL_VALIDATION.md) records the earlier
environment gaps; [OCR2_LOCAL_ACCEPTANCE.md](OCR2_LOCAL_ACCEPTANCE.md) adds real
three-image CPU stream/nonstream evidence under an isolated loader, with native
glibc launch failure and blank-page EOS pollution still blocking acceptance.
Synthetic fixtures are labeled as such; no GPU configuration was validated.
**Stage 7 long-document acceptance is also not complete.**

- Keep every current profile's inference verification false; Auto consequently
  selects Pages. Explicit Document/Windowed remain experimental opt-ins on
  pinned-llama or configured sglang-ocr2. Neither a profile selection nor model ID
  attests to a compatible runtime.
- Capture a real ordered 2–3-page joint request (stream and nonstream), blank page,
  physical page counts, cross-page paragraph/table links and exact unstripped
  responses. Check applied template/media adjacency and structural-token handling.
- Verify the fixed `-np 1 -c 32768 --no-context-shift` local configuration and actual
  multimodal budgets/overflow behavior. The port uses full KV, not constant memory
  or accelerated sparse execution. Client windows are independent and do not
  demonstrate SGLang session/KV-tail reuse.
- Pin the customized SGLang wheel, model, served name/template and opaque
  processor artifact. `--sglang-config` must identify the matching processor
  revision; do not claim stock `vllm serve` or `--gpu` configures this backend.
- Exercise physical versus logical export and saved raw/layout/manifest/resources.
  Truncation, missing/extra pages, cancellation, transport and write failures must
  not appear as successful completion merely because partial artifacts exist.
- Before long-document performance claims, collect server-side peak RSS/VRAM,
  latency and quality data across increasing lengths and validate scheduler state
  and window-boundary effects. A larger context or successful short request is
  insufficient. See the protocol report and multipage plan for full acceptance.

## Tag + publish

```bash
./release.sh
```

`release.sh` enforces: on `main`, clean tree, local == remote, CI green, tag does not
exist. It reads the version from `Cargo.toml`, signs/annotates the tag, and pushes it.
The tag push fires three workflows:

- `release.yml` — CLI binaries (4 targets) + CLI `.deb`/`.rpm` (amd64).
- `release-gui.yml` — GUI bundles (dmg/msi/AppImage/deb/rpm) via tauri-action.
- `publish-crate.yml` — `cargo publish` of the CLI to crates.io.

## After the release is fully populated

The CLI + GUI assets land across many matrix jobs. Once the GitHub Release shows all
of them, run the tap updater (manual, by design, to avoid racing partial uploads):

- Actions → **update-tap** → Run workflow → `tag = vX.Y.Z`.

It renders the formula + cask from the release assets (computing sha256s) and pushes
them to `whit3rabbit/homebrew-tap`. Templates live in `packaging/homebrew/`.

## One-time setup (must exist before the first release)

- Repo secret `CARGO_REGISTRY_TOKEN` — crates.io publish token.
- Repo secret `HOMEBREW_TAP_TOKEN` — PAT with write access to `whit3rabbit/homebrew-tap`.
- The tap repo `whit3rabbit/homebrew-tap` (exists).

## Verify after install

```bash
cargo install unlocr && unlocr --version          # crates.io
brew install whit3rabbit/tap/unlocr               # CLI formula
brew install --cask whit3rabbit/tap/unlocr        # GUI cask
brew audit --formula whit3rabbit/tap/unlocr
brew audit --cask whit3rabbit/tap/unlocr
```

## Known limits

- CLI `.deb`/`.rpm` are **amd64 only** (no arm64; needs a cross toolchain / arm runner).
- macOS GUI is **unsigned/un-notarized**; the cask documents the Gatekeeper workaround.
- `tauri-action` is pinned to `@v0`, not a commit SHA (see the TODO in `release-gui.yml`).
