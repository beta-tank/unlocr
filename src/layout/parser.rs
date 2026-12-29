//! Loss-tolerant Unlimited-OCR 2 parser. Physical blocks are never coalesced.
//!
//! Syntax and continuation rules follow Baidu's process_unlimitedOCR2.py at
//! 64e6f066023b305ab03860603a9cf358a8b70148. Unlike its Markdown converter,
//! this parser retains empty pages, HTML, unknown labels and damaged text.
//! Explicit same-level cross_title/append_title chains are also supported;
//! unlike benchmark normalization, plain unrelated titles are never combined.
use super::{BoundingBox, LayoutBlock, LayoutDiagnostic, LayoutDocument, LayoutPage};
use std::collections::{HashMap, HashSet};

const LABELS: &[&str] = &[
    "text",
    "title",
    "header",
    "footer",
    "page_number",
    "image",
    "figure",
    "picture",
    "chart",
    "img",
    "seal",
    "table",
    "image_caption",
    "image_footnote",
    "page_footnote",
    "equation",
    "ref_text",
    "aside_text",
    "algorithm",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Token {
    Page,
    Block,
    Fork,
    Merge,
    Level,
    Det,
    Ref,
}

struct Tag<'a> {
    token: Token,
    end: usize,
    closing: bool,
    argument: &'a str,
}

// Recognize only structural tags: arbitrary HTML in table/text content is opaque.
fn tag(text: &str) -> Option<Tag<'_>> {
    let rest = text.strip_prefix('<')?;
    let end = rest.find('>')?;
    let inner = rest[..end].trim();
    let inner = inner.trim_matches(['|', '｜']).trim();
    let closing = inner.starts_with('/');
    let inner = inner.trim_start_matches('/').trim();
    let name_end = inner
        .find(|c: char| !c.is_ascii_alphabetic())
        .unwrap_or(inner.len());
    let (name, argument) = inner.split_at(name_end);
    let argument = argument.trim();
    let token = if name.eq_ignore_ascii_case("PAGE") {
        Token::Page
    } else if name.eq_ignore_ascii_case("BLOCK") {
        Token::Block
    } else if name.eq_ignore_ascii_case("FORK") {
        Token::Fork
    } else if name.eq_ignore_ascii_case("MERGE") {
        Token::Merge
    } else if name.eq_ignore_ascii_case("LEVEL") {
        Token::Level
    } else if name.eq_ignore_ascii_case("det") {
        Token::Det
    } else if name.eq_ignore_ascii_case("ref") {
        Token::Ref
    } else {
        return None;
    };
    if !argument.is_empty()
        && (!matches!(token, Token::Page | Token::Level)
            || !argument.chars().all(|c| c.is_ascii_digit()))
    {
        return None;
    }
    Some(Tag {
        token,
        end: end + 2,
        closing,
        argument,
    })
}

// Upstream tolerates `<LEVEL2}` and `<LEVEL2[bbox]` as damaged metadata.
// Keep this recovery header-only so a truncated token in body text stays visible.
fn damaged_level(text: &str) -> Option<(&str, usize)> {
    let rest = text.strip_prefix('<')?.trim_start();
    let rest = rest.strip_prefix('/').unwrap_or(rest).trim_start();
    let name = rest.get(..5)?;
    if !name.eq_ignore_ascii_case("LEVEL") {
        return None;
    }
    let rest = rest[5..].trim_start();
    let count = rest.bytes().take_while(u8::is_ascii_digit).count();
    if count == 0 {
        return None;
    }
    let argument = &rest[..count];
    let tail = rest[count..].trim_start();
    if !tail.starts_with(['}', '[']) {
        return None;
    }
    let end = text.len() - tail.len() + usize::from(tail.starts_with('}'));
    Some((argument, end))
}

fn base(kind: &str) -> &str {
    kind.strip_prefix("cross_")
        .or_else(|| kind.strip_prefix("append_"))
        .unwrap_or(kind)
}

fn known(kind: &str) -> bool {
    LABELS.contains(&base(kind))
}

