use base64::{prelude::BASE64_STANDARD, Engine};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use zeroize::{ZeroizeOnDrop, Zeroizing};

pub trait AsyncReadWrite: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send> AsyncReadWrite for T {}

type BoxedStream = Box<dyn AsyncReadWrite>;

#[derive(Clone, ZeroizeOnDrop)]
pub struct BridgeCredentials {
    pub port: u16,
    pub username: String,
    pub password: String,
}

fn random_hex<const N: usize>() -> Result<String, String> {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut bytes = Zeroizing::new([0u8; N]);
    getrandom::getrandom(&mut bytes[..])
        .map_err(|_| "Unable to generate local proxy credentials".to_string())?;
    let mut text = String::with_capacity(N * 2);
    for &byte in bytes.iter() {
        text.push(HEX[(byte >> 4) as usize] as char);
        text.push(HEX[(byte & 15) as usize] as char);
    }
    Ok(text)
}

struct Upstream {
    host: String,
    port: u16,
    scheme: String,
    username: String,
    password: Zeroizing<String>,
    #[cfg(feature = "native-e2e")]
    fixture_root: Option<rustls::pki_types::CertificateDer<'static>>,
}

/// Start an authenticated loopback bridge with fresh credentials for this listener.
pub fn start_bridge(
    upstream_host: String,
    upstream_port: u16,
    upstream_scheme: String,
    upstream_username: String,
    upstream_password: String,
) -> Result<(BridgeCredentials, JoinHandle<()>), String> {
    start_listener(Upstream {
        host: upstream_host,
        port: upstream_port,
        scheme: upstream_scheme,
        username: upstream_username,
        password: Zeroizing::new(upstream_password),
        #[cfg(feature = "native-e2e")]
        fixture_root: None,
    })
}

#[cfg(feature = "native-e2e")]
pub fn start_https_fixture(
    port: u16,
    username: String,
    password: String,
    certificate: rustls::pki_types::CertificateDer<'static>,
) -> Result<(BridgeCredentials, JoinHandle<()>), String> {
    start_listener(Upstream {
        host: "127.0.0.1".into(),
        port,
        scheme: "https".into(),
        username,
        password: Zeroizing::new(password),
        fixture_root: Some(certificate),
    })
}

fn start_listener(upstream: Upstream) -> Result<(BridgeCredentials, JoinHandle<()>), String> {
    let upstream = Arc::new(upstream);
    // Bind to a random port on localhost
    let listener = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|socket| {
            socket.set_nonblocking(true)?;
            TcpListener::from_std(socket)
        })
        .map_err(|e| format!("Failed to bind local SOCKS5 bridge: {}", e))?;

    let local_port = listener
        .local_addr()
        .map_err(|e| format!("Failed to get local address: {}", e))?
        .port();

    let credentials = BridgeCredentials {
        port: local_port,
        username: random_hex::<16>()?,
        password: random_hex::<32>()?,
    };
    let expected = Arc::new(credentials.clone());
    log::info!("SOCKS5 bridge listening on 127.0.0.1:{}", local_port);

    let handle = tokio::spawn(async move {
        loop {
            match listener.accept().await {
                Ok((client_stream, client_addr)) => {
                    let upstream = upstream.clone();
                    let expected = expected.clone();
                    tokio::spawn(async move {
                        if let Err(e) = handle_client(client_stream, &expected, &upstream).await {
                            log::debug!("Bridge connection error for {}: {}", client_addr, e);
                        }
                    });
                }
                Err(e) => {
                    log::error!("SOCKS5 bridge accept error: {}", e);
                    break;
                }
            }
        }
    });

    Ok((credentials, handle))
}

/// Check a domain before constructing the HTTP authority. Binary IPs use std formatters.
fn validate_connect_target(host: &str, port: u16) -> Result<(), String> {
    if port == 0
        || host.is_empty()
        || host.len() > 253
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        return Err("Invalid proxy destination".into());
    }
    Ok(())
}

