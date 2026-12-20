//! Production native commands and REST over loopback, with Telegram simulated.
use super::*;

const PASSWORD: &str = "synthetic vault passphrase";
const PAYLOAD: &[u8] = b"authenticated file contents";
const ALIAS: &str = "local-private-rename.txt";

fn action(name: &str) -> Value {
    json!({"command":"encrypted_move_fixture","action":name})
}
fn prepare(fixture: &Fixture) -> (Backend, String) {
    fixture.write(".integration-home", b"");
    fixture.write("plain.bin", PAYLOAD);
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    app.ok(json!({"command":"vault_create","passphrase":PASSWORD}));
    app.ok(json!({"command":"fixture_encrypt","source":"plain.bin","destination":"opaque.tdenc"}));
    let url = app.ok(action("prepare")).as_str().unwrap().to_owned();
    (app, url)
}
fn at(app: &mut Backend, kind: &str, folder: Option<i64>, id: i32) -> Value {
    let mut request = action(kind);
    request["folder"] = json!(folder);
    request["id"] = json!(id);
    app.ok(request)
}
fn protected(state: &Value, exists: bool) {
    for key in ["exists", "registered", "header"] {
        assert_eq!(state[key], exists, "{key}: {state}");
    }
    assert_eq!(state["hash"], false);
    if !exists {
        assert!(state["alias"].is_null());
    }
}
fn decrypted(app: &mut Backend, folder: i64, id: i32, expected: &str) {
    let result = at(app, "open", Some(folder), id);
    assert_eq!(result["caption"], "TDENC2");
    assert_eq!(result["plaintext"], json!(PAYLOAD));
    assert_eq!(result["name"], expected);
}

