//! Tests of the rules HC-1 to HC-14 and of HC-X4 and HC-X5. Every server is a listener on the loopback address.

use std::{
    collections::BTreeMap,
    io,
    net::SocketAddr,
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use bytes::Bytes;
use http::{HeaderName, HeaderValue, Method, StatusCode, header};
use pravel::{
    Exception, Export, Factory, Module, ModuleOptions, Result as PravelResult, injectable, module,
};
use pravel_testing::Test;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::mpsc,
};

use crate::{
    DefaultHttpOptions, HttpClientError, HttpClientErrorKind, HttpModule, HttpModuleOptions,
    HttpService,
};

/// A service of the default marker.
type Service = HttpService<DefaultHttpOptions>;

/// What must never appear in a text or a log.
const SECRET: &str = "s3cr3t-marker";

/// A server that records every request head with its body and answers with fixed bytes.
struct Server {
    /// Where it listens.
    address: SocketAddr,
    /// The requests so far, as text.
    requests: Arc<Mutex<Vec<String>>>,
}

impl Server {
    /// Starts a server that answers every request with `answer`, which is a whole response.
    async fn answering(answer: impl Into<String>) -> Self {
        let answer: String = answer.into();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded = requests.clone();
        tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let answer = answer.clone();
                let recorded = recorded.clone();
                tokio::spawn(async move {
                    let request = read_request(&mut stream).await;
                    recorded.lock().unwrap().push(request);
                    let _ = stream.write_all(answer.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        Self { address, requests }
    }

    /// Returns `http://127.0.0.1:port` and `path`.
    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.address)
    }

    /// Returns the requests so far.
    fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

/// Reads one request: the head, and as much body as `Content-Length` says. Header names arrive in lower case.
async fn read_request(stream: &mut (impl AsyncRead + Unpin)) -> String {
    let mut read = Vec::new();
    let mut chunk = [0_u8; 1024];
    loop {
        let text = String::from_utf8_lossy(&read).into_owned();
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let length = head
                .lines()
                .find_map(|line| line.strip_prefix("content-length: "))
                .and_then(|length| length.parse::<usize>().ok())
                .unwrap_or(0);
            if body.len() >= length {
                return text;
            }
        }
        match stream.read(&mut chunk).await {
            Ok(0) | Err(_) => return text,
            Ok(count) => read.extend_from_slice(&chunk[..count]),
        }
    }
}

/// Writes a whole response with a status, extra header lines and a body.
fn answer(status: &str, headers: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\n{headers}content-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// Returns a mock whose base URL is `base`, which answers 200 with `uri` as text, and counts its calls.
fn echo(base: Option<&str>) -> (Service, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    let mut options = HttpModuleOptions::new();
    if let Some(base) = base {
        options = options.base_url(base);
    }
    let service = Service::mock(options, move |request| {
        counted.fetch_add(1, Ordering::SeqCst);
        http::Response::new(Bytes::from(request.uri().to_string()))
    })
    .unwrap();
    (service, calls)
}

/// Returns a mock that answers every request with this status and body.
fn fixed(status: StatusCode, body: &'static str) -> Service {
    let options = HttpModuleOptions::new().base_url("http://billing");
    Service::mock(options, move |_| {
        let mut response = http::Response::new(Bytes::from_static(body.as_bytes()));
        *response.status_mut() = status;
        response
    })
    .unwrap()
}

/// Returns the header `x-api-key` with `value`.
fn api_key(options: HttpModuleOptions, value: &'static str) -> HttpModuleOptions {
    options.header(
        HeaderName::from_static("x-api-key"),
        HeaderValue::from_static(value),
    )
}

/// Returns the status that the client of the application gets when the error is not handled.
fn answered_as(error: HttpClientError) -> StatusCode {
    Exception::from(error).as_http().unwrap().get_status()
}

/// A writer of the log into one buffer for the whole test binary.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl io::Write for Log {
    /// Appends the bytes.
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    /// Does nothing.
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Log {
    /// Returns everything logged so far.
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap_or_else(PoisonError::into_inner)).into_owned()
    }
}

