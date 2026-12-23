use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::time::Duration;

use hmac::{Hmac, Mac};
use sha2::Sha256;

const NONCE_BYTES: usize = 32;
const NONCE_HEX_DIGITS: std::ops::RangeInclusive<usize> = 32..=128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Delete,
    Get,
    Post,
    Put,
}

impl Method {
    fn as_str(self) -> &'static str {
        match self {
            Self::Delete => "DELETE",
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub body: String,
}

pub struct Client {
    port: u16,
    token: String,
    connect_timeout: Duration,
    io_timeout: Duration,
    server_proof: bool,
}

impl Client {
    pub fn new(port: u16, token: impl Into<String>) -> Self {
        Self {
            port,
            token: token.into(),
            connect_timeout: Duration::from_secs(2),
            io_timeout: Duration::from_secs(2),
            server_proof: false,
        }
    }

    pub fn tray(token: impl Into<String>) -> Self {
        Self::new(qol_conventions::DEFAULT_PORT, token).with_server_proof(
            qol_config::http_auth_proof_path().is_some_and(|path| path.is_file()),
        )
    }

    pub fn with_server_proof(mut self, required: bool) -> Self {
        self.server_proof = required;
        self
    }

    pub fn with_io_timeout(mut self, timeout: Duration) -> Self {
        self.io_timeout = timeout;
        self
    }

    pub fn request(&self, method: Method, path: &str, body: Option<&str>) -> io::Result<Response> {
        let request = self.build_request(method, path, body.unwrap_or(""), "close")?;
        let mut stream = self.connect()?;
        stream.write_all(request.as_bytes())?;

        let mut raw = Vec::new();
        stream.read_to_end(&mut raw)?;
        let raw = String::from_utf8(raw)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        parse_response(&raw)
    }

    pub fn stream_events(
        &self,
        path: &str,
        on_open: impl FnOnce(),
        mut on_data: impl FnMut(&str) -> bool,
    ) -> io::Result<()> {
        let request = self.build_request(Method::Get, path, "", "keep-alive")?;
        let mut stream = self.connect()?;
        stream.write_all(request.as_bytes())?;
        let mut reader = BufReader::new(stream);
        let chunked = read_event_stream_head(&mut reader)?;
        on_open();
        let mut body: Box<dyn BufRead> = if chunked {
            Box::new(BufReader::new(Dechunked::new(reader)))
        } else {
            Box::new(reader)
        };
        let mut data = String::new();
        let mut line = String::new();
        loop {
            line.clear();
            if body.read_line(&mut line)? == 0 {
                return Ok(());
            }
            let line = line.trim_end_matches(['\r', '\n']);
            if line.is_empty() {
                if !data.is_empty() && !on_data(&data) {
                    return Ok(());
                }
                data.clear();
            } else if let Some(value) = line.strip_prefix("data:") {
                if !data.is_empty() {
                    data.push('\n');
                }
                data.push_str(value.strip_prefix(' ').unwrap_or(value));
            }
        }
    }

    fn connect(&self) -> io::Result<TcpStream> {
        let mut stream = TcpStream::connect_timeout(&self.socket_addr()?, self.connect_timeout)?;
        stream.set_read_timeout(Some(self.io_timeout))?;
        stream.set_write_timeout(Some(self.io_timeout))?;
        stream.set_nodelay(true)?;
        if self.server_proof {
            self.verify_server(&mut stream)?;
        }
        Ok(stream)
    }

