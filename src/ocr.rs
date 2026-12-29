// CLI-only glue around the shared, canonical ocr_pages executor.
use crate::Args;
use std::io::Write;
use std::path::{Path, PathBuf};
use unlocr::{ocr_pages, server::ImageOcr, Completeness, OcrOutput, Progress, Res};

/// Generic over local and remote backends. Planning, requests, and assembly all
/// remain in the library; the CLI owns progress reporting and persistence.
pub fn run_pdf<S: ImageOcr>(backend: &S, pdftoppm: &Path, input: &Path, args: &Args) -> Res<()> {
    run_input(backend, pdftoppm, input, None, args)
}

pub fn run_image_document<S: ImageOcr>(backend: &S, images: &[PathBuf], args: &Args) -> Res<()> {
    let input = images
        .first()
        .ok_or("ordered image document requires at least one image")?;
    run_input(backend, Path::new(""), input, Some(images), args)
}

fn run_input<S: ImageOcr>(
    backend: &S,
    pdftoppm: &Path,
    input: &Path,
    images: Option<&[PathBuf]>,
    args: &Args,
) -> Res<()> {
    if !input.is_file() {
        return Err("not a file".into());
    }
    let input_stem = input
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or("bad input filename")?;
    let stem = if images.is_some() {
        format!("{input_stem}-document")
    } else {
        input_stem.to_string()
    };
    if let Some(images) = images {
        let target = unlocr::resolve_output_path(&args.out, args.output.as_deref(), &stem);
        if let Ok(target) = target.canonicalize() {
            if images
                .iter()
                .any(|image| image.canonicalize().ok().as_ref() == Some(&target))
            {
                return Err("output path would overwrite an original image".into());
            }
        }
    }
    let mut opts = args.ocr_options()?;
    // Any later request may fail, which mandates a self-contained checkpoint
    // even without --save-document. Keep sources until the shared write boundary;
    // write_output releases these internal copies unless --keep-images was set.
    opts.keep_images = true;
    let first_source_page = if unlocr::inputs::is_pdf(input) {
        opts.pages.map_or(1, |(first, _)| first as usize)
    } else {
        1
    };

    if let Some(images) = images {
        println!("ordered image document ({} pages):", images.len());
        for (i, image) in images.iter().enumerate() {
            println!("  {}: {}", i + 1, image.display());
        }
    } else {
        println!("{}:", input.display());
    }
    let mut raster_line_open = false;
    let mut on_progress = |progress: Progress| {
        if let Progress::Rasterizing { page, total } = progress {
            let rendered = page.saturating_sub(first_source_page) + 1;
            match total {
                Some(total) => print!("\r  rasterizing {rendered}/{total} (source page {page})"),
                None => print!("\r  rasterizing {rendered} (source page {page})"),
            }
            raster_line_open = true;
            let _ = std::io::stdout().flush();
        } else if let Some(message) = progress_message(&progress) {
            if raster_line_open {
                println!();
                raster_line_open = false;
            }
            println!("  {message}");
        }
    };
    let result = if let Some(images) = images {
        unlocr::ocr_image_document(backend, images, &opts, &mut on_progress, &|| false)
    } else {
        ocr_pages(backend, pdftoppm, input, &opts, &mut on_progress, &|| false)
    };
    if raster_line_open {
        println!();
    }
    write_output(args, &stem, &result?)
}

