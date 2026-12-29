// Resolve the pinned managed OCR 2 engine or an explicitly unverified external
// llama-server, plus pdftoppm. Diagnostics never download the managed engine.

use crate::Res;
use std::fs;
use std::path::{Path, PathBuf};

/// Installation hints and instructions.
#[path = "preflight/hints.rs"]
pub mod hints;
/// System requirements checking and rating.
#[path = "preflight/sysreq.rs"]
pub mod sysreq;
/// System information and check utilities.
#[path = "preflight/system.rs"]
pub mod system;

pub use hints::*;
pub use sysreq::*;
pub use system::*;

// b8530, released 2026-03-25T18:57:40Z, is the exact merge build of
// llama.cpp PR #17400 "mtmd: Add DeepSeekOCR Support". Builds below this
// cannot load the model. This is a soft warn only; server::start does the
// authoritative check by actually loading the model (catches forks too).
const MIN_BUILD: u64 = 8530;

const HOMEBREW_BINS: &[&str] = &["/opt/homebrew/bin", "/usr/local/bin"];

/// Resolved paths to system dependencies (llama-server and pdftoppm).
pub struct Tools {
    /// Resolved path to the llama-server binary.
    pub llama_server: PathBuf,
    /// Resolved path to the pdftoppm binary.
    pub pdftoppm: PathBuf,
}

/// Where a resolved llama-server came from.
#[derive(Clone, Copy)]
pub enum Provenance {
    /// The pinned OCR 2 release/patch under `<cache>/tools/llama-server/<tag>/...`,
    /// verified against its manifest, archive, and executable bytes. This proves
    /// build identity, not model loading or multi-page protocol correctness.
    Managed,
    /// A `--llama-bin` override, or a PATH/Homebrew binary. Cannot be verified for
    /// the pinned Unlimited-OCR-2 patch.
    External,
}

/// True when the user opts into an unverified external llama-server via
/// `UNLOCR_ALLOW_EXTERNAL_LLAMA` (any non-empty value).
fn allow_external_llama() -> bool {
    std::env::var_os("UNLOCR_ALLOW_EXTERNAL_LLAMA")
        .map(|v| !v.is_empty())
        .unwrap_or(false)
}

/// Non-downloading resolution for diagnostics (doctor, the GUI status panel):
/// override -> managed cached build -> PATH/Homebrew. NEVER triggers a download, so
/// a passive status check does not pull a release archive. Returns None when
/// nothing is found.
pub fn find_llama_server(override_: Option<&Path>) -> Option<(PathBuf, Provenance)> {
    let cache = crate::model::cache_dir(None).ok();
    find_llama_server_in(override_, cache.as_deref(), || {
        locate_external("llama-server")
    })
}

// Inject paths/fallback for passive tests without changing process-wide HOME/PATH.
fn find_llama_server_in(
    override_: Option<&Path>,
    cache: Option<&Path>,
    external: impl FnOnce() -> Option<PathBuf>,
) -> Option<(PathBuf, Provenance)> {
    if let Some(p) = override_ {
        return Some((p.to_path_buf(), Provenance::External));
    }
    if let Some(cache) = cache {
        if let Some(p) = crate::tools::find_cached_tool(cache, "llama-server") {
            return Some((p, Provenance::Managed));
        }
    }
    external().map(|p| (p, Provenance::External))
}

/// Resolve llama-server for a RUN, preferring unlocr's pinned managed OCR 2 build and
/// auto-downloading it when absent (like the GGUF model). Order: `--llama-bin`
/// override -> managed cached build -> auto-download the managed build (where a pin
/// exists for this OS+arch) -> external PATH/Homebrew. Only unlocr's own download is
/// `Managed`; an override or PATH/brew binary is `External` (unverified for the
/// pinned Unlimited-OCR-2 patch). A download failure (e.g. offline)
/// falls through to PATH so a user who already has a compatible build still runs.
/// Every selected executable must exit successfully from `--version` before the
/// caller may download models. Launchability does not verify OCR 2 capabilities.
pub fn resolve_llama_server(
    override_: Option<&Path>,
    on_progress: &mut dyn FnMut(crate::Progress),
) -> Res<(PathBuf, Provenance)> {
    resolve_llama_server_in(
        override_,
        || {
            if let Some(reason) = crate::tools::managed_llama_unavailable_reason() {
                return Err(reason.into());
            }
            let cache = crate::model::cache_dir(None)?;
            if let Some(p) = crate::tools::find_cached_tool(&cache, "llama-server") {
                return Ok(p);
            }
            crate::tools::ensure_tool(&cache, "llama-server", on_progress)
        },
        || external_candidates("llama-server"),
        check_llama_launch,
    )
}

