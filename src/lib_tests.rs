use super::*;
use std::path::Path;

#[test]
fn ocroptions_default_matches_cli() {
    // Defaults must mirror the CLI flags so a no-op caller matches `unlocr`.
    let o = OcrOptions::default();
    assert_eq!(o.quant, "Q8_0");
    assert_eq!(o.max_tokens, 8000);
    assert_eq!(o.dpi, 144);
    assert_eq!(o.prompt, "Multi page parsing.");
    assert_eq!(o.result_format, ResultFormat::Markdown);
    assert_eq!(o.port, 0);
    assert!(o.model_dir.is_none());
    assert!(!o.keep_images);
    assert!(o.pages.is_none());
}

#[test]
fn result_formats_parse_and_preserve_structured_fixtures() {
    assert_eq!(
        parse_result_format(" Markdown ").unwrap(),
        ResultFormat::Markdown
    );
    assert_eq!(parse_result_format("TEXT").unwrap(), ResultFormat::Text);
    assert_eq!(parse_result_format("raw").unwrap(), ResultFormat::Raw);
    assert_eq!(format_result("|", ResultFormat::Text), "|");
    assert!(parse_result_format("").is_err());
    assert!(parse_result_format("html").is_err());

    let raw = " \n<PAGE><BLOCK>title<LEVEL3>[1,2,3,4]<FORK>Résumé\n\
               <BLOCK>table[1,2,3,4]<FORK><table><tr><th>Name</th><th>Count</th></tr><tr><td>A</td><td>2</td></tr></table>\n\
               <PAGE><PAGE>\n  ";
    assert_eq!(format_result(raw, ResultFormat::Raw), raw);
    let md = format_result(raw, ResultFormat::Markdown);
    assert!(md.contains("### Résumé"));
    assert!(md.contains("<table><tr><th>Name</th><th>Count</th>"));
    let plain = format_result(raw, ResultFormat::Text);
    assert_eq!(plain.trim(), "Résumé\nName\tCount\nA\t2");

    let table = "## Inventory\n| Item | Count |\n| :--- | ---: |\n| bolts | 12 |";
    assert_eq!(format_result(table, ResultFormat::Markdown), table);
    assert_eq!(
        format_result(table, ResultFormat::Text),
        "Inventory\nItem\tCount\nbolts\t12"
    );
    assert_eq!(
        format_result("<BLOCK>table[1,2,3,4]<FORK><table><tr><td>A &amp; B</td><td>&amp;lt;</td></tr></table>", ResultFormat::Text),
        "A & B\t&lt;"
    );

    for raw in [raw, table] {
        for plain_text in [false, true] {
            let mut stream = AnnotationStripper::with_plain_text(plain_text);
            let mut rendered = String::new();
            for ch in raw.chars() {
                rendered.push_str(&stream.push(&ch.to_string()));
            }
            rendered.push_str(&stream.finish());
            assert_eq!(
                rendered.trim(),
                crate::output::clean_layout_annotations(raw, plain_text).trim()
            );
        }
    }
}

#[test]
fn ocr_options_validate_dry_multiplier() {
    let ok = |dm: Option<f32>| {
        OcrOptions {
            dry_multiplier: dm,
            ..OcrOptions::default()
        }
        .validate()
        .is_ok()
    };
    // 0.0 is a real value (DRY's own "off"), unlike repeat_penalty where <=0 is
    // degenerate; None and positive values are fine.
    assert!(ok(None));
    assert!(ok(Some(0.0)));
    assert!(ok(Some(0.8)));
    assert!(!ok(Some(-0.1)));
    assert!(!ok(Some(f32::NAN)));
    assert!(!ok(Some(f32::INFINITY)));
}

#[test]
fn ocr_options_validate_dry_base() {
    let ok = |db: Option<f32>| {
        OcrOptions {
            dry_base: db,
            ..OcrOptions::default()
        }
        .validate()
        .is_ok()
    };
    // Unlike dry_multiplier, 0.0 has no "off" meaning for a DRY base: the
    // exponential growth formula requires a positive base.
    assert!(ok(None));
    assert!(ok(Some(1.75)));
    assert!(!ok(Some(0.0)));
    assert!(!ok(Some(-1.0)));
    assert!(!ok(Some(f32::NAN)));
    assert!(!ok(Some(f32::INFINITY)));
}

/// Port of upstream DeepSeek-OCR's grounding cleanup: `label [x, y, x, y]`
/// prefixes go, `title` becomes a heading, annotation-only lines drop, and
/// ordinary markdown (links, small bracketed lists, >3-digit numbers) is
/// untouched. Uses the exact shape from the reported bug.
#[test]
fn strip_layout_annotations_cleans_grounded_output() {
    let raw = "title [168, 152, 838, 212]CLAUDE CODE\n\
               text [172, 218, 834, 248]The Definitive Guide to Agentic Development\n\
               image [138, 346, 868, 835]\n\
               footer [387, 875, 612, 893]Written by Claude Code";
    assert_eq!(
        strip_layout_annotations(raw),
        "# CLAUDE CODE\n\
         The Definitive Guide to Agentic Development\n\
         Written by Claude Code"
    );

    // Leaked special tokens (llama-server normally suppresses them) are removed
    // before the prefix match, so the tagged form cleans the same way.
    assert_eq!(
        strip_layout_annotations("<|det|>text [1, 2, 3, 4]<|/det|>Hi"),
        "Hi"
    );

    // Non-annotations pass through byte-for-byte.
    for line in [
        "see [1, 2] and [3, 4]",       // not 4 ints in one group
        "[link](https://example.com)", // no label
        "Total [10, 20, 3000, 4]x",    // 3000 exceeds the 0-999 coordinate space
        "| a [1] | b |",               // table cell
        "# CLAUDE CODE",               // already markdown
        "",                            // blank line preserved
    ] {
        assert_eq!(strip_layout_annotations(line), line, "mangled: {line:?}");
    }
}

/// The streaming stripper must survive an annotation prefix split across SSE
/// chunks, emit complete lines as they close, and hand back the residual tail.
#[test]
fn annotation_stripper_buffers_fragmented_chunks() {
    let mut s = AnnotationStripper::new();
    assert_eq!(s.push("tit"), "");
    assert_eq!(s.push("le [1, 2, 3, 4]CLA"), "");
    assert_eq!(s.push("UDE\ntext [5, 6, 7, 8]hi"), "# CLAUDE\n");
    assert_eq!(s.finish(), "hi");
    // A trailing annotation-only line strips to nothing.
    let mut s = AnnotationStripper::new();
    assert_eq!(s.push("body\nimage [9, 8, 7, 6]"), "body\n");
    assert_eq!(s.finish(), "");
}

/// OCR 2 returns page markers even for single images. A marker before a layout
/// header must not prevent cleanup; the stream can split either kind of token.
#[test]
fn ocr2_page_markers_and_box_lists_are_cleaned_in_stream_and_final_text() {
    let raw = "<PAGE>  <|det|>text [1, 2, 3, 4]<|/det|>Привет\n\
               <PAGE>\n\
               <|ref|>title<|/ref|><|det|>[[10, 20, 30, 40]]<|/det|>Heading\n\
               <|ref|>text<|/ref|><|det|>[[1, 2, 3, 4], [5, 6, 7, 8]]<|/det|>Body\n\
               <|det|>image [1, 2, 3, 4]<|/det|>";
    let expected = "Привет\n# Heading\nBody";
    assert_eq!(strip_layout_annotations(raw), expected);

    let mut stripper = AnnotationStripper::new();
    let mut streamed = String::new();
    // Character-sized chunks include token boundaries and non-ASCII content.
    for ch in raw.chars() {
        streamed.push_str(&stripper.push(&ch.to_string()));
    }
    streamed.push_str(&stripper.finish());
    assert_eq!(streamed.trim_end(), expected);

    for malformed in [
        "text [[1, 2, 3, 4]unfinished",
        "text [[1, 2, 3, 4], [5, 6]]Body",
        "text [[1, 2, 3, 4000]]Body",
    ] {
        assert_eq!(strip_layout_annotations(malformed), malformed);
    }
}

