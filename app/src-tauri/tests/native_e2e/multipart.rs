use super::{Backend, Fixture};
use serde_json::{json, Value};

const PASS: &str = "private multipart fixture vault";
const LENGTH: usize = 700 * 1024;
pub(super) fn prepare(fixture: &Fixture) -> (Backend, Value) {
    fixture.write(".integration-home", b"");
    if !fixture.path(".fixture-profile-id").exists() {
        fixture.write(".fixture-profile-id", uuid::Uuid::new_v4().to_string());
    }
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    app.ok(json!({"command":"integration_prepare"}));
    let prepared = app.ok(json!({"command":"multipart_fixture","action":"prepare"}));
    (app, prepared)
}

pub(super) fn upload(path: &str, encrypted: bool) -> Value {
    json!({"command":"multipart_fixture","action":"upload","path":path,"encrypted":encrypted,"id":format!("multipart-{}",path.replace('.',"-"))})
}
fn snapshot(app: &mut Backend) -> Value {
    app.ok(json!({"command":"multipart_fixture","action":"snapshot"}))
}
fn targeted(action: &str, id: i32, folder: Option<i64>) -> Value {
    json!({"command":"multipart_fixture","action":action,"folder":folder,"id":id,"target":10})
}
fn bytes(fixture: &Fixture, row: &Value) -> Vec<u8> {
    fixture.read(&format!(
        "synthetic-telegram/document-{}",
        row["document"].as_i64().unwrap()
    ))
}
fn start(encrypted: bool) -> (Fixture, Backend, Value) {
    let fixture = Fixture::new();
    fixture.write(
        "sample.bin",
        (0..LENGTH).map(|i| (i % 251) as u8).collect::<Vec<_>>(),
    );
    let (mut app, _) = prepare(&fixture);
    if encrypted {
        app.ok(json!({"command":"vault_create","passphrase":PASS}));
    }
    (fixture, app, upload("sample.bin", encrypted))
}
fn resume(fixture: &Fixture, encrypted: bool) -> Backend {
    let (mut app, _) = prepare(fixture);
    if encrypted {
        app.ok(json!({"command":"vault_unlock","passphrase":PASS}));
    }
    app
}

fn move_and_remove(encrypted: bool) {
    let (fixture, mut app, request) = start(encrypted);
    let mut interrupted = request.clone();
    interrupted["fault"] = json!("interrupt");
    app.failure(interrupted);
    let rows = snapshot(&mut app);
    assert_eq!(
        rows["rows"].as_array().unwrap().len(),
        1,
        "first slice not committed"
    );
    assert_eq!(rows["rows"][0]["caption"], "TDMP1_PART");
    let first = rows["rows"][0].clone();
    app.stop();
    let mut app = resume(&fixture, encrypted);
    assert_eq!(app.ok(request), 4);
    let before = snapshot(&mut app);
    assert_eq!(before["rows"][0], first);
    let rows = before["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    assert_eq!(
        before["events"].as_array().unwrap().len(),
        4,
        "committed slice sent twice"
    );
    for (index, row) in rows.iter().enumerate() {
        assert_eq!(
            row["caption"],
            if index == 3 { "TDMP1" } else { "TDMP1_PART" }
        );
        assert!(!row["name"].as_str().unwrap().contains("sample"));
        let remote = bytes(&fixture, row);
        assert_eq!(remote.starts_with(b"TDENC2"), encrypted);
        if encrypted {
            assert!(!remote.windows(10).any(|s| s == b"sample.bin"));
        } else if index == 3 {
            let plain: Value = serde_json::from_slice(&remote).unwrap();
            assert_eq!(plain["original_name"], "sample.bin");
            assert_eq!(plain["total_plaintext_size"], LENGTH);
            assert_eq!(plain["part_size"], 256 * 1024);
        }
    }
    if encrypted {
        app.ok(json!({"command":"vault_lock"}));
        app.failure(targeted("move", 4, None));
        assert_eq!(snapshot(&mut app), before);
        app.ok(json!({"command":"vault_unlock","passphrase":PASS}));
    }
    app.ok(targeted("move", 4, None));
    let moved = snapshot(&mut app);
    assert_eq!(moved["rows"].as_array().unwrap().len(), 4);
    for row in moved["rows"].as_array().unwrap() {
        assert_eq!(row["folder"], 10);
    }
    assert_eq!(moved["events"][7]["caption"], "TDMP1");
    assert_eq!(moved["events"][8], json!({"event":"delete","id":4}));
    let target = bytes(&fixture, &moved["rows"][3]);
    if encrypted {
        assert_ne!(&target[8..24], &bytes(&fixture, &rows[3])[8..24]);
    } else {
        let plain: Value = serde_json::from_slice(&target).unwrap();
        for (i, slice) in plain["parts"].as_array().unwrap().iter().enumerate() {
            assert_eq!(slice["message_id"], 5 + i);
        }
    }
    let mut deletion = targeted("delete", 8, Some(10));
    deletion["fault"] = json!("delete_slice");
    app.failure(deletion);
    let pending = snapshot(&mut app);
    assert_eq!(pending["events"][12], json!({"event":"delete","id":8}));
    assert_eq!(pending["rows"].as_array().unwrap().len(), 3);
    app.stop();
    let mut app = resume(&fixture, encrypted);
    app.ok(targeted("delete", 8, Some(10)));
    assert_eq!(snapshot(&mut app)["rows"], json!([]));
    app.stop();
}

