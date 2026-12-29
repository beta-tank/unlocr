//! Durable v1 document bundles. All stored layout paths are bundle-root relative.
//!
//! Request raw files are byte-for-byte assistant responses. Page raw files are
//! explicitly labelled derivatives, never substitutes for request provenance.
//! Logical exports carry UTF-8 byte source spans for each format independently.
use crate::layout::{format_logical_document, LogicalSourceSpan};
use crate::{Completeness, OcrOutput, ProcessingPlan, Res, ResultFormat};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};

#[derive(Serialize)]
struct Manifest<'a> {
    version: u32,
    source: &'a Option<crate::DocumentSource>,
    completeness: Completeness,
    stop_reason: Option<String>,
    expected_pages: usize,
    completed_pages: usize,
    plan: &'a Option<ProcessingPlan>,
    /// Additive v1 field: legacy/early outputs may have no execution snapshot.
    #[serde(skip_serializing_if = "Option::is_none")]
    execution: &'a Option<crate::ExecutionMetadata>,
    layout: &'static str,
    layout_available: bool,
    request_records: &'static str,
    requests: Vec<RawRequest<'a>>,
    derived_pages: Vec<DerivedPage>,
    resources: Vec<Resource>,
    logical_exports: Vec<LogicalFile<'a>>,
    source_spans: &'static str,
}

#[derive(Serialize)]
struct RawRequest<'a> {
    window_index: usize,
    source_pages: &'a [usize],
    path: String,
}

#[derive(Serialize)]
struct DerivedPage {
    source_page: usize,
    path: String,
    derivative: bool,
}

#[derive(Serialize)]
struct Resource {
    path: String,
    bytes: usize,
    sha256: String,
}

#[derive(Serialize)]
struct LogicalFile<'a> {
    format: &'static str,
    path: &'static str,
    source_spans: &'a [LogicalSourceSpan],
}

#[derive(Serialize)]
struct SourceSpans<'a> {
    version: u32,
    markdown: &'a [LogicalSourceSpan],
    text: &'a [LogicalSourceSpan],
}