fn diagnostic(
    doc: &mut LayoutDocument,
    page: usize,
    block: Option<usize>,
    code: &str,
    message: &str,
) {
    doc.diagnostics.push(LayoutDiagnostic {
        page: Some(page),
        block,
        code: code.into(),
        message: message.into(),
    });
}

/// Parse official, suppressed-token (bare `label[bbox]`) and legacy ref/det
/// markup. IDs are document-global and 1-based; page numbers reflect physical
/// separators, not numbers embedded in PAGE tags. `raw` preserves each exact
/// page segment excluding its PAGE marker. Empty input represents one blank page.
/// Invalid page sizes fall back to A4 points and produce a diagnostic.
pub fn parse_layout(raw: &str, width_pt: f32, height_pt: f32) -> LayoutDocument {
    let mut doc = LayoutDocument::default();
    let (width_pt, height_pt) =
        if width_pt.is_finite() && width_pt > 0.0 && height_pt.is_finite() && height_pt > 0.0 {
            (width_pt, height_pt)
        } else {
            diagnostic(
                &mut doc,
                1,
                None,
                "invalid_page_size",
                "Invalid page size; using A4 (595.276 × 841.89 pt).",
            );
            (595.276, 841.89)
        };
    let mut segments = Vec::new();
    let mut start = 0;
    let mut saw_page = false;
    for (offset, ch) in raw.char_indices() {
        if ch != '<' {
            continue;
        }
        if let Some(t) = tag(&raw[offset..]) {
            if t.token == Token::Page {
                // A leading PAGE introduces page 1, rather than an extra blank page.
                if saw_page
                    || !super::framing::strip_start(&raw[start..offset])
                        .trim()
                        .is_empty()
                {
                    segments.push(&raw[start..offset]);
                }
                saw_page = true;
                start = offset + t.end;
            }
        }
    }
    segments.push(&raw[start..]);
    let mut next_id = 1;
    for (index, segment) in segments.into_iter().enumerate() {
        let number = index + 1;
        let blocks = parse_page(segment, number, &mut next_id, &mut doc);
        doc.pages.push(LayoutPage {
            number,
            width_pt,
            height_pt,
            raw: segment.into(),
            blocks,
            source_image: None,
        });
    }
    link_continuations(&mut doc);
    doc
}

struct Header {
    end: usize,
    kind: String,
    level: Option<u8>,
    bbox: Option<BoundingBox>,
    retained: String,
    issues: Vec<(&'static str, &'static str)>,
}

fn skip_space(text: &str, offset: &mut usize) {
    *offset += text[*offset..].len() - text[*offset..].trim_start().len();
}

fn label(text: &str) -> (&str, usize) {
    let end = text
        .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .unwrap_or(text.len());
    (&text[..end], end)
}

