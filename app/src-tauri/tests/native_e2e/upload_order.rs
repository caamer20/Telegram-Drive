// A fixture channel receives actual serialized messages.sendMedia requests over loopback.
// The channel's ledger survives the application exiting after a lost acknowledgement.
use super::{retry_upload_fixture, Backend, Fixture};
use grammers_tl_types::{self as tl, Deserializable, Identifiable, Serializable};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::Duration;

fn updates(events: Vec<tl::enums::Update>) -> tl::enums::Updates {
    tl::types::Updates {
        updates: events,
        users: vec![],
        chats: vec![],
        seq: 1,
        date: 1,
    }
    .into()
}

fn delivery_updates(final_id: i32) -> Vec<tl::enums::Update> {
    let delivered = |channel_id, sent_id| {
        tl::types::UpdateDeleteScheduledMessages {
            peer: tl::types::PeerChannel { channel_id }.into(),
            messages: vec![88, 77],
            sent_messages: Some(vec![998, sent_id]),
        }
        .into()
    };
    vec![delivered(202, 999), delivered(91, final_id)]
}

// Encode a minimal Telegram message with both optional-field sets disabled.
fn channel_message(channel_id: i64, id: i32) -> tl::enums::Message {
    let destination: tl::enums::Peer = tl::types::PeerChannel { channel_id }.into();
    let mut wire = tl::types::Message::CONSTRUCTOR_ID.to_le_bytes().to_vec();
    0u32.serialize(&mut wire);
    0u32.serialize(&mut wire);
    id.serialize(&mut wire);
    destination.serialize(&mut wire);
    1i32.serialize(&mut wire);
    String::new().serialize(&mut wire);
    tl::enums::Message::from_bytes(&wire).unwrap()
}

fn scheduled_receipt(random_id: i64, include_delivery: Option<i32>) -> tl::enums::Updates {
    let temporary_id = 77;
    let message = channel_message(91, temporary_id);
    let mut events = vec![
        tl::types::UpdateMessageId {
            random_id,
            id: temporary_id,
        }
        .into(),
        tl::types::UpdateNewScheduledMessage { message }.into(),
    ];
    if let Some(final_id) = include_delivery {
        events.extend(delivery_updates(final_id));
    }
    updates(events)
}

