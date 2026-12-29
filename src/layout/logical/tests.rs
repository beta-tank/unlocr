use super::*;
use crate::layout::{format_layout_document, parse_layout};

fn parse(raw: &str) -> LayoutDocument {
    parse_layout(raw, 612.0, 792.0)
}

fn export(doc: &LayoutDocument, format: ResultFormat) -> LogicalExport {
    format_logical_document(doc, format).unwrap()
}

fn table_doc(first: &str, second: &str) -> LayoutDocument {
    parse(&format!(
        "<PAGE><BLOCK>cross_table[0,0,10,10]<FORK>{first}\
         <PAGE><BLOCK>append_table[0,0,10,10]<FORK>{second}"
    ))
}

#[test]
fn paragraph_merge_crosses_blank_page_with_exact_source_mapping_and_no_mutation() {
    let mut doc = parse(
        "<PAGE><BLOCK>cross_text[0,0,10,10]<FORK>Начало<MERGE>\
         <BLOCK>text[0,0,10,10]<FORK>абзаца<PAGE><PAGE>\
         <BLOCK>append_text[0,0,10,10]<FORK>продолжение\
         <BLOCK>text[0,0,10,10]<FORK>Следующий",
    );
    for (page, number) in doc.pages.iter_mut().zip([5, 8, 12]) {
        page.number = number;
    }
    let original = serde_json::to_value(&doc).unwrap();
    let physical = format_layout_document(&doc, ResultFormat::Text).unwrap();
    assert_eq!(physical, "Начало абзаца\u{c}\u{c}продолжение\n\nСледующий");
    let logical = export(&doc, ResultFormat::Markdown);
    assert_eq!(logical.text, "Начало абзаца продолжение\n\nСледующий");
    let spans = &logical.source_spans;
    assert_eq!(spans.len(), 4);
    assert_eq!(spans[0].block_ids, [1, 2]);
    assert_eq!(spans[0].source_page, 5);
    assert_eq!(spans[0].output_group, Some(0));
    assert_eq!(spans[1].source_page, 8);
    assert_eq!(spans[1].source_page_index, 1);
    assert_eq!(spans[1].output_group, None);
    assert!(spans[1].block_ids.is_empty());
    assert_eq!(spans[1].output_start, spans[1].output_end);
    assert_eq!(spans[1].output_end, spans[0].output_end);
    assert_eq!(spans[2].block_ids, [3]);
    assert_eq!(spans[2].source_page, 12);
    assert_eq!(spans[2].output_group, Some(0));
    for span in [&spans[0], &spans[2]] {
        assert_eq!(
            &logical.text[span.output_start..span.output_end],
            "Начало абзаца продолжение"
        );
    }
    assert_eq!(spans[3].block_ids, [4]);
    assert_eq!(spans[3].output_group, Some(1));
    assert_eq!(
        &logical.text[spans[3].output_start..spans[3].output_end],
        "Следующий"
    );
    let serialized = serde_json::to_string(&logical).unwrap();
    let restored: LogicalExport = serde_json::from_str(&serialized).unwrap();
    assert_eq!(serde_json::to_string(&restored).unwrap(), serialized);
    assert_eq!(serde_json::to_value(&doc).unwrap(), original);
    assert_eq!(
        format_layout_document(&doc, ResultFormat::Text).unwrap(),
        physical
    );
    let imported: LayoutDocument = serde_json::from_value(original).unwrap();
    assert_eq!(imported.version, 1);
    assert_eq!(export(&imported, ResultFormat::Text).text, logical.text);
}

#[test]
fn explicit_title_links_join_only_same_levels_without_single_root_normalization() {
    let mut doc = parse(
        "<PAGE><BLOCK>cross_title<LEVEL3>[0,0,10,10]<FORK>Long\
         <PAGE><BLOCK>append_title<LEVEL3>[0,0,10,10]<FORK>heading\
         <BLOCK>title<LEVEL1>[0,0,10,10]<FORK>First\
         <BLOCK>title<LEVEL1>[0,0,10,10]<FORK>Second",
    );
    assert_eq!(doc.pages[1].blocks[0].continuation_of, Some(1));
    assert!(doc.diagnostics.is_empty());
    doc.pages[1].blocks[1].continuation_of = Some(2); // Different level: keep separate.
    assert_eq!(
        export(&doc, ResultFormat::Markdown).text,
        "### Long heading\n\n# First\n\n# Second"
    );
    assert_eq!(
        export(&doc, ResultFormat::Text).text,
        "Long heading\n\nFirst\n\nSecond"
    );
}

