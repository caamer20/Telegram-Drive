# Desktop library measurements, December 1, 2026

Workspace now returns its first page before requesting later matching pages. The delayed-page Chromium journey exercised selection, loading more and discarding a response to an older query. The measurements below time the native command end to end, including its first 256 file records and serialization. The synthetic Telegram source is local. These timings do not measure latency to Telegram or time to a rendered browser row.

The host was a MacBookPro16,1 with an eight-core 2.4 GHz Intel processor, 16 GB RAM and macOS 15.7.9. Each corpus used three fresh temporary profiles. Each profile ran one cold search and 20 warm searches with the same query and inventory generation. RSS is the largest native process resident set observed across the three trials. The v4.2.1 binary and the roadmap debug binary used different compiler builds and debug metadata. Other builds ran on this host during testing. Differences between these runs cannot establish the cause of a performance change.

| Files | Build | Cold p50 / p95, ms | Warm p50 / p95, ms | Peak RSS, MiB | Returned total and coverage |
| ---: | --- | ---: | ---: | ---: | --- |
| 10,000 | v4.2.1 | 5,116 / 5,484 | 85.6 / 107.9 | 43.5 | 10,000 complete |
| 10,000 | Roadmap | 1,983 / 1,984 | 40.1 / 45.3 | 41.0 | 10,000 complete |
| 50,000 | v4.2.1 | 19,153 / 24,539 | 254.8 / 343.9 | 128.2 | 50,000 complete |
| 50,000 | Roadmap | 10,218 / 12,618 | 170.1 / 186.0 | 111.9 | 50,000 complete |
| 50,001 | v4.2.1 | 14,569 / 14,691 | 187.5 / 289.0 | 132.2 | 50,000 partial |
| 50,001 | Roadmap | 11,699 / 11,833 | 180.0 / 185.1 | 114.2 | 50,000 partial |

The native driver SHA-256 digests for the first comparison were `131b452192f5b92a062bd0a3fe04d03b577cd899b19577bb54c9cb42ec4c9d0d` for v4.2.1 and `e1ef968a88125e4387c94026100e952f0e9d002ff980f54a979cd6729366a0ae` for the roadmap build.

Each profile used one synthetic history request and zero lookup batches. Repeating the search preserved its generation, observed total, coverage and request counts. To reproduce, build the native E2E driver for each revision and run the same [measurement script](../scripts/measure-library-search.py) against each driver on the same host.

## Library search memory by run

The earlier native reports kept the largest of three runs and the earlier browser reports kept event-to-visible time. A separate comparison measured fresh profiles on the same Intel Mac. The table gives MiB (1,048,576 bytes) in execution order. Each median and nearest-rank p95 uses three independent runs. With that sample size, p95 is the largest observed value.

| Source files | Build | Native peaks, MiB | Native p50 / p95 | Chromium sampled peaks, MiB | Chromium p50 / p95 |
| ---: | --- | ---: | ---: | ---: | ---: |
| 10,000 | 4.2.1 | 41.6, 43.6, 42.1 | 42.1 / 43.6 | 299.1, 296.0, 300.1 | 299.1 / 300.1 |
| 10,000 | 4.5.0 | 39.1, 44.9, 43.8 | 43.8 / 44.9 | 256.8, 292.4, 286.8 | 286.8 / 292.4 |
| 50,000 | 4.2.1 | 123.7, 108.5, 118.9 | 118.9 / 123.7 | 350.6, 326.2, 357.2 | 350.6 / 357.2 |
| 50,000 | 4.5.0 | 87.3, 91.1, 117.0 | 91.1 / 117.0 | 302.4, 303.1, 305.0 | 303.1 / 305.0 |
| 50,001 | 4.2.1 | 120.8, 88.1, 96.6 | 96.6 / 120.8 | 312.1, 317.5, 287.7 | 312.1 / 317.5 |
| 50,001 | 4.5.0 | 87.3, 84.3, 86.7 | 86.7 / 87.3 | 304.9, 303.4, 302.5 | 303.4 / 304.9 |

For each native trial, `/usr/bin/time -l` reported the driver's maximum resident set through one cold search and 20 warm searches. Each trial used one synthetic history request and zero lookups. The 50,001-file source returned 50,000 records with partial coverage. Both drivers used Rust 1.93.1 and the same debug profile with debug information disabled. Their SHA-256 digests were `4afa7412ecd68ab5e53a03f6ba74cb089f413440f23a6d577f9c26a674cf67ff` for v4.2.1 (`4d2bc55a`) and `bbccc627b88842af74fd11b760e09a1e92fd6c46759b21ac47788feaeed8b989` for v4.5.0 (`5f1bddd1`). The native source, Cargo manifest and lockfile were identical between the measured v4.5.0 driver revision and candidate `80227f62`. Run `python3 scripts/measure-library-search.py --driver PATH --cold-runs 3 --warm-runs 20` for each revision. The JSON retains the individual RSS values.