    fn verify_server(&self, stream: &mut TcpStream) -> io::Result<()> {
        let mut bytes = [0u8; NONCE_BYTES];
        getrandom::fill(&mut bytes)
            .map_err(|error| io::Error::other(format!("could not draw a nonce: {error}")))?;
        let nonce = hex(&bytes);
        let request = format!(
            "GET {}?nonce={nonce} HTTP/1.1\r\nHost: {}:{}\r\nConnection: keep-alive\r\n\r\n",
            qol_conventions::HTTP_AUTH_PROOF_PATH,
            qol_conventions::LOCAL_HOST,
            self.port
        );
        stream.write_all(request.as_bytes())?;
        let response = read_kept_alive_response(stream)?;
        let proven = response.status == 200
            && token_proof(&self.token, &nonce).is_some_and(|proof| proof == response.body.trim());
        if proven {
            return Ok(());
        }
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "the server on port {} could not prove it is this account's QoL Tray, so the token was not sent",
                self.port
            ),
        ))
    }

    fn socket_addr(&self) -> io::Result<SocketAddr> {
        let ip = qol_conventions::LOCAL_HOST
            .parse::<IpAddr>()
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
        Ok(SocketAddr::new(ip, self.port))
    }

    fn build_request(
        &self,
        method: Method,
        path: &str,
        body: &str,
        connection: &str,
    ) -> io::Result<String> {
        if !path.starts_with('/') || path.contains(['\r', '\n']) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "local HTTP path must be an absolute path without line breaks",
            ));
        }
        if self.token.is_empty() || self.token.contains(['\r', '\n']) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "local HTTP token must be non-empty and single-line",
            ));
        }
        Ok(format!(
            "{} {path} HTTP/1.1\r\nHost: {}:{}\r\nOrigin: http://{}:{}\r\n{}: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: {connection}\r\n\r\n{body}",
            method.as_str(),
            qol_conventions::LOCAL_HOST,
            self.port,
            qol_conventions::LOCAL_HOST,
            self.port,
            qol_conventions::HTTP_AUTH_HEADER,
            self.token,
            body.len()
        ))
    }
}

pub struct Session {
    client: Client,
    stream: Option<TcpStream>,
}

impl Session {
    pub fn new(client: Client) -> Self {
        Self {
            client,
            stream: None,
        }
    }

    pub fn request(
        &mut self,
        method: Method,
        path: &str,
        body: Option<&str>,
    ) -> io::Result<Response> {
        let reused = self.stream.is_some();
        match self.request_on_open_connection(method, path, body) {
            Ok(response) => Ok(response),
            Err(error) if reused && is_stale_connection(&error) => {
                self.stream = None;
                self.request_on_open_connection(method, path, body)
            }
            Err(error) => Err(error),
        }
    }

    fn request_on_open_connection(
        &mut self,
        method: Method,
        path: &str,
        body: Option<&str>,
    ) -> io::Result<Response> {
        let request = self
            .client
            .build_request(method, path, body.unwrap_or(""), "keep-alive")?;
        let stream = match &mut self.stream {
            Some(stream) => stream,
            none => none.insert(self.client.connect()?),
        };
        stream.write_all(request.as_bytes())?;
        let response = read_kept_alive_response(stream);
        if response.is_err() {
            self.stream = None;
        }
        response
    }
}

/// True when the failure is the kept-alive socket having been closed under us,
/// which a fresh connection retries away. A timeout is not in this set: the
/// peer is simply slow, and retrying would silently pay the budget twice and
/// issue a second full request on the server.
fn is_stale_connection(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::BrokenPipe
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::NotConnected
            | io::ErrorKind::UnexpectedEof
    )
}

fn read_kept_alive_response(stream: &mut TcpStream) -> io::Result<Response> {
    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        if let Some(end) = find_header_end(&raw) {
            break end;
        }
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "local HTTP connection closed before the response headers",
            ));
        }
        raw.extend_from_slice(&chunk[..read]);
    };
    let headers = String::from_utf8(raw[..header_end].to_vec())
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let length = content_length(&headers).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "local HTTP response has no content-length",
        )
    })?;
    let body_start = header_end + 4;
    while raw.len() < body_start + length {
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "local HTTP connection closed inside the response body",
            ));
        }
        raw.extend_from_slice(&chunk[..read]);
    }
    let raw = String::from_utf8(raw[..body_start + length].to_vec())
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    parse_response(&raw)
}

