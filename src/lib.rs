//! An HTTP client with safe defaults for pravel, the counterpart of `@nestjs/axios`.
//!
//! A `reqwest::Client` can be provided with `use_factory` in five lines. This crate adds four things to it:
//!
//! 1. Safe defaults: a timeout, a limit for answers, and a base URL that a request cannot leave.
//! 2. Errors with a status, whose text has no password, query, header or body. An unhandled one answers 502, 504 or
//!    500, never the status of the other service.
//! 3. TLS on `ring` with the certificate authorities of the system (feature `tls`, on by default).
//! 4. Tests without a network, with [`HttpService::mock`].
//!
//! ```
//! use std::time::Duration;
//! use pravel::{ModuleOptions, Result, injectable, module};
//! use pravel_http_client::{HttpModule, HttpModuleOptions, HttpService};
//!
//! /// How billing is called.
//! pub struct Billing;
//!
//! impl ModuleOptions for Billing {
//!     type Options = HttpModuleOptions;
//!     type Imports = ();
//!
//!     /// Returns a fixed address.
//!     async fn create((): ()) -> Result<HttpModuleOptions> {
//!         Ok(HttpModuleOptions::new()
//!             .base_url("https://billing.internal/v1")
//!             .timeout(Duration::from_secs(3)))
//!     }
//! }
//!
//! /// Reads invoices.
//! #[injectable]
//! impl BillingService {
//!     fn constructor(http: HttpService<Billing>);
//!
//!     /// Returns the invoice as text.
//!     pub async fn invoice(&self, id: i64) -> Result<String> {
//!         Ok(self.http.get(&format!("/invoices/{id}")).send().await?.text())
//!     }
//! }
//!
//! /// Billing.
//! #[module(imports = [HttpModule<Billing>], providers = [BillingService])]
//! pub struct BillingModule;
//! ```
//!
//! Streams, forms, uploads and cookies go through [`HttpService::client`]. Retries and circuit breakers are not
//! part of this crate.

mod error;
mod module;
mod options;
mod request;
mod response;
mod service;
#[cfg(feature = "tls")]
mod tls;
mod url;

#[cfg(test)]
mod tests;

pub use error::{HttpClientError, HttpClientErrorKind};
pub use module::HttpModule;
pub use options::{DefaultHttpOptions, HttpModuleOptions};
pub use request::HttpRequestBuilder;
pub use response::HttpClientResponse;
pub use service::HttpService;

/// Compiles the Rust blocks of the README as doctests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
pub struct ReadmeDoctests;

/// Compiles the Rust blocks of the agent skill as doctests.
#[cfg(doctest)]
#[doc = include_str!("../skills/pravel-http-client/SKILL.md")]
pub struct SkillDoctests;
