import { requireTauri } from "./tauri.js";
import { incompleteRetryRange } from "./document_progress.js";
import { applyPageSelectionVisibility, renderEffectiveSummary, setVal } from "./options.js";
const tr = (window.unlocrI18n && window.unlocrI18n.t) || ((k) => k);
const resultState = new WeakMap();
window.unlocrI18n?.onLocaleChange?.(() => {
  document.querySelectorAll(".ocr-artifacts").forEach((container) => {
    const state = resultState.get(container);
    if (state) renderOcrArtifacts(container, ...state);
  });
});

/** Shared, bounded results UI. PDFs only open through backend authorization. */
export function renderOcrArtifacts(container, artifacts = [], warnings = [], source = "", config = null) {
  if (!container) return;
  resultState.set(container, [artifacts, warnings, source, config]);
  container.replaceChildren();
  container.classList.add("ocr-artifacts");
  container.setAttribute("role", "region");
  container.setAttribute("aria-label", tr("run.resultsTitle"));
  container.hidden = !artifacts.some((a) => a.kind !== "primary") && !warnings.length;
  if (container.hidden) return;
  const heading = document.createElement("h2");
  heading.className = "ocr-artifacts__title";
  heading.textContent = tr("run.resultsTitle");
  container.appendChild(heading);
  if (source) {
    const label = document.createElement("p");
    label.className = "ocr-artifacts__source";
    label.textContent = source;
    container.appendChild(label);
  }
  const actions = document.createElement("div");
  actions.className = "ocr-artifacts__actions";
  container.appendChild(actions);
  // Reuse one status node rather than appending an error on every attempt.
  const errorNote = document.createElement("p");
  errorNote.className = "ocr-artifacts__error";
  errorNote.setAttribute("role", "status");
  errorNote.hidden = true;
  for (const artifact of artifacts.filter((a) => a.kind !== "primary" && a.kind !== "resource")) {
    const button = document.createElement("button");
    button.type = "button";
    button.className = "model-btn model-btn--ghost";
    button.textContent = tr(({ layout_pdf: "run.openLayoutPdf", layout_json: "run.openLayoutJson",
      raw_response: "run.openRawResponse", manifest: "run.openManifest" })[artifact.kind] || "run.openArtifact");
    if (artifact.kind === "raw_response" && /\.raw\.txt$/i.test(artifact.path)) {
      button.textContent = tr("run.openWindowRaw", { name: artifact.path.split(/[/\\]/).pop() });
    }
    button.title = artifact.path;
    button.addEventListener("click", async (event) => {
      event.stopPropagation();
      button.disabled = true;
      errorNote.hidden = true;
      try { await requireTauri().core.invoke("open_job_artifact", { path: artifact.path }); }
      catch (error) {
        errorNote.textContent = tr("run.artifactOpenError", { error: String(error) });
        errorNote.hidden = false;
      } finally { button.disabled = false; }
    });
    actions.appendChild(button);
    if (artifact.kind === "layout_json") {
      const reexport = document.createElement("button");
      reexport.type = "button";
      reexport.className = "model-btn model-btn--ghost";
      reexport.textContent = tr("run.reexportDocument");
      reexport.addEventListener("click", (event) => {
        event.stopPropagation();
        document.getElementById("runInfoDialog")?.close();
        document.querySelector('[data-route="pdf-export"]')?.click();
        document.dispatchEvent(new CustomEvent("unlocr:export-document", { detail: { path: artifact.path } }));
      });
      actions.appendChild(reexport);
    }
  }
  const retry = incompleteRetryRange(config);
  if (retry && source) {
    const button = document.createElement("button");
    button.type = "button";
    button.className = "model-btn model-btn--ghost";
    button.textContent = tr("run.retryWindow", retry);
    button.addEventListener("click", (event) => {
      event.stopPropagation();
      setVal("pdfPath", source);
      document.getElementById("pdfPath")?.dispatchEvent(new Event("input", { bubbles: true }));
      setVal("optPagesMode", "range");
      setVal("optPageFrom", retry.first);
      setVal("optPageTo", retry.last);
      setVal("optProcessingMode", retry.mode);
      setVal("optPagesPerRequest", retry.mode === "pages" ? "" : retry.last - retry.first + 1);
      applyPageSelectionVisibility();
      renderEffectiveSummary();
      document.getElementById("runInfoDialog")?.close();
      document.querySelector('[data-route="workspace"]')?.click();
      errorNote.textContent = tr("run.retryWindowHint");
      errorNote.hidden = false;
    });
    actions.appendChild(button);
  }
  if (artifacts.some((a) => a.kind === "layout_json")) {
    const note = document.createElement("p");
    note.textContent = tr("run.savedDocumentHint");
    container.appendChild(note);
  }
  container.appendChild(errorNote);
  if (!warnings.length) return;
  const details = document.createElement("details");
  details.className = "ocr-artifacts__diagnostics";
  const summary = document.createElement("summary");
  summary.textContent = tr("run.diagnosticsSummary", { count: warnings.length });
  details.appendChild(summary);
  const scroll = document.createElement("div");
  scroll.className = "ocr-artifacts__scroll";
  scroll.tabIndex = 0;
  scroll.setAttribute("role", "region");
  scroll.setAttribute("aria-label", tr("run.diagnosticsLabel"));
  const groups = new Map();
  for (const warning of warnings) {
    const text = String(warning);
    const code = text.match(/^Page \d+ \[([^\]]+)\]:/)?.[1]
      || text.match(/^([a-z][a-z0-9_]*):/)?.[1] || "other";
    if (!groups.has(code)) groups.set(code, []);
    groups.get(code).push(text);
  }
  for (const [code, messages] of groups) {
    const group = document.createElement("details");
    group.className = "ocr-artifacts__group";
    const label = document.createElement("summary");
    const name = code === "missing_glyph" ? tr("run.missingGlyph")
      : code === "other" ? tr("run.otherDiagnostics") : code;
    label.textContent = tr("run.diagnosticGroup", { name, count: messages.length });
    const full = document.createElement("pre");
    full.className = "ocr-artifacts__messages";
    full.textContent = messages.join("\n\n");
    group.append(label, full);
    scroll.appendChild(group);
  }
  details.appendChild(scroll);
  container.appendChild(details);
}
