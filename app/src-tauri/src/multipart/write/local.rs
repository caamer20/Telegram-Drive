//! Read slices from one open source. Committed slices are hashed again
//! without transmission. No unfinished encryption stream is ever reused.
use super::*;
use crate::multipart::{classify, part_name, Kind, ENCRYPTED_PART_SIZE, MAX_PARTS, PART_SIZE};
use crate::{commands::fs::LocalUpload, resumable_upload::SourceFingerprint, TelegramState};
use std::{
    collections::HashSet,
    path::Path,
    sync::{atomic::AtomicU64, LazyLock, Mutex},
};

fn limits(protected: bool) -> (u64, u64) {
    #[cfg(feature = "native-e2e")]
    if crate::native_e2e::multipart::installed() {
        return (300 * 1024, crate::native_e2e::multipart::part_size());
    }
    (
        policy::TELEGRAM_MAX_FILE_SIZE,
        if protected {
            ENCRYPTED_PART_SIZE
        } else {
            PART_SIZE
        },
    )
}

fn identity(request: &LocalUpload) -> Result<String, String> {
    let tid = request.transfer_id.as_deref().filter(|v| !v.is_empty());
    let source = tid.unwrap_or(&request.path);
    let bytes = serde_json::to_vec(&(request.options.folder_id, tid.is_some(), source))
        .map_err(|e| e.to_string())?;
    Ok(format!("upload:{}", sha(&bytes)))
}
pub(crate) async fn required(
    request: &LocalUpload,
    account: &AccountGuard,
    size: u64,
) -> Result<bool, String> {
    let split = exceeds_single_file(request, size)?;
    if !split
        && (upload_publication::replaying() || !upload_publication::queued())
        && journal::started(account, identity(request)?).await?
    {
        return Err("Source changed during an existing multipart upload".into());
    }
    Ok(split)
}

fn exceeds_single_file(request: &LocalUpload, size: u64) -> Result<bool, String> {
    let mode = request
        .options
        .protection_mode
        .as_deref()
        .unwrap_or("standard");
    let name = Path::new(&request.path)
        .file_name()
        .and_then(|v| v.to_str())
        .unwrap_or_default();
    if !matches!(classify(name, name), Kind::Ordinary) {
        return Err("Reserved multipart filename".into());
    }
    let (single, part) = limits(mode != "standard");
    if size <= part {
        return Ok(false);
    }
    if mode == "standard" || size > single {
        return Ok(size > single);
    }
    let metadata = fs::protected_metadata_bytes(
        &request.path,
        request.options.protect_metadata.unwrap_or(true),
        request.sync_path.as_deref(),
    )?;
    let slots = if mode == "vault_and_passphrase" { 2 } else { 1 };
    let header = policy::CORE_HEADER_SIZE
        + slots * policy::KEY_SLOT_SIZE
        + if metadata.is_empty() {
            0
        } else {
            metadata.len() + policy::AEAD_TAG_LENGTH
        };
    if header > policy::MAX_HEADER_LENGTH {
        return Err("Encrypted metadata is too large".into());
    }
    Ok(crate::crypto::envelope::calculate_ciphertext_length(
        size,
        policy::DEFAULT_CHUNK_SIZE,
        header as u32,
    )
    .map_or(true, |stored| stored > single))
}

#[derive(Serialize, Deserialize)]
struct Group {
    uuid: String,
    source: SourceFingerprint,
    part_size: u64,
    mode: String,
    // The key authenticates slice commitments. The saved envelope also
    // requires the original vault and/or passphrase across restarts.
    journal_key: Vec<u8>,
}

fn commitment(key: &[u8], digest: &str) -> Result<String, String> {
    use hmac::{Hmac, Mac};
    let mut mac = Hmac::<Sha256>::new_from_slice(key).map_err(|_| "Invalid multipart key")?;
    mac.update(digest.as_bytes());
    Ok(format!("{:x}", mac.finalize().into_bytes()))
}

impl Group {
    async fn load(
        scope: &Scope<'_>,
        writer: &Writer<'_>,
        id: &str,
        source: SourceFingerprint,
        part_size: u64,
    ) -> Result<(Self, Zeroizing<Vec<u8>>), String> {
        writer.validate(scope.account)?;
        if let Some(group) = journal::get::<Self>(scope, id).await? {
            if source != group.source || part_size != group.part_size || group.mode != writer.mode()
            {
                return Err(
                    "Multipart source or protection policy changed; pending records were retained"
                        .into(),
                );
            }
            let secret = writer.decode(&group.journal_key).await?;
            if secret.len() != 32 {
                return Err("Invalid multipart journal key".into());
            }
            return Ok((group, secret));
        }
        let secret = Zeroizing::new(crate::crypto::random::random_key().to_vec());
        let group = Self {
            uuid: uuid::Uuid::new_v4().to_string(),
            source,
            part_size,
            mode: writer.mode().to_owned(),
            journal_key: writer.encode(&secret).await?,
        };
        writer.validate(scope.account)?;
        journal::put(scope, id, &group).await?;
        Ok((group, secret))
    }
}