#[test]
fn nonadjacent_groups_never_move_intervening_content_or_guess_window_links() {
    let doc = parse(
        "<PAGE><BLOCK>cross_text[0,0,10,10]<FORK>A\
         <BLOCK>equation[0,0,10,10]<FORK>E\
         <PAGE><BLOCK>append_text[0,0,10,10]<FORK>B\
         <BLOCK>append_text[0,0,10,10]<FORK>C",
    );
    assert_eq!(export(&doc, ResultFormat::Text).text, "A\n\nE\n\nB C");
    let logical = export(&doc, ResultFormat::Markdown);
    assert_eq!(logical.source_spans[0].output_group, Some(0));
    assert_eq!(logical.source_spans[2].output_group, Some(2));
    assert_eq!(logical.source_spans[2].block_ids, [3, 4]);

    // Simulate globally remapped independent request windows: labels remain,
    // but the job has not provided a cross-window continuation edge.
    let mut windows = parse(
        "<PAGE><BLOCK>cross_text[0,0,10,10]<FORK>A\
         <PAGE><BLOCK>append_text[0,0,10,10]<FORK>B",
    );
    windows.pages[1].blocks[0].id = 100;
    windows.pages[1].blocks[0].continuation_of = None;
    assert_eq!(export(&windows, ResultFormat::Text).text, "A\n\nB");
    windows.pages[1].blocks[0].continuation_of = Some(999); // Dangling link isn't proof.
    assert_eq!(export(&windows, ResultFormat::Text).text, "A\n\nB");
}

#[test]
fn cross_page_table_dedups_only_explicit_matching_headers_and_stays_physical() {
    let first = "<table><tr><th>Name</th><th>Count</th></tr><tr><td>A</td><td>1</td></tr></table>";
    let second = "<table><tr><th>Name</th><th>Count</th></tr><tr><td>B</td><td>2</td></tr></table>";
    let mut doc = table_doc(first, second);
    let physical = format_layout_document(&doc, ResultFormat::Markdown).unwrap();
    let md = export(&doc, ResultFormat::Markdown);
    assert_eq!(md.text.matches("<table>").count(), 1);
    assert_eq!(md.text.matches("Name").count(), 1);
    assert_eq!(md.text.matches("<tr>").count(), 3);
    assert!(!md.text.contains("<!--"));
    assert_eq!(md.source_spans.len(), 2);
    assert_eq!(
        md.source_spans[0].output_group,
        md.source_spans[1].output_group
    );
    assert_eq!(md.source_spans[0].block_ids, [1]);
    assert_eq!(md.source_spans[1].block_ids, [2]);
    assert_eq!(md.source_spans[0].output_start, 0);
    assert_eq!(md.source_spans[1].output_end, md.text.len());
    assert_eq!(
        export(&doc, ResultFormat::Text).text,
        "Name\tCount\nA\t1\nB\t2"
    );
    let mut with_blank = doc.clone();
    let mut blank = parse("<PAGE>").pages.remove(0);
    blank.number = 9;
    with_blank.pages.insert(1, blank);
    let across_blank = export(&with_blank, ResultFormat::Markdown);
    assert_eq!(across_blank.text, md.text);
    assert_eq!(across_blank.source_spans[1].output_group, None);
    assert_eq!(across_blank.source_spans[1].source_page, 9);
    assert_eq!(physical.matches("<table>").count(), 2);
    assert_eq!(physical.matches("Name").count(), 2);
    assert!(physical.contains("<!-- Page 2 -->"));
    assert_eq!(
        format_layout_document(&doc, ResultFormat::Markdown).unwrap(),
        physical
    );
    doc.pages[1].blocks[0].continuation_of = None;
    let separate = export(&doc, ResultFormat::Markdown);
    assert_eq!(separate.text.matches("Name").count(), 2);
    assert_eq!(separate.text.matches("<table>").count(), 2);
}

