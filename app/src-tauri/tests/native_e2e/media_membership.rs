use super::{Backend, Fixture};
use serde_json::{json, Value};

#[test]
fn gallery_search_uses_real_extensions_and_media_mime_fallback() {
    let fixture = Fixture::new();
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    let media = [
        ("A.jpg", "jpg", "image/jpeg"),
        ("B.BmP", "bmp", "image/bmp"),
        ("C.heif", "heif", "image/heif"),
        ("D.avif", "avif", "image/avif"),
        ("E.m4v", "m4v", "application/octet-stream"),
        ("notpng", "", "application/octet-stream"),
        ("recording", "", "video/webm"),
        ("photo", "", "image/jpeg"),
        ("archive.zip", "zip", "image/jpeg"),
        ("Photo.JPG", "mp4", "video/mp4"),
        ("Summary.pdf", "mp4", "video/mp4"),
    ];
    let files: Vec<Value> = media.iter().enumerate().map(|(index, (name, ext, mime))| json!({
        "id":index+1, "name":name, "file_ext":ext, "mime_type":mime, "folder_id":42, "size":256,
        "created_at":"2026-12-01T10:00:00Z", "is_favorite":false, "is_pinned":false,
        "encryption_state":"plain", "icon_type":"file"
    })).collect();
    app.ok(json!({"command":"workspace_seed_files","owner":"101","files":files}));
    for (kind, expected) in [
        ("image", vec![1, 2, 3, 4, 8, 10]),
        ("document", vec![11]),
        ("video", vec![5, 7]),
        ("other", vec![6]),
        ("archive", vec![9]),
    ] {
        let result = app.ok(
            json!({"command":"search_runtime","owner":"101","folders":[42],
            "query":{"query":"","type":kind,"limit":50}}),
        );
        let mut ids: Vec<_> = result["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|file| file["id"].as_i64().unwrap())
            .collect();
        ids.sort_unstable();
        assert_eq!(ids, expected, "{kind}");
    }
    app.stop();
}

fn playback(mutation: Value) -> Value {
    json!({"command":"workspace_playback","owner":"101","mutation":mutation})
}

fn progress(file: &Value) -> Value {
    playback(
        json!({"type":"progress","file":file,"positionMs":4500,"durationMs":20000,
        "volume":0.75,"speed":1.25}),
    )
}

#[test]
fn captioned_playback_keeps_original_extension_across_queue_history_restart_and_removal() {
    let fixture = Fixture::new();
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    let read = json!({"command":"workspace_playback","owner":"101"});
    let caption = json!({"messageId":7,"folderId":42,"name":"Director’s cut","size":270,
        "mimeType":"application/octet-stream","fileExt":"m4V","encryptionState":"plain"});
    // The previous playback format omitted fileExt. Its message ID may
    // also occur in a different folder without sharing queue membership.
    let legacy = json!({"messageId":7,"folderId":null,"name":"Old clip.mp4","size":105,
        "mimeType":"video/mp4","encryptionState":"plain"});
    app.ok(playback(json!({"type":"enqueue","files":[legacy,caption]})));
    app.ok(progress(&legacy));
    let written = app.ok(progress(&caption));
    app.stop();

    let mut app = Backend::start(&fixture.0);
    let restored = app.ok(read.clone());
    assert_eq!(restored["ownerId"], "101");
    assert_eq!(restored["queue"], json!([legacy, caption]));
    assert_eq!(restored["queue"], written["queue"]);
    let records = restored["items"].as_array().unwrap();
    assert_eq!(records.len(), 2);
    let old = records
        .iter()
        .find(|row| row["mediaId"] == "101:saved:7")
        .unwrap();
    assert!(old.get("fileExt").is_none());
    let record = records
        .iter()
        .find(|row| row["mediaId"] == "101:42:7")
        .unwrap();
    assert_eq!(record["ownerId"], "101");
    for field in ["fileExt", "name", "mimeType", "size", "encryptionState"] {
        assert_eq!(record[field], caption[field], "{field}");
    }
    assert_eq!(record["positionMs"], 4500);
    assert_eq!(record["durationMs"], 20000);
    assert_eq!(restored["preferences"], json!({"volume":0.75,"speed":1.25}));

    let removed = app.ok(playback(json!({"type":"remove_queue","file":caption})));
    assert_eq!(removed["queue"], json!([legacy]));
    assert_eq!(removed["items"].as_array().unwrap().len(), 2);
    let forgotten = app.ok(playback(json!({"type":"forget","file":caption})));
    assert_eq!(forgotten["items"], json!([old]));
    app.stop();

    let mut app = Backend::start(&fixture.0);
    assert_eq!(app.ok(read), forgotten);
    app.stop();
}

#[test]
fn playback_validates_extensions_and_declines_protected_or_other_owner_records() {
    let fixture = Fixture::new();
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    let read = json!({"command":"workspace_playback","owner":"101"});
    let plain = json!({"messageId":9,"folderId":42,"name":"Clip","size":15,
        "mimeType":"application/octet-stream","fileExt":"A1b2C3D4e5F6g7H8","encryptionState":"plain"});
    let initial = app.ok(read.clone());
    let mut protected = plain.clone();
    protected["encryptionState"] = json!("encrypted_unlocked");
    for request in [
        playback(json!({"type":"enqueue","files":[plain,protected]})),
        progress(&protected),
    ] {
        assert!(app
            .failure(request)
            .contains("PLAYBACK_HISTORY_UNAVAILABLE"));
    }
    let mut wrong_owner = progress(&plain);
    wrong_owner["owner"] = json!("202");
    assert!(app.failure(wrong_owner).contains("ACCOUNT_CHANGED"));
    for invalid in ["", "a.b", ".mp4", "a/b", "m 4v", "é", "0123456789abcdefg"] {
        let mut bad = plain.clone();
        bad["fileExt"] = json!(invalid);
        for request in [
            playback(json!({"type":"enqueue","files":[bad]})),
            progress(&bad),
        ] {
            assert!(app
                .failure(request)
                .contains("Invalid playback file metadata"));
        }
    }
    assert_eq!(app.ok(read), initial);
    let saved = app.ok(progress(&plain));
    assert_eq!(saved["items"][0]["fileExt"], plain["fileExt"]);
    app.stop();
}
