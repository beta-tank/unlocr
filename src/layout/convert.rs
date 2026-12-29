//! Document conversion built on the same cleanup as OCR's `format_result`.
use super::{LayoutBlock, LayoutDocument};
use crate::{output::clean_layout_content, Res, ResultFormat};
use std::collections::HashMap;
use std::{io::Write, path::Path};

/// Atomically publish converted text without replacing an existing file or
/// symlink. Uses a temporary file in the destination directory, cleaned up on
/// error/cancellation. An `AlreadyExists` I/O error lets batch callers version
/// the filename and retry when another writer wins the race.
pub fn write_layout_text_output(
    output: &Path,
    content: &str,
    should_cancel: &dyn Fn() -> bool,
) -> Res<()> {
    check_cancel(should_cancel)?;
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    temporary.write_all(content.as_bytes())?;
    temporary.flush()?;
    temporary.as_file().sync_all()?;
    check_cancel(should_cancel)?;
    temporary.persist_noclobber(output).map_err(|e| e.error)?;
    Ok(())
}

/// Convert a version 1 document without loading images, fonts, a model or pandoc.
/// Geometry is irrelevant here and is deliberately not validated.
///
/// Markdown emits `<!-- Page N -->` for every physical page, including blanks,
/// using the stored number rather than the vector index. Plaintext separates
/// physical pages with a single form-feed, so consecutive blank pages survive.
///
/// Continuations are logical groups, never a reason to move text between pages.
/// Adjacent text fragments in a group on one page join with a word boundary;
/// same-level titles retain their heading level. Simple complete adjacent table
/// fragments can share an outer table; spans and repeated headers are retained.
/// Cross-page, complex or incomplete tables stay as physical chunks. Markdown
/// continuation comments preserve their relationship; plaintext keeps their
/// original order and page separators. Nonadjacent groups are not reordered.
/// Raw is intentionally unsupported: use the original document for lossless raw.
pub fn format_layout_document(doc: &LayoutDocument, format: ResultFormat) -> Res<String> {
    format_layout_document_with_progress(doc, format, &|| false, &mut |_, _| {})
}

/// Cancellable variant for batch workers. Progress is completed/total physical
/// pages. Cancellation is checked between blocks/pages and before returning.
pub fn format_layout_document_with_progress(
    doc: &LayoutDocument,
    format: ResultFormat,
    should_cancel: &dyn Fn() -> bool,
    on_progress: &mut dyn FnMut(usize, usize),
) -> Res<String> {
    if doc.version != 1 {
        return Err(format!("Unsupported layout document version {}", doc.version).into());
    }
    if format == ResultFormat::Raw {
        return Err("Layout conversion supports Markdown or plaintext, not Raw".into());
    }
    check_cancel(should_cancel)?;
    let pages = conversion_pages(doc, should_cancel)?;
    let mut ids = HashMap::new();
    let mut numbers = HashMap::new();
    let mut count = 0;
    for (page, blocks) in doc.pages.iter().zip(&pages) {
        for block in blocks {
            if ids.insert(block.id, count).is_some() {
                return Err(format!("Duplicate layout block id {}", block.id).into());
            }
            numbers.insert(block.id, page.number);
            count += 1;
        }
    }
    let mut groups: Vec<usize> = (0..count).collect();
    for block in pages.iter().flatten() {
        if let Some(previous) = block.continuation_of.and_then(|id| ids.get(&id)) {
            let a = root(ids[&block.id], &mut groups);
            let b = root(*previous, &mut groups);
            groups[a] = b;
        }
    }
    let mut output = Vec::new();
    on_progress(0, pages.len());
    for (index, (page, blocks)) in doc.pages.iter().zip(&pages).enumerate() {
        check_cancel(should_cancel)?;
        let mut chunks: Vec<(LayoutBlock, usize)> = Vec::new();
        for block in blocks {
            check_cancel(should_cancel)?;
            let group = root(ids[&block.id], &mut groups);
            if let Some((previous, previous_group)) = chunks.last_mut() {
                if *previous_group == group && join_block(previous, block) {
                    continue;
                }
            }
            chunks.push((block.clone(), group));
        }
        let mut rendered = Vec::new();
        for (block, _) in chunks {
            check_cancel(should_cancel)?;
            let content = clean_layout_content(
                &clean_damaged_markers(&block.content),
                format == ResultFormat::Text,
            );
            if content.trim().is_empty() {
                continue;
            }
            if format == ResultFormat::Markdown {
                if let Some((id, number)) = block
                    .continuation_of
                    .and_then(|id| numbers.get(&id).map(|n| (id, n)))
                {
                    rendered.push(format!(
                        "<!-- Continuation of block {id} (page {number}) -->"
                    ));
                }
            }
            if base(&block.kind) == "title" && format == ResultFormat::Markdown {
                rendered.push(format!(
                    "{} {}",
                    "#".repeat(usize::from(block.level.unwrap_or(1).max(1))),
                    content.trim()
                ));
            } else {
                rendered.push(content);
            }
        }
        let body = rendered.join("\n\n");
        output.push(if format == ResultFormat::Markdown {
            if body.is_empty() {
                format!("<!-- Page {} -->", page.number)
            } else {
                format!("<!-- Page {} -->\n\n{body}", page.number)
            }
        } else {
            body
        });
        on_progress(index + 1, pages.len());
    }
    check_cancel(should_cancel)?;
    Ok(output.join(if format == ResultFormat::Markdown {
        "\n\n"
    } else {
        "\u{000c}"
    }))
}