pub fn token_proof(token: &str, nonce: &str) -> Option<String> {
    let well_formed = NONCE_HEX_DIGITS.contains(&nonce.len())
        && nonce.bytes().all(|byte| byte.is_ascii_hexdigit());
    if !well_formed {
        return None;
    }
    let mut mac = Hmac::<Sha256>::new_from_slice(token.as_bytes()).ok()?;
    mac.update(nonce.as_bytes());
    Some(hex(&mac.finalize().into_bytes()))
}

pub fn stream_token(token: &str, port: u16) -> Option<String> {
    if token.is_empty() {
        return None;
    }
    let mut mac = Hmac::<Sha256>::new_from_slice(token.as_bytes()).ok()?;
    mac.update(format!("stream:{port}").as_bytes());
    Some(hex(&mac.finalize().into_bytes()))
}

fn read_event_stream_head(reader: &mut impl BufRead) -> io::Result<bool> {
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let status = line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid HTTP status line"))?;
    let mut chunked = false;
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "local HTTP connection closed before the event stream headers ended",
            ));
        }
        let header = line.trim_end_matches(['\r', '\n']);
        if header.is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            chunked |= name.trim().eq_ignore_ascii_case("transfer-encoding")
                && value.to_ascii_lowercase().contains("chunked");
        }
    }
    if status != 200 {
        return Err(io::Error::other(format!(
            "the event stream answered HTTP {status}"
        )));
    }
    Ok(chunked)
}

struct Dechunked<R> {
    inner: R,
    left: usize,
    done: bool,
}

impl<R: BufRead> Dechunked<R> {
    fn new(inner: R) -> Self {
        Self {
            inner,
            left: 0,
            done: false,
        }
    }

    fn next_chunk(&mut self) -> io::Result<()> {
        let mut size = String::new();
        loop {
            size.clear();
            if self.inner.read_line(&mut size)? == 0 {
                self.done = true;
                return Ok(());
            }
            if !size.trim().is_empty() {
                break;
            }
        }
        let digits = size.trim().split(';').next().unwrap_or_default();
        self.left = usize::from_str_radix(digits, 16)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid HTTP chunk size"))?;
        self.done = self.left == 0;
        Ok(())
    }
}

impl<R: BufRead> Read for Dechunked<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.left == 0 && !self.done {
            self.next_chunk()?;
        }
        if self.done || buf.is_empty() {
            return Ok(0);
        }
        let wanted = buf.len().min(self.left);
        let read = self.inner.read(&mut buf[..wanted])?;
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "local HTTP connection closed inside a chunk",
            ));
        }
        self.left -= read;
        Ok(read)
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn find_header_end(raw: &[u8]) -> Option<usize> {
    raw.windows(4).position(|window| window == b"\r\n\r\n")
}

fn content_length(headers: &str) -> Option<usize> {
    headers
        .lines()
        .find(|line| line.to_ascii_lowercase().starts_with("content-length:"))
        .and_then(|line| line.split_once(':'))
        .and_then(|(_, value)| value.trim().parse().ok())
}

fn parse_response(raw: &str) -> io::Result<Response> {
    let status = raw
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid HTTP status line"))?;
    let body = raw
        .split_once("\r\n\r\n")
        .map(|(_, body)| body.to_string())
        .unwrap_or_default();
    Ok(Response { status, body })
}

#[cfg(test)]
mod tests {
    use super::is_stale_connection;
    use std::io;

