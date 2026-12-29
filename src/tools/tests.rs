use super::*;
use std::io::Write;

/// Build a tiny in-memory zip with the given (path, bytes) entries.
fn make_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut buf = Vec::new();
    {
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
        let opts: zip::write::FileOptions<()> = zip::write::FileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .unix_permissions(0o755);
        for (name, data) in entries {
            w.start_file(*name, opts).unwrap();
            w.write_all(data).unwrap();
        }
        w.finish().unwrap();
    }
    buf
}

#[test]
fn extract_then_find_exe_in_subdir() {
    let tmp = tempfile::tempdir().unwrap();
    // Mirror poppler's layout: exe nested under a versioned dir + Library/bin.
    let zip = make_zip(&[
        ("poppler-26/Library/bin/pdftoppm.exe", b"MZ binary"),
        ("poppler-26/Library/bin/libfoo.dll", b"dll"),
        ("poppler-26/share/readme.txt", b"hi"),
    ]);
    let dest = tmp.path().join("pdftoppm");
    let zip_path = tmp.path().join("test.zip");
    fs::write(&zip_path, &zip).unwrap();
    extract_zip(&zip_path, &dest).unwrap();
    let found = find_exe(&dest, "pdftoppm.exe").expect("exe resolved in nested dir");
    assert!(found.ends_with("Library/bin/pdftoppm.exe"));
    // The DLL beside it survives (directory tree preserved).
    assert!(found.with_file_name("libfoo.dll").exists());
}

/// On unix the extracted binary must keep its exec bit (mode 0755 in the archive),
/// or the spawned tool won't run. Guards the macOS pandoc path.
#[cfg(unix)]
#[test]
fn extract_preserves_exec_bit() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let mut buf = Vec::new();
    {
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
        let opts: zip::write::FileOptions<()> = zip::write::FileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .unix_permissions(0o755);
        w.start_file("pandoc-3.10/bin/pandoc", opts).unwrap();
        w.write_all(b"#!/bin/sh\n").unwrap();
        w.finish().unwrap();
    }
    let dest = tmp.path().join("pandoc");
    let zip_path = tmp.path().join("test.zip");
    fs::write(&zip_path, &buf).unwrap();
    extract_zip(&zip_path, &dest).unwrap();
    let exe = find_exe(&dest, "pandoc").expect("pandoc resolved");
    let mode = fs::metadata(&exe).unwrap().permissions().mode();
    assert!(
        mode & 0o111 != 0,
        "extracted binary not executable: {mode:o}"
    );
}

#[test]
fn extract_rejects_zip_slip() {
    let tmp = tempfile::tempdir().unwrap();
    let zip = make_zip(&[("../escape.exe", b"evil")]);
    let dest = tmp.path().join("t");
    let zip_path = tmp.path().join("test.zip");
    fs::write(&zip_path, &zip).unwrap();
    let err = extract_zip(&zip_path, &dest).unwrap_err();
    assert!(
        err.to_string().contains("unsafe path"),
        "expected zip-slip rejection, got: {err}"
    );
    // Nothing was written outside dest.
    assert!(!tmp.path().join("escape.exe").exists());
}

