//! Drive the desktop Saved Messages command with synthetic Telegram search replies.
//! The child owns a real, disposable session and the account wait journal.
use super::{Backend, Fixture};
use serde_json::{json, Value};

fn start(fixture: &Fixture) -> Backend {
    fixture.write(".integration-home", b"");
    fixture.write(".fixture-profile-id", uuid::Uuid::new_v4().to_string());
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    app.ok(json!({"command":"integration_prepare"}));
    app
}

fn page(rows: Value) -> Value {
    json!({"command":"saved_links_fixture","ownerId":"101","rows":rows})
}

#[cfg(unix)]
#[test]
fn browsing_links_leaves_real_photos_but_no_preview_image_in_the_cached_inventory() {
    let fixture = Fixture::new();
    let (mut app, _) = super::multipart::prepare(&fixture);
    let rows = json!([
        {"id":10,"preview":"https://coast.example/","thumbnail":true},
        {"id":9,"photo":true,"caption":"Map","entities":[{"length":3,"url":"https://map.example/"}]},
        {"id":8,"photo":true}
    ]);
    app.ok(json!({"command":"multipart_fixture","action":"saved_history","rows":rows}));
    let files = app.ok(json!({"command":"multipart_fixture","action":"list"}));
    assert_eq!(files["complete"], true);
    let listed = files["files"].as_array().unwrap();
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0]["id"], 9);
    assert_eq!(listed[1]["id"], 8);
    let links = app.ok(page(rows));
    assert_eq!(links["items"].as_array().unwrap().len(), 2);
    assert_eq!(links["items"][0]["messageId"], 10);
    assert_eq!(links["items"][1]["messageId"], 9);
    let cached = app.ok(json!({"command":"multipart_fixture","action":"cached_files"}));
    assert_eq!(cached.as_array().unwrap().len(), 2);
    assert!(cached
        .as_array()
        .unwrap()
        .iter()
        .all(|file| (file["id"] == 8 || file["id"] == 9) && file["name"] == "Photo.jpg"));
    app.stop();
}

#[test]
fn previews_text_entities_and_photo_captions_have_distinct_safe_destinations() {
    let fixture = Fixture::new();
    let mut app = start(&fixture);
    let url = "https://guide.example/a?q=1#coast";
    let mut query = page(json!([
        {"id":12,"date":1700000001,"caption":url,"preview":url,"title":"Coastal walk",
         "thumbnail":true,"entities":[{"length":url.len()}]},
        {"id":11,"caption":"🗺️ https://map.example/path","photo":true,
         "entities":[{"offset":4,"length":24}]},
        {"id":10,"caption":"Forwarded guide","forwarded":true,
         "entities":[{"length":15,"url":url},{"length":15,"url":url}]},
        {"id":9,"caption":"Read here","preview":"https://manual.example/page","title":"Manual",
         "entities":[{"offset":5,"length":4,"url":"https://article.example/story"}]},
        {"id":8,"caption":"www.example.org","entities":[{"length":15}]},
        {"id":7,"caption":"No URL","photo":true},
        {"id":6,"caption":"work","name":"notes.pdf","entities":[{"length":4,"url":"http://example.org/files"}]},
        {"id":5,"pending":"https://pending.example/about"},
        {"id":4,"caption":"https://ignored.example/unmarked"},
        {"id":3,"caption":"ignored","name":"secret.tdenc","entities":[{"length":7,"url":"https://private.example/"}]},
        {"id":2,"caption":"ignored","name":"split.tdpart","entities":[{"length":7,"url":"https://private.example/"}]},
        {"id":1,"caption":"ignored","noforwards":true,"entities":[{"length":7,"url":"https://private.example/"}]}
    ]));
    let result = app.ok(query.clone());
    assert_eq!(result["nextBeforeId"], Value::Null);
    let items = result["items"].as_array().unwrap();
    assert_eq!(items.len(), 8, "{result}");
    let item = &items[0];
    assert_eq!(item["source"], "preview");
    assert_eq!(item["messageId"], 12);
    assert_eq!(item["createdAt"], 1700000001);
    assert_eq!(item["title"], "Coastal walk");
    assert_eq!(item["url"], url);
    assert!(item["thumbnail"]
        .as_str()
        .unwrap()
        .starts_with("data:image/jpeg;base64,"));
    assert_eq!(items[1]["source"], "caption");
    assert_eq!(items[1]["url"], "https://map.example/path");
    assert_eq!(items[2]["source"], "message");
    assert_eq!(items[2]["url"], url);
    assert_eq!(items[2]["title"], "Forwarded guide");
    assert_eq!(items[3]["url"], "https://manual.example/page");
    assert_eq!(items[4]["url"], "https://article.example/story");
    assert_eq!(items[4]["title"], "here");
    assert_eq!(items[5]["url"], "https://www.example.org/");
    assert_eq!(items[6]["source"], "caption");
    assert_eq!(items[6]["url"], "http://example.org/files");
    assert_eq!(items[7]["url"], "https://pending.example/about");
    assert!(!result.to_string().contains("private.example"));
    assert!(!result.to_string().contains("SENTINEL"));
    // An edited link with unchanged text replaces the destination on refresh.
    query["rows"] = json!([{"id":10,"caption":"Forwarded guide",
        "entities":[{"length":15,"url":"https://updated.example/"}]}]);
    let refreshed = app.ok(query);
    assert_eq!(refreshed["items"].as_array().unwrap().len(), 1);
    assert_eq!(refreshed["items"][0]["url"], "https://updated.example/");
    app.stop();
}

