use super::*;
use std::fs;

#[test]
fn image_document_list_preserves_relative_order_and_repetitions_without_expansion() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["a.png", "b.png"] {
        fs::write(dir.path().join(name), b"placeholder").unwrap();
    }
    let list = dir.path().join("ordered.txt");
    fs::write(&list, "# Explicit page order\nb.png\n\na.png\nb.png\n").unwrap();
    let args = Args::parse_from([
        "unlocr",
        "--image-document-list",
        list.to_str().unwrap(),
        "-o",
        "container.md",
    ]);
    assert_eq!(
        args.resolved_inputs().unwrap(),
        [
            dir.path().join("b.png"),
            dir.path().join("a.png"),
            dir.path().join("b.png")
        ]
    );
    for flag in ["--from-list", "--recursive", "a.png"] {
        let mut argv = vec![
            "unlocr",
            "--image-document-list",
            list.to_str().unwrap(),
            flag,
        ];
        if flag == "--from-list" {
            argv.push(list.to_str().unwrap());
        }
        assert!(Args::try_parse_from(argv).is_err());
    }
    for contents in [
        "# empty\n",
        "source.pdf\n",
        "*.png\n",
        ".\n",
        "missing.png\n",
    ] {
        fs::write(&list, contents).unwrap();
        assert!(args.resolved_inputs().is_err(), "{contents}");
    }
}

#[test]
fn explicit_cli_container_uses_canonical_pipeline_and_shared_persistence_without_overwriting_sources(
) {
    use unlocr::server::{
        BackendCapabilities, DocumentOcrResult, ImageOcr, OcrRequest, OcrResult, ProtocolProfile,
    };
    struct Backend(std::cell::RefCell<Vec<OcrRequest>>);
    impl ImageOcr for Backend {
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
        ) -> Res<OcrResult> {
            panic!("explicit container must use canonical document requests")
        }
        fn capabilities(&self) -> BackendCapabilities {
            ProtocolProfile::PinnedLlama.capabilities()
        }
        fn ocr_document_stream(
            &self,
            request: &OcrRequest,
            _: &mut dyn FnMut(&str) -> bool,
            _: &dyn Fn() -> bool,
        ) -> Res<DocumentOcrResult> {
            self.0.borrow_mut().push(request.clone());
            Ok(DocumentOcrResult {
                text: "<PAGE>first<PAGE>".into(),
                complete: true,
                finish_reason: Some("stop".into()),
                ..Default::default()
            })
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.png");
    let b = dir.path().join("b.png");
    for path in [&a, &b] {
        image::RgbImage::new(4, 8).save(path).unwrap();
    }
    let original = fs::read(&b).unwrap();
    let list = dir.path().join("list.txt");
    fs::write(&list, "b.png\na.png\n").unwrap();
    let args = Args::parse_from([
        "unlocr",
        "--image-document-list",
        list.to_str().unwrap(),
        "--out",
        dir.path().to_str().unwrap(),
        "-o",
        "assembled.md",
        "--save-document",
        "--processing-mode",
        "document",
        "--max-tokens",
        "1000",
        "--image-max-tokens",
        "273",
    ]);
    let backend = Backend(Default::default());
    ocr::run_image_document(&backend, &args.resolved_inputs().unwrap(), &args).unwrap();
    assert_eq!(
        backend.0.borrow()[0]
            .pages
            .iter()
            .map(|p| p.source_page)
            .collect::<Vec<_>>(),
        [1, 2]
    );
    assert!(fs::read_to_string(dir.path().join("assembled.md"))
        .unwrap()
        .contains("first"));
    let manifest: serde_json::Value = serde_json::from_slice(
        &fs::read(dir.path().join("assembled.document/manifest.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        manifest["source"]["pages"][0]["original_path"],
        serde_json::json!(b.canonicalize().unwrap())
    );
    let mut args = args;
    args.output = Some(b.clone());
    let error = ocr::run_image_document(&backend, &args.resolved_inputs().unwrap(), &args)
        .unwrap_err()
        .to_string();
    assert!(error.contains("overwrite an original image"), "{error}");
    assert_eq!(
        backend.0.borrow().len(),
        1,
        "reject source overwrite before inference"
    );
    assert_eq!(fs::read(&b).unwrap(), original);
}

#[test]
fn markdown_task_matches_default_prompt() {
    // The "markdown" preset is the no-flags default; the GUI's TASK_PROMPTS
    // map (gui/src/main.js) mirrors these strings. If the default prompt is
    // ever changed, this fails so the preset (and the JS copy) get updated too.
    assert_eq!(
        Task::Markdown.prompt(),
        unlocr::OcrOptions::default().prompt,
        "Task::Markdown must equal the OcrOptions default prompt"
    );
}

#[test]
fn expand_folder_list_dedup() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("a.pdf"), b"").unwrap();
    fs::write(root.join("UPPER.PDF"), b"").unwrap(); // is_pdf must be case-insensitive
    fs::write(root.join("not.txt"), b"").unwrap();
    fs::create_dir(root.join("sub")).unwrap();
    fs::write(root.join("sub/b.pdf"), b"").unwrap();

    // non-recursive: top-level pdfs (any case), .txt excluded; sorted
    let flat = expand_inputs(&[root.to_path_buf()], None, false).unwrap();
    assert_eq!(flat, vec![root.join("UPPER.PDF"), root.join("a.pdf")]);

    // recursive: includes nested b.pdf
    let deep = expand_inputs(&[root.to_path_buf()], None, true).unwrap();
    assert_eq!(
        deep,
        vec![
            root.join("UPPER.PDF"),
            root.join("a.pdf"),
            root.join("sub/b.pdf")
        ]
    );

    // dedup: a.pdf via both folder and --from-list appears once
    let list = root.join("list.txt");
    fs::write(
        &list,
        format!("# comment\n\n{}\n", root.join("a.pdf").display()),
    )
    .unwrap();
    let merged = expand_inputs(&[root.to_path_buf()], Some(&list), false).unwrap();
    assert_eq!(merged, vec![root.join("UPPER.PDF"), root.join("a.pdf")]);

    // empty folder errors
    let empty = tempfile::tempdir().unwrap();
    assert!(expand_inputs(&[empty.path().to_path_buf()], None, false).is_err());
}

#[test]
fn expand_glob_and_literal() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("a.pdf"), b"").unwrap();
    fs::write(root.join("note.txt"), b"").unwrap();

    // glob pattern: matches a.pdf, skips note.txt (is_pdf filter)
    let pat = PathBuf::from(root.join("*.pdf").to_str().unwrap());
    assert_eq!(
        expand_inputs(&[pat], None, false).unwrap(),
        vec![root.join("a.pdf")]
    );

    // literal non-existent path passes through verbatim (run_pdf validates later)
    let lit = PathBuf::from("does-not-exist.pdf");
    assert_eq!(
        expand_inputs(std::slice::from_ref(&lit), None, false).unwrap(),
        vec![lit]
    );
}

