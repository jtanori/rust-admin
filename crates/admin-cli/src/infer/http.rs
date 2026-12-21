//! Minimal blocking HTTP reader for `cargo admin infer --api <base-url>`.
//!
//! The CLI deliberately carries no HTTP/TLS dependency: the sandbox that builds
//! this repository is offline and crates.io is blocked, so a new client stack
//! could not be vendored or verified. What ships here is a small HTTP/1.1 `GET`
//! over a plain socket with hard limits on bytes and time, which covers local
//! development servers. HTTPS bases are rejected with an actionable message
//! instead of silently producing a broken request.
//!
//! Guarantees: the loader sends no credentials, follows no redirects, never
//! writes a response body into an error message, and caps the response size.

use serde_json::Value;
use std::fmt;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::Duration;
use url::Url;

/// Largest response body the CLI will buffer.
pub const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
/// Largest response head (status line + headers) the CLI will buffer.
const MAX_HEADER_BYTES: usize = 64 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const IO_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadError {
    /// The base URL is not a usable absolute URL.
    InvalidUrl,
    /// Only plain `http://` bases are supported by this build.
    UnsupportedScheme {
        scheme: String,
    },
    /// Embedded credentials are refused so they are never transmitted or echoed.
    Credentials,
    Connect(String),
    /// A read or write timed out.
    Timeout,
    Protocol(String),
    /// Non-success status; the body is intentionally not included.
    Status {
        code: u16,
        reason: String,
    },
    /// A `3xx` response; redirects are never followed.
    Redirect {
        code: u16,
    },
    TooLarge {
        limit: usize,
    },
    Json,
}

impl fmt::Display for LoadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LoadError::InvalidUrl => formatter
                .write_str("base URL must be an absolute URL such as http://localhost:3000"),
            LoadError::UnsupportedScheme { scheme } => write!(
                formatter,
                "base URL scheme {scheme:?} is not supported: this build reads plain \
                 HTTP only. Fetch the response with another tool and pass it with \
                 `--sample <file>`, or point --api at a local http:// server"
            ),
            LoadError::Credentials => formatter.write_str(
                "base URL must not embed credentials; the CLI never sends authentication \
                 and will not echo the value",
            ),
            LoadError::Connect(message) => write!(formatter, "could not connect: {message}"),
            LoadError::Timeout => formatter.write_str("request timed out"),
            LoadError::Protocol(message) => write!(formatter, "invalid HTTP response: {message}"),
            LoadError::Status { code, reason } => {
                if reason.is_empty() {
                    write!(formatter, "server returned HTTP {code}")
                } else {
                    write!(formatter, "server returned HTTP {code} {reason}")
                }
            }
            LoadError::Redirect { code } => write!(
                formatter,
                "server answered HTTP {code}; redirects are not followed — pass the final \
                 URL explicitly"
            ),
            LoadError::TooLarge { limit } => write!(
                formatter,
                "response exceeded the {limit}-byte limit; narrow the sample and retry"
            ),
            LoadError::Json => formatter.write_str("response body was not valid JSON"),
        }
    }
}

impl std::error::Error for LoadError {}

/// Seam that keeps `--api` testable without a network.
pub trait JsonLoader {
    fn fetch_json(&self, url: &Url) -> Result<Value, LoadError>;
}

/// Real network loader.
#[derive(Debug, Default)]
pub struct HttpLoader;

impl JsonLoader for HttpLoader {
    fn fetch_json(&self, url: &Url) -> Result<Value, LoadError> {
        get_json(url)
    }
}

/// Builds `{base}/api/{resource}` from a user-supplied base URL.
///
/// The base may carry a path prefix; one encoded resource segment is appended.
/// Query strings and fragments are discarded, and credential-bearing URLs are
/// refused.
pub fn build_api_url(base: &str, resource: &str) -> Result<Url, LoadError> {
    let mut url = Url::parse(base.trim()).map_err(|_| LoadError::InvalidUrl)?;
    match url.scheme() {
        "http" => {}
        other => {
            return Err(LoadError::UnsupportedScheme {
                scheme: other.to_string(),
            })
        }
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(LoadError::Credentials);
    }
    if url.host_str().is_none() {
        return Err(LoadError::InvalidUrl);
    }
    url.set_query(None);
    url.set_fragment(None);
    {
        let mut segments = url.path_segments_mut().map_err(|_| LoadError::InvalidUrl)?;
        segments.pop_if_empty();
        segments.push("api");
        segments.push(resource);
    }
    Ok(url)
}

