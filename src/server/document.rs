//! Document wire contracts. Protocol support is distinct from inference verification.
use super::{apply_sampling, OcrResult, LOCAL_CONTEXT_SIZE};
use crate::Res;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProtocolProfile {
    PinnedLlama,
    SglangOcr2,
    #[default]
    GenericOpenAi,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct BackendCapabilities {
    pub profile: ProtocolProfile,
    /// Known configured limits, not guesses based on a model name. None = unknown.
    pub context_limit: Option<u32>,
    pub max_output_tokens: Option<u32>,
    /// Processor's per-page output guard, distinct from the request-level ceiling.
    #[serde(default)]
    pub max_page_tokens: Option<u32>,
    pub max_payload_bytes: Option<usize>,
    /// Additional JSON-escaped model/processor bytes beyond the planner envelope.
    #[serde(default)]
    pub request_overhead_bytes: usize,
    /// Known pinned-local startup setting. None means Gundam/unknown, never Base.
    /// Remote endpoints do not inherit the client's local-only vision option.
    #[serde(default)]
    pub pinned_image_max_tokens: Option<u32>,
    pub multi_image: bool,
    /// Protocol can request structural tokens; not proof that inference preserves them.
    pub structural_tokens: bool,
    /// Real multi-page inference verified for this backend/model/template combination.
    pub verified: bool,
    pub document_session: bool,
}

impl ProtocolProfile {
    pub fn capabilities(self) -> BackendCapabilities {
        BackendCapabilities {
            profile: self,
            context_limit: (self == Self::PinnedLlama).then_some(LOCAL_CONTEXT_SIZE as u32),
            multi_image: self != Self::GenericOpenAi,
            structural_tokens: self != Self::GenericOpenAi,
            // Neither a selected profile nor /health or /v1/models proves inference.
            ..BackendCapabilities::default()
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct PageInput {
    pub source_document: String,
    pub source_page: usize,
    pub request_index: usize,
    pub data_uri: String,
    pub width: u32,
    pub height: u32,
    pub width_pt: f32,
    pub height_pt: f32,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct GenerationOptions {
    pub max_output_tokens: u32,
    pub temperature: Option<f32>,
    pub repeat_penalty: Option<f32>,
    pub dry_multiplier: Option<f32>,
    pub dry_base: Option<f32>,
    pub dry_allowed_length: Option<u32>,
    pub dry_penalty_last_n: Option<i32>,
}

/// Backend-owned, allowlisted provenance. Never serialize a backend/options Debug
/// value: endpoints and PDF open credentials are deliberately absent here.
/// Names/configuration are not measured model or engine identity.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct BackendProvenance {
    pub kind: BackendKind,
    pub configured_model: Option<String>,
    pub model_sha256: Option<String>,
    pub projector_sha256: Option<String>,
    pub engine_sha256: Option<String>,
    pub engine_library: Option<String>,
    pub model_revision: Option<String>,
    pub engine_revision: Option<String>,
    pub managed_engine: Option<ManagedEngineIdentity>,
    pub local_startup: Option<LocalStartup>,
    /// Explicit client configuration, not evidence of the installed remote wheel.
    pub sglang: Option<SglangOcr2Config>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BackendKind {
    #[default]
    Unknown,
    Local,
    Remote,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ManagedEngineIdentity {
    pub release_tag: String,
    pub llama_revision: String,
    pub patch_revision: String,
}

/// Actual immutable startup settings, not the possibly stale per-run controls.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct LocalStartup {
    pub image_max_tokens: Option<u32>,
    pub chat_template: Option<String>,
    pub context_size: u32,
    pub parallel_sequences: u32,
    pub context_shift: bool,
    pub special: bool,
    pub jinja: bool,
}

/// Effective wire-generation fields, shared with the request builder. Omitted
/// fields retain server defaults (unknown); local-only samplers never leak into
/// other profiles. This contains no prompt, images, URL, model or auth fields.
pub(crate) fn generation_parameters(
    profile: ProtocolProfile,
    g: &GenerationOptions,
    page_count: usize,
    sglang: Option<&SglangOcr2Config>,
) -> Res<Value> {
    let mut body = json!({
        "max_tokens":g.max_output_tokens,
        "temperature":g.temperature.unwrap_or(0.0)
    });
    match profile {
        ProtocolProfile::PinnedLlama => {
            apply_sampling(
                &mut body,
                g.repeat_penalty,
                g.dry_multiplier,
                g.dry_base,
                g.dry_allowed_length,
                g.dry_penalty_last_n,
            );
            // b11913 server-schema.cpp accepts preserved_tokens; --special is
            // a startup flag, not a JSON field. Defensive preservation still
            // needs loaded-GGUF/runtime acceptance: the Baidu tokenizer marks
            // PAGE/BLOCK/FORK/CHILD special:false; MERGE/LEVEL are absent there.
            // Neither establishes the converted GGUF's runtime token classes.
            body["preserved_tokens"] = json!(["<PAGE>", "<BLOCK>", "<FORK>"]);
        }
        ProtocolProfile::SglangOcr2 => {
            let config = sglang.ok_or("SGLang OCR2 requires a version-matched SglangOcr2Config processor artifact generated by Python to_str()")?;
            if config.custom_logit_processor.trim().is_empty()
                || config.processor_revision.trim().is_empty()
                || config.max_page_tokens == 0
            {
                return Err("SGLang OCR2 requires a nonempty processor artifact/revision and positive max_page_tokens".into());
            }
            body["skip_special_tokens"] = json!(false);
            body["images_config"] = json!({"crop_mode":config.crop_mode});
            // Official OCR2 model card/tokenizer at HF baidu/Unlimited-OCR-2
            // revision 0480966938291445591f69f08a13b041c073a96a.
            // Page guard is processor config, not server scheduler fields.
            body["custom_params"] = json!({
                "ngram_size":35, "window_size":if page_count > 1 {1024} else {128},
                "page_token_id":128827, "eos_token_id":1, "max_page_tokens":config.max_page_tokens
            });
        }
        ProtocolProfile::GenericOpenAi => {}
    }
    Ok(body)
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct OcrRequest {
    /// Vector order is wire order. request_index is provenance, never a sort key.
    pub pages: Vec<PageInput>,
    pub prompt: String,
    pub generation: GenerationOptions,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct DocumentOcrResult {
    /// Exact assistant content, including structural tokens and empty pages.
    pub text: String,
    pub finish_reason: Option<String>,
    pub usage: Option<Value>,
    /// Transport/generation completeness; page-count/layout validation is separate.
    pub complete: bool,
    pub stop_reason: Option<String>,
}

impl DocumentOcrResult {
    pub(crate) fn stopped(reason: impl Into<String>) -> Self {
        Self {
            stop_reason: Some(reason.into()),
            ..Self::default()
        }
    }

    pub(crate) fn legacy(result: OcrResult) -> Self {
        Self {
            text: result.text,
            // Legacy adapters cannot establish a natural finish, even if not truncated.
            finish_reason: result.truncated.then(|| "length".into()),
            complete: false,
            stop_reason: Some(
                if result.truncated {
                    "length"
                } else {
                    "legacy_finish_unknown"
                }
                .into(),
            ),
            usage: None,
        }
    }

    pub(crate) fn finalize(&mut self) {
        if self.stop_reason.is_some() {
            self.complete = false;
            return;
        }
        self.complete = self.finish_reason.as_deref() == Some("stop");
        if !self.complete {
            self.stop_reason = Some(
                self.finish_reason
                    .clone()
                    .unwrap_or_else(|| "missing_finish_reason".into()),
            );
        }
    }
}

pub(crate) fn single_page(request: &OcrRequest) -> Res<&PageInput> {
    match request.pages.as_slice() {
        [page] => Ok(page),
        _ => Err(
            "this backend supports exactly one image; explicit multi-page OCR is unsupported"
                .into(),
        ),
    }
}

/// Count serialized bytes without allocating another copy of the JSON body.
pub(crate) fn json_bytes(value: &impl Serialize) -> Res<usize> {
    struct Count(usize);
    impl std::io::Write for Count {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 = self
                .0
                .checked_add(bytes.len())
                .ok_or_else(|| std::io::Error::other("serialized payload size overflow"))?;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(0);
    serde_json::to_writer(&mut count, value)?;
    Ok(count.0)
}

/// The opaque processor must be generated by the SAME customized Python wheel as
/// the serving backend, via DeepseekOCRNoRepeatNGramLogitProcessor.to_str().
/// Rust deliberately does not implement Python/cloudpickle serialization.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct SglangOcr2Config {
    pub custom_logit_processor: String,
    /// Wheel/version/revision identifying the artifact (recorded by the caller).
    pub processor_revision: String,
    pub crop_mode: bool,
    pub max_page_tokens: u32,
}

pub(crate) fn build_payload(
    profile: ProtocolProfile,
    model: Option<&str>,
    request: &OcrRequest,
    streaming: bool,
    sglang: Option<&SglangOcr2Config>,
) -> Res<Value> {
    if request.pages.is_empty() {
        return Err("OCR request has no pages".into());
    }
    if profile == ProtocolProfile::GenericOpenAi {
        single_page(request)?;
    }
    if request.generation.max_output_tokens == 0 {
        return Err("max_output_tokens must be positive".into());
    }
    let mut content: Vec<Value> = request
        .pages
        .iter()
        .map(|p| json!({"type":"image_url", "image_url":{"url":p.data_uri}}))
        .collect();
    // Pinned AtomicChat template owns PAGE (and media placeholders):
    // https://huggingface.co/AtomicChat/Unlimited-OCR-2-GGUF/blob/
    // b2cda9bb25ad9dd5585194a528d66a8f2d068c54/README.md.
    // HF's revision API also exposes gguf.chat_template: it replaces each
    // '<__media_' with '<PAGE><__media_' after removing existing adjacent PAGE.
    // SGLang OCR2 instead takes ordered images then one PAGE/image prefix:
    // https://github.com/baidu/Unlimited-OCR/blob/
    // 64e6f066023b305ab03860603a9cf358a8b70148/infer.py (build_payload).
    let prompt = if profile == ProtocolProfile::SglangOcr2 {
        format!(
            "{}{}",
            "<PAGE><image>".repeat(request.pages.len()),
            request.prompt
        )
    } else {
        request.prompt.clone()
    };
    content.push(json!({"type":"text", "text":prompt}));
    let g = &request.generation;
    let mut body = generation_parameters(profile, g, request.pages.len(), sglang)?;
    body["messages"] = json!([{"role":"user", "content":content}]);
    if let Some(model) = model {
        body["model"] = json!(model);
    }
    if streaming {
        body["stream"] = json!(true);
    }
    if profile == ProtocolProfile::SglangOcr2 {
        let config = sglang.expect("generation_parameters validated SGLang config");
        if model.is_none_or(str::is_empty) {
            return Err("SGLang OCR2 requires the server's served model name".into());
        }
        body["custom_logit_processor"] = json!(config.custom_logit_processor);
    }
    Ok(body)
}

pub(crate) fn completion_result(value: &Value) -> DocumentOcrResult {
    let mut result = DocumentOcrResult::default();
    if let Some(usage) = value.get("usage").filter(|v| !v.is_null()) {
        result.usage = Some(usage.clone());
    }
    if let Some(text) = value["choices"][0]["message"]["content"].as_str() {
        result.text = text.into();
    }
    if let Some(error) = super::provider_error(value) {
        result.stop_reason = Some(format!("provider error: {error}"));
    } else if !value["choices"][0]["message"]["content"].is_string() {
        result.stop_reason = Some(format!("unexpected response shape: {value}"));
    }
    result.finish_reason = super::finish_reason(value);
    result.finalize();
    result
}
