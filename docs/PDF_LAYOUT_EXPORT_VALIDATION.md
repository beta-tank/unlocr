# PDF layout export — Stage 6 validation

## Browser regression check: bounded diagnostics (2026-11-15)

After the Japanese-font and diagnostics fix, the static frontend was exercised
in headless Chromium 159 using Playwright CLI. The actual `renderOcrArtifacts()`
module rendered 800 synthetic missing-glyph warnings and a Japanese source path
inside Review. Both disclosure levels were opened and all original messages were
retained. At 1280 px viewport width, panel width/scrollWidth were both 1168 px;
at 1024 px they were both 912 px. Body scrollWidth matched the viewport in both
cases. The inner diagnostic scroller was 196 px tall and reached the last warning;
the surrounding panel remained bounded (287/306 px tall respectively).
The OCR settings panel did not contain the results. A screenshot at 1024×768 was
visually inspected. This is a browser layout check with synthetic data, not native
Windows/Tauri or real-model acceptance.

Date: **2026-11-15 (UTC)**. Version: **0.3.2**.

## Result

**All requested automated gates, the Windows x64 MSVC release workspace build,
and NSIS packaging passed.** Latest Japanese-fix counts: **242 Rust tests,
14 Node tests, 29 JS syntax checks, 452 locale keys**. Main review added font-notice packaging
resources, the inherited workspace Rust 1.99 minimum, and usage/plan documentation;
then fixed raw-only JSON rendering, added the separate `Progress::PdfRendering`
phase and GUI status forwarding, improved cancellation, and corrected the Noto
Google copyright notices. The latest follow-up adds the official Noto Sans CJK JP
2.004 fourth fallback and the user's Japanese text/table regression, plus grouped,
bounded diagnostics in Review with a source label and one notification summary.
All gates and Windows build/packaging were rerun on this revision. Verification
edits were limited to formatting the new renderer test and updating this report.
Native Windows runtime acceptance, live visual acceptance, and real-model OCR
acceptance remain **unverified**; successful cross-compilation does not close them.

Validated the integrated, dirty working tree based on commit
`d4a356610f15df91fd7a801904f1b76838b39b0b`, including the untracked layout/parser,
PDF renderer, fonts, GUI commands/modules/tests, and plan. The commit alone does
not reproduce these artifacts. No commit was created.

Verification-owned changes:

- Ran `cargo fmt --all`: only module ordering in `src/lib.rs` and
  `gui/src-tauri/src/lib.rs` needed correction.
- Added this report. Existing implementation changes were preserved.
- Updated the Windows development guide to point to this newer validation and
  artifact record after the main-review packaging changes.

## Required gates

Commands below ran from the repository root. Rust gates ran sequentially;
independent JavaScript checks ran separately. All final results had exit code 0.

| Command/check | Result |
| --- | --- |
| `cargo fmt --all`, then `cargo fmt --all -- --check` | Passed; latest pass formatted the Japanese regression test in `src/pdf_export/tests.rs` |
| `cargo clippy --workspace --all-targets -- -D warnings` | Passed |
| `cargo test --workspace --locked` | **242 passed**, 0 failed, 0 ignored: 151 core + 13 CLI + 78 GUI |
| `cargo doc --workspace --no-deps --locked` | Passed; workspace documentation generated |
| `cargo build --workspace --locked` | Passed; host CLI and GUI |
| `node --test gui/tests/*.test.mjs` | **14 passed**, 0 failed, 0 skipped, 0 cancelled |
| First-party JS syntax script from `DEVELOPMENT_WINDOWS.md` §3 | **29 files passed**: 26 `gui/src/*.js`, 2 test `.mjs`, and classic `gui/src/assets/i18n.js` |
| Locale validation script from `DEVELOPMENT_WINDOWS.md` §3 | Passed: the sole shipped locale `en.json`, **452 keys** |

Localization checks included JSON syntax, duplicate-key rejection, dictionary
and string-value checks, key parity with English, and exact UTF-8/sorted-key/
two-space-indent/trailing-newline formatting. Vendored JS was excluded as instructed.

During initial verification, also ran `cargo test --workspace --locked -- --nocapture` to resolve the documented
risk of tool-dependent tests returning early while appearing as `ok`. Again,
**237 passed**, with no skip messages on that earlier revision. The final exact
test gate at that historical code/license checkpoint passed all 241 tests after
four regression tests were added. The latest Japanese-fix gate passed 242 tests.
GUI binary and both doc-test suites each contain zero tests; these are not included
in the totals. Poppler's missing-file and
invalid-page-range stderr came from passing negative-path tests.

