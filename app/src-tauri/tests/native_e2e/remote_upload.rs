//! The URL command sees an ordinary hostname. Only its resolution and
//! the final Telegram upload are substituted in this isolated child.
use super::*;
use std::{
    net::TcpListener,
    os::unix::fs::PermissionsExt,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
};

struct Server {
    port: u16,
    stop: Arc<AtomicBool>,
    requests: Arc<Mutex<Vec<String>>>,
    thread: Option<JoinHandle<()>>,
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.thread.take().unwrap().join().unwrap();
    }
}
impl Server {
    fn start(mode: &'static str, partial: PathBuf) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let (done, seen) = (stop.clone(), requests.clone());
        let thread = thread::spawn(move || {
            while !done.load(Ordering::Acquire) {
                let (mut socket, _) = match listener.accept() {
                    Ok(conn) => conn,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    Err(e) => panic!("{e}"),
                };
                socket.set_nonblocking(false).unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut reader = BufReader::new(socket.try_clone().unwrap());
                let mut header = String::new();
                while reader.read_line(&mut header).unwrap() != 0 && !header.ends_with("\r\n\r\n") {
                }
                let mut log = seen.lock().unwrap();
                let first = log.is_empty();
                let ranged = header.to_lowercase().contains("\r\nrange:");
                log.push(header.to_lowercase());
                drop(log);
                let validator = match mode {
                    "missing" => "",
                    "modified" | "changed_date" => {
                        "Last-Modified: Tue, 15 Nov 1994 08:12:31 GMT\r\n"
                    }
                    _ => "ETag: \"v1\"\r\n",
                };
                let (status, extra, body) = match mode {
                    "oversize" => ("200 OK", "Content-Length: 2000000001\r\n".to_owned(), ""),
                    "protected" => ("200 OK", "Content-Length: 1999999999\r\n".to_owned(), ""),
                    "redirect" => (
                        "302 Found",
                        format!(
                            "Content-Length: 0\r\nLocation: http://127.0.0.1:{port}/private\r\n"
                        ),
                        "",
                    ),
                    _ if first => (
                        "200 OK",
                        format!("Content-Length: 8\r\n{validator}"),
                        "AAAA",
                    ),
                    _ if ranged && mode != "ignored" => {
                        let validator = if mode == "changed_date" {
                            "Last-Modified: Tue, 15 Nov 1994 08:13:31 GMT\r\n"
                        } else if mode == "changed" {
                            "ETag: \"v2\"\r\n"
                        } else {
                            validator
                        };
                        let range = if mode == "bad_range" { "3-6" } else { "4-7" };
                        ("206 Partial Content",format!("Content-Length: 4\r\nContent-Range: bytes {range}/8\r\n{validator}"),"BBBB")
                    }
                    _ => (
                        "200 OK",
                        "Content-Length: 8\r\nETag: \"v2\"\r\n".to_owned(),
                        "BBBBBBBB",
                    ),
                };
                write!(socket,"HTTP/1.1 {status}\r\nConnection: close\r\nAccept-Ranges: bytes\r\n{extra}\r\n{body}").unwrap();
                socket.flush().unwrap();
                if body == "AAAA" {
                    let deadline = Instant::now() + Duration::from_secs(3);
                    while Instant::now() < deadline
                        && !std::fs::metadata(&partial).is_ok_and(|m| m.len() == 4)
                    {
                        thread::sleep(Duration::from_millis(10));
                    }
                    // End the response before its declared length.
                }
            }
        });
        Self {
            port,
            stop,
            requests,
            thread: Some(thread),
        }
    }
    fn request(&self) -> Value {
        json!({"command":"remote_upload_fixture","port":self.port})
    }
}

fn start(fixture: &Fixture) -> (Backend, PathBuf) {
    fixture.write(".integration-home", b"");
    fixture.write(".video-upload-fixture", b"");
    std::fs::create_dir(fixture.path("video-upload-scratch")).unwrap();
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    app.ok(json!({"command":"integration_prepare"}));
    let root = app.ok(json!({"command":"staging_root","parent":"video-upload-scratch"}));
    let path = fixture
        .path("video-upload-scratch")
        .join(root["name"].as_str().unwrap())
        .join("tg_drive_url-fixture.tmp");
    (app, path)
}