#[test]
fn ocr2_block_format_cleans_user_report_in_both_output_modes() {
    let raw = "<BLOCK>title<LEVEL1>[86, 6, 173, 24]<FORK>1.序\n\
               <BLOCK>text[75, 31, 974, 99]<FORK>『DARK SOULS』シリーズにおいて、人間とはなんでしょう。\n\
               <MERGE>\n\
               <BLOCK>text[86, 126, 971, 195]<FORK>…かつて火のはじまり、\n\
               火の後を待った……\n\
               <BLOCK>title[31, 498, 315, 519]<FORK>2-A. 火の種類\n\
               <BLOCK>title<LEVEL2>[31, 498, 315, 519]<FORK>Subsection\n\
               <BLOCK>te";
    let markdown = "# 1.序\n『DARK SOULS』シリーズにおいて、人間とはなんでしょう。\n…かつて火のはじまり、\n火の後を待った……\n# 2-A. 火の種類\n## Subsection";
    let plain = "1.序\n『DARK SOULS』シリーズにおいて、人間とはなんでしょう。\n…かつて火のはじまり、\n火の後を待った……\n2-A. 火の種類\nSubsection";
    for (plain_text, expected) in [(false, markdown), (true, plain)] {
        assert_eq!(
            crate::output::clean_layout_annotations(raw, plain_text),
            expected
        );
        let mut stripper = AnnotationStripper::with_plain_text(plain_text);
        let mut streamed = String::new();
        for ch in raw.chars() {
            streamed.push_str(&stripper.push(&ch.to_string()));
        }
        streamed.push_str(&stripper.finish());
        assert_eq!(streamed.trim_end(), expected);
    }
    assert_eq!(
        strip_layout_annotations("<BLOCK>text[1,2,3,4]<FORK>A<BLOCK>text[1,2,3,4]<FORK>B"),
        "A\nB"
    );
    assert_eq!(
        strip_layout_annotations("<table><tr><td>text</td></tr></table>"),
        "<table><tr><td>text</td></tr></table>"
    );
}

#[test]
fn ocr2_headers_without_block_marker_are_cleaned() {
    let raw = "6.そもそもはじまりの火が点いた要因は不明（ビッグバン？灰に由来?）\n\
               title<LEVEL1>[83, 7, 175, 25]<FORK>1.序\n\
               4.はじまいの火が陰と差异化\n\
               (ビッグバン？7)なにち、気化した出来？\n\
               title<LEVEL2>[113, 24, 175, 42]<FORK>1序\n\
               『DARK SOUL』シーガニによって、人間はなんてしょう。";
    let markdown = raw
        .replace("title<LEVEL1>[83, 7, 175, 25]<FORK>", "# ")
        .replace("title<LEVEL2>[113, 24, 175, 42]<FORK>", "## ");
    let plain = markdown.replace("# 1.序", "1.序").replace("## 1序", "1序");
    for (plain_text, expected) in [(false, markdown), (true, plain)] {
        assert_eq!(
            crate::output::clean_layout_annotations(raw, plain_text),
            expected
        );
        let mut stripper = AnnotationStripper::with_plain_text(plain_text);
        let mut streamed = String::new();
        for ch in raw.chars() {
            streamed.push_str(&stripper.push(&ch.to_string()));
        }
        streamed.push_str(&stripper.finish());
        assert_eq!(streamed, expected);
    }
    assert_eq!(strip_layout_annotations("text[1,2,3,4]<FORK>Body"), "Body");
    assert_eq!(
        strip_layout_annotations("title<LEVEL6>[1,2,3,4]<FORK>Deep"),
        "###### Deep"
    );
    assert_eq!(
        strip_layout_annotations("Use <LEVEL2> and <FORK> literally"),
        "Use <LEVEL2> and <FORK> literally"
    );
}

#[test]
fn resolve_output_path_cases() {
    let dir = Path::new("/out");
    // Default: {stem}.md under out_dir.
    assert_eq!(
        resolve_output_path(dir, None, "doc"),
        Path::new("/out/doc.md")
    );
    // Relative name, no extension -> append .md, joined under out_dir.
    assert_eq!(
        resolve_output_path(dir, Some(Path::new("report")), "doc"),
        Path::new("/out/report.md")
    );
    // Relative name with .md -> preserved.
    assert_eq!(
        resolve_output_path(dir, Some(Path::new("report.md")), "doc"),
        Path::new("/out/report.md")
    );
    // Non-.md extension -> left as typed (caller's choice).
    assert_eq!(
        resolve_output_path(dir, Some(Path::new("report.txt")), "doc"),
        Path::new("/out/report.txt")
    );
    // Absolute path -> used verbatim, ignoring out_dir (ext appended when missing).
    assert_eq!(
        resolve_output_path(dir, Some(Path::new("/tmp/x")), "doc"),
        Path::new("/tmp/x.md")
    );
    assert_eq!(
        resolve_output_path(dir, Some(Path::new("/tmp/x.md")), "doc"),
        Path::new("/tmp/x.md")
    );
}

#[test]
fn push_page_assembles_delimiters() {
    let mut md = String::new();
    push_page(&mut md, 0, "first");
    push_page(&mut md, 1, "second");
    assert_eq!(
        md.trim_start(),
        "<!-- page 1 -->\n\nfirst\n\n<!-- page 2 -->\n\nsecond"
    );
}

#[test]
fn parse_output_mode_cases() {
    assert_eq!(parse_output_mode("single").unwrap(), OutputMode::Single);
    assert_eq!(parse_output_mode("PAGES").unwrap(), OutputMode::Pages);
    assert_eq!(parse_output_mode(" Both ").unwrap(), OutputMode::Both);
    assert!(parse_output_mode("bogus").is_err());
    assert_eq!(OutputMode::default(), OutputMode::Single);
}

#[test]
fn write_markdown_output_modes() {
    let tmp = tempfile::tempdir().expect("tmp");
    let out_dir = tmp.path();
    let output = OcrOutput {
        combined: "<!-- page 1 -->\n\nA\n\n<!-- page 2 -->\n\nB".to_string(),
        pages: vec![(1, "A".to_string()), (2, "B".to_string())],
        kept_images: None,
        ..Default::default()
    };

    // Single: one combined file, no folder.
    let single =
        write_markdown_output(OutputMode::Single, out_dir, None, "doc", &output).expect("single");
    assert_eq!(single.len(), 1);
    let combined_path = out_dir.join("doc.md");
    assert_eq!(single[0], combined_path);
    assert_eq!(
        std::fs::read_to_string(&combined_path).unwrap(),
        output.combined
    );
    assert!(
        !out_dir.join("doc").exists(),
        "single must not create a folder"
    );

    // Pages: a folder of per-page files, no combined file. Names zero-padded so
    // page-01 sorts before page-02.
    let pages =
        write_markdown_output(OutputMode::Pages, out_dir, None, "doc", &output).expect("pages");
    assert_eq!(pages.len(), 2, "one path per page");
    let p1 = out_dir.join("doc").join("page-01.md");
    let p2 = out_dir.join("doc").join("page-02.md");
    assert_eq!(pages[0], p1);
    assert_eq!(pages[1], p2);
    assert!(
        p1.to_string_lossy() < p2.to_string_lossy(),
        "must sort lexically"
    );
    assert_eq!(std::fs::read_to_string(&p1).unwrap(), "A");
    assert_eq!(std::fs::read_to_string(&p2).unwrap(), "B");

    // Both: combined file AND the per-page folder (combined path first).
    let both =
        write_markdown_output(OutputMode::Both, out_dir, None, "doc", &output).expect("both");
    assert_eq!(both.len(), 3, "1 combined + 2 pages");
    assert_eq!(both[0], combined_path);
    assert_eq!(both[1], p1);
    assert_eq!(both[2], p2);
}

#[test]
fn write_markdown_output_zero_pads_large_page_counts() {
    // >99 pages: width grows to 3 so page-001 < page-010 < page-100 (lexical sort).
    let tmp = tempfile::tempdir().expect("tmp");
    let pages_text: Vec<(usize, String)> =
        (1..=150).map(|n| (n, format!("page {n} text"))).collect();
    let output = OcrOutput {
        combined: "combined".to_string(),
        pages: pages_text,
        kept_images: None,
        ..Default::default()
    };
    let written =
        write_markdown_output(OutputMode::Pages, tmp.path(), None, "big", &output).expect("pages");
    assert_eq!(written.len(), 150);
    let names: Vec<String> = written
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    // Sorted lexicographically because zero-padded to width 3.
    let mut sorted = names.clone();
    sorted.sort();
    assert_eq!(names, sorted, "page file names must sort lexicographically");
    assert_eq!(names[0], "page-001.md");
    assert_eq!(names[9], "page-010.md");
    assert_eq!(names[99], "page-100.md");
    assert_eq!(names[149], "page-150.md");
}

