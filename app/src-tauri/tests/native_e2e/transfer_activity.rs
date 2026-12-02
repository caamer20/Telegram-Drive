use super::{retry_upload_fixture, Backend, Fixture};
use serde_json::json;

#[test]
fn transfer_activity_counts_the_current_accounts_durable_history_before_capping_the_report() {
    let fixture = Fixture::new();
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    for index in 0..500 {
        let job = retry_upload_fixture(&format!("private-{index}"), "101", "failed");
        app.ok(json!({"command":"save_transfer","job":job}));
    }
    let foreign = retry_upload_fixture("foreign", "202", "failed");
    app.ok(json!({"command":"save_transfer","job":foreign}));
    app.stop();

    let mut app = Backend::start(&fixture.0);
    let complete = app.ok(json!({"command":"transfer_activity","owner":"101"}));
    assert_eq!(complete["totalJobs"], 500);
    assert_eq!(complete["jobs"].as_array().unwrap().len(), 500);
    let extra = retry_upload_fixture("private-extra", "101", "failed");
    app.ok(json!({"command":"save_transfer","job":extra}));
    app.stop();

    let mut app = Backend::start(&fixture.0);
    let partial = app.ok(json!({"command":"transfer_activity","owner":"101"}));
    assert_eq!(partial["totalJobs"], 501);
    let displayed = partial["jobs"].as_array().unwrap();
    assert_eq!(displayed.len(), 500);
    assert!(displayed
        .iter()
        .all(|job| job["ownerId"] == "101" && job["filename"] == ""));
    app.ok(json!({"command":"seed_account","owner":202}));
    assert!(app
        .failure(json!({"command":"transfer_activity","owner":"101"}))
        .contains("ACCOUNT_CHANGED"));
    let other = app.ok(json!({"command":"transfer_activity","owner":"202"}));
    assert_eq!(other["totalJobs"], 1);
    assert_eq!(other["jobs"][0]["id"], "foreign");
}
