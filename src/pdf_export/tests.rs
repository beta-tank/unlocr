use super::*;
use std::{cell::Cell, fs, process::Command};

fn block(id: usize, kind: &str, bbox: [f32; 4], content: &str) -> LayoutBlock {
    LayoutBlock {
        id,
        kind: kind.into(),
        level: None,
        bbox: Some(BoundingBox {
            x1: bbox[0],
            y1: bbox[1],
            x2: bbox[2],
            y2: bbox[3],
        }),
        content: content.into(),
        continuation_of: None,
        resource: None,
    }
}

fn document(blocks: Vec<LayoutBlock>) -> LayoutDocument {
    LayoutDocument {
        version: 1,
        pages: vec![LayoutPage {
            number: 1,
            width_pt: 400.0,
            height_pt: 500.0,
            raw: String::new(),
            blocks,
            source_image: None,
        }],
        diagnostics: Vec::new(),
    }
}

fn basic() -> LayoutDocument {
    document(vec![block(
        1,
        "text",
        [100.0, 100.0, 450.0, 300.0],
        "Привет мир. Searchable Cyrillic text wraps inside its own column.",
    )])
}

#[test]
fn validate_deserialized_document_and_nonfinite_geometry() {
    let json = serde_json::to_string(&basic()).unwrap();
    let mut doc: LayoutDocument = serde_json::from_str(&json).unwrap();
    assert!(validate_document(&doc).is_ok());
    doc.version = 2;
    assert!(validate_document(&doc).is_err());
    doc.version = 1;
    for bad in [f32::NAN, f32::INFINITY, 0.0, -1.0, 14_401.0] {
        doc.pages[0].width_pt = bad;
        assert!(validate_document(&doc).is_err());
    }
    doc.pages[0].width_pt = 400.0;
    for bad in [f32::NAN, f32::INFINITY, -1.0, 1001.0, 500.0] {
        doc.pages[0].blocks[0].bbox.as_mut().unwrap().x1 = bad;
        assert!(validate_document(&doc).is_err());
    }
    assert!(validate_document(&LayoutDocument::default()).is_err());
}

#[test]
fn cancellation_and_no_clobber_are_atomic() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("test.pdf");
    let doc = basic();
    assert!(export_pdf(&doc, &out, &|| true, &mut |_, _| {}).is_err());
    assert!(!out.exists());
    let cancel = Cell::new(false);
    let mut progress = Vec::new();
    let result = export_pdf(&doc, &out, &|| cancel.get(), &mut |done, total| {
        progress.push((done, total));
        if done == 1 {
            cancel.set(true);
        }
    });
    assert!(result.unwrap_err().to_string().contains("cancelled"));
    assert_eq!(progress, [(0, 1), (1, 1)]);
    assert!(!out.exists());
    let calls = Cell::new(0);
    assert!(export_pdf(
        &doc,
        &out,
        &|| {
            calls.set(calls.get() + 1);
            calls.get() > 20
        },
        &mut |_, _| {}
    )
    .is_err());
    assert!(!out.exists());
    // Simulate another writer winning the name after the initial existence check.
    let result = export_pdf(&doc, &out, &|| false, &mut |done, _| {
        if done == 1 {
            fs::write(&out, b"winner").unwrap();
        }
    });
    assert!(result.is_err());
    assert_eq!(fs::read(&out).unwrap(), b"winner");
    assert!(export_pdf(&doc, &out, &|| false, &mut |_, _| {}).is_err());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn overflow_fallback_and_missing_resources_are_explicit() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("test.pdf");
    let doc = document(vec![
        block(
            1,
            "text",
            [100.0, 100.0, 105.0, 105.0],
            &"Too much text ".repeat(40),
        ),
        block(
            2,
            "text",
            [100.0, 300.0, 900.0, 500.0],
            "Кириллица 🂡 漢 \u{0378}",
        ),
    ]);
    let diagnostics = export_pdf(&doc, &out, &|| false, &mut |_, _| {}).unwrap();
    assert!(diagnostics.iter().any(|d| d.code == "text_overflow"));
    let missing: Vec<_> = diagnostics
        .iter()
        .filter(|d| d.code == "missing_glyph")
        .collect();
    assert_eq!(missing.len(), 1);
    assert!(missing[0].message.contains("U+0378"));
    assert!(!missing[0].message.contains("U+6F22"));
    assert!(!missing[0].message.contains("U+1F0A1"));
    let doc = document(vec![block(1, "image", [100.0, 100.0, 400.0, 400.0], "")]);
    let other = dir.path().join("missing.pdf");
    assert!(export_pdf(&doc, &other, &|| false, &mut |_, _| {}).is_err());
    assert!(!other.exists());
    let doc = document(vec![block(
        1,
        "equation",
        [100.0, 100.0, 400.0, 400.0],
        r"\unsupportedxyz{a}",
    )]);
    assert!(export_pdf(&doc, &other, &|| false, &mut |_, _| {}).is_err());
    assert!(!other.exists());
}