#[test]
fn quality_quant_mapping() {
    assert_eq!(Quality::Best.quant(), "BF16");
    assert_eq!(Quality::Good.quant(), "Q8_0");
    assert_eq!(Quality::Less.quant(), "AD-Q4_K");
}

#[test]
fn task_prompt_mapping() {
    assert_eq!(Task::Markdown.prompt(), "Multi page parsing.");
    assert_eq!(
        Task::Grounding.prompt(),
        "<|grounding|>Convert the document to markdown."
    );
    assert_eq!(Task::Free.prompt(), "Free OCR.");
    assert_eq!(Task::Figure.prompt(), "Parse the figure.");
    // CLI parity: the default task's prompt must equal the no-flags default so
    // `unlocr file.pdf` behaves identically before and after presets existed.
    assert_eq!(
        Task::Markdown.prompt(),
        unlocr::OcrOptions::default().prompt
    );
}

#[test]
fn resolved_prompt_prefers_explicit_over_task() {
    let mut args = Args::parse_from(["unlocr", "x.pdf", "--task", "free"]);
    assert_eq!(args.resolved_prompt(), "Free OCR.");
    // Explicit --prompt wins over the task preset.
    args.prompt = Some("custom".to_string());
    assert_eq!(args.resolved_prompt(), "custom");
}

#[test]
fn parse_pages_accepts_single_and_range() {
    assert_eq!(parse_pages("5").unwrap(), (5, Some(5)));
    assert_eq!(parse_pages("5-9").unwrap(), (5, Some(9)));
    assert_eq!(parse_pages(" 5 - 9 ").unwrap(), (5, Some(9))); // whitespace tolerant
    assert_eq!(parse_pages("3-3").unwrap(), (3, Some(3))); // degenerate range
}

#[test]
fn parse_pages_rejects_bad_input() {
    assert!(parse_pages("0").is_err()); // 1-based
    assert!(parse_pages("9-5").is_err()); // reversed
    assert!(parse_pages("1-0").is_err()); // zero bound
    assert!(parse_pages("abc").is_err()); // non-numeric
    assert!(parse_pages("").is_err()); // empty
    assert!(parse_pages("5-").is_err()); // missing bound
}

#[test]
fn gpu_flag_fills_remote_defaults() {
    // --gpu supplies legacy URL/model defaults without asserting capabilities.
    let mut args = Args::parse_from(["unlocr", "x.pdf", "--gpu"]);
    args.apply_gpu_defaults();
    assert_eq!(args.endpoint.as_deref(), Some("http://localhost:8000"));
    assert_eq!(
        args.endpoint_model.as_deref(),
        Some("baidu/Unlimited-OCR-2")
    );
    assert_eq!(args.endpoint_profile, EndpointProfileArg::GenericOpenai);

    // An explicit --endpoint wins; --gpu only fills the model default.
    let mut args = Args::parse_from(["unlocr", "x.pdf", "--gpu", "--endpoint", "http://host:9000"]);
    args.apply_gpu_defaults();
    assert_eq!(args.endpoint.as_deref(), Some("http://host:9000"));
    assert_eq!(
        args.endpoint_model.as_deref(),
        Some("baidu/Unlimited-OCR-2")
    );

    // No --gpu = no remote defaults injected (stays local GGUF path).
    let mut args = Args::parse_from(["unlocr", "x.pdf"]);
    args.apply_gpu_defaults();
    assert_eq!(args.endpoint, None);
    assert_eq!(args.endpoint_model, None);
}

