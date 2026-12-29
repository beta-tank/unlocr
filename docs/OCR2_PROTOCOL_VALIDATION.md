# OCR2 stage0 protocol validation

## Result and scope

**2026-11-15: the initial investigation delivered a reproducible harness. A later
[real local CPU experiment](OCR2_LOCAL_ACCEPTANCE.md) downloaded the exact pinned
engine, AD-Q4_K model and F16 projector and ran three-image stream/nonstream and
input-overflow probes. Stage 0 remains partial; no backend has been promoted to
verified. Official SGLang and long-document validation remain unavailable.**

The environment table below records the initial, pre-download inspection. It is
not the final cache/runtime state. The later report includes exact artifact
digests, template/tokenization, raw JSON/SSE responses, timings, memory and the
native GLIBC_2.43 incompatibility on this glibc 2.41 host. The engine ran only via
an isolated loader. Runtime assets remain outside the repository under
`/tmp/opencode/ocr2-runtime`; the repository retains small evidence captures.

The original response fixtures are explicitly **SYNTHETIC-NOT-INFERENCE**. The
separate `runtime-local/` directory contains actual inference evidence. Passing
the synthetic self-test proves probe/transport behavior, not OCR quality or
bounded-memory execution.

## Environment actually checked

The local environment inventory is not retained: user paths and host hardware
details are unnecessary for the tests and have been removed for privacy.
Repository HEAD at inspection: `6ce8ead56e7d7546d114e821554c245728edc7dd`.

| Check | Observed result |
| --- | --- |
| Platform | Linux x86_64 container; host kernel and hardware inventory omitted |
| Python | `/usr/bin/python3`, **3.13.5**, zlib **1.3.1** |
| Executable | Initially no `llama-server` or `sglang` on PATH or in inspected caches |
| Cache | Initially empty; user-specific paths omitted |
| Weights/projector | Initially absent; no cache-directory overrides set |
| GPU | No exposed `/dev/dxg`, `/dev/nvidia0`, or `/dev/dri`; no `nvidia-smi`, `rocm-smi`, `lspci`, `clinfo`, `vulkaninfo`, or `nvcc` on PATH. **No usable GPU established**; physical host GPU is unknown |
| SGLang/reference stack | Python modules `sglang`, `torch`, `transformers` absent; no supplied/configured remote endpoint or API-key variable names |
| Local endpoints | TCP connections to `127.0.0.1:{8000,8080,9931,10000,30000}` all failed; `/proc/net/tcp` and `tcp6` had no LISTEN entries |

Tool/version checks, cache inspection and bounded loopback socket checks established
the initial blockers. No endpoint search outside localhost was attempted. Local
machine inventories and user-specific directory listings are not published.

**Initial blockers:** missing executable, weights/projector and serving endpoint.
The later CPU attempt resolved the downloads, but found that the published Linux
asset cannot launch natively on this host. A new immutable engine release with a
compatible ABI is still needed. The version-matched official SGLang server and its
processor artifact, usable GPU, reference comparisons and long-document measurements
remain outstanding. See the local report for the narrower results actually obtained.

## Pinned source findings and protocol contract under test

Exact URLs/revisions are recorded in
[`protocol-sources.json`](../tests/fixtures/ocr2/protocol-sources.json).

### Pinned llama.cpp / AtomicChat

- `llama/README.md` pins llama.cpp **b11913**, commit
  `7aca0d2ea8d92b56911233b822db01f9fbb1ae50`. Local
  `llama/unlimited-ocr2.patch` SHA256 at inspection was
  `f2c337b512b9e4aec99750f857ce2b0766d702126d8d3702ac032fde0e583f41`.
  A build number alone does not establish that this patch was applied.
