//! Stable MTProto identities belong to logical queued uploads, not attempts.
use grammers_client::{
    types::{media::Uploaded, Attribute, Peer},
    Client, InputMessage,
};
use grammers_session::types::{PeerId, PeerRef};
use grammers_tl_types as tl;
use std::{
    cell::{Cell, RefCell},
    future::Future,
    num::NonZeroI64,
    path::Path,
};

/// Identity supplied by the publication response, before any later lookup.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PublicationProof {
    pub message_id: i32,
    pub document_id: i64,
    pub stored_size: u64,
}

impl PublicationProof {
    pub(crate) fn identity(&self) -> Option<String> {
        (self.message_id > 0 && self.document_id != 0)
            .then(|| format!("receipt:{}:{}", self.document_id, self.stored_size))
    }
}

tokio::task_local! {
    static PUBLICATION_PROOF: RefCell<Option<PublicationProof>>;
}

pub(crate) async fn capture_proof<F: Future>(work: F) -> (F::Output, Option<PublicationProof>) {
    PUBLICATION_PROOF
        .scope(RefCell::new(None), async {
            let result = work.await;
            let proof = PUBLICATION_PROOF.with(|slot| slot.borrow_mut().take());
            (result, proof)
        })
        .await
}

fn capture_media(message_id: i32, media: Option<&tl::enums::MessageMedia>) {
    let Some(tl::enums::MessageMedia::Document(media)) = media else {
        return;
    };
    let Some(tl::enums::Document::Document(document)) = media.document.as_ref() else {
        return;
    };
    let Ok(stored_size) = u64::try_from(document.size) else {
        return;
    };
    let proof = PublicationProof {
        message_id,
        document_id: document.id,
        stored_size,
    };
    if proof.identity().is_some() {
        let _ = PUBLICATION_PROOF.try_with(|slot| *slot.borrow_mut() = Some(proof));
    }
}

/// The queued transport returns only the message identity from the receipt.
#[cfg(desktop)]
pub(crate) struct MessageId(pub(crate) i32);

#[cfg(desktop)]
impl MessageId {
    pub(crate) fn id(self) -> i32 {
        self.0
    }
}

#[cfg(desktop)]
mod forwarding;
#[cfg(desktop)]
pub(crate) use forwarding::{
    allow_data_upload, allow_dedup, copy_intent, dedup_result, forward, track_copy, CopyIntent,
};

/// Receipt recovery must not depend on a still-readable local source.
pub(crate) async fn source_size(path: &str) -> Result<u64, String> {
    #[cfg(desktop)]
    if let Some(intent) = copy_intent() {
        return Ok(intent.size);
    }
    tokio::fs::metadata(path)
        .await
        .map(|entry| entry.len())
        .map_err(|error| error.to_string())
}

struct Attempt {
    owner: i64,
    id: NonZeroI64,
    reclaimed: bool,
    submitted: Cell<bool>,
    accounting_reservations: Cell<u32>,
}

tokio::task_local! {
    static ATTEMPT: Attempt;
}

#[cfg(desktop)]
pub(crate) async fn with_upload_id<F: Future>(
    owner: i64,
    id: NonZeroI64,
    replay: bool,
    work: F,
) -> F::Output {
    ATTEMPT
        .scope(
            Attempt {
                owner,
                id,
                reclaimed: replay,
                submitted: Cell::new(false),
                accounting_reservations: Cell::new(0),
            },
            work,
        )
        .await
}

pub(crate) fn replaying() -> bool {
    ATTEMPT
        .try_with(|attempt| attempt.reclaimed)
        .unwrap_or(false)
}

pub(crate) fn queued() -> bool {
    ATTEMPT.try_with(|_| ()).is_ok()
}

/// Give each upload reservation in a queued publication a stable identity.
/// Retries repeat the same reservation order under the same publication ID.
pub(crate) fn next_accounting_key() -> Option<String> {
    ATTEMPT
        .try_with(|attempt| {
            let index = attempt.accounting_reservations.get();
            attempt.accounting_reservations.set(index.saturating_add(1));
            format!("{}:{}:{index}", attempt.owner, attempt.id)
        })
        .ok()
}

