//! Real inventory scheduling and durable cursors in the child process. The
//! Telegram history and publication acknowledgement are controlled boundaries.
use super::{Backend, Fixture};
use serde_json::{json, Value};

const SOURCE: &str = "saved-upload.json";

// The Unix fixture supplies ordinary Telegram documents to cmd_get_files. The
// real classifier, folder publication and persistent desktop cache run here.
#[cfg(unix)]
#[test]
fn saved_document_publication_reaches_the_desktop_listing_and_survives_reopen() {
    let fixture = Fixture::new();
    fixture.write("fixture.txt", b"synthetic receipt");
    let (mut app, _) = super::multipart::prepare(&fixture);
    let inject = |folder: Option<i64>, name: &str| {
        json!({"command":"multipart_fixture","action":"inject","folder":folder,
            "name":name,"caption":"","mime":"text/plain","data_path":"fixture.txt"})
    };
    let list = |folder: Option<i64>| json!({"command":"multipart_fixture","action":"list","folder":folder});
    let cached = json!({"command":"multipart_fixture","action":"cached_files","folder":null});
    let earlier = app.ok(inject(None, "Earlier.txt"));
    let first = app.ok(list(None));
    assert_eq!(first["complete"], true);
    assert_eq!(first["files"][0]["id"], earlier);
    let channel = app.ok(inject(Some(10), "Channel.txt"));
    let other = app.ok(list(Some(10)));
    assert_eq!(other["files"].as_array().unwrap().len(), 1);
    assert_eq!(other["files"][0]["id"], channel);
    let posted = app.ok(inject(None, "Receipt.txt"));
    let verify = |rows: &Value| {
        let rows = rows.as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows
            .iter()
            .any(|row| row["id"] == earlier && row["name"] == "Earlier.txt"));
        assert!(rows
            .iter()
            .any(|row| row["id"] == posted && row["name"] == "Receipt.txt"));
    };
    let current = app.ok(list(None));
    assert_eq!(current["ownerId"], "101");
    assert_eq!(current.get("folderId"), Some(&Value::Null));
    assert_eq!(current["complete"], true);
    verify(&current["files"]);
    verify(&app.ok(cached.clone()));
    app.stop();

    let (mut app, _) = super::multipart::prepare(&fixture);
    verify(&app.ok(cached));
    let reopened = app.ok(list(None));
    assert_eq!(reopened["complete"], true);
    verify(&reopened["files"]);
    let snapshot = app.ok(json!({"command":"multipart_fixture","action":"snapshot"}));
    assert_eq!(snapshot["events"].as_array().unwrap().len(), 3);
    app.stop();
}

fn publish(app: &mut Backend) {
    app.ok(json!({"command":"inventory_upload_published","owner":"101","folder":null}));
}

fn read(owner: &str, folder: Option<i64>) -> Value {
    json!({"command":"inventory_list","owner":owner,"folder":folder,"source":SOURCE})
}

fn assert_document(list: &Value, name: &str) {
    assert_eq!(list["complete"], true);
    let matches = list["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["id"] == 42)
        .collect::<Vec<_>>();
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0]["name"], name);
}

fn held_desktop_walk(fixture: &Fixture) -> Backend {
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    fixture.write(
        SOURCE,
        json!({
            "historyGate":true,"highwater":41,"rows":[{"id":41,"name":"Earlier.txt"}]
        })
        .to_string(),
    );
    app.ok(json!({
        "command":"inventory_watch_start","owner":"101","folder":null,"source":SOURCE,
        "poll":true
    }));
    app
}

#[test]
fn inventory_late_desktop_waiter_observes_upload_during_a_forced_cold_walk() {
    let fixture = Fixture::new();
    let mut app = held_desktop_walk(&fixture);
    // The first call has captured the old history but cannot return it yet.
    fixture.write(
        SOURCE,
        json!({
            "highwater":42,"rows":[{"id":41,"name":"Earlier.txt"},{"id":42,"name":"Receipt.txt"}]
        })
        .to_string(),
    );
    publish(&mut app);
    let mut after = read("101", None);
    after["poll"] = json!(true);
    after["releaseAfterJoining"] = json!(true);
    let latest = app.ok(after);
    assert_document(&latest, "Receipt.txt");
    assert_eq!(latest["rows"].as_array().unwrap().len(), 2);
    assert_eq!(latest["rows"][1]["id"], 41);
    assert_eq!(latest["historyCalls"], 2);
    assert_eq!(latest["lookupBatches"], 0);
    assert!(app
        .failure(json!({"command":"inventory_watch_finish"}))
        .contains("INVENTORY_CHANGED"));
    let warm = app.ok(read("101", None));
    assert_eq!(warm["rows"], latest["rows"]);
    assert_eq!(warm["historyCalls"], 2);
    app.stop();
}