#[test]
fn locked_desktop_move_preserves_an_unlocked_local_alias_without_editing_the_caption() {
    let fixture = Fixture::new();
    let (mut app, _) = prepare(&fixture);
    let mut rename = action("rename");
    rename["name"] = json!(ALIAS);
    app.ok(rename.clone());
    let source = app.ok(action("snapshot"));
    assert!(!source["alias"].is_null());
    assert!(!source["alias"].to_string().contains(ALIAS));
    app.ok(json!({"command":"vault_lock"}));
    rename["name"] = json!("locked.txt");
    app.failure(rename);
    app.ok(action("move"));
    protected(&app.ok(action("snapshot")), false);
    let moved = at(&mut app, "snapshot", Some(10), 10);
    protected(&moved, true);
    assert_eq!(moved["verified"], 98765);
    assert_eq!(moved["alias"], source["alias"]);
    assert_eq!(at(&mut app, "open", Some(10), 10)["name"], "Encrypted file");
    app.ok(json!({"command":"vault_unlock","passphrase":PASSWORD}));
    decrypted(&mut app, 10, 10, ALIAS);
    app.ok(json!({"command":"encrypted_move_fixture","action":"fault","failure":"replaced"}));
    let error=app.failure(json!({"command":"encrypted_move_fixture","action":"rename","folder":10,"id":10,"name":ALIAS}));
    assert!(error.contains("protected document changed"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rest_bulk_and_patch_move_locked_files_but_never_publish_protected_names() {
    let fixture = Fixture::new();
    let (mut app, url) = prepare(&fixture);
    app.ok(json!({"command":"vault_lock"}));
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(15))
        .build()
        .unwrap();
    for body in [json!({"name":ALIAS}), json!({"name":ALIAS,"folder_id":10})] {
        let reply = client
            .patch(format!("{url}/1"))
            .header("X-API-Key", "move-fixture")
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(reply.status(), 409);
        assert_eq!(
            reply.json::<Value>().await.unwrap()["error"]["code"],
            "ENCRYPTED_UPDATE_UNAVAILABLE"
        );
    }
    let reply = client
        .post(format!("{url}/bulk"))
        .header("X-API-Key", "move-fixture")
        .json(&json!({"action":"move","file_ids":[1,2],"payload":{"folder_id":10}}))
        .send()
        .await
        .unwrap();
    assert_eq!(reply.status(), 200, "{}", reply.text().await.unwrap());
    for (old, new) in [(1, 10), (2, 11)] {
        protected(&at(&mut app, "snapshot", None, old), false);
        protected(&at(&mut app, "snapshot", Some(10), new), true);
    }
    let invalid=client.post(format!("{url}/bulk")).header("X-API-Key","move-fixture")
        .json(&json!({"action":"move","file_ids":[10],"folder_id":10,"payload":{"folder_id":"invalid"}})).send().await.unwrap();
    assert_eq!(invalid.status(), 400);
    let reply = client
        .patch(format!("{url}/10"))
        .header("X-API-Key", "move-fixture")
        .json(&json!({"source_folder_id":10,"folder_id":11}))
        .send()
        .await
        .unwrap();
    assert_eq!(reply.status(), 200, "{}", reply.text().await.unwrap());
    protected(&at(&mut app, "snapshot", Some(10), 10), false);
    let moved = at(&mut app, "snapshot", Some(11), 12);
    protected(&moved, true);
    assert_eq!(moved["verified"], 98765);
    app.ok(json!({"command":"vault_unlock","passphrase":PASSWORD}));
    decrypted(&mut app, 10, 11, "private-e2e-document.bin");
    decrypted(&mut app, 11, 12, "private-e2e-document.bin");
}

#[test]
fn unverified_forwards_and_failed_target_writes_never_attempt_source_deletion() {
    let fixture = Fixture::new();
    let (mut app, _) = prepare(&fixture);
    for fault in [
        "incomplete",
        "changed",
        "registry",
        "workspace",
        "delete",
        "survived",
    ] {
        app.ok(json!({"command":"encrypted_move_fixture","action":"fault","failure":fault}));
        app.failure(action("move"));
        let state = app.ok(action("snapshot"));
        protected(&state, true);
        assert_eq!(
            state["deletes"],
            match fault {
                "delete" => 1,
                "survived" => 2,
                _ => 0,
            },
            "{fault}"
        );
    }
    protected(&at(&mut app, "snapshot", Some(10), 13), true);
    decrypted(&mut app, 10, 13, "private-e2e-document.bin");
    protected(&at(&mut app, "snapshot", Some(10), 14), true);
}

#[test]
fn both_locations_must_still_identify_the_verified_document_before_delete() {
    let fixture = Fixture::new();
    let (mut app, _) = prepare(&fixture);
    app.ok(json!({"command":"vault_lock"}));
    for failure in [
        "destination_gone",
        "destination_replaced",
        "wrong_destination_peer",
        "wrong_source_peer",
    ] {
        app.ok(json!({"command":"encrypted_move_fixture","action":"fault","failure":failure}));
        let reply = app.request(action("move"));
        let original = app.ok(action("snapshot"));
        assert_eq!(original["deletes"], 0, "{failure}: {reply}");
        assert_eq!(reply["ok"], false, "{failure}");
        protected(&original, true);
    }
}

#[test]
fn silent_workspace_write_failures_keep_the_original_and_its_name() {
    let fixture = Fixture::new();
    let (mut app, _) = prepare(&fixture);
    let mut rename = action("rename");
    rename["name"] = json!(ALIAS);
    app.ok(rename);
    let source = app.ok(action("snapshot"));
    for failure in ["ignored_header", "ignored_alias"] {
        app.ok(json!({"command":"encrypted_move_fixture","action":"fault","failure":failure}));
        app.failure(action("move"));
        let original = app.ok(action("snapshot"));
        assert_eq!(original["deletes"], 0, "{failure}");
        assert_eq!(original, source);
    }
}

fn recreated_vault(fixture: &Fixture) -> Backend {
    let original = Fixture::new();
    let (mut old, _) = prepare(&original);
    old.ok(json!({"command":"vault_export","passphrase":"separate recovery password"}));
    fixture.write(".integration-home", b"");
    fixture.write("opaque.tdenc", original.read("opaque.tdenc"));
    fixture.write("recovery.bundle", original.read("recovery.bundle"));
    fixture.write("plain.bin", PAYLOAD);
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    app.ok(json!({"command":"vault_create","passphrase":PASSWORD}));
    assert_ne!(
        app.ok(json!({"command":"vault_identity"})),
        old.ok(json!({"command":"vault_identity"}))
    );
    app.ok(action("prepare"));
    app
}

fn install(app: &mut Backend, id: i32, mut options: Value) {
    options["command"] = json!("encrypted_move_fixture");
    options["action"] = json!("install_document");
    options["id"] = json!(id);
    app.ok(options);
}

#[test]
fn reinstalled_same_password_authenticates_only_matching_documents_in_a_large_folder() {
    let fixture = Fixture::new();
    let mut app = recreated_vault(&fixture);
    install(&mut app, 1, json!({"original":true,"count":110}));
    install(&mut app, 111, json!({"count":110}));
    let mut scan = action("scan");
    scan["count"] = json!(220);
    let first = app.ok(scan.clone());
    assert_eq!(first["probes"], 220);
    assert_eq!(first["files"].as_array().unwrap().len(), 220);
    for (index, row) in first["files"].as_array().unwrap().iter().enumerate() {
        if index < 110 {
            assert_eq!(row["encryption_state"], "encrypted_key_missing");
            assert_eq!(row["name"], "Encrypted file");
            assert!(row["file_ext"].is_null());
        } else {
            assert_eq!(row["encryption_state"], "encrypted_unlocked");
            assert_eq!(row["name"], "movie.mp4");
            assert_eq!(row["file_ext"], "mp4");
        }
    }
    app.ok(json!({"command":"vault_recover","passphrase":"separate recovery password","allowKeyReplacement":true}));
    let restored = app.ok(scan);
    assert_eq!(restored["probes"], 0);
    for (index, row) in restored["files"].as_array().unwrap().iter().enumerate() {
        if index < 110 {
            assert_eq!(row["encryption_state"], "encrypted_unlocked");
            assert_eq!(row["name"], "private-e2e-document.bin");
        } else {
            assert_eq!(row["encryption_state"], "encrypted_key_missing");
            assert_eq!(row["name"], "Encrypted file");
        }
    }
}

#[test]
fn changed_telegram_document_requires_new_header_even_when_the_name_is_public() {
    let fixture = Fixture::new();
    let (mut app, _) = prepare(&fixture);
    let mut rename = action("rename");
    rename["name"] = json!(ALIAS);
    app.ok(rename);
    assert_eq!(app.ok(action("scan"))["files"][0]["name"], ALIAS);
    for (options, expected) in [
        (
            json!({"metadata":"public","fault":"authentication"}),
            "encrypted_key_missing",
        ),
        (json!({"metadata":"invalid"}), "encrypted_metadata_invalid"),
        (json!({"fault":"magic"}), "encrypted_corrupt"),
        (
            json!({"fault":"unsupported"}),
            "encrypted_unsupported_version",
        ),
    ] {
        install(&mut app, 1, options);
        let row = &app.ok(action("scan"))["files"][0];
        assert_eq!(row["encryption_state"], expected);
        assert!(!row.to_string().contains(ALIAS));
    }
    install(&mut app, 1, json!({}));
    app.ok(json!({"command":"encrypted_move_fixture","action":"fault","failure":"offline"}));
    assert_eq!(
        app.ok(action("scan"))["files"][0]["encryption_state"],
        "encrypted_verifying"
    );
    app.ok(json!({"command":"encrypted_move_fixture","action":"fault","failure":""}));
    assert_eq!(app.ok(action("scan"))["files"][0]["name"], "movie.mp4");
}

#[cfg(unix)]
#[test]
fn desktop_info_and_download_follow_the_document_after_reinstall_and_recovery() {
    let fixture = Fixture::new();
    let mut app = recreated_vault(&fixture);
    app.ok(json!({"command":"integration_prepare"}));
    assert_eq!(app.ok(action("info"))["state"], "encrypted_key_missing");
    assert!(app
        .failure(action("download"))
        .contains("WRONG_KEY_OR_CORRUPT"));
    assert!(!fixture.path("result.bin").exists());
    install(
        &mut app,
        2,
        json!({"mode":"vault_and_passphrase","filePassphrase":"separate file password"}),
    );
    assert_eq!(at(&mut app, "info", None, 2)["state"], "encrypted_unlocked");
    app.ok(json!({"command":"vault_recover","passphrase":"separate recovery password","allowKeyReplacement":true}));
    assert_eq!(app.ok(action("info"))["state"], "encrypted_unlocked");
    app.ok(action("download"));
    assert_eq!(fixture.read("result.bin"), PAYLOAD);
    let alternate = at(&mut app, "info", None, 2);
    assert_eq!(alternate["state"], "encrypted_key_missing");
    assert_eq!(alternate["protection_mode"], "vault_and_passphrase");
    fixture.write("result.bin", b"prior file");
    let mut download = action("download");
    download["id"] = json!(2);
    download["filePassphrase"] = json!("different file password");
    app.failure(download.clone());
    assert_eq!(fixture.read("result.bin"), b"prior file");
    download["filePassphrase"] = json!("separate file password");
    app.ok(download);
    assert_eq!(fixture.read("result.bin"), PAYLOAD);
}

#[test]
fn ordinary_authenticated_download_revocation_and_damage_preserve_the_destination() {
    let fixture = Fixture::new();
    let (mut app, _) = prepare(&fixture);
    fixture.write("result.bin", b"prior file");
    install(&mut app, 1, json!({"fault":"body"}));
    assert_eq!(
        app.ok(action("scan"))["files"][0]["encryption_state"],
        "encrypted_unlocked"
    );
    app.failure(action("download"));
    assert_eq!(fixture.read("result.bin"), b"prior file");
    install(&mut app, 1, json!({}));
    for phase in ["lock_after_header", "lock_at_publish", "replace_at_publish"] {
        app.ok(json!({"command":"encrypted_move_fixture","action":"fault","failure":phase}));
        let result = app.request(action("download"));
        assert_eq!(
            fixture.read("result.bin"),
            b"prior file",
            "{phase}: {result}"
        );
        assert_eq!(result["ok"], false);
        assert!(
            result["error"].as_str().unwrap().contains("VAULT_LOCKED"),
            "{phase}: {result}"
        );
        assert!(!std::fs::read_dir(&fixture.0).unwrap().any(|entry| entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".tdpart")));
        if phase != "replace_at_publish" {
            app.ok(json!({"command":"vault_unlock","passphrase":PASSWORD}));
        }
    }
}

#[test]
fn ordinary_download_rejects_another_authentic_envelope_under_the_same_vault() {
    let fixture = Fixture::new();
    let (mut app, _) = prepare(&fixture);
    fixture.write("result.bin", b"prior file");
    install(&mut app, 1, json!({}));
    fixture.write("plain.bin", vec![b'x'; PAYLOAD.len()]);
    install(&mut app, 2, json!({}));
    assert_eq!(
        app.ok(action("scan"))["files"][0]["encryption_state"],
        "encrypted_unlocked"
    );
    app.ok(json!({"command":"encrypted_move_fixture","action":"fault","failure":"swapped_stream"}));
    let reply = app.request(action("download"));
    assert_eq!(fixture.read("result.bin"), b"prior file");
    assert_eq!(reply["ok"], false);
    app.ok(json!({"command":"encrypted_move_fixture","action":"fault","failure":""}));
    app.ok(action("download"));
    assert_eq!(fixture.read("result.bin"), PAYLOAD);
}

#[test]
fn ordinary_download_stops_on_account_change_at_publication() {
    let fixture = Fixture::new();
    let (mut app, _) = prepare(&fixture);
    fixture.write("result.bin", b"prior file");
    app.ok(
        json!({"command":"encrypted_move_fixture","action":"fault","failure":"owner_at_publish"}),
    );
    assert!(app.failure(action("download")).contains("ACCOUNT_CHANGED"));
    assert_eq!(fixture.read("result.bin"), b"prior file");
    assert!(!std::fs::read_dir(&fixture.0).unwrap().any(|entry| entry
        .unwrap()
        .file_name()
        .to_string_lossy()
        .ends_with(".tdpart")));
}

#[test]
fn file_passphrase_download_without_a_vault_honors_revocation_before_publication() {
    let fixture = Fixture::new();
    let (mut app, _) = prepare(&fixture);
    app.ok(json!({"command":"vault_lock"}));
    install(
        &mut app,
        1,
        json!({"mode":"passphrase","filePassphrase":"separate file password"}),
    );
    assert_eq!(
        app.ok(action("scan"))["files"][0]["encryption_state"],
        "encrypted_locked"
    );
    let mut request = action("download");
    request["filePassphrase"] = json!("separate file password");
    app.ok(
        json!({"command":"encrypted_move_fixture","action":"fault","failure":"lock_at_publish"}),
    );
    assert!(app.failure(request.clone()).contains("VAULT_LOCKED"));
    assert!(!fixture.path("result.bin").exists());
    app.ok(json!({"command":"encrypted_move_fixture","action":"fault","failure":""}));
    app.ok(request);
    assert_eq!(fixture.read("result.bin"), PAYLOAD);
}

#[cfg(unix)]
#[test]
fn opening_a_delayed_header_stops_waiting_and_can_retry() {
    let fixture = Fixture::new();
    let (mut app, _) = prepare(&fixture);
    app.ok(json!({"command":"integration_prepare"}));
    install(&mut app, 1, json!({}));
    app.ok(json!({"command":"encrypted_move_fixture","action":"fault","failure":"delayed"}));
    let start = std::time::Instant::now();
    let reply = app.request_before(action("info"), Duration::from_secs(12));
    assert!(start.elapsed() >= Duration::from_secs(4));
    assert!(reply["error"]
        .as_str()
        .unwrap()
        .starts_with("[ENCRYPTED_HEADER_PENDING]"));
    app.ok(json!({"command":"encrypted_move_fixture","action":"fault","failure":""}));
    assert_eq!(app.ok(action("info"))["state"], "encrypted_unlocked");
}

#[test]
fn one_header_wait_defers_the_rest_of_the_scan_but_keeps_cached_names_available() {
    let fixture = Fixture::new();
    let (mut app, _) = prepare(&fixture);
    install(&mut app, 1, json!({"count":5}));
    let mut last = action("scan");
    last["id"] = json!(5);
    assert_eq!(app.ok(last)["probes"], 1);
    let now = 1_900_000_000_000_i64;
    app.ok(json!({"command":"encrypted_move_fixture","action":"clock","now":now}));
    app.ok(json!({"command":"encrypted_move_fixture","action":"fault","failure":"header_wait"}));
    let mut scan = action("scan");
    scan["count"] = json!(5);
    let first = app.ok(scan.clone());
    assert_eq!(first["probes"], 1);
    assert_eq!(first["files"][0]["encryption_state"], "encrypted_verifying");
    assert_eq!(first["files"][4]["name"], "movie.mp4");
    app.ok(json!({"command":"encrypted_move_fixture","action":"fault","failure":""}));
    app.ok(json!({"command":"encrypted_move_fixture","action":"clock","now":now+6_999_999}));
    assert_eq!(app.ok(scan.clone())["probes"], 0);
    app.ok(json!({"command":"encrypted_move_fixture","action":"clock","now":now+7_010_000}));
    assert_eq!(app.ok(scan)["probes"], 4);
}

#[cfg(unix)]
#[test]
fn a_download_wait_seen_while_opening_a_file_survives_refresh() {
    let fixture = Fixture::new();
    let (mut app, _) = prepare(&fixture);
    app.ok(json!({"command":"integration_prepare"}));
    // The file-info IPC resolves Tauri's account-scoped data directory. Warm
    // the second header there, independently of the driver's original profile.
    assert_eq!(at(&mut app, "info", None, 2)["state"], "encrypted_unlocked");
    install(&mut app, 1, json!({}));
    app.ok(json!({"command":"encrypted_move_fixture","action":"fault","failure":"header_wait"}));
    assert!(app
        .failure(action("info"))
        .starts_with("[ENCRYPTED_HEADER_PENDING]"));
    app.ok(json!({"command":"encrypted_move_fixture","action":"fault","failure":""}));
    let mut scan = action("scan");
    scan["integrationProfile"] = json!(true);
    let refreshed = app.ok(scan);
    assert_eq!(refreshed["probes"], 0);
    assert_eq!(
        refreshed["files"][0]["encryption_state"],
        "encrypted_verifying"
    );
    assert_eq!(at(&mut app, "info", None, 2)["state"], "encrypted_unlocked");
    assert_eq!(app.ok(action("scan"))["probes"], 1);
}

#[test]
fn delayed_headers_respect_the_listing_budget_and_keep_cached_rows_visible() {
    let fixture = Fixture::new();
    let (mut app, _) = prepare(&fixture);
    install(&mut app, 1, json!({"count":6}));
    let mut last = action("scan");
    last["id"] = json!(6);
    assert_eq!(app.ok(last)["probes"], 1);
    app.ok(json!({"command":"encrypted_move_fixture","action":"fault","failure":"delayed"}));
    let mut scan = action("scan");
    scan["count"] = json!(6);
    let start = std::time::Instant::now();
    let reply = app.ok_before(scan.clone(), Duration::from_secs(25));
    assert!(start.elapsed() >= Duration::from_secs(14));
    assert_eq!(reply["probes"], 3);
    for row in &reply["files"].as_array().unwrap()[..5] {
        assert_eq!(row["encryption_state"], "encrypted_verifying");
        assert_eq!(row["name"], "Encrypted file");
    }
    assert_eq!(reply["files"][5]["name"], "movie.mp4");
    app.ok(json!({"command":"encrypted_move_fixture","action":"fault","failure":""}));
    let retry = app.ok(scan);
    assert_eq!(retry["probes"], 5);
    assert!(retry["files"]
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["encryption_state"] == "encrypted_unlocked"));
}