fn channel(listener: TcpListener) -> Vec<(String, i64, i32)> {
    let mut history = Vec::new();
    for attempt in 0..17 {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut bytes = Vec::new();
        (&mut socket).take(4096).read_to_end(&mut bytes).unwrap();
        let mut wire = tl::Cursor::from_slice(&bytes);
        assert_eq!(
            u32::deserialize(&mut wire).unwrap(),
            tl::functions::messages::SendMedia::CONSTRUCTOR_ID
        );
        assert_eq!(u32::deserialize(&mut wire).unwrap(), 0);
        let peer = tl::enums::InputPeer::deserialize(&mut wire).unwrap();
        assert!(matches!(peer, tl::enums::InputPeer::Channel(c) if c.channel_id == 91));
        let tl::enums::InputMedia::UploadedDocument(doc) =
            tl::enums::InputMedia::deserialize(&mut wire).unwrap()
        else {
            panic!("expected an uploaded document");
        };
        assert_eq!(doc.force_file, attempt < 6);
        let tl::enums::InputFile::File(file) = doc.file else {
            panic!("expected a fixture file");
        };
        let name = file.name;
        assert!(doc
            .attributes
            .iter()
            .any(|a| matches!(a, tl::enums::DocumentAttribute::Filename(f) if f.file_name==name)));
        let caption = String::deserialize(&mut wire).unwrap();
        match attempt {
            0..=4 => assert!(caption.is_empty()),
            5 => assert_eq!(caption, "TDENC2 fixture"),
            _ => {
                assert_eq!(caption, name);
                assert!(doc.attributes.iter().any(|a| matches!(a, tl::enums::DocumentAttribute::Video(v) if v.supports_streaming && v.w==320 && v.h==240)));
            }
        }
        let random_id = i64::deserialize(&mut wire).unwrap();
        assert_eq!(wire.pos(), bytes.len());
        assert_ne!(random_id, 0);
        // Telegram deduplicates on logical send identity within a peer. A retry
        // with a fresh ID must therefore produce a real extra row in this fixture.
        let message_id = match history.iter().find(|(_, sent, _)| *sent == random_id) {
            Some((original, _, id)) => {
                assert_eq!(original, &name);
                *id
            }
            None => {
                let next = 701 + history.len() as i32;
                history.push((name, random_id, next));
                next
            }
        };
        let reply: tl::enums::Updates = match attempt {
            0 | 13 => continue, // Retain the post and disconnect before sending its ID.
            1 => {
                let mut reply = tl::types::RpcError::CONSTRUCTOR_ID.to_le_bytes().to_vec();
                tl::types::RpcError {
                    error_code: 500,
                    error_message: "RANDOM_ID_DUPLICATE".into(),
                }
                .serialize(&mut reply);
                socket.write_all(&reply).unwrap();
                continue;
            }
            2..=4 => tl::types::Updates {
                updates: vec![tl::types::UpdateMessageId {
                    random_id: if attempt == 2 {
                        random_id ^ 1
                    } else {
                        random_id
                    },
                    id: if attempt == 3 { 0 } else { message_id },
                }
                .into()],
                users: Vec::new(),
                chats: Vec::new(),
                seq: 1,
                date: 1,
            }
            .into(),
            6 => scheduled_receipt(random_id, Some(message_id)),
            7..=12 => scheduled_receipt(random_id, None),
            14..=16 => {
                let mut events = vec![tl::types::UpdateMessageId {
                    random_id,
                    id: message_id,
                }
                .into()];
                if attempt != 14 {
                    events.push(
                        tl::types::UpdateNewChannelMessage {
                            message: channel_message(
                                if attempt == 15 { 202 } else { 91 },
                                message_id,
                            ),
                            pts: 1,
                            pts_count: 1,
                        }
                        .into(),
                    );
                }
                updates(events)
            }
            _ => tl::types::UpdateShortSentMessage {
                id: message_id,
                out: true,
                pts: 1,
                pts_count: 1,
                date: 1,
                media: (attempt == 5).then(|| {
                    tl::types::MessageMediaDocument {
                        nopremium: false,
                        spoiler: false,
                        video: false,
                        round: false,
                        voice: false,
                        document: Some(
                            tl::types::Document {
                                id: 9902,
                                access_hash: 1,
                                file_reference: vec![],
                                date: 1,
                                mime_type: "application/octet-stream".into(),
                                size: 800,
                                thumbs: None,
                                video_thumbs: None,
                                dc_id: 2,
                                attributes: vec![],
                            }
                            .into(),
                        ),
                        alt_documents: None,
                        video_cover: None,
                        video_timestamp: None,
                        ttl_seconds: None,
                    }
                    .into()
                }),
                entities: None,
                ttl_period: None,
            }
            .into(),
        };
        socket.write_all(&reply.to_bytes()).unwrap();
    }
    history
}