// Separate cache/install, discovery and launch checks for deterministic tests.
fn resolve_llama_server_in(
    override_: Option<&Path>,
    managed: impl FnOnce() -> Res<PathBuf>,
    external: impl FnOnce() -> Vec<PathBuf>,
    mut launch: impl FnMut(&Path, Provenance) -> Res<()>,
) -> Res<(PathBuf, Provenance)> {
    if let Some(p) = override_ {
        launch(p, Provenance::External)?;
        return Ok((p.to_path_buf(), Provenance::External));
    }
    let managed_failure = match managed() {
        Ok(p) => match launch(&p, Provenance::Managed) {
            Ok(()) => return Ok((p, Provenance::Managed)),
            Err(e) => e.to_string(),
        },
        Err(e) => format!("could not resolve managed OCR 2 llama-server: {e}"),
    };
    let mut failures = vec![managed_failure];
    for p in external() {
        match launch(&p, Provenance::External) {
            Ok(()) => {
                eprintln!(
                    "warning: {}; falling back to external llama-server ({}) -- \
                     unverified for the Unlimited-OCR-2 patch.",
                    failures.join("\n"),
                    p.display()
                );
                return Ok((p, Provenance::External));
            }
            Err(e) => failures.push(e.to_string()),
        }
    }
    Err(format!(
        "{}\nNo launchable llama-server found. Supply --llama-bin with a host-compatible \
         b11913 build plus llama/unlimited-ocr2.patch (external, unverified). \
         Preflight stopped before model download.",
        failures.join("\n")
    )
    .into())
}

fn check_llama_launch(path: &Path, provenance: Provenance) -> Res<()> {
    let out = crate::process::command(path).arg("--version").output();
    match out {
        Ok(out) if out.status.success() => Ok(()),
        Ok(out) => Err(llama_launch_failure(
            path,
            provenance,
            &out.status.to_string(),
            &format!(
                "{}\n{}",
                String::from_utf8_lossy(&out.stderr),
                String::from_utf8_lossy(&out.stdout)
            ),
        )
        .into()),
        Err(e) => {
            Err(llama_launch_failure(path, provenance, "could not start", &e.to_string()).into())
        }
    }
}

fn llama_launch_failure(path: &Path, provenance: Provenance, status: &str, text: &str) -> String {
    let source = match provenance {
        Provenance::Managed => "managed",
        Provenance::External => "external (unverified)",
    };
    let runtime_mismatch = text.contains("not found")
        && ["GLIBC_", "GLIBCXX_", "CXXABI_"]
            .iter()
            .any(|version| text.contains(version));
    let diagnosis = if runtime_mismatch {
        "Host runtime is incompatible with this executable's required library versions."
    } else if text.contains("error while loading shared libraries")
        || text.contains("Library not loaded")
    {
        "A required runtime library is missing or incompatible."
    } else {
        "Check executable permissions, architecture and runtime dependencies."
    };
    let replacement = if runtime_mismatch && matches!(provenance, Provenance::Managed) {
        " A compatible managed engine requires a new immutable release; re-downloading the same pin will not fix a runtime mismatch."
    } else {
        ""
    };
    format!(
        "{source} llama-server ({}) failed native --version ({status}):\n{}\n\
         {diagnosis}{replacement} Use --llama-bin with a host-compatible b11913 build \
         plus llama/unlimited-ocr2.patch (external, unverified).",
        path.display(),
        text.trim().chars().take(4096).collect::<String>()
    )
}