#[test]
fn write_markdown_output_pages_clears_stale_pages() {
    // Re-running pages mode over the SAME folder with a SHORTER document must not
    // leave the prior run's higher-numbered pages behind (silent doc mixing).
    let tmp = tempfile::tempdir().expect("tmp");
    let out_dir = tmp.path();

    let long = OcrOutput {
        combined: "long".to_string(),
        pages: (1..=3).map(|n| (n, format!("old {n}"))).collect(),
        kept_images: None,
        ..Default::default()
    };
    write_markdown_output(OutputMode::Pages, out_dir, None, "doc", &long).expect("first");
    assert!(out_dir.join("doc").join("page-03.md").exists());

    let short = OcrOutput {
        combined: "short".to_string(),
        pages: vec![(1, "new 1".to_string())],
        kept_images: None,
        ..Default::default()
    };
    let written =
        write_markdown_output(OutputMode::Pages, out_dir, None, "doc", &short).expect("second");
    assert_eq!(written.len(), 1);
    assert_eq!(
        std::fs::read_to_string(out_dir.join("doc").join("page-01.md")).unwrap(),
        "new 1"
    );
    // The stale page-02/page-03 from the longer run must be gone.
    assert!(
        !out_dir.join("doc").join("page-02.md").exists(),
        "stale page-02 must be cleared"
    );
    assert!(
        !out_dir.join("doc").join("page-03.md").exists(),
        "stale page-03 must be cleared"
    );
}

#[test]
fn duplicate_stems_flags_same_stem_inputs() {
    use std::path::PathBuf;
    let inputs = [
        PathBuf::from("/a/report.pdf"),
        PathBuf::from("/b/report.pdf"),
        PathBuf::from("/c/unique.pdf"),
    ];
    assert_eq!(duplicate_stems(&inputs), vec!["report".to_string()]);
    // No collision when every stem is distinct.
    let distinct = [PathBuf::from("/a/x.pdf"), PathBuf::from("/b/y.pdf")];
    assert!(duplicate_stems(&distinct).is_empty());
}

#[test]
fn run_ocr_job_rejects_missing_file() {
    // Non-network path: run_ocr_job must fail fast on a non-existent input
    // before touching preflight/network. Locks the early validation.
    let mut progress = |_: Progress| {};
    let err = run_ocr_job(
        Path::new("/nonexistent/ferrum-bite-1.pdf"),
        None,
        &OcrOptions::default(),
        &mut progress,
    );
    assert!(err.is_err());
    let msg = err.unwrap_err().to_string();
    assert!(msg.contains("not a file"), "unexpected error: {msg}");
}

#[test]
fn preview_cache_dir_is_deterministic_and_dpi_keyed() {
    // Same (file state, dpi) -> same dir; a different dpi -> different dir.
    // No pdftoppm: this locks the cache keying that decides hit vs re-render.
    let tmp = tempfile::tempdir().expect("tmp");
    let pdf = tmp.path().join("doc.pdf");
    std::fs::write(&pdf, b"%PDF-1.4 stub").expect("write stub");
    let root = tmp.path();

    let a = preview_cache_dir(&pdf, 144, root);
    let b = preview_cache_dir(&pdf, 144, root);
    let c = preview_cache_dir(&pdf, 72, root);
    assert_eq!(a, b, "same inputs must key to the same dir");
    assert_ne!(a, c, "different dpi must key to a different dir");
    assert!(a.starts_with(root.join("previews")));
}

