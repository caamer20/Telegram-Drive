//! Publication and crash recovery for opaque TDMP1 objects. A send with
//! an uncertain outcome is never blindly repeated.
use super::{journal, Object, Part, Scope, TdmpManifest};
use crate::{
    bandwidth::{BandwidthManager, BandwidthReservation},
    commands::{
        flood::{Operation, Wait, DEFERRED},
        fs,
    },
    crypto::{
        policy,
        secret::{SecretBytes, SecretKey},
        state::CryptoState,
    },
    upload_publication,
    workspace::AccountGuard,
};
use grammers_client::types::{media::Uploaded, Media, Message};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    num::NonZeroI64,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};
use tauri::{AppHandle, Manager};
use tokio::io::{AsyncRead, AsyncReadExt, ReadBuf};
use zeroize::Zeroizing;

mod local;
pub(crate) use local::{required, upload};

pub(crate) struct Writer<'a> {
    pub key: Option<&'a SecretKey>,
    pub prompt: Option<&'a SecretBytes>,
    pub app: &'a AppHandle,
    pub session: Option<u64>,
}
impl Writer<'_> {
    fn mode(&self) -> &'static str {
        match (self.key.is_some(), self.prompt.is_some()) {
            (true, true) => "vault_and_passphrase",
            (true, false) => "vault",
            (false, true) => "passphrase",
            (false, false) => "standard",
        }
    }
    fn validate(&self, account: &AccountGuard) -> Result<(), String> {
        account.validate()?;
        if self.key.is_some() {
            let session = self.session.ok_or("Vault unlock session required")?;
            self.app
                .state::<CryptoState>()
                .validate_session(session)
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }
    async fn encode(&self, plaintext: &[u8]) -> Result<Vec<u8>, String> {
        if plaintext.len() > super::MAX_MANIFEST {
            return Err("Multipart payload exceeds its bound".into());
        }
        if self.mode() == "standard" {
            return Ok(plaintext.to_vec());
        }
        let mut stream = fs::protected_upload_stream_off_worker(
            plaintext,
            plaintext.len() as u64,
            self.mode(),
            self.key,
            self.prompt,
            Default::default(),
            None,
        )
        .await?;
        let mut bytes = Vec::new();
        stream
            .reader
            .read_to_end(&mut bytes)
            .await
            .map_err(|e| e.to_string())?;
        Ok(bytes)
    }
    // Require every selected slot to open independently. In particular a
    // matching vault may not mask a changed passphrase on restart.
    async fn decode(&self, bytes: &[u8]) -> Result<Zeroizing<Vec<u8>>, String> {
        if bytes.len() > super::MAX_PROTECTED_MANIFEST {
            return Err("Invalid multipart journal payload".into());
        }
        if self.mode() == "standard" {
            return Ok(Zeroizing::new(bytes.to_vec()));
        }
        let header =
            crate::crypto::envelope::EnvelopeHeader::parse(bytes).map_err(|e| e.to_string())?;
        if header.key_slots.len()
            != usize::from(self.key.is_some()) + usize::from(self.prompt.is_some())
            || header.core.total_plaintext_length > super::MAX_MANIFEST as u64
        {
            return Err("Protected multipart policy changed".into());
        }
        let (header, body) = bytes.split_at(header.core.header_length as usize);
        let mut decoded = None;
        for (key, prompt) in [(self.key, None), (None, self.prompt)] {
            if key.is_none() && prompt.is_none() {
                continue;
            }
            let (mut reader, _) =
                fs::initialize_tdenc2_decryptor_off_worker(header, key, prompt).await?;
            let data = reader.feed(body).map_err(|e| e.to_string())?;
            reader.finish().map_err(|e| e.to_string())?;
            decoded = Some(data);
        }
        decoded.ok_or_else(|| "Multipart credentials required".into())
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Publication {
    pub objects: Vec<Object>,
    pub remote_sha256: String,
}

pub(crate) async fn trusted_publication(
    scope: &Scope<'_>,
    manifest_id: i32,
) -> Result<Option<Publication>, String> {
    journal::get(scope, &format!("published:{manifest_id}")).await
}

#[derive(Serialize, Deserialize)]
struct Receipt {
    name: String,
    size: u64,
    token: NonZeroI64,
    remote_sha256: String,
    object: Option<Object>,
    proof: Proof,
    // A definite refusal permits retry with the original publication ID.
    // Missing (including legacy rows) means reconcile before any new send.
    #[serde(default)]
    refused: bool,
}
#[derive(Serialize, Deserialize)]
enum Proof {
    Slice {
        commitment: String,
        header: Option<String>,
    },
    Manifest(Vec<u8>),
}

fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn random_id() -> NonZeroI64 {
    loop {
        if let Some(id) = NonZeroI64::new(rand::random()) {
            return id;
        }
    }
}

enum Transmission {
    Telegram(Uploaded),
    #[cfg(feature = "native-e2e")]
    Fixture(Vec<u8>),
}

struct HashReader<'a, R> {
    input: R,
    hash: Sha256,
    whole: Option<&'a mut Sha256>,
    count: u64,
}
impl<'a, R> HashReader<'a, R> {
    fn new(input: R, whole: Option<&'a mut Sha256>) -> Self {
        Self {
            input,
            hash: Sha256::new(),
            whole,
            count: 0,
        }
    }
    fn digest(&self, size: u64) -> Result<String, String> {
        if self.count != size {
            return Err("Multipart source length changed".into());
        }
        Ok(format!("{:x}", self.hash.clone().finalize()))
    }
}
impl<R: AsyncRead + Unpin> AsyncRead for HashReader<'_, R> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        out: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let this = self.get_mut();
        let before = out.filled().len();
        std::task::ready!(Pin::new(&mut this.input).poll_read(cx, out))?;
        let bytes = &out.filled()[before..];
        this.count += bytes.len() as u64;
        this.hash.update(bytes);
        if let Some(hash) = &mut this.whole {
            hash.update(bytes);
        }
        Poll::Ready(Ok(()))
    }
}