/// Installs the log of the test binary once and returns it. It takes every level.
fn log() -> Log {
    static LOG: OnceLock<Log> = OnceLock::new();
    LOG.get_or_init(|| {
        let log = Log::default();
        let writer = log.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing_subscriber::filter::LevelFilter::TRACE)
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish();
        tracing::subscriber::set_global_default(subscriber).unwrap();
        log
    })
    .clone()
}

/// HC-1: the timeout covers the body: a server that sends a byte per second cannot keep a call open.
#[tokio::test]
async fn hc1_timeout_covers_the_body() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (sent, mut started) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        read_request(&mut stream).await;
        let head = "HTTP/1.1 200 OK\r\ncontent-length: 1000000\r\n\r\n";
        stream.write_all(head.as_bytes()).await.unwrap();
        sent.send(()).unwrap();
        while stream.write_all(b"a").await.is_ok() {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });
    let options = HttpModuleOptions::new().timeout(Duration::from_secs(3600));
    let service = Service::new(options).unwrap();
    let url = format!("http://{address}/slow");
    let call = tokio::spawn(async move { service.get(&url).send().await });
    started.recv().await.unwrap();
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(3601)).await;

    let error = call.await.unwrap().unwrap_err();
    assert_eq!(error.kind(), HttpClientErrorKind::Timeout);
    assert_eq!(
        error.to_string(),
        format!("GET http://{address}/slow did not answer within 3600s")
    );
}

/// HC-1: the timeout of a request replaces that of the options, and zero is refused in both places.
#[tokio::test]
async fn hc1_timeout_of_a_request_and_zero() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let service = Service::new(HttpModuleOptions::new()).unwrap();
    let error = service
        .get(&url)
        .timeout(Duration::from_millis(1))
        .send()
        .await
        .unwrap_err();
    assert_eq!(error.kind(), HttpClientErrorKind::Timeout);
    assert!(error.to_string().ends_with("did not answer within 1ms"));

    let error = service
        .get(&url)
        .timeout(Duration::ZERO)
        .send()
        .await
        .unwrap_err();
    assert_eq!(error.kind(), HttpClientErrorKind::InvalidRequest);
    let zero = HttpModuleOptions::new().timeout(Duration::ZERO);
    let error = Service::new(zero).unwrap_err();
    assert_eq!(error.kind(), HttpClientErrorKind::InvalidRequest);
}

/// HC-2: what stays below the base URL is appended to its path.
#[tokio::test]
async fn hc2_a_url_is_appended_to_the_base() {
    let cases = [
        ("/invoices/7", "http://billing/v1/invoices/7"),
        ("invoices/7", "http://billing/v1/invoices/7"),
        ("", "http://billing/v1"),
        ("/", "http://billing/v1/"),
        ("?a=1", "http://billing/v1?a=1"),
        ("#part", "http://billing/v1"),
        ("a%20b?next=/../x", "http://billing/v1/a%20b?next=/../x"),
        ("users:batchGet", "http://billing/v1/users:batchGet"),
        ("/http://evil", "http://billing/v1/http://evil"),
        ("@evil/x", "http://billing/v1/@evil/x"),
        ("..a/b..", "http://billing/v1/..a/b.."),
    ];
    for base in ["http://billing/v1", "http://billing/v1/"] {
        let (service, _) = echo(Some(base));
        for (url, expected) in cases {
            // With a trailing slash, the empty URL is the base as it was written.
            let expected = match url {
                "" => base.to_owned(),
                "?a=1" => format!("{base}?a=1"),
                "#part" => base.to_owned(),
                _ => expected.to_owned(),
            };
            let response = service.get(url).send().await.unwrap();
            assert_eq!(response.text(), expected, "for {url:?}");
        }
    }
    let (service, _) = echo(Some("http://billing:8080"));
    let response = service.get("x").send().await.unwrap();
    assert_eq!(response.text(), "http://billing:8080/x");
}

