use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Output, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const KEY: &str = "fixture-only-sensitive-value";

struct Request {
    line: String,
    key: Option<String>,
    batch: Option<String>,
    body: Vec<u8>,
}

fn receive(mut stream: &TcpStream) -> Request {
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut reader = BufReader::new(&mut stream);
    let mut first = String::new();
    reader.read_line(&mut first).unwrap();
    let mut size = 0;
    let mut key = None;
    let mut batch = None;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let Some((name, value)) = line.split_once(':') else {
            break;
        };
        match name.to_ascii_lowercase().as_str() {
            "x-api-key" => key = Some(value.trim().to_owned()),
            "x-upload-batch" => batch = Some(value.trim().to_owned()),
            "content-length" => size = value.trim().parse().unwrap(),
            _ => {}
        }
    }
    let mut body = vec![0; size];
    reader.read_exact(&mut body).unwrap();
    Request {
        line: first.trim_end().strip_suffix(" HTTP/1.1").unwrap().into(),
        key,
        batch,
        body,
    }
}

fn reply(status: u16, body: &[u8], headers: &str) -> Vec<u8> {
    let mut message = format!(
        "HTTP/1.1 {status} fixture\r\nConnection: close\r\nContent-Length: {}\r\n{headers}\r\n",
        body.len()
    )
    .into_bytes();
    message.extend_from_slice(body);
    message
}

struct Server {
    url: String,
    requests: Receiver<Request>,
    stop: Sender<()>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    fn new(reply: impl Fn(&Request) -> Vec<u8> + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (send, requests) = channel();
        let (stop, done) = channel();
        let thread = thread::spawn(move || {
            while done.try_recv().is_err() {
                match listener.accept() {
                    Ok((mut socket, _)) => {
                        socket.set_nonblocking(false).unwrap();
                        let request = receive(&socket);
                        let bytes = reply(&request);
                        send.send(request).unwrap();
                        socket.write_all(&bytes).unwrap();
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2))
                    }
                    Err(e) => panic!("Loopback fixture failed: {e}"),
                }
            }
        });
        Self {
            url,
            requests,
            stop,
            thread: Some(thread),
        }
    }

    fn td(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_td"));
        command
            .args(args)
            .env("TD_API_URL", &self.url)
            .env("TD_API_KEY", KEY)
            .stdin(Stdio::null());
        command
    }

    fn got(&self, line: &str) -> Request {
        let request = self.requests.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(request.line, line);
        assert_eq!(
            request.key.as_deref(),
            if line.ends_with("/health") {
                None
            } else {
                Some(KEY)
            }
        );
        request
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        let _ = self.thread.take().unwrap().join();
    }
}

fn check(output: Output, status: i32) -> String {
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        !stdout.contains(KEY) && !stderr.contains(KEY),
        "credential leaked"
    );
    assert_eq!(output.status.code(), Some(status), "{stderr}");
    stdout
}

fn json_result(command: &mut Command) -> Value {
    serde_json::from_str(&check(command.arg("--json").output().unwrap(), 0)).unwrap()
}

fn api(req: &Request) -> Vec<u8> {
    let file = json!({"id":7,"folder_id":9,"name":"test.txt","size":3,"encrypted":false,
        "mime_type":"text/plain","created_at":"2026-01-01T00:00:00Z"});
    let value = match req.line.split('?').next().unwrap() {
        "GET /api/v1/health" => json!({"status":"ok","version":"4.6.0"}),
        "GET /api/v1/folders" => json!([{"id":9,"name":"Archive"}]),
        "GET /api/v1/files" => {
            json!({"data":[file],"files":[file],"page":2,"limit":20,"total":21,"complete":true,"pagination":{"has_next":false}})
        }
        "GET /api/v1/files/search" => json!([file]),
        "POST /api/v1/upload-batches" => json!({"token":"a".repeat(64)}),
        "POST /api/v1/files" => file,
        "DELETE /api/v1/files/7" => json!({"success":true}),
        "GET /api/v1/files/7/download" => return reply(200, b"abc", ""),
        "GET /api/v1/storage/stats" => {
            json!({"total_storage_used_bytes":3,"total_file_count":1,"complete":true,"folders":[],"mime_types":[]})
        }
        "GET /api/v1/storage/duplicates" => {
            json!([{"name":"test.txt","size":3,"match_kind":"exact_hash","files":[file]}])
        }
        _ => return reply(404, b"missing route", ""),
    };
    reply(
        200,
        &serde_json::to_vec(&value).unwrap(),
        "Content-Type: application/json\r\n",
    )
}

