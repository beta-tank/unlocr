use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use tauri::{AppHandle, Emitter};
use unlocr::{OcrOptions, OutputMode, Progress};

use crate::state::{AppState, Backend, LoadedModel};
use crate::store::types::{Artifact, ArtifactKind};
use crate::store::{self, JobMetrics, JobOptions};

use super::types::{
    ImagesKept, OcrDone, PageProgress, PartialText, RasterizeProgress, StatusMsg, Truncated,
};

/// Best-effort notify the webview that the job store changed so the Library + Board reload live.
pub(crate) fn emit_jobs_changed(app: &AppHandle) {
    let _ = app.emit("jobs://changed", ());
}

/// Runs OCR on a single input PDF, updates the job store, and emits progress events.
/// Returns Ok(None) if the operation was stopped/cancelled by the user.
/// Returns Ok(Some(())) on success.
/// Returns Err(String) on failure.
#[allow(clippy::too_many_arguments)]
pub(crate) fn process_single_input(
    app: &AppHandle,
    state: &AppState,
    input: &str,
    ordered_images: Option<&[PathBuf]>,
    opts: &OcrOptions,
    job_opts: &JobOptions,
    mode: OutputMode,
    out_dir: &Path,
    out_file: Option<&str>,
    lm: &LoadedModel,
    pdftoppm: &Path,
    results: &mut Vec<String>,
    combined_acc: &mut String,
    artifacts_acc: &mut Vec<Artifact>,
    warnings_acc: &mut Vec<String>,
    effective_config: &mut serde_json::Value,
) -> Result<Option<()>, String> {
    let input_path = PathBuf::from(input);

    with_required_history(
        input,
        || store::start_job(input, job_opts.clone()),
        |job| {
            emit_jobs_changed(app);

            const FLUSH_CHARS: usize = 256;
            let app_for_progress = app.clone();
            let mut buf = String::new();
            let mut buf_page = 0usize;
            let mut on_progress = |p: Progress| {
                if let Some((event, payload)) = super::types::document_progress(&p) {
                    let _ = app_for_progress.emit(event, payload);
                }
                match p {
                    Progress::Rasterizing { page, total } => {
                        let _ = app_for_progress
                            .emit("ocr://rasterizing", RasterizeProgress { page, total });
                    }
                    Progress::PdfRendering { completed, total } => {
                        let _ = app_for_progress.emit(
                            "ocr://status",
                            StatusMsg {
                                message: format!("rendering layout PDF… {completed}/{total} pages"),
                            },
                        );
                    }
                    Progress::Page { page, total } => {
                        if !buf.is_empty() {
                            let _ = app_for_progress.emit(
                                "ocr://partial-text",
                                PartialText {
                                    page: buf_page,
                                    chunk: std::mem::take(&mut buf),
                                },
                            );
                        }
                        let _ = app_for_progress.emit("ocr://page", PageProgress { page, total });
                    }
                    Progress::PartialText { page, chunk } => {
                        buf_page = page;
                        let had_newline = chunk.contains('\n');
                        buf.push_str(&chunk);
                        if buf.len() >= FLUSH_CHARS || had_newline {
                            let _ = app_for_progress.emit(
                                "ocr://partial-text",
                                PartialText {
                                    page: buf_page,
                                    chunk: std::mem::take(&mut buf),
                                },
                            );
                        }
                    }
                    Progress::Truncated { page } => {
                        let is_local = matches!(lm.backend, Backend::Local(_));
                        let _ = app_for_progress
                            .emit("ocr://page-truncated", Truncated { page, is_local });
                    }
                    Progress::Plan { .. }
                    | Progress::WindowStarted { .. }
                    | Progress::WindowCompleted { .. }
                    | Progress::PageCompleted { .. }
                    | Progress::Incomplete { .. }
                    | Progress::Download { .. }
                    | Progress::ServerReady { .. } => {}
                }
            };

            // Planning precedes bounded rasterization and inference in the shared core.
            let _ = app.emit(
                "ocr://status",
                StatusMsg {
                    message: "planning selected pages and preparing images…".to_string(),
                },
            );

            // Run metadata for the Library run-detail dialog: which engine ran it, the
            // output layout, and wall-clock duration (measured from just before OCR, so it
            // covers rasterize + inference). page_count records completed selected pages.
            let backend_label = if matches!(lm.backend, Backend::Local(_)) {
                "local"
            } else {
                "remote"
            };
            let output_mode_label = match mode {
                OutputMode::Single => "single",
                OutputMode::Pages => "pages",
                OutputMode::Both => "both",
            };
            let started = std::time::Instant::now();
            let make_metrics = |page_count: Option<u32>| JobMetrics {
                page_count,
                duration_ms: Some(started.elapsed().as_millis() as u64),
                backend: backend_label.to_string(),
                output_mode: output_mode_label.to_string(),
                ..Default::default()
            };

            let should_cancel = || state.cancel.load(Ordering::SeqCst);
            // A failed later window still needs earlier page images for its automatic
            // document checkpoint. This is a resource-lifetime policy, not a change to
            // the user's save-document choice or inference strategy.
            let execution_opts = resource_retaining_options(opts);
            let outcome = match &lm.backend {
                Backend::Local(srv) => execute_input(
                    srv,
                    pdftoppm,
                    &input_path,
                    ordered_images,
                    &execution_opts,
                    &mut on_progress,
                    &should_cancel,
                ),
                Backend::Remote(ep) => execute_input(
                    ep,
                    pdftoppm,
                    &input_path,
                    ordered_images,
                    &execution_opts,
                    &mut on_progress,
                    &should_cancel,
                ),
            };

            let mut out = match outcome {
                Err(_) if should_cancel() => {
                    let _ = store::finish_job(
                        &job.id,
                        "failed",
                        "",
                        "stopped by user",
                        &make_metrics(None),
                    );
                    emit_jobs_changed(app);
                    return Ok(None);
                }
                Ok(v) => v,
                Err(e) => {
                    let msg = format!("{}: {}", input_path.display(), e);
                    let _ = store::finish_job(&job.id, "failed", "", &msg, &make_metrics(None));
                    emit_jobs_changed(app);
                    return Err(msg);
                }
            };
            super::types::apply_loaded_provenance(&mut out, &lm.effective_config);

            let input_stem = input_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("output");
            let base_stem = if ordered_images.is_some() {
                format!("{input_stem}-document")
            } else {
                input_stem.into()
            };

            let stopped = should_cancel() || out.stop_reason.as_deref() == Some("cancelled");
            let saved = persist_output(
                &out,
                opts,
                &OutputTarget {
                    directory: out_dir,
                    explicit: out_file,
                    stem: &base_stem,
                    mode,
                },
                effective_config,
                stopped,
                &mut |saved| {
                    if let Ok(mut allow) = state.read_allow.lock() {
                        allow.extend(
                            saved
                                .artifacts
                                .iter()
                                .filter_map(|a| std::fs::canonicalize(&a.path).ok()),
                        );
                    }
                    let mut metrics = make_metrics(u32::try_from(out.completed_pages).ok());
                    metrics.effective_config = Some(saved.effective_config.clone());
                    metrics.artifacts = saved.artifacts.clone();
                    metrics.warnings = saved.warnings.clone();
                    let result = store::finish_job(
                        &job.id,
                        saved.status,
                        &saved.primary,
                        &saved.error,
                        &metrics,
                    );
                    emit_jobs_changed(app);
                    result
                },
                &mut |event, payload| {
                    let _ = app.emit(event, payload);
                },
            )?;
            results.extend(saved.paths);
            *combined_acc = out.combined;
            artifacts_acc.extend(saved.artifacts);
            warnings_acc.extend(saved.warnings);
            Ok(if stopped || should_cancel() {
                None
            } else {
                Some(())
            })
        },
    )
}