/// Save `<stem>.document/` and return **every** saved file, including resources.
///
/// Sources and explicit block crops are copied while they still exist. Identical
/// resource bytes share one file; original geometry, page order (including blank
/// pages), IDs, and continuation edges are retained in `layout.json` (v1).
/// `logical.md` and `logical.txt` are derived via the shared logical converter.
/// `source-spans.json` and the manifest record each format's own source map.
/// Missing layout on an early failure is stored as an empty v1 document with
/// `layout_available: false`; no physical pages or successful status are invented.
///
/// All writes first finish in a sibling temporary directory. Publication reserves
/// the destination with `create_dir` (also rejecting existing files/symlinks), then
/// installs files without replacement, publishing `manifest.json` **last**. Until
/// the manifest appears the bundle is unpublished. Errors remove our published
/// files and the stage. Existing bundles are never replaced: choose a new stem.
/// Relative paths in the layout must be resolved against its bundle directory by
/// importers before PDF export. The input `out` is not modified.
pub fn write_document_artifacts(
    output_dir: &Path,
    stem: &str,
    out: &OcrOutput,
) -> Res<Vec<PathBuf>> {
    validate_stem(stem)?;
    let destination = output_dir.join(format!("{stem}.document"));
    reject_existing(&destination)?;
    fs::create_dir_all(output_dir)?;
    let stage = tempfile::Builder::new()
        .prefix(".unlocr-document-")
        .tempdir_in(output_dir)?;
    let mut files = Vec::new();
    let mut document = out.document.clone().unwrap_or_default();
    let mut resources = ResourceCopier::default();

    // Page sources first, so a crop referring to the same bytes reuses a stable
    // source-N name rather than depending on block traversal order.
    for page in &mut document.pages {
        if let Some(path) = &mut page.source_image {
            *path = resources.copy(stage.path(), path, "source", &mut files)?;
        }
    }
    for page in &mut document.pages {
        for block in &mut page.blocks {
            if let Some(path) = &mut block.resource {
                *path = resources.copy(stage.path(), path, "block", &mut files)?;
            }
        }
    }

    let mut requests = Vec::new();
    for record in &out.raw_responses {
        let path = format!("requests/window-{:04}.raw.txt", record.window_index);
        save(stage.path(), &path, record.raw.as_bytes(), &mut files)?;
        requests.push(RawRequest {
            window_index: record.window_index,
            source_pages: &record.source_pages,
            path,
        });
    }
    save_json(
        stage.path(),
        "request-records.json",
        &out.raw_responses,
        &mut files,
    )?;
    let mut derived_pages = Vec::new();
    for (number, raw) in &out.raw_pages {
        let path = format!("pages/page-{number}.raw.txt");
        save(stage.path(), &path, raw.as_bytes(), &mut files)?;
        derived_pages.push(DerivedPage {
            source_page: *number,
            path,
            derivative: true,
        });
    }

    let markdown = format_logical_document(&document, ResultFormat::Markdown)?;
    let text = format_logical_document(&document, ResultFormat::Text)?;
    save_json(stage.path(), "layout.json", &document, &mut files)?;
    save(
        stage.path(),
        "logical.md",
        markdown.text.as_bytes(),
        &mut files,
    )?;
    save(
        stage.path(),
        "logical.txt",
        text.text.as_bytes(),
        &mut files,
    )?;
    save_json(
        stage.path(),
        "source-spans.json",
        &SourceSpans {
            version: 1,
            markdown: &markdown.source_spans,
            text: &text.source_spans,
        },
        &mut files,
    )?;
    let (completeness, stop_reason) = saved_status(out);
    let manifest = Manifest {
        version: 1,
        source: &out.source,
        completeness,
        stop_reason,
        expected_pages: out.expected_pages,
        completed_pages: out.completed_pages,
        plan: &out.plan,
        execution: &out.execution,
        layout: "layout.json",
        layout_available: out.document.is_some(),
        request_records: "request-records.json",
        requests,
        derived_pages,
        resources: resources.records,
        logical_exports: vec![
            LogicalFile {
                format: "markdown",
                path: "logical.md",
                source_spans: &markdown.source_spans,
            },
            LogicalFile {
                format: "text",
                path: "logical.txt",
                source_spans: &text.source_spans,
            },
        ],
        source_spans: "source-spans.json",
    };
    // Last in the publication list, after every file that metadata references.
    save_json(stage.path(), "manifest.json", &manifest, &mut files)?;
    publish(stage.path(), &destination, &files)
}

fn validate_stem(stem: &str) -> Res<()> {
    let mut components = Path::new(stem).components();
    if stem.is_empty()
        || stem.contains(['/', '\\', ':', '\0'])
        || !matches!(components.next(), Some(Component::Normal(_)))
        || components.next().is_some()
        || stem.ends_with(['.', ' '])
    {
        return Err(format!(
            "invalid document output stem {stem:?}: choose a single normal path component"
        )
        .into());
    }
    Ok(())
}

fn already_exists(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!(
            "document output already exists: {}; choose a new stem",
            path.display()
        ),
    )
}

