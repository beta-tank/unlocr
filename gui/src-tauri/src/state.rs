// Shared app state for the unlocr GUI backend. The command handlers live in the
// `cmd_*` modules; this module holds the managed state they all touch (the warm
// model, the resolved pdftoppm, and the cancel flag).

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;

use unlocr::server::{RemoteEndpoint, Server};

/// Applied load-time configuration only. Never include API keys or URL credentials.
#[derive(Clone, Debug, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EffectiveModelConfig {
    pub mode: String,
    pub quant: Option<String>,
    pub model: Option<String>,
    pub base_url: Option<String>,
    pub model_file: Option<String>,
    pub mmproj_file: Option<String>,
    /// Selected overrides, distinct from the resolved managed-cache file paths.
    pub mmproj_override: Option<String>,
    pub llama_bin_override: Option<String>,
    pub image_max_tokens: Option<u32>,
    /// None means the embedded GGUF template (or server-managed on remote).
    pub chat_template: Option<String>,
    pub vision_mode: Option<String>,
    pub remote_profile: unlocr::server::ProtocolProfile,
    pub protocol_verified: bool,
    pub sglang: Option<unlocr::server::SglangOcr2Config>,
    /// Exact local file identity. Remote engine/model revisions are unknown
    /// unless supplied by a version-matched profile; never infer them from URL.
    pub model_sha256: Option<String>,
    pub projector_sha256: Option<String>,
    pub engine_sha256: Option<String>,
    pub engine_path: Option<String>,
}

/// Strip credentials, query parameters, and fragments from display/history URLs.
pub(crate) fn public_endpoint_url(raw: &str) -> String {
    match tauri::Url::parse(raw) {
        Ok(mut url) => {
            let _ = url.set_username("");
            let _ = url.set_password(None);
            url.set_query(None);
            url.set_fragment(None);
            url.to_string().trim_end_matches('/').to_string()
        }
        Err(_) => String::new(),
    }
}

/// A loaded inference backend: a long-lived local llama-server (held so its model
/// stays warm in RAM until unloaded) or a remote OpenAI-compatible endpoint.
/// `Backend` is the litellm-style "loaded model" the Run gate checks for.
pub(crate) enum Backend {
    Local(Server),
    Remote(RemoteEndpoint),
}

/// The currently loaded model plus a human label for the status badge.
pub(crate) struct LoadedModel {
    pub(crate) backend: Backend,
    /// "Unlimited-OCR-2 Q8_0" for local, the base URL for remote.
    pub(crate) label: String,
    /// "local" | "remote", echoed to the frontend for the badge.
    pub(crate) mode: String,
    pub(crate) effective_config: EffectiveModelConfig,
}

/// App-wide state managed by Tauri. `model` is None until Load succeeds (Run is
/// gated on it); dropping the `Server` inside it kills llama-server and frees RAM.
/// `pdftoppm` is resolved at load time because rasterization is always local, even
/// when inference is remote.
#[derive(Default)]
pub(crate) struct AppState {
    // ponytail: one Mutex held across a whole run serializes runs. Fine for a
    // single-user desktop app; split into a server pool if concurrent runs matter.
    pub(crate) model: Mutex<Option<LoadedModel>>,
    pub(crate) pdftoppm: Mutex<Option<PathBuf>>,
    // Set true by `stop_ocr` to abort an in-flight run; reset at the start of each
    // run. The HTTP client polls it during connection/streaming and closes only
    // the active request, keeping the local server and its model alive.
    pub(crate) cancel: AtomicBool,
    // Last time the model was loaded or a run finished, for the idle-unload watcher
    // (lib.rs): it drops the warm model after the configured idle window to reclaim
    // the GGUF RAM. None until first load (treated as "no model / not idle"). Option
    // keeps the Default derive (Instant has no Default). Never held across a run.
    pub(crate) last_used: Mutex<Option<std::time::Instant>>,
    // Canonicalized output paths this session's runs wrote. `read_text_file` only
    // serves files in this set (plus those recorded in the job store), so the
    // review pane's read scope is backend-derived, not supplied by the renderer:
    // a compromised webview cannot point it at an arbitrary .md on disk.
    pub(crate) read_allow: Mutex<HashSet<PathBuf>>,
    // Cached canonical job-store `output_path`s. Building it needs a DB query plus
    // one `canonicalize` per output, so it is computed once and invalidated
    // (`invalidate_job_outputs`) on every job insert/update/delete/clear. `None`
    // means "stale, rebuild". Without this, every review-pane read re-scanned the
    // whole jobs table and re-stat'd every output.
    pub(crate) job_output_cache: Mutex<Option<HashSet<PathBuf>>>,
    // Sibling files `export_markdown` wrote this session (e.g. report.docx). An
    // export may overwrite a file in THIS set (a re-export of the same format) but
    // must refuse a pre-existing file NOT in it, so exporting cannot silently
    // clobber an unrelated same-named file the user owns.
    pub(crate) exported_paths: Mutex<HashSet<PathBuf>>,
}

impl AppState {
    /// Mark the cached job-output allowlist stale. Call after any change to the
    /// jobs table (start/finish/delete/clear/reconcile) so the next read rebuilds.
    pub(crate) fn invalidate_job_outputs(&self) {
        if let Ok(mut g) = self.job_output_cache.lock() {
            *g = None;
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn endpoint_snapshot_excludes_url_secrets() {
        assert_eq!(
            super::public_endpoint_url("https://user:secret@example.com:8080/api?key=secret#token"),
            "https://example.com:8080/api"
        );
        assert_eq!(super::public_endpoint_url("not a URL with secret"), "");
    }
}
