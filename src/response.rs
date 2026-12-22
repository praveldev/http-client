//! The answer of a call.

use std::fmt;

use bytes::Bytes;
use http::{HeaderMap, StatusCode};
use serde::de::DeserializeOwned;

use crate::{HttpClientError, error::Target};

/// An answer (`AxiosResponse`).
pub struct HttpClientResponse {
    status: StatusCode,
    headers: HeaderMap,
    body: Bytes,
    target: Target,
}

impl HttpClientResponse {
    /// Creates the answer of the call `target`.
    pub(crate) fn new(target: Target, status: StatusCode, headers: HeaderMap, body: Bytes) -> Self {
        Self {
            status,
            headers,
            body,
            target,
        }
    }

    /// Returns the status.
    pub fn status(&self) -> StatusCode {
        self.status
    }

    /// Returns the headers.
    pub fn headers(&self) -> &HeaderMap {
        &self.headers
    }

    /// Returns the body.
    pub fn bytes(&self) -> &Bytes {
        &self.body
    }

    /// Returns the body as text; bytes that are no UTF-8 are replaced.
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// Decodes the body from JSON (`data`). Fails with the kind `Decode`, whose text has the line and column where
    /// the body stopped to fit and never a part of the body; the failure is logged at `warn`.
    pub fn json<T: DeserializeOwned>(&self) -> Result<T, HttpClientError> {
        serde_json::from_slice(&self.body).map_err(|error| {
            let error = HttpClientError::decode(self.target.clone(), &error);
            error.log();
            error
        })
    }
}

impl fmt::Debug for HttpClientResponse {
    /// Writes the status and the size of the body: neither headers nor body, which can hold secrets.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpClientResponse")
            .field("status", &self.status)
            .field("body_bytes", &self.body.len())
            .finish_non_exhaustive()
    }
}
