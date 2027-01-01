//! Exercise the real local HTTP services against synthetic folder inventories.
use super::{dav_propfind, Backend, Fixture};
use serde_json::{json, Value};

const KEY: &str = "catalog-journey-key";

fn serve(app: &mut Backend) -> String {
    app.ok(json!({"command":"start_api","key":KEY}))["url"]
        .as_str()
        .unwrap()
        .to_string()
}

async fn get(client: &reqwest::Client, base: &str, path: &str) -> Value {
    let response = client
        .get(format!("{base}/api/v1/{path}"))
        .header("X-API-Key", KEY)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200, "{path}");
    response.json().await.unwrap()
}

fn file(folder: Option<i64>, id: i64, name: &str, size: u64) -> Value {
    json!({"folder":folder, "id":id, "name":name, "size":size,
           "mime":"Application/PDF","created":"2026-01-01T12:00:00Z"})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cross_folder_unicode_pages_keep_ties_fields_and_partial_inventory_flags() {
    let fixture = Fixture::new();
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    app.ok(
        json!({"command":"api_seed_catalog","complete":false,"folders":[
            {"id":20,"name":"Work"},{"id":null,"name":"Saved Messages"},{"id":10,"name":"Home"}
        ],"files":[
            file(Some(20),3,"ÉCLAIR.pdf",3),file(None,3,"éclair.pdf",3),
            file(Some(10),5,"Éclair.PDF",3),file(Some(10),3,"éclair.Pdf",3),
            file(Some(20),8,"Zulu.pdf",1),file(None,9,"Alpha.pdf",2)
        ]}),
    );
    let base = serve(&mut app);
    let client = reqwest::Client::new();
    for (sort, order, expected) in [
        (
            "name",
            "asc",
            json!([[null, 9], [20, 8], [null, 3], [10, 3], [10, 5], [20, 3]]),
        ),
        (
            "name",
            "DESC",
            json!([[null, 3], [10, 3], [10, 5], [20, 3], [20, 8], [null, 9]]),
        ),
        (
            "size",
            "desc",
            json!([[null, 3], [10, 3], [10, 5], [20, 3], [null, 9], [20, 8]]),
        ),
        (
            "created_at",
            "desc",
            json!([[null, 3], [null, 9], [10, 3], [10, 5], [20, 3], [20, 8]]),
        ),
    ] {
        let mut found = vec![];
        for page in 1..=4 {
            let path =
                format!("files?sort={sort}&order={order}&page={page}&limit=2&fields=folder_id,id");
            let response = get(&client, &base, &path).await;
            assert_eq!(response["data"], response["files"]);
            assert_eq!(response["complete"], false);
            assert_eq!(response["total"], 6);
            assert_eq!(
                response["pagination"],
                json!({"page":page,"limit":2,"total":6,"total_pages":3,
                "has_next":page<3,"has_prev":page>1})
            );
            let rows = response["data"].as_array().unwrap();
            assert_eq!(rows.len(), if page == 4 { 0 } else { 2 });
            for row in rows {
                assert_eq!(row.as_object().unwrap().len(), 2);
                found.push(json!([row["folder_id"], row["id"]]));
            }
        }
        assert_eq!(json!(found), expected, "{sort} {order}");
    }
    let filtered = get(&client,&base,"files?search=%C3%89C&mime_type=PDF&size_min=3&size_max=3&offset_id=5&sort=name&order=desc&fields=folder_id,id").await;
    assert_eq!(
        filtered["data"],
        json!([{"folder_id":null,"id":3},{"folder_id":10,"id":3},{"folder_id":20,"id":3}])
    );
    let matches = client
        .get(format!("{base}/api/v1/files/search?q=%C3%89C"))
        .header("X-API-Key", KEY)
        .send()
        .await
        .unwrap();
    assert_eq!(matches.headers()["x-inventory-complete"], "false");
    assert_eq!(
        matches
            .json::<Value>()
            .await
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        4
    );
    app.stop();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mixed_case_folder_markers_have_clean_labels_and_keep_their_existing_dav_paths() {
    let fixture = Fixture::new();
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    // The fixture seeds the labels produced by historical folder discovery.
    // Two folders have the same cleaned display name but distinct mounted paths.
    app.ok(json!({"command":"api_seed_catalog","folders":[
        {"id":10,"name":"Reports"},{"id":20,"name":"Reports [Td]"},
        {"id":30,"name":"[tD] Empty"},{"id":40,"name":"[TDX] Keep"}
    ],"files":[file(Some(10),3,"first.pdf",3),file(Some(20),3,"second.pdf",5)]}));
    let base = serve(&mut app);
    let token = "c".repeat(64);
    let dav = app.ok(
        json!({"command":"start_webdav","token":token,"catalogFixture":true,"retainSession":true}),
    );
    let root = format!("{}/dav/{token}", dav["url"].as_str().unwrap());
    let client = reqwest::Client::new();
    for (path, present, absent) in [
        ("Reports", "first.pdf", "second.pdf"),
        ("Reports%20%5BTd%5D", "second.pdf", "first.pdf"),
    ] {
        let (status, body) = dav_propfind(&client, &format!("{root}/{path}/")).await;
        assert_eq!(status, 207);
        assert!(body.contains(present) && !body.contains(absent));
    }
    let stats = get(&client, &base, "storage/stats").await;
    assert_eq!(stats["folders"][0]["name"], "Reports");
    assert_eq!(stats["folders"][1]["id"], 20);
    assert_eq!(stats["folders"][1]["name"], "Reports");
    let empty = get(&client, &base, "folders/empty").await;
    assert_eq!(empty[0]["name"], "Empty");
    assert_eq!(empty[1]["name"], "[TDX] Keep");
    app.stop();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dav_walk_checks_every_name_and_metadata_and_rejects_the_previous_owner() {
    let fixture = Fixture::new();
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    app.ok(json!({"command":"api_seed_catalog","folders":[{"id":10,"name":"Photos"}],
        "files":(1..=120).map(|id|file(Some(10),id,&format!("item-{id}.pdf"),5)).collect::<Vec<_>>() }));
    let token = "e".repeat(64);
    let dav = app.ok(
        json!({"command":"start_webdav","token":token,"catalogFixture":true,"retainSession":true}),
    );
    let folder = format!("{}/dav/{token}/Photos/", dav["url"].as_str().unwrap());
    let client = reqwest::Client::new();
    for _ in 0..2 {
        let before = app.ok(json!({"command":"account_validation_status"}));
        let (status, body) = dav_propfind(&client, &folder).await;
        assert_eq!(status, 207);
        for id in 1..=120 {
            assert_eq!(body.matches(&format!("/item-{id}.pdf")).count(), 1);
        }
        let after = app.ok(json!({"command":"account_validation_status"}));
        assert!(
            after["validations"].as_u64().unwrap() - before["validations"].as_u64().unwrap() >= 240
        );
        assert_eq!(after["fallbackReads"], before["fallbackReads"]);
    }
    // Release the fixture SQLite handle before replacing the disposable database.
    assert_eq!(app.ok(json!({"command":"release_retained_sessions"})), 1);
    app.ok(json!({"command":"seed_account","owner":202}));
    let (status, body) = dav_propfind(&client, &folder).await;
    assert_ne!(status, 207);
    assert!(!body.contains("item-"));
    app.stop();
}