type Prepared = (Transmission, BandwidthReservation);

async fn ready(scope: &Scope<'_>, app: &AppHandle) -> Result<(), String> {
    app.state::<crate::TelegramState>()
        .wait_for_operation(scope.account, Operation::Upload(scope.folder), "", false)
        .await
}

async fn transmit<R: AsyncRead + Unpin + Send>(
    scope: &Scope<'_>,
    writer: &Writer<'_>,
    input: &mut R,
    size: u64,
    name: &str,
    prior_token: Option<NonZeroI64>,
) -> Result<(Prepared, Receipt), String> {
    use crate::traffic::{Direction, Reader, Traffic};
    if size == 0 || size > super::PART_SIZE {
        return Err("Multipart object exceeds the stored-size limit".into());
    }
    writer.validate(scope.account)?;
    ready(scope, writer.app).await?;
    let token = prior_token.unwrap_or_else(random_id);
    let quota = writer.app.state::<Arc<BandwidthManager>>().inner().clone();
    // Slice reservations must not inherit the queue's attempt counter.
    // Skipping committed slices on retry would otherwise reuse earlier indices.
    let hold = upload_publication::with_upload_id(scope.account.owner, token, false, async {
        BandwidthReservation::upload(quota.clone(), size)
    })
    .await?;
    let traffic = Traffic {
        network: writer
            .app
            .state::<Arc<crate::vpn_optimizer::NetworkConfig>>()
            .inner()
            .clone(),
        account: scope.account.clone(),
        direction: Direction::Upload,
    };
    let input = Reader::new(input, traffic)
        .for_upload(&writer.app.state::<crate::TelegramState>(), scope.folder);
    let mut reader = HashReader::new(input, None);
    let transmit = async {
        #[cfg(feature = "native-e2e")]
        if crate::native_e2e::multipart::installed() {
            if size > 3 * 1024 * 1024 {
                return Err("Oversized synthetic object".to_string());
            }
            let mut bytes = Vec::new();
            reader
                .read_to_end(&mut bytes)
                .await
                .map_err(|e| e.to_string())?;
            return Ok(Transmission::Fixture(bytes));
        }
        crate::resumable_upload::TelegramSink {
            client: scope.client,
            state: &writer.app.state::<crate::TelegramState>(),
            account: scope.account,
            folder: scope.folder,
        }
        .upload_stream(
            &mut reader,
            usize::try_from(size).map_err(|e| e.to_string())?,
            name.to_string(),
        )
        .await
        .map(Transmission::Telegram)
        .map_err(crate::commands::utils::map_error)
    }
    .await?;
    let remote_sha256 = reader.digest(size)?;
    writer.validate(scope.account)?;
    Ok((
        (transmit, hold),
        Receipt {
            refused: false,
            name: name.into(),
            size,
            token,
            remote_sha256,
            object: None,
            proof: Proof::Manifest(Vec::new()),
        },
    ))
}

