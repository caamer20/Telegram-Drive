//! Real Folder Sync cycles and shares.db upgrades across native restarts.
use super::{planned, sync_states, telegram_file, Backend, Fixture};
use serde_json::{json, Value};

fn setup(count: usize) -> (Fixture, Backend, i64, Vec<Value>) {
    let fixture = Fixture::new();
    fixture.write(".integration-home", b"");
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    let pair = app.ok(json!({"command":"sync_seed_pair","folder":"library",
        "preferences":{"adoptMatchingFiles":true,"propagateDeletions":true}}))["pairId"]
        .as_i64()
        .unwrap();
    let mut files = Vec::new();
    for i in 1..=count {
        let name = format!("{i}.txt");
        fixture.write(&format!("library/{name}"), b"unchanged");
        files.push(telegram_file(i as i32, Some(&name), "", 9));
    }
    (fixture, app, pair, files)
}
fn plan(pair: i64, files: &[Value]) -> Value {
    json!({"command":"sync_cycle","pairId":pair,"remoteFiles":files})
}
fn exec(fixture: &Fixture, sql: &str) {
    sqlite::open(fixture.path("shares.db"))
        .unwrap()
        .execute(sql)
        .unwrap();
}
fn count(db: &sqlite::Connection, sql: &str) -> i64 {
    let mut q = db.prepare(sql).unwrap();
    assert_eq!(q.next().unwrap(), sqlite::State::Row);
    q.read(0).unwrap()
}

