//! Virtual metadata is derived only from a validated manifest. Callers with
//! no vault session must never learn a protected manifest's logical fields.
use super::{classify, Kind, Scope};
use crate::{crypto::secret::SecretKey, models::FileMetadata, workspace::AccountGuard};
use grammers_client::{
    types::{Media, Message},
    Client,
};

pub(crate) const UNAVAILABLE: &str = "MULTIPART_UNAVAILABLE";

pub(crate) fn require_ordinary(media: &Media, caption: &str) -> Result<(), String> {
    let name = match media {
        Media::Document(d) => d.name(),
        _ => "",
    };
    if classify(name, caption) != Kind::Ordinary {
        return Err(UNAVAILABLE.into());
    }
    Ok(())
}

/// One manifest claim occupies one row, even when locked, invalid or
/// temporarily unreachable. Never fall back to showing the raw document.
pub(crate) async fn metadata(
    account: &AccountGuard,
    client: &Client,
    telegram: &crate::TelegramState,
    folder: Option<i64>,
    message: &Message,
    key: Option<&SecretKey>,
    flags: (bool, bool),
) -> FileMetadata {
    let mut file = FileMetadata {
        document_id: None,
        id: i64::from(message.id()),
        folder_id: folder,
        name: format!("Locked multipart file {}", message.id()),
        size: 0,
        mime_type: Some("application/octet-stream".into()),
        file_ext: None,
        created_at: message.date().to_string(),
        icon_type: "file".into(),
        encryption_state: "encrypted_locked".into(),
        is_favorite: flags.0,
        is_pinned: flags.1,
        is_multipart: true,
        part_count: None,
    };
    let Ok(peer) = message.peer() else {
        return file;
    };
    let Some(Media::Document(document)) = message.media() else {
        return file;
    };
    if key.is_none() && document.name().to_ascii_lowercase().ends_with(".tdenc") {
        return file;
    }
    let scope = Scope {
        account,
        telegram,
        lookup: crate::commands::flood::Operation::Download,
        client,
        peer,
        folder,
    };
    match scope.manifest(message, key, None).await {
        Ok(manifest) => {
            file.file_ext = std::path::Path::new(&manifest.original_name)
                .extension()
                .and_then(|ext| ext.to_str())
                .map(str::to_owned);
            file.name = manifest.original_name;
            file.size = manifest.total_plaintext_size;
            file.mime_type = Some(manifest.mime_type);
            file.encryption_state = if manifest.encrypted {
                "encrypted_unlocked"
            } else {
                "plain"
            }
            .into();
            file.part_count = Some(manifest.parts.len());
        }
        Err(error)
            if error == crate::commands::flood::DEFERRED
                || error.starts_with("PERSISTENCE_ERROR") =>
        {
            file.encryption_state = "encrypted_verifying".into();
        }
        Err(_) => {}
    }
    file
}