pub(super) fn verify_reconnect_publication() {
    let fixture = Fixture::new();
    fixture.write(
        "settings.json",
        br#"{"settings":{"strictUploadOrder":true,"maxConcurrentUploads":4}}"#,
    );
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    for (i, id) in [
        "first", "second", "same", "early", "late", "replaced", "silent", "unknown",
    ]
    .iter()
    .enumerate()
    {
        let mut job = retry_upload_fixture(id, "101", "pending");
        job["queuePosition"] = json!(i + 1);
        job["protectionMode"] = json!("standard");
        app.ok(json!({"command":"save_transfer","job":job}));
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || channel(listener));
    let claim = || json!({"command":"claim_transfer_jobs"});
    let publish = |id| json!({"command":"fixture_publish_upload","port":port,"id":id});
    assert_eq!(app.ok(claim()), json!(["first"]));
    fixture.write("first.mp4", vec![7; super::LARGE_UPLOAD_BYTES]);
    super::settle(&fixture.path("first.mp4"));
    app.ok(json!({"command":"database"}));
    let upload = |fail| json!({"command":"upload_resumable","source":"first.mp4","sink":"parts","failAtPart":fail,"publish":false});
    assert!(app.failure(upload(Some(9))).contains("connection reset"));
    assert_eq!(
        app.ok(claim()),
        json!([]),
        "partial upload cannot release a later message"
    );
    let resumed = app.ok(upload(None));
    assert_eq!(resumed["resumedParts"], 9);
    assert_eq!(
        resumed["savedParts"].as_array().unwrap().len(),
        super::LARGE_UPLOAD_PARTS as usize - 9
    );
    let mut first_send = publish("first");
    first_send["fileId"] = resumed["fileId"].clone();
    let lost = app.ok(first_send);
    assert_ne!(lost["status"], "completed");
    assert!(lost["messageId"].is_null());
    app.stop();
    let mut app = Backend::start(&fixture.0);
    for _ in 0..3 {
        // The transport can report an in-flight duplicate or return an unrelated
        // or invalid mapping. None may release the next file or invent a receipt.
        app.ok(json!({"command":"retry_failed_upload","owner":"101","id":"first"}));
        assert_eq!(app.ok(claim()), json!(["first"]));
        let blocked = app.ok(publish("first"));
        assert_ne!(blocked["status"], "completed");
        assert!(blocked["messageId"].is_null());
    }
    app.ok(json!({"command":"retry_failed_upload","owner":"101","id":"first"}));
    assert_eq!(app.ok(claim()), json!(["first"]));
    let first = app.ok(publish("first"));
    assert_eq!(first["status"], "completed");
    assert_eq!(first["messageId"], 701);
    assert_eq!(app.ok(claim()), json!(["second"]));
    let mut second = publish("second");
    second["protected"] = json!(true);
    let protected = app.ok(second);
    assert_eq!(protected["messageId"], 702);
    assert_eq!(
        protected["publicationProof"],
        json!({"messageId":702,"documentId":9902,"storedSize":800})
    );
    for (id, expected) in [
        ("same", 703),
        ("early", 704),
        ("late", 705),
        ("replaced", 706),
        ("silent", 707),
    ] {
        assert_eq!(app.ok(claim()), json!([id]));
        let mut request = publish(id);
        request["video"] = json!(true);
        let update = json!(updates(delivery_updates(expected)).to_bytes());
        match id {
            "early" => request["early"] = update,
            "late" => request["late"] = update,
            "replaced" | "silent" => {
                // A disconnected subscription must not accept an old runner's matching update.
                request["replaceConnection"] = json!(true);
                if id == "replaced" {
                    request["late"] = update.clone();
                }
                let stale = app.ok(request.clone());
                assert_ne!(stale["status"], "completed");
                assert!(stale["messageId"].is_null());
                app.ok(json!({"command":"retry_failed_upload","owner":"101","id":id}));
                assert_eq!(app.ok(claim()), json!([id]));
                request["replaceConnection"] = json!(false);
                request["late"] = update;
            }
            _ => {}
        }
        assert_eq!(
            app.ok(request)["messageId"],
            expected,
            "scheduled ID must resolve to the matching final channel ID"
        );
    }
    let mut video = publish("unknown");
    video["video"] = json!(true);
    for _ in 0..3 {
        assert_eq!(app.ok(claim()), json!(["unknown"]));
        let unresolved = app.ok(video.clone());
        assert_ne!(
            unresolved["status"], "completed",
            "a lost acknowledgement or an uncorrelated video mapping cannot release the queue"
        );
        assert!(unresolved["messageId"].is_null());
        app.ok(json!({"command":"retry_failed_upload","owner":"101","id":"unknown"}));
    }
    assert_eq!(app.ok(claim()), json!(["unknown"]));
    assert_eq!(app.ok(video)["messageId"], 708);
    assert_eq!(app.ok(claim()), json!([]));
    app.stop();
    let history = server.join().unwrap();
    assert_eq!(history.len(), 8);
    assert_eq!(history[0].0, "first.mp4");
    assert_eq!(history[1].0, "second.mp4");
    assert_eq!(history[2].0, "same.mp4");
    assert_ne!(history[0].1, history[1].1);
    verify_scheduled_restart();
}

