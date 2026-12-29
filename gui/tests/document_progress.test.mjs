import assert from "node:assert/strict";
import { test } from "node:test";
import { readFile } from "node:fs/promises";
const en = JSON.parse(await readFile(new URL("../src/locales/en.json", import.meta.url), "utf8"));
globalThis.window = { unlocrI18n: { t: (key, params = {}) =>
  (en[key] || key).replace(/\{(\w+)\}/g, (_, k) => params[k] ?? `{${k}}`) } };
const { subscribeOcrEvents } = await import("../src/ocr-events.js");
const { incompleteRetryRange } = await import("../src/document_progress.js");

test("new static controls have translated labels and locale keys remain sorted", async () => {
  assert.deepEqual(Object.keys(en), Object.keys(en).sort());
  const html = await readFile(new URL("../src/index.html", import.meta.url), "utf8");
  for (const match of html.matchAll(/data-i18n(?:-ph|-aria)?="([^"]+)"/g)) {
    assert.ok(en[match[1]], `missing locale key: ${match[1]}`);
  }
});

test("document progress separates source pages and completed counts; incomplete is distinct from done", async () => {
  const handlers = new Map();
  let attached = 0;
  window.__TAURI__ = { core: { invoke() {} }, event: { async listen(name, fn) {
    await new Promise((resolve) => setImmediate(resolve));
    handlers.set(name, fn); attached++;
    return () => handlers.delete(name);
  } } };
  const statuses = [], plans = [], rendered = [];
  const ui = { setStatus: (text) => statuses.push(text), setPlan: (text) => plans.push(text),
    appendNote() {}, showProgress() {}, clearPartial() {}, renderMarkdown: (text) => rendered.push(text) };
  const unlisten = await subscribeOcrEvents(ui);
  assert.equal(attached, unlisten.length);
  const send = (name, payload) => handlers.get(name)({ payload });
  send("ocr://plan", { requested: "auto", effective: "pages", reason: "unverified", profile: "pinned_llama",
    context_limit: 32768, windows: [{ source_pages: [5], estimated_input_tokens: 5000, max_output_tokens: 8000 }] });
  assert.match(plans[0], /auto → actual pages/);
  assert.match(plans[0], /source pages 5/);
  send("ocr://page", { page: 5, total: 11 });
  assert.match(statuses.at(-1), /source page 5 · completed 0\/11/);
  send("ocr://page-completed", { sourcePage: 5, completed: 1, total: 11 });
  assert.match(statuses.at(-1), /Completed 1\/11 selected pages · source page 5/);
  send("ocr://page", { page: 6, total: 11 });
  assert.match(statuses.at(-1), /completed 1\/11/);
  send("ocr://plan", { requested: "windowed", effective: "windowed", reason: "actual payload split", profile: "pinned_llama",
    context_limit: 32768, windows: [{ source_pages: [5], estimated_input_tokens: 5000, max_output_tokens: 8000 },
      { source_pages: [6], estimated_input_tokens: 5000, max_output_tokens: 8000 }] });
  send("ocr://window-started", { index: 1, total: 2, sourcePages: [6] });
  assert.match(statuses.at(-1), /1 pages completed/, "replanning must not reset completed pages");
  send("ocr://incomplete-warning", { reason: "length" });
  assert.deepEqual(rendered, [], "generation warning is not a persisted terminal result");
  send("ocr://incomplete", { markdown: "partial", reason: "length", completed: 1, total: 11 });
  assert.deepEqual(rendered, ["partial"]);
  assert.match(statuses.at(-1), /Incomplete — 1\/11/);
  assert.ok(!statuses.includes("done"));
  unlisten.forEach((fn) => fn());
  assert.equal(handlers.size, 0);
});

test("retry selects the first incomplete independent window, not a page ordinal or prior KV session", () => {
  const config = { completeness: "incomplete", plan: { effective: "windowed", windows: [
    { source_pages: [5, 6] }, { source_pages: [7, 8] }, { source_pages: [9, 10] },
  ] }, requests: [{ windowIndex: 0, complete: true }, { windowIndex: 1, complete: false }] };
  assert.deepEqual(incompleteRetryRange(config), { first: 7, last: 8, mode: "windowed" });
  assert.equal(incompleteRetryRange({ ...config, completeness: "complete" }), null);
  assert.equal(incompleteRetryRange(null), null);
  for (const provenance of [
    { source: { ordered_images: true } },
    { inputKind: "ordered-images" },
    { orderedImages: ["/page-2.png", "/page-1.png"] },
    { imageDocument: ["/page-2.png", "/page-1.png"] },
  ]) {
    assert.equal(incompleteRetryRange({ ...config, ...provenance }), null);
  }
  assert.deepEqual(incompleteRetryRange({ ...config, source: { ordered_images: false } }),
    { first: 7, last: 8, mode: "windowed" });
});