#[test]
fn all_nine_commands_use_the_real_v1_shapes() {
    let server = Server::new(api);
    assert_eq!(json_result(&mut server.td(&["health"]))["status"], "ok");
    server.got("GET /api/v1/health");
    assert_eq!(
        json_result(&mut server.td(&["folders"]))[0]["name"],
        "Archive"
    );
    server.got("GET /api/v1/folders");
    assert_eq!(
        json_result(&mut server.td(&["ls", "--folder", "9", "--page", "2"]))["data"][0]["id"],
        7
    );
    server.got("GET /api/v1/files?folder_id=9&page=2");
    assert_eq!(
        json_result(&mut server.td(&["search", "a & b/猫", "--folder", "home"]))[0]["name"],
        "test.txt"
    );
    server.got("GET /api/v1/files/search?q=a+%26+b%2F%E7%8C%AB&folder_id=home");
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("test.txt"), b"abc").unwrap();
    assert_eq!(
        json_result(
            server
                .td(&["upload", "test.txt", "--folder", "9"])
                .current_dir(dir.path())
        )["id"],
        7
    );
    let body = String::from_utf8(server.got("POST /api/v1/files").body).unwrap();
    for expected in [
        "name=\"folder_id\"\r\n\r\n9",
        "name=\"file\"; filename=\"test.txt\"",
        "\r\n\r\nabc\r\n",
    ] {
        assert!(
            body.contains(expected),
            "missing multipart field {expected}"
        );
    }
    let result = json_result(
        server
            .td(&["download", "7", "result.bin", "--folder", "9"])
            .current_dir(dir.path()),
    );
    server.got("GET /api/v1/files/7/download?folder_id=9");
    assert_eq!(fs::read(dir.path().join("result.bin")).unwrap(), b"abc");
    assert_eq!(
        result,
        json!({"message_id":7,"bytes":3,"sha256":"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"})
    );
    assert_eq!(
        json_result(&mut server.td(&["stats"]))["total_file_count"],
        1
    );
    server.got("GET /api/v1/storage/stats");
    assert_eq!(
        json_result(&mut server.td(&["dupes"]))[0]["match_kind"],
        "exact_hash"
    );
    server.got("GET /api/v1/storage/duplicates");
    assert_eq!(
        json_result(&mut server.td(&["rm", "7", "--folder", "9"]))["success"],
        true
    );
    server.got("DELETE /api/v1/files/7?folder_id=9");
    let table = check(server.td(&["ls"]).output().unwrap(), 0);
    assert!(table.contains("ID") && table.contains("test.txt"));
    server.got("GET /api/v1/files");
}

#[test]
fn invalid_origins_ids_and_keys_never_reach_http_or_echo_credentials() {
    let server = Server::new(api);
    for url in [
        "http://example.com:8550",
        "http://127.1",
        "http://127.0.0.1@evil.test",
        "http://localhost.evil.test",
        "http://0x7f000001",
        "http://127.0.0.2",
        "http://[::ffff:127.0.0.1]",
        "http://localhost:0",
        "http://localhost/path",
        "http://localhost?key",
        "http://localhost#x",
        "http://localhost\\@example.org",
    ] {
        check(
            server
                .td(&["folders"])
                .env("TD_API_URL", url)
                .output()
                .unwrap(),
            2,
        );
    }
    for args in [
        vec!["rm", "0"],
        vec!["rm", "2147483648"],
        vec!["search", " "],
        vec!["ls", "--folder", "bad"],
        vec!["--api-key", KEY, "folders"],
        vec!["ls", "--api-key=fixture-only-sensitive-value"],
    ] {
        check(server.td(&args).output().unwrap(), 2);
    }
    check(
        server
            .td(&["folders"])
            .env_remove("TD_API_KEY")
            .output()
            .unwrap(),
        3,
    );
    for key in ["", "   ", "forged\r\nInjected: value"] {
        check(
            server
                .td(&["folders"])
                .env("TD_API_KEY", key)
                .output()
                .unwrap(),
            3,
        );
    }
    assert!(server.requests.try_recv().is_err());
}

