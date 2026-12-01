use super::*;
use std::sync::{LazyLock, Mutex as StdMutex};
type ImportTask = tokio::task::JoinHandle<Result<Value, String>>;
static IMPORTS: LazyLock<StdMutex<HashMap<PathBuf, ImportTask>>> =
    LazyLock::new(|| StdMutex::new(HashMap::new()));

fn apply_request(account: &AccountGuard, request: &Value) -> Result<Value, String> {
    let path = child(&account.root, text(request, "source")?)?;
    let decisions = if request["decisions"].is_object() {
        serde_json::from_value(request["decisions"].clone()).map_err(error)?
    } else {
        Default::default()
    };
    serde_json::to_value(crate::workspace::portability::apply(
        account,
        &path,
        text(request, "passphrase")?.as_bytes(),
        text(request, "revision")?,
        text(request, "digest")?,
        &decisions,
    )?)
    .map_err(error)
}

pub(super) async fn dispatch(root: &Path, request: &Value) -> Result<Value, String> {
    use crate::workspace::portability;
    let account = AccountGuard::open(root, Some(text(request, "owner")?))?;
    let command = text(request, "command")?;
    match command {
        "organization_suspend_at_commit" => {
            crate::workspace::test_suspend_during_commit(root)?;
            return Ok(json!(true));
        }
        "organization_apply_start" => {
            let mut imports = IMPORTS.lock().map_err(error)?;
            if imports.contains_key(root) {
                return Err("Organization fixture job already exists".into());
            }
            let request = request.clone();
            imports.insert(
                root.into(),
                tokio::task::spawn_blocking(move || apply_request(&account, &request)),
            );
            return Ok(json!({"started":true}));
        }
        "organization_apply_finish" => {
            let work = {
                IMPORTS
                    .lock()
                    .map_err(error)?
                    .remove(root)
                    .ok_or("No organization fixture job")?
            };
            return work.await.map_err(error)?;
        }
        "organization_apply_status" => {
            return Ok(
                json!({"finished":IMPORTS.lock().map_err(error)?.get(root).is_some_and(|job|job.is_finished())}),
            )
        }
        "organization_fixture_dump" => {
            let store = Store::open(root, account.owner)?;
            return serde_json::to_value(portability::snapshot(&store)?).map_err(error);
        }
        "organization_fixture_flags" => {
            let store = Store::open(root, account.owner)?;
            let key = text(request, "key")?;
            return Ok(
                json!({"favorite":store.record::<bool>("favorite",key)?,"pin":store.record::<bool>("pin",key)?}),
            );
        }
        "organization_fixture_mutate" => {
            let store = Store::open(root, account.owner)?;
            match text(request, "kind")? {
                "tag" => store.tag(
                    &[text(request, "key")?.into()],
                    text(request, "value")?,
                    request["add"] == true,
                )?,
                "membership" => store.assign(
                    &[text(request, "key")?.into()],
                    text(request, "value")?,
                    request["add"] == true,
                )?,
                "favorite" | "pin" => store.put_record(
                    text(request, "kind")?,
                    text(request, "key")?,
                    &request["value"].as_bool().ok_or("Missing flag")?,
                )?,
                "search" => store.save_search(
                    &serde_json::from_value(request["value"].clone()).map_err(error)?,
                )?,
                _ => return Err("Unknown organization mutation fixture".into()),
            }
            return Ok(json!(true));
        }
        "organization_fixture_expire_undo" => {
            let store = Store::open(root, account.owner)?;
            let digest = text(request, "digest")?;
            for kind in ["organization_undo", "organization_undo_status"] {
                let mut value = store
                    .record::<Value>(kind, digest)?
                    .ok_or("Missing undo fixture")?;
                value["expiresAt"] = json!(0);
                store.put_record(kind, digest, &value)?;
            }
            return Ok(json!(true));
        }
        "organization_fixture_limit" => {
            let store = Store::open(root, account.owner)?;
            let mut query = store.db.prepare("PRAGMA page_count").map_err(error)?;
            query.next().map_err(error)?;
            let current = query.read::<i64, _>(0).map_err(error)?;
            drop(query);
            let limit = request["pages"].as_i64().unwrap_or(current).max(current);
            store
                .db
                .execute(format!("PRAGMA max_page_count={limit}"))
                .map_err(error)?;
            return Ok(json!({"pages":current,"limit":limit}));
        }
        "organization_fixture_encode" => {
            let source = child(root, text(request, "source")?)?;
            let plaintext = std::fs::read(source).map_err(error)?;
            let ciphertext =
                portability::encrypt_bytes(&plaintext, text(request, "passphrase")?.as_bytes())
                    .await?;
            std::fs::write(child(root, text(request, "destination")?)?, ciphertext)
                .map_err(error)?;
            return Ok(json!(true));
        }
        "organization_undo_preview" => {
            return serde_json::to_value(portability::undo_preview(
                &account,
                text(request, "digest")?,
            )?)
            .map_err(error)
        }
        "organization_undo" => {
            let digest = text(request, "digest")?;
            let revision = if let Some(value) = request["revision"].as_str() {
                value.to_string()
            } else {
                portability::undo_preview(&account, digest)?.revision
            };
            return serde_json::to_value(portability::undo_import(&account, digest, &revision)?)
                .map_err(error);
        }
        "organization_imports" => {
            return serde_json::to_value(portability::recent_imports(&account)?).map_err(error)
        }
        _ => {}
    }
    if command == "organization_fixture_edges" {
        let store = Store::open(root, account.owner)?;
        for key in ["7:42", "9:42", "saved:99"] {
            store.tag(&[key.into()], "旅行", true)?;
            store.assign(&[key.into()], "travel", true)?;
            store.put_record("favorite", key, &true)?;
            store.put_record("pin", key, &true)?;
        }
        store.save_search(&crate::workspace::store::SavedSearch {
            id: "saved-trip".into(), name: "旅の検索".into(), query: "photo".into(),
            filters: json!({"scope":"all","type":"image","size":"any","date":"any","protection":"any"}),
            tags: vec!["旅行".into()], folder_key: None, collection_id: Some("travel".into()), favorites_only: true,
        })?;
        return Ok(json!(true));
    }
    let passphrase = text(request, "passphrase")?.as_bytes();
    let command = text(request, "command")?;
    match command {
        "organization_export" => {
            let path = child(root, text(request, "destination")?)?;
            portability::export(&account, &path, passphrase).await
        }
        "organization_preview" => {
            let path = child(root, text(request, "source")?)?;
            serde_json::to_value(portability::preview_page(
                &account,
                &path,
                passphrase,
                request["recordOffset"]
                    .as_u64()
                    .unwrap_or(0)
                    .try_into()
                    .map_err(|_| "Invalid preview offset")?,
                request["conflictOffset"]
                    .as_u64()
                    .unwrap_or(0)
                    .try_into()
                    .map_err(|_| "Invalid conflict offset")?,
            )?)
            .map_err(error)
        }
        "organization_apply" => apply_request(&account, request),
        _ => Err("Unknown organization command".into()),
    }
}
