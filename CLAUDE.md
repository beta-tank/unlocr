# unlocr

Rust CLI/GUI: OCR PDFs/images via Unlimited-OCR-2 + pinned llama.cpp or explicit
remote protocol profiles. Usage and historical benchmarks in README.md.

## OCR2 behavior and validation boundary
- `ProcessingMode::{Auto, Document, Windowed, Pages}` is independent of
  `ResultFormat::{Markdown, Text, Raw}`, file `OutputMode::{Single, Pages, Both}`
  and vision policy. `Multi page parsing.` is an instruction, not a mode switch.
- Auto only enables joint inference for verified capabilities. **All current
  profiles, including local `Server`, are unverified; Auto resolves to Pages.**
  Explicit Document/Windowed are experimental opt-ins on pinned-llama or configured
  sglang-ocr2. Generic OpenAI is single-page; do not infer capabilities from a URL,
  model name, `/health`, `/v1/models` or successful executable startup.
- Local launch is `-np 1 -c 32768 --no-context-shift --special --jinja`. The patch
  masks full KV (`without the speedup`): no constant-memory/sparse-speedup claim.
  Independent non-overlapping client windows do not retain KV/session state and
  do not validate upstream SGLang's document scheduler.
- `src/planner.rs::plan_document` estimates input/output/reserve and serialized
  payload before rasterization; actual payload bytes must also be checked. Legacy
  `max_tokens`/`--max-tokens` remains **per-page**, `max_output_tokens` is per-request,
  `pages_per_request` is a cap, not proof of fit. Explicit Document must fit or fail.
- Raw request/window responses and completeness/provenance are distinct from
  derived raw page slices. Physical layout/per-page output/PDF retains geometry
  and blank pages; logical combined Markdown/Text joins explicit continuation
  chains without inventing cross-window context. `write_document_artifacts`
  persists raw records, layout, manifest and resources (`--save-document`). Partial
  artifacts, provisional streaming text or truncation never imply success.
- CLI profiles: `--endpoint-profile generic-openai|pinned-llama|sglang-ocr2`;
  `--sglang-config FILE` loads `SglangOcr2Config` JSON (opaque processor text,
  processor revision, crop_mode, max_page_tokens). The processor must come from
  `to_str()` in the same customized SGLang wheel; never reimplement its serializer.
  Pinned llama's template owns PAGE/media markers; SGLang's client prefix owns
  `"<PAGE><image>" * N`. Both put one instruction after the ordered images, no system prompt.
- Stage 0 real engine acceptance and stage 7 long-document validation are **not
  complete**. `docs/OCR2_LOCAL_ACCEPTANCE.md` records real AD-Q4_K/Base CPU
  stream/nonstream/template/input-overflow evidence, requiring an isolated glibc
  loader: the current Linux pin needs GLIBC_2.43 and fails native launch on the
  glibc 2.41 validation host. Preflight rejects it before model download. The
  workflow baseline/gates are fixed, but replacement assets need a fresh release.
  The captured EOS/blank-page parser regression is fixed with byte-exact raw kept.
  SGLang/GPU, cross-page quality and long-document evidence remain missing;
  synthetic fixtures are not inference evidence. Keep
  these constraints until real stream/nonstream/template/overflow and memory
  measurements exist. Do not mark plan stages complete from unit tests alone.

