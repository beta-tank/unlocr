//! Exercise the real core, writer, SQLite history and the production terminal
//! boundary together. No model, endpoint, native window or shell is required.
use super::*;
use std::cell::{Cell, RefCell};
use unlocr::server::{DocumentOcrResult, ImageOcr, OcrRequest, OcrResult};

struct Stub<'a> {
    ending: &'static str,
    cancel: &'a Cell<bool>,
}

impl ImageOcr for Stub<'_> {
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
    ) -> unlocr::Res<OcrResult> {
        panic!("the shared document pipeline must use ocr_document_stream")
    }

    fn ocr_document_stream(
        &self,
        request: &OcrRequest,
        token: &mut dyn FnMut(&str) -> bool,
        _: &dyn Fn() -> bool,
    ) -> unlocr::Res<DocumentOcrResult> {
        let ending = if self.ending == "later-length" {
            if request.pages[0].source_page == 1 {
                "stop"
            } else {
                "length"
            }
        } else {
            self.ending
        };
        let raw = "<PAGE><BLOCK>text[0,0,1000,1000]<FORK>available Русский\n";
        token(raw);
        if ending == "cancelled" {
            self.cancel.set(true);
        }
        Ok(DocumentOcrResult {
            text: raw.into(),
            finish_reason: Some(ending.into()),
            complete: ending == "stop",
            stop_reason: (ending != "stop").then(|| ending.into()),
            usage: None,
        })
    }
}

fn image_input(root: &Path) -> PathBuf {
    let input = root.join("source.png");
    // One-pixel PNG. The production core reads its real dimensions and copies
    // this input into its owned resource directory before inference.
    std::fs::write(
        &input,
        [
            137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1,
            8, 6, 0, 0, 0, 31, 21, 196, 137, 0, 0, 0, 11, 73, 68, 65, 84, 120, 156, 99, 0, 1, 0, 0,
            5, 0, 1, 13, 10, 45, 180, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
        ],
    )
    .unwrap();
    input
}

