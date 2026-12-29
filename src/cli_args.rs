use crate::Res;
use clap::{Parser, ValueEnum};
use std::path::PathBuf;

/// Default served model name for the legacy --gpu endpoint shortcut.
pub const UNLIMITED_OCR_REPO: &str = "baidu/Unlimited-OCR-2";
/// Legacy --gpu URL default; this does not identify or verify a backend.
pub const VLLM_LOCAL_URL: &str = "http://localhost:8000";

/// Command-line arguments for the unlocr application.
#[derive(Parser, Debug)]
#[command(
    name = "unlocr",
    version,
    about = "OCR PDFs to markdown via Unlimited-OCR-2 + llama.cpp"
)]
pub struct Args {
    /// Subcommand to execute (e.g. doctor, preflight)
    #[command(subcommand)]
    pub command: Option<Commands>,

    /// Input PDF/image file(s), folder(s), or glob pattern(s) (quote globs so
    /// the binary expands them; useful on Windows where PowerShell does not)
    pub inputs: Vec<PathBuf>,

    /// Recurse into subdirectories when an input is a folder
    #[arg(long)]
    pub recursive: bool,

    /// Read additional PDF/image paths from a text file (one per line; blank
    /// lines and lines starting with # are skipped)
    #[arg(long)]
    pub from_list: Option<PathBuf>,

    /// Recognize one ordered image document from FILE (one literal image path per
    /// line, relative to FILE's directory). Preserves order and repeated paths;
    /// skips blanks/# comments. No PDF, folder, or glob expansion. Processing mode
    /// remains independent; Auto still selects Pages on unverified backends.
    #[arg(long, value_name = "FILE", conflicts_with_all = ["inputs", "from_list", "recursive"])]
    pub image_document_list: Option<PathBuf>,

    /// User/open password for encrypted PDF input. Prefer the UNLOCR_PDF_PASSWORD
    /// env var or --password-file so the secret stays out of your shell history and
    /// unlocr's own argv. Note: poppler (pdfinfo/pdftoppm) is still invoked with the
    /// password as `-upw`, so it appears in the process list while those child
    /// processes run, whichever source you use. Ignored for unencrypted PDFs and
    /// image inputs.
    #[arg(long)]
    pub password: Option<String>,

    /// Read candidate PDF passwords from a text file (one per line; blank lines and
    /// lines starting with # are skipped). Each PDF is tried against every password
    /// until one unlocks it, so a batch of PDFs with different passwords works from
    /// one file. Keeps the secrets out of your shell history and unlocr's argv (but
    /// not out of poppler's `-upw` argv while it runs; see --password).
    #[arg(long)]
    pub password_file: Option<PathBuf>,

    /// Output directory for the .md files (default: current dir)
    #[arg(long, default_value = ".")]
    pub out: PathBuf,

    /// Output file path for the single-input case (e.g. report.md). Note: if a
    /// relative path is provided, it is joined under the `--out` directory rather
    /// than overriding it. An absolute path is used verbatim. `.md` is appended
    /// when no extension is given. Rejected with multiple inputs (use --out <DIR>).
    #[arg(short = 'o', long)]
    pub output: Option<PathBuf>,

    /// Output layout: `single` writes one `{stem}.md` (default); `pages` writes a
    /// `{stem}/page-N.md` folder (one file per page); `both` writes the combined
    /// file and the folder. `--output`/`-o` is ignored for the folder name in
    /// `pages`/`both` (the folder uses the input stem; a warning is printed).
    #[arg(long, value_enum, default_value_t = OutputModeArg::Single)]
    pub output_mode: OutputModeArg,

    /// Application-side result conversion: markdown (default), ordinary text,
    /// or unmodified model markup. Explicit selection overrides legacy --task behavior.
    #[arg(long, value_parser = ["markdown", "text", "raw"])]
    pub result_format: Option<String>,