/// HC-2 and HC-X5: what could leave the base URL is refused and never sent, and the text has no URL.
#[tokio::test]
async fn hc2_a_url_cannot_leave_the_base() {
    let refused = [
        "//evil",
        "//evil/x",
        "///evil",
        "http://evil",
        "https://evil/v1",
        "HTTP://billing/v1/x",
        "http:evil",
        "ftp://evil/x",
        "..",
        "/../admin",
        "a/../../admin",
        "/%2e%2e/admin",
        "/%2E./admin",
        "/.%2e",
        "..%2fadmin",
        "%2e%2e%2fadmin",
        "%252e%252e/admin",
        "%25252e%25252e%25252fadmin",
        "..;/admin",
        "\\\\evil",
        "\\evil",
        "/\\evil",
        "/..\\admin",
        "%5c..%5cadmin",
        "/.\t./admin",
        "\t//evil",
        "/..\n",
        ".. ",
        " //evil",
        "\u{0}//evil",
    ];
    let (service, calls) = echo(Some("http://billing/v1"));
    for url in refused {
        let error = service.get(url).send().await.unwrap_err();
        assert_eq!(error.kind(), HttpClientErrorKind::InvalidRequest, "{url:?}");
        assert_eq!(
            error.to_string(),
            "`GET` request refused: the URL leaves the base URL",
            "{url:?}"
        );
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

/// HC-3 and HC-X4: only `http` and `https`, in the base URL and in a request without one.
#[tokio::test]
async fn hc3_only_http_and_https() {
    let (service, calls) = echo(None);
    for url in [
        "ftp://host/x",
        "file:///etc/passwd",
        "/relative",
        "",
        "data:text/plain,a",
    ] {
        let error = service.get(url).send().await.unwrap_err();
        assert_eq!(error.kind(), HttpClientErrorKind::InvalidRequest, "{url:?}");
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(service.get("https://host/x").send().await.is_ok() == cfg!(feature = "tls"));
    assert!(service.get("http://host/x").send().await.is_ok());

    let invalid = "the base URL is invalid: it needs `http://` or `https://` and a host";
    let cases = [
        ("ftp://host", invalid),
        ("billing.internal/v1", invalid),
        ("", invalid),
        (
            "http://user:s3cr3t-marker@host",
            "the base URL is invalid: put the credentials in a header",
        ),
        (
            "http://host/v1?key=s3cr3t-marker",
            "the base URL is invalid: it takes no query and no fragment",
        ),
    ];
    for (base, text) in cases {
        let error = Service::new(HttpModuleOptions::new().base_url(base)).unwrap_err();
        assert_eq!(error.to_string(), text, "{base:?}");
        assert_eq!(error.kind(), HttpClientErrorKind::InvalidRequest);
    }
}

/// HC-4: a status other than 2xx is an error that keeps the answer.
#[tokio::test]
async fn hc4_a_status_is_an_error_with_the_answer() {
    let server = Server::answering(answer("404 Not Found", "x-id: 9\r\n", "no invoice")).await;
    let service = Service::new(HttpModuleOptions::new()).unwrap();
    let error = service
        .get(&server.url("/invoices/7"))
        .send()
        .await
        .unwrap_err();
    assert_eq!(error.kind(), HttpClientErrorKind::Status);
    let response = error.response().unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(response.headers()["x-id"], "9");
    assert_eq!(response.text(), "no invoice");
    assert_eq!(response.bytes().as_ref(), b"no invoice");
}

/// HC-5: reading stops at the limit, for a chunked answer without an end and for an announced length.
#[tokio::test]
async fn hc5_an_answer_is_bounded() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endless = format!("http://{}/", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        read_request(&mut stream).await;
        let head = "HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n";
        stream.write_all(head.as_bytes()).await.unwrap();
        while stream.write_all(b"4\r\naaaa\r\n").await.is_ok() {}
    });
    let options = HttpModuleOptions::new().max_response_bytes(10);
    let service = Service::new(options.clone()).unwrap();
    let error = service.get(&endless).send().await.unwrap_err();
    assert_eq!(error.kind(), HttpClientErrorKind::TooLarge);
    assert!(
        error
            .to_string()
            .ends_with("answered with more than 10 bytes")
    );

    let announced = Server::answering(answer("200 OK", "", "01234567890")).await;
    let error = service.get(&announced.url("/")).send().await.unwrap_err();
    assert_eq!(error.kind(), HttpClientErrorKind::TooLarge);
    // `HEAD` announces a length without a body.
    assert!(service.head(&announced.url("/")).send().await.is_ok());

    let fitting = Server::answering(answer("200 OK", "", "0123456789")).await;
    let response = service.get(&fitting.url("/")).send().await.unwrap();
    assert_eq!(response.bytes().len(), 10);

    // Without any length, the end of the connection ends the body.
    let unannounced =
        Server::answering("HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n01234567890").await;
    let error = service.get(&unannounced.url("/")).send().await.unwrap_err();
    assert_eq!(error.kind(), HttpClientErrorKind::TooLarge);

    let mock = Service::mock(options, |_| {
        http::Response::new(Bytes::from_static(&[0; 11]))
    });
    let error = mock.unwrap().get("http://x/").send().await.unwrap_err();
    assert_eq!(error.kind(), HttpClientErrorKind::TooLarge);
}

/// HC-6: an unhandled error is 504, 500 or 502, never the status of the other service.
#[tokio::test]
async fn hc6_an_unhandled_error_is_a_gateway_error() {
    for status in [StatusCode::UNAUTHORIZED, StatusCode::NOT_FOUND] {
        let error = fixed(status, "").get("x").send().await.unwrap_err();
        assert_eq!(answered_as(error), StatusCode::BAD_GATEWAY);
    }
    let error = fixed(StatusCode::OK, "")
        .get("..")
        .send()
        .await
        .unwrap_err();
    assert_eq!(answered_as(error), StatusCode::INTERNAL_SERVER_ERROR);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let silent = format!("http://{}/", listener.local_addr().unwrap());
    let service = Service::new(HttpModuleOptions::new()).unwrap();
    let call = service.get(&silent).timeout(Duration::from_millis(1));
    let error = call.send().await.unwrap_err();
    assert_eq!(answered_as(error), StatusCode::GATEWAY_TIMEOUT);

    drop(listener);
    let error = service.get(&silent).send().await.unwrap_err();
    assert_eq!(error.kind(), HttpClientErrorKind::Connect);
    assert_eq!(error.to_string(), format!("GET {silent} could not connect"));
    assert_eq!(answered_as(error), StatusCode::BAD_GATEWAY);
}

/// HC-7: no user, password, query, header or body appears in the text, the `Debug` output or the log.
#[tokio::test]
async fn hc7_no_secret_in_texts_or_logs() {
    let log = log();
    let server = Server::answering(answer("503 Service Unavailable", "", SECRET)).await;
    let garbled = Server::answering(answer("200 OK", "", "{\"a\":\"s3cr3t-marker\"}")).await;
    let options = api_key(HttpModuleOptions::new(), SECRET);
    let service = Service::new(options.clone()).unwrap();
    let url = |server: &Server| {
        format!(
            "http://{SECRET}:{SECRET}@{}/v1/invoices/7?key={SECRET}#{SECRET}",
            server.address
        )
    };
    let builder = service
        .post(&url(&server))
        .bearer_auth(SECRET)
        .query(&[("token", SECRET)])
        .json(&SECRET);
    let mut texts = vec![
        format!("{builder:?}"),
        format!("{options:?}"),
        format!("{service:?}"),
    ];

    let status = builder.send().await.unwrap_err();
    assert_eq!(
        status.to_string(),
        format!("POST http://{}/v1/invoices/7 answered 503", server.address)
    );
    texts.push(format!("{:?}", status.response().unwrap()));

    let decoded = service.get(&url(&garbled)).send().await.unwrap();
    texts.push(format!("{decoded:?}"));
    let decode = decoded.json::<BTreeMap<String, u32>>().unwrap_err();
    assert_eq!(decode.kind(), HttpClientErrorKind::Decode);
    assert_eq!(
        decode.to_string(),
        format!(
            "GET http://{}/v1/invoices/7 answered with JSON that does not fit: line 1 column 20",
            garbled.address
        )
    );

    let header = service.get(&url(&server)).bearer_auth("a\nb-s3cr3t-marker");
    let header = header.send().await.unwrap_err();
    assert_eq!(header.kind(), HttpClientErrorKind::InvalidRequest);
    let nested = service
        .get(&url(&server))
        .query(&SECRET)
        .send()
        .await
        .unwrap_err();
    assert_eq!(nested.kind(), HttpClientErrorKind::InvalidRequest);

    for error in [status, decode, header, nested] {
        texts.push(format!("{error} {error:?}"));
        let exception = Exception::from(error);
        texts.push(format!("{:?}", exception.as_http()));
    }
    texts.push(log.text());
    for text in texts {
        assert!(!text.contains(SECRET), "{text}");
    }
    // The server did get them, so the test tests something.
    assert!(server.requests()[0].contains(SECRET));
}

/// HC-8: `send` and `json` log the error: a status of 4xx at `debug`, everything else at `warn`.
#[tokio::test]
async fn hc8_errors_are_logged() {
    let log = log();
    let missing = fixed(StatusCode::NOT_FOUND, "");
    let _ = missing.get("hc8-missing").send().await;
    let broken = fixed(StatusCode::SERVICE_UNAVAILABLE, "");
    let _ = broken.get("hc8-broken").send().await;
    let response = fixed(StatusCode::OK, "no").get("hc8-decode").send().await;
    let _ = response.unwrap().json::<u32>();

    let text = log.text();
    let line = |part: &str| {
        let lines: Vec<&str> = text.lines().filter(|line| line.contains(part)).collect();
        assert_eq!(lines.len(), 1, "{part} in {text}");
        lines[0].to_owned()
    };
    assert!(line("/hc8-missing answered 404").contains("DEBUG"));
    assert!(line("/hc8-broken answered 503").contains("WARN"));
    assert!(line("/hc8-decode answered with JSON").contains("WARN"));
}

/// HC-9: a request whose connection closes without an answer is not sent again.
#[tokio::test]
async fn hc9_nothing_is_sent_twice() {
    let server = Server::answering("").await;
    let service = Service::new(HttpModuleOptions::new()).unwrap();
    let error = service.get(&server.url("/once")).send().await.unwrap_err();
    assert_eq!(error.kind(), HttpClientErrorKind::Transport);
    assert_eq!(
        error.to_string(),
        format!("GET {} failed on the way", server.url("/once"))
    );
    assert_eq!(server.requests().len(), 1);
}

/// HC-10: with default headers, a redirect to another host is not followed, neither by the service nor by its
/// client.
#[tokio::test]
async fn hc10_default_headers_never_go_to_another_host() {
    let other = Server::answering(answer("200 OK", "", "other")).await;
    let location = format!("location: {}\r\n", other.url("/stolen"));
    for status in [
        "301 Moved Permanently",
        "302 Found",
        "307 Temporary Redirect",
    ] {
        let first = Server::answering(answer(status, &location, "")).await;
        let options = api_key(HttpModuleOptions::new().base_url(first.url("")), SECRET);
        let service = Service::new(options).unwrap();
        let error = service.get("/x").send().await.unwrap_err();
        assert_eq!(error.kind(), HttpClientErrorKind::Status);
        let code = error.response().unwrap().status();
        assert!(code.is_redirection(), "{status}: {code}");

        let client = service.client().unwrap();
        let response = client.get(first.url("/x")).send().await.unwrap();
        assert!(response.status().is_redirection());
    }
    assert!(other.requests().is_empty());

    // Without default headers there is nothing to protect.
    let first = Server::answering(answer("302 Found", &location, "")).await;
    let service = Service::new(HttpModuleOptions::new()).unwrap();
    let call = service
        .get(&first.url("/x?key=s3cr3t-marker"))
        .bearer_auth(SECRET);
    assert_eq!(call.send().await.unwrap().text(), "other");
    // Neither `Authorization` nor the first URL, in a `Referer`, goes along.
    assert!(
        !other.requests()[0].contains(SECRET),
        "{:?}",
        other.requests()
    );
}

/// HC-10: with a base URL and no default header, a header and the body of a request do not follow a redirect to
/// another host.
#[tokio::test]
async fn hc10_a_base_url_keeps_a_request_on_its_origin() {
    let other = Server::answering(answer("200 OK", "", "other")).await;
    let location = format!("location: {}\r\n", other.url("/stolen"));
    let first = Server::answering(answer("307 Temporary Redirect", &location, "")).await;
    let service = Service::new(HttpModuleOptions::new().base_url(first.url(""))).unwrap();
    let result = service
        .post("x")
        .header(
            HeaderName::from_static("x-api-key"),
            HeaderValue::from_static(SECRET),
        )
        .json(SECRET)
        .send()
        .await;
    assert!(other.requests().is_empty(), "{:?}", other.requests());
    let error = result.unwrap_err();
    assert_eq!(error.kind(), HttpClientErrorKind::Status);
    assert_eq!(
        error.response().unwrap().status(),
        StatusCode::TEMPORARY_REDIRECT
    );

    let client = service.client().unwrap();
    let response = client.post(first.url("/x")).body(SECRET).send().await;
    assert!(response.unwrap().status().is_redirection());
    assert!(other.requests().is_empty());
}

/// HC-10: a redirect on the same host is followed with the default headers, and after 10 it fails.
#[tokio::test]
async fn hc10_redirects_on_the_same_host() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let requests = Arc::new(Mutex::new(Vec::<String>::new()));
    let recorded = requests.clone();
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let request = read_request(&mut stream).await;
            let reply = if request.starts_with("GET /end ") {
                answer("200 OK", "", "end")
            } else if request.starts_with("GET /once ") {
                answer("302 Found", "location: /end\r\n", "")
            } else {
                answer("302 Found", "location: /loop\r\n", "")
            };
            recorded.lock().unwrap().push(request);
            stream.write_all(reply.as_bytes()).await.unwrap();
        }
    });
    let base = format!("http://{address}");
    for options in [
        api_key(HttpModuleOptions::new().base_url(&base), "key"),
        HttpModuleOptions::new().base_url(&base),
    ] {
        let protected = !options.headers.is_empty();
        let service = Service::new(options).unwrap();
        requests.lock().unwrap().clear();
        assert_eq!(service.get("once").send().await.unwrap().text(), "end");
        let followed = requests.lock().unwrap()[1].clone();
        assert_eq!(followed.contains("x-api-key: key"), protected);

        requests.lock().unwrap().clear();
        let error = service.get("loop").send().await.unwrap_err();
        assert_eq!(error.kind(), HttpClientErrorKind::Transport);
        assert_eq!(requests.lock().unwrap().len(), 11);
    }
}

