#!/usr/bin/env python3
"""Reproducible OCR2 stage0 probe, Python stdlib only; never downloads or starts models.

Ownership: stage0 probe only (this file, tests/fixtures/ocr2/**, and
docs/OCR2_PROTOCOL_VALIDATION.md). See that report for pinned protocol sources.
"""

import argparse
import base64
import contextlib
import datetime
import hashlib
import http.client
import http.server
import io
import json
import os
from pathlib import Path
import platform
import re
import struct
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from unittest import mock
import urllib.error
import urllib.parse
import urllib.request
import zlib


ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "tests/fixtures/ocr2"
PINS = {
    "llama_commit": "7aca0d2ea8d92b56911233b822db01f9fbb1ae50",
    "llama_release": "b11913",
    "managed_release": "llama-ocr2-b11913-20261109",
    "gguf_revision": "b2cda9bb25ad9dd5585194a528d66a8f2d068c54",
    "upstream_infer_revision": "64e6f066023b305ab03860603a9cf358a8b70148",
    "upstream_card_revision": "0480966938291445591f69f08a13b041c073a96a",
    "sglang_wheel": "sglang-0.5.20.dev13+g75b9b06b02-py3-none-any.whl",
}
INSTRUCTION = "Multi page parsing."
PRESERVED = ["<PAGE>", "<BLOCK>", "<FORK>"]
MARKERS = PRESERVED + ["<MERGE>"] + [f"<LEVEL{n}>" for n in range(5)]

# Original, deliberately simple 5x7 bitmap font. No fonts, Pillow, browser, or
# platform rasterizer needed. Rendered source text is recorded in manifest.json.
GLYPHS = dict(zip(
    "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789.,:-",
    ("01110100011000111111100011000110001",
     "11110100011000111110100011000111110",
     "01111100001000010000100001000001111",
     "11110100011000110001100011000111110",
     "11111100001000011110100001000011111",
     "11111100001000011110100001000010000",
     "01111100001000010111100011000101111",
     "10001100011000111111100011000110001",
     "11111001000010000100001000010011111",
     "00111000100001000010100101001001100",
     "10001100101010011000101001001010001",
     "10000100001000010000100001000011111",
     "10001110111010110101100011000110001",
     "10001110011010110011100011000110001",
     "01110100011000110001100011000101110",
     "11110100011000111110100001000010000",
     "01110100011000110001101011001001101",
     "11110100011000111110101001001010001",
     "01111100001000001110000010000111110",
     "11111001000010000100001000010000100",
     "10001100011000110001100011000101110",
     "10001100011000110001100010101000100",
     "10001100011000110101101011101110001",
     "10001100010101000100010101000110001",
     "10001100010101000100001000010000100",
     "11111000010001000100010001000011111",
     "01110100011001110101110011000101110",
     "00100011000010000100001000010001110",
     "01110100010000100010001000100011111",
     "11110000010000101110000010000111110",
     "00010001100101010010111110001000010",
     "11111100001000011110000010000111110",
     "01110100001000011110100011000101110",
     "11111000010001000100010000100001000",
     "01110100011000101110100011000101110",
     "01110100011000101111000010000101110",
     "00000000000000000000000000011000110",
     "00000000000000000000001100010001000",
     "00000001100011000000001100011000000",
     "00000000000000011111000000000000000")))


def json_bytes(value):
    return (json.dumps(value, ensure_ascii=False, indent=2, allow_nan=False) + "\n").encode()


def write_json(path, value):
    path.write_bytes(json_bytes(value))


def sha(data):
    return hashlib.sha256(data).hexdigest()


def file_identity(path):
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return {"name": path.name, "bytes": path.stat().st_size, "sha256": digest.hexdigest()}


def png_page(width, height, lines, table):
    pixels = bytearray(b"\xff" * (width * height))

    def rectangle(x, y, w, h):
        for row in range(y, y + h):
            pixels[row * width + x:row * width + x + w] = b"\0" * w

    def text(x, y, value, scale=2):
        for letter in value:
            bits = GLYPHS.get(letter, "0" * 35)
            for i, bit in enumerate(bits):
                if bit == "1":
                    rectangle(x + i % 5 * scale, y + i // 5 * scale, scale, scale)
            x += 6 * scale

    for index, line in enumerate(lines):
        text(36, 42 + index * 24, line)
    if table:
        top, row_height, col_width = 240, 44, 200
        for index in range(len(table) + 1):
            rectangle(36, top + index * row_height, 2 * col_width + 1, 1)
        for index in range(3):
            rectangle(36 + index * col_width, top, 1, len(table) * row_height)
        for row, cells in enumerate(table):
            for col, cell in enumerate(cells):
                text(48 + col * col_width, top + row * row_height + 15, cell)

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    # PNG grayscale, 8 bits, filter=none on each row.
    scanlines = b"".join(b"\0" + pixels[y * width:(y + 1) * width] for y in range(height))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 0, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(scanlines, 9)) + chunk(b"IEND", b""))