#[test]
fn resolved_pages_none_when_flag_absent() {
    let args = Args::parse_from(["unlocr", "x.pdf"]);
    assert_eq!(args.resolved_pages().unwrap(), None);
    let args = Args::parse_from(["unlocr", "x.pdf", "--pages", "2-3"]);
    assert_eq!(args.resolved_pages().unwrap(), Some((2, Some(3))));
}

#[test]
fn resolved_passwords_orders_flag_then_file_and_skips_comments() {
    // No password sources -> empty (the common path; select_password treats it as
    // "no password"). Env is process-global, so this asserts only flag+file to stay
    // deterministic under parallel test runs.
    let args = Args::parse_from(["unlocr", "x.pdf"]);
    assert!(args.resolved_passwords().unwrap().is_empty());

    // Build a password file with blanks + a # comment that must be skipped.
    let dir = std::env::temp_dir().join(format!("unlocr-pwtest-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("pw.txt");
    std::fs::write(&file, "# comment\n\nfile-one\n  file-two  \n").unwrap();

    let args = Args::parse_from([
        "unlocr",
        "x.pdf",
        "--password",
        "flag-pw",
        "--password-file",
        file.to_str().unwrap(),
    ]);
    // Order: --password first, then each non-blank/non-comment file line (trimmed).
    assert_eq!(
        args.resolved_passwords().unwrap(),
        vec![
            "flag-pw".to_string(),
            "file-one".to_string(),
            "file-two".to_string()
        ]
    );

    // A missing password file is a hard error (surfaced, not silently ignored).
    let args = Args::parse_from(["unlocr", "x.pdf", "--password-file", "/no/such/pw.txt"]);
    assert!(args.resolved_passwords().is_err());

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn output_mode_parses_and_defaults_to_single() {
    // Default (no flag) is single, preserving the original single-file behaviour.
    let args = Args::parse_from(["unlocr", "x.pdf"]);
    assert_eq!(args.output_mode, OutputModeArg::Single);
    assert_eq!(args.output_mode.to_mode(), unlocr::OutputMode::Single);

    // Each accepted value maps through to the lib enum.
    let args = Args::parse_from(["unlocr", "x.pdf", "--output-mode", "pages"]);
    assert_eq!(args.output_mode, OutputModeArg::Pages);
    assert_eq!(args.output_mode.to_mode(), unlocr::OutputMode::Pages);

    let args = Args::parse_from(["unlocr", "x.pdf", "--output-mode", "both"]);
    assert_eq!(args.output_mode.to_mode(), unlocr::OutputMode::Both);

    // Unknown value is rejected by clap at parse time (not silently single).
    assert!(Args::try_parse_from(["unlocr", "x.pdf", "--output-mode", "bogus"]).is_err());
}

#[test]
fn processing_options_default_to_conservative_core_values() {
    let args = Args::parse_from(["unlocr", "x.pdf"]);
    let opts = args.ocr_options().unwrap();
    assert_eq!(opts.processing_mode, unlocr::ProcessingMode::Auto);
    assert_eq!(opts.pages_per_request, None);
    assert_eq!(opts.max_output_tokens, None);
    assert_eq!(opts.max_tokens, 8000);
    assert_eq!(opts.context_size, 32768);
    assert_eq!(opts.max_payload_bytes, 64 * 1024 * 1024);
    assert!(!opts.save_document);
    assert_eq!(opts.remote_profile, server::ProtocolProfile::GenericOpenAi);
    assert_eq!(opts.repeat_penalty, Some(1.3));
    assert_eq!(opts.dry_multiplier, Some(1.0));
    // A context flag would falsely imply that Server::start can configure it.
    assert!(Args::try_parse_from(["unlocr", "x.pdf", "--context-size", "65536"]).is_err());
}

#[test]
fn processing_options_parse_independently_of_output_layout() {
    for (value, expected) in [
        ("auto", unlocr::ProcessingMode::Auto),
        ("document", unlocr::ProcessingMode::Document),
        ("windowed", unlocr::ProcessingMode::Windowed),
        ("pages", unlocr::ProcessingMode::Pages),
    ] {
        let args = Args::parse_from([
            "unlocr",
            "x.pdf",
            "--processing-mode",
            value,
            "--output-mode",
            "both",
            "--pages-per-request",
            "1",
            "--max-tokens",
            "1024",
            "--max-output-tokens",
            "4096",
            "--max-payload-bytes",
            "33554432",
            "--save-document",
            "--pages",
            "5-15",
        ]);
        let opts = args.ocr_options().unwrap();
        assert_eq!(opts.processing_mode, expected);
        assert_eq!(args.output_mode.to_mode(), unlocr::OutputMode::Both);
        assert_eq!(opts.pages_per_request, Some(1));
        assert_eq!(opts.max_tokens, 1024);
        assert_eq!(opts.max_output_tokens, Some(4096));
        assert_eq!(opts.max_payload_bytes, 33554432);
        assert!(opts.save_document);
        assert_eq!(opts.pages, Some((5, Some(15))));
    }
    assert!(Args::try_parse_from(["unlocr", "x.pdf", "--processing-mode", "single"]).is_err());
}

#[test]
fn cli_options_use_shared_numeric_validation_before_password_file_io() {
    for flags in [
        vec!["--dpi", "0"],
        vec!["--max-tokens", "0"],
        vec!["--pages-per-request", "0"],
        vec!["--max-output-tokens", "0"],
        vec!["--max-payload-bytes", "0"],
        vec!["--max-output-tokens", "7999"],
        vec!["--processing-mode", "pages", "--pages-per-request", "2"],
        vec!["--max-tokens", "4294967295", "--pages-per-request", "2"],
        vec!["--image-max-tokens", "0"],
        vec!["--repeat-penalty", "NaN"],
        vec!["--dry-multiplier", "NaN"],
        vec!["--dry-base", "0"],
        vec!["--dry-allowed-length", "0"],
        vec!["--dry-penalty-last-n", "-2"],
        vec!["--temperature", "NaN"],
        vec!["--pages", "15-5"],
    ] {
        let mut argv = vec![
            "unlocr",
            "x.pdf",
            "--password-file",
            "/no/such/password-file",
        ];
        argv.extend(flags);
        let error = Args::parse_from(argv)
            .ocr_options()
            .unwrap_err()
            .to_string();
        assert!(
            !error.contains("password-file"),
            "numeric validation was skipped: {error}"
        );
    }
    for flag in [
        "--pages-per-request",
        "--max-output-tokens",
        "--max-payload-bytes",
    ] {
        assert!(Args::try_parse_from(["unlocr", "x.pdf", flag, "-1"]).is_err());
        assert!(
            Args::try_parse_from(["unlocr", "x.pdf", flag, "999999999999999999999999"]).is_err()
        );
    }
}

#[test]
fn endpoint_profiles_are_explicit_and_match_core_serde_contract() {
    for (value, profile, serialized) in [
        (
            "generic-openai",
            server::ProtocolProfile::GenericOpenAi,
            "generic_open_ai",
        ),
        (
            "pinned-llama",
            server::ProtocolProfile::PinnedLlama,
            "pinned_llama",
        ),
        (
            "sglang-ocr2",
            server::ProtocolProfile::SglangOcr2,
            "sglang_ocr2",
        ),
    ] {
        let args = Args::parse_from([
            "unlocr",
            "x.pdf",
            "--endpoint",
            "http://localhost:8000",
            "--endpoint-profile",
            value,
        ]);
        let opts = args.ocr_options().unwrap();
        assert_eq!(opts.remote_profile, profile);
        assert_eq!(serde_json::to_value(profile).unwrap(), serialized);
        assert_eq!(opts.repeat_penalty, None);
        assert_eq!(opts.dry_multiplier, None);
        assert!(!profile.capabilities().verified);
    }
    assert!(Args::try_parse_from(["unlocr", "x.pdf", "--endpoint-profile", "vllm"]).is_err());
    let mut args = Args::parse_from([
        "unlocr",
        "x.pdf",
        "--gpu",
        "--endpoint",
        "http://sglang-ocr2:8000",
        "--endpoint-model",
        "baidu/Unlimited-OCR-2",
    ]);
    args.apply_gpu_defaults();
    let opts = args.ocr_options().unwrap();
    assert_eq!(opts.remote_profile, server::ProtocolProfile::GenericOpenAi);
    let caps = opts.remote_profile.capabilities();
    let plan = unlocr::plan_document(&[5, 6], &opts, &caps).unwrap();
    assert_eq!(plan.effective, unlocr::ProcessingMode::Pages);
    args.processing_mode = ProcessingModeArg::Document;
    let error = unlocr::plan_document(&[5, 6], &args.ocr_options().unwrap(), &caps)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("multi_image and structural_tokens"),
        "{error}"
    );
}

#[test]
fn sglang_config_requires_explicit_profile_endpoint_model_and_valid_json() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("sglang.json");
    let args_for = || {
        Args::parse_from([
            "unlocr",
            "x.pdf",
            "--endpoint",
            "http://localhost:8000",
            "--endpoint-profile",
            "sglang-ocr2",
            "--endpoint-model",
            "served-ocr2",
            "--sglang-config",
            file.to_str().unwrap(),
        ])
    };
    assert!(args_for().resolved_sglang_config().is_err()); // missing file
    let valid = serde_json::json!({
        "custom_logit_processor": "opaque-wheel-generated-artifact",
        "processor_revision": "custom-wheel-revision", "crop_mode": true, "max_page_tokens": 8000
    });
    fs::write(&file, valid.to_string()).unwrap();
    let config = args_for().resolved_sglang_config().unwrap().unwrap();
    assert_eq!(
        config.custom_logit_processor,
        "opaque-wheel-generated-artifact"
    );
    assert_eq!(config.processor_revision, "custom-wheel-revision");
    assert!(config.crop_mode);
    assert_eq!(config.max_page_tokens, 8000);

    let mut args = args_for();
    args.endpoint_profile = EndpointProfileArg::GenericOpenai;
    assert!(args.resolved_sglang_config().is_err());
    args.endpoint_profile = EndpointProfileArg::SglangOcr2;
    args.endpoint_model = None;
    assert!(args.resolved_sglang_config().is_err());
    args.endpoint_model = Some(" ".into());
    assert!(args.resolved_sglang_config().is_err());
    args.endpoint_model = Some("served-ocr2".into());
    args.sglang_config = None;
    assert!(args.resolved_sglang_config().is_err());
    args = args_for();
    args.endpoint = None;
    assert!(args.resolved_sglang_config().is_err());

    let mut zero_tokens = valid.clone();
    zero_tokens["max_page_tokens"] = serde_json::json!(0);
    for bad in [serde_json::json!({}), zero_tokens] {
        fs::write(&file, bad.to_string()).unwrap();
        assert!(args_for().resolved_sglang_config().is_err());
    }
    for key in ["custom_logit_processor", "processor_revision"] {
        let mut bad = valid.clone();
        bad[key] = serde_json::json!(" ");
        fs::write(&file, bad.to_string()).unwrap();
        assert!(args_for().resolved_sglang_config().is_err());
    }
    fs::write(&file, b"{invalid json").unwrap();
    assert!(args_for().resolved_sglang_config().is_err());
}

#[test]
fn progress_distinguishes_source_page_identity_from_completion_counts() {
    let message = ocr::progress_message(&unlocr::Progress::PageCompleted {
        source_page: 15,
        completed: 11,
        total: 11,
    })
    .unwrap();
    assert!(message.contains("11/11 pages completed"));
    assert!(message.contains("source page 15"));
    assert!(!message.contains("15/11"));
    let message = ocr::progress_message(&unlocr::Progress::WindowStarted {
        index: 2,
        total: 4,
        source_pages: vec![11, 12, 13],
    })
    .unwrap();
    assert_eq!(message, "request 3/4 started (source pages: 11, 12, 13)");
    let message = ocr::progress_message(&unlocr::Progress::WindowCompleted {
        index: 2,
        completed: 2,
        total: 4,
    })
    .unwrap();
    assert!(message.contains("request 3 finished; 2/4 requests completed"));
    let message = ocr::progress_message(&unlocr::Progress::Truncated { page: 15 }).unwrap();
    assert!(message.contains("may be incomplete"));
    assert!(!message.contains("repetition"));

    let mut args = Args::parse_from([
        "unlocr",
        "x.pdf",
        "--processing-mode",
        "windowed",
        "--max-tokens",
        "1000",
        "--pages-per-request",
        "2",
        "--endpoint",
        "http://host:8000",
        "--endpoint-profile",
        "pinned-llama",
    ]);
    let opts = args.ocr_options().unwrap();
    let caps = server::ProtocolProfile::PinnedLlama.capabilities();
    let plan = unlocr::plan_document(&[5, 6, 7], &opts, &caps).unwrap();
    let message = ocr::progress_message(&unlocr::Progress::Plan { plan }).unwrap();
    assert!(message.contains("requested=windowed, effective=windowed"));
    assert!(message.contains("3 source page(s), 2 request(s)"));
    assert!(message.contains("experimental and unverified"));
    args.processing_mode = ProcessingModeArg::Auto;
    let plan = unlocr::plan_document(&[5, 6, 7], &args.ocr_options().unwrap(), &caps).unwrap();
    let message = ocr::progress_message(&unlocr::Progress::Plan { plan }).unwrap();
    assert!(message.contains("requested=auto, effective=pages"));
    assert!(message.contains("3 source page(s), 3 request(s)"));
}

#[test]
fn artifact_names_follow_effective_output_path() {
    let dir = tempfile::tempdir().unwrap();
    let mut args = Args::parse_from(["unlocr", "input.pdf", "-o", "nested/renamed"]);
    args.out = dir.path().to_path_buf();
    assert_eq!(
        ocr::artifact_target(&args, "input").unwrap(),
        (dir.path().join("nested"), "renamed".into())
    );
    args.output = Some(dir.path().join("absolute/custom.txt"));
    assert_eq!(
        ocr::artifact_target(&args, "input").unwrap(),
        (dir.path().join("absolute"), "custom".into())
    );
    args.output_mode = OutputModeArg::Pages;
    assert_eq!(
        ocr::artifact_target(&args, "input").unwrap(),
        (dir.path().to_path_buf(), "input".into())
    );
}

#[test]
fn incomplete_output_is_written_before_returning_failure() {
    let dir = tempfile::tempdir().unwrap();
    let mut args = Args::parse_from(["unlocr", "input.pdf", "-o", "nested/renamed.md"]);
    args.out = dir.path().to_path_buf();
    let out = unlocr::OcrOutput {
        combined: "completed first page".into(),
        pages: vec![(5, "completed first page".into())],
        completeness: unlocr::Completeness::Incomplete,
        expected_pages: 2,
        completed_pages: 1,
        stop_reason: Some("length".into()),
        raw_responses: vec![unlocr::RequestRecord {
            source_pages: vec![6],
            raw: "<PAGE>partial raw response".into(),
            finish_reason: Some("length".into()),
            stop_reason: Some("length".into()),
            ..Default::default()
        }],
        ..Default::default()
    };
    let error = ocr::write_output(&args, "input", &out)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("1/2 selected pages completed (length)"),
        "{error}"
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("nested/renamed.md")).unwrap(),
        "completed first page"
    );
    // Document artifacts are mandatory for failure, even without --save-document.
    assert!(!args.save_document);
    let mut pending = vec![dir.path().join("nested")];
    let mut artifact_contents = Vec::new();
    while let Some(folder) = pending.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else if path.file_name().unwrap() != "renamed.md" {
                artifact_contents.push(fs::read_to_string(path).unwrap());
            }
        }
    }
    assert!(
        artifact_contents
            .iter()
            .any(|text| text.contains("<PAGE>partial raw response")),
        "raw response was not preserved in document artifacts"
    );
}

