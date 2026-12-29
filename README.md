<div align="center">
<pre>
██╗   ██╗███╗   ██╗██╗      ██████╗  ██████╗██████╗
██║   ██║████╗  ██║██║     ██╔═══██╗██╔════╝██╔══██╗
██║   ██║██╔██╗ ██║██║     ██║   ██║██║     ██████╔╝
██║   ██║██║╚██╗██║██║     ██║   ██║██║     ██╔══██╗
╚██████╔╝██║ ╚████║███████╗╚██████╔╝╚██████╗██║  ██║
 ╚═════╝ ╚═╝  ╚═══╝╚══════╝ ╚═════╝  ╚═════╝╚═╝  ╚═╝

Unlimited-OCR-2 · Desktop & CLI
</pre>
</div>

**unlocr** recognizes text in PDFs and images. This fork can also turn a scan
into a **searchable PDF that follows the original page layout**. For example,
one desktop OCR run on `report.pdf` can produce both `report.md` and `report.ocr.pdf`.

## What changed in this fork

The [`ocr-2` branch of beta-tank/unlocr](https://github.com/beta-tank/unlocr/tree/ocr-2)
is based on [whit3rabbit/unlocr at `d7833a8`](https://github.com/whit3rabbit/unlocr/commit/d7833a844ea90dae3a668224381f658578dcc64d)
(version 0.3.2, July 10, 2026). [Compare the changes on GitHub](https://github.com/beta-tank/unlocr/compare/d7833a8...ocr-2).

| Area | Upstream at `d7833a8` | This fork |
|---|---|---|
| **Desktop UI** | Stopping local OCR unloaded the model. Startup checks could block the interface. | Checks run in the background. **Stop** cancels the active run and remaining batch while keeping the model loaded. You can dismiss progress popups or turn them off in Settings. |
| **Recognition** | Unlimited-OCR with the original GGUF weights and R-SWA engine. | [Unlimited-OCR-2](https://huggingface.co/baidu/Unlimited-OCR-2) with [AtomicChat GGUF weights](https://huggingface.co/AtomicChat/Unlimited-OCR-2-GGUF) and a patched llama.cpp. Choose Markdown, plain text or raw model markup. |
| **PDF output** | Markdown and desktop exports through Pandoc. | Save a searchable PDF alongside the text in one pass, or rebuild it later in **Create PDF**. Text, tables and illustrations follow the detected page and block positions. |

[Install this fork](#install-this-fork) · [Save a layout PDF](#save-a-layout-pdf) · [Desktop guide](gui/README.md) · [CLI reference](docs/CLI.md) · [Changelog](CHANGELOG.md)

## Save a layout PDF

1. In **Workspace**, import a PDF or image, select a model and click **Load model**.
2. Under **Processing**, choose the primary **Result format** and enable
   **Also save a PDF with restored layout**.
3. Click **Run OCR**. In **Markdown review → OCR results**, choose **Open layout PDF**
   and check any layout warnings.

The desktop app fits searchable text into detected boxes, keeps blank pages and
uses source images for illustrations and equations. It reconstructs the page:
fonts, spacing and table column widths can differ from the original. For another
export without running OCR again, open **Create PDF** and import saved layout
JSON or raw OCR markup. See [PDF export and examples](docs/PDF_LAYOUT_EXPORT.md).

<details>
<summary>Original desktop screenshot (before the fork)</summary>

<p align="center">
  <a href="assets/unlocr-screenshot.png" target="_blank">
    <img src="assets/unlocr-screenshot.png" alt="Original unlocr desktop interface" width="600" />
  </a>
</p>
</details>

## Local and remote processing

Local OCR can run offline after the first model and tool downloads. One
`llama-server` process serves successive pages. If you choose a remote endpoint,
it receives the selected page images. This project is independent of the
Unlimited-OCR team.

### OCR2 validation status

**Auto currently selects independent Pages for every backend.** Joint Document and
Windowed requests are experimental opt-ins: no backend/model/template combination
has completed the full acceptance matrix. `Multi page parsing.` is the
trained instruction, not a switch that enables shared document context.

The [real local CPU report](docs/OCR2_LOCAL_ACCEPTANCE.md) records a three-image
AD-Q4_K/Base run: identical stream/nonstream output with three PAGE markers and
explicit rejection of oversized input. It required an isolated loader because the
published Linux engine needs **GLIBC_2.43**; normal launch fails on this glibc 2.41
host. Preflight now fails before downloading models on incompatible runtimes.
The EOS/blank-page parser regression found by that run is fixed, but real
cross-page joining, native platform acceptance and the SGLang long-document
scheduler are not established. Stage 0 remains partial and stage 7 remains open;
see the [protocol report](docs/OCR2_PROTOCOL_VALIDATION.md). Synthetic tests are
kept distinct from real inference evidence.

---

## Requirements

To run `unlocr`, you need:
1.  **poppler** (provides `pdftoppm` for rasterizing PDF pages to images).
2.  **llama-server** — for local OCR, **llama.cpp b11913** (commit `7aca0d2ea8d92b56911233b822db01f9fbb1ae50`) with [`llama/unlimited-ocr2.patch`](llama/unlimited-ocr2.patch). Stock/Homebrew builds and the old OCR1 R-SWA/PR #24975 build are not substitutes. Available managed OCR2 builds download automatically; see platform limits below.
3.  **pandoc** *(optional)* — only for the GUI's "export to DOCX/ODT/RTF/HTML/TXT" feature. OCR works without it.
4.  **Rust Toolchain 1.99 or newer** (only if building from source or installing via cargo).

### How prerequisites are provided (per platform)

Both the **CLI** and the **Desktop GUI** can auto-download the SHA256-pinned OCR2
`llama-server` on Linux x64, Windows x64 and macOS x64 (CPU builds). **macOS arm64's
asset is unpublished and its digest is a placeholder: managed download is unavailable.**
A compatible external build is an unverified override, not verified platform inference support.

The current Linux pin requires glibc 2.43. A compatible replacement must use a new
immutable release tag; the updated build workflow targets an older ABI baseline
and checks native launch before publication. Until that asset is built and pinned,
use a host-compatible b11913+OCR2 build via `--llama-bin` on older glibc hosts.

| OS | poppler (`pdftoppm`) | llama-server (pinned OCR2 build) | pandoc (export) |
|----|----------------------|------------------------------------|-----------------|
| **Windows** | GUI downloads it for you | **auto-downloaded** (CLI + GUI) | GUI downloads it for you |
| **Linux** | installed by the `.deb`/`.rpm` (declared dep) | **auto-downloaded** (CLI + GUI, x86_64) | installed by the `.deb`/`.rpm` (recommended dep) |
| **macOS** | `brew install poppler` (cask dep) | x64 download; **arm64 unavailable** | GUI downloads it, or `brew install pandoc` |

> [!NOTE]
> The current build workflow is [`build-llama-ocr2.yml`](.github/workflows/build-llama-ocr2.yml), using b11913 plus the in-repo patch. Pins in `src/tools/pins.rs` currently select release `llama-ocr2-b11913-20261109` from `beta-tank/unlocr`. The versioned cache verifies a build manifest, pinned archive and executable; an old OCR1 executable in `tools/llama-server/` is never trusted as managed OCR2. Build identity and `/health` are not inference validation. External `--llama-bin`/PATH builds remain unverified (`UNLOCR_ALLOW_EXTERNAL_LLAMA=1` only silences the warning). For CUDA/Vulkan build the pinned OCR2 source with the appropriate backend; see [llama build notes](llama/README.md).

### Model Variants & System Specs
By default, `unlocr` selects a quantized GGUF on `llama.cpp`. The figures below are
rough single-page resource guidance, not OCR2 multi-page memory measurements.
Full weights are served separately; upstream's OCR2 reference uses a customized SGLang build.

| Mode | Variant | Download Size | RAM/VRAM Required | Engine | Quality Flag |
|------|---------|---------------|-------------------|--------|--------------|
| **GGUF** | `AD-Q4_K` | 2.02 GB | ~4 GB RAM | llama.cpp | `--quality less` |
| **GGUF** | `Q8_0` *(Default)* | 3.13 GB | ~6 GB RAM | llama.cpp | `--quality good` |
| **GGUF** | `BF16` | 5.88 GB | ~8 GB RAM | llama.cpp | `--quality best` |
| **Full Model** | `Unlimited-OCR-2` | ~6.7 GB | 16 GB+ VRAM | compatible remote server | `--gpu` |

AtomicChat also provides `AD-Q6_K` (2.74 GB) and `AD-Q5_K` (2.28 GB), selectable
with `--quant`. Every quant uses `mmproj-Unlimited-OCR-2-F16.gguf` (825 MB).
Downloads are pinned to revision `b2cda9bb25ad9dd5585194a528d66a8f2d068c54`
and verified by SHA256. Cached v1 files are not reused for v2.

## Install this fork

Select **`ocr-2`** explicitly. The fork's `main` branch points to the original
0.3.2 commit. Upstream releases, `cargo install unlocr` and the `whit3rabbit`
Homebrew tap install upstream code.

```bash
git clone --branch ocr-2 https://github.com/beta-tank/unlocr.git
cd unlocr
```

With Rust 1.99+ installed, choose the application you need:

* **Desktop:** install the [Tauri 2 prerequisites](https://v2.tauri.app/start/prerequisites/),
  then run `cargo run --locked --release -p unlocr-gui` from the repository root.
  See [desktop builds](gui/README.md#build--run) and the [Windows guide](docs/DEVELOPMENT_WINDOWS.md)
  for installer instructions.
* **CLI:** run `cargo install --locked --path .` from the repository root.
  Run `unlocr doctor` to inspect dependencies and cached models.

For PDF input, install Poppler (`brew install poppler` on macOS,
`sudo apt install poppler-utils` on Debian/Ubuntu). On Windows x64 use
**Settings → Dependencies** in the desktop app or put `pdftoppm` on `PATH`
for the CLI. Check the [engine requirements](#requirements) before downloading
weights, especially on Linux and Apple Silicon.

---

## How to Run

### Desktop GUI App

For a standard run, follow [Save a layout PDF](#save-a-layout-pdf). Leave the PDF
checkbox off if you only need Markdown, plain text or raw markup.

For a short experimental document run:

1. Import a PDF and choose a provisioned local OCR2 build or an editable remote
   connection. For remote, **Modify → Protocol profile** selects pinned llama.cpp
   OCR2 or configured SGLang OCR2; supply the actual URL/served name and connect.
   SGLang also needs the matching opaque processor/revision and crop/page guard.
2. Select source pages 5–7. In **Advanced**, choose **Document — shared context**,
   set the per-page output budget to 1000, request output limit to 3000, and maximum
   pages per request to 3. Enable **Save document JSON, raw responses and resource
   manifest**; choose Markdown and file layout `both` separately.
3. Run and inspect the effective plan, completed-page counts, stop reason and
   artifacts. All current profiles remain unverified; Auto would choose Pages.
   Document fails if it cannot fit. Partial/provisional text is not a successful run.

Vision/template and remote connection/profile changes apply on reload/reconnect.
This walkthrough describes controls, not a completed desktop/inference acceptance test.

For a document made of separate images, use **Recognize queued images as one
document** and confirm/reorder its pages in the assembly dialog. Normal queue
processing still creates separate jobs. The CLI equivalent is
`--image-document-list ordered-images.txt`; paths are relative to the list file,
and both order and repeated paths are preserved.

### CLI Tool
Run `unlocr` by passing one or more PDFs:
```bash
unlocr <input.pdf> [more.pdf ...] [options]
```

**Example**:
```bash
unlocr report.pdf --out ./out --quality best
# Generates ./out/report.md with page-delimited <!-- page N --> markers
```

To [create a PDF later from CLI output](docs/PDF_LAYOUT_EXPORT.md#export-from-cli-results),
save the layout and source resources with `--save-document`. The desktop app
renders the PDF.

---

## Developer Reference & CLI Arguments

For a complete, in-depth guide on all CLI arguments, sampling configurations, and advanced setups, see [docs/CLI.md](docs/CLI.md).

### CLI Arguments & Options

| Option | Default | Description |
|--------|---------|-------------|
| `--out DIR` | `.` | Output directory for text results and saved documents. |
| `-o, --output FILE` | *(from input name)* | Single output file path (single-input only). `.md` appended when no extension; joined under `--out` when relative. |
| `--output-mode MODE` | `single` | Write a combined file (`single`), one file per page (`pages`), or `both`. |
| `--recursive` | `false` | Recurse into subdirectories when an input is a folder. |
| `--from-list FILE` | *(none)* | Read extra PDF paths from a text file (one per line; `#` comments and blank lines skipped). |
| `--password PW` | `UNLOCR_PDF_PASSWORD` | User/open password for encrypted PDFs. `--password` overrides the env var. Prefer the `UNLOCR_PDF_PASSWORD` env var or `--password-file` to keep the secret out of your shell history and unlocr's own argv. (Poppler still receives it as `-upw`, so it appears in the process list while `pdfinfo`/`pdftoppm` run, whichever source you use.) |
| `--password-file FILE` | *(none)* | Text file of candidate PDF passwords (one per line; `#` comments and blank lines skipped). Each PDF is tried against every password until one unlocks it, so a batch with different passwords works. A PDF no password unlocks is skipped (reported), and the rest of the batch continues. |
| `--quality TIER` | `good` | Quality preset. Options: `best` (BF16), `good` (Q8_0), `less` (AD-Q4_K). |
| `--quant TAG` | *(from quality)* | Exact Hugging Face model quant tag (e.g. `AD-Q6_K`, `AD-Q5_K`). Overrides `--quality`. |
| `--model PATH` | *(HF download)* | Use this GGUF directly, skipping the HF download and naming convention. Disables `--quant`/`--quality`/`--model-dir` selection. |
| `--mmproj PATH` | *(cached projector)* | Projector (mmproj) GGUF override. Requires `--model`. |
| `--max-tokens N` | `8000` | Legacy per-page output-token estimate/allowance; a joint request reserves this amount for each page. |
| `--processing-mode MODE` | `auto` | `auto\|document\|windowed\|pages`. Auto currently resolves to Pages; explicit multi-page modes are experimental. |
| `--pages-per-request N` | *(budgeted)* | Upper bound on pages per request, not a guarantee they fit. |
| `--max-output-tokens N` | *(planner/backend limit)* | Per-request output ceiling; `--max-tokens` remains the per-page estimate. |
| `--max-payload-bytes N` | `67108864` | Serialized request byte ceiling, including base64/JSON. |
| `--save-document` | `false` | Save raw request-level responses, layout, manifest and persistent resources for inspection/re-export. |
| `--result-format FORMAT` | `markdown` | Application conversion: `markdown\|text\|raw`, independent of processing mode. |
| `--pages RANGE` | *(all)* | Pages to OCR: a single page (`5`) or inclusive 1-based range (`5-9`). Applies to every input. |
| `--task PRESET` | `markdown` | `markdown` uses `Multi page parsing.`; `grounding/free/figure` are experimental legacy prompts. |
| `--prompt TEXT` | *(from task)* | Custom instruction, once per request. Overrides `--task`, not processing strategy. |
| `--dpi N` | `144` | PDF page rendering DPI (higher DPI gives larger/clearer source images). |
| `--image-max-tokens N` | *(model default)* | Expert local startup flag: 273 selects Base; omit for dynamic tiling/Gundam. Independent of DPI. |
| `--chat-template NAME` | *(embedded OCR2 template)* | Expert local startup override; changing it invalidates assumptions about page/media markers. |
| `--repeat-penalty F` | `1.3` (local GGUF) / *(omitted by default)* (remote) | Inherited llama-profile repetition penalty; OCR2 quality comparison remains pending. |
| `--llama-bin PATH` | *Auto-detected* | Path to the `llama-server` binary. |
| `--model-dir PATH` | *Executable directory* | Custom cache directory for GGUF model downloads. |
| `--port N` | `0` (Auto) | Port for the spawned `llama-server`. |
| `--keep-images` | `false` | Retain the intermediate page PNGs generated during processing. |
| `--gpu` | `false` | Use a compatible local server for the full Unlimited-OCR-2 model. Shortcut for `--endpoint http://localhost:8000 --endpoint-model baidu/Unlimited-OCR-2`. |
| `--endpoint URL` | *Local spawn* | Route requests to a remote OpenAI-compatible server (vLLM, SGLang, etc.) and skip local spawn. |
| `--endpoint-key KEY`| `UNLOCR_API_KEY` | Bearer API token for `--endpoint` (or set via `UNLOCR_API_KEY` env var). |
| `--endpoint-model M`| *(none)* | Model name sent in endpoint request body (required by vLLM/LiteLLM gateways). |
| `--endpoint-profile PROFILE` | `generic-openai` | `generic-openai\|pinned-llama\|sglang-ocr2`; profile selection does not verify inference. |
| `--sglang-config FILE` | *(none)* | JSON processor/config artifact from the matching customized SGLang version; required for `sglang-ocr2`. |

**Subcommands**: `unlocr doctor` (alias `preflight`) validates system deps, model files, RAM, and disk space without running OCR. Accepts `--llama-bin`, `--model-dir`, `--quant`.

### How It Works Under the Hood
1.  **Preflight**: Resolves the identity-checked managed OCR2 build, downloading it where available, and locates `pdftoppm`. Explicit/PATH builds are unverified fallbacks. `doctor` and GUI status are passive and never download the engine.
2.  **Model Cache**: Checks for `Unlimited-OCR-2-<quant>.gguf` and `mmproj-Unlimited-OCR-2-F16.gguf` in the cache directory, downloading them from AtomicChat on HF if missing.
3.  **Spawn Server**: Starts one background `llama-server` with `-np 1 -c 32768 --no-context-shift --special --jinja`, then polls `/health`. The pinned port uses full KV; its attention mask does not provide sparse-kernel acceleration or constant-memory documents.
4.  **Plan and OCR**: Plans each document's selected source pages against context, per-page output, request-output and payload budgets. Auto currently sends one independent request per page. Explicit Document must fit one joint request; Windowed uses independent non-overlapping requests with broken context at boundaries. Estimates do not prove multimodal token fit; actual payload bytes are checked before sending.
5.  **Export**: Physical per-page files/layout PDFs preserve geometry and page numbers; logical combined Markdown/Text can join explicit continuation chains within shared inference context. Raw request responses preserve the model markup. Saving partial artifacts does not turn an incomplete run into success.

### Model Caching
GGUFs are cached locally: about 2.02–5.88 GB per quant plus the shared 825 MB projector.
Keeping several quants accumulates these downloads.

| OS | Default Cache Path |
|----|--------------------|
| **macOS** | Directory containing the executable (`Contents/MacOS` inside the app bundle) |
| **Linux** | Directory containing the executable |
| **Windows**| Installation directory containing the `.exe` |

Model weights are stored next to the executable by default; downloaded utilities use its `tools/` subdirectory. The directory must be writable; use `--model-dir PATH` for a writable override. Old caches are not moved automatically. Only matching OCR2 weights and integrity-checked versioned tool entries are reusable: copying an OCR1 executable does not upgrade it. User settings, session data and PDF previews keep their per-user locations (`XDG_CACHE_HOME` still applies to previews).

### Uninstalling & Reclaiming Space
For a CLI installed with `cargo install --locked --path .`, run `cargo uninstall unlocr`.
For installations made with the platform scripts, use the matching uninstaller:
*   **macOS/Linux**: `./uninstall.sh`
*   **Windows**: `powershell -ExecutionPolicy Bypass -File packaging\windows\uninstall.ps1`

Check the [model cache](#model-caching) separately. The scripts target the
older per-user cache and may leave GGUF files and tools in the executable
directory or your custom `--model-dir`.

### Remote GPU endpoints and experimental document mode
Start an OpenAI-compatible backend that explicitly supports
[`baidu/Unlimited-OCR-2`](https://huggingface.co/baidu/Unlimited-OCR-2), following
that backend's v2 setup instructions. Then connect with:

```bash
unlocr report.pdf --endpoint http://localhost:8000 --endpoint-model baidu/Unlimited-OCR-2
# Equivalent shortcut:
unlocr report.pdf --gpu
```

`--gpu` merely fills the generic endpoint URL/model defaults; it neither installs
a backend nor attests that stock `vllm serve baidu/Unlimited-OCR-2` works. Use the
server's actual served name (the official SGLang example uses `Unlimited-OCR-2`).
In the GUI, choose the editable remote connection and supply its URL and served name.

For a provisioned pinned llama endpoint, an experimental short-document example is:

```bash
unlocr report.pdf --pages 5-7 --endpoint http://localhost:8080 \
  --endpoint-profile pinned-llama --processing-mode document \
  --pages-per-request 3 --max-tokens 1000 --max-output-tokens 3000 \
  --save-document --output-mode both --out ./out
```

This is a reproducible invocation, **not a verified inference result**. See
[CLI profiles, SGLang configuration and export semantics](docs/CLI.md).

> [!TIP]
> **Google Colab**: The notebook provides an **unverified** CUDA source-build path for pinned b11913+OCR2 and AtomicChat GGUFs. It makes no claim of a successful T4 run or full-model inference:
> - Run the [notebook](colab/unlocr-deepseek-ocr-gpu.ipynb) from a checkout of this fork. Its fallback clone points to upstream.

### Historical OCR1 benchmark (not OCR2 validation)
These pre-OCR2 measurements do not establish OCR2 throughput, quality, multi-page
correctness, memory requirements or current macOS arm64 support.
*   **Hardware**: macOS (Apple Silicon, Metal)
*   **llama.cpp**: build b9770
*   **Model**: BF16 (`--quality best`, 5.47GB)
*   **Document**: 355-page book PDF (~12.4MB), 144 DPI

| Metric | Result |
|--------|--------|
| **Cold Start (Model Loaded)** | ~15 seconds |
| **Total Processing Time** | 42 min 44 s (~7.2s/page) |
| **Output size** | 1.2 MB markdown (~192k words) |

*Historical observations only; OCR2 quant/vision/sampling comparisons remain unmeasured.*

### Limitations & Security
*   **Inference acceptance pending**: All profiles remain unverified. Missing/extra page markers in joint structured requests, truncation, cancellation and transport errors yield incomplete results; a saved file or plausible Markdown is not evidence of completeness. Pages compatibility can accept unmarked single-page output without establishing multi-page support.
*   **Long documents**: The fixed 32768-token full-KV local backend is bounded by context. Client windows do not retain KV/session state or validate upstream SGLang scheduling. No constant-memory or stage 7 completion claim is made.
*   **Ctrl-C (macOS)**: Interrupting the CLI can orphan the background `llama-server`; Linux and Windows have kernel-backed child cleanup.
*   **Abnormal exit (macOS)**: If the app is force-killed (`SIGKILL`/segfault) or panics (`panic=abort`), cleanup is skipped. Linux (`PR_SET_PDEATHSIG`) and Windows (Job Objects) kill `llama-server` with the parent; macOS has no equivalent, so a warm server can be orphaned. Recover with `pkill llama-server`.
*   **Port Race**: Free-port allocation may occasionally conflict; pin using `--port N`.
*   **Authentication**: The local `llama-server` binds to `127.0.0.1` without auth. On multi-user machines, other local users could access the server port during execution. Single-user environments are recommended.
*   **Repetition and sampling**: OCR1/DeepSeek-OCR reports documented repetition on blank/ruled pages. Local defaults (`repeat_penalty=1.3`, DRY `1.0`) are inherited settings, not tuned OCR2 recommendations. DRY is not equivalent to the official SGLang n-gram/page guard and may penalize legitimate repeated table cells or headers across pages. Compare sampling on real OCR2 fixtures before claiming improvement. `finish_reason=length` may be a request budget exhaustion, not necessarily a repetition loop; the result is incomplete.

### License
The `unlocr` codebase is released under the [MIT License](LICENSE). Note that model weights downloaded automatically from Hugging Face are governed by their respective licenses (see HF model card).
