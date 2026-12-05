//! Commands, SQLite and loopback services with only Telegram simulated.
use super::*;

fn action(name: &str, id: i64) -> Value {
    json!({"command":"integration_multipart_surface","action":name,"id":id})
}

#[test]
fn sync_excludes_marked_documents_and_their_previous_baselines_from_deletion() {
    let fixture = Fixture::new();
    let folder = sync_folder(&fixture);
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"database"}));
    let pair = app
        .ok(json!({"command":"sync_seed_pair","folder":"library","direction":"bidirectional"}))
        ["pairId"]
        .clone();
    app.ok(json!({"command":"sync_set_preferences","pairId":pair,"preferences":{"adoptMatchingFiles":true,"propagateDeletions":true}}));
    for name in ["keep.txt", "missing.txt"] {
        std::fs::write(folder.join(name), b"data").unwrap();
    }
    let old = [
        telegram_file(1, Some("keep.txt"), "", 4),
        telegram_file(2, Some("missing.txt"), "", 4),
    ];
    let plan = app.ok(json!({"command":"sync_cycle","pairId":pair,"remoteFiles":old}));
    assert_eq!(plan["baselined"].as_array().unwrap().len(), 2);
    std::fs::remove_file(folder.join("missing.txt")).unwrap();
    let marked = [
        telegram_file(1, Some("renamed.bin"), "TDMP1_PART", 4),
        telegram_file(2, Some("bad.tdpart.json"), "", 4),
        telegram_file(
            3,
            Some("00000000-0000-4000-8000-000000000001.part0000.tdenc"),
            "",
            4,
        ),
        telegram_file(
            4,
            Some("00000000-0000-4000-8000-000000000001.tdpart.json.tdenc"),
            "TDMP1",
            4,
        ),
        telegram_file(5, Some("orphan.tdpart"), "edited", 4),
    ];
    for scanner in ["full", "incremental"] {
        let plan = app.ok(
            json!({"command":"sync_cycle","pairId":pair,"remoteFiles":marked,"scanner":scanner}),
        );
        assert!(planned(&plan).is_empty(), "{plan}");
        assert_eq!(plan["remoteFiles"], 0);
        assert_eq!(plan["localFiles"], 0);
        assert_eq!(plan["multipart_skipped"], 5);
        assert_eq!(std::fs::read(folder.join("keep.txt")).unwrap(), b"data");
    }
    let gone = app.ok(json!({"command":"sync_cycle","pairId":pair,"remoteFiles":[]}));
    assert!(!planned(&gone).iter().any(|(_, op)| op.contains("delete")));
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
}
async fn request(
    client: &reqwest::Client,
    urls: &Value,
    method: &str,
    path: &str,
    body: Value,
) -> reqwest::Response {
    let req = client
        .request(
            method.parse().unwrap(),
            format!("{}{path}", urls["rest"].as_str().unwrap()),
        )
        .header("X-API-Key", "multipart-fixture");
    if body.is_null() { req } else { req.json(&body) }
        .send()
        .await
        .unwrap()
}
async fn dav(
    client: &reqwest::Client,
    urls: &Value,
    method: &str,
    name: &str,
) -> reqwest::Response {
    client
        .request(
            method.parse().unwrap(),
            format!("{}Saved%20Messages/{name}", urls["dav"].as_str().unwrap()),
        )
        .header("Depth", "1")
        .send()
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn marker_only_slices_cannot_be_listed_opened_shared_or_mutated_by_id() {
    let fixture = Fixture::new();
    let (mut app, urls) = multipart::prepare(&fixture);
    fixture.write("part", b"never expose this");
    let id=app.ok(json!({"command":"multipart_fixture","action":"inject","name":"misleading.txt","caption":"TDMP1_PART","mime":"text/plain","data_path":"part"})).as_i64().unwrap();
    let client = client();
    let files = request(&client, &urls, "GET", "?folder_id=null", Value::Null)
        .await
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(files["total"], 0, "{files}");
    assert_eq!(
        request(&client, &urls, "GET", &format!("/{id}"), Value::Null)
            .await
            .status(),
        404
    );
    let listed = dav(&client, &urls, "PROPFIND", "").await;
    assert_eq!(listed.status(), 207);
    let listing = listed.text().await.unwrap();
    assert!(
        !listing.contains("TDMP1_PART") && !listing.contains("misleading"),
        "{listing}"
    );
    blocked(&client, &urls, id).await;
    for op in ["rename", "share"] {
        assert!(app.failure(action(op, id)).contains("MULTIPART"));
    }
    let desktop = app.ok(json!({"command":"multipart_fixture","action":"list"}));
    assert_eq!(desktop["files"], json!([]));
}
async fn blocked(client: &reqwest::Client, urls: &Value, id: i64) {
    for (method, suffix, body) in [
        ("GET", "/thumbnail", Value::Null),
        ("GET", "/media-info", Value::Null),
        ("GET", "/download", Value::Null),
        ("PATCH", "", json!({"name":"unsafe"})),
        ("PATCH", "", json!({"folder_id":10})),
        ("POST", "/copy", json!({"folder_id":10})),
        ("DELETE", "", Value::Null),
    ] {
        let reply = request(client, urls, method, &format!("/{id}{suffix}"), body).await;
        assert_eq!(
            reply.status(),
            409,
            "{method} {suffix}: {}",
            reply.text().await.unwrap()
        );
        assert_eq!(
            reply.json::<Value>().await.unwrap()["error"]["code"],
            "MULTIPART_UNAVAILABLE"
        );
    }
    for op in ["archive", "move", "delete"] {
        let reply = request(
            client,
            urls,
            "POST",
            "/bulk",
            json!({"action":op,"file_ids":[id],"payload":{"folder_id":10}}),
        )
        .await;
        assert_eq!(reply.status(), 409, "{op}: {}", reply.text().await.unwrap());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn desktop_rest_dav_and_cleanup_only_see_virtual_files_and_lock_redacts_private_metadata() {
    let fixture = Fixture::new();
    let (mut app, urls) = multipart::prepare(&fixture);
    fixture.write("public.bin", vec![33; 700 * 1024]);
    fixture.write("secret.bin", vec![77; 700 * 1024]);
    app.ok(json!({"command":"vault_create","passphrase":"multipart fixture vault passphrase"}));
    let plain = app
        .ok(multipart::upload("public.bin", false))
        .as_i64()
        .unwrap();
    let secret = app
        .ok(multipart::upload("secret.bin", true))
        .as_i64()
        .unwrap();
    let list = json!({"command":"multipart_fixture","action":"list"});
    let opened = app.ok(list.clone());
    let files = opened["files"].as_array().unwrap();
    assert_eq!(files.len(), 2, "{opened}");
    for (id, name) in [(plain, "public.bin"), (secret, "secret.bin")] {
        let file = files.iter().find(|row| row["id"] == id).unwrap();
        assert_eq!(file["is_multipart"], true);
        assert_eq!(file["part_count"], 3);
        assert_eq!(file["size"], 700 * 1024);
        assert_eq!(file["name"], name);
        assert!(app
            .failure(action("pack", id))
            .contains("MULTIPART_OFFLINE_UNAVAILABLE"));
        assert!(app.failure(action("share", id)).contains("MULTIPART"));
    }
    let client = client();
    let listing = request(&client, &urls, "GET", "?folder_id=null", Value::Null)
        .await
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(listing["total"], 2, "{listing}");
    assert!(!listing.to_string().contains("secret.bin"));
    let item = request(&client, &urls, "GET", &format!("/{plain}"), Value::Null)
        .await
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(item["size"], 700 * 1024);
    assert_eq!(item["name"], "public.bin");
    assert_eq!(item["part_count"], 3);
    let names = dav(&client, &urls, "PROPFIND", "").await;
    assert_eq!(names.status(), 207);
    let names = names.text().await.unwrap();
    assert!(
        names.contains("public.bin")
            && !names.contains("TDMP1_PART")
            && !names.contains(".part000")
            && !names.contains("secret.bin"),
        "{names}"
    );
    for method in ["GET", "DELETE"] {
        let reply = dav(&client, &urls, method, "public.bin").await;
        assert!(matches!(reply.status().as_u16(), 403 | 405 | 501));
    }
    blocked(&client, &urls, plain).await;
    let stored = app.ok(action("stored", secret));
    assert!(!stored.to_string().contains("secret.bin"));
    assert!(stored["part_count"].is_null());
    assert_eq!(stored["size"], 0);
    app.ok(json!({"command":"vault_lock"}));
    let locked = app.ok(list);
    assert!(!locked.to_string().contains("secret.bin"));
    let file = locked["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == secret)
        .unwrap();
    assert_eq!(file["encryption_state"], "encrypted_locked");
    assert!(file["part_count"].is_null());
    assert_eq!(file["size"], 0);
    assert_eq!(app.ok(action("schedule", plain))[0]["scheduled"], true);
    assert_eq!(app.ok(action("restore", plain))["status"], "restored");
    assert_eq!(app.ok(action("schedule", plain))[0]["scheduled"], true);
    app.ok(json!({"command":"vault_unlock","passphrase":"multipart fixture vault passphrase"}));
    assert_eq!(app.ok(action("expire", plain))[0]["status"], "deleted");
    let remaining = app.ok(action("raw_ids", secret));
    assert_eq!(remaining.as_array().unwrap().len(), 4, "{remaining}");
    assert!(remaining.as_array().unwrap().contains(&json!(secret)));
}
