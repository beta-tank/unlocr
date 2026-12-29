# OCR2 stage 0: real pinned local CPU acceptance attempt

Date: **2026-11-15**. Evidence:
[`tests/fixtures/ocr2/runtime-local/`](../tests/fixtures/ocr2/runtime-local/).

## Result

**Real three-image inference now has captured evidence. Stage 0 remains incomplete,
and the local backend must remain unverified for Auto.**

The exact published Linux x64 engine and pinned AD-Q4_K/projector were downloaded,
independently SHA256-verified, loaded, and exercised with stream and nonstream
requests. Both requests returned **exactly three ordered `<PAGE>` markers**, natural
`stop`, all fixture text and table cells, and identical assembled output. Controlled
input overflow was rejected in both transports.

The first attempt found two concrete failures:

1. **Native launch fails on this host.** The pinned engine needs `GLIBC_2.43` from
   `libm.so.6`; the host has glibc 2.41. Inference required an isolated glibc 2.43
   loader extracted under `/tmp`. This is a qualified runtime experiment, not proof
   that the ordinary managed CLI launch works on this distribution.
2. **The blank page is polluted by a visible EOS token.** With required startup
   `--special` plus request `preserved_tokens`, the raw final page is
   `<｜end▁of▁sentence｜>`. Replaying the exact real SSE through the existing CLI's
   primary Rust parser produces a third-page `__raw__` block and an
   `unstructured_text` diagnostic. The logical Markdown includes the EOS text.

**Application fix and replay:** the second issue is now fixed in the derived
parser/converters while preserving exact raw. Replaying the unchanged real SSE
through the rebuilt CLI returned three complete physical pages, zero diagnostics,
an empty final `blocks` array and no EOS in logical Markdown/Text. This is parser
replay, not fresh inference. The original replay artifacts below retain the failing
behavior as historical evidence; current regression tests cover the real captured
completion and SSE byte boundaries.

The native launch incompatibility remains open. Preflight now checks native
`--version` before model downloads and rejects this incompatible asset. A launchable
external fallback stays explicitly unverified. The build workflow has an explicit
Ubuntu 22.04/GCC 11 baseline and packaged-asset launch gates on Ubuntu 22.04/24.04;
these changes have not yet produced a new published/pinned asset.

The model also emitted **no cross-page paragraph/table links** on this fixture.
All content is present, but logical joining across pages is not demonstrated.
No GPU, official SGLang, Transformers reference, other quant, Gundam, other OS,
or long-document configuration was executed.

This report advances the earlier environment-only observations in
[`OCR2_PROTOCOL_VALIDATION.md`](OCR2_PROTOCOL_VALIDATION.md) with a narrowly scoped
real local run; it does not complete that report's remaining acceptance gates.

## Resources, downloads, and identity

Execution used a Linux x86_64 container with glibc 2.41. The public provenance
retains artifact identities, software versions and inference settings, but omits
the host CPU model, kernel identity, RAM/disk totals and user-specific paths.
Performance figures below describe this one run, not a hardware-comparable benchmark.

All three pinned artifact URLs returned final HTTP 200 to bounded HEAD requests
before downloading. See `download-attempts.json` for URLs, sizes, commands and bounds.
The existing `unlocr 0.3.2` executable was copied under
`/tmp/opencode/ocr2-runtime` and invoked with `--model-dir` there and `--quality less`.
Copying the executable also keeps its installation-relative managed engine cache
under `/tmp`. The CLI downloaded the engine, 2,023,848,064-byte model and
825,245,856-byte projector in **254.30 s**, within a 550-second download budget.
The bootstrap process group was terminated/reaped when both complete GGUFs appeared;
its `--max-tokens 1` invocation is not an acceptance inference result.

| Asset | SHA256 verified against repository pin |
| --- | --- |
| Linux x64 ZIP, 6,802,914 bytes | `8c8386785f04effdec71bdb9c096104e7253a2204dfb6037681125557c3a93bf` |
| Extracted engine, 17,851,432 bytes | `e11515ad565beba61c185629bad857374b8bf84b93ea5a1d3a46f8dd6e0fda53` |
| `Unlimited-OCR-2-AD-Q4_K.gguf` | `38765f1267120535de6f46bf2d0e6c27ebdbfc45fd83996643265f2b7a8f3538` |
| `mmproj-Unlimited-OCR-2-F16.gguf` | `6e00b887bc6171c5f16dba4b96d894e1b8f0fcf3fcaa978d89e30dd5ec3e017b` |