def generate_pages(out, source_first=5):
    specifications = [
        (640, 900, ["SOURCE PAGE A - PORTRAIT", "TABLE 1 CONTINUES ON THE NEXT PAGE.",
                    "THE SHARED PARAGRAPH STARTS ON THIS", "PHYSICAL PAGE AND"],
         [["ITEM", "VALUE"], ["ALPHA", "11"], ["BETA", "22"]]),
        (900, 640, ["SOURCE PAGE B - LANDSCAPE", "CONTINUES ON THIS NEXT PHYSICAL PAGE.",
                    "THIS SENTENCE COMPLETES THE PARAGRAPH.", "TABLE 1 CONTINUED."],
         [["ITEM", "VALUE"], ["GAMMA", "33"], ["DELTA", "44"]]),
        (640, 900, [], []),
    ]
    pages = []
    for index, (width, height, lines, table) in enumerate(specifications):
        name = f"page_{index + 1:02d}.png"
        data = png_page(width, height, lines, table)
        (out / name).write_bytes(data)
        pages.append({"file": name, "request_index": index, "source_page": source_first + index,
                      "width": width, "height": height,
                      "orientation": "landscape" if width > height else "portrait",
                      "blank": not lines, "lines": lines, "table": table,
                      "sha256": sha(data), "bytes": len(data)})
    manifest = {"schema_version": 1, "input_kind": "synthetic-generated-images",
                "description": "Three physical pages: paragraph/table continuation, mixed orientation, truly blank final page.",
                "source_document": "synthetic-range", "source_first": source_first,
                "expected_pages": 3, "pages": pages}
    write_json(out / "manifest.json", manifest)
    return manifest


def build_payload(args, pages, out, streaming, processor=None, overflow=False):
    content = [{"type": "image_url", "image_url": {
        "url": "data:image/png;base64," + base64.b64encode((out / p["file"]).read_bytes()).decode("ascii")}}
        for p in pages]
    prompt = INSTRUCTION
    if overflow:
        prompt += "\n" + "overflow " * args.overflow_words
    if args.profile == "sglang-ocr2":
        prompt = "<PAGE><image>" * len(pages) + prompt
    content.append({"type": "text", "text": prompt})
    body = {"model": args.model, "messages": [{"role": "user", "content": content}],
            "temperature": 0, "max_tokens": args.overflow_max_tokens if overflow else args.max_tokens,
            "stream": streaming}
    if args.profile == "pinned-llama":
        if args.llama_token_policy == "preserved":
            body["preserved_tokens"] = PRESERVED
        # Do not conflate v1 sampling defaults with verified OCR2 settings.
        body.update(repeat_penalty=1.0, dry_multiplier=0.0, cache_prompt=False)
        if streaming:
            body["stream_options"] = {"include_usage": True}
    else:
        if not processor:
            raise ValueError("SGLang requires a nonempty opaque processor file from the serving wheel")
        body.update(skip_special_tokens=False, images_config={"crop_mode": args.vision == "gundam"},
                    custom_logit_processor=processor,
                    custom_params={"ngram_size": 35, "window_size": 1024 if len(pages) > 1 else 128,
                                   "page_token_id": 128827, "eos_token_id": 1,
                                   "max_page_tokens": args.max_page_tokens})
    return body


class Completion:
    """Incremental byte-safe SSE assembly; raw transport is captured separately."""

    def __init__(self):
        self.buffer = b""
        self.data = []
        self.text = ""
        self.finish_reason = None
        self.usage = None
        self.timings = None
        self.done = False
        self.errors = []
        self.events = 0
        self.first_content_seconds = None

    def event(self, value, streaming, elapsed):
        self.events += 1
        if not isinstance(value, dict):
            self.errors.append("non_object_event")
            return
        if value.get("error") is not None:
            self.errors.append("provider_error")
        for key in ("usage", "timings"):
            if value.get(key) is not None:
                setattr(self, key, value[key])
        choices = value.get("choices") or []
        if not choices:
            if not streaming and "provider_error" not in self.errors:
                self.errors.append("missing_choices")
            return
        if not isinstance(choices, list) or not isinstance(choices[0], dict):
            self.errors.append("invalid_choices")
            return
        choice = choices[0]
        if choice.get("index", 0) != 0 or len(choices) != 1:
            self.errors.append("unexpected_choice_index")
        part = choice.get("delta" if streaming else "message") or {}
        text = part.get("content") if isinstance(part, dict) else None
        if isinstance(text, str):
            if text and self.first_content_seconds is None:
                self.first_content_seconds = elapsed
            self.text += text
        elif text is not None or not streaming:
            self.errors.append("non_text_content")
        if choice.get("finish_reason") is not None:
            self.finish_reason = choice["finish_reason"]

    def dispatch(self, elapsed):
        if not self.data:
            return
        payload = b"\n".join(self.data)
        self.data = []
        if self.done:
            self.errors.append("data_after_done")
        elif payload == b"[DONE]":
            self.done = True
        else:
            try:
                self.event(json.loads(payload.decode("utf-8")), True, elapsed)
            except (ValueError, UnicodeError):
                self.errors.append("invalid_sse_json_or_utf8")

    def feed(self, data, elapsed=0):
        self.buffer += data
        while b"\n" in self.buffer:
            line, self.buffer = self.buffer.split(b"\n", 1)
            line = line.removesuffix(b"\r")
            if not line:
                self.dispatch(elapsed)
            elif line.startswith(b"data:"):
                self.data.append(line[5:].removeprefix(b" "))

    def end(self):
        if self.buffer or self.data:
            self.errors.append("unterminated_sse_event")

    def summary(self, expected, streaming):
        count = self.text.count("<PAGE>")
        errors = list(self.errors)
        if streaming and not self.done:
            errors.append("missing_done")
        if self.finish_reason != "stop":
            errors.append("length" if self.finish_reason == "length" else "non_natural_or_missing_finish")
        if count != expected:
            errors.append("page_count_mismatch")
        return {"finish_reason": self.finish_reason, "done": self.done if streaming else None,
                "usage": self.usage, "server_timings": self.timings, "events": self.events,
                "ttft_seconds": self.first_content_seconds if streaming else None,
                "nonstream_content_available_seconds": self.first_content_seconds if not streaming else None,
                "expected_pages": expected, "page_markers": count,
                "page_segments": self.text.split("<PAGE>")[1:],
                "preamble": self.text.split("<PAGE>")[0],
                "structural_marker_counts": {token: self.text.count(token) for token in MARKERS},
                "all_level_markers": re.findall(r"<LEVEL\d+>", self.text),
                "errors": errors, "transport_and_page_count_ok": not errors,
                "semantic_order_and_continuations": "requires_manual_review",
                "structural_preservation": "observed markers only; absence is not proof of suppression"}


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