/// No resource allocation or inference may precede the required history row.
fn with_required_history<J, T>(
    input: &str,
    start: impl FnOnce() -> Result<J, String>,
    run: impl FnOnce(J) -> Result<T, String>,
) -> Result<T, String> {
    let job = start().map_err(|error| {
        format!("Could not persist run history for {input}; OCR was not started: {error}")
    })?;
    run(job)
}

#[allow(clippy::too_many_arguments)]
fn execute_input<S: unlocr::server::ImageOcr, P: FnMut(Progress)>(
    backend: &S,
    pdftoppm: &Path,
    input: &Path,
    ordered_images: Option<&[PathBuf]>,
    opts: &OcrOptions,
    progress: &mut P,
    cancel: &dyn Fn() -> bool,
) -> unlocr::Res<unlocr::OcrOutput> {
    match ordered_images {
        Some(images) => unlocr::ocr_image_document(backend, images, opts, progress, cancel),
        None => unlocr::ocr_pages(backend, pdftoppm, input, opts, progress, cancel),
    }
}

fn resource_retaining_options(opts: &OcrOptions) -> OcrOptions {
    OcrOptions {
        save_document: true,
        ..opts.clone()
    }
}

struct OutputTarget<'a> {
    directory: &'a Path,
    explicit: Option<&'a str>,
    stem: &'a str,
    mode: OutputMode,
}

