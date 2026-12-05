//! Create and remove temporary ZIPs for folder uploads.

use super::{stage_local_source, SourceKind};

const MAX_ZIP_SOURCE_BYTES: u64 = crate::crypto::policy::TELEGRAM_MAX_FILE_SIZE;
const MAX_ZIP_FILE_COUNT: usize = 100_000;

fn zip_artifact_root(app: &tauri::AppHandle) -> Result<std::path::PathBuf, String> {
    use tauri::Manager;
    let root = app
        .path()
        .app_cache_dir()
        .map_err(|error| format!("Unable to locate the application cache: {error}"))?
        .join("transfer-zips");
    std::fs::create_dir_all(&root)
        .map_err(|error| format!("Unable to create the ZIP staging directory: {error}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700))
            .map_err(|error| format!("Unable to protect the ZIP staging directory: {error}"))?;
    }
    root.canonicalize()
        .map_err(|error| format!("Unable to resolve the ZIP staging directory: {error}"))
}

fn is_owned_zip_artifact(root: &std::path::Path, path: &std::path::Path) -> bool {
    let Ok(relative) = path.strip_prefix(root) else {
        return false;
    };
    let components = relative.components().collect::<Vec<_>>();
    if components.len() != 2 {
        return false;
    }
    let Some(directory) = components[0].as_os_str().to_str() else {
        return false;
    };
    let Some(filename) = components[1].as_os_str().to_str() else {
        return false;
    };
    uuid::Uuid::parse_str(directory).is_ok()
        && std::path::Path::new(filename)
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("zip"))
}

/// ZIP creation can precede protection selection or a queue restart.
/// Recheck the actual archive before the local multipart dispatch decision.
pub(super) fn validate_zip_size(
    app: &tauri::AppHandle,
    path: &str,
    size: u64,
    protected: bool,
) -> Result<(), String> {
    use std::path::Path;
    let limit = if protected {
        crate::crypto::policy::max_plaintext_size_for_telegram()
    } else {
        MAX_ZIP_SOURCE_BYTES
    };
    if size <= limit {
        return Ok(());
    }
    let candidate = Path::new(path);
    if candidate
        .extension()
        .is_none_or(|ext| !ext.eq_ignore_ascii_case("zip"))
    {
        return Ok(());
    }
    let candidate = candidate.canonicalize().map_err(|e| e.to_string())?;
    if is_owned_zip_artifact(&zip_artifact_root(app)?, &candidate) {
        return Err(crate::error_codes::tagged(
            crate::error_codes::FILE_TOO_LARGE,
            "Folder ZIP exceeds the Telegram upload limit",
        ));
    }
    Ok(())
}