### Review follow-up checks

After the main-review changes, reran the following successfully (all exit code 0):

- `cargo fmt --all -- --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo doc --workspace --no-deps --locked`
- `cargo build --workspace --locked`
- `cargo metadata --locked --format-version 1 --no-deps`, asserting that both
  `unlocr` and `unlocr-gui` report `rust_version` **1.99**.
- The exact Windows release and pinned NSIS commands recorded below.
- Byte-for-byte comparisons of all three staged font notices against their
  source files; generated NSIS install/uninstall instruction inspection.

The first metadata-only follow-up retained the earlier test results. The historical
code/license follow-up, starting **06:11:27Z**, reran **all** exact gates in the
table, including full Rust/Node tests, syntax, and locales. Four new core tests
raise the final Rust count from 237 to **241**. Final documentation diff whitespace
check: `git diff --check` passed.

### Latest Japanese user bug-fix verification

The **06:38–06:41Z** follow-up on 2026-11-15 supersedes the historical
241-Rust/11-Node/444-key checkpoint above. All gates in the table passed, followed
by the Windows release workspace build and pinned Tauri 2.12.4 NSIS build.
`cargo test --locked pdf_export:: -- --nocapture` additionally passed **11/11**
renderer tests, with no skip messages. Poppler actually extracted the regression
PDF's Japanese text and table cells; the test asserts no `missing_glyph`
diagnostics and output size below 1,000,000 bytes (font subsetting).

The corpus includes the user's `【ソウル】生命すべての源。数値化できる王ムグィン、墓王ニト、イザリス`
text, kana/kanji/punctuation, Latin/Cyrillic, and a Japanese table. The existing
unsupported-character regression still diagnoses U+0378 while no longer
diagnosing the supported U+6F22 kanji. `text.rs` embeds the CJK font as fallback 4.
The bundled font and a fresh download from the official pinned `Sans2.004`
release URL both hash to
`68a3fc98800b2a27b371f2fb79991daf3633bd89309d4ffaa6946fd587f375b5`.

The 14 Node tests include bounded/grouped large warning lists, preservation of
every diagnostic, Review placement/history styles, safe source/result labels,
reused open-error status, and one completion notification summarizing the run.
These are DOM/invoke mocks and source/style assertions, not browser acceptance.
No browser work was performed in this verification pass. No functional bug or
automated-gate failure was found. Node emitted a non-failing experimental
localStorage warning; packaging warnings are recorded below.

Japanese support is horizontal and uses JP-region glyph forms; vertical writing,
ruby layout, universal script coverage, human visual acceptance and native Windows
runtime remain unverified or unimplemented as applicable. Extraction assertions
remove whitespace before comparing text, so they do not establish exact Japanese
spacing, reading order, or typographic quality.

## Coverage and limits

