use super::{Backend, Fixture};
use serde_json::{json, Value};
use std::{
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::Duration,
};

const PASS: &str = "public v3.9.8 vault fixture passphrase";
const LEGACY: [&str; 4] = [
    "telegram.session",
    "shares.db",
    "transfers.db",
    "encryption/vault.v2",
];

fn action(name: &str) -> Value {
    json!({"command":"profile_fixture","action":name})
}

fn targeted(name: &str, owner: &str) -> Value {
    json!({"command":"profile_fixture","action":name,"owner":owner})
}

pub(super) fn install_legacy() -> (Fixture, PathBuf) {
    let fixture = Fixture::new();
    fixture.write(".integration-home", b"");
    fixture.write(".fixture-profile-id", uuid::Uuid::new_v4().to_string());
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    app.ok(json!({"command":"integration_prepare"}));
    let root = PathBuf::from(app.ok(action("seed")).as_str().unwrap());
    app.stop();
    assert!(root.starts_with(fixture.0.canonicalize().unwrap()));
    fs::create_dir_all(root.join("encryption")).unwrap();
    let vectors = Path::new(env!("CARGO_MANIFEST_DIR")).join("test-support/crypto-vectors");
    fs::copy(
        vectors.join("v3.9.8-vault.bin"),
        root.join("encryption/vault.v2"),
    )
    .unwrap();
    fixture.write(
        "historic.tdenc",
        fs::read(vectors.join("v3.9.8-envelope.tdenc")).unwrap(),
    );
    fixture.write(".profiles-fixture", b"");
    assert!(!root.join("profiles.json").exists());
    (fixture, root)
}

fn decrypt(app: &mut Backend, fixture: &Fixture) {
    app.ok(json!({"command":"vault_unlock","passphrase":PASS}));
    app.ok(
        json!({"command":"read_envelope","source":"historic.tdenc","destination":"decoded.bin"}),
    );
    let expected: Vec<u8> = (0..1_048_593).map(|n| (n % 251) as u8).collect();
    assert_eq!(fixture.read("decoded.bin"), expected);
}

fn manifest(root: &Path) -> Value {
    serde_json::from_slice(
        &fs::read(root.join("profiles.json")).expect("Missing adopted profiles.json"),
    )
    .unwrap()
}

#[test]
fn removing_a_group_requires_the_correct_account_and_keeps_the_folder_across_restart() {
    let (fixture, _) = install_legacy();
    let mut app = Backend::start(&fixture.0);
    app.ok(action("boot"));
    assert_eq!(app.ok(action("folder_groups")), json!([[907, 3]]));
    app.failure(targeted("group_delete", "202"));
    assert_eq!(app.ok(action("folder_groups")), json!([[907, 3]]));
    app.ok(targeted("group_delete", "101"));
    assert_eq!(app.ok(action("folder_groups")), json!([[907, null]]));
    app.stop();

    let mut app = Backend::start(&fixture.0);
    app.ok(action("boot"));
    assert_eq!(app.ok(action("folder_groups")), json!([[907, null]]));
    let state = app.ok(action("snapshot"));
    assert_eq!(state["records"]["groups"], json!([]));
    assert_eq!(
        state["records"]["folder_metadata"],
        json!(["Private folder"])
    );
    assert_eq!(
        state["records"]["encrypted_files"],
        json!(["historic.tdenc"])
    );
    // A stale confirmation cannot report success after another removal.
    app.failure(targeted("group_delete", "101"));
    assert_eq!(app.ok(action("folder_groups")), json!([[907, null]]));
}