fn available(tool: &str) -> bool {
    Command::new(tool).arg("-v").output().is_ok()
}

#[test]
fn japanese_text_and_tables_are_searchable_without_missing_glyphs() {
    // Regression corpus from the user's missing-glyph report, including kana,
    // kanji, Japanese punctuation, Latin and Cyrillic in the same block.
    let japanese = "【ソウル】生命すべての源。数値化できる王ムグィン、墓王ニト、イザリス";
    let doc = document(vec![
        block(1, "text", [50.0, 50.0, 950.0, 500.0], &format!("{japanese}\nダークソウルとも呼ばれる。魂を直接意味するものではなく。\n日本語 カタカナ ひらがな 漢字 Привет English")),
        block(2, "table", [50.0, 550.0, 950.0, 900.0], "<table><tr><th>名称</th><th>説明</th></tr><tr><td>生命</td><td>すべての源</td></tr></table>"),
    ]);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("japanese.pdf");
    let diagnostics = export_pdf(&doc, &path, &|| false, &mut |_, _| {}).unwrap();
    assert!(
        !diagnostics.iter().any(|d| d.code == "missing_glyph"),
        "{diagnostics:?}"
    );
    // CJK fonts must be subsetted, not copied whole into each output document.
    assert!(fs::metadata(&path).unwrap().len() < 1_000_000);
    if !available("pdftotext") {
        eprintln!("skipping Japanese PDF consumer check: pdftotext unavailable");
        return;
    }
    let output = Command::new("pdftotext")
        .arg("-enc")
        .arg("UTF-8")
        .arg(&path)
        .arg("-")
        .output()
        .unwrap();
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains(japanese), "{text}");
    for expected in [
        "日本語",
        "カタカナ",
        "ひらがな",
        "漢字",
        "Привет",
        "English",
        "名称",
        "説明",
        "生命",
        "すべての源",
    ] {
        assert!(compact.contains(expected), "Missing {expected}: {text}");
    }
    assert!(!text.contains('\u{fffd}'));
}

#[test]
fn raw_only_pages_keep_metadata_and_get_unique_ids_and_diagnostics() {
    let mut doc = basic();
    let mut raw_page = doc.pages[0].clone();
    raw_page.number = 19;
    raw_page.width_pt = 300.0;
    raw_page.height_pt = 200.0;
    raw_page.source_image = Some("original-page.png".into());
    raw_page.blocks.clear();
    raw_page.raw = "<PAGE><BLOCK>text[100,100,900,300]<FORK>Raw text<BLOCK>alien[100,400,900,600]<FORK>Unknown label content".into();
    doc.pages.push(raw_page.clone());
    let mut third = raw_page.clone();
    third.number = 27;
    doc.pages.push(third);
    let normalized = normalize_document(&doc, &|| false).unwrap();
    validate_document(&normalized).unwrap();
    assert_eq!(normalized.pages.len(), 3);
    let page = &normalized.pages[1];
    assert_eq!(
        (page.number, page.width_pt, page.height_pt),
        (19, 300.0, 200.0)
    );
    assert_eq!(page.source_image, raw_page.source_image);
    assert_eq!(page.raw, raw_page.raw);
    assert_eq!(page.blocks.len(), 2);
    assert_eq!(page.blocks[0].content, "Raw text");
    assert_eq!(normalized.pages[0].blocks[0].id, 1);
    let ids: HashSet<_> = normalized
        .pages
        .iter()
        .flat_map(|p| p.blocks.iter().map(|b| b.id))
        .collect();
    assert_eq!(ids.len(), 5);
    for page in &normalized.pages[1..] {
        assert!(normalized
            .diagnostics
            .iter()
            .any(|d| d.page == Some(page.number) && d.block == Some(page.blocks[1].id)));
    }
    // Caller data remains unchanged; normalization is local to rendering.
    assert!(doc.pages[1].blocks.is_empty());
}

