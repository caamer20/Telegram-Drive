use super::*;

#[test]
fn webview_qr_start_poll_refresh_and_cancel_run_through_native_commands() {
    let fixture = Fixture::new();
    fixture.write(".integration-home", b"");
    fixture.write(".qr-webview", b"");
    let mut app = Backend::start(&fixture.0);
    let result = app.ok_before(
        json!({"command":"webview_qr_journey"}),
        Duration::from_secs(110),
    );
    assert_eq!(result["outcome"], "verified", "{result}");
    app.stop();
}

#[test]
fn webview_carries_full_width_file_credentials_for_upload_and_download() {
    let fixture = Fixture::new();
    fixture.write(".integration-home", b"");
    fixture.write(".prompt-webview", b"");
    // The disposable part sink normally injects two waits. This journey
    // exercises the success path on the first attempt.
    fixture.write("partial-2", b"");
    fixture.write("partial-3", b"");
    let original: Vec<u8> = (0..10 * 1024 * 1024 + 31)
        .map(|i| (i % 251) as u8)
        .collect();
    fixture.write("input.bin", &original);
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    app.ok(json!({"command":"flood_fixture","action":"install_parts"}));
    let result = app.ok_before(
        json!({"command":"webview_credential_journey"}),
        Duration::from_secs(110),
    );
    assert_eq!(result["outcome"], "verified", "{result}");
    app.stop();
    assert!(fixture.read("posted.tdenc").starts_with(b"TDENC2"));
    assert!(fixture.read("received.bin") == original);
    assert!(!fixture.path("duplicate-post").exists());
}

