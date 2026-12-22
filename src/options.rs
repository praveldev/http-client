//! The options of a call and of the module that provides the service.

use std::{fmt, time::Duration};

use http::{HeaderMap, HeaderName, HeaderValue};
use pravel::{ModuleOptions, Result};

/// The default time for a call: from connecting to the end of the answer.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);

/// The default size of the largest answer: 10 MiB.
const DEFAULT_MAX_RESPONSE_BYTES: usize = 10 * 1024 * 1024;

/// Options (`HttpModuleOptions`). `Debug` writes no header value.
#[derive(Clone)]
pub struct HttpModuleOptions {
    pub(crate) base_url: Option<String>,
    pub(crate) timeout: Duration,
    pub(crate) headers: HeaderMap,
    pub(crate) max_response_bytes: usize,
}

impl HttpModuleOptions {
    /// No base URL, 10 seconds for a call, 10 MiB for an answer.
    pub fn new() -> Self {
        Self {
            base_url: None,
            timeout: DEFAULT_TIMEOUT,
            headers: HeaderMap::new(),
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
        }
    }

    /// Sets the start of every URL (`baseURL`), such as `https://billing.internal/v1`. A request can no longer
    /// leave it: see [`HttpService::request`](crate::HttpService::request). A redirect to another scheme, host or
    /// port is not followed either.
    pub fn base_url(mut self, url: impl Into<String>) -> Self {
        self.base_url = Some(url.into());
        self
    }

    /// Sets how long a call may take, from connecting to the end of the answer (`timeout`). Zero is refused when
    /// the service is created.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Adds a header to every request (`headers`), replacing one of the same name. Its value is marked as
    /// sensitive. With a header here, a redirect to another host is not followed.
    pub fn header(mut self, name: HeaderName, mut value: HeaderValue) -> Self {
        value.set_sensitive(true);
        self.headers.insert(name, value);
        self
    }

    /// Sets the size of the largest answer (`maxContentLength`).
    pub fn max_response_bytes(mut self, bytes: usize) -> Self {
        self.max_response_bytes = bytes;
        self
    }
}

impl Default for HttpModuleOptions {
    /// Same as [`HttpModuleOptions::new`].
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for HttpModuleOptions {
    /// Writes the names of the headers, never their values, and not the base URL, which may name an internal host.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<&str> = self.headers.keys().map(HeaderName::as_str).collect();
        f.debug_struct("HttpModuleOptions")
            .field("has_base_url", &self.base_url.is_some())
            .field("timeout", &self.timeout)
            .field("headers", &names)
            .field("max_response_bytes", &self.max_response_bytes)
            .finish()
    }
}

/// The options of a plain `HttpModule`: `HttpModuleOptions::new()`.
pub struct DefaultHttpOptions;

impl ModuleOptions for DefaultHttpOptions {
    type Options = HttpModuleOptions;
    type Imports = ();

    /// Returns the options without a base URL.
    async fn create((): ()) -> Result<HttpModuleOptions> {
        Ok(HttpModuleOptions::new())
    }
}
