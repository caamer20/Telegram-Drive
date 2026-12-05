//! Real local services, files and SQLite. Only Telegram is simulated.
use super::*;
use std::{io::Read, net::TcpStream, os::unix::fs::PermissionsExt};
const BYTES: &[u8] = b"fixture document contents";

fn wait(mut condition: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(12);
    while !condition() {
        assert!(
            Instant::now() < until,
            "Timed out waiting for a staging transition"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}
fn staged(parent: &Path) -> Vec<PathBuf> {
    match std::fs::read_dir(parent) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => vec![],
        entries => entries.unwrap().map(|e| e.unwrap().path()).collect(),
    }
}
fn telegram(app: &mut Backend, fixture: &Fixture) -> i64 {
    fixture.write("sample.bin", BYTES);
    app.ok(json!({"command":"multipart_fixture","action":"inject","name":"sample.bin","caption":"","mime":"application/octet-stream","data_path":"sample.bin"})).as_i64().unwrap()
}
fn request(url: &str, method: &str, headers: &str) -> TcpStream {
    let url = reqwest::Url::parse(url).unwrap();
    let port = url.port().unwrap();
    let mut socket = TcpStream::connect(("127.0.0.1", port)).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(12)))
        .unwrap();
    write!(
        socket,
        "{method} {} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n{headers}\r\n\r\n",
        url.path()
    )
    .unwrap();
    socket
}

#[test]
fn chunked_dav_put_rejects_the_crossing_chunk_without_waiting_for_eof() {
    let fixture = Fixture::new();
    let (_app, urls) = multipart::prepare(&fixture);
    let staging = Path::new(urls["root"].as_str().unwrap()).join("dav-staging");
    let url = format!(
        "{}Saved%20Messages/example.bin",
        urls["dav"].as_str().unwrap()
    );
    let mut stream = request(&url, "PUT", "Transfer-Encoding: chunked");
    let cap = 16 * 1024;
    let body = vec![0x5a; cap];
    write!(stream, "{cap:x}\r\n").unwrap();
    stream.write_all(&body).unwrap();
    stream.write_all(b"\r\n").unwrap();
    wait(|| {
        staged(&staging)
            .first()
            .is_some_and(|path| std::fs::read(path).unwrap() == body)
    });
    let file = std::fs::File::open(&staged(&staging)[0]).unwrap();
    stream.write_all(b"1\r\na\r\n").unwrap();
    // Observe the open inode even if the server unlinks the path immediately.
    wait(|| {
        assert!(
            file.metadata().unwrap().len() <= cap as u64,
            "The crossing chunk reached the staging file"
        );
        staged(&staging).is_empty()
    });
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).unwrap();
    assert!(line.contains(" 507 ") || line.contains(" 413 "), "{line}");
    assert_eq!(file.metadata().unwrap().len(), cap as u64);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn protected_dav_put_never_creates_a_staging_file() {
    let fixture = Fixture::new();
    let (mut app, urls) = multipart::prepare(&fixture);
    fixture.write("private.bin", vec![12; 700 * 1024]);
    app.ok(json!({"command":"vault_create","passphrase":"synthetic upload vault"}));
    let id = app
        .ok(multipart::upload("private.bin", true))
        .as_i64()
        .unwrap();
    app.ok(json!({"command":"vault_lock"}));
    let url = format!(
        "{}Saved%20Messages/Locked%20multipart%20file%20{id}",
        urls["dav"].as_str().unwrap()
    );
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(15))
        .build()
        .unwrap();
    let response = client.put(url).body(BYTES).send().await.unwrap();
    assert_eq!(response.status(), 403);
    assert!(staged(&Path::new(urls["root"].as_str().unwrap()).join("dav-staging")).is_empty());
}

#[test]
fn share_expiry_is_optional_or_a_bounded_number_of_hours() {
    let fixture = Fixture::new();
    let (mut app, _) = multipart::prepare(&fixture);
    let id = telegram(&mut app, &fixture);
    let share = |hours: Option<i64>| json!({"command":"integration_multipart_surface","action":"share","id":id,"hours":hours});
    for hours in [-5, 0, 87601, i64::MAX] {
        let response = app.request(share(Some(hours)));
        assert_eq!(response["ok"], false, "Accepted {hours} expiry hours");
        assert!(response["error"]
            .as_str()
            .unwrap()
            .contains("INVALID_EXPIRY"));
    }
    for hours in [None, Some(1), Some(87600)] {
        let info = app.ok(share(hours));
        assert_eq!(
            info["expires_at"].as_i64(),
            hours.map(|h| info["created_at"].as_i64().unwrap() + h * 3600)
        );
    }
}

