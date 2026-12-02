use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn integration_settings_rotate_live_loopback_credentials_and_revoke_or_expire_shares() {
    let fixture = Fixture::new();
    fixture.write(".integration-home", b"");
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    app.ok(json!({"command":"integration_prepare"}));
    app.ok(json!({"command":"api_seed_catalog","folders":[{"id":null,"name":"Saved Messages"}],"files":[{"id":42,"name":"integration-fixture.pdf","size":5,"created":"2026-10-01T00:00:00Z","folder":null}]}));
    // Close each HTTP connection before a graceful production listener restart.
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .pool_max_idle_per_host(0)
        .timeout(Duration::from_secs(15))
        .build()
        .unwrap();
    for service in ["rest", "dav"] {
        let port = std::net::TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let rotate = json!({"command":"integration_rotate","service":service});
        let original = app.ok(rotate.clone()).as_str().unwrap().to_owned();
        let running = app.ok(
            json!({"command":"integration_enable","service":service,"port":port,"enabled":true}),
        );
        assert_eq!(
            running["running"], true,
            "listener startup failed: {running}"
        );
        let access = |token: &str| {
            if service == "rest" {
                client
                    .get(format!(
                        "http://127.0.0.1:{port}/api/v1/files?folder_id=home"
                    ))
                    .header("X-API-Key", token)
            } else {
                client
                    .request(
                        reqwest::Method::from_bytes(b"PROPFIND").unwrap(),
                        format!("http://127.0.0.1:{port}/dav/{token}/"),
                    )
                    .header("Depth", "0")
            }
        };
        let accepted = if service == "rest" { 200 } else { 207 };
        let rejected = if service == "rest" { 401 } else { 404 };
        let before = access(&original).send().await.unwrap();
        assert_eq!(before.status(), accepted);
        let expected = if service == "rest" {
            "integration-fixture.pdf"
        } else {
            "multistatus"
        };
        assert!(before.text().await.unwrap().contains(expected));
        let replacement = app.ok(rotate).as_str().unwrap().to_owned();
        assert!(original != replacement);
        assert_eq!(access(&original).send().await.unwrap().status(), rejected);
        let after = access(&replacement).send().await.unwrap();
        assert_eq!(after.status(), accepted);
        assert!(after.text().await.unwrap().contains(expected));
        assert_eq!(app.ok(json!({"command":"integration_enable","service":service,"port":port,"enabled":false}))["running"], false);
    }

    let url = app.ok(json!({"command":"start_http"}))["url"]
        .as_str()
        .unwrap()
        .to_owned();
    // Share creation normally resolves a Telegram message. Supply that boundary's
    // persisted share rows with a short expiry while exercising the real clock.
    let db = sqlite::open(fixture.path("shares.db")).unwrap();
    let password = "local share fixture";
    let hash = bcrypt::hash(password, 4).unwrap();
    let mut insert = db.prepare("INSERT INTO shared_links(id,owner_id,message_id,file_name,password_hash,created_at,expires_at)
        VALUES('temporary',101,42,'fixture.pdf',?1,unixepoch(),unixepoch()+3),
              ('revocable',101,42,'fixture.pdf',?1,unixepoch(),NULL)").unwrap();
    insert.bind((1, hash.as_str())).unwrap();
    insert.next().unwrap();
    drop(insert);
    drop(db);
    for id in ["temporary", "revocable"] {
        let response = client.get(format!("{url}/d/{id}")).send().await.unwrap();
        assert_eq!(response.status(), 200);
        assert!(response.text().await.unwrap().contains("fixture.pdf"));
        let verified = client
            .post(format!("{url}/d/{id}/verify"))
            .form(&[("password", password)])
            .send()
            .await
            .unwrap();
        assert_eq!(verified.status(), 302);
        assert_eq!(verified.headers()["location"], format!("/d/{id}"));
        assert!(verified.headers().contains_key("set-cookie"));
    }
    app.ok(json!({"command":"integration_revoke","owner":"101","id":"revocable"}));
    let revoked = client
        .get(format!("{url}/d/revocable"))
        .send()
        .await
        .unwrap();
    assert_eq!(revoked.status(), 404);
    assert!(revoked.text().await.unwrap().contains("revoked"));
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let expires = client
            .get(format!("{url}/d/temporary"))
            .send()
            .await
            .unwrap();
        if expires.status() == 410 {
            assert!(expires.text().await.unwrap().contains("expired"));
            break;
        }
        assert_eq!(expires.status(), 200);
        assert!(
            Instant::now() < deadline,
            "share continued to serve its password form after expiry"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    app.stop();
}