#[test]
fn url_upload_refuses_declared_oversize_and_private_redirects_before_receiving_a_file() {
    let fixture = Fixture::new();
    let (mut app, path) = start(&fixture);
    for mode in ["oversize", "protected", "redirect"] {
        let server = Server::start(mode, path.clone());
        let mut request = server.request();
        if mode == "protected" {
            request["mode"] = json!("vault");
        }
        let error = app.failure(request);
        assert!(
            error.contains(if mode == "redirect" {
                "private"
            } else {
                "FILE_TOO_LARGE"
            }),
            "{error}"
        );
        assert_eq!(server.requests.lock().unwrap().len(), 1);
        assert!(!path.exists());
        assert!(!path.with_extension("tmp.meta.json").exists());
    }
}

#[test]
fn url_upload_resumes_only_identical_validated_ranges_and_drops_both_staging_files() {
    let fixture = Fixture::new();
    let (mut app, path) = start(&fixture);
    let sidecar = path.with_extension("tmp.meta.json");
    for mode in [
        "changed",
        "keep",
        "modified",
        "missing",
        "bad_range",
        "ignored",
        "changed_date",
        "url",
        "cancel",
        "cancel_only",
    ] {
        let server = Server::start(mode, path.clone());
        let request = server.request();
        app.failure(request.clone());
        if mode != "missing" {
            assert_eq!(std::fs::read(&path).unwrap(), b"AAAA");
            assert_eq!(
                std::fs::metadata(&sidecar).unwrap().permissions().mode() & 0o777,
                0o600
            );
            let meta: Value = serde_json::from_slice(&std::fs::read(&sidecar).unwrap()).unwrap();
            assert_eq!(
                meta["url"],
                format!("http://remote-upload.invalid:{}/download.bin", server.port)
            );
        }
        if mode == "cancel_only" {
            let mut request = request;
            request["cancelOnly"] = json!(true);
            app.ok(request);
        } else if mode == "cancel" {
            let mut request = request;
            request["cancel"] = json!(true);
            assert!(app.failure(request).contains("cancelled"));
        } else {
            let mut request = request;
            if mode == "url" {
                request["otherUrl"] = json!(true);
            }
            let result = app.ok(request);
            assert_eq!(
                result,
                if matches!(mode, "keep" | "modified") {
                    "AAAABBBB"
                } else {
                    "BBBBBBBB"
                }
            );
            let requests = server.requests.lock().unwrap();
            if matches!(mode, "missing" | "url") {
                assert!(!requests[1].contains("\r\nrange:"));
            } else {
                assert!(requests[1].contains("range: bytes=4-\r\n"));
                let expected = if matches!(mode, "modified" | "changed_date") {
                    "if-range: tue, 15 nov 1994 08:12:31 gmt\r\n"
                } else {
                    "if-range: \"v1\"\r\n"
                };
                assert!(requests[1].contains(expected));
            }
            if matches!(mode, "changed" | "changed_date" | "bad_range") {
                assert_eq!(requests.len(), 3);
                assert!(!requests[2].contains("\r\nrange:"));
            } else {
                assert_eq!(requests.len(), 2);
            }
        }
        assert!(!path.exists());
        assert!(!sidecar.exists());
    }
}

#[test]
fn zipped_folder_refuses_an_oversized_sparse_source_before_opening_it() {
    let fixture = Fixture::new();
    let (mut app, _) = start(&fixture);
    let folder = fixture.path("oversized");
    std::fs::create_dir(&folder).unwrap();
    let source = std::fs::File::create(folder.join("large.bin")).unwrap();
    source.set_len(2_000_000_001).unwrap();
    source
        .set_permissions(std::fs::Permissions::from_mode(0o000))
        .unwrap();
    drop(source);
    let error = app.failure(json!({"command":"remote_upload_fixture","zip":"oversized"}));
    assert!(error.contains("source safety limit"), "{error}");
}
#[test]
fn zipped_folder_checks_protected_overhead_when_protection_is_selected_after_staging() {
    let fixture = Fixture::new();
    let (mut app, _) = start(&fixture);
    std::fs::create_dir(fixture.path("small")).unwrap();
    let error =
        app.failure(json!({"command":"remote_upload_fixture","zip":"small","mode":"vault"}));
    assert!(error.contains("FILE_TOO_LARGE"), "{error}");
}