#[cfg(unix)]
#[test]
fn unavailable_or_invalid_file_info_never_supplies_an_unverified_credential() {
    let fixture = Fixture::new();
    let (mut app, _) = prepare(&fixture);
    app.ok(json!({"command":"integration_prepare"}));
    install(&mut app, 1, json!({"metadata":"invalid"}));
    assert_eq!(
        app.ok(action("info"))["state"],
        "encrypted_metadata_invalid"
    );
    install(&mut app, 1, json!({"fault":"unsupported"}));
    assert!(app
        .failure(action("info"))
        .starts_with("[ENCRYPTED_UNSUPPORTED_VERSION]"));
    install(&mut app, 1, json!({"fault":"magic"}));
    assert!(app
        .failure(action("info"))
        .starts_with("[ENCRYPTED_HEADER_INVALID]"));
    install(&mut app, 1, json!({}));
    app.ok(json!({"command":"encrypted_move_fixture","action":"fault","failure":"offline"}));
    assert!(app
        .failure(action("info"))
        .starts_with("[ENCRYPTED_HEADER_PENDING]"));
    app.ok(json!({"command":"encrypted_move_fixture","action":"fault","failure":""}));
    assert_eq!(app.ok(action("info"))["state"], "encrypted_unlocked");
}

#[test]
fn a_paused_protected_download_rejects_a_plaintext_replacement_in_the_same_message() {
    let fixture = Fixture::new();
    let (mut app, _) = prepare(&fixture);
    app.ok(json!({"command":"integration_prepare"}));
    let info = app.ok(action("info"));
    assert_eq!(info["state"], "encrypted_unlocked");
    fixture.write("result.bin", b"previous private file");
    let mut enqueue = action("enqueue_download");
    enqueue["mode"] = info["protection_mode"].clone();
    assert_eq!(app.ok(enqueue), "paused");
    app.ok(json!({"command":"encrypted_move_fixture","action":"fault","failure":"replaced"}));
    let job = app.ok(action("resume_download"));
    assert_eq!(job["status"], "failed", "{job}");
    assert!(
        job["error"]
            .as_str()
            .unwrap()
            .contains("WRONG_KEY_OR_CORRUPT"),
        "{job}"
    );
    assert_eq!(fixture.read("result.bin"), b"previous private file");
    assert_eq!(app.ok(json!({"command":"bandwidth_read"}))["down_bytes"], 0);
    app.stop();
}

