//! Verified native downloads and personal copies of one virtual file.
use super::{
    multipart::{prepare, upload},
    *,
};

fn cmd(action: &str, id: i32) -> Value {
    json!({"command":"multipart_fixture","action":action,"id":id})
}

const WAIT_START: i64 = 1_900_000_000_000;

fn set_time(app: &mut Backend, offset: i64) {
    app.ok(json!({"command":"multipart_fixture","action":"clock","now":WAIT_START+offset}));
}

#[test]
fn multipart_wait_stops_manifest_probes_and_reference_batches_without_exposing_slices() {
    for fault in ["wait_probe", "wait_reference"] {
        let fixture = Fixture::new();
        fixture.write("one.bin", synthetic_bytes(700 * 1024, 31));
        fixture.write("two.bin", synthetic_bytes(700 * 1024, 43));
        let (mut app, _) = prepare(&fixture);
        set_time(&mut app, 0);
        app.ok(json!({"command":"vault_create","passphrase":"synthetic vault password"}));
        assert_eq!(app.ok(upload("one.bin", true)), 4);
        assert_eq!(app.ok(upload("two.bin", true)), 8);
        app.ok(cmd("read_events", 0));
        let mut list = cmd("list", 0);
        list["fault"] = json!(fault);
        let reply = app.ok(list);
        let rows = reply["files"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        let events = app.ok(cmd("read_events", 0));
        let expected_calls = if fault == "wait_probe" { 1 } else { 2 };
        assert_eq!(
            events.as_array().unwrap().len(),
            expected_calls,
            "{fault}: {events}"
        );
        for row in rows {
            assert_eq!(row["encryption_state"], "encrypted_verifying");
            assert_eq!(row["is_multipart"], true);
            assert!(row["part_count"].is_null());
            assert!(!row["name"].as_str().unwrap().contains(".bin"));
        }
        set_time(&mut app, 7_199_999);
        assert_eq!(app.ok(cmd("list", 0))["files"].as_array().unwrap().len(), 2);
        assert_eq!(app.ok(cmd("read_events", 0)), json!([]));
        set_time(&mut app, 7_210_000);
        let files = app.ok(cmd("list", 0))["files"].clone();
        assert_eq!(files.as_array().unwrap().len(), 2);
        assert!(files
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["encryption_state"] == "encrypted_unlocked"));
    }
}

#[test]
fn multipart_active_download_obeys_a_sibling_wait_before_issuing_any_more_slice_reads() {
    let fixture = Fixture::new();
    let bytes = synthetic_bytes(700 * 1024, 37);
    fixture.write("one.bin", &bytes);
    fixture.write("download.bin", b"original");
    let (mut app, _) = prepare(&fixture);
    set_time(&mut app, 0);
    assert_eq!(app.ok(upload("one.bin", false)), 4);
    app.ok(cmd("read_events", 0));
    fixture.write("tdmp-hold", b"1");
    let mut download = cmd("download", 4);
    download["revoke"] = json!("sibling_wait");
    let reply = app.request(download);
    let reads = app.ok(cmd("read_events", 0));
    assert_eq!(
        reads.as_array().unwrap().last().unwrap(),
        &json!(["body", 1]),
        "{reads}"
    );
    assert_eq!(reply["ok"], false);
    assert!(reply["error"]
        .as_str()
        .unwrap()
        .contains("TELEGRAM_COOLDOWN"));
    assert_eq!(fixture.read("download.bin"), b"original");
    assert!(!std::fs::read_dir(&fixture.0)
        .unwrap()
        .flatten()
        .any(|p| p.path().extension().is_some_and(|ext| ext == "tdpart")));
    set_time(&mut app, 7_210_000);
    app.ok(cmd("download", 4));
    assert!(fixture.read("download.bin") == bytes);
}