fn verify_scheduled_restart() {
    let fixture = Fixture::new();
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    let cursor = json!({"pts":100,"qts":1,"date":10});
    let peer = grammers_session::types::PeerId::channel(91).bot_api_dialog_id();
    for (id, saved) in [
        ("video", cursor.clone()),
        ("too-long", cursor),
        ("cursorless", serde_json::Value::Null),
    ] {
        let mut job = retry_upload_fixture(id, "101", "paused");
        job["publicationRandomId"] = json!(400 + id.len());
        job["scheduledPost"] = json!({"peer":peer,"scheduledId":77,"cursor":saved,"posted":null});
        app.ok(json!({"command":"save_transfer","job":job}));
    }
    app.stop();
    let mut app = Backend::start(&fixture.0);
    let state = |pts, qts, date| {
        tl::types::updates::State {
            pts,
            qts,
            date,
            seq: 1,
            unread_count: 0,
        }
        .into()
    };
    let slice: tl::enums::updates::Difference = tl::types::updates::DifferenceSlice {
        new_messages: vec![],
        new_encrypted_messages: vec![],
        other_updates: vec![delivery_updates(801).remove(0)],
        chats: vec![],
        users: vec![],
        intermediate_state: state(200, 2, 20),
    }
    .into();
    let last: tl::enums::updates::Difference = tl::types::updates::Difference {
        new_messages: vec![],
        new_encrypted_messages: vec![],
        other_updates: delivery_updates(801),
        chats: vec![],
        users: vec![],
        state: state(300, 3, 30),
    }
    .into();
    let too_long: tl::enums::updates::Difference =
        tl::types::updates::DifferenceTooLong { pts: 20000 }.into();
    let recover = |id, replies: Vec<tl::enums::updates::Difference>| {
        json!({
            "command":"fixture_recover_scheduled","id":id,"replies":replies.iter().map(Serializable::to_bytes).collect::<Vec<_>>()
        })
    };
    let recovered = app.ok(recover("video", vec![slice, last]));
    assert_eq!(recovered["id"], 801);
    assert_eq!(
        recovered["cursors"],
        json!([[100, 1, 10, 100, 100, 1000], [200, 2, 20, 100, 100, 1000]])
    );
    let gap = app.ok(recover("too-long", vec![too_long]));
    assert_eq!(gap["cursors"].as_array().unwrap().len(), 1);
    assert!(gap["error"].as_str().unwrap().contains("Check the channel"));
    let missing = app.ok(recover("cursorless", vec![]));
    assert_eq!(missing["cursors"], json!([]));
    assert!(missing["error"]
        .as_str()
        .unwrap()
        .contains("Check the channel"));
    app.stop();
    let mut app = Backend::start(&fixture.0);
    let replay = app.ok(recover("video", vec![]));
    assert_eq!(
        replay["id"], 801,
        "lost final checkpoint must recover the same published ID"
    );
    assert_eq!(
        replay["cursors"],
        json!([]),
        "confirmed scheduled receipts require no extra RPC"
    );
    app.stop();
}