#[test]
fn complete_output_only_saves_document_artifacts_when_requested() {
    let dir = tempfile::tempdir().unwrap();
    let mut args = Args::parse_from(["unlocr", "input.pdf"]);
    args.out = dir.path().to_path_buf();
    let out = unlocr::OcrOutput {
        combined: "recognized text".into(),
        raw_responses: vec![unlocr::RequestRecord {
            source_pages: vec![1],
            raw: "<PAGE>recognized text".into(),
            complete: true,
            ..Default::default()
        }],
        expected_pages: 1,
        completed_pages: 1,
        ..Default::default()
    };
    ocr::write_output(&args, "input", &out).unwrap();
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    args.save_document = true;
    ocr::write_output(&args, "input", &out).unwrap();
    assert!(fs::read_dir(dir.path()).unwrap().count() > 1);
}

#[test]
fn default_cli_pdf_failure_saves_sources_for_later_pdf_export_without_ocr() {
    use base64::Engine;
    use unlocr::server::{DocumentOcrResult, ImageOcr, OcrRequest, OcrResult};

    const RAW: &str = "<PAGE><BLOCK>image[0,0,1000,1000]<FORK>";
    const PROVIDER_ERROR: &str = "provider unavailable on second page";
    struct Backend(std::cell::RefCell<Vec<OcrRequest>>);
    impl ImageOcr for Backend {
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
        ) -> Res<OcrResult> {
            panic!("CLI must dispatch canonical document requests")
        }

        fn ocr_document_stream(
            &self,
            request: &OcrRequest,
            on_token: &mut dyn FnMut(&str) -> bool,
            _: &dyn Fn() -> bool,
        ) -> Res<DocumentOcrResult> {
            let mut requests = self.0.borrow_mut();
            requests.push(request.clone());
            match requests.len() {
                1 => {
                    assert!(on_token(RAW));
                    Ok(DocumentOcrResult {
                        text: RAW.into(),
                        complete: true,
                        finish_reason: Some("stop".into()),
                        ..Default::default()
                    })
                }
                2 => Err(PROVIDER_ERROR.into()),
                _ => panic!("unexpected OCR request after provider failure"),
            }
        }
    }

    let Some(pdftoppm) = preflight::locate("pdftoppm") else {
        eprintln!("skipping CLI PDF checkpoint regression: pdftoppm not installed");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("source.pdf");
    fs::write(&input, cli_two_page_pdf_bytes()).unwrap();
    let args = Args::parse_from([
        "unlocr",
        input.to_str().unwrap(),
        "--out",
        dir.path().to_str().unwrap(),
    ]);
    let opts = args.ocr_options().unwrap();
    assert_eq!(opts.processing_mode, unlocr::ProcessingMode::Auto);
    assert!(!opts.save_document);
    assert!(!opts.keep_images);
    assert!(!opts.save_layout_pdf);
    let backend = Backend(Default::default());
    let error = ocr::run_pdf(&backend, &pdftoppm, &input, &args)
        .unwrap_err()
        .to_string();
    assert!(error.contains("OCR incomplete: 1/2"), "{error}");
    assert!(error.contains(PROVIDER_ERROR), "{error}");
    assert!(dir.path().join("source.md").is_file());
    let requests = backend.0.borrow();
    assert_eq!(requests.len(), 2);
    for (index, request) in requests.iter().enumerate() {
        assert_eq!(request.pages.len(), 1, "Auto must resolve to Pages");
        assert_eq!(request.pages[0].source_page, index + 1);
    }
    let first_raster = base64::engine::general_purpose::STANDARD
        .decode(requests[0].pages[0].data_uri.split_once(',').unwrap().1)
        .unwrap();
    drop(requests);
    // Export below has no backend or original PDF to fall back to.
    drop(backend);
    fs::remove_file(&input).unwrap();

    let bundle = dir.path().join("source.document");
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(bundle.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["completeness"], "incomplete");
    assert_eq!(manifest["completed_pages"], 1);
    assert_eq!(manifest["expected_pages"], 2);
    assert_eq!(manifest["stop_reason"], PROVIDER_ERROR);
    assert_eq!(manifest["layout_available"], true);
    assert_eq!(manifest["plan"]["requested"], "auto");
    assert_eq!(manifest["plan"]["effective"], "pages");
    assert_eq!(
        fs::read(bundle.join(manifest["requests"][0]["path"].as_str().unwrap())).unwrap(),
        RAW.as_bytes()
    );
    let records: Vec<unlocr::RequestRecord> = serde_json::from_slice(
        &fs::read(bundle.join(manifest["request_records"].as_str().unwrap())).unwrap(),
    )
    .unwrap();
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].source_pages, [1]);
    assert_eq!(records[0].raw, RAW);
    assert!(records[0].complete);
    assert_eq!(records[0].finish_reason.as_deref(), Some("stop"));
    assert_eq!(records[1].source_pages, [2]);
    assert!(!records[1].complete);
    assert_eq!(records[1].stop_reason.as_deref(), Some(PROVIDER_ERROR));

    let layout: serde_json::Value =
        serde_json::from_slice(&fs::read(bundle.join("layout.json")).unwrap()).unwrap();
    let source = PathBuf::from(layout["pages"][0]["sourceImage"].as_str().unwrap());
    assert!(source.is_relative());
    assert!(source.starts_with("resources"));
    assert_eq!(source.extension().unwrap(), "png");
    let copied = bundle.join(&source);
    assert_eq!(fs::read(&copied).unwrap(), first_raster);
    image::open(&copied).expect("checkpoint must contain a decodable source PNG");
    assert!(manifest["resources"]
        .as_array()
        .unwrap()
        .iter()
        .any(|resource| resource["path"] == source.to_str().unwrap()));
    let mut document: unlocr::layout::LayoutDocument = serde_json::from_value(layout).unwrap();
    assert_eq!(document.pages.len(), 1, "only the completed page is mapped");
    assert_eq!(document.pages[0].number, 1);
    assert_eq!(document.pages[0].blocks.len(), 1);
    assert_eq!(document.pages[0].blocks[0].kind, "image");
    assert!(document.pages[0].blocks[0].resource.is_none());
    for page in &mut document.pages {
        for path in page.source_image.iter_mut().chain(
            page.blocks
                .iter_mut()
                .filter_map(|block| block.resource.as_mut()),
        ) {
            assert!(path.is_relative());
            *path = bundle.join(&*path);
            assert!(path.is_file());
        }
    }
    let mut progress = Vec::new();
    let (pdf, _) = unlocr::pdf_export::render_pdf(&document, &|| false, &mut |done, total| {
        progress.push((done, total));
    })
    .expect("saved page source must support PDF image export after the input is removed");
    assert!(pdf.starts_with(b"%PDF-"));
    assert_eq!(progress, [(0, 1), (1, 1)]);
    // Ensure this is exercising image export, not a source-free blank-page export.
    document.pages[0].source_image = None;
    assert!(unlocr::pdf_export::render_pdf(&document, &|| false, &mut |_, _| {}).is_err());
}