    /// Quality tier, an alias for a model quant:
    /// best=BF16 (5.88GB), good=Q8_0 (3.13GB, default), less=AD-Q4_K (2.02GB).
    #[arg(long, value_enum, default_value_t = Quality::Good)]
    pub quality: Quality,

    /// Exact quant tag (matches Unlimited-OCR-2-<QUANT>.gguf), e.g. AD-Q6_K.
    /// Overrides --quality when set.
    #[arg(long)]
    pub quant: Option<String>,

    /// Legacy per-page output-token estimate/limit. In document/windowed mode,
    /// each request reserves this many tokens per page; --max-output-tokens caps
    /// the whole request without silently reducing the per-page estimate.
    #[arg(long, default_value_t = 8000)]
    pub max_tokens: u32,

    /// Inference strategy, independent of --output-mode. Auto uses pages until
    /// multi-page inference is verified; document/windowed are experimental.
    #[arg(long, value_enum, default_value_t = ProcessingModeArg::Auto)]
    pub processing_mode: ProcessingModeArg,

    /// Maximum pages per request (budgets may require smaller windows)
    #[arg(long)]
    pub pages_per_request: Option<usize>,

    /// Output-token ceiling per request (not per page)
    #[arg(long)]
    pub max_output_tokens: Option<u32>,

    /// Maximum serialized request size in bytes (default: 64 MiB)
    #[arg(long, default_value_t = 64 * 1024 * 1024)]
    pub max_payload_bytes: usize,

    /// Save raw responses, the structured document, and its resource manifest.
    /// Incomplete runs always save these artifacts before returning failure.
    #[arg(long)]
    pub save_document: bool,

    /// Instruction preset: markdown uses the trained v2 instruction (default).
    /// grounding/free/figure are experimental legacy prompts. Ignored when
    /// --prompt is set. Use --result-format to choose output conversion explicitly.
    #[arg(long, value_enum, default_value_t = Task::Markdown)]
    pub task: Task,

    /// OCR prompt sent with every page. Overrides --task when set.
    #[arg(long)]
    pub prompt: Option<String>,

    /// Pages to OCR: a single page ("5") or an inclusive 1-based range ("5-9").
    /// Omit to OCR all pages. Applies to every input PDF.
    #[arg(long)]
    pub pages: Option<String>,

    /// Rasterization DPI passed to pdftoppm (size of the PNG handed to the model)
    #[arg(long, default_value_t = 144)]
    pub dpi: u32,

    /// Expert vision-token limit (--image-max-tokens). The pinned v2 port uses
    /// 273 for Base; omit for default dynamic tiling (Gundam). Local mode only.
    #[arg(long)]
    pub image_max_tokens: Option<u32>,

    /// Expert chat template override forwarded to llama-server's --chat-template.
    /// Omit to use the built-in v2 template. Local mode only.
    #[arg(long)]
    pub chat_template: Option<String>,

    /// Sampling repetition penalty (e.g. 1.3) sent with every page. Helps escape
    /// repeated output; the current local profile needs v2 quality comparison.
    /// Defaults to 1.3 on the local GGUF path; pass a value to override.
    /// Inert/omitted for remote (`--endpoint`/`--gpu`) mode.
    #[arg(long)]
    pub repeat_penalty: Option<f32>,

    /// DRY sampler strength (llama.cpp `dry_multiplier`) sent with every page.
    /// Penalizes repeated sequences, using a different mechanism from upstream's
    /// no-repeat n-gram processor. Defaults to
    /// 1.0 on the local GGUF path; pass 0 to disable. Inert/omitted for remote
    /// (`--endpoint`/`--gpu`) mode, whose server rejects llama.cpp-only fields.
    #[arg(long)]
    pub dry_multiplier: Option<f32>,

    /// Base for llama.cpp's DRY exponential penalty growth (`dry_base`), sent
    /// only when --dry-multiplier is also set (a dry_base with DRY disabled is
    /// inert). Server default (1.75) applies when omitted; no local default is
    /// injected here. Higher values ramp the penalty more aggressively past
    /// dry_allowed_length. Inert/omitted for remote (`--endpoint`/`--gpu`) mode.
    #[arg(long)]
    pub dry_base: Option<f32>,

