//! Real transfer queue and persisted checkpoints. Telegram replies come
//! from a small synthetic publisher in the separate backend process.
use super::*;
fn action(name: &str) -> Value {
    json!({"command":"flood_fixture","action":name})
}
fn clear_cancelled(id: &str) -> Value {
    json!({"command":"flood_fixture","action":"clear","approvedRecords":[[id,"cancelled"]],
        "includeFailedAndCancelled":true})
}
fn enqueue(app: &mut Backend, ids: &[&str], measure: bool) -> Value {
    app.ok(json!({"command":"flood_fixture","action":"enqueue","ids":ids,"measure":measure}))
}
fn snapshot(app: &mut Backend) -> Value {
    app.ok(action("snapshot"))
}
fn job<'a>(snapshot: &'a Value, id: &str) -> &'a Value {
    snapshot["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["id"] == id)
        .unwrap()
}
fn wait(app: &mut Backend, check: impl Fn(&Value) -> bool) -> Value {
    wait_within(app, Duration::from_secs(6), check)
}
fn wait_within(app: &mut Backend, budget: Duration, check: impl Fn(&Value) -> bool) -> Value {
    let start = Instant::now();
    loop {
        let state = snapshot(app);
        if check(&state) {
            return state;
        }
        assert!(start.elapsed() < budget, "Queue stalled: {state}");
        std::thread::sleep(Duration::from_millis(12));
    }
}
fn ready(fixture: &Fixture) -> Backend {
    fixture.write(".integration-home", b"");
    if !fixture.path(".fixture-profile-id").exists() {
        fixture.write(".fixture-profile-id", uuid::Uuid::new_v4().to_string());
    }
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    app.ok(json!({"command":"integration_prepare"}));
    app.ok(action("boot"));
    app
}

#[test]
fn transfer_clear_preserves_the_entire_batch_until_cancelled_workers_settle() {
    let fixture = Fixture::new();
    let mut app = ready(&fixture);
    enqueue(&mut app, &["initial"], false);
    assert_eq!(outcome(&mut app, "initial")["status"], "completed");
    // Hold the second worker after its claim. Cancellation is already visible
    // to the user, but the worker still needs its record to settle the result.
    enqueue(&mut app, &["sibling"], true);
    change(&mut app, "cancel_item", "sibling");
    let before = snapshot(&mut app);
    assert_eq!(before["siblingActive"], true);
    assert_eq!(job(&before, "sibling")["status"], "cancelled");
    let clear = json!({"command":"flood_fixture","action":"clear",
        "approvedRecords":[["initial","completed"],["sibling","cancelled"]],
        "includeFailedAndCancelled":true});
    assert_eq!(app.failure(clear.clone()), "TRANSFER_QUEUE_BUSY");
    assert_eq!(snapshot(&mut app)["jobs"], before["jobs"]);
    app.ok(action("release"));
    let settled = wait(&mut app, |s| s["siblingActive"] == false);
    assert_eq!(job(&settled, "sibling")["status"], "cancelled");
    assert_eq!(app.ok(clear), json!(["initial", "sibling"]));
    assert_eq!(snapshot(&mut app)["jobs"], json!([]));
}

#[test]
fn transfer_clear_requires_the_exact_terminal_records_reviewed_before_a_racing_update() {
    let fixture = Fixture::new();
    let mut app = ready(&fixture);
    let request = |records: Value, include_failed: bool| {
        json!({"command":"flood_fixture","action":"clear","approvedRecords":records,
            "includeFailedAndCancelled":include_failed})
    };
    enqueue(&mut app, &["initial"], false);
    assert_eq!(outcome(&mut app, "initial")["status"], "completed");
    let only_completed = request(json!([["initial", "completed"]]), false);
    // The worker publishes a failure after the last UI snapshot. Clearing
    // completed work must leave that failure available for a retry.
    enqueue(&mut app, &["bad"], false);
    assert_eq!(outcome(&mut app, "bad")["status"], "failed");
    assert_eq!(app.ok(only_completed), json!(["initial"]));
    let confirmed = request(json!([["bad", "failed"]]), true);
    enqueue(&mut app, &["later", "zero"], false);
    assert_eq!(outcome(&mut app, "later")["status"], "completed");
    assert_eq!(outcome(&mut app, "zero")["status"], "failed");
    assert_eq!(app.failure(confirmed), "TRANSFER_QUEUE_CHANGED");
    let wrong_status = request(
        json!([
            ["later", "completed"],
            ["bad", "cancelled"],
            ["zero", "failed"]
        ]),
        true,
    );
    assert_eq!(app.failure(wrong_status), "TRANSFER_QUEUE_CHANGED");
    let duplicate = request(
        json!([["bad", "failed"], ["bad", "failed"], ["zero", "failed"]]),
        true,
    );
    assert_eq!(app.failure(duplicate), "TRANSFER_QUEUE_CHANGED");
    let records = json!([
        ["zero", "failed"],
        ["bad", "failed"],
        ["later", "completed"]
    ]);
    let mut foreign = request(records.clone(), true);
    foreign["ownerId"] = json!("202");
    assert!(app.failure(foreign).contains("ACCOUNT_CHANGED"));
    app.stop();
    let mut app = ready(&fixture);
    let state = snapshot(&mut app);
    assert_eq!(state["jobs"].as_array().unwrap().len(), 3);
    for record in records.as_array().unwrap() {
        assert_eq!(
            job(&state, record[0].as_str().unwrap())["status"],
            record[1]
        );
    }
    let cleared = app.ok(request(records, true));
    assert_eq!(cleared.as_array().unwrap().len(), 3);
    assert_eq!(snapshot(&mut app)["jobs"], json!([]));
}