#[test]
fn multipart_body_rpc_wait_blocks_an_independent_manifest_read_until_the_deadline() {
    let fixture = Fixture::new();
    fixture.write("one.bin", synthetic_bytes(700 * 1024, 37));
    let (mut app, _) = prepare(&fixture);
    set_time(&mut app, 0);
    assert_eq!(app.ok(upload("one.bin", false)), 4);
    let mut download = cmd("download", 4);
    download["fault"] = json!("wait_body");
    let error = app.failure(download);
    assert!(error.contains("TELEGRAM_COOLDOWN"), "{error}");
    app.ok(cmd("read_events", 0));
    assert_eq!(
        app.ok(cmd("list", 0))["files"][0]["encryption_state"],
        "encrypted_verifying"
    );
    assert_eq!(app.ok(cmd("read_events", 0)), json!([]));
    assert!(!fixture.path("download.bin").exists());
    set_time(&mut app, 7_210_000);
    assert_eq!(
        app.ok(cmd("list", 0))["files"][0]["encryption_state"],
        "plain"
    );
}
fn registrations(root: &Path) -> usize {
    let db = sqlite::open(root.join("workspace/101/workspace.db")).unwrap();
    let mut count = db
        .prepare("SELECT count(*) FROM workspace_records WHERE kind='external-produced-v1'")
        .unwrap();
    count.next().unwrap();
    count.read::<i64, _>(0).unwrap() as usize
}

fn check_copy(encrypted: bool) {
    let fixture = Fixture::new();
    let source = synthetic_bytes(700 * 1024, 29);
    fixture.write("document.bin", &source);
    let (mut app, meta) = prepare(&fixture);
    if encrypted {
        app.ok(json!({"command":"vault_create","passphrase":"synthetic vault password"}));
    }
    assert_eq!(app.ok(upload("document.bin", encrypted)), 4);
    let root = Path::new(meta["root"].as_str().unwrap());
    app.ok(cmd("list", 4));
    let mut export = cmd("export", 4);
    if encrypted {
        app.ok(json!({"command":"vault_lock"}));
        assert_eq!(app.ok(cmd("encryption", 4))["state"], "encrypted_locked");
        app.failure(cmd("download", 4));
        app.ok(json!({"command":"vault_unlock","passphrase":"synthetic vault password"}));
        assert!(app.failure(export.clone()).contains("CONSENT"));
        export["consent"] = json!(true);
    }
    let original = registrations(root);
    app.ok(cmd("cancel_download", 4));
    assert!(app.failure(cmd("download", 4)).contains("cancelled"));
    assert!(!fixture.path("download.bin").exists());
    fixture.write("download.bin", b"previous contents");
    app.failure(cmd("download", 1));
    let row = app.ok(cmd("snapshot", 4))["rows"][1].clone();
    let remote = format!("synthetic-telegram/document-{}", row["document"]);
    let mut bytes = fixture.read(&remote);
    *bytes.last_mut().unwrap() ^= 1;
    fixture.write(&remote, &bytes);
    app.failure(cmd("download", 4));
    app.failure(export.clone());
    assert_eq!(fixture.read("download.bin"), b"previous contents");
    assert_eq!(registrations(root), original);
    assert!(std::fs::read_dir(fixture.path("exports"))
        .unwrap()
        .next()
        .is_none());
    assert!(!std::fs::read_dir(&fixture.0)
        .unwrap()
        .flatten()
        .any(|p| p.path().extension().is_some_and(|ext| ext == "tdpart")));
    *bytes.last_mut().unwrap() ^= 1;
    fixture.write(&remote, &bytes);
    if !encrypted {
        // All slice digests still match. Only the ordered, whole-file hash
        // is wrong, and neither kind of publication may pass.
        let row = app.ok(cmd("snapshot", 4))["rows"][3].clone();
        let path = format!("synthetic-telegram/document-{}", row["document"]);
        let original = fixture.read(&path);
        let payload: Value = serde_json::from_slice(&original).unwrap();
        let old = payload["full_sha256"].as_str().unwrap();
        let changed = String::from_utf8(original.clone())
            .unwrap()
            .replace(old, &"0".repeat(64));
        fixture.write(&path, changed.as_bytes());
        app.failure(cmd("download", 4));
        app.failure(export.clone());
        assert_eq!(fixture.read("download.bin"), b"previous contents");
        fixture.write(&path, original);
    }
    let mut skip = cmd("download", 4);
    skip["policy"] = json!("skip");
    assert_eq!(app.ok(skip)["outcome"], "skipped");
    assert_eq!(registrations(root), original);
    assert_eq!(fixture.read("download.bin"), b"previous contents");
    assert_eq!(app.ok(cmd("download", 4))["outcome"], "saved");
    assert!(fixture.read("download.bin") == source);
    assert_eq!(registrations(root), original + 1);
    let result = app.ok(export);
    assert_eq!(result["verified"][0]["status"], "verified");
    let manifest = Path::new(result["path"].as_str().unwrap());
    let copy = manifest
        .parent()
        .unwrap()
        .join(result["verified"][0]["file"].as_str().unwrap());
    assert!(std::fs::read(copy).unwrap() == source);
    assert_eq!(registrations(root), original + 2);
}