## Layout
- Cargo workspace lives in repo root. Source: `src/`.
  Modules / File Tree:
  - `lib.rs`: library entry point, exports `model`, `pdf`, `preflight`, `server`, `tools`.
    Also splits the clap-free core into private `options`/`output`/`preview`/`job` mods
    re-exported at the crate root (`OcrOptions`, `OutputMode`, `OcrOutput`, `Progress`,
    `run_ocr_job`, `ocr_pages`, `render_pages`/`render_page`, `resolve_output_path`,
    `write_markdown_output`, `duplicate_stems`); see the Public lib API gotcha below.
  - `main.rs`: CLI binary entry point, declares `ocr`, `cli_args`, `inputs`.
  - `cli_args.rs`: CLI argument parsing / clap definition.
  - `inputs.rs`: CLI input parsing and expansion.
  - `ocr.rs`: bin-only OCR orchestrator (`run_pdf`).
  - `model/`: folder containing model cache logic (HF download/cache).
    - `mod.rs`: module entry, check_presence, list_cached_quants, etc.
    - `download.rs`: HTTP streaming download & cache population.
    - `tests.rs`: tests.
  - `server/`: folder containing llama-server and remote endpoint interaction.
    - `mod.rs`: module entry, traits, shared logic.
    - `local.rs`: `Server` manager for spawning llama-server.
    - `remote.rs`: `RemoteEndpoint` wrapper for SGLang/vLLM/OpenAI compatible backends.
    - `document.rs`: profile/capability, ordered page/request/result and SGLang config contracts.
    - `transport.rs`: shared document HTTP/SSE transport.
    - `tests.rs`: tests.
  - `pdf.rs`: pdftoppm runner and page rasterizer.
  - `preflight.rs`: preflight checks and doctor diagnostics.
  - `preflight/`:
    - `hints.rs`: platform-specific installation hints.
    - `system.rs`: environment checking (binary locate/permissions) + RAM/CPU/disk/GPU probes.
    - `sysreq.rs`: rates those probes against thresholds into `SystemInfo` for the GUI System Requirements panel.
  - `tools/`: folder containing the on-demand tool downloader.
    - `mod.rs`: download, extract_zip, versioned cache resolution.
    - `pins.rs`: all real per-OS pins and managed build identity.
    - `managed.rs`: manifest/archive/executable integrity checks.
    - `tests.rs`: tests.
  - `lib_tests.rs`: unit tests for library.
  - `main_tests.rs`: unit tests for main CLI.
- Packaging (deb/rpm/installers) at repo root + `packaging/`.
- Repo, product, binary, and crate are all named `unlocr`.

## Commands (from repo root)
- `make build` / `make test`      # cargo, targets Cargo.toml
- `make install`                  # to $PREFIX/bin (default /usr/local; honors DESTDIR)
- `make deb`                      # dist/*.deb   (needs dpkg-deb)
- `make rpm`                      # dist/*.rpm   (needs rpmbuild)
- `make dist`                     # tarball
- `./install.sh`                  # macOS/Linux build+install+depcheck
- `packaging/windows/install.ps1` # Windows

## Releasing
- Before any release follow `docs/RELEASE.md`. Bump the version in ONE place only:
  `[workspace.package].version` in root `Cargo.toml`. CLI (`CARGO_PKG_VERSION`),
  gui crate (`version.workspace`), and the Tauri bundle (no `version` in
  tauri.conf.json -> falls back to the crate) all derive from it.
- Always run the gates first: `cargo fmt --all`, `cargo clippy --workspace
  --all-targets -- -D warnings`, `cargo test --workspace`, `cargo doc --workspace
  --no-deps`, `cargo build --workspace`. Then `./release.sh` tags; after the release
  populates, run the `update-tap` workflow with the tag.

## Runtime deps (external, NOT bundled)
- `pdftoppm` <- poppler-utils. Declared in deb/rpm.
- `llama-server` <- llama.cpp **b11913**, commit
  `7aca0d2ea8d92b56911233b822db01f9fbb1ae50` + `llama/unlimited-ocr2.patch`.
  `.github/workflows/build-llama-ocr2.yml` is the current build path; see
  `llama/README.md`. Stock/package-manager builds and the historical OCR1 R-SWA
  PR #24975 workflow (`build-llama.yml`) are not OCR2 substitutes. External binaries
  remain unverified fallbacks. deb/rpm post-install scripts may retain old hints.

