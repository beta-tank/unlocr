//! Canonical source manifest -> bounded requests -> physical/logical document.
//! Independent client windows never share inferred continuation links.
use crate::inputs::{is_image, is_pdf, sniff_image_mime};
use crate::layout::{self, LayoutDiagnostic, LayoutDocument};
use crate::options::{
    Completeness, OcrOptions, OcrOutput, ProcessingMode, Progress, RequestRecord, ResultFormat,
};
use crate::output::{format_result, push_page, AnnotationStripper};
use crate::planner::plan_document;
use crate::server::{DocumentOcrResult, ImageOcr, OcrRequest, PageInput};
use crate::{pdf, Res};
use base64::Engine;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

const PAGE: &str = "<PAGE>";

struct Source {
    pages: Vec<usize>,
    password: Option<String>,
    pdf: bool,
    mime: &'static str,
    images: Vec<(PathBuf, &'static str)>,
    manifest: crate::DocumentSource,
}

struct PreparedPage {
    input: PageInput,
    image: PathBuf,
}

pub(crate) fn ocr_document<S: ImageOcr, P: FnMut(Progress)>(
    srv: &S,
    pdftoppm: &Path,
    input: &Path,
    opts: &OcrOptions,
    progress: &mut P,
    cancel: &dyn Fn() -> bool,
) -> Res<OcrOutput> {
    opts.validate()?;
    if cancel() {
        return Ok(interrupted(srv, opts, is_pdf(input), 0, progress));
    }
    let source = match source_manifest(pdftoppm, input, opts, cancel) {
        Ok(source) => source,
        Err(_) if cancel() => return Ok(interrupted(srv, opts, is_pdf(input), 0, progress)),
        Err(error) => return Err(error),
    };
    execute_document(srv, pdftoppm, input, opts, progress, cancel, source)
}

pub(crate) fn ocr_image_document<S: ImageOcr, P: FnMut(Progress)>(
    srv: &S,
    images: &[PathBuf],
    opts: &OcrOptions,
    progress: &mut P,
    cancel: &dyn Fn() -> bool,
) -> Res<OcrOutput> {
    opts.validate()?;
    if images.is_empty() {
        return Err("ordered image document requires at least one image".into());
    }
    for input in images {
        if !is_image(input) || !input.is_file() {
            return Err(format!(
                "{}: ordered documents accept image files only (no PDFs)",
                input.display()
            )
            .into());
        }
    }
    let mut entries = Vec::with_capacity(images.len());
    for input in images {
        if cancel() {
            return Ok(interrupted(srv, opts, false, images.len(), progress));
        }
        entries.push((input.clone(), image_mime(input)?));
    }
    use sha2::{Digest, Sha256};
    // A length-delimited ordered path sequence identifies the container, not
    // whichever page happens to be first in a particular request window.
    let pages: Vec<_> = images
        .iter()
        .enumerate()
        .map(|(i, path)| {
            Ok(crate::SourcePage {
                source_page: i + 1,
                original_path: path.canonicalize()?,
            })
        })
        .collect::<Res<_>>()?;
    let id = format!(
        "ordered-images:{:x}",
        Sha256::digest(serde_json::to_vec(&pages)?)
    );
    let source = Source {
        pages: (1..=images.len()).collect(),
        password: None,
        pdf: false,
        mime: "image/png", // Each ordered entry supplies its own MIME below.
        images: entries,
        manifest: crate::DocumentSource {
            document_id: id,
            ordered_images: true,
            pages,
        },
    };
    execute_document(
        srv,
        Path::new(""),
        &images[0],
        opts,
        progress,
        cancel,
        source,
    )
}

#[allow(clippy::too_many_arguments)]
fn execute_document<S: ImageOcr, P: FnMut(Progress)>(
    srv: &S,
    pdftoppm: &Path,
    input: &Path,
    opts: &OcrOptions,
    progress: &mut P,
    cancel: &dyn Fn() -> bool,
    source: Source,
) -> Res<OcrOutput> {
    let caps = srv.capabilities();
    let mut plan = plan_document(&source.pages, opts, &caps)?;
    progress(Progress::Plan { plan: plan.clone() });
    let limit = caps
        .max_payload_bytes
        .map_or(opts.max_payload_bytes, |n| n.min(opts.max_payload_bytes));
    let tmp = tempfile::tempdir()?;
    let mut out = OcrOutput {
        execution: Some(opts.execution_metadata(
            caps.clone(),
            srv.document_provenance(),
            source.pdf,
        )),
        expected_pages: source.pages.len(),
        source: Some(source.manifest.clone()),
        ..OcrOutput::default()
    };
    let mut document = LayoutDocument::default();
    let mut next_id = 0;
    let mut index = 0;
    let mut finished_windows = 0;
    while index < plan.windows.len() {
        if cancel() {
            out.stop_reason = Some("cancelled".into());
            break;
        }
        let selected = plan.windows[index].source_pages.clone();
        let mut request = OcrRequest {
            pages: Vec::new(),
            prompt: opts.prompt.clone(),
            generation: opts.generation(plan.windows[index].max_output_tokens),
        };
        let mut images = Vec::new();
        let prepared = (|| -> Res<()> {
            for &number in &selected {
                if cancel() {
                    return Err("cancelled".into());
                }
                // One-page raster units bound disk/lookahead even when actual PNG
                // sizes differ wildly from planning estimates. Never render an
                // unbounded -f..EOF range; check bytes before reading them.
                let page = prepare_page(
                    &source,
                    pdftoppm,
                    input,
                    tmp.path(),
                    number,
                    request.pages.len(),
                    out.expected_pages,
                    opts,
                    limit,
                    plan.effective == ProcessingMode::Pages,
                    progress,
                    cancel,
                )?;
                request.pages.push(page.input);
                images.push(page.image);
                if srv.document_payload_bytes(&request, true)? > limit {
                    let excess = request.pages.pop().unwrap();
                    let image = images.pop().unwrap();
                    if image.starts_with(tmp.path()) {
                        std::fs::remove_file(&image)?;
                        if source.pdf {
                            std::fs::remove_dir(image.parent().unwrap())?;
                        }
                    }
                    if opts.processing_mode == ProcessingMode::Document
                        || request.pages.is_empty()
                        || plan.effective == ProcessingMode::Pages
                    {
                        return Err(format!("{} mode: actual base64/JSON payload for source page {} exceeds {limit} bytes; lower DPI or increase max_payload_bytes{}",
                            opts.processing_mode.as_str(), excess.source_page,
                            if opts.processing_mode == ProcessingMode::Document { "; Document cannot split into independent requests (use Windowed/Auto)" } else { "" }).into());
                    }
                    break;
                }
            }
            Ok(())
        })();
        if let Err(error) = prepared {
            if out.raw_responses.is_empty() && !cancel() {
                return Err(error);
            }
            out.stop_reason = Some(if cancel() {
                "cancelled".into()
            } else {
                error.to_string()
            });
            break;
        }
        if cancel() {
            out.stop_reason = Some("cancelled".into());
            break;
        }
        if request.pages.len() != selected.len() {
            // Re-plan both pieces to keep advertised budgets honest. Provenance
            // changes before dispatch; no page is dropped or overlapped.
            let n = request.pages.len();
            let mut split_opts = opts.clone();
            split_opts.processing_mode = ProcessingMode::Windowed;
            let mut replacements = plan_document(&selected[..n], &split_opts, &caps)?.windows;
            replacements.extend(plan_document(&selected[n..], &split_opts, &caps)?.windows);
            plan.windows.splice(index..=index, replacements);
            plan.effective = ProcessingMode::Windowed;
            plan.reason
                .push_str("; actual encoded payload required smaller independent windows");
            request.generation.max_output_tokens = plan.windows[index].max_output_tokens;
            progress(Progress::Plan { plan: plan.clone() });
        }
        let numbers: Vec<_> = request.pages.iter().map(|p| p.source_page).collect();
        progress(Progress::WindowStarted {
            index,
            total: plan.windows.len(),
            source_pages: numbers.clone(),
        });
        if cancel() {
            out.stop_reason = Some("cancelled".into());
            break;
        }
        let compatibility = plan.effective == ProcessingMode::Pages;
        let mut transcript = Transcript::new(
            &numbers,
            opts.result_format,
            compatibility,
            out.expected_pages,
        );
        transcript.completed_base = out.completed_pages;
        let mut streamed = String::new();
        out.execution
            .as_mut()
            .unwrap()
            .windows
            .push(crate::WindowGeneration {
                window_index: index,
                source_pages: numbers.clone(),
                max_output_tokens: request.generation.max_output_tokens,
                parameters: srv.document_generation_parameters(&request)?,
            });
        let response = srv.ocr_document_stream(
            &request,
            &mut |chunk| {
                streamed.push_str(chunk);
                transcript.push(chunk, progress);
                !cancel()
            },
            cancel,
        );
        let mut result = match response {
            Ok(result) => result,
            Err(error) => DocumentOcrResult {
                text: streamed.clone(),
                stop_reason: Some(error.to_string()),
                ..Default::default()
            },
        };
        if cancel() {
            result.complete = false;
            result.stop_reason = Some("cancelled".into());
        }
        // Non-streaming adapters need provisional routing too. Never replace
        // the exact final response with the provisional transcript.
        if streamed.is_empty() && !result.text.is_empty() {
            transcript.push(&result.text, progress);
        }
        transcript.finish(progress);
        let streamed_completed = transcript.completed;
        let assessment = assess(&result, numbers.len(), compatibility);
        if result.finish_reason.as_deref() == Some("length")
            || result.stop_reason.as_deref() == Some("length")
        {
            progress(Progress::Truncated {
                page: numbers[assessment.completed.min(numbers.len() - 1)],
            });
        }
        let window_ok = assessment.reason.is_none();
        let reason = assessment.reason.clone();
        out.raw_responses.push(RequestRecord {
            window_index: index,
            source_pages: numbers.clone(),
            raw: result.text.clone(),
            finish_reason: result.finish_reason.clone(),
            usage: result.usage,
            complete: result.complete && window_ok,
            stop_reason: reason.clone().or(result.stop_reason.clone()),
        });
        if let Err(error) = append_window(
            &mut document,
            &mut next_id,
            &mut out,
            &request.pages,
            &images,
            &result.text,
            &assessment,
            compatibility,
            opts.result_format,
        ) {
            let reason = error.to_string();
            let record = out.raw_responses.last_mut().unwrap();
            record.complete = false;
            record.stop_reason = Some(reason.clone());
            out.stop_reason = Some(reason);
            break;
        }
        let previous_completed = out.completed_pages;
        for (page_index, &number) in numbers.iter().take(assessment.completed).enumerate() {
            out.completed_pages += 1;
            // Closed pages were checkpointed at the next PAGE while streaming;
            // only the naturally finished final page needs a terminal event.
            if page_index >= streamed_completed {
                progress(Progress::PageCompleted {
                    source_page: number,
                    completed: previous_completed + page_index + 1,
                    total: out.expected_pages,
                });
            }
        }
        if window_ok {
            finished_windows += 1;
            progress(Progress::WindowCompleted {
                index,
                completed: finished_windows,
                total: plan.windows.len(),
            });
        }
        // PDF export consumes rasters after the unified physical document has
        // been assembled. Artifact saving likewise needs stable resources.
        if source.pdf && !opts.save_layout_pdf && !opts.save_document && !opts.keep_images {
            for image in &images {
                // Cleanup failure must not discard completed/raw OCR results.
                if let Err(error) = std::fs::remove_file(image)
                    .and_then(|()| std::fs::remove_dir(image.parent().unwrap()))
                {
                    document
                        .diagnostics
                        .push(diagnostic("raster_cleanup_failed", error.to_string()));
                }
            }
        }
        if let Some(reason) = reason {
            out.stop_reason = Some(reason);
            // Legacy Pages adapters historically returned all page texts without
            // finish metadata. Preserve those files/results, but never turn an
            // unknown finish into a completed physical page or document success.
            if !(compatibility
                && result.stop_reason.as_deref() == Some("legacy_finish_unknown")
                && result.finish_reason.is_none()
                && assessment.mapped == 1)
            {
                break;
            }
        }
        index += 1;
    }
    out.plan = Some(plan.clone());
    if cancel() {
        out.stop_reason = Some("cancelled".into());
    }
    if out.stop_reason.is_none() && out.completed_pages != out.expected_pages {
        out.stop_reason = Some("source_page_count_mismatch".into());
    }
    out.combined = if opts.result_format == ResultFormat::Raw {
        out.raw_responses.iter().map(|r| r.raw.as_str()).collect()
    } else if plan.effective == ProcessingMode::Pages {
        legacy_combined(&out.pages, opts.result_format)
    } else {
        layout::format_logical_document(&document, opts.result_format)?.text
    };
    if opts.save_layout_pdf && !cancel() && !document.pages.is_empty() {
        match crate::pdf_export::render_pdf(&document, cancel, &mut |completed, total| {
            progress(Progress::PdfRendering { completed, total });
        }) {
            Ok((bytes, diagnostics)) => {
                out.layout_pdf = Some(bytes);
                out.pdf_diagnostics = diagnostics;
            }
            Err(error) => out
                .pdf_diagnostics
                .push(diagnostic("pdf_export_failed", error.to_string())),
        }
    }
    if cancel() {
        out.stop_reason = Some("cancelled".into());
    }
    if opts.keep_images || opts.save_document {
        out.kept_images = Some(tmp.keep());
    } else {
        for page in &mut document.pages {
            if page
                .source_image
                .as_ref()
                .is_some_and(|p| p.starts_with(tmp.path()))
            {
                page.source_image = None;
            }
        }
    }
    out.completeness = if out.stop_reason.is_none() {
        Completeness::Complete
    } else if out.completed_pages > 0 {
        Completeness::Incomplete
    } else {
        Completeness::Failed
    };
    if let Some(reason) = &out.stop_reason {
        progress(Progress::Incomplete {
            reason: reason.clone(),
        });
    }
    out.document = Some(document);
    Ok(out)
}

fn interrupted<S: ImageOcr>(
    srv: &S,
    opts: &OcrOptions,
    rasterized: bool,
    expected_pages: usize,
    progress: &mut dyn FnMut(Progress),
) -> OcrOutput {
    let reason = "cancelled";
    progress(Progress::Incomplete {
        reason: reason.into(),
    });
    OcrOutput {
        execution: Some(opts.execution_metadata(
            srv.capabilities(),
            srv.document_provenance(),
            rasterized,
        )),
        expected_pages,
        completeness: Completeness::Failed,
        stop_reason: Some(reason.into()),
        ..Default::default()
    }
}

fn diagnostic(code: &str, message: String) -> LayoutDiagnostic {
    LayoutDiagnostic {
        page: None,
        block: None,
        code: code.into(),
        message,
    }
}

fn source_manifest(
    pdftoppm: &Path,
    input: &Path,
    opts: &OcrOptions,
    cancel: &dyn Fn() -> bool,
) -> Res<Source> {
    if is_pdf(input) {
        // Missing pdfinfo is not a password failure. select_password has the
        // proper bare-command fallback; info() is optional metadata only.
        let password = pdf::select_password(pdftoppm, input, &opts.passwords)?;
        let total = match pdf::total_pages(pdftoppm, input, password.as_deref()) {
            Some(total) => total,
            None => discover_total(
                pdftoppm,
                input,
                password.as_deref(),
                opts.pages.and_then(|(_, last)| last),
                cancel,
            )?,
        };
        let (first, last) = opts.pages.unwrap_or((1, None));
        let last = last.unwrap_or(total).min(total);
        if first > last {
            return Err("pdftoppm produced no pages (selection is past EOF)".into());
        }
        Ok(Source {
            pages: (first..=last).map(|n| n as usize).collect(),
            password,
            pdf: true,
            mime: "image/png",
            images: Vec::new(),
            manifest: input_manifest(input, (first..=last).map(|n| n as usize))?,
        })
    } else if is_image(input) {
        let mime = image_mime(input)?;
        Ok(Source {
            pages: vec![1],
            password: None,
            pdf: false,
            mime,
            images: Vec::new(),
            manifest: input_manifest(input, [1])?,
        })
    } else {
        Err(format!(
            "{}: not a PDF or a recognized image ({})",
            input.display(),
            crate::inputs::IMAGE_EXTENSIONS.join("/")
        )
        .into())
    }
}

fn input_manifest(
    input: &Path,
    pages: impl IntoIterator<Item = usize>,
) -> Res<crate::DocumentSource> {
    let original_path = input.canonicalize()?;
    Ok(crate::DocumentSource {
        document_id: input.to_string_lossy().into_owned(),
        ordered_images: false,
        pages: pages
            .into_iter()
            .map(|source_page| crate::SourcePage {
                source_page,
                original_path: original_path.clone(),
            })
            .collect(),
    })
}

fn image_mime(input: &Path) -> Res<&'static str> {
    // Sniff only the header: never allocate an unbounded image before the
    // executor has checked its actual encoded-byte budget.
    use std::io::Read;
    let mut header = [0; 32];
    let len = std::fs::File::open(input)?.read(&mut header)?;
    let mime = sniff_image_mime(&header[..len]).ok_or_else(|| {
        format!(
            "{}: not a recognized image (no PNG/JPEG/TIFF/WEBP/BMP magic bytes found)",
            input.display()
        )
    })?;
    let ext = input
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let expected = match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "tif" | "tiff" => "image/tiff",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        _ => "",
    };
    if mime != expected {
        return Err(format!("{}: file extension \".{ext}\" does not match its content (sniffed as {mime}); refusing to guess", input.display()).into());
    }
    Ok(mime)
}