| Stage 6 requirement | Executed evidence | Remaining limit |
| --- | --- | --- |
| Official syntax and damaged layout | `layout::parser::tests`: official fixture, suppressed/legacy forms, metadata order/case, 1000-range/clipped/invalid geometry, empty pages, continuation/merge relationships, malformed levels, truncation and every UTF-8 fixture prefix | Fixtures and synthetic responses, not a newly collected real-model corpus |
| PDF page count, size, text and block positions | `pdf_export::tests::poppler_text_geometry_tables_images_and_math`: actual `pdfinfo` asserts 3 pages and 400×500 pt; `pdftotext -bbox` asserts Cyrillic extraction, column coordinates, wrapping bounds and table text placement | Synthetic fixture dimensions and selected bounds, not exhaustive geometry/reading-order validation |
| Raw-only JSON pages (final review fix, +3 tests) | `raw_only_pages_keep_metadata_and_get_unique_ids_and_diagnostics` preserves physical page number/size/source/raw, gives parsed blocks unique IDs and remaps diagnostics without mutating caller data; `multiple_raw_pages_in_one_physical_page_are_rejected_before_output` rejects ambiguous multi-page raw content before publishing/progress; `raw_only_json_renders_searchable_text_at_physical_page_size` extracts Cyrillic and asserts 300×200 pt via Poppler | Synthetic JSON; no live imported-file GUI acceptance |
| Poppler raster comparison | Same test runs `pdftoppm -r 72 -png`; checks 400×500 pixels, red/green source crops, blue explicit resource, merged-cell divider pixels, standalone formula ink and an all-white blank page | Automated raster assertions passed; no human visual comparison or screenshot acceptance performed |
| Cyrillic, tables, images, equations | Searchable `Привет`, `Альфа`, `Общий`; rowspan/colspan; source-backed image/equation crops; explicit image resource; standalone fraction rendered with latex-rust | Standalone equations are raster images, not searchable math; invalid/unsupported formula export is an explicit error |
| Fallbacks and diagnostics | `overflow_fallback_and_missing_resources_are_explicit`, parser diagnostics and missing-box export tests; Japanese regression extracts user text/table cells without missing glyphs using bundled Noto Sans CJK JP 2.004 | Horizontal JP-region fallback, not universal script coverage; no vertical writing/ruby; uncovered glyphs remain explicit diagnostics |
| Batch, cancellation, rerun | GUI command tests cover independent per-input failures, repeated no-clobber PDF export, cancellation, text batches, concurrent unique text publication; core writer tests cover atomic cancellation and competing writers | No live webview responsiveness, native picker, OS opener or interactive Stop/Run check |
| Automatic PDF with Markdown/Text/Raw | `optional_layout_pdf_preserves_raw_and_works_with_every_primary_format_and_mode`; failure preserves primary/raw; selected page dimensions; cancellation removes raster temp files | Stub HTTP OCR responses, not inference from a real model |
| PDF progress and cancellation (final review fix, +1 test) | `optional_layout_pdf_progress_is_a_separate_phase_after_all_recognition` asserts opt-in `(0,2),(1,2),(2,2)` progress after both recognition pages and no PDF progress when disabled; updated cancellation test cancels at PDF page 1 and asserts no page-2 event plus temp cleanup. GUI worker forwards `Progress::PdfRendering` as `ocr://status` with completed/total pages (source inspection and workspace builds) | Core progress/cancellation tested; live GUI status delivery and responsiveness not exercised |
| Whole-set names and source preservation | GUI worker tests cover single/pages/both naming, PDF+primary versioning, explicit names, source protection, dangling symlinks and no-clobber commit | Windows-specific runtime filesystem behavior was not executed |
| Settings and history | Node opt-in defaults/restores/narrow saves; Rust settings roundtrips; `typed_artifacts_and_pdf_warnings_survive_database_reopen`; artifact authorization/deletion and replaced-symlink tests; transactional schema migration tests | Database reopen tests are not a live installed-app restart |
| Frontend integration | Node mocks verify loaded-backend options, non-Markdown primary preview, PDF open authorization, warning text and failed-open preservation; syntax includes new PDF-tab module | No automated end-to-end exercise of `wirePdfExport()` and the new tab in a real Tauri webview |
| Layout → Markdown/plaintext | Shared converter tests cover page boundaries/blank pages, real page numbers, headings/entities, continuation/table merging, malformed/incomplete input, cancellation and atomic publication; command tests cover independent text batches | No interactive native Windows conversion check |

These are behavioral test results, not a measured line/branch coverage percentage.

## Current tools, SDK and MSRV

Rechecked the current environment rather than relying on the older guide results:

- Rust **1.99.1**, Cargo **1.99.1**; installed targets include
  `x86_64-unknown-linux-gnu` and `x86_64-pc-windows-msvc`.
- Node **v26.13.0**, Python **3.13.5**.
- Poppler `pdftoppm`/`pdfinfo` **25.03.0**, qpdf **12.2.0**; actual PDF and
  encrypted-PDF fixture operations ran. `pdftotext` also ran in the renderer test.
- Host pkg-config versions: dbus **1.16.2**, GTK **3.24.49**, WebKitGTK
  **2.54.0**, Ayatana appindicator **0.5.94**, librsvg **2.60.0**.
- `/usr/lib/llvm-19/bin/{clang-cl,lld-link,llvm-lib,llvm-rc}` exist;
  clang/LLD report **19.1.7**. `makensis` resolves to `/usr/bin/makensis`,
  version **v3.11-1**. `llvm-lib --version` and `llvm-rc --version` are not
  supported version probes; the former reports an unknown argument and the
  latter requires an input file. Their presence and successful build/packaging
  are the relevant evidence, not a claimed version from those probes.