#[test]
fn regenerated_service_settings_replace_older_permissive_files_privately() {
    let fixture = Fixture::new();
    fixture.write(".integration-home", b"");
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    app.ok(json!({"command":"integration_prepare"}));
    let data = app.ok(json!({"command":"integration_webdav_read"}));
    let root = Path::new(data["data"].as_str().unwrap());
    for (service, name, field) in [
        ("rest", "api_settings.json", "key_hash"),
        ("dav", "webdav_settings.json", "token_hash"),
    ] {
        let rotate = json!({"command":"integration_rotate","service":service});
        app.ok(rotate.clone());
        let path = root.join(name);
        let old = std::fs::read(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let mut old_fd = std::fs::File::open(&path).unwrap();
        let token = app.ok(rotate);
        let mut unchanged = Vec::new();
        old_fd.read_to_end(&mut unchanged).unwrap();
        assert_eq!(old, unchanged, "Existing file was modified in place");
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let contents = std::fs::read_to_string(path).unwrap();
        assert!(!contents.contains(token.as_str().unwrap()));
        let updated: Value = serde_json::from_str(&contents).unwrap();
        assert!(
            updated[field].is_string()
                && updated[field] != serde_json::from_slice::<Value>(&old).unwrap()[field]
        );
    }
    assert_no_temporary_files(root);
}

fn prepare_rest(fixture: &Fixture) -> (Backend, Value, PathBuf) {
    let scratch = fixture.path("rest-scratch");
    std::fs::create_dir(&scratch).unwrap();
    let (mut app, urls) = multipart::prepare(fixture);
    let location = app.ok(json!({"command":"staging_root","parent":"rest-scratch"}));
    let stage = scratch.join(location["name"].as_str().unwrap());
    (app, urls, stage)
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn archive_stream_handoff_and_retired_account_remove_the_staged_zip() {
    let fixture = Fixture::new();
    let (mut app, urls, stage) = prepare_rest(&fixture);
    let id = telegram(&mut app, &fixture);
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(30))
        .build()
        .unwrap();
    let request = || {
        client
            .post(format!("{}/bulk", urls["rest"].as_str().unwrap()))
            .header("X-API-Key", "multipart-fixture")
            .json(&json!({"action":"archive","file_ids":[id]}))
    };
    let reply = request().send().await.unwrap();
    assert_eq!(reply.status(), 200);
    let mut archive =
        zip::ZipArchive::new(std::io::Cursor::new(reply.bytes().await.unwrap())).unwrap();
    let mut restored = Vec::new();
    archive
        .by_name("sample.bin")
        .unwrap()
        .read_to_end(&mut restored)
        .unwrap();
    assert_eq!(restored, BYTES);
    wait(|| staged(&stage).is_empty());

    fixture.write("tdmp-hold", id.to_string());
    let response = tokio::spawn(request().send());
    wait(|| fixture.path("tdmp-reached").exists() && !staged(&stage).is_empty());
    app.ok(json!({"command":"workspace_suspend"}));
    std::fs::remove_file(fixture.path("tdmp-hold")).unwrap();
    let reply = response.await.unwrap().unwrap();
    assert_eq!(reply.status(), 409);
    assert_eq!(
        reply.json::<Value>().await.unwrap()["error"]["code"],
        "ACCOUNT_CHANGED"
    );
    assert!(
        staged(&stage).is_empty(),
        "ZIP remained after the account changed"
    );
}

#[test]
fn upload_from_a_retired_account_removes_staged_content() {
    let fixture = Fixture::new();
    let (mut app, urls, stage) = prepare_rest(&fixture);
    let head=b"--item\r\nContent-Disposition: form-data; name=\"file\"; filename=\"sample.bin\"\r\nContent-Type: application/octet-stream\r\n\r\n";
    let tail = b"\r\n--item--\r\n";
    let body = vec![0x3b; 32 * 1024];
    let headers=format!("X-API-Key: multipart-fixture\r\nContent-Type: multipart/form-data; boundary=item\r\nContent-Length: {}",head.len()+body.len()+tail.len());
    let mut stream = request(urls["rest"].as_str().unwrap(), "POST", &headers);
    stream.write_all(head).unwrap();
    stream.write_all(&body).unwrap();
    wait(|| {
        staged(&stage).first().is_some_and(|path| {
            std::fs::read(path)
                .is_ok_and(|contents| !contents.is_empty() && body.starts_with(&contents))
        })
    });
    app.ok(json!({"command":"workspace_suspend"}));
    stream.write_all(tail).unwrap();
    let mut reply = String::new();
    stream.read_to_string(&mut reply).unwrap();
    assert!(
        reply.starts_with("HTTP/1.1 409") && reply.contains("ACCOUNT_CHANGED"),
        "{reply}"
    );
    assert!(staged(&stage).is_empty());
}