/// HC-11: dropping the future of `send` closes the connection.
#[tokio::test]
async fn hc11_dropping_the_future_cancels() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    // So long that only the dropped future can close the connection.
    let options = HttpModuleOptions::new().timeout(Duration::from_secs(3600));
    let service = Service::new(options).unwrap();
    let call = tokio::spawn(async move { service.get(&url).send().await });
    let (mut stream, _) = listener.accept().await.unwrap();
    read_request(&mut stream).await;
    call.abort();
    let mut rest = Vec::new();
    let closed = stream.read_to_end(&mut rest).await;
    // The connection ends, closed or reset, without another byte.
    assert_eq!(closed.unwrap_or(0), 0);
}

/// HC-12: a certificate that is not known fails to connect, one of a trusted authority is accepted, and no crypto
/// provider is installed in the process.
#[cfg(feature = "tls")]
#[tokio::test]
async fn hc12_tls_on_ring_with_known_authorities() {
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};

    let certificate =
        CertificateDer::from_pem_slice(include_bytes!("../tests/fixtures/localhost-cert.pem"))
            .unwrap();
    let key = PrivateKeyDer::from_pem_slice(include_bytes!("../tests/fixtures/localhost-key.pem"))
        .unwrap();
    // Deprecated in newer rustls for the lack of post-quantum key exchange only.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let server = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![certificate.clone()], key)
        .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("https://{}/x", listener.local_addr().unwrap());
    tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            if let Ok(mut stream) = acceptor.accept(stream).await {
                read_request(&mut stream).await;
                let reply = answer("200 OK", "", "secure");
                stream.write_all(reply.as_bytes()).await.unwrap();
                stream.shutdown().await.unwrap();
            }
        }
    });

    let service = Service::new(HttpModuleOptions::new()).unwrap();
    let error = service.get(&url).send().await.unwrap_err();
    assert_eq!(error.kind(), HttpClientErrorKind::Connect);

    let mut roots = rustls::RootCertStore::empty();
    roots.add(certificate).unwrap();
    let trusting = Service::with_roots(HttpModuleOptions::new(), roots).unwrap();
    assert_eq!(trusting.get(&url).send().await.unwrap().text(), "secure");
    assert!(rustls::crypto::CryptoProvider::get_default().is_none());
}

