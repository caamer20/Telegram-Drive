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

// Two stored members in a synthetic solid RAR4 archive. The second sample
// changes only a header (including its CRC). Combined declarations exceed
// 1000 times the archive length by one byte, neither member alone does.
#[test]
fn rar_checks_aggregate_ratio_and_only_publishes_verified_selected_bytes() {
    let fixture = Fixture::new();
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    let valid = BASE64_STANDARD.decode("UmFyIRoHADvQcwgADQAAAAAAAAAEo3QAgCcABQAAAAUAAAADV+5xkgAAAAAUMAcApIEAAG9uZS50eHRmaXJzdI+LdBCAJwAGAAAABgAAAANpER+2AAAAABQwBwCkgQAAdHdvLnR4dHNlY29uZMQ9ewBABwA=").unwrap();
    let excess = BASE64_STANDARD.decode("UmFyIRoHADvQcwgADQAAAAAAAAAEo3QAgCcABQAAAAUAAAADV+5xkgAAAAAUMAcApIEAAG9uZS50eHRmaXJzdGBldBCAJwAGAAAAHMUBAANpER+2AAAAABQwBwCkgQAAdHdvLnR4dHNlY29uZMQ9ewBABwA=").unwrap();
    fixture.write("members.rar", &valid);
    let listing =
        app.ok(json!({"command":"archive_zip_fixture","owner":"101","source":"members.rar"}));
    assert_eq!(listing[1]["filename"], "two.txt");
    let select =
        json!({"command":"archive_zip_fixture","owner":"101","source":"members.rar","entry":1});
    let extracted = app.ok(select.clone());
    let path = extracted["temp_path"].as_str().unwrap();
    assert_eq!(fs::read(path).unwrap(), b"second");
    app.ok(json!({"command":"archive_delete_fixture","path":path}));

    fixture.write("members.rar", excess);
    for index in [None, Some(0), Some(1)] {
        let error = app.failure(json!({"command":"archive_zip_fixture","owner":"101","source":"members.rar","entry":index}));
        assert!(error.contains("compression ratio"), "{error}");
        assert_eq!(fs::read_dir(staging(&fixture)).unwrap().count(), 0);
    }

    // A member with an invalid CRC must leave no output behind.
    let mut damaged = valid;
    let position = damaged
        .windows(6)
        .position(|bytes| bytes == b"second")
        .unwrap();
    damaged[position] ^= 1;
    fixture.write("members.rar", damaged);
    app.failure(select);
    assert_eq!(fs::read_dir(staging(&fixture)).unwrap().count(), 0);
    app.stop();
}