#[test]
fn wrapped_headers_and_body_are_spliced_without_losing_markup_or_attributes() {
    let first = "<table title=\"x > y\"><thead><tr><th><b>H</b></th></tr></thead><tbody class=\"data\"><tr><td>A &amp; B</td></tr></tbody></table>";
    let second = first.replace("A &amp; B", "C");
    let logical = export(&table_doc(first, &second), ResultFormat::Markdown);
    assert_eq!(
        logical.text,
        "<table title=\"x > y\"><thead><tr><th><b>H</b></th></tr></thead><tbody class=\"data\"><tr><td>A &amp; B</td></tr><tr><td>C</td></tr></tbody></table>"
    );
    let third = second.replace(">C<", ">D<");
    let mut doc = table_doc(first, &second);
    let mut page = parse(&format!("<BLOCK>table[0,0,10,10]<FORK>{third}"))
        .pages
        .remove(0);
    page.number = 3;
    page.blocks[0].id = 3;
    page.blocks[0].continuation_of = Some(2);
    doc.pages.push(page);
    let md = export(&doc, ResultFormat::Markdown);
    assert_eq!(md.text.matches("<table").count(), 1);
    assert_eq!(md.text.matches("<thead>").count(), 1);
    assert_eq!(md.text.matches("<tbody").count(), 1);
    assert!(md.text.contains("<tr><td>C</td></tr><tr><td>D</td></tr>"));
}

#[test]
fn similar_body_rows_are_never_dropped_and_nonadjacent_tables_stay_in_order() {
    let body = "<table><tr><td>Not a header</td></tr><tr><td>A</td></tr></table>";
    let md = export(&table_doc(body, body), ResultFormat::Markdown);
    assert_eq!(md.text.matches("Not a header").count(), 2);
    assert_eq!(md.text.matches("<tr>").count(), 4);
    let mut doc = table_doc(body, body);
    let mut middle = parse("<BLOCK>footer[0,0,10,10]<FORK>Intervening")
        .pages
        .remove(0)
        .blocks;
    middle[0].id = 10;
    doc.pages[0].blocks.extend(middle);
    assert_eq!(
        export(&doc, ResultFormat::Markdown).text,
        format!("{body}\n\nIntervening\n\n{body}")
    );
}

#[test]
fn mismatched_schemas_headers_and_wrappers_keep_both_chunks_verbatim() {
    let first = "<table><tr><th>H</th></tr><tr><td>A</td></tr></table>";
    for second in [
        "<table><tr><th>H</th><th>Other</th></tr><tr><td>B</td><td>C</td></tr></table>",
        "<table><tr><th>Different</th></tr><tr><td>B</td></tr></table>",
        "<table><tr><td>B</td><td>C</td></tr><tr><td>D</td></tr></table>",
        "<table class=\"different\"><tr><th>H</th></tr><tr><td>B</td></tr></table>",
        "<table><thead><tr><th>H</th></tr></thead><tbody><tr><td>B</td></tr></tbody></table>",
    ] {
        let md = export(&table_doc(first, second), ResultFormat::Markdown);
        assert_eq!(md.text, format!("{first}\n\n{second}"), "{second}");
        assert_ne!(
            md.source_spans[0].output_group,
            md.source_spans[1].output_group
        );
    }
}