#[test]
fn idle_durable_scheduler_has_no_periodic_poll_and_dispatches_within_200ms() {
    let fixture = Fixture::new();
    let mut app = ready(&fixture);
    wait(&mut app, |s| s["cycles"].as_u64().unwrap() >= 1);
    std::thread::sleep(Duration::from_millis(200));
    let before = snapshot(&mut app);
    std::thread::sleep(Duration::from_millis(2200));
    assert_eq!(snapshot(&mut app)["cycles"], before["cycles"]);
    let elapsed = enqueue(&mut app, &["welcome"], true).as_u64().unwrap();
    eprintln!("Idle scheduler dispatched in {elapsed} ms");
    assert!(elapsed < 200, "Idle scheduler waited {elapsed} ms");
    let done = wait(&mut app, |s| job(s, "welcome")["status"] == "completed");
    assert_eq!(done["calls"].as_array().unwrap().len(), 1);
}

#[test]
fn concurrent_uploads_obey_the_same_jittered_cooldown_and_retry_without_polling() {
    let fixture = Fixture::new();
    let mut app = ready(&fixture);
    enqueue(&mut app, &["short", "sibling"], false);
    let state = wait(&mut app, |s| {
        job(s, "short")["status"] == "cooldown" && s["siblingActive"] == true
    });
    let at = job(&state, "short")["retryAt"].as_i64().unwrap();
    let issued = state["calls"][0][1].as_i64().unwrap();
    app.ok(action("release"));
    let done = wait(&mut app, |s| {
        ["short", "sibling"]
            .iter()
            .all(|id| job(s, id)["status"] == "completed")
    });
    let calls = done["calls"].as_array().unwrap();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[0][0], "short");
    for call in &calls[1..] {
        let actual = call[1].as_i64().unwrap();
        assert!(
            actual >= at && actual - issued >= 2200,
            "Early publication: {call} while waiting until {at}"
        );
    }
}

#[test]
fn cancellation_interrupts_a_waiting_sibling_within_100ms() {
    let fixture = Fixture::new();
    let mut app = ready(&fixture);
    enqueue(&mut app, &["medium", "sibling"], false);
    wait(&mut app, |s| {
        job(s, "medium")["status"] == "cooldown" && s["siblingActive"] == true
    });
    app.ok(action("release"));
    wait(&mut app, |s| s["released"] == true);
    std::thread::sleep(Duration::from_millis(80));
    assert!(snapshot(&mut app)["siblingActive"] == true);
    let elapsed = app.ok(action("cancel")).as_u64().unwrap();
    eprintln!("Cooldown cancellation took {elapsed} ms");
    assert!(elapsed < 100, "Cancel took {elapsed} ms");
    let state = snapshot(&mut app);
    assert_eq!(job(&state, "sibling")["status"], "cancelled");
    assert_eq!(state["calls"].as_array().unwrap().len(), 1);
}
#[test]
fn switching_profiles_keeps_telegram_cooldowns_with_their_original_owner() {
    let (fixture, _) = super::profiles::install_legacy();
    let mut app = Backend::start(&fixture.0);
    let profile =
        |name: &str, owner: &str| json!({"command":"profile_fixture","action":name,"owner":owner});
    app.ok(profile("boot", "101"));
    app.ok(action("boot"));
    enqueue(&mut app, &["long"], false);
    let state = wait(&mut app, |s| job(s, "long")["status"] == "cooldown");
    let at = job(&state, "long")["retryAt"].as_i64().unwrap();
    let issued = state["calls"][0][1].as_i64().unwrap();
    assert!(at - issued >= 99_999_000);
    assert!(at - job(&state, "long")["updatedAt"].as_i64().unwrap() <= 100_005_000);

    app.ok(profile("begin", "202"));
    app.ok(profile("save_credential", "202"));
    app.ok(profile("authenticate", "202"));
    enqueue(&mut app, &["independent"], false);
    wait(&mut app, |s| job(s, "independent")["status"] == "completed");
    app.ok(profile("switch", "101"));
    enqueue(&mut app, &["blocked"], false);
    std::thread::sleep(Duration::from_millis(400));
    let state = snapshot(&mut app);
    assert_eq!(job(&state, "blocked")["status"], "pending");
    assert_eq!(state["calls"].as_array().unwrap().len(), 2);
    set_clock(&mut app, at - 1, false);
    std::thread::sleep(Duration::from_millis(60));
    assert_eq!(snapshot(&mut app)["calls"].as_array().unwrap().len(), 2);
    set_clock(&mut app, at, false);
    let done = wait(&mut app, |state| {
        job(state, "blocked")["status"] == "completed"
    });
    assert_eq!(done["calls"][2], json!(["blocked", at]));
}