    /// DRY allowed run length (`dry_allowed_length`): tokens DRY tolerates before
    /// penalizing repeats. Sent only when --dry-multiplier is also set. Omitted =
    /// the local default of 4; pass 2 (the community anti-loop value) for dense
    /// math pages that still loop. Inert for remote (`--endpoint`/`--gpu`) mode.
    #[arg(long)]
    pub dry_allowed_length: Option<u32>,

    /// DRY scan window (`dry_penalty_last_n`): -1 = whole context (the anti-loop
    /// value, translated to the fixed local context size of 32768 on the HTTP
    /// wire), 0 = disabled, >0 = a fixed window. Sent only when --dry-multiplier
    /// is also set; omitted = server default. Inert for remote mode.
    #[arg(long, allow_hyphen_values = true)]
    pub dry_penalty_last_n: Option<i32>,

    /// Sampling temperature (e.g. 0.2 for slight variability). Defaults to 0 for
    /// deterministic OCR output (matches the historical fixed behavior and the
    /// upstream README's recommendation). Unlike the llama.cpp-only DRY/repeat-
    /// penalty knobs, this is a standard OpenAI field: it applies to both local
    /// and remote (`--endpoint`/`--gpu`) mode.
    #[arg(long)]
    pub temperature: Option<f32>,

    /// Path to llama-server (default: PATH / Homebrew)
    #[arg(long)]
    pub llama_bin: Option<PathBuf>,

    /// Model cache directory (default: executable directory)
    #[arg(long)]
    pub model_dir: Option<PathBuf>,

    /// Use this model GGUF directly, skipping the HF download and the
    /// Unlimited-OCR-2-<quant>.gguf naming convention. With this set,
    /// --quant/--quality/--model-dir no longer select the model file.
    #[arg(long)]
    pub model: Option<PathBuf>,

    /// Projector (mmproj) GGUF override. Omit to use the standard
    /// cached/downloaded projector. Requires --model.
    #[arg(long)]
    pub mmproj: Option<PathBuf>,

    /// Port for llama-server (0 = auto-pick a free port)
    #[arg(long, default_value_t = 0)]
    pub port: u16,

    /// Keep the intermediate page PNGs instead of deleting them
    #[arg(long)]
    pub keep_images: bool,

    /// Remote OpenAI-compatible endpoint base URL (e.g. http://host:8080). When
    /// set, skips the local llama-server spawn and model download: inputs are
    /// rasterized locally and OCR'd against this endpoint. Server/model support
    /// must be checked separately; a URL or model name never selects a profile.
    /// --quant/--quality/--llama-bin/--port are ignored in this mode.
    #[arg(long)]
    pub endpoint: Option<String>,

    /// Bearer token for --endpoint. Prefer the UNLOCR_API_KEY env var so the key
    /// does not leak via the process list / shell history.
    #[arg(long)]
    pub endpoint_key: Option<String>,

    /// Model name to send in the request body (required by litellm/vLLM gateways;
    /// omit for a bare remote llama-server).
    #[arg(long)]
    pub endpoint_model: Option<String>,

    /// Explicit remote wire protocol. Generic OpenAI is single-page and
    /// unverified; pinned-llama/sglang-ocr2 enable experimental multi-page
    /// requests, not verified inference. Never inferred from URL/model name.
    #[arg(long, value_enum, default_value_t = EndpointProfileArg::GenericOpenai)]
    pub endpoint_profile: EndpointProfileArg,

    /// JSON SGLang OCR2 configuration from the matching customized Python wheel:
    /// custom_logit_processor, processor_revision, crop_mode, max_page_tokens.
    /// Requires --endpoint-profile sglang-ocr2 and --endpoint-model.
    #[arg(long, value_name = "FILE")]
    pub sglang_config: Option<PathBuf>,