/// EH-0003 acceptance 2: exercise the ocr:// state sequence (ServerReady ->
/// Page 1 -> Page 2 ...) without a live desktop session.
///
/// Strategy:
///   1. Spin up a minimal HTTP stub on a free port that returns a valid
///      OpenAI-style chat-completion response for any POST request.
///   2. Create a Server::for_test(port) pointing at it (dummy child, real port).
///   3. Rasterize a two-page fixture PDF via pdftoppm (skip on hosts without it).
///   4. Run ocr_pages and capture every Progress event in order.
///   5. Assert: planning, ordered request/page starts and completions, and two
///      completed physical pages with real source numbers and total always 2.
///
/// This proves: listeners would receive events in the correct state order
/// (download events are emitted by model::ensure_with_progress before
/// run_ocr_job calls on_progress(ServerReady); the ServerReady -> Page
/// subsequence is fully exercised here).
#[test]
fn ocr_state_sequence_ordering() {
    // Skip on hosts where pdftoppm is not installed (CI without poppler, etc.).
    if std::process::Command::new("pdftoppm")
        .arg("-v")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_err()
    {
        eprintln!("skipping ocr_state_sequence_ordering: pdftoppm not on PATH");
        return;
    }

    // --- 1. Stub HTTP server + 2. Server::for_test ------------------------
    let stub_port = spawn_stub_ocr_server();
    let srv = server::Server::for_test(stub_port).expect("for_test");

    // --- 3. Fixture PDF + pdftoppm ----------------------------------------
    let pdf_dir = tempfile::tempdir().expect("tmp pdf dir");
    let pdf_path = pdf_dir.path().join("fixture.pdf");
    std::fs::write(&pdf_path, two_page_pdf_bytes()).expect("write fixture pdf");

    // --- 4. Run ocr_pages + capture Progress events -----------------------
    let pdftoppm_bin = std::path::Path::new("pdftoppm");
    let opts = OcrOptions::default();
    let mut events: Vec<Progress> = Vec::new();
    let result = ocr_pages(
        &srv,
        pdftoppm_bin,
        &pdf_path,
        &opts,
        &mut |p: Progress| {
            events.push(p);
        },
        &|| false,
    );
    assert!(result.is_ok(), "ocr_pages failed: {:?}", result.err());

    // OcrOutput.pages must mirror the combined string: one entry per page,
    // each carrying the real 1-based page number (not the loop index).
    let out = result.unwrap();
    assert_complete_output(&out, &[1, 2]);
    assert_eq!(
        out.pages.len(),
        2,
        "OcrOutput.pages must hold one entry per page"
    );
    assert_eq!(out.pages[0].0, 1, "first entry carries real page number 1");
    assert_eq!(out.pages[1].0, 2, "second entry carries real page number 2");

    // --- 5. Assert ordering -----------------------------------------------
    // Filter to Page events only (Download events are from model::ensure_with_progress
    // which is not called by ocr_pages; ServerReady is emitted by run_ocr_job
    // before calling ocr_pages). From ocr_pages we expect exactly 2 Page events.
    let page_events: Vec<(usize, usize)> = events
        .iter()
        .filter_map(|e| {
            if let Progress::Page { page, total } = e {
                Some((*page, *total))
            } else {
                None
            }
        })
        .collect();

    assert_eq!(
        page_events.len(),
        2,
        "expected 2 Page events, got {:?}",
        page_events
    );
    assert_eq!(
        page_events[0],
        (1, 2),
        "first event should be Page{{page:1, total:2}}"
    );
    assert_eq!(
        page_events[1],
        (2, 2),
        "second event should be Page{{page:2, total:2}}"
    );
    // Raster poll ticks may vary. The remaining sequence must prove completion,
    // not merely the arrival of provisional text. JSON fallback emits one chunk
    // per page, and Auto uses independent Pages requests for this unverified engine.
    let labels: Vec<_> = events
        .iter()
        .filter(|event| !matches!(event, Progress::Rasterizing { .. }))
        .map(progress_label)
        .collect();
    assert_eq!(
        labels,
        [
            "plan",
            "window_started",
            "page",
            "partial_text",
            "page_completed",
            "window_completed",
            "window_started",
            "page",
            "partial_text",
            "page_completed",
            "window_completed",
        ],
        "unexpected state sequence: {events:?}"
    );
    let plan = out.plan.as_ref().unwrap();
    assert_eq!(plan.effective, ProcessingMode::Pages);
    assert!(!plan.verified);
    let windows: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            Progress::WindowStarted {
                index,
                total,
                source_pages,
            } => Some((*index, *total, source_pages.as_slice())),
            _ => None,
        })
        .collect();
    assert_eq!(windows, [(0, 2, &[1][..]), (1, 2, &[2][..])]);
    let completed_windows: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            Progress::WindowCompleted {
                index,
                completed,
                total,
            } => Some((*index, *completed, *total)),
            _ => None,
        })
        .collect();
    assert_eq!(completed_windows, [(0, 1, 2), (1, 2, 2)]);
    assert_eq!(completed_page_events(&events), [(1, 1, 2), (2, 2, 2)]);
    let partials: Vec<(usize, &str)> = events
        .iter()
        .filter_map(|e| match e {
            Progress::PartialText { page, chunk } => Some((*page, chunk.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(
        partials,
        vec![(1, "# page text"), (2, "# page text")],
        "expected one PartialText per page from the non-SSE fallback"
    );
}

#[test]
fn render_pages_returns_cached_pngs_without_pdftoppm() {
    // Cache-hit path: seed the keyed dir with page PNGs, then render_pages must
    // return them sorted by page number and never run pdftoppm (a bogus binary
    // path proves it is not invoked on a hit).
    let tmp = tempfile::tempdir().expect("tmp");
    let pdf = tmp.path().join("doc.pdf");
    std::fs::write(&pdf, b"%PDF-1.4 stub").expect("write stub");
    let root = tmp.path();

    let dir = preview_cache_dir(&pdf, 144, root);
    std::fs::create_dir_all(&dir).expect("mk cache dir");
    // Out of order on disk; render_pages must return them 1,2,10.
    for n in [10u32, 1, 2] {
        std::fs::write(dir.join(format!("page-{n}.png")), b"\x89PNG").expect("seed png");
    }

    let bogus = Path::new("/nonexistent/pdftoppm");
    let pages = render_pages(bogus, &pdf, 144, root, None).expect("cache hit");
    let names: Vec<_> = pages
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["page-1.png", "page-2.png", "page-10.png"]);
}

/// A page range OCRs only the selected pages AND labels them with the real page
/// number, not the loop index. Selecting page 2 of a 2-page PDF must produce a
/// single `<!-- page 2 -->` block (regression guard for the base+i numbering).
#[test]
fn ocr_pages_honors_page_range() {
    if std::process::Command::new("pdftoppm")
        .arg("-v")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_err()
    {
        eprintln!("skipping ocr_pages_honors_page_range: pdftoppm not on PATH");
        return;
    }

    let stub_port = spawn_stub_ocr_server();
    let srv = server::Server::for_test(stub_port).expect("for_test");

    let pdf_dir = tempfile::tempdir().expect("tmp pdf dir");
    let pdf_path = pdf_dir.path().join("fixture.pdf");
    std::fs::write(&pdf_path, two_page_pdf_bytes()).expect("write fixture pdf");

    let opts = OcrOptions {
        pages: Some((2, Some(2))),
        ..OcrOptions::default()
    };
    let mut events: Vec<Progress> = Vec::new();
    let out = ocr_pages(
        &srv,
        std::path::Path::new("pdftoppm"),
        &pdf_path,
        &opts,
        &mut |p: Progress| events.push(p),
        &|| false,
    )
    .expect("ocr_pages with range");

    // Exactly one page OCR'd, and it is reported/labeled as page 2.
    let page_events: Vec<(usize, usize)> = events
        .iter()
        .filter_map(|e| match e {
            Progress::Page { page, total } => Some((*page, *total)),
            _ => None,
        })
        .collect();
    assert_eq!(
        page_events,
        vec![(2, 1)],
        "should OCR only page 2 of 1 selected"
    );
    assert!(
        out.combined.contains("<!-- page 2 -->"),
        "markdown must carry the real page number: {}",
        out.combined
    );
    assert!(
        !out.combined.contains("<!-- page 1 -->"),
        "page 1 must not be OCR'd: {}",
        out.combined
    );
    // Per-page capture mirrors the combined string: one entry carrying the real
    // page number (2), not the loop index (1). Locks the regression this test guards.
    assert_eq!(out.pages.len(), 1, "one-page range -> one per-page entry");
    assert_eq!(
        out.pages[0].0, 2,
        "per-page entry must carry the real page number"
    );
}

/// `ocr_pages` must surface `Progress::Truncated` end to end when the model's
/// response carries `finish_reason: "length"` (hit max_tokens without a natural
/// stop) -- not just at the lower `OcrResult`/`finish_reason()` unit-test level
/// (`src/server/tests.rs`), which never runs `ocr_pages`/`job.rs`'s wiring.
#[test]
fn ocr_pages_emits_truncated_on_finish_reason_length() {
    if std::process::Command::new("pdftoppm")
        .arg("-v")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_err()
    {
        eprintln!(
            "skipping ocr_pages_emits_truncated_on_finish_reason_length: pdftoppm not on PATH"
        );
        return;
    }

    let stub_port = spawn_stub_ocr_server_truncated("# page text");
    let srv = server::Server::for_test(stub_port).expect("for_test");

    let pdf_dir = tempfile::tempdir().expect("tmp pdf dir");
    let pdf_path = pdf_dir.path().join("fixture.pdf");
    std::fs::write(&pdf_path, two_page_pdf_bytes()).expect("write fixture pdf");

    let opts = OcrOptions {
        pages: Some((1, Some(1))),
        ..OcrOptions::default()
    };
    let mut events: Vec<Progress> = Vec::new();
    let out = ocr_pages(
        &srv,
        std::path::Path::new("pdftoppm"),
        &pdf_path,
        &opts,
        &mut |p: Progress| events.push(p),
        &|| false,
    )
    .expect("ocr_pages with a truncated stub response");

    let truncated_pages: Vec<usize> = events
        .iter()
        .filter_map(|e| match e {
            Progress::Truncated { page } => Some(*page),
            _ => None,
        })
        .collect();
    assert_eq!(
        truncated_pages,
        vec![1],
        "finish_reason:\"length\" must surface as Progress::Truncated{{page:1}}: {events:?}"
    );
    // The page's (garbage-suspect) text is still written, not dropped.
    assert_eq!(out.pages[0].1, "# page text");
}

/// Cancellation on entry returns an empty failed checkpoint, before planning,
/// rasterization or inference. It must never imply a completed document.
#[test]
fn ocr_pages_aborts_when_cancelled() {
    if std::process::Command::new("pdftoppm")
        .arg("-v")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_err()
    {
        eprintln!("skipping ocr_pages_aborts_when_cancelled: pdftoppm not on PATH");
        return;
    }

    let stub_port = spawn_stub_ocr_server();
    let srv = server::Server::for_test(stub_port).expect("for_test");

    let pdf_dir = tempfile::tempdir().expect("tmp pdf dir");
    let pdf_path = pdf_dir.path().join("fixture.pdf");
    std::fs::write(&pdf_path, two_page_pdf_bytes()).expect("write fixture pdf");

    let opts = OcrOptions::default();
    let mut events: Vec<Progress> = Vec::new();
    let result = ocr_pages(
        &srv,
        std::path::Path::new("pdftoppm"),
        &pdf_path,
        &opts,
        &mut |p: Progress| events.push(p),
        &|| true,
    );

    let out = result.expect("cancellation must return a checkpoint");
    assert_eq!(out.completeness, Completeness::Failed);
    assert_eq!(out.stop_reason.as_deref(), Some("cancelled"));
    assert_eq!((out.completed_pages, out.expected_pages), (0, 0));
    assert!(out.plan.is_none(), "cancel before discovering source pages");
    assert!(out.document.is_none());
    assert!(out.raw_responses.is_empty());
    assert!(out.raw_pages.is_empty());
    assert!(out.pages.is_empty());
    assert!(out.combined.is_empty());
    assert!(out.kept_images.is_none(), "no resources were prepared");
    assert!(out.layout_pdf.is_none());
    assert!(out.pdf_diagnostics.is_empty());
    assert!(out.artifacts.is_empty());
    assert_eq!(events.len(), 1, "no work may start: {events:?}");
    assert!(matches!(
        &events[0],
        Progress::Incomplete { reason } if reason == "cancelled"
    ));
}

/// End-to-end through the real rasterize+request loop: layout-annotated model
/// output must reach the caller stripped, in the final page text AND in the
/// concatenated PartialText stream, based only on the selected result format.
#[test]
fn ocr_pages_strips_layout_annotations() {
    let raw = "  <PAGE><BLOCK>title<LEVEL1>[168, 152, 838, 212]<FORK>CLAUDE CODE\n\
               <MERGE>\n\
               <BLOCK>footer[387, 875, 612, 893]<FORK>Written by Claude Code\n \n";
    let cleaned = "# CLAUDE CODE\nWritten by Claude Code";

    // The HTTP stub only needs an image signature. This tests the shared output
    // pipeline without requiring Poppler or real model weights.
    let img_dir = tempfile::tempdir().expect("tmp img dir");
    let img_path = img_dir.path().join("scan.png");
    std::fs::write(&img_path, b"\x89PNG\r\n\x1a\n").expect("write image signature");

    let run = |opts: &OcrOptions| -> (OcrOutput, String) {
        let stub_port = spawn_stub_ocr_server_with(raw);
        let srv = server::Server::for_test(stub_port).expect("for_test");
        let mut partials = String::new();
        let out = ocr_pages(
            &srv,
            std::path::Path::new("/nonexistent/pdftoppm"),
            &img_path,
            opts,
            &mut |p: Progress| {
                if let Progress::PartialText { page: 1, chunk } = p {
                    partials.push_str(&chunk);
                }
            },
            &|| false,
        )
        .expect("ocr_pages");
        (out, partials)
    };

    // Default prompt ("Multi page parsing.") -> stripped everywhere.
    let (out, partials) = run(&OcrOptions::default());
    assert_eq!(out.raw_pages, vec![(1, raw.into())]);
    assert!(out.layout_pdf.is_none());
    assert_eq!(out.pages[0].1, cleaned, "final page text must be stripped");
    assert_eq!(
        partials.trim_end(),
        cleaned,
        "live PartialText stream must be stripped too"
    );
    assert!(
        out.combined.contains(cleaned) && !out.combined.contains("[168, 152"),
        "combined markdown must be stripped: {:?}",
        out.combined
    );

    let free = OcrOptions {
        result_format: ResultFormat::Text,
        ..OcrOptions::default()
    };
    let (out, partials) = run(&free);
    assert_eq!(out.pages[0].1, "CLAUDE CODE\nWritten by Claude Code");
    assert_eq!(partials.trim_end(), "CLAUDE CODE\nWritten by Claude Code");
    assert!(!out.combined.contains("<PAGE>"));

    // The prompt no longer changes an explicit Markdown selection.
    let grounding = OcrOptions {
        prompt: "<|grounding|>Convert the document to markdown.".to_string(),
        ..OcrOptions::default()
    };
    let (out, partials) = run(&grounding);
    assert_eq!(out.pages[0].1, cleaned);
    assert_eq!(partials.trim_end(), cleaned);

    let raw_opts = OcrOptions {
        result_format: ResultFormat::Raw,
        ..OcrOptions::default()
    };
    let (out, partials) = run(&raw_opts);
    assert_eq!(out.pages[0].1, raw);
    assert_eq!(
        out.combined, raw,
        "raw never adds application Markdown delimiters"
    );
    assert_eq!(partials, raw);

    let free_prompt = OcrOptions {
        prompt: "Free OCR.".to_string(),
        ..OcrOptions::default()
    };
    let (out, _) = run(&free_prompt);
    assert_eq!(
        out.pages[0].1, cleaned,
        "format is independent of legacy free prompt"
    );
}

#[test]
fn optional_layout_pdf_preserves_raw_and_works_with_every_primary_format_and_mode() {
    let root = tempfile::tempdir().unwrap();
    let input = root.path().join("scan.png");
    image::RgbImage::from_pixel(800, 1200, image::Rgb([30, 100, 200]))
        .save(&input)
        .unwrap();
    let raw = "<PAGE><BLOCK>title<LEVEL1>[100,100,900,200]<FORK>Привет searchable\n<BLOCK>image[100,300,900,800]<FORK>";
    for format in [
        ResultFormat::Markdown,
        ResultFormat::Text,
        ResultFormat::Raw,
    ] {
        let srv = server::Server::for_test(spawn_stub_ocr_server_with(raw)).unwrap();
        let opts = OcrOptions {
            save_layout_pdf: true,
            result_format: format,
            ..Default::default()
        };
        let out = ocr_pages(
            &srv,
            Path::new("/unused"),
            &input,
            &opts,
            &mut |_| {},
            &|| false,
        )
        .unwrap();
        assert_complete_output(&out, &[1]);
        assert_eq!(out.raw_pages, vec![(1, raw.into())]);
        assert_eq!(out.pages[0].1, format_result(raw, format).trim());
        assert!(
            out.kept_images.is_none(),
            "PDF generation must not retain source images"
        );
        assert!(
            out.pdf_diagnostics
                .iter()
                .all(|d| d.code != "pdf_export_failed"),
            "{:?}",
            out.pdf_diagnostics
        );
        let bytes = out.layout_pdf.as_ref().unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
        for mode in [OutputMode::Single, OutputMode::Pages, OutputMode::Both] {
            let dest = tempfile::tempdir().unwrap();
            let primary = write_markdown_output(mode, dest.path(), None, "scan", &out).unwrap();
            assert_eq!(primary.len(), if mode == OutputMode::Both { 2 } else { 1 });
            assert!(primary.iter().all(|p| p.extension().unwrap() == "md"));
            crate::pdf_export::write_pdf_bytes(&dest.path().join("scan.ocr.pdf"), bytes, &|| false)
                .unwrap();
            assert_eq!(
                std::fs::read_to_string(&primary[0]).unwrap(),
                if mode == OutputMode::Pages {
                    &out.pages[0].1
                } else {
                    &out.combined
                }
                .as_str()
            );
            if mode == OutputMode::Both {
                assert_eq!(
                    std::fs::read_to_string(&primary[1]).unwrap(),
                    out.pages[0].1
                );
            }
            assert_eq!(
                std::fs::read(dest.path().join("scan.ocr.pdf")).unwrap(),
                *bytes
            );
        }
    }
}

#[test]
fn optional_layout_pdf_failure_never_discards_primary_or_raw() {
    let root = tempfile::tempdir().unwrap();
    let input = root.path().join("broken.png");
    // Enough for the existing OCR sniff, deliberately invalid for PDF resources.
    std::fs::write(&input, b"\x89PNG\r\n\x1a\n").unwrap();
    for ambiguous in [false, true] {
        let mut raw = "<PAGE><BLOCK>text[10,10,900,900]<FORK>Keep this text".to_string();
        if ambiguous {
            raw.push_str("<PAGE><BLOCK>text[10,10,900,900]<FORK>Unmapped extra page");
        }
        for result_format in [
            ResultFormat::Markdown,
            ResultFormat::Text,
            ResultFormat::Raw,
        ] {
            let srv = server::Server::for_test(spawn_stub_ocr_server_with(&raw)).unwrap();
            let mut events = Vec::new();
            let out = ocr_pages(
                &srv,
                Path::new("/unused"),
                &input,
                &OcrOptions {
                    save_layout_pdf: true,
                    result_format,
                    ..Default::default()
                },
                &mut |event| events.push(event),
                &|| false,
            )
            .unwrap();
            assert_eq!(out.raw_responses.len(), 1);
            let record = &out.raw_responses[0];
            assert_eq!(record.window_index, 0);
            assert_eq!(record.source_pages, [1]);
            assert_eq!(record.raw, raw, "exact request response must survive");
            assert_eq!(record.finish_reason.as_deref(), Some("stop"));
            assert_eq!(out.expected_pages, 1);
            assert!(out.layout_pdf.is_none());
            assert!(out.kept_images.is_none());
            assert!(out.artifacts.is_empty());
            if ambiguous {
                let reason = "page_marker_mismatch: expected 1 <PAGE> markers, received 2";
                assert_eq!(out.completeness, Completeness::Failed);
                assert_eq!(out.completed_pages, 0);
                assert_eq!(out.stop_reason.as_deref(), Some(reason));
                assert!(!record.complete);
                assert_eq!(record.stop_reason.as_deref(), Some(reason));
                // Provisional text is not evidence for assigning either response
                // page to the single source image or exporting a physical PDF.
                assert!(out.raw_pages.is_empty());
                assert!(out.pages.is_empty());
                let document = out.document.as_ref().unwrap();
                assert!(document.pages.is_empty());
                assert!(document
                    .diagnostics
                    .iter()
                    .any(|d| d.code == "page_marker_mismatch"));
                assert!(completed_page_events(&events).is_empty());
                assert!(!events.iter().any(|event| matches!(
                    event,
                    Progress::PdfRendering { .. } | Progress::WindowCompleted { .. }
                )));
                assert!(
                    matches!(events.last(), Some(Progress::Incomplete { reason: r }) if r == reason)
                );
                assert!(out.pdf_diagnostics.is_empty(), "no mapped page to export");
                assert_eq!(
                    out.combined,
                    if result_format == ResultFormat::Raw {
                        &raw
                    } else {
                        ""
                    }
                );
            } else {
                // A PDF-only failure must leave successful recognition intact.
                assert_complete_output(&out, &[1]);
                assert_eq!(out.raw_pages, [(1, raw.clone())]);
                assert_eq!(out.pages, [(1, format_result(&raw, result_format))]);
                assert!(out.combined.contains("Keep this text"));
                assert_eq!(completed_page_events(&events), [(1, 1, 1)]);
                assert_eq!(out.pdf_diagnostics.len(), 1);
                assert_eq!(out.pdf_diagnostics[0].code, "pdf_export_failed");
                assert!(!events
                    .iter()
                    .any(|event| matches!(event, Progress::Incomplete { .. })));
            }
            for mode in [OutputMode::Single, OutputMode::Pages, OutputMode::Both] {
                let dest = tempfile::tempdir().unwrap();
                let written =
                    write_markdown_output(mode, dest.path(), None, "saved", &out).unwrap();
                let combined_count = usize::from(mode != OutputMode::Pages);
                let page_count = if mode == OutputMode::Single {
                    0
                } else {
                    out.pages.len()
                };
                assert_eq!(written.len(), combined_count + page_count);
                if combined_count == 1 {
                    assert_eq!(std::fs::read_to_string(&written[0]).unwrap(), out.combined);
                }
                for (path, (_, text)) in written[combined_count..].iter().zip(&out.pages) {
                    assert_eq!(std::fs::read_to_string(path).unwrap(), *text);
                }
                if ambiguous {
                    assert!(!dest.path().join("saved/page-01.md").exists());
                    assert!(!dest.path().join("saved/page-02.md").exists());
                }
            }
        }
    }
}

#[test]
fn optional_layout_pdf_page_range_uses_selected_source_dimensions() {
    if preflight::locate("pdftoppm").is_none() || preflight::locate("pdfinfo").is_none() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let input = root.path().join("source.pdf");
    let mut doc = crate::layout::parse_layout("<PAGE>Portrait<PAGE>Landscape", 300.0, 500.0);
    doc.pages[1].width_pt = 500.0;
    doc.pages[1].height_pt = 300.0;
    crate::pdf_export::export_pdf(&doc, &input, &|| false, &mut |_, _| {}).unwrap();
    let raw = "<PAGE><BLOCK>text[50,50,950,950]<FORK>Selected page";
    let srv = server::Server::for_test(spawn_stub_ocr_server_with(raw)).unwrap();
    let mut events = Vec::new();
    let out = ocr_pages(
        &srv,
        Path::new("pdftoppm"),
        &input,
        &OcrOptions {
            save_layout_pdf: true,
            pages: Some((2, Some(2))),
            ..Default::default()
        },
        &mut |event| events.push(event),
        &|| false,
    )
    .unwrap();
    assert_complete_output(&out, &[2]);
    assert_eq!(out.raw_pages, vec![(2, raw.into())]);
    assert_eq!(out.pages[0].0, 2);
    assert_eq!(completed_page_events(&events), [(2, 1, 1)]);
    let page = &out.document.as_ref().unwrap().pages[0];
    assert_eq!((page.width_pt, page.height_pt), (500.0, 300.0));
    let output = root.path().join("selected.pdf");
    std::fs::write(&output, out.layout_pdf.unwrap()).unwrap();
    let info = std::process::Command::new("pdfinfo")
        .arg(&output)
        .output()
        .unwrap();
    assert!(info.status.success(), "{:?}", info.stderr);
    let info = String::from_utf8_lossy(&info.stdout);
    assert!(info.contains("500 x 300 pts"), "{info}");
    assert!(
        info.lines()
            .any(|line| line.starts_with("Pages:") && line.trim_end().ends_with('1')),
        "{info}"
    );
}

#[test]
fn optional_layout_pdf_progress_is_a_separate_phase_after_all_recognition() {
    let Some(pdftoppm) = preflight::locate("pdftoppm") else {
        return;
    };
    let root = tempfile::tempdir().unwrap();
    let input = root.path().join("source.pdf");
    std::fs::write(&input, two_page_pdf_bytes()).unwrap();
    let srv = server::Server::for_test(spawn_stub_ocr_server_with(
        "<PAGE><BLOCK>text[50,50,950,950]<FORK>Recognized page",
    ))
    .unwrap();
    for save_layout_pdf in [false, true] {
        let mut events = Vec::new();
        let out = ocr_pages(
            &srv,
            &pdftoppm,
            &input,
            &OcrOptions {
                save_layout_pdf,
                ..Default::default()
            },
            &mut |event| events.push(event),
            &|| false,
        )
        .unwrap();
        assert_complete_output(&out, &[1, 2]);
        assert_eq!(completed_page_events(&events), [(1, 1, 2), (2, 2, 2)]);
        let progress: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                Progress::PdfRendering { completed, total } => Some((*completed, *total)),
                _ => None,
            })
            .collect();
        if save_layout_pdf {
            assert!(out.layout_pdf.is_some(), "{:?}", out.pdf_diagnostics);
            assert_eq!(progress, vec![(0, 2), (1, 2), (2, 2)]);
            let phase_start = events
                .iter()
                .position(|event| matches!(event, Progress::PdfRendering { .. }))
                .unwrap();
            assert_eq!(
                events[..phase_start]
                    .iter()
                    .filter(|event| matches!(event, Progress::PageCompleted { .. }))
                    .count(),
                2
            );
            assert!(matches!(
                events[phase_start - 1],
                Progress::WindowCompleted {
                    index: 1,
                    completed: 2,
                    total: 2
                }
            ));
            assert!(
                events[phase_start..]
                    .iter()
                    .all(|event| matches!(event, Progress::PdfRendering { .. })),
                "Recognition events must precede the PDF phase: {events:?}"
            );
        } else {
            assert!(out.layout_pdf.is_none());
            assert!(progress.is_empty(), "PDF phase must be opt-in");
        }
    }
}