#[test]
fn key_file_precedes_environment_and_stdin_is_not_a_key_source() {
    let server = Server::new(api);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("api-key");
    fs::write(&path, format!("{KEY}\r\n")).unwrap();
    let result = server
        .td(&["folders", "--api-key-file"])
        .arg(&path)
        .env("TD_API_KEY", "wrong")
        .output()
        .unwrap();
    assert!(check(result, 0).contains("Archive"));
    server.got("GET /api/v1/folders");
    let result = server
        .td(&["folders"])
        .env_remove("TD_API_KEY")
        .stdin(fs::File::open(&path).unwrap())
        .output()
        .unwrap();
    check(result, 3);
    assert!(server.requests.try_recv().is_err());
}

#[test]
fn proxy_redirect_and_server_errors_cannot_leak_the_key() {
    let sink = Server::new(api);
    let target = sink.url.clone();
    let server =
        Server::new(move |_| reply(302, b"", &format!("Location: {target}/api/v1/folders\r\n")));
    let result = server
        .td(&["folders"])
        .env("TD_API_URL", server.url.replace("127.0.0.1", "localhost"))
        .env("HTTP_PROXY", &sink.url)
        .env("http_proxy", &sink.url)
        .env("ALL_PROXY", &sink.url)
        .env("NO_PROXY", "")
        .env("no_proxy", "")
        .output()
        .unwrap();
    check(result, 4);
    server.got("GET /api/v1/folders");
    assert!(sink.requests.try_recv().is_err());
    let reflected = Server::new(|_| {
        reply(
            200,
            &serde_json::to_vec(&json!([{"name":KEY}])).unwrap(),
            "",
        )
    });
    check(reflected.td(&["folders", "--json"]).output().unwrap(), 4);
    for (http, code) in [(401, 3), (403, 3), (500, 4)] {
        let server = Server::new(move |_| reply(http, KEY.as_bytes(), ""));
        check(server.td(&["ls", "--json"]).output().unwrap(), code);
    }
}

#[test]
fn downloads_preserve_existing_files_and_clean_up_truncated_responses() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::new(|_| {
        b"HTTP/1.1 200 OK\r\nContent-Length: 50\r\nConnection: close\r\n\r\npartial".to_vec()
    });
    fs::write(dir.path().join("kept.bin"), b"original").unwrap();
    check(
        server
            .td(&["download", "7", "kept.bin"])
            .current_dir(dir.path())
            .output()
            .unwrap(),
        2,
    );
    assert_eq!(fs::read(dir.path().join("kept.bin")).unwrap(), b"original");
    assert!(server.requests.try_recv().is_err());
    check(
        server
            .td(&["download", "7", "new.bin"])
            .current_dir(dir.path())
            .output()
            .unwrap(),
        4,
    );
    server.got("GET /api/v1/files/7/download");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);

    let dest = dir.path().join("race.bin");
    let competing = dest.clone();
    let racer = Server::new(move |_| {
        fs::write(&competing, b"keep this").unwrap();
        reply(200, b"incoming", "")
    });
    check(racer.td(&["download", "7"]).arg(&dest).output().unwrap(), 2);
    assert_eq!(fs::read(dest).unwrap(), b"keep this");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
