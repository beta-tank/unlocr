# Layout-preserving PDF export

The desktop app builds a new PDF from the source page dimensions and the block
coordinates detected by Unlimited-OCR-2. Text and table cells are searchable. The renderer
uses the original pages for illustration and equation crops. It does not put a
hidden text layer over a full-page scan, so the appearance can change.

## Save a PDF during OCR

1. In **Workspace**, import `report.pdf`, choose a model and click **Load model**.
2. Under **Processing**, choose **Markdown**, **Plain text** or **Raw model markup**
   as the primary **Result format**. Enable **Also save a PDF with restored layout**.
   The checkbox is off by default and the app remembers your choice.
3. Click **Run OCR**. With the default output names and an empty output folder,
   you get `report.md` and `report.ocr.pdf`. Even with per-page text output,
   the app creates one PDF for the selected pages, including blank pages.
4. In **Markdown review → OCR results**, click **Open layout PDF**. Expand the
   layout warnings to check for missing glyphs or approximate placement.

The renderer uses the layout before text cleanup and the page images before
temporary files are removed. You can leave **Keep page images** off. A PDF
export failure is reported separately and leaves the primary result available.

To export again later, enable **Advanced → Save document JSON, raw responses
and resource manifest** before running OCR. Then click **Re-export document
without OCR…** in the saved results. This opens **Create PDF** with the saved
layout and available image resources from that run.

## Export from CLI results

The CLI can save the layout for the desktop renderer:

```bash
unlocr report.pdf --out ./out --save-document
```

1. Check that OCR completed successfully. An incomplete run can also leave
   a `report.document/` folder for diagnosis.
2. In **Create PDF → Import layout documents…**, select
   `out/report.document/layout.json`. Keep `resources/` next to that JSON file.
   Set **Output format** to **PDF** to display the image controls.
3. Click **Authorize JSON image resources…** and select the referenced images
   in `out/report.document/resources/`. Manual import requires permission to read
   these files, even when the JSON contains their paths.
4. Select an output folder and click **Export documents**.
   The default name follows the imported file: `layout.json` produces `layout.ocr.pdf`.

If your CLI predates `--save-document`, use **Raw model markup** (`--result-format raw`)
and attach the original pages as described below. The [CLI reference](CLI.md)
explains the differences between raw output and a saved document.

## Standalone conversion

**Create PDF** also works without a loaded model or a previous run in the app.

1. Open **Create PDF**, then import one or more `.txt`, `.md`, or `.json` files.
   Text files may contain official `<PAGE>/<BLOCK>/<FORK>` output, suppressed-token
   layout declarations, or legacy annotations. Ordinary Markdown without positions
   receives approximate placement and diagnostics.
2. Choose an output directory and PDF, Markdown, or Plaintext.
3. For PDF, choose A4/Letter and orientation when the input has no page dimensions.
   Optionally attach a source PDF or PNG/JPEG images, mapping each source page to
   the corresponding layout page. Source pages supply proportions and illustration/
   equation crops; a raw layout file cannot supply missing image pixels.
4. Click **Export documents**. Each input produces its own output and status. An input error
   does not stop the remaining inputs. Cancel stops pending work. Open a successful
   output from its row.

Names are versioned without overwriting: `report.ocr.pdf`, `report.ocr-2.pdf`, etc.
Text operations similarly produce `.ocr.md` / `.ocr.txt`, do not rasterize sources,
and need neither pandoc nor the PDF renderer. Markdown keeps page-number comments;
plaintext keeps form-feed page boundaries, including blank pages. Complex or
cross-page table continuations remain physical chunks rather than moving content
across a page boundary.

## Review and diagnostics

PDF files and warnings appear in the run results and saved history. Open the PDF
from its own button; the Markdown editor's file list contains the text output.

The **Markdown review → OCR results** section identifies the source document.
Diagnostic details are collapsed by default, grouped by code
with counts, and scroll within a bounded panel; all original messages remain
available. A run produces one completion notification with the total warning
count instead of a notification per block. Saved history uses the same diagnostic
presentation. These export warnings are separate from OCR option validation.

## Interchange API and constraints

`unlocr::layout::LayoutDocument` is an app-specific version-1 JSON document, not an
upstream Unlimited OCR file format. See `src/layout/mod.rs` for the schema: physical
pages have dimensions in points and blocks have top-left-origin boxes normalized
to `0..=1000`. Block IDs are document-global, page numbers are 1-based, and logical
continuation links do not remove physical blocks. Manual imports resolve resource
paths only against separately selected images. Re-export from history authorizes
the image files recorded for that run.

The core exposes `layout::parse_layout`, `layout::format_layout_document`, and
`pdf_export::{render_pdf, export_pdf}`. Rendering embeds bundled fonts, wraps and
fits searchable text into boxes, and returns explicit fidelity diagnostics.

Known limits:

- The renderer embeds bundled fonts and estimates table column widths. HTML
  tables support merged cells (`rowspan` and `colspan`); nested tables and CSS
  styling are unsupported. Missing required illustration pixels cause PDF export
  to fail. Attach the source pages or authorize the referenced images.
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