struct PersistedOutput {
    paths: Vec<String>,
    primary: String,
    artifacts: Vec<Artifact>,
    warnings: Vec<String>,
    status: &'static str,
    error: String,
    effective_config: serde_json::Value,
}

/// The production worker and integration tests share this boundary: checkpoint,
/// primary output, history, then exactly one terminal event. A write or history
/// failure preserves recovery paths and never emits done or saved-incomplete.
fn persist_output(
    out: &unlocr::OcrOutput,
    opts: &OcrOptions,
    target: &OutputTarget<'_>,
    effective_config: &mut serde_json::Value,
    stopped: bool,
    record: &mut dyn FnMut(&PersistedOutput) -> Result<(), String>,
    emit: &mut dyn FnMut(&str, serde_json::Value),
) -> Result<PersistedOutput, String> {
    let stopped = stopped || out.stop_reason.as_deref() == Some("cancelled");

    let mut artifacts = Vec::new();
    let mut warnings: Vec<String> = out
        .pdf_diagnostics
        .iter()
        .map(|d| match d.page {
            Some(page) => format!("Page {page} [{}]: {}", d.code, d.message),
            None => format!("{}: {}", d.code, d.message),
        })
        .collect();
    let incomplete = out.completeness != unlocr::Completeness::Complete;
    if incomplete {
        warnings.push(format!(
            "Incomplete: {} ({}/{} pages completed)",
            out.stop_reason.as_deref().unwrap_or("unknown stop reason"),
            out.completed_pages,
            out.expected_pages
        ));
    }
    emit(
        "ocr://status",
        serde_json::json!({"message":"postprocessing complete; writing output…"}),
    );
    let write_result = (|| -> Result<Vec<String>, String> {
        if target.directory.as_os_str().is_empty() && target.explicit.is_none() {
            return Err("Select an output directory to save OCR output".into());
        }
        let set = output_set(
            target.directory,
            target.explicit,
            target.stem,
            target.mode,
            opts.save_layout_pdf,
        )?;
        save_output(
            &set,
            target.mode,
            opts.save_document,
            out,
            &mut artifacts,
            &mut warnings,
        )
    })();
    let retained_images =
        release_images(out, opts.keep_images, write_result.is_ok(), &mut warnings);
    let (status, paths, error) = match write_result {
        Ok(paths) => (
            if incomplete { "incomplete" } else { "done" },
            paths,
            if incomplete {
                out.stop_reason
                    .clone()
                    .unwrap_or_else(|| "incomplete".into())
            } else {
                String::new()
            },
        ),
        Err(error) => ("failed", Vec::new(), error),
    };
    super::types::output_config(effective_config, out, &artifacts);
    effective_config["source"] = serde_json::json!(out.source);
    effective_config["persistenceStatus"] = status.into();
    effective_config["persistenceError"] = if status == "failed" {
        error.clone().into()
    } else {
        serde_json::Value::Null
    };
    effective_config["retainedImages"] = serde_json::json!(retained_images);
    effective_config["resourceRetention"] = "until-output-persisted".into();
    let mut saved = PersistedOutput {
        primary: paths.first().cloned().unwrap_or_default(),
        paths,
        artifacts,
        warnings,
        status,
        error,
        effective_config: effective_config.clone(),
    };
    if saved.status == "failed" {
        saved.error = recovery_error(&saved.error, &saved);
        saved.effective_config["persistenceError"] = saved.error.clone().into();
    }
    if let Err(error) = record(&saved) {
        let warning = format!("Could not persist run artifacts: {error}");
        let failure = if saved.error.is_empty() {
            warning.clone()
        } else {
            format!("{}; {warning}", saved.error)
        };
        saved.status = "failed";
        saved.warnings.push(warning);
        saved.error = recovery_error(&failure, &saved);
        saved.effective_config["persistenceStatus"] = "failed".into();
        saved.effective_config["persistenceError"] = saved.error.clone().into();
        // A transient failure must not leave a success/running row behind. If
        // storage is still unavailable, return recovery context via invoke Err.
        if let Err(error) = record(&saved) {
            let warning = format!("Could not record failed run status: {error}");
            saved.warnings.push(warning.clone());
            saved.error.push_str(&format!("; {warning}"));
            saved.effective_config["persistenceError"] = saved.error.clone().into();
        }
    }
    *effective_config = saved.effective_config.clone();
    if let Some(dir) = retained_images {
        emit(
            "ocr://images-kept",
            serde_json::to_value(ImagesKept {
                dir: dir.display().to_string(),
            })
            .unwrap(),
        );
    }
    if saved.status == "failed" {
        return Err(saved.error);
    }
    if incomplete {
        emit(
            "ocr://incomplete",
            serde_json::json!({
                "markdown":out.combined,"reason":out.stop_reason,
                "completed":out.completed_pages,"total":out.expected_pages,
                "artifacts":effective_config["artifacts"], "stopped":stopped
            }),
        );
    } else {
        emit(
            "ocr://done",
            serde_json::to_value(OcrDone {
                markdown: out.combined.clone(),
            })
            .unwrap(),
        );
    }
    Ok(saved)
}