#[test]
fn paging_uses_the_last_examined_message_and_respects_account_and_wait_boundaries() {
    let fixture = Fixture::new();
    let mut app = start(&fixture);
    // Telegram may return a short messagesSlice even when older links exist.
    let mut short = page(json!([
        {"id":90, "preview":"https://first.example/"},
        {"id":80, "preview":"https://second.example/"}
    ]));
    short["sliceCount"] = json!(153);
    assert_eq!(app.ok(short)["nextBeforeId"], 80);
    let mut rows: Vec<_> = (2..=31)
        .rev()
        .map(|id| {
            json!({"id":id,"caption":"restricted",
        "entities":[{"length":10,"url":"file:///SENTINEL"}]})
        })
        .collect();
    rows.push(
        json!({"id":1,"caption":"final","entities":[{"length":5,"url":"https://last.example/"}]}),
    );
    let mut query = page(json!(rows));
    let result = app.ok(query.clone());
    assert_eq!(result, json!({"items":[],"nextBeforeId":2}));
    query["beforeId"] = result["nextBeforeId"].clone();
    let last = app.ok(query.clone());
    assert_eq!(last["items"][0]["url"], "https://last.example/");
    assert_eq!(last["nextBeforeId"], Value::Null);
    query["beforeId"] = json!(0);
    assert_eq!(app.failure(query.clone()), "SAVED_LINKS_INVALID_CURSOR");
    query["beforeId"] = json!(2);
    query["ownerId"] = json!("202");
    assert!(app.failure(query.clone()).starts_with("ACCOUNT_CHANGED"));
    query["ownerId"] = json!("101");
    query["error"] = json!("FLOOD_WAIT_600");
    assert!(app.failure(query.clone()).starts_with("TELEGRAM_COOLDOWN"));
    query["error"] = Value::Null;
    assert!(app.failure(query).starts_with("TELEGRAM_COOLDOWN"));
    app.stop();
}

#[test]
fn malformed_entities_foreign_results_and_retired_sessions_do_not_publish_links() {
    let fixture = Fixture::new();
    let mut app = start(&fixture);
    let result = app.ok(page(json!([
        {"id":9,"caption":"💬 label","entities":[
            {"offset":1,"length":3,"url":"https://invalid.example/"},
            {"offset":-1,"length":1,"url":"https://invalid.example/"},
            {"offset":3,"length":9999,"url":"https://invalid.example/"},
            {"offset":3,"length":5,"url":"https://user:secret@blocked.example/"},
            {"offset":3,"length":5,"url":"javascript:alert(1)"}
        ]},
        {"id":8,"caption":"label","peer":202,"entities":[{"length":5,"url":"https://other.example/"}]},
        {"id":7,"caption":"label","entities":[{"length":5,"url":"tg://login?token=SENTINEL"}]},
        {"id":6,"caption":"Do not reveal","preview":"https://hidden.example/","thumbnail":true,
            "entities":[{"length":13,"spoiler":true},{"length":13,"url":"https://hidden.example/"}]},
        {"id":5,"restricted":true,"preview":"https://restricted.example/","thumbnail":true}
    ])));
    assert_eq!(result, json!({"items":[],"nextBeforeId":null}));
    let mut delayed = page(json!([{"id":1,"preview":"https://retired.example/"}]));
    delayed["retire"] = json!(true);
    assert!(app.failure(delayed).starts_with("ACCOUNT_CHANGED"));
    app.stop();
}