- AtomicChat GGUF revision **`b2cda9bb25ad9dd5585194a528d66a8f2d068c54`**
  exposes its embedded template through the pinned HF metadata API. That exact
  field is saved as
  [`atomicchat-template.jinja`](../tests/fixtures/ocr2/atomicchat-template.jinja).
  Its two replacements remove an existing adjacent PAGE/media pair's PAGE and
  insert **one `<PAGE>` before each `<__media_…__>` placeholder**. User turns only
  are rendered. An image-ending message gets `Multi page parsing.` appended.
- **Marker owner is the template.** The probe sends one user message containing N
  ordered `image_url` data URIs followed by one ordinary text part,
  `Multi page parsing.`. It sends no manual PAGE prefix, system message, or text
  between images. The pinned card reports only single-page benchmarks; it is not
  evidence of working multi-page inference.
- The local patch's page-position scan ends the image prefix on the first ordinary
  text token after an image (`llama/unlimited-ocr2.patch:654–677`). Its mtmd change
  removes the automatic post-image newline for this architecture. Exact token
  adjacency matters; a visually plausible rendered prompt is insufficient.
- The probe captures `/apply-template` using the actual request body, the returned
  prompt, and `/tokenize` with `add_special:true`, `parse_special:true`,
  `with_pieces:true`. It also tokenizes each structural marker separately. Text
  tokenization of media placeholders **does not expand the vision embeddings or
  give a valid full multimodal input-token budget**. Inspect server logs/usage for
  that budget. Repeated placeholders or the right PAGE count alone do not prove
  image ordering; inspect the A/B anchors in real output as well.
- At b11913, `server-schema.cpp` reads request `preserved_tokens`, and
  `server-context.cpp::accept_special_token` accepts a special token if startup
  `params_base.special` is set **or** its token ID is preserved. The default probe
  profile sends `preserved_tokens:["<PAGE>","<BLOCK>","<FORK>"]`. Compare this
  with `--llama-token-policy none` and a separately started `--special` server
  using `--llama-token-policy startup-special`. The latter option records intent;
  it does not toggle the server's startup flag. JSON `special:true` and SGLang's
  `skip_special_tokens:false` are not assumed to work in llama.cpp.
- The pinned Baidu `tokenizer_config.json` marks
  `<PAGE>` (128827), `<BLOCK>` (128828), `<FORK>` (128829), and `<CHILD>` (128830)
  **`special:false`**, not true. `<MERGE>`/`<LEVELn>` are not entries in that
  added-token map. This does not establish AtomicChat's converted GGUF token
  classifications. Runtime tokenization is recorded separately in the local report;
  neither single-token representation nor that HF map proves GGUF token type.
  Inspect the loaded GGUF/runtime and real output before deciding whether a
  preservation field is necessary. The probe counts PAGE/BLOCK/FORK/MERGE and
  LEVEL markers without stripping them; absence alone cannot distinguish model
  non-emission from API filtering. LEVEL0–4 get individual tokenizer probes; all
  LEVEL numbers appearing in output are retained and listed.
- `repeat_penalty:1.0`, `dry_multiplier:0.0`, temperature 0 and disabled prompt
  caching make the baseline explicit. This deliberately avoids carrying v1
  anti-loop penalties into a claim about v2; it is not a tuned quality preset.
  There is one request at a time, matching the port's `-np 1` constraint.

### Official SGLang OCR2

- Protocol comes from upstream `infer.py` at
  **`64e6f066023b305ab03860603a9cf358a8b70148`** and the Baidu model card at
  **`0480966938291445591f69f08a13b041c073a96a`**, not mutable `main`.
- The card specifies customized wheel
  **`sglang-0.5.20.dev13+g75b9b06b02-py3-none-any.whl`**, served name
  `Unlimited-OCR-2`, and chat template `unlimited-ocr`. A successful `/v1/models`
  response does not attest to that wheel, template, or model revision.
- Here the **client owns the explicit prefix**: N ordered image parts, followed by
  **one** text part `"<PAGE><image>" * N + "Multi page parsing."`.
