use super::{
    ocr_via, ocr_via_stream, BackendCapabilities, BackendKind, BackendProvenance,
    DocumentOcrResult, ImageOcr, LocalStartup, ManagedEngineIdentity, OcrRequest, OcrResult,
    ProtocolProfile, HEALTH_TIMEOUT,
};
use crate::Res;
use std::ffi::OsString;
use std::io::Read;
use std::path::Path;
#[cfg(test)]
use std::process::Command;
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

/// Manages the local llama-server process lifecycle.
pub struct Server {
    child: Child,
    #[allow(dead_code)]
    stderr_log: tempfile::NamedTempFile,
    /// The port on which the server is running.
    pub port: u16,
    image_max_tokens: Option<u32>,
    provenance: Box<BackendProvenance>,
    #[cfg(windows)]
    #[allow(dead_code)]
    job_handle: Option<win_job::JobHandle>,
}

#[cfg(windows)]
/// Windows-specific process grouping helper using Job Objects.
mod win_job {
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    /// A safe wrapper around a Windows Job Object handle.
    ///
    /// The wrapped handle is closed when this wrapper is dropped.
    pub struct JobHandle(HANDLE);

    unsafe impl Send for JobHandle {}
    unsafe impl Sync for JobHandle {}

    impl Drop for JobHandle {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    /// Creates a Job Object with kill-on-close limits and binds the child process to it.
    ///
    /// This ensures that the child process is automatically terminated by the OS
    /// if the parent process exits or is terminated.
    pub fn bind_child(child: &Child) -> Result<Option<JobHandle>, String> {
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return Err("CreateJobObjectW failed".into());
            }

            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;

            let res = SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const _,
                std::mem::size_of_val(&info) as u32,
            );
            if res == 0 {
                CloseHandle(job);
                return Err("SetInformationJobObject failed".into());
            }

            let child_handle = child.as_raw_handle() as HANDLE;
            let res = AssignProcessToJobObject(job, child_handle);
            if res == 0 {
                CloseHandle(job);
                return Err("AssignProcessToJobObject failed".into());
            }

            Ok(Some(JobHandle(job)))
        }
    }
}