struct SectionReader<'a> {
    source: fs::ProgressReader,
    whole: Sha256,
    group: &'a Group,
    key: &'a [u8],
}
impl SectionReader<'_> {
    async fn upload(
        &mut self,
        scope: &Scope<'_>,
        writer: &Writer<'_>,
        index: usize,
        length: u64,
    ) -> Result<(Object, Part), String> {
        writer.validate(scope.account)?;
        let protected = writer.mode() != "standard";
        let name = part_name(&self.group.uuid, index, protected);
        let id = format!("slice:{}:{index}", self.group.uuid);
        let mut section = HashReader::new((&mut self.source).take(length), Some(&mut self.whole));
        let mut saved = journal::get::<Receipt>(scope, &id).await?;
        let (mut receipt, data) = if let Some(saved) = saved.take_if(|saved| !saved.refused) {
            // Exact byte verification precedes skipping or reconciling the
            // saved object. Size and mtime cannot prove that a file is unchanged.
            let mut buffer = Zeroizing::new(vec![0u8; 1024 * 1024]);
            while section.read(&mut buffer).await.map_err(|e| e.to_string())? != 0 {
                writer.validate(scope.account)?;
            }
            (saved, None)
        } else {
            let prior_token = saved.as_ref().map(|s| s.token);
            let (data, mut receipt, header) = if protected {
                let mut stream = fs::protected_upload_stream_off_worker(
                    &mut section,
                    length,
                    writer.mode(),
                    writer.key,
                    writer.prompt,
                    Default::default(),
                    None,
                )
                .await?;
                let (data, receipt) = transmit(
                    scope,
                    writer,
                    &mut stream.reader,
                    stream.ciphertext_size,
                    &name,
                    prior_token,
                )
                .await?;
                (data, receipt, Some(sha(&stream.header)))
            } else {
                let (data, receipt) =
                    transmit(scope, writer, &mut section, length, &name, prior_token).await?;
                (data, receipt, None)
            };
            let digest = commitment(self.key, &section.digest(length)?)?;
            if let Some(previous) = saved {
                if previous.name != name
                    || !matches!(previous.proof, Proof::Slice { commitment, .. } if commitment == digest)
                {
                    return Err("Multipart source changed after a refused publication".into());
                }
            }
            receipt.proof = Proof::Slice {
                commitment: digest,
                header,
            };
            (receipt, Some(data))
        };
        let digest = section.digest(length)?;
        let Proof::Slice {
            commitment: expected,
            header,
        } = &receipt.proof
        else {
            return Err("Invalid multipart slice receipt".into());
        };
        if name != receipt.name
            || header.is_some() != protected
            || *expected != commitment(self.key, &digest)?
        {
            return Err("Multipart source no longer matches a previously transmitted slice".into());
        }
        let envelope_header_sha256 = header.clone();
        let object = receipt.confirm(scope, writer, &id, data).await?;
        let part = Part {
            index,
            message_id: object.id,
            plaintext_size: length,
            ciphertext_size: object.size,
            sha256: digest,
            envelope_header_sha256,
        };
        #[cfg(feature = "native-e2e")]
        crate::native_e2e::multipart::after_commit(index)?;
        Ok((object, part))
    }
}

type Claim = (i64, i64, String);
static ACTIVE: LazyLock<Mutex<HashSet<Claim>>> = LazyLock::new(|| Mutex::new(HashSet::new()));
struct Active(Claim);
impl Active {
    fn claim(scope: &Scope<'_>, id: &str) -> Result<Self, String> {
        let key = (
            scope.account.owner,
            scope.peer.id().bot_api_dialog_id(),
            id.into(),
        );
        if !ACTIVE
            .lock()
            .map_err(|_| "Multipart upload claims unavailable")?
            .insert(key.clone())
        {
            return Err("This multipart upload is already in progress".into());
        }
        Ok(Self(key))
    }
}
impl Drop for Active {
    fn drop(&mut self) {
        ACTIVE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.0);
    }
}