/// Match Grammers' file and media-document constructors, preserving the file
/// name, content type, caption and optional video attributes on every attempt.
pub(crate) fn document(
    file: Uploaded,
    video: Option<(&str, Attribute)>,
) -> tl::types::InputMediaUploadedDocument {
    let name = match &file.raw {
        tl::enums::InputFile::File(value) => value.name.clone(),
        tl::enums::InputFile::Big(value) => value.name.clone(),
        tl::enums::InputFile::StoryDocument(_) => String::new(),
    };
    let force_file = video.is_none();
    let mut attributes = vec![Attribute::FileName(name.clone()).into()];
    let mime_type = match video {
        Some((mime, attribute)) => {
            attributes.push(attribute.into());
            mime.to_owned()
        }
        None => {
            let ext = Path::new(&name)
                .extension()
                .and_then(|v| v.to_str())
                .unwrap_or("");
            actix_files::file_extension_to_mime(ext)
                .essence_str()
                .to_owned()
        }
    };
    tl::types::InputMediaUploadedDocument {
        nosound_video: false,
        force_file,
        spoiler: false,
        file: file.raw,
        thumb: None,
        mime_type,
        attributes,
        stickers: None,
        ttl_seconds: None,
        video_cover: None,
        video_timestamp: None,
    }
}

pub(crate) async fn send(
    client: &Client,
    peer: &Peer,
    media: tl::types::InputMediaUploadedDocument,
    caption: String,
) -> Result<i32, String> {
    #[cfg(feature = "native-e2e")]
    if let Some(result) = crate::native_e2e::flood_wait::send(&media, &caption)
        .or_else(|| crate::native_e2e::upload_dedup::publish(&media, &caption))
    {
        return result;
    }
    let Ok(id) = ATTEMPT.try_with(|attempt| attempt.id.get()) else {
        return client
            .send_message(peer, InputMessage::new().text(caption).media(media))
            .await
            .map(|sent| {
                if let Some(grammers_client::types::Media::Document(document)) = sent.media() {
                    let proof = PublicationProof {
                        message_id: sent.id(),
                        document_id: document.id(),
                        stored_size: document.size() as u64,
                    };
                    let _ = PUBLICATION_PROOF.try_with(|slot| *slot.borrow_mut() = Some(proof));
                }
                sent.id()
            })
            .map_err(crate::commands::utils::map_error);
    };
    #[cfg(desktop)]
    if let Some(final_id) = crate::scheduled_publication::reconcile_known(client, peer.id()).await?
    {
        return Ok(final_id);
    }
    publish_with(
        id,
        PeerRef::from(peer).into(),
        media.into(),
        caption,
        |request| async move {
            client
                .invoke(&request)
                .await
                .map_err(crate::commands::utils::map_error)
        },
    )
    .await
}