pub(super) fn verify_interrupted_finalization() {
    let fixture = Fixture::new();
    fixture.write("charged-upload.bin", [0x55; 4096]);
    let today = jiff::Zoned::now().date();
    let monday = today
        .checked_sub(jiff::Span::new().days(i64::from(today.weekday().to_monday_zero_offset())))
        .unwrap();
    fixture.write(
        "bandwidth.json",
        json!({"date":monday.to_string(),"up_bytes":27,"down_bytes":19,"limit_bytes":10000,"period":"weekly"}).to_string(),
    );
    let peer = grammers_session::types::PeerId::channel(91).bot_api_dialog_id();
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    let mut job = retry_upload_fixture("charged-upload", "101", "paused");
    job["publicationRandomId"] = json!(45);
    job["scheduledPost"] = json!({"peer":peer, "scheduledId":77, "cursor":{"pts":100,"qts":1,"date":10}, "posted":null});
    app.ok(json!({"command":"save_transfer","job":job}));
    let first = app.ok(json!({"command":"fixture_finish_upload","failCheckpoint":true}));
    assert!(first["error"]
        .as_str()
        .unwrap()
        .contains("checkpoint write failed"));
    assert_eq!(first["replay"], Value::Null);
    assert_eq!(first["sourceExists"], false);
    assert_eq!(first["bytesCharged"], 4123);
    assert_eq!(first["stats"]["down_bytes"], 19);
    assert!(first["stats"].get("publication_charges").is_none());
    let on_disk: Value = serde_json::from_slice(&fixture.read("bandwidth.json")).unwrap();
    assert_eq!(on_disk["publication_charges"]["101:45:0"], 4096);
    assert_eq!(first["leafCalls"], 1);
    assert_eq!(first["post"]["resourcesFinalized"], Value::Null);
    app.stop();

    fixture.write("charged-upload.bin", [0x55; 4096]);
    let mut app = Backend::start(&fixture.0);
    let replay = app.ok(json!({"command":"fixture_finish_upload","reservationBytes":0}));
    assert_eq!(replay["result"], "801");
    assert_eq!(replay["replay"], false);
    assert_eq!(
        replay["leafCalls"], 1,
        "an uncheckpointed accepted upload must replay its leaf using the same publication ID"
    );
    assert_eq!(replay["bytesCharged"], 4123);
    assert_eq!(replay["stats"]["down_bytes"], 19);
    app.stop();

    let next_monday = monday.checked_add(jiff::Span::new().days(7)).unwrap();
    let mut app = Backend::start(&fixture.0);
    let receipt_only =
        app.ok(json!({"command":"fixture_finish_upload","accountingDate":next_monday.to_string()}));
    assert_eq!(receipt_only["result"], "801");
    assert_eq!(receipt_only["replay"], true);
    assert_eq!(receipt_only["leafCalls"], 0);
    assert_eq!(receipt_only["bytesCharged"], 0);
    assert_eq!(receipt_only["stats"]["down_bytes"], 0);
    app.stop();
    let persisted: Value = serde_json::from_slice(&fixture.read("bandwidth.json")).unwrap();
    assert_eq!(persisted["date"], next_monday.to_string());
    assert!(persisted.get("publication_charges").is_none());
}

#[test]
fn accounting_receipts_are_private_and_two_accounts_can_use_the_same_publication_id() {
    let fixture = Fixture::new();
    let peer = grammers_session::types::PeerId::channel(91).bot_api_dialog_id();
    let mut observations = Vec::new();
    for owner in [101, 202] {
        fixture.write("charged-upload.bin", [0x55; 4096]);
        let mut app = Backend::start(&fixture.0);
        app.ok(json!({"command":"seed_account","owner":owner}));
        let mut job = retry_upload_fixture("charged-upload", &owner.to_string(), "paused");
        job["publicationRandomId"] = json!(45);
        job["scheduledPost"] = json!({"peer":peer,"scheduledId":77,"cursor":{"pts":100,"qts":1,"date":10},"posted":null});
        app.ok(json!({"command":"save_transfer","job":job}));
        let finished = app.ok(json!({"command":"fixture_finish_upload","failCheckpoint":true}));
        assert_eq!(finished["leafCalls"], 1);
        observations.push(finished);
        app.stop();
    }
    assert_eq!(observations[0]["bytesCharged"], 4096);
    assert_eq!(observations[1]["bytesCharged"], 8192);
    assert!(observations
        .iter()
        .all(|row| row["stats"].get("publication_charges").is_none()));
}

#[test]
fn previous_weeks_charge_survives_restart_until_the_queue_durably_finalizes() {
    let fixture = Fixture::new();
    let peer = grammers_session::types::PeerId::channel(91).bot_api_dialog_id();
    let today = jiff::Zoned::now().date();
    let next_monday = today
        .checked_add(jiff::Span::new().days(7 - i64::from(today.weekday().to_monday_zero_offset())))
        .unwrap();
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    let mut job = retry_upload_fixture("charged-upload", "101", "paused");
    job["publicationRandomId"] = json!(45);
    job["scheduledPost"] =
        json!({"peer":peer,"scheduledId":77,"cursor":{"pts":100,"qts":1,"date":10},"posted":null});
    app.ok(json!({"command":"save_transfer","job":job}));
    fixture.write("charged-upload.bin", [0x33; 4096]);
    let first = app.ok(json!({"command":"fixture_finish_upload","failCheckpoint":true}));
    assert_eq!(first["bytesCharged"], 4096);
    app.stop();
    fixture.write("charged-upload.bin", [0x33; 4096]);
    let mut restart = Backend::start(&fixture.0);
    let replay = restart
        .ok(json!({"command":"fixture_finish_upload","accountingDate":next_monday.to_string()}));
    assert_eq!(replay["result"], "801");
    assert_eq!(
        replay["bytesCharged"], 0,
        "previous week's confirmed charge must not consume the new allowance"
    );
    let durable: Value = serde_json::from_slice(&fixture.read("bandwidth.json")).unwrap();
    assert!(
        durable.get("publication_charges").is_none(),
        "finalized upload should release its persisted receipt"
    );
}

