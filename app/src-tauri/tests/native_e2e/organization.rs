use super::*;

#[test]
fn organization_backup_authenticates_restores_and_replays_across_native_restarts() {
    let fixture = Fixture::new();
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    app.ok(json!({"command":"save_collection","owner":"101","collection":{"id":"travel","name":"旅の写真","color":"blue","icon":"plane","coverKey":"7:42"}}));
    let exported = app.ok(json!({"command":"organization_export","owner":"101","destination":"organization.tdorg","passphrase":"synthetic-portability-passphrase"}));
    assert_eq!(exported["collections"], 1);
    assert!(fixture.read("organization.tdorg").starts_with(b"TDENC2"));
    assert!(!String::from_utf8_lossy(&fixture.read("organization.tdorg")).contains("travel"));
    let verified = fixture.read("organization.tdorg");
    assert!(app.failure(json!({"command":"organization_export","owner":"101","destination":"organization.tdorg","passphrase":"synthetic-portability-passphrase"})).contains("DESTINATION"));
    assert_eq!(fixture.read("organization.tdorg"), verified);
    let mut damaged = verified.clone();
    let last = damaged.len() - 1;
    damaged[last] ^= 1;
    fixture.write("damaged.tdorg", damaged);
    assert!(app.failure(json!({"command":"organization_preview","owner":"101","source":"damaged.tdorg","passphrase":"synthetic-portability-passphrase"})).contains("AUTH"));
    app.stop();
    let mut app = Backend::start(&fixture.0);
    let preview = app.ok(json!({"command":"organization_preview","owner":"101","source":"organization.tdorg","passphrase":"synthetic-portability-passphrase"}));
    assert_eq!(preview["identical"], 1);
    let result=app.ok(json!({"command":"organization_apply","owner":"101","source":"organization.tdorg","passphrase":"synthetic-portability-passphrase","revision":preview["revision"],"digest":preview["digest"]}));
    assert_eq!(result["added"], 0);
    app.stop();
    let mut app = Backend::start(&fixture.0);
    let preview = app.ok(json!({"command":"organization_preview","owner":"101","source":"organization.tdorg","passphrase":"synthetic-portability-passphrase"}));
    assert_eq!(preview["identical"], 1);
    assert!(app.failure(json!({"command":"organization_preview","owner":"101","source":"organization.tdorg","passphrase":"wrong-passphrase"})).contains("AUTH"));
    app.ok(json!({"command":"seed_account","owner":202}));
    assert!(app.failure(json!({"command":"organization_preview","owner":"202","source":"organization.tdorg","passphrase":"synthetic-portability-passphrase"})).contains("ACCOUNT"));
}

#[test]
fn organization_import_rejects_a_changed_preview_without_mutating_local_edits() {
    let fixture = Fixture::new();
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    app.ok(json!({"command":"save_collection","owner":"101","collection":{"id":"travel","name":"Original","color":"blue","icon":"plane"}}));
    app.ok(json!({"command":"organization_export","owner":"101","destination":"organization.tdorg","passphrase":"synthetic-portability-passphrase"}));
    let preview=app.ok(json!({"command":"organization_preview","owner":"101","source":"organization.tdorg","passphrase":"synthetic-portability-passphrase"}));
    app.ok(json!({"command":"save_collection","owner":"101","collection":{"id":"travel","name":"Later edit","color":"blue","icon":"plane"}}));
    assert!(app.failure(json!({"command":"organization_apply","owner":"101","source":"organization.tdorg","passphrase":"synthetic-portability-passphrase","revision":preview["revision"],"digest":preview["digest"]})).contains("PREVIEW_CHANGED"));
    let snapshot = app.ok(json!({"command":"workspace","owner":"101"}));
    assert_eq!(snapshot["collections"][0]["name"], "Later edit");
}