// At a bare boundary require a known label and actual bbox. Explicit BLOCK/ref/
// det markers also accept unknown and damaged metadata so content is not lost.
fn header(text: &str, bare_allowed: bool) -> Option<Header> {
    let mut pos = 0;
    let opening = tag(text)
        .filter(|t| !t.closing && matches!(t.token, Token::Block | Token::Ref | Token::Det));
    let explicit = opening.is_some();
    let ref_form = opening.as_ref().is_some_and(|t| t.token == Token::Ref);
    if let Some(t) = opening {
        pos = t.end;
    }
    if !explicit && !bare_allowed {
        return None;
    }
    skip_space(text, &mut pos);
    let (name, len) = label(&text[pos..]);
    let kind = name.to_ascii_lowercase();
    if name.is_empty() {
        return None;
    }
    pos += len;
    let mut h = Header {
        end: pos,
        kind,
        level: None,
        bbox: None,
        retained: String::new(),
        issues: Vec::new(),
    };
    if !known(&h.kind) {
        if !explicit {
            return None;
        }
        h.issues
            .push(("unknown_kind", "Unknown block kind retained verbatim."));
    }
    let mut saw_bbox = false;
    // LEVEL and bbox may appear in either order. Legacy ref closes before det.
    loop {
        skip_space(text, &mut pos);
        if let Some((argument, end)) = damaged_level(&text[pos..]) {
            h.level = argument.parse::<u8>().ok().filter(|n| *n > 0);
            h.issues.push((
                "malformed_level",
                "Recovered heading level from a damaged LEVEL tag.",
            ));
            if h.level.is_none() {
                h.issues
                    .push(("invalid_level", "Heading level is zero or exceeds 255."));
            }
            pos += end;
            continue;
        }
        if let Some(t) = tag(&text[pos..]) {
            match t.token {
                Token::Level => {
                    h.level = t.argument.parse::<u8>().ok().filter(|n| *n > 0);
                    if h.level.is_none() {
                        h.issues.push((
                            "invalid_level",
                            "Heading level is missing, zero or exceeds 255.",
                        ));
                    }
                    pos += t.end;
                    continue;
                }
                Token::Ref if t.closing => {
                    pos += t.end;
                    continue;
                }
                Token::Det if ref_form || t.closing => {
                    pos += t.end;
                    continue;
                }
                Token::Fork if !t.closing => {
                    pos += t.end;
                    break;
                }
                _ => {}
            }
        }
        if !saw_bbox && text[pos..].starts_with('[') {
            saw_bbox = true;
            // Legacy nested [[bbox], [bbox]] is represented by its enclosing box.
            let mut depth = 0;
            let mut end = None;
            for (i, ch) in text[pos..].char_indices() {
                if ch == '[' {
                    depth += 1;
                }
                if ch == ']' {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(pos + i + 1);
                        break;
                    }
                }
                if ch == '\n' || ch == '<' {
                    break;
                }
            }
            if let Some(end) = end {
                let bbox_text = &text[pos..end];
                h.bbox = parse_bbox(bbox_text, &mut h.issues);
                if h.bbox.is_none() {
                    h.retained.push_str(bbox_text);
                }
                pos = end;
                continue;
            }
            h.issues.push((
                "invalid_bbox",
                "Unterminated bounding box retained as content.",
            ));
        }
        break;
    }
    if !explicit && !saw_bbox {
        return None;
    }
    if h.bbox.is_none() && !saw_bbox {
        h.issues
            .push(("missing_bbox", "Block has no bounding box."));
    }
    h.end = pos;
    Some(h)
}

