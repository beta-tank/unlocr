import { requireTauri } from "./tauri.js";

const tr = (key, args) => window.t(`layout.${key}`, args);
const el = (tag, text, className) => {
  const node = document.createElement(tag);
  if (text !== undefined) node.textContent = text;
  if (className) node.className = className;
  return node;
};

/** Only PDF requests carry geometry and source mappings. Text conversion is
 * performed entirely by the shared Rust converter, never in the webview. */
export function layoutExportRequest({ batchId, directoryId, format = "pdf", paper, orientation, documents }) {
  const pdf = format === "pdf";
  return {
    batchId, directoryId, format,
    ...(pdf ? { paper, orientation } : {}),
    documents: documents.map((doc) => ({
      importId: doc.id,
      sources: pdf ? doc.attachments.flatMap((a) =>
        Array.from({ length: a.count }, (_, i) => ({ resourceId: a.file.id, pageIndex: a.page - 1 + i, sourcePage: a.sourcePage + i }))) : [],
    })),
  };
}

/** Independent of the model and Workspace run queue. Paths are display-only;
 * every backend operation uses opaque IDs minted by backend native pickers. */
export function wirePdfExport() {
  const byId = (suffix) => document.getElementById(`layoutPdf${suffix}`);
  if (!byId("Run")) return;
  const documents = [];
  const resources = new Map();
  let directory = null;
  let busy = false;
  let picking = false;
  let batchId = null;
  let summary = null;
  let generalError = "";
  let repaintPending = false;
  const invoke = (command, args) => requireTauri().core.invoke(command, args);
  const isPdf = () => byId("Format").value === "pdf";

  function message() {
    byId("Status").textContent = generalError || (summary ? tr(summary.key, summary.args) : "");
  }

  function controls() {
    for (const suffix of ["Import", "Resources", "Directory", "Clear", "Format", "Paper", "Orientation"]) {
      byId(suffix).disabled = busy || picking;
    }
    for (const suffix of ["Resources", "ResourceSummary", "Geometry", "Sizes"]) byId(suffix).hidden = !isPdf();
    byId("TextHint").hidden = isPdf();
    byId("Run").disabled = busy || picking || !directory || !documents.length;
    byId("Cancel").disabled = !busy;
    byId("DirectoryLabel").textContent = directory?.path || tr("noDirectory");
    byId("ResourceSummary").textContent = tr("resourceCount", { count: resources.size });
    message();
  }

  const button = (label, action) => {
    const node = el("button", label, "model-btn");
    node.type = "button";
    node.disabled = busy || picking;
    node.addEventListener("click", () => guarded(action));
    return node;
  };

  async function guarded(action) {
    try { generalError = ""; await action(); }
    catch (error) { generalError = String(error); }
    finally { render(); }
  }

  async function pick(kind) {
    picking = true;
    render();
    try { return await invoke("layout_pick", { kind }); }
    finally { picking = false; }
  }

  function numeric(label, value, min, onChange) {
    const field = el("label", undefined, "layout-export__number");
    field.append(el("span", label));
    const input = el("input");
    input.type = "number";
    input.min = String(min);
    input.max = "10000";
    input.step = "1";
    input.value = String(value);
    input.disabled = busy || picking;
    input.addEventListener("change", () => {
      const next = Number(input.value);
      if (!Number.isInteger(next) || next < min || next > 10000) {
        input.value = String(value);
        return;
      }
      onChange(next);
    });
    field.append(input);
    return field;
  }

  function render() {
    controls();
    const fragment = document.createDocumentFragment();
    if (!documents.length) fragment.append(el("p", tr("empty")));
    for (const doc of documents) {
      const card = el("article", undefined, "layout-export__document");
      card.append(el("h3", doc.name));
      card.append(el("p", doc.path, "layout-export__path"));
      const actions = el("div", undefined, "layout-export__toolbar");
      if (isPdf()) actions.append(button(tr("attach"), async () => {
        const picked = await pick("resources");
        let nextPage = doc.attachments.reduce((n, a) => Math.max(n, a.page + a.count), 1);
        for (const file of picked) {
          resources.set(file.id, file);
          doc.attachments.push({ file, page: nextPage++, sourcePage: 1, count: 1 });
        }
      }));
      actions.append(button(tr("remove"), () => documents.splice(documents.indexOf(doc), 1)));
      card.append(actions);
      if (isPdf() && doc.attachments.length) card.append(el("p", tr("mappingHint"), "layout-export__hint"));
      for (const attachment of isPdf() ? doc.attachments : []) {
        const row = el("div", undefined, "layout-export__mapping");
        const pdf = /\.pdf$/i.test(attachment.file.name);
        row.append(el("span", attachment.file.name));
        row.append(numeric(tr("layoutPage"), attachment.page, 1, (n) => { attachment.page = n; }));
        if (pdf) row.append(numeric(tr("sourcePage"), attachment.sourcePage, 1, (n) => { attachment.sourcePage = n; }));
        row.append(numeric(tr("pageCount"), attachment.count, 0, (n) => { attachment.count = pdf ? n : Math.min(n, 1); render(); }));
        row.append(button(tr("detach"), () => doc.attachments.splice(doc.attachments.indexOf(attachment), 1)));
        card.append(row);
      }
      card.append(el("p", tr(`status.${doc.status}`), `layout-export__status layout-export__status--${doc.status}`));
      if (doc.total > 0 && doc.status === "running") {
        const progress = el("progress");
        progress.max = doc.total;
        progress.value = doc.completed;
        progress.setAttribute("aria-label", tr("pageProgress", { done: doc.completed, total: doc.total }));
        card.append(progress, el("span", tr("pageProgress", { done: doc.completed, total: doc.total })));
      }
      if (doc.error) card.append(el("p", doc.error, "layout-export__error"));
      if (doc.output) {
        card.append(el("p", doc.output.path, "layout-export__path"));
        const open = button(tr("open"), () => invoke("layout_open_output", { outputId: doc.output.id }));
        open.disabled = false;
        card.append(open);
      }
      if (doc.diagnostics?.length) {
        const details = el("details");
        details.append(el("summary", tr("diagnostics", { count: doc.diagnostics.length })));
        const list = el("ul");
        for (const d of doc.diagnostics) list.append(el("li", `${d.page == null ? "" : tr("diagnosticPage", { page: d.page })} [${d.code}] ${d.message}`));
        details.append(list);
        card.append(details);
      }
      fragment.append(card);
    }
    byId("Documents").replaceChildren(fragment);
  }

  function scheduleRender() {
    if (!window.requestAnimationFrame) { render(); return; }
    if (repaintPending) return;
    repaintPending = true;
    window.requestAnimationFrame(() => { repaintPending = false; render(); });
  }

  byId("Import").addEventListener("click", () => guarded(async () => {
    for (const file of await pick("imports")) {
      if (!documents.some((doc) => doc.path === file.path)) documents.push({ ...file, status: "queued", attachments: [] });
    }
    summary = null;
  }));
  document.addEventListener("unlocr:export-document", (event) => guarded(async () => {
    if (busy || picking) throw new Error(tr("working"));
    const imported = await invoke("layout_import_artifact", { path: event.detail.path });
    for (const file of imported.resources) resources.set(file.id, file);
    if (!documents.some((doc) => doc.path === imported.document.path)) {
      documents.push({ ...imported.document, status: "queued", attachments: [] });
    }
    summary = null;
  }));
  byId("Resources").addEventListener("click", () => guarded(async () => {
    for (const file of await pick("resources")) resources.set(file.id, file);
  }));
  byId("Directory").addEventListener("click", () => guarded(async () => {
    directory = (await pick("directory"))[0] || directory;
  }));
  byId("Clear").addEventListener("click", () => { documents.length = 0; summary = null; generalError = ""; render(); });
  byId("Format").addEventListener("change", () => { summary = null; generalError = ""; render(); });
  byId("Cancel").addEventListener("click", () => guarded(async () => {
    await invoke("layout_cancel");
    summary = { key: "cancelling" };
  }));
  byId("Run").addEventListener("click", () => guarded(async () => {
    if (busy || !documents.length || !directory) return;
    busy = true;
    summary = { key: "working" };
    batchId = globalThis.crypto?.randomUUID?.() || `${Date.now()}-${Math.random()}`;
    for (const doc of documents) Object.assign(doc, { status: "queued", error: null, output: null, diagnostics: [], completed: 0, total: 0 });
    render();
    let unlisten;
    try {
      // Await listener registration before invoking, so even a tiny document's
      // completion cannot race subscription. Only this invocation's IDs apply.
      unlisten = await requireTauri().event.listen("layout://progress", ({ payload }) => {
        if (payload.batchId !== batchId) return;
        const doc = documents.find((item) => item.id === payload.importId);
        if (!doc) return;
        Object.assign(doc, payload.result || { status: payload.status });
        doc.completed = payload.completedPages;
        doc.total = payload.totalPages;
        scheduleRender();
      });
      const results = await invoke("layout_export", { request: layoutExportRequest({
        batchId,
        directoryId: directory.id,
        format: byId("Format").value,
        paper: byId("Paper").value,
        orientation: byId("Orientation").value,
        documents,
      }) });
      for (const result of results) {
        const doc = documents.find((item) => item.id === result.importId);
        if (doc) Object.assign(doc, result);
      }
      summary = { key: "finished", args: { done: results.filter((r) => r.status === "done").length, failed: results.filter((r) => r.status === "failed").length, cancelled: results.filter((r) => r.status === "cancelled").length } };
    } catch (error) {
      for (const doc of documents) if (["queued", "running"].includes(doc.status)) Object.assign(doc, { status: "failed", error: String(error) });
      throw error;
    } finally {
      unlisten?.();
      busy = false;
      batchId = null;
    }
  }));
  window.unlocrI18n?.onLocaleChange(render);
  render();
}
