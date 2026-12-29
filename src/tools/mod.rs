//! On-demand dependency downloader.
//!
//! Fetches sha256-pinned release binaries and extracts them into the app cache
//! (`<cache>/tools/<name>/`) so OCR + export work without a manual install. Managed
//! llama-server builds use a release/patch/digest-specific subdirectory and an
//! integrity-checked manifest; legacy unversioned executables are never managed.
//!
//! Two sources: OFFICIAL upstream releases (pandoc, poppler/pdftoppm on Windows) that
//! we only reference by URL + sha256 (no redistribution, no GPL-bundling obligation);
//! and unlocr's patched `llama-server` (Unlimited-OCR-2, llama.cpp b11913 +
//! `llama/unlimited-ocr2.patch`) hosted on a dedicated `llama-ocr2-b11913-<date>` release, pinned on
//! every platform that has one (mac x64, linux x64, win x64; arm64 is unpublished).

use crate::{Progress, Res};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A pinned downloadable tool: where to fetch it, the sha256 to verify the asset
/// against, and the executable filename to resolve inside the extracted archive.
/// Versioned by the URL; bump `url` + `sha256` together when upgrading.
#[derive(Clone, Copy)]
struct ToolPin {
    /// Stable name the GUI + `locate` use: "pandoc" | "pdftoppm" | "llama-server".
    name: &'static str,
    url: &'static str,
    /// Lowercase-hex sha256 of the asset (the upstream release "digest").
    sha256: &'static str,
    /// Executable filename to find within the extracted tree.
    exe: &'static str,
    managed: Option<managed::BuildIdentity>,
}

mod managed;
mod pins;
use pins::PINS;

/// `<cache>/tools`: the dir holding downloaded tool trees.
pub fn tools_dir(cache: &Path) -> PathBuf {
    cache.join("tools")
}

/// Names of the tools THIS build can auto-download (per OS+arch; empty where none).
/// The GUI uses this to decide whether to show a direct Download button vs a package-
/// manager action/hint.
pub fn downloadable() -> Vec<&'static str> {
    PINS.iter()
        .filter(|t| pin_available(t))
        .map(|t| t.name)
        .collect()
}

fn pin_available(pin: &ToolPin) -> bool {
    pin.sha256.len() == 64
        && pin.sha256.bytes().all(|b| b.is_ascii_hexdigit())
        && pin.sha256.bytes().any(|b| b != b'0')
}

/// Why a managed OCR 2 build cannot be downloaded on this target, if unavailable.
/// Purely local metadata: this never probes a release or starts a download.
pub fn managed_llama_unavailable_reason() -> Option<String> {
    match PINS.iter().find(|p| p.name == "llama-server") {
        Some(pin) if pin_available(pin) => None,
        Some(pin) => Some(format!(
            "managed Unlimited-OCR-2 llama-server is unavailable on this platform: \
             {} has no published asset with a verified SHA256; use --llama-bin with a \
             compatible OCR 2 build (external, unverified)",
            pin.url.rsplit('/').next().unwrap_or(pin.url)
        )),
        None => Some(
            "managed Unlimited-OCR-2 llama-server is not available for this OS/architecture; \
             use --llama-bin with a compatible OCR 2 build (external, unverified)"
                .into(),
        ),
    }
}

/// Passive cache lookup. For llama-server, requires the current release/patch
/// manifest, pinned archive, and matching executable bytes. Old unversioned caches
/// and incomplete/corrupt installs are ignored. Never downloads or modifies files.
pub fn find_cached_tool(cache: &Path, name: &str) -> Option<PathBuf> {
    let pin = PINS.iter().find(|p| p.name == name)?;
    find_cached_pin(cache, pin)
}

fn find_cached_pin(cache: &Path, pin: &ToolPin) -> Option<PathBuf> {
    if !pin_available(pin) {
        return None;
    }
    let dir = cache_path(cache, pin);
    if pin.managed.is_some() {
        managed::verify(&dir, pin).ok()
    } else {
        find_exe(&dir, pin.exe)
    }
}

fn cache_path(cache: &Path, pin: &ToolPin) -> PathBuf {
    let dir = tools_dir(cache).join(pin.name);
    match pin.managed {
        Some(identity) => dir
            .join(identity.release_tag)
            .join(format!("{}-{}", identity.patch_revision, pin.sha256)),
        None => dir,
    }
}