## Gotchas
- CI `cargo audit` (`.github/workflows/audit.yml`) has no severity/warning filter, so
  ANY new advisory on the dep tree fails it (unmaintained/unsound warnings alone do not,
  only actual vulnerabilities). `.cargo/audit.toml` holds `[advisories].ignore` entries
  for unfixable transitive vulns (currently quick-xml via `tauri -> tauri-utils -> plist`,
  Info.plist bundle metadata, no fixed `plist` release exists). Only add an ignore after
  confirming: no upstream fix (`cargo update -p <crate> --dry-run`), and the vuln path
  isn't attacker-reachable at runtime. Re-check ignores on every `tauri`/dep bump; this is
  a release gate (docs/RELEASE.md) so don't let ignores silently accumulate.
- `cargo tree` defaults to the root package like bare `cargo build`/`cargo test` (see
  below): `cargo tree -i <crate>` misses gui-only deps (e.g. `quick-xml` via tauri).
  Use `cargo tree --workspace -i <crate>` to find true reverse-dependents.
- `src/tools/pins.rs`: compile-time OS+arch selection; all real declarations compile
  in tests too. Windows x64 = pandoc/poppler/llama; macOS = pandoc + llama declaration
  (poppler stays on brew); Linux x64 = llama; other = none. Current engine release is
  `beta-tank/unlocr` `llama-ocr2-b11913-20261109`, with upstream commit and patch Git
  blob in `BuildIdentity`. **macOS arm64 is unpublished/zero-digest and unavailable**;
  `downloadable()` filters it and `ensure_tool` refuses it before network/cache reuse.
  Do not claim supported inference from an app target or workflow matrix entry.
  `extract_zip` preserves Unix exec bits. Pins are immutable URL+SHA256+exe identities.
- Managed resolver (`src/preflight.rs`): `resolve_llama_server` prefers an integrity-
  checked cache, downloads an available pin, then falls back to external PATH/brew.
  `--llama-bin` is always External. `UNLOCR_ALLOW_EXTERNAL_LLAMA=1` silences only its
  warning. Cache path: `<cache>/tools/llama-server/<release>/<patch>-<archive-sha>/`,
  containing manifest, retained pinned ZIP and `payload/` executable. Verification
  binds the executable to the ZIP; changing a manifest hash cannot bless another
  binary. Unversioned OCR1 caches are ignored as managed. Passive `find_llama_server`
  (`doctor`, GUI status) never downloads. `/health` establishes readiness, not protocol
  acceptance. `check()` takes a progress sink for active downloads.
- PIN upgrade gate: run `build-llama-ocr2.yml` with a fresh
  `llama-ocr2-b11913-<suffix>` tag; check recorded base commit/source patch blob;
  update real asset URLs/digests AND managed identity in `src/tools/pins.rs`.
  Keep unpublished platforms unavailable. Exercise upgrade/cache isolation, then
  real model + multi-page stream/nonstream/template/overflow inference on every
  claimed configuration, plus workspace gates. `--version` alone is not inference.
  Never mutate a published asset; always use a new tag. See `docs/RELEASE.md`.
- OS detection is compile-time `cfg!(target_os)` everywhere (per-platform builds), never
  runtime. Tests asserting OS-gating put the `cfg!` check INSIDE the test body (runs
  per-host on CI), not `#[cfg]` on the fn, so each OS verifies its own branch.
- `cargo clippy --workspace --all-targets -- -D warnings` is GREEN; the old
  pre-existing debt was cleared. It is a real release gate (docs/RELEASE.md), so
  keep it green: your diff must add no new lints.