#[test]
fn cli_write_output_cleans_rasters_after_persistence_even_when_ocr_is_incomplete() {
    for incomplete in [false, true] {
        for keep_images in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let mut args = Args::parse_from(["unlocr", "input.pdf"]);
            args.out = dir.path().join("output");
            args.keep_images = keep_images;
            let mut out = cli_raster_checkpoint(dir.path());
            if !incomplete {
                out.completeness = unlocr::Completeness::Complete;
                out.expected_pages = 1;
                out.stop_reason = None;
            }
            let raster_dir = out.kept_images.as_ref().unwrap();
            let source = out.document.as_ref().unwrap().pages[0]
                .source_image
                .as_ref()
                .unwrap();
            let bytes = fs::read(source).unwrap();
            let result = ocr::write_output(&args, "input", &out);
            if incomplete {
                assert!(result
                    .unwrap_err()
                    .to_string()
                    .contains("OCR incomplete: 1/2"));
                let bundle = args.out.join("input.document");
                let saved: unlocr::layout::LayoutDocument =
                    serde_json::from_slice(&fs::read(bundle.join("layout.json")).unwrap()).unwrap();
                let copied = bundle.join(saved.pages[0].source_image.as_ref().unwrap());
                assert_eq!(fs::read(copied).unwrap(), bytes);
            } else {
                result.unwrap();
                assert!(!args.out.join("input.document").exists());
            }
            assert_eq!(
                fs::read_to_string(args.out.join("input.md")).unwrap(),
                out.combined
            );
            assert_eq!(raster_dir.exists(), keep_images);
            if keep_images {
                assert_eq!(fs::read(source).unwrap(), bytes);
            }
        }
    }
}

