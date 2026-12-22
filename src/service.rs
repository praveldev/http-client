//! The service that calls another service.

use std::{fmt, marker::PhantomData, time::Duration};

use bytes::Bytes;
use http::{HeaderMap, Method};
use reqwest::{Url, redirect};

use crate::{DefaultHttpOptions, HttpClientError, HttpModuleOptions, HttpRequestBuilder, url};

/// How many redirects are followed (HC-10).
const MAX_REDIRECTS: usize = 10;

/// What answers the requests of a mock.
type Respond = dyn Fn(&http::Request<Bytes>) -> http::Response<Bytes> + Send + Sync;

/// What a service is made of, whatever its marker.
pub(crate) struct Inner {
    pub(crate) client: reqwest::Client,
    pub(crate) respond: Option<Box<Respond>>,
    pub(crate) base: Option<Url>,
    pub(crate) headers: HeaderMap,
    pub(crate) timeout: Duration,
    pub(crate) max_response_bytes: usize,
}

/// Calls another service (`HttpService`). The marker `O` tells services apart: `HttpService<Billing>` and
/// `HttpService<Mail>` are two providers with a pool each.
///
/// Redirects are followed, 10 at most; with a base URL or default headers in the options, only those to the same
/// scheme, host and port. The proxy variables of the environment are followed.
pub struct HttpService<O = DefaultHttpOptions> {
    pub(crate) inner: Inner,
    marker: PhantomData<fn() -> O>,
}

impl<O> HttpService<O> {
    /// Creates a service without a module (`new HttpService`). Fails when the base URL or the TLS setup is invalid,
    /// or when the timeout is zero.
    pub fn new(options: HttpModuleOptions) -> Result<Self, HttpClientError> {
        let base = check(&options)?;
        let builder = client_builder(&options);
        #[cfg(feature = "tls")]
        let builder = builder
            .tls_backend_preconfigured(crate::tls::client_config(crate::tls::system_roots())?);
        Self::build(options, base, builder, None)
    }

    /// Like [`HttpService::new`], trusting these authorities in place of those of the system.
    #[cfg(all(test, feature = "tls"))]
    pub(crate) fn with_roots(
        options: HttpModuleOptions,
        roots: rustls::RootCertStore,
    ) -> Result<Self, HttpClientError> {
        let base = check(&options)?;
        let builder =
            client_builder(&options).tls_backend_preconfigured(crate::tls::client_config(roots)?);
        Self::build(options, base, builder, None)
    }

    /// Creates a service that sends nothing: `respond` answers each request (`overrideProvider(HttpService)` with a
    /// fake). For tests. The base URL, the statuses, the size limit and the errors work as on a real service; the
    /// timeout does not apply and no redirect is followed. Fails as [`HttpService::new`] does.
    pub fn mock(
        options: HttpModuleOptions,
        respond: impl Fn(&http::Request<Bytes>) -> http::Response<Bytes> + Send + Sync + 'static,
    ) -> Result<Self, HttpClientError> {
        let base = check(&options)?;
        let builder = client_builder(&options);
        // The client only builds requests here: no authority is loaded for it.
        #[cfg(feature = "tls")]
        let builder = builder
            .tls_backend_preconfigured(crate::tls::client_config(rustls::RootCertStore::empty())?);
        Self::build(options, base, builder, Some(Box::new(respond)))
    }

    /// Builds the client and puts the service together.
    fn build(
        options: HttpModuleOptions,
        base: Option<Url>,
        builder: reqwest::ClientBuilder,
        respond: Option<Box<Respond>>,
    ) -> Result<Self, HttpClientError> {
        let client = builder
            .build()
            .map_err(|_| HttpClientError::setup("the HTTP client could not be created"))?;
        Ok(Self {
            inner: Inner {
                client,
                respond,
                base,
                headers: options.headers,
                timeout: options.timeout,
                max_response_bytes: options.max_response_bytes,
            },
            marker: PhantomData,
        })
    }

