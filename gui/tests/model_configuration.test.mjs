// No browser/npm dependencies. Run with Node >=22: node --test gui/tests/*.test.mjs
import assert from "node:assert/strict";
import { test } from "node:test";

class Control {
  constructor(id, value = "") {
    Object.assign(this, { id, value, dataset: {}, checked: false, hidden: false, listeners: new Map() });
  }
  addEventListener(type, fn) {
    this.listeners.set(type, [...(this.listeners.get(type) || []), fn]);
  }
  async fire(type = "change") {
    await Promise.all((this.listeners.get(type) || []).map((fn) => fn({ currentTarget: this, target: this })));
  }
  closest() { return null; }
  showModal() {}
}
const controls = new Map();
globalThis.window = {};
globalThis.document = {
  getElementById: (id) => controls.get(id) || null,
  documentElement: { style: {} },
  addEventListener() {},
};
globalThis.localStorage = { getItem: () => null, setItem() {} };

const options = await import("../src/options.js");
const settings = await import("../src/settings.js");
const { wireQuickSettingsPopup } = await import("../src/quick_settings.js");
const { runOcrOnPath, runOcrOnImages } = await import("../src/run_ocr.js");
const { wireModelBar } = await import("../src/model.js");
const add = (id, value) => { const el = new Control(id, value); controls.set(id, el); return el; };
const el = (id) => controls.get(id);
const settle = () => new Promise((resolve) => setImmediate(resolve));

function setup() {
  controls.clear();
  for (const [id, value] of Object.entries({
    enginePreset: "llamacpp", optQuant: "Q8_0", optDpi: "144", optMaxTokens: "8000",
    optPrompt: "local prompt", optVisionMode: "base", optImageMaxTokens: "",
    optRepetitionProfile: "manual", optRepeatPenalty: "1.1", optDryMultiplier: "0",
    optDryBase: "", optDryAllowedLength: "", optDryPenaltyLastN: "",
    optChatTemplate: "", optTemperature: "0.2", optResultFormat: "markdown",
    optPagesMode: "all", optOutputMode: "single", remoteUrl: "https://remote.example/v1",
    optProcessingMode: "auto", optPagesPerRequest: "", optMaxOutputTokens: "",
    remoteProfile: "generic_open_ai", sglangProcessor: "", sglangRevision: "", sglangMaxPageTokens: "",
    remoteModel: "served-alias", remoteKey: "••••••••", setLlamaBin: "",
    setMode: "local", setQuant: "Q8_0", setDpi: "144", setMaxTokens: "8000", setPrompt: "local prompt",
    setRemoteUrl: "https://remote.example/v1", setRemoteModel: "served-alias", setRemoteKey: "••••••••",
    setIdleMinutes: "15", modelFilePath: "", mmprojFilePath: "",
  })) add(id, value);
  ["optKeepImages", "optAntiLoop", "settingsSave", "effectiveVals", "pendingModelChanges"].forEach((id) => add(id));
  add("optSaveLayoutPdf").type = "checkbox";
  add("optSaveDocument").type = "checkbox";
  add("sglangCropMode").type = "checkbox";
  let saved = settings.mergeSettingsPatch({ mode: "local", defaultQuant: "Q8_0", defaultDpi: 144,
    defaultMaxTokens: 8000, defaultPrompt: "local prompt", temperature: 0.2, visionMode: "base",
    repetitionProfile: "manual", repeatPenalty: 1.1, dryMultiplier: 0, remoteApiKey: "••••••••",
    remoteBaseUrl: "https://remote.example/v1", remoteModel: "served-alias",
    remoteConfig: { defaultMaxTokens: 2000, defaultPrompt: "remote prompt", temperature: null },
  }, {});
  const calls = [];
  const bridge = { core: { async invoke(command, payload) {
    calls.push([command, payload]);
    if (command === "get_settings") return structuredClone(saved);
    if (command === "save_settings") { saved = structuredClone(payload.newSettings); return; }
    if (command === "run_ocr") return { paths: ["/tmp/result.md"], combined: "unused" };
    if (command === "read_text_file") return "\n<PAGE><BLOCK>text<FORK>raw & text\n";
    if (command === "add_notification") return;
    throw new Error(`unexpected command ${command}`);
  } } };
  window.__TAURI__ = bridge;
  options.acceptModelStatus({ loaded: false });
  return { bridge, calls, saved: () => saved };
}

