//! Conservative counterpart to pdf_export's HTML5 table reader. HTML5 recovery
//! is useful for rendering, but cannot prove a fragment safe to splice: validate
//! explicit balanced markup first, then use the same scraper cell/row model.
use scraper::{ElementRef, Html, Selector};
use std::ops::Range;

struct Table<'a> {
    html: &'a str,
    opening: &'a str,
    thead: Option<&'a str>,
    tbody: Option<&'a str>,
    rows: Vec<Range<usize>>,
    insert: usize,
    columns: usize,
    headers: usize,
}

pub(super) fn merge(first: &str, second: &str) -> Option<String> {
    let first = parse(first.trim())?;
    let second = parse(second.trim())?;
    if first.columns != second.columns
        || first.opening != second.opening
        || first.thead != second.thead
        || first.tbody != second.tbody
    {
        return None;
    }
    let skip = if second.headers == 0 {
        0
    } else {
        // Explicit continuation + identical full header markup + same schema.
        // Never dedup a body row just because it resembles an earlier row.
        if first.headers != second.headers
            || second.headers == second.rows.len()
            || !(0..second.headers)
                .all(|i| first.html[first.rows[i].clone()] == second.html[second.rows[i].clone()])
        {
            return None;
        }
        second.headers
    };
    let mut merged = String::from(&first.html[..first.insert]);
    for row in &second.rows[skip..] {
        merged.push_str(&second.html[row.clone()]);
    }
    merged.push_str(&first.html[first.insert..]);
    Some(merged)
}

fn parse(html: &str) -> Option<Table<'_>> {
    let mut table = strict_structure(html)?;
    let fragment = Html::parse_fragment(html);
    let rows_selector = Selector::parse("tr").unwrap();
    let rows: Vec<_> = fragment.select(&rows_selector).collect();
    if rows.len() != table.rows.len() || rows.is_empty() {
        return None;
    }
    let mut body_seen = false;
    for row in rows {
        let cells: Vec<_> = row
            .children()
            .filter_map(ElementRef::wrap)
            .filter(|e| matches!(e.value().name(), "td" | "th"))
            .collect();
        if cells.is_empty()
            || cells
                .iter()
                .any(|c| c.value().attr("rowspan").is_some() || c.value().attr("colspan").is_some())
        {
            return None;
        }
        if table.columns == 0 {
            table.columns = cells.len();
        } else if table.columns != cells.len() {
            return None;
        }
        let in_head = row
            .parent()
            .and_then(ElementRef::wrap)
            .is_some_and(|p| p.value().name() == "thead");
        let header = in_head || cells.iter().all(|c| c.value().name() == "th");
        if header {
            if body_seen {
                return None; // Mid-table headers are not a simple continuation.
            }
            table.headers += 1;
        } else {
            body_seen = true;
        }
    }
    Some(table)
}

// Preserve original bytes, not HTML5's repaired/serialized representation.
// Restrict the outer grammar to table / optional thead / optional tbody / rows.
// Inline markup is allowed inside cells only, with explicit balanced tags.
fn strict_structure(html: &str) -> Option<Table<'_>> {
    let mut table = Table {
        html,
        opening: "",
        thead: None,
        tbody: None,
        rows: Vec::new(),
        insert: 0,
        columns: 0,
        headers: 0,
    };
    let mut stack: Vec<String> = Vec::new();
    let mut pos = 0;
    let mut row_start = 0;
    let mut direct_rows = false;
    while let Some(relative) = html[pos..].find('<') {
        let start = pos + relative;
        let in_cell = stack.iter().any(|n| matches!(n.as_str(), "td" | "th"));
        if !in_cell && !html[pos..start].trim().is_empty() {
            return None;
        }
        let end = tag_end(html, start)?;
        let inside = html[start + 1..end - 1].trim();
        let closing = inside.starts_with('/');
        let inside = inside.strip_prefix('/').unwrap_or(inside).trim();
        let name_end = inside
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '-')
            .unwrap_or(inside.len());
        let name = inside[..name_end].to_ascii_lowercase();
        if name.is_empty()
            || inside[name_end..]
                .chars()
                .next()
                .is_some_and(|c| !c.is_ascii_whitespace() && c != '/')
        {
            return None; // Includes comments/declarations; keep such chunks whole.
        }
        if closing {
            if !inside[name_end..].trim().is_empty() || stack.pop()? != name {
                return None;
            }
            match name.as_str() {
                "tr" => table.rows.push(row_start..end),
                "tbody" => table.insert = start,
                "table" if table.tbody.is_none() => table.insert = start,
                _ => {}
            }
        } else {
            let parent = stack.last().map(String::as_str);
            match name.as_str() {
                "table" if parent.is_none() && start == 0 && table.opening.is_empty() => {
                    table.opening = &html[start..end];
                }
                "thead"
                    if parent == Some("table")
                        && table.thead.is_none()
                        && table.tbody.is_none()
                        && table.rows.is_empty() =>
                {
                    table.thead = Some(&html[start..end]);
                }
                "tbody" if parent == Some("table") && table.tbody.is_none() && !direct_rows => {
                    table.tbody = Some(&html[start..end]);
                }
                "tr" if matches!(parent, Some("table" | "thead" | "tbody")) => {
                    if parent == Some("table") {
                        if table.tbody.is_some() {
                            return None;
                        }
                        direct_rows = true;
                    }
                    row_start = start;
                }
                "td" | "th" if parent == Some("tr") => {}
                "table" | "thead" | "tbody" | "tfoot" | "caption" | "colgroup" | "col" | "tr"
                | "td" | "th" => return None,
                _ if !in_cell => return None,
                _ => {}
            }
            if matches!(name.as_str(), "br" | "img" | "hr" | "wbr" | "input") {
                // HTML void elements have no closing tag.
            } else if inside.ends_with('/') {
                return None;
            } else {
                stack.push(name);
            }
        }
        pos = end;
    }
    (stack.is_empty()
        && html[pos..].trim().is_empty()
        && !table.opening.is_empty()
        && table.insert > 0)
        .then_some(table)
}

fn tag_end(html: &str, start: usize) -> Option<usize> {
    let mut quote = None;
    for (offset, ch) in html[start + 1..].char_indices() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            }
        } else if matches!(ch, '\'' | '"') {
            quote = Some(ch);
        } else if ch == '>' {
            return Some(start + offset + 2);
        } else if ch == '<' {
            return None;
        }
    }
    None
}