fn recovery_error(error: &str, saved: &PersistedOutput) -> String {
    let mut paths = saved.paths.clone();
    for artifact in &saved.artifacts {
        if !paths.contains(&artifact.path) {
            paths.push(artifact.path.clone());
        }
    }
    if let Some(dir) = saved.effective_config["retainedImages"].as_str() {
        paths.push(dir.to_string());
    }
    if paths.is_empty() {
        error.to_string()
    } else {
        format!(
            "{error}\nSaved files/resources remain recoverable at:\n{}",
            paths.join("\n")
        )
    }
}

fn release_images(
    out: &unlocr::OcrOutput,
    keep: bool,
    written: bool,
    warnings: &mut Vec<String>,
) -> Option<PathBuf> {
    let dir = out.kept_images.as_ref()?;
    if !keep && written {
        match std::fs::remove_dir_all(dir) {
            Ok(()) => return None,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
            Err(error) => warnings.push(format!("Could not remove temporary page images: {error}")),
        }
    } else if !written {
        warnings.push(format!(
            "Output write failed; recoverable page images retained in {}",
            dir.display()
        ));
    }
    Some(dir.clone())
}

fn document_artifact_kind(path: &Path) -> ArtifactKind {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    if path
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|name| name == "resources")
    {
        ArtifactKind::Resource
    } else if name == "layout.json" || name.ends_with(".layout.json") {
        ArtifactKind::LayoutJson
    } else if name == "manifest.json" || name.ends_with(".manifest.json") {
        ArtifactKind::Manifest
    } else if name.ends_with(".json") || name.ends_with(".txt") {
        ArtifactKind::RawResponse
    } else {
        ArtifactKind::Resource
    }
}

/// Generation is never a terminal success. This shared write boundary must
/// succeed before the caller can emit done/incomplete; artifacts survive a later
/// primary-output failure and are still recorded on the failed history row.
fn save_output(
    set: &OutputSet,
    mode: OutputMode,
    save_document: bool,
    out: &unlocr::OcrOutput,
    artifacts: &mut Vec<Artifact>,
    warnings: &mut Vec<String>,
) -> Result<Vec<String>, String> {
    let mut add = |path: PathBuf, kind: ArtifactKind| -> Result<String, String> {
        let path = path
            .canonicalize()
            .map_err(|e| e.to_string())?
            .display()
            .to_string();
        if !artifacts.iter().any(|a| a.path == path) {
            artifacts.push(Artifact {
                kind,
                path: path.clone(),
            });
        }
        Ok(path)
    };
    for path in &out.artifacts {
        add(path.clone(), document_artifact_kind(path))?;
    }
    if save_document || out.completeness != unlocr::Completeness::Complete {
        let saved: Vec<PathBuf> = unlocr::write_document_artifacts(&set.directory, &set.stem, out)
            .map_err(|e| format!("failed to save document artifacts: {e}"))?;
        for path in saved {
            let kind = document_artifact_kind(&path);
            add(path, kind)?;
        }
    }
    let paths =
        unlocr::write_markdown_output(mode, &set.directory, Some(&set.primary), &set.stem, out)
            .map_err(|e| format!("failed to write output: {e}"))?
            .into_iter()
            .map(|p| add(p, ArtifactKind::Primary))
            .collect::<Result<Vec<_>, _>>()?;
    if let Some(bytes) = &out.layout_pdf {
        match write_pdf_bytes(&set.pdf, bytes) {
            Ok(()) => {
                add(set.pdf.clone(), ArtifactKind::LayoutPdf)?;
            }
            Err(e) => warnings.push(format!("PDF save failed: {e}")),
        }
    }
    Ok(paths)
}