The browser runs served the v4.2.1 and v4.5.0 frontends from `4d2bc55a` and `80227f62`. Each repetition started fresh Chromium 151.0.7922.34, seeded up to 50,000 rows, applied a 20 ms fixture delay per search page, and waited for the first named result. v4.2.1 requested 40 pages at 10,000 files and 196 at the larger sizes. v4.5.0 requested one page at every size. The probe obtained the browser's process IDs from the Chromium DevTools Protocol and summed their macOS `ps` RSS before input, during the search at 100 ms intervals plus sampling time, and once after the first result became visible. The browser process sum can count shared pages more than once and polling can miss short peaks. Browser and native measurements used separate processes. Other local builds ran during this comparison.

Reproduce on macOS by pointing the current [browser journey](../app/tests/visual/workspace-features.spec.ts) at each frontend's loopback development server with a single-worker Playwright configuration. Set `TD_WORKSPACE_MEASURE_RSS=1` and `TD_WORKSPACE_MEASURE_FILES` to each source count. Run `npm test -- --grep "the first matching library item becomes visible" --workers=1 --repeat-each=3` from `app` with the corresponding configuration. Each attachment contains its browser version, sample timestamps, RSS totals and observed process counts.

## Idle sync

A separate 65-second full-scanner run used 256 files totaling 16 MiB per revision. Both drivers made two passive tree requests, made two readiness probes and finished with all 256 files synchronized. The v4.2.1 passive cycles took 1,489 and 1,300 ms. The roadmap cycles took 1,454 and 2,817 ms. Median wake time across five extra triggers rose from 1,258 ms to 3,499 ms in these runs. Repeat on an idle reference host with matched compiler profiles before making a performance claim or accepting the latency gate.

## Local REST and WebDAV clients

Each corpus was read through the real local HTTP listeners. These first runs used the persisted SQLite session lookup without a retained in-memory Telegram session (the script’s `--session-store-only` option). A fresh native history projection populated the controlled Telegram boundary. The client then checked the REST list, an exact search, storage totals and coverage, and every entry in a depth-one WebDAV `PROPFIND` response. The table shows p50 / p95 over three requests including response processing. A 50,001-file source projected 50,000 rows with partial coverage in both builds.

| Build | Source files | REST list, ms | REST search, ms | REST stats, ms | WebDAV directory, s |
| --- | ---: | ---: | ---: | ---: | ---: |
| v4.2.1 | 10,000 | 22.4 / 499.8 | 26.3 / 28.8 | 17.5 / 23.5 | 43.4 / 61.3 |
| v4.2.1 | 50,000 | 245.7 / 718.8 | 219.9 / 335.2 | 88.8 / 97.7 | 248.9 / 322.9 |
| v4.2.1 | 50,001 | 232.5 / 705.3 | 329.2 / 467.5 | 130.4 / 209.0 | 182.3 / 254.7 |
| Roadmap | 10,000 | 24.1 / 359.2 | 24.8 / 25.1 | 16.6 / 16.9 | 41.6 / 42.0 |
| Roadmap | 50,000 | 123.0 / 516.1 | 261.4 / 766.5 | 87.8 / 176.5 | 249.5 / 260.9 |
| Roadmap | 50,001 | 117.4 / 472.3 | 133.1 / 211.6 | 76.0 / 97.9 | 260.4 / 303.4 |

The first macOS mounted-client smoke mounted the synthetic folder read-only but stalled enumerating 100 files. The fixture processes were stopped, detachment was verified in the OS mount table and the temporary profile was removed. A bounded retry against the documented root URL also exceeded the 45-second enumeration deadline. The separate temporary volume was detached. The HTTP timings above exclude the mounted filesystem client.