#[test]
fn lost_final_reply_after_checkpoint_skips_the_already_removed_source() {
    let fixture = Fixture::new();
    fixture.write("charged-upload.bin", [0x55; 4096]);
    let peer = grammers_session::types::PeerId::channel(91).bot_api_dialog_id();
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    let mut job = retry_upload_fixture("charged-upload", "101", "paused");
    job["publicationRandomId"] = json!(45);
    job["scheduledPost"] = json!({"peer":peer, "scheduledId":77, "cursor":{"pts":100,"qts":1,"date":10}, "posted":null});
    app.ok(json!({"command":"save_transfer","job":job}));
    let first = app.ok(json!({"command":"fixture_finish_upload","interrupt":true}));
    assert!(first["error"].as_str().unwrap().contains("connection lost"));
    assert_eq!(first["replay"], false);
    assert_eq!(first["sourceExists"], false);
    assert_eq!(first["bytesCharged"], 4096);
    assert_eq!(first["leafCalls"], 1);
    assert_eq!(first["post"]["resourcesFinalized"], true);
    app.stop();
    let mut app = Backend::start(&fixture.0);
    let replay = app.ok(json!({"command":"fixture_finish_upload"}));
    assert_eq!(replay["result"], "801");
    assert_eq!(replay["replay"], true);
    assert_eq!(
        replay["leafCalls"], 0,
        "receipt-only retry must not reopen, resend or charge the missing source"
    );
    assert_eq!(replay["bytesCharged"], 4096);
    app.stop();
}

