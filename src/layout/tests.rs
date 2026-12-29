use super::*;

fn parse(raw: &str) -> LayoutDocument {
    parse_layout(raw, 612.0, 792.0)
}

fn has_code(doc: &LayoutDocument, code: &str) -> bool {
    doc.diagnostics.iter().any(|d| d.code == code)
}

#[test]
fn official_fixture_preserves_physical_layout_and_links() {
    let doc = parse(include_str!("tests/fixtures/official.txt"));
    assert!(doc.diagnostics.is_empty(), "{:?}", doc.diagnostics);
    assert_eq!(doc.version, 1);
    assert_eq!(doc.pages.len(), 3);
    assert!(doc.pages[1].blocks.is_empty());
    assert_eq!(doc.pages[1].raw, "");
    let first = &doc.pages[0].blocks;
    let third = &doc.pages[2].blocks;
    assert_eq!(first.len(), 8);
    assert_eq!(first[0].content, "Исследование OCR");
    assert_eq!(first[0].level, Some(1));
    assert_eq!(first[1].bbox.unwrap().x2, 470.0);
    assert_eq!(first[2].bbox.unwrap().x1, 530.0);
    assert_eq!(first[2].continuation_of, Some(first[1].id));
    assert_eq!(third[0].continuation_of, Some(first[1].id));
    assert_eq!(third[1].continuation_of, Some(first[3].id));
    assert!(first[3].content.contains("rowspan=\"2\""));
    assert!(third[1]
        .content
        .contains("<th colspan=\"2\">Результаты</th>"));
    assert_eq!(first[4].kind, "image");
    assert_eq!(first[4].content, "[image]");
    assert_eq!(first[6].content, "\\[E = mc^2\\]");
    assert_eq!(first[7].bbox.unwrap().y2, 1000.0);
    assert_eq!(third[2].kind, "page_number");
    let ids: Vec<_> = doc
        .pages
        .iter()
        .flat_map(|p| p.blocks.iter().map(|b| b.id))
        .collect();
    assert_eq!(ids, (1..=11).collect::<Vec<_>>());
    for (i, page) in doc.pages.iter().enumerate() {
        assert_eq!(page.number, i + 1);
        assert_eq!((page.width_pt, page.height_pt), (612.0, 792.0));
    }
}

#[test]
fn suppressed_and_legacy_forms_keep_geometry_and_empty_images() {
    let doc = parse(include_str!("tests/fixtures/compatibility.txt"));
    assert_eq!(doc.pages.len(), 1);
    let b = &doc.pages[0].blocks;
    assert_eq!(b.len(), 6, "{b:?}");
    assert_eq!(b[0].level, Some(2));
    assert_eq!(b[1].content, "Первый столбец.");
    assert_eq!(b[2].bbox.unwrap().x2, 1000.0);
    assert_eq!(b[3].content, "Legacy heading");
    let bbox = b[4].bbox.unwrap();
    assert_eq!(
        (bbox.x1, bbox.y1, bbox.x2, bbox.y2),
        (10.0, 700.0, 990.0, 780.0)
    );
    assert_eq!(b[5].kind, "image");
    assert!(b[5].content.is_empty());
    assert!(has_code(&doc, "multiple_bboxes"));
}

#[test]
fn damaged_fixture_keeps_text_and_reports_geometry_problems() {
    let raw = include_str!("tests/fixtures/damaged.txt");
    let doc = parse(raw);
    assert_eq!(doc.pages[0].raw, raw.strip_prefix("<PAGE>").unwrap());
    let b = &doc.pages[0].blocks;
    assert_eq!(b.len(), 10, "{b:?}");
    assert_eq!(b[0].content, "Текст до первого блока.");
    assert_eq!(b[1].kind, "alien");
    let bbox = b[1].bbox.unwrap();
    assert_eq!(
        (bbox.x1, bbox.y1, bbox.x2, bbox.y2),
        (0.0, 0.0, 1000.0, 1000.0)
    );
    assert!(b[2].bbox.is_none());
    assert!(b[2].content.contains("Перевёрнутый прямоугольник."));
    assert!(b[3].content.contains("[1,2,oops,4]"));
    assert_eq!(b[4].level, None);
    assert!(b[5].bbox.is_none());
    assert!(b[6].content.contains("Обрезанная рамка."));
    assert!(b[7].content.contains("Без координат"));
    assert!(b[8].content.contains("x < y"));
    assert!(b[9].content.ends_with("<LEVEL"));
    for code in [
        "unstructured_text",
        "unknown_kind",
        "clipped_bbox",
        "invalid_bbox",
        "invalid_level",
        "missing_bbox",
        "truncated_markup",
    ] {
        assert!(has_code(&doc, code), "missing {code}");
    }
    assert!(doc
        .diagnostics
        .iter()
        .all(|d| d.page == Some(1) && d.block.is_some()));
}