pub(crate) async fn publish_with<F, Fut>(
    random_id: i64,
    peer: tl::enums::InputPeer,
    media: tl::enums::InputMedia,
    caption: String,
    invoke: F,
) -> Result<i32, String>
where
    F: FnOnce(tl::functions::messages::SendMedia) -> Fut,
    Fut: Future<Output = Result<tl::enums::Updates, String>>,
{
    if random_id == 0 || matches!(peer, tl::enums::InputPeer::Empty) {
        return Err("Upload publication requires a message token and destination.".into());
    }
    let destination = PeerRef::from(&peer).id;
    // If the initial reply was lost before recording the server's scheduled
    // video ID, a mapping alone cannot tell the scheduled and channel sequences apart.
    let playable_video = match &media {
        tl::enums::InputMedia::UploadedDocument(document) if !document.force_file => document
            .attributes
            .iter()
            .any(|attribute| matches!(attribute, tl::enums::DocumentAttribute::Video(_))),
        _ => false,
    };
    #[cfg(desktop)]
    let repeated_video = playable_video
        && crate::scheduled_publication::strict()
        && ATTEMPT
            .try_with(|attempt| attempt.submitted.replace(true) || attempt.reclaimed)
            .unwrap_or(false);
    let request = tl::functions::messages::SendMedia {
        silent: false,
        background: false,
        clear_draft: false,
        noforwards: false,
        update_stickersets_order: false,
        invert_media: false,
        allow_paid_floodskip: false,
        peer,
        reply_to: None,
        media,
        message: caption,
        random_id,
        reply_markup: None,
        entities: None,
        schedule_date: None,
        schedule_repeat_period: None,
        send_as: None,
        quick_reply_shortcut: None,
        effect: None,
        allow_paid_stars: None,
        suggested_post: None,
    };
    let response = invoke(request).await.map_err(|error| {
        if error.contains("RANDOM_ID_DUPLICATE") {
            "Telegram is still confirming this upload. Retry the same transfer.".to_owned()
        } else {
            error
        }
    })?;
    // A short sent-message is the direct RPC acknowledgement. For bundles use
    // the exact random-ID mapping: unrelated updates can arrive in the same result.
    let updates = match response {
        tl::enums::Updates::UpdateShortSentMessage(reply) if reply.id > 0 => {
            capture_media(reply.id, reply.media.as_ref());
            return Ok(reply.id);
        }
        tl::enums::Updates::Updates(reply) => reply.updates,
        tl::enums::Updates::Combined(reply) => reply.updates,
        tl::enums::Updates::UpdateShort(reply) => vec![reply.update],
        _ => Vec::new(),
    };
    let id = receipt_id(&updates, random_id)?;
    let scheduled = updates.iter().any(|u| match u {
        tl::enums::Update::NewScheduledMessage(update) => match &update.message {
            tl::enums::Message::Message(message) => {
                message.id == id && PeerId::from(&message.peer_id) == destination
            }
            _ => false,
        },
        _ => false,
    });
    if scheduled {
        for update in &updates {
            if let tl::enums::Update::DeleteScheduledMessages(delivery) = update {
                if let Some(final_id) =
                    crate::scheduled_publication::delivery_id(delivery, destination, id)
                {
                    return Ok(final_id);
                }
            }
        }
        // Only playable video has a deferred-publication protocol. In
        // particular, an encrypted file must never index a scheduled ID.
        if !playable_video {
            return Err(
                "Telegram returned a scheduled receipt for a file upload. Retry the same transfer."
                    .into(),
            );
        }
        #[cfg(desktop)]
        if crate::scheduled_publication::strict() {
            // Keep the rare delivery lookup out of every ordinary send future.
            return Box::pin(crate::scheduled_publication::wait_for_delivery(
                destination,
                id,
            ))
            .await;
        }
    }
    #[cfg(desktop)]
    if repeated_video && !updates.iter().any(|update| {
        let message = match update {
            tl::enums::Update::NewMessage(update) => &update.message,
            tl::enums::Update::NewChannelMessage(update) => &update.message,
            _ => return false,
        };
        matches!(message, tl::enums::Message::Message(message) if message.id == id && PeerId::from(&message.peer_id) == destination)
    }) {
        return Err("Telegram has not confirmed the final channel post for this video. Retry the same transfer.".into());
    }
    if !scheduled {
        for update in &updates {
            let message = match update {
                tl::enums::Update::NewMessage(update) => &update.message,
                tl::enums::Update::NewChannelMessage(update) => &update.message,
                _ => continue,
            };
            if let tl::enums::Message::Message(message) = message {
                if message.id == id && PeerId::from(&message.peer_id) == destination {
                    capture_media(id, message.media.as_ref());
                }
            }
        }
    }
    Ok(id)
}

fn receipt_id(updates: &[tl::enums::Update], random_id: i64) -> Result<i32, String> {
    let mut receipt = None;
    for update in updates {
        if let tl::enums::Update::MessageId(mapping) = update {
            if mapping.random_id == random_id {
                if mapping.id <= 0 || receipt.is_some_and(|previous| previous != mapping.id) {
                    return Err("Telegram returned an inconsistent upload receipt. Retry the same transfer.".into());
                }
                receipt = Some(mapping.id);
            }
        }
    }
    receipt.ok_or_else(|| {
        "Telegram did not confirm this upload's message ID. Retry the same transfer.".into()
    })
}