An independent WebDAV client, rclone 1.76.0 on Intel macOS, returned every expected filename and five-byte size in a controlled read-only catalog. One trial per corpus through the app’s retained-session WebDAV listener returned 100 files in 224 ms, 10,000 in 9,695 ms and 50,000 in 33,713 ms. At 50,001 source files it returned the expected 50,000 retained rows in 32,914 ms. The REST statistics marked that last corpus partial. The native driver supplied Telegram inventory and the client used an isolated configuration. Reproduce with `--clients --rclone PATH_TO_RCLONE` in the measurement script. [Client and WebDAV configuration](https://rclone.org/webdav/)

## Local credential rotation and share lifetime

On Intel macOS, a native E2E child started the application's normal REST and WebDAV settings commands with a disposable home directory, synthetic account and loopback-only clients. A protected REST file listing returned the expected fixture file with HTTP 200. After rotation at the same port the original key returned 401 and the replacement returned the same file with 200. A read-only WebDAV root `PROPFIND` returned a 207 multistatus document. After regenerating its connection link, the old URL returned 404 and the replacement returned 207.

The client also opened two synthetic password-protected share links and verified the correct password on each, receiving the normal 302 redirect and authorization cookie. The owner's revoke command caused the first link selected for revocation to return 404. The independent link with a three-second TTL returned 410 after the server's wall clock passed its expiry. These journeys supplied synthetic Telegram inventory and persisted share records. File streaming from Telegram and installed client acceptance require their own evidence. [Native integration journey](../app/src-tauri/tests/native_e2e/integrations.rs)

## PDF discovery

A Chromium journey opened a synthetic 1,000-page PDF made of blue vector rectangles with no fonts or external media. The native preview boundary supplied the PDF bytes. PDF.js ran in the browser with a 256 MiB V8 heap limit. The first page took 19,288 ms from activating Preview. Scrolling to the last page and checking its rendered pixels took 934 ms. The viewer mounted 1,000 canvas elements. The explicitly sized canvases represented 345,600 RGBA bytes at measurement time. The count excludes browser, worker, GPU and process overhead. Closing the viewer removed all canvases. [Long-document journey](../app/tests/e2e/pdf-preview.spec.ts)

The existing viewer provides scrolling, zoom and external opening. The journey used scrolling to reach the last page. Dedicated page jump, outline navigation, in-document text search and last-page restoration remain design candidates. Comparing those controls requires a document with text and an outline and a low-memory reference machine. The shared-host first-page result supports keeping this discovery open.

## First visible Workspace result

The same Playwright journey drove an unchanged Workspace search consumer in the isolated 4.2.2 frontend and the paged consumer in the combined desktop checkout. Each IPC page used a controlled 20 ms wait and returned up to 256 matches. Each trial opened a fresh browser context. Time includes input, debounce, rendering and the visibility assertion. At 50,001 inputs the controlled projection retained the first 50,000. These are browser measurements with a simulated native boundary. The separate native measurements above used real local storage.

| Consumer | Source files | First visible p50 / p95, ms | Pages requested when visible |
| --- | ---: | ---: | ---: |
| Baseline | 10,000 | 2,588 / 3,192 | 40 |
| Baseline | 50,000 | 12,197 / 12,381 | 196 |
| Baseline | 50,001 | 9,957 / 11,699 | 196 |
| Paged Workspace | 10,000 | 1,185 / 1,946 | 1 |
| Paged Workspace | 50,000 | 1,488 / 2,140 | 1 |
| Paged Workspace | 50,001 | 2,606 / 5,266 | 1 |

## Retained native session

A second set of runs kept the signed-in SQLite session open in the WebDAV server, as the foreground app does. Telegram history and metadata remained controlled. All six corpora again passed their REST list, search and total checks and the WebDAV row-count check. Each cell shows p50 / p95 over three requests.

| Build | Source files | REST list, ms | REST search, ms | REST stats, ms | WebDAV directory, s |
| --- | ---: | ---: | ---: | ---: | ---: |
| v4.2.1 | 10,000 | 16.1 / 791.3 | 21.2 / 34.7 | 14.1 / 31.3 | 14.4 / 18.6 |
| v4.2.1 | 50,000 | 229.7 / 1191.6 | 119.2 / 131.8 | 39.9 / 48.0 | 99.0 / 106.0 |
| v4.2.1 | 50,001 | 200.6 / 4490.6 | 265.4 / 361.2 | 168.8 / 377.0 | 147.9 / 197.0 |
| Roadmap | 10,000 | 19.6 / 382.6 | 22.1 / 28.9 | 13.4 / 13.9 | 16.4 / 16.6 |
| Roadmap | 50,000 | 89.2 / 416.6 | 101.2 / 107.0 | 53.1 / 55.3 | 60.4 / 71.9 |
| Roadmap | 50,001 | 114.3 / 745.2 | 182.1 / 243.8 | 55.2 / 61.4 | 38.1 / 44.7 |

A separate 36,591-byte reading fixture contained 80 pages with extractable text and 80 outline entries. PDF.js independently read the text and the chapter outline before the viewer trial. The built-in viewer reached page 80 by scrolling. Its controls offered zoom, fit width, previous/next file and opening in the native reader. The viewer offered no page-number, outline or text-find control. Closing and reopening reset the scroll position to the start. The existing accessible external-reader action remains available. This observation used the real browser viewer with fixture preview bytes. [Viewer fallback journey](../app/tests/e2e/viewer-access.spec.ts)