#[test]
fn expired_prompts_return_to_credential_wait_and_protected_failures_keep_only_safe_reasons() {
    let fixture = Fixture::new();
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    for (id, cause, status, reason) in [
        (
            "secret",
            "[KeyRequired] Passphrase prompt expired",
            "waiting_for_unlock",
            "credentials",
        ),
        (
            "wrong",
            "[WRONG_KEY_OR_CORRUPT] private input",
            "failed",
            "unverified",
        ),
        (
            "limit",
            "Weekly bandwidth limit (250 GB) exceeded! Used: 251 GB",
            "failed",
            "quota",
        ),
        (
            "broken",
            "Invalid bandwidth accounting: private path",
            "failed",
            "accounting",
        ),
    ] {
        let job = retry_upload_fixture(id, "101", "pending");
        app.ok(json!({"command":"save_transfer","job":job}));
        let response = app.ok(json!({"command":"fail_transfer","id":id,"error":cause,"now":100}));
        assert_eq!(response["status"], status);
        app.stop();
        app = Backend::start(&fixture.0);
        let activity = app.ok(json!({"command":"transfer_activity","owner":"101"}));
        let row = activity["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|j| j["id"] == id)
            .unwrap();
        assert_eq!(row["reason"], reason);
        assert!(row["error"].is_null());
        assert!(!row.to_string().contains("private"));
    }
    app.stop();
}

#[test]
fn network_backoff_notification_does_not_blame_telegram() {
    let fixture = Fixture::new();
    fixture.write("notification-preferences.json", br#"{"notificationsEnabled":true,"notifyFailed":true,"notifyAttention":true,"showFilenamesInNotifications":false}"#);
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    app.ok(json!({"command":"save_transfer","job":notification_fixture_job("offline")}));
    app.ok(json!({"command":"notifications_start","systemLanguage":"en"}));
    app.ok(json!({"command":"notification_transition","id":"offline","error":"connection reset by peer"}));
    let delivered = wait_for_notification_count(&mut app, 1);
    assert!(
        delivered[0]["body"].as_str().unwrap().contains("network"),
        "{delivered}"
    );
    app.stop();
}

#[test]
fn vault_establishment_clears_staged_credentials_from_the_previous_session() {
    let fixture = Fixture::new();
    let vectors = Path::new(env!("CARGO_MANIFEST_DIR")).join("test-support/crypto-vectors");
    fixture.write(
        "document.tdenc",
        std::fs::read(vectors.join("v3.9.8-envelope.tdenc")).unwrap(),
    );
    let mut app = Backend::start(&fixture.0);
    for command in ["vault_create", "vault_unlock"] {
        let token = app.ok(json!({"command":"vault_stage"}));
        app.ok(json!({"command":command,"passphrase":"new vault fixture passphrase"}));
        let error = app.failure(json!({"command":"read_envelope","source":"document.tdenc","destination":"private.bin","promptToken":token}));
        assert!(error.contains("KeyRequired"), "{error}");
        assert!(!fixture.path("private.bin").exists());
    }
    app.stop();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rest_upload_respects_persisted_media_wait_before_contacting_telegram() {
    let fixture = Fixture::new();
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    let key = "synthetic-scoped-wait";
    let client = reqwest::Client::new();
    for scope in ["upload", "download", "account"] {
        sqlite::open(fixture.path("transfers.db")).unwrap().execute(format!(
            "CREATE TABLE IF NOT EXISTS transfer_waits(owner INTEGER,scope TEXT,until_ms INTEGER,PRIMARY KEY(owner,scope));
             DELETE FROM transfer_waits;
             INSERT INTO transfer_waits VALUES(101,'{scope}',4102444800000);")).unwrap();
        let api = app.ok(json!({"command":"start_api","key":key}));
        let response = client.post(format!("{}/api/v1/files",api["url"].as_str().unwrap()))
            .header("X-API-Key",key).header("content-type","multipart/form-data; boundary=media")
            .body("--media\r\nContent-Disposition: form-data; name=\"file\"; filename=\"demo.txt\"\r\n\r\nsafe\r\n--media--\r\n")
            .send().await.unwrap();
        let status = response.status();
        let body = response.text().await.unwrap();
        if scope == "download" {
            assert!(body.contains("NOT_CONNECTED"), "{body}");
        } else {
            assert_eq!(status, 503, "{body}");
            assert!(
                body.contains("TELEGRAM_COOLDOWN") && body.contains("UPLOAD_FAILED"),
                "{body}"
            );
        }
    }
    app.stop();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rest_upload_records_peer_and_part_waits_and_never_replays_ambiguous_send() {
    let fixture = Fixture::new();
    fixture.write(".integration-home", b"");
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    fixture.write(
        "opaque.tdenc",
        std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("test-support/crypto-vectors/v3.9.8-envelope.tdenc"),
        )
        .unwrap(),
    );
    app.ok(json!({"command":"encrypted_move_fixture","action":"prepare"}));
    let key = "synthetic-scoped-wait";
    app.ok(json!({"command":"traffic_configure","vpn":true,"respectWait":false}));
    let api = app.ok(json!({"command":"start_api","key":key,"uploadFixture":true}));
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .no_proxy()
        .build()
        .unwrap();
    let post = || {
        client.post(format!("{}/api/v1/files",api["url"].as_str().unwrap()))
        .header("X-API-Key",key).header("content-type","multipart/form-data; boundary=media")
        .body("--media\r\nContent-Disposition: form-data; name=\"file\"; filename=\"demo.txt\"\r\n\r\nstaged payload\r\n--media--\r\n").send()
    };
    let mut now = 1_900_000_000_000_i64;
    for (stage, error, scope) in [
        ("peer", "FLOOD_WAIT_7400", "account"),
        ("part", "FLOOD_PREMIUM_WAIT_7400", "upload"),
        ("send", "SLOWMODE_WAIT_7400", "saved"),
    ] {
        app.ok(json!({"command":"dav_wait","now":now,"stage":stage,"error":error}));
        let response = post().await.unwrap();
        let status = response.status();
        let body = response.text().await.unwrap();
        assert_eq!(status, 503, "{stage}: {body}");
        assert!(body.contains("UPLOAD_FAILED"), "{body}");
        let received = app.ok(json!({"command":"dav_wait"}));
        assert_eq!(received["sent"], 0, "{received}");
        let until = received["waits"][scope].as_i64().unwrap();
        assert!(until >= now + 7400000);
        app.ok(json!({"command":"dav_wait","now":until-1}));
        assert_eq!(post().await.unwrap().status(), 503);
        let snapshot = app.ok(json!({"command":"dav_wait"}));
        assert_eq!(snapshot["calls"], received["calls"]);
        assert_eq!(app.ok(json!({"command":"bandwidth_read"}))["up_bytes"], 0);
        now = until;
    }
    app.ok(json!({"command":"dav_wait","now":now,"stage":"send","error":"dropped"}));
    let response = post().await.unwrap();
    assert_eq!(response.status(), 500);
    assert!(response
        .text()
        .await
        .unwrap()
        .contains("SEND_MESSAGE_FAILED"));
    let received = app.ok(json!({"command":"dav_wait"}));
    assert_eq!(received["sent"], 0);
    assert_eq!(
        received["calls"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row[0] == "send" && row[1] == now)
            .count(),
        1
    );
    assert_eq!(app.ok(json!({"command":"bandwidth_read"}))["up_bytes"], 0);
    app.stop();
}

#[test]
fn opting_in_to_ordinary_notification_names_keeps_protected_metadata_private() {
    let fixture = Fixture::new();
    fixture.write(
        "notification-preferences.json",
        br#"{"notificationsEnabled":true,"showFilenamesInNotifications":true}"#,
    );
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    let mut job = notification_fixture_job("private");
    job["protectionMode"] = json!("vault");
    job["protectMetadata"] = json!(true);
    app.ok(json!({"command":"save_transfer","job":job}));
    app.ok(json!({"command":"notifications_start","systemLanguage":"en"}));
    app.ok(json!({"command":"notification_transition","id":"private","status":"completed"}));
    let delivered = wait_for_notification_count(&mut app, 1);
    assert!(!delivered.to_string().contains("secret-report"));
    assert!(!delivered.to_string().contains("private-folder"));
    app.stop();
}