    #[test]
    fn an_event_stream_yields_each_data_block_across_chunks() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            use std::io::{Read, Write};
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = [0u8; 1024];
            let _ = socket.read(&mut request).unwrap();
            let events = ": keep-alive\n\ndata: {\"a\":1}\n\ndata: line one\ndata: line two\n\n";
            let (first, second) = events.split_at(20);
            let body = format!(
                "{:x}\r\n{first}\r\n{:x}\r\n{second}\r\n0\r\n\r\n",
                first.len(),
                second.len()
            );
            socket
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n{body}"
                    )
                    .as_bytes(),
                )
                .unwrap();
        });
        let mut opened = false;
        let mut seen = Vec::new();
        super::Client::new(port, "token")
            .stream_events(
                qol_conventions::api_routes::EVENTS,
                || opened = true,
                |data| {
                    seen.push(data.to_string());
                    true
                },
            )
            .unwrap();
        server.join().unwrap();
        assert!(opened);
        assert_eq!(seen, ["{\"a\":1}", "line one\nline two"]);
    }

    #[test]
    fn an_event_stream_refused_by_the_server_is_an_error() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            use std::io::{Read, Write};
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = [0u8; 1024];
            let _ = socket.read(&mut request).unwrap();
            socket
                .write_all(b"HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\n\r\n")
                .unwrap();
        });
        let mut opened = false;
        let result = super::Client::new(port, "token").stream_events(
            qol_conventions::api_routes::EVENTS,
            || opened = true,
            |_| true,
        );
        server.join().unwrap();
        assert!(result.is_err());
        assert!(!opened);
    }

    /// A kept-alive socket closed under us is retried on a fresh connection.
    /// A timeout is not: retrying would pay the budget twice and issue a
    /// second full request on a peer that is merely slow.
    #[test]
    fn only_closed_connections_are_worth_retrying() {
        let retried = [
            io::ErrorKind::BrokenPipe,
            io::ErrorKind::ConnectionAborted,
            io::ErrorKind::ConnectionReset,
            io::ErrorKind::NotConnected,
            io::ErrorKind::UnexpectedEof,
        ];
        for kind in retried {
            assert!(
                is_stale_connection(&io::Error::from(kind)),
                "{kind:?} must be retried on a fresh connection"
            );
        }
        let surfaced = [
            io::ErrorKind::TimedOut,
            io::ErrorKind::WouldBlock,
            io::ErrorKind::InvalidData,
            io::ErrorKind::PermissionDenied,
        ];
        for kind in surfaced {
            assert!(
                !is_stale_connection(&io::Error::from(kind)),
                "{kind:?} must surface instead of being retried"
            );
        }
    }

    use super::{parse_response, Client, Method, Response};

    #[test]
    fn requests_share_the_authenticated_loopback_contract() {
        let port = qol_conventions::DEFAULT_PORT;
        let client = Client::new(port, "secret-token");
        let cases = [
            (Method::Delete, "/api/config/item", "", "DELETE"),
            (Method::Get, "/api/config", "", "GET"),
            (Method::Post, "/api/actions/open", "{}", "POST"),
            (Method::Put, "/api/config", r#"{"enabled":true}"#, "PUT"),
        ];

        for (method, path, body, verb) in cases {
            let request = client.build_request(method, path, body, "close").unwrap();
            let (headers, actual_body) = request.split_once("\r\n\r\n").unwrap();

            assert!(headers.starts_with(&format!("{verb} {path} HTTP/1.1\r\n")));
            assert!(headers.contains(&format!("Host: {}:{port}\r\n", qol_conventions::LOCAL_HOST)));
            assert!(headers.contains(&format!(
                "Origin: http://{}:{port}\r\n",
                qol_conventions::LOCAL_HOST
            )));
            assert!(headers.contains(&format!(
                "{}: secret-token\r\n",
                qol_conventions::HTTP_AUTH_HEADER
            )));
            assert!(headers.contains(&format!("Content-Length: {}\r\n", body.len())));
            assert_eq!(actual_body, body);
        }
    }

    #[test]
    fn request_metadata_rejects_header_injection() {
        let cases = [
            ("/api/config\r\nInjected: true", "secret-token"),
            ("/api/config", "secret-token\r\nInjected: true"),
            ("api/config", "secret-token"),
            ("/api/config", ""),
        ];

        for (path, token) in cases {
            let error = Client::new(qol_conventions::DEFAULT_PORT, token)
                .build_request(Method::Get, path, "", "close")
                .unwrap_err();

            assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
        }
    }

    #[test]
    fn kept_alive_responses_are_delimited_by_content_length() {
        let cases = [
            ("content-length: 17\r\ncontent-type: a", Some(17)),
            ("Content-Length:  42 \r\n", Some(42)),
            ("content-type: application/json", None),
            ("content-length: notanumber", None),
        ];
        for (headers, expected) in cases {
            assert_eq!(
                super::content_length(headers),
                expected,
                "headers: {headers}"
            );
        }

        let cases = [
            (b"HTTP/1.1 200 OK\r\n\r\nbody".as_slice(), Some(15)),
            (b"HTTP/1.1 200 OK\r\npartial".as_slice(), None),
        ];
        for (raw, expected) in cases {
            assert_eq!(super::find_header_end(raw), expected);
        }
    }

    #[test]
    fn responses_parse_status_and_body() {
        let cases = [
            (
                "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}",
                Response {
                    status: 200,
                    body: "{}".to_string(),
                },
            ),
            (
                "HTTP/1.1 422 Unprocessable Entity\r\n\r\nbad value",
                Response {
                    status: 422,
                    body: "bad value".to_string(),
                },
            ),
        ];

        for (raw, expected) in cases {
            assert_eq!(parse_response(raw).unwrap(), expected);
        }
    }

    #[test]
    fn malformed_status_is_rejected() {
        let error = parse_response("not HTTP\r\n\r\nbad").unwrap_err();

        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
    }

    use super::{stream_token, token_proof};
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};

    #[test]
    fn stream_token_is_bound_to_the_port_and_differs_from_the_token() {
        let first = stream_token("secret-token", 42710).unwrap();
        assert_eq!(first.len(), 64);
        assert!(first.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_eq!(stream_token("secret-token", 42710), Some(first.clone()));
        assert_ne!(stream_token("secret-token", 42711), Some(first.clone()));
        assert_ne!(first, "secret-token");
        assert_eq!(stream_token("", 42710), None);
    }

    #[test]
    fn a_token_proof_is_the_hmac_of_a_well_formed_nonce() {
        assert_eq!(
            token_proof("secret-token", "00112233445566778899aabbccddeeff").as_deref(),
            Some("3a47ff6f960751be43e31c6cc0dd6446864b70efb49621854c644e361f467abf")
        );
        let too_long = "a".repeat(129);
        for nonce in ["", "0011", "zz112233445566778899aabbccddeeff", &too_long] {
            assert_eq!(token_proof("secret-token", nonce), None, "{nonce}");
        }
    }

    fn read_head(stream: &mut TcpStream) -> String {
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte).unwrap();
            head.push(byte[0]);
        }
        String::from_utf8(head).unwrap()
    }

    fn nonce_of(head: &str) -> String {
        let query = head.split("nonce=").nth(1).unwrap();
        query.split_whitespace().next().unwrap().to_owned()
    }

    #[test]
    fn the_token_is_sent_only_after_the_server_proves_it_holds_it() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let challenge = read_head(&mut stream);
            let proof = token_proof("secret-token", &nonce_of(&challenge)).unwrap();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{proof}",
                proof.len()
            )
            .unwrap();
            let request = read_head(&mut stream);
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}")
                .unwrap();
            (challenge, request)
        });

        let response = Client::new(port, "secret-token")
            .with_server_proof(true)
            .request(Method::Get, "/api/config", None)
            .unwrap();

        let (challenge, request) = server.join().unwrap();
        assert_eq!(
            response,
            Response {
                status: 200,
                body: "{}".to_owned()
            }
        );
        assert!(!challenge.contains("secret-token"), "{challenge}");
        assert!(request.contains("x-qol-token: secret-token"), "{request}");
    }

    #[test]
    fn a_server_that_cannot_prove_the_token_never_receives_it() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let challenge = read_head(&mut stream);
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nguess")
                .unwrap();
            let mut rest = String::new();
            stream.read_to_string(&mut rest).unwrap();
            challenge + &rest
        });

        let error = Client::new(port, "secret-token")
            .with_server_proof(true)
            .request(Method::Get, "/api/config", None)
            .unwrap_err();

        assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
        let received = server.join().unwrap();
        assert!(!received.contains("secret-token"), "{received}");
    }
}