test("Workspace switches preserve profiles; narrow edits cannot overwrite other defaults", async () => {
  const ctx = setup();
  settings.wireAutoSaveEngineOptions();
  el("optMaxTokens").value = "9000";
  await el("optMaxTokens").fire();
  assert.equal(ctx.saved().localConfig.defaultMaxTokens, 9000);
  assert.equal(el("setMaxTokens").value, 9000);
  el("enginePreset").value = "custom";
  await el("enginePreset").fire();
  assert.equal(el("optMaxTokens").value, 2000);
  assert.equal(el("optPrompt").value, "remote prompt");
  assert.equal(el("optTemperature").value, "", "null must clear the previous profile's temperature");
  el("optPrompt").value = "edited remote";
  await el("optPrompt").fire();
  el("optMaxTokens").value = "stale uncommitted value";
  el("optDpi").value = "300";
  await el("optDpi").fire();
  assert.equal(ctx.saved().remoteConfig.defaultMaxTokens, 2000);
  assert.equal(ctx.saved().remoteConfig.defaultPrompt, "edited remote");
  el("enginePreset").value = "llamacpp";
  await el("enginePreset").fire();
  assert.equal(el("optMaxTokens").value, 9000);
  assert.equal(el("optPrompt").value, "local prompt");
  assert.equal(el("optTemperature").value, 0.2);
  assert.equal(el("optRepeatPenalty").value, 1.1);
  assert.equal(ctx.saved().defaultDpi, 300);
});

test("document settings survive independent writers and remain independent of output files/format", async () => {
  const ctx = setup();
  settings.wireAutoSaveEngineOptions();
  for (const [id, value] of [["optProcessingMode", "windowed"], ["optPagesPerRequest", "2"], ["optMaxOutputTokens", "18000"]]) {
    el(id).value = value;
    await el(id).fire();
  }
  el("optSaveDocument").checked = true;
  await el("optSaveDocument").fire();
  await settings.patchSettings(ctx.bridge, () => ({ defaultDpi: 200 }), "independent writer");
  assert.equal(ctx.saved().processingMode, "windowed");
  assert.equal(ctx.saved().pagesPerRequest, 2);
  assert.equal(ctx.saved().maxOutputTokens, 18000);
  assert.equal(ctx.saved().saveDocument, true);
  settings.applySettingsToControls(ctx.saved());
  el("optOutputMode").value = "pages";
  el("optResultFormat").value = "raw";
  assert.equal(await runOcrOnPath("/tmp/input.png", null, null, { value: [] }), true);
  const payload = ctx.calls.find(([cmd]) => cmd === "run_ocr")[1];
  assert.equal(payload.processingMode, "windowed");
  assert.equal(payload.pagesPerRequest, 2);
  assert.equal(payload.maxOutputTokens, 18000);
  assert.equal(payload.saveDocument, true);
  assert.equal(payload.outputMode, "pages");
  assert.equal(payload.resultFormat, "raw");
  el("optPagesPerRequest").value = "0";
  assert.equal(options.readRunOptions().pagesPerRequest, 0, "zero must reach the core range guard");
});

test("SGLang profile preserves the opaque processor exactly and requires a reload", async () => {
  const ctx = setup();
  el("enginePreset").value = "custom";
  settings.wireAutoSaveEngineOptions();
  for (const [id, value] of [["remoteProfile", "sglang_ocr2"], ["sglangProcessor", "  opaque\nPython wheel artifact  "], ["sglangRevision", "wheel-rev"], ["sglangMaxPageTokens", "9000"]]) {
    el(id).value = value;
    await el(id).fire();
  }
  const loaded = options.readLoadOptions();
  assert.equal(loaded.remoteProfile, "sglang_ocr2");
  assert.equal(loaded.sglang.custom_logit_processor, "  opaque\nPython wheel artifact  ");
  assert.equal(ctx.saved().remoteConfig.sglangProcessor, loaded.sglang.custom_logit_processor);
  assert.equal(options.hasPendingLoadChanges(loaded, { mode: "remote", baseUrl: loaded.baseUrl, model: loaded.model }), true);
  el("sglangCropMode").checked = true;
  await el("sglangCropMode").fire();
  el("enginePreset").value = "llamacpp";
  await el("enginePreset").fire();
  await settings.patchSettings(ctx.bridge, () => ({ defaultDpi: 300 }), "unrelated local edit");
  el("enginePreset").value = "custom";
  await el("enginePreset").fire();
  assert.deepEqual(options.readLoadOptions().sglang, { ...loaded.sglang, crop_mode: true });
  el("remoteProfile").value = "generic_open_ai";
  assert.equal(options.readLoadOptions().sglang, null);
});