#[test]
fn page_separators_preserve_every_blank_and_sequential_numbers() {
    for (input, count) in [
        ("", 1),
        ("<PAGE>", 1),
        ("<PAGE><PAGE>", 2),
        ("<PAGE>\n<PAGE>\n<PAGE>", 3),
        ("before</ PAGE 90 >after<PAGE>", 3),
    ] {
        let doc = parse(input);
        assert_eq!(doc.pages.len(), count, "{input}");
        assert_eq!(
            doc.pages.iter().map(|p| p.number).collect::<Vec<_>>(),
            (1..=count).collect::<Vec<_>>()
        );
    }
}

#[test]
fn metadata_orders_case_and_extra_coordinates_match_upstream() {
    let doc = parse("< PaGe 9 >< bLoCk >TITLE[1,2,999,1000,7]< / LEVEL 3 >< FoRk >Hello");
    let b = &doc.pages[0].blocks[0];
    assert_eq!(b.kind, "title");
    assert_eq!(b.level, Some(3));
    assert_eq!(b.content, "Hello");
    assert_eq!(b.bbox.unwrap().y2, 1000.0);
    assert!(has_code(&doc, "extra_bbox_coordinates"));
}

#[test]
fn continuation_chains_follow_upstream_without_moving_blocks() {
    let doc = parse("<PAGE><BLOCK>cross_text[0,0,1,1]<FORK>a<PAGE><BLOCK>append_text[0,0,1,1]<FORK>b<MERGE><BLOCK>title[0,0,1,1]<FORK>c<PAGE><BLOCK>append_text[0,0,1,1]<FORK>d");
    assert_eq!(doc.pages[1].blocks[0].continuation_of, Some(1));
    assert_eq!(doc.pages[1].blocks[1].continuation_of, Some(2));
    assert_eq!(doc.pages[2].blocks[0].continuation_of, Some(2));
    let orphan = parse("<BLOCK>append_text[0,0,1,1]<FORK>kept<MERGE>");
    assert_eq!(orphan.pages[0].blocks[0].continuation_of, None);
    assert!(has_code(&orphan, "unresolved_continuation"));
    assert!(has_code(&orphan, "dangling_merge"));
}

#[test]
fn explicit_title_chains_require_same_levels_and_do_not_start_from_plain_titles() {
    let doc = parse("<PAGE><BLOCK>cross_title<LEVEL2>[0,0,1,1]<FORK>A<PAGE><BLOCK>append_title<LEVEL2>[0,0,1,1]<FORK>B<MERGE><BLOCK>title<LEVEL2>[0,0,1,1]<FORK>C<PAGE><BLOCK>append_title<LEVEL1>[0,0,1,1]<FORK>D");
    assert_eq!(doc.pages[1].blocks[0].continuation_of, Some(1));
    assert_eq!(doc.pages[1].blocks[1].continuation_of, Some(2));
    assert_eq!(doc.pages[2].blocks[0].continuation_of, None);
    assert!(has_code(&doc, "unresolved_continuation"));
    let plain = parse("<PAGE><BLOCK>title<LEVEL2>[0,0,1,1]<FORK>A<PAGE><BLOCK>append_title<LEVEL2>[0,0,1,1]<FORK>B");
    assert_eq!(plain.pages[1].blocks[0].continuation_of, None);
    assert!(has_code(&plain, "unresolved_continuation"));
}