    /// Starts a request (`request`). `url` continues the path of the base URL, or is a whole `http` or `https` URL
    /// when there is none.
    ///
    /// With a base URL the request cannot leave it. `send` fails with the kind `InvalidRequest` for a whole URL,
    /// one that begins with `//`, one with a `..` segment (also percent-encoded), one with a backslash or a control
    /// character in it, and one that begins or ends with a space. A value from a user still has to be encoded or
    /// checked before it is put into `url`: a `/`, `?` or `#` in it changes which route below the base is called.
    pub fn request(&self, method: Method, url: &str) -> HttpRequestBuilder<'_> {
        let target = url::resolve(self.inner.base.as_ref(), url);
        HttpRequestBuilder::new(&self.inner, method, target)
    }

    /// Starts a `GET` request (`get`).
    pub fn get(&self, url: &str) -> HttpRequestBuilder<'_> {
        self.request(Method::GET, url)
    }

    /// Starts a `POST` request (`post`).
    pub fn post(&self, url: &str) -> HttpRequestBuilder<'_> {
        self.request(Method::POST, url)
    }

    /// Starts a `PUT` request (`put`).
    pub fn put(&self, url: &str) -> HttpRequestBuilder<'_> {
        self.request(Method::PUT, url)
    }

    /// Starts a `PATCH` request (`patch`).
    pub fn patch(&self, url: &str) -> HttpRequestBuilder<'_> {
        self.request(Method::PATCH, url)
    }

    /// Starts a `DELETE` request (`delete`).
    pub fn delete(&self, url: &str) -> HttpRequestBuilder<'_> {
        self.request(Method::DELETE, url)
    }

    /// Starts a `HEAD` request (`head`).
    pub fn head(&self, url: &str) -> HttpRequestBuilder<'_> {
        self.request(Method::HEAD, url)
    }

    /// Returns the client below (`axiosRef`), for streams, forms and uploads. The base URL, the timeout, the limit
    /// and the errors of this crate do not apply to it; the default headers and the rule for redirects do. An error
    /// of this client can show a whole URL: call `without_url` on it before it is logged. A mock has none.
    pub fn client(&self) -> Option<&reqwest::Client> {
        match self.inner.respond {
            Some(_) => None,
            None => Some(&self.inner.client),
        }
    }
}

impl<O> fmt::Debug for HttpService<O> {
    /// Writes whether the service is a mock: neither base URL nor headers.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpService")
            .field("mock", &self.inner.respond.is_some())
            .finish_non_exhaustive()
    }
}

/// Checks the options and reads their base URL.
fn check(options: &HttpModuleOptions) -> Result<Option<Url>, HttpClientError> {
    if options.timeout.is_zero() {
        return Err(HttpClientError::setup("the timeout is invalid: it is zero"));
    }
    options.base_url.as_deref().map(url::parse_base).transpose()
}

/// Starts a client with the default headers and the rule for redirects. `Referer` is off: it would give the path
/// and query of the first URL to the host of a redirect.
fn client_builder(options: &HttpModuleOptions) -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .default_headers(options.headers.clone())
        .redirect(redirect_policy(
            options.base_url.is_some() || !options.headers.is_empty(),
        ))
        .referer(false)
}

/// Follows 10 redirects at most. With `same_origin`, a redirect to another scheme, host or port is not followed, so
/// that the answer with the 3xx status is returned (HC-10).
fn redirect_policy(same_origin: bool) -> redirect::Policy {
    if !same_origin {
        return redirect::Policy::limited(MAX_REDIRECTS);
    }
    redirect::Policy::custom(|attempt| {
        let leaves = attempt
            .previous()
            .first()
            .is_none_or(|first| first.origin() != attempt.url().origin());
        if leaves {
            attempt.stop()
        } else if attempt.previous().len() > MAX_REDIRECTS {
            attempt.error("too many redirects")
        } else {
            attempt.follow()
        }
    })
}
