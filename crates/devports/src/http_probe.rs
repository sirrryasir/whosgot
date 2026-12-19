//! The on-request HTTP probe (spec 3.8): one `GET` over a `TcpStream`, optionally inside TLS
//! (`wait --https`, which accepts any certificate). Used by `who --probe` and `wait --http`.
//! Never part of a refresh loop.

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, ClientConnection, DigitallySignedStruct, SignatureScheme, StreamOwned};

/// Per-attempt limit (spec 3.8).
pub const TIMEOUT: Duration = Duration::from_millis(300);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub server: Option<String>,
    pub title: Option<String>,
}

/// Loopback addresses to try: the one given, or `127.0.0.1` then `::1`.
pub fn addresses(host: Option<&str>, port: u16) -> Result<Vec<SocketAddr>, String> {
    match host {
        Some(h) => {
            let ip: IpAddr = if h == "localhost" {
                Ipv4Addr::LOCALHOST.into()
            } else {
                h.trim_matches(['[', ']'])
                    .parse()
                    .map_err(|_| format!("--host takes an IP address, not {h}"))?
            };
            Ok(vec![SocketAddr::new(ip, port)])
        }
        None => Ok(vec![
            SocketAddr::new(Ipv4Addr::LOCALHOST.into(), port),
            SocketAddr::new(Ipv6Addr::LOCALHOST.into(), port),
        ]),
    }
}

/// A request target that cannot smuggle a second header or request line.
pub fn valid_path(path: &str) -> bool {
    path.starts_with('/') && !path.bytes().any(|b| b <= b' ' || b == 0x7f)
}

/// Accepts every certificate: the check asks whether the server answers, not whether it is
/// trusted (spec 5.3: "accepting self-signed certificates"). Loopback only.
#[derive(Debug)]
struct AcceptAny(Arc<CryptoProvider>);