- SDK include tree contains **10.0.26100**. Verified these directories:
  `/opt/windows-sdk/crt/include`, `/opt/windows-sdk/sdk/include/um`,
  `/opt/windows-sdk/crt/lib/x86_64`,
  `/opt/windows-sdk/sdk/lib/um/x86_64`, and
  `/opt/windows-sdk/sdk/lib/ucrt/x86_64`.
- Global `RUSTFLAGS`, `CARGO_ENCODED_RUSTFLAGS`, and `CARGO_TARGET_DIR` were unset.
- `krilla` is pinned to **0.8.2**. `latex-rust` is pinned to **3.0.3** with
  `png`; `cargo metadata --locked --format-version 1` confirms its declared
  **Rust 1.99 MSRV**. This raises the effective requirement beyond the plan's
  krilla-only 1.92 observation. Main review now declares `rust-version = "1.99"`
  in `[workspace.package]`, inherited by both root and GUI packages; Cargo metadata
  confirms both values. Builds passed on 1.99.1; exactly 1.99.0 and older
  toolchains were not tested.

### Fonts and license review

Confirmed `assets/fonts/` contains `NotoSans-Regular.ttf`,
`NotoSansArabic-Regular.ttf`, `NotoSansSymbols2-Regular.ttf`,
`NotoSansCJKjp-Regular.otf`, `OFL.txt`,
`STIX-OFL.txt`, and a provenance/coverage README. Text renderer uses
`include_bytes!` for the four Noto fonts; standalone math uses latex-rust's
bundled STIX Two Math and pure-Rust PNG rendering. Noto and STIX license texts
are SIL OFL 1.1; source notices are present.
The final `OFL.txt` additionally includes the exact supplied Google notices:
`Copyright 2015-2021 Google LLC. All Rights Reserved.` for Noto Sans/Arabic,
and `Copyright 2017 Google Inc. All Rights Reserved.` for Noto Sans Symbols 2.
The Japanese-fix notice also includes `© 2014-2021 Adobe (http://www.adobe.com/).`
for Noto Sans CJK JP; the provenance README identifies the unmodified official
2.004 release, pinned URL, hash, subsetting and coverage limits.

**Resolved by main review and verified in the rebuilt package:**
`tauri.conf.json` now maps `../../assets/fonts/{OFL.txt,STIX-OFL.txt,README.md}`
to `licenses/fonts/` via `bundle.resources`.

Evidence under `target/x86_64-pc-windows-msvc/release/`:

- Staged `licenses/fonts/OFL.txt` (4,659 bytes), `STIX-OFL.txt` (4,871 bytes),
  and `README.md` (1,366 bytes) each matched the corresponding source with `cmp`.
  All staged mtimes were **06:39:28Z** on 2026-11-15, including the updated OFL.
- Generated `nsis/x64/installer.nsi` lines **686–689**
  contain directory creation for
  `$INSTDIR\licenses\fonts`, and three `File /a /oname=licenses\fonts\…`
  instructions referencing the source notices.
- Lines **808–810** delete the three installed notices during uninstall;
  lines **822–823** remove the notice directories.
- `makensis` successfully compiled that script into the final installer below.

This confirms staged resources and compiled installation instructions for all
three notices. Actual installed files on a native Windows machine remain part
of the runtime acceptance check; the installer was not executed here.

Latest staged notice SHA256 values:

| Notice | SHA256 |
| --- | --- |
| `licenses/fonts/OFL.txt` | `be3159bf9ae42f6b0bfa7b6d5266b8f02b62b6dbc148dde1f0cbaf2b7fba1e56` |
| `licenses/fonts/STIX-OFL.txt` | `40961dedf94cbd6c8575135ecb32c0d438a4e65e9bfe8227d6a5f9a5ae102791` |
| `licenses/fonts/README.md` | `37bd5521455f0d9df123041799df7a2dd84f752118721c96f1c695b9f8951780` |

## Windows build and packaging