async fn authenticate(
    client_stream: &mut TcpStream,
    expected: &BridgeCredentials,
) -> Result<(), String> {
    // 1. SOCKS5 greeting
    let mut greeting = [0u8; 2];
    client_stream
        .read_exact(&mut greeting)
        .await
        .map_err(|e| format!("Failed reading greeting: {}", e))?;

    if greeting[0] != 0x05 {
        return Err(format!("Unsupported SOCKS version: {}", greeting[0]));
    }

    let num_methods = greeting[1] as usize;
    let mut methods = vec![0u8; num_methods];
    client_stream
        .read_exact(&mut methods)
        .await
        .map_err(|e| format!("Failed reading methods: {}", e))?;

    if !methods.contains(&0x02) {
        client_stream.write_all(&[0x05, 0xff]).await.ok();
        return Err("No acceptable auth methods".into());
    }
    client_stream
        .write_all(&[0x05, 0x02])
        .await
        .map_err(|e| format!("Failed writing auth selection: {}", e))?;

    // RFC 1929 uses a separate version and one-byte field lengths.
    let verified = async {
        if client_stream.read_u8().await? != 1 {
            return Ok::<_, std::io::Error>(false);
        }
        let mut user = Zeroizing::new(vec![0; client_stream.read_u8().await? as usize]);
        client_stream.read_exact(&mut user).await?;
        let mut password = Zeroizing::new(vec![0; client_stream.read_u8().await? as usize]);
        client_stream.read_exact(&mut password).await?;
        let user_ok = constant_time_eq::constant_time_eq(&user, expected.username.as_bytes());
        let password_ok =
            constant_time_eq::constant_time_eq(&password, expected.password.as_bytes());
        Ok(user_ok & password_ok)
    }
    .await
    .unwrap_or(false);
    client_stream
        .write_all(&[1, u8::from(!verified)])
        .await
        .map_err(|e| format!("Failed writing authentication result: {}", e))?;
    if !verified {
        return Err("Proxy authentication failed".into());
    }
    Ok(())
}