struct Head {
    status: u16,
    reason: String,
    headers: Vec<(String, String)>,
}

impl Head {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(header, _)| header == name)
            .map(|(_, value)| value.as_str())
    }
}

fn get_json(url: &Url) -> Result<Value, LoadError> {
    let host = url.host_str().ok_or(LoadError::InvalidUrl)?;
    let port = url.port_or_known_default().ok_or(LoadError::InvalidUrl)?;
    let addresses = (host, port)
        .to_socket_addrs()
        .map_err(|error| LoadError::Connect(error.to_string()))?
        .collect::<Vec<SocketAddr>>();
    if addresses.is_empty() {
        return Err(LoadError::Connect(format!("no address found for {host}")));
    }

    let mut last_error = None;
    let mut stream = None;
    for address in &addresses {
        match TcpStream::connect_timeout(address, CONNECT_TIMEOUT) {
            Ok(connected) => {
                stream = Some(connected);
                break;
            }
            Err(error) => last_error = Some(io_error(error)),
        }
    }
    let mut stream = stream.ok_or_else(|| {
        last_error.unwrap_or_else(|| LoadError::Connect("connection failed".to_string()))
    })?;
    stream
        .set_read_timeout(Some(IO_TIMEOUT))
        .map_err(io_error)?;
    stream
        .set_write_timeout(Some(IO_TIMEOUT))
        .map_err(io_error)?;

    let path = &url[url::Position::BeforePath..];
    let host_header = match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_string(),
    };
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {host_header}\r\nAccept: application/json\r\n\
         User-Agent: cargo-admin/{}\r\nConnection: close\r\n\r\n",
        env!("CARGO_PKG_VERSION")
    );
    stream.write_all(request.as_bytes()).map_err(io_error)?;
    stream.flush().map_err(io_error)?;

    let mut reader = BufReader::new(stream);
    let head = read_head(&mut reader)?;
    match head.status {
        200..=299 => {}
        300..=399 => return Err(LoadError::Redirect { code: head.status }),
        code => {
            return Err(LoadError::Status {
                code,
                reason: head.reason,
            })
        }
    }
    let body = read_body(&mut reader, &head)?;
    serde_json::from_slice(&body).map_err(|_| LoadError::Json)
}

fn read_head(reader: &mut impl BufRead) -> Result<Head, LoadError> {
    let mut budget = MAX_HEADER_BYTES;
    let mut line = String::new();
    let status_line = read_line(reader, &mut line, &mut budget)?;
    let mut parts = status_line.split_whitespace();
    let version = parts.next().unwrap_or_default();
    if !version.starts_with("HTTP/") {
        return Err(LoadError::Protocol("missing HTTP status line".to_string()));
    }
    let status = parts
        .next()
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| LoadError::Protocol("status line has no status code".to_string()))?;
    let reason = parts.collect::<Vec<_>>().join(" ");

    let mut headers = Vec::new();
    loop {
        let line = read_line(reader, &mut line, &mut budget)?;
        if line.is_empty() {
            break;
        }
        let Some((name, value)) = line.split_once(':') else {
            return Err(LoadError::Protocol("malformed header line".to_string()));
        };
        headers.push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
    }
    Ok(Head {
        status,
        reason,
        headers,
    })
}

fn read_line(
    reader: &mut impl BufRead,
    buffer: &mut String,
    budget: &mut usize,
) -> Result<String, LoadError> {
    let mut raw = Vec::new();
    let read = reader.read_until(b'\n', &mut raw).map_err(io_error)?;
    if read == 0 {
        return Err(LoadError::Protocol(
            "connection closed before the response head completed".to_string(),
        ));
    }
    if read > *budget {
        return Err(LoadError::TooLarge {
            limit: MAX_HEADER_BYTES,
        });
    }
    *budget -= read;
    while raw
        .last()
        .is_some_and(|byte| *byte == b'\n' || *byte == b'\r')
    {
        raw.pop();
    }
    buffer.clear();
    buffer.push_str(&String::from_utf8_lossy(&raw));
    Ok(buffer.clone())
}