#[test]
fn table_continuations_use_latest_table_and_skip_blank_pages() {
    let doc = parse("<PAGE><BLOCK>cross_table[0,0,1,1]<FORK>A<PAGE><BLOCK>table[0,0,1,1]<FORK>B<PAGE><PAGE><BLOCK>append_table[0,0,1,1]<FORK>C<PAGE><BLOCK>append_table[0,0,1,1]<FORK>D");
    assert!(doc.pages[2].blocks.is_empty());
    assert_eq!(doc.pages[3].blocks[0].continuation_of, Some(2));
    assert_eq!(doc.pages[4].blocks[0].continuation_of, Some(3));
    assert_eq!(doc.pages[1].blocks[0].continuation_of, None);
    assert!(doc.diagnostics.is_empty());
}

#[test]
fn literal_html_and_bbox_like_prose_are_not_block_boundaries() {
    let doc = parse("<BLOCK>text[0,0,1000,1000]<FORK>Data [1,2,3,4]\nunknown[1,2,3,4] prose\n<table><tr><td>text</td></tr></table>\n<custom>value</custom>");
    assert_eq!(doc.pages[0].blocks.len(), 1);
    assert!(doc.pages[0].blocks[0]
        .content
        .contains("unknown[1,2,3,4] prose"));
    assert!(doc.pages[0].blocks[0]
        .content
        .contains("<custom>value</custom>"));
}

#[test]
fn finite_clipped_geometry_and_invalid_size_fallback() {
    for coords in [
        "NaN,0,10,10",
        "0,0,inf,10",
        "1001,0,1200,10",
        "0,0,0,10",
        "0,0,10",
        "1e99,0,10,10",
    ] {
        let doc = parse(&format!("<BLOCK>text[{coords}]<FORK>visible"));
        assert!(doc.pages[0].blocks[0].bbox.is_none(), "{coords}");
        assert!(doc.pages[0].blocks[0].content.contains("visible"));
        assert!(has_code(&doc, "invalid_bbox"));
    }
    let doc = parse_layout("<PAGE>", f32::NAN, -1.0);
    assert!(doc.pages[0].width_pt > 0.0 && doc.pages[0].height_pt.is_finite());
    assert!(has_code(&doc, "invalid_page_size"));
}

#[test]
fn unicode_and_truncation_never_panic_or_drop_unstructured_text() {
    let samples = [
        "Привет 🌍",
        "<BLOCK>",
        "<BLOCK>text[",
        "<PAGE><BLOCK>title<LEVEL",
        "<|ref|>text<|/ref|><|det|>[[1,2",
        "<BLOCK>text[0,0,1,1]<FORK>漢字🙂",
    ];
    for input in samples {
        let doc = parse(input);
        assert!(!doc.pages.is_empty());
        assert!(!doc.pages[0].blocks.is_empty(), "{input}");
        assert!(!doc.pages[0].blocks[0].content.is_empty(), "{input}");
    }
}

#[test]
fn malformed_bare_geometry_is_a_block_with_diagnostics() {
    let doc = parse("text[bad,2,3,4]<FORK>Сохрани меня\ntext[0,10,1000,20]<FORK>Next");
    assert_eq!(doc.pages[0].blocks.len(), 2);
    assert_eq!(doc.pages[0].blocks[0].kind, "text");
    assert!(doc.pages[0].blocks[0].bbox.is_none());
    assert!(doc.pages[0].blocks[0].content.contains("Сохрани меня"));
    assert!(has_code(&doc, "invalid_bbox"));
}

#[test]
fn damaged_level_variants_recover_with_explicit_diagnostics() {
    for marker in ["<LEVEL2}", "<LEVEL2", "</ LEVEL 2}"] {
        let doc = parse(&format!("<BLOCK>title{marker}[0,0,1000,100]<FORK>Heading"));
        let b = &doc.pages[0].blocks[0];
        assert_eq!(b.level, Some(2), "{marker}");
        assert!(b.bbox.is_some(), "{marker}");
        assert_eq!(b.content, "Heading");
        assert!(has_code(&doc, "malformed_level"));
    }
}

