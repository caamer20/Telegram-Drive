use super::{Backend, Fixture};
use base64::{prelude::BASE64_STANDARD, Engine};
use serde_json::json;
use std::{fs, path::PathBuf};

fn staging(fixture: &Fixture) -> PathBuf {
    fs::read_dir(&fixture.0)
        .unwrap()
        .map(Result::unwrap)
        .find(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("telegram-drive-staging")
        })
        .unwrap()
        .path()
}

// Each synthetic ZIP has a three-byte payload. Only the declared lengths
// exceed the byte cap or compression ratio, so these fixtures never expand.
#[test]
fn zip_headers_are_checked_before_listing_or_publishing_an_entry() {
    let fixture = Fixture::new();
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    for (archive, reason) in [
        ("UEsDBBQAAAAIAPYDhF3xhmx6BQAAAAGUNXcIAAAAZGF0YS5iaW7Lz0sFAFBLAQIUAxQAAAAIAPYDhF3xhmx6BQAAAAGUNXcIAAAAAAAAAAAAAACAAQAAAABkYXRhLmJpblBLBQYAAAAAAQABADYAAAArAAAAAAA=", "extraction size limit"),
        ("UEsDBBQAAAAIAPYDhF3xhmx6BQAAAIkTAAAIAAAAZGF0YS5iaW7Lz0sFAFBLAQIUAxQAAAAIAPYDhF3xhmx6BQAAAIkTAAAIAAAAAAAAAAAAAACAAQAAAABkYXRhLmJpblBLBQYAAAAAAQABADYAAAArAAAAAAA=", "compression ratio"),
    ] {
        fixture.write("limit.zip", BASE64_STANDARD.decode(archive).unwrap());
        for index in [None, Some(0)] {
            let error = app.failure(json!({"command":"archive_zip_fixture","owner":"101","source":"limit.zip","entry":index}));
            assert!(error.contains(reason), "{error}");
            assert_eq!(fs::read_dir(staging(&fixture)).unwrap().count(), 0);
        }
    }
    app.stop();
}

const RAR_GUIDANCE: &str = "RAR archives can be downloaded and opened externally";

#[test]
fn rar_listing_extraction_and_batches_never_publish_local_members() {
    let fixture = Fixture::new();
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    // The old solid RAR4 fixture and a variant with inflated member headers.
    let valid = BASE64_STANDARD.decode("UmFyIRoHADvQcwgADQAAAAAAAAAEo3QAgCcABQAAAAUAAAADV+5xkgAAAAAUMAcApIEAAG9uZS50eHRmaXJzdI+LdBCAJwAGAAAABgAAAANpER+2AAAAABQwBwCkgQAAdHdvLnR4dHNlY29uZMQ9ewBABwA=").unwrap();
    let excess = BASE64_STANDARD.decode("UmFyIRoHADvQcwgADQAAAAAAAAAEo3QAgCcABQAAAAUAAAADV+5xkgAAAAAUMAcApIEAAG9uZS50eHRmaXJzdGBldBCAJwAGAAAAHMUBAANpER+2AAAAABQwBwCkgQAAdHdvLnR4dHNlY29uZMQ9ewBABwA=").unwrap();
    let mut damaged = valid.clone();
    let position = damaged
        .windows(6)
        .position(|bytes| bytes == b"second")
        .unwrap();
    damaged[position] ^= 1;
    for bytes in [valid, excess, damaged] {
        fixture.write("members.rar", bytes);
        for (command, entry) in [
            ("archive_zip_fixture", None),
            ("archive_zip_fixture", Some(1)),
            ("archive_batch_open", None),
        ] {
            let error = app.failure(
                json!({"command":command,"owner":"101","source":"members.rar","entry":entry}),
            );
            assert!(error.contains(RAR_GUIDANCE), "{error}");
            assert_eq!(fs::read_dir(staging(&fixture)).unwrap().count(), 0);
        }
    }
    app.stop();
}

#[cfg(unix)]
#[test]
fn rar_commands_refuse_before_downloading_and_7z_listing_still_works() {
    let fixture = Fixture::new();
    fixture.write(".integration-home", b"");
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    app.ok(json!({"command":"integration_prepare"}));

    // Real commands, a synthetic Telegram message and counted transport.
    let listing = app.ok(json!({
        "command":"integration_archive_list","name":"archive.7z","caption":"","plain":true
    }));
    assert_eq!(listing["metadata"][1]["filename"], "two.txt", "{listing}");
    assert_eq!(
        listing["downloaded"],
        include_bytes!("../../test-support/archives/solid-two-files.7z").len()
    );
    for (name, size) in [
        ("archive.rar", None),
        ("archive.RaR", Some(4_294_967_296u64)),
    ] {
        for entry in [None, Some(1)] {
            let result = app.ok(json!({
                "command":"integration_archive_list","name":name,"caption":"","plain":true,"entry":entry,"size":size
            }));
            assert_eq!(result["downloaded"], 0, "{result}");
            assert!(
                result["error"].as_str().unwrap().contains(RAR_GUIDANCE),
                "{result}"
            );
            assert!(result["metadata"].is_null(), "{result}");
        }
    }
    let protected = app.ok(json!({
        "command":"integration_archive_list","name":"archive.rar","caption":"TDENC2"
    }));
    assert_eq!(protected["downloaded"], 0, "{protected}");
    assert!(
        protected["error"]
            .as_str()
            .unwrap()
            .starts_with("ENCRYPTED_PREVIEW_UNAVAILABLE"),
        "{protected}"
    );
    app.stop();
}