/// Runs diagnostic checks on dependencies, model files, memory, and disk space.
pub fn run_doctor(
    llama_override: Option<&Path>,
    model_dir: Option<PathBuf>,
    quant: &str,
) -> Res<()> {
    println!("=== unlocr doctor ===");

    // 1. Check tools
    println!("\nChecking external dependencies...");
    let mut tools_ok = true;

    // Check pdftoppm
    match locate("pdftoppm") {
        Some(path) => println!("  [OK] pdftoppm: found at {}", path.display()),
        None => {
            println!("  [FAIL] pdftoppm: not found on PATH.");
            println!("         Hint: install poppler (e.g. `brew install poppler` on macOS, `apt install poppler-utils` on Debian/Ubuntu)");
            tools_ok = false;
        }
    }

    // Non-downloading: report only a verified cached OCR 2 build as managed.
    match find_llama_server(llama_override).map(|(path, provenance)| {
        let launch = check_llama_launch(&path, provenance);
        (path, provenance, launch)
    }) {
        Some((_, _, Err(e))) => {
            println!("  [FAIL] {e}");
            tools_ok = false;
        }
        Some((path, Provenance::Managed, Ok(()))) => {
            println!(
                "  [OK] llama-server: found at {} (unlocr managed Unlimited-OCR-2 build)",
                path.display()
            );
        }
        Some((path, Provenance::External, Ok(()))) => {
            print!("  [OK] llama-server: found at {}", path.display());
            match build_number(&path) {
                Some(b) => {
                    println!(" (build b{b}; external -- unverified for the Unlimited-OCR-2 patch)")
                }
                None => println!(
                    "\n       [WARN] external llama-server: could not parse the build version, \
                     and cannot verify the Unlimited-OCR-2 patch."
                ),
            }
        }
        None => {
            if let Some(reason) = crate::tools::managed_llama_unavailable_reason() {
                println!("  [WARN] llama-server: {reason}");
            } else {
                println!(
                    "  [INFO] llama-server: no verified managed Unlimited-OCR-2 build cached (auto-downloads on first run)."
                );
            }
        }
    }

    // 2. Check model files
    println!("\nChecking model cache...");
    let cache = crate::model::cache_dir(model_dir)?;
    println!("  Cache directory: {}", cache.display());

    // check_presence now validates the quant internally (defense in depth), so
    // the explicit validate_quant call above is no longer needed here. The `?`
    // propagates an invalid-quant error with the same message.
    let (model_path, model_present, mmproj_path, mmproj_present) =
        crate::model::check_presence(&cache, quant)?;

    if model_present {
        let size_str = match fs::metadata(&model_path) {
            Ok(meta) => format!("{:.2} GiB", meta.len() as f64 / 1024.0 / 1024.0 / 1024.0),
            Err(_) => "unknown size".to_string(),
        };
        println!(
            "  [OK] Model file: present at {} ({})",
            model_path.display(),
            size_str
        );
    } else {
        println!(
            "  [INFO] Model file: missing at {} (will download on first run)",
            model_path.display()
        );
    }

    if mmproj_present {
        let size_str = match fs::metadata(&mmproj_path) {
            Ok(meta) => format!("{:.2} MiB", meta.len() as f64 / 1024.0 / 1024.0),
            Err(_) => "unknown size".to_string(),
        };
        println!(
            "  [OK] Projector file: present at {} ({})",
            mmproj_path.display(),
            size_str
        );
    } else {
        println!(
            "  [INFO] Projector file: missing at {} (will download on first run)",
            mmproj_path.display()
        );
    }

    // 3. Check RAM availability
    println!("\nChecking system memory...");
    match get_total_ram_bytes() {
        Some(total_bytes) => {
            let total_gb = total_bytes as f64 / 1024.0 / 1024.0 / 1024.0;
            print!("  Total physical RAM: {:.2} GB", total_gb);
            if total_gb < 4.0 {
                println!(
                    " - [WARN] Very low memory. OCR will likely crash or run extremely slowly."
                );
            } else if total_gb < 8.0 {
                println!(" - [WARN] Low memory. Good/Best models may exceed available RAM.");
            } else {
                println!(" - [OK]");
            }
        }
        None => {
            println!("  [WARN] Could not retrieve system memory information.");
        }
    }

    // 4. Check Disk Space availability
    println!("\nChecking disk space...");
    match get_free_disk_space_bytes(&cache) {
        Some(free_bytes) => {
            let free_gb = free_bytes as f64 / 1024.0 / 1024.0 / 1024.0;
            print!("  Free space on cache partition: {:.2} GB", free_gb);
            if free_gb < 5.0 {
                println!(
                    " - [WARN] Low disk space. Downloading the model or rasterizing PDFs may fail."
                );
            } else {
                println!(" - [OK]");
            }
        }
        None => {
            println!("  [WARN] Could not retrieve disk space information.");
        }
    }

    println!("\nDiagnostics complete.");
    if tools_ok {
        println!("System is ready to run OCR.");
    } else {
        println!("Warning: some issues were found. Please resolve the [FAIL] items above.");
    }

    Ok(())
}

