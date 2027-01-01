# Tauri Store 2.4.3

This desktop patch uses the published [tauri-plugin-store 2.4.3 crate](https://crates.io/crates/tauri-plugin-store/2.4.3)
from [plugins/store at 5c7668b6bb7c](https://github.com/tauri-apps/plugins-workspace/tree/5c7668b6bb7c9a509f394d584568b3a922161e50/plugins/store).
Its archive SHA-256 is `6c72dda16786eb4a3f903e43a17b64d8d78dc0f00fe2aa4b757c28f617a8630b`, as recorded in the previous Cargo.lock.
The Apache 2.0 and MIT license texts are included.

Included files come from the crate's Rust source, build script, global API script
and default permission set. The desktop manifest keeps the upstream dependencies,
omits unused development and platform metadata, and disables publishing.
The build script generates permission schemas and command descriptions locally.

## Local changes

The builder accepts a file name and an optional application writer for that file.
After serialization, the shared explicit, debounced and exit save path delegates
only matching files to that writer. Other files keep the original write behavior.
The app registers its existing private atomic replacement helper for `settings.json`.
This avoids truncating the live file when a write fails. The on-disk format,
load behavior, plugin permissions and JavaScript API remain unchanged.

When the last store handle closes with a pending autosave, the plugin releases
the debounce lock before calling `save()`. Otherwise that call waits indefinitely
for the lock it already holds. The native close and restart journey verifies
that the pending preferences reach disk before the process exits.

Recheck upstream advisories on each release. Drop this patch when an upstream
release provides equivalent safe replacement for settings and safely flushes
pending writes on close. Before switching,
run the native `settings_save_` journeys, the damaged-file recovery journey
and the installed consent, quit and reopen checks.