- PDF password probes (`src/pdf.rs`): `select_password`/`can_open`/`needs_user_password`
  are the fallback-aware openers (bare-name pdftoppm with no sibling `pdfinfo` -> probe by
  rendering page 1). Any "can this PDF open / does it need a password" check MUST route
  through these, NOT `pdf::info` directly: `info` has no fallback, so it Errs on bare-name
  pdftoppm and misclassifies EVERY PDF as "needs password". Poppler gets the password as
  `-upw` argv (visible in `ps`) regardless of source (`--password`/env/`--password-file`);
  only shell history + unlocr's own argv are protected, so don't claim more. Encrypted-PDF
  tests need `qpdf` (poppler can't create one) and skip when it/pdftoppm/pdfinfo are absent.
- Public lib API (consumed by gui crate): `run_ocr_job` + `OcrOptions` + `Progress`
  + `render_pages`/`render_page` (cached PDF->PNG for previews; the GUI preview pane
  calls the singular `render_page` per page) + `resolve_output_path` +
  `write_markdown_output` (the shared single/pages/both write sink, used by BOTH
  `ocr::run_pdf` and the GUI `run_ocr`) + `duplicate_stems` (clap-free).
  Keep these stable; the GUI links via `path = "../.."`.
- Output path is resolved by the shared `resolve_output_path(out_dir, out_file, stem)`
  called from BOTH CLI `ocr::run_pdf` and GUI `run_ocr`. `-o`/`out_file` is a single
  output file, single-input only (both paths guard `inputs.len() > 1`). It appends `.md`
  only when no extension; a custom non-`.md` name writes fine but the GUI review pane
  (`read_text_file` is `.md`-only) cannot render it. GUI-ONLY EXCEPTION: for a default
  (no `out_file`) path the GUI versions the stem via `next_free_stem` (worker.rs) so
  re-OCR'ing the same PDF writes `foo.md`, `foo-2.md`, ... (or `foo/`, `foo-2/` in pages
  mode) instead of overwriting. The CLI and any explicit `-o` still overwrite. Each GUI
  run now points at its OWN file, so deleting one run's `.md` no longer strands the others
  (jobs schema is v5: `page_count`/`duration_ms`/`backend`/`output_mode` recorded per run).
- Bare `cargo build`/`cargo test` build the root CLI ONLY (gui is a workspace member
  with no default-members). After changing the public lib API (`OcrOptions`,
  `Server::start`, `run_ocr_job`, ...) run `cargo build --manifest-path
  gui/src-tauri/Cargo.toml` (or `cargo build --workspace`) or gui breakage stays hidden.
- Tests favor a pure helper + assert over spawning/network: extract arg-vec builders
  (e.g. `server::local::server_args`) and stub HTTP servers for the OpenAI path (`src/server/tests.rs`).
- Batch input: positionals accept files, folders, globs; `--from-list FILE` +
  `--recursive`. `expand_inputs` (`src/inputs.rs`) dedups/sorts to a concrete PDF list.
- Binary searches PATH then Homebrew prefixes (/opt/homebrew/bin, /usr/local/bin).
  Install hints in `src/preflight/hints.rs` are cross-platform (supporting macOS, Windows, and Linux via various package managers).
- Model GGUFs download from HF on first run, defaulting to the executable directory
  (`src/model/mod.rs`) or `--model-dir`. Tools share its `tools/` root; it must be
  writable. Old per-user caches are not moved automatically; settings/previews
  remain per-user. Reuse only matching OCR2 artifacts, not OCR1 cache binaries.
- TWO distinct model repos, do not conflate them:
  - Local llama.cpp (managed-local path): the quantized GGUF build
    `AtomicChat/Unlimited-OCR-2-GGUF` (`REPO` in `src/model/mod.rs`), pinned revision
    `b2cda9bb25ad9dd5585194a528d66a8f2d068c54`, with SHA256s and shared F16 mmproj. Downloaded + cached;
    this is what `--quant`/the GUI quality tiers select.
  - Remote full-precision model: `baidu/Unlimited-OCR-2` (`UNLIMITED_OCR_REPO` in
    `src/cli_args.rs`), NOT downloaded by unlocr. The served name can differ (official
    SGLang: `Unlimited-OCR-2`). `--gpu` only fills generic URL/model defaults; it does
    not establish stock vLLM compatibility or provision the specialized SGLang wheel.
    GUI remote fields are editable connection details, not backend installation.
  Architecture-family comments may still say DeepSeek-OCR; that does not identify OCR1 weights.
- `server::local::server_args` passes no `-ngl`. GPU offload requires a compatible
  GPU-enabled build/hardware; e.g. `LLAMA_ARG_N_GPU_LAYERS=99` for a CUDA build.
  Published x64 managed engines are CPU builds. Inspect actual server placement logs.