#[test]
fn profile_upgrade_adopts_legacy_paths_and_decrypts_existing_data_after_restart() {
    let (fixture, root) = install_legacy();
    let inodes = LEGACY.map(|f| fs::metadata(root.join(f)).unwrap().ino());
    let vault = fs::read(root.join(LEGACY[3])).unwrap();
    let mut app = Backend::start(&fixture.0);
    app.ok(action("boot"));
    decrypt(&mut app, &fixture);
    let json = manifest(&root);
    let primary = &json["profiles"][0];
    for (key, path) in [
        "session_rel_path",
        "shares_db_rel_path",
        "transfers_db_rel_path",
        "vault_rel_path",
    ]
    .into_iter()
    .zip(LEGACY)
    {
        assert_eq!(primary[key], path);
    }
    assert_eq!(
        fs::metadata(root.join("profiles.json")).unwrap().mode() & 0o777,
        0o600
    );
    app.stop();
    let mut app = Backend::start(&fixture.0);
    app.ok(action("boot"));
    assert_eq!(
        app.ok(action("list"))["profiles"].as_array().unwrap().len(),
        1
    );
    decrypt(&mut app, &fixture);
    assert_eq!(
        LEGACY.map(|f| fs::metadata(root.join(f)).unwrap().ino()),
        inodes
    );
    assert_eq!(fs::read(root.join(LEGACY[3])).unwrap(), vault);
    app.stop();
}

