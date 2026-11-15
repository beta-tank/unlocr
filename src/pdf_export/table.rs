use super::{
    cancelled, diagnostic,
    text::{self, Fonts},
    BoxRect,
};
use crate::{
    layout::{LayoutBlock, LayoutDiagnostic, LayoutPage},
    Res,
};
use krilla::{geom::PathBuilder, paint::Stroke, surface::Surface};
use scraper::{ElementRef, Html, Selector};

#[derive(Debug)]
struct Cell {
    row: usize,
    col: usize,
    rows: usize,
    cols: usize,
    text: String,
}

/// HTML5 parsing handles entities, optional tbody and omitted closing td tags.
/// A bounded occupancy grid makes row/column spans deterministic, with no CSS or
/// browser runtime. Each physical continuation table stays on its original page.
fn parse(html: &str) -> Res<(usize, usize, Vec<Cell>, bool)> {
    let fragment = Html::parse_fragment(html);
    let selector = Selector::parse("table").unwrap();
    let table = fragment
        .select(&selector)
        .next()
        .ok_or("Table block contains no HTML table")?;
    if table.select(&selector).next().is_some() {
        return Err("Nested HTML tables cannot be reconstructed".into());
    }
    let rows_selector = Selector::parse("tr").unwrap();
    let rows: Vec<_> = table.select(&rows_selector).collect();
    if rows.is_empty() || rows.len() > 256 {
        return Err("HTML table requires 1..=256 rows".into());
    }
    let mut occupied = vec![vec![false; 256]; rows.len()];
    let mut cells = Vec::new();
    let mut columns = 0;
    let mut clamped = false;
    for (r, row) in rows.iter().enumerate() {
        let mut c = 0;
        for cell in row
            .children()
            .filter_map(ElementRef::wrap)
            .filter(|e| matches!(e.value().name(), "td" | "th"))
        {
            let span = |name: &str| -> Res<usize> {
                cell.value()
                    .attr(name)
                    .unwrap_or("1")
                    .parse::<usize>()
                    .map_err(|_| format!("Invalid table {name}").into())
            };
            let cs = span("colspan")?;
            let rs = span("rowspan")?;
            if cs == 0 || cs > 256 || rs > 65_534 {
                return Err("HTML table span exceeds supported bounds".into());
            }
            let rs = if rs == 0 {
                // HTML rowspan=0 means the remainder of the row group.
                let group = row.parent().map(|n| n.id());
                rows[r..]
                    .iter()
                    .take_while(|other| other.parent().map(|n| n.id()) == group)
                    .count()
            } else {
                if rs > rows.len() - r {
                    clamped = true;
                }
                rs.min(rows.len() - r)
            };
            while c < 256 && occupied[r][c] {
                c += 1;
            }
            if c + cs > 256 {
                return Err("HTML table exceeds 256 columns".into());
            }
            for line in &mut occupied[r..r + rs] {
                if line[c..c + cs].iter().any(|v| *v) {
                    return Err("Overlapping HTML table spans".into());
                }
                line[c..c + cs].fill(true);
            }
            let mut content = String::new();
            for node in cell.descendants() {
                if let Some(t) = node.value().as_text() {
                    content.push_str(t);
                } else if let Some(e) = node.value().as_element() {
                    if matches!(e.name(), "br" | "p" | "div") {
                        content.push('\n');
                    }
                }
            }
            cells.push(Cell {
                row: r,
                col: c,
                rows: rs,
                cols: cs,
                text: content.trim().to_owned(),
            });
            c += cs;
            columns = columns.max(c);
        }
    }
    if cells.is_empty() {
        return Err("HTML table has no cells".into());
    }
    Ok((rows.len(), columns, cells, clamped))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render(
    surface: &mut Surface<'_>,
    fonts: &Fonts,
    page: &LayoutPage,
    block: &LayoutBlock,
    rect: BoxRect,
    diagnostics: &mut Vec<LayoutDiagnostic>,
    should_cancel: &dyn Fn() -> bool,
) -> Res<()> {
    let (rows, cols, cells, clamped) = parse(&block.content)
        .map_err(|e| format!("Page {} block {}: {e}", page.number, block.id))?;
    if clamped {
        diagnostic(
            diagnostics,
            page,
            block,
            "table_span_clamped",
            "A rowspan exceeded the available rows and was limited to the physical table.",
        );
    }
    diagnostic(diagnostics, page, block, "table_geometry_approximation", "Cell spans preserved; column widths and row heights inferred uniformly because OCR HTML does not provide physical cell geometry. CSS is not applied.");
    let cw = rect.w / cols as f32;
    let rh = rect.h / rows as f32;
    for cell in cells {
        cancelled(should_cancel)?;
        let x = rect.x + cell.col as f32 * cw;
        let y = rect.y + cell.row as f32 * rh;
        let w = cell.cols as f32 * cw;
        let h = cell.rows as f32 * rh;
        let mut path = PathBuilder::new();
        path.move_to(x, y);
        path.line_to(x + w, y);
        path.line_to(x + w, y + h);
        path.line_to(x, y + h);
        path.close();
        surface.set_fill(None);
        surface.set_stroke(Some(Stroke {
            width: 0.4_f32.min(w * 0.1).min(h * 0.1),
            ..Default::default()
        }));
        surface.draw_path(&path.finish().ok_or("Invalid table cell geometry")?);
        surface.set_stroke(None);
        surface.set_fill(Some(Default::default()));
        let pad = 2.0_f32.min(w * 0.08).min(h * 0.08);
        text::render(
            surface,
            fonts,
            page,
            block,
            BoxRect {
                x: x + pad,
                y: y + pad,
                w: w - 2.0 * pad,
                h: h - 2.0 * pad,
            },
            &cell.text,
            diagnostics,
            should_cancel,
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn occupancy_preserves_merged_cells_and_entities() {
        let (rows, cols, cells, _) =
            parse("<table><tr><th rowspan=2>A &amp; B<th colspan=2>C<tr><td>D<td>E</table>")
                .unwrap();
        assert_eq!((rows, cols), (2, 3));
        assert_eq!((cells[0].row, cells[0].col, cells[0].rows), (0, 0, 2));
        assert_eq!(cells[0].text, "A & B");
        assert_eq!((cells[1].col, cells[1].cols), (1, 2));
        assert_eq!((cells[2].row, cells[2].col), (1, 1));
    }
    #[test]
    fn invalid_and_overlapping_spans_rejected() {
        assert!(parse("<table><tr><td colspan=999999>x</table>").is_err());
        assert!(parse("<table><tr><td>x<td rowspan=2>y<tr><td colspan=2>z</table>").is_err());
    }
}
