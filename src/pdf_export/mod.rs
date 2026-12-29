//! Geometry-preserving PDF export. No external programs or system fonts are used.
//!
//! Progress is (completed pages, total pages), starting at zero. Cancellation is
//! checked between blocks, during text fitting, and before committing the output.
//! Errors/cancellation leave the destination untouched. Existing files are never
//! replaced, including when another exporter wins a race for the same name.

mod media;
mod table;
mod text;

use crate::layout::{BoundingBox, LayoutBlock, LayoutDiagnostic, LayoutDocument, LayoutPage};
use crate::Res;
use krilla::{page::PageSettings, Document};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    io::Write,
    path::Path,
};

#[cfg(test)]
mod tests;

/// Validate even documents constructed through serde rather than the parser.
/// Invalid geometry is rejected rather than passed to PDF primitives.
pub fn validate_document(document: &LayoutDocument) -> Res<()> {
    if document.version != 1 {
        return Err(format!("Unsupported layout document version {}", document.version).into());
    }
    if document.pages.is_empty() || document.pages.len() > 10_000 {
        return Err("Layout document must contain 1..=10000 pages".into());
    }
    let mut numbers = HashSet::new();
    let mut ids = HashSet::new();
    for page in &document.pages {
        if page.number == 0 || !numbers.insert(page.number) {
            return Err("Layout page numbers must be positive and unique".into());
        }
        if ![page.width_pt, page.height_pt]
            .iter()
            .all(|v| v.is_finite() && (1.0..=14_400.0).contains(v))
        {
            return Err(format!(
                "Page {} has invalid dimensions (expected 1..=14400 pt)",
                page.number
            )
            .into());
        }
        if page.blocks.len() > 100_000 {
            return Err("Too many layout blocks on one page".into());
        }
        for block in &page.blocks {
            if !ids.insert(block.id) {
                return Err(format!("Duplicate layout block id {}", block.id).into());
            }
            if block.content.len() > 4_000_000 {
                return Err(format!("Block {} is too large to render", block.id).into());
            }
            if let Some(b) = block.bbox {
                if ![b.x1, b.y1, b.x2, b.y2]
                    .iter()
                    .all(|v| v.is_finite() && (0.0..=1000.0).contains(v))
                    || b.x2 <= b.x1
                    || b.y2 <= b.y1
                    || (b.x2 - b.x1) * page.width_pt / 1000.0 < 0.01
                    || (b.y2 - b.y1) * page.height_pt / 1000.0 < 0.01
                {
                    return Err(format!(
                        "Page {} block {} has invalid bounding box",
                        page.number, block.id
                    )
                    .into());
                }
            }
        }
    }
    Ok(())
}

// A JSON page may carry only raw OCR markup. Parse that page without replacing
// its physical metadata or allowing raw PAGE markers to change pagination.
fn normalize_document<'a>(
    document: &'a LayoutDocument,
    should_cancel: &dyn Fn() -> bool,
) -> Res<Cow<'a, LayoutDocument>> {
    if !document
        .pages
        .iter()
        .any(|page| page.blocks.is_empty() && !page.raw.trim().is_empty())
    {
        return Ok(Cow::Borrowed(document));
    }
    let mut used: HashSet<_> = document
        .pages
        .iter()
        .flat_map(|page| page.blocks.iter().map(|block| block.id))
        .collect();
    let mut next_id = 1usize;
    let mut normalized = document.clone();
    for page in &mut normalized.pages {
        cancelled(should_cancel)?;
        if !page.blocks.is_empty() || page.raw.trim().is_empty() {
            continue;
        }
        if page.raw.len() > 4_000_000 {
            return Err(format!("Raw layout page {} is too large to render", page.number).into());
        }
        let mut parsed = crate::layout::parse_layout(&page.raw, page.width_pt, page.height_pt);
        cancelled(should_cancel)?;
        if parsed.pages.len() != 1 {
            return Err(format!(
                "Raw layout page {} contains {} pages; one raw physical page must contain exactly one page",
                page.number, parsed.pages.len()
            ).into());
        }
        let mut blocks = parsed.pages.remove(0).blocks;
        let mut ids = HashMap::new();
        for block in &blocks {
            while used.contains(&next_id) {
                next_id = next_id.checked_add(1).ok_or("Layout block IDs exhausted")?;
            }
            used.insert(next_id);
            ids.insert(block.id, next_id);
        }
        for block in &mut blocks {
            block.id = ids[&block.id];
            block.continuation_of = block.continuation_of.and_then(|id| ids.get(&id).copied());
        }
        for mut diagnostic in parsed.diagnostics {
            diagnostic.page = Some(page.number);
            diagnostic.block = diagnostic.block.and_then(|id| ids.get(&id).copied());
            normalized.diagnostics.push(diagnostic);
        }
        page.blocks = blocks;
    }
    // Parsed geometry must pass the same checks as caller-supplied blocks.
    validate_document(&normalized)?;
    Ok(Cow::Owned(normalized))
}