#[cfg(unix)]
#[test]
fn cancelled_optional_pdf_run_honors_raster_resource_policy() {
    use std::{cell::Cell, os::unix::fs::PermissionsExt};
    let Some(pdftoppm) = preflight::locate("pdftoppm") else {
        return;
    };
    let root = tempfile::tempdir().unwrap();
    let input = root.path().join("source.pdf");
    std::fs::write(&input, two_page_pdf_bytes()).unwrap();
    let marker = root.path().join("raster-prefix");
    let wrapper = root.path().join("pdftoppm-wrapper");
    std::fs::write(&wrapper, format!("#!/bin/sh\nfor arg; do last=\"$arg\"; done\nprintf '%s' \"$last\" > '{}'\nexec '{}' \"$@\"\n", marker.display(), pdftoppm.display())).unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let srv = server::Server::for_test(spawn_stub_ocr_server_with("<PAGE>Recognized")).unwrap();
    for keep_images in [false, true] {
        for before_pdf in [true, false] {
            let cancel = Cell::new(false);
            let mut events = Vec::new();
            let out = ocr_pages(
                &srv,
                &wrapper,
                &input,
                &OcrOptions {
                    save_layout_pdf: true,
                    keep_images,
                    ..Default::default()
                },
                &mut |event| {
                    if matches!(&event, Progress::WindowCompleted { completed: 2, .. })
                        && before_pdf
                        || matches!(&event, Progress::PdfRendering { completed: 1, .. })
                            && !before_pdf
                    {
                        cancel.set(true);
                    }
                    events.push(event);
                },
                &|| cancel.get(),
            )
            .expect("cancellation must preserve the recognition checkpoint");
            assert!(
                cancel.get(),
                "the requested cancellation point must be reached"
            );
            assert_eq!(out.completeness, Completeness::Incomplete);
            assert_eq!(out.stop_reason.as_deref(), Some("cancelled"));
            assert_eq!((out.completed_pages, out.expected_pages), (2, 2));
            assert_eq!(
                out.pages,
                [(1, "Recognized".into()), (2, "Recognized".into())]
            );
            assert_eq!(
                out.raw_pages,
                [
                    (1, "<PAGE>Recognized".into()),
                    (2, "<PAGE>Recognized".into())
                ]
            );
            assert_eq!(out.raw_responses.len(), 2);
            for (index, record) in out.raw_responses.iter().enumerate() {
                assert_eq!(record.window_index, index);
                assert_eq!(record.source_pages, [index + 1]);
                assert_eq!(record.raw, "<PAGE>Recognized");
                assert_eq!(record.finish_reason.as_deref(), Some("stop"));
                assert!(record.complete, "OCR completed before the stop");
                assert!(record.stop_reason.is_none());
            }
            assert_eq!(completed_page_events(&events), [(1, 1, 2), (2, 2, 2)]);
            assert!(
                out.layout_pdf.is_none(),
                "never return a partial PDF as a completed output"
            );
            assert!(out.artifacts.is_empty());
            assert!(
                matches!(events.last(), Some(Progress::Incomplete { reason }) if reason == "cancelled")
            );
            let pdf_progress: Vec<_> = events
                .iter()
                .filter_map(|event| match event {
                    Progress::PdfRendering { completed, total } => Some((*completed, *total)),
                    _ => None,
                })
                .collect();
            if before_pdf {
                assert!(
                    pdf_progress.is_empty(),
                    "Stop before export must prevent the PDF phase"
                );
                assert!(out.pdf_diagnostics.is_empty());
            } else {
                assert_eq!(
                    pdf_progress,
                    [(0, 2), (1, 2)],
                    "Stop must prevent rendering page 2"
                );
                assert_eq!(out.pdf_diagnostics.len(), 1);
                assert_eq!(out.pdf_diagnostics[0].code, "pdf_export_failed");
                assert!(out.pdf_diagnostics[0].message.contains("cancelled"));
            }
            let prefix = std::fs::read_to_string(&marker).unwrap();
            // Controlled rendering stages in <tmp>/source-N/.raster-*/ before
            // publishing each page into <tmp>/source-N/.
            let staging_dir = Path::new(&prefix).parent().unwrap();
            assert!(!staging_dir.exists(), "render staging must be cleaned up");
            let raster_dir = staging_dir.parent().unwrap().parent().unwrap();
            let document = out.document.as_ref().unwrap();
            assert_eq!(
                document.pages.iter().map(|p| p.number).collect::<Vec<_>>(),
                [1, 2]
            );
            if keep_images {
                assert_eq!(out.kept_images.as_deref(), Some(raster_dir));
                for page in &document.pages {
                    let image = page
                        .source_image
                        .as_ref()
                        .expect("explicitly retained raster");
                    assert!(image.starts_with(raster_dir));
                    assert!(
                        image::image_dimensions(image).is_ok(),
                        "retained PNG must be usable"
                    );
                }
                std::fs::remove_dir_all(raster_dir).unwrap();
            } else {
                assert!(out.kept_images.is_none());
                assert!(document
                    .pages
                    .iter()
                    .all(|page| page.source_image.is_none()));
            }
            assert!(
                !raster_dir.exists(),
                "unretained/test-owned raster temp must be removed"
            );
        }
    }
}