/// Zip a folder's contents into an application-owned temporary file and return the path.
/// The resulting zip preserves the relative directory structure.
#[tauri::command]
pub async fn cmd_zip_folder(folder_path: String, app: tauri::AppHandle) -> Result<String, String> {
    let (folder_path, _) = stage_local_source(folder_path, SourceKind::Folder)?;

    let src = std::path::Path::new(&folder_path)
        .canonicalize()
        .map_err(|e| format!("Invalid folder path: {}", e))?;
    if !src.is_dir() {
        return Err(format!("'{}' is not a directory", folder_path));
    }

    let folder_name = src
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "folder".to_string());

    let zip_root = zip_artifact_root(&app)?;
    let artifact_directory = zip_root.join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir(&artifact_directory)
        .map_err(|error| format!("Unable to create private ZIP staging: {error}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&artifact_directory, std::fs::Permissions::from_mode(0o700))
            .map_err(|error| format!("Unable to protect private ZIP staging: {error}"))?;
    }
    let zip_path = artifact_directory.join(format!("{}.zip", folder_name));
    let src_owned = src.clone();
    let out_path = zip_path.clone();

    // Run blocking I/O on a dedicated thread so we don't stall the async runtime
    let zip_result = tokio::task::spawn_blocking(move || {
        let mut entries = Vec::new();
        let mut file_count = 0usize;
        let mut source_bytes = 0u64;
        for entry in walkdir::WalkDir::new(&src_owned).follow_links(false) {
            let entry = entry.map_err(|error| format!("Unable to read folder entry: {error}"))?;
            if entry.file_type().is_symlink() {
                return Err(format!(
                    "Symbolic links are not included in folder uploads: {}",
                    entry.path().display()
                ));
            }
            let mut size = 0;
            if entry.file_type().is_file() {
                file_count = file_count.saturating_add(1);
                if file_count > MAX_ZIP_FILE_COUNT {
                    return Err(format!(
                        "Folder upload exceeds the {MAX_ZIP_FILE_COUNT} file safety limit"
                    ));
                }
                size = entry
                    .metadata()
                    .map_err(|error| format!("Unable to read {}: {error}", entry.path().display()))?
                    .len();
                source_bytes = source_bytes.saturating_add(size);
                if source_bytes > MAX_ZIP_SOURCE_BYTES {
                    return Err("Folder upload exceeds the 2 GB source safety limit".to_string());
                }
            }
            entries.push((entry, size));
        }

        let mut options = std::fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options
            .open(&out_path)
            .map_err(|e| format!("Failed to create zip file: {}", e))?;
        let mut zip_writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);

        for (entry, expected) in entries {
            let path = entry.path();
            let relative = path.strip_prefix(&src_owned).unwrap_or(path);

            if entry.file_type().is_file() {
                let name = relative.to_string_lossy().replace('\\', "/");
                zip_writer
                    .start_file(&name, options)
                    .map_err(|e| format!("Failed to add '{}': {}", name, e))?;
                let mut file = std::fs::OpenOptions::new();
                file.read(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    file.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
                }
                if path.canonicalize().map_err(|e| e.to_string())? != path {
                    return Err(format!("Source path changed while archiving: {name}"));
                }
                let mut f = file
                    .open(path)
                    .map_err(|e| format!("Failed to open '{name}': {e}"))?;
                let before = f.metadata().map_err(|e| e.to_string())?;
                if !before.is_file() || before.len() != expected {
                    return Err(format!("Source file changed before archiving: {name}"));
                }
                let copied =
                    std::io::copy(&mut std::io::Read::take(&mut f, expected), &mut zip_writer)
                        .map_err(|e| format!("Failed to write '{name}': {e}"))?;
                let after = f.metadata().map_err(|e| e.to_string())?;
                if copied != expected
                    || after.len() != expected
                    || before.modified().ok() != after.modified().ok()
                {
                    return Err(format!("Source file changed while archiving: {name}"));
                }
            } else if entry.file_type().is_dir() && path != src_owned {
                let dir_name = format!("{}/", relative.to_string_lossy().replace('\\', "/"));
                zip_writer
                    .add_directory(&dir_name, options)
                    .map_err(|e| format!("Failed to add dir '{}': {}", dir_name, e))?;
            }
        }

        zip_writer
            .finish()
            .map_err(|e| format!("Failed to finalize zip: {}", e))?;
        let size = std::fs::metadata(&out_path)
            .map_err(|e| e.to_string())?
            .len();
        if size > MAX_ZIP_SOURCE_BYTES {
            return Err("Created ZIP exceeds the 2 GB upload safety limit".to_string());
        }
        Ok::<(String, u64), String>((out_path.to_string_lossy().to_string(), size))
    })
    .await
    .map_err(|e| format!("Zip task panicked: {}", e))?
    .map_err(|e: String| e);

    let (zip_path_str, zip_size) = match zip_result {
        Ok(result) => result,
        Err(error) => {
            let _ = std::fs::remove_file(&zip_path);
            let _ = std::fs::remove_dir(&artifact_directory);
            return Err(error);
        }
    };
    if let Err(error) = crate::temp_artifacts::register(&zip_path) {
        let _ = std::fs::remove_file(&zip_path);
        let _ = std::fs::remove_dir(&artifact_directory);
        return Err(error);
    }

    log::info!(
        "Zipped '{}' -> '{}' ({} bytes)",
        folder_name,
        zip_path_str,
        zip_size
    );

    Ok(zip_path_str)
}

/// Delete a temporary artifact created and registered by this app.
#[tauri::command]
pub async fn cmd_delete_temp_zip(path: String, app: tauri::AppHandle) -> Result<(), String> {
    let path_clone = path.clone();
    let zip_root = zip_artifact_root(&app)?;
    tokio::task::spawn_blocking(move || {
        let p = std::path::Path::new(&path_clone);
        if !p.exists() {
            return Ok(());
        }
        let canonical_p = p
            .canonicalize()
            .map_err(|e| format!("Invalid path: {}", e))?;
        if !crate::temp_artifacts::is_registered(&canonical_p)? {
            if !is_owned_zip_artifact(&zip_root, &canonical_p) {
                return Err("Refusing to delete an unregistered temporary artifact".to_string());
            }
            // ZIP queue recovery can legitimately outlive the process-local
            // registry. Only the strict app-owned UUID/file layout is restored.
            crate::temp_artifacts::register(&canonical_p)?;
        }
        let deleted = crate::temp_artifacts::delete_registered(&canonical_p)?;
        if deleted.starts_with(&zip_root) {
            if let Some(parent) = deleted.parent() {
                let _ = std::fs::remove_dir(parent);
            }
        }
        log::info!("Cleaned up temp zip: {}", path_clone);
        Ok(())
    })
    .await
    .map_err(|e| format!("Task panicked: {}", e))?
}