#[test]
fn tdmp1_plain_download_and_export_verify_before_any_publication() {
    check_copy(false);
}
#[test]
fn tdmp1_protected_download_and_export_verify_before_any_publication() {
    check_copy(true);
}

#[test]
fn tdmp1_standalone_passphrase_download_and_consented_export() {
    let fixture = Fixture::new();
    let bytes = synthetic_bytes(700 * 1024, 71);
    fixture.write("private.bin", &bytes);
    let (mut app, _) = prepare(&fixture);
    let mut input = upload("private.bin", true);
    input["mode"] = json!("passphrase");
    input["prompt"] = json!("synthetic file secret");
    app.ok(input.clone());
    app.ok(cmd("list", 4));
    assert_eq!(
        app.ok(cmd("encryption", 4))["protection_mode"],
        "passphrase"
    );
    let mut request = cmd("download", 4);
    request["prompt"] = json!("incorrect passphrase");
    app.failure(request.clone());
    assert!(!fixture.path("download.bin").exists());
    request["prompt"] = input["prompt"].clone();
    app.ok(request.clone());
    assert!(fixture.read("download.bin") == bytes);
    request["action"] = json!("export");
    request["consent"] = json!(true);
    assert_eq!(app.ok(request)["verified"][0]["status"], "verified");
}

#[test]
fn tdmp1_stalled_read_drops_plaintext_on_lock_or_cancel_before_remote_release() {
    let fixture = Fixture::new();
    fixture.write("private.bin", synthetic_bytes(700 * 1024, 51));
    let (mut app, meta) = prepare(&fixture);
    app.ok(json!({"command":"vault_create","passphrase":"synthetic vault password"}));
    app.ok(upload("private.bin", true));
    let root = Path::new(meta["root"].as_str().unwrap());
    app.ok(cmd("list", 4));
    let before = registrations(root);
    for (revoke, expected) in [("cancel", "cancelled"), ("lock", "VAULT_LOCKED")] {
        fixture.write("tdmp-hold", b"2");
        let mut request = cmd("download", 4);
        request["revoke"] = json!(revoke);
        let error = app.failure(request);
        assert!(error.contains(expected), "{error}");
        assert_eq!(fixture.read("tdmp-reached"), b"2");
        assert!(!fixture.path("download.bin").exists());
        assert_eq!(registrations(root), before);
        assert!(!std::fs::read_dir(&fixture.0)
            .unwrap()
            .flatten()
            .any(|p| p.path().extension().is_some_and(|ext| ext == "tdpart")));
        std::fs::remove_file(fixture.path("tdmp-hold")).unwrap();
        std::fs::remove_file(fixture.path("tdmp-reached")).unwrap();
    }
}
