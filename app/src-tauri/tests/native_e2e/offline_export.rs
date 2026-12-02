use super::*;
use sha2::{Digest, Sha256};

#[cfg(target_os = "macos")]
#[test]
fn export_respects_the_reserve_on_the_selected_mounted_volume() {
    struct MountedImage(PathBuf);
    impl Drop for MountedImage {
        fn drop(&mut self) {
            for attempt in 1..=3 {
                let result = Command::new("/usr/bin/hdiutil")
                    .arg("detach")
                    .arg(&self.0)
                    .status();
                if result.is_ok_and(|status| status.success()) {
                    return;
                }
                if attempt < 3 {
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
            if std::thread::panicking() {
                eprintln!("Could not detach the test volume at {}", self.0.display());
            } else {
                panic!("Could not detach the test volume at {}", self.0.display());
            }
        }
    }

    let outer = Fixture::new();
    let image = outer.path("volume.sparseimage");
    let mount = outer.path("exports");
    let profile = outer.path("profile");
    std::fs::create_dir(&profile).unwrap();
    std::fs::create_dir(&mount).unwrap();
    std::fs::write(
        profile.join(".native-e2e-fixture"),
        "telegram-drive-synthetic-e2e\n",
    )
    .unwrap();
    std::fs::write(profile.join("input-1.bin"), b"local source").unwrap();

    // The entire image is smaller than the application's 128 MiB reserve.
    let create = Command::new("/usr/bin/hdiutil")
        .args([
            "create",
            "-size",
            "96m",
            "-type",
            "SPARSE",
            "-fs",
            "Journaled HFS+",
            "-volname",
            "ExportFixture",
        ])
        .arg(&image)
        .output()
        .unwrap();
    assert!(
        create.status.success(),
        "{}",
        String::from_utf8_lossy(&create.stderr)
    );
    let attach = Command::new("/usr/bin/hdiutil")
        .args(["attach", "-nobrowse", "-mountpoint"])
        .arg(&mount)
        .arg(&image)
        .output()
        .unwrap();
    assert!(
        attach.status.success(),
        "{}",
        String::from_utf8_lossy(&attach.stderr)
    );
    let volume = MountedImage(mount.clone());
    std::fs::write(mount.join("note.txt"), b"keep this note").unwrap();
    let mut app = Backend::start(&profile);
    app.ok(json!({"command": "seed_account", "owner": 101}));
    let response = app.request(
        json!({"command": "offline_export_selection", "files": [{"id": 1, "name": "one.txt"}]}),
    );
    drop(app);
    let saved_note = std::fs::read(mount.join("note.txt")).unwrap();
    let published = std::fs::read_dir(&mount)
        .unwrap()
        .map(Result::unwrap)
        .any(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("Telegram Drive Export ")
        });
    drop(volume);
    assert_eq!(response["ok"], false, "{response}");
    assert_eq!(response["error"], "INSUFFICIENT_SPACE", "{response}");
    assert_eq!(saved_note, b"keep this note");
    assert!(!published);
}

#[test]
fn retry_after_export_process_death_removes_only_its_own_unpublished_bytes() {
    let outer = Fixture::new();
    let root = outer.path("profile");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(
        root.join(".native-e2e-fixture"),
        "telegram-drive-synthetic-e2e\n",
    )
    .unwrap();
    std::fs::write(root.join("input-1.bin"), b"first document").unwrap();
    std::fs::write(root.join("input-2.bin"), b"second document").unwrap();
    let mut app = Backend::start(&root);
    app.ok(json!({"command":"seed_account","owner":101}));
    let request = json!({"command":"offline_export_selection","files":[{"id":1,"name":"report.txt"},{"id":2,"name":"second.txt"}]});
    let mut interrupted = request.clone();
    interrupted["pauseAfterItem"] = json!(2);
    writeln!(app.input, "{interrupted}").unwrap();
    app.input.flush().unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while !root.join("export-paused").exists() {
        assert!(
            Instant::now() < deadline,
            "export did not stage the fixture"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    app.child.kill().unwrap();
    app.child.wait().unwrap();
    drop(app);
    let external = outer.path("exports");
    let staging = std::fs::read_dir(&external)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert!(staging.join("00001-report.txt").is_file());
    let replaced = staging.join("00002-second.txt");
    std::fs::rename(&replaced, external.join("user-kept-second.txt")).unwrap();
    std::fs::write(&replaced, b"replacement chosen by the user").unwrap();
    std::fs::write(staging.join("user-note.txt"), b"keep this").unwrap();
    let unrelated = external.join(".unrelated.exporting");
    std::fs::create_dir(&unrelated).unwrap();
    std::fs::write(unrelated.join("00001-report.txt"), b"unrelated").unwrap();
    let mut retry = Backend::start(&root);
    retry.ok(json!({"command":"seed_account","owner":202}));
    let mut other = request.clone();
    other["owner"] = json!("202");
    retry.ok(other);
    assert!(
        staging.join("00001-report.txt").is_file(),
        "different account cleaned the first owner's stage"
    );
    retry.ok(json!({"command":"seed_account","owner":101}));
    let published = retry.ok(request);
    assert!(Path::new(published["path"].as_str().unwrap()).is_file());
    assert!(
        !staging.join("00001-report.txt").exists(),
        "interrupted export left document bytes after retry"
    );
    assert_eq!(
        std::fs::read(staging.join("user-note.txt")).unwrap(),
        b"keep this"
    );
    assert_eq!(
        std::fs::read(&replaced).unwrap(),
        b"replacement chosen by the user"
    );
    assert_eq!(
        std::fs::read(unrelated.join("00001-report.txt")).unwrap(),
        b"unrelated"
    );
}

#[test]
fn offline_export_reader_works_before_login_and_identifies_changed_missing_and_skipped_files() {
    let f = Fixture::new();
    let content = b"known original bytes";
    f.write("001-file.txt", content);
    let hash = format!("{:x}", Sha256::digest(content));
    let manifest = json!({"version":1,"files":[
        {"status":"saved","file":"001-file.txt","bytes":content.len(),"sha256":hash},
        {"status":"saved","file":"002-missing.txt","bytes":content.len(),"sha256":hash},
        {"status":"skipped","item":3}]});
    f.write("manifest.json", serde_json::to_vec(&manifest).unwrap());
    let mut app = Backend::start(&f.0);
    let verify = json!({"command":"offline_verify_manifest","source":"manifest.json"});
    let result = app.ok(verify.clone());
    assert_eq!(result[0]["status"], "verified");
    let open =
        json!({"command":"offline_open_item","source":"manifest.json","file":"001-file.txt"});
    assert_eq!(
        app.ok(open.clone()),
        json!({"kind":"text","value":"known original bytes"})
    );
    assert_eq!(result[1]["status"], "missing");
    assert_eq!(result[2]["status"], "skipped");
    f.write("001-file.txt", vec![0u8; content.len()]);
    assert_eq!(app.ok(verify.clone())[0]["status"], "changed");
    assert!(app.failure(open).contains("FILE_CHANGED"));
    f.write("001-file.txt", b"resized");
    assert_eq!(app.ok(verify.clone())[0]["status"], "changed");
    let mut invalid = manifest;
    invalid["files"][0]["file"] = json!("../001-file.txt");
    f.write("manifest.json", serde_json::to_vec(&invalid).unwrap());
    assert!(app.failure(verify).contains("INVALID_MANIFEST"));
}

#[test]
fn offline_export_recovers_legacy_ciphertext_without_installing_a_vault_or_overwriting_a_file() {
    let f = Fixture::new();
    let mut app = Backend::start(&f.0);
    let vectors = Path::new(env!("CARGO_MANIFEST_DIR")).join("test-support/crypto-vectors");
    let envelope = std::fs::read(vectors.join("v3.9.8-envelope.tdenc")).unwrap();
    f.write("copy.tdenc", &envelope);
    f.write(
        "recovery.bin",
        std::fs::read(vectors.join("v3.9.8-recovery.bin")).unwrap(),
    );
    let recover = json!({"command":"offline_recover_file","source":"copy.tdenc","destination":"restored.bin","bundle":"recovery.bin","passphrase":"public v3.9.8 recovery fixture passphrase"});
    let expected: Vec<u8> = (0..1_048_593).map(|i| (i % 251) as u8).collect();
    app.ok(recover.clone());
    assert_eq!(std::fs::read(f.0.join("restored.bin")).unwrap(), expected);
    assert!(app.failure(recover.clone()).contains("DESTINATION_EXISTS"));
    let mut damaged = envelope;
    damaged.pop();
    f.write("copy.tdenc", &damaged);
    let mut corrupt = recover;
    corrupt["destination"] = json!("failed.bin");
    app.failure(corrupt);
    assert!(!f.0.join("failed.bin").exists());
    assert!(std::fs::read_dir(&f.0)
        .unwrap()
        .flatten()
        .all(|e| !e.file_name().to_string_lossy().ends_with(".tdpart")));
}

#[test]
fn offline_download_after_process_restart_reuses_only_the_verified_original_prefix() {
    const MIB: usize = 1024 * 1024;
    let data = (0..5 * MIB + 19)
        .map(|i| (i % 251) as u8)
        .collect::<Vec<_>>();
    for change in ["unchanged", "tampered", "new_media", "new_owner"] {
        let f = Fixture::new();
        f.write("telegram.bin", &data);
        let mut app = Backend::start(&f.0);
        app.ok(json!({"command":"seed_account","owner":101}));
        let mut req = json!({"command":"offline_resume_source","source":"telegram.bin","target":"owned.out","owner":"101","identity":"document:314","stopAfter":2*MIB+128*1024});
        assert_eq!(app.ok(req.clone())["start"], 0);
        assert!(!f.0.join("owned.out").exists());
        drop(app);
        if change == "tampered" {
            let p = f.0.join(".owned.out.tdresume");
            let mut file = std::fs::OpenOptions::new().write(true).open(p).unwrap();
            file.write_all(b"changed prefix").unwrap();
            file.sync_all().unwrap();
        }
        let mut app = Backend::start(&f.0);
        if change == "new_media" {
            req["identity"] = json!("document:999");
        }
        if change == "new_owner" {
            app.ok(json!({"command":"seed_account","owner":202}));
            req["owner"] = json!("202");
        }
        req.as_object_mut().unwrap().remove("stopAfter");
        let result = app.ok(req);
        let start = if change == "unchanged" { 2 * MIB } else { 0 };
        assert_eq!(result["start"], start);
        assert_eq!(result["bytesRead"], data.len() - start);
        assert_eq!(std::fs::read(f.0.join("owned.out")).unwrap(), data);
        assert!(!f.0.join(".owned.out.tdresume").exists());
    }
}

#[test]
fn selected_file_export_reopens_on_clean_offline_profile_with_original_ciphertext_and_partial_results(
) {
    let outer = Fixture::new();
    let root = outer.path("profile");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(
        root.join(".native-e2e-fixture"),
        "telegram-drive-synthetic-e2e\n",
    )
    .unwrap();
    let vectors = Path::new(env!("CARGO_MANIFEST_DIR")).join("test-support/crypto-vectors");
    let cipher = std::fs::read(vectors.join("v3.9.8-envelope.tdenc")).unwrap();
    for (id, data) in [
        (1, b"first".as_slice()),
        (2, b"second"),
        (3, b""),
        (4, cipher.as_slice()),
        (6, b"corruption"),
        (7, b"changed file"),
    ] {
        std::fs::write(root.join(format!("input-{id}.bin")), data).unwrap();
    }
    let mut app = Backend::start(&root);
    app.ok(json!({"command":"seed_account","owner":101}));
    let exported = app.ok(
        json!({"command":"offline_export_selection","corrupt":6,"changed":7,"files":[
        {"id":1,"name":"旅行.txt"},{"id":2,"name":"旅行.txt"},{"id":3,"name":"empty.txt"},
        {"id":4,"name":"private-drawing.jpg","protected":true},{"id":5,"name":"missing"},
        {"id":6,"name":"bad-copy.txt"},{"id":7,"name":"changed.txt"}]}),
    );
    let first = PathBuf::from(exported["path"].as_str().unwrap());
    let manifest = std::fs::read_to_string(&first).unwrap();
    assert!(!manifest.contains("private-drawing"));
    assert_eq!(
        std::fs::read_dir(first.parent().unwrap()).unwrap().count(),
        5
    );
    app.stop();
    let clean = Fixture::new();
    for entry in std::fs::read_dir(first.parent().unwrap())
        .unwrap()
        .flatten()
    {
        std::fs::copy(entry.path(), clean.0.join(entry.file_name())).unwrap();
    }
    let mut local = Backend::start(&clean.0);
    let query = json!({"command":"offline_verify_manifest","source":"telegram-drive-export.json"});
    let rows = local.ok(query.clone());
    assert_eq!(rows.as_array().unwrap().len(), 7);
    for i in 0..4 {
        assert_eq!(rows[i]["status"], "verified");
    }
    for (i, reason) in ["missing", "unverified", "changed"].iter().enumerate() {
        assert_eq!(rows[4 + i]["status"], "skipped");
        assert_eq!(rows[4 + i]["reason"], *reason);
    }
    assert_eq!(
        std::fs::read(clean.path("00001-旅行.txt")).unwrap(),
        b"first"
    );
    assert_eq!(
        std::fs::read(clean.path("00002-旅行.txt")).unwrap(),
        b"second"
    );
    assert_eq!(std::fs::read(clean.path("00004.tdenc")).unwrap(), cipher);
    use base64::Engine;
    let bundle = std::fs::read(vectors.join("v3.9.8-recovery.bin")).unwrap();
    clean.write(
        "saved-recovery.txt",
        base64::engine::general_purpose::STANDARD.encode(bundle),
    );
    local.ok(
        json!({"command":"offline_recover_file","source":"00004.tdenc","destination":"verified.bin",
        "bundle":"saved-recovery.txt","passphrase":"public v3.9.8 recovery fixture passphrase"}),
    );
    let expected: Vec<u8> = (0..1_048_593).map(|n| (n % 251) as u8).collect();
    assert_eq!(std::fs::read(clean.path("verified.bin")).unwrap(), expected);
    std::fs::remove_file(clean.path("00001-旅行.txt")).unwrap();
    assert_eq!(local.ok(query)[0]["status"], "missing");
}

#[test]
fn cancellation_and_exhausted_export_destination_preserve_the_last_verified_directory() {
    let outer = Fixture::new();
    let root = outer.path("profile");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(
        root.join(".native-e2e-fixture"),
        "telegram-drive-synthetic-e2e\n",
    )
    .unwrap();
    for id in [1, 2] {
        std::fs::write(root.join(format!("input-{id}.bin")), b"intact").unwrap();
    }
    let mut app = Backend::start(&root);
    app.ok(json!({"command":"seed_account","owner":101}));
    let selection = json!({"command":"offline_export_selection","files":[{"id":1,"name":"a.txt"},{"id":2,"name":"b.txt"}]});
    let published = app.ok(selection.clone());
    let path = Path::new(published["path"].as_str().unwrap());
    let original = std::fs::read(path).unwrap();
    for (fault, expected) in [
        ("cancelAfterItem", "CANCELLED"),
        ("fullAfterItem", "STORAGE_UNAVAILABLE"),
    ] {
        let mut request = selection.clone();
        request[fault] = json!(2);
        assert!(app.failure(request).contains(expected));
        assert_eq!(std::fs::read_dir(outer.path("exports")).unwrap().count(), 1);
        assert_eq!(std::fs::read(path).unwrap(), original);
        assert_eq!(
            std::fs::read(path.parent().unwrap().join("00001-a.txt")).unwrap(),
            b"intact"
        );
    }
}

#[test]
fn ready_pack_export_reports_missing_changed_and_unverified_without_rebasing_cache_integrity() {
    let outer = Fixture::new();
    let root = outer.path("profile");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(
        root.join(".native-e2e-fixture"),
        "telegram-drive-synthetic-e2e\n",
    )
    .unwrap();
    let mut app = Backend::start(&root);
    app.ok(json!({"command":"seed_account","owner":101}));
    let result = app.ok(json!({"command":"offline_export_pack_fixture","states":["ready","deleted","resized","unsupported","tampered","incompatible","registered","legacy_tampered"]}));
    let rows = result["verification"].as_array().unwrap();
    assert_eq!(rows[0]["status"], "verified");
    for (index, reason) in [
        (1, "missing"),
        (2, "changed"),
        (3, "unverified"),
        (4, "changed"),
        (5, "unverified"),
        (7, "changed"),
    ] {
        assert_eq!(rows[index]["status"], "skipped", "{result}");
        assert_eq!(rows[index]["reason"], reason, "{result}");
    }
    assert_eq!(rows[6]["status"], "verified");
    assert_eq!(
        result["provenanceBefore"], result["provenanceAfter"],
        "export rewrote prior provenance"
    );
    let published = Path::new(result["path"].as_str().unwrap())
        .parent()
        .unwrap();
    assert_eq!(
        std::fs::read(published.join("00001-document-1.txt")).unwrap(),
        b"original"
    );
    assert_eq!(
        std::fs::read_dir(published).unwrap().count(),
        3,
        "partial or skipped bytes were published"
    );
    let error = app.request(
        json!({"command":"offline_export_pack_fixture","states":["ready"],"cancelled":true}),
    );
    assert!(error.to_string().contains("CANCELLED"), "{error}");
}

#[test]
fn ready_pack_soft_failure_preserves_a_replacement_made_during_partial_cleanup() {
    let outer = Fixture::new();
    let root = outer.path("profile");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(
        root.join(".native-e2e-fixture"),
        "telegram-drive-synthetic-e2e\n",
    )
    .unwrap();
    let mut app = Backend::start(&root);
    app.ok(json!({"command":"seed_account","owner":101}));
    std::fs::write(root.join("pause-before-export-discard"), b"pause").unwrap();
    let request = json!({"command":"offline_export_pack_fixture","states":["legacy_tampered"]});
    writeln!(app.input, "{request}").unwrap();
    app.input.flush().unwrap();
    let marker = root.join("export-discard-paused");
    let deadline = Instant::now() + Duration::from_secs(60);
    let partial = loop {
        if let Ok(value) = std::fs::read_to_string(&marker) {
            if !value.is_empty() {
                break value;
            }
        }
        assert!(Instant::now() < deadline, "copy did not enter cleanup");
        std::thread::sleep(Duration::from_millis(10));
    };
    std::fs::rename(&partial, outer.path("user-kept-original.txt")).unwrap();
    std::fs::write(&partial, b"user replacement").unwrap();
    std::fs::remove_file(root.join("pause-before-export-discard")).unwrap();
    let reply = app.replies.recv_timeout(Duration::from_secs(60)).unwrap();
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(
        reply["error"]
            .as_str()
            .unwrap()
            .contains("EXPORT_OUTPUT_CHANGED"),
        "{reply}"
    );
    assert_eq!(std::fs::read(&partial).unwrap(), b"user replacement");
    assert_eq!(
        std::fs::read(outer.path("user-kept-original.txt")).unwrap(),
        b"modified"
    );
    assert!(!Path::new(&partial)
        .parent()
        .unwrap()
        .join("telegram-drive-export.json")
        .exists());
}

#[test]
fn ready_pack_destination_io_error_aborts_without_a_manifest() {
    let outer = Fixture::new();
    let root = outer.path("profile");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(
        root.join(".native-e2e-fixture"),
        "telegram-drive-synthetic-e2e\n",
    )
    .unwrap();
    let mut app = Backend::start(&root);
    app.ok(json!({"command":"seed_account","owner":101}));
    let error = app.failure(json!({"command":"offline_export_pack_fixture","states":["ready"],"blockedDestination":true}));
    assert!(
        error.contains("LOCAL_IO") || error == "INSUFFICIENT_SPACE",
        "{error}"
    );
    assert_eq!(
        std::fs::read(outer.path("exports")).unwrap(),
        b"user destination file"
    );
}

#[test]
fn ready_pack_restart_cleans_a_durably_journaled_quarantine_after_process_death() {
    let outer = Fixture::new();
    let root = outer.path("profile");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(
        root.join(".native-e2e-fixture"),
        "telegram-drive-synthetic-e2e\n",
    )
    .unwrap();
    let mut app = Backend::start(&root);
    app.ok(json!({"command":"seed_account","owner":101}));
    std::fs::write(root.join("pause-after-export-quarantine"), b"pause").unwrap();
    let request = json!({"command":"offline_export_pack_fixture","states":["legacy_tampered"]});
    writeln!(app.input, "{request}").unwrap();
    app.input.flush().unwrap();
    let marker = root.join("export-quarantine-paused");
    let deadline = Instant::now() + Duration::from_secs(60);
    let quarantined = loop {
        if let Ok(value) = std::fs::read_to_string(&marker) {
            if !value.is_empty() {
                break PathBuf::from(value);
            }
        }
        assert!(Instant::now() < deadline, "copy did not enter quarantine");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(std::fs::read(&quarantined).unwrap(), b"modified");
    let stage = quarantined.parent().unwrap().to_path_buf();
    app.child.kill().unwrap();
    app.child.wait().unwrap();
    drop(app);
    let mut restarted = Backend::start(&root);
    restarted.ok(json!({"command":"seed_account","owner":101}));
    let result = restarted.ok(json!({"command":"offline_export_pack_fixture","states":["ready"]}));
    assert_eq!(result["verification"][0]["status"], "verified");
    assert!(
        !quarantined.exists(),
        "owned abandoned bytes were left behind"
    );
    assert!(!stage.exists(), "owned unpublished stage survived recovery");
}

fn marker_quarantine_process_death(published: bool) {
    let outer = Fixture::new();
    let root = outer.path("profile");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(
        root.join(".native-e2e-fixture"),
        "telegram-drive-synthetic-e2e\n",
    )
    .unwrap();
    std::fs::write(root.join("input-1.bin"), b"original").unwrap();
    let mut app = Backend::start(&root);
    app.ok(json!({"command":"seed_account","owner":101}));
    std::fs::write(root.join("pause-after-marker-quarantine"), b"pause").unwrap();
    let request = if published {
        json!({"command":"offline_export_pack_fixture","states":["ready"]})
    } else {
        json!({"command":"offline_export_selection","files":[{"id":1,"name":"document-1.txt"}],"fullAfterItem":1})
    };
    writeln!(app.input, "{request}").unwrap();
    app.input.flush().unwrap();
    let marker = root.join("export-quarantine-paused");
    let deadline = Instant::now() + Duration::from_secs(60);
    let quarantine = loop {
        if let Ok(value) = std::fs::read_to_string(&marker) {
            if !value.is_empty() {
                break PathBuf::from(value);
            }
        }
        assert!(Instant::now() < deadline, "marker was not quarantined");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(std::fs::metadata(&quarantine).unwrap().len(), 16);
    let folder = quarantine.parent().unwrap().to_path_buf();
    let manifest = folder.join("telegram-drive-export.json");
    let saved = folder.join("00001-document-1.txt");
    let before = if published {
        assert!(manifest.is_file());
        Some((
            std::fs::read(&manifest).unwrap(),
            std::fs::read(&saved).unwrap(),
        ))
    } else {
        assert!(!manifest.exists());
        None
    };
    app.child.kill().unwrap();
    app.child.wait().unwrap();
    drop(app);
    std::fs::remove_file(root.join("pause-after-marker-quarantine")).unwrap();
    let shadow_stage = if published {
        let id = folder
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .strip_prefix("Telegram Drive Export ")
            .unwrap();
        let shadow = outer.path(&format!("exports/.{id}.exporting"));
        std::fs::create_dir(&shadow).unwrap();
        std::fs::write(
            shadow.join(quarantine.file_name().unwrap()),
            std::fs::read(&quarantine).unwrap(),
        )
        .unwrap();
        std::fs::write(
            shadow.join("user-note.txt"),
            b"unrelated replacement directory",
        )
        .unwrap();
        Some(shadow)
    } else {
        None
    };
    let original_marker = outer.path("original-marker.bin");
    let foreign_marker = outer.path("user-marker-copy.bin");
    let marker_bytes = std::fs::read(&quarantine).unwrap();
    if published {
        // A copy of the correct nonce at the journaled name has a different inode.
        std::fs::rename(&quarantine, &original_marker).unwrap();
        std::fs::write(&quarantine, &marker_bytes).unwrap();
    }
    let mut restarted = Backend::start(&root);
    restarted.ok(json!({"command":"seed_account","owner":101}));
    if published {
        let error =
            restarted.failure(json!({"command":"offline_export_pack_fixture","states":["ready"]}));
        assert!(error.contains("EXPORT_CLEANUP_INCOMPLETE"), "{error}");
        assert_eq!(std::fs::read(&quarantine).unwrap(), marker_bytes);
        assert_eq!(
            std::fs::read_dir(root.join("file-export-receipts"))
                .unwrap()
                .flatten()
                .filter(|entry| entry.path().extension().is_some_and(|e| e == "jsonl"))
                .count(),
            1,
            "blocked owned cleanup discarded its receipt"
        );
        std::fs::rename(&quarantine, &foreign_marker).unwrap();
        std::fs::rename(&original_marker, &quarantine).unwrap();
    }
    restarted.ok(json!({"command":"offline_export_pack_fixture","states":["ready"]}));
    if published {
        assert_eq!(std::fs::read(&foreign_marker).unwrap(), marker_bytes);
        let shadow = shadow_stage.unwrap();
        assert_eq!(
            std::fs::read(shadow.join(quarantine.file_name().unwrap())).unwrap(),
            marker_bytes
        );
        assert_eq!(
            std::fs::read(shadow.join("user-note.txt")).unwrap(),
            b"unrelated replacement directory"
        );
    }
    assert!(
        !quarantine.exists(),
        "quarantined marker survived recovery: {}",
        quarantine.display()
    );
    if let Some((expected_manifest, expected_bytes)) = before {
        assert_eq!(std::fs::read(&manifest).unwrap(), expected_manifest);
        assert_eq!(std::fs::read(&saved).unwrap(), expected_bytes);
        let value: Value = serde_json::from_slice(&std::fs::read(&manifest).unwrap()).unwrap();
        assert_eq!(
            value["files"][0]["sha256"],
            format!("{:x}", Sha256::digest(&expected_bytes))
        );
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 2);
    } else {
        assert!(
            !folder.exists(),
            "unpublished marker stage survived recovery"
        );
    }
}

#[test]
fn marker_quarantine_process_death_rolls_back_unpublished_output() {
    marker_quarantine_process_death(false);
}

#[test]
fn marker_quarantine_process_death_preserves_published_output_and_digests() {
    marker_quarantine_process_death(true);
}