#[test]
fn disabling_automatic_waiting_frees_the_worker_but_keeps_the_durable_limit() {
    let fixture = Fixture::new();
    let mut app = ready(&fixture);
    app.ok(action("override"));
    enqueue(&mut app, &["medium", "sibling"], false);
    let state = wait(&mut app, |s| {
        job(s, "medium")["status"] == "cooldown" && s["siblingActive"] == true
    });
    app.ok(action("release"));
    let result = wait(&mut app, |s| {
        s["siblingActive"] == false && job(s, "sibling")["status"] != "uploading"
    });
    assert_eq!(job(&result, "sibling")["status"], "cooldown");
    assert_eq!(
        job(&result, "sibling")["retryAt"],
        job(&state, "medium")["retryAt"]
    );
    assert_eq!(result["calls"].as_array().unwrap().len(), 1);
}

fn set_clock(app: &mut Backend, now: i64, strict: bool) {
    app.ok(json!({"command":"flood_fixture","action":"clock","now":now,"strict":strict}));
}

fn change(app: &mut Backend, action: &str, id: &str) {
    app.ok(json!({"command":"flood_fixture","action":action,"id":id}));
}

fn outcome(app: &mut Backend, id: &str) -> Value {
    // The combined journey performs real passphrase derivation plus
    // authenticated encoding of a 10 MiB file, also on busy CI hosts.
    let budget = if id == "video" { 120 } else { 6 };
    let state = wait_within(app, Duration::from_secs(budget), |s| {
        matches!(
            job(s, id)["status"].as_str(),
            Some("completed" | "cooldown" | "failed")
        )
    });
    job(&state, id).clone()
}

#[test]
fn premium_part_wait_survives_manual_retry_is_directional_and_repeats_at_expiry() {
    let fixture = Fixture::new();
    let mut app = ready(&fixture);
    enqueue(&mut app, &["premium"], false);
    let blocked = outcome(&mut app, "premium");
    assert_eq!(blocked["status"], "cooldown", "{blocked}");
    assert_eq!(blocked["errorCategory"], "rate_limit");
    let at = blocked["retryAt"].as_i64().unwrap();
    assert!(at - blocked["updatedAt"].as_i64().unwrap() >= 599_990);
    change(&mut app, "retry_item", "premium");
    set_clock(&mut app, at - 1, false);
    app.ok(json!({"command":"flood_fixture","action":"enqueue","ids":["other-direction"],"download":true}));
    assert_eq!(outcome(&mut app, "other-direction")["status"], "completed");
    assert_eq!(snapshot(&mut app)["calls"].as_array().unwrap().len(), 1);
    set_clock(&mut app, at, false);
    let repeated = wait(&mut app, |s| {
        s["calls"].as_array().unwrap().len() >= 2 && job(s, "premium")["status"] == "cooldown"
    });
    let second = job(&repeated, "premium")["retryAt"].as_i64().unwrap();
    assert!((at + 17_000..=at + 21_000).contains(&second));
    set_clock(&mut app, second, false);
    let done = wait(&mut app, |s| job(s, "premium")["status"] == "completed");
    assert_eq!(
        done["calls"],
        json!([
            ["premium", done["calls"][0][1]],
            ["premium", at],
            ["premium", second]
        ])
    );
    assert_eq!(
        job(&done, "premium")["publicationRandomId"],
        blocked["publicationRandomId"]
    );
}

#[test]
fn slow_mode_limits_only_its_destination_even_after_cancel_and_restart() {
    let fixture = Fixture::new();
    let mut app = ready(&fixture);
    let upload = |id: &str, folder: i64| json!({"command":"flood_fixture","action":"enqueue","ids":[id],"folderId":folder});
    app.ok(upload("slow", 777));
    let blocked = outcome(&mut app, "slow");
    assert_eq!(blocked["status"], "cooldown", "{blocked}");
    let at = blocked["retryAt"].as_i64().unwrap();
    change(&mut app, "cancel_item", "slow");
    app.stop();
    let mut app = ready(&fixture);
    set_clock(&mut app, at - 1, false);
    app.ok(upload("same", 777));
    app.ok(upload("other", 555));
    assert_eq!(outcome(&mut app, "other")["status"], "completed");
    let state = snapshot(&mut app);
    assert_eq!(state["calls"], json!([["other", at - 1]]));
    set_clock(&mut app, at, false);
    let state = wait(&mut app, |s| job(s, "same")["status"] == "completed");
    assert_eq!(state["calls"][1], json!(["same", at]));
    assert_eq!(job(&state, "slow")["status"], "cancelled");
}

#[test]
fn account_probe_wait_survives_pause_resume_cancellation_and_relaunch() {
    let fixture = Fixture::new();
    let mut app = ready(&fixture);
    enqueue(&mut app, &["lookup"], false);
    let blocked = outcome(&mut app, "lookup");
    assert_eq!(blocked["status"], "cooldown", "{blocked}");
    let at = blocked["retryAt"].as_i64().unwrap();
    assert!(at - blocked["updatedAt"].as_i64().unwrap() >= 4_999_990);
    change(&mut app, "pause_item", "lookup");
    change(&mut app, "resume_item", "lookup");
    change(&mut app, "cancel_item", "lookup");
    app.stop();
    let mut app = ready(&fixture);
    set_clock(&mut app, at - 100, false);
    enqueue(&mut app, &["fresh"], false);
    std::thread::sleep(Duration::from_millis(120));
    assert_eq!(snapshot(&mut app)["calls"], json!([]));
    set_clock(&mut app, at, false);
    assert_eq!(outcome(&mut app, "fresh")["status"], "completed");
}