#[test]
fn cli_write_output_retains_rasters_if_either_persistence_sink_fails() {
    for (block_markdown, block_artifacts) in [(true, false), (false, true), (true, true)] {
        let dir = tempfile::tempdir().unwrap();
        let mut args = Args::parse_from(["unlocr", "input.pdf"]);
        args.out = dir.path().join("output");
        fs::create_dir(&args.out).unwrap();
        let markdown = args.out.join("input.md");
        let bundle = args.out.join("input.document");
        // File/directory collisions work even as root; permission failures do not.
        if block_markdown {
            fs::create_dir(&markdown).unwrap();
            fs::write(markdown.join("sentinel"), b"existing markdown directory").unwrap();
        }
        if block_artifacts {
            fs::write(&bundle, b"existing artifact file").unwrap();
        }
        let out = cli_raster_checkpoint(dir.path());
        let source = out.document.as_ref().unwrap().pages[0]
            .source_image
            .as_ref()
            .unwrap();
        let bytes = fs::read(source).unwrap();
        let error = ocr::write_output(&args, "input", &out)
            .unwrap_err()
            .to_string();
        assert!(!error.contains("OCR incomplete:"), "{error}");
        assert!(out.kept_images.as_ref().unwrap().is_dir());
        assert_eq!(
            fs::read(source).unwrap(),
            bytes,
            "failed writes must be recoverable"
        );
        if block_markdown {
            assert_eq!(
                fs::read(markdown.join("sentinel")).unwrap(),
                b"existing markdown directory"
            );
        } else {
            assert_eq!(fs::read_to_string(markdown).unwrap(), out.combined);
        }
        if block_artifacts {
            assert!(error.contains("document output already exists"), "{error}");
            assert_eq!(fs::read(bundle).unwrap(), b"existing artifact file");
        } else {
            // Artifact persistence is still attempted after a Markdown write error.
            let saved: unlocr::layout::LayoutDocument =
                serde_json::from_slice(&fs::read(bundle.join("layout.json")).unwrap()).unwrap();
            assert_eq!(
                fs::read(bundle.join(saved.pages[0].source_image.as_ref().unwrap())).unwrap(),
                bytes
            );
        }
        if block_markdown && block_artifacts {
            assert!(error.contains("output write failed:"), "{error}");
            assert!(
                error.contains("document artifacts write failed:"),
                "{error}"
            );
        }
    }
}

