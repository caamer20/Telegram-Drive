use super::{planned, sync_states, telegram_file, Backend, Fixture};
use serde_json::{json, Value};
use std::fs;

fn mapping(fixture: &Fixture) -> (Backend, i64) {
    fixture.write(".integration-home", b"");
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    let pair = app.ok(
        json!({"command":"sync_seed_pair","folder":"library","direction":"download_only",
        "preferences":{"adoptMatchingFiles":true,"pauseOnConflicts":false}}),
    )["pairId"]
        .as_i64()
        .unwrap();
    fs::create_dir(fixture.path("sync-downloads")).unwrap();
    (app, pair)
}
fn cycle(pair: i64, files: &[Value]) -> Value {
    json!({"command":"sync_cycle","pairId":pair,"remoteFiles":files,"scanner":"incremental"})
}

#[test]
fn sync_unicode_adopts_the_same_file_and_preserves_its_native_spelling_after_restart() {
    let fixture = Fixture::new();
    let (mut app, pair) = mapping(&fixture);
    let raw = "Cafe\u{301}";
    let native = fixture.path("library").join(raw);
    fs::create_dir(&native).unwrap();
    let path = native.join(format!("{raw}.txt"));
    fs::write(&path, b"old").unwrap();
    fixture.write("sync-downloads/1", b"old");
    let mut files = [telegram_file(1, Some("Café.txt"), "Café/Café.txt", 3)];
    let plan = app.ok(cycle(pair, &files));
    assert_eq!(plan["baselined"], json!(["Café/Café.txt"]));
    assert!(planned(&plan).is_empty());
    app.stop();
    // Model an older release with an unnormalized Windows path. Keep its
    // baseline hashes and Telegram identity, including through replacement.
    let db = sqlite::open(fixture.path("shares.db")).unwrap();
    db.execute(format!(
        "UPDATE sync_state SET relative_path='{raw}\\{raw}.txt'"
    ))
    .unwrap();
    drop(db);
    let mut app = Backend::start(&fixture.0);
    assert!(planned(&app.ok(cycle(pair, &files))).is_empty());
    fixture.write("sync-downloads/1", b"revised");
    files[0]["fileSize"] = json!(7);
    let edited = app.ok(cycle(pair, &files));
    assert_eq!(
        planned(&edited),
        [("Café/Café.txt".into(), "download".into())]
    );
    let result = app.ok(json!({"command":"sync_execute"}));
    assert_eq!(result[0]["success"], true, "{result}");
    assert_eq!(fs::read(&path).unwrap(), b"revised");
    assert_eq!(fs::read_dir(&native).unwrap().count(), 1);
    assert_eq!(fs::read_dir(fixture.path("library")).unwrap().count(), 1);
    assert_eq!(
        sync_states(&mut app, pair),
        [("Café/Café.txt".into(), "synced".into())]
    );
    assert!(planned(&app.ok(cycle(pair, &files))).is_empty());
    app.stop();
}

#[test]
fn sync_collisions_block_adoption_and_resolutions_including_ancestor_aliases() {
    let fixture = Fixture::new();
    let (mut app, pair) = mapping(&fixture);
    fixture.write("library/Report.pdf", b"keep");
    fixture.write("library/memo.txt", b"mine");
    let files = [
        telegram_file(9, Some("Memo.txt"), "", 4),
        telegram_file(1, Some("Report.pdf"), "", 4),
        telegram_file(2, Some("report.pdf"), "", 4),
        telegram_file(3, Some("a.txt"), "Ledger/a.txt", 1),
        telegram_file(4, Some("b.txt"), "ledger\\b.txt", 1),
        telegram_file(5, Some("Café.txt"), "", 1),
        telegram_file(6, Some("Cafe\u{301}.txt"), "", 1),
        telegram_file(7, Some("File"), "", 1),
        telegram_file(8, Some("nested.bin"), "File/nested.bin", 1),
    ];
    for _ in 0..2 {
        let plan = app.ok(cycle(pair, &files));
        assert_eq!(plan["conflicts"], 9, "{plan}");
        assert_eq!(plan["baselined"], json!([]));
        let operations = plan["operations"].as_array().unwrap();
        assert_eq!(operations.len(), 9);
        assert!(operations
            .iter()
            .all(|op| op["action"] == "conflict" && op["reason"] == "case_collision"));
        let rows = sync_states(&mut app, pair);
        assert_eq!(rows.len(), 9);
        assert!(rows.iter().all(|(_, status)| status == "conflict"));
        let result = app.ok(json!({"command":"sync_execute"}));
        assert!(result
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["action"] == "conflict" && r["success"] == false));
        assert_eq!(fixture.read("library/Report.pdf"), b"keep");
        assert_eq!(fixture.read("library/memo.txt"), b"mine");
        assert_eq!(fs::read_dir(fixture.path("library")).unwrap().count(), 2);
        let db = sqlite::open(fixture.path("shares.db")).unwrap();
        db.execute("UPDATE sync_state SET sync_status='keep_remote'")
            .unwrap();
    }
    app.stop();
}

#[test]
fn sync_rechecks_disk_spelling_when_a_directory_changes_after_planning() {
    let fixture = Fixture::new();
    let (mut app, pair) = mapping(&fixture);
    fixture.write("sync-downloads/1", b"remote");
    let files = [telegram_file(1, Some("item.bin"), "Records/item.bin", 6)];
    let plan = app.ok(cycle(pair, &files));
    assert_eq!(
        planned(&plan),
        [("Records/item.bin".into(), "download".into())]
    );
    fs::create_dir(fixture.path("library/records")).unwrap();
    fixture.write("library/records/untouched.bin", b"keep");
    let result = app.ok(json!({"command":"sync_execute"}));
    assert_eq!(result[0]["action"], "conflict", "{result}");
    assert_eq!(result[0]["success"], false);
    assert_eq!(fixture.read("library/records/untouched.bin"), b"keep");
    assert!(!fixture.path("library/Records/item.bin").exists());
    assert_eq!(
        sync_states(&mut app, pair),
        [("Records/item.bin".into(), "conflict".into())]
    );
    app.stop();
}

#[test]
fn sync_refuses_to_merge_ambiguous_legacy_rows() {
    let fixture = Fixture::new();
    let (mut app, pair) = mapping(&fixture);
    let db = sqlite::open(fixture.path("shares.db")).unwrap();
    for (id, path) in [(1, "Café/a.txt"), (2, "Cafe\u{301}\\a.txt")] {
        db.execute(format!("INSERT INTO sync_state(pair_id, relative_path, message_id, sync_status) VALUES ({pair},'{path}',{id},'conflict')")).unwrap();
    }
    drop(db);
    let before = app.ok(json!({"command":"sync_state","pairId":pair}));
    assert!(app.failure(cycle(pair, &[])).contains("case_collision"));
    assert_eq!(
        app.ok(json!({"command":"sync_state","pairId":pair})),
        before
    );
    app.stop();
}