impl Receipt {
    async fn send(
        &self,
        scope: &Scope<'_>,
        data: Transmission,
    ) -> Result<(i32, Option<Object>), String> {
        let caption = if matches!(self.proof, Proof::Manifest(_)) {
            "TDMP1"
        } else {
            "TDMP1_PART"
        };
        let mime = if self.name.ends_with(".json") {
            "application/json"
        } else {
            "application/octet-stream"
        };
        match data {
            #[cfg(feature = "native-e2e")]
            Transmission::Fixture(bytes) => {
                let message = crate::native_e2e::multipart::publish(
                    scope.client,
                    scope.peer,
                    self.name.clone(),
                    caption.into(),
                    mime.into(),
                    self.token.get(),
                    bytes,
                )?;
                crate::native_e2e::multipart::after_acceptance().await;
                Ok((message.id(), Some(self.check(scope, &message)?)))
            }
            Transmission::Telegram(file) => {
                let mut media = upload_publication::document(file, None);
                media.mime_type = mime.into();
                let mut posts = Vec::new();
                let observed = &mut posts;
                let sent = upload_publication::publish_with(
                    self.token.get(),
                    grammers_session::types::PeerRef::from(scope.peer).into(),
                    media.into(),
                    caption.into(),
                    |request| async move {
                        use grammers_tl_types::enums::{Update, Updates};
                        let reply = scope
                            .client
                            .invoke(&request)
                            .await
                            .map_err(crate::commands::utils::map_error)?;
                        let updates = match &reply {
                            Updates::Updates(reply) => reply.updates.as_slice(),
                            Updates::Combined(reply) => reply.updates.as_slice(),
                            Updates::UpdateShort(reply) => std::slice::from_ref(&reply.update),
                            _ => &[],
                        };
                        for update in updates {
                            let raw = match update {
                                Update::NewMessage(u) => &u.message,
                                Update::NewChannelMessage(u) => &u.message,
                                _ => continue,
                            };
                            if !matches!(raw, grammers_tl_types::enums::Message::Message(_)) {
                                continue;
                            }
                            observed.push(Message::from_raw(
                                scope.client,
                                raw.clone(),
                                None,
                                &grammers_client::types::PeerMap::new([], []),
                            ));
                        }
                        Ok(reply)
                    },
                )
                .await?;
                // The random-id mapping selects exactly one original message
                // from the same RPC. Unrelated updates do not bind the send.
                let mut matches = posts.iter().filter(|message| {
                    message.id() == sent && message.peer_ref().id == scope.peer.id()
                });
                let object = matches
                    .next()
                    .map(|message| self.check(scope, message))
                    .transpose()?;
                if matches.next().is_some() {
                    return Err("Ambiguous multipart publication receipt".into());
                }
                Ok((sent, object))
            }
        }
    }

    async fn recover(&self, scope: &Scope<'_>, app: &AppHandle) -> Result<Message, String> {
        let mut found = None;
        let mut consider = |message: Message| -> Result<(), String> {
            if matches!(message.media(),Some(Media::Document(doc)) if doc.name()==self.name)
                && found.replace(message).is_some()
            {
                return Err("Ambiguous multipart receipts; no further objects were posted".into());
            }
            Ok(())
        };
        #[cfg(feature = "native-e2e")]
        let fixture = crate::native_e2e::multipart::scan(scope.client, scope.peer);
        #[cfg(not(feature = "native-e2e"))]
        let fixture: Option<Vec<Message>> = None;
        if let Some(messages) = fixture {
            for message in messages {
                consider(message)?;
            }
        } else {
            let mut messages = scope.client.iter_messages(scope.peer);
            while let Some(message) = messages.next().await.map_err(|e| e.to_string())? {
                scope.account.validate()?;
                consider(message)?;
            }
        }
        let message = found.ok_or(
            "Telegram has not confirmed the multipart publication; retry the same transfer",
        )?;
        self.check(scope, &message)?;
        if scope.remote_sha256(&message, app).await? != self.remote_sha256 {
            return Err("Multipart publication does not match the transmitted bytes".into());
        }
        Ok(message)
    }

    fn check(&self, scope: &Scope<'_>, message: &Message) -> Result<Object, String> {
        let object = Object::of(message, scope)?;
        if object.name != self.name || object.size != self.size {
            return Err("Telegram returned a different multipart object".into());
        }
        Ok(object)
    }