#[test]
fn inventory_waiters_registered_before_upload_both_reject_the_old_snapshot() {
    let fixture = Fixture::new();
    let mut app = held_desktop_walk(&fixture);
    let mut before = read("101", None);
    before["poll"] = json!(true);
    before["releaseAfterJoining"] = json!(true);
    before["publishAfterJoining"] = json!(true);
    assert!(app.failure(before).contains("INVENTORY_CHANGED"));
    assert!(app
        .failure(json!({"command":"inventory_watch_finish"}))
        .contains("INVENTORY_CHANGED"));
    fixture.write(
        SOURCE,
        json!({
            "highwater":42,"rows":[{"id":41,"name":"Earlier.txt"},{"id":42,"name":"Receipt.txt"}]
        })
        .to_string(),
    );
    let mut newer = read("101", None);
    newer["poll"] = json!(true);
    let latest = app.ok(newer);
    assert_document(&latest, "Receipt.txt");
    assert_eq!(latest["historyCalls"], 2);
    app.stop();
}

#[test]
fn inventory_identical_forced_desktop_waiters_share_one_authoritative_walk() {
    let fixture = Fixture::new();
    let mut app = held_desktop_walk(&fixture);
    let mut same = read("101", None);
    same["poll"] = json!(true);
    same["releaseAfterJoining"] = json!(true);
    let shared = app.ok(same);
    assert_eq!(shared["historyCalls"], 1);
    assert_eq!(shared["complete"], true);
    assert_eq!(shared["rows"][0]["id"], 41);
    assert_eq!(
        app.ok(json!({"command":"inventory_watch_finish"})),
        shared["rows"]
    );
    app.stop();
}

#[test]
fn inventory_duplicate_upload_notices_restart_and_matching_peer_ids_remain_scoped() {
    let fixture = Fixture::new();
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    fixture.write(
        SOURCE,
        json!({"highwater":42,"rows":[{"id":42,"name":"Channel.txt"}]}).to_string(),
    );
    let channel = app.ok(read("101", Some(9)));
    assert_document(&channel, "Channel.txt");
    fixture.write(
        SOURCE,
        json!({"highwater":41,"rows":[{"id":41,"name":"Earlier.txt"}]}).to_string(),
    );
    let initial = app.ok(read("101", None));
    assert_eq!(initial["historyWalks"], 2);
    fixture.write(
        SOURCE,
        json!({
            "highwater":42,"rows":[{"id":41,"name":"Earlier.txt"},{"id":42,"name":"Receipt.txt"}]
        })
        .to_string(),
    );
    publish(&mut app);
    publish(&mut app);
    let mut concurrent = read("101", None);
    concurrent["command"] = json!("inventory_parallel");
    let uploaded = app.ok(concurrent);
    assert_document(&uploaded, "Receipt.txt");
    assert_eq!(uploaded["rows"].as_array().unwrap().len(), 2);
    assert_eq!(uploaded["historyCalls"], 3);
    assert_eq!(uploaded["historyWalks"], 2);
    assert_eq!(uploaded["lookupBatches"], 0);
    let kept = app.ok(read("101", Some(9)));
    assert_document(&kept, "Channel.txt");
    assert_eq!(kept["historyCalls"], 3);
    app.stop();

    let mut app = Backend::start(&fixture.0);
    let restarted = app.ok(read("101", None));
    assert_document(&restarted, "Receipt.txt");
    assert_eq!(restarted["historyCalls"], 1);
    assert_eq!(restarted["rows"], uploaded["rows"]);
    app.ok(json!({"command":"seed_account","owner":202}));
    assert!(app.failure(read("101", None)).contains("ACCOUNT_CHANGED"));
    fixture.write(
        SOURCE,
        json!({"highwater":42,"rows":[{"id":42,"name":"Other.txt"}]}).to_string(),
    );
    let work = app.ok(read("202", None));
    assert_document(&work, "Other.txt");
    assert_eq!(work["rows"].as_array().unwrap().len(), 1);
    app.stop();
}
