use crate::files;
use reqwest::{
    blocking::{multipart, Client, RequestBuilder, Response},
    header::HeaderValue,
    redirect, Method, StatusCode,
};
use same_file::Handle;
use serde_json::Value;
use std::{env, fs::File, io::Read, path::Path, time::Duration};
use url::Url;

pub(crate) struct Error(pub u8, pub String);
pub(crate) type Result<T> = std::result::Result<T, Error>;
pub(crate) fn invalid(text: &str) -> Error {
    Error(2, text.into())
}
pub(crate) fn failed(text: &str) -> Error {
    Error(4, text.into())
}

const KEY_LIMIT: usize = 4096;

struct Key {
    header: HeaderValue,
    file: Option<Handle>,
}

impl Key {
    fn load(path: Option<&Path>) -> Result<Self> {
        let missing = || {
            Error(
                3,
                "Provide a valid key using TD_API_KEY or --api-key-file".into(),
            )
        };
        let (text, file) = if let Some(path) = path {
            if !path.is_file() {
                return Err(missing());
            }
            let mut file = File::open(path).map_err(|_| missing())?;
            let mut text = String::new();
            (&mut file)
                .take((KEY_LIMIT + 3) as u64)
                .read_to_string(&mut text)
                .map_err(|_| missing())?;
            if text.ends_with('\n') {
                text.pop();
                if text.ends_with('\r') {
                    text.pop();
                }
            }
            (text, Some(Handle::from_file(file).map_err(|_| missing())?))
        } else {
            (env::var("TD_API_KEY").map_err(|_| missing())?, None)
        };
        if text.is_empty() || text.len() > KEY_LIMIT || !text.bytes().all(|b| b.is_ascii_graphic())
        {
            return Err(missing());
        }
        let mut header = HeaderValue::from_str(&text).map_err(|_| missing())?;
        header.set_sensitive(true);
        Ok(Self { header, file })
    }
}

// Check the literal spelling before URL normalization. Never let the HTTP
// library resolve a hostname, even localhost, or accept alternate IP syntax.
fn origin() -> Result<Url> {
    let bad = || invalid("TD_API_URL must be an HTTP loopback origin");
    let raw = match env::var("TD_API_URL") {
        Ok(value) => value,
        Err(env::VarError::NotPresent) => "http://127.0.0.1:8550".into(),
        Err(_) => return Err(bad()),
    };
    let authority = raw.strip_prefix("http://").ok_or_else(bad)?;
    let authority = authority.strip_suffix('/').unwrap_or(authority);
    for (host, address) in [
        ("127.0.0.1", "127.0.0.1"),
        ("localhost", "127.0.0.1"),
        ("[::1]", "[::1]"),
    ] {
        if let Some(suffix) = authority.strip_prefix(host) {
            let port = if suffix.is_empty() {
                80
            } else {
                let digits = suffix.strip_prefix(':').ok_or_else(bad)?;
                if !digits.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(bad());
                }
                digits
                    .parse::<u16>()
                    .ok()
                    .filter(|port| *port != 0)
                    .ok_or_else(bad)?
            };
            return Url::parse(&format!("http://{address}:{port}/")).map_err(|_| bad());
        }
    }
    Err(bad())
}

pub(crate) struct Api {
    base: Url,
    http: Client,
    key: Option<Key>,
    upload_batch: Option<HeaderValue>,
}

impl Api {
    pub fn open(key_file: Option<&Path>, public: bool) -> Result<Self> {
        let base = origin()?;
        let key = if public {
            None
        } else {
            Some(Key::load(key_file)?)
        };
        let http = Client::builder()
            .no_proxy()
            .redirect(redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(3600))
            .build()
            .map_err(|_| failed("Cannot create the loopback client"))?;
        Ok(Self {
            base,
            http,
            key,
            upload_batch: None,
        })
    }

    fn request(&self, method: Method, route: &str) -> RequestBuilder {
        let mut url = self.base.clone();
        url.set_path(&format!("/api/v1/{route}"));
        let mut request = self.http.request(method.clone(), url);
        if let Some(key) = &self.key {
            request = request.header("X-API-Key", key.header.clone());
        }
        if route == "files" && method == Method::POST {
            if let Some(batch) = &self.upload_batch {
                request = request.header("X-Upload-Batch", batch.clone());
            }
        }
        request
    }

    pub fn begin_upload_batch(&mut self) -> Result<()> {
        let response = self.json(self.request(Method::POST, "upload-batches"))?;
        let token = response["token"]
            .as_str()
            .filter(|token| token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(|| failed("Server cannot bind uploads to one account. Update the desktop app before a recursive upload."))?;
        let mut token =
            HeaderValue::from_str(token).map_err(|_| failed("Invalid upload batch response"))?;
        token.set_sensitive(true);
        self.upload_batch = Some(token);
        Ok(())
    }

    fn send(request: RequestBuilder) -> Result<Response> {
        let response = request
            .send()
            .map_err(|_| failed("Loopback request failed"))?;
        let status = response.status();
        if !status.is_success() {
            let code = if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
                3
            } else {
                4
            };
            // Untrusted response bodies and redirect locations may reflect credentials.
            return Err(Error(
                code,
                format!("Request refused (HTTP {})", status.as_u16()),
            ));
        }
        Ok(response)
    }