/// HC-13: a mock is given the request as it would be sent: URL, merged headers, query and body.
#[tokio::test]
async fn hc13_a_mock_gets_the_request() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let recorded = seen.clone();
    let options = api_key(
        HttpModuleOptions::new().base_url("http://billing/v1"),
        "key",
    )
    .header(header::ACCEPT, HeaderValue::from_static("text/csv"));
    let service = Service::mock(options, move |request| {
        let parts = (
            request.method().clone(),
            request.uri().to_string(),
            request.headers().clone(),
            request.body().clone(),
        );
        recorded.lock().unwrap().push(parts);
        http::Response::new(Bytes::from_static(b"{\"id\":7}"))
    })
    .unwrap();
    assert!(service.client().is_none());

    let response = service
        .post("invoices")
        .query(&[("a", "1 2")])
        .query(&[("b", "&")])
        .header(header::ACCEPT, HeaderValue::from_static("application/json"))
        .json(&[1, 2])
        .send()
        .await
        .unwrap();
    assert_eq!(response.json::<BTreeMap<String, u32>>().unwrap()["id"], 7);
    service.put("a").body("raw").send().await.unwrap();
    service.patch("a").send().await.unwrap();
    service.delete("a").send().await.unwrap();

    let seen = seen.lock().unwrap();
    let (method, uri, headers, body) = &seen[0];
    assert_eq!(method, Method::POST);
    assert_eq!(uri, "http://billing/v1/invoices?a=1+2&b=%26");
    assert_eq!(headers["x-api-key"], "key");
    assert_eq!(headers[header::ACCEPT], "application/json");
    assert_eq!(headers[header::CONTENT_TYPE], "application/json");
    assert_eq!(headers.get_all(header::ACCEPT).iter().count(), 1);
    assert!(headers["x-api-key"].is_sensitive());
    assert_eq!(body.as_ref(), b"[1,2]");
    assert_eq!(seen[1].0, Method::PUT);
    assert_eq!(seen[1].2[header::ACCEPT], "text/csv");
    assert_eq!(seen[1].3.as_ref(), b"raw");
    assert_eq!(seen[2].0, Method::PATCH);
    assert_eq!(seen[3].0, Method::DELETE);
}