test("legacy settings default to Auto and generic without replacing expert overrides", () => {
  const ctx = setup();
  const legacy = ctx.saved();
  delete legacy.processingMode;
  delete legacy.pagesPerRequest;
  delete legacy.maxOutputTokens;
  delete legacy.remoteProfile;
  delete legacy.saveDocument;
  el("optProcessingMode").value = "document";
  el("remoteProfile").value = "sglang_ocr2";
  el("optSaveDocument").checked = true;
  settings.applySettingsToControls(legacy);
  assert.equal(options.readRunOptions().processingMode, "auto");
  assert.equal(options.readRunOptions().saveDocument, false);
  assert.equal(options.readRunOptions().pagesPerRequest, null);
  assert.equal(options.readRunOptions().maxOutputTokens, null);
  assert.equal(el("remoteProfile").value, "generic_open_ai");
  assert.equal(el("optRepeatPenalty").value, legacy.repeatPenalty);
  assert.equal(el("optRepetitionProfile").value, "manual");
});

test("incomplete saved results preview but never create a success notification", async () => {
  const ctx = setup();
  const invoke = ctx.bridge.core.invoke;
  let stopped = false;
  ctx.bridge.core.invoke = async (command, payload) => command === "run_ocr" ? {
    paths: [], combined: "available text", artifacts: [], warnings: [], stopped,
    effectiveConfig: { completeness: "incomplete", completedPages: 2, expectedPages: 11, stopReason: "length" },
  } : invoke(command, payload);
  const preview = [];
  assert.equal(await runOcrOnPath("/tmp/input.png", null, { clear() {}, render: (text) => preview.push(text) }, { value: [] }), false);
  assert.deepEqual(preview, ["available text"]);
  const notes = ctx.calls.filter(([cmd]) => cmd === "add_notification");
  assert.equal(notes.length, 1);
  assert.equal(notes[0][1].kind, "info");
  stopped = true;
  assert.equal(await runOcrOnPath("/tmp/input.png", null, null, { value: [] }), "stopped");
});

test("queued Workspace saves capture the changed value before a connection switch", async () => {
  const ctx = setup();
  settings.wireAutoSaveEngineOptions();
  el("optMaxTokens").value = "9100";
  const save = el("optMaxTokens").fire();
  el("optMaxTokens").value = "not the edited value";
  el("enginePreset").value = "custom";
  const switchMode = el("enginePreset").fire();
  await Promise.all([save, switchMode]);
  assert.equal(ctx.saved().localConfig.defaultMaxTokens, 9100);
  assert.equal(ctx.saved().remoteConfig.defaultMaxTokens, 2000);
  assert.equal(ctx.saved().mode, "remote");
});

test("layout PDF opt-in defaults off, restores and persists through narrow settings writers", async () => {
  const ctx = setup();
  settings.applySettingsToControls(ctx.saved());
  assert.equal(el("optSaveLayoutPdf").checked, false);
  assert.equal(options.readRunOptions().saveLayoutPdf, false);
  settings.wireAutoSaveEngineOptions();
  el("optSaveLayoutPdf").checked = true;
  await el("optSaveLayoutPdf").fire();
  assert.equal(ctx.saved().saveLayoutPdf, true);
  await settings.patchSettings(ctx.bridge, () => ({ defaultDpi: 200 }), "test independent writer");
  assert.equal(ctx.saved().saveLayoutPdf, true);
  settings.applySettingsToControls(ctx.saved());
  assert.equal(el("optSaveLayoutPdf").checked, true);
  for (const format of ["markdown", "text", "raw"]) {
    el("optResultFormat").value = format;
    for (const mode of ["single", "pages", "both"]) {
      el("optOutputMode").value = mode;
      assert.equal(await runOcrOnPath("/tmp/input.png", null, null, { value: [] }), true);
      const payload = ctx.calls.filter(([cmd]) => cmd === "run_ocr").at(-1)[1];
      assert.equal(payload.saveLayoutPdf, true);
      assert.equal(payload.resultFormat, format);
      assert.equal(payload.outputMode, mode);
    }
  }
  el("optSaveLayoutPdf").checked = false;
  await el("optSaveLayoutPdf").fire();
  assert.equal(ctx.saved().saveLayoutPdf, false);
});