/// Validates that both llama-server and pdftoppm are installed and reachable,
/// resolving (and auto-downloading, via `resolve_llama_server`) unlocr's managed
/// OCR 2 llama-server. `on_progress` receives `Progress::Download` ticks for that
/// download; pass a no-op sink if you don't surface it.
pub fn check(
    llama_override: Option<&Path>,
    on_progress: &mut dyn FnMut(crate::Progress),
) -> Res<Tools> {
    let (llama_server, provenance) = resolve_llama_server(llama_override, on_progress)?;
    let pdftoppm = locate("pdftoppm").ok_or_else(|| hint("pdftoppm", "brew install poppler"))?;

    // The build number alone cannot prove the pinned OCR 2 patch is present.
    // An external binary is therefore unverifiable; warn unless the user opts out.
    // The resolver checked native launch as well as managed release identity.
    // Actual model loading and protocol acceptance are separate gates.
    if matches!(provenance, Provenance::External) && !allow_external_llama() {
        eprintln!(
            "warning: using an external llama-server ({}); unlocr cannot verify it includes \
             the Unlimited-OCR-2 page-2D RoPE and DASH attention patch. \
             Native --version success does not verify OCR 2 support. Set \
             UNLOCR_ALLOW_EXTERNAL_LLAMA=1 to silence this warning.",
            llama_server.display()
        );
        // Secondary: the base DeepSeek-OCR arch also needs >= b8530.
        if let Some(b) = build_number(&llama_server) {
            if b < MIN_BUILD {
                eprintln!(
                    "warning: llama-server build b{b} is also older than b{MIN_BUILD} \
                     (DeepSeek-OCR base support, PR #17400)."
                );
            }
        }
    }

    Ok(Tools {
        llama_server,
        pdftoppm,
    })
}

/// Resolve pdftoppm alone. Remote inference still rasterizes locally, so the GUI's
/// remote mode needs poppler but NOT llama-server; `check` requires both, which
/// would wrongly block remote on a machine without llama.cpp. Same lookup +
/// install hint as `check`'s pdftoppm step.
pub fn pdftoppm() -> Res<PathBuf> {
    locate("pdftoppm").ok_or_else(|| hint("pdftoppm", "brew install poppler"))
}

fn hint(bin: &str, install: &str) -> Box<dyn std::error::Error> {
    format!("{bin} not found on PATH. Install it: `{install}` (macOS), or pass --llama-bin.").into()
}

/// Look up a binary on PATH, then in the known Homebrew prefixes. Public so the GUI
/// can resolve optional tools (e.g. pandoc for the review-pane export) using the same
/// PATH + Homebrew-prefix search the CLI uses, instead of duplicating the logic.
pub fn locate(bin: &str) -> Option<PathBuf> {
    if let Some(p) = locate_external(bin) {
        return Some(p);
    }
    let cache = crate::model::cache_dir(None).ok()?;
    locate_cached(&cache, bin)
}

fn locate_cached(cache: &Path, bin: &str) -> Option<PathBuf> {
    // Never raw-walk for llama-server: that would rediscover an obsolete OCR 1
    // executable (or another release's payload) after managed lookup rejected it.
    if bin == "llama-server" || bin == "llama-server.exe" {
        return crate::tools::find_cached_tool(cache, "llama-server");
    }
    // Keep companion tools discoverable (e.g. pdfinfo/pdftocairo in the poppler
    // archive pinned as pdftoppm), even though they have no separate pin.
    let tools = crate::tools::tools_dir(cache);
    if cfg!(target_os = "windows") && !bin.ends_with(".exe") {
        if let Some(p) = crate::tools::find_exe(&tools, &format!("{bin}.exe")) {
            return Some(p);
        }
    }
    crate::tools::find_exe(&tools, bin)
}

fn locate_external(bin: &str) -> Option<PathBuf> {
    external_candidates(bin).into_iter().next()
}