class Transport:
    def __init__(self, args):
        parsed = urllib.parse.urlsplit(args.endpoint)
        if (parsed.scheme not in ("http", "https") or not parsed.hostname or parsed.username
                or parsed.password or parsed.query or parsed.fragment):
            raise ValueError("endpoint must be http(s), without URL credentials, query, or fragment")
        base = args.endpoint.rstrip("/")
        self.root = base[:-3] if base.endswith("/v1") else base
        self.args = args
        self.secret = os.environ.get(args.api_key_env, "")
        self.opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect())

    def exchange(self, out, route, payload=None, completion=None, streaming=False):
        out.mkdir()
        encoded = json_bytes(payload) if payload is not None else None
        if encoded is not None:
            (out / "request.json").write_bytes(encoded)
        headers = {"Accept-Encoding": "identity", "Content-Type": "application/json"}
        if self.secret:
            headers["Authorization"] = "Bearer " + self.secret
        request = urllib.request.Request(self.root + route, data=encoded, headers=headers)
        start = time.monotonic()
        meta = {"method": request.get_method(), "route": route, "request_bytes": len(encoded or b""),
                "request_sha256": sha(encoded) if encoded is not None else None,
                "authenticated": bool(self.secret), "response_headers": {}, "http_status": None,
                "capture": "HTTP entity body bytes, transfer framing removed by stdlib; SSE framing retained"}
        raw = bytearray()
        response = None
        try:
            try:
                response = self.opener.open(request, timeout=self.args.timeout)
            except urllib.error.HTTPError as error:
                response = error
            meta["http_status"] = response.status
            meta["headers_seconds"] = time.monotonic() - start
            # Cookies and arbitrary auth-related headers are deliberately excluded.
            meta["response_headers"] = {k: v for k, v in response.headers.items()
                                        if k.lower() in ("content-type", "content-length", "server", "date", "x-request-id")}
            if completion is not None and streaming and response.status == 200:
                if response.headers.get_content_type() != "text/event-stream":
                    completion.errors.append("unexpected_stream_content_type")
            while True:
                if time.monotonic() - start > self.args.timeout:
                    raise TimeoutError()
                chunk = response.read1(min(4096, self.args.max_response_bytes - len(raw) + 1))
                if not chunk:
                    break
                remaining = self.args.max_response_bytes - len(raw)
                raw.extend(chunk[:remaining])
                if completion is not None and streaming and response.status == 200:
                    completion.feed(chunk[:remaining], time.monotonic() - start)
                if len(chunk) > remaining:
                    meta["capture_error"] = "response_byte_limit"
                    break
            announced = response.headers.get("Content-Length")
            if announced and announced.isdigit() and len(raw) != int(announced):
                meta.setdefault("capture_error", "content_length_mismatch")
        except (OSError, urllib.error.URLError, http.client.HTTPException, ValueError) as error:
            # Do not serialize exception messages, request headers, or environment.
            meta["capture_error"] = type(error).__name__
        finally:
            if response is not None:
                response.close()
        meta["elapsed_seconds"] = time.monotonic() - start
        if completion is not None:
            if streaming:
                completion.end()
            elif meta["http_status"] == 200:
                try:
                    completion.event(json.loads(bytes(raw).decode("utf-8")), False, meta["elapsed_seconds"])
                except (ValueError, UnicodeError):
                    completion.errors.append("invalid_json_or_utf8")
            if meta["http_status"] != 200:
                completion.errors.append("http_failure")
            if meta.get("capture_error"):
                completion.errors.append(meta["capture_error"])
        # In the unusual case of a server echoing the credential, redact it and
        # explicitly invalidate exactness instead of leaking it to artifacts.
        body = bytes(raw)
        if self.secret and self.secret.encode() in body:
            body = body.replace(self.secret.encode(), b"[REDACTED]")
            meta["credential_echo_redacted"] = True
            if completion is not None:
                completion.text = completion.text.replace(self.secret, "[REDACTED]")
                completion.errors.append("credential_echo_redacted")
                completion.usage = None
                completion.timings = None
        meta["response_bytes"] = len(body)
        meta["response_sha256"] = sha(body)
        (out / "response.body").write_bytes(body)
        metadata = json_bytes(meta)
        if self.secret:
            metadata = metadata.replace(self.secret.encode(), b"[REDACTED]")
        (out / "transport.json").write_bytes(metadata)
        return meta, body