fn await_health(child: &mut Child, stderr_log: &tempfile::NamedTempFile, port: u16) -> Res<()> {
    let url = format!("http://127.0.0.1:{}/health", port);
    let deadline = Instant::now() + HEALTH_TIMEOUT;
    loop {
        // If the process already exited, the model failed to load.
        if let Some(status) = child.try_wait()? {
            return Err(format!(
                "llama-server exited ({status}) before becoming healthy. \
                 Check the startup log for model/projector compatibility, unsupported \
                 options, or insufficient memory.\n--- llama-server stderr ---\n{}",
                read_stderr_log(stderr_log)
            )
            .into());
        }
        if ureq::get(&url)
            .timeout(Duration::from_secs(2))
            .call()
            .is_ok()
        {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "llama-server did not become healthy within {}s.\n--- llama-server stderr ---\n{}",
                HEALTH_TIMEOUT.as_secs(),
                read_stderr_log(stderr_log)
            )
            .into());
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn read_stderr_log(stderr_log: &tempfile::NamedTempFile) -> String {
    let mut bytes = Vec::new();
    if let Ok(mut f) = stderr_log.reopen() {
        let _ = f.read_to_end(&mut bytes);
    }
    let s = String::from_utf8_lossy(&bytes);
    // keep the tail; startup logs can be long
    let tail: String = s
        .lines()
        .rev()
        .take(20)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join("\n");
    tail
}

impl Server {
    /// OS process id of the spawned llama-server. The GUI stashes this so it can
    /// kill the server out-of-band (Stop) without holding the lock that owns the
    /// `Server`. Unused by the CLI (server is dropped, not killed by pid).
    #[allow(dead_code)]
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Spawn llama-server. `image_max_tokens` (Some) adds `--image-max-tokens N`
    /// (DeepSeek-OCR detail knob); `chat_template` (Some) adds `--chat-template
    /// <name>` (e.g. "deepseek-ocr"). Defaults use one sequence (required by
    /// Unlimited-OCR-2), Jinja, and a bounded 32768-token context.
    pub fn start(
        bin: &Path,
        model: &Path,
        mmproj: &Path,
        port: u16,
        image_max_tokens: Option<u32>,
        chat_template: Option<&str>,
    ) -> Res<Server> {
        // Hash the selected files once per load, never per request/document. A
        // custom filename/quant does not establish a known repository revision.
        let provenance = local_provenance(bin, model, mmproj, image_max_tokens, chat_template);
        let max_attempts = if port == 0 { 5 } else { 1 };
        let mut last_err = None;

        for attempt in 1..=max_attempts {
            let current_port = if port == 0 {
                match super::free_port() {
                    Ok(p) => p,
                    Err(e) => {
                        last_err = Some(e);
                        continue;
                    }
                }
            } else {
                port
            };

            // Capture stderr to a temp file so we can show the real error if the
            // model fails to load (e.g. a llama.cpp build without DeepSeek-OCR).
            let stderr_log = tempfile::Builder::new()
                .prefix("unlocr-llama-server-")
                .suffix(".log")
                .tempfile()?;
            let stderr_handle = stderr_log.reopen()?;

            let mut cmd = crate::process::command(bin);
            cmd.args(server_args(
                model,
                mmproj,
                current_port,
                image_max_tokens,
                chat_template,
            ));
            #[cfg(target_os = "linux")]
            {
                use std::os::unix::process::CommandExt;
                unsafe {
                    cmd.pre_exec(|| {
                        libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                        Ok(())
                    });
                }
            }

            let launch_command = format!("{cmd:?}");
            let mut child = cmd
                .stdout(Stdio::null())
                .stderr(Stdio::from(stderr_handle))
                .spawn()
                .map_err(|e| format!("failed to launch llama-server: {e}"))?;

            match await_health(&mut child, &stderr_log, current_port) {
                Ok(()) => {
                    #[cfg(windows)]
                    let job_handle = win_job::bind_child(&child).ok().flatten();

                    return Ok(Server {
                        child,
                        stderr_log,
                        port: current_port,
                        image_max_tokens,
                        provenance: Box::new(provenance),
                        #[cfg(windows)]
                        job_handle,
                    });
                }
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();

                    let err_str = e.to_string();
                    let is_bind_error = err_str.contains("address already in use")
                        || err_str.contains("Address already in use")
                        || err_str.contains("bind failed")
                        || err_str.contains("port already in use")
                        || err_str.contains("already in use")
                        || err_str.contains("WSAEADDRINUSE");

                    // Keep the full startup log on failure: the GUI may only have
                    // room for the tail, and the child console closes on Windows.
                    let log_info = match stderr_log.keep() {
                        Ok((_, path)) => {
                            format!("Full llama-server stderr log: {}", path.display())
                        }
                        Err(err) => format!("Could not preserve llama-server stderr log: {err}"),
                    };
                    last_err = Some(format!("{e}\nCommand: {launch_command}\n{log_info}").into());

                    if !is_bind_error {
                        break;
                    }
                    if attempt < max_attempts && port == 0 {
                        eprintln!(
                            "warning: port {current_port} failed to bind (attempt {attempt}/{max_attempts}). Retrying..."
                        );
                    }
                }
            }
        }

        Err(last_err.unwrap_or_else(|| "Failed to start llama-server after retries".into()))
    }

    #[allow(dead_code)]
    fn read_stderr(&self) -> String {
        read_stderr_log(&self.stderr_log)
    }

    /// Send one image + prompt, return the model's markdown.
    #[allow(clippy::too_many_arguments)]
    pub fn ocr_image(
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
    ) -> Res<OcrResult> {
        ocr_via(
            &format!("http://127.0.0.1:{}", self.port),
            None,
            None,
            prompt,
            data_uri,
            max_tokens,
            temperature.unwrap_or(0.0),
            repeat_penalty,
            dry_multiplier,
            dry_base,
            dry_allowed_length,
            dry_penalty_last_n,
        )
    }
}

fn local_provenance(
    bin: &Path,
    model: &Path,
    mmproj: &Path,
    image_max_tokens: Option<u32>,
    chat_template: Option<&str>,
) -> BackendProvenance {
    let managed_engine = managed_engine_identity(bin);
    BackendProvenance {
        kind: BackendKind::Local,
        configured_model: model.file_name().map(|s| s.to_string_lossy().into_owned()),
        model_sha256: crate::model::file_sha256(model).ok(),
        projector_sha256: crate::model::file_sha256(mmproj).ok(),
        engine_sha256: crate::model::file_sha256(bin).ok(),
        engine_library: managed_engine.as_ref().map(|_| "llama.cpp".into()),
        engine_revision: managed_engine.as_ref().map(|m| m.llama_revision.clone()),
        managed_engine,
        local_startup: Some(LocalStartup {
            image_max_tokens,
            chat_template: chat_template.map(str::to_owned),
            context_size: super::LOCAL_CONTEXT_SIZE as u32,
            parallel_sequences: 1,
            context_shift: false,
            special: true,
            jinja: true,
        }),
        ..Default::default()
    }
}

