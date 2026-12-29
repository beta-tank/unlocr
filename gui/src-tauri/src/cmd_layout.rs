//! Standalone, model-free layout export. All paths originate in backend dialogs.
//! Register LayoutState separately from AppState; see the command list below.
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{Read, Seek, SeekFrom},
    path::{Component, Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;
use unlocr::layout::{LayoutDiagnostic, LayoutDocument};

#[derive(Default)]
pub(crate) struct LayoutState {
    inner: Mutex<Registry>,
}

#[derive(Default)]
struct Registry {
    next_id: u64,
    imports: HashMap<String, PathBuf>,
    resources: HashMap<String, PathBuf>,
    directories: HashMap<String, PathBuf>,
    outputs: HashMap<String, PathBuf>,
    active: Option<Arc<AtomicBool>>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PickedFile {
    id: String,
    name: String,
    path: String,
}

impl Registry {
    fn register(&mut self, path: PathBuf, kind: &str) -> PickedFile {
        self.next_id += 1;
        let id = format!("{kind}-{}", self.next_id);
        let item = PickedFile {
            id: id.clone(),
            name: path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            path: path.to_string_lossy().into_owned(),
        };
        match kind {
            "import" => &mut self.imports,
            "resource" => &mut self.resources,
            "directory" => &mut self.directories,
            _ => &mut self.outputs,
        }
        .insert(id, path);
        item
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SavedDocumentImport {
    document: PickedFile,
    resources: Vec<PickedFile>,
}

/// Re-export an app-produced document after restart without another model run.
/// Only exact history artifacts may authorize the import or its image resources.
#[tauri::command]
pub(crate) async fn layout_import_artifact(
    app: AppHandle,
    path: String,
) -> Result<SavedDocumentImport, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let jobs = crate::store::load_jobs();
        let (document, resources) = saved_document_files(&jobs, &path)?;
        let state = app.state::<LayoutState>();
        let mut registry = state.inner.lock().map_err(|e| e.to_string())?;
        if registry.active.is_some() {
            return Err("A layout export is already running".into());
        }
        Ok(SavedDocumentImport {
            document: registry.register(document, "import"),
            resources: resources
                .into_iter()
                .map(|p| registry.register(p, "resource"))
                .collect(),
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

fn saved_document_files(
    jobs: &[crate::store::Job],
    path: &str,
) -> Result<(PathBuf, Vec<PathBuf>), String> {
    use crate::store::types::ArtifactKind;
    let job = jobs
        .iter()
        .find(|j| {
            j.artifacts
                .iter()
                .any(|a| a.kind == ArtifactKind::LayoutJson && a.path == path)
        })
        .ok_or("Unknown saved layout document")?;
    let document = crate::cmd_store::authorized_artifact(jobs, path)?;
    let mut resources = Vec::new();
    for artifact in job
        .artifacts
        .iter()
        .filter(|a| a.kind == ArtifactKind::Resource)
    {
        // Content-only export remains possible if a resource was removed or
        // replaced. PDF export separately checks every referenced image against
        // this exact allowlist and reports missing/unauthorized resources.
        if let Ok(path) = crate::cmd_store::authorized_artifact(jobs, &artifact.path) {
            resources.push(path);
        }
    }
    Ok((document, resources))
}

fn extension(path: &Path) -> String {
    path.extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase()
}

fn canonical_file(path: &Path, extensions: &[&str]) -> Result<PathBuf, String> {
    let canonical = path.canonicalize().map_err(|e| e.to_string())?;
    if !canonical.is_file() || !extensions.contains(&extension(&canonical).as_str()) {
        return Err("Unsupported file type".into());
    }
    Ok(canonical)
}

fn authorized(map: &HashMap<String, PathBuf>, id: &str) -> Result<PathBuf, String> {
    let path = map.get(id).ok_or("Unknown or unauthorized selection")?;
    if path.canonicalize().map_err(|e| e.to_string())? != *path {
        return Err("Selected path changed; select it again".into());
    }
    Ok(path.clone())
}

/// kind = imports | resources | directory. No caller-supplied filesystem path.
#[tauri::command]
pub(crate) async fn layout_pick(app: AppHandle, kind: String) -> Result<Vec<PickedFile>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let dialog = app.dialog().file();
        let paths = match kind.as_str() {
            "imports" => dialog
                .add_filter("OCR layout", &["txt", "md", "json"])
                .blocking_pick_files()
                .unwrap_or_default(),
            "resources" => dialog
                .add_filter("Source PDF / images", &["pdf", "png", "jpg", "jpeg"])
                .blocking_pick_files()
                .unwrap_or_default(),
            "directory" => dialog.blocking_pick_folder().into_iter().collect(),
            _ => return Err("Unknown picker kind".into()),
        };
        let mut selected = Vec::new();
        for file in paths {
            let path = file.into_path().map_err(|e| e.to_string())?;
            let path = if kind == "directory" {
                let path = path.canonicalize().map_err(|e| e.to_string())?;
                if !path.is_dir() {
                    return Err("Select an output directory".into());
                }
                path
            } else {
                canonical_file(
                    &path,
                    if kind == "imports" {
                        &["txt", "md", "json"]
                    } else {
                        &["pdf", "png", "jpg", "jpeg"]
                    },
                )?
            };
            selected.push(path);
        }
        let state = app.state::<LayoutState>();
        let mut registry = state.inner.lock().map_err(|e| e.to_string())?;
        let key = match kind.as_str() {
            "imports" => "import",
            "resources" => "resource",
            _ => "directory",
        };
        Ok(selected
            .into_iter()
            .map(|p| registry.register(p, key))
            .collect())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SourceMapping {
    resource_id: String,
    /// Zero-based position in the layout's physical pages (not page.number).
    page_index: usize,
    /// One-based PDF page. Images must use 1.
    source_page: u32,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ExportItem {
    import_id: String,
    #[serde(default)]
    sources: Vec<SourceMapping>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ExportRequest {
    batch_id: String,
    documents: Vec<ExportItem>,
    directory_id: String,
    /// Older callers omit this and continue to export PDF.
    #[serde(default)]
    format: ExportFormat,
    #[serde(default = "default_paper")]
    paper: String,
    #[serde(default = "default_orientation")]
    orientation: String,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum ExportFormat {
    #[default]
    Pdf,
    Markdown,
    #[serde(alias = "plaintext")]
    Text,
}

impl ExportFormat {
    fn extension(self) -> &'static str {
        match self {
            Self::Pdf => "pdf",
            Self::Markdown => "md",
            Self::Text => "txt",
        }
    }

    fn text_format(self) -> Result<unlocr::ResultFormat, String> {
        match self {
            Self::Markdown => Ok(unlocr::ResultFormat::Markdown),
            Self::Text => Ok(unlocr::ResultFormat::Text),
            Self::Pdf => Err("PDF is not a text conversion format".into()),
        }
    }
}

fn default_paper() -> String {
    "a4".into()
}
fn default_orientation() -> String {
    "portrait".into()
}

impl ExportRequest {
    fn fallback_size(&self) -> Result<(f32, f32), String> {
        if self.format == ExportFormat::Pdf {
            page_size(&self.paper, &self.orientation)
        } else {
            Ok((612.0, 792.0))
        } // Parsing coordinates does not require renderer geometry.
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ExportResult {
    import_id: String,
    status: String,
    output: Option<PickedFile>,
    diagnostics: Vec<LayoutDiagnostic>,
    error: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ExportEvent {
    batch_id: String,
    import_id: String,
    status: String,
    completed_pages: usize,
    total_pages: usize,
    result: Option<ExportResult>,
}

fn page_size(paper: &str, orientation: &str) -> Result<(f32, f32), String> {
    let (w, h) = match paper {
        "a4" => (595.276, 841.89),
        "letter" => (612.0, 792.0),
        _ => return Err("Unknown paper size".into()),
    };
    match orientation {
        "portrait" => Ok((w, h)),
        "landscape" => Ok((h, w)),
        _ => Err("Unknown orientation".into()),
    }
}

/// Resolve references relative to the selected JSON, never by a renderer path.
/// Even absolute references must exactly match a separately selected image.
fn resource_reference(
    reference: &Path,
    base: &Path,
    allow: &HashSet<PathBuf>,
) -> Result<PathBuf, String> {
    if !reference.is_absolute()
        && reference.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err("Relative resource references cannot traverse parent directories".into());
    }
    let resolved = if reference.is_absolute() {
        reference.to_path_buf()
    } else {
        base.join(reference)
    };
    let resolved = canonical_file(&resolved, &["png", "jpg", "jpeg"])?;
    if !allow.contains(&resolved) {
        return Err(format!(
            "Resource must be separately selected: {}",
            reference.display()
        ));
    }
    Ok(resolved)
}

fn read_document(
    path: &Path,
    size: (f32, f32),
    allow: &HashSet<PathBuf>,
) -> Result<LayoutDocument, String> {
    let mut doc = read_document_content(path, size)?;
    for page in &mut doc.pages {
        if let Some(reference) = &page.source_image {
            page.source_image = Some(resource_reference(
                reference,
                path.parent().ok_or("Missing import parent")?,
                allow,
            )?);
        }
        for block in &mut page.blocks {
            if let Some(reference) = &block.resource {
                block.resource = Some(resource_reference(
                    reference,
                    path.parent().ok_or("Missing import parent")?,
                    allow,
                )?);
            }
        }
    }
    unlocr::pdf_export::validate_document(&doc).map_err(|e| e.to_string())?;
    Ok(doc)
}

/// Content-only imports never authorize/read resources or invoke PDF validation.
fn read_document_content(path: &Path, size: (f32, f32)) -> Result<LayoutDocument, String> {
    // Bound reads before serde/parser allocation, including when a file grew since selection.
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take(64 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > 64 * 1024 * 1024 {
        return Err("Layout import exceeds 64 MiB".into());
    }
    let raw = String::from_utf8(bytes).map_err(|e| e.to_string())?;
    let doc = if extension(path) == "json" {
        serde_json::from_str::<LayoutDocument>(&raw)
            .map_err(|e| format!("Invalid versioned layout JSON: {e}"))?
    } else {
        unlocr::layout::parse_layout(&raw, size.0, size.1)
    };
    Ok(doc)
}

/// PNG/JPEG header dimensions only: no decoder dependency in the GUI shim.
fn image_size(path: &Path) -> Result<(u32, u32), String> {
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut header = [0; 24];
    file.read_exact(&mut header).map_err(|e| e.to_string())?;
    let dims = if &header[..8] == b"\x89PNG\r\n\x1a\n" && &header[12..16] == b"IHDR" {
        (
            u32::from_be_bytes(header[16..20].try_into().unwrap()),
            u32::from_be_bytes(header[20..24].try_into().unwrap()),
        )
    } else if header[..2] == [0xff, 0xd8] {
        file.seek(SeekFrom::Start(2)).map_err(|e| e.to_string())?;
        loop {
            let mut marker = [0; 1];
            file.read_exact(&mut marker).map_err(|e| e.to_string())?;
            if marker[0] != 0xff {
                return Err("Invalid JPEG marker".into());
            }
            while marker[0] == 0xff {
                file.read_exact(&mut marker).map_err(|e| e.to_string())?;
            }
            let code = marker[0];
            if code == 0xda || code == 0xd9 {
                return Err("JPEG has no dimensions".into());
            }
            if code == 0x01 || (0xd0..=0xd7).contains(&code) {
                continue;
            }
            let mut length = [0; 2];
            file.read_exact(&mut length).map_err(|e| e.to_string())?;
            let length = u16::from_be_bytes(length);
            if length < 2 {
                return Err("Invalid JPEG segment".into());
            }
            if [
                0xc0, 0xc1, 0xc2, 0xc3, 0xc5, 0xc6, 0xc7, 0xc9, 0xca, 0xcb, 0xcd, 0xce, 0xcf,
            ]
            .contains(&code)
            {
                let mut size = [0; 5];
                file.read_exact(&mut size).map_err(|e| e.to_string())?;
                break (
                    u16::from_be_bytes([size[3], size[4]]) as u32,
                    u16::from_be_bytes([size[1], size[2]]) as u32,
                );
            }
            file.seek(SeekFrom::Current(i64::from(length - 2)))
                .map_err(|e| e.to_string())?;
        }
    } else {
        return Err("Source must be a PNG or JPEG image".into());
    };
    if dims.0 == 0 || dims.1 == 0 {
        return Err("Source image has zero dimensions".into());
    }
    Ok(dims)
}

fn attach_sources(
    doc: &mut LayoutDocument,
    sources: &[SourceMapping],
    resources: &HashMap<String, PathBuf>,
    cancelled: &AtomicBool,
) -> Result<(), String> {
    let mut mapped = HashSet::new();
    for source in sources {
        if cancelled.load(Ordering::Relaxed) {
            return Err("PDF export cancelled".into());
        }
        if !mapped.insert(source.page_index) {
            return Err("Multiple sources mapped to the same layout page".into());
        }
        let page = doc
            .pages
            .get_mut(source.page_index)
            .ok_or("Source mapping exceeds layout page count")?;
        if source.source_page == 0 {
            return Err("Source PDF page numbers start at 1".into());
        }
        let resource = authorized(resources, &source.resource_id)?;
        let (image, scale) = if extension(&resource) == "pdf" {
            let pdftoppm = unlocr::preflight::pdftoppm().map_err(|e| e.to_string())?;
            let cache = unlocr::model::user_cache_dir().map_err(|e| e.to_string())?;
            let image =
                unlocr::render_page(&pdftoppm, &resource, 144, &cache, source.source_page, None)
                    .map_err(|e| e.to_string())?;
            (image, 0.5)
        } else {
            if source.source_page != 1 {
                return Err("Images have only one source page".into());
            }
            (resource, 0.75) // 96 dpi fallback for image-only sources.
        };
        let (width, height) = image_size(&image)?;
        page.width_pt = width as f32 * scale;
        page.height_pt = height as f32 * scale;
        page.source_image = Some(image);
    }
    Ok(())
}

fn output_name(directory: &Path, import: &Path, format: ExportFormat) -> Result<PathBuf, String> {
    let stem = import.file_stem().unwrap_or_default().to_string_lossy();
    let extension = format.extension();
    for version in 1..=100_000 {
        let name = if version == 1 {
            format!("{stem}.ocr.{extension}")
        } else {
            format!("{stem}.ocr-{version}.{extension}")
        };
        let path = directory.join(name);
        // symlink_metadata also sees dangling symlinks; never overwrite those.
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(path),
            Err(e) => return Err(e.to_string()),
            Ok(_) => {}
        }
    }
    Err("Too many output filename collisions".into())
}

struct ExportContext {
    directory: PathBuf,
    imports: HashMap<String, PathBuf>,
    resources: HashMap<String, PathBuf>,
    size: (f32, f32),
    format: ExportFormat,
    cancel: Arc<AtomicBool>,
}

impl ExportContext {
    fn export(
        &self,
        item: &ExportItem,
        progress: &mut dyn FnMut(usize, usize),
    ) -> Result<(PathBuf, Vec<LayoutDiagnostic>), String> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err("Layout export cancelled".into());
        }
        let import = authorized(&self.imports, &item.import_id)?;
        if self.directory.canonicalize().map_err(|e| e.to_string())? != self.directory {
            return Err("Output directory changed; select it again".into());
        }
        if self.format != ExportFormat::Pdf {
            let doc = read_document_content(&import, self.size)?;
            let content = unlocr::layout::format_layout_document_with_progress(
                &doc,
                self.format.text_format()?,
                &|| self.cancel.load(Ordering::Relaxed),
                progress,
            )
            .map_err(|e| e.to_string())?;
            let output = self.write_text(&import, &content)?;
            return Ok((output, doc.diagnostics));
        }
        // Only PDF uses referenced resources, source rasterization and geometry.
        let allow = self.resources.values().cloned().collect();
        let mut doc = read_document(&import, self.size, &allow)?;
        attach_sources(&mut doc, &item.sources, &self.resources, &self.cancel)?;
        if self.directory.canonicalize().map_err(|e| e.to_string())? != self.directory {
            return Err("Output directory changed; select it again".into());
        }
        let output = output_name(&self.directory, &import, self.format)?;
        let diagnostics = unlocr::pdf_export::export_pdf(
            &doc,
            &output,
            &|| self.cancel.load(Ordering::Relaxed),
            progress,
        )
        .map_err(|e| e.to_string())?;
        Ok((output, diagnostics))
    }

    fn write_text(&self, import: &Path, content: &str) -> Result<PathBuf, String> {
        for _ in 0..100_000 {
            if self.cancel.load(Ordering::Relaxed) {
                return Err("Layout conversion cancelled".into());
            }
            if self.directory.canonicalize().map_err(|e| e.to_string())? != self.directory {
                return Err("Output directory changed; select it again".into());
            }
            let output = output_name(&self.directory, import, self.format)?;
            match unlocr::layout::write_layout_text_output(&output, content, &|| {
                self.cancel.load(Ordering::Relaxed)
            }) {
                Ok(_) => return Ok(output),
                Err(error)
                    if error
                        .downcast_ref::<std::io::Error>()
                        .is_some_and(|e| e.kind() == std::io::ErrorKind::AlreadyExists) => {}
                Err(error) => return Err(error.to_string()),
            }
        }
        Err("Too many output filename collisions".into())
    }
}

/// Cancellation is independent of model/OCR state and never waits on the worker.
#[tauri::command]
pub(crate) fn layout_cancel(state: State<'_, LayoutState>) -> Result<(), String> {
    if let Some(cancel) = &state.inner.lock().map_err(|e| e.to_string())?.active {
        cancel.store(true, Ordering::Relaxed);
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn layout_export(
    app: AppHandle,
    request: ExportRequest,
) -> Result<Vec<ExportResult>, String> {
    let size = request.fallback_size()?;
    if request.documents.is_empty()
        || request.documents.len() > 1000
        || request.batch_id.len() > 128
    {
        return Err("Invalid layout batch".into());
    }
    let (directory, imports, resources, cancel) = {
        let state = app.state::<LayoutState>();
        let mut registry = state.inner.lock().map_err(|e| e.to_string())?;
        if registry.active.is_some() {
            return Err("A layout export is already running".into());
        }
        let directory = authorized(&registry.directories, &request.directory_id)?;
        let cancel = Arc::new(AtomicBool::new(false));
        registry.active = Some(cancel.clone());
        (
            directory,
            registry.imports.clone(),
            registry.resources.clone(),
            cancel,
        )
    };
    let worker_app = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let context = ExportContext {
            directory,
            imports,
            resources,
            size,
            format: request.format,
            cancel,
        };
        let mut results = Vec::new();
        for item in request.documents {
            let emit = |status: &str, done, total, result| {
                let _ = worker_app.emit(
                    "layout://progress",
                    ExportEvent {
                        batch_id: request.batch_id.clone(),
                        import_id: item.import_id.clone(),
                        status: status.into(),
                        completed_pages: done,
                        total_pages: total,
                        result,
                    },
                );
            };
            let mut result = ExportResult {
                import_id: item.import_id.clone(),
                status: "running".into(),
                output: None,
                diagnostics: Vec::new(),
                error: None,
            };
            emit("running", 0, 0, None);
            let mut last_progress = std::time::Instant::now();
            let job = context.export(&item, &mut |done, total| {
                if done == 0 || done == total || last_progress.elapsed().as_millis() >= 75 {
                    emit("running", done, total, None);
                    last_progress = std::time::Instant::now();
                }
            });
            match job {
                Ok((output, diagnostics)) => {
                    let state = worker_app.state::<LayoutState>();
                    match state.inner.lock() {
                        Ok(mut registry) => {
                            result.output = Some(registry.register(output, "output"));
                            result.status = "done".into();
                            result.diagnostics = diagnostics;
                        }
                        Err(e) => {
                            result.status = "failed".into();
                            result.error = Some(e.to_string());
                        }
                    };
                }
                Err(error) => {
                    result.status = if context.cancel.load(Ordering::Relaxed) {
                        "cancelled"
                    } else {
                        "failed"
                    }
                    .into();
                    result.error = Some(error);
                }
            }
            emit(&result.status, 0, 0, Some(result.clone()));
            results.push(result);
        }
        results
    })
    .await
    .map_err(|e| e.to_string());
    app.state::<LayoutState>()
        .inner
        .lock()
        .map_err(|e| e.to_string())?
        .active = None;
    result
}

#[tauri::command]
pub(crate) async fn layout_open_output(app: AppHandle, output_id: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let path = {
            let state = app.state::<LayoutState>();
            let registry = state.inner.lock().map_err(|e| e.to_string())?;
            authorized(&registry.outputs, &output_id)?
        };
        app.opener()
            .open_path(path.to_string_lossy(), None::<&str>)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_json_reexport_authorizes_only_the_same_runs_exact_resources() {
        use crate::store::types::{Artifact, ArtifactKind};
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let json = root.join("saved.layout.json");
        let image = root.join("saved.png");
        let unrelated = root.join("unrelated.json");
        let mut doc = unlocr::layout::parse_layout("<PAGE>Saved", 612.0, 792.0);
        doc.pages[0].source_image = Some("saved.png".into());
        fs::write(&json, serde_json::to_vec(&doc).unwrap()).unwrap();
        fs::write(&image, b"resource").unwrap();
        fs::write(&unrelated, b"private").unwrap();
        let job = crate::store::Job {
            id: "saved".into(),
            input_path: "source.pdf".into(),
            options: crate::store::JobOptions::from_opts("Q8_0", 8000, 144, "prompt", false),
            status: "incomplete".into(),
            output_path: String::new(),
            error: "length".into(),
            created_at: 1,
            updated_at: 2,
            page_count: Some(1),
            duration_ms: Some(100),
            backend: "local".into(),
            output_mode: "single".into(),
            warnings: vec![],
            artifacts: vec![
                Artifact {
                    kind: ArtifactKind::LayoutJson,
                    path: json.display().to_string(),
                },
                Artifact {
                    kind: ArtifactKind::Resource,
                    path: image.display().to_string(),
                },
            ],
        };
        let jobs = vec![job];
        let (path, resources) = saved_document_files(&jobs, json.to_str().unwrap()).unwrap();
        let restored = read_document(&path, (1.0, 1.0), &resources.into_iter().collect()).unwrap();
        assert_eq!(restored.pages[0].width_pt, 612.0);
        assert_eq!(restored.pages[0].source_image, Some(image.clone()));
        assert!(saved_document_files(&jobs, unrelated.to_str().unwrap()).is_err());
        fs::remove_file(image).unwrap();
        let (path, resources) = saved_document_files(&jobs, json.to_str().unwrap()).unwrap();
        assert!(resources.is_empty());
        assert_eq!(
            read_document_content(&path, (1.0, 1.0))
                .unwrap()
                .pages
                .len(),
            1
        );
        assert!(read_document(&path, (1.0, 1.0), &HashSet::new()).is_err());
    }

    #[test]
    fn legacy_requests_default_to_pdf_and_text_ignores_geometry_options() {
        let legacy = r#"{"batchId":"batch","documents":[{"importId":"import-1"}],"directoryId":"dir-1","paper":"a4","orientation":"portrait"}"#;
        let request: ExportRequest = serde_json::from_str(legacy).unwrap();
        assert_eq!(request.format, ExportFormat::Pdf);
        assert!(request.fallback_size().unwrap().0 > 590.0);
        for format in ["markdown", "text", "plaintext"] {
            let mut value: serde_json::Value = serde_json::from_str(legacy).unwrap();
            value["format"] = format.into();
            value["paper"] = "not a paper size".into();
            value["orientation"] = "not an orientation".into();
            let request: ExportRequest = serde_json::from_value(value).unwrap();
            assert!(request.fallback_size().is_ok());
        }
        let minimal: ExportRequest = serde_json::from_str(
            r#"{"batchId":"batch","documents":[],"directoryId":"dir-1","format":"markdown"}"#,
        )
        .unwrap();
        assert_eq!(minimal.format, ExportFormat::Markdown);
        assert!(serde_json::from_str::<ExportRequest>(
            r#"{"batchId":"b","documents":[],"directoryId":"d","format":"docx"}"#
        )
        .is_err());
    }

    fn text_context(root: &Path, import: &Path, format: ExportFormat) -> ExportContext {
        ExportContext {
            directory: root.canonicalize().unwrap(),
            imports: HashMap::from([("selected".into(), import.canonicalize().unwrap())]),
            resources: HashMap::new(),
            size: (612.0, 792.0),
            format,
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    #[test]
    fn text_export_ignores_sources_and_renderer_geometry_and_preserves_input() {
        let root = tempfile::tempdir().unwrap();
        let import = root.path().join("report.json");
        let mut doc = unlocr::layout::parse_layout(
            "<PAGE><BLOCK>title<LEVEL2>[0,0,1,1]<FORK>Заголовок<PAGE><PAGE>Tail",
            612.0,
            792.0,
        );
        doc.pages[0].number = 42;
        doc.pages[0].width_pt = -10.0;
        doc.pages[0].height_pt = 0.0;
        doc.pages[0].source_image = Some("../never-read-source.pdf".into());
        doc.pages[0].blocks[0].resource = Some("/missing/image.png".into());
        doc.pages[0].blocks[0].bbox.as_mut().unwrap().x1 = 9999.0;
        let original = serde_json::to_vec(&doc).unwrap();
        fs::write(&import, &original).unwrap();
        // This mapping would fail immediately if attach_sources were called.
        let item = ExportItem {
            import_id: "selected".into(),
            sources: vec![SourceMapping {
                resource_id: "not-authorized".into(),
                page_index: usize::MAX,
                source_page: 0,
            }],
        };
        let md = text_context(root.path(), &import, ExportFormat::Markdown);
        let (first, _) = md.export(&item, &mut |_, _| {}).unwrap();
        assert_eq!(first.file_name().unwrap(), "report.ocr.md");
        let content = fs::read_to_string(&first).unwrap();
        assert!(content.contains("<!-- Page 42 -->\n\n## Заголовок"));
        assert!(content.contains("<!-- Page 2 -->\n\n<!-- Page 3 -->"));
        let repeated = md.export(&item, &mut |_, _| {}).unwrap().0;
        assert_eq!(repeated.file_name().unwrap(), "report.ocr-2.md");
        assert_eq!(fs::read_to_string(&first).unwrap(), content);
        let text = text_context(root.path(), &import, ExportFormat::Text);
        let (output, _) = text.export(&item, &mut |_, _| {}).unwrap();
        assert_eq!(output.file_name().unwrap(), "report.ocr.txt");
        assert_eq!(
            fs::read_to_string(output).unwrap(),
            "Заголовок\u{c}\u{c}Tail"
        );
        assert_eq!(fs::read(&import).unwrap(), original);
        assert!(text
            .export(
                &ExportItem {
                    import_id: "invented".into(),
                    sources: vec![]
                },
                &mut |_, _| {}
            )
            .is_err());
    }

    #[test]
    fn text_batch_is_independent_and_cancellation_leaves_no_partial_files() {
        let root = tempfile::tempdir().unwrap();
        let good = root.path().join("report.txt");
        let bad = root.path().join("bad.json");
        fs::write(&good, "<PAGE>A<PAGE><PAGE>B").unwrap();
        fs::write(&bad, "not json").unwrap();
        let mut context = text_context(root.path(), &good, ExportFormat::Text);
        context
            .imports
            .insert("bad".into(), bad.canonicalize().unwrap());
        let item = |id: &str| ExportItem {
            import_id: id.into(),
            sources: vec![],
        };
        let results: Vec<_> = ["bad", "selected"]
            .iter()
            .map(|id| context.export(&item(id), &mut |_, _| {}))
            .collect();
        assert!(results[0].is_err());
        assert_eq!(
            fs::read_to_string(&results[1].as_ref().unwrap().0).unwrap(),
            "A\u{c}\u{c}B"
        );
        let cancel = context.cancel.clone();
        let interrupted = context.export(&item("selected"), &mut |done, _| {
            if done == 1 {
                cancel.store(true, Ordering::Relaxed);
            }
        });
        assert!(interrupted.unwrap_err().contains("cancelled"));
        assert!(!root.path().join("report.ocr-2.txt").exists());
        assert!(context.write_text(&good, "not published").is_err());
        let files: Vec<_> = fs::read_dir(root.path()).unwrap().collect();
        assert_eq!(files.len(), 3); // Two inputs plus the one complete output.
    }

    #[test]
    fn concurrent_text_exports_publish_complete_unique_files_without_clobbering() {
        let root = tempfile::tempdir().unwrap();
        let import = root.path().join("report.md");
        fs::write(&import, "original layout").unwrap();
        let context = text_context(root.path(), &import, ExportFormat::Markdown);
        let barrier = std::sync::Barrier::new(8);
        let outputs = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..8)
                .map(|i| {
                    let context = &context;
                    let barrier = &barrier;
                    let import = &import;
                    scope.spawn(move || {
                        barrier.wait();
                        let text = format!("output {i}: {}", "Привет".repeat(1000));
                        let path = context.write_text(import, &text).unwrap();
                        assert_eq!(fs::read_to_string(&path).unwrap(), text);
                        path
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap())
                .collect::<HashSet<_>>()
        });
        assert_eq!(outputs.len(), 8);
        assert_eq!(fs::read_to_string(&import).unwrap(), "original layout");
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 9);
    }

    #[cfg(unix)]
    #[test]
    fn text_output_does_not_replace_dangling_symlinks() {
        let root = tempfile::tempdir().unwrap();
        let import = root.path().join("report.txt");
        fs::write(&import, "input").unwrap();
        let collision = root.path().join("report.ocr.txt");
        std::os::unix::fs::symlink(root.path().join("missing.txt"), &collision).unwrap();
        let context = text_context(root.path(), &import, ExportFormat::Text);
        let output = context.write_text(&import, "converted").unwrap();
        assert_eq!(output.file_name().unwrap(), "report.ocr-2.txt");
        assert!(collision
            .symlink_metadata()
            .unwrap()
            .file_type()
            .is_symlink());
    }

    #[test]
    fn exact_authorization_and_relative_references() {
        let root = tempfile::tempdir().unwrap();
        let image = root.path().join("image.png");
        let other = root.path().join("other.png");
        fs::write(&image, b"test").unwrap();
        fs::write(&other, b"test").unwrap();
        let allow = HashSet::from([image.canonicalize().unwrap()]);
        assert!(resource_reference(Path::new("image.png"), root.path(), &allow).is_ok());
        assert!(resource_reference(Path::new("other.png"), root.path(), &allow).is_err());
        assert!(resource_reference(Path::new("../image.png"), root.path(), &allow).is_err());
        assert!(authorized(&HashMap::new(), "invented").is_err());
    }

    #[test]
    fn output_names_never_reuse_existing_files() {
        let root = tempfile::tempdir().unwrap();
        let import = Path::new("report.md");
        let first = output_name(root.path(), import, ExportFormat::Pdf).unwrap();
        assert_eq!(first.file_name().unwrap(), "report.ocr.pdf");
        fs::write(first, b"keep").unwrap();
        let next = output_name(root.path(), import, ExportFormat::Pdf).unwrap();
        assert_eq!(next.file_name().unwrap(), "report.ocr-2.pdf");
        fs::write(next, b"keep too").unwrap();
        assert_eq!(
            output_name(root.path(), import, ExportFormat::Pdf)
                .unwrap()
                .file_name()
                .unwrap(),
            "report.ocr-3.pdf"
        );
    }

    #[test]
    fn batch_inputs_fail_independently_and_preserve_json_sizes() {
        let root = tempfile::tempdir().unwrap();
        let invalid = root.path().join("bad.json");
        let valid = root.path().join("good.json");
        fs::write(&invalid, r#"{"version":9,"pages":[]}"#).unwrap();
        let doc = unlocr::layout::parse_layout(
            "<PAGE><BLOCK>text[0,0,1000,1000]<FORK>Hello",
            612.0,
            792.0,
        );
        fs::write(&valid, serde_json::to_vec(&doc).unwrap()).unwrap();
        let results: Vec<_> = [&invalid, &valid]
            .into_iter()
            .map(|p| read_document(p, (595.0, 842.0), &HashSet::new()))
            .collect();
        assert!(results[0].is_err());
        assert_eq!(results[1].as_ref().unwrap().pages[0].width_pt, 612.0);
        assert!(page_size("a4", "landscape").unwrap().0 > 800.0);
    }

    #[test]
    fn batch_export_continues_after_error_repeats_without_overwrite_and_cancels() {
        let root = tempfile::tempdir().unwrap();
        let good = root.path().join("report.txt");
        let bad = root.path().join("bad.json");
        fs::write(&good, "<PAGE><BLOCK>text[0,0,1000,1000]<FORK>Hello").unwrap();
        fs::write(&bad, "not json").unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let context = ExportContext {
            directory: root.path().canonicalize().unwrap(),
            imports: HashMap::from([
                ("good".into(), good.canonicalize().unwrap()),
                ("bad".into(), bad.canonicalize().unwrap()),
            ]),
            resources: HashMap::new(),
            size: (612.0, 792.0),
            format: ExportFormat::Pdf,
            cancel: cancel.clone(),
        };
        let items: Vec<_> = ["bad", "good"]
            .into_iter()
            .map(|id| ExportItem {
                import_id: id.into(),
                sources: vec![],
            })
            .collect();
        let results: Vec<_> = items
            .iter()
            .map(|item| context.export(item, &mut |_, _| {}))
            .collect();
        assert!(results[0].is_err());
        let first = &results[1].as_ref().unwrap().0;
        let bytes = fs::read(first).unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
        let repeated = context.export(&items[1], &mut |_, _| {}).unwrap().0;
        assert_ne!(&repeated, first);
        assert_eq!(fs::read(first).unwrap(), bytes);
        cancel.store(true, Ordering::Relaxed);
        assert!(context.export(&items[1], &mut |_, _| {}).is_err());
        assert!(!root.path().join("report.ocr-3.pdf").exists());
    }

    #[test]
    fn source_image_mapping_sets_size_and_rejects_overlap_and_unknown_ids() {
        let root = tempfile::tempdir().unwrap();
        let image = root.path().join("source.png");
        // Only the image header is needed by the metadata adapter; the PDF
        // renderer independently validates/decodes crops when they are used.
        let mut header = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        header.extend_from_slice(&800u32.to_be_bytes());
        header.extend_from_slice(&1200u32.to_be_bytes());
        fs::write(&image, header).unwrap();
        let resources = HashMap::from([("image".into(), image.canonicalize().unwrap())]);
        let cancel = AtomicBool::new(false);
        let mut doc = unlocr::layout::parse_layout("<PAGE>Hello", 612.0, 792.0);
        let mapping = SourceMapping {
            resource_id: "image".into(),
            page_index: 0,
            source_page: 1,
        };
        attach_sources(
            &mut doc,
            std::slice::from_ref(&mapping),
            &resources,
            &cancel,
        )
        .unwrap();
        assert_eq!(
            (doc.pages[0].width_pt, doc.pages[0].height_pt),
            (600.0, 900.0)
        );
        assert_eq!(
            doc.pages[0].source_image,
            Some(image.canonicalize().unwrap())
        );
        assert!(attach_sources(
            &mut doc,
            &[mapping.clone(), mapping.clone()],
            &resources,
            &cancel
        )
        .is_err());
        let unknown = SourceMapping {
            resource_id: "not-selected".into(),
            ..mapping
        };
        assert!(attach_sources(&mut doc, &[unknown], &resources, &cancel).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn symlink_cannot_widen_selected_scope() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        let selected = root.path().join("selected.md");
        let secret = root.path().join("secret.md");
        fs::write(&selected, b"layout").unwrap();
        fs::write(&secret, b"secret").unwrap();
        let map = HashMap::from([("id".into(), selected.canonicalize().unwrap())]);
        fs::remove_file(&selected).unwrap();
        symlink(&secret, &selected).unwrap();
        assert!(authorized(&map, "id").is_err());
    }
}