// Reproduce the Windows driver startup and sync stack pressure on the Mac
// development host. Limit only this child, including its first request.
#[cfg(target_os = "macos")]
#[test]
fn low_stack_driver_executes_sync_and_persists_the_result_after_restart() {
    let fixture = Fixture::new();
    fixture.write(".integration-home", b"");
    let mut command = std::process::Command::new("/bin/sh");
    command
        .args(["-c", r#"ulimit -s 768 && exec "$@""#, "driver"])
        .arg(env!("CARGO_BIN_EXE_native-e2e-driver"));
    let mut app = Backend::start_with(&fixture.0, command);
    app.ok(json!({"command":"seed_account","owner":101}));
    let pair = app.ok(json!({"command":"sync_seed_pair","folder":"library",
        "preferences":{"adoptMatchingFiles":true,"propagateDeletions":true}}))["pairId"]
        .as_i64()
        .unwrap();
    fixture.write("library/item.txt", b"unchanged");
    let files = [telegram_file(1, Some("item.txt"), "", 9)];
    assert!(planned(&app.ok(plan(pair, &files))).is_empty());
    assert_eq!(sync_states(&mut app, pair).len(), 1);
    assert_eq!(planned(&app.ok(plan(pair, &[]))).len(), 1);
    let results = app.ok(json!({"command":"sync_execute"}));
    assert_eq!(results[0]["action"], "delete_local");
    assert_eq!(results[0]["success"], true);
    app.stop();

    let mut app = Backend::start(&fixture.0);
    assert!(sync_states(&mut app, pair).is_empty());
    assert!(!fixture.path("library/item.txt").exists());
    app.stop();
}

#[test]
fn sync_threshold_allows_one_of_one_and_half_but_blocks_every_multi_file_majority() {
    for (total, removed, blocked) in [
        (1, 1, false),
        (2, 2, true),
        (3, 2, true),
        (4, 3, true),
        (4, 2, false),
    ] {
        let (fixture, mut app, pair, files) = setup(total);
        let baseline = app.ok(plan(pair, &files));
        assert!(planned(&baseline).is_empty());
        let request = plan(pair, &files[removed..]);
        if blocked {
            let error = app.failure(request);
            assert!(error.contains(&format!("mass deletion protection stopped {removed} deletes across {total} synced files")),"{error}");
        } else {
            let prepared = app.ok(request);
            assert_eq!(planned(&prepared).len(), removed);
            let results = app.ok(json!({"command":"sync_execute"}));
            assert_eq!(results.as_array().unwrap().len(), removed);
            assert!(results
                .as_array()
                .unwrap()
                .iter()
                .all(|r| r["success"] == true && r["action"] == "delete_local"));
        }
        for index in 1..=total {
            let path = fixture.path(&format!("library/{index}.txt"));
            if blocked || index > removed {
                assert_eq!(std::fs::read(&path).unwrap(), b"unchanged");
            } else {
                assert!(!path.exists());
            }
        }
        assert_eq!(
            sync_states(&mut app, pair).len(),
            if blocked { total } else { total - removed }
        );
        app.stop();
    }
}

const FAIL_INSERT: &str = "CREATE TRIGGER stop_second BEFORE INSERT ON sync_state
    WHEN NEW.relative_path='2.txt' BEGIN SELECT RAISE(ABORT,'fixture-write-failure'); END";

#[test]
fn sync_baselines_roll_back_as_a_batch_and_retry_on_restart() {
    let (fixture, mut app, pair, files) = setup(2);
    exec(&fixture, FAIL_INSERT);
    assert!(app
        .failure(plan(pair, &files))
        .contains("fixture-write-failure"));
    assert!(sync_states(&mut app, pair).is_empty());
    app.stop();
    exec(&fixture, "DROP TRIGGER stop_second");
    let mut app = Backend::start(&fixture.0);
    assert!(planned(&app.ok(plan(pair, &files))).is_empty());
    assert_eq!(sync_states(&mut app, pair).len(), 2);
    app.stop();
}

#[test]
fn sync_receipts_and_verified_results_never_commit_a_partial_batch() {
    let (fixture, mut app, pair, files) = setup(2);
    let receipts = json!({"command":"sync_record","results":[
        {"relativePath":"1.txt","action":"upload","success":true,"messageId":1,"publicationProof":{"messageId":1,"documentId":9001,"storedSize":9}},
        {"relativePath":"2.txt","action":"upload","success":true,"messageId":2,"publicationProof":{"messageId":2,"documentId":9002,"storedSize":9}}
    ], "uploadedFiles":files});
    app.ok(plan(pair, &[]));
    exec(&fixture, FAIL_INSERT);
    assert!(app
        .failure(receipts.clone())
        .contains("fixture-write-failure"));
    assert!(sync_states(&mut app, pair).is_empty());
    exec(
        &fixture,
        "DROP TRIGGER stop_second;
        CREATE TRIGGER stop_confirmation BEFORE UPDATE ON sync_state
        WHEN NEW.relative_path='2.txt' AND NEW.sync_status='synced'
        BEGIN SELECT RAISE(ABORT,'confirmation-failed'); END",
    );
    app.ok(plan(pair, &[]));
    assert!(app.failure(receipts).contains("confirmation-failed"));
    let pending = sync_states(&mut app, pair);
    assert_eq!(pending.len(), 2);
    assert!(pending.iter().all(|(_, state)| state == "syncing"));
    app.stop();
    exec(&fixture, "DROP TRIGGER stop_confirmation");
    let mut app = Backend::start(&fixture.0);
    assert!(planned(&app.ok(plan(pair, &files))).is_empty());
    assert!(sync_states(&mut app, pair)
        .iter()
        .all(|(_, s)| s == "synced"));
    app.stop();
}

#[test]
fn sync_database_upgrades_repair_orphans_and_enforce_parent_actions() {
    let (fixture, mut app, pair, files) = setup(1);
    app.ok(plan(pair, &files));
    app.stop();
    // An older connection allowed references to nonexistent parents.
    exec(&fixture,"PRAGMA foreign_keys=OFF;
        INSERT INTO sync_state(pair_id,relative_path) VALUES (999,'orphan.txt');
        INSERT INTO groups(id,name) VALUES (55,'library');
        INSERT INTO folder_metadata(channel_id,name,group_id) VALUES (41,'real',55),(42,'orphan',77);");
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"database"}));
    let db = sqlite::open(fixture.path("shares.db")).unwrap();
    assert_eq!(count(&db, "SELECT count(*) FROM sync_state"), 1);
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM folder_metadata WHERE channel_id=42 AND group_id IS NULL"
        ),
        1
    );
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM folder_metadata WHERE channel_id=41 AND group_id=55"
        ),
        1
    );
    // Delete just the parents inside a real application write. Read with
    // an independent handle before any startup repair could mask a failure.
    db.execute(format!(
        "CREATE TRIGGER remove_parent AFTER INSERT ON sync_pairs BEGIN
        DELETE FROM sync_pairs WHERE id={pair};
        DELETE FROM groups WHERE id=55; END"
    ))
    .unwrap();
    app.ok(json!({"command":"sync_seed_pair","folder":"replacement"}));
    assert_eq!(count(&db, "SELECT count(*) FROM sync_state"), 0);
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM folder_metadata WHERE group_id IS NULL"
        ),
        2
    );
    assert_eq!(fixture.read("library/1.txt"), b"unchanged");
    app.stop();
}