/// No pdfinfo: discover EOF with logarithmically many one-pixel probes. Only
/// Poppler's explicit past-EOF error is a negative probe; corrupt/password/I/O
/// failures propagate. No full-size rasters or speculative source pages survive.
fn discover_total(
    pdftoppm: &Path,
    input: &Path,
    password: Option<&str>,
    upper: Option<u32>,
    cancel: &dyn Fn() -> bool,
) -> Res<u32> {
    use std::io::{Read, Seek, SeekFrom};
    let tmp = tempfile::tempdir()?;
    let probe = |number: u32| -> Res<bool> {
        if cancel() {
            return Err("cancelled".into());
        }
        let mut cmd = crate::process::command(pdftoppm);
        cmd.env("LC_ALL", "C").args([
            "-png",
            "-scale-to",
            "1",
            "-f",
            &number.to_string(),
            "-l",
            &number.to_string(),
        ]);
        if let Some(password) = password {
            cmd.arg("-upw").arg(password);
        }
        let path = if input.to_string_lossy().starts_with('-') {
            Path::new(".").join(input)
        } else {
            input.to_path_buf()
        };
        // A probe can still stall on filesystem/renderer work despite its tiny
        // output size. Reap it on cancellation instead of blocking in output().
        // A file avoids a full stderr pipe stalling the child while we poll it;
        // diagnostics loaded into memory are capped independently of its output.
        let mut stderr_file = tempfile::tempfile()?;
        let mut child = cmd
            .arg(path)
            .arg(tmp.path().join("probe"))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(stderr_file.try_clone()?)
            .spawn()?;
        loop {
            if cancel() {
                let _ = child.kill();
                let _ = child.wait();
                return Err("cancelled".into());
            }
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) => std::thread::sleep(std::time::Duration::from_millis(10)),
                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(error.into());
                }
            }
        }
        let status = child.wait()?;
        stderr_file.seek(SeekFrom::Start(0))?;
        let mut stderr_bytes = Vec::new();
        stderr_file.take(64 * 1024).read_to_end(&mut stderr_bytes)?;
        let files = pdf::collect_pages(tmp.path());
        let found = files
            .iter()
            .any(|p| pdf::trailing_number(p) == Some(number as u64));
        for file in files {
            std::fs::remove_file(file)?;
        }
        if status.success() && found {
            return Ok(true);
        }
        let stderr = String::from_utf8_lossy(&stderr_bytes);
        if stderr.contains("Wrong page range given")
            && stderr.contains("first page")
            && stderr.contains("last page")
        {
            return Ok(false);
        }
        Err(format!(
            "pdftoppm page-count probe failed ({}): {}",
            status,
            stderr.trim()
        )
        .into())
    };
    // A finite selection needs proof of its own end, not the total length of
    // unrelated pages after it. A successful endpoint probe is sufficient.
    if let Some(last) = upper {
        if probe(last)? {
            return Ok(last);
        }
    }
    if !probe(1)? {
        return Err("pdftoppm produced no pages".into());
    }
    let mut low = 1u32;
    let mut high = upper.unwrap_or(2);
    if upper.is_none() {
        while probe(high)? {
            low = high;
            high = high
                .checked_mul(2)
                .ok_or("PDF page count exceeds supported range")?;
        }
    }
    while high - low > 1 {
        let middle = low + (high - low) / 2;
        if probe(middle)? {
            low = middle;
        } else {
            high = middle;
        }
    }
    Ok(low)
}

#[allow(clippy::too_many_arguments)]
fn prepare_page(
    source: &Source,
    pdftoppm: &Path,
    input: &Path,
    tmp: &Path,
    number: usize,
    request_index: usize,
    total: usize,
    opts: &OcrOptions,
    limit: usize,
    compatibility: bool,
    progress: &mut dyn FnMut(Progress),
    cancel: &dyn Fn() -> bool,
) -> Res<PreparedPage> {
    if cancel() {
        return Err("cancelled".into());
    }
    let (input, mime) = source
        .images
        .get(number - 1)
        .map_or((input, source.mime), |(path, mime)| (path.as_path(), *mime));
    let image = if source.pdf {
        // Isolated output directories prevent stale rasters from silently filling
        // a hole or clamping a request to EOF and changing the source identity.
        let dir = tmp.join(format!("source-{number}"));
        std::fs::create_dir_all(&dir)?;
        let n = u32::try_from(number)?;
        let files = pdf::rasterize_range_controlled(
            pdftoppm,
            input,
            &dir,
            opts.dpi,
            Some((n, Some(n))),
            None,
            source.password.as_deref(),
            cancel,
            Some(u64::try_from(limit)?),
        )?;
        if files.len() != 1 || pdf::trailing_number(&files[0]) != Some(number as u64) {
            return Err(format!(
                "source page {number}: rasterizer returned an unexpected page manifest"
            )
            .into());
        }
        files.into_iter().next().unwrap()
    } else if opts.keep_images || opts.save_document {
        let dest = tmp.join(format!(
            "source-{number}.{}",
            input
                .extension()
                .and_then(|s| s.to_str())
                .ok_or("input has no extension")?
        ));
        // Check before copying as well as before base64 encoding.
        check_image_bytes(input, limit)?;
        copy_image_bounded(input, &dest, limit, cancel)?;
        dest
    } else {
        input.to_path_buf()
    };
    progress(Progress::Rasterizing {
        page: number,
        total: Some(total),
    });
    if cancel() {
        return Err("cancelled".into());
    }
    check_image_bytes(&image, limit)?;
    let (width, height) = match image_dimensions(&image, mime) {
        Ok(dimensions) => dimensions,
        // Preserve the historical sniff-only single-image Pages adapter. Zero
        // means unknown geometry, never a fabricated physical measurement.
        Err(_) if !source.pdf && source.images.is_empty() && compatibility => (0, 0),
        Err(error) => return Err(error),
    };
    let dpi = if source.pdf { opts.dpi } else { 96 } as f32;
    let bytes = read_image_bounded(&image, limit, cancel)?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    Ok(PreparedPage {
        input: PageInput {
            source_document: source.manifest.document_id.clone(),
            source_page: number,
            request_index,
            data_uri: format!("data:{mime};base64,{b64}"),
            width,
            height,
            width_pt: width as f32 * 72.0 / dpi,
            height_pt: height as f32 * 72.0 / dpi,
        },
        image,
    })
}

