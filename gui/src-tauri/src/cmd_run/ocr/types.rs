use serde::Serialize;

/// Only the applied quant label needs caller enrichment; actual file hashes and
/// startup policy come from the core backend's immutable load snapshot. Never
/// copy the whole GUI effective config (which contains endpoint display fields).
pub(crate) fn apply_loaded_provenance(
    out: &mut unlocr::OcrOutput,
    loaded: &crate::state::EffectiveModelConfig,
) {
    if let Some(execution) = &mut out.execution {
        execution.configured_quant = loaded.quant.clone();
    }
}

/// Non-terminal core progress. Incomplete here is a warning: terminal events are
/// emitted by the worker only after it has persisted the available result.
pub(crate) fn document_progress(p: &unlocr::Progress) -> Option<(&'static str, serde_json::Value)> {
    use serde_json::json;
    use unlocr::Progress;
    Some(match p {
        Progress::Plan { plan } => ("ocr://plan", json!(plan)),
        Progress::WindowStarted {
            index,
            total,
            source_pages,
        } => (
            "ocr://window-started",
            json!({"index":index,"total":total,"sourcePages":source_pages}),
        ),
        Progress::WindowCompleted {
            index,
            completed,
            total,
        } => (
            "ocr://window-completed",
            json!({"index":index,"completed":completed,"total":total}),
        ),
        Progress::PageCompleted {
            source_page,
            completed,
            total,
        } => (
            "ocr://page-completed",
            json!({"sourcePage":source_page,"completed":completed,"total":total}),
        ),
        Progress::Incomplete { reason } => ("ocr://incomplete-warning", json!({"reason":reason})),
        _ => return None,
    })
}

pub(crate) fn output_config(
    config: &mut serde_json::Value,
    out: &unlocr::OcrOutput,
    artifacts: &[crate::store::types::Artifact],
) {
    config["plan"] = serde_json::json!(out.plan);
    config["execution"] = serde_json::json!(out.execution);
    config["actualProcessingMode"] = serde_json::json!(out.plan.as_ref().map(|p| p.effective));
    config["completeness"] = serde_json::json!(out.completeness);
    config["stopReason"] = serde_json::json!(out.stop_reason);
    config["expectedPages"] = out.expected_pages.into();
    config["completedPages"] = out.completed_pages.into();
    config["artifacts"] = serde_json::json!(artifacts);
    config["documentSaved"] = artifacts
        .iter()
        .any(|a| a.kind == crate::store::types::ArtifactKind::Manifest)
        .into();
    config["requests"] = serde_json::json!(out.raw_responses.iter().map(|r| serde_json::json!({
        "windowIndex":r.window_index,"sourcePages":r.source_pages,"finishReason":r.finish_reason,
        "usage":r.usage,"complete":r.complete,"stopReason":r.stop_reason
    })).collect::<Vec<_>>());
}

/// Serializable payload for the `ocr://page` event.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PageProgress {
    pub(crate) page: usize,
    pub(crate) total: usize,
}

/// Serializable payload for the `ocr://rasterizing` event. `total` is `None`
/// when the run's page count wasn't known upfront (whole-doc run with no
/// resolvable `pdfinfo`); the frontend shows a running count with no
/// denominator in that case.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RasterizeProgress {
    pub(crate) page: usize,
    pub(crate) total: Option<usize>,
}

/// Payload for the `ocr://partial-text` event.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PartialText {
    pub(crate) page: usize,
    pub(crate) chunk: String,
}

/// Request-output-limit warning with source-page provenance. This does not
/// establish a per-page repetition loop; limits can apply to a whole window.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Truncated {
    pub(crate) page: usize,
    pub(crate) is_local: bool,
}

/// Payload for the terminal `ocr://done` event.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OcrDone {
    pub(crate) markdown: String,
}

/// Payload for `ocr://images-kept`.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ImagesKept {
    pub(crate) dir: String,
}

/// Payload for `ocr://status`: a one-line message for a long, event-less phase.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StatusMsg {
    pub(crate) message: String,
}

/// Return value of `run_ocr`: every written file path (combined file first in
/// single/both; first page file in pages) plus the in-memory combined markdown.
#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RunResult {
    pub(crate) stopped: bool,
    pub(crate) artifacts: Vec<crate::store::types::Artifact>,
    pub(crate) warnings: Vec<String>,
    pub(crate) paths: Vec<String>,
    pub(crate) combined: String,
    pub(crate) effective_config: serde_json::Value,
}