#[test]
fn explicit_image_container_uses_worker_persistence_and_one_history_identity() {
    let root = tempfile::tempdir().unwrap();
    let first = image_input(root.path());
    let second = root.path().join("another.png");
    std::fs::copy(&first, &second).unwrap();
    let original = std::fs::read(&first).unwrap();
    let cancel = Cell::new(false);
    let opts = OcrOptions {
        save_document: true,
        ..Default::default()
    };
    let out = execute_input(
        &Stub {
            ending: "stop",
            cancel: &cancel,
        },
        Path::new("unused"),
        &second,
        Some(&[second.clone(), first.clone()]),
        &resource_retaining_options(&opts),
        &mut |_| {},
        &|| false,
    )
    .unwrap();
    assert_eq!(out.completed_pages, 2);
    assert_eq!(
        out.source.as_ref().unwrap().pages[0].original_path,
        second.canonicalize().unwrap()
    );
    let images_dir = out.kept_images.clone().unwrap();
    let conn = crate::db::mem_db();
    start_history(&conn, &second).unwrap();
    let mut config =
        serde_json::json!({"inputKind":"ordered-images", "orderedImages":[second,first]});
    let events = RefCell::new(Vec::new());
    persist_output(
        &out,
        &opts,
        &OutputTarget {
            directory: root.path(),
            explicit: None,
            stem: "assembled",
            mode: OutputMode::Both,
        },
        &mut config,
        false,
        &mut |saved| record(&conn, saved, &out),
        &mut |name, _| {
            if name == "ocr://done" || name == "ocr://incomplete" {
                let jobs = store::db::list(&conn).unwrap();
                assert_eq!(jobs.len(), 1);
                assert_eq!(jobs[0].status, "done");
                assert_eq!(jobs[0].page_count, Some(2));
                assert_eq!(
                    jobs[0].options.effective_config.as_ref().unwrap()["orderedImages"],
                    config_images(&second, &first)
                );
                let source = &jobs[0].options.effective_config.as_ref().unwrap()["source"];
                assert_eq!(source["ordered_images"], true);
                assert_eq!(
                    source["pages"][0]["original_path"],
                    serde_json::json!(second.canonicalize().unwrap())
                );
                events.borrow_mut().push(name.to_string());
            }
        },
    )
    .unwrap();
    assert_eq!(*events.borrow(), ["ocr://done"]);
    assert!(!images_dir.exists());
    assert_eq!(std::fs::read(&first).unwrap(), original);
    assert_eq!(std::fs::read(&second).unwrap(), original);
    let manifest: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.path().join("assembled.document/manifest.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(manifest["source"]["ordered_images"], true);
    assert_eq!(manifest["source"]["pages"].as_array().unwrap().len(), 2);
    assert!(root.path().join("assembled/page-01.md").is_file());
    assert!(root.path().join("assembled/page-02.md").is_file());
}

fn config_images(first: &Path, second: &Path) -> serde_json::Value {
    serde_json::json!([first, second])
}

fn start_history(conn: &rusqlite::Connection, input: &Path) -> Result<(), String> {
    store::db::insert(
        conn,
        &store::Job {
            id: "run".into(),
            input_path: input.display().to_string(),
            options: JobOptions::from_opts("Q8_0", 8000, 144, "Multi page parsing.", false),
            status: "running".into(),
            output_path: String::new(),
            error: String::new(),
            created_at: 1,
            updated_at: 1,
            page_count: None,
            duration_ms: None,
            backend: "remote".into(),
            output_mode: "single".into(),
            artifacts: vec![],
            warnings: vec![],
        },
    )
}

fn record(
    conn: &rusqlite::Connection,
    saved: &PersistedOutput,
    out: &unlocr::OcrOutput,
) -> Result<(), String> {
    store::db::update_status(
        conn,
        "run",
        saved.status,
        &saved.primary,
        &saved.error,
        2,
        &JobMetrics {
            artifacts: saved.artifacts.clone(),
            warnings: saved.warnings.clone(),
            effective_config: Some(saved.effective_config.clone()),
            page_count: Some(out.completed_pages as u32),
            ..Default::default()
        },
    )
}

#[test]
fn actual_core_results_write_checkpoints_and_history_before_the_correct_terminal_event() {
    for (ending, keep_images) in [
        ("stop", false),
        ("length", false),
        ("cancelled", false),
        ("stop", true),
        ("length", true),
        ("cancelled", true),
    ] {
        let root = tempfile::tempdir().unwrap();
        let input = image_input(root.path());
        let original = std::fs::read(&input).unwrap();
        let opts = OcrOptions {
            keep_images,
            ..Default::default()
        };
        let cancel = Cell::new(false);
        let progress = RefCell::new(Vec::new());
        let out = unlocr::ocr_pages(
            &Stub {
                ending,
                cancel: &cancel,
            },
            Path::new("unused-pdftoppm"),
            &input,
            &resource_retaining_options(&opts),
            &mut |p| progress.borrow_mut().push(p),
            &|| cancel.get(),
        )
        .unwrap();
        let temporary_images = out
            .kept_images
            .clone()
            .expect("resources must survive until persistence");
        assert!(temporary_images.exists());
        assert_eq!(out.expected_pages, 1);
        let incomplete = ending != "stop";
        assert_eq!(out.completed_pages, usize::from(!incomplete));
        assert_eq!(
            progress
                .borrow()
                .iter()
                .filter(|p| matches!(p, Progress::PageCompleted { .. }))
                .count(),
            usize::from(!incomplete)
        );
        let conn = crate::db::mem_db();
        start_history(&conn, &input).unwrap();
        let mut config = serde_json::json!({"processingMode": opts.processing_mode,
            "requestedProcessingMode": opts.processing_mode, "saveDocument":opts.save_document});
        let terminal = RefCell::new(Vec::new());
        let saved = persist_output(
            &out,
            &opts,
            &OutputTarget {
                directory: root.path(),
                explicit: None,
                stem: "result",
                mode: OutputMode::Single,
            },
            &mut config,
            false,
            &mut |saved| {
                assert!(saved.artifacts.iter().all(|a| Path::new(&a.path).is_file()));
                record(&conn, saved, &out)
            },
            &mut |event, payload| {
                if event == "ocr://done" || event == "ocr://incomplete" {
                    let jobs = store::db::list(&conn).unwrap();
                    assert_eq!(
                        jobs[0].status,
                        if incomplete { "incomplete" } else { "done" }
                    );
                    assert!(Path::new(&jobs[0].output_path).is_file());
                    assert_eq!(
                        temporary_images.exists(),
                        keep_images,
                        "only explicitly requested page images survive successful persistence"
                    );
                    terminal.borrow_mut().push((event.to_string(), payload));
                }
            },
        )
        .unwrap();
        assert_eq!(terminal.borrow().len(), 1);
        assert_eq!(
            terminal.borrow()[0].0,
            if incomplete {
                "ocr://incomplete"
            } else {
                "ocr://done"
            }
        );
        assert_eq!(
            std::fs::read(&input).unwrap(),
            original,
            "the user's source is never removed"
        );
        assert_eq!(
            config["saveDocument"], false,
            "internal retention must not rewrite the requested option"
        );
        assert_eq!(config["actualProcessingMode"], "pages");
        assert_eq!(config["documentSaved"], incomplete);
        assert_eq!(config["plan"]["verified"], false);
        assert_eq!(config["retainedImages"].is_null(), !keep_images);
        if incomplete {
            assert!(saved
                .artifacts
                .iter()
                .any(|a| a.kind == ArtifactKind::LayoutJson));
            let raw = root
                .path()
                .join("result.document/requests/window-0000.raw.txt");
            assert_eq!(
                std::fs::read_to_string(raw).unwrap(),
                out.raw_responses[0].raw
            );
            if ending == "cancelled" {
                assert_eq!(terminal.borrow()[0].1["stopped"], true);
            }
        } else {
            assert!(!root.path().join("result.document").exists());
        }
        if keep_images {
            std::fs::remove_dir_all(temporary_images).unwrap();
        }
    }
}

#[test]
fn later_window_failure_preserves_prior_pdf_images_in_a_reexportable_checkpoint() {
    let Some(pdftoppm) = unlocr::preflight::locate("pdftoppm") else {
        eprintln!("skipping PDF resource-lifetime test: pdftoppm is unavailable");
        return;
    };
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source.pdf");
    let doc = unlocr::layout::parse_layout("<PAGE><PAGE>", 612.0, 792.0);
    let (pdf, _) = unlocr::pdf_export::render_pdf(&doc, &|| false, &mut |_, _| {}).unwrap();
    std::fs::write(&source, pdf).unwrap();
    let opts = OcrOptions {
        dpi: 36,
        pages: Some((1, Some(2))),
        ..Default::default()
    };
    let cancel = Cell::new(false);
    let out = unlocr::ocr_pages(
        &Stub {
            ending: "later-length",
            cancel: &cancel,
        },
        &pdftoppm,
        &source,
        &resource_retaining_options(&opts),
        &mut |_| {},
        &|| false,
    )
    .unwrap();
    assert_eq!(out.expected_pages, 2);
    assert_eq!(out.completed_pages, 1);
    assert_eq!(out.completeness, unlocr::Completeness::Incomplete);
    assert_eq!(out.raw_responses.len(), 2);
    let tmp = out.kept_images.as_ref().unwrap();
    let page_image = out.document.as_ref().unwrap().pages[0]
        .source_image
        .as_ref()
        .unwrap();
    assert!(
        page_image.is_file(),
        "earlier windows must retain their images until writing"
    );
    let image_bytes = std::fs::read(page_image).unwrap();
    let mut events = Vec::new();
    let saved = persist_output(
        &out,
        &opts,
        &OutputTarget {
            directory: root.path(),
            explicit: None,
            stem: "partial-pdf",
            mode: OutputMode::Both,
        },
        &mut serde_json::json!({}),
        false,
        &mut |_| Ok(()),
        &mut |event, _| events.push(event.to_string()),
    )
    .unwrap();
    assert!(!tmp.exists());
    assert!(!events.iter().any(|event| event == "ocr://done"));
    assert!(events.iter().any(|event| event == "ocr://incomplete"));
    let layout = saved
        .artifacts
        .iter()
        .find(|a| a.kind == ArtifactKind::LayoutJson)
        .unwrap();
    let restored: unlocr::layout::LayoutDocument =
        serde_json::from_slice(&std::fs::read(&layout.path).unwrap()).unwrap();
    assert_eq!(restored.pages[0].number, 1);
    let resource = Path::new(&layout.path)
        .parent()
        .unwrap()
        .join(restored.pages[0].source_image.as_ref().unwrap());
    assert_eq!(std::fs::read(resource).unwrap(), image_bytes);
    assert!(source.is_file());
}

#[test]
fn failed_writes_record_failure_keep_recoverable_images_and_emit_no_terminal_success() {
    let root = tempfile::tempdir().unwrap();
    let input = image_input(root.path());
    let cancel = Cell::new(false);
    let opts = OcrOptions::default();
    let out = unlocr::ocr_pages(
        &Stub {
            ending: "length",
            cancel: &cancel,
        },
        Path::new("unused"),
        &input,
        &resource_retaining_options(&opts),
        &mut |_| {},
        &|| false,
    )
    .unwrap();
    let conn = crate::db::mem_db();
    start_history(&conn, &input).unwrap();
    let invalid_directory = root.path().join("not-a-directory");
    std::fs::write(&invalid_directory, b"owned file").unwrap();
    let events = RefCell::new(Vec::new());
    let result = persist_output(
        &out,
        &opts,
        &OutputTarget {
            directory: &invalid_directory,
            explicit: None,
            stem: "result",
            mode: OutputMode::Single,
        },
        &mut serde_json::json!({}),
        false,
        &mut |saved| record(&conn, saved, &out),
        &mut |event, _| events.borrow_mut().push(event.to_string()),
    );
    let error = result.err().unwrap();
    assert!(error.contains(&out.kept_images.as_ref().unwrap().display().to_string()));
    assert!(!events
        .borrow()
        .iter()
        .any(|e| e == "ocr://done" || e == "ocr://incomplete"));
    let job = store::db::list(&conn).unwrap().remove(0);
    assert_eq!(job.status, "failed");
    assert_eq!(
        job.options.effective_config.as_ref().unwrap()["persistenceStatus"],
        "failed"
    );
    assert!(out.kept_images.as_ref().unwrap().is_dir());
    assert!(job
        .warnings
        .iter()
        .any(|w| w.contains("recoverable page images retained")));
    std::fs::remove_dir_all(out.kept_images.unwrap()).unwrap();
}

#[test]
fn initial_history_failure_prevents_inference_output_and_terminal_events() {
    let root = tempfile::tempdir().unwrap();
    let input = image_input(root.path());
    let conn = crate::db::mem_db();
    conn.execute_batch(
        "CREATE TRIGGER fail_start BEFORE INSERT ON jobs
         BEGIN SELECT RAISE(FAIL, 'history insert unavailable'); END;",
    )
    .unwrap();
    let ran = Cell::new(false);
    let error = with_required_history(
        input.to_str().unwrap(),
        || start_history(&conn, &input),
        |_| {
            ran.set(true);
            let cancel = Cell::new(false);
            let out = execute_input(
                &Stub {
                    ending: "stop",
                    cancel: &cancel,
                },
                Path::new("unused"),
                &input,
                None,
                &resource_retaining_options(&OcrOptions::default()),
                &mut |_| panic!("no progress before required history"),
                &|| false,
            )
            .unwrap();
            persist_output(
                &out,
                &OcrOptions::default(),
                &OutputTarget {
                    directory: root.path(),
                    explicit: None,
                    stem: "result",
                    mode: OutputMode::Single,
                },
                &mut serde_json::json!({}),
                false,
                &mut |_| Ok(()),
                &mut |_, _| panic!("no events after start failure"),
            )
            .map(|_| ())
        },
    )
    .unwrap_err();
    assert!(!ran.get());
    assert!(error.contains("history insert unavailable"));
    assert!(error.contains("OCR was not started"));
    assert!(error.contains(input.to_str().unwrap()));
    assert!(store::db::list(&conn).unwrap().is_empty());
    assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1);
}

