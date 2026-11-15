# Layout-preserving PDF export

The desktop app's **Create PDF** sidebar view works without loading an OCR model.
It reconstructs block/page geometry from Unlimited OCR 2 output rather than
reflowing Markdown. It also converts layout documents to Markdown or plaintext.

## Standalone conversion

1. Open **Create PDF**, then import one or more `.txt`, `.md`, or `.json` files.
   Text files may contain official `<PAGE>/<BLOCK>/<FORK>` output, suppressed-token
   layout declarations, or legacy annotations. Ordinary Markdown without positions
   receives approximate placement and diagnostics.
2. Choose an output directory and PDF, Markdown, or Plaintext.
3. For PDF, choose A4/Letter and orientation when the input has no page dimensions.
   Optionally attach a source PDF or PNG/JPEG images, mapping each source page to
   the corresponding layout page. Source pages supply proportions and illustration/
   equation crops; a raw layout file cannot supply missing image pixels.
4. Start conversion. Each input produces its own output and status. An input error
   does not stop the remaining inputs. Cancel stops pending work. Open a successful
   output from its row.

Names are versioned without overwriting: `report.ocr.pdf`, `report.ocr-2.pdf`, etc.
Text operations similarly produce `.ocr.md` / `.ocr.txt`, do not rasterize sources,
and need neither pandoc nor the PDF renderer. Markdown keeps page-number comments;
plaintext keeps form-feed page boundaries, including blank pages. Complex or
cross-page table continuations remain physical chunks rather than moving content
across a page boundary.

## Additional PDF after OCR

Enable **Additionally save PDF with reconstructed layout** in the Workspace output
options. It defaults to off and persists through settings. Markdown/Text/Raw remains
the primary output; each input additionally gets one `.ocr.pdf` in single/pages/both
modes. The app versions the output set, captures raw responses before cleanup, and
renders while temporary source images still exist. No second OCR pass is needed.

PDF artifacts and warnings appear in the run results and saved history. A PDF
failure leaves the primary result available and is reported separately. PDF paths
are typed artifacts, not entries in the Markdown editor's file list.

The **Review → OCR results** section identifies the source document and offers
the PDF open action. Diagnostic details are collapsed by default, grouped by code
with counts, and scroll within a bounded panel; all original messages remain
available. A run produces one completion notification with the total warning
count instead of a notification per block. Saved history uses the same diagnostic
presentation. These export warnings are separate from OCR option validation.

## Interchange API and constraints

`unlocr::layout::LayoutDocument` is an app-specific version-1 JSON document, not an
upstream Unlimited OCR file format. See `src/layout/mod.rs` for the schema: physical
pages have dimensions in points and blocks have top-left-origin boxes normalized
to `0..=1000`. Block IDs are document-global, page numbers are 1-based, and logical
continuation links do not remove physical blocks. Imports resolve resource paths
only against separately selected source images.

The core exposes `layout::parse_layout`, `layout::format_layout_document`, and
`pdf_export::{render_pdf, export_pdf}`. Rendering embeds bundled fonts, wraps and
fits searchable text into boxes, and returns explicit fidelity diagnostics.

Known limits:

- Original font identities, precise table column widths, and image pixels cannot
  be recovered from coordinates alone. Table dimensions are inferred uniformly;
  nested tables and CSS styling are unsupported.
- Bundled Noto fonts support Cyrillic, Latin, Greek, Arabic, Japanese kana/kanji/
  punctuation (Noto Sans CJK JP), and selected symbols. Japanese writing is
  horizontal; vertical writing and ruby positioning are not implemented.
  Unsupported glyphs and approximate bidirectional ordering
  are diagnosed. Read the per-document diagnostics before accepting a result.
- Equations use source crops when present; otherwise a standalone mathematical
  renderer produces a raster image. Equations are not searchable, and unsupported
  formula syntax explicitly fails that PDF rather than silently dropping it.
- Source PDF attachments currently have no password entry. Cancellation waits for
  an in-flight Poppler render to return.
- Build requirement: Rust **1.99+** (`latex-rust` 3.0.3); PDF engine `krilla` 0.8.2.
  Noto/STIX notices ship under `licenses/fonts/` in desktop bundles and under
  `assets/fonts/` in the source distribution.

Automated evidence, Windows installer paths/checksums, and remaining manual
acceptance checks are in [PDF_LAYOUT_EXPORT_VALIDATION.md](PDF_LAYOUT_EXPORT_VALIDATION.md).