struct OutputSet {
    directory: PathBuf,
    primary: PathBuf,
    pdf: PathBuf,
    stem: String,
}

fn output_set(
    directory: &Path,
    explicit: Option<&str>,
    base: &str,
    mode: OutputMode,
    pdf: bool,
) -> Result<OutputSet, String> {
    let original = unlocr::resolve_output_path(directory, explicit.map(Path::new), base);
    let original = if original.is_absolute() {
        original
    } else {
        std::env::current_dir()
            .map_err(|e| e.to_string())?
            .join(original)
    };
    let directory = original
        .parent()
        .ok_or("Output has no parent")?
        .to_path_buf();
    let base = original
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or("Invalid output filename")?;
    if base == "." || base == ".." {
        return Err("Invalid output stem".into());
    }
    let ext = original
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("md");
    for n in 1..100_000 {
        let stem = if n == 1 {
            base.to_string()
        } else {
            format!("{base}-{n}")
        };
        let primary = directory.join(format!("{stem}.{ext}"));
        let pdf_path = directory.join(format!("{stem}.ocr.pdf"));
        if (matches!(mode, OutputMode::Single | OutputMode::Both) && occupied(&primary)?)
            || (matches!(mode, OutputMode::Pages | OutputMode::Both)
                && occupied(&directory.join(&stem))?)
            || (pdf && (occupied(&pdf_path)? || primary == pdf_path))
            || occupied(&directory.join(format!("{stem}.document")))?
        {
            continue;
        }
        return Ok(OutputSet {
            directory,
            primary,
            pdf: pdf_path,
            stem,
        });
    }
    Err("Too many output filename collisions".into())
}

fn occupied(path: &Path) -> Result<bool, String> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!(
            "Cannot inspect output path {}: {error}",
            path.display()
        )),
    }
}

fn write_pdf_bytes(path: &Path, bytes: &[u8]) -> Result<(), String> {
    unlocr::pdf_export::write_pdf_bytes(path, bytes, &|| false).map_err(|e| e.to_string())
}

#[cfg(test)]
fn next_free_stem(out_dir: &Path, base: &str, mode: OutputMode) -> String {
    output_set(out_dir, None, base, mode, false).unwrap().stem
}

#[cfg(test)]
#[path = "worker_integration_tests.rs"]
mod integration_tests;

#[cfg(test)]
mod tests {
    use super::{next_free_stem, output_set, write_pdf_bytes};
    use unlocr::OutputMode;

    #[test]
    fn document_only_checkpoint_reserves_the_entire_output_set() {
        for mode in [OutputMode::Single, OutputMode::Pages, OutputMode::Both] {
            let dir = tempfile::tempdir().unwrap();
            std::fs::create_dir(dir.path().join("checkpoint.document")).unwrap();
            let set = output_set(dir.path(), None, "checkpoint", mode, false).unwrap();
            assert_eq!(set.stem, "checkpoint-2");
        }
    }