#[test]
fn sync_legacy_database_backup_precedes_orphan_repair() {
    let fixture = Fixture::new();
    exec(&fixture,"PRAGMA foreign_keys=OFF;
        CREATE TABLE shared_links(id TEXT PRIMARY KEY, folder_id INTEGER, message_id INTEGER,
            file_name TEXT,file_size INTEGER,password_hash TEXT,password_salt TEXT,
            expires_at INTEGER,revoked INTEGER,created_at INTEGER);
        CREATE TABLE groups(id INTEGER PRIMARY KEY,name TEXT,color_hex TEXT,display_order INTEGER);
        CREATE TABLE folder_metadata(channel_id INTEGER PRIMARY KEY, name TEXT,username TEXT,
            is_public INTEGER,display_order INTEGER, group_id INTEGER REFERENCES groups(id) ON DELETE SET NULL);
        INSERT INTO folder_metadata VALUES(12,'legacy',NULL,0,5,42)");
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"database"}));
    app.stop();
    let backup = sqlite::open(fixture.path("shares.db.pre-migration-v4")).unwrap();
    assert_eq!(
        count(
            &backup,
            "SELECT group_id FROM folder_metadata WHERE channel_id=12"
        ),
        42
    );
    let live = sqlite::open(fixture.path("shares.db")).unwrap();
    assert_eq!(count(&live,"SELECT display_order FROM folder_metadata WHERE channel_id=12 AND name='legacy' AND group_id IS NULL"),5);
}

#[test]
fn folder_sync_respects_persisted_account_wait_before_probe_or_empty_scan() {
    for already_connected in [true, false] {
        let fixture = Fixture::new();
        let mut app = Backend::start(&fixture.0);
        app.ok(json!({"command":"seed_account","owner":101}));
        app.ok(json!({"command":"sync_seed","owner":"101","scanner":"full"}));
        sqlite::open(fixture.path("transfers.db")).unwrap().execute(
            "CREATE TABLE IF NOT EXISTS transfer_waits(owner INTEGER,scope TEXT,until_ms INTEGER,PRIMARY KEY(owner,scope));
             INSERT INTO transfer_waits VALUES(101,'account',4102444800000);").unwrap();
        if already_connected {
            app.ok(json!({"command":"sync_start","readyOwner":101}));
        } else {
            app.ok(json!({"command":"sync_start"}));
            app.ok(json!({"command":"sync_telegram","owner":101,"silent":true}));
        }
        std::thread::sleep(std::time::Duration::from_millis(if already_connected {
            600
        } else {
            2500
        }));
        let state = app.ok(json!({"command":"sync_status"}));
        assert_eq!(state["scans"], 0, "{state}");
        assert_eq!(state["probes"], 0, "{state}");
        assert!(
            state["status"]["pairs"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["waitReason"] == "telegram"),
            "{state}"
        );
        app.ok(json!({"command":"sync_stop"}));
        app.stop();
    }
}