def template_observations(prompt, expected):
    pairs = re.findall(r"<PAGE><__media_[^>]*__>", prompt)
    prefix = "".join(pairs)
    return {"page_markers": prompt.count("<PAGE>"), "expected_pages": expected,
            "media_pairs": len(pairs), "adjacent_duplicate_page": "<PAGE><PAGE>" in prompt,
            "exact_prefix_then_instruction": prompt == prefix + INSTRUCTION and len(pairs) == expected,
            "note": "text template only; /tokenize does not account for expanded vision embeddings"}


def prepare_output(path, allowed=()):
    if path.exists():
        if any(p.name not in allowed for p in path.iterdir()):
            raise ValueError("output directory must be empty (captures are never overwritten)")
    else:
        path.mkdir(parents=True)


def run_probe(args):
    transport = Transport(args)
    processor = None
    if args.profile == "sglang-ocr2":
        if args.processor_file is None or not args.processor_revision:
            raise ValueError("sglang-ocr2 requires --processor-file and --processor-revision")
        if args.vision not in ("base", "gundam"):
            raise ValueError("SGLang requires explicit Base/Gundam selection")
        # Raw to_str() output, not a pickle to unpickle or a serialization to invent.
        processor = args.processor_file.read_bytes().decode("utf-8")
        if not processor.strip():
            raise ValueError("processor file is empty")
    elif args.vision != "server":
        raise ValueError("llama vision is load-time; use --vision server and record server flags in provenance")
    prepare_output(args.output_dir)
    manifest = generate_pages(args.output_dir, args.source_first)
    pages = manifest["pages"][:args.pages]
    run = {"schema_version": 1, "evidence_kind": "live-http-probe-unverified-backend",
           "started_utc": datetime.datetime.now(datetime.timezone.utc).isoformat(),
           "endpoint": args.endpoint, "profile": args.profile, "model": args.model,
           "pins_expected_not_attested": PINS, "python": platform.python_version(),
           "platform": f"{platform.system()} {platform.machine()}",
           "probe": file_identity(Path(__file__)), "zlib": zlib.ZLIB_RUNTIME_VERSION,
           "source_pages": [p["source_page"] for p in pages], "expected_pages": len(pages),
           "context_size_operator_claim": args.context_size,
           "vision": args.vision, "llama_token_policy": args.llama_token_policy,
           "peak_rss_vram": "not measured; attach server-side monitoring separately",
           "results": {}}
    if processor is not None:
        run["processor"] = {"sha256": sha(processor.encode()), "revision_operator_claim": args.processor_revision}
    if args.provenance_file:
        run["operator_provenance"] = json.loads(args.provenance_file.read_text(encoding="utf-8"))
    if args.llama_bin:
        identity = file_identity(args.llama_bin)
        try:
            version = subprocess.run([str(args.llama_bin.resolve()), "--version"], capture_output=True,
                                     timeout=10, check=False)
            identity.update(exit_code=version.returncode,
                            version_stdout=version.stdout.decode("utf-8", "replace"),
                            version_stderr=version.stderr.decode("utf-8", "replace"))
        except (OSError, subprocess.TimeoutExpired) as error:
            identity["version_error"] = type(error).__name__
        run["executable"] = identity
    for key in ("model_file", "mmproj_file"):
        if getattr(args, key):
            run[key] = file_identity(getattr(args, key))
    # This is an identity record, not proof that this executable backs the endpoint.
    write_json(args.output_dir / "run.json", run)
    routes = ([("health", "/health"), ("props", "/props"), ("models", "/v1/models")]
              if args.profile == "pinned-llama" else
              [("server-info", "/get_server_info"), ("model-info", "/get_model_info"), ("models", "/v1/models")])
    for name, route in routes:
        transport.exchange(args.output_dir / name, route)
    if args.profile == "pinned-llama":
        payload = build_payload(args, pages, args.output_dir, False)
        _, raw = transport.exchange(args.output_dir / "apply-template", "/apply-template", payload)
        try:
            prompt = json.loads(raw)["prompt"]
            run["template_observations"] = template_observations(prompt, len(pages))
            (args.output_dir / "applied-prompt.txt").write_bytes(prompt.encode())
            transport.exchange(args.output_dir / "tokenize-prompt", "/tokenize",
                               {"content": prompt, "add_special": True, "parse_special": True, "with_pieces": True})
        except (ValueError, KeyError, TypeError):
            run["template_observations"] = {"error": "no_valid_applied_prompt"}
        for index, token in enumerate(MARKERS):
            transport.exchange(args.output_dir / f"tokenize-marker-{index}", "/tokenize",
                               {"content": token, "add_special": False, "parse_special": True, "with_pieces": True})
    if args.capture_metrics:
        transport.exchange(args.output_dir / "metrics-before", "/metrics")
    cases = [("document", False)]
    if args.context_overflow:
        cases.append(("context-overflow", True))
        run["overflow"] = {"words": args.overflow_words, "max_tokens": args.overflow_max_tokens,
                           "status": "attempt only; inspect real prompt counts/error for proof of overflow"}
    for case, overflow in cases:
        outputs = {}
        for streaming in (False, True):
            name = case + ("-stream" if streaming else "-nonstream")
            body = build_payload(args, pages, args.output_dir, streaming, processor, overflow)
            completion = Completion()
            meta, _ = transport.exchange(args.output_dir / name, "/v1/chat/completions", body, completion, streaming)
            summary = completion.summary(len(pages), streaming)
            summary["elapsed_seconds"] = meta["elapsed_seconds"]
            usage = summary["usage"]
            count = usage.get("completion_tokens") if isinstance(usage, dict) else None
            summary["completion_tokens_per_wall_second"] = (count / meta["elapsed_seconds"]
                                                           if isinstance(count, (int, float)) else None)
            (args.output_dir / name / "model-output.txt").write_bytes(completion.text.encode())
            outputs[streaming] = completion.text
            write_json(args.output_dir / name / "summary.json", summary)
            run["results"][name] = summary
            write_json(args.output_dir / "run.json", run)
        run.setdefault("stream_nonstream_comparison", {})[case] = {
            "assembled_output_equal": outputs[False] == outputs[True],
            "nonstream_sha256": sha(outputs[False].encode()),
            "stream_sha256": sha(outputs[True].encode()),
            "note": "Equality is an observation, not a guarantee of deterministic OCR across requests."}
    if args.capture_metrics:
        transport.exchange(args.output_dir / "metrics-after", "/metrics")
    run["stage0_acceptance"] = "manual protocol/identity/semantic review still required"
    write_json(args.output_dir / "run.json", run)
    print(json.dumps({"output_dir": str(args.output_dir), "results": {
        name: {key: value[key] for key in ("page_markers", "finish_reason", "errors")}
        for name, value in run["results"].items()}}))
    return 0 if all(v["transport_and_page_count_ok"] for v in run["results"].values()) else 1