    /// Legacy URL/model shortcut: defaults --endpoint to http://localhost:8000
    /// and --endpoint-model to baidu/Unlimited-OCR-2. Uses unverified generic
    /// OpenAI unless --endpoint-profile is explicitly selected. Start a
    /// compatible server separately; this flag does not verify GPU/model support.
    #[arg(long)]
    pub gpu: bool,
}

impl Args {
    /// Explicit container lists deliberately bypass expand_inputs' sort/dedup.
    pub(crate) fn resolved_inputs(&self) -> Res<Vec<PathBuf>> {
        let Some(list) = &self.image_document_list else {
            return unlocr::inputs::expand_inputs(
                &self.inputs,
                self.from_list.as_deref(),
                self.recursive,
            );
        };
        let text = std::fs::read_to_string(list)
            .map_err(|e| format!("--image-document-list {}: {e}", list.display()))?;
        let root = list.parent().unwrap_or(std::path::Path::new("."));
        let mut images = Vec::new();
        for line in text
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.starts_with('#'))
        {
            let path = root.join(line);
            if !unlocr::inputs::is_image(&path) || !path.is_file() {
                return Err(format!("{}: ordered documents require literal image files (no PDFs, folders, or globs)", path.display()).into());
            }
            images.push(path);
        }
        if images.is_empty() {
            return Err("--image-document-list contains no images".into());
        }
        Ok(images)
    }
}

/// Subcommands available in the unlocr CLI.
#[derive(clap::Subcommand, Debug, Clone)]
pub enum Commands {
    /// Validate system dependencies, model files, RAM, and disk space
    Doctor {
        /// Path to llama-server (default: PATH / Homebrew)
        #[arg(long)]
        llama_bin: Option<PathBuf>,

        /// Model cache directory (default: per-OS cache dir)
        #[arg(long)]
        model_dir: Option<PathBuf>,

        /// Exact quant tag (matches Unlimited-OCR-2-<QUANT>.gguf), e.g. Q8_0, AD-Q4_K.
        #[arg(long, default_value = "Q8_0")]
        quant: String,
    },
    /// Alias for doctor
    Preflight {
        /// Path to llama-server (default: PATH / Homebrew)
        #[arg(long)]
        llama_bin: Option<PathBuf>,

        /// Model cache directory (default: per-OS cache dir)
        #[arg(long)]
        model_dir: Option<PathBuf>,

        /// Exact quant tag (matches Unlimited-OCR-2-<QUANT>.gguf), e.g. Q8_0, AD-Q4_K.
        #[arg(long, default_value = "Q8_0")]
        quant: String,
    },
}

/// Quality tiers for selecting the GGUF model quantization level. A friendly
/// 3-way alias over the five-quant lineup in `unlocr::model::KNOWN_QUANTS`
/// (`tier` field there cross-references these same 3 tags) -- keep the two in
/// sync if a tier's underlying quant ever changes.
#[derive(Copy, Clone, Debug, ValueEnum, PartialEq, Eq)]
pub enum Quality {
    /// BF16 (5.88GB), highest fidelity
    Best,
    /// Q8_0 (3.13GB), near-lossless
    Good,
    /// AD-Q4_K (2.02GB), smallest
    Less,
}

impl Quality {
    /// Returns the exact quantization tag corresponding to this quality tier.
    pub fn quant(self) -> &'static str {
        match self {
            Quality::Best => "BF16",
            Quality::Good => "Q8_0",
            Quality::Less => "AD-Q4_K",
        }
    }
}

/// OCR 2's trained parsing instruction plus legacy DeepSeek-OCR task prompts.
/// `--prompt` overrides the resolved string for full control. Output conversion
/// is implemented by the application, not guaranteed by any prompt.
#[derive(Copy, Clone, Debug, ValueEnum, PartialEq, Eq)]
pub enum Task {
    /// Trained v2 parsing instruction. The default.
    Markdown,
    /// Experimental legacy grounding instruction; defaults to raw output.
    Grounding,
    /// Experimental legacy free-OCR instruction; defaults to text output.
    Free,
    /// Experimental legacy figure instruction.
    Figure,
}