    async fn confirm(
        &mut self,
        scope: &Scope<'_>,
        writer: &Writer<'_>,
        id: &str,
        data: Option<Prepared>,
    ) -> Result<Object, String> {
        writer.validate(scope.account)?;
        if let Some(saved) = &self.object {
            scope.verify(std::slice::from_ref(saved)).await?;
            return Ok(saved.clone());
        }
        let message = if let Some((data, mut hold)) = data {
            ready(scope, writer.app).await?;
            // An interruption after this commit must reconcile, not repeat
            // the send based on a guessed message ID or opaque filename.
            journal::put(scope, id, self).await?;
            writer.validate(scope.account)?;
            let quota = writer.app.state::<Arc<BandwidthManager>>();
            let charge = match hold.commit_before_send() {
                Ok(charge) => charge,
                Err(error) => {
                    // No send has taken place, so there is nothing to reconcile.
                    self.refused = true;
                    journal::put(scope, id, self).await?;
                    return Err(error);
                }
            };
            let reply = self.send(scope, data).await;
            if let Err(error) = &reply {
                if let Some(wait) = Wait::parse(error) {
                    // No Telegram object was accepted. Save the deadline and
                    // allow only this known rejection to be transmitted again.
                    // Release this exact charge before another async operation.
                    let released = charge.refused(&quota);
                    let saved = writer
                        .app
                        .state::<crate::TelegramState>()
                        .record_wait(scope.account, Operation::Upload(scope.folder), wait)
                        .await;
                    self.refused = true;
                    journal::put(scope, id, self).await?;
                    saved?;
                    released?;
                    return Err(DEFERRED.into());
                }
            }
            // Preserve the conservative charge on an uncertain outcome.
            // Such a receipt can only be reconciled, never blindly replayed.
            quota.finalized_upload(&scope.account.owner.to_string(), self.token);
            crate::file_inventory::changed(scope.account, scope.folder, &[])?;
            let (sent, bound) = reply?;
            if let Some(object) = bound {
                // Pin the Telegram document from the authenticated reply before
                // checking the current message. A later edit cannot replace the pin.
                self.object = Some(object.clone());
                journal::put(scope, id, self).await?;
                scope.verify(std::slice::from_ref(&object)).await?;
                writer.validate(scope.account)?;
                return Ok(object);
            }
            // A short receipt can name just the message, which remains
            // editable. Establish document identity using every encoded byte.
            let message = scope
                .messages(&[sent])
                .await?
                .pop()
                .flatten()
                .ok_or("Missing multipart receipt")?;
            self.check(scope, &message)?;
            if scope.remote_sha256(&message, writer.app).await? != self.remote_sha256 {
                return Err("Multipart receipt does not match the transmitted bytes".into());
            }
            message
        } else {
            let message = self.recover(scope, writer.app).await?;
            // The previous process could have stopped after committing the
            // charge but before receiving the acknowledgement.
            writer
                .app
                .state::<Arc<BandwidthManager>>()
                .finalized_upload(&scope.account.owner.to_string(), self.token);
            message
        };
        let object = self.check(scope, &message)?;
        writer.validate(scope.account)?;
        self.object = Some(object.clone());
        journal::put(scope, id, self).await?;
        Ok(object)
    }
}

pub(crate) async fn publish_manifest(
    scope: &Scope<'_>,
    manifest: &TdmpManifest,
    objects: &[Object],
    writer: &Writer<'_>,
    operation: &str,
) -> Result<Object, String> {
    writer.validate(scope.account)?;
    let body = Zeroizing::new(manifest.encode()?);
    if manifest.encrypted != (writer.mode() != "standard")
        || objects.len() != manifest.parts.len()
        || objects.iter().zip(&manifest.parts).any(|(object, part)| {
            object.id != part.message_id
                || object.size != part.ciphertext_size
                || object.name
                    != super::part_name(&manifest.file_uuid, part.index, manifest.encrypted)
        })
    {
        return Err("Multipart manifest does not describe the verified slices".into());
    }
    scope.verify(objects).await?;
    let name = manifest.filename();
    let id = format!("manifest:{operation}");
    let (mut receipt, data) = if let Some(receipt) = journal::get::<Receipt>(scope, &id).await? {
        let Proof::Manifest(bytes) = &receipt.proof else {
            return Err("Invalid manifest checkpoint".into());
        };
        if receipt.name != name
            || sha(bytes) != receipt.remote_sha256
            || *writer.decode(bytes).await? != *body
        {
            return Err("Manifest inputs changed while publication was pending".into());
        }
        if receipt.refused {
            let (data, mut retry) = transmit(
                scope,
                writer,
                &mut bytes.as_slice(),
                bytes.len() as u64,
                &name,
                Some(receipt.token),
            )
            .await?;
            retry.proof = receipt.proof;
            (retry, Some(data))
        } else {
            (receipt, None)
        }
    } else {
        let bytes = writer.encode(&body).await?;
        let (data, mut receipt) = transmit(
            scope,
            writer,
            &mut bytes.as_slice(),
            bytes.len() as u64,
            &name,
            None,
        )
        .await?;
        receipt.proof = Proof::Manifest(bytes);
        (receipt, Some(data))
    };
    let object = receipt.confirm(scope, writer, &id, data).await?;
    TdmpManifest::parse(&body, object.id)?;
    let mut objects = objects.to_vec();
    objects.push(object.clone());
    scope.verify(&objects).await?;
    writer.validate(scope.account)?;
    let publication = Publication {
        objects,
        remote_sha256: receipt.remote_sha256,
    };
    journal::put(scope, &format!("published:{}", object.id), &publication).await?;
    Ok(object)
}