- Request fields: `skip_special_tokens:false`, `images_config.crop_mode` (Base =
  false, Gundam = true), global `max_tokens`, temperature 0,
  `custom_logit_processor`, and `custom_params`. The latter uses `ngram_size:35`,
  `window_size:1024` for multiple pages (128 for one), `page_token_id:128827`,
  `eos_token_id:1`, `max_page_tokens:20000`. The pinned GitHub inference example
  only contains the n-gram fields; the pinned model-card streaming example is the
  source for the additional page-guard fields.
- The processor is **opaque raw UTF-8 text loaded from a file** produced by
  `DeepseekOCRNoRepeatNGramLogitProcessor.to_str()` in the matching serving wheel.
  The harness never implements serialization, imports SGLang, evaluates, or
  unpickles it. It requires an explicit artifact revision and records its SHA256.
  Its bytes appear inside exact request JSON, so keep request captures together
  with their provenance. No fictitious serializer is provided.
- `--vision base`/`gundam` is explicit for SGLang. For llama.cpp use
  `--vision server`: vision configuration is load-time and must be recorded in
  operator provenance. The patch selects Base below its computed tile threshold;
  the harness does not invent a per-request llama vision selector.
- No document-window/session/scheduler fields are invented. SGLang's documented
  scheduling environment and startup flags belong in server provenance. The probe
  is a three-page direct request, not a long-document scheduler validation.

At inspection the concurrent `src/server/document.rs` implementation used the same
two image/prompt shapes, llama preserved-token field and SGLang processor/page
guard fields. This is alignment with current worktree code, not a claim that the
application path or its transport has been validated by this separate probe.

## Harness and artifacts

Python **3.9+**, stdlib only; tested here on 3.13.5. Run from the repository root:

```sh
python3 scripts/ocr2_probe.py --help
python3 scripts/ocr2_probe.py run --help
python3 scripts/ocr2_probe.py self-test
```

`fixtures --output-dir NEW_DIRECTORY` deterministically generates three small
grayscale PNGs using an embedded bitmap font: 640×900 paragraph/table start,
900×640 continuation, 640×900 truly blank. They represent source pages **5–7**,
request indices **0–2**. The manifest records visible source text/cells, geometry,
blank status, and hashes. `--source-first` changes source metadata; `--pages 1`,
`2`, or `3` selects a prefix without changing image order. No PDF renderer,
external font, model, network, or extra package is needed to generate fixtures.

`run` creates a new/empty output directory, regenerates those pages, captures
identity endpoints, and sends **two sequential joint requests**, nonstream then
stream. For each exchange it saves:

- `request.json`: **the same UTF-8 bytes actually sent**, including data URIs and
  backend fields; request hash/byte size in metadata. Authorization is a header,
  never a JSON field or logged request-header dump.
- `response.body`: exact HTTP **entity body** bytes, including SSE framing. HTTP
  chunk framing/TLS packets are decoded by stdlib and are not a wire-level packet
  capture. No JSON pretty-printing or model-output cleanup changes this file.
- `transport.json`: method/route, status, selected response headers, body hash,
  elapsed/header timing and capture errors. Cookies are excluded. If a server
  echoes the supplied key, the body is redacted and explicitly flagged non-exact;
  do not count that capture as successful evidence.
- For completion exchanges, `model-output.txt`: unstripped assistant content,
  assembled from JSON or SSE; `summary.json`: finish reason, `[DONE]`, usage,
  server timings if returned, page/structural-marker counts, page segments
  (including empty ones), preamble, and errors.
- `run.json`: selected profile/model, source mapping, expected pins (explicitly
  **not attested**), probe-script SHA256, Python/platform/zlib, operator provenance,
  optional executable
  `--version`/SHA256 and model/projector hashes, per-request results, and
  stream/nonstream output comparison.