async fn handle_client(
    mut client_stream: TcpStream,
    expected: &BridgeCredentials,
    upstream: &Upstream,
) -> Result<(), String> {
    tokio::time::timeout(
        std::time::Duration::from_secs(30),
        authenticate(&mut client_stream, expected),
    )
    .await
    .map_err(|_| "Proxy authentication timed out")??;

    // 2. SOCKS5 Request
    let mut req_header = [0u8; 4];
    client_stream
        .read_exact(&mut req_header)
        .await
        .map_err(|e| format!("Failed reading request header: {}", e))?;

    if req_header[0] != 0x05 {
        return Err("Invalid SOCKS version in request".into());
    }

    if req_header[1] != 0x01 {
        // We only support CONNECT (0x01)
        client_stream
            .write_all(&[0x05, 0x07, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
            .await
            .ok();
        return Err(format!("Unsupported SOCKS command: {}", req_header[1]));
    }

    // Parse target address
    let target_host = match req_header[3] {
        0x01 => {
            // IPv4
            let mut ip = [0u8; 4];
            client_stream
                .read_exact(&mut ip)
                .await
                .map_err(|e| format!("Failed reading IPv4: {}", e))?;
            Ipv4Addr::from(ip).to_string()
        }
        0x03 => {
            // Domain
            let mut len_buf = [0u8; 1];
            client_stream
                .read_exact(&mut len_buf)
                .await
                .map_err(|e| format!("Failed reading domain length: {}", e))?;
            let len = len_buf[0] as usize;
            let mut domain = vec![0u8; len];
            client_stream
                .read_exact(&mut domain)
                .await
                .map_err(|e| format!("Failed reading domain name: {}", e))?;
            String::from_utf8(domain).map_err(|e| format!("Invalid domain UTF-8: {}", e))?
        }
        0x04 => {
            // IPv6
            let mut ip = [0u8; 16];
            client_stream
                .read_exact(&mut ip)
                .await
                .map_err(|e| format!("Failed reading IPv6: {}", e))?;
            format!("[{}]", Ipv6Addr::from(ip))
        }
        _ => {
            client_stream
                .write_all(&[0x05, 0x08, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
                .await
                .ok();
            return Err(format!("Unsupported SOCKS address type: {}", req_header[3]));
        }
    };

    let mut port_buf = [0u8; 2];
    client_stream
        .read_exact(&mut port_buf)
        .await
        .map_err(|e| format!("Failed reading target port: {}", e))?;
    let target_port = u16::from_be_bytes(port_buf);

    if target_port == 0
        || (req_header[3] == 0x03 && validate_connect_target(&target_host, target_port).is_err())
    {
        client_stream
            .write_all(&[0x05, 0x02, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
            .await
            .ok();
        return Err("Invalid proxy destination".into());
    }

    // 3. Connect to upstream HTTP/HTTPS proxy
    let upstream_stream = TcpStream::connect((upstream.host.as_str(), upstream.port))
        .await
        .map_err(|e| format!("Failed to connect to upstream proxy: {}", e))?;

    let mut upstream_boxed: BoxedStream = if upstream.scheme == "https" {
        // HTTPS connection to the proxy: wrap in rustls
        let mut root_store = rustls::RootCertStore::empty();
        root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());

        #[cfg(feature = "native-e2e")]
        if let Some(cert) = &upstream.fixture_root {
            root_store.add(cert.clone()).map_err(|e| e.to_string())?;
        }

        // Both providers are linked. Match reqwest without changing the
        // process default or the certificate verification policy.
        let provider = rustls::crypto::CryptoProvider::get_default()
            .cloned()
            .unwrap_or_else(|| Arc::new(rustls::crypto::ring::default_provider()));
        let config = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| e.to_string())?
            .with_root_certificates(root_store)
            .with_no_client_auth();

        let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
        let server_name = rustls::pki_types::ServerName::try_from(upstream.host.clone())
            .map_err(|e| format!("Invalid DNS name: {}", e))?
            .to_owned();

        let tls_stream = connector
            .connect(server_name, upstream_stream)
            .await
            .map_err(|e| format!("TLS handshake with upstream proxy failed: {}", e))?;

        Box::new(tls_stream)
    } else {
        Box::new(upstream_stream)
    };

    // 4. Send HTTP CONNECT request
    let mut connect_req = Zeroizing::new(format!(
        "CONNECT {}:{} HTTP/1.1\r\nHost: {}:{}\r\nProxy-Connection: Keep-Alive\r\n",
        target_host, target_port, target_host, target_port
    ));

    if !upstream.username.is_empty() {
        let auth = Zeroizing::new(format!(
            "{}:{}",
            upstream.username,
            upstream.password.as_str()
        ));
        let encoded = Zeroizing::new(BASE64_STANDARD.encode(auth.as_bytes()));
        connect_req.push_str("Proxy-Authorization: Basic ");
        connect_req.reserve(encoded.len() + 4);
        connect_req.push_str(&encoded);
        connect_req.push_str("\r\n");
    }
    connect_req.push_str("\r\n");

    upstream_boxed
        .write_all(connect_req.as_bytes())
        .await
        .map_err(|e| format!("Failed to send CONNECT request: {}", e))?;
    drop(connect_req);
    upstream_boxed
        .flush()
        .await
        .map_err(|e| format!("Failed to flush CONNECT request: {}", e))?;

    // Read response until \r\n\r\n
    let mut response_headers = Vec::new();
    let mut buf = [0u8; 1];
    loop {
        upstream_boxed
            .read_exact(&mut buf)
            .await
            .map_err(|e| format!("Error reading CONNECT response: {}", e))?;
        response_headers.push(buf[0]);
        if response_headers.ends_with(b"\r\n\r\n") {
            break;
        }
        if response_headers.len() > 8192 {
            return Err("Proxy CONNECT response headers too long".into());
        }
    }

    let response_str = String::from_utf8_lossy(&response_headers);
    if !response_str.starts_with("HTTP/1.1 200") && !response_str.starts_with("HTTP/1.0 200") {
        // Upstream status text is untrusted and may echo proxy credentials.
        client_stream
            .write_all(&[0x05, 0x05, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
            .await
            .ok();
        return Err("Proxy connection rejected".into());
    }

    // 5. Send SOCKS5 success reply to client
    client_stream
        .write_all(&[0x05, 0x00, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
        .await
        .map_err(|e| format!("Failed to send SOCKS5 success reply: {}", e))?;
    client_stream
        .flush()
        .await
        .map_err(|e| format!("Failed to flush client stream: {}", e))?;

    // 6. Relay traffic bidirectionally
    let (mut client_read, mut client_write) = tokio::io::split(client_stream);
    let (mut upstream_read, mut upstream_write) = tokio::io::split(upstream_boxed);

    let client_to_upstream = tokio::io::copy(&mut client_read, &mut upstream_write);
    let upstream_to_client = tokio::io::copy(&mut upstream_read, &mut client_write);

    tokio::select! {
        res = client_to_upstream => { res.map_err(|e| format!("Relay client to upstream error: {}", e))?; }
        res = upstream_to_client => { res.map_err(|e| format!("Relay upstream to client error: {}", e))?; }
    }

    Ok(())
}
