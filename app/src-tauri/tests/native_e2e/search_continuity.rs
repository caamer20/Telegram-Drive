//! Run actual indexed queries through the backend. Only Telegram history is synthetic.
use super::{Backend, Fixture};
use serde_json::{json, Value};

fn inventory(fixture: &Fixture, folders: &[i64], rows: usize) -> Value {
    fixture.write(
        "scope.json",
        json!({
            "highwater": rows,
            "rows": (1..=rows).map(|id| json!({"id":id,"name":format!("Report {id}.pdf")})).collect::<Vec<_>>()
        })
        .to_string(),
    );
    json!({"command":"search_inventory","owner":"101","source":"scope.json","folders":folders,
           "query":{"query":"Report","limit":2}})
}

fn scoped(request: &Value, folder: i64) -> Value {
    let mut request = request.clone();
    request["query"]["folderKey"] = json!(folder.to_string());
    request
}

fn resume(request: &Value, page: &Value) -> Value {
    let mut request = request.clone();
    request["query"]["offset"] = page["nextOffset"].clone();
    request["query"]["indexId"] = page["indexId"].clone();
    request
}

#[test]
fn alternating_global_and_folder_pages_keep_their_own_generation_until_a_change() {
    let fixture = Fixture::new();
    let global = inventory(&fixture, &[42, 77], 5);
    let folder = scoped(&global, 42);
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    let first = app.ok(global.clone());
    assert_eq!(first["total"], 10);
    assert_eq!(first["complete"], true);
    let next = resume(&global, &first);
    let reference = app.ok(next.clone());
    assert_ne!(first["files"], reference["files"]);

    let local = app.ok(folder.clone());
    assert_eq!(local["total"], 5);
    assert_eq!(local["complete"], true);
    assert_ne!(local["indexId"], first["indexId"]);
    assert!(app
        .failure(resume(&folder, &first))
        .contains("SEARCH_CHANGED"));
    let again = app.ok(next.clone());
    assert_eq!(again["indexId"], first["indexId"]);
    assert_eq!(again["files"], reference["files"]);
    assert_eq!(again["historyCalls"], first["historyCalls"]);
    let local_next = resume(&folder, &local);
    let local_rows = app.ok(local_next.clone());
    assert_eq!(local_rows["indexId"], local["indexId"]);
    assert!(local_rows["files"]
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["folder_id"] == 42));

    app.ok(json!({"command":"search_tag","key":"42:1","tag":"new"}));
    for expired in [next, local_next] {
        assert!(app.failure(expired).contains("SEARCH_CHANGED"));
    }
    let refreshed = app.ok(global.clone());
    assert_ne!(refreshed["indexId"], first["indexId"]);
    let mut after_removal = resume(&global, &refreshed);
    after_removal["folders"] = json!([77]);
    assert!(app.failure(after_removal).contains("SEARCH_CHANGED"));
    let mut remaining = global;
    remaining["folders"] = json!([77]);
    let current = app.ok(remaining);
    assert_eq!(current["total"], 5);
    assert_eq!(current["files"][0]["folder_id"], 77);
    app.stop();
}

#[test]
fn recently_resumed_folder_survives_scope_capacity_and_evicted_cursor_stays_invalid() {
    let fixture = Fixture::new();
    let query = inventory(&fixture, &[1, 2, 3, 4, 5], 4);
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    let mut pages = Vec::new();
    for folder in 1..=4 {
        let request = scoped(&query, folder);
        let page = app.ok(request.clone());
        pages.push(resume(&request, &page));
    }
    let first = app.ok(pages[0].clone());
    let fifth = app.ok(scoped(&query, 5));
    assert_eq!(fifth["total"], 4);
    assert!(app.failure(pages[1].clone()).contains("SEARCH_CHANGED"));
    let resumed = app.ok(pages[0].clone());
    assert_eq!(first["files"], resumed["files"]);
    assert_eq!(first["indexId"], resumed["indexId"]);
    assert_eq!(app.ok(pages[2].clone())["files"][0]["folder_id"], 3);
    app.stop();
}