#[test]
fn malformed_non_wait_errors_and_filenames_cannot_suspend_the_queue() {
    let fixture = Fixture::new();
    let mut app = ready(&fixture);
    for id in ["bad", "zero", "overflow", "unrelated"] {
        enqueue(&mut app, &[id], false);
        let job = outcome(&mut app, id);
        assert_eq!(job["status"], "failed", "{job}");
        assert!(job["retryAt"].is_null());
    }
    enqueue(&mut app, &["clean"], false);
    assert_eq!(outcome(&mut app, "clean")["status"], "completed");
}

#[test]
fn upload_speed_survives_short_gaps_and_expires_during_a_real_stall() {
    const MIB: usize = 1024 * 1024;
    let (fixture, _) = super::profiles::install_legacy();
    fixture.write("source.mp4", vec![42; 12 * MIB]);
    fixture.write("paced-parts", b"");
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"profile_fixture","action":"boot","owner":"101"}));
    app.ok(action("boot"));
    change(&mut app, "cancel_item", "profile-paused");
    app.ok(action("install_media"));
    app.ok(json!({"command":"vault_unlock","passphrase":"public v3.9.8 vault fixture passphrase"}));
    app.ok(action("protected"));
    let done = outcome(&mut app, "video");
    assert_eq!(done["status"], "completed", "{done}");
    assert_eq!(done["progress"], 100);
    assert_eq!(done["speedBytesPerSec"], 0);

    // Inspect every queue revision, including zeroes between byte advances
    // that a periodic snapshot could miss. Exclude startup and finalization.
    let visible = app.ok(action("visible"));
    let readings: Vec<_> = visible["updates"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|job| job["id"] == "video" && job["status"] == "uploading")
        .map(|job| {
            (
                job["transferredBytes"].as_u64().unwrap(),
                job["speedBytesPerSec"].as_u64().unwrap(),
                job["updatedAt"].as_i64().unwrap(),
            )
        })
        .take_while(|&(bytes, _, _)| bytes < (12 * MIB) as u64)
        .skip_while(|&(_, speed, _)| speed == 0)
        .collect();
    let idle = readings
        .iter()
        .position(|&(_, speed, _)| speed == 0)
        .unwrap_or_else(|| panic!("No idle report during the long wait: {readings:?}"));
    let (stopped_at, _, expired) = readings[idle];
    let last_move = readings
        .iter()
        .find(|&&(bytes, _, _)| bytes == stopped_at)
        .unwrap()
        .2;
    assert!(
        readings[0].0 < stopped_at && (1500..=3200).contains(&(expired - last_move)),
        "Speed flashed off between bursts or stayed stale: {readings:?}"
    );
    let mut resumed = readings[idle + 1..]
        .iter()
        .skip_while(|&&(_, speed, _)| speed == 0);
    assert!(
        resumed
            .next()
            .is_some_and(|&(bytes, _, _)| bytes > stopped_at)
            && resumed.all(|&(_, speed, _)| speed > 0),
        "Speed missing or flashing after resumption: {readings:?}"
    );
    // Two adjacent 2 MiB bursts can land in one window.
    assert!(
        readings
            .iter()
            .all(|&(_, speed, _)| speed <= (4 * MIB) as u64),
        "{readings:?}"
    );
}

#[test]
fn concurrent_media_waits_preserve_protected_prefix_on_restart_and_profile_change() {
    // Switch to strict ordering during the wait, as in the original journey.
    protected_upload_across_profiles(None, false);
}

#[test]
fn ordinary_queue_allows_later_work_while_a_protected_upload_needs_a_fresh_credential() {
    protected_upload_across_profiles(Some(false), false);
}

#[test]
fn strict_queue_preserves_protected_upload_order_from_first_part_through_account_return() {
    protected_upload_across_profiles(Some(true), false);
}

#[test]
fn expired_telegram_part_restarts_the_envelope_but_keeps_one_publication_and_charge() {
    protected_upload_across_profiles(Some(false), true);
}