#[test]
fn ocr_pages_retains_empty_page_results_in_every_format() {
    let img_dir = tempfile::tempdir().unwrap();
    let img_path = img_dir.path().join("empty.png");
    std::fs::write(&img_path, b"\x89PNG\r\n\x1a\n").unwrap();
    let raw = "\n<PAGE>\n<|det|>image [1,2,3,4]<|/det|>\n";
    for result_format in [
        ResultFormat::Markdown,
        ResultFormat::Text,
        ResultFormat::Raw,
    ] {
        let srv = server::Server::for_test(spawn_stub_ocr_server_with(raw)).unwrap();
        let opts = OcrOptions {
            result_format,
            ..OcrOptions::default()
        };
        let out = ocr_pages(
            &srv,
            Path::new("/nonexistent/pdftoppm"),
            &img_path,
            &opts,
            &mut |_| {},
            &|| false,
        )
        .unwrap();
        assert_eq!(
            out.pages.len(),
            1,
            "an empty model page must still have a numbered entry"
        );
        assert_eq!(out.pages[0].0, 1);
        match result_format {
            ResultFormat::Markdown => {
                assert_eq!(out.pages[0].1, "");
                assert!(out.combined.starts_with("<!-- page 1 -->"));
            }
            ResultFormat::Text => {
                assert_eq!(out.pages[0].1, "");
                assert_eq!(out.combined, "");
            }
            ResultFormat::Raw => {
                assert_eq!(out.pages[0].1, raw);
                assert_eq!(out.combined, raw);
            }
        }
    }
}