#[test]
fn final_history_failures_preserve_saved_files_report_recovery_and_never_signal_success() {
    for ending in ["stop", "length"] {
        for permanent in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let input = image_input(root.path());
            let original = std::fs::read(&input).unwrap();
            let cancel = Cell::new(false);
            let opts = OcrOptions {
                save_document: true,
                ..Default::default()
            };
            let out = execute_input(
                &Stub {
                    ending,
                    cancel: &cancel,
                },
                Path::new("unused"),
                &input,
                None,
                &resource_retaining_options(&opts),
                &mut |_| {},
                &|| false,
            )
            .unwrap();
            let conn = crate::db::mem_db();
            start_history(&conn, &input).unwrap();
            conn.execute_batch(if permanent {
                "CREATE TRIGGER fail_finish BEFORE UPDATE ON jobs
                 BEGIN SELECT RAISE(FAIL, 'history update unavailable'); END;"
            } else {
                "CREATE TRIGGER fail_finish BEFORE UPDATE ON jobs WHEN NEW.status != 'failed'
                 BEGIN SELECT RAISE(FAIL, 'history update unavailable'); END;"
            })
            .unwrap();
            let mut config = serde_json::json!({});
            let mut events = Vec::new();
            let mut attempts = Vec::new();
            let mut saved_paths = Vec::new();
            let error = persist_output(
                &out,
                &opts,
                &OutputTarget {
                    directory: root.path(),
                    explicit: None,
                    stem: "result",
                    mode: OutputMode::Both,
                },
                &mut config,
                false,
                &mut |saved| {
                    attempts.push(saved.status);
                    assert!(saved.artifacts.iter().all(|a| Path::new(&a.path).is_file()));
                    saved_paths = saved.artifacts.iter().map(|a| a.path.clone()).collect();
                    record(&conn, saved, &out)
                },
                &mut |event, _| events.push(event.to_string()),
            )
            .err()
            .unwrap();
            assert_eq!(
                attempts,
                [
                    if ending == "stop" {
                        "done"
                    } else {
                        "incomplete"
                    },
                    "failed"
                ]
            );
            assert!(!events
                .iter()
                .any(|e| e == "ocr://done" || e == "ocr://incomplete"));
            assert!(error.contains("history update unavailable"));
            assert!(error.contains("Saved files/resources remain recoverable"));
            assert!(!saved_paths.is_empty());
            for path in &saved_paths {
                assert!(Path::new(path).is_file());
                assert!(error.contains(path), "invoke Err must include {path}");
            }
            assert_eq!(
                std::fs::read_to_string(root.path().join("result.md")).unwrap(),
                out.combined
            );
            assert!(root.path().join("result.document/manifest.json").is_file());
            assert!(
                !out.kept_images.as_ref().unwrap().exists(),
                "saved resources must not leak temporary copies"
            );
            assert_eq!(std::fs::read(&input).unwrap(), original);
            assert_eq!(config["persistenceStatus"], "failed");
            assert_eq!(config["persistenceError"], error);
            let job = store::db::list(&conn).unwrap().remove(0);
            if permanent {
                assert_eq!(job.status, "running");
                assert!(error.contains("Could not record failed run status"));
            } else {
                assert_eq!(job.status, "failed");
                assert_eq!(job.error, error);
                assert_eq!(
                    job.output_path,
                    root.path()
                        .join("result.md")
                        .canonicalize()
                        .unwrap()
                        .display()
                        .to_string()
                );
                assert_eq!(job.artifacts.len(), saved_paths.len());
                assert!(job
                    .warnings
                    .iter()
                    .any(|w| w.contains("history update unavailable")));
                assert_eq!(
                    job.options.effective_config.unwrap()["persistenceStatus"],
                    "failed"
                );
            }
        }
    }
}

