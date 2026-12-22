//! Errors of outgoing calls, which carry neither the URL of the request nor its headers, query or bodies.

use std::{error::Error, fmt, sync::Arc, time::Duration};

use http::{Method, StatusCode};
use pravel::{BadGatewayException, GatewayTimeoutException, InternalServerErrorException};

use crate::HttpClientResponse;

/// What a call is, for the text of its errors: the method and the URL without user, password, query and fragment.
#[derive(Debug, Clone)]
pub(crate) struct Target {
    pub(crate) method: Method,
    pub(crate) url: Arc<str>,
}

impl fmt::Display for Target {
    /// Writes `GET https://host/path`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.method, self.url)
    }
}

/// Why a call failed (`AxiosError`). Neither `Display` nor `Debug` shows user, password, query, headers or bodies.
///
/// An error that reaches the client of the application unhandled is answered as 504 "Gateway Timeout" for
/// [`HttpClientErrorKind::Timeout`], 500 for [`HttpClientErrorKind::InvalidRequest`] and 502 "Bad Gateway" for the
/// rest: `source()` returns the matching exception, which is how pravel extends an `HttpException`. A 401 or 404 of
/// the other service is therefore never passed on as one's own; map it by hand where that is wanted.
pub struct HttpClientError(Box<Failure>);

/// The parts of an error, boxed so that a `Result` with one stays small.
struct Failure {
    detail: Detail,
    target: Option<Target>,
    response: Option<HttpClientResponse>,
    upstream: Upstream,
}

