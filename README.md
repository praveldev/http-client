![Pravel HTTP Client: calls to other services, with safe defaults](assets/banner.png)

# Pravel HTTP Client

[![CI](https://github.com/praveldev/http-client/actions/workflows/ci.yml/badge.svg)](https://github.com/praveldev/http-client/actions/workflows/ci.yml)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![Rust 1.100+](https://img.shields.io/badge/rust-1.100%2B-orange.svg)](Cargo.toml)

> **Status: in development and not ready for production.** `pravel-http-client` is an extension of [Pravel](https://github.com/praveldev/pravel), a Rust framework with the structure of NestJS. It is not on crates.io, and its API may change before 1.0.

`pravel-http-client` is the counterpart of `@nestjs/axios`, on `reqwest`. It adds a timeout, a limit for answers, a base URL that a request cannot leave, errors without secrets and tests without a network. Every Rust block on this page is a doctest.

```toml
pravel-http-client = { git = "https://github.com/praveldev/http-client" }
```

**Encode a value of a user before it goes into the URL.** A `/`, `?` or `#` in it changes which route below the base URL is called. Pass it with `query(..)`, which encodes it, or accept only the characters that you expect.

**Without a `base_url`, headers that you set on one request go along on a redirect to another host.** With a `base_url`, or with a header in the module options, a redirect to another origin (scheme, host or port) is never followed. `Authorization` is never sent to another host. Put a secret in the options or in `bearer_auth`.

## A call

NestJS:

```ts
@Module({ imports: [HttpModule.register({ baseURL: 'https://billing.internal/v1', timeout: 3000 })] })
export class BillingModule {}

@Injectable()
export class BillingService {
  constructor(private http: HttpService) {}
  async invoice(id: number) {
    return (await firstValueFrom(this.http.get(`/invoices/${id}`))).data;
  }
}
```

pravel:

```rust
use std::{sync::Arc, time::Duration};

use bytes::Bytes;
use pravel::prelude::*;
use pravel_http_client::{HttpModule, HttpModuleOptions, HttpService};
use pravel_testing::Test;

/// Names the service that is called.
pub struct Billing;

impl ModuleOptions for Billing {
    type Options = HttpModuleOptions;
    type Imports = ();

    /// Where it is and how long a call may take.
    async fn create((): ()) -> Result<HttpModuleOptions> {
        Ok(HttpModuleOptions::new()
            .base_url("https://billing.internal/v1")
            .timeout(Duration::from_secs(3)))
    }
}

/// Reads invoices.
#[injectable]
impl BillingService {
    fn constructor(http: HttpService<Billing>);

    /// Returns the invoice as text. `id` is a number, so it cannot change the path.
    pub async fn invoice(id: i64) -> Result<String> {
        Ok(self.http.get(&format!("/invoices/{id}")).send().await?.text())
    }
}

/// The billing.
#[module(imports = [HttpModule<Billing>], providers = [BillingService], exports = [BillingService])]
pub struct AppModule;

/// Replaces the service with a fake: nothing is sent. The test adds `bytes` and `http` to build the answer.
#[pravel::main]
async fn main() -> Result<(), AppError> {
    let fake = HttpService::<Billing>::mock(
        HttpModuleOptions::new().base_url("https://billing.internal/v1"),
        |request| http::Response::new(Bytes::from(request.uri().path().to_owned())),
    )
    .expect("the options are right");
    let module = Test::create_testing_module::<AppModule>()
        .override_provider::<HttpService<Billing>>()
        .use_value(Arc::new(fake))
        .compile()
        .await?;
    let answer = module.get::<BillingService>()?.invoice(7).await.expect("the fake answers");
    assert_eq!(answer, "/v1/invoices/7");
    Ok(())
}
```

Without macros or modules, create the service yourself and give it to whoever needs it:

```rust
use pravel_http_client::{HttpModuleOptions, HttpService};

/// Builds a client and a request, and sends nothing.
fn main() {
    let http: HttpService = HttpService::new(HttpModuleOptions::new().base_url("http://localhost:9000"))
        .expect("the options are right");
    let _request = http.get("/search").query(&[("q", "cats & dogs")]);
}
```

## Options and errors

| NestJS (Axios) | pravel |
|---|---|
| `baseURL` | `base_url(..)` |
| `timeout` | `timeout(..)`, 10 seconds by default, also on one request |
| `headers` | `header(..)` of the options and of a request |
| `maxContentLength` | `max_response_bytes(..)`, 10 MiB by default |
| `params`, `data` | `query(..)`, `json(..)`, `body(..)` |
| `axiosRef` | `client()`, the `reqwest::Client` |

One marker for each service that is called: `HttpModule<Billing>` and `HttpModule<Mail>` have a pool each. `send` reads the whole answer and fails for a status other than 2xx. The error has a `kind()` (`InvalidRequest`, `Connect`, `Timeout`, `Status`, `TooLarge`, `Decode`, `Transport`), and `response()` for a bad status.

## Differences from NestJS

- A future, not an `Observable`: `.send().await`.
- An unhandled error answers 504 for a timeout, 500 for a wrong request and 502 otherwise. A 401 or a 404 of the other service is never passed on as your own.
- No error shows a password, a query, a header or a body.
- With a base URL, a request cannot leave it: a whole URL, `//host` or a `..` segment is refused.
- Redirects are followed, 10 at most (to the same origin only, with a `base_url` or a header in the options), and `Referer` is not sent. The proxy variables of the environment are used.
- The feature `tls`, on by default, uses the certificate authorities of the system.

## Not supported yet

Interceptors of Axios, retries and circuit breakers, `validateStatus` of your own, and, outside `client()`, streams, forms, uploads and cookies.

## For AI assistants

[skills/pravel-http-client](skills/pravel-http-client/SKILL.md) is an agent skill: one file with what an assistant needs to use this crate. Copy the folder to `.claude/skills/` of your project, or to the place where your tool looks for skills. Its Rust blocks run as tests. [AGENTS.md](AGENTS.md) is for assistants that work on this repository.

## Contributing

Issues and pull requests are welcome: see [CONTRIBUTING.md](CONTRIBUTING.md) and the [code of conduct](CODE_OF_CONDUCT.md). Report a vulnerability in private, as [SECURITY.md](SECURITY.md) describes. What changed is in the [changelog](CHANGELOG.md).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in `pravel-http-client` by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