SSE is parsed as bytes through complete lines/events before UTF-8 decoding. It
handles comments, CRLF/LF, `data:` without a space, multi-line data, split markers,
usage-only events and provider errors. Missing `[DONE]`, missing/nonnatural finish,
`length`, unterminated/invalid events, HTTP/network/size-limit errors and page-count
mismatch cannot receive `transport_and_page_count_ok:true`. Natural finish plus
N markers is **not** semantic acceptance. Physical order, table/paragraph links,
token preservation and backend identity require review of the artifacts.

Exit codes: **0** means all completion captures passed only those transport/finish/
page-count checks; **1** means incomplete/error evidence was captured (including
an expected rejected or short-budget overflow probe); **2** means invalid arguments,
configuration, files or output location. Exit 0 never attests to stage0 acceptance.

Metrics are client wall/header time, stream content TTFT (not a nonstream TTFT),
usage tokens, completion-tokens/wall-second and server-provided timing fields.
`--capture-metrics` optionally saves `/metrics` before/after. **Peak RSS/VRAM is not
measured** by a remote stdlib client; record server-side monitoring separately.
Likewise, there are no real model latency/memory/accuracy numbers in this report.

The timeout is per exchange, with a socket timeout and elapsed checks between
reads; a blocking read can add up to another socket timeout. Requests are not
retried or automatically refit/truncated. Bodies are capped at 16 MiB by default.
Proxy environment and `.netrc` auth are not used; redirects are refused. Endpoint
URLs must not contain userinfo, query strings, or fragments. A reverse-proxy path
prefix is allowed; root or `/v1` base URLs are accepted.

## Reproduce with provisioned artifacts

### Pinned local server

These are future commands, **not a run performed here**. Start an already obtained
and identified b11913+OCR2 patched server with the pinned GGUF and projector:

```sh
/path/to/patched/llama-server \
  -m /path/to/Unlimited-OCR-2-AD-Q4_K.gguf \
  --mmproj /path/to/mmproj-Unlimited-OCR-2-F16.gguf \
  --jinja -np 1 -c 32768 -ngl 0 \
  --alias Unlimited-OCR-2 --host 127.0.0.1 --port 8080

python3 scripts/ocr2_probe.py run \
  --endpoint http://127.0.0.1:8080 --model Unlimited-OCR-2 \
  --profile pinned-llama --vision server --pages 3 --source-first 5 \
  --llama-bin /path/to/patched/llama-server \
  --model-file /path/to/Unlimited-OCR-2-AD-Q4_K.gguf \
  --mmproj-file /path/to/mmproj-Unlimited-OCR-2-F16.gguf \
  --provenance-file /path/to/server-provenance.json \
  --max-tokens 1024 --timeout 120 \
  --output-dir /tmp/opencode/ocr2-llama-baseline
```

Use the model/projector identities in `src/model/mod.rs` (AtomicChat revision
above); record release asset/digest, patch revision, server flags, actual model
revision, vision budget/mode, and GPU/offload settings in credential-free operator
provenance. `--model-file` and `--mmproj-file` deliberately read each full local
file to hash it. `--llama-bin` runs **only `--version`**; neither starts the server
nor proves that executable backs the endpoint. The managed Linux ZIP digest at
initial inspection was
`8c8386785f04effdec71bdb9c096104e7253a2204dfb6037681125557c3a93bf`;
that is an **archive** digest, not the extracted executable's digest.

Repeat into separate new directories for `--pages 1`, `--pages 2`,
`--llama-token-policy none`, and a server started with `--special` plus
`--llama-token-policy startup-special`. Default 1024 output tokens are a small
global smoke budget; `finish_reason:length` is incomplete, not a successful test.
Increase it explicitly if needed after examining the preserved output.

### SGLang Base / Gundam

On an **already provisioned matching customized SGLang environment**, write raw
processor text without a shell-added newline or JSON wrapper:

```sh
python -c 'from pathlib import Path; from sglang.srt.sampling.custom_logit_processor import DeepseekOCRNoRepeatNGramLogitProcessor as P; Path("/tmp/ocr2-processor.txt").write_text(P.to_str(), encoding="utf-8")'
```

