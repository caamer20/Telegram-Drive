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
