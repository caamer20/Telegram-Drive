//! Account- and session-bound reads. Only authenticated ciphertext headers
//! may be cached on disk. Plaintext records live in one bounded RAM buffer.
use super::*;
use crate::crypto::{
    envelope::{decrypt_reader::DecryptReader, range::chunk_ciphertext_offset, EnvelopeHeader},
    policy,
    state::{CryptoState, UnlockSessionId},
};
use sha2::{Digest, Sha256};

/// An old listener can still be draining after the user has revoked
/// exposure or rotated the link. Its consent expires at request_restart,
/// before graceful shutdown and without affecting the user's vault.
#[derive(Clone)]
pub(super) struct Consent {
    state: CryptoState,
    lifecycle: Arc<crate::server_lifecycle::LocalServerLifecycle>,
    listener: u64,
}

impl Consent {
    pub(super) fn generation(&self) -> Option<u64> {
        self.lifecycle
            .is_current(self.listener)
            .then(|| self.state.vault_generation())
    }

    pub(super) fn unlocked(&self) -> bool {
        self.generation().is_some() && !self.state.is_locked()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Exposure {
    generation: u64,
    session: UnlockSessionId,
    document: i64,
    header: [u8; 32],
    name: [u8; 32],
}

pub(super) fn fingerprint(path: &str) -> [u8; 32] {
    Sha256::digest(path.as_bytes()).into()
}

impl Exposure {
    pub(super) fn validate(&self, consent: &Consent) -> FsResult<()> {
        consent
            .state
            .validate_session(self.session)
            .map_err(|_| FsError::Forbidden)?;
        if Some(self.generation) != consent.generation() {
            return Err(FsError::Forbidden);
        }
        Ok(())
    }
}

struct Opened {
    access: Exposure,
    header: EnvelopeHeader,
    reader: DecryptReader,
    name: String,
}

impl TelegramDavFs {
    pub(crate) fn with_unlocked_encrypted(
        mut self,
        state: CryptoState,
        enabled: bool,
        lifecycle: Arc<crate::server_lifecycle::LocalServerLifecycle>,
        listener: u64,
    ) -> Self {
        self.consent = enabled.then_some(Consent {
            state,
            lifecycle,
            listener,
        });
        self
    }

    pub(super) fn generation(&self) -> Option<u64> {
        self.consent.as_ref().and_then(Consent::generation)
    }

    async fn decrypt_header(
        &self,
        folder: Option<i64>,
        message: &grammers_client::types::Message,
        client: &grammers_client::Client,
    ) -> FsResult<Opened> {
        let consent = self.consent.as_ref().ok_or(FsError::Forbidden)?;
        let generation = consent.generation().ok_or(FsError::Forbidden)?;
        let (session, key) = consent
            .state
            .current_credential()
            .map_err(|_| FsError::Forbidden)?;
        let account = self.account()?;
        let media = message.media().ok_or(FsError::Forbidden)?;
        let Media::Document(document) = &media else {
            return Err(FsError::Forbidden);
        };
        admit(&self.state, &account, Operation::Download).await?;
        let record = crate::commands::fs::resolve_remote_envelope(
            &account,
            client,
            folder,
            message.id(),
            &media,
            message.text(),
        )
        .await;
        if let Err(error) = &record {
            remember_wait(&self.state, &account, Operation::Download, error).await?;
        }
        let record = record
            .map_err(|_| FsError::Forbidden)?
            .ok_or(FsError::Forbidden)?;
        let bytes = record.header_blob.as_deref().ok_or(FsError::Forbidden)?;
        let header = EnvelopeHeader::parse(bytes).map_err(|_| FsError::Forbidden)?;
        let reader = crate::commands::fs::initialize_tdenc2_decryptor(bytes, Some(&key), None)
            .map_err(|_| FsError::Forbidden)?;
        let local = crate::workspace::encrypted_alias::read(&account, document.id(), &record, &key)
            .await
            .map_err(|_| FsError::Forbidden)?;
        let name = if let Some(alias) = local {
            alias
        } else if !reader.metadata_plaintext().is_empty() {
            let metadata: serde_json::Value = serde_json::from_slice(reader.metadata_plaintext())
                .map_err(|_| FsError::Forbidden)?;
            if metadata["schema_version"] != 1 {
                return Err(FsError::Forbidden);
            }
            metadata["original_name"]
                .as_str()
                .filter(|name| !name.is_empty())
                .ok_or(FsError::Forbidden)?
                .to_owned()
        } else {
            record.remote_name.clone()
        };
        let access = Exposure {
            generation,
            session,
            document: document.id(),
            header: Sha256::digest(bytes).into(),
            name: fingerprint(&name),
        };
        self.account()?;
        access.validate(consent)?;
        Ok(Opened {
            access,
            header,
            reader,
            name,
        })
    }

    pub(super) async fn expose(
        &self,
        row: &mut DavFolderFile,
        folder: Option<i64>,
        message: &grammers_client::types::Message,
        client: &grammers_client::Client,
    ) {
        // Unsupported, corrupt, wrong-key and prompt-only envelopes stay sealed.
        if let Ok(opened) = self.decrypt_header(folder, message, client).await {
            row.name = opened.name;
            row.size = opened.reader.plaintext_length();
            row.access = Some(opened.access);
        }
    }

    pub(super) async fn current_message(
        &self,
        folder: Option<i64>,
        id: i32,
    ) -> FsResult<(grammers_client::Client, grammers_client::types::Message)> {
        admit(&self.state, &self.account()?, Operation::Download).await?;
        let client = self.client().await?;
        let peer = self
            .telegram(
                Operation::Download,
                resolve_peer(&client, folder, &self.state.peer_cache),
            )
            .await?;
        #[cfg(feature = "native-e2e")]
        if self.fixture_catalog {
            self.telegram(Operation::Download, async {
                crate::native_e2e::dav_wait::call("get").map_err(map_error)
            })
            .await?;
            let message = crate::native_e2e::encrypted_moves::lookup(&client, &peer, &[id])
                .and_then(|messages| messages.into_iter().flatten().next())
                .ok_or(FsError::Forbidden)?;
            return Ok((client, message));
        }
        #[cfg(feature = "native-e2e")]
        if let Some(rows) = crate::native_e2e::multipart::scan(&client, &peer) {
            return rows
                .into_iter()
                .find(|m| m.id() == id)
                .map(|m| (client, m))
                .ok_or(FsError::NotFound);
        }
        let message = self
            .telegram(
                Operation::Download,
                client.get_messages_by_id(&peer, &[id]).map_err(map_error),
            )
            .await?
            .into_iter()
            .flatten()
            .next()
            .ok_or(FsError::NotFound)?;
        self.account()?;
        Ok((client, message))
    }

    pub(super) async fn open_encrypted(&self, node: &DavNode) -> FsResult<Box<dyn DavFile>> {
        let DavNode::File {
            folder_id,
            message_id,
            access: Some(expected),
            ..
        } = node
        else {
            return Err(FsError::Forbidden);
        };
        let consent = self.consent.as_ref().ok_or(FsError::Forbidden)?;
        expected.validate(consent)?;
        let (client, message) = self.current_message(*folder_id, *message_id).await?;
        let opened = self.decrypt_header(*folder_id, &message, &client).await?;
        if *expected != opened.access {
            return Err(FsError::Forbidden);
        }
        let mut file = EncryptedRead {
            account: self.account()?,
            fs: self.clone(),
            client,
            media: message.media().ok_or(FsError::Forbidden)?,
            access: opened.access,
            header: opened.header,
            reader: opened.reader,
            next_record: 0,
            cache: None,
        };
        if file.reader.plaintext_length() == 0 {
            let bytes = file
                .ciphertext(
                    file.header.core.header_length.into(),
                    policy::FINAL_RECORD_CIPHERTEXT_SIZE,
                )
                .await?;
            file.reader
                .feed(&bytes)
                .and_then(|_| file.reader.finish())
                .map_err(|_| FsError::Forbidden)?;
        }
        file.validate()?;
        Ok(Box::new(TelegramDavFile::ReadEncrypted {
            file: Box::new(file),
            position: 0,
            metadata: node.metadata(),
        }))
    }
}

pub(super) struct EncryptedRead {
    pub(super) account: AccountGuard,
    fs: TelegramDavFs,
    client: grammers_client::Client,
    media: Media,
    access: Exposure,
    header: EnvelopeHeader,
    reader: DecryptReader,
    next_record: u32,
    cache: Option<(u32, Bytes)>,
}

impl EncryptedRead {
    pub(super) fn validate(&self) -> FsResult<()> {
        self.account.validate().map_err(|_| FsError::Forbidden)?;
        self.access
            .validate(self.fs.consent.as_ref().ok_or(FsError::Forbidden)?)
    }

    async fn ciphertext(&self, start: u64, count: usize) -> FsResult<Bytes> {
        self.validate()?;
        #[cfg(feature = "native-e2e")]
        if self.fs.fixture_catalog {
            use tokio::io::{AsyncReadExt, AsyncSeekExt};
            while start >= 1048576 && self.account.root.join("webdav-record-hold").is_file() {
                self.validate()?;
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let mut file = tokio::fs::File::open(self.account.root.join("opaque.tdenc"))
                .await
                .map_err(io_error)?;
            file.seek(SeekFrom::Start(start)).await.map_err(io_error)?;
            let mut bytes = vec![0; count];
            file.read_exact(&mut bytes).await.map_err(io_error)?;
            return Ok(bytes.into());
        }
        read_media_range(
            &self.fs.state,
            &self.account,
            &self.client,
            &self.media,
            start,
            count,
            || self.validate(),
        )
        .await
    }

    async fn load_record(&mut self, i: u32) -> FsResult<()> {
        if self.cache.as_ref().is_some_and(|(cached, _)| *cached == i) {
            return Ok(());
        }
        let size = self.reader.plaintext_length();
        let chunk = self.header.core.chunk_size;
        let offset = u64::from(self.header.core.header_length)
            + chunk_ciphertext_offset(i, chunk, size).map_err(|_| FsError::Forbidden)?;
        let len = (size - u64::from(i) * u64::from(chunk)).min(u64::from(chunk)) as usize;
        // A contiguous read from the start holds the last data record until
        // the final digest authenticates. Other seeks authenticate each record.
        let sequential = i == self.next_record;
        let final_record = sequential
            && i.checked_add(1)
                == Some(
                    self.header
                        .core
                        .chunk_count()
                        .map_err(|_| FsError::Forbidden)?,
                );
        let needed = len
            + policy::AEAD_TAG_LENGTH
            + if final_record {
                policy::FINAL_RECORD_CIPHERTEXT_SIZE
            } else {
                0
            };
        let bytes = self.ciphertext(offset, needed).await?;
        self.validate()?;
        if bytes.len() != needed {
            return Err(FsError::Forbidden);
        }
        let plain = if sequential {
            self.reader.feed(&bytes)
        } else {
            self.reader.decrypt_chunk_at(i, &bytes)
        }
        .map_err(|_| FsError::Forbidden)?;
        if final_record {
            self.reader.finish().map_err(|_| FsError::Forbidden)?;
        }
        if plain.len() != len {
            return Err(FsError::Forbidden);
        }
        if sequential {
            self.next_record += 1;
        }
        self.cache = Some((i, Bytes::from_owner(plain)));
        Ok(())
    }

    pub(super) async fn read(&mut self, position: &mut u64, count: usize) -> FsResult<Bytes> {
        self.validate()?;
        let remaining = self.reader.plaintext_length().saturating_sub(*position);
        if count == 0 || remaining == 0 {
            return Ok(Bytes::new());
        }
        let chunk = u64::from(self.header.core.chunk_size);
        let index = u32::try_from(*position / chunk).map_err(|_| FsError::Forbidden)?;
        let start = (*position % chunk) as usize;
        let wanted = count.min((chunk as usize - start).min(remaining.min(chunk) as usize));
        let mut reservation =
            BandwidthReservation::download(self.fs.bandwidth.clone(), wanted as u64)
                .map_err(|_| FsError::InsufficientStorage)?;
        self.load_record(index).await?;
        let network = &self.fs.network;
        network
            .pacer
            .wait(network, crate::traffic::Direction::Download, wanted, || {
                self.validate().map_err(|e| e.to_string())
            })
            .await
            .map_err(|_| FsError::Forbidden)?;
        let data = &self.cache.as_ref().ok_or(FsError::Forbidden)?.1;
        let end = start
            .checked_add(wanted)
            .filter(|end| *end <= data.len())
            .ok_or(FsError::Forbidden)?;
        let bytes = data.slice(start..end);
        self.validate()?;
        *position += bytes.len() as u64;
        reservation.commit();
        Ok(bytes)
    }
}

// PROPFIND may have already serialized a private name. Guard queued XML
// and GET chunks at the HTTP boundary as well as checking each file read.
pub(super) struct VaultBody {
    pub(super) consent: Consent,
    pub(super) generation: u64,
    pub(super) body: actix_web::body::BoxBody,
}
impl actix_web::body::MessageBody for VaultBody {
    type Error = Box<dyn std::error::Error>;
    fn size(&self) -> actix_web::body::BodySize {
        self.body.size()
    }
    fn poll_next(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<Bytes, Self::Error>>> {
        let me = self.get_mut();
        let next = std::pin::Pin::new(&mut me.body).poll_next(cx);
        if me.consent.generation() != Some(me.generation) {
            return std::task::Poll::Ready(Some(Err("Vault authorization revoked".into())));
        }
        next
    }
}