/// Bound both disk copying and heap reads even if an input grows after stat.
fn transfer_image(
    input: &Path,
    limit: usize,
    cancel: &dyn Fn() -> bool,
    mut sink: impl std::io::Write,
) -> Res<()> {
    use std::io::Read;
    check_image_bytes(input, limit)?;
    let mut file = std::fs::File::open(input)?;
    let maximum = (limit / 4)
        .checked_mul(3)
        .ok_or("image byte limit overflow")?;
    let mut total = 0usize;
    let mut buffer = [0; 32 * 1024];
    loop {
        if cancel() {
            return Err("cancelled".into());
        }
        let n = file.read(&mut buffer)?;
        if n == 0 {
            return Ok(());
        }
        total = total.checked_add(n).ok_or("image byte size overflow")?;
        if total > maximum {
            return Err("source image exceeds actual payload byte budget".into());
        }
        sink.write_all(&buffer[..n])?;
    }
}

fn read_image_bounded(input: &Path, limit: usize, cancel: &dyn Fn() -> bool) -> Res<Vec<u8>> {
    let mut bytes = Vec::new();
    transfer_image(input, limit, cancel, &mut bytes)?;
    Ok(bytes)
}

fn copy_image_bounded(
    input: &Path,
    dest: &Path,
    limit: usize,
    cancel: &dyn Fn() -> bool,
) -> Res<()> {
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dest)?;
    transfer_image(input, limit, cancel, file)
}