fn protected_upload_across_profiles(order: Option<bool>, expire_part: bool) {
    let (fixture, root) = super::profiles::install_legacy();
    let profile =
        |name: &str, owner: &str| json!({"command":"profile_fixture","action":name,"owner":owner});
    let unlock =
        json!({"command":"vault_unlock","passphrase":"public v3.9.8 vault fixture passphrase"});
    let original: Vec<u8> = (0..10 * 1024 * 1024 + 25)
        .map(|n| (n % 239) as u8)
        .collect();
    fixture.write("source.mp4", &original);
    std::fs::File::open(fixture.path("source.mp4"))
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(120))
        .unwrap();
    let mut app = Backend::start(&fixture.0);
    app.ok(profile("boot", "101"));
    app.ok(action("boot"));
    change(&mut app, "cancel_item", "profile-paused");
    app.ok(action("install_media"));
    app.ok(unlock.clone());
    if let Some(strict) = order {
        set_clock(&mut app, 1_900_000_000_000, strict);
    }
    app.ok(action("protected"));
    let blocked = outcome(&mut app, "video");
    assert_eq!(blocked["status"], "cooldown", "{blocked}");
    let at = blocked["retryAt"].as_i64().unwrap();
    assert!(
        at - blocked["updatedAt"].as_i64().unwrap() >= 949_000,
        "Lost longer in-flight wait: {blocked}"
    );
    assert!(fixture.path("partial-2").is_file() && fixture.path("partial-3").is_file());
    assert_eq!(app.ok(json!({"command":"bandwidth_read"}))["up_bytes"], 0);
    assert!(!fixture.path("posted.tdenc").exists());
    let strict = order.unwrap_or(true);
    set_clock(&mut app, at - 1, strict);
    app.ok(
        json!({"command":"flood_fixture","action":"enqueue","ids":["separate"],"download":true}),
    );
    let downloaded = outcome(&mut app, "separate");
    assert_eq!(downloaded["status"], "completed", "{downloaded}");
    let expected: Vec<u8> = (0..1_048_593).map(|n| (n % 251) as u8).collect();
    assert!(std::fs::read(root.join("separate.out")).unwrap() == expected);
    app.stop();

    // Simulate Telegram losing the first confirmed part while the local
    // application is closed. The persisted upload checkpoint stays intact.
    let first_parts = || {
        std::fs::read_dir(&fixture.0)
            .unwrap()
            .map(Result::unwrap)
            .filter_map(|entry| {
                let name = entry.file_name();
                let name = name.to_str()?;
                name.strip_prefix("part-")?
                    .strip_suffix("-0")?
                    .parse::<i64>()
                    .ok()
            })
            .collect::<Vec<_>>()
    };
    let initial = first_parts();
    assert_eq!(initial.len(), 1);
    let first_part = fixture.path(&format!("part-{}-0", initial[0]));
    let original_header = std::fs::read(&first_part).unwrap();
    if expire_part {
        std::fs::rename(first_part, fixture.path("expired-remote-part")).unwrap();
    }

    let mut app = Backend::start(&fixture.0);
    app.ok(profile("boot", "101"));
    app.ok(action("boot"));
    set_clock(&mut app, at - 1, strict);
    app.ok(profile("begin", "202"));
    app.ok(profile("save_credential", "202"));
    app.ok(profile("authenticate", "202"));
    assert!(snapshot(&mut app)["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .all(|j| j["id"] != "video"));
    for action in ["resume_item", "retry_item"] {
        let error = app.failure(json!({"command":"flood_fixture","action":action,"id":"video"}));
        assert!(error.contains("not found") || error.contains("ACCOUNT_CHANGED"));
    }
    enqueue(&mut app, &["independent"], false);
    assert_eq!(outcome(&mut app, "independent")["status"], "completed");
    // The fixture's event history also contains earlier, legitimate A events.
    // Only current projections are presented to account B.
    let visible = app.ok(action("visible"));
    for rows in [
        &visible["list"],
        &visible["activity"]["jobs"],
        &visible["startup"],
    ] {
        assert!(rows
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["ownerId"] == "202"));
        for name in ["source.mp4", "separate.out", "separate.bin"] {
            assert!(
                !rows.to_string().contains(name),
                "another account's name appeared"
            );
        }
    }
    assert_eq!(visible["list"][0]["id"], "independent");
    assert_eq!(visible["activity"]["jobs"][0]["id"], "independent");
    app.ok(profile("switch", "101"));
    app.ok(action("install_media"));
    app.ok(unlock);
    assert_eq!(job(&snapshot(&mut app), "video")["status"], "paused");
    change(&mut app, "resume_item", "video");
    enqueue(&mut app, &["following"], false);
    let before = snapshot(&mut app);
    assert_eq!(job(&before, "video")["status"], "pending");
    assert_eq!(job(&before, "following")["status"], "pending");
    assert_eq!(before["calls"], json!([["independent", at - 1]]));
    set_clock(&mut app, at, strict);
    let state = wait(&mut app, |s| {
        job(s, "video")["status"] == "waiting_for_unlock"
    });
    assert!(!fixture.path("posted.tdenc").exists());
    if strict {
        assert_eq!(job(&state, "following")["status"], "pending");
        assert_eq!(state["calls"], json!([["independent", at - 1]]));
        change(&mut app, "cancel_item", "following");
    } else {
        assert_eq!(outcome(&mut app, "following")["status"], "completed");
        assert_eq!(
            snapshot(&mut app)["calls"],
            json!([["independent", at - 1], ["following", at]])
        );
    }
    app.ok(action("supply"));
    change(&mut app, "retry_item", "video");
    let completed = outcome(&mut app, "video");
    assert_eq!(completed["status"], "completed", "{completed}");
    assert_eq!(
        completed["publicationRandomId"],
        blocked["publicationRandomId"]
    );
    assert_eq!(completed["messageId"], 884);
    assert!(!fixture.path("duplicate-post").exists());
    assert!(!fixture.path("duplicate-prefix").exists());
    let uploaded = fixture.read("posted.tdenc");
    assert!(uploaded.starts_with(b"TDENC2"));
    let accepted = first_parts();
    assert_eq!(accepted.len(), 1);
    if expire_part {
        assert_eq!(
            fixture.read("missing-remote-part"),
            initial[0].to_le_bytes()
        );
        assert_ne!(initial, accepted);
        assert_ne!(
            uploaded[8..24],
            original_header[8..24],
            "stale envelope reused"
        );
    } else {
        assert!(!fixture.path("missing-remote-part").exists());
        assert_eq!(initial, accepted);
        assert!(uploaded.starts_with(&original_header));
    }
    assert_eq!(
        app.ok(json!({"command":"bandwidth_read"}))["up_bytes"],
        uploaded.len()
    );
    app.ok(
        json!({"command":"read_envelope","source":"posted.tdenc","destination":"roundtrip.bin"}),
    );
    assert!(fixture.read("roundtrip.bin") == original);
    app.ok(json!({"command":"vault_lock"}));
    app.ok(json!({"command":"read_envelope","source":"posted.tdenc","destination":"alternative.bin","filePassphrase":"synthetic media passphrase"}));
    assert!(fixture.read("alternative.bin") == original);
}