fn reject_existing(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(_) => Err(already_exists(path)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn save(stage: &Path, relative: &str, bytes: &[u8], files: &mut Vec<PathBuf>) -> Res<()> {
    let path = stage.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    files.push(PathBuf::from(relative));
    Ok(())
}

fn save_json(
    stage: &Path,
    relative: &str,
    value: &impl Serialize,
    files: &mut Vec<PathBuf>,
) -> Res<()> {
    save(stage, relative, &serde_json::to_vec_pretty(value)?, files)
}

#[derive(Default)]
struct ResourceCopier {
    paths: HashMap<PathBuf, PathBuf>,
    digests: HashMap<[u8; 32], PathBuf>,
    records: Vec<Resource>,
    sources: usize,
    blocks: usize,
}

impl ResourceCopier {
    fn copy(
        &mut self,
        stage: &Path,
        source: &Path,
        kind: &str,
        files: &mut Vec<PathBuf>,
    ) -> Res<PathBuf> {
        let canonical = source.canonicalize().map_err(|error| {
            io::Error::new(
                error.kind(),
                format!(
                    "cannot save document resource {}: {error}",
                    source.display()
                ),
            )
        })?;
        if let Some(relative) = self.paths.get(&canonical) {
            return Ok(relative.clone());
        }
        let bytes = fs::read(&canonical)?;
        let digest: [u8; 32] = Sha256::digest(&bytes).into();
        if let Some(relative) = self.digests.get(&digest) {
            self.paths.insert(canonical, relative.clone());
            return Ok(relative.clone());
        }
        // Preserve image bytes and format; a JPEG input must not be renamed PNG.
        let extension = canonical
            .extension()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric()))
            .unwrap_or("png")
            .to_ascii_lowercase();
        let index = if kind == "source" {
            &mut self.sources
        } else {
            &mut self.blocks
        };
        let relative = format!("resources/{kind}-{index:04}.{extension}");
        save(stage, &relative, &bytes, files)?;
        *index += 1;
        self.records.push(Resource {
            path: relative.clone(),
            bytes: bytes.len(),
            sha256: format!("{:x}", Sha256::digest(&bytes)),
        });
        let relative = PathBuf::from(relative);
        self.paths.insert(canonical, relative.clone());
        self.digests.insert(digest, relative.clone());
        Ok(relative)
    }
}

// Never upgrade the reported status. Also guard against default/legacy Complete
// constructors paired with a partial count, stopped request, or stop reason.
fn saved_status(out: &OcrOutput) -> (Completeness, Option<String>) {
    let reason = out.stop_reason.clone().or_else(|| {
        if out.completed_pages != out.expected_pages {
            Some("source_page_count_mismatch".into())
        } else {
            out.raw_responses
                .iter()
                .find(|r| {
                    !r.complete
                        || r.stop_reason.is_some()
                        || r.finish_reason.as_deref() == Some("length")
                })
                .map(|r| {
                    r.stop_reason
                        .clone()
                        .or_else(|| r.finish_reason.clone().filter(|s| s != "stop"))
                        .unwrap_or_else(|| "incomplete_request".into())
                })
        }
    });
    let status = if out.completeness == Completeness::Complete && reason.is_some() {
        if out.completed_pages == 0 {
            Completeness::Failed
        } else {
            Completeness::Incomplete
        }
    } else {
        out.completeness
    };
    (status, reason)
}

// Reserve the final name atomically: std::fs::rename alone can replace an existing
// empty directory on Unix. Hard links install only new files, without replacement.
// A consumer recognizes the bundle only after the last link (manifest) succeeds.
fn publish(stage: &Path, destination: &Path, files: &[PathBuf]) -> Res<Vec<PathBuf>> {
    fs::create_dir(destination).map_err(|error| {
        if error.kind() == io::ErrorKind::AlreadyExists {
            already_exists(destination)
        } else {
            error
        }
    })?;
    let mut publication = Publication {
        files: Vec::new(),
        directories: vec![destination.to_path_buf()],
        committed: false,
    };
    for relative in files {
        let path = destination.join(relative);
        if let Some(parent) = path.parent() {
            if parent != destination && !publication.directories.iter().any(|p| p == parent) {
                fs::create_dir(parent)?;
                publication.directories.push(parent.to_path_buf());
            }
        }
        fs::hard_link(stage.join(relative), &path)?;
        publication.files.push(path);
    }
    publication.committed = true;
    Ok(std::mem::take(&mut publication.files))
}

struct Publication {
    files: Vec<PathBuf>,
    directories: Vec<PathBuf>,
    committed: bool,
}