/// The image crate is built with PNG/JPEG codecs only, while image input also
/// accepts TIFF/WebP/BMP. Read their bounded geometry headers without decoding a
/// full raster or requiring additional codecs. A TIFF is one input page (IFD 0).
fn image_dimensions(path: &Path, mime: &str) -> Res<(u32, u32)> {
    use std::io::{Read, Seek, SeekFrom};
    if !matches!(mime, "image/tiff" | "image/webp" | "image/bmp") {
        return Ok(image::image_dimensions(path)?);
    }
    let mut file = std::fs::File::open(path)?;
    let u16_at = |bytes: &[u8], little: bool| -> u16 {
        let array = [bytes[0], bytes[1]];
        if little {
            u16::from_le_bytes(array)
        } else {
            u16::from_be_bytes(array)
        }
    };
    let u32_at = |bytes: &[u8], little: bool| -> u32 {
        let array = [bytes[0], bytes[1], bytes[2], bytes[3]];
        if little {
            u32::from_le_bytes(array)
        } else {
            u32::from_be_bytes(array)
        }
    };
    let dimensions = match mime {
        "image/bmp" => {
            let mut header = [0; 26];
            file.read_exact(&mut header)?;
            let dib = u32_at(&header[14..18], true);
            if &header[..2] != b"BM" {
                return Err("invalid BMP header".into());
            }
            if dib == 12 {
                (
                    u16_at(&header[18..20], true) as u32,
                    u16_at(&header[20..22], true) as u32,
                )
            } else if dib >= 40 {
                let width = u32_at(&header[18..22], true) as i32;
                let height = u32_at(&header[22..26], true) as i32;
                if width <= 0 || height == i32::MIN {
                    return Err("invalid BMP dimensions".into());
                }
                (width as u32, height.unsigned_abs())
            } else {
                return Err("unsupported BMP geometry header".into());
            }
        }
        "image/webp" => {
            let mut header = [0; 12];
            file.read_exact(&mut header)?;
            if &header[..4] != b"RIFF" || &header[8..] != b"WEBP" {
                return Err("invalid WebP header".into());
            }
            let length = file.metadata()?.len();
            loop {
                let mut chunk = [0; 8];
                file.read_exact(&mut chunk)?;
                let size = u32_at(&chunk[4..], true) as u64;
                let start = file.stream_position()?;
                let next = start
                    .checked_add(size)
                    .and_then(|n| n.checked_add(size % 2))
                    .ok_or("WebP chunk offset overflow")?;
                if next > length {
                    return Err("truncated WebP chunk".into());
                }
                if &chunk[..4] == b"VP8X" && size >= 10 {
                    let mut data = [0; 10];
                    file.read_exact(&mut data)?;
                    let w = u32::from_le_bytes([data[4], data[5], data[6], 0]) + 1;
                    let h = u32::from_le_bytes([data[7], data[8], data[9], 0]) + 1;
                    break (w, h);
                } else if &chunk[..4] == b"VP8L" && size >= 5 {
                    let mut data = [0; 5];
                    file.read_exact(&mut data)?;
                    if data[0] != 0x2f {
                        return Err("invalid lossless WebP header".into());
                    }
                    let bits = u32_at(&data[1..], true);
                    break ((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1);
                } else if &chunk[..4] == b"VP8 " && size >= 10 {
                    let mut data = [0; 10];
                    file.read_exact(&mut data)?;
                    if data[3..6] != [0x9d, 0x01, 0x2a] {
                        return Err("invalid WebP frame header".into());
                    }
                    break (
                        (u16_at(&data[6..8], true) & 0x3fff) as u32,
                        (u16_at(&data[8..10], true) & 0x3fff) as u32,
                    );
                }
                file.seek(SeekFrom::Start(next))?;
            }
        }
        "image/tiff" => {
            let mut header = [0; 8];
            file.read_exact(&mut header)?;
            let little = &header[..2] == b"II";
            if (!little && &header[..2] != b"MM") || u16_at(&header[2..4], little) != 42 {
                return Err("invalid TIFF header".into());
            }
            let offset = u32_at(&header[4..], little) as u64;
            if offset < 8 || offset >= file.metadata()?.len() {
                return Err("invalid TIFF directory offset".into());
            }
            file.seek(SeekFrom::Start(offset))?;
            let mut count = [0; 2];
            file.read_exact(&mut count)?;
            let (mut width, mut height) = (None, None);
            for _ in 0..u16_at(&count, little) {
                let mut entry = [0; 12];
                file.read_exact(&mut entry)?;
                let tag = u16_at(&entry[..2], little);
                if !matches!(tag, 256 | 257) || u32_at(&entry[4..8], little) != 1 {
                    continue;
                }
                let value = match u16_at(&entry[2..4], little) {
                    3 => u16_at(&entry[8..10], little) as u32,
                    4 => u32_at(&entry[8..12], little),
                    _ => return Err("unsupported TIFF dimension type".into()),
                };
                if tag == 256 {
                    width = Some(value);
                } else {
                    height = Some(value);
                }
                if width.is_some() && height.is_some() {
                    break;
                }
            }
            (
                width.ok_or("TIFF width missing")?,
                height.ok_or("TIFF height missing")?,
            )
        }
        _ => unreachable!(),
    };
    if dimensions.0 == 0 || dimensions.1 == 0 {
        return Err("image dimensions must be positive".into());
    }
    Ok(dimensions)
}

fn check_image_bytes(image: &Path, limit: usize) -> Res<()> {
    let len = usize::try_from(std::fs::metadata(image)?.len())?;
    let encoded = len
        .checked_add(2)
        .and_then(|n| (n / 3).checked_mul(4))
        .ok_or("image payload byte size overflow")?;
    if encoded > limit {
        return Err(format!("source image {}: actual base64 payload exceeds {limit} bytes; lower DPI or increase max_payload_bytes", image.display()).into());
    }
    Ok(())
}

struct Assessment {
    completed: usize,
    mapped: usize,
    reason: Option<String>,
}
fn assess(result: &DocumentOcrResult, expected: usize, compatibility: bool) -> Assessment {
    let markers = result.text.matches(PAGE).count();
    let prefix_ok = result
        .text
        .split(PAGE)
        .next()
        .unwrap_or("")
        .trim()
        .is_empty();
    let legacy_finish = compatibility
        && result.finish_reason.is_none()
        && result.stop_reason.as_deref() == Some("legacy_finish_unknown");
    let natural = result.complete
        && result.finish_reason.as_deref() == Some("stop")
        && result.stop_reason.is_none();
    let legacy_page = compatibility
        && expected == 1
        && ((markers == 0 && (!result.text.is_empty() || natural || legacy_finish))
            || (markers == 1 && prefix_ok));
    // On a natural stop, mismatches are ambiguous: never shift later content
    // onto a missing page. On transport failure, a terminated prefix is a valid
    // checkpoint, but the final open page is still provisional.
    let matched = markers == expected && prefix_ok;
    let prefix = !natural && !legacy_finish && prefix_ok && markers > 0 && markers <= expected;
    let mapped = if matched || legacy_page {
        expected
    } else if prefix {
        markers
    } else {
        0
    };
    let completed = if mapped == 0 {
        0
    } else if natural {
        expected
    } else {
        markers.saturating_sub(1).min(expected)
    };
    let marker_reason = if mapped == 0 {
        Some(format!(
            "page_marker_mismatch: expected {expected} <PAGE> markers, received {markers}{}",
            if prefix_ok {
                ""
            } else {
                "; unmarked content precedes first page"
            }
        ))
    } else {
        None
    };
    let reason = if !natural {
        Some(
            result
                .stop_reason
                .clone()
                .or_else(|| result.finish_reason.clone())
                .unwrap_or_else(|| "missing_finish_reason".into()),
        )
    } else {
        marker_reason
    };
    Assessment {
        mapped,
        completed,
        reason,
    }
}

#[allow(clippy::too_many_arguments)]
fn append_window(
    document: &mut LayoutDocument,
    next_id: &mut usize,
    out: &mut OcrOutput,
    inputs: &[PageInput],
    images: &[PathBuf],
    raw: &str,
    assessment: &Assessment,
    compatibility: bool,
    format: ResultFormat,
) -> Res<()> {
    if assessment.mapped == 0 {
        document.diagnostics.push(diagnostic(
            "page_marker_mismatch",
            assessment.reason.clone().unwrap_or_default(),
        ));
        return Ok(());
    }
    // Exactly one parse for the entire joint context, BEFORE geometry assignment.
    let mut parsed = layout::parse_layout(raw, inputs[0].width_pt, inputs[0].height_pt);
    if parsed.pages.len() != assessment.mapped {
        // Do not discard the exact response if a damaged/variant structural tag
        // makes the loss-tolerant parser disagree with the protocol scanner.
        document.diagnostics.push(diagnostic(
            "ambiguous_layout_mapping",
            "Layout parser disagrees with the validated source-page mapping".into(),
        ));
        return Err("layout parser disagrees with the validated source-page mapping".into());
    }
    let retained_ids: HashSet<_> = parsed
        .pages
        .iter()
        .take(assessment.completed)
        .flat_map(|p| p.blocks.iter().map(|b| b.id))
        .collect();
    let offset = *next_id;
    let number_map: HashMap<_, _> = inputs
        .iter()
        .enumerate()
        .map(|(i, p)| (i + 1, p.source_page))
        .collect();
    for d in &mut parsed.diagnostics {
        d.page = d.page.and_then(|p| number_map.get(&p).copied());
        d.block = d
            .block
            .and_then(|id| retained_ids.contains(&id).then_some(id + offset));
    }
    document.diagnostics.extend(parsed.diagnostics);
    for (i, mut page) in parsed.pages.into_iter().enumerate() {
        let input = &inputs[i];
        page.number = input.source_page;
        page.width_pt = input.width_pt;
        page.height_pt = input.height_pt;
        page.source_image = Some(images[i].clone());
        let page_raw = if compatibility {
            raw.to_string()
        } else {
            page.raw.clone()
        };
        out.raw_pages.push((input.source_page, page_raw.clone()));
        // Keep provisional page text for legacy per-page output, but only
        // completed pages enter the canonical physical/logical document.
        out.pages.push((
            input.source_page,
            if format == ResultFormat::Raw {
                page_raw
            } else {
                format_result(&page_raw, format).trim().to_string()
            },
        ));
        if i >= assessment.completed {
            continue;
        }
        for block in &mut page.blocks {
            block.id = block
                .id
                .checked_add(offset)
                .ok_or("layout block ID overflow")?;
            block.continuation_of = block
                .continuation_of
                .filter(|id| retained_ids.contains(id))
                .map(|id| id + offset);
            *next_id = (*next_id).max(block.id.checked_add(1).ok_or("layout block ID overflow")?);
        }
        document.pages.push(page);
    }
    Ok(())
}

fn legacy_combined(pages: &[(usize, String)], format: ResultFormat) -> String {
    let mut text = String::new();
    for (i, (number, body)) in pages.iter().enumerate() {
        match format {
            ResultFormat::Markdown => push_page(&mut text, number - 1, body),
            ResultFormat::Text => {
                if i > 0 {
                    text.push('\x0c');
                }
                text.push_str(body);
            }
            ResultFormat::Raw => text.push_str(body),
        }
    }
    if format == ResultFormat::Markdown {
        text.trim_start().to_string()
    } else {
        text
    }
}

/// Marker scanner runs before the annotation stripper. Only a possible split
/// marker suffix is buffered. Blank pages advance the source index even without
/// text. Provisional text is deliberately separate from final logical Markdown.
struct Transcript<'a> {
    numbers: &'a [usize],
    pending: String,
    prefix: String,
    current: Option<usize>,
    stripper: AnnotationStripper,
    format: ResultFormat,
    compatibility: bool,
    total: usize,
    /// Boundary-observed checkpoints, reconciled against the final marker count
    /// before assigning any canonical physical geometry. A later cardinality
    /// mismatch invalidates this window and is explicitly reported Incomplete.
    completed: usize,
    completed_base: usize,
    valid_prefix: bool,
}
impl<'a> Transcript<'a> {
    fn new(numbers: &'a [usize], format: ResultFormat, compatibility: bool, total: usize) -> Self {
        Self {
            numbers,
            pending: String::new(),
            prefix: String::new(),
            current: None,
            stripper: AnnotationStripper::with_plain_text(format == ResultFormat::Text),
            format,
            compatibility,
            total,
            completed: 0,
            completed_base: 0,
            valid_prefix: true,
        }
    }
    fn push(&mut self, chunk: &str, progress: &mut dyn FnMut(Progress)) {
        self.pending.push_str(chunk);
        while let Some(at) = self.pending.find(PAGE) {
            let before = self.pending[..at].to_string();
            self.emit(&before, progress);
            self.flush(progress);
            self.pending.drain(..at + PAGE.len());
            let index = self.current.map_or(0, |i| i + 1);
            self.valid_prefix &= self.prefix.trim().is_empty();
            if self.valid_prefix && index > 0 && index < self.numbers.len() {
                self.completed = index;
                progress(Progress::PageCompleted {
                    source_page: self.numbers[index - 1],
                    completed: self.completed_base + index,
                    total: self.total,
                });
            }
            self.current = Some(index);
            self.stripper = AnnotationStripper::with_plain_text(self.format == ResultFormat::Text);
            if let Some(&number) = self.numbers.get(index) {
                progress(Progress::Page {
                    page: number,
                    total: self.total,
                });
                if self.compatibility && self.format == ResultFormat::Raw {
                    let mut prefix = std::mem::take(&mut self.prefix);
                    prefix.push_str(PAGE);
                    progress(Progress::PartialText {
                        page: number,
                        chunk: prefix,
                    });
                }
            }
        }
        let keep = (1..PAGE.len())
            .rev()
            .find(|&n| self.pending.ends_with(&PAGE[..n]))
            .unwrap_or(0);
        let ready = self.pending.len() - keep;
        let text: String = self.pending.drain(..ready).collect();
        self.emit(&text, progress);
    }
    fn emit(&mut self, text: &str, progress: &mut dyn FnMut(Progress)) {
        let Some(index) = self.current else {
            self.prefix.push_str(text);
            // Generic/legacy Pages responses may have no structural markers.
            // Start their live transcript as soon as it is recognizably text,
            // instead of holding a whole page until the response terminates.
            if self.compatibility && !self.prefix.trim().is_empty() {
                self.valid_prefix = false;
                self.current = Some(0);
                progress(Progress::Page {
                    page: self.numbers[0],
                    total: self.total,
                });
                let prefix = std::mem::take(&mut self.prefix);
                self.emit(&prefix, progress);
            }
            return;
        };
        let Some(&number) = self.numbers.get(index) else {
            return;
        };
        let chunk = if self.format == ResultFormat::Raw {
            text.to_string()
        } else {
            self.stripper.push(text)
        };
        if !chunk.is_empty() {
            progress(Progress::PartialText {
                page: number,
                chunk,
            });
        }
    }
    fn flush(&mut self, progress: &mut dyn FnMut(Progress)) {
        if self.format != ResultFormat::Raw {
            let chunk = self.stripper.finish();
            if let Some(&page) = self.current.and_then(|i| self.numbers.get(i)) {
                if !chunk.is_empty() {
                    progress(Progress::PartialText { page, chunk });
                }
            }
        }
    }
    fn finish(&mut self, progress: &mut dyn FnMut(Progress)) {
        let tail = std::mem::take(&mut self.pending);
        self.emit(&tail, progress);
        if self.current.is_none() && self.compatibility {
            self.current = Some(0);
            progress(Progress::Page {
                page: self.numbers[0],
                total: self.total,
            });
            let text = std::mem::take(&mut self.prefix);
            self.emit(&text, progress);
        }
        self.flush(progress);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::{BackendCapabilities, OcrResult, ProtocolProfile};
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;

    #[derive(Clone, Copy)]
    enum Ending {
        Stop,
        Length,
        Unknown,
        Network,
    }

    struct Stub {
        caps: BackendCapabilities,
        requests: RefCell<Vec<OcrRequest>>,
        replies: RefCell<VecDeque<(Vec<String>, Ending)>>,
        payload_extra: usize,
    }
    impl Stub {
        fn new() -> Self {
            Self {
                caps: BackendCapabilities {
                    verified: true,
                    ..ProtocolProfile::PinnedLlama.capabilities()
                },
                requests: RefCell::new(Vec::new()),
                replies: RefCell::new(VecDeque::new()),
                payload_extra: 0,
            }
        }
        fn reply(self, chunks: &[&str], ending: Ending) -> Self {
            self.replies
                .borrow_mut()
                .push_back((chunks.iter().map(|s| s.to_string()).collect(), ending));
            self
        }
    }
    impl ImageOcr for Stub {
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
            panic!("joint orchestration must call ocr_document_stream")
        }
        fn capabilities(&self) -> BackendCapabilities {
            self.caps.clone()
        }
        fn document_payload_bytes(&self, request: &OcrRequest, streaming: bool) -> Res<usize> {
            assert!(streaming);
            Ok(serde_json::to_vec(request)?.len() + 64 * 1024 + self.payload_extra)
        }
        fn ocr_document_stream(
            &self,
            request: &OcrRequest,
            token: &mut dyn FnMut(&str) -> bool,
            cancel: &dyn Fn() -> bool,
        ) -> Res<DocumentOcrResult> {
            self.requests.borrow_mut().push(request.clone());
            let (chunks, ending) = self.replies.borrow_mut().pop_front().unwrap_or_else(|| {
                (
                    vec![request
                        .pages
                        .iter()
                        .map(|p| {
                            format!("<PAGE><BLOCK>text[0,0,900,900]<FORK>page {}", p.source_page)
                        })
                        .collect()],
                    Ending::Stop,
                )
            });
            let mut text = String::new();
            for chunk in chunks {
                if cancel() {
                    break;
                }
                text.push_str(&chunk);
                if !token(&chunk) {
                    return Ok(DocumentOcrResult {
                        text,
                        stop_reason: Some("cancelled".into()),
                        ..Default::default()
                    });
                }
            }
            match ending {
                Ending::Stop => Ok(DocumentOcrResult {
                    text,
                    complete: true,
                    finish_reason: Some("stop".into()),
                    usage: Some(serde_json::json!({"completion_tokens":42})),
                    ..Default::default()
                }),
                Ending::Length => Ok(DocumentOcrResult {
                    text,
                    finish_reason: Some("length".into()),
                    stop_reason: Some("length".into()),
                    ..Default::default()
                }),
                Ending::Unknown => Ok(DocumentOcrResult {
                    text,
                    stop_reason: Some("legacy_finish_unknown".into()),
                    ..Default::default()
                }),
                Ending::Network => Err("connection reset".into()),
            }
        }
    }

    fn options(mode: ProcessingMode) -> OcrOptions {
        OcrOptions {
            processing_mode: mode,
            max_tokens: 1000,
            image_max_tokens: Some(273),
            ..Default::default()
        }
    }

    fn image_input(root: &Path) -> PathBuf {
        let path = root.join("scan.png");
        image::RgbImage::from_pixel(320, 200, image::Rgb([255, 255, 255]))
            .save(&path)
            .unwrap();
        path
    }