#[test]
fn legacy_supervised_wait_outlives_orphan_cleanup() {
    let (fixture, root) = super::profiles::install_legacy();
    let at = 2_700_000_000_000i64;
    {
        let db = sqlite::open(root.join("transfers.db")).unwrap();
        db.execute("DROP TABLE IF EXISTS transfer_waits").unwrap();
        let mut row = db
            .prepare("SELECT payload_json FROM transfer_jobs WHERE id='profile-paused'")
            .unwrap();
        assert_eq!(row.next().unwrap(), sqlite::State::Row);
        let mut job: Value = serde_json::from_str(&row.read::<String, _>(0).unwrap()).unwrap();
        drop(row);
        job["status"] = json!("cooldown");
        job["origin"] = json!("sync");
        job["errorCategory"] = json!("rate_limit");
        job["error"] = json!("Waiting for Telegram's shared rate limit");
        job["retryAt"] = json!(at);
        let mut update = db
            .prepare("UPDATE transfer_jobs SET payload_json=? WHERE id='profile-paused'")
            .unwrap();
        update.bind((1, job.to_string().as_str())).unwrap();
        update.next().unwrap();
    }
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"profile_fixture","action":"boot"}));
    app.ok(action("boot"));
    set_clock(&mut app, at - 1000, false);
    assert_eq!(snapshot(&mut app)["jobs"], json!([]));
    enqueue(&mut app, &["ordinary"], false);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(snapshot(&mut app)["calls"], json!([]));
    set_clock(&mut app, at, false);
    assert_eq!(outcome(&mut app, "ordinary")["status"], "completed");
}

#[test]
fn failed_wait_write_is_visible_and_never_releases_an_early_request() {
    let (fixture, root) = super::profiles::install_legacy();
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"profile_fixture","action":"boot"}));
    app.ok(action("boot"));
    let db = sqlite::open(root.join("transfers.db")).unwrap();
    db.execute("CREATE TRIGGER fail_wait BEFORE INSERT ON transfer_waits BEGIN SELECT RAISE(FAIL,'damaged wait journal'); END;").unwrap();
    enqueue(&mut app, &["lookup"], false);
    let attempt = outcome(&mut app, "lookup");
    assert_eq!(attempt["status"], "failed");
    assert_eq!(attempt["errorCategory"], "persistence", "{attempt}");
    enqueue(&mut app, &["following"], false);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(snapshot(&mut app)["calls"].as_array().unwrap().len(), 1);
    let visible = app.ok(action("visible"));
    assert_eq!(
        job(&visible["activity"], "lookup")["errorCategory"],
        "persistence"
    );
    assert_eq!(job(&visible["activity"], "following")["status"], "cooldown");
    db.execute("DROP TRIGGER fail_wait").unwrap();
    let start = attempt["updatedAt"].as_i64().unwrap();
    set_clock(&mut app, start + 4_999_000, false);
    let mut row = db
        .prepare("SELECT until_ms FROM transfer_waits WHERE owner=101 AND scope='account'")
        .unwrap();
    let seek = Instant::now();
    while row.next().unwrap() != sqlite::State::Row {
        assert!(seek.elapsed() < Duration::from_secs(3));
        std::thread::sleep(Duration::from_millis(10));
        row.reset().unwrap();
    }
    let at = row.read::<i64, _>(0).unwrap();
    assert!(at > start + 4_999_000);
    assert_eq!(snapshot(&mut app)["calls"].as_array().unwrap().len(), 1);
    set_clock(&mut app, at, false);
    assert_eq!(outcome(&mut app, "following")["status"], "completed");
}

#[test]
fn network_failures_retry_locally_with_the_original_bounded_sequence() {
    let fixture = Fixture::new();
    let mut app = ready(&fixture);
    let mut now = 2_700_000_000_000i64;
    set_clock(&mut app, now, false);
    enqueue(&mut app, &["network"], false);
    for delay in [5_000, 15_000, 45_000, 120_000, 300_000] {
        let state = wait(&mut app, |state| {
            job(state, "network")["retryAt"]
                .as_i64()
                .is_some_and(|at| at > now)
        });
        let job = job(&state, "network");
        assert_eq!(job["errorCategory"], "network");
        now += delay;
        assert_eq!(job["retryAt"], now);
        set_clock(&mut app, now, false);
    }
    let state = wait(&mut app, |s| job(s, "network")["status"] == "failed");
    assert_eq!(state["calls"].as_array().unwrap().len(), 6);
}

