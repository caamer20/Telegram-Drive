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
