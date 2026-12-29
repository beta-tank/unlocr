//! Pure pre-rasterization planning for bounded document requests.
//!
//! Every plan is estimated: no image dimensions, encoded bytes or multimodal
//! tokenizer are available here. A confirmed context limit is still a limit,
//! not proof that an estimated prompt fits. The executor must check actual
//! payload bytes and reject/shrink a window before sending it, without dropping
//! or duplicating source pages. No plan assumes context shift, window overlap,
//! server-side scheduling or persistent KV state, even with document_session.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;

use crate::options::{OcrOptions, ProcessingMode};
use crate::server::{BackendCapabilities, ProtocolProfile};
use crate::Res;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProcessingPlan {
    pub requested: ProcessingMode,
    pub effective: ProcessingMode,
    pub reason: String,
    pub windows: Vec<InferenceWindow>,
    pub estimated: bool,
    pub context_limit: u32,
    pub profile: ProtocolProfile,
    /// Backend inference verification, not verification of these estimates.
    pub verified: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct InferenceWindow {
    /// Real one-based page numbers in input order, never rebased per window.
    pub source_pages: Vec<usize>,
    pub max_output_tokens: u32,
    /// Images + structural markers + instruction/template, excluding reserve.
    pub estimated_input_tokens: u32,
}

const BASE_IMAGE_TOKENS: u32 = 273;
// The pinned OCR2 preprocessing caps Gundam at 16 crops. Conservatively charge
// each crop as a full 273-token overview, plus the overview itself, rather than
// using the much smaller observed/average crop cost. This is NOT a universal
// bound for arbitrary remote processors: their vision policy is unknown.
const GUNDAM_IMAGE_TOKENS: u32 = BASE_IMAGE_TOKENS * 17;
const PAGE_STRUCTURE_TOKENS: u32 = 32;
const TEMPLATE_TOKENS: u32 = 1024;
pub const CONTEXT_RESERVE_TOKENS: u32 = 1024;

// Before rasterization neither page dimensions nor compression ratio is known.
// Assume at least 4 MiB raw PNG/page at 144 DPI and scale quadratically upwards
// with DPI. Include base64 expansion and JSON overhead. This conservative
// *heuristic* cannot bound arbitrary page sizes or pre-existing image inputs.
const RAW_PAGE_BYTES: usize = 4 * 1024 * 1024;
const BASE_DPI: usize = 144;
const PAGE_JSON_BYTES: usize = 1024;
const REQUEST_JSON_BYTES: usize = 4096;

/// Plan exactly the caller's selected source pages. The slice is authoritative:
/// `opts.pages` has already been applied by the manifest builder. No sorting,
/// filtering, renumbering, overlap, rasterization or I/O occurs here.
///
/// `max_tokens` is a per-page output estimate. Both configured and backend
/// request-output ceilings bound window size; they never silently reduce that
/// estimate. Explicit Document must fit in one request or returns an error.
/// Unknown backend context uses `opts.context_size` as an explicitly labelled
/// estimate, including for experimental explicit Document requests.
pub fn plan_document(
    source_pages: &[usize],
    opts: &OcrOptions,
    caps: &BackendCapabilities,
) -> Res<ProcessingPlan> {
    opts.validate()?;
    if source_pages.is_empty() {
        return Err("cannot plan an empty source-page selection".into());
    }
    let mut seen = HashSet::with_capacity(source_pages.len());
    for &page in source_pages {
        if page == 0 {
            return Err("source page numbers are 1-based; page 0 is invalid".into());
        }
        if !seen.insert(page) {
            return Err(format!("duplicate source page {page} in selection").into());
        }
    }
    if caps.context_limit == Some(0)
        || caps.max_output_tokens == Some(0)
        || caps.max_page_tokens == Some(0)
        || caps.max_payload_bytes == Some(0)
    {
        return Err(
            "backend context/output/page-guard/payload limits must be positive when known".into(),
        );
    }
    if caps
        .max_page_tokens
        .is_some_and(|guard| guard < opts.max_tokens)
    {
        return Err(format!(
            "backend max_page_tokens guard ({}) is below the max_tokens per-page estimate ({}); lower max_tokens or explicitly raise the processor page guard",
            caps.max_page_tokens.unwrap(), opts.max_tokens
        ).into());
    }
    let supports_document = caps.multi_image && caps.structural_tokens;
    if matches!(
        opts.processing_mode,
        ProcessingMode::Document | ProcessingMode::Windowed
    ) && !supports_document
    {
        return Err(format!(
            "{} mode requires backend multi_image and structural_tokens capabilities; profile {:?} does not support them",
            opts.processing_mode.as_str(), caps.profile
        ).into());
    }

    let context_limit = caps
        .context_limit
        .map_or(opts.context_size, |n| n.min(opts.context_size));
    let payload_limit = caps
        .max_payload_bytes
        .map_or(opts.max_payload_bytes, |n| n.min(opts.max_payload_bytes));
    let output_limit = opts
        .max_output_tokens
        .unwrap_or(u32::MAX)
        .min(caps.max_output_tokens.unwrap_or(u32::MAX));
    let instruction_tokens = u32::try_from(opts.prompt.len())
        .map_err(|_| "instruction byte/token estimate overflows u32")?;
    // One token per UTF-8 byte is deliberately more conservative than the usual
    // chars/4 heuristic, including non-ASCII instructions. Template and reserve
    // remain explicit estimates; a custom template is charged by its bytes too.
    let custom_template_tokens = u32::try_from(opts.chat_template.as_ref().map_or(0, String::len))
        .map_err(|_| "chat template byte/token estimate overflows u32")?;
    let fixed_input = instruction_tokens
        .checked_add(custom_template_tokens)
        .and_then(|n| n.checked_add(TEMPLATE_TOKENS))
        .ok_or("instruction/template token estimate overflows u32")?;
    let vision_tokens = estimate_vision_tokens(opts, caps);
    let per_page_input = vision_tokens
        .checked_add(PAGE_STRUCTURE_TOKENS)
        .ok_or("per-page vision/structure token estimate overflows u32")?;
    let per_page_total = per_page_input
        .checked_add(opts.max_tokens)
        .ok_or("per-page input + output token budget overflows u32")?;
    let available_context = context_limit
        .checked_sub(fixed_input)
        .and_then(|n| n.checked_sub(CONTEXT_RESERVE_TOKENS))
        .ok_or("context limit cannot fit instruction/template and safety reserve")?;
    let context_pages = (available_context / per_page_total) as usize;
    let output_pages = (output_limit / opts.max_tokens) as usize;
    let (fixed_payload, page_payload) = estimate_payload_bytes(opts)?;
    let fixed_payload = fixed_payload
        .checked_add(caps.request_overhead_bytes)
        .ok_or("backend processor/model payload estimate overflows usize")?;
    let payload_pages = payload_limit
        .checked_sub(fixed_payload)
        .ok_or("payload limit cannot fit estimated instruction/JSON overhead")?
        / page_payload;
    let capacity = context_pages
        .min(output_pages)
        .min(payload_pages)
        .min(opts.pages_per_request.unwrap_or(usize::MAX));
    if capacity == 0 {
        return Err(format!(
            "one source page cannot fit estimated budgets: context={context_limit} tokens (input/page={per_page_input}, output/page={}, instruction/template={fixed_input}, reserve={CONTEXT_RESERVE_TOKENS}), request output limit={output_limit}, payload limit={payload_limit} bytes (page={page_payload}, overhead={fixed_payload}); lower per-page tokens/DPI or increase confirmed limits",
            opts.max_tokens
        ).into());
    }

    let (effective, selection_reason) = match opts.processing_mode {
        ProcessingMode::Pages => (ProcessingMode::Pages, "independent Pages mode requested"),
        ProcessingMode::Document => {
            if source_pages.len() > capacity {
                return Err(format!(
                    "Document mode needs all {} selected pages in one request, but estimated budgets/pages_per_request allow {capacity}; use Windowed/Auto or revise the budgets (context={context_limit}, output={output_limit}, payload={payload_limit})",
                    source_pages.len()
                ).into());
            }
            (ProcessingMode::Document, "joint Document request explicitly requested")
        }
        ProcessingMode::Windowed => (ProcessingMode::Windowed, "independent Windowed requests explicitly requested; context is broken at window boundaries"),
        ProcessingMode::Auto if !caps.verified => (ProcessingMode::Pages, "Auto selected Pages: multi-page inference is unverified for this backend/model/template"),
        ProcessingMode::Auto if !supports_document => (ProcessingMode::Pages, "Auto selected Pages: backend lacks multi-image or structural-token support"),
        ProcessingMode::Auto if source_pages.len() <= capacity => (ProcessingMode::Document, "Auto selected Document: verified capabilities and estimated budgets permit one joint request"),
        ProcessingMode::Auto if capacity > 1 => (ProcessingMode::Windowed, "Auto selected Windowed: selected pages exceed a joint request budget; context is broken at independent window boundaries"),
        ProcessingMode::Auto => (ProcessingMode::Pages, "Auto selected Pages: estimated budgets/pages_per_request permit only one page per request"),
    };
    let window_size = if effective == ProcessingMode::Pages {
        1
    } else {
        capacity.min(source_pages.len())
    };
    let windows = source_pages
        .chunks(window_size)
        .map(|pages| {
            let count = u32::try_from(pages.len())
                .map_err(|_| "window page count exceeds u32 token budget")?;
            Ok(InferenceWindow {
                source_pages: pages.to_vec(),
                max_output_tokens: count
                    .checked_mul(opts.max_tokens)
                    .ok_or("window output token budget overflows u32")?,
                estimated_input_tokens: count
                    .checked_mul(per_page_input)
                    .and_then(|n| n.checked_add(fixed_input))
                    .ok_or("window input token estimate overflows u32")?,
            })
        })
        .collect::<Res<Vec<_>>>()?;
    let context_reason = if caps.context_limit.is_some() {
        "context ceiling is the minimum of configured and backend limits"
    } else {
        "backend context is unknown: configured context_size is an estimate, not proven fit"
    };
    let verification_reason = if !caps.verified && effective != ProcessingMode::Pages {
        "; WARNING: explicit experimental multi-page inference is unverified"
    } else {
        ""
    };
    let session_reason = if caps.document_session {
        "; document_session is advertised but no scheduler/KV-reuse behavior is assumed"
    } else {
        ""
    };
    let vision_reason = if caps.profile != ProtocolProfile::PinnedLlama {
        "; remote vision policy is unknown (local image_max_tokens cannot prove a remote bound)"
    } else if caps.pinned_image_max_tokens.is_none() {
        "; pinned processor startup vision policy is Gundam/unknown (client options cannot establish Base)"
    } else {
        ""
    };
    Ok(ProcessingPlan {
        requested: opts.processing_mode,
        effective,
        reason: format!(
            "{selection_reason}{verification_reason}; {context_reason}; estimated capacity={capacity} pages (context={context_pages}, output={output_pages}, payload={payload_pages}, pages_per_request={:?}); backend page guard={:?}; vision={vision_tokens} tokens/page, reserve={CONTEXT_RESERVE_TOKENS}; all token/payload figures are pre-rasterization estimates, actual bytes must be checked{vision_reason}{session_reason}",
            opts.pages_per_request, caps.max_page_tokens
        ),
        windows,
        estimated: true,
        context_limit,
        profile: caps.profile,
        verified: caps.verified,
    })
}

fn estimate_vision_tokens(opts: &OcrOptions, caps: &BackendCapabilities) -> u32 {
    // Only a recorded local startup selector can establish Base. A remote
    // pinned-protocol endpoint ignores opts.image_max_tokens, just like SGLang.
    // Require both settings to agree; a stale/different caller option may only
    // increase this estimate, never undercount the processor actually loaded.
    if caps.profile == ProtocolProfile::PinnedLlama
        && caps
            .pinned_image_max_tokens
            .is_some_and(|n| n > 0 && n <= BASE_IMAGE_TOKENS)
        && opts
            .image_max_tokens
            .is_some_and(|n| n <= BASE_IMAGE_TOKENS)
    {
        return BASE_IMAGE_TOKENS;
    }
    // A larger selector is not a hard tile-token ceiling in the pinned patch.
    opts.image_max_tokens
        .unwrap_or(0)
        .max(caps.pinned_image_max_tokens.unwrap_or(0))
        .max(GUNDAM_IMAGE_TOKENS)
}

fn estimate_payload_bytes(opts: &OcrOptions) -> Res<(usize, usize)> {
    let dpi = usize::try_from(opts.dpi)
        .map_err(|_| "DPI exceeds payload estimate arithmetic range")?
        .max(BASE_DPI);
    let area = dpi
        .checked_mul(dpi)
        .ok_or("DPI squared overflows payload estimate")?;
    let base_area = BASE_DPI * BASE_DPI;
    let raw = RAW_PAGE_BYTES
        .checked_mul(area)
        .and_then(|n| n.checked_add(base_area - 1))
        .map(|n| n / base_area)
        .ok_or("DPI-scaled raw image byte estimate overflows usize")?;
    let page = raw
        .checked_add(2)
        .map(|n| n / 3)
        .and_then(|n| n.checked_mul(4))
        .and_then(|n| n.checked_add(PAGE_JSON_BYTES))
        .ok_or("base64/JSON page byte estimate overflows usize")?;
    // JSON may escape a one-byte control character as six ASCII bytes.
    let fixed = opts
        .prompt
        .len()
        .checked_mul(6)
        .and_then(|n| n.checked_add(REQUEST_JSON_BYTES))
        .ok_or("instruction/JSON byte estimate overflows usize")?;
    Ok((fixed, page))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::options::{parse_processing_mode, Completeness, OcrOutput, RequestRecord};

    fn base_options(mode: ProcessingMode) -> OcrOptions {
        OcrOptions {
            processing_mode: mode,
            image_max_tokens: Some(273),
            max_tokens: 1000,
            ..OcrOptions::default()
        }
    }

    fn capable(verified: bool) -> BackendCapabilities {
        BackendCapabilities {
            profile: ProtocolProfile::PinnedLlama,
            context_limit: Some(32768),
            multi_image: true,
            structural_tokens: true,
            pinned_image_max_tokens: Some(273),
            verified,
            ..BackendCapabilities::default()
        }
    }

    fn flattened(plan: &ProcessingPlan) -> Vec<usize> {
        plan.windows
            .iter()
            .flat_map(|window| window.source_pages.iter().copied())
            .collect()
    }

    #[test]
    fn defaults_and_serialized_contracts() {
        let opts = OcrOptions::default();
        assert_eq!(opts.processing_mode, ProcessingMode::Auto);
        assert_eq!(opts.context_size, 32768);
        assert_eq!(opts.max_payload_bytes, 64 * 1024 * 1024);
        assert_eq!(opts.remote_profile, ProtocolProfile::GenericOpenAi);
        assert!(opts.pages_per_request.is_none());
        assert!(opts.max_output_tokens.is_none());
        assert!(!opts.save_document);
        opts.validate().unwrap();
        assert_eq!(OcrOutput::default().completeness, Completeness::Complete);
        for mode in [
            ProcessingMode::Auto,
            ProcessingMode::Document,
            ProcessingMode::Windowed,
            ProcessingMode::Pages,
        ] {
            let encoded = serde_json::to_string(&mode).unwrap();
            assert_eq!(encoded, format!("\"{}\"", mode.as_str()));
            assert_eq!(
                serde_json::from_str::<ProcessingMode>(&encoded).unwrap(),
                mode
            );
            assert_eq!(parse_processing_mode(mode.as_str()).unwrap(), mode);
        }
        assert_eq!(
            " DOCUMENT ".parse::<ProcessingMode>().unwrap(),
            ProcessingMode::Document
        );
        assert!(parse_processing_mode("single").is_err());
        let record = RequestRecord {
            window_index: 2,
            source_pages: vec![5, 6],
            raw: "<PAGE>\r\n first <PAGE>\n".into(),
            usage: Some(serde_json::json!({"completion_tokens": 12})),
            ..RequestRecord::default()
        };
        let restored: RequestRecord =
            serde_json::from_str(&serde_json::to_string(&record).unwrap()).unwrap();
        assert_eq!(restored.raw, record.raw);
        assert_eq!(restored.source_pages, record.source_pages);
        assert_eq!(restored.usage, record.usage);
    }

    #[test]
    fn shared_validation_rejects_zero_new_limits() {
        let defaults = OcrOptions::default();
        for opts in [
            OcrOptions {
                pages_per_request: Some(0),
                ..defaults.clone()
            },
            OcrOptions {
                max_output_tokens: Some(0),
                ..defaults.clone()
            },
            OcrOptions {
                context_size: 0,
                ..defaults.clone()
            },
            OcrOptions {
                max_payload_bytes: 0,
                ..defaults
            },
        ] {
            assert!(opts.validate().is_err(), "accepted {opts:?}");
        }
    }

    #[test]
    fn shared_validation_rejects_incompatible_and_overflowing_estimates() {
        for opts in [
            OcrOptions {
                processing_mode: ProcessingMode::Pages,
                pages_per_request: Some(2),
                ..OcrOptions::default()
            },
            OcrOptions {
                pages_per_request: Some(usize::MAX),
                ..OcrOptions::default()
            },
            OcrOptions {
                pages_per_request: Some(2),
                max_tokens: u32::MAX,
                ..OcrOptions::default()
            },
            OcrOptions {
                max_output_tokens: Some(7999),
                ..OcrOptions::default()
            },
        ] {
            assert!(opts.validate().is_err(), "accepted {opts:?}");
        }
    }

    #[test]
    fn explicit_multi_page_modes_require_both_protocol_capabilities() {
        for mode in [ProcessingMode::Document, ProcessingMode::Windowed] {
            for caps in [
                BackendCapabilities::default(),
                BackendCapabilities {
                    structural_tokens: false,
                    ..capable(true)
                },
                BackendCapabilities {
                    multi_image: false,
                    ..capable(true)
                },
            ] {
                let err = plan_document(&[5, 6], &base_options(mode), &caps).unwrap_err();
                assert!(err
                    .to_string()
                    .contains("multi_image and structural_tokens"));
            }
        }
    }

    #[test]
    fn auto_never_promotes_unverified_inference() {
        let plan = plan_document(
            &[5, 6],
            &base_options(ProcessingMode::Auto),
            &capable(false),
        )
        .unwrap();
        assert_eq!(plan.effective, ProcessingMode::Pages);
        assert_eq!(plan.windows.len(), 2);
        assert!(plan.reason.contains("unverified"));
        assert!(!plan.verified);
    }

    #[test]
    fn auto_unknown_or_incapable_backend_uses_pages() {
        for caps in [
            BackendCapabilities::default(),
            BackendCapabilities {
                verified: true,
                ..BackendCapabilities::default()
            },
        ] {
            let plan = plan_document(&[5, 6], &base_options(ProcessingMode::Auto), &caps).unwrap();
            assert_eq!(plan.effective, ProcessingMode::Pages);
            assert!(plan.reason.contains("context is unknown"));
            assert_eq!(flattened(&plan), [5, 6]);
        }
    }

    #[test]
    fn experimental_document_with_unknown_context_is_transparent() {
        let caps = BackendCapabilities {
            context_limit: None,
            ..capable(false)
        };
        let plan = plan_document(&[5, 6], &base_options(ProcessingMode::Document), &caps).unwrap();
        assert_eq!(plan.effective, ProcessingMode::Document);
        assert_eq!(plan.context_limit, 32768);
        assert!(plan.estimated);
        assert!(plan.reason.contains("WARNING"));
        assert!(plan.reason.contains("unverified"));
        assert!(plan.reason.contains("not proven fit"));
    }

    #[test]
    fn verified_short_document_is_joint_and_plan_round_trips() {
        let plan = plan_document(
            &[5, 6, 7],
            &base_options(ProcessingMode::Auto),
            &capable(true),
        )
        .unwrap();
        assert_eq!(plan.effective, ProcessingMode::Document);
        assert_eq!(plan.windows.len(), 1);
        assert_eq!(plan.windows[0].max_output_tokens, 3000);
        let restored: ProcessingPlan =
            serde_json::from_str(&serde_json::to_string(&plan).unwrap()).unwrap();
        assert_eq!(restored.effective, plan.effective);
        assert_eq!(flattened(&restored), [5, 6, 7]);
    }

    #[test]
    fn selected_range_is_partitioned_once_with_no_renumbering() {
        let source: Vec<_> = (5..=15).collect();
        let opts = OcrOptions {
            pages_per_request: Some(3),
            pages: Some((5, Some(15))),
            ..base_options(ProcessingMode::Windowed)
        };
        let plan = plan_document(&source, &opts, &capable(true)).unwrap();
        assert_eq!(flattened(&plan), source);
        assert_eq!(
            plan.windows
                .iter()
                .map(|w| w.source_pages.len())
                .collect::<Vec<_>>(),
            [3, 3, 3, 2]
        );
        assert_eq!(plan.windows[3].source_pages, [14, 15]);
    }

    #[test]
    fn arbitrary_manifest_order_is_preserved_but_duplicates_are_rejected() {
        let opts = base_options(ProcessingMode::Pages);
        let plan = plan_document(&[9, 5, 12], &opts, &capable(true)).unwrap();
        assert_eq!(flattened(&plan), [9, 5, 12]);
        for source in [&[][..], &[0][..], &[5, 6, 5][..]] {
            assert!(plan_document(source, &opts, &capable(true)).is_err());
        }
    }

    #[test]
    fn context_reserve_and_exact_boundary_are_respected() {
        let mut opts = base_options(ProcessingMode::Auto);
        // Derive the exact two-page boundary from the advertised estimate, not
        // an average tokens/page table or a hardcoded expected window length.
        let initial = plan_document(&[5, 6], &opts, &capable(true)).unwrap();
        opts.context_size =
            initial.windows[0].estimated_input_tokens + 2000 + CONTEXT_RESERVE_TOKENS;
        let exact = plan_document(&[5, 6], &opts, &capable(true)).unwrap();
        assert_eq!(exact.effective, ProcessingMode::Document);
        opts.context_size -= 1;
        let smaller = plan_document(&[5, 6], &opts, &capable(true)).unwrap();
        assert_eq!(smaller.effective, ProcessingMode::Pages);
        for window in smaller.windows {
            assert!(
                window.estimated_input_tokens + window.max_output_tokens + CONTEXT_RESERVE_TOKENS
                    <= opts.context_size
            );
        }
        opts.processing_mode = ProcessingMode::Document;
        assert!(plan_document(&[5, 6], &opts, &capable(true)).is_err());
    }

    #[test]
    fn auto_long_document_uses_bounded_windows() {
        let source: Vec<_> = (5..=15).collect();
        let opts = OcrOptions {
            max_tokens: 8000,
            ..base_options(ProcessingMode::Auto)
        };
        let plan = plan_document(&source, &opts, &capable(true)).unwrap();
        assert_eq!(plan.effective, ProcessingMode::Windowed);
        assert!(plan.windows.len() > 1);
        assert_eq!(flattened(&plan), source);
        for window in plan.windows {
            assert!(
                window.estimated_input_tokens + window.max_output_tokens + CONTEXT_RESERVE_TOKENS
                    <= plan.context_limit
            );
        }
    }

    #[test]
    fn gundam_is_not_undercounted_as_base_or_an_average_crop() {
        let base = base_options(ProcessingMode::Document);
        let gundam = OcrOptions {
            image_max_tokens: None,
            ..base.clone()
        };
        let caps = capable(true);
        let a = plan_document(&[5, 6], &base, &caps).unwrap();
        let b = plan_document(&[5, 6], &gundam, &caps).unwrap();
        assert!(b.windows[0].estimated_input_tokens > a.windows[0].estimated_input_tokens);
        // Values above Base may select tiles rather than cap them in the patch.
        let not_a_hard_cap = OcrOptions {
            image_max_tokens: Some(1024),
            ..base.clone()
        };
        assert!(estimate_vision_tokens(&not_a_hard_cap, &caps) >= GUNDAM_IMAGE_TOKENS);
        let sub_base = OcrOptions {
            image_max_tokens: Some(1),
            ..base.clone()
        };
        assert_eq!(estimate_vision_tokens(&sub_base, &caps), BASE_IMAGE_TOKENS);
        let remote = BackendCapabilities {
            profile: ProtocolProfile::SglangOcr2,
            ..caps
        };
        assert!(estimate_vision_tokens(&base, &remote) >= GUNDAM_IMAGE_TOKENS);
        assert!(plan_document(&[5], &base, &remote)
            .unwrap()
            .reason
            .contains("remote vision policy is unknown"));
        let unknown_pinned = BackendCapabilities {
            pinned_image_max_tokens: None,
            ..capable(false)
        };
        assert_eq!(
            estimate_vision_tokens(&base, &unknown_pinned),
            GUNDAM_IMAGE_TOKENS
        );
        let stale_options = BackendCapabilities {
            pinned_image_max_tokens: Some(1024),
            ..capable(false)
        };
        assert_eq!(
            estimate_vision_tokens(&base, &stale_options),
            GUNDAM_IMAGE_TOKENS
        );
    }

    #[test]
    fn both_output_ceilings_shrink_windows_without_clipping_per_page_budget() {
        let opts = OcrOptions {
            max_output_tokens: Some(3000),
            ..base_options(ProcessingMode::Auto)
        };
        let caps = BackendCapabilities {
            max_output_tokens: Some(2000),
            ..capable(true)
        };
        let plan = plan_document(&[5, 6, 7, 8, 9], &opts, &caps).unwrap();
        assert_eq!(plan.effective, ProcessingMode::Windowed);
        assert_eq!(plan.windows.len(), 3);
        for window in plan.windows {
            assert!(window.max_output_tokens <= 2000);
            assert_eq!(
                window.max_output_tokens,
                window.source_pages.len() as u32 * opts.max_tokens
            );
        }
        let caps = BackendCapabilities {
            max_output_tokens: Some(999),
            ..capable(true)
        };
        assert!(plan_document(&[5], &opts, &caps).is_err());
    }

    #[test]
    fn processor_page_guard_cannot_silently_clip_per_page_estimate() {
        let opts = base_options(ProcessingMode::Document);
        let caps = BackendCapabilities {
            profile: ProtocolProfile::SglangOcr2,
            max_page_tokens: Some(999),
            ..capable(false)
        };
        let error = plan_document(&[5, 6], &opts, &caps)
            .unwrap_err()
            .to_string();
        assert!(error.contains("max_page_tokens guard (999)"), "{error}");
        let caps = BackendCapabilities {
            max_page_tokens: Some(1000),
            ..caps
        };
        let plan = plan_document(&[5, 6], &opts, &caps).unwrap();
        assert_eq!(plan.windows[0].max_output_tokens, 2000);
        assert!(plan.reason.contains("backend page guard=Some(1000)"));
    }

    #[test]
    fn opaque_backend_payload_overhead_is_charged_before_images() {
        let mut opts = base_options(ProcessingMode::Document);
        let (fixed, page) = estimate_payload_bytes(&opts).unwrap();
        opts.max_payload_bytes = fixed + page;
        assert!(plan_document(&[5], &opts, &capable(false)).is_ok());
        let caps = BackendCapabilities {
            request_overhead_bytes: 1,
            ..capable(false)
        };
        assert!(plan_document(&[5], &opts, &caps).is_err());
        let caps = BackendCapabilities {
            request_overhead_bytes: usize::MAX,
            ..caps
        };
        assert!(plan_document(&[5], &opts, &caps)
            .unwrap_err()
            .to_string()
            .contains("overflows"));
    }

    #[test]
    fn smallest_configured_and_backend_limits_win() {
        let opts = OcrOptions {
            context_size: 16000,
            ..base_options(ProcessingMode::Auto)
        };
        let caps = BackendCapabilities {
            context_limit: Some(12000),
            ..capable(true)
        };
        assert_eq!(
            plan_document(&[5], &opts, &caps).unwrap().context_limit,
            12000
        );
        assert_eq!(
            plan_document(&[5], &opts, &capable(true))
                .unwrap()
                .context_limit,
            16000
        );
    }

    #[test]
    fn payload_ceiling_accounts_for_base64_json_and_dpi() {
        let mut opts = base_options(ProcessingMode::Auto);
        let (fixed, per_page) = estimate_payload_bytes(&opts).unwrap();
        assert!(per_page > RAW_PAGE_BYTES * 4 / 3);
        opts.max_payload_bytes = fixed + 3 * per_page;
        let caps = BackendCapabilities {
            max_payload_bytes: Some(fixed + 2 * per_page),
            ..capable(true)
        };
        let plan = plan_document(&[5, 6, 7, 8, 9], &opts, &caps).unwrap();
        assert_eq!(plan.effective, ProcessingMode::Windowed);
        for window in plan.windows {
            assert!(
                fixed + per_page * window.source_pages.len() <= caps.max_payload_bytes.unwrap()
            );
        }
        opts.dpi *= 2;
        assert!(estimate_payload_bytes(&opts).unwrap().1 > per_page * 3);
        assert!(plan_document(&[5], &opts, &caps).is_err());
    }

    #[test]
    fn document_does_not_silently_split_for_page_or_payload_caps() {
        let opts = OcrOptions {
            pages_per_request: Some(2),
            ..base_options(ProcessingMode::Document)
        };
        assert!(plan_document(&[5, 6, 7], &opts, &capable(true)).is_err());
        let (fixed, per_page) = estimate_payload_bytes(&opts).unwrap();
        let caps = BackendCapabilities {
            max_payload_bytes: Some(fixed + per_page),
            ..capable(true)
        };
        let err = plan_document(&[5, 6], &opts, &caps)
            .unwrap_err()
            .to_string();
        assert!(err.contains("Document mode needs all 2"));
    }

    #[test]
    fn no_single_page_fit_is_an_error_even_in_pages_mode() {
        let opts = base_options(ProcessingMode::Pages);
        let (fixed, per_page) = estimate_payload_bytes(&opts).unwrap();
        for caps in [
            BackendCapabilities {
                context_limit: Some(1),
                ..capable(true)
            },
            BackendCapabilities {
                max_payload_bytes: Some(fixed + per_page - 1),
                ..capable(true)
            },
            BackendCapabilities {
                max_payload_bytes: Some(1),
                ..capable(true)
            },
        ] {
            assert!(plan_document(&[5], &opts, &caps).is_err());
        }
    }

    #[test]
    fn checked_arithmetic_rejects_extreme_inputs() {
        for opts in [
            OcrOptions {
                image_max_tokens: Some(u32::MAX),
                ..base_options(ProcessingMode::Auto)
            },
            OcrOptions {
                max_tokens: u32::MAX,
                ..base_options(ProcessingMode::Auto)
            },
            OcrOptions {
                dpi: u32::MAX,
                ..base_options(ProcessingMode::Auto)
            },
        ] {
            let error = plan_document(&[5], &opts, &capable(true))
                .unwrap_err()
                .to_string();
            assert!(error.contains("overflow"), "{error}");
        }
    }

    #[test]
    fn backend_zero_limits_are_not_treated_as_unknown() {
        for caps in [
            BackendCapabilities {
                context_limit: Some(0),
                ..capable(true)
            },
            BackendCapabilities {
                max_output_tokens: Some(0),
                ..capable(true)
            },
            BackendCapabilities {
                max_page_tokens: Some(0),
                ..capable(true)
            },
            BackendCapabilities {
                max_payload_bytes: Some(0),
                ..capable(true)
            },
        ] {
            assert!(plan_document(&[5], &base_options(ProcessingMode::Auto), &caps).is_err());
        }
    }

    #[test]
    fn instruction_and_custom_template_are_charged_before_images() {
        let opts = OcrOptions {
            prompt: "文".repeat(1000),
            chat_template: Some("x".repeat(5000)),
            context_size: 6000,
            ..base_options(ProcessingMode::Document)
        };
        assert!(plan_document(&[5], &opts, &capable(true)).is_err());
    }

    #[test]
    fn session_flag_does_not_promise_unbounded_context_or_kv_reuse() {
        let opts = OcrOptions {
            pages_per_request: Some(2),
            ..base_options(ProcessingMode::Document)
        };
        let caps = BackendCapabilities {
            document_session: true,
            ..capable(true)
        };
        assert!(plan_document(&[5, 6, 7], &opts, &caps).is_err());
        let plan = plan_document(&[5, 6], &opts, &caps).unwrap();
        assert!(plan
            .reason
            .contains("no scheduler/KV-reuse behavior is assumed"));
    }
}