    #[test]
    fn ordered_images_share_container_identity_preserve_wire_order_blank_pages_and_resources() {
        let root = tempfile::tempdir().unwrap();
        let a_dir = root.path().join("a");
        let b_dir = root.path().join("b");
        std::fs::create_dir(&a_dir).unwrap();
        std::fs::create_dir(&b_dir).unwrap();
        let a = image_input(&a_dir);
        let b = image_input(&b_dir);
        image::RgbImage::from_pixel(160, 80, image::Rgb([30, 20, 10]))
            .save(&b)
            .unwrap();
        let originals = [&b, &a].map(|path| std::fs::read(path).unwrap());
        let stub = Stub::new().reply(&["<PAGE>first<PAGE>"], Ending::Stop);
        let out = crate::ocr_image_document(
            &stub,
            &[b.clone(), a.clone()],
            &OcrOptions {
                save_document: true,
                dpi: 300,
                pages: Some((8, Some(9))),
                ..options(ProcessingMode::Document)
            },
            &mut |_| {},
            &|| false,
        )
        .unwrap();
        assert_eq!(out.completeness, Completeness::Complete);
        assert_eq!((out.expected_pages, out.completed_pages), (2, 2));
        assert_eq!(out.pages, [(1, "first".into()), (2, "".into())]);
        let requests = stub.requests.borrow();
        assert_eq!(requests.len(), 1);
        let request = &requests[0];
        let source = out.source.as_ref().unwrap();
        assert!(source.ordered_images);
        assert_eq!(
            source
                .pages
                .iter()
                .map(|p| p.original_path.clone())
                .collect::<Vec<_>>(),
            [b.canonicalize().unwrap(), a.canonicalize().unwrap()]
        );
        for (i, page) in request.pages.iter().enumerate() {
            assert_eq!(page.source_page, i + 1);
            assert_eq!(page.request_index, i);
            assert_eq!(page.source_document, source.document_id);
            let encoded = page.data_uri.split_once(',').unwrap().1;
            assert_eq!(
                base64::engine::general_purpose::STANDARD
                    .decode(encoded)
                    .unwrap(),
                originals[i]
            );
        }
        assert_eq!(
            (request.pages[0].width_pt, request.pages[0].height_pt),
            (120.0, 60.0)
        );
        assert_eq!(
            (request.pages[1].width_pt, request.pages[1].height_pt),
            (240.0, 150.0)
        );
        let document = out.document.as_ref().unwrap();
        assert_eq!(document.pages.len(), 2);
        assert!(document.pages[1].blocks.is_empty());
        let resources: Vec<_> = document
            .pages
            .iter()
            .map(|p| p.source_image.as_ref().unwrap())
            .collect();
        assert_ne!(
            resources[0], resources[1],
            "identical basenames must not overwrite resources"
        );
        for (i, path) in resources.iter().enumerate() {
            assert_eq!(std::fs::read(path).unwrap(), originals[i]);
        }
        crate::write_document_artifacts(root.path(), "ordered", &out).unwrap();
        let bundle = root.path().join("ordered.document");
        let manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(bundle.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(manifest["source"]["document_id"], source.document_id);
        let execution = &manifest["execution"];
        assert_eq!(execution["configured_dpi"], 300);
        assert!(
            execution["rasterization_dpi"].is_null(),
            "images are not rasterized"
        );
        assert_eq!(execution["prompt"], request.prompt);
        assert_eq!(execution["max_tokens_per_page"], 1000);
        assert_eq!(
            execution["windows"][0]["max_output_tokens"],
            request.generation.max_output_tokens
        );
        assert_eq!(
            execution["windows"][0]["source_pages"],
            serde_json::json!([1, 2])
        );
        assert_eq!(
            execution["backend"]["kind"], "unknown",
            "profile alone is not backend identity"
        );
        assert!(
            execution["windows"][0]["parameters"].is_null(),
            "legacy adapter cannot establish its wire settings"
        );
        assert_eq!(
            manifest["source"]["pages"][0]["original_path"],
            serde_json::json!(b.canonicalize().unwrap())
        );
        let saved: LayoutDocument =
            serde_json::from_slice(&std::fs::read(bundle.join("layout.json")).unwrap()).unwrap();
        assert_eq!(saved.pages.len(), 2);
        std::fs::remove_dir_all(out.kept_images.as_ref().unwrap()).unwrap();
        for (i, path) in [&b, &a].iter().enumerate() {
            assert_eq!(
                std::fs::read(path).unwrap(),
                originals[i],
                "original input must survive resource cleanup"
            );
            assert_eq!(
                std::fs::read(bundle.join(saved.pages[i].source_image.as_ref().unwrap())).unwrap(),
                originals[i]
            );
        }
    }

    #[test]
    fn ordered_container_is_explicit_and_auto_still_uses_independent_requests() {
        let root = tempfile::tempdir().unwrap();
        let input = image_input(root.path());
        let mut stub = Stub::new();
        stub.caps.verified = false;
        let out = crate::ocr_image_document(
            &stub,
            &[input.clone(), input.clone()],
            &options(ProcessingMode::Auto),
            &mut |_| {},
            &|| false,
        )
        .unwrap();
        assert_eq!(out.plan.unwrap().effective, ProcessingMode::Pages);
        assert_eq!(out.expected_pages, 2);
        let requests = stub.requests.borrow();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].pages[0].source_page, 1);
        assert_eq!(requests[1].pages[0].source_page, 2);
        assert_eq!(
            requests[0].pages[0].source_document,
            requests[1].pages[0].source_document
        );
        drop(requests);
        for _ in 0..2 {
            let single = crate::ocr_pages(
                &stub,
                Path::new("unused"),
                &input,
                &options(ProcessingMode::Auto),
                &mut |_| {},
                &|| false,
            )
            .unwrap();
            assert_eq!(single.expected_pages, 1);
            assert!(!single.source.unwrap().ordered_images);
        }
        assert!(stub.requests.borrow()[2..]
            .iter()
            .all(|r| r.pages[0].source_page == 1));
    }

    #[test]
    fn ordered_images_reject_empty_pdf_bad_magic_and_budget_overflow_before_dispatch() {
        let root = tempfile::tempdir().unwrap();
        let input = image_input(root.path());
        let pdf = root.path().join("source.pdf");
        std::fs::write(&pdf, b"%PDF").unwrap();
        let bad = root.path().join("bad.png");
        std::fs::write(&bad, b"not an image").unwrap();
        let stub = Stub::new();
        for images in [vec![], vec![pdf], vec![input.clone(), bad]] {
            assert!(crate::ocr_image_document(
                &stub,
                &images,
                &options(ProcessingMode::Document),
                &mut |_| {},
                &|| false
            )
            .is_err());
        }
        let opts = OcrOptions {
            max_output_tokens: Some(1000),
            ..options(ProcessingMode::Document)
        };
        assert!(crate::ocr_image_document(
            &stub,
            &[input.clone(), input.clone()],
            &opts,
            &mut |_| {},
            &|| false
        )
        .is_err());
        std::fs::OpenOptions::new()
            .write(true)
            .open(&input)
            .unwrap()
            .set_len(8 * 1024 * 1024)
            .unwrap();
        let opts = OcrOptions {
            save_document: true,
            max_payload_bytes: 8 * 1024 * 1024,
            ..options(ProcessingMode::Document)
        };
        let error = crate::ocr_image_document(
            &stub,
            std::slice::from_ref(&input),
            &opts,
            &mut |_| {},
            &|| false,
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("actual base64 payload"), "{error}");
        assert_eq!(std::fs::metadata(&input).unwrap().len(), 8 * 1024 * 1024);
        assert!(stub.requests.borrow().is_empty());
    }

    #[test]
    fn ordered_image_cancellation_keeps_completed_checkpoint_and_originals() {
        let root = tempfile::tempdir().unwrap();
        let input = image_input(root.path());
        let before = std::fs::read(&input).unwrap();
        let cancel = Cell::new(false);
        let stub = Stub::new();
        let opts = OcrOptions {
            save_document: true,
            pages_per_request: Some(1),
            ..options(ProcessingMode::Windowed)
        };
        let out = crate::ocr_image_document(
            &stub,
            &[input.clone(), input.clone()],
            &opts,
            &mut |p| {
                if matches!(p, Progress::WindowCompleted { .. }) {
                    cancel.set(true);
                }
            },
            &|| cancel.get(),
        )
        .unwrap();
        assert_eq!(out.completeness, Completeness::Incomplete);
        assert_eq!((out.completed_pages, out.expected_pages), (1, 2));
        assert_eq!(stub.requests.borrow().len(), 1);
        assert_eq!(out.source.as_ref().unwrap().pages.len(), 2);
        assert!(out.document.as_ref().unwrap().pages[0]
            .source_image
            .as_ref()
            .unwrap()
            .is_file());
        std::fs::remove_dir_all(out.kept_images.unwrap()).unwrap();
        assert_eq!(std::fs::read(&input).unwrap(), before);
        let calls = Cell::new(0);
        let destination = root.path().join("copy.png");
        assert!(copy_image_bounded(&input, &destination, 1024 * 1024, &|| {
            calls.set(calls.get() + 1);
            calls.get() > 1
        })
        .is_err());
        assert_eq!(std::fs::read(&input).unwrap(), before);
    }

    #[test]
    fn scanner_routes_split_markers_unicode_multiple_and_blank_pages() {
        let raw = "<PAGE><BLOCK>text[0,0,100,100]<FORK>Привет\n<PAGE><PAGE>last";
        // Every valid UTF-8 split exercises marker/header boundaries too.
        for split in (0..=raw.len()).filter(|&n| raw.is_char_boundary(n)) {
            let mut events = Vec::new();
            let mut stream = Transcript::new(&[5, 6, 7], ResultFormat::Markdown, false, 3);
            stream.push(&raw[..split], &mut |e| events.push(e));
            stream.push(&raw[split..], &mut |e| events.push(e));
            stream.finish(&mut |e| events.push(e));
            let mut by_page: HashMap<usize, String> = HashMap::new();
            let mut started = Vec::new();
            let mut completed = Vec::new();
            for event in events {
                match event {
                    Progress::Page { page, total } => {
                        assert_eq!(total, 3);
                        started.push(page);
                    }
                    Progress::PartialText { page, chunk } => {
                        by_page.entry(page).or_default().push_str(&chunk)
                    }
                    Progress::PageCompleted {
                        source_page,
                        completed: count,
                        total,
                    } => {
                        completed.push((source_page, count, total));
                    }
                    _ => panic!("unexpected scanner event"),
                }
            }
            assert_eq!(started, [5, 6, 7], "split={split}");
            assert_eq!(completed, [(5, 1, 3), (6, 2, 3)], "split={split}");
            assert_eq!(by_page[&5].trim(), "Привет");
            assert!(!by_page.contains_key(&6));
            assert_eq!(by_page[&7], "last");
        }
    }

    #[test]
    fn image_is_page_one_and_default_legacy_adapter_stays_compatible_but_honest() {
        struct Legacy;
        impl ImageOcr for Legacy {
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
                Ok(OcrResult {
                    text: "legacy text".into(),
                    truncated: false,
                })
            }
        }
        let root = tempfile::tempdir().unwrap();
        let input = image_input(root.path());
        let out = crate::ocr_pages(
            &Legacy,
            Path::new("/unused"),
            &input,
            &OcrOptions {
                pages: Some((5, Some(9))),
                ..Default::default()
            },
            &mut |_| {},
            &|| false,
        )
        .unwrap();
        assert_eq!(out.pages, [(1, "legacy text".into())]);
        assert_eq!(out.completed_pages, 0);
        assert_eq!(out.completeness, Completeness::Failed);
        assert_eq!(out.stop_reason.as_deref(), Some("legacy_finish_unknown"));
        assert_eq!(out.plan.unwrap().effective, ProcessingMode::Pages);
        assert!(!out.raw_responses[0].complete);
        assert_eq!(
            out.raw_responses[0].stop_reason.as_deref(),
            Some("legacy_finish_unknown")
        );
        assert!(out.document.unwrap().pages.is_empty());

        let joint = Stub::new().reply(&["<PAGE>not a proven stop"], Ending::Unknown);
        let out = crate::ocr_pages(
            &joint,
            Path::new("/unused"),
            &input,
            &options(ProcessingMode::Document),
            &mut |_| {},
            &|| false,
        )
        .unwrap();
        assert_eq!(out.completeness, Completeness::Failed);
        assert_eq!(out.completed_pages, 0);
        assert_eq!(out.stop_reason.as_deref(), Some("legacy_finish_unknown"));
    }

    #[test]
    fn cancellation_before_any_request_is_a_failed_checkpoint() {
        let root = tempfile::tempdir().unwrap();
        let input = image_input(root.path());
        let stub = Stub::new();
        let out = crate::ocr_pages(
            &stub,
            Path::new("/unused"),
            &input,
            &options(ProcessingMode::Document),
            &mut |_| {},
            &|| true,
        )
        .unwrap();
        assert_eq!(out.completeness, Completeness::Failed);
        assert_eq!(out.stop_reason.as_deref(), Some("cancelled"));
        assert!(stub.requests.borrow().is_empty());
    }

    #[test]
    fn legacy_markerless_transcript_is_live_before_the_final_response() {
        let mut transcript = Transcript::new(&[1], ResultFormat::Markdown, true, 1);
        let mut events = Vec::new();
        transcript.push("first line\n", &mut |e| events.push(e));
        assert!(events.iter().any(
            |e| matches!(e, Progress::PartialText { page: 1, chunk } if chunk == "first line\n")
        ));
        transcript.push("last line", &mut |e| events.push(e));
        transcript.finish(&mut |e| events.push(e));
        let text: String = events
            .into_iter()
            .filter_map(|e| match e {
                Progress::PartialText { chunk, .. } => Some(chunk),
                _ => None,
            })
            .collect();
        assert_eq!(text, "first line\nlast line");
    }

    #[test]
    fn non_png_geometry_headers_are_carried_into_single_page_document_requests() {
        let root = tempfile::tempdir().unwrap();
        let mut bmp = vec![0; 54];
        bmp[..2].copy_from_slice(b"BM");
        bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
        bmp[18..22].copy_from_slice(&320i32.to_le_bytes());
        bmp[22..26].copy_from_slice(&(-200i32).to_le_bytes());
        let mut webp = b"RIFF".to_vec();
        webp.extend(22u32.to_le_bytes());
        webp.extend(b"WEBPVP8X");
        webp.extend(10u32.to_le_bytes());
        webp.extend([0, 0, 0, 0, 63, 1, 0, 199, 0, 0]);
        let mut tiff = b"II\x2a\x00\x08\x00\x00\x00".to_vec();
        tiff.extend(2u16.to_le_bytes());
        for (tag, value) in [(256u16, 320u32), (257u16, 200u32)] {
            tiff.extend(tag.to_le_bytes());
            tiff.extend(4u16.to_le_bytes());
            tiff.extend(1u32.to_le_bytes());
            tiff.extend(value.to_le_bytes());
        }
        for (name, bytes) in [("scan.bmp", bmp), ("scan.webp", webp), ("scan.tiff", tiff)] {
            let input = root.path().join(name);
            std::fs::write(&input, bytes).unwrap();
            let stub = Stub::new();
            let out = crate::ocr_pages(
                &stub,
                Path::new("/unused"),
                &input,
                &options(ProcessingMode::Document),
                &mut |_| {},
                &|| false,
            )
            .unwrap();
            assert_eq!(out.completeness, Completeness::Complete);
            assert_eq!((out.expected_pages, out.completed_pages), (1, 1));
            let request = &stub.requests.borrow()[0];
            assert_eq!(request.pages.len(), 1);
            assert_eq!(
                (request.pages[0].width, request.pages[0].height),
                (320, 200)
            );
            assert_eq!(
                (request.pages[0].width_pt, request.pages[0].height_pt),
                (240.0, 150.0)
            );
            let page = &out.document.as_ref().unwrap().pages[0];
            assert_eq!((page.width_pt, page.height_pt), (240.0, 150.0));
        }
    }

    #[test]
    fn oversized_single_image_is_rejected_before_dispatch_and_raw_is_lossless_on_failure() {
        let root = tempfile::tempdir().unwrap();
        let input = image_input(root.path());
        std::fs::OpenOptions::new()
            .write(true)
            .open(&input)
            .unwrap()
            .set_len(8 * 1024 * 1024)
            .unwrap();
        let stub = Stub::new();
        let error = crate::ocr_pages(
            &stub,
            Path::new("/unused"),
            &input,
            &OcrOptions {
                max_payload_bytes: 8 * 1024 * 1024,
                ..options(ProcessingMode::Document)
            },
            &mut |_| {},
            &|| false,
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("actual base64 payload"), "{error}");
        assert!(stub.requests.borrow().is_empty());

        let input = image_input(root.path());
        let raw = "  <PAGE>\r\n bad <PAGE>\n";
        let stub = Stub::new().reply(&[raw], Ending::Stop);
        let out = crate::ocr_pages(
            &stub,
            Path::new("/unused"),
            &input,
            &OcrOptions {
                result_format: ResultFormat::Raw,
                ..options(ProcessingMode::Document)
            },
            &mut |_| {},
            &|| false,
        )
        .unwrap();
        assert_eq!(out.combined, raw);
        assert_eq!(out.raw_responses[0].raw, raw);
        assert_eq!(out.completeness, Completeness::Failed);
    }

    #[test]
    fn single_page_document_requires_marker_and_natural_finish_even_without_streaming() {
        let root = tempfile::tempdir().unwrap();
        let input = image_input(root.path());
        for (chunks, ending) in [
            (vec!["plain content"], Ending::Stop),
            (vec![], Ending::Network),
            (vec!["<PAGE>partial"], Ending::Length),
        ] {
            let stub = Stub::new().reply(&chunks, ending);
            let out = crate::ocr_pages(
                &stub,
                Path::new("/unused"),
                &input,
                &options(ProcessingMode::Document),
                &mut |_| {},
                &|| false,
            )
            .unwrap();
            assert_eq!(out.completeness, Completeness::Failed);
            assert_eq!(out.completed_pages, 0);
            assert_eq!(out.raw_responses.len(), 1);
            assert_eq!(out.raw_responses[0].raw, chunks.concat());
            assert!(!out.raw_responses[0].complete);
            assert!(out.document.unwrap().pages.is_empty());
        }
    }

    #[test]
    fn save_document_retains_source_resources_and_pdf_uses_unified_document() {
        let root = tempfile::tempdir().unwrap();
        let input = image_input(root.path());
        let stub = Stub::new();
        let out = crate::ocr_pages(
            &stub,
            Path::new("/unused"),
            &input,
            &OcrOptions {
                save_document: true,
                save_layout_pdf: true,
                ..options(ProcessingMode::Document)
            },
            &mut |_| {},
            &|| false,
        )
        .unwrap();
        assert_eq!(out.completeness, Completeness::Complete);
        assert!(out.layout_pdf.unwrap().starts_with(b"%PDF-"));
        let dir = out.kept_images.unwrap();
        let document = out.document.unwrap();
        assert!(document.pages[0]
            .source_image
            .as_ref()
            .unwrap()
            .starts_with(&dir));
        assert!(document.pages[0].source_image.as_ref().unwrap().is_file());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    mod pdf_pipeline {
        use super::*;
        use std::os::unix::fs::PermissionsExt;

        struct RasterStub {
            root: tempfile::TempDir,
            binary: PathBuf,
            input: PathBuf,
            log: PathBuf,
        }
        impl RasterStub {
            fn new(total: usize, info: bool, padded_bytes: u64) -> Self {
                let root = tempfile::tempdir().unwrap();
                let binary = root.path().join("pdftoppm");
                let input = root.path().join("source.pdf");
                let log = root.path().join("ranges.log");
                std::fs::write(&input, b"%PDF stub").unwrap();
                let portrait = root.path().join("portrait.png");
                let landscape = root.path().join("landscape.png");
                image::RgbImage::from_pixel(400, 600, image::Rgb([255, 255, 255]))
                    .save(&portrait)
                    .unwrap();
                image::RgbImage::from_pixel(800, 400, image::Rgb([255, 255, 255]))
                    .save(&landscape)
                    .unwrap();
                if padded_bytes > 0 {
                    for p in [&portrait, &landscape] {
                        std::fs::OpenOptions::new()
                            .write(true)
                            .open(p)
                            .unwrap()
                            .set_len(padded_bytes)
                            .unwrap();
                    }
                }
                let tiny = root.path().join("tiny.png");
                image::RgbImage::new(1, 1).save(&tiny).unwrap();
                let script = format!(
                    r#"#!/bin/sh
first=1
last=0
probe=0
while [ "$#" -gt 0 ]; do
  case "$1" in
    -f) first="$2"; shift 2;;
    -l) last="$2"; shift 2;;
    -r|-upw) shift 2;;
    -scale-to) probe=1; shift 2;;
    *) prefix="$1"; shift;;
  esac