fn parse_bbox(text: &str, issues: &mut Vec<(&'static str, &'static str)>) -> Option<BoundingBox> {
    let nested = text.trim_start().starts_with("[[");
    let values: Result<Vec<f32>, _> = text
        .split([',', '，', '[', ']'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::parse::<f32>)
        .collect();
    let Ok(values) = values else {
        issues.push((
            "invalid_bbox",
            "Non-numeric bounding box retained as content.",
        ));
        return None;
    };
    if values.len() < 4 || values.iter().any(|v| !v.is_finite()) {
        issues.push((
            "invalid_bbox",
            "Bounding box needs four finite coordinates.",
        ));
        return None;
    }
    let mut b = BoundingBox {
        x1: values[0],
        y1: values[1],
        x2: values[2],
        y2: values[3],
    };
    if nested && values.len() > 4 && values.len() % 4 == 0 {
        for v in values.as_chunks::<4>().0.iter().skip(1) {
            if v[2] <= v[0] || v[3] <= v[1] {
                issues.push((
                    "invalid_bbox",
                    "Legacy region has reversed or empty coordinates.",
                ));
                return None;
            }
            b.x1 = b.x1.min(v[0]);
            b.y1 = b.y1.min(v[1]);
            b.x2 = b.x2.max(v[2]);
            b.y2 = b.y2.max(v[3]);
        }
        issues.push((
            "multiple_bboxes",
            "Legacy regions represented by their enclosing bounding box.",
        ));
    } else if values.len() > 4 {
        issues.push((
            "extra_bbox_coordinates",
            "Only the first four bounding box coordinates are used.",
        ));
    }
    if values[2] <= values[0] || values[3] <= values[1] {
        issues.push(("invalid_bbox", "Bounding box is reversed or has zero area."));
        return None;
    }
    if [b.x1, b.y1, b.x2, b.y2]
        .iter()
        .any(|v| !(0.0..=1000.0).contains(v))
    {
        issues.push(("clipped_bbox", "Bounding box clipped to 0..1000."));
    }
    b.x1 = b.x1.clamp(0.0, 1000.0);
    b.y1 = b.y1.clamp(0.0, 1000.0);
    b.x2 = b.x2.clamp(0.0, 1000.0);
    b.y2 = b.y2.clamp(0.0, 1000.0);
    if b.x2 <= b.x1 || b.y2 <= b.y1 {
        issues.push(("invalid_bbox", "Clipped bounding box has zero area."));
        return None;
    }
    Some(b)
}

fn clean_content(text: &str) -> (String, bool) {
    let mut content = String::new();
    let mut merge = false;
    let mut pos = 0;
    while pos < text.len() {
        if let Some(t) = tag(&text[pos..]) {
            merge |= t.token == Token::Merge;
            if !t.closing && matches!(t.token, Token::Block | Token::Ref | Token::Det) {
                // A valid header would already have been consumed. Preserve
                // malformed opening markers rather than deleting their text.
                content.push_str(&text[pos..pos + t.end]);
            }
            pos += t.end;
        } else {
            let ch = text[pos..].chars().next().unwrap();
            content.push(ch);
            pos += ch.len_utf8();
        }
    }
    (content.trim().into(), merge)
}

fn parse_page(
    text: &str,
    page: usize,
    next_id: &mut usize,
    doc: &mut LayoutDocument,
) -> Vec<LayoutBlock> {
    // Work on a derived view of the physical page. LayoutPage.raw above must
    // retain the exact segment, including visible --special framing tokens.
    // Do this before finding headers, not once per block: a marker quoted in
    // an earlier block is ordinary content, not a response terminator.
    let text = super::framing::strip(text);
    let mut headers = Vec::new();
    let mut pos = 0;
    let mut bare_allowed = true;
    while pos < text.len() {
        if let Some(h) = header(&text[pos..], bare_allowed) {
            let end = pos + h.end;
            headers.push((pos, h));
            pos = end;
            bare_allowed = true;
            continue;
        }
        if let Some(t) = tag(&text[pos..]) {
            if !t.closing && matches!(t.token, Token::Block | Token::Ref | Token::Det) {
                diagnostic(
                    doc,
                    page,
                    None,
                    "invalid_block",
                    "Block marker without a readable label retained as content.",
                );
            }
            bare_allowed = t.token == Token::Fork;
            pos += t.end;
        } else {
            let ch = text[pos..].chars().next().unwrap();
            if ch == '\n' {
                bare_allowed = true;
            } else if !ch.is_whitespace() {
                bare_allowed = false;
            }
            pos += ch.len_utf8();
        }
    }
    let mut blocks = Vec::new();
    let pre_end = headers.first().map_or(text.len(), |(start, _)| *start);
    let (pre, mut merge_previous) = clean_content(&text[..pre_end]);
    if !pre.is_empty() {
        let id = *next_id;
        *next_id += 1;
        diagnostic(
            doc,
            page,
            Some(id),
            "unstructured_text",
            "Text outside a recognized block retained without geometry.",
        );
        blocks.push(LayoutBlock {
            id,
            kind: "__raw__".into(),
            level: None,
            bbox: None,
            content: pre,
            continuation_of: None,
            resource: None,
        });
    }
    for (index, (start, h)) in headers.iter().enumerate() {
        let id = *next_id;
        *next_id += 1;
        let end = headers.get(index + 1).map_or(text.len(), |(s, _)| *s);
        let (body, merge_next) = clean_content(&text[start + h.end..end]);
        let content = if h.retained.is_empty() {
            body
        } else {
            format!("{}{}", h.retained, body)
        };
        for (code, message) in &h.issues {
            diagnostic(doc, page, Some(id), code, message);
        }
        let continuation_of = if merge_previous {
            let previous: Option<&LayoutBlock> = blocks.last();
            if let Some(previous) = previous.filter(|b| mergeable(&b.kind) && mergeable(&h.kind)) {
                Some(previous.id)
            } else {
                diagnostic(
                    doc,
                    page,
                    Some(id),
                    "unresolved_merge",
                    "MERGE has no compatible preceding text/title block on this page.",
                );
                None
            }
        } else {
            None
        };
        blocks.push(LayoutBlock {
            id,
            kind: h.kind.clone(),
            level: h.level,
            bbox: h.bbox,
            content,
            continuation_of,
            resource: None,
        });
        merge_previous = merge_next;
    }
    if merge_previous {
        diagnostic(
            doc,
            page,
            blocks.last().map(|b| b.id),
            "dangling_merge",
            "Trailing MERGE has no following block on this page.",
        );
    }
    // Truncated tags stay visible in content rather than being silently stripped.
    if text.rfind('<').is_some_and(|i| !text[i..].contains('>')) {
        diagnostic(
            doc,
            page,
            blocks.last().map(|b| b.id),
            "truncated_markup",
            "Unterminated tag retained as content.",
        );
    }
    blocks
}

fn mergeable(kind: &str) -> bool {
    matches!(base(kind), "title" | "text")
}

fn link_continuations(doc: &mut LayoutDocument) {
    let table_pages: HashSet<usize> = doc
        .pages
        .iter()
        .filter(|p| p.blocks.iter().any(|b| base(&b.kind) == "table"))
        .map(|p| p.number)
        .collect();
    let mut tails: HashMap<String, (usize, usize, Option<u8>)> = HashMap::new();
    let mut issues = Vec::new();
    let mut additional_edges = Vec::new();
    for page in &mut doc.pages {
        for block in &mut page.blocks {
            let kind = base(&block.kind);
            if !matches!(kind, "text" | "table" | "title") {
                if block.kind.starts_with("append_") {
                    issues.push((
                        page.number,
                        block.id,
                        "Unsupported continuation kind retained without a link.",
                    ));
                }
                continue;
            }
            if block.kind.starts_with("append_") {
                let tail = tails
                    .get(kind)
                    .copied()
                    .filter(|(_, previous_page, level)| {
                        (kind != "table"
                            || !(previous_page + 1..page.number).any(|p| table_pages.contains(&p)))
                            && (kind != "title" || *level == block.level)
                    });
                if let Some((id, _, _)) = tail {
                    if block.continuation_of.is_none() {
                        block.continuation_of = Some(id);
                    } else {
                        additional_edges.push((block.id, id));
                    }
                    tails.insert(kind.into(), (block.id, page.number, block.level));
                } else {
                    tails.remove(kind);
                    issues.push((
                        page.number,
                        block.id,
                        "append block has no compatible open continuation chain.",
                    ));
                }
            } else if block.kind.starts_with("cross_") || kind == "table" {
                // Same-level explicit cross_title/append_title is a fidelity
                // extension to upstream's text/table chains. Plain titles never
                // open a chain and different heading levels never auto-link.
                tails.insert(kind.into(), (block.id, page.number, block.level));
            }
        }
    }
    for (page, id, message) in issues {
        diagnostic(doc, page, Some(id), "unresolved_continuation", message);
    }
    // MERGE and append can describe two edges for one block. The contract has
    // one predecessor field, so join their roots into an acyclic spanning tree
    // instead of silently dropping either logical grouping (upstream union-find).
    let mut parents: Vec<_> = doc
        .pages
        .iter()
        .flat_map(|p| p.blocks.iter().map(|b| b.continuation_of))
        .collect();
    for (a, b) in additional_edges {
        let root = |mut id: usize, parents: &[Option<usize>]| {
            while let Some(previous) = parents[id - 1] {
                id = previous;
            }
            id
        };
        let a = root(a, &parents);
        let b = root(b, &parents);
        if a != b {
            parents[a.max(b) - 1] = Some(a.min(b));
        }
    }
    for block in doc.pages.iter_mut().flat_map(|p| &mut p.blocks) {
        block.continuation_of = parents[block.id - 1];
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
