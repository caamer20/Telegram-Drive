//! Filesystem commands. Keep the platform bridges here and the public IPC paths stable.

use crate::crypto::registry::EncryptedFileRecord;
#[cfg(any(target_os = "android", target_os = "ios"))]
use grammers_client::types::Attribute;
use grammers_client::types::Media;
#[cfg(not(desktop))]
use grammers_client::InputMessage;
use tauri::Emitter;

mod download;
mod folders;
mod listing;
mod mutations;
mod remote_url;
mod upload;
mod uri_staging;
mod zip_upload;

pub(crate) use uri_staging::*;
pub use {
    download::*, folders::*, listing::*, mutations::*, remote_url::*, upload::*, zip_upload::*,
};

#[cfg(any(target_os = "android", target_os = "ios"))]
fn prepare_file_message(
    video_metadata: Option<VideoUploadMetadata>,
    video_caption: String,
    uploaded_file: grammers_client::types::media::Uploaded,
) -> InputMessage {
    match video_metadata {
        Some(video) => InputMessage::new()
            .text(video_caption)
            .mime_type(video.mime_type)
            .document(uploaded_file)
            .attribute(Attribute::Video {
                round_message: false,
                supports_streaming: true,
                duration: video.duration,
                w: video.width,
                h: video.height,
            }),
        None => InputMessage::new().text("").file(uploaded_file),
    }
}

#[cfg(any(target_os = "android", target_os = "ios"))]
async fn prepare_video_upload_metadata(
    source_path: &str,
    upload_name: &str,
    mode: VideoUploadMode,
) -> Result<Option<VideoUploadMetadata>, String> {
    if mode == VideoUploadMode::File || !is_mp4_family_video(upload_name) {
        return Ok(None);
    }

    inspect_mp4_video(source_path, upload_name).await.map(Some)
}

/// Resolve only the current account's current Telegram document. Legacy registry
/// rows have no owner/document identity and must never select cached metadata.
pub(crate) async fn resolve_remote_envelope(
    account: &crate::workspace::AccountGuard,
    client: &grammers_client::Client,
    folder_id: Option<i64>,
    message_id: i32,
    media: &Media,
    caption: &str,
) -> Result<Option<EncryptedFileRecord>, String> {
    crate::multipart::presentation::require_ordinary(media, caption)?;
    resolve_remote_envelope_with_probe(
        account,
        folder_id,
        message_id,
        media,
        caption,
        probe_tdenc2_header(account, client, media),
    )
    .await
}

pub fn clean_android_path(raw_path: &str) -> String {
    normalize_uri_path(raw_path)
}