/// Reuse the managed resolver's archive/executable verification. Neither a path
/// resembling the cache nor a mutable manifest alone can establish build identity.
fn managed_engine_identity(bin: &Path) -> Option<ManagedEngineIdentity> {
    let canonical = bin.canonicalize().ok()?;
    let tools = canonical
        .ancestors()
        .find(|p| p.file_name().is_some_and(|n| n == "tools"))?;
    let verified = crate::tools::find_cached_tool(tools.parent()?, "llama-server")?;
    if verified.canonicalize().ok()? != canonical {
        return None;
    }
    let payload = canonical
        .ancestors()
        .find(|p| p.file_name().is_some_and(|n| n == "payload"))?;
    // Only these already-verified identity fields are retained; never archive URL.
    serde_json::from_slice(&std::fs::read(payload.parent()?.join("manifest.json")).ok()?).ok()
}

/// Build the llama-server argument vector (everything after the binary path).
/// Split out so the optional-flag wiring (`--image-max-tokens`, `--chat-template`)
/// is unit-testable without spawning a process. Returns `OsString`s so model /
/// mmproj paths are passed losslessly (a non-UTF8 cache path must not be mangled
/// into U+FFFD the way `to_string_lossy` would).
pub(crate) fn server_args(
    model: &Path,
    mmproj: &Path,
    port: u16,
    image_max_tokens: Option<u32>,
    chat_template: Option<&str>,
) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec![
        "-m".into(),
        model.as_os_str().to_owned(),
        "--mmproj".into(),
        mmproj.as_os_str().to_owned(),
        // The Unlimited-OCR-2 graph rejects n_seq_max > 1. Do not rely on
        // llama-server's auto parallelism (b11913 selects four sequences).
        "-np".into(),
        "1".into(),
        // Avoid allocating the model's potentially huge training context.
        "-c".into(),
        super::LOCAL_CONTEXT_SIZE.to_string().into(),
        // b11913 tools/server/README.md documents this flag. Ordinary context
        // shifting cannot preserve this patch's page-aware token history.
        "--no-context-shift".into(),
        // b11913 accept_special_token reads this startup setting. Preserve all
        // structural tokens, not only printable PAGE (no SGLang-only body flag).
        "--special".into(),
        "--jinja".into(),
        "--host".into(),
        "127.0.0.1".into(),
        "--port".into(),
        port.to_string().into(),
    ];
    // Optional DeepSeek-OCR knobs; omitted entirely when None so the baseline
    // invocation is byte-for-byte unchanged.
    if let Some(n) = image_max_tokens {
        args.push("--image-max-tokens".into());
        args.push(n.to_string().into());
    }
    if let Some(tmpl) = chat_template {
        args.push("--chat-template".into());
        args.push(tmpl.into());
    }
    args
}

impl ImageOcr for Server {
    fn document_provenance(&self) -> BackendProvenance {
        self.provenance.as_ref().clone()
    }

    fn document_generation_parameters(
        &self,
        request: &OcrRequest,
    ) -> Res<Option<serde_json::Value>> {
        super::document::generation_parameters(
            ProtocolProfile::PinnedLlama,
            &request.generation,
            request.pages.len(),
            None,
        )
        .map(Some)
    }

    fn capabilities(&self) -> BackendCapabilities {
        BackendCapabilities {
            pinned_image_max_tokens: self.image_max_tokens,
            ..ProtocolProfile::PinnedLlama.capabilities()
        }
    }

    fn document_payload_bytes(&self, request: &OcrRequest, streaming: bool) -> Res<usize> {
        super::document::json_bytes(&super::document::build_payload(
            ProtocolProfile::PinnedLlama,
            None,
            request,
            streaming,
            None,
        )?)
    }

    fn ocr_document(&self, request: &OcrRequest) -> Res<DocumentOcrResult> {
        super::transport::DocumentClient {
            base_url: &format!("http://127.0.0.1:{}", self.port),
            api_key: None,
            model: None,
            profile: ProtocolProfile::PinnedLlama,
            sglang: None,
        }
        .run(request, false, &mut |_| true, &|| false)
    }

    fn ocr_document_stream(
        &self,
        request: &OcrRequest,
        on_token: &mut dyn FnMut(&str) -> bool,
        should_cancel: &dyn Fn() -> bool,
    ) -> Res<DocumentOcrResult> {
        super::transport::DocumentClient {
            base_url: &format!("http://127.0.0.1:{}", self.port),
            api_key: None,
            model: None,
            profile: ProtocolProfile::PinnedLlama,
            sglang: None,
        }
        .run(request, true, on_token, should_cancel)
    }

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
    ) -> Res<OcrResult> {
        Server::ocr_image(
            self,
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
        ocr_via_stream(
            &format!("http://127.0.0.1:{}", self.port),
            None,
            None,
            prompt,
            data_uri,
            max_tokens,
            temperature.unwrap_or(0.0),
            repeat_penalty,
            dry_multiplier,
            dry_base,
            dry_allowed_length,
            dry_penalty_last_n,
            on_token,
            should_cancel,
        )
    }
}

