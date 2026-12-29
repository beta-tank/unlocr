use crate::Res;
use std::time::Duration;

mod document;
#[cfg(test)]
mod document_tests;
mod local;
mod remote;
#[cfg(test)]
mod tests;
mod transport;

pub use document::{
    BackendCapabilities, BackendKind, BackendProvenance, DocumentOcrResult, GenerationOptions,
    LocalStartup, ManagedEngineIdentity, OcrRequest, PageInput, ProtocolProfile, SglangOcr2Config,
};
pub use local::Server;
pub use remote::RemoteEndpoint;

/// Fixed local context size, also used for whole-context DRY scans.
pub const LOCAL_CONTEXT_SIZE: i32 = 32768;
pub(crate) const HEALTH_TIMEOUT: Duration = Duration::from_secs(180);

pub(crate) fn block_on<F: std::future::Future>(future: F) -> F::Output {
    match tokio::runtime::Handle::try_current() {
        Ok(handle) => handle.block_on(future),
        Err(_) => tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("Failed to build tokio runtime")
            .block_on(future),
    }
}

/// Grab a free port by binding to :0 and immediately releasing it.
pub fn free_port() -> Res<u16> {
    Ok(std::net::TcpListener::bind("127.0.0.1:0")?
        .local_addr()?
        .port())
}

/// Legacy single-page result. `truncated` means finish_reason == "length".
#[derive(Clone, Debug)]
pub struct OcrResult {
    pub text: String,
    pub truncated: bool,
}

/// Single-image compatibility API, extended with ordered document requests.
pub trait ImageOcr {
    #[allow(clippy::too_many_arguments)]
    fn ocr_image(
        &self,
        prompt: &str,
        data_uri: &str,
        max_tokens: u32,
        temperature: Option<f32>,
        repeat_penalty: Option<f32>,
        dry_multiplier: Option<f32>,
        dry_base: Option<f32>,
        dry_allowed_length: Option<u32>,
        dry_penalty_last_n: Option<i32>,
    ) -> Res<OcrResult>;

    #[allow(clippy::too_many_arguments)]
    fn ocr_image_stream(
        &self,
        prompt: &str,
        data_uri: &str,
        max_tokens: u32,
        temperature: Option<f32>,
        repeat_penalty: Option<f32>,
        dry_multiplier: Option<f32>,
        dry_base: Option<f32>,
        dry_allowed_length: Option<u32>,
        dry_penalty_last_n: Option<i32>,
        on_token: &mut dyn FnMut(&str) -> bool,
        should_cancel: &dyn Fn() -> bool,
    ) -> Res<OcrResult> {
        let _ = (on_token, should_cancel);
        self.ocr_image(
            prompt,
            data_uri,
            max_tokens,
            temperature,
            repeat_penalty,
            dry_multiplier,
            dry_base,
            dry_allowed_length,
            dry_penalty_last_n,
        )
    }

    fn capabilities(&self) -> BackendCapabilities {
        BackendCapabilities::default()
    }

    /// Unknown by default: a selected profile alone proves no file/build identity.
    fn document_provenance(&self) -> BackendProvenance {
        BackendProvenance::default()
    }

    /// Effective generation fields when known by this adapter. Legacy adapters
    /// cannot establish which fields their implementation sends to the engine.
    fn document_generation_parameters(
        &self,
        _request: &OcrRequest,
    ) -> Res<Option<serde_json::Value>> {
        Ok(None)
    }

    /// Serialized wire size for the executor's actual payload-limit check.
    /// Built-in backends measure their full profile-specific HTTP JSON, including
    /// opaque processor bytes. Legacy adapters have no known wire envelope and
    /// retain a conservative allowance around their serialized core request.
    fn document_payload_bytes(&self, request: &OcrRequest, _streaming: bool) -> Res<usize> {
        document::json_bytes(request)?
            .checked_add(64 * 1024)
            .ok_or_else(|| "serialized payload size overflow".into())
    }

    /// Default adapter rejects N != 1 rather than silently running independent pages.
    /// Request/protocol validation returns Err. Operational failures return an
    /// incomplete result with raw assistant text and stop_reason, including before
    /// the first token. Legacy implementations cannot prove a natural finish and
    /// therefore report legacy_finish_unknown on otherwise successful adaptation.
    fn ocr_document(&self, request: &OcrRequest) -> Res<DocumentOcrResult> {
        let page = document::single_page(request)?;
        let g = &request.generation;
        Ok(
            match self.ocr_image(
                &request.prompt,
                &page.data_uri,
                g.max_output_tokens,
                g.temperature,
                g.repeat_penalty,
                g.dry_multiplier,
                g.dry_base,
                g.dry_allowed_length,
                g.dry_penalty_last_n,
            ) {
                Ok(result) => DocumentOcrResult::legacy(result),
                Err(error) => DocumentOcrResult::stopped(error.to_string()),
            },
        )
    }

    fn ocr_document_stream(
        &self,
        request: &OcrRequest,
        on_token: &mut dyn FnMut(&str) -> bool,
        should_cancel: &dyn Fn() -> bool,
    ) -> Res<DocumentOcrResult> {
        let page = document::single_page(request)?;
        if should_cancel() {
            return Ok(DocumentOcrResult::stopped("cancelled"));
        }
        let g = &request.generation;
        let mut raw = String::new();
        let mut stopped = false;
        let result = self.ocr_image_stream(
            &request.prompt,
            &page.data_uri,
            g.max_output_tokens,
            g.temperature,
            g.repeat_penalty,
            g.dry_multiplier,
            g.dry_base,
            g.dry_allowed_length,
            g.dry_penalty_last_n,
            &mut |token| {
                raw.push_str(token);
                let keep_going = !should_cancel() && on_token(token);
                stopped |= !keep_going;
                keep_going
            },
            should_cancel,
        );
        if stopped || should_cancel() {
            return Ok(DocumentOcrResult {
                text: result.map(|r| r.text).unwrap_or(raw),
                ..DocumentOcrResult::stopped("cancelled")
            });
        }
        Ok(match result {
            Ok(result) => DocumentOcrResult::legacy(result),
            Err(error) => DocumentOcrResult {
                text: raw,
                ..DocumentOcrResult::stopped(error.to_string())
            },
        })
    }
}