#[tokio::test]
async fn profile_switch_revokes_streams_and_swaps_every_owner_store() {
    let (fixture, root) = install_legacy();
    let mut app = Backend::start(&fixture.0);
    let boot = app.ok(action("boot"));
    decrypt(&mut app, &fixture);
    let prompt = app.ok(action("capture"));
    app.ok(
        json!({"command":"api_seed_catalog","folders":[{"id":null,"name":"Saved Messages"}],
        "files":[{"id":42,"name":"A-only file","size":4,"created":"2026-01-01T00:00:00Z"}]}),
    );
    let a = app.ok(action("snapshot"));
    assert_eq!(a["owner"], 101);
    assert_eq!(a["locked"], false);
    assert!(a["credential"].is_string());
    assert_eq!(a["jobs"][0]["id"], "profile-paused");
    assert_eq!(a["private"], "A");
    assert_eq!(a["produced"], true);
    assert_eq!(a["files"][0]["name"], "A-only file");
    for records in a["records"].as_object().unwrap().values() {
        assert_eq!(records.as_array().unwrap().len(), 1);
    }
    let loopback_client = || {
        reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap()
    };
    let client = loopback_client();
    let url = boot["url"].as_str().unwrap();
    let path = root.join("streaming/fmp4/101_0_42");
    fs::create_dir_all(&path).unwrap();
    // A sparse file exceeds loopback buffering so switch also exercises an
    // in-flight response. No Telegram traffic or real media is involved.
    let size = 128 * 1024 * 1024;
    fs::File::create(path.join("output.mp4"))
        .unwrap()
        .set_len(size)
        .unwrap();
    let media = format!(
        "{url}/fmp4/101_0_42/output.mp4?token={}",
        a["token"].as_str().unwrap()
    );
    let range = client
        .get(&media)
        .header("Range", "bytes=5-12")
        .send()
        .await
        .unwrap();
    assert_eq!(range.status(), 206);
    assert_eq!(range.bytes().await.unwrap().len(), 8);
    let mut streaming = client
        .get(&media)
        .timeout(Duration::from_secs(60))
        .send()
        .await
        .unwrap();
    assert_eq!(streaming.status(), 200);
    let mut delivered = streaming.chunk().await.unwrap().unwrap().len() as u64;

    assert_eq!(app.ok(action("credential")), "legacy-api-hash");
    app.ok(json!({"command":"vault_prepare_start","id":"outgoing","passphrase":PASS,"held":true}));
    app.ok(action("begin"));
    app.ok(action("save_credential"));
    app.ok(targeted("authenticate", "202"));
    assert_eq!(app.ok(action("credential")), "secondary-api-hash");
    fixture.write("prepare-outgoing.release", b"continue");
    assert!(app
        .failure(json!({"command":"vault_prepare_finish","id":"outgoing"}))
        .contains("VAULT_CHANGED"));
    assert_eq!(streaming.headers()["cache-control"], "private, no-store");
    loop {
        match streaming.chunk().await {
            Ok(Some(chunk)) => delivered += chunk.len() as u64,
            Ok(None) => break,
            Err(error) => {
                assert!(!error.is_timeout());
                break;
            }
        }
    }
    assert!(
        delivered < size,
        "stream continued after profile revocation"
    );
    let b = app.ok(action("snapshot"));
    assert_eq!(b["owner"], 202);
    assert_eq!(b["locked"], true);
    assert!(b["credential"].is_null() && b["private"].is_null());
    assert_eq!(b["jobs"], json!([]));
    assert_eq!(b["produced"], false);
    assert!(b["files"].is_null() || b["files"] == json!([]));
    for records in b["records"].as_object().unwrap().values() {
        assert_eq!(records, &json!([]));
    }
    assert!(app
        .failure(json!({"command":"validate_account"}))
        .contains("ACCOUNT_CHANGED"));
    assert_eq!(app.ok(json!({"command":"profile_fixture","action":"valid_capabilities","credential":a["credential"],"prompt":prompt})),json!([false,false]));
    assert_ne!(a["token"], b["token"]);
    // This URL doesn't encode the owner. 403 must come from revoking the
    // outgoing token rather than an owner-qualified file path.
    let raw = format!(
        "{url}/stream/home/42?token={}",
        a["token"].as_str().unwrap()
    );
    assert_eq!(client.get(raw).send().await.unwrap().status(), 403);
    assert_eq!(client.get(&media).send().await.unwrap().status(), 403);
    assert_eq!(
        client
            .get(format!("{url}/d/share-a"))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    app.failure(targeted("remove", "202"));
    app.ok(json!({"command":"vault_create","passphrase":"private profile B fixture passphrase"}));
    let secondary = root.join("profiles/202");
    assert_eq!(fs::metadata(&secondary).unwrap().mode() & 0o777, 0o700);
    for f in ["telegram.session", "shares.db", "transfers.db", "vault.v2"] {
        assert!(secondary.join(f).is_file());
    }

    app.ok(targeted("switch", "101"));
    assert_eq!(app.ok(action("credential")), "legacy-api-hash");
    let restored = app.ok(action("snapshot"));
    assert_eq!(restored["locked"], true);
    assert_eq!(restored["records"], a["records"]);
    assert_eq!(restored["jobs"][0]["id"], a["jobs"][0]["id"]);
    assert_eq!(restored["private"], "A");
    assert!(app
        .failure(json!({"command":"validate_account"}))
        .contains("ACCOUNT_CHANGED"));
    // Vault creation and the switch back can outlast the server's keep-alive
    // while this test thread is blocked. Probe the original URL on a fresh
    // connection so a stale pooled socket cannot mask the required 403.
    assert_eq!(
        loopback_client().get(&media).send().await.unwrap().status(),
        403
    );
    decrypt(&mut app, &fixture);
    app.ok(targeted("switch", "202"));
    app.stop();
    let mut app = Backend::start(&fixture.0);
    app.ok(action("boot"));
    assert_eq!(app.ok(action("snapshot"))["owner"], 202);
    app.failure(json!({"command":"vault_unlock","passphrase":PASS}));
    app.ok(json!({"command":"vault_unlock","passphrase":"private profile B fixture passphrase"}));
    app.ok(targeted("switch", "101"));
    app.ok(targeted("remove", "202"));
    assert!(!secondary.exists());
    assert!(root.join("workspace/202/workspace.db").is_file());
    decrypt(&mut app, &fixture);
    app.stop();
}

#[test]
fn profile_index_rejects_traversal_before_opening_databases() {
    let (fixture, root) = install_legacy();
    let mut app = Backend::start(&fixture.0);
    app.ok(action("boot"));
    app.stop();
    let original = manifest(&root);
    let escaped = root.parent().unwrap().join("escaped.db");
    for path in ["../escaped.db", escaped.to_str().unwrap()] {
        let mut invalid = original.clone();
        invalid["profiles"][0]["shares_db_rel_path"] = json!(path);
        fs::write(
            root.join("profiles.json"),
            serde_json::to_vec(&invalid).unwrap(),
        )
        .unwrap();
        let mut app = Backend::start(&fixture.0);
        app.failure(action("boot"));
        app.stop();
        assert!(!escaped.exists());
        assert_eq!(manifest(&root), invalid);
    }
}

#[test]
fn profile_duplicate_login_and_mismatched_session_leave_saved_accounts_intact() {
    let (fixture, root) = install_legacy();
    let mut app = Backend::start(&fixture.0);
    app.ok(action("boot"));
    let inode = fs::metadata(root.join("telegram.session")).unwrap().ino();
    app.ok(action("begin"));
    app.ok(action("save_credential"));
    app.failure(targeted("authenticate", "101"));
    app.failure(action("snapshot"));
    app.ok(targeted("switch", "101"));
    assert_eq!(
        fs::metadata(root.join("telegram.session")).unwrap().ino(),
        inode
    );
    assert_eq!(app.ok(action("credential")), "legacy-api-hash");
    assert_eq!(app.ok(action("snapshot"))["private"], "A");
    app.ok(action("begin"));
    app.ok(action("save_credential"));
    app.ok(targeted("authenticate", "202"));
    app.ok(targeted("switch", "101"));
    let b = root.join("profiles/202/telegram.session");
    let saved = root.join("saved-b.session");
    fs::rename(&b, &saved).unwrap();
    // A valid SQLite session with the wrong self peer must fail preflight.
    fs::copy(fixture.path("telegram.session"), &b).unwrap();
    let before = manifest(&root);
    app.failure(targeted("switch", "202"));
    assert_eq!(manifest(&root), before);
    fs::rename(&saved, &b).unwrap();
    // Exercise rollback after the DB and transfer store have already
    // swapped. The target's saved layout cannot be restored.
    let db = sqlite::open(root.join("workspace/202/workspace.db")).unwrap();
    db.execute("UPDATE workspace_records SET value='{}' WHERE kind='folder_layout'")
        .unwrap();
    let previous = app.ok(action("snapshot"));
    app.failure(targeted("switch", "202"));
    let restored = app.ok(action("snapshot"));
    assert_eq!(manifest(&root), before);
    assert_eq!(restored["owner"], 101);
    assert_eq!(restored["records"], previous["records"]);
    assert_eq!(restored["jobs"][0]["id"], "profile-paused");
    assert_ne!(restored["token"], previous["token"]);
    db.execute("DELETE FROM workspace_records WHERE kind='folder_layout'")
        .unwrap();
    drop(db);
    app.ok(targeted("switch", "202"));
    assert_eq!(app.ok(action("snapshot"))["owner"], 202);
    app.stop();
}

#[test]
fn profile_sign_out_preserves_other_sessions_and_retains_only_its_own_vault_on_reentry() {
    let (fixture, root) = install_legacy();
    let mut app = Backend::start(&fixture.0);
    app.ok(action("boot"));
    app.ok(action("begin"));
    app.ok(action("save_credential"));
    app.ok(targeted("authenticate", "202"));
    let pass = "secondary retained vault passphrase";
    app.ok(json!({"command":"vault_create","passphrase":pass}));
    let secondary = root.join("profiles/202");
    let vault = fs::read(secondary.join("vault.v2")).unwrap();
    app.ok(action("logout"));
    assert!(root.join("telegram.session").is_file());
    assert!(!secondary.join("telegram.session").exists());
    assert_eq!(fs::read(secondary.join("vault.v2")).unwrap(), vault);
    app.failure(action("snapshot"));
    app.stop();
    let mut app = Backend::start(&fixture.0);
    app.ok(action("boot"));
    app.failure(action("snapshot"));
    assert!(!secondary.join("telegram.session").exists());
    app.ok(targeted("switch", "101"));
    assert_eq!(app.ok(action("credential")), "legacy-api-hash");
    assert_eq!(app.ok(action("snapshot"))["owner"], 101);
    app.ok(action("begin"));
    app.ok(action("save_credential"));
    app.ok(targeted("authenticate", "202"));
    assert_eq!(app.ok(action("snapshot"))["owner"], 202);
    assert_eq!(fs::read(secondary.join("vault.v2")).unwrap(), vault);
    app.ok(json!({"command":"vault_unlock","passphrase":pass}));
    app.stop();
}

#[actix_web::test]
async fn profile_switch_and_removal_preserve_device_activation_and_recovery_receipt() {
    let (fixture, root) = install_legacy();
    let (token, port, server) = super::start_receipt_fixture(&fixture);
    actix_web::rt::task::spawn_blocking(move ||{
        // Use the real app data directory and the existing local checkout
        // service with its synthetic signing key and credential provider.
        for file in [super::RECEIPT_FILE,"fixture-verifier.pub"]{
            fs::copy(fixture.path(file),root.join(file)).unwrap();
        }
        let mut app=Backend::start(&fixture.0);
        app.ok(action("boot"));
        let poll=json!({"command":"supporter_local_receipt","action":"poll","integrationProfile":true,"port":port});
        assert_eq!(app.ok(poll),true);
        let entitlement=root.join(super::RECEIPT_FILE);
        let bytes=fs::read(&entitlement).unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap()["entitlement_token"],token);
        let receipt=json!({"command":"supporter_local_receipt","action":"read","integrationProfile":true});
        let original=app.ok(receipt.clone());
        assert_eq!(original["code"],super::RECEIPT_CODE);
        for request in [action("begin"),action("save_credential"),targeted("authenticate","202"),targeted("switch","101"),targeted("remove","202")] {
            app.ok(request);
            assert_eq!(app.ok(receipt.clone()),original);
            assert_eq!(fs::read(&entitlement).unwrap(),bytes);
            assert!(!root.join("profiles/202").join(super::RECEIPT_FILE).exists());
        }
        app.stop();
    }).await.unwrap();
    server.stop(true).await;
}

