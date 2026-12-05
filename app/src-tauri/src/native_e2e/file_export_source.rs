//! Replace Telegram media reads with ordinary files inside the marked native E2E profile.
//! The account checks, local export staging, wire verification, manifest and publication are real.
use super::*;
use crate::{models::FileMetadata, workspace::store::WorkspaceFile};
use serde_json::{json, Value};

struct SourceFiles {
    root: PathBuf,
    corrupt: Option<i64>,
    changed: Option<i64>,
    pause_after_item: Option<i64>,
    cancel_after_item: Option<i64>,
    full_after_item: Option<i64>,
    token: uuid::Uuid,
}

impl SelectionSource for SourceFiles {
    type Payload = PathBuf;
    async fn resolve(
        &self,
        account: &AccountGuard,
        file: &WorkspaceFile,
    ) -> Result<ExportObject<PathBuf>> {
        account.validate()?;
        let path = self.root.join(format!("input-{}.bin", file.file.id));
        let mut input = regular_file(&path).map_err(|_| "FILE_NOT_FOUND")?;
        let mut header = vec![0; policy::CORE_HEADER_SIZE];
        let (envelope, header_digest) = if file.file.encryption_state != "plain" {
            input.read_exact(&mut header).map_err(io_error)?;
            let core = CoreHeader::parse(&header).map_err(|e| e.to_string())?;
            header.resize(core.header_length as usize, 0);
            input
                .read_exact(&mut header[policy::CORE_HEADER_SIZE..])
                .map_err(io_error)?;
            (
                Some(core.file_uuid.to_vec()),
                Some(Sha256::digest(&header).to_vec()),
            )
        } else {
            (None, None)
        };
        let version = self.root.join(format!("changed-{}", file.file.id));
        let identity = ObjectIdentity {
            media: format!("{}:{}", file.file.id, version.exists()),
            bytes: input.metadata().map_err(io_error)?.len(),
            envelope,
            header_digest,
        };
        Ok(ExportObject {
            identity,
            payload: path,
        })
    }
    async fn receive(
        &self,
        account: &AccountGuard,
        object: &ExportObject<PathBuf>,
        stage: StagedFile,
        job: &RunningExport<'_>,
    ) -> Result<String> {
        let mut out = stage.output;
        let hash = copy_digest(
            regular_file(&object.payload)?,
            &mut out,
            object.identity.bytes,
            || job.check(account),
        )?;
        if self
            .corrupt
            .is_some_and(|id| object.payload.ends_with(format!("input-{id}.bin")))
        {
            use std::io::Seek;
            out.rewind().map_err(io_error)?;
            out.write_all(b"x").map_err(io_error)?;
        }
        out.sync_all().map_err(io_error)?;
        if self
            .cancel_after_item
            .is_some_and(|id| object.payload.ends_with(format!("input-{id}.bin")))
        {
            job.jobs.cancel(account.owner, self.token)?;
        }
        if self
            .full_after_item
            .is_some_and(|id| object.payload.ends_with(format!("input-{id}.bin")))
        {
            return Err("STORAGE_UNAVAILABLE: synthetic exhausted destination".into());
        }
        if self
            .pause_after_item
            .is_some_and(|id| object.payload.ends_with(format!("input-{id}.bin")))
        {
            fs::write(self.root.join("export-paused"), b"durable staged bytes")
                .map_err(io_error)?;
            std::future::pending::<()>().await;
        }
        if let Some(id) = self
            .changed
            .filter(|id| object.payload.ends_with(format!("input-{id}.bin")))
        {
            fs::write(self.root.join(format!("changed-{id}")), b"changed").map_err(io_error)?;
        }
        Ok(hash)
    }
}

pub(crate) async fn run(root: &Path, request: &Value) -> Result<Value> {
    let outer = root.parent().ok_or("EXPECTED_NESTED_FIXTURE")?;
    if fs::read_to_string(outer.join(".native-e2e-fixture")).unwrap_or_default()
        != "telegram-drive-synthetic-e2e\n"
    {
        return Err("EXPECTED_NESTED_FIXTURE".into());
    }
    let destination = outer.join("exports");
    fs::create_dir_all(&destination).map_err(io_error)?;
    let account = AccountGuard::open(root, Some(request["owner"].as_str().unwrap_or("101")))?;
    let files = request["files"].as_array().ok_or("MISSING_FILES")?;
    let mut keys = Vec::new();
    {
        let store = Store::open(root, account.owner)?;
        for row in files {
            let id = row["id"].as_i64().ok_or("INVALID_ID")?;
            keys.push(format!("saved:{id}"));
            store.remember_local_file(&FileMetadata {
                is_multipart: false,
                part_count: None,
                document_id: None,
                id,
                folder_id: None,
                name: row["name"].as_str().unwrap_or("sample").into(),
                size: fs::metadata(root.join(format!("input-{id}.bin")))
                    .map(|m| m.len())
                    .unwrap_or(0),
                mime_type: None,
                file_ext: None,
                created_at: "2026-12-01T00:00:00Z".into(),
                icon_type: "document".into(),
                encryption_state: if row["protected"] == true {
                    "encrypted_locked"
                } else {
                    "plain"
                }
                .into(),
                is_favorite: false,
                is_pinned: false,
            })?;
        }
    }
    let token = uuid::Uuid::new_v4();
    let source = SourceFiles {
        root: root.to_owned(),
        corrupt: request["corrupt"].as_i64(),
        changed: request["changed"].as_i64(),
        pause_after_item: request["pauseAfterItem"].as_i64(),
        cancel_after_item: request["cancelAfterItem"].as_i64(),
        full_after_item: request["fullAfterItem"].as_i64(),
        token,
    };
    let path = export_selection(
        &source,
        account,
        &ExportJobs::default(),
        token,
        keys,
        &destination,
        None,
    )
    .await?;
    Ok(json!({"path":path}))
}