/// HC-13: the network gets the same headers as a mock, each once.
#[tokio::test]
async fn hc13_the_network_gets_the_same_headers() {
    let server = Server::answering(answer("200 OK", "", "")).await;
    let options = api_key(HttpModuleOptions::new().base_url(server.url("")), "key")
        .header(header::ACCEPT, HeaderValue::from_static("text/csv"));
    let service = Service::new(options).unwrap();
    service
        .post("x")
        .header(header::ACCEPT, HeaderValue::from_static("application/json"))
        .json(&1)
        .send()
        .await
        .unwrap();
    let request = server.requests()[0].clone();
    assert_eq!(request.matches("accept:").count(), 1, "{request}");
    assert!(request.contains("accept: application/json"));
    assert!(request.contains("x-api-key: key"));
    assert!(request.contains("content-type: application/json"));
    assert!(request.ends_with("\r\n\r\n1"));
}

/// How billing is called.
pub struct Billing;

impl ModuleOptions for Billing {
    type Options = HttpModuleOptions;
    type Imports = ();

    /// Returns a fixed address.
    async fn create((): ()) -> PravelResult<HttpModuleOptions> {
        Ok(HttpModuleOptions::new().base_url("http://billing.internal/v1"))
    }
}

/// How mail is called.
pub struct Mail;