test("Settings mode/save restores the target profile and Workspace mirrors stay current", async () => {
  const ctx = setup();
  await settings.wireSettings();
  settings.wireAutoSaveEngineOptions();
  el("optMaxTokens").value = "9500";
  await el("optMaxTokens").fire();
  el("setMode").value = "remote";
  await el("setMode").fire();
  // Save may be clicked while the asynchronous mode preview is still in flight.
  await el("settingsSave").fire("click");
  assert.equal(ctx.saved().localConfig.defaultMaxTokens, 9500);
  assert.equal(ctx.saved().remoteConfig.defaultMaxTokens, 2000);
  assert.equal(el("optTemperature").value, "");
  assert.equal(el("optMaxTokens").value, 2000);
  assert.equal(el("enginePreset").value, "custom");
  el("setMode").value = "local";
  await el("setMode").fire();
  await el("settingsSave").fire("click");
  assert.equal(el("optMaxTokens").value, 9500);
  assert.equal(el("optTemperature").value, 0.2);
});

test("Quick Settings saves the selected profile and keeps local/remote defaults separate", async () => {
  const ctx = setup();
  settings.wireAutoSaveEngineOptions();
  el("enginePreset").value = "custom";
  await el("enginePreset").fire();
  ["settingsGearBtn", "quickSettingsDialog", "qsSave", "qsQuant", "qsDpi", "qsMaxTokens", "qsPrompt"].forEach((id) => add(id));
  wireQuickSettingsPopup();
  await el("settingsGearBtn").fire("click");
  assert.equal(el("qsMaxTokens").value, 2000);
  el("qsMaxTokens").value = "3000";
  el("qsDpi").value = "200";
  el("qsPrompt").value = "";
  await el("qsSave").fire("click");
  assert.equal(ctx.saved().remoteConfig.defaultMaxTokens, 3000);
  assert.equal(ctx.saved().localConfig.defaultMaxTokens, 8000);
  assert.equal(ctx.saved().remoteConfig.defaultPrompt, "");
  assert.equal(el("setMaxTokens").value, 3000);
  assert.equal(el("optMaxTokens").value, 3000);
  await settle();
});

test("pending status detects cleared projector/binary overrides even without a load response", () => {
  setup();
  const applied = { mode: "local", quant: "Q8_0", visionMode: "base", imageMaxTokens: 273,
    chatTemplate: null, mmprojFile: "/custom/projector.gguf", mmprojOverride: "/custom/projector.gguf",
    llamaBinOverride: "/custom/llama-server" };
  assert.equal(options.hasPendingLoadChanges(options.readLoadOptions(), applied), true);
  el("mmprojFilePath").dataset.path = applied.mmprojOverride;
  el("setLlamaBin").value = applied.llamaBinOverride;
  assert.equal(options.hasPendingLoadChanges(options.readLoadOptions(), applied), false);
  el("mmprojFilePath").dataset.path = "";
  options.acceptModelStatus({ loaded: true, mode: "local", effectiveConfig: applied });
  assert.equal(el("pendingModelChanges").hidden, false);
  const remote = { mode: "remote", model: "alias", baseUrl: "https://server/v1" };
  assert.equal(options.hasPendingLoadChanges({ ...remote, apiKey: "new" }, remote, { ...remote, apiKey: "old" }), true);
});

