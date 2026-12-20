use super::{dav_propfind, Backend, Fixture};
use serde_json::json;
use std::{fs, time::Duration};

const PASS: &str = "synthetic WebDAV vault passphrase";

async fn put(client: &reqwest::Client, root: &str, folder: &str) -> u16 {
    client
        .put(format!("{root}/{folder}/new.bin"))
        .body("staged payload")
        .send()
        .await
        .unwrap()
        .status()
        .as_u16()
}

fn wait_drive() -> (Fixture, Backend, reqwest::Client, String) {
    let (fixture, mut app, _, mut seed) = encrypted_drive();
    seed["folders"] = json!([{"id":null,"name":"Saved Messages"},{"id":10,"name":"Other"}]);
    app.ok(seed);
    let token = "d".repeat(64);
    let start = json!({"command":"start_webdav","token":token,"writeEnabled":true,
        "catalogFixture":true,"encryptedFixture":true,"exposeUnlockedEncrypted":true});
    let root = format!("{}/dav/{token}", app.ok(start)["url"].as_str().unwrap());
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .no_proxy()
        .build()
        .unwrap();
    (fixture, app, client, root)
}

const DAV_CLOCK: i64 = 1_900_000_000_000;
const SAVED: &str = "Saved%20Messages";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn webdav_put_honors_media_wait_without_replaying_the_part_or_blocking_reads() {
    let (fixture, mut app, client, root) = wait_drive();
    app.ok(json!({"command":"dav_wait","now":DAV_CLOCK,"stage":"part","error":"FLOOD_PREMIUM_WAIT_7400"}));
    assert_eq!(put(&client, &root, SAVED).await, 502);
    let snapshot = app.ok(json!({"command":"dav_wait"}));
    assert_eq!(
        snapshot["calls"],
        json!([["peer", DAV_CLOCK], ["part", DAV_CLOCK]])
    );
    assert_eq!(snapshot["sent"], 0);
    let until = snapshot["waits"]["upload"].as_i64().unwrap();
    assert!(until >= DAV_CLOCK + 7_400_000);
    app.ok(json!({"command":"dav_wait","now":until-1}));
    assert_eq!(put(&client, &root, "Other").await, 502);
    assert_eq!(
        app.ok(json!({"command":"dav_wait"}))["calls"],
        snapshot["calls"]
    );
    let download = client
        .get(format!("{root}/{SAVED}/private-e2e-document.bin"))
        .header("Range", "bytes=0-5")
        .send()
        .await
        .unwrap();
    assert_eq!(download.status(), 206);
    assert_eq!(&download.bytes().await.unwrap()[..], &[0, 1, 2, 3, 4, 5]);
    app.ok(json!({"command":"dav_wait","now":until}));
    assert_eq!(put(&client, &root, SAVED).await, 201);
    assert_eq!(app.ok(json!({"command":"dav_wait"}))["sent"], 1);
    app.stop();
    assert_eq!(
        fs::read_dir(fixture.path("webdav-staging"))
            .unwrap()
            .count(),
        0
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn webdav_put_limits_slow_mode_to_the_destination_and_never_replays_an_uncertain_send() {
    let (_fixture, mut app, client, root) = wait_drive();
    app.ok(
        json!({"command":"dav_wait","now":DAV_CLOCK,"stage":"send","error":"SLOWMODE_WAIT_105"}),
    );
    assert_eq!(put(&client, &root, SAVED).await, 502);
    let snapshot = app.ok(json!({"command":"dav_wait"}));
    assert_eq!(snapshot["calls"].as_array().unwrap().len(), 3);
    let until = snapshot["waits"]["saved"].as_i64().unwrap();
    assert!(until >= DAV_CLOCK + 105_000);
    // A rejected send invalidates this folder. Supply the next complete
    // remote listing so a subsequent PUT can reconcile the destination.
    app.ok(json!({"command":"api_seed_catalog","folders":[
        {"id":null,"name":"Saved Messages"},{"id":10,"name":"Other"}
    ],"files":[]}));
    assert_eq!(put(&client, &root, SAVED).await, 502);
    assert_eq!(
        app.ok(json!({"command":"dav_wait"}))["calls"],
        snapshot["calls"]
    );
    assert_eq!(put(&client, &root, "Other").await, 201);
    app.ok(json!({"command":"dav_wait","now":until,"stage":"send","error":"dropped"}));
    assert_eq!(put(&client, &root, SAVED).await, 502);
    let snapshot = app.ok(json!({"command":"dav_wait"}));
    assert_eq!(snapshot["sent"], 1);
    assert_eq!(snapshot["calls"].as_array().unwrap().len(), 9, "{snapshot}");
    assert_eq!(snapshot["calls"][8], json!(["send", until]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn webdav_download_wait_blocks_new_remote_gets_but_permits_a_put() {
    let (_fixture, mut app, client, root) = wait_drive();
    let folder = format!("{root}/{SAVED}/");
    assert_eq!(dav_propfind(&client, &folder).await.0, 207);
    app.ok(json!({"command":"dav_wait","now":DAV_CLOCK,"stage":"get","error":"FLOOD_PREMIUM_WAIT_7444"}));
    let get = || {
        client
            .get(format!("{folder}private-e2e-document.bin"))
            .header("Range", "bytes=0-5")
            .send()
    };
    assert_eq!(get().await.unwrap().status(), 502);
    let snapshot = app.ok(json!({"command":"dav_wait"}));
    let until = snapshot["waits"]["download"].as_i64().unwrap();
    assert!(until >= DAV_CLOCK + 7_444_000);
    assert_eq!(get().await.unwrap().status(), 502);
    assert_eq!(put(&client, &root, "Other").await, 201);
    app.ok(json!({"command":"dav_wait","now":until}));
    assert_eq!(get().await.unwrap().status(), 206);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn webdav_peer_wait_survives_a_server_restart_and_defers_the_whole_account() {
    let (_fixture, mut app, client, root) = wait_drive();
    app.ok(json!({"command":"dav_wait","now":DAV_CLOCK,"stage":"peer","error":"FLOOD_WAIT_99999"}));
    assert_eq!(put(&client, &root, SAVED).await, 502);
    let snapshot = app.ok(json!({"command":"dav_wait"}));
    assert_eq!(snapshot["calls"], json!([["peer", DAV_CLOCK]]));
    let until = snapshot["waits"]["account"].as_i64().unwrap();
    assert!(until >= DAV_CLOCK + 99_999_000);
    let token = "e".repeat(64);
    let url = app.ok(
        json!({"command":"start_webdav","token":token,"writeEnabled":true,
        "catalogFixture":true,"encryptedFixture":true}),
    );
    let root = format!("{}/dav/{token}", url["url"].as_str().unwrap());
    assert_eq!(put(&client, &root, "Other").await, 502);
    assert_eq!(
        app.ok(json!({"command":"dav_wait"}))["calls"],
        snapshot["calls"]
    );
    app.ok(json!({"command":"dav_wait","now":until}));
    assert_eq!(put(&client, &root, "Other").await, 201);
}
fn encrypted_drive() -> (Fixture, Backend, Vec<u8>, serde_json::Value) {
    let fixture = Fixture::new();
    fixture.write(".integration-home", b"");
    let mut app = Backend::start(&fixture.0);
    let pass = PASS;
    app.ok(json!({"command":"seed_account","owner":101}));
    app.ok(json!({"command":"vault_create","passphrase":pass}));
    let data = (0..2_097_169).map(|n| (n % 251) as u8).collect::<Vec<_>>();
    fixture.write("input.bin", &data);
    app.ok(json!({"command":"fixture_encrypt","source":"input.bin","destination":"opaque.tdenc"}));
    fs::remove_file(fixture.path("input.bin")).unwrap();
    app.ok(json!({"command":"encrypted_move_fixture","action":"prepare"}));
    let seed = json!({"command":"api_seed_catalog","folders":[{"id":null,"name":"Saved Messages"}],
        "files":[{"id":1,"name":"opaque.tdenc","size":fixture.read("opaque.tdenc").len(),
        "created":"2026-01-01T00:00:00Z","encrypted":true,"documentId":501}]});
    app.ok(seed.clone());
    (fixture, app, data, seed)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn webdav_encrypted_reads_require_live_opt_in_and_revoke_open_streams_and_listings() {
    let (fixture, mut app, data, seed) = encrypted_drive();
    let pass = PASS;
    let token = "a".repeat(64);
    let mut start = json!({"command":"start_webdav","token":token,"writeEnabled":true,"catalogFixture":true,"encryptedFixture":true});
    let folder = |reply: serde_json::Value| {
        format!(
            "{}/dav/{token}/Saved%20Messages/",
            reply["url"].as_str().unwrap()
        )
    };
    let disabled = folder(app.ok(start.clone()));
    start["exposeUnlockedEncrypted"] = json!(true);
    let enabled = folder(app.ok(start));
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .no_proxy()
        .build()
        .unwrap();
    let name = "private-e2e-document.bin";
    let (code, body) = dav_propfind(&client, &enabled).await;
    assert_eq!(code, 207);
    assert!(
        body.contains(name) && body.contains(&data.len().to_string()),
        "missing plaintext name or size"
    );
    assert!(!dav_propfind(&client, &disabled).await.1.contains(name));
    assert_eq!(
        client
            .get(format!("{disabled}opaque.tdenc"))
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    let url = format!("{enabled}{name}");
    let full = client.get(&url).send().await.unwrap();
    assert_eq!(full.status(), 200);
    assert_eq!(full.headers()["cache-control"], "private, no-store");
    assert_eq!(&full.bytes().await.unwrap()[..], data.as_slice());
    let range = client
        .get(&url)
        .header("Range", "bytes=1048567-1048587")
        .send()
        .await
        .unwrap();
    assert_eq!(range.status(), 206);
    assert_eq!(&range.bytes().await.unwrap()[..], &data[1048567..1048588]);
    let tail = client
        .get(&url)
        .header("Range", "bytes=-17")
        .send()
        .await
        .unwrap();
    assert_eq!(tail.status(), 206);
    assert_eq!(&tail.bytes().await.unwrap()[..], &data[data.len() - 17..]);
    for method in ["PUT", "DELETE", "MOVE", "COPY"] {
        let mut request = client.request(
            reqwest::Method::from_bytes(method.as_bytes()).unwrap(),
            &url,
        );
        if method == "PUT" {
            request = request.body("replacement");
        }
        if matches!(method, "MOVE" | "COPY") {
            request = request.header("Destination", format!("{enabled}destination.bin"));
        }
        assert_eq!(request.send().await.unwrap().status(), 403, "{method}");
    }
    // Hold the synthetic remote range after the first authenticated record.
    // The real HTTP stream cannot complete once that vault session ends.
    fixture.write("webdav-record-hold", b"");
    let mut stream = client.get(&url).send().await.unwrap();
    assert_eq!(stream.status(), 200);
    let first = stream.chunk().await.unwrap().unwrap();
    assert_eq!(&first[..], &data[..first.len()]);
    app.ok(json!({"command":"vault_lock"}));
    assert_eq!(client.get(&url).send().await.unwrap().status(), 403);
    let (code, locked) = dav_propfind(&client, &enabled).await;
    assert_eq!(code, 207);
    assert!(!locked.contains(name) && !locked.contains(&data.len().to_string()));
    app.ok(json!({"command":"vault_unlock","passphrase":pass}));
    fs::remove_file(fixture.path("webdav-record-hold")).unwrap();
    assert!(!stream.bytes().await.unwrap_err().is_timeout());
    assert!(dav_propfind(&client, &enabled).await.1.contains(name));

    app.ok(json!({"command":"encrypted_move_fixture","action":"rename","id":1,"name":"local-name.bin"}));
    app.ok(seed);
    let body = dav_propfind(&client, &enabled).await.1;
    assert!(body.contains("local-name.bin") && !body.contains(name));
    let renamed = format!("{enabled}local-name.bin");
    assert_eq!(
        client
            .get(&renamed)
            .send()
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap()
            .len(),
        data.len()
    );
    let mut damaged = fixture.read("opaque.tdenc");
    *damaged.last_mut().unwrap() ^= 1;
    fixture.write("opaque.tdenc", damaged);
    // Do not release the last data record on a full read with a corrupt digest.
    let response = client.get(&renamed).send().await.unwrap();
    assert!(!response.bytes().await.unwrap_err().is_timeout());
    app.ok(json!({"command":"vault_lock"}));
    assert!(!dav_propfind(&client, &enabled)
        .await
        .1
        .contains("local-name.bin"));
    assert_eq!(client.get(&renamed).send().await.unwrap().status(), 403);
    app.stop();
    assert_eq!(
        fs::read_dir(fixture.path("webdav-staging"))
            .unwrap()
            .count(),
        0
    );
    assert!(!fixture.path(name).exists());
    assert!(!fixture.path("local-name.bin").exists());
}

#[cfg(unix)]
#[test]
fn webdav_encrypted_reads_default_off_on_upgrade_and_persist_only_explicit_opt_in() {
    let fixture = Fixture::new();
    fixture.write(".integration-home", b"");
    fixture.write(".fixture-profile-id", uuid::Uuid::new_v4().to_string());
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    app.ok(json!({"command":"integration_prepare"}));
    let read = json!({"command":"integration_webdav_read"});
    let info = app.ok(read.clone());
    let data = std::path::PathBuf::from(info["data"].as_str().unwrap());
    assert!(data.starts_with(fixture.0.canonicalize().unwrap()));
    let settings = data.join("webdav_settings.json");
    let legacy =
        json!({"enabled":false,"port":8991,"write_enabled":true,"token_hash":"fixture-hash"});
    fs::write(&settings, serde_json::to_vec(&legacy).unwrap()).unwrap();
    let loaded = app.ok(read.clone());
    assert_eq!(loaded["settings"]["expose_unlocked_encrypted"], false);
    assert_eq!(loaded["settings"]["port"], 8991);
    assert_eq!(loaded["settings"]["write_enabled"], true);
    assert_eq!(loaded["settings"]["token_set"], true);
    let update = |opt: bool| json!({"command":"integration_enable","service":"dav","enabled":false,"port":8991,"exposeUnlockedEncrypted":opt});
    assert_eq!(app.ok(update(true))["expose_unlocked_encrypted"], true);
    app.stop();
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"integration_prepare"}));
    assert_eq!(
        app.ok(read.clone())["settings"]["expose_unlocked_encrypted"],
        true
    );
    app.ok(update(false));
    let saved: serde_json::Value = serde_json::from_slice(&fs::read(settings).unwrap()).unwrap();
    assert_eq!(saved["expose_unlocked_encrypted"], false);
    assert_eq!(saved["token_hash"], legacy["token_hash"]);
    app.stop();
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn webdav_disabling_exposure_revokes_a_draining_listener_while_vault_stays_unlocked() {
    let (fixture, mut app, _, _) = encrypted_drive();
    app.ok(json!({"command":"integration_prepare"}));
    // The fixture keeps the old listener alive after changing the persisted
    // preference, just like requests draining during a graceful restart.
    let update = |opt: bool| json!({"command":"integration_enable","service":"dav","enabled":false,"port":8991,"exposeUnlockedEncrypted":opt});
    app.ok(update(true));
    let token = "a".repeat(64);
    let reply=app.ok(json!({"command":"start_webdav","token":token,"catalogFixture":true,"encryptedFixture":true,"exposeUnlockedEncrypted":true}));
    let folder = format!(
        "{}/dav/{token}/Saved%20Messages/",
        reply["url"].as_str().unwrap()
    );
    let name = "private-e2e-document.bin";
    let url = format!("{folder}{name}");
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .no_proxy()
        .build()
        .unwrap();
    fixture.write("webdav-record-hold", b"");
    let mut stream = client.get(&url).send().await.unwrap();
    assert_eq!(stream.status(), 200);
    assert!(stream.chunk().await.unwrap().is_some());
    assert_eq!(
        fs::read_dir(fixture.path("webdav-staging"))
            .unwrap()
            .count(),
        0
    );
    assert_eq!(app.ok(update(false))["expose_unlocked_encrypted"], false);
    assert!(!app.ok(json!({"command":"vault_identity"})).is_null());
    fs::remove_file(fixture.path("webdav-record-hold")).unwrap();
    assert!(
        stream.bytes().await.is_err_and(|e| !e.is_timeout()),
        "plaintext stream continued after opting out"
    );
    assert_eq!(client.get(&url).send().await.unwrap().status(), 403);
    assert!(!dav_propfind(&client, &folder).await.1.contains(name));
    app.stop();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn webdav_revalidates_protected_sources_before_overwriting_a_destination() {
    let (_fixture, mut app, _, mut seed) = encrypted_drive();
    seed["files"][0]["name"] = json!("source.bin");
    seed["files"][0]["encrypted"] = json!(false);
    seed["files"][0]["documentId"] = json!(500);
    let mut target = seed["files"][0].clone();
    target["name"] = json!("plain.txt");
    target["id"] = json!(2);
    target["documentId"] = json!(701);
    seed["files"].as_array_mut().unwrap().push(target);
    app.ok(seed);
    app.ok(
        json!({"command":"encrypted_move_fixture","action":"fault","failure":"plain_destination"}),
    );
    let token = "a".repeat(64);
    let reply=app.ok(json!({"command":"start_webdav","token":token,"catalogFixture":true,"encryptedFixture":true,"writeEnabled":true}));
    let folder = format!(
        "{}/dav/{token}/Saved%20Messages/",
        reply["url"].as_str().unwrap()
    );
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .no_proxy()
        .build()
        .unwrap();
    assert!(dav_propfind(&client, &folder)
        .await
        .1
        .contains("source.bin"));
    for verb in ["MOVE", "COPY"] {
        let response = client
            .request(
                reqwest::Method::from_bytes(verb.as_bytes()).unwrap(),
                format!("{folder}source.bin"),
            )
            .header("Destination", format!("{folder}plain.txt"))
            .header("Overwrite", "T")
            .send()
            .await
            .unwrap();
        let record = app.ok(json!({"command":"encrypted_move_fixture","action":"snapshot","id":2}));
        assert_eq!(
            record["deletes"], 0,
            "attempted to delete the existing destination"
        );
        assert_eq!(response.status(), 403);
    }
    app.stop();
}