    #[test]
    fn incomplete_output_is_checkpointed_even_without_save_document_opt_in() {
        let dir = tempfile::tempdir().unwrap();
        let out = unlocr::OcrOutput {
            completeness: unlocr::Completeness::Incomplete,
            stop_reason: Some("length".into()),
            expected_pages: 11,
            completed_pages: 1,
            combined: "available page".into(),
            pages: vec![(5, "available page".into())],
            document: Some(unlocr::layout::parse_layout(
                "<PAGE>available page",
                612.0,
                792.0,
            )),
            raw_responses: vec![unlocr::RequestRecord {
                source_pages: vec![5, 6],
                raw: "<PAGE>available page<PAGE>partial".into(),
                stop_reason: Some("length".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        let set = output_set(dir.path(), None, "partial", OutputMode::Single, false).unwrap();
        let mut artifacts = Vec::new();
        let mut warnings = Vec::new();
        let paths = super::save_output(
            &set,
            OutputMode::Single,
            false,
            &out,
            &mut artifacts,
            &mut warnings,
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(&paths[0]).unwrap(), out.combined);
        assert!(artifacts
            .iter()
            .any(|a| a.kind == crate::store::types::ArtifactKind::LayoutJson));
        assert!(artifacts
            .iter()
            .any(|a| a.kind == crate::store::types::ArtifactKind::Manifest));
        assert!(artifacts
            .iter()
            .any(|a| a.kind == crate::store::types::ArtifactKind::RawResponse));
        assert!(artifacts
            .iter()
            .all(|a| std::path::Path::new(&a.path).is_file()));
        // A later primary-output failure must not erase available checkpoints.
        let blocked = output_set(dir.path(), None, "blocked", OutputMode::Single, false).unwrap();
        std::fs::create_dir(&blocked.primary).unwrap();
        let mut retained = Vec::new();
        assert!(super::save_output(
            &blocked,
            OutputMode::Single,
            false,
            &out,
            &mut retained,
            &mut warnings
        )
        .is_err());
        assert!(!retained.is_empty());
        assert!(retained
            .iter()
            .all(|a| std::path::Path::new(&a.path).is_file()));
    }

    #[test]
    fn output_set_versions_pdf_primary_and_pages_together_even_for_explicit_names() {
        for mode in [OutputMode::Single, OutputMode::Pages, OutputMode::Both] {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join("chosen.ocr.pdf"), b"previous PDF").unwrap();
            let set = output_set(dir.path(), Some("chosen.txt"), "source", mode, true).unwrap();
            assert_eq!(set.stem, "chosen-2");
            assert_eq!(set.primary, dir.path().join("chosen-2.txt"));
            assert_eq!(set.pdf, dir.path().join("chosen-2.ocr.pdf"));
            assert_eq!(
                std::fs::read(dir.path().join("chosen.ocr.pdf")).unwrap(),
                b"previous PDF"
            );
        }
    }

    #[test]
    fn explicit_output_never_overwrites_source_and_pdf_commit_is_no_clobber() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.pdf");
        std::fs::write(&source, b"source document").unwrap();
        let set = output_set(
            dir.path(),
            source.to_str(),
            "source",
            OutputMode::Both,
            true,
        )
        .unwrap();
        assert_eq!(set.primary, dir.path().join("source-2.pdf"));
        assert_eq!(set.pdf, dir.path().join("source-2.ocr.pdf"));
        write_pdf_bytes(&set.pdf, b"first").unwrap();
        assert!(write_pdf_bytes(&set.pdf, b"replacement").is_err());
        assert_eq!(std::fs::read(&source).unwrap(), b"source document");
        assert_eq!(std::fs::read(&set.pdf).unwrap(), b"first");
    }

    #[cfg(unix)]
    #[test]
    fn dangling_symlinks_reserve_the_whole_output_set() {
        let dir = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink("missing", dir.path().join("report.ocr.pdf")).unwrap();
        let set = output_set(dir.path(), None, "report", OutputMode::Both, true).unwrap();
        assert_eq!(set.stem, "report-2");
    }

    #[test]
    fn next_free_stem_empty_dir_returns_base() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(next_free_stem(dir.path(), "foo", OutputMode::Single), "foo");
    }

    #[test]
    fn next_free_stem_single_bumps_on_existing_md() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("foo.md"), b"x").unwrap();
        assert_eq!(
            next_free_stem(dir.path(), "foo", OutputMode::Single),
            "foo-2"
        );
        std::fs::write(dir.path().join("foo-2.md"), b"x").unwrap();
        assert_eq!(
            next_free_stem(dir.path(), "foo", OutputMode::Single),
            "foo-3"
        );
    }

    #[test]
    fn next_free_stem_pages_bumps_on_existing_folder() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("foo")).unwrap();
        // Pages mode collides on the {stem}/ folder, not a .md file.
        assert_eq!(
            next_free_stem(dir.path(), "foo", OutputMode::Pages),
            "foo-2"
        );
        // A stray foo.md alone does not block Pages mode (it wants the folder).
        let dir2 = tempfile::tempdir().unwrap();
        std::fs::write(dir2.path().join("foo.md"), b"x").unwrap();
        assert_eq!(next_free_stem(dir2.path(), "foo", OutputMode::Pages), "foo");
    }

    #[test]
    fn next_free_stem_both_clears_file_and_folder() {
        let dir = tempfile::tempdir().unwrap();
        // Both mode needs BOTH the .md and the folder free; a stray folder bumps it.
        std::fs::create_dir(dir.path().join("foo")).unwrap();
        assert_eq!(next_free_stem(dir.path(), "foo", OutputMode::Both), "foo-2");
    }
}