impl Task {
    /// Returns the prompt string corresponding to this task preset.
    pub fn prompt(self) -> &'static str {
        match self {
            // Keep in sync with OcrOptions::default().prompt (the no-flags default).
            Task::Markdown => "Multi page parsing.",
            Task::Grounding => "<|grounding|>Convert the document to markdown.",
            Task::Free => "Free OCR.",
            Task::Figure => "Parse the figure.",
        }
    }
}

/// On-disk layout for OCR output. clap value-enum mirroring the lib's clap-free
/// `unlocr::OutputMode` (kept separate so the lib never depends on clap).
#[derive(Copy, Clone, Debug, ValueEnum, PartialEq, Eq)]
pub enum OutputModeArg {
    /// One `{stem}.md` with every page concatenated. The default.
    Single,
    /// A `{stem}/page-N.md` folder, one file per page.
    Pages,
    /// Both the combined `{stem}.md` and the per-page folder.
    Both,
}

impl OutputModeArg {
    /// Convert to the lib's clap-free enum.
    pub fn to_mode(self) -> unlocr::OutputMode {
        match self {
            OutputModeArg::Single => unlocr::OutputMode::Single,
            OutputModeArg::Pages => unlocr::OutputMode::Pages,
            OutputModeArg::Both => unlocr::OutputMode::Both,
        }
    }
}

/// CLI spelling stays separate from the core's clap-free inference enum.
#[derive(Copy, Clone, Debug, ValueEnum, PartialEq, Eq)]
pub enum ProcessingModeArg {
    Auto,
    Document,
    Windowed,
    Pages,
}

impl ProcessingModeArg {
    pub fn to_mode(self) -> unlocr::ProcessingMode {
        match self {
            Self::Auto => unlocr::ProcessingMode::Auto,
            Self::Document => unlocr::ProcessingMode::Document,
            Self::Windowed => unlocr::ProcessingMode::Windowed,
            Self::Pages => unlocr::ProcessingMode::Pages,
        }
    }
}

/// Explicit mapping to the core's serde names (generic_open_ai, pinned_llama,
/// sglang_ocr2); the public CLI uses hyphenated values.
#[derive(Copy, Clone, Debug, ValueEnum, PartialEq, Eq)]
pub enum EndpointProfileArg {
    #[value(name = "generic-openai")]
    GenericOpenai,
    PinnedLlama,
    SglangOcr2,
}

impl EndpointProfileArg {
    pub fn to_profile(self) -> unlocr::server::ProtocolProfile {
        match self {
            Self::GenericOpenai => unlocr::server::ProtocolProfile::GenericOpenAi,
            Self::PinnedLlama => unlocr::server::ProtocolProfile::PinnedLlama,
            Self::SglangOcr2 => unlocr::server::ProtocolProfile::SglangOcr2,
        }
    }
}

impl Args {
    /// Canonical Args -> Options conversion, used for early validation and for
    /// execution. Keep numeric guards in OcrOptions::validate, before downloads.
    pub fn ocr_options(&self) -> Res<unlocr::OcrOptions> {
        let local = self.endpoint.is_none() && !self.gpu;
        let mut opts = unlocr::OcrOptions {
            quant: self
                .quant
                .clone()
                .unwrap_or_else(|| self.quality.quant().to_string()),
            max_tokens: self.max_tokens,
            processing_mode: self.processing_mode.to_mode(),
            pages_per_request: self.pages_per_request,
            max_output_tokens: self.max_output_tokens,
            max_payload_bytes: self.max_payload_bytes,
            save_document: self.save_document,
            remote_profile: self.endpoint_profile.to_profile(),
            dpi: self.dpi,
            prompt: self.resolved_prompt(),
            result_format: self.resolved_result_format(),
            port: self.port,
            model_dir: self.model_dir.clone(),
            keep_images: self.keep_images,
            image_max_tokens: self.image_max_tokens,
            chat_template: self.chat_template.clone(),
            repeat_penalty: self.repeat_penalty.or(local.then_some(1.3)),
            dry_multiplier: self.dry_multiplier.or(local.then_some(1.0)),
            dry_base: self.dry_base,
            dry_allowed_length: self.dry_allowed_length,
            dry_penalty_last_n: self.dry_penalty_last_n,
            temperature: self.temperature,
            pages: self.resolved_pages()?,
            // No context flag: local llama-server still has a fixed 32768 context.
            ..unlocr::OcrOptions::default()
        };
        opts.validate()?;
        opts.passwords = self.resolved_passwords()?;
        Ok(opts)
    }

