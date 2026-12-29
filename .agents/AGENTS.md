# unlocr Agent Guidelines

This document outlines key architectural constraints, gotchas, and parameter mappings for agents working on the `unlocr` repository.

## OCR2 contracts and validation

- Local model: `AtomicChat/Unlimited-OCR-2-GGUF`, pinned revision
  `b2cda9bb25ad9dd5585194a528d66a8f2d068c54`, shared F16 projector. Full remote
  model: `baidu/Unlimited-OCR-2`; the served name may instead be `Unlimited-OCR-2`.
- Local runtime: llama.cpp b11913, commit
  `7aca0d2ea8d92b56911233b822db01f9fbb1ae50` plus `llama/unlimited-ocr2.patch`.
  Use `build-llama-ocr2.yml`; OCR1 PR #24975/R-SWA builds are historical.
- `ProcessingMode` (Auto/Document/Windowed/Pages), result format
  (Markdown/Text/Raw), output file layout (Single/Pages/Both) and vision policy
  are independent. `Multi page parsing.` does not select document inference.
- **All current profiles are unverified. Auto selects Pages**, including on local
  `Server`. Explicit Document/Windowed are experimental pinned-llama/configured
  sglang-ocr2 opt-ins; generic OpenAI remains single-page. URL, model name,
  `/health`, `/v1/models` and executable startup never upgrade capabilities.
- Planning precedes rasterization. `--max-tokens` remains per-page;
  `--max-output-tokens` is per-request; `--pages-per-request` is only a cap.
  Account for input, output, reserve and payload, then check actual serialized
  bytes. Document must fit or fail. Shared numeric guards live in `OcrOptions::validate()`.
- Local launch fixes `-np 1 -c 32768 --no-context-shift --special --jinja`. The
  patch masks full KV (`without the speedup`): no constant-memory or sparse-speedup
  claim. Independent client windows do not retain state or validate SGLang's scheduler.
- Pinned llama's embedded template owns PAGE/media markers; the SGLang client
  owns `"<PAGE><image>" * N`. Ordered images precede one instruction, no system
  prompt. `--sglang-config FILE` supplies opaque processor text from `to_str()`
  in the **same customized wheel**, its revision, crop mode and page guard. Do not
  implement Python processor serialization or invent scheduler request fields.
- Raw whole-request responses/provenance are distinct from derived page slices.
  Physical exports preserve geometry and blank pages; logical Markdown/Text may
  join explicit continuation chains only within shared context. Save raw records,
  layout, completeness manifest and resources through `write_document_artifacts`.
  Provisional text, truncation and partial artifacts never imply successful OCR.

Stage 0 real-engine acceptance and stage 7 long-document validation remain blocked.
`docs/OCR2_PROTOCOL_VALIDATION.md` records missing engine, weights/projector,
endpoint and usable GPU. Synthetic/stub tests are not inference evidence. Preserve
this boundary until real stream/nonstream, applied-template, overflow and memory
measurements exist. Do not mark plan stages complete from unit tests.

## Managed builds and platform claims

`src/tools/pins.rs` selects immutable release/patch/digest identities. Versioned
cache reuse requires the manifest, retained pinned ZIP and matching executable;
unversioned OCR1 binaries are not managed OCR2. Passive diagnostics never download.
External overrides remain unverified even when their warning is silenced.

macOS arm64's asset/digest is an unpublished placeholder, excluded from download.
Do not claim supported inference from an application target/workflow matrix entry.
The published x64 engines are CPU builds; GPU offload needs a compatible build and
hardware. `--gpu` merely fills generic endpoint defaults, not stock vLLM compatibility.
Colab is an unverified pinned OCR2 CUDA build path, not evidence of T4 success.

## Sampling: inherited defaults, not Python equivalents

Historical OCR1/DeepSeek-OCR repetition reports motivated the local defaults;
their OCR2 quality effect still needs comparison. **DRY is not equivalent to the
official n-gram processor or page guard.** Do not map Python n-gram parameters
one-for-one onto llama.cpp knobs or present old anti-loop presets as OCR2 best practice.

| Local knob | Current behavior |
| --- | --- |
| `--repeat-penalty` | Local default 1.3; can penalize legitimate repetition. |
| `--dry-multiplier` | Local default 1.0; 0 explicitly disables DRY. |
| `--dry-allowed-length` | Default 4 while DRY is configured; 2 is an inherited experiment, not validated OCR2 tuning. |
| `--dry-penalty-last-n` | `-1` maps to the fixed 32768-token context, not an unbounded document history. |
| `--temperature` | Default 0.0; shared standard field across profiles. |

Keep llama-only fields profile-specific and stream/nonstream builders aligned.
Repetition is only one possible cause of `finish_reason=length`; request-budget
exhaustion is also incomplete. Compare legitimate repeated headers/tables and
blank pages before claiming sampler improvements. See root `CLAUDE.md` and
`docs/CLI.md` for the shared API and user-facing contracts.