done
printf '%s %s %s\n' "$first" "$last" "$probe" >> '{}'
if [ "$first" -gt {total} ]; then
  printf '%s\n' 'Wrong page range given: the first page is after the last page.' >&2
  exit 99
fi
if [ -f '{}' ] && [ "$first" -eq 4 ]; then
  printf '%s\n' 'renderer broke' >&2
  exit 2
fi
if [ "$probe" -eq 1 ]; then
  cp '{}' "$prefix-$first.png"
elif [ "$first" -eq 7 ]; then
  cp '{}' "$prefix-$first.png"
else
  cp '{}' "$prefix-$first.png"
fi
"#,
                    log.display(),
                    root.path().join("fail").display(),
                    tiny.display(),
                    landscape.display(),
                    portrait.display()
                );
                executable(&binary, &script);
                if info {
                    executable(
                        &root.path().join("pdfinfo"),
                        &format!("#!/bin/sh\nprintf 'Pages: {total}\\n'\n"),
                    );
                }
                Self {
                    root,
                    binary,
                    input,
                    log,
                }
            }
            fn run(&self, stub: &Stub, opts: &OcrOptions, events: &mut Vec<Progress>) -> OcrOutput {
                crate::ocr_pages(
                    stub,
                    &self.binary,
                    &self.input,
                    opts,
                    &mut |e| events.push(e),
                    &|| false,
                )
                .unwrap()
            }
            fn ranges(&self) -> Vec<(usize, usize, bool)> {
                std::fs::read_to_string(&self.log)
                    .unwrap()
                    .lines()
                    .map(|line| {
                        let n: Vec<usize> = line
                            .split_whitespace()
                            .map(|n| n.parse().unwrap())
                            .collect();
                        (n[0], n[1], n[2] == 1)
                    })
                    .collect()
            }
        }
        fn executable(path: &Path, script: &str) {
            let script = format!(
                "#!/bin/sh\nif [ \"$1\" = --fixture-ready ]; then exit 0; fi\n{}",
                script.strip_prefix("#!/bin/sh\n").unwrap()
            );
            std::fs::write(path, script).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
            // Concurrent process-spawning tests can briefly inherit a writer FD
            // before exec closes it, producing Linux ETXTBSY on a fresh script.
            // Retry only fixture publication, before any OCR side effects.
            for _ in 0..100 {
                match std::process::Command::new(path)
                    .arg("--fixture-ready")
                    .status()
                {
                    Ok(status) => {
                        assert!(status.success());
                        return;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                        std::thread::sleep(std::time::Duration::from_millis(10))
                    }
                    Err(error) => panic!("cannot execute raster fixture: {error}"),
                }
            }
            panic!("raster fixture remained busy after publication");
        }

        #[test]
        fn joint_request_range_five_blank_middle_geometry_logical_links_and_exact_raw() {
            let raster = RasterStub::new(7, true, 0);
            let chunks = [
                "<PA",
                "GE><BLOCK>cross_text[0,0,900,900]<FORK>hello",
                "<PAGE><PA",
                "GE><BLOCK>append_text[0,0,900,900]<FORK>world",
            ];
            let stub = Stub::new().reply(&chunks, Ending::Stop);
            let mut events = Vec::new();
            let out = raster.run(
                &stub,
                &OcrOptions {
                    pages: Some((5, Some(15))),
                    save_layout_pdf: true,
                    ..options(ProcessingMode::Document)
                },
                &mut events,
            );
            assert_eq!(out.completeness, Completeness::Complete);
            assert_eq!((out.expected_pages, out.completed_pages), (3, 3));
            assert_eq!(out.combined, "hello world");
            assert_eq!(out.raw_responses[0].raw, chunks.concat());
            assert_eq!(out.raw_responses[0].source_pages, [5, 6, 7]);
            assert_eq!(
                out.raw_responses[0].usage.as_ref().unwrap()["completion_tokens"],
                42
            );
            assert_eq!(out.raw_pages[1], (6, "".into()));
            assert_eq!(out.pages[1], (6, "".into()));
            let doc = out.document.unwrap();
            assert_eq!(
                doc.pages.iter().map(|p| p.number).collect::<Vec<_>>(),
                [5, 6, 7]
            );
            assert!(doc.pages[1].blocks.is_empty());
            assert_eq!(
                (doc.pages[0].width_pt, doc.pages[0].height_pt),
                (200.0, 300.0)
            );
            assert_eq!(
                (doc.pages[2].width_pt, doc.pages[2].height_pt),
                (400.0, 200.0)
            );
            assert_eq!(
                doc.pages[2].blocks[0].continuation_of,
                Some(doc.pages[0].blocks[0].id)
            );
            assert!(doc.pages.iter().all(|p| p.source_image.is_none()));
            assert!(out.layout_pdf.unwrap().starts_with(b"%PDF-"));
            let requests = stub.requests.borrow();
            assert_eq!(requests.len(), 1);
            assert_eq!(
                requests[0]
                    .pages
                    .iter()
                    .map(|p| (p.source_page, p.request_index))
                    .collect::<Vec<_>>(),
                [(5, 0), (6, 1), (7, 2)]
            );
            assert_eq!(requests[0].pages[2].width, 800);
            assert_eq!(requests[0].generation.max_output_tokens, 3000);
            assert_eq!(
                raster.ranges(),
                [(5, 5, false), (6, 6, false), (7, 7, false)]
            );
            let completed: Vec<_> = events
                .iter()
                .filter_map(|e| match e {
                    Progress::PageCompleted {
                        source_page,
                        completed,
                        total,
                    } => Some((*source_page, *completed, *total)),
                    _ => None,
                })
                .collect();
            assert_eq!(completed, [(5, 1, 3), (6, 2, 3), (7, 3, 3)]);
        }

        #[test]
        fn independent_windows_have_unique_ids_no_guessed_links_and_bounded_rasters() {
            let raster = RasterStub::new(9, true, 0);
            let raw = "<PAGE><BLOCK>cross_text[0,0,100,100]<FORK>start<PAGE><BLOCK>append_text[0,0,100,100]<FORK>end";
            let stub = Stub::new()
                .reply(&[raw], Ending::Stop)
                .reply(&[raw], Ending::Stop);
            let mut events = Vec::new();
            let out = raster.run(
                &stub,
                &OcrOptions {
                    pages: Some((5, None)),
                    pages_per_request: Some(2),
                    ..options(ProcessingMode::Windowed)
                },
                &mut events,
            );
            assert_eq!(out.completed_pages, 5);
            assert_eq!(
                stub.requests
                    .borrow()
                    .iter()
                    .map(|r| r.pages.len())
                    .collect::<Vec<_>>(),
                [2, 2, 1]
            );
            let doc = out.document.unwrap();
            let blocks: Vec<_> = doc.pages.iter().flat_map(|p| p.blocks.iter()).collect();
            assert_eq!(
                blocks.iter().map(|b| b.id).collect::<HashSet<_>>().len(),
                blocks.len()
            );
            assert_eq!(blocks[1].continuation_of, Some(blocks[0].id));
            assert_eq!(blocks[3].continuation_of, Some(blocks[2].id));
            assert!(blocks[2].continuation_of.is_none());
            assert!(blocks[4].continuation_of.is_none());
            assert_eq!(out.combined, "start end\n\nstart end\n\npage 9");
            let mut pending = 0;
            for event in events {
                match event {
                    Progress::Rasterizing { .. } => {
                        pending += 1;
                        assert!(pending <= 2);
                    }
                    Progress::WindowCompleted { .. } => pending = 0,
                    _ => {}
                }
            }
            assert_eq!(raster.ranges().len(), 5);
        }

        #[test]
        fn incomplete_length_network_and_cancellation_retain_terminated_prefix_only() {
            for ending in [Ending::Length, Ending::Network] {
                let raster = RasterStub::new(3, true, 0);
                let raw = "<PAGE>one<PAGE>two<PAGE>unfinished";
                let stub = Stub::new().reply(&[raw], ending);
                let out = raster.run(&stub, &options(ProcessingMode::Document), &mut Vec::new());
                assert_eq!(out.completeness, Completeness::Incomplete);
                assert_eq!(out.completed_pages, 2);
                assert_eq!(out.document.unwrap().pages.len(), 2);
                assert_eq!(out.combined, "one\n\ntwo");
                assert_eq!(out.raw_responses[0].raw, raw);
                assert_eq!(out.raw_pages[2], (3, "unfinished".into()));
                assert!(!out.raw_responses[0].complete);
                assert_eq!(
                    out.stop_reason.as_deref(),
                    Some(match ending {
                        Ending::Length => "length",
                        _ => "connection reset",
                    })
                );
            }
            let raster = RasterStub::new(3, true, 0);
            let stub =
                Stub::new().reply(&["<PAGE>one<PAGE>two\n", "<PAGE>never sent"], Ending::Stop);
            let cancel = Cell::new(false);
            let out = crate::ocr_pages(
                &stub,
                &raster.binary,
                &raster.input,
                &options(ProcessingMode::Document),
                &mut |e| {
                    if matches!(e, Progress::PartialText { page: 2, .. }) {
                        cancel.set(true);
                    }
                },
                &|| cancel.get(),
            )
            .unwrap();
            assert_eq!(out.stop_reason.as_deref(), Some("cancelled"));
            assert_eq!(out.completed_pages, 1);
            assert_eq!(out.document.unwrap().pages.len(), 1);
            assert_eq!(out.raw_responses[0].raw, "<PAGE>one<PAGE>two\n");
            assert!(!out.combined.contains("two"));
        }

        #[test]
        fn missing_extra_and_unmarked_pages_are_never_silently_shifted() {
            for raw in [
                "<PAGE>one<PAGE>three",
                "<PAGE>one<PAGE>two<PAGE>three<PAGE>extra",
                "preamble<PAGE>one<PAGE>two<PAGE>three",
            ] {
                let raster = RasterStub::new(3, true, 0);
                let stub = Stub::new().reply(&[raw], Ending::Stop);
                let out = raster.run(&stub, &options(ProcessingMode::Document), &mut Vec::new());
                assert_eq!(out.completeness, Completeness::Failed);
                assert_eq!(out.completed_pages, 0);
                assert!(out.pages.is_empty());
                assert!(out.raw_pages.is_empty());
                assert!(out.document.unwrap().pages.is_empty());
                assert_eq!(out.raw_responses[0].raw, raw);
                assert!(out.stop_reason.unwrap().contains("page_marker_mismatch"));
            }
        }

        #[test]
        fn no_pdfinfo_discovers_real_eof_with_only_bounded_probes_and_clamps_selection() {
            let raster = RasterStub::new(7, false, 0);
            let stub = Stub::new();
            let out = raster.run(
                &stub,
                &OcrOptions {
                    pages: Some((5, Some(200))),
                    passwords: vec!["unused".into()],
                    ..options(ProcessingMode::Document)
                },
                &mut Vec::new(),
            );
            assert_eq!((out.expected_pages, out.completed_pages), (3, 3));
            assert_eq!(out.raw_responses[0].source_pages, [5, 6, 7]);
            let ranges = raster.ranges();
            assert!(ranges.iter().filter(|r| r.2).count() < 10);
            // select_password's fallback probes page 1 at low DPI as well.
            assert!(ranges.iter().all(|(first, last, _)| first == last));
            std::fs::write(raster.root.path().join("fail"), b"").unwrap();
            let error = discover_total(&raster.binary, &raster.input, None, None, &|| false)
                .unwrap_err()
                .to_string();
            assert!(error.contains("renderer broke"), "{error}");
        }

        #[test]
        fn finite_unknown_total_selection_does_not_probe_or_render_unselected_later_pages() {
            let raster = RasterStub::new(7, false, 0);
            // Page 4 is intentionally broken, outside the requested selection.
            std::fs::write(raster.root.path().join("fail"), b"").unwrap();
            let out = raster.run(
                &Stub::new(),
                &OcrOptions {
                    pages: Some((1, Some(2))),
                    ..options(ProcessingMode::Document)
                },
                &mut Vec::new(),
            );
            assert_eq!(out.completed_pages, 2);
            assert_eq!(out.expected_pages, 2);
            assert_eq!(
                raster.ranges(),
                [(2, 2, true), (1, 1, false), (2, 2, false)]
            );
        }

        #[test]
        fn actual_payload_splits_windowed_and_auto_updates_plan_but_document_refuses() {
            // Planner estimates ~5.6 MiB encoded/page; these actual PNGs carry
            // 9 MiB of bytes, so two estimated-fit pages cannot share 16 MiB.
            for mode in [
                ProcessingMode::Windowed,
                ProcessingMode::Auto,
                ProcessingMode::Document,
            ] {
                let raster = RasterStub::new(2, true, 9 * 1024 * 1024);
                let stub = Stub::new();
                let opts = OcrOptions {
                    max_payload_bytes: 16 * 1024 * 1024,
                    ..options(mode)
                };
                let result = crate::ocr_pages(
                    &stub,
                    &raster.binary,
                    &raster.input,
                    &opts,
                    &mut |_| {},
                    &|| false,
                );
                if mode == ProcessingMode::Document {
                    assert!(result
                        .unwrap_err()
                        .to_string()
                        .contains("Document cannot split"));
                    assert!(stub.requests.borrow().is_empty());
                } else {
                    let out = result.unwrap();
                    assert_eq!(out.completed_pages, 2);
                    let execution = out.execution.as_ref().unwrap();
                    assert_eq!(execution.rasterization_dpi, Some(opts.dpi));
                    assert_eq!(execution.windows.len(), 2);
                    for (window, request) in
                        execution.windows.iter().zip(stub.requests.borrow().iter())
                    {
                        assert_eq!(
                            window.max_output_tokens,
                            request.generation.max_output_tokens
                        );
                        assert_eq!(
                            window.source_pages,
                            request
                                .pages
                                .iter()
                                .map(|p| p.source_page)
                                .collect::<Vec<_>>()
                        );
                    }
                    assert_eq!(
                        out.plan.as_ref().unwrap().effective,
                        ProcessingMode::Windowed
                    );
                    assert_eq!(
                        out.plan
                            .unwrap()
                            .windows
                            .iter()
                            .map(|w| w.source_pages.clone())
                            .collect::<Vec<_>>(),
                        [vec![1], vec![2]]
                    );
                    for req in stub.requests.borrow().iter() {
                        assert_eq!(req.pages.len(), 1);
                        assert_eq!(req.pages[0].request_index, 0);
                        assert_eq!(req.generation.max_output_tokens, 1000);
                        assert!(
                            stub.document_payload_bytes(req, true).unwrap()
                                <= opts.max_payload_bytes
                        );
                    }
                }
            }
        }

        #[test]
        fn actual_wire_sizing_includes_opaque_backend_overhead_before_sending() {
            let raster = RasterStub::new(2, true, 1024 * 1024);
            let mut stub = Stub::new();
            // Simulate an unadvertised processor envelope. Core PageInput JSON
            // alone is tiny enough to fit both pages; the actual wire size isn't.
            stub.payload_extra = 14 * 1024 * 1024;
            let opts = OcrOptions {
                max_payload_bytes: 16 * 1024 * 1024,
                ..options(ProcessingMode::Windowed)
            };
            let out = raster.run(&stub, &opts, &mut Vec::new());
            assert_eq!(out.completeness, Completeness::Complete);
            assert_eq!(out.completed_pages, 2);
            assert_eq!(stub.requests.borrow().len(), 2);
            for request in stub.requests.borrow().iter() {
                assert_eq!(request.pages.len(), 1);
                assert!(
                    stub.document_payload_bytes(request, true).unwrap() <= opts.max_payload_bytes
                );
            }
            let plan = out.plan.unwrap();
            assert!(plan.reason.contains("actual encoded payload"));
            assert_eq!(plan.windows.len(), 2);
        }

        #[test]
        fn later_window_failure_keeps_previous_pages_and_raw_failure_record() {
            let raster = RasterStub::new(3, true, 0);
            let stub = Stub::new()
                .reply(&["<PAGE>one<PAGE>two"], Ending::Stop)
                .reply(&[], Ending::Network);
            let out = raster.run(
                &stub,
                &OcrOptions {
                    pages_per_request: Some(2),
                    ..options(ProcessingMode::Windowed)
                },
                &mut Vec::new(),
            );
            assert_eq!(out.completed_pages, 2);
            assert_eq!(out.expected_pages, 3);
            assert_eq!(out.completeness, Completeness::Incomplete);
            assert_eq!(out.raw_responses.len(), 2);
            assert!(out.raw_responses[0].complete);
            assert!(!out.raw_responses[1].complete);
            assert_eq!(out.raw_responses[1].source_pages, [3]);
            assert_eq!(out.stop_reason.as_deref(), Some("connection reset"));
        }

        #[test]
        fn legacy_unknown_pages_keep_all_legacy_outputs_without_claiming_completion() {
            let raster = RasterStub::new(3, true, 0);
            let stub = Stub::new()
                .reply(&["one"], Ending::Unknown)
                .reply(&[""], Ending::Unknown)
                .reply(&["three"], Ending::Unknown);
            let mut events = Vec::new();
            let out = raster.run(&stub, &options(ProcessingMode::Pages), &mut events);
            assert_eq!(stub.requests.borrow().len(), 3);
            assert_eq!(
                out.pages,
                [(1, "one".into()), (2, "".into()), (3, "three".into())]
            );
            assert_eq!(out.raw_pages, out.pages);
            assert_eq!(out.completed_pages, 0);
            assert_eq!(out.expected_pages, 3);
            assert_eq!(out.completeness, Completeness::Failed);
            assert!(out.document.unwrap().pages.is_empty());
            assert_eq!(out.raw_responses.len(), 3);
            assert!(out
                .raw_responses
                .iter()
                .all(|r| !r.complete && r.stop_reason.as_deref() == Some("legacy_finish_unknown")));
            assert!(out.combined.contains("<!-- page 2 -->"));
            assert!(!events
                .iter()
                .any(|e| matches!(e, Progress::PageCompleted { .. })));
        }

        #[test]
        fn cancellation_between_windows_retains_prior_document_and_no_ephemeral_paths() {
            let raster = RasterStub::new(3, true, 0);
            let stub = Stub::new();
            let cancel = Cell::new(false);
            let out = crate::ocr_pages(
                &stub,
                &raster.binary,
                &raster.input,
                &OcrOptions {
                    pages_per_request: Some(2),
                    ..options(ProcessingMode::Windowed)
                },
                &mut |e| {
                    if matches!(e, Progress::WindowCompleted { index: 0, .. }) {
                        cancel.set(true);
                    }
                },
                &|| cancel.get(),
            )
            .unwrap();
            assert_eq!(out.completeness, Completeness::Incomplete);
            assert_eq!(out.stop_reason.as_deref(), Some("cancelled"));
            assert_eq!(out.completed_pages, 2);
            assert_eq!(stub.requests.borrow().len(), 1);
            assert_eq!(raster.ranges(), [(1, 1, false), (2, 2, false)]);
            assert!(out
                .document
                .unwrap()
                .pages
                .iter()
                .all(|p| p.source_image.is_none()));
            assert!(out.kept_images.is_none());
        }

        #[test]
        fn streamed_completion_checkpoints_before_next_page_tokens_and_natural_final_only() {
            let raster = RasterStub::new(7, true, 0);
            let stub =
                Stub::new().reply(&["<PAGE>one<PA", "GE>", "middle<PAGE>last"], Ending::Stop);
            let cancel = Cell::new(false);
            let mut completed = Vec::new();
            let out = crate::ocr_pages(
                &stub,
                &raster.binary,
                &raster.input,
                &OcrOptions {
                    pages: Some((5, None)),
                    ..options(ProcessingMode::Document)
                },
                &mut |e| {
                    if let Progress::PageCompleted {
                        source_page,
                        completed: count,
                        total,
                    } = e
                    {
                        completed.push((source_page, count, total));
                        cancel.set(true);
                    }
                },
                &|| cancel.get(),
            )
            .unwrap();
            assert_eq!(completed, [(5, 1, 3)]);
            assert_eq!(out.completed_pages, 1);
            assert_eq!(out.completeness, Completeness::Incomplete);
            assert_eq!(out.stop_reason.as_deref(), Some("cancelled"));
            assert_eq!(out.raw_responses[0].raw, "<PAGE>one<PAGE>");
            let doc = out.document.unwrap();
            assert_eq!(doc.pages.len(), 1);
            assert_eq!(doc.pages[0].number, 5);
            assert_eq!(out.combined, "one");

            for ending in [Ending::Stop, Ending::Length] {
                let stub = Stub::new().reply(&["<PAGE>one<PAGE><PAGE>last"], ending);
                let mut events = Vec::new();
                let out = raster.run(
                    &stub,
                    &OcrOptions {
                        pages: Some((5, None)),
                        ..options(ProcessingMode::Document)
                    },
                    &mut events,
                );
                let completed: Vec<_> = events
                    .iter()
                    .filter_map(|e| match e {
                        Progress::PageCompleted { source_page, .. } => Some(*source_page),
                        _ => None,
                    })
                    .collect();
                let expected = if matches!(ending, Ending::Stop) {
                    vec![5, 6, 7]
                } else {
                    vec![5, 6]
                };
                assert_eq!(completed, expected);
                assert_eq!(out.completed_pages, expected.len());
            }
        }

        #[test]
        fn cancellation_during_source_preparation_never_dispatches_and_probe_is_reaped() {
            let raster = RasterStub::new(3, true, 0);
            let stub = Stub::new();
            let cancel = Cell::new(false);
            let out = crate::ocr_pages(
                &stub,
                &raster.binary,
                &raster.input,
                &options(ProcessingMode::Document),
                &mut |e| {
                    if matches!(e, Progress::Rasterizing { .. }) {
                        cancel.set(true);
                    }
                },
                &|| cancel.get(),
            )
            .unwrap();
            assert_eq!(out.completeness, Completeness::Failed);
            assert_eq!(out.stop_reason.as_deref(), Some("cancelled"));
            assert_eq!(raster.ranges(), [(1, 1, false)]);
            assert!(stub.requests.borrow().is_empty());

            let started = raster.root.path().join("probe-started");
            executable(
                &raster.binary,
                &format!(
                    "#!/bin/sh\nprintf started > '{}'\nexec sleep 30\n",
                    started.display()
                ),
            );
            let before = std::time::Instant::now();
            let error = discover_total(&raster.binary, &raster.input, None, None, &|| {
                started.exists()
            })
            .unwrap_err();
            assert_eq!(error.to_string(), "cancelled");
            assert!(started.is_file());
            assert!(
                before.elapsed() < std::time::Duration::from_secs(3),
                "probe ignored cancellation"
            );
        }

        #[test]
        fn cancellation_during_pdf_export_returns_completed_checkpoint_and_retains_save_resources()
        {
            let raster = RasterStub::new(2, true, 0);
            let stub = Stub::new();
            let cancel = Cell::new(false);
            let out = crate::ocr_pages(
                &stub,
                &raster.binary,
                &raster.input,
                &OcrOptions {
                    keep_images: true,
                    save_layout_pdf: true,
                    ..options(ProcessingMode::Document)
                },
                &mut |e| {
                    if matches!(e, Progress::PdfRendering { completed: 1, .. }) {
                        cancel.set(true);
                    }
                },
                &|| cancel.get(),
            )
            .unwrap();
            assert_eq!(out.completeness, Completeness::Incomplete);
            assert_eq!(out.completed_pages, 2);
            assert_eq!(out.stop_reason.as_deref(), Some("cancelled"));
            assert!(out.layout_pdf.is_none());
            assert_eq!(out.raw_responses.len(), 1);
            assert!(out.document.unwrap().pages.iter().all(|p| p
                .source_image
                .as_ref()
                .unwrap()
                .is_file()));
            std::fs::remove_dir_all(out.kept_images.unwrap()).unwrap();
        }

        #[test]
        fn known_total_planning_refuses_before_rasterization_and_range_past_eof_is_not_fabricated()
        {
            let raster = RasterStub::new(3, true, 0);
            let stub = Stub::new();
            let error = crate::ocr_pages(
                &stub,
                &raster.binary,
                &raster.input,
                &OcrOptions {
                    pages_per_request: Some(1),
                    ..options(ProcessingMode::Document)
                },
                &mut |_| {},
                &|| false,
            )
            .unwrap_err()
            .to_string();
            assert!(error.contains("Document mode needs all 3"), "{error}");
            assert!(!raster.log.exists());
            let error = crate::ocr_pages(
                &stub,
                &raster.binary,
                &raster.input,
                &OcrOptions {
                    pages: Some((5, None)),
                    ..options(ProcessingMode::Document)
                },
                &mut |_| {},
                &|| false,
            )
            .unwrap_err()
            .to_string();
            assert!(error.contains("past EOF"), "{error}");
            assert!(!raster.log.exists());
            assert!(stub.requests.borrow().is_empty());
        }
    }
}