/// Find an executable named `exe` anywhere under `dir` (bounded-depth walk).
/// This is a raw filesystem helper, not managed-build verification; use
/// `find_cached_tool` for cache resolution. Returns None if absent.
pub fn find_exe(dir: &Path, exe: &str) -> Option<PathBuf> {
    fn walk(dir: &Path, exe: &str, depth: usize) -> Option<PathBuf> {
        if depth > 6 {
            return None;
        }
        let mut subdirs = Vec::new();
        for entry in fs::read_dir(dir).ok()?.flatten() {
            let p = entry.path();
            if p.is_file() {
                if p.file_name().and_then(|n| n.to_str()) == Some(exe) {
                    return Some(p);
                }
            } else if p.is_dir() {
                subdirs.push(p);
            }
        }
        for s in subdirs {
            if let Some(found) = walk(&s, exe, depth + 1) {
                return Some(found);
            }
        }
        None
    }
    walk(dir, exe, 0)
}

/// Ensure tool `name` is present in the cache, downloading + extracting it on first
/// use, and return the path to its executable. Idempotent: a second call finds the
/// already-extracted exe and does no network IO. Only tools in `PINS` for this build's
/// OS+arch can be fetched; unpublished/placeholder pins are refused before network
/// IO. The asset is verified against its pinned sha256 before extraction. Managed
/// llama builds additionally verify their manifest, archive, and executable on reuse.
pub fn ensure_tool(
    cache: &Path,
    name: &str,
    on_progress: &mut dyn FnMut(Progress),
) -> Res<PathBuf> {
    if name == "llama-server" {
        if let Some(reason) = managed_llama_unavailable_reason() {
            return Err(reason.into());
        }
    }
    let pin = PINS.iter().find(|t| t.name == name).ok_or_else(|| {
        format!(
            "{name} is not available for auto-download on this platform; install it with your \
             package manager (macOS: brew, Linux: apt/dnf)"
        )
    })?;

    ensure_pin(cache, pin, on_progress)
}

fn ensure_pin(cache: &Path, pin: &ToolPin, on_progress: &mut dyn FnMut(Progress)) -> Res<PathBuf> {
    if !pin_available(pin) {
        return Err(format!("{} has no published asset with a verified SHA256", pin.name).into());
    }
    let name = pin.name;
    let dir = cache_path(cache, pin);
    if let Some(p) = find_cached_pin(cache, pin) {
        return Ok(p); // already extracted
    }

    // Create unique temporary directory inside the tools folder to prevent race conditions
    let tools_path = tools_dir(cache);
    fs::create_dir_all(&tools_path)?;

    let tmp_dir = tempfile::Builder::new()
        .prefix(&format!("{name}-"))
        .tempdir_in(&tools_path)?;
    let tmp_path = tmp_dir.path().to_path_buf();

    let zip_file_path = tmp_path.join("download.zip");

    download_to_file(pin.url, &zip_file_path, name, pin.sha256, on_progress)?;

    // Keep managed metadata outside the extracted tree, so an archive cannot
    // overwrite its own integrity evidence or manifest.
    let extract_path = if pin.managed.is_some() {
        tmp_path.join("payload")
    } else {
        tmp_path.clone()
    };
    extract_zip(&zip_file_path, &extract_path)?;
    let exe = find_exe(&extract_path, pin.exe)
        .ok_or_else(|| format!("{} not found in the extracted {name} archive", pin.exe))?;
    let relative_exe = exe.strip_prefix(&tmp_path)?.to_path_buf();
    if pin.managed.is_some() {
        managed::write_manifest(&tmp_path, pin, &relative_exe)?;
        managed::verify(&tmp_path, pin)?;
    } else {
        fs::remove_file(&zip_file_path)?;
    }

    fs::create_dir_all(dir.parent().ok_or("tool cache has no parent")?)?;
    // A concurrent installer may have completed while this download was running.
    if let Some(p) = find_cached_pin(cache, pin) {
        return Ok(p);
    }
    if dir.exists() {
        fs::remove_dir_all(&dir)?;
    }
    fs::rename(&tmp_path, &dir)?;
    let _ = tmp_dir.keep(); // prevent drop-cleanup since rename succeeded

    find_cached_pin(cache, pin)
        .ok_or_else(|| format!("{name} cache verification failed after installation").into())
}

