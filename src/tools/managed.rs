//! Integrity evidence for a managed llama build. Keep the small pinned ZIP so a
//! mutable manifest alone cannot bless replacement executable bytes. This proves
//! build identity, not successful model loading or multi-page protocol support.
use super::ToolPin;
use crate::Res;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Copy)]
pub(super) struct BuildIdentity {
    pub release_tag: &'static str,
    pub llama_revision: &'static str,
    pub patch_revision: &'static str,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema_version: u32,
    release_tag: String,
    llama_revision: String,
    patch_revision: String,
    archive_url: String,
    archive_sha256: String,
    executable: PathBuf,
    executable_sha256: String,
}

pub(super) fn write_manifest(dir: &Path, pin: &ToolPin, exe: &Path) -> Res<()> {
    let identity = pin.managed.ok_or("missing managed build identity")?;
    let manifest = Manifest {
        schema_version: 1,
        release_tag: identity.release_tag.into(),
        llama_revision: identity.llama_revision.into(),
        patch_revision: identity.patch_revision.into(),
        archive_url: pin.url.into(),
        archive_sha256: pin.sha256.into(),
        executable: exe.into(),
        executable_sha256: crate::model::file_sha256(&dir.join(exe))?,
    };
    fs::write(
        dir.join("manifest.json"),
        serde_json::to_vec_pretty(&manifest)?,
    )?;
    Ok(())
}

pub(super) fn verify(dir: &Path, pin: &ToolPin) -> Res<PathBuf> {
    let identity = pin.managed.ok_or("missing managed build identity")?;
    let manifest: Manifest = serde_json::from_slice(&fs::read(dir.join("manifest.json"))?)?;
    if manifest.schema_version != 1
        || manifest.release_tag != identity.release_tag
        || manifest.llama_revision != identity.llama_revision
        || manifest.patch_revision != identity.patch_revision
        || manifest.archive_url != pin.url
        || manifest.archive_sha256 != pin.sha256
    {
        return Err("managed llama-server manifest does not match the pinned build".into());
    }
    // Only the executable under payload is eligible, never metadata, traversal,
    // absolute paths, or an executable from some other cache version.
    let relative = &manifest.executable;
    if !relative
        .components()
        .all(|c| matches!(c, Component::Normal(_)))
        || !relative.starts_with("payload")
        || relative.file_name().and_then(|s| s.to_str()) != Some(pin.exe)
    {
        return Err("unsafe managed executable path".into());
    }
    let exe = dir.join(relative);
    let canonical = exe.canonicalize()?;
    if !canonical.starts_with(dir.join("payload").canonicalize()?) || !exe.is_file() {
        return Err("managed executable escapes its payload directory".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if fs::metadata(&exe)?.permissions().mode() & 0o111 == 0 {
            return Err("managed llama-server is not executable".into());
        }
    }
    let archive_path = dir.join("download.zip");
    super::verify_download(&archive_path, pin.name, pin.sha256)?;
    let actual = crate::model::file_sha256(&exe)?;
    if actual != manifest.executable_sha256 {
        return Err("managed executable digest does not match its manifest".into());
    }
    // Bind that digest back to the executable entry in the *pinned* ZIP, rather
    // than trusting a hash that could have been rewritten alongside the exe.
    let mut archive = zip::ZipArchive::new(fs::File::open(archive_path)?)?;
    let entry_path = relative.strip_prefix("payload")?;
    let mut found = false;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        if entry.enclosed_name().as_deref() == Some(entry_path) && !entry.is_dir() {
            if found {
                return Err("duplicate managed executable in archive".into());
            }
            use sha2::{Digest, Sha256};
            let mut hash = Sha256::new();
            std::io::copy(&mut entry, &mut hash)?;
            if crate::model::hex_from_digest(hash.finalize()) != actual {
                return Err("managed executable does not match the pinned archive".into());
            }
            found = true;
        }
    }
    if !found {
        return Err("managed executable missing from the pinned archive".into());
    }
    Ok(exe)
}