impl Drop for Publication {
    fn drop(&mut self) {
        if !self.committed {
            for path in self.files.iter().rev() {
                let _ = fs::remove_file(path);
            }
            for path in self.directories.iter().rev() {
                // Never recursively delete a destination: leave unknown files.
                let _ = fs::remove_dir(path);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{BoundingBox, LayoutBlock, LayoutDocument, LayoutPage};
    use crate::{ProcessingMode, RequestRecord};
    use serde_json::{json, Value};

    fn block(id: usize, content: &str) -> LayoutBlock {
        LayoutBlock {
            id,
            kind: "text".into(),
            level: None,
            bbox: Some(BoundingBox {
                x1: 10.0,
                y1: 10.0,
                x2: 900.0,
                y2: 400.0,
            }),
            content: content.into(),
            continuation_of: None,
            resource: None,
        }
    }

    fn output() -> OcrOutput {
        let raw = "<PAGE>\r\n<BLOCK>text [1,2,3,4]<FORK>  café 文\r\n<PAGE>\r\n";
        let mut continued = block(2, "world");
        continued.continuation_of = Some(1);
        let pages = [
            (5, vec![block(1, "Hello")]),
            (6, vec![]),
            (9, vec![continued]),
        ]
        .into_iter()
        .map(|(number, blocks)| LayoutPage {
            number,
            width_pt: 400.0,
            height_pt: 500.0,
            raw: String::new(),
            blocks,
            source_image: None,
        })
        .collect();
        OcrOutput {
            raw_responses: vec![RequestRecord {
                window_index: 0,
                source_pages: vec![5, 6, 9],
                raw: raw.into(),
                finish_reason: Some("stop".into()),
                usage: Some(json!({"completion_tokens": 12})),
                complete: true,
                stop_reason: None,
            }],
            raw_pages: vec![
                (5, "  café 文\r\n".into()),
                (6, String::new()),
                (9, "world".into()),
            ],
            document: Some(LayoutDocument {
                version: 1,
                pages,
                diagnostics: vec![],
            }),
            expected_pages: 3,
            completed_pages: 3,
            ..Default::default()
        }
    }

    fn read_json(path: &Path) -> Value {
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }

    fn all_files(root: &Path) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        for entry in fs::read_dir(root).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                paths.extend(all_files(&path));
            } else {
                paths.push(path);
            }
        }
        paths.sort();
        paths
    }