/// Validate real platform pins, not the former pandoc-only cfg(test) substitute.
#[test]
fn pins_are_well_formed() {
    for t in PINS {
        assert!(t.url.starts_with("https://"), "{} url not https", t.name);
        assert_eq!(t.sha256.len(), 64, "{} sha256 not 64 hex chars", t.name);
        assert!(
            t.sha256.bytes().all(|b| b.is_ascii_hexdigit()),
            "{} sha256 not hex",
            t.name
        );
        assert!(!t.exe.is_empty(), "{} has empty exe", t.name);
        if cfg!(target_os = "windows") {
            assert!(t.exe.ends_with(".exe"), "{} exe should be .exe", t.name);
        } else {
            assert!(!t.exe.ends_with(".exe"), "{} exe should be bare", t.name);
        }
    }
    // Every managed declaration compiles and is checked on every host. The one
    // unpublished arm64 placeholder must remain unavailable, not look supported.
    for (i, pin) in pins::LLAMA_PINS.iter().enumerate() {
        assert_eq!(pin_available(pin), i != 1);
        let identity = pin.managed.expect("llama pin needs build identity");
        assert!(pin.url.contains(&format!("/{}/", identity.release_tag)));
        assert_eq!(identity.patch_revision.len(), 40);
        assert_eq!(identity.llama_revision.len(), 40);
        assert!(pin.sha256.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(pin.sha256.len(), 64);
    }
}

#[test]
fn find_exe_missing_dir_is_none() {
    let missing = std::env::temp_dir().join("unlocr-no-such-dir-xyz-123");
    assert!(find_exe(&missing, "pandoc").is_none());
}

/// Only real, non-placeholder pins are advertised to CLI/GUI callers.
#[test]
fn downloadable_matches_pins() {
    let got = downloadable();
    let want: Vec<&str> = PINS
        .iter()
        .filter(|p| pin_available(p))
        .map(|t| t.name)
        .collect();
    assert_eq!(got, want);
    assert_eq!(
        got.contains(&"llama-server"),
        managed_llama_unavailable_reason().is_none()
    );
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        assert!(!got.contains(&"llama-server"));
        assert!(managed_llama_unavailable_reason()
            .unwrap()
            .contains("no published asset"));
    }
}

/// A tool with no pin for this platform is refused BEFORE any network IO, with a
/// package-manager hint. Uses a name that is never pinned, so it is platform-agnostic
/// (won't trigger a real download on Windows/macOS where real tools are pinned).
#[test]
fn ensure_tool_unknown_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let err = ensure_tool(tmp.path(), "definitely-not-a-tool", &mut |_| {}).unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("not available") && msg.contains("package manager"),
        "expected a package-manager hint, got: {msg}"
    );
}

fn llama_exe() -> &'static str {
    if cfg!(target_os = "windows") {
        "llama-server.exe"
    } else {
        "llama-server"
    }
}

fn fixture_pin(bytes: &[u8], managed: bool) -> ToolPin {
    ToolPin {
        name: if managed { "llama-server" } else { "pandoc" },
        url: "https://example.invalid/fixture.zip",
        // A few 64-byte fixture digests live for the duration of this test process.
        sha256: Box::leak(crate::model::sha256_hex(bytes).into_boxed_str()),
        exe: if managed {
            llama_exe()
        } else if cfg!(target_os = "windows") {
            "pandoc.exe"
        } else {
            "pandoc"
        },
        managed: if managed {
            pins::LLAMA_PINS[3].managed
        } else {
            None
        },
    }
}

struct MockGuard;

impl Drop for MockGuard {
    fn drop(&mut self) {
        MOCK_DOWNLOAD.with(|m| *m.borrow_mut() = None);
    }
}

fn mock_download(bytes: Vec<u8>) -> MockGuard {
    MOCK_DOWNLOAD.with(|m| *m.borrow_mut() = Some(Box::new(move |_, _, _| Ok(bytes.clone()))));
    MockGuard
}

fn forbid_download() -> MockGuard {
    MOCK_DOWNLOAD
        .with(|m| *m.borrow_mut() = Some(Box::new(|_, _, _| panic!("unexpected download"))));
    MockGuard
}

fn install_fixture(cache: &Path) -> (ToolPin, PathBuf) {
    let bytes = make_zip(&[(llama_exe(), b"OCR 2 fixture")]);
    let pin = fixture_pin(&bytes, true);
    let _mock = mock_download(bytes);
    let exe = ensure_pin(cache, &pin, &mut |_| {}).unwrap();
    (pin, exe)
}