#[cfg(target_os = "android")]
pub fn copy_to_android_cache(raw_path: &str) -> Result<String, String> {
    log::info!("JNI copy_to_android_cache started for path: {}", raw_path);
    let ctx_obj = ndk_context::android_context();
    let vm = unsafe { jni::JavaVM::from_raw(ctx_obj.vm().cast()) }
        .map_err(|e| format!("Failed to get JavaVM: {}", e))?;
    let mut env = vm
        .attach_current_thread()
        .map_err(|e| format!("Failed to attach thread: {}", e))?;

    let ctx = unsafe { jni::objects::JObject::from_raw(ctx_obj.context().cast()) };

    // 1. URL Decode & Clean Path in Rust
    let cleaned = clean_android_path(raw_path);
    log::info!("JNI Cleaned path: {}", cleaned);

    // 2. Check if the main thread already pre-cached this URI.
    //    This is the primary path for content:// URIs — the background thread
    //    MUST NOT call ContentResolver.openInputStream() directly.
    if cleaned.starts_with("content://")
        || cleaned.starts_with("msf:")
        || cleaned.starts_with("/msf:")
        || cleaned.contains("msf%")
    {
        // Retrieve globally cached MainActivity class reference
        let main_class = crate::jni_cache::get_main_activity_jclass().ok_or_else(|| {
            "JNI: MainActivity class reference was NOT cached globally!".to_string()
        })?;

        // Step A: Check if onActivityResult pre-cached this URI.
        // Validate the cached file is non-empty before accepting it.
        {
            let j_uri_str = env
                .new_string(raw_path)
                .map_err(|e| format!("Failed to create URI string: {}", e))?;
            let cached_result = env.call_static_method(
                &main_class,
                "getCachedPath",
                "(Ljava/lang/String;)Ljava/lang/String;",
                &[jni::objects::JValue::from(&j_uri_str)],
            );
            if let Ok(cached_val) = cached_result {
                if let Ok(cached_jobj) = cached_val.l() {
                    if !cached_jobj.is_null() {
                        let cached_jstr: jni::objects::JString = cached_jobj.into();
                        if let Ok(cached_path) = env.get_string(&cached_jstr).map(String::from) {
                            if !cached_path.is_empty() {
                                // Validate the cached file actually exists and has content
                                match std::fs::metadata(&cached_path) {
                                    Ok(meta) if meta.len() > 0 => {
                                        log::info!("JNI: Found valid pre-cached path for URI: {} ({} bytes)", cached_path, meta.len());
                                        return Ok(cached_path);
                                    }
                                    Ok(meta) => {
                                        log::warn!("JNI: Pre-cache wrote invalid file: {} ({} bytes). Falling back to InputStream.", cached_path, meta.len());
                                    }
                                    Err(e) => {
                                        log::warn!("JNI: Pre-cached file missing: {} ({}). Falling back to InputStream.", cached_path, e);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            let _ = env.exception_clear();
        }

        // Step B: HARD BOUNDARY fallback — call getLocalFileFromUri() which posts the
        // ContentResolver.openInputStream work to the MAIN thread and blocks until done.
        // Background thread NEVER touches ContentResolver directly.
        // Validate the returned file is non-empty before accepting it.
        {
            log::info!(
                "JNI: Pre-cache miss or invalid. Calling getLocalFileFromUri on main thread: {}",
                raw_path
            );
            let j_uri_fallback = env
                .new_string(raw_path)
                .map_err(|e| format!("Failed to create URI string for fallback: {}", e))?;
            let fallback_result = env.call_static_method(
                &main_class,
                "getLocalFileFromUri",
                "(Ljava/lang/String;)Ljava/lang/String;",
                &[jni::objects::JValue::from(&j_uri_fallback)],
            );
            if let Ok(fallback_val) = fallback_result {
                if let Ok(fallback_jobj) = fallback_val.l() {
                    if !fallback_jobj.is_null() {
                        let fallback_jstr: jni::objects::JString = fallback_jobj.into();
                        if let Ok(fallback_path) = env.get_string(&fallback_jstr).map(String::from)
                        {
                            if !fallback_path.is_empty() {
                                // Validate the fallback file actually exists and has content
                                match std::fs::metadata(&fallback_path) {
                                    Ok(meta) if meta.len() > 0 => {
                                        log::info!("JNI: getLocalFileFromUri succeeded with valid file: {} ({} bytes)", fallback_path, meta.len());
                                        return Ok(fallback_path);
                                    }
                                    Ok(meta) => {
                                        log::warn!("JNI: getLocalFileFromUri wrote invalid file: {} ({} bytes). Falling back to InputStream.", fallback_path, meta.len());
                                    }
                                    Err(e) => {
                                        log::warn!("JNI: getLocalFileFromUri file missing: {} ({}). Falling back to InputStream.", fallback_path, e);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            let _ = env.exception_clear();
        }

        // Step C: All pre-cache paths failed or returned empty files.
        // Fall through to the raw InputStream approach below (step 3+).
        log::info!("JNI: Pre-cache and getLocalFileFromUri both failed or returned empty. Falling through to raw InputStream copy.");
    }

    // 3. Parse URI (fallback for non-content:// paths or pre-cache misses)
    let uri_class = env
        .find_class("android/net/Uri")
        .map_err(|e| format!("Failed to find android/net/Uri: {}", e))?;
    let j_cleaned = env
        .new_string(&cleaned)
        .map_err(|e| format!("Failed to create Java string: {}", e))?;
    let uri_val = env
        .call_static_method(
            &uri_class,
            "parse",
            "(Ljava/lang/String;)Landroid/net/Uri;",
            &[jni::objects::JValue::from(&j_cleaned)],
        )
        .map_err(|e| format!("Failed to parse URI: {}", e))?;

    let uri = uri_val
        .l()
        .map_err(|e| format!("URI result is not an object: {}", e))?;

    if uri.is_null() {
        return Err("Parsed URI is null".to_string());
    }

    // 4. Get ContentResolver
    let content_resolver = env
        .call_method(
            &ctx,
            "getContentResolver",
            "()Landroid/content/ContentResolver;",
            &[],
        )
        .map_err(|e| format!("Failed to get ContentResolver: {}", e))?
        .l()
        .map_err(|e| format!("ContentResolver is not an object: {}", e))?;

    // 5. Take Persistable URI Permission (best-effort, won't throw if it fails)
    if cleaned.starts_with("content://") {
        let intent_class = env
            .find_class("android/content/Intent")
            .map_err(|e| format!("Failed to find android/content/Intent: {}", e))?;
        if let Ok(flag_val) =
            env.get_static_field(&intent_class, "FLAG_GRANT_READ_URI_PERMISSION", "I")
        {
            if let Ok(flag_grant_read) = flag_val.i() {
                let res = env.call_method(
                    &content_resolver,
                    "takePersistableUriPermission",
                    "(Landroid/net/Uri;I)V",
                    &[
                        jni::objects::JValue::from(&uri),
                        jni::objects::JValue::from(flag_grant_read),
                    ],
                );
                if res.is_err() {
                    log::warn!("JNI: takePersistableUriPermission failed; clearing exception.");
                    let _ = env.exception_clear();
                }
            }
        }
    }

    // 6. Open Input Stream
    let input_stream = env
        .call_method(
            &content_resolver,
            "openInputStream",
            "(Landroid/net/Uri;)Ljava/io/InputStream;",
            &[jni::objects::JValue::from(&uri)],
        )
        .map_err(|e| format!("Failed to openInputStream: {}", e))?
        .l()
        .map_err(|e| format!("InputStream is not an object: {}", e))?;

    if input_stream.is_null() {
        return Err("InputStream is null".to_string());
    }

    // 7. Get Cache Dir
    let cache_dir_file = env
        .call_method(&ctx, "getCacheDir", "()Ljava/io/File;", &[])
        .map_err(|e| format!("Failed to getCacheDir: {}", e))?
        .l()
        .map_err(|e| format!("Cache dir is not an object: {}", e))?;

    let cache_path_jstr = env
        .call_method(
            &cache_dir_file,
            "getAbsolutePath",
            "()Ljava/lang/String;",
            &[],
        )
        .map_err(|e| format!("Failed to get absolute path of cache: {}", e))?
        .l()
        .map_err(|e| format!("Cache path is not String: {}", e))?;

    let cache_path_jstring: jni::objects::JString = cache_path_jstr.into();
    let cache_path: String = env
        .get_string(&cache_path_jstring)
        .map_err(|e| format!("Failed to convert cache path to Rust: {}", e))?
        .into();

    // 8. Get display name or file name
    let mut file_name = "temp_upload".to_string();
    if cleaned.starts_with("content://") {
        let cursor_val = env.call_method(
            &content_resolver,
            "query",
            "(Landroid/net/Uri;[Ljava/lang/String;Ljava/lang/String;[Ljava/lang/String;Ljava/lang/String;)Landroid/database/Cursor;",
            &[
                jni::objects::JValue::from(&uri),
                jni::objects::JValue::from(&jni::objects::JObject::null()),
                jni::objects::JValue::from(&jni::objects::JObject::null()),
                jni::objects::JValue::from(&jni::objects::JObject::null()),
                jni::objects::JValue::from(&jni::objects::JObject::null()),
            ],
        );

        if let Ok(c_res) = cursor_val {
            if let Ok(cursor_obj) = c_res.l() {
                if !cursor_obj.is_null() {
                    let j_display_name = env
                        .new_string("_display_name")
                        .map_err(|e| format!("Failed to create display name string: {}", e))?;

                    let col_index = env
                        .call_method(
                            &cursor_obj,
                            "getColumnIndex",
                            "(Ljava/lang/String;)I",
                            &[jni::objects::JValue::from(&j_display_name)],
                        )
                        .ok()
                        .and_then(|r| r.i().ok())
                        .unwrap_or(-1);

                    let has_first = env
                        .call_method(&cursor_obj, "moveToFirst", "()Z", &[])
                        .ok()
                        .and_then(|r| r.z().ok())
                        .unwrap_or(false);

                    if col_index != -1 && has_first {
                        if let Ok(name_val) = env.call_method(
                            &cursor_obj,
                            "getString",
                            "(I)Ljava/lang/String;",
                            &[jni::objects::JValue::from(col_index)],
                        ) {
                            if let Ok(name_jstr_obj) = name_val.l() {
                                if !name_jstr_obj.is_null() {
                                    let name_jstring: jni::objects::JString = name_jstr_obj.into();
                                    if let Ok(name_rust) =
                                        env.get_string(&name_jstring).map(String::from)
                                    {
                                        file_name = name_rust;
                                    }
                                }
                            }
                        }
                    }
                    let _ = env.call_method(&cursor_obj, "close", "()V", &[]);
                }
            }
        }
    } else {
        if let Some(name) = std::path::Path::new(&cleaned).file_name() {
            file_name = name.to_string_lossy().to_string();
        }
    }

    // 9. Create cache file destination
    let cache_file_name = format!(
        "upload_{}_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
        file_name
    );
    let dest_path = std::path::Path::new(&cache_path).join(cache_file_name);
    let dest_path_str = dest_path.to_string_lossy().to_string();

    // 10. Read InputStream bytes and write to local file in Rust (with retry).
    //    Uses a helper to avoid duplicating the read loop between first attempt and retry.

    // Helper: read all bytes from an InputStream JObject and write them to dest_path.
    // Returns Ok(total_bytes_read) on success, or Err(message) on failure.
    // Closes the stream when done (both on success and on read failure).
    let read_stream_to_file = |env: &mut jni::JNIEnv,
                               stream: &jni::objects::JObject,
                               dest_path: &str|
     -> Result<u64, String> {
        let mut out_file = std::fs::File::create(dest_path)
            .map_err(|e| format!("Failed to create destination cache file: {}", e))?;

        const BUFFER_SIZE: i32 = 65536;
        let byte_array = env
            .new_byte_array(BUFFER_SIZE)
            .map_err(|e| format!("Failed to create Java byte array: {}", e))?;

        let mut total_read: u64 = 0;
        loop {
            let bytes_read = match env.call_method(
                stream,
                "read",
                "([B)I",
                &[jni::objects::JValue::from(&byte_array)],
            ) {
                Ok(val) => match val.i() {
                    Ok(n) => n,
                    Err(e) => return Err(format!("read result error: {}", e)),
                },
                Err(e) => {
                    let _ = env.exception_clear();
                    return Err(format!("Failed to read from InputStream: {}", e));
                }
            };

            if bytes_read <= 0 {
                break;
            }

            let java_bytes = env
                .convert_byte_array(&byte_array)
                .map_err(|e| format!("Failed to convert Java byte array: {}", e))?;

            use std::io::Write;
            out_file
                .write_all(&java_bytes[..bytes_read as usize])
                .map_err(|e| format!("Failed to write bytes to cache file: {}", e))?;
            total_read += bytes_read as u64;
        }

        let _ = env.call_method(stream, "close", "()V", &[]);

        // Validate the written file is non-empty
        match std::fs::metadata(dest_path) {
            Ok(meta) if meta.len() > 0 => Ok(total_read),
            Ok(meta) => Err(format!(
                "File written is {} bytes (read {} bytes from stream)",
                meta.len(),
                total_read
            )),
            Err(e) => Err(format!("Result file missing: {}", e)),
        }
    };

    // First attempt: use the already-opened input_stream
    match read_stream_to_file(&mut env, &input_stream, &dest_path_str) {
        Ok(total_read) => {
            log::info!(
                "JNI InputStream first attempt succeeded: {} ({} bytes)",
                dest_path_str,
                total_read
            );
            return Ok(dest_path_str);
        }
        Err(err) => {
            log::warn!("JNI InputStream first attempt failed: {}. Retrying...", err);
        }
    }

    // Retry: re-open the InputStream and try again
    log::info!("JNI InputStream retry attempt for: {}", dest_path_str);
    let retry_result = env.call_method(
        &content_resolver,
        "openInputStream",
        "(Landroid/net/Uri;)Ljava/io/InputStream;",
        &[jni::objects::JValue::from(&uri)],
    );
    let retry_stream = match retry_result {
        Ok(val) => match val.l() {
            Ok(obj) if !obj.is_null() => obj,
            _ => return Err("Retry: Failed to open InputStream".to_string()),
        },
        Err(e) => {
            let _ = env.exception_clear();
            return Err(format!("Retry: Failed to open InputStream: {}", e));
        }
    };

    match read_stream_to_file(&mut env, &retry_stream, &dest_path_str) {
        Ok(total_read) => {
            log::info!(
                "JNI InputStream retry succeeded: {} ({} bytes)",
                dest_path_str,
                total_read
            );
            Ok(dest_path_str)
        }
        Err(err) => Err(format!("InputStream copy failed after retry: {}", err)),
    }
}
#[cfg(not(target_os = "android"))]
pub fn copy_to_android_cache(_raw_path: &str) -> Result<String, String> {
    Err("Not supported on this platform".to_string())
}

#[tauri::command]
pub async fn cmd_stage_android_upload(
    path: String,
    app_handle: tauri::AppHandle,
) -> Result<String, String> {
    #[cfg(target_os = "android")]
    {
        use tauri::Manager;

        let remove_intermediate =
            path.contains("content://") || path.contains("msf:") || path.contains("msf%");
        let copied_path = tokio::task::spawn_blocking(move || {
            if path.contains("content://") || path.contains("msf:") || path.contains("msf%") {
                copy_to_android_cache(&path)
            } else {
                let metadata = std::fs::metadata(&path)
                    .map_err(|error| format!("Unable to inspect Android upload source: {error}"))?;
                if !metadata.is_file() || metadata.len() == 0 {
                    return Err("Android upload source is missing or empty".to_string());
                }
                Ok(path)
            }
        })
        .await
        .map_err(|error| format!("Android upload staging task failed: {error}"))??;
        let copied_path = std::path::PathBuf::from(copied_path);
        let file_name = copied_path
            .file_name()
            .filter(|name| !name.is_empty())
            .ok_or("Android upload staging produced an invalid filename")?
            .to_os_string();
        let staging_root = app_handle
            .path()
            .app_data_dir()
            .map_err(|error| format!("Unable to locate Android app storage: {error}"))?
            .join("android-transfer-staging");
        let unique_directory = format!(
            "{}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis(),
            rand::random::<u64>()
        );
        let destination_directory = staging_root.join(unique_directory);
        tokio::fs::create_dir_all(&destination_directory)
            .await
            .map_err(|error| {
                format!("Unable to create Android upload staging directory: {error}")
            })?;
        let destination = destination_directory.join(file_name);
        // Content URIs are first materialized in the app cache. Cache and app
        // data normally share a filesystem, so an atomic rename avoids reading
        // and writing the entire upload twice. Preserve the copy fallback for
        // OEMs that place these directories on different filesystems.
        let preserve_result = if remove_intermediate {
            match tokio::fs::rename(&copied_path, &destination).await {
                Ok(()) => Ok(()),
                Err(_) => match tokio::fs::copy(&copied_path, &destination).await {
                    Ok(_) => {
                        let _ = tokio::fs::remove_file(&copied_path).await;
                        Ok(())
                    }
                    Err(error) => Err(error),
                },
            }
        } else {
            tokio::fs::copy(&copied_path, &destination)
                .await
                .map(|_| ())
        };
        if let Err(error) = preserve_result {
            if remove_intermediate {
                let _ = tokio::fs::remove_file(&copied_path).await;
            }
            let _ = tokio::fs::remove_dir_all(&destination_directory).await;
            return Err(format!(
                "Unable to preserve the Android upload for recovery: {error}"
            ));
        }
        let staged_size = tokio::fs::metadata(&destination)
            .await
            .map(|metadata| metadata.len())
            .unwrap_or(0);
        if staged_size == 0 {
            let _ = tokio::fs::remove_dir_all(&destination_directory).await;
            return Err("Android upload staging produced an empty file".to_string());
        }
        Ok(destination.to_string_lossy().into_owned())
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (path, app_handle);
        Err("Android upload staging is unavailable on this platform".to_string())
    }
}

#[tauri::command]
pub async fn cmd_delete_android_staged_upload(
    path: String,
    app_handle: tauri::AppHandle,
) -> Result<(), String> {
    #[cfg(target_os = "android")]
    {
        use tauri::Manager;

        let staging_root = app_handle
            .path()
            .app_data_dir()
            .map_err(|error| format!("Unable to locate Android app storage: {error}"))?
            .join("android-transfer-staging");
        let target = std::path::PathBuf::from(path);
        if tokio::fs::metadata(&target).await.is_err() {
            return Ok(());
        }
        let canonical_root = tokio::fs::canonicalize(&staging_root)
            .await
            .map_err(|error| format!("Unable to validate Android upload storage: {error}"))?;
        let canonical_target = tokio::fs::canonicalize(&target)
            .await
            .map_err(|error| format!("Unable to validate staged Android upload: {error}"))?;
        if !canonical_target.starts_with(&canonical_root) {
            return Err("Refusing to remove a file outside Android upload staging".to_string());
        }
        tokio::fs::remove_file(&canonical_target)
            .await
            .map_err(|error| format!("Unable to remove staged Android upload: {error}"))?;
        if let Some(parent) = canonical_target.parent() {
            if parent.parent() == Some(canonical_root.as_path()) {
                let _ = tokio::fs::remove_dir(parent).await;
            }
        }
        Ok(())
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (path, app_handle);
        Err("Android upload staging is unavailable on this platform".to_string())
    }
}

#[derive(Clone, serde::Serialize)]
struct ProgressPayload {
    id: String,
    percent: u8,
    uploaded_bytes: u64,
    total_bytes: u64,
    speed_bytes_per_sec: u64,
}

/// How one attempt to send a file's bytes ended.
enum SentParts {
    Done {
        file: grammers_client::types::media::Uploaded,
        /// Some of the parts were sent by an earlier attempt.
        resumed: bool,
    },
    /// Recorded progress was unusable and has been discarded; start over.
    Restart,
    Cancelled,
}

#[cfg(target_os = "android")]
pub(super) fn publish_verified_android_download(
    cache_path: &str,
    file_name: &str,
    mime_type: &str,
) -> Result<(), String> {
    let ctx = ndk_context::android_context();
    let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) }
        .map_err(|error| format!("Failed to access Android VM: {}", error))?;
    let mut env = vm
        .attach_current_thread()
        .map_err(|error| format!("Failed to attach Android thread: {}", error))?;
    let main_class = crate::jni_cache::get_main_activity_jclass()
        .ok_or_else(|| "Android activity is unavailable".to_string())?;
    let j_cache_path = env
        .new_string(cache_path)
        .map_err(|error| error.to_string())?;
    let j_file_name = env
        .new_string(file_name)
        .map_err(|error| error.to_string())?;
    let j_mime_type = env
        .new_string(mime_type)
        .map_err(|error| error.to_string())?;
    let result = env.call_static_method(
        &main_class,
        "saveFileToPublicDownloads",
        "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)Z",
        &[
            jni::objects::JValue::from(&j_cache_path),
            jni::objects::JValue::from(&j_file_name),
            jni::objects::JValue::from(&j_mime_type),
        ],
    );
    match result {
        Ok(value) => {
            if value.z().unwrap_or(false) {
                Ok(())
            } else {
                Err("Android MediaStore rejected the verified file".to_string())
            }
        }
        Err(error) => {
            if env.exception_check().unwrap_or(false) {
                let _ = env.exception_describe();
                let _ = env.exception_clear();
            }
            Err(format!("Failed to publish verified file: {}", error))
        }
    }
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn video_filename_caption_text(filename: &str, enabled: Option<bool>) -> String {
    if !enabled.unwrap_or(true) {
        return String::new();
    }
    let mut units = 0;
    filename
        .chars()
        .take_while(|character| {
            units += character.len_utf16();
            units <= 1024
        })
        .collect()
}

#[cfg_attr(not(target_os = "android"), allow(unused_mut))]
fn stage_local_source(
    mut path: String,
    _kind: SourceKind,
) -> Result<(String, Option<String>), String> {
    let mut temp_cache_path: Option<String> = None;

    // Strict JNI Interception Guard for Android URI Schemes
    #[cfg(target_os = "android")]
    {
        if matches!(_kind, SourceKind::Folder) {
            return Ok((clean_android_path(&path), None));
        }
        if path.contains("content://") || path.contains("msf:") || path.contains("msf%") {
            match copy_to_android_cache(&path) {
                Ok(cached_path) => {
                    log::info!(
                        "JNI STRICT GUARD: Intercepted raw URI. Overwriting path: {} -> {}",
                        path,
                        cached_path
                    );
                    temp_cache_path = Some(cached_path.clone());
                    path = cached_path;
                }
                Err(err) => {
                    return Err(format!(
                        "JNI STRICT GUARD FAILURE: Failed to copy raw URI {} to android cache: {}",
                        path, err
                    ));
                }
            }
        }
    }
    Ok((path, temp_cache_path))
}

async fn capture_transfer_account(
    app: &tauri::AppHandle,
    transfer_id: &str,
    expected: Option<&str>,
) -> Result<crate::workspace::AccountGuard, String> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let account = crate::transfer_engine::capture_job_account(app, transfer_id).await?;
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let account = {
        let _ = transfer_id;
        file_mutation_account(app, expected)?
    };
    if expected.is_some_and(|owner| owner != account.owner.to_string()) {
        return Err("ACCOUNT_CHANGED: The transfer belongs to a different account".into());
    }
    account.validate()?;
    Ok(account)
}

fn download_target(
    app_handle: &tauri::AppHandle,
    save_path: String,
) -> Result<(String, Option<String>), String> {
    let _ = app_handle;
    #[cfg(target_os = "android")]
    let (actual_save_path, android_file_name) = {
        use tauri::Manager;
        let cache_dir = app_handle
            .path()
            .app_cache_dir()
            .map_err(|e| format!("Failed to get cache dir: {}", e))?;
        if !cache_dir.exists() {
            let _ = std::fs::create_dir_all(&cache_dir);
        }
        // Android: save_path may be a content:// URI. Try to extract a clean filename.
        let raw = std::path::Path::new(&save_path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("download.bin");
        // URL-decode in case the path came from a content:// URI (e.g. primary%2Fmyfile.pdf)
        let decoded = url_decode(raw).trim_end_matches('/').to_string();
        // If the decoded value still looks like a URI path, take only the last segment
        let clean_name = std::path::Path::new(&decoded)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&decoded)
            .to_string();
        let file_name = if clean_name.is_empty() {
            "download.bin".to_string()
        } else {
            clean_name
        };
        let cache_path = cache_dir
            .join(format!("{}.download", uuid::Uuid::new_v4()))
            .to_string_lossy()
            .to_string();
        log::info!(
            "Android download: save_path='{}', extracted filename='{}', cache='{}'",
            save_path,
            file_name,
            cache_path
        );
        (cache_path, file_name)
    };

    #[cfg(not(target_os = "android"))]
    let actual_save_path = save_path.clone();
    #[cfg(target_os = "android")]
    let encrypted_android_file_name = Some(android_file_name.clone());
    #[cfg(not(target_os = "android"))]
    let encrypted_android_file_name: Option<String> = None;
    Ok((actual_save_path, encrypted_android_file_name))
}

pub(super) async fn publish_cached_download(
    transfer_account: &crate::workspace::AccountGuard,
    actual_save_path: String,
    name: Option<String>,
    app_handle: &tauri::AppHandle,
    tid: String,
    downloaded: u64,
    total_size: u64,
) -> Result<(), String> {
    let android_file_name = name.unwrap_or_default();
    let _ = (transfer_account, &actual_save_path, &android_file_name);
    // Emit completion
    if !tid.is_empty() {
        let _ = app_handle.emit(
            "download-progress",
            ProgressPayload {
                id: tid,
                percent: 100,
                uploaded_bytes: downloaded,
                total_bytes: total_size,
                speed_bytes_per_sec: 0,
            },
        );
    }

    #[cfg(target_os = "android")]
    {
        transfer_account.validate()?;
        // Copy from actual_save_path to public downloads via MediaStore JNI!
        // Use the already-decoded filename from the cache path computation above
        let file_name = &android_file_name;

        let lower_ext = std::path::Path::new(file_name)
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or("")
            .to_lowercase();

        let mime_type = match lower_ext.as_str() {
            "jpg" | "jpeg" => "image/jpeg",
            "png" => "image/png",
            "pdf" => "application/pdf",
            "mp4" => "video/mp4",
            "mp3" => "audio/mpeg",
            "txt" => "text/plain",
            "zip" => "application/zip",
            "bin" => "application/octet-stream",
            _ => "application/octet-stream",
        };

        log::info!(
            "JNI: Copying {} from cache {} to public downloads",
            file_name,
            actual_save_path
        );

        let jni_success = {
            let mut success = false;
            let ctx = ndk_context::android_context();
            if let Ok(vm) = unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) } {
                if let Ok(mut env) = vm.attach_current_thread() {
                    if let Some(main_class) = crate::jni_cache::get_main_activity_jclass() {
                        if let Ok(j_cache_path) = env.new_string(&actual_save_path) {
                            if let Ok(j_file_name) = env.new_string(file_name) {
                                if let Ok(j_mime_type) = env.new_string(mime_type) {
                                    let call_res = env.call_static_method(
                                        &main_class,
                                        "saveFileToPublicDownloads",
                                        "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)Z",
                                        &[
                                            jni::objects::JValue::from(&j_cache_path),
                                            jni::objects::JValue::from(&j_file_name),
                                            jni::objects::JValue::from(&j_mime_type),
                                        ],
                                    );

                                    match call_res {
                                        Ok(val) => {
                                            if let Ok(b) = val.z() {
                                                success = b;
                                            }
                                        }
                                        Err(e) => {
                                            log::error!(
                                                "JNI: saveFileToPublicDownloads call failed: {}",
                                                e
                                            );
                                            if env.exception_check().unwrap_or(false) {
                                                let _ = env.exception_describe();
                                                let _ = env.exception_clear();
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    } else {
                        log::error!("JNI: MainActivity class reference was NOT cached globally!");
                    }
                }
            }
            success
        };

        if !jni_success {
            // Keep the cache file as a fallback so the user's data is not lost
            log::error!(
                "JNI: Failed to copy to public downloads. Cache file preserved at: {}",
                actual_save_path
            );
            return Err("Failed to save downloaded file to public downloads folder".to_string());
        }

        // Only clean up the cache copy AFTER confirming JNI succeeded
        let _ = tokio::fs::remove_file(&actual_save_path).await;
        log::info!(
            "JNI: Successfully copied to public downloads and cleaned up cache: {}",
            actual_save_path
        );
    }
    Ok(())
}

async fn publish_cached_verified_download(
    transfer_account: &crate::workspace::AccountGuard,
    save_path: &str,
    _android_file_name: Option<String>,
    decoded_metadata: Option<&DecodedProtectedFileMetadata>,
    protected_mime: &str,
) -> Result<(), String> {
    let _ = (transfer_account, save_path);
    let _ = (decoded_metadata, protected_mime);
    #[cfg(target_os = "android")]
    if let Some(file_name) = _android_file_name.as_deref() {
        transfer_account.validate()?;
        let publish_name = decoded_metadata
            .as_ref()
            .map(|metadata| metadata.original_name.as_str())
            .unwrap_or(file_name);
        publish_verified_android_download(&save_path, publish_name, protected_mime).map_err(
            |error| {
                format!(
                    "{}; verified cache copy was preserved at {}",
                    error, save_path
                )
            },
        )?;
        tokio::fs::remove_file(&save_path).await.map_err(|error| {
            format!(
                "Published file but failed to clear verified cache copy: {}",
                error
            )
        })?;
    }
    Ok(())
}