impl ModuleOptions for Mail {
    type Options = HttpModuleOptions;
    type Imports = ();

    /// Returns a fixed address.
    async fn create((): ()) -> PravelResult<HttpModuleOptions> {
        Ok(HttpModuleOptions::new().base_url("http://mail.internal"))
    }
}

/// Options with a base URL that is none.
struct Broken;

impl ModuleOptions for Broken {
    type Options = HttpModuleOptions;
    type Imports = ();

    /// Returns a bad address.
    async fn create((): ()) -> PravelResult<HttpModuleOptions> {
        Ok(HttpModuleOptions::new().base_url("billing.internal"))
    }
}

/// Uses both services.
#[injectable]
impl BillingService {
    /// Takes the services of two markers.
    fn constructor(billing: HttpService<Billing>, mail: HttpService<Mail>);

    /// Returns the path that billing answers with.
    async fn invoice(&self) -> PravelResult<String> {
        Ok(self.billing.get("/invoices/7").send().await?.text())
    }

    /// Returns the path that mail answers with.
    async fn send_mail(&self) -> PravelResult<String> {
        Ok(self.mail.post("/send").send().await?.text())
    }
}

/// Imports the services of two markers and a plain one.
#[module(
    imports = [HttpModule<Billing>, HttpModule<Mail>, HttpModule],
    providers = [BillingService],
    exports = [BillingService]
)]
struct AppModule;

