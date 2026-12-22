//! TLS on `ring` with the certificate authorities of the system.

use std::sync::Arc;

use rustls::{ClientConfig, RootCertStore};

use crate::HttpClientError;

/// Reads the certificate authorities that the system has. Logs a warning when there is none, as in an empty
/// container image: every `https` call then fails with the kind `Connect`.
pub(crate) fn system_roots() -> RootCertStore {
    let mut roots = RootCertStore::empty();
    let found = rustls_native_certs::load_native_certs();
    for error in &found.errors {
        tracing::debug!("a certificate authority of the system was skipped: {error}");
    }
    let (_added, _ignored) = roots.add_parsable_certificates(found.certs);
    if roots.is_empty() {
        tracing::warn!(
            "no certificate authority was found on this system, so every `https` call fails: install the package `ca-certificates`"
        );
    }
    roots
}

/// Builds the TLS setup of the client: `ring` as the crypto provider, and `roots` as the trusted authorities. The
/// `rustls` feature of `reqwest` would bring `aws-lc-rs`, a second crypto library that needs a C compiler, and
/// `rustls-no-provider` alone needs a provider installed by the process, which may be none.
///
/// Fails when the protocol versions of the provider are unusable.
pub(crate) fn client_config(roots: RootCertStore) -> Result<ClientConfig, HttpClientError> {
    // Newer rustls marks this as deprecated only because the `ring` provider has no post-quantum key exchange.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|_| {
            HttpClientError::setup("the TLS setup is invalid: no protocol version is usable")
        })?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(config)
}