- `colab/` is an unverified pinned b11913+in-repo OCR2 patch CUDA build path using
  AtomicChat GGUFs. It does not use the old FastAPI/OCR1 adapter or prove T4 success.
- `--dpi` controls raster pixels, not vision policy. Pinned local
  `--image-max-tokens 273` selects Base; omit for dynamic tiling/Gundam. This and
  `--chat-template` are startup settings; GUI changes require reload. SGLang OCR2
  explicitly uses request `images_config.crop_mode` from its version-matched config;
  do not forward arbitrary Python knobs to generic OpenAI endpoints.
- Local DRY 1.0 / repeat penalty 1.3 are inherited defaults requiring OCR2 quality
  comparison. DRY is not the official n-gram/page guard and may penalize legitimate
  repeated tables/headers. `dry_allowed_length` defaults to 4; whole-context `-1`
  maps to fixed 32768. Keep sampler fields profile-specific and shared across
  stream/nonstream. Result conversion is an application setting, not a promise
  made by a prompt; parse structural page boundaries before cleaning layout markup.
- Numeric knobs need explicit range guards: clap does not bounds-check the CLI, and
  a direct `invoke()` bypasses the GUI's HTML `min=` form clamp. The single shared
  sink is `OcrOptions::validate()` in `src/options.rs` (rejects dpi==0 /
  max_tokens==0 / image_max_tokens==Some(0) / non-finite or <=0 repeat_penalty /
  page first==0 or last<first). CLI `main.rs::run` and GUI
  `cmd_run/ocr/validation.rs` BOTH call it, so add a new numeric knob's guard THERE,
  not in two duplicated front-end checks. (`image_max_tokens` is a load-time flag, so
  GUI `load_model` also guards it before `Server::start`.) `model::require_file` is the
  analogous single sink for `--model`/`--mmproj`.
  Document budgets also reject zero page/request/context/payload limits, output
  ceilings below the per-page estimate, incompatible Pages caps and checked-arithmetic
  overflow. Do not duplicate these guards in separate front ends.
- A per-request body knob must be added to BOTH `ocr_via` and `ocr_via_stream`
  (stream + non-stream paths). Route it through a shared helper (`apply_sampling`).
- rust-analyzer inline diagnostics can lag the source (saw repeated false
  "no such field" on `Progress::Download {done,total}` while cargo was green).
  Trust `cargo build`/`cargo test` over the editor diagnostics; re-check, don't chase.
