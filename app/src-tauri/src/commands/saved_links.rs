//! Read-only, paginated Saved Messages links. Page previews are not files:
//! never publish these rows to the file inventory, media cache or search index.
use super::{flood::Operation, utils::map_error, TelegramState};
use crate::workspace::{envelope_cache::suspected_envelope, AccountGuard};
use base64::{engine::general_purpose::STANDARD, Engine};
use grammers_client::types::{Downloadable, Photo};
use grammers_tl_types::{
    enums::{self, messages::Messages, MessageEntity, MessageMedia, WebPage},
    functions::messages::Search,
    types,
};
use serde::Serialize;
use std::{collections::HashSet, io::Cursor, time::Duration};
use tauri::{AppHandle, Manager};

const PAGE_SIZE: usize = 30;
const OFFLINE: &str = "SAVED_LINKS_OFFLINE";
const UNAVAILABLE: &str = "SAVED_LINKS_UNAVAILABLE";
const INVALID_CURSOR: &str = "SAVED_LINKS_INVALID_CURSOR";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SavedLinksPage {
    items: Vec<SavedLink>,
    next_before_id: Option<i32>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SavedLink {
    message_id: i32,
    created_at: i32,
    url: String,
    title: Option<String>,
    thumbnail: Option<String>,
    source: &'static str,
}

#[tauri::command]
pub(crate) async fn cmd_list_saved_links(
    app: AppHandle,
    owner_id: String,
    before_id: Option<i32>,
) -> Result<SavedLinksPage, String> {
    let root = app.path().app_data_dir().map_err(|_| UNAVAILABLE)?;
    let account = AccountGuard::open(&root, Some(&owner_id))?;
    // Avoid embedding Telegram request state in the shared WebView dispatcher.
    Box::pin(list(&app, &account, before_id)).await
}

async fn list(
    app: &AppHandle,
    account: &AccountGuard,
    before_id: Option<i32>,
) -> Result<SavedLinksPage, String> {
    if before_id.is_some_and(|id| id <= 0) {
        return Err(INVALID_CURSOR.into());
    }
    let state = app.state::<TelegramState>();
    state
        .wait_for_operation(account, Operation::General, "", false)
        .await?;
    // Ask Telegram for exactly one page plus a lookahead. PeerSelf cannot be
    // redirected to a channel, other account or global search by UI arguments.
    let request = Search {
        peer: enums::InputPeer::PeerSelf,
        q: String::new(),
        from_id: None,
        saved_peer_id: None,
        saved_reaction: None,
        top_msg_id: None,
        filter: enums::MessagesFilter::InputMessagesFilterUrl,
        min_date: 0,
        max_date: 0,
        offset_id: before_id.unwrap_or_default(),
        add_offset: 0,
        limit: (PAGE_SIZE + 1) as i32,
        max_id: 0,
        min_id: 0,
        hash: 0,
    };
    let reply = tokio::select! {
        _ = account.replaced() => return Err("ACCOUNT_CHANGED: Reopen Saved Messages".into()),
        response = tokio::time::timeout(Duration::from_secs(30), request_page(app, account, request)) => {
            response.map_err(|_| OFFLINE)?
        }
    };
    account.validate()?;
    let result = state
        .finish_operation(account, Operation::General, reply)
        .await
        .map_err(|error| {
            if error == super::flood::DEFERRED || error == OFFLINE || error.starts_with("ACCOUNT_")
            {
                error
            } else {
                UNAVAILABLE.into()
            }
        })?;
    let mut items = Vec::new();
    let mut previous = before_id;
    let (rows, partial) = match result {
        Messages::Messages(page) => (page.messages, false),
        Messages::Slice(page) => {
            // Telegram can return fewer than the requested number even when
            // the search has more matches. Do not abandon a shortened slice.
            let consumed =
                page.offset_id_offset.unwrap_or_default().max(0) as usize + page.messages.len();
            let more = page.inexact || consumed < page.count.max(0) as usize;
            (page.messages, more)
        }
        Messages::ChannelMessages(_) | Messages::NotModified(_) => return Err(UNAVAILABLE.into()),
    };
    let more = rows.len() > PAGE_SIZE || (partial && rows.last().is_some_and(|last| last.id() > 1));
    for row in rows.into_iter().take(PAGE_SIZE) {
        let id = row.id();
        if id <= 0 || previous.is_some_and(|prior| id >= prior) {
            return Err(INVALID_CURSOR.into());
        }
        // Advance over all examined messages, including unsupported entities.
        previous = Some(id);
        if let enums::Message::Message(message) = row {
            if matches!(&message.peer_id, enums::Peer::User(peer) if peer.user_id == account.owner)
            {
                append_message(&message, &mut items);
            }
        }
    }
    account.validate()?;
    Ok(SavedLinksPage {
        items,
        next_before_id: if more { previous } else { None },
    })
}

async fn request_page(
    app: &AppHandle,
    account: &AccountGuard,
    request: Search,
) -> Result<Messages, String> {
    #[cfg(feature = "native-e2e")]
    if let Some(remote) = app.try_state::<crate::native_e2e::saved_links::SearchFixture>() {
        return remote.search(&request);
    }
    let state = app.state::<TelegramState>();
    let client = state.client.lock().await.clone().ok_or(OFFLINE)?;
    account.validate_client(&client).await?;
    state
        .wait_for_operation(account, Operation::General, "", false)
        .await?;
    client.invoke(&request).await.map_err(map_error)
}

fn web_address(value: &str, allow_bare: bool) -> Option<String> {
    if value.is_empty()
        || value.len() > 4096
        || value.contains('\\')
        || value.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return None;
    }
    let url = if value.split_once("://").is_some_and(|(scheme, _)| {
        scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http")
    }) {
        reqwest::Url::parse(value).ok()?
    } else if allow_bare {
        // Only a Telegram URL entity may supply a bare domain. Never guess a
        // destination from arbitrary message text or the visible link label.
        let host = value.split(['/', '?', '#']).next()?;
        if !host.contains('.') || host.contains([':', '@']) {
            return None;
        }
        reqwest::Url::parse(&format!("https://{value}")).ok()?
    } else {
        return None;
    };
    if !url.has_host() || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    Some(url.into())
}

