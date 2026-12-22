//! A request before it is sent, and the sending.

use std::{fmt, sync::Arc, time::Duration};

use bytes::{Bytes, BytesMut};
use http::{HeaderMap, HeaderName, HeaderValue, Method, header};
use reqwest::Url;
use serde::Serialize;

use crate::{HttpClientError, HttpClientResponse, error::Target, service::Inner};

/// A request before it is sent. A mistake in it is reported by `send`.
///
/// Leaving out `send` is a warning (HC-X3):
///
/// ```compile_fail
/// #![deny(unused_must_use)]
/// use pravel_http_client::{HttpModuleOptions, HttpService};
///
/// fn forgotten(http: &HttpService) {
///     http.get("/x");
/// }
/// ```
#[must_use = "a request is sent by `send`"]
pub struct HttpRequestBuilder<'a> {
    inner: &'a Inner,
    method: Method,
    /// The request so far, or why it is refused: the first mistake is kept.
    state: Result<Pending, &'static str>,
}

/// A request without mistakes so far.
struct Pending {
    request: reqwest::RequestBuilder,
    headers: HeaderMap,
    timeout: Duration,
    json: bool,
}

impl<'a> HttpRequestBuilder<'a> {
    /// Starts a request to the resolved URL, or one that is refused.
    pub(crate) fn new(inner: &'a Inner, method: Method, url: Result<Url, &'static str>) -> Self {
        let state = url.map(|url| Pending {
            request: inner.client.request(method.clone(), url),
            headers: HeaderMap::new(),
            timeout: inner.timeout,
            json: false,
        });
        Self {
            inner,
            method,
            state,
        }
    }

    /// Applies `change` to a request that has no mistake yet.
    fn map(mut self, change: impl FnOnce(Pending) -> Result<Pending, &'static str>) -> Self {
        self.state = self.state.and_then(change);
        self
    }

    /// Sets a header, replacing one of the options. Its value is marked as sensitive.
    ///
    /// With a base URL or a header in the options, a redirect to another scheme, host or port is not followed.
    /// Without a base URL (and without such a header), a redirect takes the headers of the request along to wherever
    /// it points and, for 307 and 308, the body too; only `Authorization` and a few others of its kind never go to
    /// another host.
    pub fn header(self, name: HeaderName, mut value: HeaderValue) -> Self {
        value.set_sensitive(true);
        self.map(|mut pending| {
            pending.headers.insert(name, value);
            Ok(pending)
        })
    }

    /// Sends `Authorization: Bearer <token>`.
    pub fn bearer_auth(self, token: &str) -> Self {
        match HeaderValue::try_from(format!("Bearer {token}")) {
            Ok(value) => self.header(header::AUTHORIZATION, value),
            Err(_) => self.map(|_| Err("the bearer token is no header value")),
        }
    }

    /// Adds to the query (`params`).
    pub fn query<T: Serialize + ?Sized>(self, query: &T) -> Self {
        self.map(|mut pending| {
            pending.request = pending.request.query(query);
            Ok(pending)
        })
    }

    /// Sends `body` as JSON (`data`), with `Content-Type: application/json` unless a header names another type.
    pub fn json<T: Serialize + ?Sized>(self, body: &T) -> Self {
        let written = serde_json::to_vec(body);
        self.map(|mut pending| {
            let written = written.map_err(|_| "the body cannot be written as JSON")?;
            pending.request = pending.request.body(written);
            pending.json = true;
            Ok(pending)
        })
    }

    /// Sends these bytes.
    pub fn body(self, body: impl Into<Bytes>) -> Self {
        let body: Bytes = body.into();
        self.map(|mut pending| {
            pending.request = pending.request.body(body);
            pending.json = false;
            Ok(pending)
        })
    }

    /// Replaces the timeout of the options. Zero is a mistake.
    pub fn timeout(self, timeout: Duration) -> Self {
        self.map(|mut pending| {
            if timeout.is_zero() {
                return Err("the timeout is zero");
            }
            pending.timeout = timeout;
            Ok(pending)
        })
    }

    /// Sends the request and reads the whole answer (`firstValueFrom(http.request(..))`). Fails for a status other
    /// than 2xx too (`validateStatus`), and every failure is logged: a status of 4xx at `debug`, the rest at
    /// `warn`. Dropping the future cancels the call. Nothing is sent twice.
    pub async fn send(self) -> Result<HttpClientResponse, HttpClientError> {
        let result = self.perform().await;
        if let Err(error) = &result {
            error.log();
        }
        result
    }