#[test]
fn spans_nested_and_malformed_html_are_preserved_instead_of_repaired_or_mangled() {
    let simple = "<table><tr><td>A</td></tr></table>";
    for complex in [
        "<table><tr><th colspan=\"2\">H</th></tr><tr><td>A</td><td>B</td></tr></table>",
        "<table><tr><td rowspan=\"2\">A</td><td>B</td></tr><tr><td>C</td></tr></table>",
        "<table><tr><td rowspan=\"0\">A</td></tr></table>",
        "<table><tr><td colspan=\"bad\">A</td></tr></table>",
        "<table><tr><td>A",
        "<table><tr><td>A</tr></table>",
        "<table><tr><td>A<td>B</table>",
        "<table><tr><td>A</td></tr></table>Tail",
        "<table><tr><td><table><tr><td>Nested</td></tr></table></td></tr></table>",
        "<table><caption>Caption</caption><tr><td>A</td></tr></table>",
        "<table><!-- comment --><tr><td>A</td></tr></table>",
        "<table><tr><td><b>A</td></tr></table>",
        "<table><tr><td!broken>A</td></tr></table>",
    ] {
        for (first, second) in [(simple, complex), (complex, simple)] {
            let doc = table_doc(first, second);
            let before = serde_json::to_value(&doc).unwrap();
            let md = export(&doc, ResultFormat::Markdown);
            assert_eq!(md.text, format!("{first}\n\n{second}"), "{complex}");
            assert!(!md.text.contains("<!-- Page"));
            assert_eq!(serde_json::to_value(&doc).unwrap(), before);
        }
    }
}

#[test]
fn all_blank_pages_and_cleaned_away_blocks_have_zero_width_metadata() {
    let doc = parse("<PAGE><PAGE><PAGE>");
    for format in [ResultFormat::Markdown, ResultFormat::Text] {
        let logical = export(&doc, format);
        assert!(logical.text.is_empty());
        assert_eq!(logical.source_spans.len(), 3);
        for (index, span) in logical.source_spans.iter().enumerate() {
            assert_eq!(span.output_group, None);
            assert_eq!(span.source_page_index, index);
            assert_eq!(span.source_page, index + 1);
            assert_eq!((span.output_start, span.output_end), (0, 0));
        }
    }
    let doc = parse("<PAGE><BLOCK>text[0,0,10,10]<FORK><PAGE>Visible<PAGE>");
    let logical = export(&doc, ResultFormat::Text);
    assert_eq!(logical.text, "Visible");
    assert_eq!(logical.source_spans[0].block_ids, [1]);
    assert_eq!(logical.source_spans[0].output_group, Some(0));
    assert_eq!(
        logical.source_spans[0].output_start,
        logical.source_spans[0].output_end
    );
    assert_eq!(logical.source_spans[2].output_end, logical.text.len());
}

#[test]
fn raw_only_imports_reuse_parser_without_claiming_synthetic_ids_or_cross_page_links() {
    let mut doc = parse(
        "<PAGE><BLOCK>cross_text[0,0,10,10]<FORK>A\
         <PAGE><BLOCK>append_text[0,0,10,10]<FORK>B\
         <PAGE><BLOCK><table><tr><td>Available</td></tr></table>",
    );
    for page in &mut doc.pages {
        page.blocks.clear();
    }
    let before = serde_json::to_value(&doc).unwrap();
    let logical = export(&doc, ResultFormat::Text);
    assert_eq!(logical.text, "A\n\nB\n\nAvailable");
    assert!(logical.source_spans.iter().all(|s| s.block_ids.is_empty()));
    assert!(logical
        .source_spans
        .iter()
        .all(|s| s.output_group.is_some()));
    assert_eq!(serde_json::to_value(&doc).unwrap(), before);
}

#[test]
fn invalid_versions_raw_and_duplicate_ids_fail_but_cycles_terminate() {
    let mut doc = parse("<PAGE><BLOCK>text[0,0,10,10]<FORK>A<PAGE><BLOCK>text[0,0,10,10]<FORK>B");
    assert!(format_logical_document(&doc, ResultFormat::Raw).is_err());
    doc.version = 2;
    assert!(format_logical_document(&doc, ResultFormat::Text).is_err());
    doc.version = 1;
    doc.pages[1].blocks[0].id = 1;
    assert!(format_logical_document(&doc, ResultFormat::Text)
        .unwrap_err()
        .to_string()
        .contains("Duplicate"));
    doc.pages[1].blocks[0].id = 2;
    doc.pages[0].blocks[0].continuation_of = Some(2);
    doc.pages[1].blocks[0].continuation_of = Some(1);
    assert_eq!(export(&doc, ResultFormat::Text).text, "A B");
}
