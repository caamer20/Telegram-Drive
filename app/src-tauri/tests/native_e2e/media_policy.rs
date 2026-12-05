use super::{ffmpeg_helper_name, Backend, Fixture};
use serde_json::json;
use std::fs;

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn renamed_registered_video_cannot_use_metadata_or_any_cached_variant() {
    let fixture = Fixture::new();
    fixture.write(".integration-home", b"");
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    app.ok(json!({"command":"integration_prepare"}));
    let result = app.ok(json!({"command":"renamed_video_preview"}));
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .unwrap();
    let mut statuses = Vec::new();
    for path in [
        "fmp4/101_0_1/output.mp4",
        "hls/101_0_1/master.m3u8",
        "hls/101_0_1/360p/index.m3u8",
        "hls/101_0_1/360p/segment_000.ts",
    ] {
        let url = format!(
            "{}/{}?token={}",
            result["host"].as_str().unwrap(),
            path,
            result["token"].as_str().unwrap()
        );
        statuses.push(client.get(url).send().await.unwrap().status().as_u16());
    }
    for operation in ["metadata", "hls", "remux"] {
        assert_eq!(
            result["errors"][operation], "ENCRYPTED_PREVIEW_UNAVAILABLE",
            "{:?} (HTTP {statuses:?})",
            result["errors"]
        );
    }
    assert_eq!(result["downloaded"], 0);
    assert_eq!(statuses, [403, 403, 403, 403]);
    app.stop();
}

#[cfg(unix)]
#[test]
fn video_metadata_reserves_bandwidth_before_reading_and_charges_actual_bytes() {
    let fixture = Fixture::new();
    fixture.write(".integration-home", b"");
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    app.ok(json!({"command":"integration_prepare"}));
    let command = json!({"command":"integration_video_metadata","name":"video.mp4","caption":"","plain":true});
    let size = include_bytes!("../fixtures/video-upload/synthetic-h264.mp4").len();
    app.ok(json!({"command":"bandwidth_set_limit","bytes":size}));
    let allowed = app.ok(command.clone());
    assert_eq!(allowed["metadata"]["track_count"], 1);
    assert_eq!(allowed["downloaded"], size);
    assert_eq!(
        app.ok(json!({"command":"bandwidth_read"}))["down_bytes"],
        size
    );
    let denied = app.ok(command);
    assert!(denied["error"].is_string());
    assert_eq!(denied["downloaded"], 0);
    app.stop();
}

#[test]
fn eviction_yields_to_job_status_and_protects_files_and_empty_writer_directories() {
    let fixture = Fixture::new();
    for name in ["originals", "hls/101_0_1/360p", "fmp4/101_0_1"] {
        fs::create_dir_all(fixture.path("streaming").join(name)).unwrap();
    }
    for name in [
        "originals/101_0_1.mp4",
        "originals/101_0_1.mp4.part",
        "originals/101_0_2.mp4",
        "hls/101_0_1/360p/segment_000.ts",
    ] {
        fixture.write(&format!("streaming/{name}"), b"fixture media");
    }
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    let outcome = app.ok(json!({"command":"evict_video_cache"}));
    assert_eq!(
        outcome,
        json!({"responsive":true,"protected":true,"freed":true,"released":true})
    );
    app.stop();
}

#[test]
fn conversion_subprocess_restricts_each_input_even_when_the_cache_suffix_is_misleading() {
    let fixture = Fixture::new();
    fs::copy(
        env!("CARGO_BIN_EXE_native-e2e-heic-helper"),
        fixture.path(ffmpeg_helper_name()),
    )
    .unwrap();
    fixture.write("ffmpeg-mode", "conversion");
    fs::create_dir_all(fixture.path("streaming/originals")).unwrap();
    let mut app = Backend::start(&fixture.0);
    app.ok(json!({"command":"seed_account","owner":101}));
    for (prefix, mov) in [
        (b"\x00\x00\x00\x18ftyp", true),
        (b"\x1a\x45\xdf\xa3webm", false),
    ] {
        fixture.write("streaming/originals/101_0_1.mp4", prefix);
        let output = app.ok(json!({"command":"convert_video_cache"}));
        for format in ["hls", "fmp4"] {
            assert!(std::path::Path::new(output[format].as_str().unwrap()).is_file());
            let captured = String::from_utf8(fixture.read(&format!("{format}-args"))).unwrap();
            let args = captured.split('\0').map(str::to_owned).collect::<Vec<_>>();
            let before = &args[1..args.iter().position(|arg| arg == "-i").unwrap()];
            assert!(before.iter().any(|arg| arg == "-nostdin"), "{before:?}");
            for (flag, value, required) in [
                ("-protocol_whitelist", "file,pipe", true),
                ("-max_alloc", "268435456", true),
                ("-enable_drefs", "0", mov),
                ("-use_absolute_path", "0", mov),
            ] {
                assert_eq!(
                    before.windows(2).any(|p| p[0] == flag && p[1] == value),
                    required,
                    "{before:?}"
                );
            }
        }
    }
    app.stop();
}