    /// Sends the request, without logging.
    async fn perform(self) -> Result<HttpClientResponse, HttpClientError> {
        let Self {
            inner,
            method,
            state,
        } = self;
        let refused = |reason| HttpClientError::refused(method.clone(), reason);
        let pending = state.map_err(refused)?;

        let mut headers = inner.headers.clone();
        headers.extend(pending.headers);
        if pending.json {
            headers
                .entry(header::CONTENT_TYPE)
                .or_insert(HeaderValue::from_static("application/json"));
        }
        let request = pending
            .request
            .headers(headers)
            .build()
            .map_err(|_| refused("the URL or the query cannot be encoded"))?;
        let target = target(&method, request.url());

        let response = match &inner.respond {
            Some(respond) => {
                let response = respond(
                    &mocked(&request)
                        .ok_or_else(|| refused("the URL or the query cannot be encoded"))?,
                );
                let (parts, body) = response.into_parts();
                if body.len() > inner.max_response_bytes {
                    return Err(HttpClientError::too_large(target, inner.max_response_bytes));
                }
                HttpClientResponse::new(target.clone(), parts.status, parts.headers, body)
            }
            None => {
                let exchange = exchange(inner, request, &target);
                tokio::time::timeout(pending.timeout, exchange)
                    .await
                    .map_err(|_| HttpClientError::timeout(target.clone(), pending.timeout))??
            }
        };
        if response.status().is_success() {
            Ok(response)
        } else {
            Err(HttpClientError::status(target, response))
        }
    }
}

impl fmt::Debug for HttpRequestBuilder<'_> {
    /// Writes the method: neither URL, headers, query nor body.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpRequestBuilder")
            .field("method", &self.method)
            .finish_non_exhaustive()
    }
}

/// Returns what errors may say about a call: the method and the URL without user, password, query and fragment.
fn target(method: &Method, url: &Url) -> Target {
    let mut url = url.clone();
    // Both fail only for a URL without a host, which has neither.
    let _ = url.set_username("");
    let _ = url.set_password(None);
    url.set_query(None);
    url.set_fragment(None);
    Target {
        method: method.clone(),
        url: Arc::from(url.as_str()),
    }
}

/// Turns a request into the one that a mock is given.
fn mocked(request: &reqwest::Request) -> Option<http::Request<Bytes>> {
    let body = request
        .body()
        .and_then(reqwest::Body::as_bytes)
        .map(Bytes::copy_from_slice)
        .unwrap_or_default();
    let mut mocked = http::Request::new(body);
    *mocked.method_mut() = request.method().clone();
    *mocked.uri_mut() = request.url().as_str().parse().ok()?;
    *mocked.headers_mut() = request.headers().clone();
    Some(mocked)
}

/// Sends the request over the network and reads the answer, up to the limit (HC-5).
async fn exchange(
    inner: &Inner,
    request: reqwest::Request,
    target: &Target,
) -> Result<HttpClientResponse, HttpClientError> {
    let failed = |error: reqwest::Error| {
        if error.is_connect() {
            HttpClientError::connect(target.clone())
        } else {
            HttpClientError::transport(target.clone())
        }
    };
    let limit = inner.max_response_bytes;
    let too_large = || HttpClientError::too_large(target.clone(), limit);

    let mut response = inner.client.execute(request).await.map_err(failed)?;
    // The announced length saves reading; the count below is what holds. A `HEAD` answer announces a body that
    // does not come.
    if target.method != Method::HEAD
        && response
            .content_length()
            .is_some_and(|length| usize::try_from(length).map_or(true, |length| length > limit))
    {
        return Err(too_large());
    }
    let mut body = BytesMut::new();
    while let Some(chunk) = response.chunk().await.map_err(failed)? {
        if chunk.len() > limit.saturating_sub(body.len()) {
            return Err(too_large());
        }
        body.extend_from_slice(&chunk);
    }
    let status = response.status();
    let headers = std::mem::take(response.headers_mut());
    Ok(HttpClientResponse::new(
        target.clone(),
        status,
        headers,
        body.freeze(),
    ))
}