// Test-only constructor: bind `port` to a pre-running stub HTTP server, with
// a dummy sleep child so Server's Drop impl does not panic on kill(). Used by
// the ocr_state_sequence_ordering test in lib.rs to exercise ocr_pages without
// a real llama-server binary.
#[cfg(test)]
impl Server {
    pub(crate) fn for_test(port: u16) -> Res<Self> {
        // A long-sleeping process satisfies the `Child` field; it is killed in
        // Drop, which is benign (the child exits). On Windows use `timeout`
        // with a large value; on Unix `sleep 9999` is universal.
        #[cfg(unix)]
        let child = Command::new("sleep")
            .arg("9999")
            .spawn()
            .map_err(|e| format!("Server::for_test: could not spawn sleep: {e}"))?;
        #[cfg(windows)]
        let child = Command::new("cmd")
            .args(["/C", "timeout", "/t", "9999", "/nobreak"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Server::for_test: could not spawn timeout: {e}"))?;
        Ok(Server {
            child,
            stderr_log: tempfile::NamedTempFile::new()?,
            port,
            image_max_tokens: None,
            provenance: Box::default(),
            #[cfg(windows)]
            job_handle: None,
        })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        // Drop covers normal + error exit. It does NOT run on Ctrl-C (SIGINT),
        // SIGKILL, segfault, or panic (`panic=abort` skips Drop), so any of those
        // can orphan llama-server. Linux/Windows are backstopped by
        // PR_SET_PDEATHSIG / Job Objects (see `start`); macOS has neither, so a
        // force-quit there strands the warm model — recover with `pkill
        // llama-server`. A parent-side watchdog can't help: it dies with this
        // process, and llama-server is not ours to patch. Add a `ctrlc` handler
        // if SIGINT orphaning starts to bite.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod provenance_tests {
    use super::*;

    #[test]
    fn custom_model_and_external_engine_use_measured_hashes_not_filename_identity() {
        let dir = tempfile::tempdir().unwrap();
        let model = dir.path().join("Unlimited-OCR-2-Q8_0.gguf");
        let projector = dir.path().join("mmproj.gguf");
        let engine = dir.path().join("llama-server");
        for (path, bytes) in [
            (&model, b"custom weights".as_slice()),
            (&projector, b"custom projector"),
            (&engine, b"external executable"),
        ] {
            std::fs::write(path, bytes).unwrap();
        }
        let provenance = local_provenance(
            &engine,
            &model,
            &projector,
            Some(273),
            Some("custom-template"),
        );
        assert_eq!(
            provenance.model_sha256,
            Some(crate::model::file_sha256(&model).unwrap())
        );
        assert_eq!(
            provenance.projector_sha256,
            Some(crate::model::file_sha256(&projector).unwrap())
        );
        assert_eq!(
            provenance.engine_sha256,
            Some(crate::model::file_sha256(&engine).unwrap())
        );
        assert_eq!(
            provenance.configured_model.as_deref(),
            Some("Unlimited-OCR-2-Q8_0.gguf")
        );
        assert!(provenance.model_revision.is_none());
        assert!(provenance.engine_revision.is_none());
        assert!(provenance.engine_library.is_none());
        assert!(provenance.managed_engine.is_none());
        let startup = provenance.local_startup.unwrap();
        assert_eq!(startup.image_max_tokens, Some(273));
        assert_eq!(startup.chat_template.as_deref(), Some("custom-template"));
        assert_eq!(startup.context_size, 32768);
        assert_eq!(startup.parallel_sequences, 1);
        assert!(!startup.context_shift);
        assert!(startup.special && startup.jinja);
    }

    #[test]
    fn fake_managed_path_and_manifest_are_not_build_identity() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir
            .path()
            .join("tools/llama-server/fake-release/fake-patch");
        let payload = root.join("payload");
        std::fs::create_dir_all(&payload).unwrap();
        let engine = payload.join("llama-server");
        std::fs::write(&engine, b"not a pinned executable").unwrap();
        std::fs::write(root.join("manifest.json"), br#"{"release_tag":"fake-release","llama_revision":"fake-revision","patch_revision":"fake-patch"}"#).unwrap();
        assert!(managed_engine_identity(&engine).is_none());
    }
}
