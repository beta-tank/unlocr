# Real local OCR2 runtime evidence

This directory records the bounded local acceptance experiment described in
[`docs/OCR2_LOCAL_ACCEPTANCE.md`](../../../../docs/OCR2_LOCAL_ACCEPTANCE.md). Inputs are synthetic images; HTTP responses are
real pinned-engine execution, not synthetic transport fixtures.

`run_local.py` starts and reaps the pinned CPU server, records identity, launch
arguments and sampled `/proc` memory, and invokes the existing probe unchanged.
It never downloads a model. Large runtime assets live outside the repository.

Public metadata is privacy-minimized: local usernames/absolute workspace paths,
CPU model/core count, host resource totals, full kernel identity, process UID/GID
and memory maps are omitted. The original environment inventory and redundant
console logs were removed. Paths in archived replay metadata are normalized and
labelled accordingly. Exact inference HTTP request/response bodies, model output,
image bytes and their integrity hashes remain unchanged. Timing/memory counters
measure the inference process, not a published inventory of the host computer.
Future raw runs belong in ignored `/.ocr-runs/` or `*-rerun*/` directories; inspect
and minimize their metadata before promoting a capture to a public fixture.

`primary-parser-replay/` and `review.json` preserve the first, failing EOS/blank-page
parser result. The parser is now fixed; the original model output remains unchanged.
Audit a fresh replay with `review_evidence.py --replay-dir NEW_REPLAY_DIRECTORY`
without replacing the historical evidence. This still does not establish a new
inference run, native ABI compatibility or long-document acceptance.