#[test]
fn cached_global_search_yields_inventory_capacity_to_an_explicit_folder() {
    let fixture = Fixture::new();
    // Empty remote folders exercise the real entry limit without a huge dataset.
    let global = inventory(&fixture, &(1..=1025).collect::<Vec<_>>(), 0);
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    let partial = app.ok(global.clone());
    assert_eq!(partial["complete"], false);
    assert_eq!(partial["historyCalls"], 1024);
    let requested = app.ok(scoped(&global, 1025));
    assert_eq!(requested["complete"], true);
    assert_eq!(requested["total"], 0);
    assert_eq!(requested["historyCalls"], 1025);
    app.stop();
}

#[test]
fn a_busy_first_folder_is_retried_after_the_other_search_releases_its_inventory() {
    let fixture = Fixture::new();
    let catalog = inventory(&fixture, &(1..=1025).collect::<Vec<_>>(), 3);
    let target = scoped(&catalog, 1025);
    fixture.write("pinned.json", r#"{"highwater":0,"rows":[]}"#);
    let mut blocked = target.clone();
    blocked["holdInventory"] =
        json!({"source":"pinned.json","folders":(1..=1024).collect::<Vec<_>>()});
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    let first = app.ok(blocked);
    assert_eq!(first["historyCalls"], 1024);
    assert_eq!(first["total"], 0);
    assert_eq!(first["complete"], false);
    assert_eq!(first["offline"], false);

    let recovered = app.ok(target.clone());
    assert_eq!(recovered["total"], 3);
    assert_eq!(recovered["complete"], true);
    assert_eq!(recovered["historyCalls"], 1025);
    assert_ne!(first["indexId"], recovered["indexId"]);
    let page = app.ok(resume(&target, &recovered));
    assert_eq!(page["indexId"], recovered["indexId"]);
    assert_eq!(page["files"][0]["folder_id"], 1025);
    assert_eq!(page["historyCalls"], recovered["historyCalls"]);
    app.stop();
}

#[test]
fn inventory_pressure_keeps_partial_pages_but_a_new_search_can_discover_missing_rows() {
    let fixture = Fixture::new();
    // A concurrent search pins all 1,000 audit batches. This catalog starts
    // with three of those folders, then requests one still outside the cache.
    let folders: Vec<_> = [1, 2, 3, 1001].into_iter().chain(4..=1000).collect();
    let global = inventory(&fixture, &folders, 1);
    let mut blocked = global.clone();
    blocked["holdInventory"] =
        json!({"source":"scope.json","folders":(1..=1000).collect::<Vec<_>>()});
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    let first = app.ok(blocked);
    assert_eq!(first["total"], 3);
    assert_eq!(first["complete"], false);
    assert_eq!(first["offline"], false);
    assert_eq!(app.ok(global.clone())["indexId"], first["indexId"]);
    let next = resume(&global, &first);
    let page = app.ok(next.clone());
    assert_eq!(page["indexId"], first["indexId"]);
    assert_ne!(page["files"], first["files"]);
    assert_eq!(page["historyCalls"], first["historyCalls"]);

    // Continuations remain on their generation. Touching a partial page
    // cannot keep a fresh query from retrying the admission failure.
    std::thread::sleep(std::time::Duration::from_secs(31));
    assert_eq!(app.ok(next.clone())["indexId"], first["indexId"]);
    let refreshed = app.ok(global);
    assert_eq!(refreshed["total"], 1000);
    assert_eq!(refreshed["complete"], false);
    assert_ne!(refreshed["indexId"], first["indexId"]);
    assert!(app.failure(next).contains("SEARCH_CHANGED"));
    app.stop();
}

#[test]
fn scopes_share_the_index_text_budget_even_with_plenty_of_inventory_room() {
    let fixture = Fixture::new();
    // Two 17 MiB scopes must not both stay cached. Return only two rows per page.
    let first_name = format!("Report {}", "x".repeat(120_000));
    fixture.write(
        "weight.json",
        json!({
            "highwater": 150,
            "rows": (1..=150).map(|id| json!({"id":id,"name":first_name})).collect::<Vec<_>>()
        })
        .to_string(),
    );
    let request = json!({"command":"search_inventory","owner":"101","source":"weight.json",
        "folders":[1,2],"query":{"query":"Report","limit":2}});
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    let a = scoped(&request, 1);
    let b = scoped(&request, 2);
    let first = app.ok(a.clone());
    let second = app.ok(b.clone());
    assert_eq!(first["total"], 150);
    assert_eq!(second["total"], 150);
    assert!(app.failure(resume(&a, &first)).contains("SEARCH_CHANGED"));
    assert_eq!(app.ok(resume(&b, &second))["indexId"], second["indexId"]);
    app.stop();
}

#[test]
fn vault_lock_expires_both_cached_scopes_without_revealing_a_previous_page() {
    let fixture = Fixture::new();
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    let files: Vec<_> = (1..=3)
        .map(|id| {
            json!({
                "id":id,"folder_id":42,"name":format!("Secret {id}.pdf"),"size":1000,
                "mime_type":"application/pdf","file_ext":"pdf","created_at":"2026-10-01",
                "icon_type":"file","is_favorite":false,"is_pinned":false,
                "encryption_state":"encrypted_unlocked"
            })
        })
        .collect();
    app.ok(json!({"command":"workspace_seed_files","owner":"101","files":files}));
    app.ok(json!({"command":"vault_create","passphrase":"scope fixture passphrase"}));
    let global = json!({"command":"search_runtime","owner":"101","folders":[42],
        "query":{"query":"Secret","protection":"unlocked","limit":2},
        "names":{"42:1":"Secret 1.pdf","42:2":"Secret 2.pdf","42:3":"Secret 3.pdf"}});
    let local = scoped(&global, 42);
    let first = app.ok(global.clone());
    let second = app.ok(local.clone());
    assert_eq!(first["total"], 3);
    assert_eq!(second["total"], 3);
    assert_eq!(
        app.ok(resume(&global, &first))["files"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    app.ok(json!({"command":"vault_lock"}));
    for (mut request, page) in [(global, first), (local, second)] {
        request["names"] = json!({});
        assert!(app
            .failure(resume(&request, &page))
            .contains("SEARCH_CHANGED"));
        request["query"]["protection"] = json!("any");
        let locked = app.ok(request);
        assert_eq!(locked["total"], 0);
        assert_ne!(locked["indexId"], page["indexId"]);
    }
    app.stop();
}

#[test]
fn reconnecting_without_an_offline_folder_expires_its_cached_cursor() {
    let fixture = Fixture::new();
    let live = inventory(&fixture, &[77], 2);
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    let files: Vec<_> = (1..=3)
        .map(|id| {
            json!({
                "id":id,"folder_id":42,"name":format!("Report {id}.pdf"),"size":1000,
                "mime_type":"application/pdf","file_ext":"pdf","created_at":"2026-10-01",
                "icon_type":"file","is_favorite":false,"is_pinned":false,"encryption_state":"plain"
            })
        })
        .collect();
    app.ok(json!({"command":"workspace_seed_files","owner":"101","files":files}));
    let offline = json!({"command":"search_runtime","owner":"101","folders":[42],
        "query":{"query":"Report","folderKey":"42","limit":2}});
    let page = app.ok(offline.clone());
    assert_eq!(page["total"], 3);
    assert_eq!(page["offline"], true);
    assert_eq!(app.ok(live)["complete"], true);
    let mut now_unavailable = resume(&offline, &page);
    now_unavailable["folders"] = json!([77]);
    assert!(app.failure(now_unavailable).contains("SEARCH_CHANGED"));
    app.stop();
}

#[test]
fn short_query_pages_count_each_fts_and_literal_match_once() {
    let fixture = Fixture::new();
    fixture.write(
        "literal.json",
        json!({"highwater":4,"rows":[
            {"id":1,"name":"Annual.pdf"},
            {"id":2,"name":"Annex.pdf"},
            {"id":3,"name":"Banana.pdf"},
            {"id":4,"name":"Other.pdf"}
        ]})
        .to_string(),
    );
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    let request = json!({"command":"search_inventory","owner":"101","source":"literal.json",
        "folders":[42],"query":{"query":"an","limit":2}});
    let first = app.ok(request.clone());
    assert_eq!(first["total"], 3);
    assert_eq!(first["nextOffset"], 2);
    let mut ids = first["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_i64().unwrap())
        .collect::<Vec<_>>();
    ids.sort_unstable();
    assert_eq!(ids, vec![1, 2]);
    let last = app.ok(resume(&request, &first));
    assert_eq!(last["total"], 3);
    assert_eq!(last["files"].as_array().unwrap().len(), 1);
    assert_eq!(last["files"][0]["name"], "Banana.pdf");
    assert_eq!(last["nextOffset"], Value::Null);
    app.stop();
}