/// A single recognized image file skips pdftoppm entirely: OCR'd as one
/// synthetic page. Uses a bogus pdftoppm path to prove the PDF branch is
/// genuinely not invoked, not merely coincidentally fast.
#[test]
fn ocr_pages_ocrs_a_single_image_directly() {
    let stub_port = spawn_stub_ocr_server();
    let srv = server::Server::for_test(stub_port).expect("for_test");

    let img_dir = tempfile::tempdir().expect("tmp img dir");
    let img_path = img_dir.path().join("scan.png");
    // Only the magic bytes matter for sniff_image_mime; the rest is padding.
    std::fs::write(
        &img_path,
        [0x89u8, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0],
    )
    .unwrap();

    let mut events: Vec<Progress> = Vec::new();
    let out = ocr_pages(
        &srv,
        Path::new("/nonexistent/pdftoppm"),
        &img_path,
        &OcrOptions::default(),
        &mut |p: Progress| events.push(p),
        &|| false,
    )
    .expect("ocr_pages on a raw image");

    assert_eq!(out.pages.len(), 1);
    assert_eq!(out.pages[0].0, 1);
    let page_events: Vec<(usize, usize)> = events
        .iter()
        .filter_map(|e| match e {
            Progress::Page { page, total } => Some((*page, *total)),
            _ => None,
        })
        .collect();
    assert_eq!(page_events, vec![(1, 1)]);
}

/// keep_images on a single-image (non-PDF) input must actually preserve the
/// image: the PDF path writes rasterized pages into the same tempdir kept via
/// tmp.keep(), but a raw image input previously read the original file
/// in-place and never copied it in, so keep_images silently kept an empty dir.
#[test]
fn ocr_pages_keep_images_preserves_single_image_input() {
    let stub_port = spawn_stub_ocr_server();
    let srv = server::Server::for_test(stub_port).expect("for_test");

    let img_dir = tempfile::tempdir().expect("tmp img dir");
    let img_path = img_dir.path().join("scan.png");
    let png_bytes = [0x89u8, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0];
    std::fs::write(&img_path, png_bytes).unwrap();

    let opts = OcrOptions {
        keep_images: true,
        ..OcrOptions::default()
    };
    let out = ocr_pages(
        &srv,
        Path::new("/nonexistent/pdftoppm"),
        &img_path,
        &opts,
        &mut |_: Progress| {},
        &|| false,
    )
    .expect("ocr_pages with keep_images on a raw image");

    let kept_dir = out.kept_images.expect("keep_images set -> Some(dir)");
    let entries: Vec<_> = std::fs::read_dir(&kept_dir)
        .expect("read kept dir")
        .collect();
    assert_eq!(
        entries.len(),
        1,
        "kept dir must contain the image, not be empty: {kept_dir:?}"
    );
    let kept_file = entries.into_iter().next().unwrap().unwrap().path();
    assert_eq!(
        std::fs::read(&kept_file).unwrap(),
        png_bytes,
        "kept file must be a byte-identical copy of the source image"
    );
}

/// A file whose content doesn't match its claimed extension (real JPEG bytes
/// named `.png`) must be rejected before it reaches the model, not silently
/// sent under the wrong MIME claim.
#[test]
fn ocr_pages_rejects_content_extension_mismatch() {
    let stub_port = spawn_stub_ocr_server();
    let srv = server::Server::for_test(stub_port).expect("for_test");

    let img_dir = tempfile::tempdir().expect("tmp img dir");
    let fake_path = img_dir.path().join("fake.png");
    std::fs::write(&fake_path, [0xFFu8, 0xD8, 0xFF, 0xE0, 0, 0]).unwrap();

    let err = ocr_pages(
        &srv,
        Path::new("/nonexistent/pdftoppm"),
        &fake_path,
        &OcrOptions::default(),
        &mut |_: Progress| {},
        &|| false,
    )
    .unwrap_err();
    assert!(
        err.to_string().contains("does not match its content"),
        "unexpected error: {err}"
    );
}