def synthetic_response(text, streaming):
    usage = {"prompt_tokens": 123, "completion_tokens": 45, "total_tokens": 168}
    if not streaming:
        return json_bytes({"id": "SYNTHETIC-NOT-INFERENCE", "model": "synthetic-fixture",
                           "choices": [{"index": 0, "message": {"role": "assistant", "content": text},
                                        "finish_reason": "stop"}], "usage": usage})
    events = [b": SYNTHETIC TRANSPORT, NOT INFERENCE\r\n\r\n"]
    # Split PAGE itself across events; later feed splits UTF-8 across HTTP chunks.
    pieces = [text[:3], text[3:7], text[7:]]
    for piece in pieces:
        events.append(b"data:" + json.dumps({"choices": [{"index": 0, "delta": {"content": piece},
                                                          "finish_reason": None}]}, ensure_ascii=False).encode() + b"\r\n\r\n")
    events.append(b'data: {"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}\n\n')
    events.append(b"data: " + json.dumps({"choices": [], "usage": usage}).encode() + b"\n\n")
    events.append(b"data: [DONE]\n\n")
    return b"".join(events)


def generate_fixtures(args):
    prepare_output(args.output_dir, allowed=("README.md",))
    generate_pages(args.output_dir)
    # Parser/transport exercise only: deliberately no claim of model grammar or quality.
    text = "<PAGE><BLOCK>text: SYNTHETIC α / 文\n<FORK><LEVEL0><MERGE>\n<PAGE>table: SYNTHETIC\n<PAGE>"
    (args.output_dir / "synthetic-model-output.txt").write_bytes(text.encode())
    (args.output_dir / "synthetic-nonstream.json").write_bytes(synthetic_response(text, False))
    (args.output_dir / "synthetic-stream.sse").write_bytes(synthetic_response(text, True))
    write_json(args.output_dir / "synthetic-provenance.json", {
        "evidence_kind": "SYNTHETIC-NOT-INFERENCE", "generator": "scripts/ocr2_probe.py fixtures",
        "model_execution": False, "expected_page_markers": 3,
        "warning": "Transport/parser stimulus only, not a captured model response or semantic OCR reference.",
        "pins_expected_not_attested": PINS})
    print("Generated explicitly synthetic fixtures:", args.output_dir)
    return 0