#[test]
fn a_missing_alternate_credential_is_recoverable_after_replacing_the_open_vault() {
    let fixture = Fixture::new();
    let mut app = recreated_vault(&fixture);
    app.ok(json!({"command":"integration_prepare"}));
    install(
        &mut app,
        2,
        json!({"mode":"vault_and_passphrase","filePassphrase":"separate file password"}),
    );
    app.ok(json!({"command":"vault_recover","passphrase":"separate recovery password","allowKeyReplacement":true}));
    let mut download = action("download");
    download["id"] = json!(2);
    assert!(app.failure(download.clone()).contains("KEY_REQUIRED"));
    download["filePassphrase"] = json!("wrong alternate credential");
    assert!(app
        .failure(download.clone())
        .contains("WRONG_KEY_OR_CORRUPT"));
    download["filePassphrase"] = json!("separate file password");
    app.ok(download);
    assert_eq!(fixture.read("result.bin"), PAYLOAD);
    app.stop();
}

#[test]
fn sync_cannot_treat_a_mismatched_envelope_as_an_unmapped_document() {
    let fixture = Fixture::new();
    let mut app = recreated_vault(&fixture);
    let pair = app.ok(json!({"command":"sync_seed_pair","folder":"library"}))["pairId"].clone();
    let mut item = telegram_file(
        71,
        Some("opaque.tdenc"),
        "TDENC2",
        fixture.read("opaque.tdenc").len() as u64,
    );
    item["envelope"] = json!("opaque.tdenc");
    let cycle = json!({"command":"sync_cycle","pairId":pair,"remoteFiles":[item]});
    let before = app.request(cycle.clone());
    assert_eq!(before["ok"], false, "{before}");
    assert!(before["error"]
        .as_str()
        .unwrap()
        .contains("WRONG_KEY_OR_CORRUPT"));
    assert_eq!(
        app.ok(json!({"command":"sync_state","pairId":pair})),
        json!([])
    );
    app.ok(json!({"command":"vault_recover","passphrase":"separate recovery password","allowKeyReplacement":true}));
    let outcome = app.ok(cycle);
    assert_eq!(outcome["remoteFiles"], 0);
    assert_eq!(outcome["operations"], json!([]));
    app.stop();
}