/// Bytes that don't match any known image magic number must be rejected
/// outright, not guessed at from the extension alone.
#[test]
fn ocr_pages_rejects_unsniffable_bytes() {
    let stub_port = spawn_stub_ocr_server();
    let srv = server::Server::for_test(stub_port).expect("for_test");

    let img_dir = tempfile::tempdir().expect("tmp img dir");
    let evil_path = img_dir.path().join("evil.png");
    std::fs::write(&evil_path, b"not actually an image").unwrap();

    let err = ocr_pages(
        &srv,
        Path::new("/nonexistent/pdftoppm"),
        &evil_path,
        &OcrOptions::default(),
        &mut |_: Progress| {},
        &|| false,
    )
    .unwrap_err();
    assert!(
        err.to_string().contains("not a recognized image"),
        "unexpected error: {err}"
    );
}

/// Assert success at the document boundary as well as the legacy page boundary:
/// provisional text alone must never satisfy a successful integration fixture.
fn assert_complete_output(out: &OcrOutput, source_pages: &[usize]) {
    assert_eq!(out.completeness, Completeness::Complete, "{out:?}");
    assert!(out.stop_reason.is_none(), "{out:?}");
    assert_eq!(out.expected_pages, source_pages.len());
    assert_eq!(out.completed_pages, source_pages.len());
    assert_eq!(
        out.pages.iter().map(|(n, _)| *n).collect::<Vec<_>>(),
        source_pages
    );
    assert_eq!(
        out.raw_pages.iter().map(|(n, _)| *n).collect::<Vec<_>>(),
        source_pages
    );
    assert_eq!(
        out.document
            .as_ref()
            .expect("completed physical document")
            .pages
            .iter()
            .map(|p| p.number)
            .collect::<Vec<_>>(),
        source_pages
    );
    assert_eq!(
        out.raw_responses
            .iter()
            .flat_map(|r| r.source_pages.iter().copied())
            .collect::<Vec<_>>(),
        source_pages
    );
    for record in &out.raw_responses {
        assert!(record.complete, "{record:?}");
        assert_eq!(record.finish_reason.as_deref(), Some("stop"));
        assert!(record.stop_reason.is_none(), "{record:?}");
    }
}

fn completed_page_events(events: &[Progress]) -> Vec<(usize, usize, usize)> {
    events
        .iter()
        .filter_map(|event| match event {
            Progress::PageCompleted {
                source_page,
                completed,
                total,
            } => Some((*source_page, *completed, *total)),
            _ => None,
        })
        .collect()
}

fn progress_label(event: &Progress) -> &'static str {
    match event {
        Progress::Plan { .. } => "plan",
        Progress::WindowStarted { .. } => "window_started",
        Progress::WindowCompleted { .. } => "window_completed",
        Progress::PageCompleted { .. } => "page_completed",
        Progress::Incomplete { .. } => "incomplete",
        Progress::Download { .. } => "download",
        Progress::ServerReady { .. } => "server_ready",
        Progress::Page { .. } => "page",
        Progress::Rasterizing { .. } => "rasterizing",
        Progress::PdfRendering { .. } => "pdf_rendering",
        Progress::PartialText { .. } => "partial_text",
        Progress::Truncated { .. } => "truncated",
    }
}

/// Spawn a throwaway HTTP server that returns a valid OpenAI chat-completion for
/// any POST and return its port. Used by the ocr_pages tests so they exercise the
/// real rasterize+request loop without a live llama-server. Drains the request
/// body before replying so ureq never sees a partial read.
fn spawn_stub_ocr_server() -> u16 {
    spawn_stub_ocr_server_with("# page text")
}

/// Like `spawn_stub_ocr_server` but with a caller-chosen completion text, so a
/// test can return layout-annotated model output.
fn spawn_stub_ocr_server_with(content: &str) -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind stub server");
    let port = listener.local_addr().expect("local_addr").port();
    let resp_body = serde_json::json!({
        "choices": [{ "message": { "content": content }, "finish_reason": "stop" }]
    })
    .to_string();
    let http_response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
        resp_body.len(),
        resp_body,
    );
    std::thread::spawn(move || {
        use std::io::{BufRead, BufReader, Write};
        for stream in listener.incoming() {
            let Ok(s) = stream else { break };
            let mut reader = BufReader::new(s.try_clone().expect("clone socket"));
            let mut writer = s;
            let mut content_length: usize = 0;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                let trimmed = line.trim_end_matches(['\r', '\n']);
                if trimmed.is_empty() {
                    break;
                }
                if trimmed.to_ascii_lowercase().starts_with("content-length:") {
                    if let Some(v) = trimmed.split_once(':').map(|x| x.1) {
                        content_length = v.trim().parse().unwrap_or(0);
                    }
                }
            }
            let mut body = vec![0u8; content_length];
            let _ = std::io::Read::read_exact(&mut reader, &mut body);
            let _ = Write::write_all(&mut writer, http_response.as_bytes());
        }
    });
    port
}

/// Like `spawn_stub_ocr_server_with`, but the response carries
/// `finish_reason: "length"` so `ocr_pages` sees a truncated page end to end
/// (used by `ocr_pages_emits_truncated_on_finish_reason_length`).
fn spawn_stub_ocr_server_truncated(content: &str) -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind stub server");
    let port = listener.local_addr().expect("local_addr").port();
    let resp_body = serde_json::json!({
        "choices": [{ "message": { "content": content }, "finish_reason": "length" }]
    })
    .to_string();
    let http_response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
        resp_body.len(),
        resp_body,
    );
    std::thread::spawn(move || {
        use std::io::{BufRead, BufReader, Write};
        for stream in listener.incoming() {
            let Ok(s) = stream else { break };
            let mut reader = BufReader::new(s.try_clone().expect("clone socket"));
            let mut writer = s;
            let mut content_length: usize = 0;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                let trimmed = line.trim_end_matches(['\r', '\n']);
                if trimmed.is_empty() {
                    break;
                }
                if trimmed.to_ascii_lowercase().starts_with("content-length:") {
                    if let Some(v) = trimmed.split_once(':').map(|x| x.1) {
                        content_length = v.trim().parse().unwrap_or(0);
                    }
                }
            }
            let mut body = vec![0u8; content_length];
            let _ = std::io::Read::read_exact(&mut reader, &mut body);
            let _ = Write::write_all(&mut writer, http_response.as_bytes());
        }
    });
    port
}

/// Minimal valid 2-page PDF (Catalog -> Pages with two text pages + computed
/// xref). Inlined so the tests add no binary fixture to the repo.
fn two_page_pdf_bytes() -> Vec<u8> {
    let p1 = "<</Type/Page/Parent 2 0 R/MediaBox[0 0 100 100]/Contents 4 0 R/Resources<</Font<</F1 7 0 R>>>>>>";
    let p2 = "<</Type/Page/Parent 2 0 R/MediaBox[0 0 100 100]/Contents 6 0 R/Resources<</Font<</F1 7 0 R>>>>>>";
    let objs: [&str; 7] = [
        "<</Type/Catalog/Pages 2 0 R>>",
        "<</Type/Pages/Kids[3 0 R 5 0 R]/Count 2>>",
        p1,
        "<</Length 38>>stream\nBT /F1 12 Tf 10 80 Td (Page one) Tj ET\nendstream",
        p2,
        "<</Length 38>>stream\nBT /F1 12 Tf 10 80 Td (Page two) Tj ET\nendstream",
        "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>",
    ];
    let mut buf = String::from("%PDF-1.4\n");
    let mut offsets: Vec<usize> = Vec::with_capacity(objs.len());
    for (i, obj) in objs.iter().enumerate() {
        offsets.push(buf.len());
        buf.push_str(&format!("{} 0 obj{}\nendobj\n", i + 1, obj));
    }
    let xref_start = buf.len();
    buf.push_str("xref\n0 8\n0000000000 65535 f \n");
    for off in &offsets {
        buf.push_str(&format!("{:010} 00000 n \n", off));
    }
    buf.push_str(&format!(
        "trailer<</Size 8/Root 1 0 R>>\nstartxref\n{xref_start}\n%%EOF\n",
    ));
    buf.into_bytes()
}
