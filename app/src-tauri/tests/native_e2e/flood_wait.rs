//! Real transfer queue and persisted checkpoints. Telegram replies come
//! from a small synthetic publisher in the separate backend process.
use super::*;
fn action(name: &str) -> Value {
    json!({"command":"flood_fixture","action":name})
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
    let start = Instant::now();
    loop {
        let state = snapshot(app);
        if check(&state) {
            return state;
        }
        assert!(
            start.elapsed() < Duration::from_secs(6),
            "Queue stalled: {state}"
        );
        std::thread::sleep(Duration::from_millis(12));
    }
}
fn ready(fixture: &Fixture) -> Backend {
    fixture.write(".integration-home", b"");
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    app.ok(json!({"command":"integration_prepare"}));
    app.ok(action("boot"));
    app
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
    assert!(at - issued >= 3_960_000);
    assert!(at - job(&state, "long")["updatedAt"].as_i64().unwrap() <= 4_320_000);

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
