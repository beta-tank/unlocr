// Thin persistence-command wrappers over the data modules (store.rs, settings.rs,
// notifications.rs). The frontend's only access to the job store, GUI settings,
// and the notification panel. No OCR logic here; these just read/write the SQLite
// store in db.rs.

use crate::state::AppState;
use crate::store::Job;
use crate::{notifications, settings, store};
use tauri::State;

/// Open only an exact, backend-recorded document artifact.
#[tauri::command]
pub(crate) fn open_job_artifact(app: tauri::AppHandle, path: String) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    let jobs = store::load_jobs();
    let path = authorized_artifact(&jobs, &path)?;
    app.opener()
        .open_path(path.to_string_lossy(), None::<&str>)
        .map_err(|e| e.to_string())
}

pub(crate) fn authorized_artifact(
    jobs: &[Job],
    requested: &str,
) -> Result<std::path::PathBuf, String> {
    let artifact = jobs
        .iter()
        .flat_map(|job| &job.artifacts)
        .find(|a| a.kind != store::types::ArtifactKind::Primary && a.path == requested)
        .ok_or("Unknown document artifact")?;
    let path = std::path::Path::new(&artifact.path);
    let canonical = path.canonicalize().map_err(|e| e.to_string())?;
    let extension = canonical
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if canonical != path
        || !canonical.is_file()
        || !matches!(
            extension.as_str(),
            "pdf" | "json" | "txt" | "png" | "jpg" | "jpeg" | "webp" | "bmp" | "tif" | "tiff"
        )
    {
        return Err("Document artifact changed or is unavailable".into());
    }
    Ok(canonical)
}

// --- job store commands (EH-0006 bite 1) -----------------------------------
//
// The store itself lives in `store.rs`; these thin commands are the frontend's
// only access. `list_jobs` (Library/Board reads) + `jobs_store_path` (on-disk path
// for acceptance) are read-only here. The job LIFECYCLE (running -> done/failed) is
// owned by the backend `run_ocr` loop (cmd_run.rs) via `store::start_job` /
// `finish_job`, which emit `jobs://changed` so the views reload live; the frontend
// no longer writes job rows itself.

/// Return every persisted job in insertion order. The frontend renders this into
/// the Library grid (all jobs) and the Board (grouped by `status`). An empty vec
/// on a first launch or a missing/corrupt store; never throws.
#[tauri::command]
pub(crate) fn list_jobs() -> Vec<Job> {
    store::load_jobs()
}

/// Absolute path of the SQLite store (`unlocr.db` under the app-data dir), as a
/// string. Surfaces the path-resolution error (if any) so the UI/acceptance can
/// tell "no jobs yet" apart from "could not even locate the store".
#[tauri::command]
pub(crate) fn jobs_store_path() -> Result<String, String> {
    store::store_path().map(|p| p.display().to_string())
}

/// Remove one job from the Library by id. With `delete_file == Some(true)`, also
/// delete the run's `.md` output from disk (guarded to `.md` only in
/// `store::delete_output_file`); otherwise the record is dropped but the file is
/// left in place. A missing id is a no-op success. The frontend confirms the
/// file-deleting variant with a native dialog before invoking.
///
/// Order: the file is deleted BEFORE the record is dropped, so a file-delete
/// failure leaves the record in place (the user can retry or remove the file
/// manually) instead of orphaning the file with no Library entry to clean it.
#[tauri::command]
pub(crate) fn delete_job(
    id: String,
    delete_file: Option<bool>,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let legacy_output = store::peek_job_output(&id)?;
    if delete_file == Some(true) {
        if let Some(job) = store::load_jobs().iter().find(|job| job.id == id) {
            delete_job_files(job)?;
        } else if let Some(path) = legacy_output {
            store::delete_output_file(&path)?;
        }
    }
    store::remove_job(&id)?;
    state.invalidate_job_outputs();
    Ok(())
}