    /// Read and reject invalid protocol configuration before downloads/probes.
    pub fn resolved_sglang_config(&self) -> Res<Option<unlocr::server::SglangOcr2Config>> {
        if self.endpoint.is_none() && !self.gpu {
            if self.endpoint_profile != EndpointProfileArg::GenericOpenai
                || self.sglang_config.is_some()
            {
                return Err(
                    "--endpoint-profile/--sglang-config require --endpoint or --gpu".into(),
                );
            }
            return Ok(None);
        }
        if self.endpoint_profile != EndpointProfileArg::SglangOcr2 {
            if self.sglang_config.is_some() {
                return Err("--sglang-config requires --endpoint-profile sglang-ocr2".into());
            }
            return Ok(None);
        }
        let file = self
            .sglang_config
            .as_ref()
            .ok_or("--endpoint-profile sglang-ocr2 requires --sglang-config FILE")?;
        if self
            .endpoint_model
            .as_deref()
            .is_none_or(|name| name.trim().is_empty())
        {
            return Err("--endpoint-profile sglang-ocr2 requires --endpoint-model (the server's served name)".into());
        }
        let bytes =
            std::fs::read(file).map_err(|e| format!("--sglang-config {}: {e}", file.display()))?;
        let config: unlocr::server::SglangOcr2Config = serde_json::from_slice(&bytes)
            .map_err(|e| format!("--sglang-config {}: {e}", file.display()))?;
        if config.custom_logit_processor.trim().is_empty()
            || config.processor_revision.trim().is_empty()
            || config.max_page_tokens == 0
        {
            return Err("--sglang-config requires a nonempty custom_logit_processor/processor_revision and positive max_page_tokens".into());
        }
        Ok(Some(config))
    }

    /// Explicit representation always wins. Preserve the old CLI prompt-based
    /// behavior only when --result-format is absent; library/GUI callers use the
    /// typed field directly and never infer format from a prompt.
    pub fn resolved_result_format(&self) -> unlocr::ResultFormat {
        if let Some(format) = &self.result_format {
            // clap's value parser has already checked these exact values.
            return unlocr::parse_result_format(format).expect("validated result format");
        }
        let prompt = self.resolved_prompt();
        if prompt.contains("<|grounding|>") {
            unlocr::ResultFormat::Raw
        } else if prompt.trim() == "Free OCR." {
            unlocr::ResultFormat::Text
        } else {
            unlocr::ResultFormat::Markdown
        }
    }

    /// The OCR prompt to use: explicit `--prompt` wins; otherwise the `--task`
    /// preset. Mirrors the --quant-over---quality override pattern.
    pub fn resolved_prompt(&self) -> String {
        self.prompt
            .clone()
            .unwrap_or_else(|| self.task.prompt().to_string())
    }

    /// Fill legacy URL/model defaults only where unset. This never selects or
    /// verifies a protocol profile. No-op unless `--gpu` is passed.
    pub fn apply_gpu_defaults(&mut self) {
        if !self.gpu {
            return;
        }
        if self.endpoint.is_none() {
            self.endpoint = Some(VLLM_LOCAL_URL.to_string());
        }
        if self.endpoint_model.is_none() {
            self.endpoint_model = Some(UNLIMITED_OCR_REPO.to_string());
        }
    }

