import assert from "node:assert/strict";
import { test } from "node:test";
import { readFile } from "node:fs/promises";

const en = JSON.parse(await readFile(new URL("../src/locales/en.json", import.meta.url), "utf8"));
class Element {
  children = [];
  listeners = new Map();
  attributes = new Map();
  textContent = "";
  className = "";
  classList = { add: (name) => { this.className += " " + name; } };
  constructor(tag = "div") { this.tagName = tag; }
  appendChild(child) { this.children.push(child); }
  append(...children) { this.children.push(...children); }
  replaceChildren(...children) { this.children = children; }
  setAttribute(key, value) { this.attributes.set(key, value); }
  addEventListener(name, handler) { this.listeners.set(name, handler); }
  set innerHTML(_) { throw new Error("Diagnostic UI must use textContent"); }
}
const controls = new Map();
globalThis.window = { unlocrI18n: { t: (key, params = {}) =>
  (en[key] || key).replace(/\{(\w+)\}/g, (_, name) => params[name] ?? `{${name}}`) } };
globalThis.document = {
  createElement: (tag) => new Element(tag),
  getElementById: (id) => controls.get(id) || null,
};
const { renderOcrArtifacts } = await import("../src/ocr_artifacts.js");
const descendants = (el) => el.children.flatMap((child) => [child, ...descendants(child)]);
const byClass = (el, name) => descendants(el).find((node) => node.className.split(" ").includes(name));
const warnings = Array.from({ length: 800 }, (_, i) =>
  `Page ${i + 1} [missing_glyph]: Unsupported 字${i} <script>text only</script>`);

test("PDF artifacts use backend-authorized open, with safe text and result labels", async () => {
  const calls = [];
  window.__TAURI__ = { core: { invoke: async (...args) => calls.push(args) } };
  const container = new Element();
  renderOcrArtifacts(container, [
    { kind: "primary", path: "/output.md" },
    { kind: "layout_pdf", path: "/output.ocr.pdf" },
  ], ["<script>warning is text</script>"], "/input.pdf");
  assert.equal(container.attributes.get("role"), "region");
  assert.equal(container.attributes.get("aria-label"), "OCR results");
  assert.equal(byClass(container, "ocr-artifacts__title").textContent, "OCR results");
  assert.equal(byClass(container, "ocr-artifacts__source").textContent, "/input.pdf");
  const buttons = descendants(container).filter((node) => node.tagName === "button");
  assert.equal(buttons.length, 1);
  const button = buttons[0];
  assert.equal(button.title, "/output.ocr.pdf");
  let stopped = false;
  await button.listeners.get("click")({ stopPropagation() { stopped = true; } });
  assert.equal(stopped, true);
  assert.deepEqual(calls, [["open_job_artifact", { path: "/output.ocr.pdf" }]]);
  const message = byClass(container, "ocr-artifacts__messages");
  assert.equal(message.textContent, "<script>warning is text</script>");
  assert.equal(message.children.length, 0);
});

test("large warning lists group compactly with counts and preserve every diagnostic", () => {
  const container = new Element();
  renderOcrArtifacts(container, [], [...warnings, "font_fallback: fallback used", "PDF save failed: denied"]);
  const details = byClass(container, "ocr-artifacts__diagnostics");
  assert.equal(details.tagName, "details");
  assert.equal(details.open, undefined); // native disclosure starts closed
  assert.equal(details.children[0].tagName, "summary");
  assert.match(details.children[0].textContent, /Layout PDF warnings \(802\)/);
  const scroll = byClass(container, "ocr-artifacts__scroll");
  assert.equal(scroll.tabIndex, 0);
  assert.equal(scroll.attributes.get("aria-label"), "Layout PDF diagnostic details");
  assert.equal(scroll.children.length, 3);
  assert.match(scroll.children[0].children[0].textContent, /Missing font glyphs \(missing_glyph\): 800/);
  assert.equal(scroll.children[0].children[1].textContent, warnings.join("\n\n"));
  assert.ok(descendants(container).length < 20, "repeated warnings should not produce hundreds of nodes");
  renderOcrArtifacts(container);
  assert.equal(container.hidden, true);
  assert.equal(container.children.length, 0);
});

