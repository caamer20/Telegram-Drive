//! Real upload commands across a process restart with a lost Telegram reply.
use super::{
    multipart::{prepare, upload},
    *,
};

const PASSWORD: &str = "synthetic multipart vault passphrase";
const SOURCE: &str = "local-confidential-name.bin";

fn snapshot(app: &mut Backend) -> Value {
    app.ok(json!({"command":"multipart_fixture","action":"snapshot"}))
}

#[test]
fn tdmp1_interrupted_send_requires_matching_source_credentials_and_remote_bytes() {
    let fixture = Fixture::new();
    let mut content = synthetic_bytes(700 * 1024, 41);
    fixture.write(SOURCE, &content);
    let (mut app, prepared) = prepare(&fixture);
    app.ok(json!({"command":"vault_create","passphrase":PASSWORD}));
    let mut request = upload(SOURCE, true);
    request["mode"] = json!("vault_and_passphrase");
    request["prompt"] = json!("original slice passphrase");
    request["fault"] = json!("lost_reply");
    app.failure(request.clone());
    let state = snapshot(&mut app);
    assert_eq!(state["rows"].as_array().unwrap().len(), 1);
    app.stop();

    // Receipts may reveal remote grouping IDs, but not the protected name
    // or a public plaintext fingerprint.
    use sha2::{Digest, Sha256};
    let digest = format!("{:x}", Sha256::digest(&content[..256 * 1024]));
    {
        use std::os::unix::fs::PermissionsExt;
        let path = Path::new(prepared["root"].as_str().unwrap()).join("transfers.db");
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let conn = sqlite::open(&path).unwrap();
        let mut rows = conn
            .prepare("SELECT value FROM transfer_multipart_parts")
            .unwrap();
        let mut count = 0;
        while rows.next().unwrap() == sqlite::State::Row {
            let value = rows.read::<String, _>(0).unwrap();
            assert!(!value.contains(SOURCE) && !value.contains(&digest));
            count += 1;
        }
        assert!(count >= 2);
    }
    let (mut app, _) = prepare(&fixture);
    app.ok(json!({"command":"vault_unlock","passphrase":PASSWORD}));
    request.as_object_mut().unwrap().remove("fault");
    let mut wrong = request.clone();
    wrong["prompt"] = json!("different passphrase");
    app.failure(wrong);
    let path = fixture.path(SOURCE);
    let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
    fixture.write(SOURCE, &content[..1234]);
    assert!(app
        .failure(request.clone())
        .contains("existing multipart upload"));
    content[222] ^= 1;
    fixture.write(SOURCE, &content);
    set_modified(&path, modified);
    app.failure(request.clone());
    content[222] ^= 1;
    fixture.write(SOURCE, &content);
    set_modified(&path, modified);
    let remote = format!(
        "synthetic-telegram/document-{}",
        state["rows"][0]["document"]
    );
    let mut bytes = fixture.read(&remote);
    *bytes.last_mut().unwrap() ^= 1;
    fixture.write(&remote, &bytes);
    app.failure(request.clone());
    assert_eq!(snapshot(&mut app)["rows"], state["rows"]);
    *bytes.last_mut().unwrap() ^= 1;
    fixture.write(&remote, bytes);
    app.ok(request);
    let state = snapshot(&mut app);
    assert_eq!(state["rows"].as_array().unwrap().len(), 4);
    assert_eq!(
        state["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["event"] == "publish")
            .count(),
        4
    );
}

#[test]
fn tdmp1_lost_manifest_reply_is_reconciled_without_another_publication() {
    let fixture = Fixture::new();
    fixture.write(SOURCE, synthetic_bytes(700 * 1024, 84));
    let (mut app, _) = prepare(&fixture);
    let mut request = upload(SOURCE, false);
    request["fault"] = json!("lost_manifest_reply");
    app.failure(request);
    let sent = snapshot(&mut app);
    assert_eq!(sent["rows"].as_array().unwrap().len(), 4);
    app.stop();
    let (mut app, _) = prepare(&fixture);
    assert_eq!(app.ok(upload(SOURCE, false)), 4);
    let recovered = snapshot(&mut app);
    assert_eq!(recovered["rows"], sent["rows"]);
    assert_eq!(
        recovered["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["event"] == "publish")
            .count(),
        4
    );
}

#[test]
fn tdmp1_a_replacement_between_send_receipt_and_refetch_cannot_become_trusted() {
    let fixture = Fixture::new();
    fixture.write(SOURCE, synthetic_bytes(700 * 1024, 91));
    let (mut app, _) = prepare(&fixture);
    let mut request = upload(SOURCE, false);
    request["fault"] = json!("swapped_after_receipt");
    app.failure(request);
    let before = snapshot(&mut app);
    assert_eq!(before["rows"].as_array().unwrap().len(), 1);
    app.stop();
    let (mut app, _) = prepare(&fixture);
    app.failure(upload(SOURCE, false));
    assert_eq!(snapshot(&mut app)["rows"], before["rows"]);
}
