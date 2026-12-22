---
name: pravel-http-client
description: "Outgoing HTTP calls for pravel (Rust), the counterpart of @nestjs/axios. Use for HttpModule, HttpService, calling an external API or microservice over REST, baseURL, timeouts, bearer headers, or mocking HTTP in tests."
---

# pravel-http-client

## Install

```toml
pravel-http-client = { git = "https://github.com/praveldev/http-client" }
```

Or `pravel add pravel-http-client`. To mock in tests, add `pravel-testing`, `bytes = "1"` and `http = "1"`.

| Feature | Default | Adds |
|---|---|---|
| `tls` | yes | `https://` with the certificate authorities of the system. Without it only `http://` |

## Minimal example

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
    /// Takes the client of the billing service.
    fn constructor(http: HttpService<Billing>);

    /// Returns the invoice as text. `id` is a number, so it cannot change the path.
    pub async fn invoice(id: i64) -> Result<String> {
        Ok(self.http.get(&format!("/invoices/{id}")).send().await?.text())
    }
}

/// The billing.
#[module(imports = [HttpModule<Billing>], providers = [BillingService], exports = [BillingService])]
pub struct AppModule;

/// Replaces the service with a fake: nothing is sent.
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

## Common tasks

| Task | Code |
|---|---|
| Methods | `get`, `post`, `put`, `patch`, `delete`, `head`, `request(method, url)` |
| Query | `.query(&[("q", value)])` |
| JSON body | `.json(&dto)`; raw bytes `.body(bytes)` |
| Token, header | `.bearer_auth(&token)`, `.header(name, value)` |
| Timeout of one call | `.timeout(Duration::from_secs(1))` |
| Send | `let response = request.send().await?;` |
| Read | `response.json::<T>()?`, `text()`, `bytes()`, `status()`, `headers()` |
| Options | `base_url`, `timeout` (10 s), `header(name, value)`, `max_response_bytes` (10 MiB) |
| Streams, forms, uploads | `client()` gives `Option<&reqwest::Client>` (`None` on a mock) |

Handle a status of the other service:

```text
match self.http.get("/invoices/7").send().await {
    Ok(response) => Ok(Some(response.json::<Invoice>()?)),
    Err(error) if error.response().is_some_and(|r| r.status() == StatusCode::NOT_FOUND) => Ok(None),
    Err(error) => Err(error.into()),
}
```

Without modules:

```rust
use pravel_http_client::{HttpModuleOptions, HttpService};

/// Builds a client and a request, and sends nothing.
fn main() {
    let http: HttpService = HttpService::new(HttpModuleOptions::new().base_url("http://localhost:9000"))
        .expect("the options are right");
    let _request = http.get("/search").query(&[("q", "cats & dogs")]);
}
```

## Rules that are easy to get wrong

- Never format user text into the URL: `/`, `?` or `#` changes which route is called. Use `query(..)`, or accept only expected characters.
- Set `base_url` for a fixed service. Without it, headers set on one request follow a redirect to another host (`Authorization` never does).
- With a base URL, a whole URL, `//host`, `..` segments, backslashes, control characters and leading or trailing spaces are refused. The base URL takes no user, password, query or fragment.
- The errors and limits of this crate do not apply to `client()`; call `without_url` on its errors before logging them.
- A status other than 2xx is an error of `send`, not a response.
- One marker type for each service: `HttpModule<Billing>`, `HttpModule<Mail>`.
- An unhandled error answers 504 (timeout), 500 (invalid request) or 502 (all else); the other service's 401 or 404 is never passed on.
- Nothing is retried. At most 10 redirects. Proxy environment variables are used.

## Testing

`HttpService::mock(options, |request| http::Response)` plus `override_provider`, as in the example. Base URL, statuses, size limit and errors behave as in production; the timeout does not apply and redirects are not followed. To test a failure, answer with a status: set `*response.status_mut()`.

## Do not

| NestJS habit | Write instead |
|---|---|
| `firstValueFrom(this.http.get(..))` | `.send().await?` |
| `response.data` | `response.json::<T>()?` |
| `HttpModule.register({ baseURL })` | a marker `impl ModuleOptions` and `HttpModule<Marker>` |
| `error.response.status` | `error.response().map(\|r\| r.status())` |
| Axios interceptors | a method of your service that adds headers |

Not supported: Axios-style interceptors, retries, circuit breakers, a custom `validateStatus`.