test("run options use the loaded backend; result format never changes the prompt", async () => {
  const ctx = setup();
  options.acceptModelStatus({ loaded: true, mode: "remote", effectiveConfig: { mode: "remote" } });
  let opts = options.readRunOptions();
  assert.equal(opts.repetitionProfile, "default");
  assert.equal(opts.repeatPenalty, null);
  assert.equal(opts.dryMultiplier, null);
  el("enginePreset").value = "custom";
  options.acceptModelStatus({ loaded: true, mode: "local", effectiveConfig: { mode: "local", quant: "Q8_0" } });
  opts = options.readRunOptions();
  assert.equal(opts.repetitionProfile, "manual");
  assert.equal(opts.dryMultiplier, 0);
  for (const format of ["raw", "text"]) {
    el("optResultFormat").value = format;
    const rendered = [];
    const ok = await runOcrOnPath("/tmp/input.png", null, { clear() {}, render: (...args) => rendered.push(args) }, { value: [] });
    assert.equal(ok, true);
    const payload = ctx.calls.filter(([cmd]) => cmd === "run_ocr").at(-1)[1];
    assert.equal(payload.resultFormat, format);
    assert.equal(payload.prompt, "local prompt");
    assert.equal(payload.dryMultiplier, 0);
    assert.equal(rendered[0][0], "\n<PAGE><BLOCK>text<FORK>raw & text\n");
  }
});

test("only the explicit image action sends an ordered container and leaves independent controls intact", async () => {
  const ctx = setup();
  el("optProcessingMode").value = "windowed";
  el("optPagesPerRequest").value = "2";
  el("optOutputMode").value = "both";
  el("optResultFormat").value = "text";
  const images = ["/tmp/b.png", "/tmp/a.png", "/tmp/b.png"];
  assert.equal(await runOcrOnImages(images, null, null, { value: [] }, { file: "assembled.md" }), true);
  let payload = ctx.calls.filter(([command]) => command === "run_ocr").at(-1)[1];
  assert.deepEqual(payload.inputs, []);
  assert.deepEqual(payload.imageDocument, images);
  assert.equal(payload.processingMode, "windowed");
  assert.equal(payload.pagesPerRequest, 2);
  assert.equal(payload.outputMode, "both");
  assert.equal(payload.resultFormat, "text");
  assert.equal(payload.prompt, "local prompt");
  assert.equal(payload.outFile, "assembled.md");
  for (const image of images) {
    assert.equal(await runOcrOnPath(image, null, null, { value: [] }), true);
    payload = ctx.calls.filter(([command]) => command === "run_ocr").at(-1)[1];
    assert.deepEqual(payload.inputs, [image]);
    assert.equal(payload.imageDocument, null, "ordinary queue dispatch must never assemble implicitly");
  }
});

test("explicit non-Markdown primary filename previews from result without widening file permissions", async () => {
  const ctx = setup();
  const invoke = ctx.bridge.core.invoke;
  ctx.bridge.core.invoke = async (command, payload) => {
    if (command === "run_ocr") return { paths: ["/tmp/source-2.pdf"], combined: "Primary text", artifacts: [], warnings: [] };
    if (command === "read_text_file") throw new Error("Non-Markdown must not be read");
    return invoke(command, payload);
  };
  const rendered = [];
  assert.equal(await runOcrOnPath("/tmp/input.png", null, { clear() {}, render: (...args) => rendered.push(args) }, { value: [] }, { file: "source.pdf" }), true);
  assert.deepEqual(rendered, [["Primary text", ""]]);
});

test("successful load/unload results remain authoritative when the status poll fails", async () => {
  const ctx = setup();
  add("loadModelBtn");
  add("unloadModelBtn");
  add("modelStatusText");
  const invoke = ctx.bridge.core.invoke;
  ctx.bridge.core.invoke = async (command, payload) => {
    if (command === "model_status") throw new Error("poll unavailable");
    if (command === "list_local_models") return [];
    if (command === "load_model") return { loaded: true, mode: "remote", label: "remote",
      effectiveConfig: { mode: "remote", baseUrl: "https://remote.example/v1", model: "served-alias" } };
    if (command === "unload_model") return { loaded: false, mode: "", label: "", effectiveConfig: null };
    return invoke(command, payload);
  };
  const statuses = [];
  wireModelBar({ applyModelStatus: (s) => statuses.push(s.loaded) });
  const logError = console.error;
  console.error = () => {};
  try {
    await el("loadModelBtn").fire("click");
    assert.equal(el("unloadModelBtn").disabled, false);
    assert.equal(options.readRunOptions().repetitionProfile, "default");
    await el("unloadModelBtn").fire("click");
    assert.deepEqual(statuses, [true, false]);
    assert.equal(el("unloadModelBtn").disabled, true);
    assert.equal(el("pendingModelChanges").hidden, true);
    assert.equal(options.readRunOptions().repetitionProfile, "manual");
  } finally { console.error = logError; }
});