Used the §4 exports from `DEVELOPMENT_WINDOWS.md` as **per-command environment**
for both commands: prepend `/usr/lib/llvm-19/bin` to PATH;
`CC_x86_64_pc_windows_msvc=clang-cl`, `CXX_x86_64_pc_windows_msvc=clang-cl`,
`AR_x86_64_pc_windows_msvc=llvm-lib`; both C/C++ flag variables set to
`--target=x86_64-pc-windows-msvc -Wno-unused-command-line-argument /vctoolsdir /opt/windows-sdk/crt /winsdkdir /opt/windows-sdk/sdk`;
linker `lld-link`; target Rust flags
`-Lnative=/opt/windows-sdk/crt/lib/x86_64 -Lnative=/opt/windows-sdk/sdk/lib/um/x86_64 -Lnative=/opt/windows-sdk/sdk/lib/ucrt/x86_64`.

1. Repository root:
   `cargo build --workspace --release --locked --target x86_64-pc-windows-msvc`
   — **passed**, latest Japanese-fix follow-up **1m20s**; both CLI and GUI rebuilt.
2. Working directory `gui/src-tauri`:
   `npx --yes --package @tauri-apps/cli@2.12.4 tauri build --target x86_64-pc-windows-msvc --bundles nsis`
   — **passed**, latest follow-up Rust build **1m21s**, then one NSIS bundle produced
   (**15.11 MiB**), including the updated font notices. The size increase versus
   the historical 4.74 MiB installer reflects the newly embedded CJK font.

Packaging emitted the documented experimental cross-compilation warning,
skipped signing on the Linux host, and NSIS warning 5202 (`-OUTPUTCHARSET` disabled
on non-Win32). The follow-up also reported `NSIS.exe is missing. Recreating it`,
then verified its NSIS package and completed successfully. Exit code was 0.
The installer is unsigned. No MSI was requested.

### Final artifacts: freshness and SHA256

Checked with `stat`, `sha256sum`, and `file` **after packaging**,
after the latest Japanese-fix packaging finished at **06:40:56Z** on
2026-11-15. All three artifact mtimes match this run's
successful builds/packaging. Tauri patches the GUI executable, so these are final
post-bundle hashes, not intermediate Cargo hashes. Paths below are relative to
`target/x86_64-pc-windows-msvc/release/`.

| Artifact | Bytes | Modification time (UTC, 2026-11-15) | SHA256 |
| --- | ---: | --- | --- |
| `unlocr.exe` | 2,371,072 | 06:38:21.295883502 | `39991d4782fa514afa822198d35078f60d56cbba8ffd8a1acda399be7e42a0ad` |
| `unlocr-gui.exe` | 28,203,008 | 06:40:56.942279478 | `1f0e4cf7c4fe349263b7b98b4748b521bd9e2f4f0272e1a911ee050cbc78f37f` |
| `bundle/nsis/unlocr_0.3.2_x64-setup.exe` | 15,839,576 | 06:40:56.924947255 | `821e0c61f7a36bad770366c92c7733aa6070c5fc2bd3012b7fe108bf76dfc91d` |

`file` identifies the applications as x86-64 PE32+ console/GUI executables,
respectively. The installer is a PE32 i386 Nullsoft self-extracting bootstrapper;
Tauri reports its application target as x64.

## Blockers and acceptance handoff

No automated gate or build/packaging blocker was encountered. Before claiming
full Stage 6/product acceptance, the main reviewer still needs:

1. Human visual comparison of representative layout fixtures, including columns,
   merged tables, Cyrillic, images, equations, clipping/overflow and page breaks.
2. Native Windows installation/uninstallation and launch with WebView2; live new
   tab import, source mapping, output opening, batch isolation, cancellation and
   rerun; settings/history after restarting the installed application.
3. Real-model OCR on Windows with automatic PDF enabled for Markdown/Text/Raw,
   checking source preservation, artifact names, persisted warnings and layout
   quality against a reference corpus. No model was loaded or downloaded here.
4. Native Windows tests for `cfg(windows)` behavior. Cross-compilation compiled
   Windows production paths but did not execute Windows test binaries or EXEs.

The earlier font-notice packaging follow-up is resolved by the resource mapping
and NSIS evidence above. The Rust 1.99 minimum is now explicit in workspace and
package metadata; main review also updated usage documentation.

Latest Japanese-fix revision: all exact gates and cross-packaging passed, including
Japanese extraction, raw-only JSON and PDF-progress regression coverage. No gate errors or build
blockers were encountered; packaging warnings are recorded above.
This report records automated verification and cross-packaging success; it does
**not** claim native Windows runtime, live visual, or real-model acceptance.