/// Keep source page identities distinct from selected-page/request counts,
/// especially for ranged runs such as --pages 5-15.
pub(crate) fn progress_message(progress: &Progress) -> Option<String> {
    Some(match progress {
        Progress::Plan { plan } => {
            let pages: usize = plan.windows.iter().map(|w| w.source_pages.len()).sum();
            let warning = if !plan.verified && plan.effective != unlocr::ProcessingMode::Pages {
                "\n  warning: explicit multi-page inference is experimental and unverified"
            } else {
                ""
            };
            format!(
                "plan: requested={}, effective={}, {pages} source page(s), {} request(s), profile={:?}, verified={}, estimated={}\n  {}{warning}",
                plan.requested.as_str(), plan.effective.as_str(), plan.windows.len(),
                plan.profile, plan.verified, plan.estimated, plan.reason
            )
        }
        Progress::WindowStarted { index, total, source_pages } => format!(
            "request {}/{total} started (source pages: {})",
            index + 1,
            source_pages.iter().map(usize::to_string).collect::<Vec<_>>().join(", ")
        ),
        Progress::WindowCompleted { index, completed, total } => format!(
            "request {} finished; {completed}/{total} requests completed", index + 1
        ),
        Progress::PageCompleted { source_page, completed, total } => format!(
            "{completed}/{total} pages completed (source page {source_page})"
        ),
        Progress::Page { page, total } => format!(
            "processing source page {page} ({total} selected page(s))"
        ),
        Progress::Truncated { page } => format!(
            "warning: output for source page {page} reached the request token limit without a natural stop; output may be incomplete. Review the raw response and per-page --max-tokens / per-request --max-output-tokens budgets"
        ),
        Progress::Incomplete { reason } => format!("warning: incomplete OCR: {reason}"),
        _ => return None,
    })
}

/// Use the actual combined output location for sidecars when -o is active.
/// Pages-only mode ignores -o, so its artifacts follow the input-stem folder.
pub(crate) fn artifact_target(args: &Args, stem: &str) -> Res<(PathBuf, String)> {
    if args.output.is_some() && args.output_mode.to_mode() != unlocr::OutputMode::Pages {
        let path = unlocr::resolve_output_path(&args.out, args.output.as_deref(), stem);
        let output_stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or("bad output filename")?;
        Ok((
            path.parent().unwrap_or(Path::new(".")).to_path_buf(),
            output_stem.to_string(),
        ))
    } else {
        Ok((args.out.clone(), stem.to_string()))
    }
}

/// Persist even incomplete results, then fail the input so the process exits
/// nonzero. Attempt artifact persistence even if the ordinary output write fails.
pub(crate) fn write_output(args: &Args, stem: &str, out: &OcrOutput) -> Res<()> {
    let mode = args.output_mode.to_mode();
    if args.output.is_some() && mode == unlocr::OutputMode::Pages {
        eprintln!("  warning: --output is ignored in pages mode; folder uses the input stem");
    }
    let markdown =
        unlocr::write_markdown_output(mode, &args.out, args.output.as_deref(), stem, out);
    if let Ok(paths) = &markdown {
        for path in paths {
            println!("  wrote {}", path.display());
        }
    }
    let incomplete = out.completeness != Completeness::Complete;
    let artifacts = if args.save_document || incomplete {
        artifact_target(args, stem)
            .and_then(|(dir, stem)| unlocr::write_document_artifacts(&dir, &stem, out))
    } else {
        Ok(Vec::new())
    };
    if let Ok(paths) = &artifacts {
        for path in paths {
            println!("  wrote {}", path.display());
        }
    }
    // Report both persistence errors when present; neither write masks the other.
    let persistence: Res<()> = match (markdown, artifacts) {
        (Err(markdown), Err(artifacts)) => Err(format!(
            "output write failed: {markdown}; document artifacts write failed: {artifacts}"
        )
        .into()),
        (Err(error), _) | (_, Err(error)) => Err(error),
        _ => Ok(()),
    };
    if let Some(kept_dir) = &out.kept_images {
        if persistence.is_ok() && !args.keep_images {
            if let Err(error) = std::fs::remove_dir_all(kept_dir) {
                eprintln!(
                    "  could not remove temporary page images in {}: {error}",
                    kept_dir.display()
                );
            }
        } else {
            println!("  kept page images in {}", kept_dir.display());
        }
    }
    persistence?;
    if incomplete {
        return Err(format!(
            "OCR incomplete: {}/{} selected pages completed ({})",
            out.completed_pages,
            out.expected_pages,
            out.stop_reason
                .as_deref()
                .unwrap_or("no stop reason reported")
        )
        .into());
    }
    Ok(())
}