/// Flatten the applied load snapshot with the per-run options. This payload can
/// be persisted by the history frontend without re-reading mutable controls.
pub(crate) fn effective_run_config(
    lm: &crate::state::LoadedModel,
    opts: &unlocr::OcrOptions,
    output_mode: unlocr::OutputMode,
    repetition_profile: &str,
    result_format: &str,
) -> Result<serde_json::Value, String> {
    let mut config = serde_json::to_value(&lm.effective_config).map_err(|e| e.to_string())?;
    config["processingMode"] = serde_json::json!(opts.processing_mode);
    config["requestedProcessingMode"] = serde_json::json!(opts.processing_mode);
    config["pagesPerRequest"] = serde_json::json!(opts.pages_per_request);
    config["maxOutputTokens"] = serde_json::json!(opts.max_output_tokens);
    config["contextSize"] = opts.context_size.into();
    config["maxPayloadBytes"] = opts.max_payload_bytes.into();
    config["saveDocument"] = opts.save_document.into();
    config["remoteProfile"] = serde_json::json!(opts.remote_profile);
    config["maxTokens"] = opts.max_tokens.into();
    config["dpi"] = opts.dpi.into();
    config["prompt"] = opts.prompt.clone().into();
    config["keepImages"] = opts.keep_images.into();
    config["saveLayoutPdf"] = opts.save_layout_pdf.into();
    config["pages"] = serde_json::json!(opts.pages);
    config["temperature"] = serde_json::json!(opts.temperature.unwrap_or(0.0));
    config["repetitionProfile"] = repetition_profile.into();
    config["repeatPenalty"] = serde_json::json!(opts.repeat_penalty);
    config["dryMultiplier"] = serde_json::json!(opts.dry_multiplier);
    config["dryBase"] = serde_json::json!(opts.dry_base);
    config["dryAllowedLength"] = serde_json::json!(opts.dry_allowed_length);
    config["dryPenaltyLastN"] = serde_json::json!(opts.dry_penalty_last_n);
    // Already accepted by parse_result_format before the worker starts. Keep
    // the wire value independent of the core enum's Rust variant names.
    config["resultFormat"] = result_format.trim().to_ascii_lowercase().into();
    config["outputMode"] = match output_mode {
        unlocr::OutputMode::Single => "single",
        unlocr::OutputMode::Pages => "pages",
        unlocr::OutputMode::Both => "both",
    }
    .into();
    Ok(config)
}

#[cfg(test)]
mod tests {
    #[test]
    fn completed_progress_keeps_source_number_separate_and_incomplete_nonterminal() {
        let (event, payload) = super::document_progress(&unlocr::Progress::PageCompleted {
            source_page: 15,
            completed: 11,
            total: 11,
        })
        .unwrap();
        assert_eq!(event, "ocr://page-completed");
        assert_eq!(payload["sourcePage"], 15);
        assert_eq!(payload["completed"], 11);
        assert_eq!(payload["total"], 11);
        let (event, _) = super::document_progress(&unlocr::Progress::Incomplete {
            reason: "length".into(),
        })
        .unwrap();
        assert_eq!(event, "ocr://incomplete-warning");
    }

    #[test]
    fn run_snapshot_uses_loaded_connection_and_resolved_sampling() {
        use crate::state::{Backend, EffectiveModelConfig, LoadedModel};
        let lm = LoadedModel {
            backend: Backend::Remote(unlocr::server::RemoteEndpoint {
                base_url: "https://actual.example".into(),
                api_key: Some("never-serialize-this".into()),
                model: Some("served-name".into()),
                profile: Default::default(),
                sglang: None,
            }),
            label: "remote".into(),
            mode: "remote".into(),
            effective_config: EffectiveModelConfig {
                mode: "remote".into(),
                base_url: Some("https://actual.example".into()),
                model: Some("served-name".into()),
                ..Default::default()
            },
        };
        let mut opts = unlocr::OcrOptions {
            quant: "stale-form-quant".into(),
            repeat_penalty: Some(2.0),
            dry_multiplier: Some(9.0),
            ..Default::default()
        };
        super::super::validation::apply_repetition_profile(&mut opts, false, Some("manual"))
            .unwrap();
        let config = super::effective_run_config(
            &lm,
            &opts,
            unlocr::OutputMode::Single,
            "default",
            "markdown",
        )
        .unwrap();
        assert_eq!(config["model"], "served-name");
        assert_eq!(config["baseUrl"], "https://actual.example");
        assert!(config["quant"].is_null());
        assert!(config["repeatPenalty"].is_null());
        assert!(config["dryMultiplier"].is_null());
        assert_eq!(config["temperature"], 0.0);
        assert_eq!(config["processingMode"], "auto");
        for requested in [
            unlocr::ProcessingMode::Auto,
            unlocr::ProcessingMode::Document,
            unlocr::ProcessingMode::Windowed,
            unlocr::ProcessingMode::Pages,
        ] {
            opts.processing_mode = requested;
            opts.pages_per_request = Some(1);
            opts.max_output_tokens = Some(12000);
            opts.save_document = true;
            let snapshot =
                super::effective_run_config(&lm, &opts, unlocr::OutputMode::Both, "default", "raw")
                    .unwrap();
            assert_eq!(snapshot["processingMode"], requested.as_str());
            assert_eq!(snapshot["requestedProcessingMode"], requested.as_str());
            assert_eq!(snapshot["pagesPerRequest"], 1);
            assert_eq!(snapshot["maxOutputTokens"], 12000);
            assert_eq!(snapshot["contextSize"], 32768);
            assert_eq!(snapshot["saveDocument"], true);
            assert_eq!(snapshot["resultFormat"], "raw");
            assert_eq!(snapshot["outputMode"], "both");
            assert!(snapshot.get("actualProcessingMode").is_none());
        }
        let json = config.to_string();
        assert!(!json.contains("never-serialize-this"));
        assert!(!json.contains("stale-form-quant"));
    }
}