#[test]
fn profile_transition_refuses_settings_sync_before_any_backup_side_effect() {
    let (fixture, root) = install_legacy();
    let mut app = Backend::start(&fixture.0);
    app.ok(action("boot"));
    app.ok(action("begin"));
    app.ok(action("save_credential"));
    app.ok(targeted("authenticate", "202"));
    assert_eq!(app.ok(action("snapshot"))["owner"], 202);
    let id = root.join("settings-sync-device-id");
    assert!(!id.exists());
    let result = app.ok(targeted("switch_during_settings_sync", "101"));
    for command in ["upload", "download", "status"] {
        assert!(
            result[command]
                .as_str()
                .is_some_and(|message| message.starts_with("ACCOUNT_CHANGED:")),
            "{command} escaped the profile gate: {result}"
        );
    }
    assert!(!id.exists());
    assert_eq!(app.ok(action("snapshot"))["owner"], 101);
    assert_eq!(app.ok(action("credential")), "legacy-api-hash");
    app.stop();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recursive_rest_upload_batch_is_revoked_by_switch_back_and_server_restart() {
    let (fixture, _) = install_legacy();
    let mut app = Backend::start(&fixture.0);
    app.ok(action("boot"));
    let api =
        app.ok(json!({"command":"start_api","integrationProfile":true,"key":"batch-fixture"}));
    let url = api["url"].as_str().unwrap();
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();
    let batch = client
        .post(format!("{url}/api/v1/upload-batches"))
        .header("X-API-Key", "batch-fixture")
        .send()
        .await
        .unwrap();
    assert_eq!(batch.status(), 200);
    let token = batch.json::<Value>().await.unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(token.len(), 64);
    app.ok(action("begin"));
    app.ok(action("save_credential"));
    app.ok(targeted("authenticate", "202"));
    for owner in ["202", "101"] {
        if owner == "101" {
            app.ok(targeted("switch", "101"));
        }
        let response = client
            .post(format!("{url}/api/v1/files"))
            .header("X-API-Key", "batch-fixture")
            .header("X-Upload-Batch", &token)
            .header("content-type", "multipart/form-data; boundary=probe")
            .body("--probe--\r\n")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 409);
        assert_eq!(
            response.json::<Value>().await.unwrap()["error"]["code"],
            "ACCOUNT_CHANGED"
        );
    }
    app.stop();
    let mut app = Backend::start(&fixture.0);
    app.ok(action("boot"));
    let api =
        app.ok(json!({"command":"start_api","integrationProfile":true,"key":"batch-fixture"}));
    let url = api["url"].as_str().unwrap();
    let response = client
        .post(format!("{url}/api/v1/files"))
        .header("X-API-Key", "batch-fixture")
        .header("X-Upload-Batch", token)
        .header("content-type", "multipart/form-data; boundary=probe")
        .body("--probe--\r\n")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 409);
    app.stop();
}