/// Remove several jobs from the Library by id (the multi-select batch path). With
/// `delete_file == Some(true)`, also delete each selected run's `.md` output from
/// disk (guarded to `.md` only in `store::delete_output_file`); otherwise the
/// records are dropped but the files are left in place. Jobs with no output path
/// (queued/failed) have nothing to delete, so a mixed selection never errors on
/// them. An empty id list is a no-op success.
///
/// Files are deleted per-id: a job whose file was requested AND failed to delete
/// (locked, permission-denied) KEEPS its record so the user can retry once the
/// lock clears; every other selected record is removed. This never strands a
/// record pointing at an already-deleted file (a broken review link) AND never
/// orphans a file that still needs deleting. Any failures are aggregated into the
/// returned Err so the UI can surface them after the removable records are gone.
#[tauri::command]
pub(crate) fn delete_jobs(
    ids: Vec<String>,
    delete_file: Option<bool>,
    state: State<'_, AppState>,
) -> Result<(), String> {
    if ids.is_empty() {
        return Ok(());
    }
    // ids whose output file was requested but failed to delete: keep their records.
    let mut keep = std::collections::HashSet::new();
    let mut file_errors: Vec<String> = Vec::new();
    if delete_file == Some(true) {
        let jobs = store::load_jobs();
        for (id, path) in store::peek_job_outputs_for(&ids)? {
            if jobs
                .iter()
                .any(|job| job.id == id && !job.artifacts.is_empty())
            {
                continue;
            }
            if let Err(e) = store::delete_output_file(&path) {
                file_errors.push(format!("{id}: {e}"));
                keep.insert(id);
            }
        }
        for job in jobs
            .iter()
            .filter(|job| ids.contains(&job.id) && !job.artifacts.is_empty())
        {
            if let Err(e) = delete_job_files(job) {
                file_errors.push(format!("{}: {e}", job.id));
                keep.insert(job.id.clone());
            }
        }
    }
    let removable: Vec<String> = ids
        .iter()
        .filter(|id| !keep.contains(*id))
        .cloned()
        .collect();
    if !removable.is_empty() {
        store::remove_jobs(&removable)?;
        state.invalidate_job_outputs();
    }
    if !file_errors.is_empty() {
        return Err(format!(
            "some output files could not be deleted (their records were kept): {}",
            file_errors.join("; ")
        ));
    }
    Ok(())
}

fn delete_job_files(job: &Job) -> Result<(), String> {
    if job.artifacts.is_empty() {
        return store::delete_output_file(&job.output_path);
    }
    let source = std::path::Path::new(&job.input_path).canonicalize().ok();
    for artifact in &job.artifacts {
        let path = std::path::Path::new(&artifact.path);
        let canonical = match path.canonicalize() {
            Ok(p) => p,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.to_string()),
        };
        if Some(&canonical) == source.as_ref() || canonical != path {
            return Err("Refusing to delete a changed artifact or source document".into());
        }
        std::fs::remove_file(path).map_err(|e| e.to_string())?;
    }
    Ok(())
}

// --- notification store commands -------------------------------------------
//
// Thin wrappers over `notifications.rs`. The frontend records a notification on
// terminal events (a PDF finished, a run failed, a download completed) and the
// bell panel reads/clears them. Transient download progress is NOT stored here;
// it rides the `ocr://progress` event into a live toast only.

/// All stored notifications, newest last (insertion order). Empty on first launch
/// or a missing/corrupt store; never throws.
#[tauri::command]
pub(crate) fn list_notifications() -> Vec<notifications::Notification> {
    notifications::load()
}

/// Append a notification. `kind` is one of done|error|download|info (the panel
/// maps it to an icon); unknown kinds render as info. Returns the stored record.
#[tauri::command]
pub(crate) fn add_notification(
    kind: String,
    title: String,
    body: Option<String>,
) -> Result<notifications::Notification, String> {
    notifications::add(&kind, &title, body.as_deref().unwrap_or(""))
}