fn read_body(reader: &mut impl BufRead, head: &Head) -> Result<Vec<u8>, LoadError> {
    let chunked = head
        .header("transfer-encoding")
        .is_some_and(|value| value.to_ascii_lowercase().contains("chunked"));
    if chunked {
        return read_chunked(reader);
    }
    if let Some(length) = head.header("content-length") {
        let length = length
            .parse::<usize>()
            .map_err(|_| LoadError::Protocol("invalid content-length".to_string()))?;
        if length > MAX_RESPONSE_BYTES {
            return Err(LoadError::TooLarge {
                limit: MAX_RESPONSE_BYTES,
            });
        }
        let mut body = vec![0u8; length];
        reader.read_exact(&mut body).map_err(io_error)?;
        return Ok(body);
    }
    read_to_limit(reader, MAX_RESPONSE_BYTES)
}

fn read_chunked(reader: &mut impl BufRead) -> Result<Vec<u8>, LoadError> {
    let mut body = Vec::new();
    let mut budget = MAX_HEADER_BYTES;
    let mut line = String::new();
    loop {
        let header = read_line(reader, &mut line, &mut budget)?;
        let size_text = header.split(';').next().unwrap_or_default().trim();
        let size = usize::from_str_radix(size_text, 16).map_err(|_| {
            LoadError::Protocol("invalid chunk size in transfer-encoding".to_string())
        })?;
        if size == 0 {
            // Consume trailers up to the terminating blank line.
            loop {
                let trailer = read_line(reader, &mut line, &mut budget)?;
                if trailer.is_empty() {
                    break;
                }
            }
            return Ok(body);
        }
        if body.len() + size > MAX_RESPONSE_BYTES {
            return Err(LoadError::TooLarge {
                limit: MAX_RESPONSE_BYTES,
            });
        }
        let start = body.len();
        body.resize(start + size, 0);
        reader.read_exact(&mut body[start..]).map_err(io_error)?;
        // Each chunk is followed by CRLF; tolerate a bare LF.
        let terminator = read_line(reader, &mut line, &mut budget)?;
        if !terminator.is_empty() {
            return Err(LoadError::Protocol("missing chunk terminator".to_string()));
        }
    }
}

fn read_to_limit(reader: &mut impl BufRead, limit: usize) -> Result<Vec<u8>, LoadError> {
    let mut body = Vec::new();
    let read = reader
        .take(limit as u64 + 1)
        .read_to_end(&mut body)
        .map_err(io_error)?;
    if read > limit {
        return Err(LoadError::TooLarge { limit });
    }
    Ok(body)
}