    #[test]
    fn exact_raw_bytes_layout_and_both_source_maps() {
        let dir = tempfile::tempdir().unwrap();
        let mut out = output();
        out.plan = Some(ProcessingPlan {
            requested: ProcessingMode::Document,
            effective: ProcessingMode::Document,
            reason: "experimental".into(),
            windows: vec![],
            estimated: true,
            context_limit: 32768,
            profile: crate::server::ProtocolProfile::PinnedLlama,
            verified: false,
        });
        let mut written = write_document_artifacts(dir.path(), "document", &out).unwrap();
        let root = dir.path().join("document.document");
        written.sort();
        assert_eq!(written, all_files(&root));
        assert_eq!(
            fs::read(root.join("requests/window-0000.raw.txt")).unwrap(),
            out.raw_responses[0].raw.as_bytes()
        );
        assert_eq!(
            read_json(&root.join("request-records.json")),
            serde_json::to_value(&out.raw_responses).unwrap()
        );
        for (number, raw) in &out.raw_pages {
            assert_eq!(
                fs::read(root.join(format!("pages/page-{number}.raw.txt"))).unwrap(),
                raw.as_bytes()
            );
        }
        assert_eq!(
            read_json(&root.join("layout.json")),
            serde_json::to_value(out.document.as_ref().unwrap()).unwrap()
        );
        let manifest = read_json(&root.join("manifest.json"));
        assert_eq!(manifest["version"], 1);
        assert!(
            manifest.get("execution").is_none(),
            "legacy output remains readable"
        );
        assert_eq!(manifest["completeness"], "complete");
        assert_eq!(manifest["plan"], serde_json::to_value(&out.plan).unwrap());
        assert_eq!(manifest["derived_pages"][1]["derivative"], true);
        assert_eq!(
            fs::read_to_string(root.join("logical.md")).unwrap(),
            "Hello world"
        );
        assert_eq!(
            fs::read_to_string(root.join("logical.txt")).unwrap(),
            "Hello world"
        );
        let spans = read_json(&root.join("source-spans.json"));
        for (index, format) in ["markdown", "text"].into_iter().enumerate() {
            assert_eq!(
                spans[format],
                manifest["logical_exports"][index]["source_spans"]
            );
            let entries = spans[format].as_array().unwrap();
            assert_eq!(entries.len(), 3);
            assert_eq!(entries[0]["blockIds"], json!([1]));
            assert_eq!(entries[1]["sourcePage"], 6);
            assert!(entries[1]["outputGroup"].is_null());
            assert_eq!(entries[2]["blockIds"], json!([2]));
        }
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn execution_manifest_preserves_safe_settings_and_explicit_remote_unknowns() {
        use crate::server::{ImageOcr, ProtocolProfile, RemoteEndpoint, SglangOcr2Config};
        let dir = tempfile::tempdir().unwrap();
        for (i, profile) in [
            ProtocolProfile::GenericOpenAi,
            ProtocolProfile::PinnedLlama,
            ProtocolProfile::SglangOcr2,
        ]
        .into_iter()
        .enumerate()
        {
            let endpoint = RemoteEndpoint {
                base_url: "https://url-user:url-password@example.test/path-token?api_key=query-token#fragment-token".into(),
                api_key: Some("bearer-secret".into()),
                model: Some("configured-served-name".into()),
                profile,
                sglang: Some(SglangOcr2Config {
                    custom_logit_processor: "opaque-wheel-processor-artifact".into(),
                    processor_revision: "configured-wheel-revision".into(),
                    crop_mode: false,
                    max_page_tokens: 20000,
                }),
            };
            let opts = crate::OcrOptions {
                passwords: vec!["pdf-open-secret".into()],
                model_dir: Some(PathBuf::from("private-cache-path")),
                prompt: "Custom instruction.\nKeep tables.".into(),
                quant: "configured-only-custom-quant".into(),
                dpi: 300,
                max_tokens: 1000,
                max_output_tokens: Some(4000),
                pages_per_request: Some(3),
                temperature: Some(0.25),
                repeat_penalty: Some(1.3),
                dry_multiplier: Some(1.0),
                dry_penalty_last_n: Some(-1),
                // These local-only options must not become remote vision policy.
                image_max_tokens: Some(273),
                chat_template: Some("inert-local-template".into()),
                ..Default::default()
            };
            let request = crate::server::image_request(
                &opts.prompt,
                "data:image/png;base64,AA==",
                1000,
                opts.temperature,
                opts.repeat_penalty,
                opts.dry_multiplier,
                opts.dry_base,
                opts.dry_allowed_length,
                opts.dry_penalty_last_n,
            );
            let mut out = output();
            let mut execution = opts.execution_metadata(
                endpoint.capabilities(),
                endpoint.document_provenance(),
                true,
            );
            execution.windows.push(crate::WindowGeneration {
                window_index: 0,
                source_pages: vec![5],
                max_output_tokens: 1000,
                parameters: endpoint.document_generation_parameters(&request).unwrap(),
            });
            out.execution = Some(execution);
            let stem = format!("safe-{i}");
            write_document_artifacts(dir.path(), &stem, &out).unwrap();
            let root = dir.path().join(format!("{stem}.document"));
            let manifest = read_json(&root.join("manifest.json"));
            let execution = &manifest["execution"];
            assert_eq!(execution["application_version"], env!("CARGO_PKG_VERSION"));
            assert_eq!(execution["prompt"], opts.prompt);
            assert_eq!(execution["rasterization_dpi"], 300);
            assert_eq!(execution["max_tokens_per_page"], 1000);
            assert_eq!(execution["max_output_tokens_per_request"], 4000);
            assert_eq!(execution["pages_per_request"], 3);
            assert_eq!(
                execution["configured_quant"],
                "configured-only-custom-quant"
            );
            assert_eq!(
                execution["capabilities"]["profile"],
                serde_json::to_value(profile).unwrap()
            );
            assert_eq!(execution["capabilities"]["verified"], false);
            let backend = &execution["backend"];
            assert_eq!(backend["kind"], "remote");
            assert_eq!(backend["configured_model"], "configured-served-name");
            for unknown in [
                "model_revision",
                "engine_revision",
                "engine_library",
                "model_sha256",
                "projector_sha256",
                "engine_sha256",
                "managed_engine",
                "local_startup",
            ] {
                assert!(backend[unknown].is_null(), "{profile:?}: {unknown}");
            }
            assert!(execution["capabilities"]["pinned_image_max_tokens"].is_null());
            let parameters = &execution["windows"][0]["parameters"];
            assert_eq!(parameters["max_tokens"], 1000);
            assert_eq!(parameters["temperature"], 0.25);
            if profile == ProtocolProfile::PinnedLlama {
                assert_eq!(parameters["repeat_penalty"], json!(1.3f32));
                assert_eq!(parameters["dry_multiplier"], 1.0);
                assert_eq!(parameters["dry_allowed_length"], 4);
                assert_eq!(parameters["dry_penalty_last_n"], 32768);
                assert!(
                    parameters.get("dry_base").is_none(),
                    "server default remains unknown"
                );
            } else {
                assert!(parameters.get("dry_multiplier").is_none());
                assert!(parameters.get("repeat_penalty").is_none());
            }
            if profile == ProtocolProfile::SglangOcr2 {
                assert_eq!(
                    backend["sglang"]["processor_revision"],
                    "configured-wheel-revision"
                );
                assert_eq!(
                    backend["sglang"]["custom_logit_processor"],
                    "opaque-wheel-processor-artifact"
                );
                assert_eq!(backend["sglang"]["crop_mode"], false);
                assert_eq!(parameters["images_config"]["crop_mode"], false);
                assert_eq!(parameters["custom_params"]["max_page_tokens"], 20000);
                assert_eq!(parameters["custom_params"]["window_size"], 128);
            } else {
                assert!(backend["sglang"].is_null());
            }
            let saved = manifest.to_string();
            for secret in [
                "url-user",
                "url-password",
                "path-token",
                "query-token",
                "fragment-token",
                "bearer-secret",
                "pdf-open-secret",
                "private-cache-path",
                "inert-local-template",
                "passwords",
                "api_key",
                "base_url",
            ] {
                assert!(!saved.contains(secret), "manifest leaked {secret}");
            }
            assert_eq!(
                fs::read(root.join("requests/window-0000.raw.txt")).unwrap(),
                out.raw_responses[0].raw.as_bytes()
            );
            let decoded: crate::ExecutionMetadata =
                serde_json::from_value(execution.clone()).unwrap();
            assert_eq!(decoded.windows[0].max_output_tokens, 1000);
        }
    }

    #[test]
    fn copied_deduplicated_resources_reexport_after_sources_deleted() {
        let sources = tempfile::tempdir().unwrap();
        let source = sources.path().join("page.png");
        let duplicate = sources.path().join("duplicate.png");
        let crop = sources.path().join("crop.png");
        image::RgbImage::from_pixel(20, 20, image::Rgb([255, 0, 0]))
            .save(&source)
            .unwrap();
        fs::copy(&source, &duplicate).unwrap();
        image::RgbImage::from_pixel(5, 5, image::Rgb([0, 0, 255]))
            .save(&crop)
            .unwrap();
        let mut out = output();
        let doc = out.document.as_mut().unwrap();
        doc.pages[0].source_image = Some(source.clone());
        doc.pages[1].source_image = Some(duplicate);
        doc.pages[2].source_image = Some(source.clone());
        let mut cropped = block(3, "");
        cropped.kind = "image".into();
        cropped.resource = Some(crop.clone());
        doc.pages[0].blocks.push(cropped);
        let mut from_source = block(4, "");
        from_source.kind = "image".into();
        doc.pages[2].blocks.push(from_source);
        let mut shared_crop = block(5, "");
        shared_crop.kind = "image".into();
        shared_crop.resource = Some(source.clone());
        doc.pages[2].blocks.push(shared_crop);
        let dir = tempfile::tempdir().unwrap();
        let written = write_document_artifacts(dir.path(), "saved", &out).unwrap();
        let root = dir.path().join("saved.document");
        assert_eq!(
            fs::read(root.join("resources/source-0000.png")).unwrap(),
            fs::read(&source).unwrap()
        );
        assert_eq!(
            fs::read(root.join("resources/block-0000.png")).unwrap(),
            fs::read(&crop).unwrap()
        );
        assert_eq!(fs::read_dir(root.join("resources")).unwrap().count(), 2);
        let mut saved: LayoutDocument =
            serde_json::from_slice(&fs::read(root.join("layout.json")).unwrap()).unwrap();
        assert_eq!(saved.pages[0].source_image, saved.pages[1].source_image);
        assert_eq!(saved.pages[2].blocks[0].continuation_of, Some(1));
        assert!(saved.pages[1].blocks.is_empty());
        assert_eq!(
            out.document.as_ref().unwrap().pages[0]
                .source_image
                .as_ref(),
            Some(&source)
        );
        let manifest = read_json(&root.join("manifest.json"));
        for resource in manifest["resources"].as_array().unwrap() {
            let path = root.join(resource["path"].as_str().unwrap());
            assert!(written.contains(&path));
            let bytes = fs::read(path).unwrap();
            assert_eq!(resource["sha256"], format!("{:x}", Sha256::digest(&bytes)));
            assert_eq!(resource["bytes"], bytes.len());
        }
        sources.close().unwrap();
        for page in &mut saved.pages {
            for path in page
                .source_image
                .iter_mut()
                .chain(page.blocks.iter_mut().filter_map(|b| b.resource.as_mut()))
            {
                assert!(path.is_relative());
                *path = root.join(&*path);
                assert!(written.contains(path));
            }
        }
        assert!(
            crate::layout::format_layout_document(&saved, ResultFormat::Text)
                .unwrap()
                .contains('\u{000c}')
        );
        assert_eq!(
            format_logical_document(&saved, ResultFormat::Markdown)
                .unwrap()
                .text,
            fs::read_to_string(root.join("logical.md")).unwrap()
        );
        let (pdf, _) = crate::pdf_export::render_pdf(&saved, &|| false, &mut |_, _| {}).unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
    }

    #[test]
    fn partial_and_failed_metadata_are_never_upgraded() {
        let dir = tempfile::tempdir().unwrap();
        for (index, status) in [Completeness::Incomplete, Completeness::Failed]
            .into_iter()
            .enumerate()
        {
            let mut out = output();
            out.completeness = status;
            out.stop_reason = Some("length".into());
            out.completed_pages = 1;
            write_document_artifacts(dir.path(), &format!("partial-{index}"), &out).unwrap();
            let manifest = read_json(
                &dir.path()
                    .join(format!("partial-{index}.document/manifest.json")),
            );
            assert_eq!(
                manifest["completeness"],
                serde_json::to_value(status).unwrap()
            );
            assert_eq!(manifest["stop_reason"], "length");
            assert_eq!(manifest["expected_pages"], 3);
            assert_eq!(manifest["completed_pages"], 1);
        }
        let mut out = output();
        out.raw_responses[0].complete = false;
        out.raw_responses[0].finish_reason = Some("length".into());
        write_document_artifacts(dir.path(), "truncated", &out).unwrap();
        let manifest = read_json(&dir.path().join("truncated.document/manifest.json"));
        assert_eq!(manifest["completeness"], "incomplete");
        assert_eq!(manifest["stop_reason"], "length");
        let failed = OcrOutput {
            completeness: Completeness::Failed,
            stop_reason: Some("cancelled".into()),
            expected_pages: 9,
            ..Default::default()
        };
        write_document_artifacts(dir.path(), "early", &failed).unwrap();
        let manifest = read_json(&dir.path().join("early.document/manifest.json"));
        assert_eq!(manifest["completeness"], "failed");
        assert_eq!(manifest["layout_available"], false);
        assert_eq!(
            read_json(&dir.path().join("early.document/layout.json"))["pages"],
            json!([])
        );
    }

    #[test]
    fn existing_outputs_and_traversal_are_rejected_without_changes() {
        let dir = tempfile::tempdir().unwrap();
        for stem in [
            "",
            ".",
            "..",
            "../escape",
            "a/b",
            "a\\b",
            "/absolute",
            "C:drive",
            "a/",
            "nul\0",
        ] {
            assert!(
                write_document_artifacts(dir.path(), stem, &output()).is_err(),
                "accepted {stem:?}"
            );
        }
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        let existing = dir.path().join("existing.document");
        fs::create_dir(&existing).unwrap();
        fs::write(existing.join("unknown.txt"), b"user work").unwrap();
        let err = write_document_artifacts(dir.path(), "existing", &output()).unwrap_err();
        assert!(err.to_string().contains("choose a new stem"));
        assert_eq!(
            fs::read(existing.join("unknown.txt")).unwrap(),
            b"user work"
        );
        fs::write(dir.path().join("file.document"), b"user file").unwrap();
        assert!(write_document_artifacts(dir.path(), "file", &output()).is_err());
        assert_eq!(
            fs::read(dir.path().join("file.document")).unwrap(),
            b"user file"
        );
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn missing_resource_and_write_failures_leave_no_published_bundle_or_stage() {
        let dir = tempfile::tempdir().unwrap();
        let mut out = output();
        out.document.as_mut().unwrap().pages[0].source_image = Some(dir.path().join("missing.png"));
        assert!(write_document_artifacts(dir.path(), "missing", &out)
            .unwrap_err()
            .to_string()
            .contains("resource"));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        out = output();
        out.document.as_mut().unwrap().pages[0].blocks[0].resource =
            Some(dir.path().join("missing-crop.png"));
        assert!(write_document_artifacts(dir.path(), "crop", &out).is_err());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        // Duplicate destinations cause a real create_new failure after raw writes.
        out = output();
        out.raw_pages.push(out.raw_pages[0].clone());
        assert!(write_document_artifacts(dir.path(), "duplicate", &out).is_err());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        let not_directory = dir.path().join("file");
        fs::write(&not_directory, b"untouched").unwrap();
        assert!(write_document_artifacts(&not_directory, "write-error", &output()).is_err());
        assert_eq!(fs::read(&not_directory).unwrap(), b"untouched");
    }

    #[test]
    fn failed_publication_rolls_back_files_and_never_publishes_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let stage = tempfile::tempdir_in(dir.path()).unwrap();
        fs::write(stage.path().join("layout.json"), b"layout").unwrap();
        let destination = dir.path().join("failed.document");
        assert!(publish(
            stage.path(),
            &destination,
            &[
                "layout.json".into(),
                "missing.raw.txt".into(),
                "manifest.json".into()
            ]
        )
        .is_err());
        assert!(!destination.exists());
    }

    #[test]
    fn concurrent_writers_never_replace_an_existing_bundle() {
        let dir = tempfile::tempdir().unwrap();
        let results = std::thread::scope(|scope| {
            let first = scope.spawn(|| {
                write_document_artifacts(dir.path(), "race", &output()).map_err(|e| e.to_string())
            });
            let second = scope.spawn(|| {
                write_document_artifacts(dir.path(), "race", &output()).map_err(|e| e.to_string())
            });
            [first.join().unwrap(), second.join().unwrap()]
        });
        assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
        assert_eq!(
            read_json(&dir.path().join("race.document/manifest.json"))["completeness"],
            "complete"
        );
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
