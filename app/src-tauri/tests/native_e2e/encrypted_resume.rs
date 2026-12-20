//! Restart the child with parts 1 and 2 dispatched but no confirmed prefix.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use sha2::{Digest, Sha256};

fn upload() -> Value {
    json!({"command":"upload_resumable","source":"report.bin","sink":"parts","protected":true})
}
fn checkpoint(fixture: &Fixture) -> Value {
    let conn = sqlite::open(fixture.path("workspace/101/workspace.db")).unwrap();
    let mut stmt = conn
        .prepare("SELECT value FROM workspace_records WHERE kind='upload-session-v1'")
        .unwrap();
    assert_eq!(stmt.next().unwrap(), sqlite::State::Row);
    serde_json::from_str(&stmt.read::<String, _>(0).unwrap()).unwrap()
}
fn interrupt(fixture: &Fixture) -> Value {
    fixture.write("report.bin", vec![0x31; LARGE_UPLOAD_BYTES]);
    // Even an aged checkpoint must still refer to an older, settled source.
    set_modified(
        &fixture.path("report.bin"),
        SystemTime::now() - Duration::from_secs(86_400),
    );
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    app.ok(json!({"command":"vault_create","passphrase":"synthetic vault passphrase"}));
    let mut request = upload();
    request["failAtPart"] = json!(0);
    assert!(app.failure(request).contains("connection reset"));
    app.stop();
    let saved = checkpoint(fixture);
    assert_eq!(saved["completed_parts"], 0);
    for part in [1, 2] {
        assert!(fixture
            .path(&format!("parts/{}-{part}.part", saved["file_id"]))
            .is_file());
    }
    saved
}
fn unlock(fixture: &Fixture) -> Backend {
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"vault_unlock","passphrase":"synthetic vault passphrase"}));
    app
}
fn fresh(app: &mut Backend, fixture: &Fixture, previous: &Value) {
    let result = app.ok(upload());
    let saved = checkpoint(fixture);
    let header = |v: &Value| {
        STANDARD
            .decode(v["envelope_header"].as_str().unwrap())
            .unwrap()
    };
    let before = header(previous);
    let after = header(&saved);
    assert_ne!(before[8..24], after[8..24], "UUID reused");
    assert_ne!(before[50..66], after[50..66], "nonce prefix reused");
    assert_ne!(result["fileId"], previous["file_id"]);
    assert_eq!(result["resumedParts"], 0);
    assert_eq!(result["continuedEnvelope"], false);
    let digest = Sha256::digest(fixture.read("report.bin"));
    let proof = saved["source_full_sha256"].as_str().unwrap();
    assert_ne!(proof, format!("{digest:x}"));
    assert_ne!(proof, STANDARD.encode(digest));
    app.ok(json!({"command":"upload_assemble","sink":"parts","fileId":result["fileId"],"totalParts":result["totalParts"],"destination":"result.tdenc"}));
    app.ok(json!({"command":"read_envelope","source":"result.tdenc","destination":"verified.bin"}));
    assert!(fixture.read("verified.bin") == fixture.read("report.bin"));
}

#[test]
fn expired_protected_checkpoint_restarts_with_fresh_parts_on_an_unchanged_source() {
    let fixture = Fixture::new();
    let previous = interrupt(&fixture);
    let query = json!({"command":"upload_session","source":"report.bin","protected":true});
    // Age the disposable durable record, without advancing the scheduler's
    // separate clock or changing the source, contents or proof.
    let age_record = |seconds: i64| {
        let created = previous["created_at"].as_i64().unwrap() - seconds;
        sqlite::open(fixture.path("workspace/101/workspace.db")).unwrap()
            .execute(format!("UPDATE workspace_records SET value=json_set(value,'$.created_at',{created},'$.updated_at',{created}) WHERE kind='upload-session-v1'"))
            .unwrap();
        let aged = checkpoint(&fixture);
        assert_eq!(aged["source"], previous["source"]);
        assert_eq!(aged["source_full_sha256"], previous["source_full_sha256"]);
    };
    age_record(11 * 3600);
    let mut app = unlock(&fixture);
    assert_eq!(app.ok(query.clone())["fileId"], previous["file_id"]);
    app.stop();
    age_record(12 * 3600 + 1);
    let mut app = unlock(&fixture);
    assert_eq!(app.ok(query), Value::Null);
    fresh(&mut app, &fixture, &previous);
}

#[test]
fn changed_dispatched_part_with_original_size_and_timestamp_rotates_the_envelope() {
    let fixture = Fixture::new();
    let saved = interrupt(&fixture);
    let path = fixture.path("report.bin");
    let metadata = std::fs::metadata(&path).unwrap();
    let mut source = fixture.read("report.bin");
    source[1_100_000] ^= 1;
    fixture.write("report.bin", &source);
    set_modified(&path, metadata.modified().unwrap());
    assert_eq!(
        std::fs::metadata(&path).unwrap().modified().unwrap(),
        metadata.modified().unwrap()
    );
    assert_eq!(std::fs::metadata(&path).unwrap().len(), metadata.len());
    fresh(&mut unlock(&fixture), &fixture, &saved);
}

#[test]
fn missing_or_tampered_legacy_proof_cannot_authorize_reuse() {
    for statement in [
        "json_remove(value,'$.source_full_sha256')",
        "json_set(value,'$.source_full_sha256','corrupt')",
    ] {
        let fixture = Fixture::new();
        let saved = interrupt(&fixture);
        sqlite::open(fixture.path("workspace/101/workspace.db"))
            .unwrap()
            .execute(format!(
                "UPDATE workspace_records SET value={statement} WHERE kind='upload-session-v1'"
            ))
            .unwrap();
        fresh(&mut unlock(&fixture), &fixture, &saved);
    }
}

#[test]
fn edits_after_source_validation_never_overwrite_dispatched_ciphertext() {
    let fixture = Fixture::new();
    let saved = interrupt(&fixture);
    let part = format!("parts/{}-2.part", saved["file_id"]);
    let original = fixture.read(&part);
    let mut app = unlock(&fixture);
    let mut request = upload();
    request["editAfterPreparation"] = json!(true);
    let result = app.request(request);
    assert!(
        fixture.read(&part) == original,
        "different ciphertext sent under the same key and nonce"
    );
    assert_eq!(result["ok"], false);
    fresh(&mut app, &fixture, &saved);
}