#[test]
fn merge_never_crosses_pages_or_connects_images() {
    let doc = parse("<PAGE><BLOCK>text[0,0,1,1]<FORK>A<MERGE><PAGE><BLOCK>text[0,0,1,1]<FORK>B<MERGE><BLOCK>image[0,0,1,1]<FORK>C");
    assert!(doc
        .pages
        .iter()
        .flat_map(|p| &p.blocks)
        .all(|b| b.continuation_of.is_none()));
    assert!(has_code(&doc, "dangling_merge"));
    assert!(has_code(&doc, "unresolved_merge"));
    let plain = parse("<BLOCK>text[0,0,1,1]<FORK>A<PAGE><BLOCK>append_text[0,0,1,1]<FORK>B");
    assert!(has_code(&plain, "unresolved_continuation"));
}

#[test]
fn overlapping_merge_and_append_edges_preserve_both_logical_groups() {
    let doc = parse("<BLOCK>cross_text[0,0,1,1]<FORK>A<BLOCK>text[0,0,1,1]<FORK>B<MERGE><BLOCK>append_text[0,0,1,1]<FORK>C");
    let b = &doc.pages[0].blocks;
    assert_eq!(b[0].continuation_of, None);
    assert_eq!(b[1].continuation_of, Some(b[0].id));
    assert_eq!(b[2].continuation_of, Some(b[1].id));
    assert!(doc.diagnostics.is_empty());
}

#[test]
fn every_utf8_fixture_prefix_remains_a_well_formed_document() {
    // Realistic interrupted responses, including cuts inside every structural
    // token, bbox, HTML tag and Cyrillic word. Check public contract invariants.
    for raw in [
        include_str!("tests/fixtures/official.txt"),
        include_str!("tests/fixtures/compatibility.txt"),
        include_str!("tests/fixtures/damaged.txt"),
    ] {
        for end in raw
            .char_indices()
            .map(|(i, _)| i)
            .chain(std::iter::once(raw.len()))
        {
            let doc = parse(&raw[..end]);
            let mut ids = HashSet::new();
            for (index, page) in doc.pages.iter().enumerate() {
                assert_eq!(page.number, index + 1);
                for block in &page.blocks {
                    assert!(ids.insert(block.id));
                    if let Some(previous) = block.continuation_of {
                        assert!(previous < block.id && ids.contains(&previous));
                    }
                    if let Some(b) = block.bbox {
                        assert!(b.x1 >= 0.0 && b.y1 >= 0.0 && b.x2 <= 1000.0 && b.y2 <= 1000.0);
                        assert!(b.x2 > b.x1 && b.y2 > b.y1);
                    }
                }
            }
        }
    }
}

const REAL_OUTPUT: &str = include_str!(
    "../../tests/fixtures/ocr2/runtime-local/cpu-base273/probe/document-stream/model-output.txt"
);

