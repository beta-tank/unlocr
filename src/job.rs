use crate::model;
use crate::options::{OcrOptions, OcrOutput, Progress};
use crate::{preflight, server, Res};
use std::path::{Path, PathBuf};

#[path = "document.rs"]
mod document;

/// Original inputs, separate from temporary or bundle-relative image resources.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DocumentSource {
    pub document_id: String,
    pub ordered_images: bool,
    pub pages: Vec<SourcePage>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct SourcePage {
    pub source_page: usize,
    pub original_path: PathBuf,
}

/// Recognize an explicitly ordered image container as one document. Each image
/// is one physical page at 96 DPI, including repeated paths and blank pages.
/// PDF page selection and raster DPI do not change this supplied sequence.
/// Processing strategy, result format, and output layout remain independent.
pub fn ocr_image_document<S: server::ImageOcr, P: FnMut(Progress)>(
    srv: &S,
    images: &[PathBuf],
    opts: &OcrOptions,
    on_progress: &mut P,
    should_cancel: &dyn Fn() -> bool,
) -> Res<OcrOutput> {
    document::ocr_image_document(srv, images, opts, on_progress, should_cancel)
}

/// Start the managed model and drive the canonical, clap-free document pipeline.
/// Callers own writing artifacts and reporting an incomplete result afterwards.
pub fn run_ocr_job<P>(
    input: &Path,
    resolved_tools: Option<preflight::Tools>,
    opts: &OcrOptions,
    on_progress: &mut P,
) -> Res<OcrOutput>
where
    P: FnMut(Progress),
{
    opts.validate()?;
    if !input.is_file() {
        return Err(format!("not a file: {}", input.display()).into());
    }
    let tools = match resolved_tools {
        Some(t) => t,
        None => preflight::check(None, on_progress)?,
    };
    let cache = model::cache_dir(opts.model_dir.clone())?;
    let files = model::ensure_with_progress(&cache, &opts.quant, on_progress)?;
    // Server::start owns free-port resolution and bind-race retries.
    let srv = server::Server::start(
        &tools.llama_server,
        &files.model,
        &files.mmproj,
        opts.port,
        opts.image_max_tokens,
        opts.chat_template.as_deref(),
    )?;
    on_progress(Progress::ServerReady { port: srv.port });
    ocr_pages(&srv, &tools.pdftoppm, input, opts, on_progress, &|| false)
}

/// Compatibility entry point shared by CLI, GUI and existing ImageOcr adapters.
/// Operational interruption returns an OcrOutput with raw/checkpoint data and
/// completeness, so callers can persist artifacts before reporting the failure.
pub fn ocr_pages<S, P>(
    srv: &S,
    pdftoppm: &Path,
    input: &Path,
    opts: &OcrOptions,
    on_progress: &mut P,
    should_cancel: &dyn Fn() -> bool,
) -> Res<OcrOutput>
where
    S: server::ImageOcr,
    P: FnMut(Progress),
{
    document::ocr_document(srv, pdftoppm, input, opts, on_progress, should_cancel)
}