fn cli_raster_checkpoint(root: &std::path::Path) -> unlocr::OcrOutput {
    let rasters = root.join("temporary-rasters");
    fs::create_dir(&rasters).unwrap();
    let source = rasters.join("page-1.png");
    image::RgbImage::from_pixel(8, 8, image::Rgb([25, 100, 200]))
        .save(&source)
        .unwrap();
    let raw = "<PAGE><BLOCK>image[0,0,1000,1000]<FORK>";
    let mut document = unlocr::layout::parse_layout(raw, 100.0, 100.0);
    document.pages[0].source_image = Some(source);
    unlocr::OcrOutput {
        combined: "completed first page".into(),
        pages: vec![(1, "completed first page".into())],
        document: Some(document),
        kept_images: Some(rasters),
        raw_responses: vec![unlocr::RequestRecord {
            source_pages: vec![1],
            raw: raw.into(),
            complete: true,
            finish_reason: Some("stop".into()),
            ..Default::default()
        }],
        completeness: unlocr::Completeness::Incomplete,
        completed_pages: 1,
        expected_pages: 2,
        stop_reason: Some("provider unavailable on second page".into()),
        ..Default::default()
    }
}

fn cli_two_page_pdf_bytes() -> Vec<u8> {
    // Small visible pages, with computed stream lengths and xref offsets.
    let stream = "0 0 0 rg 10 10 80 80 re f\n";
    let objects = [
        "<</Type/Catalog/Pages 2 0 R>>".to_string(),
        "<</Type/Pages/Kids[3 0 R 5 0 R]/Count 2>>".into(),
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 100 100]/Resources<<>>/Contents 4 0 R>>".into(),
        format!("<</Length {}>>\nstream\n{stream}endstream", stream.len()),
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 100 100]/Resources<<>>/Contents 6 0 R>>".into(),
        format!("<</Length {}>>\nstream\n{stream}endstream", stream.len()),
    ];
    let mut pdf = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    for (index, object) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.push_str(&format!("{} 0 obj\n{object}\nendobj\n", index + 1));
    }
    let xref = pdf.len();
    pdf.push_str(&format!(
        "xref\n0 {}\n0000000000 65535 f \n",
        objects.len() + 1
    ));
    for offset in offsets {
        pdf.push_str(&format!("{offset:010} 00000 n \n"));
    }
    pdf.push_str(&format!(
        "trailer<</Size {}/Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n",
        objects.len() + 1
    ));
    pdf.into_bytes()
}