- Child-cleanup is platform-split (`src/server/local.rs`): Linux sets
  `prctl(PR_SET_PDEATHSIG, SIGKILL)` and Windows assigns the child to a JobObject with
  `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, so llama-server dies with the parent (incl. a
  Ctrl-C/SIGINT exit that skips `Drop`). macOS has NEITHER, so a SIGINT there can still
  orphan llama-server. Abnormal exit (SIGKILL/segfault; also `panic=abort`) skips `Drop` on
  every platform, and on macOS there is no kernel kill-on-parent-death to backstop it, so a
  warm GUI model can be stranded. A parent-side watchdog cannot help (it dies with the parent),
  and llama-server is not ours to patch; recover with `pkill llama-server`. (These pull in
  `libc`/`windows-sys` as per-OS deps in Cargo.toml.)
- Release profile tuned for size (opt-level=z, lto, panic=abort).
- BSD sed (macOS) has no `\b`; use plain patterns or `[[:<:]]`/`[[:>:]]`.
- `src/preflight/system.rs` parses Linux `/proc/cpuinfo` with the literal prefix
  `"core id\t\t: "` (TWO tabs) and `"physical id\t: "` (one tab). This is CORRECT, not
  a bug: the x86 kernel (`arch/x86/kernel/cpu/proc.c`) prints
  `seq_printf("core id\t\t: %d\n", ...)` with two tabs to align the colon. Do not
  "fix" it to one tab (twice flagged in review, twice refuted against the kernel
  source). ARM `/proc/cpuinfo` has no `core id`/`physical id` fields, so the fn
  returns `None` there by design.
- `Progress::Page { page, total }`: `total` is the number of pages processed THIS run
  (the rendered `--pages` subset size), NOT the document's page count. A ranged run
  (`--pages 5-15`) emits `total` = 11; the GUI progress bar reflects the run span,
  not the whole PDF. The field doc says so explicitly now.
- `preflight::sysreq` rates the `system.rs` probes into a `SystemInfo` the GUI renders.
  The static probes (RAM/CPU/model/GPU) are memoized per-process via a `OnceLock`
  (`detect_gpu` shells `system_profiler` ~1-2s on macOS / `lspci`+`nvidia-smi` on
  Linux); only disk free is re-probed per call (it changes as models download).

## Historical Tauri GUI run log (2026-06-28)

This is an OCR1-era snapshot, not current OCR2 API/cache/quality metadata or
evidence that OCR2 inference or present-day acceptance checks have passed.

Goal: Finish the Tauri 2 desktop front end -- harden single-PDF run flow, complete
Workspace UX, fill stubbed views, fix packaging/CI. (46 iterations, board: `.eatahorse`)

### Completed (17 tasks)

- GUI-01: cross-platform path helper for Windows .md output paths
- GUI-02: `keep_images` wired end-to-end; `ocr://images-kept` event surfaced in UI
- GUI-03: `subscribeOcrEvents` awaited before `invoke('run_ocr')` (listeners-before-invoke proven by code at main.js:904/918)
- GUI-04: redundant preflight removed; single `preflight::check` per run
- GUI-05: real CSP set in tauri.conf.json; `read_text_file` restricted to .md files via allowlist (not just OS denylist)
- GUI-06: `validate_quant` added to `model::check_presence`
- GUI-07: `tauri-plugin-dialog` added; native OS file picker wired to field + file list
- GUI-08: streaming token transcript -- SSE parse in `src/server/mod.rs`, `Progress::PartialText`, `ocr://partial-text` event, live append in `main.js`
- GUI-09: editable prompt row in index.html; defaults to `OcrOptions::default().prompt`; forwarded in run payload
- GUI-10: engine segmented control removed (only one engine exists)
- GUI-11: quality tiers map best/good/less to BF16/Q8_0/Q4_K_M
- GUI-13: batch runs -- multi-file list, per-file progress in main.js (lib.rs already looped)
- GUI-14: Library view -- `history.json` in Tauri app-config dir; `load_history`/`append_history` commands; past runs list + re-open in review pane
- GUI-15: Settings view -- `settings.json` in app-config dir; model-dir, llama-bin, quant/DPI/max-tokens, cache-clear wired
- GUI-16: Board view -- kanban in index.html (`data-view=board`); `makeBoard()` fed by `list_jobs`; `recordRunOutcome` fires on done/failed
- GUI-17: app icons verified present (32x32.png, icon.icns, icon.ico, etc.)
- GUI-18: root CI extended to cover gui crate; Cargo.toml overclaiming comment fixed

### Blocked

**EH-0011 -- GUI-12 PDF preview pane** (status: `blocked`, path: `.eatahorse/tasks/blocked/EH-0011-gui-12-pdf-preview-pane.md`)

Both implementation bites were completed (lib.rs `rasterize` command + main.js page/zoom
render), but the acceptance check ("Selected PDF first page renders and page/zoom controls
work") was never verified. The runner moved it to blocked without logging an explicit
reason; by analogy with EH-0003 and EH-0010 (same pattern in this session), the block is
a runtime verification gap: no live desktop session, no populated model cache, no sample
PDF, and no automated harness substitutes for visual confirmation.

Constraint for the next run: do NOT re-check acceptance speculatively. To close this task
you need either (a) a `cargo tauri dev` session with a real PDF that confirms the first
page image appears and page/zoom controls respond, or (b) a `#[tauri::command]` test
that calls the rasterize command and asserts a non-empty PNG is returned.
