//! Logical text export; the version 1 physical document is never modified.
use super::{
    convert::{base, clean_damaged_markers, conversion_pages, join_block, root},
    LayoutBlock, LayoutDocument,
};
use crate::{output::clean_layout_content, Res, ResultFormat};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

mod table;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogicalExport {
    pub text: String,
    pub source_spans: Vec<LogicalSourceSpan>,
}

/// A physical contribution to an emitted logical group, not a character-level
/// alignment. All contributions to a group share its full output byte range.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogicalSourceSpan {
    /// Zero-based emitted group index. None records a physical page with no
    /// blocks, using a zero-width anchor at the preceding group's end (or zero).
    /// Blank pages do not interrupt a linked group; its end can be after the blank.
    pub output_group: Option<usize>,
    /// Inclusive UTF-8 byte offset in LogicalExport::text (excludes separators).
    pub output_start: usize,
    /// Exclusive UTF-8 byte offset. Empty/cleaned-away groups have zero width.
    pub output_end: usize,
    /// Stored physical page number, not an inferred sequential PDF page number.
    pub source_page: usize,
    /// Zero-based position in LayoutDocument::pages, disambiguating page numbers.
    pub source_page_index: usize,
    /// IDs from the original physical page in reading order. Empty for blanks
    /// and raw-only imports: temporary parser IDs are not physical source IDs.
    pub block_ids: Vec<usize>,
}

struct Group {
    block: LayoutBlock,
    root: usize,
    sources: Vec<(usize, Vec<usize>)>,
}

/// Export a v1 document as logical Markdown or plaintext with source provenance.
///
/// Only existing `continuation_of` edges define groups (including cross/append
/// and MERGE edges resolved by the parser). Labels or similar text alone never
/// create links, so callers must globally remap IDs across independent windows.
/// Within a connected group, only consecutive blocks in physical reading order
/// are joined; intervening blocks are never moved. Blank pages do not break a
/// run and are retained as zero-width source metadata, not page separators.
/// Text joins use the physical converter's word/punctuation boundary rules;
/// titles join only with titles at the same level. Mixed kinds stay separate.
/// The parser resolves explicit cross_title/append_title chains at equal levels;
/// MERGE remains page-local, and never implies an unmarked page-boundary link.
///
/// Complete rectangular, span-free HTML tables with matching column counts and
/// wrapper attributes can merge. Repeated explicit headers must match exactly;
/// td-only body rows are never guessed to be headers. Spans, optional/missing
/// closing tags, nested tables and unsupported structures stay as separate
/// chunks, preserving Markdown HTML. Plaintext uses the shared lossy renderer.
/// No page/source comments are injected, including into malformed table chunks.
///
/// Geometry/resources are not loaded. Raw-only pages are parsed independently;
/// cross-page raw links cannot be reconstructed here. Raw export is unsupported:
/// retain the original LayoutDocument/raw responses for lossless recovery.
pub fn format_logical_document(doc: &LayoutDocument, format: ResultFormat) -> Res<LogicalExport> {
    if doc.version != 1 {
        return Err(format!("Unsupported layout document version {}", doc.version).into());
    }
    if format == ResultFormat::Raw {
        return Err("Logical layout conversion supports Markdown or plaintext, not Raw".into());
    }
    let pages = conversion_pages(doc, &|| false)?;
    let mut ids = HashMap::new();
    for (index, block) in pages.iter().flatten().enumerate() {
        if ids.insert(block.id, index).is_some() {
            return Err(format!("Duplicate layout block id {}", block.id).into());
        }
    }
    let mut roots: Vec<_> = (0..ids.len()).collect();
    for block in pages.iter().flatten() {
        if let Some(previous) = block.continuation_of.and_then(|id| ids.get(&id)) {
            let a = root(ids[&block.id], &mut roots);
            let b = root(*previous, &mut roots);
            roots[a] = b;
        }
    }

    let mut groups: Vec<Group> = Vec::new();
    let mut blanks = Vec::new();
    for (page_index, blocks) in pages.iter().enumerate() {
        if blocks.is_empty() {
            blanks.push((page_index, groups.len().checked_sub(1)));
        }
        for block in blocks {
            let group_root = root(ids[&block.id], &mut roots);
            let source_id = (!doc.pages[page_index].blocks.is_empty()).then_some(block.id);
            if let Some(previous) = groups.last_mut() {
                if previous.root == group_root && join(&mut previous.block, block) {
                    if let Some((_, block_ids)) = previous
                        .sources
                        .last_mut()
                        .filter(|(index, _)| *index == page_index)
                    {
                        block_ids.extend(source_id);
                    } else {
                        previous
                            .sources
                            .push((page_index, source_id.into_iter().collect()));
                    }
                    continue;
                }
            }
            groups.push(Group {
                block: block.clone(),
                root: group_root,
                sources: vec![(page_index, source_id.into_iter().collect())],
            });
        }
    }

    let mut export = LogicalExport {
        text: String::new(),
        source_spans: Vec::new(),
    };
    let mut ends = Vec::new();
    for (index, group) in groups.into_iter().enumerate() {
        let mut content = clean_layout_content(
            &clean_damaged_markers(&group.block.content),
            format == ResultFormat::Text,
        );
        if !content.trim().is_empty() {
            if base(&group.block.kind) == "title" && format == ResultFormat::Markdown {
                content = format!(
                    "{} {}",
                    "#".repeat(usize::from(group.block.level.unwrap_or(1).max(1))),
                    content.trim()
                );
            }
            if !export.text.is_empty() {
                export.text.push_str("\n\n");
            }
        } else {
            content.clear();
        }
        let start = export.text.len();
        export.text.push_str(&content);
        let end = export.text.len();
        ends.push(end);
        for (page_index, block_ids) in group.sources {
            export.source_spans.push(LogicalSourceSpan {
                output_group: Some(index),
                output_start: start,
                output_end: end,
                source_page: doc.pages[page_index].number,
                source_page_index: page_index,
                block_ids,
            });
        }
    }
    for (page_index, preceding) in blanks {
        let offset = preceding.map_or(0, |group| ends[group]);
        export.source_spans.push(LogicalSourceSpan {
            output_group: None,
            output_start: offset,
            output_end: offset,
            source_page: doc.pages[page_index].number,
            source_page_index: page_index,
            block_ids: Vec::new(),
        });
    }
    // Metadata follows physical reading order, even when a group crosses blanks.
    export
        .source_spans
        .sort_by_key(|s| (s.source_page_index, s.output_group));
    Ok(export)
}

fn join(previous: &mut LayoutBlock, block: &LayoutBlock) -> bool {
    if base(&previous.kind) == "table" && base(&block.kind) == "table" {
        if let Some(merged) = table::merge(&previous.content, &block.content) {
            previous.content = merged;
            return true;
        }
        false
    } else {
        join_block(previous, block)
    }
}

#[cfg(test)]
mod tests;