#[test]
fn multiple_raw_pages_in_one_physical_page_are_rejected_before_output() {
    let mut doc = document(Vec::new());
    doc.pages[0].number = 42;
    doc.pages[0].raw = "<PAGE><BLOCK>text[0,0,1000,1000]<FORK>First<PAGE>Second".into();
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("rejected.pdf");
    let mut progress = Vec::new();
    let error = export_pdf(&doc, &out, &|| false, &mut |done, total| {
        progress.push((done, total))
    })
    .unwrap_err();
    assert!(error
        .to_string()
        .contains("Raw layout page 42 contains 2 pages"));
    assert!(!out.exists());
    assert!(progress.is_empty());
}

#[test]
fn raw_only_json_renders_searchable_text_at_physical_page_size() {
    if !available("pdftotext") {
        eprintln!("SKIP raw-only PDF extraction: pdftotext unavailable");
        return;
    }
    let doc: LayoutDocument = serde_json::from_value(serde_json::json!({
        "version": 1,
        "pages": [{ "number": 42, "widthPt": 300.0, "heightPt": 200.0,
            "raw": "<PAGE><BLOCK>text[100,100,900,900]<FORK>Сырой документ",
            "blocks": [] }]
    }))
    .unwrap();
    let (bytes, _) = render_pdf(&doc, &|| false, &mut |_, _| {}).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("raw.pdf");
    fs::write(&out, bytes).unwrap();
    let extracted = Command::new("pdftotext")
        .arg("-bbox")
        .arg(out)
        .arg("-")
        .output()
        .unwrap();
    assert!(extracted.status.success());
    let html = String::from_utf8(extracted.stdout).unwrap();
    assert!(html.contains("Сырой"), "{html}");
    assert!(html.contains("документ"), "{html}");
    assert!(
        html.contains("width=\"300.000000\" height=\"200.000000\""),
        "{html}"
    );
}

#[test]
fn parser_output_exports_with_input_diagnostics_and_missing_boxes() {
    let raw = "<PAGE><BLOCK>title<LEVEL1>[100,100,900,200]<FORK>Заголовок\n<BLOCK>text[100,300,450,700]<FORK>Левая колонка\n<BLOCK>text[550,300,900,700]<FORK>Правая колонка<PAGE>";
    let mut doc = crate::layout::parse_layout(raw, 400.0, 500.0);
    assert_eq!(doc.pages.len(), 2);
    doc.pages[0].blocks[0].bbox = None;
    doc.diagnostics.push(LayoutDiagnostic {
        page: None,
        block: None,
        code: "input_warning".into(),
        message: "Carried from parser".into(),
    });
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("parsed.pdf");
    let diagnostics = export_pdf(&doc, &out, &|| false, &mut |_, _| {}).unwrap();
    assert!(diagnostics.iter().any(|d| d.code == "input_warning"));
    assert!(diagnostics.iter().any(|d| d.code == "missing_bbox"));
    assert!(fs::metadata(out).unwrap().len() > 1000);
}