fn check_cancel(should_cancel: &dyn Fn() -> bool) -> Res<()> {
    if should_cancel() {
        Err("Layout conversion cancelled".into())
    } else {
        Ok(())
    }
}

pub(super) fn conversion_pages(
    doc: &LayoutDocument,
    should_cancel: &dyn Fn() -> bool,
) -> Res<Vec<Vec<LayoutBlock>>> {
    let mut pages = Vec::new();
    // Parse raw-only imports independently: page-local IDs must never create
    // accidental links to blocks from another import/inference window.
    let mut next_id = doc
        .pages
        .iter()
        .flat_map(|p| &p.blocks)
        .map(|b| b.id)
        .max()
        .unwrap_or(0);
    for page in &doc.pages {
        check_cancel(should_cancel)?;
        if page.blocks.is_empty() && !page.raw.trim().is_empty() {
            let parsed = super::parse_layout(&page.raw, 612.0, 792.0);
            let mut blocks: Vec<_> = parsed.pages.into_iter().flat_map(|p| p.blocks).collect();
            let mut ids = HashMap::new();
            for block in &mut blocks {
                next_id = next_id.checked_add(1).ok_or("Layout block ID overflow")?;
                ids.insert(block.id, next_id);
                block.id = next_id;
            }
            for block in &mut blocks {
                block.continuation_of = block.continuation_of.and_then(|id| ids.get(&id).copied());
            }
            pages.push(blocks);
        } else {
            pages.push(page.blocks.clone());
        }
    }
    Ok(pages)
}

pub(super) fn root(mut i: usize, groups: &mut [usize]) -> usize {
    while groups[i] != i {
        groups[i] = groups[groups[i]];
        i = groups[i];
    }
    i
}

pub(super) fn base(kind: &str) -> &str {
    kind.strip_prefix("cross_")
        .or_else(|| kind.strip_prefix("append_"))
        .unwrap_or(kind)
}

pub(super) fn join_block(previous: &mut LayoutBlock, block: &LayoutBlock) -> bool {
    if (base(&previous.kind) == "text" && base(&block.kind) == "text")
        || (base(&previous.kind) == "title"
            && base(&block.kind) == "title"
            && previous.level == block.level)
    {
        if !previous.content.is_empty()
            && !block.content.is_empty()
            && !previous.content.ends_with(char::is_whitespace)
            && !block.content.starts_with(char::is_whitespace)
            && !previous.content.ends_with('-')
            && !block
                .content
                .starts_with([',', '.', ';', ':', '!', '?', ')', ']'])
        {
            previous.content.push(' ');
        }
        previous.content.push_str(&block.content);
        true
    } else if base(&previous.kind) == "table" && base(&block.kind) == "table" {
        if let (Some((opening, first)), Some((_, second))) = (
            simple_table(&previous.content),
            simple_table(&block.content),
        ) {
            previous.content = format!("{opening}{first}{second}</table>");
            true
        } else {
            false
        }
    } else {
        false
    }
}