#[test]
fn a_download_selected_before_an_edit_rejects_another_valid_same_vault_document() {
    let fixture = Fixture::new();
    let (mut app, _) = prepare(&fixture);
    app.ok(json!({"command":"integration_prepare"}));
    let info = app.ok(action("info"));
    assert_eq!(info["state"], "encrypted_unlocked");
    fixture.write("result.bin", b"preserved");
    let mut enqueue = action("enqueue_download");
    enqueue["mode"] = info["protection_mode"].clone();
    enqueue["expectedIdentity"] = info["document_identity"].clone();
    assert_eq!(app.ok(enqueue), "paused");
    fixture.write("plain.bin", vec![b'x'; PAYLOAD.len()]);
    install(&mut app, 1, json!({}));
    assert_eq!(app.ok(action("info"))["state"], "encrypted_unlocked");
    let job = app.ok(action("resume_download"));
    assert_eq!(job["status"], "failed", "{job}");
    assert!(
        job["error"]
            .as_str()
            .unwrap()
            .contains("WRONG_KEY_OR_CORRUPT"),
        "{job}"
    );
    assert_eq!(fixture.read("result.bin"), b"preserved");
    assert_eq!(app.ok(json!({"command":"bandwidth_read"}))["down_bytes"], 0);
    app.stop();
}
