# unlocr CLI Reference

The [`ocr-2` fork](../README.md#what-changed-in-this-fork) recognizes PDFs and
images with **Unlimited-OCR-2**. The CLI writes Markdown, plain text or raw
model markup. The desktop app can turn saved layout data into a searchable PDF.
See [Install this fork](../README.md#install-this-fork) for the source build.

---

## Quick Start

### 1. Prerequisites

Before using the CLI, ensure you have the `pdftoppm` rasterizer (part of `poppler`) installed on your system. 

*   **macOS**: `brew install poppler`
*   **Linux (Ubuntu/Debian)**: `sudo apt install poppler-utils`
*   **Windows**: The GUI can download it in Settings → Dependencies. For the CLI, install it via [poppler-windows](https://github.com/oschwartz10612/poppler-windows/releases) and add it to your `PATH`.

> [!NOTE]
> Local OCR requires llama.cpp **b11913** (`7aca0d2ea8d92b56911233b822db01f9fbb1ae50`) plus `llama/unlimited-ocr2.patch`. Managed SHA256-pinned CPU builds are available for Linux x64, Windows x64 and macOS x64. **macOS arm64's pin is an unpublished placeholder and is not downloadable.** External compatible builds are unverified overrides. The OCR1 PR #24975/R-SWA build and stock package-manager builds are not the OCR2 runtime. See [build notes](../llama/README.md).

**Validation boundary:** Auto currently chooses Pages on every backend because the
complete backend acceptance matrix is still open. Document/Windowed are experimental
opt-ins. A [real local CPU run](OCR2_LOCAL_ACCEPTANCE.md) produced three-page
stream/nonstream output and rejected input overflow, but required an isolated glibc
loader. The current Linux asset requires **GLIBC_2.43**; native preflight rejects an
incompatible host before downloading models. Use a host-compatible b11913+OCR2 build
via `--llama-bin`, or wait for a fresh immutable replacement asset. Official SGLang
and long-document validation remain open; see the [protocol report](OCR2_PROTOCOL_VALIDATION.md).

### 2. Basic OCR Execution

Run `unlocr` by passing a PDF file path:

```bash
# OCR a single PDF file (writes report.md in the current directory)
unlocr report.pdf

# OCR and save output in a custom directory
unlocr report.pdf --out ./markdown_outputs

# Save the output to a specific filename
unlocr report.pdf -o final_report.md

# Save plain text with a .txt filename
unlocr report.pdf --result-format text -o report.txt

# Save report.md and the layout and images for later PDF export
unlocr report.pdf --out ./out --save-document
```

For a searchable PDF, import `out/report.document/layout.json` into **Create PDF**
and authorize the saved images. See the [step-by-step export guide](PDF_LAYOUT_EXPORT.md#export-from-cli-results).
`-o` only sets the filename: using a `.pdf` extension would write text under that name.

### 3. Choose a Quality Preset

You can control accuracy, download size, and memory usage using the `--quality` flag:

```bash
# BF16 model - ~5.88 GB download (plus 825 MB projector)
unlocr report.pdf --quality best

# Standard preset (Q8_0 model - ~3.13 GB download, Default)
unlocr report.pdf --quality good

# Lightweight (AD-Q4_K model - ~2.02 GB download)
unlocr report.pdf --quality less
```

---

## Subcommands

### `doctor` (alias `preflight`)
Inspects requirements, RAM/disk, cached model files and engine provenance without
performing OCR or downloading an engine. Managed build integrity, executable
startup, `/health` and `/v1/models` do not verify OCR2 inference.

```bash
unlocr doctor
```

**Options for `doctor`:**
*   `--llama-bin <PATH>`: Custom `llama-server` path to validate.
*   `--model-dir <PATH>`: Cache directory to inspect.
*   `--quant <TAG>`: The model quantization format to check (defaults to `Q8_0`).

---

## CLI Options Reference

### Input and Output Options

| Option | Type | Default | Description |
|:---|:---|:---|:---|
| `<inputs>...` | Positional | None | One or more input PDF/image files, directories, or glob patterns. *Tip: Quote globs (e.g. `"*.pdf"`) so `unlocr` expands them directly, which is especially useful on Windows PowerShell.* |
| `--recursive` | Flag | `false` | Recurse into subdirectories when an input is a folder. |
| `--from-list <FILE>` | Path | None | Read additional PDF/image paths from a text file (one path per line; empty lines and lines starting with `#` are ignored). |
| `--image-document-list <FILE>` | Path | None | Explicitly assemble one document from images in list order. Paths are relative to the list file; repeated paths are kept. Cannot mix with ordinary batch inputs. |
| `--out <DIR>` | Path | `.` | Output directory for text results and saved documents. |
| `-o, --output <FILE>` | Path | None | Custom output file path (valid only for a single input file). Absolute paths are used as-is; relative paths are joined under `--out`. Appends `.md` if no file extension is supplied. |
| `--output-mode <MODE>` | Enum | `single` | File layout: `single` writes combined `{stem}.md`; `pages` writes physical `{stem}/page-N.md`; `both` writes both. Page numbers preserve the source range and filenames are zero-padded. Independent of inference strategy. |
| `--result-format <FORMAT>` | Enum | `markdown` | Application conversion: `markdown`, `text`, or unmodified model markup `raw`. Does not change the model prompt. Explicit selection overrides legacy task-based conversion defaults. |
| `--save-document` | Flag | `false` | Persist raw request-level responses/provenance, versioned layout, manifest and resources for inspection/re-export without inference. Completeness is recorded even when incomplete. |

### Model & Quality Parameters

| Option | Type | Default | Description |
|:---|:---|:---|:---|
| `--quality <TIER>` | Enum | `good` | Quality preset tag: `best` (BF16), `good` (Q8_0), or `less` (AD-Q4_K). |
| `--quant <TAG>` | String | None | Select an exact Hugging Face quant tag (BF16, Q8_0, AD-Q6_K, AD-Q5_K, AD-Q4_K). Overrides `--quality`. |
| `--model <PATH>` | Path | None | Skip HF download and run a local model GGUF file directly. Disables `--quant` and `--quality`. |
| `--mmproj <PATH>` | Path | None | Path to a custom projector (`mmproj`) GGUF. *Requires `--model`.* |
| `--model-dir <PATH>` | Path | *Executable directory* | Writable cache override for model files and downloaded tools. |

### OCR & Prompt Settings

| Option | Type | Default | Description |
|:---|:---|:---|:---|
| `--task <PRESET>` | Enum | `markdown` | `markdown` sends the trained OCR2 instruction `Multi page parsing.`. `grounding`, `free`, and `figure` are experimental legacy prompts, not proven OCR2 task modes. Without explicit `--result-format`, grounding defaults to raw and free to text. |
| `--prompt <TEXT>` | String | None | Instruction sent once per request (page/document/window). Overrides `--task`; does not select processing mode. |
| `--pages <RANGE>` | String | None | Select a single page (e.g., `--pages 5`) or a range (e.g., `--pages 3-7`). Omit to OCR the entire document. |
| `--dpi <N>` | Integer | `144` | PDF rasterization pixels, independent of vision policy. Larger images require more resources and cannot restore detail missing from the source. Ignored for image inputs, as is `--pages`. |

### Inference Strategy and Request Budgets

| Option | Type | Default | Description |
|:---|:---|:---|:---|
| `--processing-mode <MODE>` | Enum | `auto` | `auto`, `document`, `windowed`, or `pages`; semantics below. |
| `--pages-per-request <N>` | Positive integer | Budgeted | Upper bound, not a promise that N pages fit. Pages mode accepts only 1 or unset. |
| `--max-tokens <N>` | Positive integer | `8000` | **Per-page** output-token estimate/allowance (legacy flag retained). N pages reserve N × this amount. |
| `--max-output-tokens <N>` | Positive integer | Planner/backend limit | **Per-request** output ceiling. Windows shrink to preserve the per-page estimate, which is never silently clipped. Must not be smaller than `--max-tokens`. |
| `--max-payload-bytes <N>` | Positive integer | `67108864` (64 MiB) | Serialized request ceiling, including base64 expansion and JSON. Planning estimates before rasterization; execution checks actual bytes. |

- **Auto:** uses joint requests only when capabilities are verified. All current
  profiles have `verified=false`, including the local `Server`, so Auto runs Pages.
- **Pages:** independent requests, one per selected source page.
- **Document:** one joint request for all selected pages. Requires pinned-llama or
  configured sglang-ocr2 capabilities; unsupported/over-budget requests fail rather
  than silently falling back or splitting. Explicit use acknowledges experimental inference.
- **Windowed:** independent, non-overlapping budgeted requests. No shared KV tail,
  overlap, session resumption or model context across window boundaries is implied.

The local server is fixed at **32768 context tokens**, one sequence (`-np 1`), with
`--no-context-shift`. Planning includes estimated image/template/instruction tokens,
output allowance and a 1024-token reserve. An unknown remote context uses the
configured 32768 estimate, not a confirmed server limit. There is no CLI context-size
override. Token estimates are not measured multimodal token counts; even a planned
request may be rejected by the server. Increasing a page cap cannot increase context.
The pinned patch masks **full KV** (`without the speedup`); it is not constant-memory
or validated sparse execution. Independent client windows do not validate upstream's
server-side long-document scheduler.

### Generation & Sampler Parameters

| Option | Type | Default | Description |
|:---|:---|:---|:---|
| `--temperature <F>` | Float | `0.0` | Sampling temperature. `0.0` forces deterministic OCR output (recommended). |
| `--image-max-tokens <N>` | Integer | None | Expert **local startup** setting: 273 selects Base in the pinned OCR2 port; omit for dynamic tiling (Gundam). Not a generic quality slider or remote per-request selector. |
| `--chat-template <NAME>` | String | Embedded OCR2 template | Expert local startup override; changing it invalidates marker/template assumptions. |
| `--repeat-penalty <F>` | Float | `1.3` local / omitted generic remote | Inherited local repetition penalty, not a validated OCR2 quality preset. |
| `--dry-multiplier <F>` | Float | `1.0` | DRY repetition penalty multiplier (llama.cpp `dry_multiplier`). Defaults to `1.0` locally. Set to `0` to disable. |
| `--dry-base <F>` | Float | None | Exponential growth base for DRY penalty (`dry_base`). Defaults to server standard (1.75). |
| `--dry-allowed-length <N>` | Integer | `4` | Number of tokens allowed in repeated sequences before DRY starts penalizing. |
| `--dry-penalty-last-n <N>` | Integer | None | DRY window size. Set to `-1` to scan the whole context window. |

### Password Management

| Option | Type | Default | Description |
|:---|:---|:---|:---|
| `--password <PW>` | String | None | Password for encrypted PDFs. Overrides `UNLOCR_PDF_PASSWORD` environment variable. |
| `--password-file <FILE>` | Path | None | File containing candidate passwords (one per line). `unlocr` will test them sequentially until the PDF unlocks. |

### Remote Endpoint & GPU Serving

| Option | Type | Default | Description |
|:---|:---|:---|:---|
| `--gpu` | Flag | `false` | Shortcut to run OCR against a compatible local server (`--endpoint http://localhost:8000 --endpoint-model baidu/Unlimited-OCR-2`). |
| `--endpoint <URL>` | String | None | OpenAI-compatible server API base URL (e.g. `http://localhost:8080/v1`). Skips local model spawning. |
| `--endpoint-key <KEY>` | String | None | Bearer token for the endpoint. Overrides `UNLOCR_API_KEY` environment variable. |
| `--endpoint-model <M>` | String | None | Actual **served name**, not necessarily the HF repository. Official SGLang examples use `Unlimited-OCR-2`. |
| `--endpoint-profile <PROFILE>` | Enum | `generic-openai` | `generic-openai`, `pinned-llama`, or `sglang-ocr2`. Explicit wire contract; never inferred from URL/model name or a successful probe. |
| `--sglang-config <FILE>` | Path | None | JSON `SglangOcr2Config` with opaque processor text, matching processor revision, vision crop policy and page-token guard. Required for sglang-ocr2; schema below. |

Profiles describe protocol support, **not verified inference**:

| Profile | Request contract | Explicit multi-page |
| --- | --- | --- |
| `generic-openai` | Single image + instruction, standard generation fields; no assumed OCR2 structural-token contract | Rejected |
| `pinned-llama` | Ordered images, one trailing instruction; AtomicChat embedded template owns PAGE/media markers, llama preservation/sampling fields | Experimental |
| `sglang-ocr2` | Ordered images then one `"<PAGE><image>" × N + instruction` text part; `skip_special_tokens=false`, crop config, version-matched n-gram/page guard | Experimental, requires config |

Locally spawned `Server` advertises pinned-llama protocol capabilities, still
unverified. A remote `pinned-llama` selection is an operator assertion of the matching
b11913+patch/model/template setup. `/v1/models` proves reachability, not this identity.
`--endpoint-profile`/`--sglang-config` require `--endpoint` (or `--gpu`); local spawn
already chooses the pinned-llama contract. SGLang also requires an explicit served
model name and a nonempty processor/revision with a positive page-token guard.

### System & Debugging

| Option | Type | Default | Description |
|:---|:---|:---|:---|
| `--llama-bin <PATH>` | Path | *Auto* | Override path to the `llama-server` binary. |
| `--port <N>` | Integer | `0` | Port for `llama-server` (default `0` picks a random open port). |
| `--keep-images` | Flag | `false` | Do not delete the temporary page PNGs generated during OCR. Useful for troubleshooting. |

---

## Advanced Use Cases

### 1. Preventing Repetition Loops (Dense/Ruled Pages)
Historical OCR1/DeepSeek-OCR reports describe repetition on low-content/ruled pages.
The inherited local defaults are repeat penalty 1.3 and DRY multiplier 1.0; their
OCR2 quality impact has not been measured. DRY is **not equivalent** to the official
SGLang n-gram processor/page guard. Aggressive whole-context penalties can harm
legitimate repeated cells or headers, especially in joint requests.

For an explicit A/B baseline that disables the inherited local penalties:

```bash
unlocr report.pdf \
  --processing-mode pages --dry-multiplier 0 --repeat-penalty 1
```
This is not a tuned recommendation. `--dry-penalty-last-n -1` maps to the fixed
32768-token local context on the wire. Llama-only sampler fields are omitted for
generic/SGLang endpoints; temperature remains a standard field for all profiles.
`finish_reason=length` may mean request budget exhaustion rather than a loop.

### 2. Processing Bulk & Password-Protected Batches
If you have a folder containing mixed encrypted and unencrypted PDFs, you can use a list input file alongside candidate passwords:

```bash
# Step 1: Create a text file containing the files to process (inputs.txt)
# /data/docs/invoice_a.pdf
# /data/docs/invoice_b.pdf

# Step 2: Create a text file with potential passwords (passwords.txt)
# password_abc
# Admin123

# Step 3: Run unlocr
unlocr --from-list inputs.txt --password-file passwords.txt --out ./output_md
```

### 3. Tuning Quality for Scanned vs. Digital Documents
*   **Digital PDFs (Clear Text)**: You can decrease `--dpi` to speed up processing and use a lighter quant to save memory.
    ```bash
    unlocr digital_doc.pdf --dpi 100 --quality less
    ```
*   **Scanned documents**: A higher rendering DPI can retain more available detail, but does not sharpen a blurry original. Compare outputs and payload cost:
    ```bash
    unlocr scanned_receipt.pdf --dpi 200 --quality best
    ```

### 4. Remote GPU and experimental joint requests
Provision a backend that explicitly supports OCR2 first. Upstream's reference is
a **customized SGLang wheel**, not a claim that stock vLLM supports this model.
`--gpu` only fills `http://localhost:8000` and `baidu/Unlimited-OCR-2` when unset;
it keeps the generic profile and does not install/start/verify a backend.

1.  **Launch a compatible server** using its version-specific OCR2 setup and record
    model/server/template revisions and served name.
2.  **Run `unlocr` pointing to this server**:
    ```bash
    # Shortcut to localhost:8000
    unlocr document.pdf --gpu
    
    # Or an explicit generic single-page connection
    unlocr document.pdf \
      --endpoint http://your-gpu-server:8000 \
      --endpoint-model baidu/Unlimited-OCR-2
    ```

For an already provisioned pinned llama endpoint, a short experimental joint request:

```bash
unlocr document.pdf --pages 5-7 \
  --endpoint http://localhost:8080 --endpoint-profile pinned-llama \
  --processing-mode document --pages-per-request 3 \
  --max-tokens 1000 --max-output-tokens 3000 \
  --max-payload-bytes 67108864 --save-document --output-mode both --out ./out
```

To explicitly break a longer selection into independent requests, use
`--processing-mode windowed --pages-per-request 2`. Budgets may reduce the actual
window size. Separate PDFs and ordinary image-file inputs are separate jobs; batch
input never implicitly combines different documents.

#### Explicit ordered-image document

Create a UTF-8 list containing one image path per line, in reading order. Empty
lines and lines starting with `#` are ignored. Unlike batch expansion, this path
does not sort or deduplicate the list. Each occurrence becomes a physical page
numbered 1..N; `--pages` and PDF-only options do not select/reorder these pages.

```text
scans/cover.png
scans/page-b.jpg
scans/page-a.jpg
```

```bash
unlocr --image-document-list ./ordered-images.txt \
  --endpoint http://localhost:8080 --endpoint-profile pinned-llama \
  --processing-mode document --max-tokens 1000 --max-output-tokens 3000 \
  --save-document -o assembled.md
```

The images use individual geometry at 96 DPI. Normal positional files and
`--from-list` remain independent jobs. The GUI has a separate assembly action
with move-up/down controls before confirming the ordered document.

#### SGLang processor configuration

`--sglang-config` loads a JSON object with these fields:

```json
{
  "custom_logit_processor": "<opaque text generated by the matching wheel's to_str()>",
  "processor_revision": "sglang-0.5.20.dev13+g75b9b06b02",
  "crop_mode": false,
  "max_page_tokens": 20000
}
```

The processor string above is **a schema placeholder, not a usable processor**.
Obtain its exact opaque UTF-8 value from
`DeepseekOCRNoRepeatNGramLogitProcessor.to_str()` in the **same customized wheel** as
the server. Rust loads it as data and does not invent Python/cloudpickle
serialization. Revision text records provenance, not automatic attestation. `false`
selects Base; `true` selects Gundam for this SGLang request contract.
The page guard is separate from the global request output limit. Server window/KV
scheduler settings are server startup configuration, not arbitrary JSON fields.

```bash
unlocr document.pdf --pages 5-7 \
  --endpoint http://localhost:10000 --endpoint-model Unlimited-OCR-2 \
  --endpoint-profile sglang-ocr2 --sglang-config ./sglang-ocr2.json \
  --processing-mode document --pages-per-request 3 \
  --max-tokens 1000 --max-output-tokens 3000 --save-document --out ./out
```

These examples have not been run against real inference here. See the
[pinned source/probe protocol](OCR2_PROTOCOL_VALIDATION.md) for provisioning and
acceptance evidence still needed.

### 5. Raw, physical and logical exports; incomplete results

- **Raw** preserves exact assistant content per request/window before conversion.
  Derived page slices are not substitutes for the original whole response.
- **Physical** layout preserves source page numbers, geometry, blank pages and
  resources. Per-page output (`--output-mode pages/both`) and layout PDFs use it.
- **Logical** combined Markdown/Text follows explicit continuation/merge chains
  within shared inference context and records source spans. It does not move
  physical PDF blocks or guess links across independent requests/windows.
- `--save-document` uses the shared `write_document_artifacts` sink to persist raw
  request-level records, versioned layout and a resource/completeness manifest.
  Saved resources must survive temporary-image cleanup for later export. Raw result
  format alone does not save the full document/provenance/resource bundle. These
  records preserve exact **assistant text**, not an HTTP packet/body capture.
  Bundles live in `<stem>.document/`, with `manifest.json` published last,
  `layout.json`, `request-records.json`, exact `requests/*.raw.txt`, derivative
  `pages/*.raw.txt`, copied `resources/`, logical exports and source maps.
  Existing bundles are not overwritten: choose another output stem. The manifest's
  `execution` snapshot records prompt, configured/effective sampling, vision,
  budgets, capabilities and available model/engine hashes. Remote revisions and
  server defaults remain unknown where they cannot be established; endpoint
  credentials and PDF passwords are excluded from metadata.
- Truncation, missing/extra PAGE markers in joint structured requests, cancellation or transport failure remain
  **incomplete**, with a stop reason and expected/completed counts. Partial text and
  artifacts may be saved for diagnosis; their existence is not successful OCR.
  Live transcript is provisional and can differ from final logical conversion.
  The CLI attempts to persist document artifacts for incomplete results even
  without `--save-document`, then returns failure/nonzero exit; planning/configuration
  errors before inference may have no result to save. Persistence errors also fail.

Pages compatibility may accept unmarked single-page output; this does not establish
the structural-token/multi-page contract needed by Document/Windowed.

`--result-format`, `--processing-mode`, `--output-mode` and vision policy are
independent controls. The legacy writer defaults to `.md` even for text/raw;
`-o result.txt` changes an explicit combined filename, not the per-page folder.

---

## Environment Variables

*   `UNLOCR_PDF_PASSWORD`: Default password fallback for opening encrypted PDF files.
*   `UNLOCR_API_KEY`: Default API key/token used for `--endpoint` requests.
*   `UNLOCR_ALLOW_EXTERNAL_LLAMA`: Set to `1` to silence validation warnings when using custom `llama-server` binaries not verified by `unlocr`.
*   `LLAMA_ARG_N_GPU_LAYERS`: For a compatible GPU-enabled local build, requests layer offload (e.g. `99`). Does not add CUDA to the managed CPU executable; inspect server logs for actual placement.
*   `XDG_CACHE_HOME`: Affects per-user preview/cache locations on applicable systems; model/tool downloads default to the executable directory, overridden with `--model-dir`.

Managed engines use release/patch/archive-digest-specific subdirectories under
`tools/llama-server/`, with a manifest, pinned ZIP and executable integrity checks.
Unversioned OCR1 cache executables are not trusted as managed OCR2. Disabling an
external-build warning does not upgrade its identity or verify inference.