fn io_error(error: std::io::Error) -> LoadError {
    match error.kind() {
        ErrorKind::TimedOut | ErrorKind::WouldBlock => LoadError::Timeout,
        _ => LoadError::Connect(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufRead;
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn appends_one_encoded_resource_segment() {
        let url = build_api_url("http://localhost:3000", "customers").unwrap();
        assert_eq!(url.as_str(), "http://localhost:3000/api/customers");

        let url = build_api_url("http://localhost:3000/", "customers").unwrap();
        assert_eq!(url.as_str(), "http://localhost:3000/api/customers");

        let url = build_api_url("http://localhost:3000/admin/", "customers").unwrap();
        assert_eq!(url.as_str(), "http://localhost:3000/admin/api/customers");

        let url = build_api_url("http://localhost:3000/?token=secret#frag", "customers").unwrap();
        assert_eq!(url.as_str(), "http://localhost:3000/api/customers");

        let url = build_api_url("http://localhost:3000", "line items").unwrap();
        assert_eq!(url.as_str(), "http://localhost:3000/api/line%20items");
    }

    #[test]
    fn rejects_unsupported_schemes_and_credentials_without_echoing_them() {
        let error = build_api_url("https://api.example.com", "customers").unwrap_err();
        assert!(matches!(error, LoadError::UnsupportedScheme { .. }));
        assert!(error.to_string().contains("--sample"));

        let error = build_api_url("ftp://api.example.com", "customers").unwrap_err();
        assert!(matches!(error, LoadError::UnsupportedScheme { .. }));

        let error = build_api_url("http://user:hunter2@api.example.com", "customers").unwrap_err();
        assert_eq!(error, LoadError::Credentials);
        assert!(!error.to_string().contains("hunter2"));

        assert_eq!(
            build_api_url("not a url", "customers").unwrap_err(),
            LoadError::InvalidUrl
        );
    }

    #[test]
    fn reads_content_length_responses() {
        let url = build_api_url("http://127.0.0.1:1", "customers").unwrap();
        assert!(url.as_str().ends_with("/api/customers"));

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap_or(0) > 0 {
                if line == "\r\n" {
                    break;
                }
                line.clear();
            }
            let body = b"{\"data\":[]}";
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
                body.len()
            );
            let mut writer = stream;
            writer.write_all(head.as_bytes()).unwrap();
            writer.write_all(body).unwrap();
        });
        let url = build_api_url(&format!("http://{address}"), "customers").unwrap();
        let value = get_json(&url).unwrap();
        assert_eq!(value["data"], serde_json::json!([]));
    }

    #[test]
    fn decodes_chunked_responses() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap_or(0) > 0 {
                if line == "\r\n" {
                    break;
                }
                line.clear();
            }
            let mut writer = stream;
            writer
                .write_all(
                    b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n\
                      7\r\n{\"id\":1\r\n1\r\n}\r\n0\r\n\r\n",
                )
                .unwrap();
        });
        let url = build_api_url(&format!("http://{address}"), "customers").unwrap();
        let value = get_json(&url).unwrap();
        assert_eq!(value["id"], serde_json::json!(1));
    }

    #[test]
    fn rejects_redirects_and_error_statuses_without_leaking_bodies() {
        for (response, expected) in [
            (
                "HTTP/1.1 302 Found\r\nLocation: /other\r\nContent-Length: 0\r\n\r\n",
                "redirects are not followed",
            ),
            (
                "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 11\r\n\r\nsecret-body",
                "HTTP 500",
            ),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let response = response.to_string();
            thread::spawn(move || {
                let (stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap_or(0) > 0 {
                    if line == "\r\n" {
                        break;
                    }
                    line.clear();
                }
                let mut writer = stream;
                writer.write_all(response.as_bytes()).unwrap();
            });
            let url = build_api_url(&format!("http://{address}"), "customers").unwrap();
            let error = get_json(&url).unwrap_err();
            assert!(error.to_string().contains(expected), "{error}");
            assert!(!error.to_string().contains("secret-body"));
        }
    }

    #[test]
    fn rejects_oversized_declarations_and_bodies() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap_or(0) > 0 {
                if line == "\r\n" {
                    break;
                }
                line.clear();
            }
            let mut writer = stream;
            writer
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                        MAX_RESPONSE_BYTES + 1
                    )
                    .as_bytes(),
                )
                .unwrap();
        });
        let url = build_api_url(&format!("http://{address}"), "customers").unwrap();
        assert_eq!(
            get_json(&url).unwrap_err(),
            LoadError::TooLarge {
                limit: MAX_RESPONSE_BYTES
            }
        );
    }

    #[test]
    fn rejects_non_json_bodies() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap_or(0) > 0 {
                if line == "\r\n" {
                    break;
                }
                line.clear();
            }
            let mut writer = stream;
            writer
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello")
                .unwrap();
        });
        let url = build_api_url(&format!("http://{address}"), "customers").unwrap();
        assert_eq!(get_json(&url).unwrap_err(), LoadError::Json);
    }

    #[test]
    fn connection_failures_are_reported() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let url = build_api_url(&format!("http://{address}"), "customers").unwrap();
        assert!(matches!(get_json(&url).unwrap_err(), LoadError::Connect(_)));
    }
}