Use the pinned model-card server configuration, served name and template; record
wheel/model/server revisions, flags, scheduler environment, and hardware in
`server-provenance.json`. This harness does not install the wheel or launch the
server. With the optional API key already set in an environment variable:

```sh
python3 scripts/ocr2_probe.py run \
  --endpoint http://127.0.0.1:10000 --model Unlimited-OCR-2 \
  --profile sglang-ocr2 --vision base --pages 3 \
  --processor-file /tmp/ocr2-processor.txt \
  --processor-revision sglang-0.5.20.dev13+g75b9b06b02 \
  --provenance-file /path/to/server-provenance.json \
  --api-key-env OCR2_API_KEY --max-tokens 1024 \
  --output-dir /tmp/opencode/ocr2-sglang-base
```

Repeat with `--vision gundam` and a new directory. There is no key CLI-value
option: only the **ENV name** is supplied. Keep credentials out of the endpoint,
model name, provenance JSON and version strings. `--processor-revision` is an
operator claim to cross-check against `/get_server_info` and server-side records,
not an automatic wheel attestation.

### Context overflow is opt-in

Add these flags to a deliberate run, with its own output directory:

```text
--context-overflow --context-size 32768 --overflow-words 40000 --overflow-max-tokens 32
```

This sends **an additional stream/nonstream pair** with the same images and a long
ordinary-text suffix after the instruction. No extra images or multi-GB payload is
generated. It can still incur expensive prefill; it is never a default test.
`--context-size` records the operator's claimed limit, not a server configuration
change. Filler words are **not measured tokens**, so exceeding 32768 must be
confirmed from actual server token counts/error/logs. Inspect HTTP rejection,
usage, truncation, context-shift behavior, repeated/missing PAGE, and server logs.
Repeat any shift-enabled comparison with a separately configured server and
record the flags. A 32-token output budget will normally be incomplete if a server
accepts the request; that is expected overflow-probe evidence, not document success.
No result about ordinary context shifting's page-aware correctness is claimed.

## Verification performed and remaining acceptance

Executed successfully:

```text
python3 scripts/ocr2_probe.py --help
python3 scripts/ocr2_probe.py run --help
python3 scripts/ocr2_probe.py self-test
```

The self-test uses only tracked synthetic fixtures and a temporary stdlib localhost
HTTP server. Five test groups cover PNG CRCs/reference hashes/decoded pixels and
the white blank page; ordered data URIs/profile fields/global budgets; exact
transport request/body capture; byte-split Unicode/SSE/usage/empty final page;
missing DONE/length/provider errors/malformed or unfinished SSE; and a complete
stubbed run with identity/template captures, source mapping, ENV auth exclusion,
cookie exclusion and overwrite refusal. Generated PNGs were also opened for
visual inspection. A short-body Content-Length mismatch is rejected even when the
captured JSON is otherwise complete. A stubbed SGLang run verifies exact opaque
file text (including CRLF), Base/profile fields, and the additional request pair
only when overflow is enabled. Synthetic token counts/timings are not measurements
of OCR.

Still required before stage0 can be marked complete:

1. A real successful joint three-page request on each claimed configuration,
   stream and nonstream, with exactly three physical output PAGE markers,
   preserved blank page and reviewed A/B order/continuations.
2. Applied template plus actual multimodal token/log evidence, loaded GGUF token
   types, and output-preservation comparison for PAGE/BLOCK/FORK/MERGE/LEVEL.
3. Identified official SGLang wheel/model/server and Base/Gundam comparison;
   Transformers `infer_multi` Base reference if provisioned.
4. Deliberate 32768-context overflow/shift evidence. No such request was run here.
5. Server-side memory/VRAM monitoring before any performance or bounded-memory
   claim. The local patch explicitly masks full KV (`without the speedup`).

The fixture directory and this report are the handoff; the multi-page plan's
completion status is intentionally not advanced by offline checks.