impl ServerCertVerifier for AcceptAny {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        m: &[u8],
        c: &CertificateDer<'_>,
        d: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(m, c, d, &self.0.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        m: &[u8],
        c: &CertificateDer<'_>,
        d: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(m, c, d, &self.0.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// The client config, built once per process. `ClientConfig::builder()` uses the process
/// default provider, which comes from the only provider feature enabled here (`ring`).
fn tls_config() -> std::io::Result<Arc<ClientConfig>> {
    static CONFIG: OnceLock<Result<Arc<ClientConfig>, String>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let builder = ClientConfig::builder();
            let provider = CryptoProvider::get_default()
                .cloned()
                .ok_or_else(|| "no TLS crypto provider".to_string())?;
            Ok(Arc::new(
                builder
                    .dangerous()
                    .with_custom_certificate_verifier(Arc::new(AcceptAny(provider)))
                    .with_no_client_auth(),
            ))
        })
        .clone()
        .map_err(std::io::Error::other)
}

fn tls_stream(tcp: TcpStream) -> std::io::Result<StreamOwned<ClientConnection, TcpStream>> {
    let name = ServerName::try_from("localhost").map_err(std::io::Error::other)?;
    let conn = ClientConnection::new(tls_config()?, name).map_err(std::io::Error::other)?;
    Ok(StreamOwned::new(conn, tcp))
}

/// `GET path` on the first address that answers, over TLS when `tls` is set.
pub fn get(addrs: &[SocketAddr], path: &str, tls: bool) -> std::io::Result<Response> {
    get_within(addrs, path, tls, TIMEOUT)
}

fn get_within(
    addrs: &[SocketAddr],
    path: &str,
    tls: bool,
    timeout: Duration,
) -> std::io::Result<Response> {
    let mut last = std::io::Error::from(std::io::ErrorKind::NotFound);
    for addr in addrs {
        match get_one(*addr, path, tls, timeout) {
            Ok(r) => return Ok(r),
            Err(e) => last = e,
        }
    }
    Err(last)
}

fn get_one(
    addr: SocketAddr,
    path: &str,
    tls: bool,
    timeout: Duration,
) -> std::io::Result<Response> {
    let tcp = TcpStream::connect_timeout(&addr, timeout)?;
    tcp.set_read_timeout(Some(timeout))?;
    tcp.set_write_timeout(Some(timeout))?;
    if tls {
        exchange(tls_stream(tcp)?, addr, path)
    } else {
        exchange(tcp, addr, path)
    }
}

fn exchange(mut s: impl Read + Write, addr: SocketAddr, path: &str) -> std::io::Result<Response> {
    let host = match addr.ip() {
        IpAddr::V4(_) => format!("localhost:{}", addr.port()),
        IpAddr::V6(_) => format!("[::1]:{}", addr.port()),
    };
    // One write: `write!` on a bare socket sends each piece as its own segment, and a server
    // that reads once (or closes early, which resets the connection on Windows) sees a fragment.
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: devports\r\nAccept: */*\r\nConnection: close\r\n\r\n"
    );
    s.write_all(request.as_bytes())?;
    s.flush()?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    // Enough for the status line, the headers and a `<title>`; a slow body is not waited for.
    while buf.len() < 16 * 1024 {
        match s.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(_) if !buf.is_empty() => break,
            Err(e) => return Err(e),
        }
    }
    parse(&buf).ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "not HTTP"))
}

fn parse(buf: &[u8]) -> Option<Response> {
    let text = String::from_utf8_lossy(buf);
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let mut lines = head.lines();
    let status = lines
        .next()?
        .strip_prefix("HTTP/")?
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()?;
    let server = lines.find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.eq_ignore_ascii_case("server")
            .then(|| v.trim().to_string())
    });
    let lower = body.to_ascii_lowercase();
    let title = lower.find("<title>").and_then(|i| {
        let from = i + "<title>".len();
        let to = lower[from..].find("</title>")? + from;
        Some(body[from..to].trim().to_string()).filter(|t| !t.is_empty())
    });
    Some(Response {
        status,
        server,
        title,
    })
}

/// `200`, `2xx`, or (none) any status under 500.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Accept {
    Under500,
    Exact(u16),
    Class(u16),
}

impl Accept {
    pub fn parse(s: Option<&str>) -> Result<Self, String> {
        let Some(s) = s else {
            return Ok(Self::Under500);
        };
        let bad = || format!("--status takes a code like 200 or a class like 2xx, not {s}");
        if let Some(c) = s.strip_suffix("xx") {
            return match c.parse::<u16>() {
                Ok(d @ 1..=5) => Ok(Self::Class(d)),
                _ => Err(bad()),
            };
        }
        match s.parse::<u16>() {
            Ok(n @ 100..=599) => Ok(Self::Exact(n)),
            _ => Err(bad()),
        }
    }

    pub fn accepts(self, status: u16) -> bool {
        match self {
            Self::Under500 => status < 500,
            Self::Exact(n) => status == n,
            Self::Class(d) => status / 100 == d,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn parses_status_server_and_title() {
        let r = parse(b"HTTP/1.1 200 OK\r\nServer: vite\r\n\r\n<html><TITLE> Hi </TITLE>").unwrap();
        assert_eq!(r.status, 200);
        assert_eq!(r.server.as_deref(), Some("vite"));
        assert_eq!(r.title.as_deref(), Some("Hi"));
        assert!(parse(b"SSH-2.0-OpenSSH").is_none());
    }

    #[test]
    fn accepts_codes_and_classes() {
        assert!(Accept::Under500.accepts(404) && !Accept::Under500.accepts(503));
        let two = Accept::parse(Some("2xx")).unwrap();
        assert!(two.accepts(204) && !two.accepts(301));
        assert!(Accept::parse(Some("200")).unwrap().accepts(200));
        assert!(Accept::parse(Some("9xx")).is_err() && Accept::parse(Some("abc")).is_err());
    }

    #[test]
    fn refuses_paths_that_could_inject_headers() {
        assert!(valid_path("/health?x=1"));
        assert!(!valid_path("health") && !valid_path("/a b") && !valid_path("/a\r\nHost: x"));
    }

    #[test]
    fn tls_config_is_built_once() {
        let a = tls_config().unwrap();
        let b = tls_config().unwrap();
        assert!(Arc::ptr_eq(&a, &b));
    }

    #[test]
    fn gets_from_a_local_server() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut c, _)) = l.accept() {
                // Slower than the 300 ms probe budget: a loaded runner must not fail this test.
                std::thread::sleep(Duration::from_millis(400));
                let mut b = [0u8; 512];
                let _ = c.read(&mut b);
                let _ = c.write_all(b"HTTP/1.1 404 Not Found\r\nConnection: close\r\n\r\n");
            }
        });
        let r = get_within(&[addr], "/x", false, Duration::from_secs(10));
        assert_eq!(r.unwrap().status, 404);
    }
}