pub(crate) async fn upload(
    request: &LocalUpload,
    app: &AppHandle,
    account: &AccountGuard,
    size: u64,
    mode: &str,
) -> Result<String, String> {
    if request.sync_path.is_some() {
        return Err("multipart_skipped".into());
    }
    upload_publication::allow_data_upload(account)?;
    let crypto = app.state::<CryptoState>();
    let protected = mode != "standard";
    if protected && !crypto.get_features().upload_enabled {
        return Err("[ENCRYPTION_BLOCKED] Encrypted uploads are disabled".into());
    }
    let (_, part_size) = limits(protected);
    if !(2..=MAX_PARTS as u64).contains(&size.div_ceil(part_size)) {
        return Err("Unsupported multipart file size".into());
    }
    let credential = if matches!(mode, "vault" | "vault_and_passphrase") {
        Some(crypto.current_credential().map_err(|e| e.to_string())?)
    } else {
        None
    };
    let prompt = if matches!(mode, "passphrase" | "vault_and_passphrase") {
        let token = request
            .options
            .prompt_token
            .ok_or("[KEY_REQUIRED] Enter a file passphrase")?;
        Some(
            crypto
                .consume_prompt_secret(token)
                .map_err(|e| e.to_string())?,
        )
    } else {
        None
    };
    let writer = Writer {
        key: credential.as_ref().map(|(_, key)| key),
        session: credential.as_ref().map(|(id, _)| *id),
        prompt: prompt.as_ref(),
        app,
    };
    let tid = request.transfer_id.as_deref().unwrap_or_default();
    let state = app.state::<TelegramState>();
    state
        .wait_for_operation(
            account,
            Operation::Upload(request.options.folder_id),
            tid,
            false,
        )
        .await?;
    let client = state
        .client
        .lock()
        .await
        .clone()
        .ok_or("Client not connected")?;
    account.validate_client(&client).await?;
    let folder = request.options.folder_id;
    let peer = crate::commands::utils::resolve_peer(&client, folder, &state.peer_cache).await?;
    let scope = Scope {
        account,
        telegram: state.inner(),
        lookup: Operation::Upload(folder),
        client: &client,
        peer: &peer,
        folder,
    };
    let id = identity(request)?;
    let _claim = Active::claim(&scope, &id)?;
    let (_cancellation, mut stop) = fs::UploadCancellation::register(tid);
    if state.cancelled_transfers.write().await.remove(tid) {
        return Err("Transfer cancelled".into());
    }
    let counter = Arc::new(AtomicU64::new(0));
    let _progress = fs::spawn_upload_progress(
        app,
        state.cancelled_transfers.clone(),
        tid,
        size,
        counter.clone(),
    );
    let transfer = async {
        let path = Path::new(&request.path);
        let name = path
            .file_name()
            .and_then(|v| v.to_str())
            .ok_or("Invalid multipart source filename")?;
        if name.len() > 255 || name.contains('\\') || name.chars().any(char::is_control) {
            return Err("Invalid multipart source filename".into());
        }
        let fingerprint = SourceFingerprint::of(path).await?;
        let (source, observed_size) =
            fs::ProgressReader::with_counter(&request.path, counter).await?;
        if observed_size != size || fingerprint.bytes != size {
            return Err("Multipart source size changed".into());
        }
        let (group, key) = Group::load(&scope, &writer, &id, fingerprint, part_size).await?;
        let mut sections = SectionReader {
            source,
            whole: Sha256::new(),
            group: &group,
            key: &key,
        };
        let mut objects = Vec::new();
        let mut parts = Vec::new();
        let mut left = size;
        while left != 0 {
            let length = left.min(part_size);
            let (object, part) = sections
                .upload(&scope, &writer, parts.len(), length)
                .await?;
            objects.push(object);
            parts.push(part);
            left -= length;
        }
        if SourceFingerprint::of(path).await? != group.source
            || sections
                .source
                .read(&mut [0])
                .await
                .map_err(|e| e.to_string())?
                != 0
        {
            return Err("Multipart source changed during upload".into());
        }
        let manifest = TdmpManifest {
            schema: "tdmp/v1".into(),
            file_uuid: group.uuid.clone(),
            original_name: name.into(),
            mime_type: fs::inferred_mime_type(name).into(),
            total_plaintext_size: size,
            part_size,
            encrypted: protected,
            full_sha256: format!("{:x}", sections.whole.finalize()),
            parts,
        };
        let committed = publish_manifest(&scope, &manifest, &objects, &writer, &group.uuid).await?;
        // A queue crash after publication must resolve to the same receipt.
        // A new interactive transfer can start a new group for the same path.
        if !upload_publication::queued() {
            journal::remove(&scope, &id).await?;
        }
        fs::emit_upload_event(app, tid, 100, size, size);
        Ok(committed.id.to_string())
    };
    tokio::select! {
        result=transfer=>result,
        _=&mut stop=>{
            state.cancelled_transfers.write().await.remove(tid);
            Err("Transfer cancelled".into())
        }
    }
}