/// Optional marker; orchestration can continue to use `ImageOcr` directly.
pub trait DocumentOcr: ImageOcr {}
impl<T: ImageOcr + ?Sized> DocumentOcr for T {}

/// Attach llama.cpp sampling fields only on the pinned-llama profile.
pub(crate) fn apply_sampling(
    body: &mut serde_json::Value,
    repeat_penalty: Option<f32>,
    dry_multiplier: Option<f32>,
    dry_base: Option<f32>,
    dry_allowed_length: Option<u32>,
    dry_penalty_last_n: Option<i32>,
) {
    if let Some(rp) = repeat_penalty {
        body["repeat_penalty"] = serde_json::json!(rp);
    }
    if let Some(dm) = dry_multiplier {
        body["dry_multiplier"] = serde_json::json!(dm);
        body["dry_allowed_length"] = serde_json::json!(dry_allowed_length.unwrap_or(4));
        if let Some(db) = dry_base {
            body["dry_base"] = serde_json::json!(db);
        }
        if let Some(n) = dry_penalty_last_n {
            body["dry_penalty_last_n"] =
                serde_json::json!(if n == -1 { LOCAL_CONTEXT_SIZE } else { n });
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn image_request(
    prompt: &str,
    data_uri: &str,
    max_tokens: u32,
    temperature: Option<f32>,
    repeat_penalty: Option<f32>,
    dry_multiplier: Option<f32>,
    dry_base: Option<f32>,
    dry_allowed_length: Option<u32>,
    dry_penalty_last_n: Option<i32>,
) -> OcrRequest {
    OcrRequest {
        pages: vec![PageInput {
            source_document: String::new(),
            source_page: 1,
            request_index: 0,
            data_uri: data_uri.into(),
            width: 0,
            height: 0,
            width_pt: 0.0,
            height_pt: 0.0,
        }],
        prompt: prompt.into(),
        generation: GenerationOptions {
            max_output_tokens: max_tokens,
            temperature,
            repeat_penalty,
            dry_multiplier,
            dry_base,
            dry_allowed_length,
            dry_penalty_last_n,
        },
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn ocr_via(
    base_url: &str,
    api_key: Option<&str>,
    model: Option<&str>,
    prompt: &str,
    data_uri: &str,
    max_tokens: u32,
    temperature: f32,
    repeat_penalty: Option<f32>,
    dry_multiplier: Option<f32>,
    dry_base: Option<f32>,
    dry_allowed_length: Option<u32>,
    dry_penalty_last_n: Option<i32>,
) -> Res<OcrResult> {
    let request = image_request(
        prompt,
        data_uri,
        max_tokens,
        Some(temperature),
        repeat_penalty,
        dry_multiplier,
        dry_base,
        dry_allowed_length,
        dry_penalty_last_n,
    );
    transport::legacy_result(
        transport::DocumentClient {
            base_url,
            api_key,
            model,
            profile: ProtocolProfile::PinnedLlama,
            sglang: None,
        }
        .run(&request, false, &mut |_| true, &|| false)?,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn ocr_via_stream(
    base_url: &str,
    api_key: Option<&str>,
    model: Option<&str>,
    prompt: &str,
    data_uri: &str,
    max_tokens: u32,
    temperature: f32,
    repeat_penalty: Option<f32>,
    dry_multiplier: Option<f32>,
    dry_base: Option<f32>,
    dry_allowed_length: Option<u32>,
    dry_penalty_last_n: Option<i32>,
    on_token: &mut dyn FnMut(&str) -> bool,
    should_cancel: &dyn Fn() -> bool,
) -> Res<OcrResult> {
    let request = image_request(
        prompt,
        data_uri,
        max_tokens,
        Some(temperature),
        repeat_penalty,
        dry_multiplier,
        dry_base,
        dry_allowed_length,
        dry_penalty_last_n,
    );
    transport::legacy_result(
        transport::DocumentClient {
            base_url,
            api_key,
            model,
            profile: ProtocolProfile::PinnedLlama,
            sglang: None,
        }
        .run(&request, true, on_token, should_cancel)?,
    )
}

#[cfg(test)]
pub(crate) fn parse_completion(resp: &serde_json::Value) -> Res<String> {
    if let Some(msg) = provider_error(resp) {
        return Err(format!("provider error: {msg}").into());
    }
    resp["choices"][0]["message"]["content"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("unexpected response shape: {resp}").into())
}

fn provider_error(value: &serde_json::Value) -> Option<String> {
    value.get("error").filter(|e| !e.is_null()).map(|error| {
        error
            .get("message")
            .and_then(serde_json::Value::as_str)
            .or_else(|| error.as_str())
            .map(str::to_owned)
            .unwrap_or_else(|| error.to_string())
    })
}

fn finish_reason(value: &serde_json::Value) -> Option<String> {
    value["choices"][0]["finish_reason"]
        .as_str()
        .map(str::to_owned)
}