#[test]
fn real_local_completion_has_a_blank_final_page_without_losing_raw_or_geometry() {
    use crate::layout::{format_layout_document, format_logical_document};
    use crate::{Completeness, OcrOptions, ProcessingMode, ResultFormat};

    let tokenization: serde_json::Value = serde_json::from_str(include_str!(
        "../../tests/fixtures/ocr2/runtime-local/cpu-base273/probe/tokenize-prompt/response.body"
    ))
    .unwrap();
    assert_eq!(tokenization["tokens"][0]["id"], 0);
    assert_eq!(
        tokenization["tokens"][0]["piece"],
        super::super::framing::BOS
    );
    let parsed = parse(REAL_OUTPUT);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    assert_eq!(parsed.pages.len(), 3);
    assert_eq!(parsed.pages[0].blocks.len(), 5);
    assert_eq!(parsed.pages[1].blocks.len(), 5);
    assert!(parsed.pages[2].blocks.is_empty());
    assert_eq!(parsed.pages[2].raw, super::super::framing::EOS);
    let boxes = [
        [50., 42., 504., 65.],
        [50., 69., 711., 93.],
        [50., 97., 711., 120.],
        [50., 123., 375., 146.],
        [55., 264., 684., 414.],
        [33., 62., 374., 94.],
        [33., 98., 532., 132.],
        [33., 136., 545., 169.],
        [34., 173., 277., 205.],
        [38., 374., 487., 585.],
    ];
    for (block, expected) in parsed.pages.iter().flat_map(|p| &p.blocks).zip(boxes) {
        let b = block.bbox.unwrap();
        assert_eq!([b.x1, b.y1, b.x2, b.y2], expected);
        assert_eq!(block.continuation_of, (block.id == 4).then_some(3));
    }

    // Replay the captured completion through the real document executor as well
    // as the parser. This is parser regression coverage, not a new inference run.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/ocr2/runtime-local/cpu-base273/probe");
    let images: Vec<_> = ["page_01.png", "page_02.png", "page_03.png"]
        .iter()
        .map(|name| root.join(name))
        .collect();
    for streaming in [false, true] {
        for format in [
            ResultFormat::Markdown,
            ResultFormat::Text,
            ResultFormat::Raw,
        ] {
            let out = crate::ocr_image_document(
                &RealCompletionReplay { streaming },
                &images,
                &OcrOptions {
                    processing_mode: ProcessingMode::Document,
                    result_format: format,
                    max_tokens: 512,
                    max_output_tokens: Some(2048),
                    ..OcrOptions::default()
                },
                &mut |_| {},
                &|| false,
            )
            .unwrap();
            assert_eq!(out.completeness, Completeness::Complete);
            assert_eq!((out.expected_pages, out.completed_pages), (3, 3));
            assert_eq!(out.raw_responses.len(), 1);
            assert_eq!(out.raw_responses[0].raw.as_bytes(), REAL_OUTPUT.as_bytes());
            let doc = out.document.as_ref().unwrap();
            assert!(doc.diagnostics.is_empty(), "{:?}", doc.diagnostics);
            assert_eq!(doc.pages.len(), 3);
            assert!(doc.pages[2].blocks.is_empty());
            for (i, (page, segment)) in doc
                .pages
                .iter()
                .zip(REAL_OUTPUT.split("<PAGE>").skip(1))
                .enumerate()
            {
                assert_eq!(page.number, i + 1);
                assert_eq!(page.raw.as_bytes(), segment.as_bytes());
                assert_eq!(out.raw_pages[i], (i + 1, segment.to_string()));
                let expected_size = if i == 1 { (675., 480.) } else { (480., 675.) };
                assert_eq!((page.width_pt, page.height_pt), expected_size);
            }
            for derived in [ResultFormat::Markdown, ResultFormat::Text] {
                let physical = format_layout_document(doc, derived).unwrap();
                let logical = format_logical_document(doc, derived).unwrap();
                for text in [&physical, &logical.text] {
                    assert!(!text.contains(super::super::framing::EOS));
                    for word in [
                        "PORTRAIT",
                        "LANDSCAPE",
                        "ALPHA",
                        "BETA",
                        "GAMMA",
                        "DELTA",
                        "44",
                    ] {
                        assert!(text.contains(word), "missing {word}: {text}");
                    }
                }
                let blank = logical.source_spans.last().unwrap();
                assert_eq!(blank.source_page, 3);
                assert_eq!(blank.output_group, None);
                assert!(blank.block_ids.is_empty());
                assert_eq!(blank.output_start, blank.output_end);
                if derived == ResultFormat::Text {
                    assert_eq!(physical.matches('\u{c}').count(), 2);
                    assert!(physical.ends_with('\u{c}'));
                } else {
                    assert!(physical.ends_with("<!-- Page 3 -->"));
                }
            }
            if format == ResultFormat::Raw {
                assert_eq!(out.combined.as_bytes(), REAL_OUTPUT.as_bytes());
                assert_eq!(out.pages, out.raw_pages);
            } else {
                assert!(!out.combined.contains(super::super::framing::EOS));
                assert_eq!(out.pages[2].1, "");
            }
        }
    }
}

struct RealCompletionReplay {
    streaming: bool,
}