    /// Parse `--pages` into a 1-based inclusive `(first, last)` range, or None when
    /// the flag is absent (= all pages). Accepts "5" (single) and "5-9" (range).
    /// Rejects 0, reversed ranges, and non-numeric input so a bad flag fails before
    /// any spawn rather than silently OCR'ing the wrong pages.
    pub fn resolved_pages(&self) -> Res<Option<(u32, Option<u32>)>> {
        Ok(match &self.pages {
            None => None,
            Some(s) => Some(parse_pages(s)?),
        })
    }

    /// Collect candidate PDF passwords. `--password` overrides the
    /// `UNLOCR_PDF_PASSWORD` env var (the env is the *default* for that slot, per the
    /// README), so at most one of the two is used; then each line of
    /// `--password-file` (trimmed; blank and `#`-prefixed lines skipped, mirroring
    /// `--from-list`) is appended as an additional candidate. Empty when none are
    /// given (the common case), which `pdf::select_password` treats as "no
    /// password". Duplicates are kept as-is: the extra probe is cheap and dropping
    /// them would need an allocation for no real gain.
    pub fn resolved_passwords(&self) -> Res<Vec<String>> {
        let mut out = Vec::new();
        if let Some(pw) = &self.password {
            out.push(pw.clone());
        } else if let Ok(pw) = std::env::var("UNLOCR_PDF_PASSWORD") {
            if !pw.is_empty() {
                out.push(pw);
            }
        }
        if let Some(file) = &self.password_file {
            let text = std::fs::read_to_string(file)
                .map_err(|e| format!("--password-file {}: {e}", file.display()))?;
            for line in text.lines() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                out.push(line.to_string());
            }
        }
        Ok(out)
    }
}

/// Pure parser for the `--pages` value. Split out for unit testing. The CLI always
/// yields a closed range (last is `Some`); the open upper bound only exists in the
/// GUI path. Single "5" -> (5, Some(5)); "5-9" -> (5, Some(9)).
pub fn parse_pages(s: &str) -> Res<(u32, Option<u32>)> {
    let s = s.trim();
    let parse_one = |p: &str| -> Res<u32> {
        let n: u32 = p
            .trim()
            .parse()
            .map_err(|_| format!("invalid page number: {p:?}"))?;
        if n == 0 {
            return Err("page numbers are 1-based; 0 is not valid".into());
        }
        Ok(n)
    };
    let (first, last) = match s.split_once('-') {
        Some((a, b)) => (parse_one(a)?, parse_one(b)?),
        None => {
            let n = parse_one(s)?;
            (n, n)
        }
    };
    if last < first {
        return Err(format!("page range is reversed: {first}-{last}").into());
    }
    Ok((first, Some(last)))
}

#[cfg(test)]
mod result_format_tests {
    use super::*;
    use unlocr::ResultFormat;

    #[test]
    fn explicit_result_format_overrides_legacy_prompt_defaults() {
        for (args, expected) in [
            (vec!["unlocr", "x.pdf"], ResultFormat::Markdown),
            (
                vec!["unlocr", "x.pdf", "--task", "grounding"],
                ResultFormat::Raw,
            ),
            (
                vec!["unlocr", "x.pdf", "--task", "free"],
                ResultFormat::Text,
            ),
            (
                vec![
                    "unlocr",
                    "x.pdf",
                    "--task",
                    "grounding",
                    "--result-format",
                    "markdown",
                ],
                ResultFormat::Markdown,
            ),
            (
                vec!["unlocr", "x.pdf", "--result-format", "text"],
                ResultFormat::Text,
            ),
            (
                vec!["unlocr", "x.pdf", "--result-format", "raw"],
                ResultFormat::Raw,
            ),
        ] {
            assert_eq!(Args::parse_from(args).resolved_result_format(), expected);
        }
        assert!(Args::try_parse_from(["unlocr", "x.pdf", "--result-format", "html"]).is_err());
    }
}