/// Remove one notification by id. Missing id is a no-op success.
#[tauri::command]
pub(crate) fn clear_notification(id: String) -> Result<(), String> {
    notifications::clear(&id)
}

/// Mark every notification read (called when the panel opens) and return the
/// updated list so the bell's unread badge clears without a reload.
#[tauri::command]
pub(crate) fn mark_notifications_read() -> Result<Vec<notifications::Notification>, String> {
    notifications::mark_all_read()
}

/// Drop every notification (Clear all button).
#[tauri::command]
pub(crate) fn clear_all_notifications() -> Result<(), String> {
    notifications::clear_all()
}

// --- settings commands ------------------------------------------------------

/// Read persisted GUI settings (provider mode + engine defaults), falling back to
/// defaults on a missing/corrupt file.
#[tauri::command]
pub(crate) fn get_settings() -> settings::Settings {
    settings::load_settings()
}

/// Persist GUI settings. Param is `newSettings` on the wire (camelCase) to avoid
/// shadowing the `settings` module inside the body.
#[tauri::command]
pub(crate) fn save_settings(new_settings: settings::Settings) -> Result<(), String> {
    settings::save_settings(&new_settings)
}

#[cfg(test)]
mod artifact_tests {
    use super::authorized_artifact as authorized_pdf;
    use super::*;
    use store::types::{Artifact, ArtifactKind};

    fn history_job(
        source: &std::path::Path,
        primary: &std::path::Path,
        pdf: &std::path::Path,
    ) -> Job {
        Job {
            id: "test-run".into(),
            input_path: source.display().to_string(),
            options: store::JobOptions::from_opts("Q8_0", 8000, 144, "prompt", false),
            status: "done".into(),
            output_path: primary.display().to_string(),
            error: String::new(),
            created_at: 1,
            updated_at: 2,
            page_count: Some(1),
            duration_ms: Some(100),
            backend: "local".into(),
            output_mode: "single".into(),
            warnings: Vec::new(),
            artifacts: vec![
                Artifact {
                    kind: ArtifactKind::Primary,
                    path: primary.display().to_string(),
                },
                Artifact {
                    kind: ArtifactKind::LayoutPdf,
                    path: pdf.display().to_string(),
                },
            ],
        }
    }

    #[test]
    fn history_authorizes_exact_pdf_only_and_deletes_whole_artifact_set() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let source = root.join("report.pdf");
        let primary = root.join("report.md");
        let pdf = root.join("report.ocr.pdf");
        for path in [&source, &primary, &pdf] {
            std::fs::write(path, b"keep").unwrap();
        }
        let job = history_job(&source, &primary, &pdf);
        let conn = crate::db::mem_db();
        store::db::insert(&conn, &job).unwrap();
        let jobs = store::db::list(&conn).unwrap();
        assert_eq!(authorized_pdf(&jobs, pdf.to_str().unwrap()).unwrap(), pdf);
        assert!(authorized_pdf(&jobs, source.to_str().unwrap()).is_err());
        assert!(authorized_pdf(&jobs, primary.to_str().unwrap()).is_err());
        delete_job_files(&jobs[0]).unwrap();
        assert!(!primary.exists());
        assert!(!pdf.exists());
        assert!(source.exists());
    }

    #[cfg(unix)]
    #[test]
    fn replaced_pdf_symlink_is_not_opened_or_deleted() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let source = root.join("report.pdf");
        let primary = root.join("report.md");
        let pdf = root.join("report.ocr.pdf");
        std::fs::write(&source, b"source").unwrap();
        std::fs::write(&primary, b"text").unwrap();
        std::os::unix::fs::symlink(&source, &pdf).unwrap();
        let job = history_job(&source, &primary, &pdf);
        assert!(authorized_pdf(std::slice::from_ref(&job), pdf.to_str().unwrap()).is_err());
        assert!(delete_job_files(&job).is_err());
        assert_eq!(std::fs::read(source).unwrap(), b"source");
    }
}