class ProbeTests(unittest.TestCase):
    def test_fixture_transport(self):
        expected = (FIXTURES / "synthetic-model-output.txt").read_text(encoding="utf-8")
        raw = (FIXTURES / "synthetic-stream.sse").read_bytes()
        for size in (1, 2, 3, 7, 4096):
            value = Completion()
            for start in range(0, len(raw), size):
                value.feed(raw[start:start + size])
            value.end()
            self.assertEqual(value.text, expected)
            self.assertTrue(value.summary(3, True)["transport_and_page_count_ok"])
            self.assertEqual(value.summary(3, True)["page_segments"][-1], "")
        value = Completion()
        value.event(json.loads((FIXTURES / "synthetic-nonstream.json").read_bytes()), False, 1)
        self.assertEqual(value.text, expected)
        self.assertTrue(value.summary(3, False)["transport_and_page_count_ok"])

    def test_incomplete_and_errors(self):
        raw = synthetic_response("<PAGE><PAGE><PAGE>", True)
        for payload, error in ((raw.replace(b"data: [DONE]\n\n", b""), "missing_done"),
                               (raw.replace(b'"stop"', b'"length"'), "length"),
                               (b'data:{"error":{"message":"bad"}}\n\ndata:[DONE]\n\n', "provider_error"),
                               (b"data:{broken}\n\n", "invalid_sse_json_or_utf8"),
                               (raw[:-3], "unterminated_sse_event")):
            value = Completion()
            value.feed(payload)
            value.end()
            self.assertIn(error, value.summary(3, True)["errors"])
            self.assertFalse(value.summary(3, True)["transport_and_page_count_ok"])
        value = Completion()
        value.feed(b'data: {"choices":\n' + b'data: []}\n\n')
        self.assertEqual(value.events, 1)  # SSE multiline data, joined with newline

    def test_images_payload_and_template(self):
        def pixels(data):
            offset, compressed = 8, b""
            while offset < len(data):
                size = struct.unpack(">I", data[offset:offset + 4])[0]
                kind = data[offset + 4:offset + 8]
                part = data[offset + 8:offset + 8 + size]
                crc = struct.unpack(">I", data[offset + 8 + size:offset + 12 + size])[0]
                self.assertEqual(crc, zlib.crc32(kind + part))
                if kind == b"IDAT":
                    compressed += part
                offset += size + 12
            return zlib.decompress(compressed)

        with tempfile.TemporaryDirectory() as directory:
            out = Path(directory)
            manifest = generate_pages(out)
            saved = json.loads((FIXTURES / "manifest.json").read_bytes())
            self.assertEqual(manifest["source_first"], 5)
            for p in manifest["pages"]:
                data = (out / p["file"]).read_bytes()
                reference = (FIXTURES / p["file"]).read_bytes()
                record = saved["pages"][p["request_index"]]
                self.assertEqual(sha(reference), record["sha256"])
                self.assertEqual(len(reference), record["bytes"])
                self.assertEqual(pixels(data), pixels(reference))
                self.assertEqual(struct.unpack(">II", data[16:24]), (p["width"], p["height"]))
                if p["blank"]:
                    self.assertEqual(pixels(data), (b"\0" + b"\xff" * p["width"]) * p["height"])
                self.assertEqual({k: v for k, v in p.items() if k not in ("sha256", "bytes")},
                                 {k: v for k, v in record.items() if k not in ("sha256", "bytes")})
            args = parser().parse_args(["run", "--endpoint", "http://localhost:1", "--model", "fixture",
                                       "--profile", "pinned-llama", "--output-dir", directory])
            body = build_payload(args, manifest["pages"], out, False)
            stream = build_payload(args, manifest["pages"], out, True)
            stream.pop("stream_options")
            stream["stream"] = False
            self.assertEqual(stream, body)
            content = body["messages"][0]["content"]
            self.assertEqual(content[-1]["text"], INSTRUCTION)
            self.assertNotIn("<PAGE>", content[-1]["text"])
            self.assertNotIn("skip_special_tokens", body)
            for index, p in enumerate(manifest["pages"]):
                self.assertEqual(base64.b64decode(content[index]["image_url"]["url"].split(",")[1]),
                                 (out / p["file"]).read_bytes())
            args.profile = "sglang-ocr2"
            args.vision = "base"
            with self.assertRaises(ValueError):
                build_payload(args, manifest["pages"], out, True)
            body = build_payload(args, manifest["pages"], out, False, "SYNTHETIC-OPAQUE-NOT-SERIALIZATION")
            self.assertEqual(body["messages"][0]["content"][-1]["text"], "<PAGE><image>" * 3 + INSTRUCTION)
            self.assertFalse(body["images_config"]["crop_mode"])
            self.assertNotIn("preserved_tokens", body)
            self.assertEqual(body["custom_params"]["window_size"], 1024)
            prompt = "<PAGE><__media_abc__>" * 3 + INSTRUCTION
            self.assertTrue(template_observations(prompt, 3)["exact_prefix_then_instruction"])
            self.assertFalse(template_observations(prompt.replace("<PAGE>", "<PAGE><PAGE>"), 3)["exact_prefix_then_instruction"])

    def test_http_capture(self):
        seen = []
        text = "<PAGE>α<PAGE>文<PAGE>"

        class Handler(http.server.BaseHTTPRequestHandler):
            def do_POST(self):
                payload = self.rfile.read(int(self.headers["Content-Length"]))
                seen.append(payload)
                decoded = json.loads(payload)
                body = synthetic_response(text, decoded["stream"])
                self.send_response(200)
                self.send_header("Content-Length", str(len(body) + int(decoded.get("broken_length", False))))
                self.send_header("Content-Type", "text/event-stream" if decoded["stream"] else "application/json")
                self.end_headers()
                for byte in body:
                    self.wfile.write(bytes([byte]))
                self.wfile.flush()

            def log_message(self, *args):
                pass

        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            with tempfile.TemporaryDirectory() as directory:
                args = parser().parse_args(["run", "--endpoint", f"http://127.0.0.1:{server.server_port}/v1",
                                           "--model", "synthetic", "--profile", "pinned-llama", "--output-dir", directory])
                transport = Transport(args)
                for streaming in (False, True):
                    out = Path(directory) / str(streaming)
                    completion = Completion()
                    payload = {"stream": streaming}
                    meta, raw = transport.exchange(out, "/v1/chat/completions", payload, completion, streaming)
                    self.assertEqual(raw, synthetic_response(text, streaming))
                    self.assertEqual(seen[-1], (out / "request.json").read_bytes())
                    self.assertEqual(completion.text, text)
                    self.assertEqual(meta["http_status"], 200)
                    self.assertTrue(completion.summary(3, streaming)["transport_and_page_count_ok"])
                completion = Completion()
                meta, raw = transport.exchange(Path(directory) / "broken", "/v1/chat/completions",
                                               {"stream": False, "broken_length": True}, completion, False)
                self.assertEqual(raw, synthetic_response(text, False))
                self.assertEqual(meta["capture_error"], "content_length_mismatch")
                self.assertFalse(completion.summary(3, False)["transport_and_page_count_ok"])
        finally:
            server.shutdown()
            server.server_close()
            thread.join()

    def test_run_probe_and_auth(self):
        seen = []
        secret = "SYNTHETIC_TEST_KEY_NOT_A_CREDENTIAL"

        class Handler(http.server.BaseHTTPRequestHandler):
            def send(self, body, streaming=False):
                self.send_response(200)
                self.send_header("Content-Type", "text/event-stream" if streaming else "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.send_header("Set-Cookie", "SYNTHETIC_COOKIE_MUST_NOT_BE_CAPTURED")
                self.end_headers()
                self.wfile.write(body)

            def do_GET(self):
                self.send(json_bytes({"SYNTHETIC": "NOT A REAL SERVER VERSION"}))

            def do_POST(self):
                payload = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                seen.append((self.path, payload, self.headers.get("Authorization")))
                if self.path == "/apply-template":
                    self.send(json_bytes({"prompt": "<PAGE><__media_test__>" * 3 + INSTRUCTION}))
                elif self.path == "/tokenize":
                    self.send(json_bytes({"tokens": [{"id": 0, "piece": "SYNTHETIC"}]}))
                else:
                    self.send(synthetic_response("<PAGE>α<PAGE>文<PAGE>", payload["stream"]), payload["stream"])

            def log_message(self, *args):
                pass

        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            with tempfile.TemporaryDirectory() as directory, mock.patch.dict(os.environ, {"OCR2_PROBE_TEST_KEY": secret}):
                out = Path(directory) / "capture"
                args = parser().parse_args(["run", "--endpoint", f"http://127.0.0.1:{server.server_port}",
                                           "--model", "synthetic", "--profile", "pinned-llama",
                                           "--api-key-env", "OCR2_PROBE_TEST_KEY", "--output-dir", str(out)])
                with contextlib.redirect_stdout(io.StringIO()):
                    self.assertEqual(run_probe(args), 0)
                record = json.loads((out / "run.json").read_bytes())
                self.assertEqual(record["source_pages"], [5, 6, 7])
                self.assertTrue(record["template_observations"]["exact_prefix_then_instruction"])
                self.assertEqual(set(record["results"]), {"document-stream", "document-nonstream"})
                self.assertTrue(all(auth == "Bearer " + secret for _, _, auth in seen))
                for path in out.rglob("*"):
                    if path.is_file():
                        data = path.read_bytes()
                        self.assertNotIn(secret.encode(), data)
                        self.assertNotIn(b"SYNTHETIC_COOKIE_MUST_NOT_BE_CAPTURED", data)
                requests = [payload for path, payload, _ in seen if path == "/v1/chat/completions"]
                self.assertEqual(len(requests), 2)  # no overflow requests without explicit opt-in
                with self.assertRaises(ValueError):
                    run_probe(args)  # capture directory must not be silently overwritten
                seen.clear()
                opaque = Path(directory) / "processor.txt"
                # Deliberately invalid as real serialization; accepted only by this stub.
                opaque.write_bytes(b"SYNTHETIC-OPAQUE-INPUT\r\nNOT-A-REAL-PROCESSOR")
                args.output_dir = Path(directory) / "sglang-capture"
                args.profile, args.vision = "sglang-ocr2", "base"
                args.processor_file, args.processor_revision = opaque, "SYNTHETIC-NOT-A-WHEEL"
                args.context_overflow, args.overflow_words = True, 8
                with contextlib.redirect_stdout(io.StringIO()):
                    self.assertEqual(run_probe(args), 0)
                requests = [payload for path, payload, _ in seen if path == "/v1/chat/completions"]
                self.assertEqual(len(requests), 4)
                for payload in requests:
                    self.assertEqual(payload["custom_logit_processor"], opaque.read_bytes().decode())
                    self.assertFalse(payload["skip_special_tokens"])
                    self.assertNotIn("preserved_tokens", payload)
                self.assertEqual(requests[-1]["max_tokens"], 32)
                self.assertTrue(requests[-1]["messages"][0]["content"][-1]["text"].endswith("overflow " * 8))
                record = json.loads((args.output_dir / "run.json").read_bytes())
                self.assertEqual(record["processor"]["sha256"], sha(opaque.read_bytes()))
                self.assertIn("attempt only", record["overflow"]["status"])
        finally:
            server.shutdown()
            server.server_close()
            thread.join()


def positive(value):
    number = int(value)
    if number <= 0:
        raise argparse.ArgumentTypeError("must be positive")
    return number


def parser():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = ap.add_subparsers(dest="command", required=True)
    fixtures = commands.add_parser("fixtures", help="generate 3 PNGs and explicitly synthetic transport fixtures offline")
    fixtures.add_argument("--output-dir", type=Path, required=True)
    commands.add_parser("self-test", help="offline fixtures + stdlib loopback HTTP tests; no model/Internet required")
    run = commands.add_parser("run", help="direct stream and nonstream inference on an existing server")
    run.add_argument("--endpoint", required=True, help="server root or /v1 base URL; no credentials/query in URL")
    run.add_argument("--model", required=True, help="served model name, not necessarily HF repo name")
    run.add_argument("--profile", choices=("pinned-llama", "sglang-ocr2"), required=True)
    run.add_argument("--output-dir", type=Path, required=True, help="new/empty capture directory")
    run.add_argument("--api-key-env", default="OCR2_API_KEY", help="optional key ENV name; value/Authorization never logged")
    run.add_argument("--pages", type=int, choices=(1, 2, 3), default=3)
    run.add_argument("--source-first", type=positive, default=5, help="source range metadata, not a prompt page number")
    run.add_argument("--max-tokens", type=positive, default=1024, help="global output budget per request")
    run.add_argument("--timeout", type=positive, default=120, help="per-exchange seconds (socket timeout and elapsed checks)")
    run.add_argument("--max-response-bytes", type=positive, default=16 * 1024 * 1024)
    run.add_argument("--vision", choices=("server", "base", "gundam"), default="server",
                     help="SGLang needs explicit base/gundam; llama uses server startup config")
    run.add_argument("--llama-token-policy", choices=("preserved", "startup-special", "none"), default="preserved",
                     help="preserved=PAGE/BLOCK/FORK request field; startup-special requires server --special; none=control")
    run.add_argument("--llama-bin", type=Path, help="optional existing executable: hash and --version only")
    run.add_argument("--model-file", type=Path, help="optional local GGUF identity (reads entire file for SHA256)")
    run.add_argument("--mmproj-file", type=Path)
    run.add_argument("--provenance-file", type=Path, help="credential-free JSON with server flags, revisions, wheel/version, hardware")
    run.add_argument("--processor-file", type=Path, help="raw opaque SGLang to_str() text from matching serving wheel; never deserialized")
    run.add_argument("--processor-revision", help="wheel/build identity that generated the opaque file")
    run.add_argument("--max-page-tokens", type=positive, default=20000, help="SGLang processor page guard")
    run.add_argument("--context-size", type=positive, default=32768, help="operator-claimed context, NOT a server configuration change")
    run.add_argument("--capture-metrics", action="store_true", help="capture optional /metrics before and after inference")
    run.add_argument("--context-overflow", action="store_true", help="OPT-IN extra pair of requests with a long input; potentially costly prefill")
    run.add_argument("--overflow-words", type=positive, default=40000, help="count of filler words, NOT a measured token count (cap 100000)")
    run.add_argument("--overflow-max-tokens", type=positive, default=32)
    return ap


def main():
    ap = parser()
    args = ap.parse_args()
    if args.command == "self-test":
        suite = unittest.defaultTestLoader.loadTestsFromTestCase(ProbeTests)
        return 0 if unittest.TextTestRunner(verbosity=2).run(suite).wasSuccessful() else 1
    if args.command == "run":
        if args.profile == "sglang-ocr2" and args.vision == "server":
            ap.error("sglang-ocr2 requires explicit --vision base or --vision gundam")
        if args.profile == "pinned-llama" and args.vision != "server":
            ap.error("pinned-llama requires --vision server; record load-time vision flags in provenance")
        if args.overflow_words > 100000:
            ap.error("--overflow-words is capped at 100000")
    try:
        return generate_fixtures(args) if args.command == "fixtures" else run_probe(args)
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        # The type is enough for CLI failure; never echo secrets/opaque input/URLs.
        print(f"probe failed: {type(error).__name__}; check arguments, file paths, and output directory", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