/// Seed real offline metadata and files; only remote production is replaced by fixture bytes.
pub(crate) fn pack(root: &Path, request: &Value) -> Result<Value> {
    let outer = root.parent().ok_or("EXPECTED_NESTED_FIXTURE")?;
    if fs::read_to_string(outer.join(".native-e2e-fixture")).unwrap_or_default()
        != "telegram-drive-synthetic-e2e\n"
    {
        return Err("EXPECTED_NESTED_FIXTURE".into());
    }
    let account = AccountGuard::open(root, Some("101"))?;
    let store = Store::open(root, account.owner)?;
    let id = uuid::Uuid::new_v4().to_string();
    let folder = packs::offline_root(root, account.owner).join(&id);
    fs::create_dir_all(&folder).map_err(io_error)?;
    let mut files = Vec::new();
    for (i, state) in request["states"]
        .as_array()
        .ok_or("MISSING_STATES")?
        .iter()
        .enumerate()
    {
        let state = state.as_str().ok_or("INVALID_STATE")?;
        let metadata = FileMetadata {
            is_multipart: false,
            part_count: None,
            document_id: None,
            id: i as i64 + 1,
            folder_id: None,
            name: format!("document-{}.txt", i + 1),
            size: 8,
            mime_type: None,
            file_ext: Some("txt".into()),
            created_at: "2026-12-01T00:00:00Z".into(),
            icon_type: "document".into(),
            encryption_state: if state == "unsupported" {
                "encrypted_locked"
            } else {
                "plain"
            }
            .into(),
            is_favorite: false,
            is_pinned: false,
        };
        store.remember_local_file(&metadata)?;
        let file = store
            .file(&format!("saved:{}", metadata.id))?
            .ok_or("MISSING_FILE")?;
        let path = folder.join(crate::workspace::assets::file_name(&file));
        fs::write(&path, b"original").map_err(io_error)?;
        if state == "tampered" || state == "registered" || state == "legacy_tampered" {
            crate::external_files::register(&account, &path)?;
        }
        match state {
            "deleted" => fs::remove_file(&path).map_err(io_error)?,
            "resized" => fs::write(&path, b"short").map_err(io_error)?,
            "tampered" => fs::write(&path, b"modified").map_err(io_error)?,
            "legacy_tampered" => {
                // An older record lacks ctime/stable identity. Preserve its original
                // digest and mtime to exercise content comparison, not only metadata.
                let key = format!("{:x}", Sha256::digest(path.to_string_lossy().as_bytes()));
                let mut record = store
                    .record::<Value>("external-produced-v1", &key)?
                    .ok_or("MISSING_PROVENANCE")?;
                record["identity"]
                    .as_object_mut()
                    .ok_or("INVALID_PROVENANCE")?
                    .remove("changed_nanos");
                record["identity"]
                    .as_object_mut()
                    .ok_or("INVALID_PROVENANCE")?
                    .remove("stable");
                store.put_record("external-produced-v1", &key, &record)?;
                let modified = fs::metadata(&path)
                    .map_err(io_error)?
                    .modified()
                    .map_err(io_error)?;
                fs::write(&path, b"modified").map_err(io_error)?;
                File::options()
                    .write(true)
                    .open(&path)
                    .map_err(io_error)?
                    .set_times(fs::FileTimes::new().set_modified(modified))
                    .map_err(io_error)?;
            }
            "incompatible" => {
                let key = format!("{:x}", Sha256::digest(path.to_string_lossy().as_bytes()));
                store.put_record("external-produced-v1", &key, &json!({"oldFormat":true}))?;
            }
            _ => (),
        }
        files.push(packs::PackItem {
            file,
            status: if state == "unsupported" {
                "unsupported"
            } else {
                "ready"
            }
            .into(),
            downloaded_bytes: 8,
            error: None,
        });
    }
    let pack = packs::OfflinePack {
        id: id.clone(),
        owner_id: "101".into(),
        name: "Fixture pack".into(),
        wifi_only: false,
        expires_at: None,
        created_at: 1,
        updated_at: 1,
        status: "ready".into(),
        waiting_reason: None,
        auto_resume: false,
        active_run: None,
        files,
    };
    store.put_record("offline-pack", &id, &pack)?;
    let destination = outer.join("exports");
    if request["blockedDestination"] == true {
        fs::write(&destination, b"user destination file").map_err(io_error)?;
    } else {
        fs::create_dir_all(&destination).map_err(io_error)?;
    }
    let cancelled = std::sync::atomic::AtomicBool::new(request["cancelled"] == true);
    let provenance_before = store.records::<Value>("external-produced-v1")?;
    let path = export_pack(&account, "101", &id, &destination, &cancelled)?;
    let manifest = read_manifest(&path)?;
    Ok(
        json!({"path":path,"manifest":manifest,"verification":verify_manifest(&path)?,"provenanceBefore":provenance_before,"provenanceAfter":store.records::<Value>("external-produced-v1")?}),
    )
}