#[test]
fn tdmp_plain_resume_move_and_restart_after_manifest_removal() {
    move_and_remove(false)
}

#[test]
fn tdmp_protected_resume_move_and_restart_after_manifest_removal() {
    move_and_remove(true)
}

#[test]
fn tdmp_copy_preserves_dual_protection_and_never_deletes_the_source() {
    let (fixture, mut app, mut request) = start(true);
    let pass = "fixture multipart second credential";
    request["mode"] = json!("vault_and_passphrase");
    request["prompt"] = json!(pass);
    assert_eq!(app.ok(request), 4);
    let before = snapshot(&mut app);
    let mut copy = targeted("copy", 4, None);
    app.failure(copy.clone());
    assert_eq!(snapshot(&mut app), before);
    copy["prompt"] = json!(pass);
    assert_eq!(app.ok(copy), 8);
    let result = snapshot(&mut app);
    let rows = result["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 8);
    assert_eq!(&rows[..4], before["rows"].as_array().unwrap().as_slice());
    let manifest = bytes(&fixture, &rows[7]);
    assert_eq!(&manifest[..6], b"TDENC2");
    assert_eq!(
        u32::from_le_bytes(manifest[34..38].try_into().unwrap()),
        2 * 104
    );
    assert_ne!(&manifest[8..24], &bytes(&fixture, &rows[3])[8..24]);
    app.stop();
}

#[test]
fn tdmp_other_manifests_and_replaced_objects_block_destructive_actions() {
    let (fixture, mut app, request) = start(false);
    assert_eq!(app.ok(request), 4);
    let before = snapshot(&mut app);
    let row = &before["rows"][3];
    fixture.write("foreign.json", bytes(&fixture, row));
    let id = app.ok(
        json!({"command":"multipart_fixture","action":"inject","name":row["name"],
        "caption":"TDMP1","mime":"application/json","data_path":"foreign.json"}),
    );
    assert_eq!(id, 5);
    let referenced = snapshot(&mut app);
    for id in [4, 5, 1] {
        app.failure(targeted("delete", id, None));
    }
    assert_eq!(snapshot(&mut app), referenced);
    fixture.write("changed.bin", vec![42u8; 256 * 1024]);
    app.ok(
        json!({"command":"multipart_fixture","action":"replace","id":1,"data_path":"changed.bin"}),
    );
    app.failure(targeted("move", 4, None));
    assert!(snapshot(&mut app)["events"]
        .as_array()
        .unwrap()
        .iter()
        .all(|e| e["event"] != "delete"));
    app.stop();
}

#[test]
fn tdmp_ambiguous_and_overflowing_manifests_cannot_supply_metadata_or_authorize_a_copy() {
    let (fixture, mut app, request) = start(false);
    assert_eq!(app.ok(request), 4);
    let archived = snapshot(&mut app);
    let row = &archived["rows"][3];
    let plaintext = String::from_utf8(bytes(&fixture, row))
        .unwrap()
        .replace("sample.bin", "forged-private-name.bin");
    let cases = [
        plaintext.replacen('{', r#"{"schema":"tdmp/v1","#, 1),
        plaintext.replace("716800", "18446744073709551615"),
        plaintext.replace("262144", "1e9"),
        format!("{plaintext}{{}}"),
    ];
    for forged in cases {
        fixture.write("malformed.json", forged);
        let injected = app.ok(
            json!({"command":"multipart_fixture","action":"inject","name":row["name"],
            "caption":"TDMP1","mime":"application/json","data_path":"malformed.json"}),
        );
        let id = injected.as_i64().unwrap() as i32;
        app.failure(targeted("copy", id, None));
        app.failure(targeted("delete", id, None));
        let listing = app.ok(json!({"command":"multipart_fixture","action":"list"}));
        assert!(!listing.to_string().contains("forged-private-name.bin"));
    }
    assert!(snapshot(&mut app)["events"]
        .as_array()
        .unwrap()
        .iter()
        .all(|e| e["event"] == "publish"));
    app.stop();
}

#[test]
fn tdmp_substituting_a_valid_equal_length_envelope_blocks_move_and_copy() {
    let (fixture, mut app, request) = start(true);
    assert_eq!(app.ok(request), 4);
    let original = snapshot(&mut app);
    let first = &original["rows"][0];
    let other = &original["rows"][1];
    assert_eq!(first["size"], other["size"]);
    let path = format!(
        "synthetic-telegram/document-{}",
        first["document"].as_i64().unwrap()
    );
    fixture.write(&path, bytes(&fixture, other));
    app.failure(targeted("move", 4, None));
    app.failure(targeted("copy", 4, None));
    assert_eq!(snapshot(&mut app), original);
    app.stop();
}

fn interrupted_move(encrypted: bool) -> (Fixture, Value) {
    let (fixture, mut app, request) = start(encrypted);
    assert_eq!(app.ok(request), 4);
    let mut action = targeted("move", 4, None);
    action["fault"] = json!("delete_slice");
    app.failure(action);
    let half = snapshot(&mut app);
    assert_eq!(half["events"][8], json!({"event":"delete","id":4}));
    assert_eq!(half["rows"].as_array().unwrap().len(), 7);
    app.stop();
    (fixture, half)
}

#[test]
fn tdmp_move_retry_after_missing_source_manifest_only_finishes_pending_removals() {
    let (fixture, half) = interrupted_move(true);
    let mut app = resume(&fixture, true);
    app.ok(targeted("move", 4, None));
    let done = snapshot(&mut app);
    assert_eq!(
        done["rows"].as_array().unwrap().as_slice(),
        &half["rows"].as_array().unwrap()[3..]
    );
    let events = &done["events"].as_array().unwrap()[9..];
    assert_eq!(events.len(), 3);
    assert!(events.iter().all(|e| e["event"] == "delete"));
    app.stop();
}

#[test]
fn tdmp_move_retry_and_delete_require_the_original_verified_destination() {
    let (fixture, half) = interrupted_move(false);
    let file = "synthetic-telegram/state.json";
    let intact = fixture.read(file);
    // The destination manifest disappears while the app is stopped.
    let mut external: Value = serde_json::from_slice(&intact).unwrap();
    external["rows"]
        .as_object_mut()
        .unwrap()
        .remove("8")
        .unwrap();
    fixture.write(file, external.to_string());
    let mut app = resume(&fixture, false);
    let missing = snapshot(&mut app);
    app.failure(targeted("move", 4, None));
    app.failure(targeted("delete", 4, None));
    assert_eq!(snapshot(&mut app), missing);
    app.stop();
    // A forwarded document changes identity without changing its bytes.
    fixture.write(file, intact);
    let mut app = resume(&fixture, false);
    fixture.write("replacement.bin", bytes(&fixture, &half["rows"][3]));
    app.ok(json!({"command":"multipart_fixture","action":"replace","id":5,"data_path":"replacement.bin"}));
    let replaced = snapshot(&mut app);
    app.failure(targeted("move", 4, None));
    app.failure(targeted("delete", 4, None));
    assert_eq!(snapshot(&mut app), replaced);
    app.stop();
}

async fn exercise(protected: bool) {
    let fixture = Fixture::new();
    let data = (0..LENGTH).map(|n| (n % 251) as u8).collect::<Vec<_>>();
    fixture.write("video.bin", &data);
    let (mut app, _) = prepare(&fixture);
    if protected {
        app.ok(json!({"command":"vault_create","passphrase":PASS}));
    }
    assert_eq!(app.ok(upload("video.bin", protected)), 4);
    let links = app.ok(json!({"command":"multipart_fixture","action":"stream"}));
    let route = |id: i32| {
        format!(
            "{}/stream/home/{id}?token={}",
            links["url"].as_str().unwrap(),
            links["token"].as_str().unwrap()
        )
    };
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .unwrap();
    let mut url = route(4);
    if protected {
        assert_eq!(client.get(&url).send().await.unwrap().status(), 423);
        url.push_str("&credential=");
        url.push_str(links["credential"].as_str().unwrap());
    }
    assert_eq!(client.get(route(1)).send().await.unwrap().status(), 403);
    let before = app.ok(json!({"command":"bandwidth_read"}))["down_bytes"]
        .as_u64()
        .unwrap();
    let full = client.get(&url).send().await.unwrap();
    assert_eq!(full.status(), 200);
    assert_eq!(full.headers()["cache-control"], "private, no-store");
    assert_eq!(full.bytes().await.unwrap().as_ref(), data.as_slice());
    let after = app.ok(json!({"command":"bandwidth_read"}))["down_bytes"]
        .as_u64()
        .unwrap();
    let remote: u64 = snapshot(&mut app)["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["size"].as_u64().unwrap())
        .sum();
    // Each protected slice also required one authenticated header probe.
    assert_eq!(
        after - before,
        remote + if protected { 3 * 65536 } else { 0 }
    );
    let range = "bytes=262139-262155";
    for (header, expected) in [
        (range, 262139..262156),
        ("bytes=-17", LENGTH - 17..LENGTH),
        ("bytes=262139-524301", 262139..524302),
    ] {
        let response = client
            .get(&url)
            .header("Range", header)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 206);
        assert_eq!(
            response.headers()["content-range"],
            format!("bytes {}-{}/{}", expected.start, expected.end - 1, LENGTH)
        );
        assert_eq!(response.bytes().await.unwrap().as_ref(), &data[expected]);
    }
    let bad = client
        .get(&url)
        .header("Range", "bytes=18446744073709551615-")
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), 416);
    assert_eq!(bad.headers()["content-range"], format!("bytes */{LENGTH}"));
    if protected {
        fixture.write("tdmp-hold", b"2");
        let mut streaming = client.get(&url).send().await.unwrap();
        assert!(streaming.chunk().await.unwrap().is_some());
        app.ok(json!({"command":"vault_lock"}));
        assert_eq!(client.get(&url).send().await.unwrap().status(), 423);
        app.ok(json!({"command":"vault_unlock","passphrase":PASS}));
        std::fs::remove_file(fixture.path("tdmp-hold")).unwrap();
        assert!(streaming.bytes().await.is_err_and(|e| !e.is_timeout()));
        assert_eq!(client.get(&url).send().await.unwrap().status(), 423);
        let fresh = app.ok(json!({"command":"multipart_fixture","action":"stream_info"}));
        url = format!(
            "{}&credential={}",
            route(4),
            fresh["credential"].as_str().unwrap()
        );
    }
    // Same length, new document. Protected data uses a perfectly valid
    // TDENC2 envelope from the next slice, with a different header.
    let state = snapshot(&mut app);
    fixture.write("replacement.bin", bytes(&fixture, &state["rows"][1]));
    app.ok(json!({"command":"multipart_fixture","action":"replace","id":1,"data_path":"replacement.bin"}));
    let refused = client
        .get(&url)
        .header("Range", range)
        .send()
        .await
        .unwrap();
    assert!(refused.status().is_client_error(), "{}", refused.status());
    app.stop();
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tdmp_plain_http_crosses_boundaries_and_refuses_changed_remote_proofs() {
    exercise(false).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tdmp_protected_http_crosses_boundaries_and_revokes_active_reads() {
    exercise(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tdmp_protected_http_seeks_beyond_the_first_record_and_verifies_the_tail() {
    let (fixture, mut app, mut request) = start(true);
    const CHUNK: usize = 1 << 20;
    let data = (0..3 * CHUNK + 121)
        .map(|n| (n % 251) as u8)
        .collect::<Vec<_>>();
    fixture.write("sample.bin", &data);
    request["fault"] = json!("multi_record");
    assert_eq!(app.ok(request), 3);
    let info = app.ok(json!({"command":"multipart_fixture","action":"stream"}));
    let url = format!(
        "{}/stream/home/3?token={}&credential={}",
        info["url"].as_str().unwrap(),
        info["token"].as_str().unwrap(),
        info["credential"].as_str().unwrap()
    );
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .unwrap();
    for (first, last) in [
        (CHUNK - 5, CHUNK + 7),
        (2 * CHUNK - 5, 2 * CHUNK + 7),
        (3 * CHUNK + 5, data.len() - 1),
    ] {
        let response = client
            .get(&url)
            .header("Range", format!("bytes={first}-{last}"))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 206);
        assert_eq!(
            response.bytes().await.unwrap().as_ref(),
            &data[first..=last]
        );
    }
    // HTTP must not report a complete stream if the last tag is wrong.
    let row = &snapshot(&mut app)["rows"][1];
    let mut broken = bytes(&fixture, row);
    *broken.last_mut().unwrap() ^= 1;
    fixture.write(
        &format!("synthetic-telegram/document-{}", row["document"]),
        broken,
    );
    let response = client.get(&url).send().await.unwrap();
    assert!(response.bytes().await.is_err_and(|e| !e.is_timeout()));
    app.stop();
}

#[test]
fn tdmp_recovery_menu_exposes_only_current_owner_pending_actions() {
    let (fixture, _) = interrupted_move(false);
    let mut app = resume(&fixture, false);
    let pending = json!({"command":"multipart_fixture","action":"pending","owner":"101"});
    app.failure(json!({"command":"multipart_fixture","action":"pending","owner":"202"}));
    assert_eq!(
        app.ok(pending.clone()),
        json!([{"action":"move","message_id":4,
             "source_folder_id":null,"target_folder_id":10,"target_message_id":8}])
    );
    app.ok(targeted("move", 4, None));
    assert_eq!(app.ok(pending), json!([]));
    app.stop();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tdmp_stalled_protected_seek_aborts_on_lock_without_another_telegram_reply() {
    use std::time::Duration;
    let (fixture, mut app, request) = start(true);
    assert_eq!(app.ok(request), 4);
    let info = app.ok(json!({"command":"multipart_fixture","action":"stream"}));
    let url = format!(
        "{}/stream/home/4?token={}&credential={}",
        info["url"].as_str().unwrap(),
        info["token"].as_str().unwrap(),
        info["credential"].as_str().unwrap()
    );
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(30))
        .build()
        .unwrap();
    fixture.write("tdmp-hold", b"2");
    let mut response = client
        .get(&url)
        .header("Range", "bytes=131072-300000")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 206);
    assert!(response.chunk().await.unwrap().is_some());
    tokio::time::timeout(Duration::from_secs(10), async {
        while !fixture.path("tdmp-reached").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("The second slice was never requested");
    app.ok(json!({"command":"vault_lock"}));
    let result = tokio::time::timeout(Duration::from_secs(3), response.bytes()).await;
    std::fs::remove_file(fixture.path("tdmp-hold")).unwrap();
    assert!(result
        .expect("The stalled seek did not stop on vault lock")
        .is_err_and(|e| !e.is_timeout()));
    app.stop();
}
