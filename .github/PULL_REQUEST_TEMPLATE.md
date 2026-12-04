## Change and user impact

Describe the problem, the change and any risk to existing data or users. Link a public issue if appropriate. Follow [SECURITY.md](https://github.com/caamer20/Telegram-Drive/blob/main/SECURITY.md) for private reports.

## Verification

Check only what you ran successfully. For a bug fix, identify the E2E journey that failed before the fix. List failures, simulated services and any unrun platform or device checks below.

- [ ] Reviewed the full outgoing patches and ran `node scripts/check-android-publication.cjs --staged` before committing and `--range BASE..TIP` before pushing.
- [ ] Ran `node scripts/check-test-policy.cjs`, the application security check and the workflow pin check.
- [ ] In `app/`, ran `npm run i18n:validate`, `npm run build:verify` and `npm run test:e2e`.
- [ ] In `app/src-tauri/`, ran `cargo fmt --all -- --check`, Clippy with warnings denied and `cargo test --locked --features native-e2e --test native_e2e`.
- [ ] For supporter changes, ran the Worker type check, local D1 E2E suite, Wrangler dry run and Worker-to-app token journey.

## Remaining checks and compatibility

Describe any remaining acceptance steps. Flag changes affecting account isolation, TDENC2, transfers, the $5 lifetime supporter contract or release protections. Keep private data and credentials out of this report.