    fn json(&self, request: RequestBuilder) -> Result<Value> {
        let response = Self::send(request)?;
        let incomplete = response
            .headers()
            .get("X-Inventory-Complete")
            .is_some_and(|v| v == "false");
        const LIMIT: u64 = 64 * 1024 * 1024;
        let mut data = Vec::new();
        response
            .take(LIMIT + 1)
            .read_to_end(&mut data)
            .map_err(|_| failed("Incomplete response"))?;
        if data.len() as u64 > LIMIT {
            return Err(failed("Response exceeds 64 MiB"));
        }
        let value: Value =
            serde_json::from_slice(&data).map_err(|_| failed("Invalid API response"))?;
        if let Some(batch) = &self.upload_batch {
            if reflects(
                &value,
                batch.to_str().map_err(|_| failed("Invalid upload batch"))?,
            ) {
                return Err(failed("API response contains a private batch token"));
            }
        }
        if let Some(key) = &self.key {
            if reflects(
                &value,
                key.header.to_str().map_err(|_| failed("Invalid header"))?,
            ) {
                return Err(failed("API response contains credentials"));
            }
        }
        if incomplete || value.get("complete").and_then(Value::as_bool) == Some(false) {
            eprintln!("td: inventory incomplete. Older files may be missing.");
        }
        Ok(value)
    }

    pub fn get(&self, route: &str) -> Result<Value> {
        self.json(self.request(Method::GET, route))
    }

    pub fn list(
        &self,
        folder: Option<&str>,
        page: Option<u32>,
        limit: Option<u32>,
    ) -> Result<Value> {
        #[derive(serde::Serialize)]
        struct Filter<'a> {
            folder_id: Option<&'a str>,
            page: Option<u32>,
            limit: Option<u32>,
        }
        self.json(self.request(Method::GET, "files").query(&Filter {
            folder_id: folder,
            page,
            limit,
        }))
    }

    pub fn search(&self, query: &str, folder: Option<&str>) -> Result<Value> {
        let mut req = self
            .request(Method::GET, "files/search")
            .query(&[("q", query)]);
        if let Some(id) = folder {
            req = req.query(&[("folder_id", id)]);
        }
        self.json(req)
    }

    pub fn upload(&self, path: &Path, folder: Option<i64>) -> Result<Value> {
        let file = files::open_regular(path)?;
        if let Some(secret) = self.key.as_ref().and_then(|key| key.file.as_ref()) {
            let handle = file
                .try_clone()
                .and_then(Handle::from_file)
                .map_err(|_| invalid("Cannot check input identity"))?;
            if &handle == secret {
                return Err(invalid("Refusing to upload the API key file"));
            }
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|name| !name.chars().any(char::is_control))
            .ok_or_else(|| invalid("Invalid upload filename"))?;
        let len = file
            .metadata()
            .map_err(|_| invalid("Cannot inspect upload"))?
            .len();
        let part = multipart::Part::reader_with_length(file, len).file_name(name.to_owned());
        let mut form = multipart::Form::new().part("file", part);
        if let Some(id) = folder {
            form = form.text("folder_id", id.to_string());
        }
        let reply = self.json(self.request(Method::POST, "files").multipart(form))?;
        if reply["id"].as_i64().is_none_or(|id| id <= 0) {
            return Err(failed("Upload not confirmed"));
        }
        Ok(reply)
    }

    pub fn remove(&self, id: i32, folder: Option<i64>) -> Result<Value> {
        let request = self.request(Method::DELETE, &format!("files/{id}"));
        let result = self.json(scoped(request, folder))?;
        if result["success"] != true {
            return Err(failed("Deletion not confirmed"));
        }
        Ok(result)
    }

    pub fn download(
        &self,
        id: i32,
        folder: Option<i64>,
        dest: &Path,
        expected_digest: Option<&str>,
    ) -> Result<Value> {
        let tmp = files::reserve(dest)?;
        let request = self.request(Method::GET, &format!("files/{id}/download"));
        let response = Self::send(scoped(request, folder))?;
        if response.status() != StatusCode::OK || response.headers().contains_key("content-range") {
            return Err(failed("Expected a complete download"));
        }
        files::publish(response, tmp, dest, id, expected_digest)
    }
}

fn scoped(request: RequestBuilder, folder: Option<i64>) -> RequestBuilder {
    match folder {
        Some(id) => request.query(&[("folder_id", id)]),
        None => request,
    }
}

fn reflects(value: &Value, secret: &str) -> bool {
    match value {
        Value::String(text) => text.contains(secret),
        Value::Array(items) => items.iter().any(|v| reflects(v, secret)),
        Value::Object(fields) => fields
            .iter()
            .any(|(k, v)| k.contains(secret) || reflects(v, secret)),
        _ => false,
    }
}
