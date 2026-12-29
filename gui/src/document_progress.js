// Counts belong to the selected manifest; source page numbers are never counts.
const tr = (key, values) => window.unlocrI18n?.t?.(key, values) || key;

export function describePlan(plan) {
  if (!plan) return "";
  const windows = plan.windows || [];
  return [
    tr("run.planSummary", { requested: plan.requested, actual: plan.effective, profile: plan.profile,
      windows: windows.length, context: plan.context_limit,
      verified: plan.verified ? tr("run.verified") : tr("run.unverified") }),
    plan.reason,
    ...windows.map((w, i) => tr("run.planWindow", { index: i + 1,
      pages: w.source_pages.join(", "), input: w.estimated_input_tokens, output: w.max_output_tokens })),
  ].filter(Boolean).join("\n");
}

/** A fresh PDF request, never restoration of a former KV session or image queue. */
export function incompleteRetryRange(config) {
  if (!config || config.completeness === "complete") return null;
  // These are recorded container identities, including output_config's core
  // source snapshot. Its page ordinals cannot be replayed via pdfPath/range.
  if (config.source?.ordered_images === true || config.inputKind === "ordered-images"
    || (Array.isArray(config.orderedImages) && config.orderedImages.length)
    || (Array.isArray(config.imageDocument) && config.imageDocument.length)) return null;
  const requests = config.requests || [];
  const windows = config.plan?.windows || [];
  const index = windows.findIndex((_, i) => !requests.find((r) => r.windowIndex === i)?.complete);
  const pages = windows[index]?.source_pages;
  if (!pages?.length || pages.some((p, i) => i && p !== pages[i - 1] + 1)) return null;
  return { first: pages[0], last: pages.at(-1), mode: config.plan.effective === "pages" ? "pages" : "windowed" };
}