fn external_candidates(bin: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut names = vec![bin.to_string()];
    if cfg!(target_os = "windows") && !bin.ends_with(".exe") {
        names.insert(0, format!("{bin}.exe"));
    }
    if let Ok(path) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path) {
            for name in &names {
                let cand = dir.join(name);
                if cand.is_file() && !found.contains(&cand) {
                    found.push(cand);
                }
            }
        }
    }
    for dir in HOMEBREW_BINS {
        for name in &names {
            let cand = Path::new(dir).join(name);
            if cand.is_file() && !found.contains(&cand) {
                found.push(cand);
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::hints::parse_build;

    #[test]
    fn parses_build_numbers() {
        assert_eq!(parse_build("b4488"), Some(4488));
        assert_eq!(parse_build("4229"), Some(4229));
        assert_eq!(parse_build("version: 5123 (abc)"), Some(5123));
        // real-world line; commit hash must not be mistaken for the build
        assert_eq!(parse_build("version: 9770 (75ad0b23e)"), Some(9770));
        assert_eq!(parse_build("hello world"), None);
        assert_eq!(parse_build(""), None);
    }

    #[test]
    fn test_generate_install_hint() {
        let hint = super::generate_install_hint();
        assert!(hint.contains("llama-server"));
        assert!(hint.contains("PR #24975"));
        assert!(hint.contains("llama-cpp") || hint.contains("llama.cpp"));
    }

    #[test]
    fn passive_llama_lookup_ignores_legacy_cache_without_writes() {
        let tmp = tempfile::tempdir().unwrap();
        let legacy = crate::tools::tools_dir(tmp.path()).join("llama-server");
        std::fs::create_dir_all(&legacy).unwrap();
        let exe = if cfg!(target_os = "windows") {
            "llama-server.exe"
        } else {
            "llama-server"
        };
        let old = legacy.join(exe);
        std::fs::write(&old, b"old OCR 1 build").unwrap();
        assert!(super::find_llama_server_in(None, Some(tmp.path()), || None).is_none());
        assert!(super::locate_cached(tmp.path(), "llama-server").is_none());
        assert_eq!(std::fs::read(&old).unwrap(), b"old OCR 1 build");
        assert_eq!(std::fs::read_dir(legacy).unwrap().count(), 1);
        let absent = tmp.path().join("absent-cache");
        assert!(super::find_llama_server_in(None, Some(&absent), || None).is_none());
        assert!(
            !absent.exists(),
            "passive lookup must not install or create directories"
        );
    }

    #[test]
    fn passive_llama_lookup_external_and_override_stay_external() {
        use super::Provenance;
        let tmp = tempfile::tempdir().unwrap();
        let external = tmp.path().join("external-llama");
        let (path, provenance) =
            super::find_llama_server_in(None, Some(tmp.path()), || Some(external.clone())).unwrap();
        assert_eq!(path, external);
        assert!(matches!(provenance, Provenance::External));
        let explicit = tmp.path().join("tools/llama-server/old-override");
        let (path, provenance) =
            super::find_llama_server_in(Some(&explicit), Some(tmp.path()), || {
                panic!("override must win")
            })
            .unwrap();
        assert_eq!(path, explicit);
        assert!(matches!(provenance, Provenance::External));
        let (path, provenance) = super::resolve_llama_server_in(
            Some(&explicit),
            || panic!("override must not download"),
            || panic!("override must win"),
            |path, provenance| {
                assert_eq!(path, explicit);
                assert!(matches!(provenance, Provenance::External));
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(path, explicit);
        assert!(matches!(provenance, Provenance::External));
    }

    #[test]
    fn cached_poppler_companion_lookup_still_works() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = crate::tools::tools_dir(tmp.path()).join("pdftoppm/poppler/Library/bin");
        std::fs::create_dir_all(&dir).unwrap();
        let name = if cfg!(target_os = "windows") {
            "pdfinfo.exe"
        } else {
            "pdfinfo"
        };
        let exe = dir.join(name);
        std::fs::write(&exe, b"companion tool").unwrap();
        assert_eq!(super::locate_cached(tmp.path(), "pdfinfo"), Some(exe));
    }

    #[test]
    fn loader_version_failures_are_actionable() {
        use super::{llama_launch_failure, Provenance};
        for version in ["GLIBC_2.43", "GLIBCXX_3.4.33", "CXXABI_1.3.15"] {
            let text = format!(
                "llama-server: /lib/x86_64-linux-gnu/libm.so.6: version `{version}' not found (required by llama-server)"
            );
            let error = llama_launch_failure(
                std::path::Path::new("cache/payload/llama-server"),
                Provenance::Managed,
                "exit status: 1",
                &text,
            );
            for expected in [
                version,
                "Host runtime is incompatible",
                "cache/payload/llama-server",
                "new immutable release",
                "--llama-bin",
                "llama/unlimited-ocr2.patch",
                "external, unverified",
            ] {
                assert!(error.contains(expected), "{error}");
            }
        }
        let missing = llama_launch_failure(
            std::path::Path::new("llama-server"),
            Provenance::External,
            "exit status: 127",
            "error while loading shared libraries: libgomp.so.1: cannot open shared object file",
        );
        assert!(missing.contains("required runtime library is missing"));
        assert!(missing.contains("libgomp.so.1"));
        assert!(!missing.contains("new immutable release"));
    }

    #[test]
    fn resolver_rejects_managed_launch_and_only_uses_launchable_external() {
        use super::{resolve_llama_server_in, Provenance};
        let mut checked = Vec::new();
        let (path, provenance) = resolve_llama_server_in(
            None,
            || Ok("managed".into()),
            || vec!["broken-external".into(), "valid-external".into()],
            |path, provenance| {
                checked.push(path.to_path_buf());
                match path.to_str().unwrap() {
                    "managed" => {
                        assert!(matches!(provenance, Provenance::Managed));
                        Err("GLIBC_2.43 not found".into())
                    }
                    "broken-external" => Err("permission denied".into()),
                    "valid-external" => {
                        assert!(matches!(provenance, Provenance::External));
                        Ok(())
                    }
                    _ => unreachable!(),
                }
            },
        )
        .unwrap();
        assert_eq!(path, std::path::Path::new("valid-external"));
        assert!(matches!(provenance, Provenance::External));
        assert_eq!(checked.len(), 3);
    }

    #[test]
    fn resolver_stops_before_model_download_when_no_engine_launches() {
        let err = super::resolve_llama_server_in(
            None,
            || Ok("managed".into()),
            || vec!["broken-external".into()],
            |path, _| Err(format!("{}: GLIBC_2.43 not found", path.display()).into()),
        )
        .err()
        .unwrap()
        .to_string();
        assert!(err.contains("managed: GLIBC_2.43 not found"));
        assert!(err.contains("broken-external: GLIBC_2.43 not found"));
        assert!(err.contains("Preflight stopped before model download"));
    }

    #[test]
    fn resolver_keeps_launchable_managed_identity_and_checks_explicit_override() {
        use super::{resolve_llama_server_in, Provenance};
        let (_, provenance) = resolve_llama_server_in(
            None,
            || Ok("managed".into()),
            || panic!("must prefer launchable managed engine"),
            |_, _| Ok(()),
        )
        .unwrap();
        assert!(matches!(provenance, Provenance::Managed));
        assert!(resolve_llama_server_in(
            Some(std::path::Path::new("explicit")),
            || panic!("override must not download"),
            || panic!("override must not silently fall back"),
            |_, _| Err("cannot launch explicit override".into()),
        )
        .is_err());
    }

    #[test]
    fn native_launch_checks_exit_status_even_with_parseable_build_output() {
        // Exercise the actual subprocess boundary without a model or network.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let tmp = tempfile::tempdir().unwrap();
            let exe = tmp.path().join("llama-server");
            for (body, success) in [
                ("#!/bin/sh\necho 'version: 11913'\nexit 1\n", false),
                ("#!/bin/sh\necho 'unparseable version' >&2\nexit 0\n", true),
                (
                    "#!/bin/sh\necho \"libm.so.6: version 'GLIBC_2.43' not found\" >&2\nexit 1\n",
                    false,
                ),
            ] {
                std::fs::write(&exe, body).unwrap();
                std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
                let result = super::check_llama_launch(&exe, super::Provenance::Managed);
                assert_eq!(result.is_ok(), success);
                if body.contains("GLIBC_2.43") {
                    assert!(result
                        .unwrap_err()
                        .to_string()
                        .contains("Host runtime is incompatible"));
                    // The public run gate must propagate the failure, rather than
                    // returning Tools and allowing its caller to download GGUFs.
                    let error = super::check(Some(&exe), &mut |_| {
                        panic!("explicit launch failure must not download anything")
                    })
                    .err()
                    .unwrap()
                    .to_string();
                    assert!(error.contains("GLIBC_2.43"));
                    assert!(error.contains("--llama-bin"));
                }
            }
        }
        let missing = super::check_llama_launch(
            std::path::Path::new("/nonexistent/unlocr-test-llama-server"),
            super::Provenance::External,
        );
        assert!(missing.unwrap_err().to_string().contains("could not start"));
    }
}
