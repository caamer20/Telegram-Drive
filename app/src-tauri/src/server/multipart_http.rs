use super::{select_range, unsatisfiable_range, RangeSelection, StreamTokenData};
use crate::{
    bandwidth::BandwidthManager,
    crypto::state::{CryptoState, OperationClass},
    multipart::{stream_reassembled, Object, Scope, StreamOptions},
    vpn_optimizer::NetworkConfig,
};
use actix_web::{web, HttpRequest, HttpResponse};
use futures::StreamExt;
use grammers_client::types::Message;
use std::sync::Arc;

pub(super) async fn respond(
    scope: Scope<'_>,
    message: &Message,
    req: &HttpRequest,
    auth: &StreamTokenData,
    token: &str,
    crypto: &CryptoState,
    credential: Option<u64>,
) -> HttpResponse {
    let Ok(object) = Object::of(message, &scope) else {
        return HttpResponse::Conflict().body("MULTIPART_INVALID");
    };
    let protected = object.name.ends_with(".tdenc");
    let generation = crypto.vault_generation();
    let key = if protected {
        let Some(handle) = credential.filter(|_| crypto.get_features().read_enabled) else {
            return HttpResponse::Locked().finish();
        };
        match crypto.operation_wrapping_key(handle, OperationClass::MediaStream) {
            Ok(key) => Some(key),
            Err(_) => return HttpResponse::Locked().finish(),
        }
    } else {
        None
    };
    let token = token.to_owned();
    let session_token = auth.token.clone();
    let monitor = protected.then(|| crypto.clone());
    let crypto = crypto.clone();
    let validate = Arc::new(move || {
        if !session_token.accepts(&token) {
            return Err("ACCOUNT_CHANGED".to_owned());
        }
        if protected
            && (generation != crypto.vault_generation()
                || credential.is_none_or(|h| {
                    crypto
                        .validate_operation(h, OperationClass::MediaStream)
                        .is_err()
                }))
        {
            return Err("VAULT_LOCKED".to_owned());
        }
        Ok(())
    });
    let mut options = StreamOptions {
        key,
        crypto: monitor,
        prompt: None,
        range: None,
        validate: validate.clone(),
        bandwidth: req
            .app_data::<web::Data<Arc<BandwidthManager>>>()
            .expect("Shared bandwidth accounting")
            .get_ref()
            .clone(),
        network: req
            .app_data::<web::Data<Arc<NetworkConfig>>>()
            .expect("Shared network state")
            .get_ref()
            .clone(),
    };
    let resolved = scope.resolve_read(message, &options).await;
    if validate().is_err() || scope.account.validate().is_err() {
        return HttpResponse::Forbidden().finish();
    }
    let Ok(resolved) = resolved else {
        return HttpResponse::Conflict().body("MULTIPART_INVALID");
    };
    let size = resolved.manifest.total_plaintext_size;
    let range = match select_range(req, size) {
        RangeSelection::Unsatisfiable => return unsatisfiable_range(size),
        RangeSelection::Full => None,
        RangeSelection::Partial(start, end) => Some((start, end)),
    };
    // A manifest is untrusted display metadata. Never render active HTML or
    // SVG in the loopback origin.
    let mime = match resolved.manifest.mime_type.as_str() {
        value if value.starts_with("video/") || value.starts_with("audio/") => value,
        value @ ("application/pdf" | "image/jpeg" | "image/png" | "image/gif" | "image/webp"
        | "image/avif") => value,
        _ => "application/octet-stream",
    }
    .to_owned();
    options.range = range;
    let stream = stream_reassembled(&scope, resolved, options).await;
    if validate().is_err() || scope.account.validate().is_err() {
        return HttpResponse::Forbidden().finish();
    }
    let Ok(stream) = stream else {
        return HttpResponse::Conflict().body("MULTIPART_VERIFICATION_FAILED");
    };
    let mut response = if range.is_some() {
        HttpResponse::PartialContent()
    } else {
        HttpResponse::Ok()
    };
    let length = if let Some((start, end)) = range {
        response.insert_header(("Content-Range", format!("bytes {start}-{end}/{size}")));
        end - start + 1
    } else {
        size
    };
    response
        .no_chunking(length)
        .insert_header(("Cache-Control", "private, no-store"))
        .insert_header(("X-Content-Type-Options", "nosniff"))
        .insert_header(("Content-Type", mime))
        .insert_header(("Accept-Ranges", "bytes"))
        .streaming(stream.map(|item| {
            item.map_err(|_| actix_web::error::ErrorBadGateway("Multipart stream interrupted"))
        }))
}
