//! Process-death and storage-boundary journeys for the export receipt protocol.
use super::*;
use sha2::{Digest, Sha256};

fn profile() -> (Fixture, PathBuf, Backend) {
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
    (outer, root, app)
}
fn request(published: bool) -> Value {
    if published {
        json!({"command":"offline_export_pack_fixture","states":["ready"]})
    } else {
        json!({"command":"offline_export_selection","files":[{"id":1,"name":"document-1.txt"}],"fullAfterItem":1})
    }
}
fn wait_path(root: &Path, marker: &str) -> PathBuf {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let Ok(value) = std::fs::read_to_string(root.join(marker)) {
            if !value.is_empty() {
                return PathBuf::from(value);
            }
        }
        assert!(Instant::now() < deadline, "no acknowledgement: {marker}");
        std::thread::sleep(Duration::from_millis(10));
    }
}
fn pause(app: &mut Backend, root: &Path, flag: &str, marker: &str, command: Value) -> PathBuf {
    std::fs::write(root.join(flag), b"pause").unwrap();
    writeln!(app.input, "{command}").unwrap();
    app.input.flush().unwrap();
    let path = wait_path(root, marker);
    app.child.kill().unwrap();
    app.child.wait().unwrap();
    std::fs::remove_file(root.join(flag)).unwrap();
    path
}
fn header(receipt: &Path) -> Value {
    let bytes = std::fs::read(receipt).unwrap();
    serde_json::from_slice(bytes.split(|b| *b == b'\n').next().unwrap()).unwrap()
}
fn restart(root: &Path) -> Backend {
    let mut app = Backend::start(root);
    app.ok(json!({"command":"seed_account","owner":101}));
    app
}
fn good_export(app: &mut Backend) -> PathBuf {
    PathBuf::from(app.ok(request(true))["path"].as_str().unwrap())
}
fn verify(manifest: &Path) {
    let value: Value = serde_json::from_slice(&std::fs::read(manifest).unwrap()).unwrap();
    for row in value["files"].as_array().unwrap() {
        if row["status"] == "saved" {
            let bytes = std::fs::read(
                manifest
                    .parent()
                    .unwrap()
                    .join(row["file"].as_str().unwrap()),
            )
            .unwrap();
            assert_eq!(row["sha256"], format!("{:x}", Sha256::digest(&bytes)));
        }
    }
}
fn cases<T: Copy + std::fmt::Debug>(values: &[T], run: impl Fn(T) + std::panic::RefUnwindSafe) {
    let mut failures = Vec::new();
    for &case in values {
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(case))).is_err() {
            failures.push(format!("{case:?}"));
        }
    }
    assert!(failures.is_empty(), "failed cases: {failures:?}");
}

#[test]
fn journal_terminal_marker_unlink_recovers_twice_and_preserves_published_digests() {
    cases(
        &[
            "rollback",
            "published",
            "legacy_published",
            "legacy_rollback",
        ],
        |case| {
            let published = case == "published" || case == "legacy_published";
            let (outer, root, mut app) = profile();
            let receipt = pause(
                &mut app,
                &root,
                "pause-before-export-receipt-unlink",
                "export-receipt-unlink-paused",
                request(published),
            );
            let metadata = header(&receipt);
            if case.starts_with("legacy_") {
                let mut wire = Vec::new();
                for line in std::fs::read(&receipt)
                    .unwrap()
                    .split(|b| *b == b'\n')
                    .filter(|line| !line.is_empty())
                {
                    let mut row: Value = serde_json::from_slice(line).unwrap();
                    row.as_object_mut().unwrap().remove("terminal");
                    row.as_object_mut().unwrap().remove("directory_id");
                    wire.extend(serde_json::to_vec(&row).unwrap());
                    wire.push(b'\n');
                }
                std::fs::write(&receipt, wire).unwrap();
            }
            let folder = outer.path(&format!(
                "exports/Telegram Drive Export {}",
                metadata["id"].as_str().unwrap()
            ));
            let old_manifest = folder.join("telegram-drive-export.json");
            let old = if published {
                verify(&old_manifest);
                Some(std::fs::read(&old_manifest).unwrap())
            } else {
                None
            };
            drop(app);
            for _ in 0..2 {
                let mut fresh = restart(&root);
                verify(&good_export(&mut fresh));
            }
            assert!(!receipt.exists(), "receipt did not complete");
            if let Some(old) = old {
                assert_eq!(std::fs::read(&old_manifest).unwrap(), old);
                verify(&old_manifest);
            } else {
                let stage = outer.path(&format!(
                    "exports/.{}.exporting",
                    metadata["id"].as_str().unwrap()
                ));
                if stage.exists() {
                    assert_eq!(std::fs::read_dir(stage).unwrap().count(), 0);
                }
            }
        },
    );
}