#[test]
fn overlapping_destination_and_media_waits_keep_the_latest_deadline_after_clear() {
    let fixture = Fixture::new();
    let mut app = ready(&fixture);
    app.ok(json!({"command":"flood_fixture", "action":"enqueue", "ids":["slow"], "folderId":777}));
    let short = outcome(&mut app, "slow");
    enqueue(&mut app, &["premium"], false);
    let premium = outcome(&mut app, "premium");
    let at = premium["retryAt"].as_i64().unwrap();
    assert!(short["retryAt"].as_i64().unwrap() < at);
    change(&mut app, "cancel_item", "premium");
    assert_eq!(app.ok(clear_cancelled("premium")), json!(["premium"]));
    set_clock(&mut app, at - 1, false);
    let blocked = wait(&mut app, |s| job(s, "slow")["retryAt"] == at);
    assert_eq!(job(&blocked, "slow")["error"], "FLOOD_PREMIUM_WAIT");
    assert_eq!(blocked["calls"].as_array().unwrap().len(), 2);
    std::thread::sleep(Duration::from_millis(120));
    let cycles = snapshot(&mut app)["cycles"].as_u64().unwrap();
    assert!(
        cycles <= blocked["cycles"].as_u64().unwrap() + 2,
        "Frozen deadline was polled"
    );
    set_clock(&mut app, at, false);
    let done = wait(&mut app, |s| job(s, "slow")["status"] == "completed");
    assert_eq!(done["calls"][2], json!(["slow", at]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rest_large_stream_drains_concurrent_replies_and_charges_one_user_retry() {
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
    app.ok(action("install_parts"));
    let key = "synthetic-large-upload";
    app.ok(json!({"command":"traffic_configure","vpn":true,"respectWait":false}));
    let api = app.ok(json!({"command":"start_api","key":key,"uploadFixture":true}));
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(60))
        .no_proxy()
        .build()
        .unwrap();
    let size = 10 * 1024 * 1024 + 1;
    let mut body =
        b"--media\r\nContent-Disposition: form-data; name=\"file\"; filename=\"demo.bin\"\r\n\r\n"
            .to_vec();
    body.resize(body.len() + size, b'x');
    body.extend_from_slice(b"\r\n--media--\r\n");
    let post = || {
        client
            .post(format!("{}/api/v1/files", api["url"].as_str().unwrap()))
            .header("X-API-Key", key)
            .header("content-type", "multipart/form-data; boundary=media")
            .body(body.clone())
            .send()
    };
    let now = 1_900_000_000_000_i64;
    app.ok(json!({"command":"dav_wait","now":now}));
    let response = post().await.unwrap();
    let status = response.status();
    assert_eq!(status, 503, "{}", response.text().await.unwrap());
    let state = app.ok(json!({"command":"dav_wait"}));
    assert_eq!(state["sent"], 0);
    let deadline = state["waits"]["upload"].as_i64().unwrap();
    assert!(deadline >= now + 950_000, "{state}");
    assert_eq!(app.ok(json!({"command":"bandwidth_read"}))["up_bytes"], 0);
    app.ok(json!({"command":"dav_wait","now":deadline}));
    let response = post().await.unwrap();
    let status = response.status();
    assert_eq!(status, 200, "{}", response.text().await.unwrap());
    assert_eq!(app.ok(json!({"command":"dav_wait"}))["sent"], 1);
    assert_eq!(
        app.ok(json!({"command":"bandwidth_read"}))["up_bytes"],
        size
    );
}

#[test]
fn largest_typed_duration_cannot_wrap_or_dispatch_early() {
    let fixture = Fixture::new();
    let mut app = ready(&fixture);
    let now = 2_700_000_000_000_i64;
    set_clock(&mut app, now, false);
    enqueue(&mut app, &["maximum"], false);
    let blocked = outcome(&mut app, "maximum");
    let minimum = now + i64::from(u32::MAX) * 1_000;
    let at = blocked["retryAt"].as_i64().unwrap();
    assert!((minimum..=minimum + 6_000).contains(&at));
    set_clock(&mut app, at - 1, false);
    assert_eq!(snapshot(&mut app)["calls"], json!([["maximum", now]]));
    set_clock(&mut app, at, false);
    let complete = wait(&mut app, |s| job(s, "maximum")["status"] == "completed");
    assert_eq!(complete["calls"][1], json!(["maximum", at]));
}

#[test]
fn originating_wait_has_the_same_safe_reason_in_live_and_restored_queue_views() {
    let fixture = Fixture::new();
    let mut app = ready(&fixture);
    enqueue(&mut app, &["premium"], false);
    let stored = outcome(&mut app, "premium");
    assert_eq!(stored["status"], "cooldown");
    assert!(stored["reason"].is_null());
    let check = |views: &Value, source: &str| {
        let displayed = views[source].as_array().unwrap().last().unwrap();
        for row in [&views["list"][0], &views["activity"]["jobs"][0], displayed] {
            assert_eq!(row["id"], "premium");
            assert_eq!(row["status"], "cooldown");
            assert_eq!(row["retryAt"], stored["retryAt"]);
            assert_eq!(row["reason"], "media_wait", "{source} {row}");
        }
    };
    // The worker can persist its outcome just before emitting the update.
    let start = Instant::now();
    loop {
        let views = app.ok(action("visible"));
        if views["updates"]
            .as_array()
            .unwrap()
            .last()
            .is_some_and(|row| row["status"] == "cooldown")
        {
            check(&views, "updates");
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(6),
            "Missing cooldown event"
        );
        std::thread::sleep(Duration::from_millis(12));
    }
    assert_eq!(job(&snapshot(&mut app), "premium"), &stored);
    app.stop();
    let mut app = ready(&fixture);
    check(&app.ok(action("visible")), "startup");
    assert_eq!(job(&snapshot(&mut app), "premium"), &stored);
    app.stop();
}

#[test]
fn pending_siblings_show_effective_wait_to_list_activity_and_tray_after_restart() {
    let fixture = Fixture::new();
    let mut app = ready(&fixture);
    enqueue(&mut app, &["premium"], false);
    let at = outcome(&mut app, "premium")["retryAt"].as_i64().unwrap();
    change(&mut app, "cancel_item", "premium");
    app.ok(clear_cancelled("premium"));
    enqueue(&mut app, &["held"], false);
    let assert_visible = |views: &Value, source: &str| {
        for row in [
            &views["list"][0],
            &views["activity"]["jobs"][0],
            views[source].as_array().unwrap().last().unwrap(),
        ] {
            assert_eq!(row["id"], "held");
            assert_eq!(row["status"], "cooldown", "{source} {row}");
            assert_eq!(row["errorCategory"], "rate_limit");
            assert_eq!(row["retryAt"], at);
        }
        assert_eq!(views["activity"]["jobs"][0]["reason"], "media_wait");
    };
    assert_eq!(job(&snapshot(&mut app), "held")["status"], "pending");
    assert_visible(&app.ok(action("visible")), "updates");
    app.stop();
    let mut app = ready(&fixture);
    assert_eq!(job(&snapshot(&mut app), "held")["status"], "pending");
    assert_visible(&app.ok(action("visible")), "startup");
    change(&mut app, "pause_item", "held");
    let visible = app.ok(action("visible"));
    assert_eq!(visible["list"][0]["status"], "paused");
    change(&mut app, "resume_item", "held");
    set_clock(&mut app, at, false);
    assert_eq!(outcome(&mut app, "held")["status"], "completed");
    assert_eq!(app.ok(action("visible"))["list"][0]["status"], "completed");
}

#[test]
fn network_backoff_displays_only_a_longer_telegram_wait_and_keeps_its_retry_budget() {
    let fixture = Fixture::new();
    let mut app = ready(&fixture);
    let now = 2_700_000_000_000_i64;
    set_clock(&mut app, now, false);
    enqueue(&mut app, &["network"], false);
    let stored = outcome(&mut app, "network");
    assert_eq!(stored["errorCategory"], "network");
    assert_eq!(stored["retryAt"], now + 5_000);
    assert_eq!(stored["networkRetries"], 1);

    // A shorter response must not replace the actual local next attempt.
    enqueue(&mut app, &["short"], false);
    let short = outcome(&mut app, "short")["retryAt"].as_i64().unwrap();
    assert!(short < now + 5_000);
    change(&mut app, "cancel_item", "short");
    app.ok(clear_cancelled("short"));
    let visible = app.ok(action("visible"));
    assert_eq!(visible["list"][0]["errorCategory"], "network");
    assert_eq!(visible["list"][0]["retryAt"], now + 5_000);

    set_clock(&mut app, short, false);
    enqueue(&mut app, &["premium"], false);
    let at = outcome(&mut app, "premium")["retryAt"].as_i64().unwrap();
    change(&mut app, "cancel_item", "premium");
    app.ok(clear_cancelled("premium"));
    set_clock(&mut app, now + 5_001, false);
    let assert_projection = |view: &Value, source: &str| {
        let find = |rows: &Value| {
            rows.as_array()
                .unwrap()
                .iter()
                .rev()
                .find(|row| row["id"] == "network")
                .unwrap()
                .clone()
        };
        for row in [
            find(&view["list"]),
            find(&view["activity"]["jobs"]),
            find(&view[source]),
        ] {
            assert_eq!(row["errorCategory"], "rate_limit", "{source} {row}");
            assert_eq!(row["retryAt"], at);
            assert_eq!(row["reason"], "media_wait");
        }
    };
    assert_eq!(job(&snapshot(&mut app), "network"), &stored);
    assert_projection(&app.ok(action("visible")), "updates");
    app.stop();

    let mut app = ready(&fixture);
    set_clock(&mut app, at - 1, false);
    assert_projection(&app.ok(action("visible")), "startup");
    assert_eq!(job(&snapshot(&mut app), "network"), &stored);
    assert_eq!(snapshot(&mut app)["calls"], json!([]));
    app.ok(json!({"command":"flood_fixture","action":"enqueue","ids":["offline"],"initialStatus":"waiting_for_network"}));
    let offline = app.ok(action("visible"));
    assert_eq!(
        job(&offline["activity"], "offline")["status"],
        "waiting_for_network"
    );
    assert!(job(&offline["activity"], "offline")["retryAt"].is_null());
    change(&mut app, "cancel_item", "offline");
    set_clock(&mut app, at, false);
    let retried = wait(&mut app, |s| job(s, "network")["networkRetries"] == 2);
    assert_eq!(retried["calls"], json!([["network", at]]));
    assert_eq!(job(&retried, "network")["errorCategory"], "network");
    assert_eq!(job(&retried, "network")["retryAt"], at + 15_000);
}