#[test]
fn failed_receipt_cleanup_recovers_after_restart_without_a_second_charge() {
    let fixture = Fixture::new();
    fixture.write("charged-upload.bin", [0x33; 4096]);
    let peer = grammers_session::types::PeerId::channel(91).bot_api_dialog_id();
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    let mut job = retry_upload_fixture("charged-upload", "101", "paused");
    job["publicationRandomId"] = json!(45);
    job["scheduledPost"] =
        json!({"peer":peer,"scheduledId":77,"cursor":{"pts":100,"qts":1,"date":10},"posted":null});
    app.ok(json!({"command":"save_transfer","job":job}));
    writeln!(
        app.input,
        "{}",
        json!({"command":"fixture_finish_upload","failReceiptCleanup":true})
    )
    .unwrap();
    app.input.flush().unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while app.child.try_wait().unwrap().is_none() {
        assert!(
            std::time::Instant::now() < deadline,
            "fixture did not reach the cleanup write"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(app.child.wait().unwrap().code(), Some(87));
    drop(app);
    let saved = fixture.0.join("bandwidth.preserved");
    let charged: Value = serde_json::from_slice(&std::fs::read(&saved).unwrap()).unwrap();
    assert_eq!(charged["publication_charges"]["101:45:0"], 4096);
    std::fs::remove_dir(fixture.0.join("bandwidth.json")).unwrap();
    std::fs::rename(saved, fixture.0.join("bandwidth.json")).unwrap();
    let mut restart = Backend::start(&fixture.0);
    let reply = restart.ok(json!({"command":"fixture_finish_upload"}));
    assert_eq!(reply["leafCalls"], 0);
    assert_eq!(reply["bytesCharged"], 4096);
    let persisted: Value = serde_json::from_slice(&fixture.read("bandwidth.json")).unwrap();
    assert!(persisted.get("publication_charges").is_none());
}

#[cfg(unix)]
#[test]
fn queued_content_copy_finishes_with_a_receipt_and_zero_transferred_bytes() {
    let fixture = Fixture::new();
    fixture.write(".integration-home", b"");
    fixture.write("original.bin", b"queued copy test");
    fixture.write("renamed.bin", b"queued copy test");
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    app.ok(json!({"command":"integration_prepare"}));
    let first=app.ok(json!({"command":"integration_content_upload","action":"upload","owner":"101","name":"original.bin","mode":"off"}));
    let copy=app.ok(json!({"command":"integration_content_upload","action":"upload","owner":"101","name":"renamed.bin","mode":"instant_copy","queue":true}));
    assert_eq!(copy["sent"], 0, "{copy}");
    assert_eq!(copy["copies"], 1);
    assert_ne!(copy["id"], first["id"]);
    assert_eq!(copy["job"]["status"], "completed");
    assert_eq!(copy["job"]["transferredBytes"], 0);
    assert_eq!(copy["job"]["totalBytes"], 16);
    assert!(copy["job"]["copyIntent"].is_null());
    app.stop();
}

#[cfg(unix)]
fn restart_copy(interrupt: &str, delete_source: bool) {
    let fixture = Fixture::new();
    fixture.write(".integration-home", b"");
    fixture.write(".fixture-profile-id", uuid::Uuid::new_v4().to_string());
    for name in ["first.bin", "second.bin", "renamed.bin"] {
        fixture.write(name, b"recover this copy");
    }
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    app.ok(json!({"command":"integration_prepare"}));
    let upload = |name: &str| json!({"command":"integration_content_upload","action":"upload","owner":"101","name":name,"mode":"off"});
    assert_eq!(app.ok(upload("first.bin"))["id"], "1");
    assert_eq!(app.ok(upload("second.bin"))["id"], "2");
    let mut copy = upload("renamed.bin");
    copy["queue"] = json!(true);
    copy["mode"] = json!("instant_copy");
    copy["interrupt"] = json!(interrupt);
    let interrupted = app.ok(copy.clone());
    assert_ne!(interrupted["job"]["status"], "completed");
    assert_eq!(interrupted["sent"], 0);
    assert_eq!(interrupted["copies"], 1);
    assert_eq!(interrupted["job"]["copyIntent"]["message"], 1);
    let posted = interrupt == "caption";
    assert_eq!(
        interrupted["job"]["copyIntent"]["posted"],
        if posted { json!(3) } else { Value::Null }
    );
    let publication = &interrupted["job"]["publicationRandomId"];
    assert!(publication.as_i64().is_some());
    app.stop();

    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"integration_prepare"}));
    if delete_source {
        // A second identical document would now be the first discovery hit.
        app.ok(json!({"command":"integration_content_upload","action":"replace","owner":"101","id":1,"deleted":true}));
    }
    if posted || !delete_source {
        std::fs::remove_file(fixture.path("renamed.bin")).unwrap();
    }
    copy["interrupt"] = Value::Null;
    copy["retry"] = json!(true);
    let retry = app.ok(copy);
    assert_eq!(&retry["job"]["publicationRandomId"], publication);
    assert_eq!(retry["copies"], 0);
    assert_eq!(retry["sent"], 0);
    if !posted && delete_source {
        // Without a posted ID or the live source, the receipt cannot safely
        // be recovered. Keep the intent and never use the second document.
        assert_ne!(retry["job"]["status"], "completed");
        assert_eq!(retry["job"]["copyIntent"], interrupted["job"]["copyIntent"]);
        assert_eq!(retry["forwards"], json!([]));
    } else {
        assert_eq!(retry["job"]["status"], "completed", "{retry}");
        assert_eq!(retry["id"], "3");
        assert_eq!(retry["job"]["transferredBytes"], 0);
        assert!(retry["job"]["copyIntent"].is_null());
        assert_eq!(
            retry["forwards"],
            if posted { json!([]) } else { json!([1]) }
        );
        let rows: Value = serde_json::from_slice(&fixture.read("fixture-remote-101.json")).unwrap();
        assert_eq!(rows.as_array().unwrap().len(), 3);
        assert_eq!(rows[2]["caption"], "renamed.bin");
    }
    app.stop();
}

#[cfg(unix)]
#[test]
fn queued_content_copy_recovers_posted_receipt_after_source_disappears() {
    restart_copy("caption", true);
}

#[cfg(unix)]
#[test]
fn queued_content_copy_replays_lost_reply_under_original_identity() {
    restart_copy("lost_reply", false);
}

#[cfg(unix)]
#[test]
fn queued_content_copy_refuses_ambiguous_replacement() {
    restart_copy("lost_reply", true);
}