#[test]
fn organization_backup_moves_the_full_graph_to_a_clean_profile_without_transfers() {
    let source = Fixture::new();
    let destination = Fixture::new();
    let mut app = Backend::start(&source.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    app.ok(json!({"command":"save_collection","owner":"101","collection":{"id":"travel","name":"旅の写真","color":"blue","icon":"plane","coverKey":"7:42"}}));
    app.ok(json!({"command":"organization_fixture_edges","owner":"101"}));
    app.ok(json!({"command":"organization_export","owner":"101","destination":"organization.tdorg","passphrase":"synthetic-portability-passphrase"}));
    app.stop();
    destination.write("organization.tdorg", source.read("organization.tdorg"));
    let mut app = Backend::start(&destination.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    let preview=app.ok(json!({"command":"organization_preview","owner":"101","source":"organization.tdorg","passphrase":"synthetic-portability-passphrase"}));
    assert_eq!(preview["added"], 2);
    assert_eq!(preview["unresolved"], 3);
    app.ok(json!({"command":"organization_apply","owner":"101","source":"organization.tdorg","passphrase":"synthetic-portability-passphrase","revision":preview["revision"],"digest":preview["digest"]}));
    let restored = app.ok(json!({"command":"workspace","owner":"101"}));
    assert_eq!(restored["collections"][0]["coverKey"], "7:42");
    assert_eq!(restored["searches"][0]["collectionId"], "travel");
    assert!(restored["files"].as_array().unwrap().is_empty());
    app.ok(json!({"command":"organization_export","owner":"101","destination":"restored.tdorg","passphrase":"another-synthetic-passphrase"}));
    let preview=app.ok(json!({"command":"organization_preview","owner":"101","source":"restored.tdorg","passphrase":"another-synthetic-passphrase"}));
    assert_eq!(preview["added"], 0);
    assert_eq!(preview["identical"], 2);
    app.stop();
    let db = sqlite::open(destination.path("workspace/101/workspace.db")).unwrap();
    let mut rows = db
        .prepare("SELECT file FROM workspace_tags ORDER BY file")
        .unwrap();
    let mut keys = Vec::new();
    while rows.next().unwrap() == sqlite::State::Row {
        keys.push(rows.read::<String, _>(0).unwrap());
    }
    assert_eq!(keys, vec!["7:42", "9:42", "saved:99"]);
    assert!(!destination.path("transfer-queue.db").exists());
}

const PASSPHRASE: &str = "synthetic-portability-passphrase";
fn seed_graph(app: &mut Backend) {
    app.ok(json!({"command":"seed_account","owner":101}));
    app.ok(json!({"command":"save_collection","owner":"101","collection":{"id":"travel","name":"旅の写真","color":"blue","icon":"plane","coverKey":"7:42"}}));
    app.ok(json!({"command":"organization_fixture_edges","owner":"101"}));
}
fn organization_preview(app: &mut Backend, source: &str) -> Value {
    app.ok(json!({"command":"organization_preview","owner":"101","source":source,"passphrase":PASSPHRASE}))
}
fn apply_command(preview: &Value, source: &str) -> Value {
    json!({"command":"organization_apply","owner":"101","source":source,"passphrase":PASSPHRASE,"revision":preview["revision"],"digest":preview["digest"]})
}
fn wait_marker(path: &Path) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !path.is_file() {
        assert!(
            Instant::now() < deadline,
            "native stage never became ready: {}",
            path.display()
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}
fn wait_successful_exit(app: &mut Backend) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let Some(status) = app.child.try_wait().unwrap() {
            assert!(status.success());
            return;
        }
        assert!(
            Instant::now() < deadline,
            "native process never reached the crash point"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}
fn backup_to(source: &Fixture, destination: &Fixture) {
    let mut app = Backend::start(&source.0);
    seed_graph(&mut app);
    app.ok(json!({"command":"organization_export","owner":"101","destination":"organization.tdorg","passphrase":PASSPHRASE}));
    app.stop();
    destination.write("organization.tdorg", source.read("organization.tdorg"));
}

#[test]
fn organization_import_fences_a_switch_before_the_transaction() {
    let source = Fixture::new();
    let target = Fixture::new();
    backup_to(&source, &target);
    let mut app = Backend::start(&target.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    let preview = organization_preview(&mut app, "organization.tdorg");
    target.write(".organization-test-before-fence", "pause");
    let mut request = apply_command(&preview, "organization.tdorg");
    request["command"] = json!("organization_apply_start");
    app.ok(request);
    wait_marker(&target.path(".organization-ready-before-fence"));
    app.ok(json!({"command":"seed_account","owner":202}));
    target.write(".organization-release-before-fence", "continue");
    assert!(app
        .failure(json!({"command":"organization_apply_finish","owner":"202"}))
        .contains("ACCOUNT_CHANGED"));
    assert_eq!(
        app.ok(json!({"command":"workspace","owner":"202"}))["collections"],
        json!([])
    );
    app.ok(json!({"command":"seed_account","owner":101}));
    assert_eq!(
        app.ok(json!({"command":"workspace","owner":"101"}))["collections"],
        json!([])
    );
}

#[test]
fn organization_import_commits_wholly_before_a_waiting_session_replacement() {
    let source = Fixture::new();
    let target = Fixture::new();
    backup_to(&source, &target);
    let mut app = Backend::start(&target.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    let preview = organization_preview(&mut app, "organization.tdorg");
    target.write(".organization-test-before-commit", "pause");
    let mut request = apply_command(&preview, "organization.tdorg");
    request["command"] = json!("organization_apply_start");
    app.ok(request);
    wait_marker(&target.path(".organization-ready-before-commit"));
    writeln!(
        app.input,
        "{}",
        json!({"command":"organization_suspend_at_commit","owner":"101"})
    )
    .unwrap();
    app.input.flush().unwrap();
    wait_marker(&target.path(".organization-switch-requested"));
    let db = sqlite::open(target.path("workspace/101/workspace.db")).unwrap();
    let mut query = db
        .prepare("SELECT count(*) FROM workspace_records WHERE kind='collection'")
        .unwrap();
    query.next().unwrap();
    assert_eq!(
        query.read::<i64, _>(0).unwrap(),
        0,
        "uncommitted organization became visible"
    );
    drop(query);
    drop(db);
    target.write(".organization-release-before-commit", "continue");
    let switched = app.replies.recv_timeout(Duration::from_secs(60)).unwrap();
    assert_eq!(switched["ok"], true, "{switched}");
    assert_eq!(switched["value"], true);
    app.ok(json!({"command":"workspace_resume"}));
    app.ok(json!({"command":"seed_account","owner":202}));
    assert_eq!(
        app.ok(json!({"command":"organization_apply_finish","owner":"202"}))["added"],
        2
    );
    assert_eq!(
        app.ok(json!({"command":"workspace","owner":"202"}))["collections"],
        json!([])
    );
    app.ok(json!({"command":"seed_account","owner":101}));
    assert_eq!(
        app.ok(json!({"command":"workspace","owner":"101"}))["collections"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn organization_import_recovers_a_lost_reply_and_rolls_back_a_precommit_crash() {
    for stage in ["before-commit", "after-commit"] {
        let source = Fixture::new();
        let target = Fixture::new();
        backup_to(&source, &target);
        let mut app = Backend::start(&target.0);
        app.ok(json!({"command":"seed_account","owner":101}));
        let preview = organization_preview(&mut app, "organization.tdorg");
        let marker = format!(".organization-test-{stage}");
        target.write(&marker, "exit");
        writeln!(
            app.input,
            "{}",
            apply_command(&preview, "organization.tdorg")
        )
        .unwrap();
        app.input.flush().unwrap();
        wait_successful_exit(&mut app);
        drop(app);
        std::fs::remove_file(target.path(&marker)).unwrap();
        let mut app = Backend::start(&target.0);
        let state = app.ok(json!({"command":"workspace","owner":"101"}));
        assert_eq!(
            state["collections"].as_array().unwrap().len(),
            usize::from(stage == "after-commit")
        );
        let result = app.ok(apply_command(&preview, "organization.tdorg"));
        assert_eq!(result["added"], 2);
        let replay = app.ok(apply_command(&preview, "organization.tdorg"));
        assert_eq!(replay, result);
        assert_eq!(
            app.ok(json!({"command":"workspace","owner":"101"}))["collections"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }
}

#[test]
fn organization_reexport_replay_preserves_subsequent_local_edge_and_scalar_edits() {
    let source = Fixture::new();
    let target = Fixture::new();
    backup_to(&source, &target);
    let mut app = Backend::start(&target.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    let preview = organization_preview(&mut app, "organization.tdorg");
    app.ok(apply_command(&preview, "organization.tdorg"));
    app.ok(json!({"command":"save_collection","owner":"101","collection":{"id":"travel","name":"Local edit","color":"blue","icon":"plane","coverKey":"7:42"}}));
    app.ok(json!({"command":"organization_fixture_mutate","owner":"101","kind":"tag","key":"7:42","value":"旅行","add":false}));
    let mut original = Backend::start(&source.0);
    original.ok(json!({"command":"organization_export","owner":"101","destination":"reexport.tdorg","passphrase":PASSPHRASE}));
    original.stop();
    target.write("reexport.tdorg", source.read("reexport.tdorg"));
    let preview = organization_preview(&mut app, "reexport.tdorg");
    assert_eq!(preview["conflicts"], json!(["collection:travel"]));
    let result = app.ok(apply_command(&preview, "reexport.tdorg"));
    assert_eq!(result["added"], 0);
    assert_eq!(result["updated"], 0);
    let graph = app.ok(json!({"command":"organization_fixture_dump","owner":"101"}));
    assert_eq!(graph["collections"][0]["name"], "Local edit");
    assert!(graph["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|file| file["key"] == "7:42")
        .unwrap()["tags"]
        .as_array()
        .unwrap()
        .is_empty());
}

#[test]
fn organization_undo_preserves_later_edits_and_new_references_across_restart() {
    let source = Fixture::new();
    let target = Fixture::new();
    backup_to(&source, &target);
    let mut app = Backend::start(&target.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    let preview = organization_preview(&mut app, "organization.tdorg");
    app.ok(apply_command(&preview, "organization.tdorg"));
    app.ok(json!({"command":"save_collection","owner":"101","collection":{"id":"travel","name":"Later local edit","color":"rose","icon":"plane","coverKey":"7:42"}}));
    app.ok(json!({"command":"organization_fixture_mutate","owner":"101","kind":"membership","key":"9:99","value":"travel","add":true}));
    app.ok(json!({"command":"organization_fixture_mutate","owner":"101","kind":"tag","key":"9:99","value":"Keep me","add":true}));
    app.ok(json!({"command":"organization_fixture_mutate","owner":"101","kind":"favorite","key":"7:42","value":false}));
    app.stop();
    let mut app = Backend::start(&target.0);
    let undo = app.ok(
        json!({"command":"organization_undo_preview","owner":"101","digest":preview["digest"]}),
    );
    assert!(undo["conflicts"]
        .as_array()
        .unwrap()
        .iter()
        .any(|value| value == "collection:travel"));
    let undone =
        app.ok(json!({"command":"organization_undo","owner":"101","digest":preview["digest"]}));
    assert!(undone["restored"].as_u64().unwrap() > 0);
    assert!(undone["retained"].as_u64().unwrap() > 0);
    assert_eq!(
        app.ok(json!({"command":"organization_undo","owner":"101","digest":preview["digest"]})),
        undone
    );
    let graph = app.ok(json!({"command":"organization_fixture_dump","owner":"101"}));
    assert_eq!(graph["collections"][0]["name"], "Later local edit");
    assert_eq!(graph["searches"], json!([]));
    let later = graph["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|file| file["key"] == "9:99")
        .unwrap();
    assert_eq!(later["tags"], json!(["Keep me"]));
    assert_eq!(later["collections"], json!(["travel"]));
}

#[test]
fn organization_import_sqlite_full_preserves_the_original_graph_and_backup() {
    let source = Fixture::new();
    let target = Fixture::new();
    let mut original = Backend::start(&source.0);
    seed_graph(&mut original);
    for index in 0..120 {
        original.ok(json!({"command":"save_collection","owner":"101","collection":{"id":format!("collection-{index}"),"name":format!("Large collection {index} {}","x".repeat(80)),"color":"blue","icon":"folder"}}));
    }
    original.ok(json!({"command":"organization_export","owner":"101","destination":"organization.tdorg","passphrase":PASSPHRASE}));
    original.stop();
    let backup = source.read("organization.tdorg");
    target.write("organization.tdorg", &backup);
    let mut app = Backend::start(&target.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    let preview = organization_preview(&mut app, "organization.tdorg");
    app.ok(json!({"command":"organization_fixture_limit","owner":"101"}));
    let failure = app.failure(apply_command(&preview, "organization.tdorg"));
    assert!(failure.to_lowercase().contains("full"), "{failure}");
    app.stop();
    let mut app = Backend::start(&target.0);
    assert_eq!(
        app.ok(json!({"command":"workspace","owner":"101"}))["collections"],
        json!([])
    );
    assert_eq!(target.read("organization.tdorg"), backup);
    app.ok(json!({"command":"organization_fixture_limit","owner":"101","pages":1000000}));
    let preview = organization_preview(&mut app, "organization.tdorg");
    app.ok(apply_command(&preview, "organization.tdorg"));
    assert_eq!(
        app.ok(json!({"command":"workspace","owner":"101"}))["collections"]
            .as_array()
            .unwrap()
            .len(),
        121
    );
}

#[test]
fn organization_reader_rejects_incompatible_or_malformed_authenticated_manifests() {
    let fixture = Fixture::new();
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    let canonical: Value = serde_json::from_str(include_str!(
        "../../test-support/organization-v1/manifest.json"
    ))
    .unwrap();
    let mut cases = Vec::new();
    let mut value = canonical.clone();
    value["schemaMajor"] = json!(2);
    cases.push((value, "READER_REQUIRED"));
    let mut value = canonical.clone();
    value["requiredCapabilities"] = json!(["unrecognized-feature"]);
    cases.push((value, "READER_REQUIRED"));
    let mut value = canonical.clone();
    value["organization"]["collections"][0]["path"] = json!("/private/unexpected");
    cases.push((value, "READER_REQUIRED"));
    let mut value = canonical.clone();
    value["organization"]["collections"]
        .as_array_mut()
        .unwrap()
        .push(canonical["organization"]["collections"][0].clone());
    cases.push((value, "INVALID_COLLECTION"));
    let mut value = canonical.clone();
    value["organization"]["files"][0]["key"] = json!("7:042");
    cases.push((value, "INVALID_FILE"));
    let mut value = canonical.clone();
    value["organization"]["files"][0]["tags"] = json!(["Work", "work"]);
    cases.push((value, "DUPLICATE_EDGE"));
    let mut value = canonical.clone();
    value["organization"]["searches"][0]["filters"]["unknown"] = json!(true);
    cases.push((value, "INVALID_SEARCH"));
    let mut value = canonical.clone();
    value["organization"]["files"][0]["collections"] = json!(["missing"]);
    cases.push((value, "INVALID_FILE"));
    for (index, (value, expected)) in cases.into_iter().enumerate() {
        let source = format!("manifest-{index}.json");
        let destination = format!("manifest-{index}.tdorg");
        fixture.write(&source, serde_json::to_vec(&value).unwrap());
        app.ok(json!({"command":"organization_fixture_encode","owner":"101","source":source,"destination":destination,"passphrase":PASSPHRASE}));
        assert!(app.failure(json!({"command":"organization_preview","owner":"101","source":destination,"passphrase":PASSPHRASE})).contains(expected));
        assert_eq!(
            app.ok(json!({"command":"workspace","owner":"101"}))["collections"],
            json!([])
        );
    }
}

#[test]
fn organization_v1_retained_golden_file_restores_the_independently_recorded_graph() {
    use sha2::{Digest, Sha256};
    let vectors = Path::new(env!("CARGO_MANIFEST_DIR")).join("test-support/organization-v1");
    let metadata: Value =
        serde_json::from_slice(&std::fs::read(vectors.join("vector.json")).unwrap()).unwrap();
    let bytes = std::fs::read(vectors.join("organization-v1.tdorg")).unwrap();
    assert_eq!(
        format!("{:x}", Sha256::digest(&bytes)),
        metadata["ciphertextSha256"].as_str().unwrap()
    );
    let fixture = Fixture::new();
    fixture.write("golden.tdorg", &bytes);
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    let preview=app.ok(json!({"command":"organization_preview","owner":"101","source":"golden.tdorg","passphrase":metadata["passphrase"]}));
    assert_eq!(preview["added"], metadata["expectedPreview"]["added"]);
    assert_eq!(
        preview["unresolved"],
        metadata["expectedPreview"]["unresolved"]
    );
    app.ok(json!({"command":"organization_apply","owner":"101","source":"golden.tdorg","passphrase":metadata["passphrase"],"digest":preview["digest"],"revision":preview["revision"]}));
    let expected: Value =
        serde_json::from_slice(&std::fs::read(vectors.join("graph.json")).unwrap()).unwrap();
    assert_eq!(
        app.ok(json!({"command":"organization_fixture_dump","owner":"101"})),
        expected
    );
    app.ok(json!({"command":"organization_export","owner":"101","destination":"new-writer.tdorg","passphrase":PASSPHRASE}));
    assert_ne!(fixture.read("new-writer.tdorg"), bytes);
    let reread = organization_preview(&mut app, "new-writer.tdorg");
    assert_eq!(reread["added"], 0);
    assert_eq!(reread["identical"], 2);
}

#[test]
fn organization_keep_both_remaps_only_imported_references_and_undo_preserves_the_original_graph() {
    let source = Fixture::new();
    let target = Fixture::new();
    backup_to(&source, &target);
    let mut app = Backend::start(&target.0);
    seed_graph(&mut app);
    app.ok(json!({"command":"save_collection","owner":"101","collection":{"id":"travel","name":"Local collection","color":"rose","icon":"plane","coverKey":"9:42"}}));
    app.ok(json!({"command":"organization_fixture_mutate","owner":"101","kind":"search","value":{"id":"saved-trip","name":"Local search","query":"local","filters":{"scope":"all","type":"image","size":"any","date":"any","protection":"any"},"tags":["旅行"],"collectionId":"travel","favoritesOnly":true}}));
    app.ok(json!({"command":"organization_fixture_mutate","owner":"101","kind":"favorite","key":"7:42","value":false}));
    let before = app.ok(json!({"command":"organization_fixture_dump","owner":"101"}));
    let preview = organization_preview(&mut app, "organization.tdorg");
    let mut request = apply_command(&preview, "organization.tdorg");
    request["decisions"] =
        json!({"collection:travel":"both","search:saved-trip":"both","favorite:7:42":"local"});
    let result = app.ok(request);
    assert_eq!(result["added"], 2);
    let imported = app.ok(json!({"command":"organization_fixture_dump","owner":"101"}));
    let collections = imported["collections"].as_array().unwrap();
    assert_eq!(collections.len(), 2);
    let copied = collections
        .iter()
        .find(|collection| collection["id"] != "travel")
        .unwrap();
    assert_eq!(copied["coverKey"], "7:42");
    assert_eq!(copied["name"], "旅の写真");
    let searches = imported["searches"].as_array().unwrap();
    assert_eq!(searches.len(), 2);
    let copied_search = searches
        .iter()
        .find(|search| search["id"] != "saved-trip")
        .unwrap();
    assert_eq!(copied_search["collectionId"], copied["id"]);
    assert_eq!(
        searches
            .iter()
            .find(|search| search["id"] == "saved-trip")
            .unwrap()["collectionId"],
        "travel"
    );
    let file = imported["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|file| file["key"] == "7:42")
        .unwrap();
    assert_eq!(file["favorite"], false);
    assert_eq!(file["collections"].as_array().unwrap().len(), 2);
    app.stop();
    let mut app = Backend::start(&target.0);
    assert_eq!(
        app.ok(apply_command(&preview, "organization.tdorg")),
        result
    );
    let mut original = Backend::start(&source.0);
    original.ok(json!({"command":"organization_export","owner":"101","destination":"reexport.tdorg","passphrase":PASSPHRASE}));
    original.stop();
    target.write("reexport.tdorg", source.read("reexport.tdorg"));
    let again = organization_preview(&mut app, "reexport.tdorg");
    assert_eq!(again["alreadyImported"], true);
    assert_eq!(app.ok(apply_command(&again, "reexport.tdorg"))["added"], 0);
    assert_eq!(
        app.ok(json!({"command":"organization_fixture_dump","owner":"101"})),
        imported
    );
    app.ok(json!({"command":"organization_undo","owner":"101","digest":preview["digest"]}));
    assert_eq!(
        app.ok(json!({"command":"organization_fixture_dump","owner":"101"})),
        before
    );
}

#[test]
fn organization_keep_both_carries_an_unchanged_search_to_its_copied_collection() {
    let source = Fixture::new();
    let target = Fixture::new();
    backup_to(&source, &target);
    let mut app = Backend::start(&target.0);
    seed_graph(&mut app);
    app.ok(json!({"command":"save_collection","owner":"101","collection":{"id":"travel","name":"Local collection","color":"rose","icon":"plane","coverKey":"9:42"}}));
    let preview = organization_preview(&mut app, "organization.tdorg");
    assert_eq!(preview["conflicts"], json!(["collection:travel"]));
    let mut request = apply_command(&preview, "organization.tdorg");
    request["decisions"] = json!({"collection:travel":"both"});
    assert_eq!(app.ok(request)["added"], 2);
    let graph = app.ok(json!({"command":"organization_fixture_dump","owner":"101"}));
    let copy = graph["collections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|collection| collection["id"] != "travel")
        .unwrap();
    assert_eq!(
        graph["searches"]
            .as_array()
            .unwrap()
            .iter()
            .find(|search| search["id"] != "saved-trip")
            .unwrap()["collectionId"],
        copy["id"]
    );
    assert_eq!(
        graph["searches"]
            .as_array()
            .unwrap()
            .iter()
            .find(|search| search["id"] == "saved-trip")
            .unwrap()["collectionId"],
        "travel"
    );
}

#[test]
fn organization_reader_enforces_record_depth_and_envelope_limits_before_any_import() {
    let fixture = Fixture::new();
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    let canonical: Value = serde_json::from_str(include_str!(
        "../../test-support/organization-v1/manifest.json"
    ))
    .unwrap();
    let mut record = canonical.clone();
    record["organization"]["files"][0]["tags"] = json!((0..2000)
        .map(|index| format!("{index:04}{}", "x".repeat(35)))
        .collect::<Vec<_>>());
    let mut nested = canonical.clone();
    let mut value = json!(true);
    for _ in 0..18 {
        value = json!([value]);
    }
    nested["unknown"] = value;
    let mut count = canonical.clone();
    count["organization"]["files"] = json!(vec![
        json!({"key":"7:1","favorite":false,"pinned":false,"tags":[],"collections":[]});
        100001
    ]);
    for (index, value) in [record, nested, count].into_iter().enumerate() {
        fixture.write("bounded.json", serde_json::to_vec(&value).unwrap());
        app.ok(json!({"command":"organization_fixture_encode","owner":"101","source":"bounded.json","destination":"bounded.tdorg","passphrase":PASSPHRASE}));
        let failure=app.failure(json!({"command":"organization_preview","owner":"101","source":"bounded.tdorg","passphrase":PASSPHRASE}));
        assert!(failure.contains("SIZE_LIMIT"), "case {index}: {failure}");
    }
    let vectors = Path::new(env!("CARGO_MANIFEST_DIR")).join("test-support/organization-v1");
    let original = std::fs::read(vectors.join("organization-v1.tdorg")).unwrap();
    let mut oversized = original.clone();
    oversized[42..50].copy_from_slice(&(64_u64 * 1024 * 1024 + 1).to_le_bytes());
    fixture.write("oversized.tdorg", oversized);
    assert!(app.failure(json!({"command":"organization_preview","owner":"101","source":"oversized.tdorg","passphrase":PASSPHRASE})).contains("SIZE_LIMIT"));
    fixture.write("truncated.tdorg", &original[..original.len() - 5]);
    let phrase = "public organization-v1 fixture passphrase";
    assert!(app.failure(json!({"command":"organization_preview","owner":"101","source":"truncated.tdorg","passphrase":phrase})).contains("AUTH"));
    let mut altered = original;
    altered[50] ^= 1;
    fixture.write("altered.tdorg", altered);
    assert!(app.failure(json!({"command":"organization_preview","owner":"101","source":"altered.tdorg","passphrase":phrase})).contains("AUTH"));
    assert_eq!(
        app.ok(json!({"command":"workspace","owner":"101"}))["collections"],
        json!([])
    );
}

#[test]
fn organization_undo_requires_a_fresh_preview_and_enforces_its_seven_day_retention() {
    let source = Fixture::new();
    let target = Fixture::new();
    backup_to(&source, &target);
    let mut app = Backend::start(&target.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    let preview = organization_preview(&mut app, "organization.tdorg");
    app.ok(apply_command(&preview, "organization.tdorg"));
    let undo = app.ok(
        json!({"command":"organization_undo_preview","owner":"101","digest":preview["digest"]}),
    );
    app.ok(json!({"command":"organization_fixture_mutate","owner":"101","kind":"tag","key":"9:99","value":"Later","add":true}));
    let graph = app.ok(json!({"command":"organization_fixture_dump","owner":"101"}));
    assert!(app.failure(json!({"command":"organization_undo","owner":"101","digest":preview["digest"],"revision":undo["revision"]})).contains("PREVIEW_CHANGED"));
    assert_eq!(
        app.ok(json!({"command":"organization_fixture_dump","owner":"101"})),
        graph
    );
    assert_eq!(
        app.ok(json!({"command":"organization_imports","owner":"101"}))
            .as_array()
            .unwrap()
            .len(),
        1
    );
    app.ok(json!({"command":"organization_fixture_expire_undo","owner":"101","digest":preview["digest"]}));
    app.stop();
    let mut app = Backend::start(&target.0);
    assert_eq!(
        app.ok(json!({"command":"organization_imports","owner":"101"})),
        json!([])
    );
    assert!(app
        .failure(
            json!({"command":"organization_undo_preview","owner":"101","digest":preview["digest"]})
        )
        .contains("UNDO_EXPIRED"));
    assert_eq!(
        app.ok(json!({"command":"organization_fixture_dump","owner":"101"})),
        graph
    );
    assert_eq!(
        target.read("organization.tdorg"),
        source.read("organization.tdorg")
    );
}

#[test]
fn organization_undo_rejects_a_same_owner_session_replacement() {
    let source = Fixture::new();
    let target = Fixture::new();
    backup_to(&source, &target);
    let mut app = Backend::start(&target.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    let preview = organization_preview(&mut app, "organization.tdorg");
    app.ok(apply_command(&preview, "organization.tdorg"));
    let undo = app.ok(
        json!({"command":"organization_undo_preview","owner":"101","digest":preview["digest"]}),
    );
    let graph = app.ok(json!({"command":"organization_fixture_dump","owner":"101"}));
    app.ok(json!({"command":"workspace_suspend"}));
    app.ok(json!({"command":"workspace_resume"}));
    app.ok(json!({"command":"seed_account","owner":101}));
    assert!(app.failure(json!({"command":"organization_undo","owner":"101","digest":preview["digest"],"revision":undo["revision"]})).contains("PREVIEW_CHANGED"));
    assert_eq!(
        app.ok(json!({"command":"organization_fixture_dump","owner":"101"})),
        graph
    );
    let fresh = app.ok(
        json!({"command":"organization_undo_preview","owner":"101","digest":preview["digest"]}),
    );
    app.ok(json!({"command":"organization_undo","owner":"101","digest":preview["digest"],"revision":fresh["revision"]}));
}

#[test]
fn organization_import_explicit_false_requires_a_choice_and_keeps_absent_scalars_sparse() {
    let vectors = Path::new(env!("CARGO_MANIFEST_DIR")).join("test-support/organization-v1");
    let mut manifest: Value =
        serde_json::from_slice(&std::fs::read(vectors.join("manifest.json")).unwrap()).unwrap();
    manifest["organization"]["files"][0]["favorite"] = json!(false);
    manifest["organization"]["files"][0]["pinned"] = json!(false);
    for explicit in [true, false] {
        let target = Fixture::new();
        target.write("false.json", serde_json::to_vec(&manifest).unwrap());
        let mut app = Backend::start(&target.0);
        app.ok(json!({"command":"seed_account","owner":101}));
        app.ok(json!({"command":"organization_fixture_encode","owner":"101","source":"false.json","destination":"false.tdorg","passphrase":PASSPHRASE}));
        if explicit {
            for kind in ["favorite", "pin"] {
                app.ok(json!({"command":"organization_fixture_mutate","owner":"101","kind":kind,"key":"7:42","value":true}));
            }
        }
        let preview = organization_preview(&mut app, "false.tdorg");
        assert_eq!(
            preview["conflicts"]
                .as_array()
                .unwrap()
                .contains(&json!("favorite:7:42")),
            explicit
        );
        assert_eq!(
            preview["conflicts"]
                .as_array()
                .unwrap()
                .contains(&json!("pin:7:42")),
            explicit
        );
        assert_eq!(
            preview["organization"]["collections"][0]["name"],
            "旅の写真"
        );
        app.ok(apply_command(&preview, "false.tdorg"));
        let flags =
            app.ok(json!({"command":"organization_fixture_flags","owner":"101","key":"7:42"}));
        assert_eq!(
            flags["favorite"],
            if explicit { json!(true) } else { Value::Null }
        );
        assert_eq!(
            flags["pin"],
            if explicit { json!(true) } else { Value::Null }
        );
        if explicit {
            app.ok(json!({"command":"organization_undo","owner":"101","digest":preview["digest"]}));
            let preview = organization_preview(&mut app, "false.tdorg");
            let mut command = apply_command(&preview, "false.tdorg");
            command["decisions"] = json!({"favorite:7:42":"backup","pin:7:42":"backup"});
            app.ok(command);
            let flags =
                app.ok(json!({"command":"organization_fixture_flags","owner":"101","key":"7:42"}));
            assert_eq!(flags, json!({"favorite":false,"pin":false}));
            app.ok(json!({"command":"organization_undo","owner":"101","digest":preview["digest"]}));
            let flags =
                app.ok(json!({"command":"organization_fixture_flags","owner":"101","key":"7:42"}));
            assert_eq!(flags, json!({"favorite":true,"pin":true}));
        }
    }
}

#[test]
fn organization_preview_revision_tracks_an_explicit_false_even_without_a_visible_graph_change() {
    let target = Fixture::new();
    let vectors = Path::new(env!("CARGO_MANIFEST_DIR")).join("test-support/organization-v1");
    target.write(
        "organization.tdorg",
        std::fs::read(vectors.join("organization-v1.tdorg")).unwrap(),
    );
    let mut app = Backend::start(&target.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    let phrase = "public organization-v1 fixture passphrase";
    let first=app.ok(json!({"command":"organization_preview","owner":"101","source":"organization.tdorg","passphrase":phrase}));
    app.ok(json!({"command":"organization_fixture_mutate","owner":"101","kind":"favorite","key":"7:42","value":false}));
    let second=app.ok(json!({"command":"organization_preview","owner":"101","source":"organization.tdorg","passphrase":phrase,"recordOffset":0,"conflictOffset":0}));
    assert_eq!(first["digest"], second["digest"]);
    assert_ne!(first["revision"], second["revision"]);
    assert!(app.failure(json!({"command":"organization_apply","owner":"101","source":"organization.tdorg","passphrase":phrase,"revision":first["revision"],"digest":first["digest"]})).contains("PREVIEW_CHANGED"));
    assert_eq!(
        app.ok(json!({"command":"organization_fixture_flags","owner":"101","key":"7:42"}))
            ["favorite"],
        false
    );
    assert_eq!(
        app.ok(json!({"command":"workspace","owner":"101"}))["collections"],
        json!([])
    );
}

#[test]
fn organization_authenticated_preview_pages_bound_records_conflicts_and_preserve_labels() {
    let source = Fixture::new();
    let target = Fixture::new();
    let mut app = Backend::start(&source.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    for index in 0..101 {
        app.ok(json!({"command":"save_collection","owner":"101","collection":{"id":format!("c{index:03}"),"name":format!("旅 {index:03}"),"color":"blue","icon":"plane"}}));
    }
    app.ok(json!({"command":"organization_export","owner":"101","destination":"organization.tdorg","passphrase":PASSPHRASE}));
    app.stop();
    target.write("organization.tdorg", source.read("organization.tdorg"));
    let mut app = Backend::start(&target.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    for index in 0..101 {
        app.ok(json!({"command":"save_collection","owner":"101","collection":{"id":format!("c{index:03}"),"name":format!("Local {index:03}"),"color":"green","icon":"folder"}}));
    }
    let mut revision = Value::Null;
    for (offset, length) in [(0, 50), (50, 50), (100, 1)] {
        let page=app.ok(json!({"command":"organization_preview","owner":"101","source":"organization.tdorg","passphrase":PASSPHRASE,"recordOffset":offset,"conflictOffset":offset}));
        assert_eq!(page["totalRecords"], 101);
        assert_eq!(page["totalConflicts"], 101);
        assert_eq!(
            page["organization"]["collections"]
                .as_array()
                .unwrap()
                .len(),
            length
        );
        assert_eq!(page["conflicts"].as_array().unwrap().len(), length);
        assert_eq!(
            page["organization"]["collections"][0]["name"],
            format!("旅 {offset:03}")
        );
        assert_eq!(
            page["conflictLabels"][format!("collection:c{offset:03}")]["local"],
            format!("Local {offset:03}")
        );
        assert!(serde_json::to_vec(&page).unwrap().len() <= 8 * 1024 * 1024);
        if revision.is_null() {
            revision = page["revision"].clone()
        } else {
            assert_eq!(revision, page["revision"])
        }
    }
    assert!(app.failure(json!({"command":"organization_preview","owner":"101","source":"organization.tdorg","passphrase":PASSPHRASE,"recordOffset":102})).contains("INVALID_PAGE"));
}

#[test]
fn organization_preview_caps_reference_label_expansion_before_crossing_native_ipc() {
    let target = Fixture::new();
    let vectors = Path::new(env!("CARGO_MANIFEST_DIR")).join("test-support/organization-v1");
    let mut manifest: Value =
        serde_json::from_slice(&std::fs::read(vectors.join("manifest.json")).unwrap()).unwrap();
    let label = format!("X{}", "\u{0001}".repeat(119));
    manifest["organization"] = json!({
        "collections":(0..20000).map(|index|json!({"id":format!("c{index:05}"),"name":label,"color":"blue","icon":"folder","coverKey":null})).collect::<Vec<_>>(),
        "searches":[],
        "files":(0..50).map(|index|json!({"key":format!("7:{}",index+1),"favorite":false,"pinned":false,"tags":[],"collections":(index*400..(index+1)*400).map(|id|format!("c{id:05}")).collect::<Vec<_>>()})).collect::<Vec<_>>()
    });
    target.write("large.json", serde_json::to_vec(&manifest).unwrap());
    let mut app = Backend::start(&target.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    app.ok(json!({"command":"organization_fixture_encode","owner":"101","source":"large.json","destination":"large.tdorg","passphrase":PASSPHRASE}));
    let first=app.ok(json!({"command":"organization_preview","owner":"101","source":"large.tdorg","passphrase":PASSPHRASE,"recordOffset":20000}));
    assert_eq!(first["totalRecords"], 20050);
    let length = first["organization"]["files"].as_array().unwrap().len();
    assert!(
        length > 0 && length < 50,
        "The reference labels must force an adaptive page"
    );
    assert!(serde_json::to_vec(&first).unwrap().len() <= 8 * 1024 * 1024);
    let next = first["nextRecordOffset"].as_u64().unwrap();
    assert_eq!(next, 20000 + length as u64);
    let second=app.ok(json!({"command":"organization_preview","owner":"101","source":"large.tdorg","passphrase":PASSPHRASE,"recordOffset":next}));
    assert_eq!(first["revision"], second["revision"]);
    let mut keys = (1..=50)
        .map(|index| format!("7:{index}"))
        .collect::<Vec<_>>();
    keys.sort();
    assert_eq!(second["organization"]["files"][0]["key"], keys[length]);
    assert!(serde_json::to_vec(&second).unwrap().len() <= 8 * 1024 * 1024);
}
