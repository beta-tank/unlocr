// OCR run command and related structures/helpers.

pub(crate) mod types;
pub(crate) mod validation;
pub(crate) mod worker;

use std::path::PathBuf;
use std::sync::atomic::Ordering;

use tauri::{AppHandle, Manager};

use crate::state::{AppState, Backend};
use crate::store::JobOptions;

// Re-export RunResult so main mod.rs continues to work.
pub(crate) use types::RunResult;

/// Run OCR on one or more PDFs using the already-loaded model.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub(crate) async fn run_ocr(
    app: AppHandle,
    inputs: Vec<String>,
    out_dir: String,
    out_file: Option<String>,
    max_tokens: Option<u32>,
    dpi: Option<u32>,
    prompt: Option<String>,
    keep_images: Option<bool>,
    save_layout_pdf: Option<bool>,
    repeat_penalty: Option<f32>,
    dry_multiplier: Option<f32>,
    dry_base: Option<f32>,
    dry_allowed_length: Option<u32>,
    dry_penalty_last_n: Option<i32>,
    temperature: Option<f32>,
    first_page: Option<u32>,
    last_page: Option<u32>,
    quant: Option<String>,
    output_mode: Option<String>,
    passwords: Option<Vec<String>>,
    repetition_profile: Option<String>,
    result_format: Option<String>,
    processing_mode: Option<unlocr::ProcessingMode>,
    pages_per_request: Option<usize>,
    max_output_tokens: Option<u32>,
    save_document: Option<bool>,
    image_document: Option<Vec<String>>,
) -> Result<RunResult, String> {
    // An explicit container is one job, not a batch selected by inference mode.
    let inputs = validation::input_identities(inputs, image_document.as_deref())?;
    let ordered_images =
        image_document.map(|paths| paths.into_iter().map(PathBuf::from).collect::<Vec<_>>());
    let (mut opts, mode) = validation::validate_and_prepare_options(
        &inputs,
        out_file.as_deref(),
        max_tokens,
        dpi,
        prompt,
        keep_images,
        repeat_penalty,
        dry_multiplier,
        dry_base,
        dry_allowed_length,
        dry_penalty_last_n,
        temperature,
        first_page,
        last_page,
        output_mode.as_deref(),
        passwords,
        result_format.as_deref(),
    )?;
    opts.save_layout_pdf = save_layout_pdf.unwrap_or(false);

    let out_dir = PathBuf::from(out_dir);

    {
        let state = app.state::<AppState>();
        state.cancel.store(false, Ordering::SeqCst);
        *state.last_used.lock().unwrap_or_else(|p| p.into_inner()) =
            Some(std::time::Instant::now());
    }

    let app_for_join = app.clone();
    let res = tauri::async_runtime::spawn_blocking(move || -> Result<RunResult, String> {
        let state = app.state::<AppState>();

        let pdftoppm = state
            .pdftoppm
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .ok_or("load a model first")?;

        let mut results = Vec::with_capacity(inputs.len());
        let mut artifacts = Vec::new();
        let mut warnings = Vec::new();
        // Accumulates the combined markdown of the processed input(s) so the
        // frontend can render a preview in `pages` mode (no combined file there).
        let mut combined_acc = String::new();
        let mut errors = Vec::new();
        let mut stopped = false;

        // The run's backend comes from the held model, never stale form fields.
        let _ = quant;
        let mut effective_config;
        {
            let guard = state.model.lock().unwrap_or_else(|p| p.into_inner());
            let lm = guard.as_ref().ok_or("load a model first")?;
            let is_local = matches!(&lm.backend, Backend::Local(_));
            opts.remote_profile = lm.effective_config.remote_profile;
            opts.image_max_tokens = lm.effective_config.image_max_tokens;
            opts.chat_template = lm.effective_config.chat_template.clone();

            let profile = validation::apply_repetition_profile(
                &mut opts,
                is_local,
                repetition_profile.as_deref(),
            )?;
            validation::apply_document_options(
                &mut opts,
                processing_mode,
                pages_per_request,
                max_output_tokens,
                save_document,
            )?;
            effective_config = types::effective_run_config(
                lm,
                &opts,
                mode,
                &profile,
                result_format.as_deref().unwrap_or("markdown"),
            )?;
            if let Some(images) = &ordered_images {
                effective_config["inputKind"] = "ordered-images".into();
                effective_config["orderedImages"] = serde_json::json!(images);
            }
            let job_opts = JobOptions::from_opts(
                lm.effective_config.quant.as_deref().unwrap_or(""),
                opts.max_tokens,
                opts.dpi,
                &opts.prompt,
                opts.keep_images,
            )
            .with_effective_config(effective_config.clone());

            for input in &inputs {
                match worker::process_single_input(
                    &app,
                    &state,
                    input,
                    ordered_images.as_deref(),
                    &opts,
                    &job_opts,
                    mode,
                    &out_dir,
                    out_file.as_deref(),
                    lm,
                    &pdftoppm,
                    &mut results,
                    &mut combined_acc,
                    &mut artifacts,
                    &mut warnings,
                    &mut effective_config,
                ) {
                    Ok(Some(())) => {}
                    Ok(None) => {
                        stopped = true;
                        break;
                    }
                    Err(e) => {
                        errors.push(e);
                        if state.cancel.load(Ordering::SeqCst) {
                            stopped = true;
                            break;
                        }
                        continue;
                    }
                }
            }
        }

        // Cancellation only closes the generation request, so retain the warm
        // backend for the next run. A late Stop after completion is harmless.
        state.cancel.store(false, Ordering::SeqCst);
        if !errors.is_empty() {
            if results.is_empty() {
                return Err(errors.join("; "));
            }
            eprintln!(
                "[run_ocr] {} input(s) failed: {}",
                errors.len(),
                errors.join("; ")
            );
            warnings.extend(errors);
        }
        if stopped && artifacts.is_empty() {
            return Err("stopped".to_string());
        }

        Ok(RunResult {
            paths: results,
            combined: combined_acc,
            effective_config,
            artifacts,
            warnings,
            stopped,
        })
    })
    .await;

    {
        let state = app_for_join.state::<AppState>();
        state.invalidate_job_outputs();
        *state.last_used.lock().unwrap_or_else(|p| p.into_inner()) =
            Some(std::time::Instant::now());
    }

    match res {
        Ok(val) => val,
        Err(e) => {
            let state = app_for_join.state::<AppState>();
            *state.model.lock().unwrap_or_else(|p| p.into_inner()) = None;
            Err(format!("ocr worker join failed: {e}"))
        }
    }
}