/// Export a layout document to a new PDF, atomically, without overwriting a file.
/// Recoverable fidelity losses are returned as diagnostics, including diagnostics
/// already attached to the input. Unrenderable math or resources are fatal: a
/// successful output must not silently omit an illustration or formula.
pub fn export_pdf(
    document: &LayoutDocument,
    output: &Path,
    should_cancel: &dyn Fn() -> bool,
    on_progress: &mut dyn FnMut(usize, usize),
) -> Res<Vec<LayoutDiagnostic>> {
    cancelled(should_cancel)?;
    if output.exists() {
        return Err(format!("PDF output already exists: {}", output.display()).into());
    }
    let (bytes, diagnostics) = render_pdf(document, should_cancel, on_progress)?;
    write_pdf_bytes(output, &bytes, should_cancel)?;
    Ok(diagnostics)
}

/// Render while caller-owned source images still exist, without retaining paths.
pub fn render_pdf(
    document: &LayoutDocument,
    should_cancel: &dyn Fn() -> bool,
    on_progress: &mut dyn FnMut(usize, usize),
) -> Res<(Vec<u8>, Vec<LayoutDiagnostic>)> {
    cancelled(should_cancel)?;
    validate_document(document)?;
    let document = normalize_document(document, should_cancel)?;
    let fonts = text::Fonts::load()?;
    let mut diagnostics = document.diagnostics.clone();
    let mut pdf = Document::new();
    let total = document.pages.len();
    on_progress(0, total);
    for (index, source) in document.pages.iter().enumerate() {
        cancelled(should_cancel)?;
        let mut page = pdf.start_page_with(
            PageSettings::from_wh(source.width_pt, source.height_pt)
                .ok_or("Invalid PDF page size")?,
        );
        let mut surface = page.surface();
        // Decode the source only if a crop actually needs it; never paint it as a
        // full-page background (which would duplicate recognized text).
        let mut source_image = None;
        let missing = source.blocks.iter().filter(|b| b.bbox.is_none()).count();
        let mut missing_index = 0;
        for block in &source.blocks {
            cancelled(should_cancel)?;
            let rect = match block.bbox {
                Some(b) => BoxRect::from_bbox(b, source),
                None => {
                    diagnostic(&mut diagnostics, source, block, "missing_bbox", "No bounding box; placed in an evenly divided page inset. Geometry is approximate.");
                    let inset = source.width_pt.min(source.height_pt) * 0.04;
                    let h = (source.height_pt - 2.0 * inset) / missing as f32;
                    let rect = BoxRect {
                        x: inset,
                        y: inset + missing_index as f32 * h,
                        w: source.width_pt - 2.0 * inset,
                        h,
                    };
                    missing_index += 1;
                    rect
                }
            };
            let kind = block.kind.to_ascii_lowercase();
            if media::is_equation(&kind) || media::is_image(&kind) || block.resource.is_some() {
                media::render(
                    &mut surface,
                    source,
                    block,
                    rect,
                    &mut source_image,
                    &mut diagnostics,
                )?;
            } else if kind.contains("table") || block.content.trim_start().starts_with("<table") {
                table::render(
                    &mut surface,
                    &fonts,
                    source,
                    block,
                    rect,
                    &mut diagnostics,
                    should_cancel,
                )?;
            } else {
                text::render(
                    &mut surface,
                    &fonts,
                    source,
                    block,
                    rect,
                    &block.content,
                    &mut diagnostics,
                    should_cancel,
                )?;
            }
        }
        surface.finish();
        page.finish();
        on_progress(index + 1, total);
    }
    cancelled(should_cancel)?;
    let bytes = pdf
        .finish()
        .map_err(|e| format!("PDF serialization failed: {e:?}"))?;
    cancelled(should_cancel)?;
    Ok((bytes, diagnostics))
}

/// Atomically commit owned PDF bytes, never replacing an existing destination.
pub fn write_pdf_bytes(output: &Path, bytes: &[u8], should_cancel: &dyn Fn() -> bool) -> Res<()> {
    cancelled(should_cancel)?;
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    temporary.write_all(bytes)?;
    temporary.as_file().sync_all()?;
    cancelled(should_cancel)?;
    temporary.persist_noclobber(output).map_err(|e| e.error)?;
    Ok(())
}

pub(super) fn cancelled(should_cancel: &dyn Fn() -> bool) -> Res<()> {
    if should_cancel() {
        Err("PDF export cancelled".into())
    } else {
        Ok(())
    }
}

pub(super) fn diagnostic(
    out: &mut Vec<LayoutDiagnostic>,
    page: &LayoutPage,
    block: &LayoutBlock,
    code: &str,
    message: impl Into<String>,
) {
    out.push(LayoutDiagnostic {
        page: Some(page.number),
        block: Some(block.id),
        code: code.into(),
        message: message.into(),
    });
}

#[derive(Clone, Copy, Debug)]
pub(super) struct BoxRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl BoxRect {
    fn from_bbox(b: BoundingBox, page: &LayoutPage) -> Self {
        Self {
            x: b.x1 * page.width_pt / 1000.0,
            y: b.y1 * page.height_pt / 1000.0,
            w: (b.x2 - b.x1) * page.width_pt / 1000.0,
            h: (b.y2 - b.y1) * page.height_pt / 1000.0,
        }
    }
}