/// What went wrong, with what the text needs.
enum Detail {
    /// The service cannot be created: the text is complete.
    Setup(&'static str),
    /// The request is refused before it is sent: the reason.
    Refused(&'static str),
    /// The status was not 2xx.
    Status(StatusCode),
    /// The call took longer than this.
    Timeout(Duration),
    /// The connection could not be made.
    Connect,
    /// The answer is larger than this many bytes.
    TooLarge(usize),
    /// The answer is no JSON that fits: where serde stopped.
    Decode { line: usize, column: usize },
    /// Anything else on the way.
    Transport,
}

/// The exception that an unhandled error is answered as.
enum Upstream {
    /// 504.
    Timeout(GatewayTimeoutException),
    /// 500.
    Internal(InternalServerErrorException),
    /// 502.
    Gateway(BadGatewayException),
}

/// What went wrong (`error.code` of Axios).
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpClientErrorKind {
    /// The service or the request is wrong, and nothing was sent.
    InvalidRequest,
    /// No connection could be made, for example because TLS refused the certificate.
    Connect,
    /// The call took longer than its timeout.
    Timeout,
    /// The status of the answer was not 2xx (`validateStatus`).
    Status,
    /// The answer is larger than the limit.
    TooLarge,
    /// The body of the answer does not fit the requested type.
    Decode,
    /// Anything else on the way, such as a connection that was cut.
    Transport,
}

impl HttpClientError {
    /// Creates an error and the exception it extends.
    fn new(detail: Detail, target: Option<Target>) -> Self {
        let upstream = match &detail {
            Detail::Timeout(_) => Upstream::Timeout(GatewayTimeoutException::default()),
            Detail::Setup(_) | Detail::Refused(_) => {
                Upstream::Internal(InternalServerErrorException::default())
            }
            _ => Upstream::Gateway(BadGatewayException::default()),
        };
        Self(Box::new(Failure {
            detail,
            target,
            response: None,
            upstream,
        }))
    }

    /// Creates the error of a service that cannot be created. `reason` is the whole text.
    pub(crate) fn setup(reason: &'static str) -> Self {
        Self::new(Detail::Setup(reason), None)
    }

    /// Creates the error of a request that is refused before it is sent.
    pub(crate) fn refused(method: Method, reason: &'static str) -> Self {
        let target = Target {
            method,
            url: Arc::from(""),
        };
        Self::new(Detail::Refused(reason), Some(target))
    }

    /// Creates the error of an answer whose status is not 2xx, which keeps the answer.
    pub(crate) fn status(target: Target, response: HttpClientResponse) -> Self {
        let mut error = Self::new(Detail::Status(response.status()), Some(target));
        error.0.response = Some(response);
        error
    }

    /// Creates the error of a call that took longer than `limit`.
    pub(crate) fn timeout(target: Target, limit: Duration) -> Self {
        Self::new(Detail::Timeout(limit), Some(target))
    }

    /// Creates the error of a connection that could not be made.
    pub(crate) fn connect(target: Target) -> Self {
        Self::new(Detail::Connect, Some(target))
    }

    /// Creates the error of an answer that is larger than `limit` bytes.
    pub(crate) fn too_large(target: Target, limit: usize) -> Self {
        Self::new(Detail::TooLarge(limit), Some(target))
    }

    /// Creates the error of a body that does not fit, from the place where `serde_json` stopped.
    pub(crate) fn decode(target: Target, error: &serde_json::Error) -> Self {
        let detail = Detail::Decode {
            line: error.line(),
            column: error.column(),
        };
        Self::new(detail, Some(target))
    }

    /// Creates the error of any other failure on the way.
    pub(crate) fn transport(target: Target) -> Self {
        Self::new(Detail::Transport, Some(target))
    }

    /// Returns what went wrong.
    pub fn kind(&self) -> HttpClientErrorKind {
        match self.0.detail {
            Detail::Setup(_) | Detail::Refused(_) => HttpClientErrorKind::InvalidRequest,
            Detail::Status(_) => HttpClientErrorKind::Status,
            Detail::Timeout(_) => HttpClientErrorKind::Timeout,
            Detail::Connect => HttpClientErrorKind::Connect,
            Detail::TooLarge(_) => HttpClientErrorKind::TooLarge,
            Detail::Decode { .. } => HttpClientErrorKind::Decode,
            Detail::Transport => HttpClientErrorKind::Transport,
        }
    }

    /// Returns the answer when its status was the problem (`error.response`).
    pub fn response(&self) -> Option<&HttpClientResponse> {
        self.0.response.as_ref()
    }

    /// Writes the error to the log, as the default filter does not log an `HttpException`: a status of 4xx at
    /// `debug`, everything else at `warn`.
    pub(crate) fn log(&self) {
        let client_error =
            matches!(&self.0.detail, Detail::Status(status) if status.is_client_error());
        if client_error {
            tracing::debug!("{self}");
        } else {
            tracing::warn!("{self}");
        }
    }
}

/// Writes a duration as the text of an option: `3s`, or `500ms` when it is not whole seconds.
fn show_duration(duration: Duration) -> String {
    if duration.subsec_nanos() == 0 {
        format!("{}s", duration.as_secs())
    } else {
        format!("{}ms", duration.as_millis())
    }
}

impl fmt::Display for HttpClientError {
    /// Writes `GET https://billing.internal/v1/invoices/7 answered 503` and its siblings.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Some(target) = &self.0.target else {
            return match self.0.detail {
                Detail::Setup(reason) | Detail::Refused(reason) => f.write_str(reason),
                _ => f.write_str("the HTTP client failed"),
            };
        };
        match &self.0.detail {
            Detail::Setup(reason) => f.write_str(reason),
            Detail::Refused(reason) => write!(f, "`{}` request refused: {reason}", target.method),
            Detail::Status(status) => write!(f, "{target} answered {}", status.as_u16()),
            Detail::Timeout(limit) => {
                write!(
                    f,
                    "{target} did not answer within {}",
                    show_duration(*limit)
                )
            }
            Detail::Connect => write!(f, "{target} could not connect"),
            Detail::TooLarge(limit) => write!(f, "{target} answered with more than {limit} bytes"),
            Detail::Decode { line, column } => write!(
                f,
                "{target} answered with JSON that does not fit: line {line} column {column}"
            ),
            Detail::Transport => write!(f, "{target} failed on the way"),
        }
    }
}

impl fmt::Debug for HttpClientError {
    /// Writes the kind and the text, which hold no secret.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpClientError")
            .field("kind", &self.kind())
            .field("message", &self.to_string())
            .finish()
    }
}

impl Error for HttpClientError {
    /// Returns the exception that this error is answered as: 504, 500 or 502.
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(match &self.0.upstream {
            Upstream::Timeout(exception) => exception,
            Upstream::Internal(exception) => exception,
            Upstream::Gateway(exception) => exception,
        })
    }
}