#[cfg(test)]
type MockDownloadFn = Box<dyn Fn(&str, &str, &str) -> Res<Vec<u8>> + 'static>;

#[cfg(test)]
thread_local! {
    static MOCK_DOWNLOAD: std::cell::RefCell<Option<MockDownloadFn>> = std::cell::RefCell::new(None);
}

/// Download `url` directly to disk (flat memory footprint), emitting `Progress::Download` ticks,
/// and verify the body's sha256 equals `expected` (lowercase hex). Errors on mismatch.
fn download_to_file(
    url: &str,
    dest: &Path,
    name: &str,
    expected: &str,
    on_progress: &mut dyn FnMut(Progress),
) -> Res<()> {
    #[cfg(test)]
    {
        let mock = MOCK_DOWNLOAD.with(|m| m.borrow().as_ref().map(|f| f(url, name, expected)));
        if let Some(res) = mock {
            let bytes = res?;
            fs::write(dest, bytes)?;
            return verify_download(dest, name, expected);
        }
    }

    let url_str = url.to_string();
    let name_str = name.to_string();
    let dest_path = dest.to_path_buf();

    crate::server::block_on(async move {
        let client = reqwest::Client::new();
        let resp = client
            .get(&url_str)
            .timeout(Duration::from_secs(120))
            .send()
            .await?;

        let status = resp.status();
        if !status.is_success() {
            return Err(Box::<dyn std::error::Error>::from(format!(
                "download failed: HTTP error {status}"
            )));
        }

        let total = resp.content_length().unwrap_or(0);

        let mut file = fs::File::create(&dest_path)?;
        let mut done = 0u64;
        let mut last_pct = u8::MAX;

        on_progress(Progress::Download {
            name: name_str.clone(),
            pct: 0,
            done: 0,
            total,
        });

        let mut resp = resp;
        while let Some(chunk) = resp.chunk().await? {
            std::io::Write::write_all(&mut file, &chunk)?;
            done += chunk.len() as u64;
            if let Some(pct) = (done * 100).checked_div(total).map(|v| v as u8) {
                if pct != last_pct {
                    on_progress(Progress::Download {
                        name: name_str.clone(),
                        pct,
                        done,
                        total,
                    });
                    last_pct = pct;
                }
            }
        }
        file.sync_all()?;
        Ok::<(), Box<dyn std::error::Error>>(())
    })?;

    verify_download(dest, name, expected)
}

fn verify_download(dest: &Path, name: &str, expected: &str) -> Res<()> {
    let actual = crate::model::file_sha256(dest)?;
    if !actual.eq_ignore_ascii_case(expected) {
        return Err(format!(
            "integrity check failed for {name}: sha256 {actual} does not match the pinned \
             digest {expected}. The download was rejected."
        )
        .into());
    }
    Ok(())
}

/// Extract a zip (from disk path) into `dest`, preserving the directory tree
/// (poppler/llama keep their DLLs beside the exe). Guards against zip-slip: an entry
/// whose path escapes `dest` (via `..`, an absolute path, or a drive letter) is
/// rejected. `zip::read::ZipFile::enclosed_name` returns None for such entries.
fn extract_zip(zip_path: &Path, dest: &Path) -> Res<()> {
    let file = fs::File::open(zip_path)?;
    let mut archive = zip::ZipArchive::new(file)?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let rel = match entry.enclosed_name() {
            Some(p) => p,
            None => return Err(format!("unsafe path in archive: {}", entry.name()).into()),
        };
        let out = dest.join(rel);
        if entry.is_dir() {
            fs::create_dir_all(&out)?;
        } else {
            if let Some(parent) = out.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut f = fs::File::create(&out)?;
            std::io::copy(&mut entry, &mut f)?;
            // Preserve the unix exec bit so the extracted binary actually runs (the mac
            // pandoc zip stores mode 0755). Windows ignores this. Without it, a unix
            // extraction yields a non-executable file and the spawn fails.
            #[cfg(unix)]
            if let Some(mode) = entry.unix_mode() {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&out, fs::Permissions::from_mode(mode));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