/// HC-14: each marker is a provider of its own, and a plain `HttpModule` has the default options.
#[tokio::test]
async fn hc14_each_marker_is_a_provider() {
    let testing = Test::create_testing_module::<AppModule>()
        .compile()
        .await
        .unwrap();
    let billing = testing.get::<HttpService<Billing>>().unwrap();
    let mail = testing.get::<HttpService<Mail>>().unwrap();
    let plain = testing.get::<HttpService>().unwrap();
    let base = |base: &Option<reqwest::Url>| base.as_ref().map(ToString::to_string);
    assert_eq!(
        base(&billing.inner.base).as_deref(),
        Some("http://billing.internal/v1")
    );
    assert_eq!(
        base(&mail.inner.base).as_deref(),
        Some("http://mail.internal/")
    );
    assert_eq!(plain.inner.base, None);
    assert_eq!(plain.inner.timeout, Duration::from_secs(10));
    assert_eq!(plain.inner.max_response_bytes, 10 * 1024 * 1024);
}

/// HC-13: mocks take the place of the services of the modules.
#[tokio::test]
async fn hc13_a_mock_overrides_the_provider() {
    let options = HttpModuleOptions::new().base_url("http://billing");
    let billing = HttpService::<Billing>::mock(options, |request| {
        http::Response::new(Bytes::from(request.uri().path().to_owned()))
    })
    .unwrap();
    let options = HttpModuleOptions::new().base_url("http://mail");
    let mail = HttpService::<Mail>::mock(options, |_| {
        http::Response::new(Bytes::from_static(b"mail"))
    })
    .unwrap();
    let testing = Test::create_testing_module::<AppModule>()
        .override_provider::<HttpService<Billing>>()
        .use_value(Arc::new(billing))
        .override_provider::<HttpService<Mail>>()
        .use_value(Arc::new(mail))
        .compile()
        .await
        .unwrap();
    let service = testing.get::<BillingService>().unwrap();
    assert_eq!(service.invoice().await.unwrap(), "/invoices/7");
    assert_eq!(service.send_mail().await.unwrap(), "mail");
}

/// Imports a module whose options are wrong.
#[module(imports = [HttpModule<Broken>])]
struct BrokenModule;

/// HC-X4: a bad base URL stops the start, and the text names the module and no part of the URL.
#[tokio::test]
async fn hcx4_a_bad_base_url_stops_the_start() {
    let error = Factory::create::<BrokenModule>().await.err().unwrap();
    let text = error.to_string();
    assert!(text.contains("HttpModule<"), "{text}");
    assert!(text.contains("Broken>` could not be created"), "{text}");
    assert!(
        text.ends_with("the base URL is invalid: it needs `http://` or `https://` and a host"),
        "{text}"
    );
}

/// The exports of the module give the service that the importers got.
#[tokio::test]
async fn the_module_exports_one_service() {
    let context = Factory::create_application_context::<HttpModule>()
        .await
        .unwrap();
    let first: Arc<HttpService> = context.get();
    let second: Arc<HttpService> = context.get();
    assert!(Arc::ptr_eq(&first, &second));
    /// Fails to build when the module does not export the service.
    fn exports<M: Module + Export<HttpService>>() {}
    exports::<HttpModule>();
}
