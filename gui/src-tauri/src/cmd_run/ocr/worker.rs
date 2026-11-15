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
) -> Result<Option<()>, String> {
    let input_path = PathBuf::from(input);

    let job = match store::start_job(input, job_opts.clone()) {
        Ok(j) => Some(j),
        Err(e) => {
            eprintln!("[run_ocr] start_job failed for {input}: {e}");
            None
        }
    };
    emit_jobs_changed(app);

    const FLUSH_CHARS: usize = 256;
    let app_for_progress = app.clone();
    let mut buf = String::new();
    let mut buf_page = 0usize;
    let mut on_progress = |p: Progress| match p {
        Progress::Rasterizing { page, total } => {
            let _ = app_for_progress.emit("ocr://rasterizing", RasterizeProgress { page, total });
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
            let _ = app_for_progress.emit("ocr://page-truncated", Truncated { page, is_local });
        }
        _ => {}
    };

    // ocr_pages rasterizes EVERY page with pdftoppm before the first
    // page event; on a big PDF that is a long silent gap. Tell the popup
    // so it does not look hung on "starting…".
    let _ = app.emit(
        "ocr://status",
        StatusMsg {
            message: "rasterizing pages…".to_string(),
        },
    );

    // Run metadata for the Library run-detail dialog: which engine ran it, the
    // output layout, and wall-clock duration (measured from just before OCR, so it
    // covers rasterize + inference). page_count is filled at finish from out.pages.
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
    let outcome = match &lm.backend {
        Backend::Local(srv) => unlocr::ocr_pages(
            srv,
            pdftoppm,
            &input_path,
            opts,
            &mut on_progress,
            &should_cancel,
        ),
        Backend::Remote(ep) => unlocr::ocr_pages(
            ep,
            pdftoppm,
            &input_path,
            opts,
            &mut on_progress,
            &should_cancel,
        ),
    };

    let out = match outcome {
        _ if should_cancel() => {
            if let Ok(out) = &outcome {
                if let Some(dir) = &out.kept_images {
                    let _ = std::fs::remove_dir_all(dir);
                }
            }
            if let Some(j) = &job {
                let _ =
                    store::finish_job(&j.id, "failed", "", "stopped by user", &make_metrics(None));
                emit_jobs_changed(app);
            }
            return Ok(None);
        }
        Ok(v) => v,
        Err(e) => {
            let msg = format!("{}: {}", input_path.display(), e);
            if let Some(j) = &job {
                let _ = store::finish_job(&j.id, "failed", "", &msg, &make_metrics(None));
                emit_jobs_changed(app);
            }
            return Err(msg);
        }
    };

    if let Some(dir) = out.kept_images.as_ref() {
        let _ = app.emit(
            "ocr://images-kept",
            ImagesKept {
                dir: dir.display().to_string(),
            },
        );
    }
    let base_stem = input_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("output");

    let mut artifacts = Vec::new();
    let mut warnings: Vec<String> = out
        .pdf_diagnostics
        .iter()
        .map(|d| match d.page {
            Some(page) => format!("Page {page} [{}]: {}", d.code, d.message),
            None => format!("{}: {}", d.code, d.message),
        })
        .collect();
    let (job_status, job_out, job_err): (&str, String, String) = if out_dir.as_os_str().is_empty()
        && out_file.is_none()
    {
        // In-memory fallback (the frontend normally guarantees a
        // non-empty out_dir): nothing written; carry the combined
        // text so the review pane can still preview it.
        *combined_acc = out.combined.clone();
        if opts.save_layout_pdf {
            warnings.push("PDF was not saved: no output directory was selected".into());
        }
        ("done", String::new(), String::new())
    } else {
        let set = match output_set(out_dir, out_file, base_stem, mode, opts.save_layout_pdf) {
            Ok(set) => set,
            Err(e) => {
                if let Some(j) = &job {
                    let _ = store::finish_job(
                        &j.id,
                        "failed",
                        "",
                        &e,
                        &make_metrics(Some(out.pages.len() as u32)),
                    );
                    emit_jobs_changed(app);
                }
                return Err(e);
            }
        };
        match unlocr::write_markdown_output(
            mode,
            &set.directory,
            Some(&set.primary),
            &set.stem,
            &out,
        ) {
            Ok(paths) => {
                // Allowlist every written file (single: 1, pages: N,
                // both: N+1) so read_text_file can serve any of them.
                // read_text_file canonicalizes its argument and checks
                // exact membership, so store canonicalized abs paths.
                let cwd = std::env::current_dir().ok();
                let abs_strings: Vec<String> = paths
                    .iter()
                    .map(|p| {
                        if let Ok(canonical) = std::fs::canonicalize(p) {
                            canonical.display().to_string()
                        } else if p.is_absolute() {
                            p.display().to_string()
                        } else {
                            cwd.clone()
                                .map(|c| c.join(p))
                                .unwrap_or_else(|| p.clone())
                                .display()
                                .to_string()
                        }
                    })
                    .collect();
                if let Ok(mut g) = state.read_allow.lock() {
                    for s in &abs_strings {
                        let canon = std::fs::canonicalize(s).unwrap_or_else(|_| PathBuf::from(s));
                        g.insert(canon);
                    }
                }
                // Primary path for the job row: combined file first
                // (single/both) or the first page file (pages).
                let primary = abs_strings.first().cloned().unwrap_or_default();
                artifacts.extend(abs_strings.iter().map(|path| Artifact {
                    kind: ArtifactKind::Primary,
                    path: path.clone(),
                }));
                if let Some(bytes) = &out.layout_pdf {
                    match write_pdf_bytes(&set.pdf, bytes) {
                        Ok(()) => artifacts.push(Artifact {
                            kind: ArtifactKind::LayoutPdf,
                            path: std::fs::canonicalize(&set.pdf)
                                .unwrap_or_else(|_| set.pdf.clone())
                                .display()
                                .to_string(),
                        }),
                        Err(e) => warnings.push(format!("PDF save failed: {e}")),
                    }
                }
                results.extend(abs_strings);
                *combined_acc = out.combined.clone();
                ("done", primary, String::new())
            }
            Err(e) => {
                let msg = format!("failed to write output: {e}");
                ("failed", String::new(), msg)
            }
        }
    };

    if let Some(j) = &job {
        let page_count = Some(out.pages.len() as u32);
        let mut metrics = make_metrics(page_count);
        metrics.artifacts = artifacts.clone();
        metrics.warnings = warnings.clone();
        if let Err(e) = store::finish_job(&j.id, job_status, &job_out, &job_err, &metrics) {
            warnings.push(format!("Could not persist run artifacts: {e}"));
        }
        emit_jobs_changed(app);
    }

    if job_status == "failed" {
        return Err(job_err);
    }
    artifacts_acc.extend(artifacts);
    warnings_acc.extend(warnings);
    let _ = app.emit(
        "ocr://done",
        OcrDone {
            markdown: out.combined.clone(),
        },
    );
    Ok(Some(()))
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
        let occupied = |p: &Path| !matches!(std::fs::symlink_metadata(p), Err(e) if e.kind() == std::io::ErrorKind::NotFound);
        if (matches!(mode, OutputMode::Single | OutputMode::Both) && occupied(&primary))
            || (matches!(mode, OutputMode::Pages | OutputMode::Both)
                && occupied(&directory.join(&stem)))
            || (pdf && (occupied(&pdf_path) || primary == pdf_path))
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

fn write_pdf_bytes(path: &Path, bytes: &[u8]) -> Result<(), String> {
    unlocr::pdf_export::write_pdf_bytes(path, bytes, &|| false).map_err(|e| e.to_string())
}

#[cfg(test)]
fn next_free_stem(out_dir: &Path, base: &str, mode: OutputMode) -> String {
    output_set(out_dir, None, base, mode, false).unwrap().stem
}

#[cfg(test)]
mod tests {
    use super::{next_free_stem, output_set, write_pdf_bytes};
    use unlocr::OutputMode;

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