#[test]
fn journal_incomplete_preparation_and_failed_space_preserve_foreign_paths_and_retry() {
    cases(
        &["header", "partial-header", "intent", "empty", "space"],
        |case| {
            let (outer, root, mut app) = profile();
            let metadata = if case == "space" {
                std::fs::write(root.join("fail-export-space-admission"), b"full").unwrap();
                assert!(app.failure(request(true)).contains("INSUFFICIENT_SPACE"));
                std::fs::remove_file(root.join("fail-export-space-admission")).unwrap();
                json!({"id":std::fs::read_to_string(root.join("export-space-receipt-id")).unwrap()})
            } else {
                let (flag, marker) = match case {
                    "header" | "partial-header" => ("pause-export-header", "export-header-paused"),
                    "intent" => ("pause-export-marker-intent", "export-marker-intent-paused"),
                    _ => ("pause-export-empty-marker", "export-empty-marker-paused"),
                };
                let receipt = pause(&mut app, &root, flag, marker, request(true));
                let metadata = header(&receipt);
                if case == "partial-header" {
                    let bytes = std::fs::read(&receipt).unwrap();
                    std::fs::write(&receipt, &bytes[..10]).unwrap();
                }
                metadata
            };
            let stage = outer.path(&format!(
                "exports/.{}.exporting",
                metadata["id"].as_str().unwrap()
            ));
            let foreign = outer.path(&format!(
                "exports/Telegram Drive Export {}",
                metadata["id"].as_str().unwrap()
            ));
            std::fs::create_dir_all(&stage).unwrap();
            std::fs::create_dir_all(&foreign).unwrap();
            std::fs::write(stage.join("user-note.txt"), b"keep stage").unwrap();
            std::fs::write(foreign.join("user-note.txt"), b"keep final").unwrap();
            std::fs::write(foreign.join(".telegram-drive-exporting"), b"foreign marker").unwrap();
            drop(app);
            for _ in 0..2 {
                let mut fresh = restart(&root);
                verify(&good_export(&mut fresh));
            }
            assert_eq!(
                std::fs::read(stage.join("user-note.txt")).unwrap(),
                b"keep stage"
            );
            assert_eq!(
                std::fs::read(foreign.join("user-note.txt")).unwrap(),
                b"keep final"
            );
            assert_eq!(
                std::fs::read(foreign.join(".telegram-drive-exporting")).unwrap(),
                b"foreign marker"
            );
        },
    );
}

#[test]
fn journal_legacy_torn_tail_further_recovery_and_receipt_io_failure_retry() {
    cases(&["rollback", "published", "malformed"], |case| {
        let (_outer, root, mut app) = profile();
        if case == "malformed" {
            let receipt = pause(
                &mut app,
                &root,
                "pause-export-header",
                "export-header-paused",
                request(true),
            );
            let original = std::fs::read(&receipt).unwrap();
            std::fs::OpenOptions::new()
                .append(true)
                .open(&receipt)
                .unwrap()
                .write_all(b"not-json\n")
                .unwrap();
            let malformed = std::fs::read(&receipt).unwrap();
            drop(app);
            let mut fresh = restart(&root);
            assert!(fresh
                .failure(request(true))
                .contains("EXPORT_JOURNAL_INCOMPLETE"));
            assert_eq!(std::fs::read(&receipt).unwrap(), malformed);
            std::fs::write(&receipt, original).unwrap();
            verify(&good_export(&mut fresh));
            return;
        }
        let published = case == "published";
        let (flag, marker, command) = if published {
            (
                "pause-after-marker-quarantine",
                "export-quarantine-paused",
                request(true),
            )
        } else {
            (
                "pause-after-export-quarantine",
                "export-quarantine-paused",
                json!({"command":"offline_export_pack_fixture","states":["legacy_tampered"]}),
            )
        };
        let quarantine = pause(&mut app, &root, flag, marker, command);
        let receipt = std::fs::read_dir(root.join("file-export-receipts"))
            .unwrap()
            .flatten()
            .find(|e| e.path().extension().is_some_and(|s| s == "jsonl"))
            .unwrap()
            .path();
        let legacy = std::fs::read(&receipt).unwrap();
        let rows: Vec<Value> = legacy
            .split(|b| *b == b'\n')
            .filter(|s| !s.is_empty())
            .map(|s| serde_json::from_slice(s).unwrap())
            .collect();
        assert_eq!(rows[0]["version"], 1);
        for row in &rows[1..] {
            assert!(row["name_hash"].is_string() && row.get("identity").is_some());
        }
        // Exact v1 Header + Created wire layout, without the new optional terminal extension.
        let mut legacy_wire = Vec::new();
        for mut row in rows {
            row.as_object_mut().unwrap().remove("terminal");
            row.as_object_mut().unwrap().remove("directory_id");
            legacy_wire.extend(serde_json::to_vec(&row).unwrap());
            legacy_wire.push(b'\n');
        }
        std::fs::write(&receipt, &legacy_wire).unwrap();
        std::fs::OpenOptions::new()
            .append(true)
            .open(&receipt)
            .unwrap()
            .write_all(b"{\"name_hash\":\"torn")
            .unwrap();
        drop(app);
        std::fs::write(root.join("fail-export-receipt-unlink"), b"fail").unwrap();
        let mut fresh = restart(&root);
        // A permissions failure while repairing the torn record must not
        // masquerade as the deliberate failure at the final unlink.
        let error = fresh.failure(request(true));
        assert!(
            error.contains("PermissionDenied (receipt fixture)"),
            "{error}"
        );
        let repaired = std::fs::read(&receipt).unwrap();
        assert!(repaired.starts_with(&legacy_wire));
        assert!(repaired.ends_with(b"\n"));
        let suffix: Vec<Value> = repaired[legacy_wire.len()..]
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty())
            .map(|line| serde_json::from_slice(line).unwrap())
            .collect();
        let expected = if published {
            "published"
        } else {
            "rolled_back"
        };
        assert_eq!(
            suffix
                .iter()
                .filter_map(|row| row["terminal"].as_str())
                .collect::<Vec<_>>(),
            [expected]
        );
        drop(fresh);
        std::fs::remove_file(root.join("fail-export-receipt-unlink")).unwrap();
        let mut fresh = restart(&root);
        verify(&good_export(&mut fresh));
        drop(fresh);
        let mut fresh = restart(&root);
        verify(&good_export(&mut fresh));
        assert!(!receipt.exists());
        assert!(!quarantine.exists());
    });
}
