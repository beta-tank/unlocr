# Plan: Layout-Preserving PDF Export for Unlimited OCR 2

Research date: November 15, 2026.

Status: stages 0–5 are implemented; automated checks, the Windows MSVC build, and NSIS packaging are complete. Manual visual acceptance, running on Windows, and validation with a real OCR model remain pending. Results: [PDF_LAYOUT_EXPORT_VALIDATION.md](PDF_LAYOUT_EXPORT_VALIDATION.md); usage: [PDF_LAYOUT_EXPORT.md](PDF_LAYOUT_EXPORT.md).

## Goal and Sequence

1. Add a dedicated tab to the GUI's left menu for creating PDFs from one or more documents containing recognized markup and content.
2. Once the standalone PDF workflow is ready, add a checkbox to also save a PDF after OCR, independently of the selected primary format.
3. Then add a separate operation on the new tab to convert markup to plaintext or Markdown using the application's existing logic.
4. Run checks and build the Windows version of the application.

Recommended architecture: a shared “Unlimited OCR 2 markup → structured document → PDF” pipeline used by both the dedicated tab and automatic saving after OCR.

## 1. Current Project State

| Area | Current state | Relevance to the task |
| --- | --- | --- |
| OCR formats | `ResultFormat::{Markdown, Text, Raw}` in `src/options.rs` | PDF must be an additional output, independent of the primary format |
| Conversion | Public `format_result()` in `src/output.rs` | Basis for converting imported markup to Markdown/plaintext |
| Recognition | `ocr_pages()` in `src/job.rs` | The original model response is available here before coordinates are removed |
| OCR output | `OcrOutput` contains the primary text and per-page text | When Markdown/Text is selected, the original markup is not saved separately |
| Saving | `write_markdown_output()` in `src/output.rs` | Shared save point for the primary output, but not a PDF generator |
| GUI | Static HTML/CSS and ES modules, Tauri 2 | The new tab does not require a new frontend framework |
| Export | `export_markdown()` via pandoc in `gui/src-tauri/src/cmd_run/fs.rs` | Ordinary text export does not reconstruct coordinate-based layout |
| Windows | `docs/DEVELOPMENT_WINDOWS.md`, `.github/workflows/release-gui.yml` | Windows builds and NSIS packaging from Linux are already supported |

Key change: retain the original model response before cleanup. Generating a PDF from finished Markdown is insufficient: coordinates and some structure have already been lost by that point.

The current `ocr_pages()` recognizes pages individually. Do not assume that the application already uses the model's document mode with cross-page context.

## 2. Unlimited OCR 2 Markup and Sources

Primary sources checked during research:

1. [baidu/Unlimited-OCR-2 model card](https://huggingface.co/baidu/Unlimited-OCR-2).
2. [Official postprocessing description and syntax examples](https://github.com/baidu/Unlimited-OCR/blob/64e6f066023b305ab03860603a9cf358a8b70148/utils/README.md).
3. [Official parser and converter](https://github.com/baidu/Unlimited-OCR/blob/64e6f066023b305ab03860603a9cf358a8b70148/utils/process_unlimitedOCR2.py).

Syntax example from upstream, not a complete real recognition result:

```text
<PAGE><BLOCK>title<LEVEL1>[x1,y1,x2,y2]<FORK>text ...
<BLOCK>text[x1,y1,x2,y2]<FORK>body ...
<BLOCK>cross_table[bbox]<FORK><table>...</table>
<PAGE><BLOCK>append_table[bbox]<FORK>...
```

### Required Support

- `<PAGE>` — page boundaries, including empty pages.
- `<BLOCK>` — start of a block.
- `<FORK>` — separation of metadata and content.
- `<LEVELn>` — heading level.
- Bounding box — block position.
- `<MERGE>` — block merge relationships.
- `cross_text` / `append_text`, `cross_table` / `append_table` — continuations.
- HTML tables, including `rowspan` and `colspan`.
- Images, captions, formulas, headers and footers, and page numbers.

Important discrepancy: the project's existing code assumes coordinates of `0–999` and limits numbers to three digits. Official v2 postprocessing permits `1000` and handles out-of-range values. The new parser must not be based solely on the current `split_layout_prefix()`.

### Layout Preservation Semantics

- Preserve pages, block positions, columns, headings, tables, and reading order.
- Keep text searchable and copyable.
- Restore illustrations from attached resources or source pages.
- Fit fonts and line wrapping to the block geometry.

Markup alone does not guarantee information about original fonts, physical page dimensions, or illustration pixels.

| Input | Output |
| --- | --- |
| Raw markup only | PDF with reconstructed geometry; page size is set in the UI |
| Markup and source pages/resources | PDF with the actual aspect ratio and restored illustrations |

An application-specific, versioned document file is useful for reusing application results: pages, dimensions, original markup, and resource references. This is an application format, not a declared Unlimited OCR format.

## 3. PDF Library Selection

### Recommendation: krilla

Sources:

- [krilla 0.8.2 documentation](https://docs.rs/krilla/0.8.2/krilla/).
- [krilla capabilities and limitations](https://github.com/LaurenzV/krilla).
- [printpdf documentation](https://docs.rs/printpdf/latest/printpdf/).

Reasons for choosing `krilla`:

- Rust, MIT/Apache-2.0 licenses.
- Text and graphics positioning.
- OpenType and font subset embedding.
- Raster images.
- Structured PDF support.
- Suitable for converting an already prepared layout representation to PDF.

Limitation: `krilla` does not handle text wrapping, table layout, or document pagination. A separate layout layer is required. Evaluate `parley` for text wrapping and font selection.

The minimum Rust version for the reviewed `krilla 0.8.2` is **1.92**. Confirm compatibility with a prototype.

| Option | Assessment |
| --- | --- |
| `printpdf` | Suitable candidate with positioning, fonts, and HTML capabilities; compare with `krilla` using a small prototype |
| `lopdf` / `pdf-writer` directly | Require more low-level work |
| Pandoc → PDF | Does not automatically preserve coordinate-based layout; requires a separate PDF engine |

Preliminary decision: start with `krilla`, confirming the choice after testing Cyrillic text, tables, text search, and a Windows build of a small prototype.

## 4. Implementation Stages

### Stage 0. Contracts and Quality Criteria

Owner: main agent.

Define before parallel work begins:

- `LayoutDocument`, `LayoutPage`, `LayoutBlock`, `BoundingBox`.
- Storage of physical page dimensions and normalized coordinates.
- Representation of resources and inter-block relationships.
- Diagnostic format.
- Contracts for import, PDF generation, and batch processing results.
- Naming and collision prevention rules.

Store the physical page structure separately from logical text merges. For PDF, a table continuation remains on its own page; for Markdown, it can be logically merged.

Completion criterion: contracts are agreed upon and allow independent development of the parser, renderer, and GUI.

### Stage 1. Markup Parser and Test Documents

Owner: subagent A.

Proposed files: `src/layout/`.

Tasks:

1. Implement a document-level v2 parser.
2. Support the variants with suppressed special tokens already present in the application, as well as legacy markup.
3. Preserve empty pages, block order, and continuation relationships.
4. Handle coordinates of `1000`, invalid rectangles, unknown types, and truncated responses.
5. Return diagnostic messages instead of silently losing content.

Test set: two columns, Cyrillic text, a table with merged cells, a table continuation, an empty page, a figure, a formula, and a malformed block.

Completion criterion: structure and coordinates are reconstructed from fixtures; errors do not cause crashes or text loss.

### Stage 2. PDF Generator

Owner: subagent B after the structures are finalized.

Proposed files: `src/pdf_export/`.

Tasks:

- Validate `krilla` with a prototype and pin the dependency.
- Map coordinates to page dimensions.
- Implement line wrapping and text size fitting within blocks.
- Embed fonts with Cyrillic support and define fallbacks for other scripts.
- Render HTML tables with `rowspan`/`colspan`.
- Place images from resources or crops of source pages.
- Define and implement formula handling: crop from the source page when available, and use a separate math renderer for standalone markup.
- Add cancellation and progress reporting.
- Save files atomically.

Block overflow must not be hidden by clipping. A predictable fitting algorithm and explicit diagnostics are required when content does not fit.

Completion criterion: the PDF opens, text extracts correctly, blocks are in the expected positions, and tables and images retain their geometry.

### Stage 3. Dedicated PDF Creation Tab

Owner: subagent C. The scaffold may be developed in parallel with stage 2.

Main integration points:

- `gui/src/index.html`.
- `gui/src/rail.js`.
- `gui/src/main.js`.
- New module `gui/src/pdf_export.js`.
- New Tauri commands and their registration in `gui/src-tauri/src/lib.rs`.
- `gui/src/locales/en.json`.

UI:

- “Create PDF” tab in the left menu.
- Import one or more markup files.
- Document list with individual statuses.
- Output folder selection.
- Page size and orientation for markup without metadata.
- Option to attach the source PDF/images.
- Start, cancel, and open the result.
- Per-document error reporting.

By default, multiple imported documents produce multiple PDFs, one per document.

Import and generation must work without a loaded OCR model. Use a backend file dialog and a separate allowlist of imports, following current Tauri conventions. Run long operations through `spawn_blocking`.

Completion criterion: batch generation works; a failure in one document does not stop the others; the UI remains responsive.

### Stage 4. Automatic PDF After OCR

Dependency: the standalone PDF workflow is complete and verified.

Owner: main agent or subagent D.

Add a checkbox:

> Also save a PDF with reconstructed layout

Tasks:

1. Retain each page's raw response before `format_result()` and streaming cleanup.
2. Pass page dimensions and required resources to the renderer before deleting the temporary directory.
3. Use the same PDF pipeline as the dedicated tab.
4. Persist the setting with a default of `false`; wire it through the existing `patchSettings()`.
5. Add the PDF as a separate artifact in the result and history.

Main integration points:

- `src/job.rs`, `src/options.rs`, public exports in `src/lib.rs`.
- `gui/src-tauri/src/cmd_run/ocr.rs` and `gui/src-tauri/src/cmd_run/ocr/`.
- `gui/src-tauri/src/settings.rs`, with database storage for settings/artifacts if needed.
- `gui/src/options.js`, `gui/src/run_ocr.js`, `gui/src/settings.js`.
- Save format settings UI and localization.

Integration details:

- Save the primary Markdown/Text/Raw output according to the user's selection.
- For `single/pages/both`, create one additional PDF per source document by default.
- A name such as `report.ocr.pdf` must prevent overwriting the source `report.pdf`; version the entire output set.
- Do not add PDFs to a list the frontend treats as Markdown files: extend the artifact contract with explicit types.
- Currently, `ocr://done` is sent before files are written. Separate recognition completion from save completion.
- If PDF generation fails, preserve the primary output and display the additional export error separately.
- Account for existing user changes and public API compatibility; always build the entire workspace after core changes.

Completion criterion: all three primary formats work with the checkbox; reruns do not damage source files; generating a PDF does not require repeating OCR.

### Stage 5. Markup → plaintext / Markdown on the New Tab

Dependency: stage 4 is complete, following the requested sequence.

Owner: subagent A.

Add a separate conversion operation with a choice of Markdown or Plaintext.

Use the existing `format_result()` as the basis. It is documented as page-level, so a multipage file requires a wrapper that:

- Preserves page boundaries and numbering.
- Produces a valid complete document.
- Uses existing cleanup without duplicating it in JavaScript.
- Accounts for continuation relationships where document-level merging is required.

This operation does not require a model, pandoc, or the PDF renderer.

Completion criterion: batch conversion creates `.md`/`.txt` files, preserves content, and leaves no control markers.

### Stage 6. Validation and Windows Build

Owner: subagent E after integration.

Check:

- Parser behavior with official syntax and malformed data.
- PDF: page count and dimensions, extracted text, block positions.
- Visual comparison of selected fixtures using Poppler.
- Cyrillic text, tables, images, formulas.
- Batch processing, cancellation, reruns.
- Automatic PDF saving with Markdown/Text/Raw.
- Settings persistence and reopening history.

Common commands from the repository root:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
cargo doc --workspace --no-deps --locked
cargo build --workspace --locked
node --test gui/tests/*.test.mjs
```

Also check the syntax of modified JS modules and validate localizations.

#### Windows

Use `docs/DEVELOPMENT_WINDOWS.md`. Its information about the installed environment comes from a previous check; verify that the tools and SDK are currently available before building.

After checking the environment and setting the variables from section 4 of the instructions:

```bash
# Working directory: repository root
cargo build --workspace --release --locked --target x86_64-pc-windows-msvc
```

```bash
# Working directory: gui/src-tauri
npx --yes --package @tauri-apps/cli@2.12.4 tauri build \
  --target x86_64-pc-windows-msvc --bundles nsis
```

Expected artifacts:

- `target/x86_64-pc-windows-msvc/release/unlocr.exe`.
- `target/x86_64-pc-windows-msvc/release/unlocr-gui.exe`.
- `target/x86_64-pc-windows-msvc/release/bundle/nsis/*-setup.exe`.

Compute SHA256 after packaging. Separately test installation, the new tab, and automatic PDF generation after real OCR on Windows. If needed, build MSI/WiX natively on Windows according to the instructions.

## 5. Subagent Work Allocation

| Owner | Area of responsibility | Dependencies |
| --- | --- | --- |
| Main agent | Contracts, shared-file integration, final acceptance | Start of work |
| A | Parser, fixtures; text conversion later | Stage 0 contracts |
| B | PDF renderer, fonts, tables, and images | Document structure contract |
| C | New tab and Tauri import/export bridge | Command and result contract |
| D | Raw response retention, automatic PDF, settings, and artifacts | Verified standalone PDF workflow |
| E | Integration checks and Windows package | All features integrated |

Once contracts are finalized, run A + B + C in parallel.

The main agent integrates shared files — `Cargo.toml`, `src/lib.rs`, Tauri command registration, and central settings — to avoid conflicting changes.

Provide each subagent with:

- Finalized contracts and the permitted scope of changes.
- Links to primary sources and test data.
- Specific completion criteria and validation commands.
- A requirement to return a list of changes, validation results, and unresolved issues.

Completion order:

```text
Contracts
    ↓
Parser + PDF renderer + GUI scaffold
    ↓
Working dedicated PDF tab
    ↓
Additional PDF after OCR
    ↓
Markup conversion to plaintext / Markdown
    ↓
Full validation → Windows build → testing on Windows
```

## Main Acceptance Criterion

The output preserves the geometry of recognized blocks and pages. A valid PDF file or ordinary Markdown reflow alone does not meet this criterion.