// Be conservative: never discard prose, nested tables, section wrappers, spans,
// repeated headers or incomplete tags to make fragments appear mergeable.
fn simple_table(content: &str) -> Option<(&str, &str)> {
    let content = content.trim();
    let lower = content.to_ascii_lowercase();
    if !lower.starts_with("<table")
        || !matches!(lower.as_bytes().get(6), Some(b'>' | b' ' | b'\n' | b'\t'))
        || !lower.ends_with("</table>")
        || lower.matches("<table").count() != 1
        || ["<thead", "<tbody", "<tfoot", "<caption"]
            .iter()
            .any(|t| lower.contains(t))
    {
        return None;
    }
    let mut quote = None;
    let opening = content.char_indices().find_map(|(i, ch)| {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            }
        } else if matches!(ch, '\'' | '"') {
            quote = Some(ch);
        } else if ch == '>' {
            return Some(i + 1);
        }
        None
    })?;
    Some((&content[..opening], &content[opening..content.len() - 8]))
}

// The parser intentionally retains damaged opening markers and a final
// interrupted structural token for diagnostics/raw recovery. An orphan BLOCK
// must be removed before format_result, which would interpret it as a new
// header and discard following text without a FORK. Normal metadata, heading,
// HTML-table and plaintext cleanup remain format_result's responsibility.
pub(super) fn clean_damaged_markers(content: &str) -> String {
    let mut recovered = String::new();
    let mut rest = content;
    while let Some(start) = rest.find('<') {
        recovered.push_str(&rest[..start]);
        let Some(end) = rest[start..].find('>') else {
            recovered.push_str(&rest[start..]);
            rest = "";
            break;
        };
        let name = rest[start + 1..start + end]
            .trim()
            .trim_matches(['|', '｜'])
            .trim()
            .trim_start_matches('/')
            .trim();
        if !["BLOCK", "REF", "DET"]
            .iter()
            .any(|s| name.eq_ignore_ascii_case(s))
        {
            recovered.push_str(&rest[start..=start + end]);
        }
        rest = &rest[start + end + 1..];
    }
    recovered.push_str(rest);
    let content = recovered.as_str();
    let Some(offset) = content.rfind('<') else {
        return content.into();
    };
    let tail = &content[offset..];
    if tail.contains('>') {
        return content.into();
    }
    let name = tail
        .trim_start_matches('<')
        .trim()
        .trim_matches(['|', '｜', '/'])
        .trim()
        .to_ascii_uppercase();
    if ["PAGE", "BLOCK", "FORK", "MERGE", "LEVEL", "REF", "DET"]
        .iter()
        .any(|token| {
            !name.is_empty()
                && (token.starts_with(&name)
                    || name
                        .strip_prefix(token)
                        .is_some_and(|s| s.chars().all(|c| c.is_ascii_digit())))
        })
    {
        content[..offset].trim_end().into()
    } else {
        content.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::parse_layout;

    fn doc(raw: &str) -> LayoutDocument {
        parse_layout(raw, 612.0, 792.0)
    }

    #[test]
    fn boundaries_use_real_numbers_and_preserve_all_blank_pages() {
        let mut d = doc("<PAGE><PAGE><BLOCK>text[0,0,10,10]<FORK>Привет<PAGE><PAGE>");
        for (p, n) in d.pages.iter_mut().zip([5, 7, 9, 12]) {
            p.number = n;
        }
        assert_eq!(
            format_layout_document(&d, ResultFormat::Markdown).unwrap(),
            "<!-- Page 5 -->\n\n<!-- Page 7 -->\n\nПривет\n\n<!-- Page 9 -->\n\n<!-- Page 12 -->"
        );
        assert_eq!(
            format_layout_document(&d, ResultFormat::Text).unwrap(),
            "\u{c}Привет\u{c}\u{c}"
        );
        assert_eq!(
            format_layout_document(&doc("<PAGE><PAGE>"), ResultFormat::Text).unwrap(),
            "\u{c}"
        );
    }

    #[test]
    fn headings_tables_and_entities_use_shared_conversion() {
        let d = doc("<PAGE><BLOCK>title<LEVEL3>[0,0,10,10]<FORK>Заголовок<BLOCK>table[0,0,10,10]<FORK><table><tr><th colspan=\"2\">A &amp; B</th></tr><tr><td rowspan=\"2\">C</td><td>D</td></tr></table>");
        let md = format_layout_document(&d, ResultFormat::Markdown).unwrap();
        assert!(md.contains("### Заголовок"));
        assert!(md.contains("colspan=\"2\""));
        assert!(md.contains("rowspan=\"2\""));
        let text = format_layout_document(&d, ResultFormat::Text).unwrap();
        assert_eq!(text, "Заголовок\n\nA & B\nC\tD");
        let mut deep = d.clone();
        deep.pages[0].blocks[0].level = Some(8);
        assert!(format_layout_document(&deep, ResultFormat::Markdown)
            .unwrap()
            .contains("######## Заголовок"));
    }

    #[test]
    fn text_merge_preserves_page_break_and_nonadjacent_reading_order() {
        let d = doc("<PAGE><BLOCK>cross_text[0,0,10,10]<FORK>Начало<MERGE><BLOCK>text[0,0,10,10]<FORK>колонки<PAGE><PAGE><BLOCK>append_text[0,0,10,10]<FORK>конец");
        assert_eq!(
            format_layout_document(&d, ResultFormat::Text).unwrap(),
            "Начало колонки\u{c}\u{c}конец"
        );
        let md = format_layout_document(&d, ResultFormat::Markdown).unwrap();
        assert!(md.contains("<!-- Page 2 -->\n\n<!-- Page 3 -->"));
        assert!(md.contains("<!-- Continuation of block 1 (page 1) -->\n\nконец"));
        let d = doc("<BLOCK>cross_text[0,0,10,10]<FORK>A<BLOCK>equation[0,0,10,10]<FORK>E<BLOCK>append_text[0,0,10,10]<FORK>B");
        assert_eq!(
            format_layout_document(&d, ResultFormat::Text).unwrap(),
            "A\n\nE\n\nB"
        );
    }

    #[test]
    fn table_groups_merge_locally_but_preserve_cross_page_chunks_and_headers() {
        let table = "<table><tr><th colspan=\"2\">Header</th></tr><tr><td rowspan=\"2\">Cell</td><td>1</td></tr></table>";
        let d = doc(&format!("<PAGE><BLOCK>cross_table[0,0,10,10]<FORK>{table}<BLOCK>append_table[0,0,10,10]<FORK>{table}<PAGE><BLOCK>append_table[0,0,10,10]<FORK>{table}"));
        let md = format_layout_document(&d, ResultFormat::Markdown).unwrap();
        assert_eq!(md.matches("<table>").count(), 2);
        assert_eq!(md.matches("Header").count(), 3);
        assert_eq!(md.matches("rowspan=\"2\"").count(), 3);
        assert!(md.contains("<!-- Continuation of block 2 (page 1) -->"));
        let text = format_layout_document(&d, ResultFormat::Text).unwrap();
        assert_eq!(text.matches("Header").count(), 3);
        assert_eq!(text.matches('\u{c}').count(), 1);
        assert!(!text.contains("<table>"));
    }

    #[test]
    fn incomplete_and_unknown_blocks_keep_available_text_without_model_tokens() {
        let d = doc("<PAGE>Before<BLOCK>alien[2,bad,4,5]<FORK>Unknown<BLOCK>text[0,0,10,10]<FORK>Tail <LEVEL");
        let text = format_layout_document(&d, ResultFormat::Text).unwrap();
        for word in ["Before", "Unknown", "Tail"] {
            assert!(text.contains(word));
        }
        assert!(!text.contains("<LEVEL"));
        assert!(!text.contains("<BLOCK"));
        let mut raw_only = doc("<PAGE>");
        raw_only.pages[0].raw = "<BLOCK>text[broken<FORK>Available".into();
        assert!(format_layout_document(&raw_only, ResultFormat::Text)
            .unwrap()
            .contains("Available"));
        let malformed = doc("<BLOCK><table><tr><td>Still available</td></tr></table>");
        assert_eq!(
            format_layout_document(&malformed, ResultFormat::Text).unwrap(),
            "Still available"
        );
    }

    #[test]
    fn complex_and_incomplete_tables_are_not_destroyed_by_merging() {
        let d = doc("<BLOCK>cross_table[0,0,10,10]<FORK><table><tbody><tr><td>A</td></tr></tbody></table><BLOCK>append_table[0,0,10,10]<FORK><table><tr><td>B");
        let md = format_layout_document(&d, ResultFormat::Markdown).unwrap();
        assert!(md.contains("<tbody><tr><td>A</td></tr></tbody>"));
        assert!(md.ends_with("<table><tr><td>B"));
        let text = format_layout_document(&d, ResultFormat::Text).unwrap();
        assert!(text.contains('A') && text.contains('B'));
        let attributes = doc("<BLOCK>cross_table[0,0,10,10]<FORK><table><tr><td>A</td></tr></table><BLOCK>append_table[0,0,10,10]<FORK><table title=\"x > y\"><tr><td>B</td></tr></table>");
        let md = format_layout_document(&attributes, ResultFormat::Markdown).unwrap();
        assert!(md.ends_with("<table><tr><td>A</td></tr><tr><td>B</td></tr></table>"));
    }

    #[test]
    fn conversion_does_not_require_geometry_or_source_files() {
        let mut d = doc("<PAGE><BLOCK>text[0,0,10,10]<FORK>Hello");
        d.pages[0].width_pt = f32::NAN;
        d.pages[0].blocks[0].bbox.as_mut().unwrap().x2 = -5.0;
        d.pages[0].source_image = Some("/missing/source.png".into());
        d.pages[0].blocks[0].resource = Some("/missing/resource.png".into());
        assert_eq!(
            format_layout_document(&d, ResultFormat::Text).unwrap(),
            "Hello"
        );
        assert!(format_layout_document(&d, ResultFormat::Raw).is_err());
        d.version = 2;
        assert!(format_layout_document(&d, ResultFormat::Text).is_err());
    }

    #[test]
    fn cancellation_stops_between_pages() {
        let d = doc("<PAGE>A<PAGE>B");
        let cancel = std::cell::Cell::new(false);
        let mut seen = Vec::new();
        let result = format_layout_document_with_progress(
            &d,
            ResultFormat::Text,
            &|| cancel.get(),
            &mut |done, total| {
                seen.push((done, total));
                if done == 1 {
                    cancel.set(true);
                }
            },
        );
        assert!(result.unwrap_err().to_string().contains("cancelled"));
        assert_eq!(seen, [(0, 2), (1, 2)]);
    }

    #[test]
    fn atomic_writer_preserves_existing_files_and_removes_cancelled_temporary() {
        let root = tempfile::tempdir().unwrap();
        let output = root.path().join("result.txt");
        write_layout_text_output(&output, "original", &|| false).unwrap();
        let error = write_layout_text_output(&output, "replacement", &|| false).unwrap_err();
        assert_eq!(
            error.downcast_ref::<std::io::Error>().unwrap().kind(),
            std::io::ErrorKind::AlreadyExists
        );
        assert_eq!(std::fs::read_to_string(output).unwrap(), "original");
        let cancelled = root.path().join("cancelled.txt");
        let checks = std::cell::Cell::new(0);
        let error = write_layout_text_output(&cancelled, "not published", &|| {
            checks.set(checks.get() + 1);
            checks.get() == 2 // Cancel after the temporary has been written/synced.
        })
        .unwrap_err();
        assert!(error.to_string().contains("cancelled"));
        assert!(!cancelled.exists());
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1);
    }
}