#[test]
fn cancel_before_inference_still_persists_the_failed_output_and_never_emits_done() {
    let root = tempfile::tempdir().unwrap();
    let cancel = Cell::new(true);
    let opts = OcrOptions::default();
    let out = unlocr::ocr_pages(
        &Stub {
            ending: "stop",
            cancel: &cancel,
        },
        Path::new("unused"),
        &root.path().join("not-yet-opened.pdf"),
        &resource_retaining_options(&opts),
        &mut |_| {},
        &|| cancel.get(),
    )
    .unwrap();
    assert!(out.raw_responses.is_empty());
    assert_eq!(out.stop_reason.as_deref(), Some("cancelled"));
    let events = RefCell::new(Vec::new());
    persist_output(
        &out,
        &opts,
        &OutputTarget {
            directory: root.path(),
            explicit: None,
            stem: "cancelled",
            mode: OutputMode::Pages,
        },
        &mut serde_json::json!({}),
        false,
        &mut |saved| {
            assert_eq!(saved.status, "incomplete");
            Ok(())
        },
        &mut |event, payload| {
            if event == "ocr://incomplete" {
                assert!(root
                    .path()
                    .join("cancelled.document/manifest.json")
                    .is_file());
                assert_eq!(payload["stopped"], true);
            }
            events.borrow_mut().push(event.to_string());
        },
    )
    .unwrap();
    assert!(events.borrow().iter().any(|e| e == "ocr://incomplete"));
    assert!(!events.borrow().iter().any(|e| e == "ocr://done"));
}

#[test]
fn shared_writer_paths_are_typed_without_mistaking_resource_names_for_metadata() {
    for (path, expected) in [
        ("report.document/manifest.json", ArtifactKind::Manifest),
        ("report.document/layout.json", ArtifactKind::LayoutJson),
        (
            "report.document/request-records.json",
            ArtifactKind::RawResponse,
        ),
        (
            "report.document/requests/window-0000.raw.txt",
            ArtifactKind::RawResponse,
        ),
        (
            "report.document/resources/source-0000.png",
            ArtifactKind::Resource,
        ),
        (
            "report.document/resources/manifest.png",
            ArtifactKind::Resource,
        ),
        (
            "report.document/resources/layout.json",
            ArtifactKind::Resource,
        ),
    ] {
        assert_eq!(document_artifact_kind(Path::new(path)), expected);
    }
}