#[test]
fn ensure_tool_is_atomic() {
    let tmp = tempfile::tempdir().unwrap();
    let exe = if cfg!(target_os = "windows") {
        "pandoc.exe"
    } else {
        "pandoc"
    };
    let bytes = make_zip(&[(exe, b"fixture bin")]);
    let pin = fixture_pin(&bytes, false);
    let _mock = mock_download(bytes);
    let path = ensure_pin(tmp.path(), &pin, &mut |_| {}).unwrap();
    assert!(path.is_file());
    assert_eq!(fs::read_dir(tools_dir(tmp.path())).unwrap().count(), 1);
    assert!(!path.with_file_name("download.zip").exists());
    fs::remove_dir_all(cache_path(tmp.path(), &pin)).unwrap();

    // Correct digest but invalid ZIP exercises extraction cleanup, not just SHA rejection.
    let bad_bytes = vec![1, 2, 3, 4];
    let bad_pin = fixture_pin(&bad_bytes, false);
    let _mock = mock_download(bad_bytes);
    assert!(ensure_pin(tmp.path(), &bad_pin, &mut |_| {}).is_err());
    assert_eq!(fs::read_dir(tools_dir(tmp.path())).unwrap().count(), 0);
}

#[test]
fn managed_migration_preserves_legacy_but_never_reuses_it() {
    let tmp = tempfile::tempdir().unwrap();
    let legacy_dir = tools_dir(tmp.path()).join("llama-server");
    fs::create_dir_all(&legacy_dir).unwrap();
    let legacy_exe = legacy_dir.join(llama_exe());
    fs::write(&legacy_exe, b"old OCR 1").unwrap();
    let bytes = make_zip(&[(llama_exe(), b"OCR 2")]);
    let pin = fixture_pin(&bytes, true);
    assert!(find_cached_pin(tmp.path(), &pin).is_none());
    assert!(find_cached_tool(tmp.path(), "llama-server").is_none());
    let _mock = mock_download(bytes);
    let current = ensure_pin(tmp.path(), &pin, &mut |_| {}).unwrap();
    assert_ne!(current, legacy_exe);
    assert!(current.starts_with(cache_path(tmp.path(), &pin)));
    assert_eq!(fs::read(legacy_exe).unwrap(), b"old OCR 1");
    assert_eq!(fs::read(current).unwrap(), b"OCR 2");
}

#[test]
fn managed_valid_cache_lookup_and_reuse_are_passive() {
    let tmp = tempfile::tempdir().unwrap();
    let (pin, exe) = install_fixture(tmp.path());
    let _mock = forbid_download();
    assert_eq!(find_cached_pin(tmp.path(), &pin), Some(exe.clone()));
    assert_eq!(
        ensure_pin(tmp.path(), &pin, &mut |_| panic!("no progress on reuse")).unwrap(),
        exe
    );
    let absent = tmp.path().join("absent");
    assert!(find_cached_tool(&absent, "llama-server").is_none());
    assert!(!absent.exists());
}

#[test]
fn managed_manifest_mismatches_are_not_trusted() {
    let tmp = tempfile::tempdir().unwrap();
    let (pin, _) = install_fixture(tmp.path());
    let manifest_path = cache_path(tmp.path(), &pin).join("manifest.json");
    let original = fs::read(&manifest_path).unwrap();
    let _mock = forbid_download();
    for (field, value) in [
        ("schema_version", serde_json::json!(2)),
        ("release_tag", serde_json::json!("old-ocr1")),
        ("llama_revision", serde_json::json!("wrong base")),
        ("patch_revision", serde_json::json!("wrong patch")),
        (
            "archive_url",
            serde_json::json!("https://wrong.invalid/archive.zip"),
        ),
        ("archive_sha256", serde_json::json!("wrong archive digest")),
        (
            "executable_sha256",
            serde_json::json!("wrong executable digest"),
        ),
        ("executable", serde_json::json!("../llama-server")),
    ] {
        let mut manifest: serde_json::Value = serde_json::from_slice(&original).unwrap();
        manifest[field] = value;
        fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
        assert!(
            find_cached_pin(tmp.path(), &pin).is_none(),
            "trusted mismatched {field}"
        );
    }
    fs::write(&manifest_path, b"invalid JSON").unwrap();
    assert!(find_cached_pin(tmp.path(), &pin).is_none());
    fs::remove_file(manifest_path).unwrap();
    assert!(find_cached_pin(tmp.path(), &pin).is_none());
}

