//! The module that provides the service.

use std::sync::Arc;

use pravel::{Export, Module, ModuleOptions, OptionsModule, ProviderCell, Result};

use crate::{DefaultHttpOptions, HttpModuleOptions, HttpService};

/// Provides and exports [`HttpService<O>`] (`HttpModule.register`). One marker `O` for each service that is called:
/// `HttpModule<Billing>` and `HttpModule<Mail>` are two services with a pool each. A plain `HttpModule` has the
/// options of [`HttpModuleOptions::new`].
///
/// `O` implements [`ModuleOptions`] with `Options = HttpModuleOptions`, which is where the base URL and the timeout
/// are chosen. A bad base URL stops the start of the application.
///
/// A service is only given to a module that imports the module of its marker (HC-X1):
///
/// ```compile_fail
/// use pravel::{ModuleOptions, Result, injectable, module};
/// use pravel_http_client::{HttpModuleOptions, HttpService};
///
/// struct Billing;
/// impl ModuleOptions for Billing {
///     type Options = HttpModuleOptions;
///     type Imports = ();
///     async fn create((): ()) -> Result<HttpModuleOptions> { Ok(HttpModuleOptions::new()) }
/// }
///
/// #[injectable]
/// impl BillingService {
///     fn constructor(http: HttpService<Billing>);
/// }
///
/// #[module(providers = [BillingService])]
/// struct BillingModule;
/// ```
///
/// A marker whose options are of another type cannot be imported (HC-X2):
///
/// ```compile_fail
/// use pravel::{ModuleOptions, Result, module};
/// use pravel_http_client::HttpModule;
///
/// struct Other;
/// impl ModuleOptions for Other {
///     type Options = u32;
///     type Imports = ();
///     async fn create((): ()) -> Result<u32> { Ok(1) }
/// }
///
/// #[module(imports = [HttpModule<Other>])]
/// struct BillingModule;
/// ```
pub struct HttpModule<O: ModuleOptions<Options = HttpModuleOptions> = DefaultHttpOptions> {
    service: Arc<HttpService<O>>,
}

impl<O: ModuleOptions<Options = HttpModuleOptions>> Module for HttpModule<O> {
    type Imports = (Arc<OptionsModule<O>>,);

    /// Creates the service from the options. Fails when the base URL or the TLS setup is invalid. In a test, an
    /// override of `HttpService<O>` runs instead.
    async fn create((options,): Self::Imports) -> Result<Self> {
        let options: Arc<HttpModuleOptions> = options.get();
        let service = ProviderCell::<HttpService<O>>::new()
            .get_or_init(async { Ok(Arc::new(HttpService::new((*options).clone())?)) })
            .await?;
        Ok(Self { service })
    }
}

impl<O: ModuleOptions<Options = HttpModuleOptions>> Export<HttpService<O>> for HttpModule<O> {
    /// Returns the service, the same one for every importer.
    fn export(&self) -> Arc<HttpService<O>> {
        self.service.clone()
    }
}