The engine digest is bound to the verified release ZIP by the managed manifest;
the archive digest and model/projector digests match `src/tools/pins.rs` and
`src/model/mod.rs`. Model revision:
`b2cda9bb25ad9dd5585194a528d66a8f2d068c54`. Engine release:
`llama-ocr2-b11913-20261109`; base commit
`7aca0d2ea8d92b56911233b822db01f9fbb1ae50`; patch blob
`cee548f491bcc0c968f2da645cf257ef95a5906c`.

Native `--version` exited 1 with the missing-glibc error. The **unchanged engine**
through the isolated loader exited 0 and reported:

```text
version: 0.7.0-dev (build 11913, commit 7aca0d2)
built with GNU 15.2.0 for Linux x86_64
```

The workaround used Ubuntu `libc6_2.43-2ubuntu2_amd64.deb`, 2,103,270 bytes,
SHA256 `c13775dc0c984403f3fcad229d14507a9f387763bd07ace1e5f93897ee6b8434`,
checked against HTTPS Ubuntu package-index metadata. Archive-signature verification
was not performed. Only extraction with `dpkg-deb -x` was used; system libraries
were not installed/replaced. Provenance includes the package URL, index digest,
illustrative loader command, native failure and successful loaded version. Raw
process maps/status were removed because they contain unnecessary local details.

## Launch and request contract

The actual command and environment are recorded in `cpu-base273/provenance.json`:

```text
<isolated ld-linux-x86-64.so.2> --library-path <isolated glibc directory> \
  <verified pinned llama-server> \
  -m <AD-Q4_K.gguf> --mmproj <F16 projector.gguf> \
  -np 1 -c 32768 --no-context-shift --special --jinja \
  --image-max-tokens 273 -t 8 -tb 8 \
  --host 127.0.0.1 --port <ephemeral> --alias ocr2-local --metrics
```

`LLAMA_ARG_N_GPU_LAYERS=0`; startup explicitly reports no usable GPU and confirms
the multimodal model load, eight threads, one slot and 32768 context. Startup
readiness took 3.11 s. `/health`, `/props` and `/v1/models` were captured for
diagnostics; successful inference, not those endpoints, establishes execution.

The unchanged `scripts/ocr2_probe.py run` sent one user message: three PNG data
URIs in order, followed by one `Multi page parsing.` instruction; no system
message or client PAGE prefix. Settings: temperature 0, repeat penalty 1,
DRY multiplier 0, `cache_prompt=false`, **2048 output tokens per request**,
`preserved_tokens=["<PAGE>","<BLOCK>","<FORK>"]`; stream additionally requests usage.
This neutral sampling experiment does not validate the application's historical
DRY/repeat defaults or an upstream page guard.

The inputs are generated by the existing harness:

- Page A: 640×900 portrait, paragraph first half and ALPHA/BETA table rows.
- Page B: 900×640 landscape, paragraph continuation and GAMMA/DELTA table rows.
- Page C: 640×900, actually all-white pixels.

Manifest source numbers are **5, 6, 7**, but these are synthetic source metadata,
not proof of extracting pages 5–7 from a real PDF. PNGs, source text, dimensions,
and hashes are captured in `probe/manifest.json` and `probe/page_*.png`.

### Actual template and tokenization

`probe/apply-template/{request.json,response.body}` and `applied-prompt.txt` show:

```text
<PAGE><__media_ID__><PAGE><__media_ID__><PAGE><__media_ID__>Multi page parsing.
```

`ID` above abbreviates the actual server-generated media marker; the raw capture
retains it. There are precisely three adjacent PAGE/media pairs, one instruction,
no doubled PAGE and no intervening ordinary text. **The model template owns PAGE.**

Actual `/tokenize` responses establish:

| Grammar marker | Actual tokenizer representation | Observation |
| --- | --- | --- |
| `<PAGE>` | token 128827 | 3 generated in each completion |
| `<BLOCK>` | token 128828 | 10 generated |
| `<FORK>` | token 128829 | 10 generated |
| `<MERGE>` | `[30, 120235, 15042, 32]`, four text pieces | 1 generated; primary parser recognizes the merge |
| `<LEVEL0>`…`<LEVEL4>` | four text pieces each: `<`, `LEVEL`, digit, `>` | Tokenization captured; none generated |

Single-token representation is not by itself a GGUF token-type classification.
The primary document parser recognizes grammar independently of token IDs:
it resolves the observed MERGE to block 4 continuing block 3 on page A.
No request-level/startup-level isolation experiment was performed, so this run
establishes preservation for their **combined settings**, not that either is
independently necessary or sufficient. Absence of LEVEL output is not evidence
of suppression or successful LEVEL emission. Text `/tokenize` of media placeholder
strings does not expand vision embeddings; actual completion usage reports
**827 prompt tokens** for each three-image request.

## Real results and semantic review

| Case | HTTP / finish | Pages | Wall time | Usage |
| --- | --- | --- | --- | --- |
| Document nonstream | 200 / `stop` | 3 | 27.987 s | 827 input + 300 output |
| Document stream | 200 / `stop`, `[DONE]` | 3 | 23.765 s | 827 input + 300 output |
| Overflow nonstream | 400 / no completion | 0 | 0.208 s | error reports 40828 input tokens |
| Overflow stream | 400 JSON error / no SSE completion | 0 | 0.146 s | error reports 40828 input tokens |

Stream TTFT was **15.491 s**. Server-reported decoding was 35.78 / 36.14 tokens/s
for nonstream / stream; wall-time throughput including prefill was 10.72 / 12.62
output tokens/s. Both report zero cached prompt tokens. These are single-run
observations, not a benchmark or a speedup claim.

Assembled stream/nonstream content is byte-identical, SHA256
`9cbe2fe65011818591817e4ea22d1be537561881cd7623530f7782f0f7a191c9`.
All eight source lines and both three-row HTML tables appear on the correct pages.
The third delimiter is present, but its segment contains the visible EOS token.

`parse_replay.py` served the **unchanged captured SSE body** through a bounded
loopback endpoint to the existing CLI with experimental Document and
`--save-document`. This is explicitly **parser replay, not another model run**.
The CLI's saved raw request output matches the real assembled completion exactly.
Primary-parser artifacts in `cpu-base273/primary-parser-replay/` show:

- Three physical pages with portrait / landscape / portrait geometry.
- Five blocks on each content page: four text and one table.
- Only continuation edge **4 → 3**, within page A.
- Page C has one `__raw__` EOS block, diagnostic `unstructured_text`.
- Logical Markdown leaves the paragraph and tables separated across pages and
  includes the EOS text. The CLI exits 0 and marks transport complete; this does
  **not** satisfy blank-page semantic acceptance.

### Controlled context overflow

The opt-in request appends `"overflow " * 40000` to the instruction, retaining the
same three small PNGs; output cap is 32. Both responses are exact 199-byte errors:

```json
{"error":{"code":400,"message":"request (40828 tokens) exceeds the available context size (32768 tokens), try increasing it","type":"exceed_context_size_error","n_prompt_tokens":40828,"n_ctx":32768}}
```

There is no generated text, silent truncation or shifted/repeated PAGE in this
**input-overflow case**; logs report `truncated = 0`. This does not test exhausting
context during decoding or prove correct context-shift behavior. Context shift
remained disabled. The generic probe exits **1** because it treats the deliberately
rejected overflow cases as unsuccessful completions; both normal document cases
have empty error lists. The review treats these HTTP 400s as successful rejection
evidence, without relabeling them successful OCR.

## Memory, bounds, cleanup

`memory-samples.json` sampled the server's VmRSS/VmHWM/VmSwap every 250 ms, and
`supervisor.json` retains aggregate process measurements and cleanup status.
Full process status/maps and host resource inventories are not retained:

- Peak sampled VmRSS: **10,096,164 KiB**.
- Peak recorded VmHWM: **10,127,896 KiB = 9.659 GiB**.
- Sampled process VmSwap: **0 KiB**. This is not a host-wide swap measurement.
- Complete server lifetime: **57.276 s**; server exited **0** and was reaped.

Limits were 90 s startup, 230 s per HTTP exchange, 580 s probe/inference subprocess,
690 s overall server lifetime and a sampled 10 GiB RSS cap. No cap fired. The
supervisor handles SIGINT/SIGTERM, kills/reaps process groups in `finally`, and sets
Linux parent-death SIGKILL on the server. A post-run process check found no server
or probe left running.

This is a single three-page full-KV measurement. It demonstrates neither bounded
memory as page count grows nor sparse-kernel acceleration.

## Reproduction and evidence checks

After acquiring the pinned assets and, on this host, extracting the exact isolated
glibc package, inspect the parent before generating a fresh capture directory:

```sh
ls tests/fixtures/ocr2/runtime-local
python3 -B tests/fixtures/ocr2/runtime-local/run_local.py \
  --runtime /tmp/opencode/ocr2-runtime \
  --output-dir tests/fixtures/ocr2/runtime-local/cpu-base273-rerun \
  --isolated-glibc
```

The supervisor refuses an existing capture directory and verifies all runtime
digests before launch. Public metadata omits local paths and host inventories. On a
host with compatible native glibc, omit `--isolated-glibc`; that would be a separate
configuration requiring its own acceptance evidence.

The checked-in evidence is approximately 1.4 MiB: original small PNGs, exact JSON
requests, raw JSON/SSE/error bodies, transport hashes/headers/timing, template and
tokenization, startup/shutdown log, memory samples, identities and primary-parser
replay artifacts. Large GGUFs, ZIP, executable and glibc package remain under `/tmp`.
Overflow requests are about 370 KiB each; their size is repeated text, not large
images. No credentials or signed artifact-download redirects are retained.

Executed check:

```sh
python3 -B tests/fixtures/ocr2/runtime-local/review_evidence.py
```

It verifies every captured transport/request hash, PNG order/digests, source
text/table cells, byte-by-byte SSE reassembly, stream/nonstream equality, exact
overflow rejection and equality of the real raw completion with the primary
parser's persisted input. `cpu-base273/review.json` records the results and
**`full_stage0_acceptance: false`**.

## Remaining acceptance work

1. Resolve the managed Linux binary's native glibc compatibility for intended
   hosts, under a new immutable engine release if rebuilding is needed.
2. Repeat inference with the fixed primary parser and test structural-token
   policies independently. The captured EOS/blank-page regression is fixed and
   replayed; exact original raw responses remain unchanged.
3. Exercise LEVEL/title output and independent structural-token controls.
4. Verify explicit cross-page paragraph/table continuation on stronger fixtures;
   absence of emitted links must not be repaired by guessed application merges.
5. Run official version-matched SGLang/Transformers reference comparisons when a
   suitable environment exists; separately test decode-time exhaustion and longer
   documents with memory/quality measurements.

**No capability promotion or stage-complete claim follows from this experiment.**

## Post-fix primary-parser replay

Executed with the current rebuilt CLI:

```sh
python3 -B tests/fixtures/ocr2/runtime-local/parse_replay.py \
  --capture tests/fixtures/ocr2/runtime-local/cpu-base273/probe \
  --output-dir /tmp/opencode/ocr2-postfix-parser-replay
python3 -B tests/fixtures/ocr2/runtime-local/review_evidence.py \
  --replay-dir /tmp/opencode/ocr2-postfix-parser-replay
```

The replay returned exit 0, made one three-image streaming request, and consumed
the original response body SHA256
`f40550e4f4b45fd77b42909ad22364db94ef38226fffb093628ae39894d65db7`.
`layout.json` has page block counts **5, 5, 0**, portrait/landscape/portrait
geometry, no diagnostics and final raw exactly `<｜end▁of▁sentence｜>`.
The logical output retains both table parts; there is still no evidence of a
cross-page continuation emitted by this model run. The saved manifest includes
the new execution snapshot and keeps remote model/engine revisions unknown rather
than deriving them from the replay endpoint's configured served name.