impl crate::server::ImageOcr for RealCompletionReplay {
    #[allow(clippy::too_many_arguments)]
    fn ocr_image(
        &self,
        _: &str,
        _: &str,
        _: u32,
        _: Option<f32>,
        _: Option<f32>,
        _: Option<f32>,
        _: Option<f32>,
        _: Option<u32>,
        _: Option<i32>,
    ) -> crate::Res<crate::server::OcrResult> {
        unreachable!("document replay must use the document API")
    }

    fn capabilities(&self) -> crate::server::BackendCapabilities {
        crate::server::BackendCapabilities {
            pinned_image_max_tokens: Some(273),
            ..crate::server::ProtocolProfile::PinnedLlama.capabilities()
        }
    }

    fn ocr_document_stream(
        &self,
        request: &crate::server::OcrRequest,
        on_token: &mut dyn FnMut(&str) -> bool,
        _: &dyn Fn() -> bool,
    ) -> crate::Res<crate::server::DocumentOcrResult> {
        assert_eq!(request.pages.len(), 3);
        if self.streaming {
            let sse = include_str!(
                "../../tests/fixtures/ocr2/runtime-local/cpu-base273/probe/document-stream/response.body"
            );
            let mut assembled = String::new();
            for data in sse.lines().filter_map(|line| line.strip_prefix("data: ")) {
                if data == "[DONE]" {
                    continue;
                }
                let event: serde_json::Value = serde_json::from_str(data).unwrap();
                if let Some(chunk) = event["choices"][0]["delta"]["content"].as_str() {
                    assembled.push_str(chunk);
                    assert!(on_token(chunk));
                }
            }
            assert_eq!(assembled, REAL_OUTPUT);
        }
        Ok(crate::server::DocumentOcrResult {
            text: REAL_OUTPUT.into(),
            finish_reason: Some("stop".into()),
            complete: true,
            ..Default::default()
        })
    }
}

#[test]
fn framing_is_only_removed_from_page_edges_not_individual_blocks_or_literals() {
    use crate::layout::{format_layout_document, format_logical_document};
    use crate::ResultFormat;
    let bos = super::super::framing::BOS;
    let eos = super::super::framing::EOS;
    for (kind, body) in [
        ("text", "Final text"),
        ("table", "<table><tr><td>Final cell</td></tr></table>"),
    ] {
        let raw = format!("<PAGE>{bos}<BLOCK>{kind}[1,2,3,4]<FORK>{body}{eos} \n");
        let doc = parse(&raw);
        assert_eq!(doc.pages.len(), 1);
        assert_eq!(doc.pages[0].raw, raw.strip_prefix("<PAGE>").unwrap());
        assert_eq!(doc.pages[0].blocks[0].content, body);
        assert!(doc.diagnostics.is_empty());
        for format in [ResultFormat::Markdown, ResultFormat::Text] {
            assert!(!format_layout_document(&doc, format).unwrap().contains(eos));
            assert!(!format_logical_document(&doc, format)
                .unwrap()
                .text
                .contains(eos));
        }
    }
    let literal = format!("Quoted \"{eos}\" and `{bos}`; <custom>keep</custom> <unknown");
    // Even an unquoted EOS at an earlier block's end is not page framing.
    let raw = format!(
        "<PAGE><BLOCK>text[1,2,3,4]<FORK>{literal}\n{eos}<BLOCK>text[1,2,3,4]<FORK>tail{eos}"
    );
    let doc = parse(&raw);
    assert_eq!(doc.pages[0].blocks[0].content, format!("{literal}\n{eos}"));
    assert_eq!(doc.pages[0].blocks[1].content, "tail");
    for format in [ResultFormat::Markdown, ResultFormat::Text] {
        for text in [
            format_layout_document(&doc, format).unwrap(),
            format_logical_document(&doc, format).unwrap().text,
        ] {
            assert!(text.contains(&literal));
            assert_eq!(text.matches(eos).count(), 2);
        }
    }
    assert_eq!(parse(&format!("{bos}<PAGE>{eos}")).pages.len(), 1);
}