/// External checks exercise actual PDF consumer behavior, not renderer internals.
#[test]
fn poppler_text_geometry_tables_images_and_math() {
    if !available("pdftotext") || !available("pdftoppm") || !available("pdfinfo") {
        eprintln!("SKIP PDF consumer checks: Poppler tools unavailable");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let source_path = dir.path().join("source.png");
    let mut source = image::RgbImage::from_pixel(400, 500, image::Rgb([255, 255, 255]));
    for y in 350..450 {
        for x in 40..160 {
            source.put_pixel(x, y, image::Rgb([255, 0, 0]));
        }
    }
    for y in 350..450 {
        for x in 220..360 {
            source.put_pixel(x, y, image::Rgb([0, 255, 0]));
        }
    }
    source.save(&source_path).unwrap();
    let resource = dir.path().join("blue.png");
    image::RgbImage::from_pixel(80, 20, image::Rgb([0, 0, 255]))
        .save(&resource)
        .unwrap();
    let mut doc = basic();
    doc.pages[0].source_image = Some(source_path);
    doc.pages[0].blocks.extend([
        block(2, "text", [550.0, 100.0, 900.0, 300.0], "RIGHT column separate geometry"),
        block(3, "table", [100.0, 500.0, 900.0, 700.0], "<table><tr><td rowspan=2>Альфа</td><td colspan=2>Общий</td></tr><tr><td>Beta</td><td>Gamma</td></tr></table>"),
        block(4, "image", [100.0, 700.0, 400.0, 900.0], ""),
        // A source-backed equation must use the crop, not parse this invalid TeX.
        block(5, "equation", [550.0, 700.0, 900.0, 900.0], r"\notvalid"),
    ]);
    let mut second = document(vec![block(
        6,
        "equation",
        [100.0, 100.0, 600.0, 400.0],
        r"\[\frac{x^2+1}{\sqrt{2}}\]",
    )])
    .pages
    .remove(0);
    second.number = 2;
    let mut resource_block = block(7, "image", [100.0, 600.0, 900.0, 800.0], "");
    resource_block.resource = Some(resource);
    second.blocks.push(resource_block);
    doc.pages.push(second);
    let mut blank = doc.pages[1].clone();
    blank.number = 3;
    blank.blocks.clear();
    doc.pages.push(blank);
    let out = dir.path().join("layout.pdf");
    let diagnostics = export_pdf(&doc, &out, &|| false, &mut |_, _| {}).unwrap();
    assert!(diagnostics.iter().any(|d| d.code == "equation_rasterized"));
    assert!(!diagnostics.iter().any(|d| d.code == "missing_glyph"));
    let info = Command::new("pdfinfo").arg(&out).output().unwrap();
    assert!(info.status.success());
    let info = String::from_utf8(info.stdout).unwrap();
    assert!(info.contains("Pages:           3"), "{info}");
    assert!(info.contains("400 x 500 pts"), "{info}");
    let extracted = Command::new("pdftotext")
        .args(["-bbox"])
        .arg(&out)
        .arg("-")
        .output()
        .unwrap();
    assert!(extracted.status.success());
    let html = String::from_utf8(extracted.stdout).unwrap();
    let parsed = scraper::Html::parse_document(&html);
    let words = scraper::Selector::parse("word").unwrap();
    let find = |text: &str| {
        parsed
            .select(&words)
            .find(|e| e.text().collect::<String>() == text)
            .unwrap_or_else(|| panic!("Missing {text} in {html}"))
    };
    let coordinate = |word: scraper::ElementRef<'_>, name| {
        word.value().attr(name).unwrap().parse::<f32>().unwrap()
    };
    let left = find("Привет");
    assert!((39.9..42.0).contains(&coordinate(left, "xmin")));
    assert!((50.0..80.0).contains(&coordinate(left, "ymin")));
    // Every wrapped word in the left column remains inside the original box.
    for word in parsed
        .select(&words)
        .filter(|e| coordinate(*e, "ymin") < 150.0 && coordinate(*e, "xmin") < 200.0)
    {
        assert!(coordinate(word, "xmin") >= 39.5);
        assert!(coordinate(word, "xmax") <= 180.5);
        assert!(coordinate(word, "ymax") <= 150.5);
    }
    assert!(coordinate(find("column."), "ymin") > coordinate(left, "ymin"));
    let right = find("RIGHT");
    assert!((219.9..222.0).contains(&coordinate(right, "xmin")));
    let alpha = find("Альфа");
    let common = find("Общий");
    let beta = find("Beta");
    assert!(coordinate(alpha, "xmin") < coordinate(common, "xmin"));
    assert!(coordinate(common, "ymin") < coordinate(beta, "ymin"));
    assert!(!html.contains("notvalid"));
    assert!(!html.contains("frac"));
    let prefix = dir.path().join("render");
    let result = Command::new("pdftoppm")
        .args(["-r", "72", "-png"])
        .arg(&out)
        .arg(&prefix)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let first = image::open(dir.path().join("render-1.png"))
        .unwrap()
        .to_rgb8();
    assert_eq!(first.dimensions(), (400, 500));
    assert_eq!(first.get_pixel(80, 390).0, [255, 0, 0]);
    assert_eq!(first.get_pixel(280, 390).0, [0, 255, 0]);
    // There is no row divider through the rowspan=2 cell.
    assert!(first.get_pixel(100, 300).0.iter().all(|v| *v > 240));
    assert!(first.get_pixel(200, 300).0.iter().any(|v| *v < 240));
    let second = image::open(dir.path().join("render-2.png"))
        .unwrap()
        .to_rgb8();
    let ink = (50..200)
        .flat_map(|y| (40..240).map(move |x| (x, y)))
        .filter(|(x, y)| second.get_pixel(*x, *y).0.iter().any(|v| *v < 100))
        .count();
    assert!(
        ink > 200,
        "Standalone fraction must render actual mathematical ink"
    );
    assert_eq!(second.get_pixel(200, 350).0, [0, 0, 255]);
    let blank = image::open(dir.path().join("render-3.png"))
        .unwrap()
        .to_rgb8();
    assert!(blank.pixels().all(|p| p.0 == [255, 255, 255]));
}