fn display_title(value: &str) -> Option<String> {
    let title: String = value
        .trim()
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(200)
        .collect();
    (!title.is_empty()).then_some(title)
}

// Use only Telegram's tiny embedded JPEGs. The grammers Downloadable::to_data
// API expands stripped thumbnails locally and never issues a network request.
fn inline_thumbnail(photo: &enums::Photo) -> Option<String> {
    const MAX_BYTES: usize = 12 * 1024;
    Photo::from_raw(photo.clone())
        .thumbs()
        .into_iter()
        .find_map(|size| {
            if size.size() > MAX_BYTES {
                return None;
            }
            let data = size.to_data()?;
            if !data.starts_with(&[0xff, 0xd8]) || !data.ends_with(&[0xff, 0xd9]) {
                return None;
            }
            let (w, h) =
                image::ImageReader::with_format(Cursor::new(&data), image::ImageFormat::Jpeg)
                    .into_dimensions()
                    .ok()?;
            if !(1..=512).contains(&w) || !(1..=512).contains(&h) {
                return None;
            }
            Some(format!("data:image/jpeg;base64,{}", STANDARD.encode(data)))
        })
}

fn caption_kind(media: &Option<MessageMedia>, caption: &str) -> Option<&'static str> {
    match media {
        None | Some(MessageMedia::Empty | MessageMedia::WebPage(_)) => Some("message"),
        Some(MessageMedia::Photo(p)) if p.ttl_seconds.is_none() && !p.spoiler => Some("caption"),
        Some(MessageMedia::Document(doc)) if doc.ttl_seconds.is_none() && !doc.spoiler => {
            let enums::Document::Document(doc) = doc.document.as_ref()? else {
                return None;
            };
            let name = doc
                .attributes
                .iter()
                .find_map(|attr| match attr {
                    enums::DocumentAttribute::Filename(a) => Some(a.file_name.as_str()),
                    _ => None,
                })
                .unwrap_or_default();
            if suspected_envelope(name, caption)
                || crate::multipart::classify(name, caption) != crate::multipart::Kind::Ordinary
            {
                return None;
            }
            Some("caption")
        }
        _ => None,
    }
}

fn append_message(message: &types::Message, items: &mut Vec<SavedLink>) {
    // A manually chosen preview can reveal a concealed URL even when its
    // label lies outside the spoiler range. Links has no reveal interaction.
    if message.noforwards
        || message.ttl_period.is_some()
        || message
            .restriction_reason
            .as_ref()
            .is_some_and(|reasons| !reasons.is_empty())
        || message.entities.as_ref().is_some_and(|entities| {
            entities
                .iter()
                .any(|entity| matches!(entity, MessageEntity::Spoiler(_)))
        })
    {
        return;
    }
    let Some(source) = caption_kind(&message.media, &message.message) else {
        return;
    };
    let mut seen = HashSet::new();
    let mut push =
        |address: &str, title: Option<&str>, photo: Option<&enums::Photo>, source, bare| {
            let Some(url) = web_address(address, bare) else {
                return;
            };
            if seen.insert(url.clone()) {
                items.push(SavedLink {
                    message_id: message.id,
                    created_at: message.date,
                    url,
                    title: title.and_then(display_title),
                    thumbnail: photo.and_then(inline_thumbnail),
                    source,
                });
            }
        };
    // The preview URL may be manually chosen. Prefer its metadata when the
    // same destination also occurs in text, but keep every distinct target.
    if let Some(MessageMedia::WebPage(media)) = &message.media {
        match &media.webpage {
            WebPage::Page(page) => push(
                &page.url,
                page.title.as_deref(),
                page.photo.as_ref(),
                "preview",
                false,
            ),
            WebPage::Pending(page) => {
                if let Some(url) = &page.url {
                    push(url, None, None, "preview", false)
                }
            }
            WebPage::Empty(page) => {
                if let Some(url) = &page.url {
                    push(url, None, None, "preview", false)
                }
            }
            WebPage::NotModified(_) => (),
        }
    }
    let Some(entities) = &message.entities else {
        return;
    };
    let utf16: Vec<u16> = message.message.encode_utf16().collect();
    for entity in entities {
        let (start, len, target) = match entity {
            MessageEntity::Url(e) => (e.offset, e.length, None),
            MessageEntity::TextUrl(e) => (e.offset, e.length, Some(e.url.as_str())),
            _ => continue,
        };
        if start < 0 || len <= 0 {
            continue;
        }
        let Some(range) = utf16.get(start as usize..start as usize + len as usize) else {
            continue;
        };
        // Reject invalid ranges, including a boundary that splits a surrogate pair.
        let Ok(text) = String::from_utf16(range) else {
            continue;
        };
        if let Some(url) = target {
            push(url, Some(&text), None, source, false);
        } else {
            push(&text, None, None, source, true);
        }
    }
}
