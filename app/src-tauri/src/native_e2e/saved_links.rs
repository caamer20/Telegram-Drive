//! Substitute only the Telegram request in the desktop Saved Messages journey.
use super::{error, raw_inventory_row, text};
use grammers_tl_types::{enums, functions::messages::Search, types};
use serde_json::Value;
use std::sync::Mutex;
use tauri::{AppHandle, Manager};

#[derive(Default)]
pub(crate) struct SearchFixture(Mutex<Value>);

pub(super) async fn run(app: AppHandle, request: Value) -> Result<Value, String> {
    let owner = text(&request, "ownerId")?.to_owned();
    let before = request["beforeId"].as_i64().map(|v| v as i32);
    app.manage(SearchFixture::default());
    *app.state::<SearchFixture>().0.lock().map_err(error)? = request;
    let result = crate::commands::saved_links::cmd_list_saved_links(app, owner, before).await?;
    serde_json::to_value(result).map_err(error)
}

impl SearchFixture {
    pub(crate) fn search(&self, request: &Search) -> Result<enums::messages::Messages, String> {
        if !matches!(request.peer, enums::InputPeer::PeerSelf)
            || !matches!(
                request.filter,
                enums::MessagesFilter::InputMessagesFilterUrl
            )
            || request.limit != 31
            || request.from_id.is_some()
            || !request.q.is_empty()
        {
            return Err("Expected bounded Saved Messages URL search".into());
        }
        let input = self.0.lock().map_err(error)?;
        if let Some(name) = input["error"].as_str() {
            return Err(crate::commands::utils::map_error(super::flood_wait::rpc(
                name,
            )));
        }
        let rows = input["rows"]
            .as_array()
            .ok_or("Expected synthetic Telegram history")?;
        let messages = rows
            .iter()
            .filter(|v| {
                request.offset_id == 0
                    || v["id"].as_i64().unwrap_or_default() < i64::from(request.offset_id)
            })
            .take(request.limit as usize)
            .map(telegram_message)
            .collect::<Result<Vec<_>, _>>()?;
        if input["retire"] == true {
            crate::workspace::suspend();
        }
        if let Some(count) = input["sliceCount"].as_i64() {
            return Ok(types::messages::MessagesSlice {
                inexact: false,
                count: count as i32,
                next_rate: None,
                offset_id_offset: None,
                search_flood: None,
                messages,
                topics: vec![],
                users: vec![],
                chats: vec![],
            }
            .into());
        }
        Ok(types::messages::Messages {
            messages,
            topics: vec![],
            users: vec![],
            chats: vec![],
        }
        .into())
    }
}

fn thumbnail() -> enums::Photo {
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut bytes)
        .encode(&[32, 80, 255], 1, 1, image::ExtendedColorType::Rgb8)
        .expect("fixture JPEG");
    types::Photo {
        has_stickers: false,
        id: 44,
        access_hash: 1,
        file_reference: vec![],
        date: 1,
        sizes: vec![types::PhotoCachedSize {
            r#type: "s".into(),
            w: 1,
            h: 1,
            bytes,
        }
        .into()],
        video_sizes: None,
        dc_id: 1,
    }
    .into()
}

pub(super) fn telegram_message(row: &Value) -> Result<enums::Message, String> {
    let enums::Message::Message(mut message) = raw_inventory_row(row).0 else {
        return Err("Expected fixture message".into());
    };
    message.peer_id = types::PeerUser {
        user_id: row["peer"].as_i64().unwrap_or(101),
    }
    .into();
    message.noforwards = row["noforwards"] == true;
    if row["restricted"] == true {
        message.restriction_reason = Some(vec![types::RestrictionReason {
            platform: "all".into(),
            reason: "test".into(),
            text: "Unavailable".into(),
        }
        .into()]);
    }
    if row["forwarded"] == true {
        message.fwd_from = Some(
            types::MessageFwdHeader {
                imported: false,
                saved_out: false,
                from_id: None,
                from_name: Some("SENTINEL".into()),
                date: 1,
                channel_post: None,
                post_author: None,
                saved_from_peer: None,
                saved_from_msg_id: None,
                saved_from_id: None,
                saved_from_name: None,
                saved_date: None,
                psa_type: None,
            }
            .into(),
        );
    }
    let page = if let Some(url) = row["preview"].as_str() {
        Some(
            types::WebPage {
                has_large_media: false,
                video_cover_photo: false,
                id: 123,
                url: url.into(),
                display_url: "SENTINEL".into(),
                hash: 1,
                r#type: Some("article".into()),
                site_name: None,
                title: row["title"].as_str().map(str::to_owned),
                description: Some("SENTINEL".into()),
                photo: (row["thumbnail"] == true).then(thumbnail),
                embed_url: Some("https://SENTINEL.example/embed".into()),
                embed_type: None,
                embed_width: None,
                embed_height: None,
                duration: None,
                author: None,
                document: None,
                cached_page: None,
                attributes: None,
            }
            .into(),
        )
    } else {
        row["pending"].as_str().map(|url| {
            types::WebPagePending {
                id: 123,
                url: Some(url.into()),
                date: 1,
            }
            .into()
        })
    };
    if let Some(webpage) = page {
        message.media = Some(
            types::MessageMediaWebPage {
                force_large_media: false,
                force_small_media: false,
                manual: true,
                safe: false,
                webpage,
            }
            .into(),
        );
    } else if row["photo"] == true {
        message.media = Some(
            types::MessageMediaPhoto {
                spoiler: false,
                photo: Some(thumbnail()),
                ttl_seconds: None,
            }
            .into(),
        );
    } else if row["name"].is_null() {
        message.media = None;
    }
    message.entities = row["entities"].as_array().map(|entities| {
        entities
            .iter()
            .map(|entity| {
                let offset = entity["offset"].as_i64().unwrap_or_default() as i32;
                let length = entity["length"].as_i64().unwrap_or_default() as i32;
                if entity["spoiler"] == true {
                    return types::MessageEntitySpoiler { offset, length }.into();
                }
                match entity["url"].as_str() {
                    Some(url) => types::MessageEntityTextUrl {
                        offset,
                        length,
                        url: url.into(),
                    }
                    .into(),
                    None => types::MessageEntityUrl { offset, length }.into(),
                }
            })
            .collect()
    });
    Ok(message.into())
}