fn recursive_uploads_flatten_regular_files_without_following_links_or_uploading_the_key() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("input");
    fs::create_dir_all(root.join("nested")).unwrap();
    fs::write(root.join("a.txt"), b"first").unwrap();
    fs::write(root.join("nested/b.txt"), b"second").unwrap();
    let key = dir.path().join("key");
    fs::write(&key, KEY).unwrap();
    let server = Server::new(api);
    check(server.td(&["upload"]).arg(&root).output().unwrap(), 2);
    check(
        server
            .td(&["upload"])
            .arg(&key)
            .arg("--api-key-file")
            .arg(&key)
            .output()
            .unwrap(),
        2,
    );
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&key, root.join("link")).unwrap();
        std::os::unix::fs::symlink(&root, root.join("cycle")).unwrap();
        check(
            server
                .td(&["upload", "--recursive"])
                .arg(root.join("cycle"))
                .output()
                .unwrap(),
            2,
        );
    }
    let uploaded = json_result(
        server
            .td(&["upload", "--recursive", "--folder", "9"])
            .arg(&root)
            .arg("--api-key-file")
            .arg(&key),
    );
    assert_eq!(uploaded.as_array().unwrap().len(), 2);
    server.got("POST /api/v1/upload-batches");
    for name in ["a.txt", "b.txt"] {
        let body = String::from_utf8(server.got("POST /api/v1/files").body).unwrap();
        assert!(body.contains(&format!("filename=\"{name}\"")) && !body.contains(KEY));
    }
    assert!(server.requests.try_recv().is_err());
}

#[test]
fn an_interrupted_recursive_upload_reports_only_confirmed_files() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["a", "b", "c"] {
        fs::write(dir.path().join(name), name.as_bytes()).unwrap();
    }
    let server = Server::new(|request| {
        if String::from_utf8_lossy(&request.body).contains("filename=\"b\"") {
            reply(500, b"failed", "")
        } else {
            api(request)
        }
    });
    let stdout = check(
        server
            .td(&["upload", "--recursive", "--json"])
            .arg(dir.path())
            .output()
            .unwrap(),
        4,
    );
    let done: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(done.as_array().unwrap().len(), 1);
    server.got("POST /api/v1/upload-batches");
    server.got("POST /api/v1/files");
    server.got("POST /api/v1/files");
    assert!(server.requests.try_recv().is_err());
}

#[test]
fn expected_digest_is_verified_before_publishing_a_download() {
    let server = Server::new(|_| reply(200, b"abc", ""));
    let dir = tempfile::tempdir().unwrap();
    let digest = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    check(
        server
            .td(&["download", "7", "verified.bin", "--sha256", digest])
            .current_dir(dir.path())
            .output()
            .unwrap(),
        0,
    );
    server.got("GET /api/v1/files/7/download");
    assert_eq!(fs::read(dir.path().join("verified.bin")).unwrap(), b"abc");
    check(
        server
            .td(&["download", "7", "mismatch.bin", "--sha256", &"0".repeat(64)])
            .current_dir(dir.path())
            .output()
            .unwrap(),
        4,
    );
    server.got("GET /api/v1/files/7/download");
    assert!(!dir.path().join("mismatch.bin").exists());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    check(
        server
            .td(&["download", "7", "invalid.bin", "--sha256", "abc"])
            .current_dir(dir.path())
            .output()
            .unwrap(),
        2,
    );
    assert!(!dir.path().join("invalid.bin").exists());
}

#[test]
fn recursive_uploads_require_one_account_bound_batch_and_stop_on_revocation() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["a", "b", "c"] {
        fs::write(dir.path().join(name), name).unwrap();
    }
    let server = Server::new(|request| {
        if request.line == "POST /api/v1/upload-batches" {
            return reply(
                200,
                br#"{"token":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#,
                "",
            );
        }
        if request.batch.as_deref()
            != Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        {
            return reply(409, b"missing batch", "");
        }
        if String::from_utf8_lossy(&request.body).contains("filename=\"b\"") {
            return reply(409, b"account changed", "");
        }
        api(request)
    });
    let output = check(
        server
            .td(&["upload", "--recursive", "--json"])
            .arg(dir.path())
            .output()
            .unwrap(),
        4,
    );
    assert_eq!(
        serde_json::from_str::<Value>(&output)
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        1
    );
    server.got("POST /api/v1/upload-batches");
    for _ in 0..2 {
        assert_eq!(
            server.got("POST /api/v1/files").batch.as_deref(),
            Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        );
    }
    assert!(server.requests.try_recv().is_err());
    let legacy = Server::new(|_| reply(404, b"unsupported", ""));
    check(
        legacy
            .td(&["upload", "--recursive"])
            .arg(dir.path())
            .output()
            .unwrap(),
        4,
    );
    legacy.got("POST /api/v1/upload-batches");
    assert!(legacy.requests.try_recv().is_err());
}