#[test]
fn managed_stale_manifest_is_replaced_by_verified_install() {
    let tmp = tempfile::tempdir().unwrap();
    let (pin, old_exe) = install_fixture(tmp.path());
    let manifest = cache_path(tmp.path(), &pin).join("manifest.json");
    fs::write(&manifest, b"stale manifest").unwrap();
    let bytes = make_zip(&[(llama_exe(), b"OCR 2 fixture")]);
    let _mock = mock_download(bytes);
    assert_eq!(ensure_pin(tmp.path(), &pin, &mut |_| {}).unwrap(), old_exe);
    assert!(find_cached_pin(tmp.path(), &pin).is_some());
}

#[test]
fn managed_identity_changes_use_separate_cache_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let (pin, _) = install_fixture(tmp.path());
    let _mock = forbid_download();
    for updated in [
        ToolPin {
            managed: Some(managed::BuildIdentity {
                release_tag: "next-release",
                ..pin.managed.unwrap()
            }),
            ..pin
        },
        ToolPin {
            managed: Some(managed::BuildIdentity {
                patch_revision: "next-patch",
                ..pin.managed.unwrap()
            }),
            ..pin
        },
        ToolPin {
            sha256: "1111111111111111111111111111111111111111111111111111111111111111",
            ..pin
        },
    ] {
        assert_ne!(
            cache_path(tmp.path(), &pin),
            cache_path(tmp.path(), &updated)
        );
        assert!(find_cached_pin(tmp.path(), &updated).is_none());
    }
    assert!(find_cached_pin(tmp.path(), &pin).is_some());
}

#[test]
fn managed_executable_cannot_be_blessed_by_rewriting_manifest_hash() {
    let tmp = tempfile::tempdir().unwrap();
    let (pin, exe) = install_fixture(tmp.path());
    fs::write(&exe, b"replacement OCR 1 executable").unwrap();
    let _mock = forbid_download();
    assert!(find_cached_pin(tmp.path(), &pin).is_none());
    let manifest_path = cache_path(tmp.path(), &pin).join("manifest.json");
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
    manifest["executable_sha256"] = crate::model::file_sha256(&exe).unwrap().into();
    fs::write(manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    assert!(
        find_cached_pin(tmp.path(), &pin).is_none(),
        "exe must still match the pinned archive"
    );
}

#[test]
fn managed_archive_corruption_or_removal_invalidates_cache() {
    let tmp = tempfile::tempdir().unwrap();
    let (pin, _) = install_fixture(tmp.path());
    let archive = cache_path(tmp.path(), &pin).join("download.zip");
    let _mock = forbid_download();
    fs::write(&archive, b"replaced archive").unwrap();
    assert!(find_cached_pin(tmp.path(), &pin).is_none());
    fs::remove_file(archive).unwrap();
    assert!(find_cached_pin(tmp.path(), &pin).is_none());
}

#[test]
fn managed_failed_download_preserves_previous_cache() {
    let tmp = tempfile::tempdir().unwrap();
    let (pin, exe) = install_fixture(tmp.path());
    let manifest = cache_path(tmp.path(), &pin).join("manifest.json");
    fs::write(&manifest, b"stale manifest").unwrap();
    let _mock = mock_download(b"not the pinned archive".to_vec());
    let err = ensure_pin(tmp.path(), &pin, &mut |_| {}).unwrap_err();
    assert!(err.to_string().contains("integrity check failed"));
    assert_eq!(fs::read(exe).unwrap(), b"OCR 2 fixture");
    assert_eq!(fs::read(manifest).unwrap(), b"stale manifest");
    assert_eq!(fs::read_dir(tools_dir(tmp.path())).unwrap().count(), 1);
}

#[test]
fn unpublished_mac_arm_pin_is_refused_before_lookup_or_download() {
    let tmp = tempfile::tempdir().unwrap();
    let _mock = forbid_download();
    let pin = &pins::LLAMA_PINS[1];
    assert!(!pin_available(pin));
    assert!(find_cached_pin(tmp.path(), pin).is_none());
    let err = ensure_pin(tmp.path(), pin, &mut |_| panic!("no download progress")).unwrap_err();
    assert!(err
        .to_string()
        .contains("no published asset with a verified SHA256"));
    assert!(!tools_dir(tmp.path()).exists());
}