test("repeated open failures reuse a bounded status node and retain results", async () => {
  let fail = true;
  window.__TAURI__ = { core: { invoke: async () => { if (fail) throw new Error("Unauthorized PDF"); } } };
  const container = new Element();
  renderOcrArtifacts(container, [{ kind: "layout_pdf", path: "/changed.pdf" }], warnings);
  const button = descendants(container).find((node) => node.tagName === "button");
  const count = descendants(container).length;
  for (let i = 0; i < 50; i++) await button.listeners.get("click")({ stopPropagation() {} });
  const error = byClass(container, "ocr-artifacts__error");
  assert.equal(error.attributes.get("role"), "status");
  assert.match(error.textContent, /Unauthorized PDF/);
  assert.equal(error.hidden, false);
  assert.equal(descendants(container).length, count);
  assert.equal(button.disabled, false);
  fail = false;
  await button.listeners.get("click")({ stopPropagation() {} });
  assert.equal(error.hidden, true);
});

test("one completion notification summarizes all warnings for a run", async () => {
  const { runOcrOnPath } = await import("../src/run_ocr.js");
  const calls = [];
  const panel = new Element();
  controls.set("ocrArtifacts", panel);
  window.__TAURI__ = { core: { invoke: async (command, payload) => {
    calls.push([command, payload]);
    if (command === "run_ocr") return { paths: [], combined: "OCR text", warnings };
    if (command === "list_notifications") return [];
    if (command === "add_notification") return;
    throw new Error(`Unexpected command: ${command}`);
  } } };
  assert.equal(await runOcrOnPath("/input.png", null, null, { value: [] }), true);
  const notifications = calls.filter(([command]) => command === "add_notification");
  assert.equal(notifications.length, 1);
  assert.match(notifications[0][1].body, /800 layout PDF warnings/);
  assert.match(notifications[0][1].body, /Review/);
  assert.ok(notifications[0][1].body.length < 150);
  controls.clear();
});

test("Review placement and history wrapper share bounded wrapping diagnostic styles", async () => {
  const html = await readFile(new URL("../src/index.html", import.meta.url), "utf8");
  const css = await readFile(new URL("../src/styles.css", import.meta.url), "utf8");
  const review = html.slice(html.indexOf('data-view="review"'), html.indexOf("<!-- Standalone PDF"));
  assert.match(review, /id="ocrArtifacts"[^>]*class="ocr-artifacts"[^>]*aria-label="OCR results"/);
  assert.equal((html.match(/id="ocrArtifacts"/g) || []).length, 1);
  const rules = (selector) => css.match(new RegExp(`\\.${selector} \\{([^}]+)\\}`))[1];
  assert.match(rules("ocr-artifacts"), /min-width: 0/);
  assert.match(rules("ocr-artifacts"), /max-width: 100%/);
  assert.match(rules("ocr-artifacts"), /max-height:/);
  assert.match(rules("ocr-artifacts__scroll"), /max-height: 14rem/);
  assert.match(rules("ocr-artifacts__scroll"), /overflow: auto/);
  assert.match(rules("ocr-artifacts__messages"), /white-space: pre-wrap/);
  assert.match(rules("ocr-artifacts__messages"), /overflow-wrap: anywhere/);
  const { openRunInfo } = await import("../src/job_card.js");
  const body = new Element();
  // The dialog metadata clears its trusted, empty HTML before rebuilding rows.
  Object.defineProperty(body, "innerHTML", { set() { this.replaceChildren(); } });
  controls.set("runInfoBody", body);
  controls.set("runInfoDialog", { showModal() {} });
  openRunInfo({ inputPath: "/history.pdf", warnings });
  const wrapper = byClass(body, "ocr-artifacts--history");
  assert.ok(wrapper);
  assert.match(wrapper.className, /ocr-artifacts/);
  assert.equal(wrapper.attributes.get("aria-label"), "OCR results");
  assert.equal(byClass(wrapper, "ocr-artifacts__messages").textContent, warnings.join("\n\n"));
  controls.clear();
});
