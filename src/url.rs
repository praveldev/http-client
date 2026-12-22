//! Where a request goes: the base URL, and what a request may add to it.

use reqwest::Url;

use crate::HttpClientError;

/// The text of a request that would leave the base URL (HC-X5).
const LEAVES_BASE: &str = "the URL leaves the base URL";

/// The text of a URL that needs TLS in a build without it.
#[cfg(not(feature = "tls"))]
const NEEDS_TLS: &str = "`https://` needs the feature `tls` of `pravel-http-client`";

/// Returns whether the URL has a scheme and a host that this crate can call: `http` or `https` (HC-3).
fn is_web(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https") && url.host_str().is_some_and(|host| !host.is_empty())
}

/// Reads the base URL of the options. Fails when it is no `http` or `https` URL with a host, or when it has a user,
/// a password, a query or a fragment (HC-X4). The text of the error never has a part of the URL.
pub(crate) fn parse_base(text: &str) -> Result<Url, HttpClientError> {
    let invalid = || {
        HttpClientError::setup(
            "the base URL is invalid: it needs `http://` or `https://` and a host",
        )
    };
    let url = Url::parse(text).map_err(|_| invalid())?;
    if !is_web(&url) {
        return Err(invalid());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(HttpClientError::setup(
            "the base URL is invalid: put the credentials in a header",
        ));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(HttpClientError::setup(
            "the base URL is invalid: it takes no query and no fragment",
        ));
    }
    #[cfg(not(feature = "tls"))]
    if url.scheme() == "https" {
        return Err(HttpClientError::setup(
            "the base URL is invalid: `https://` needs the feature `tls` of `pravel-http-client`",
        ));
    }
    Ok(url)
}

/// Returns the URL of a request for `text`: `text` appended to the path of `base`, or `text` itself when there is no
/// base. The error is the reason why the request is refused.
pub(crate) fn resolve(base: Option<&Url>, text: &str) -> Result<Url, &'static str> {
    let mut url = match base {
        Some(base) => join(base, text)?,
        None => whole(text)?,
    };
    url.set_fragment(None);
    Ok(url)
}

/// Reads a URL of a service without a base URL.
fn whole(text: &str) -> Result<Url, &'static str> {
    let url = Url::parse(text).map_err(|_| "the URL is not a whole `http://` or `https://` URL")?;
    if !is_web(&url) {
        return Err("only `http://` and `https://` URLs with a host can be called");
    }
    #[cfg(not(feature = "tls"))]
    if url.scheme() == "https" {
        return Err(NEEDS_TLS);
    }
    Ok(url)
}

/// Appends `text` to the path of `base` (HC-2). Refuses whatever could leave it, before and after parsing: the
/// parser drops tabs and line breaks, trims spaces and reads `\` as `/`, so these are refused and not repaired.
fn join(base: &Url, text: &str) -> Result<Url, &'static str> {
    let path = text.split(['?', '#']).next().unwrap_or_default();
    let is_absolute = Url::parse(text)
        .is_ok_and(|url| url.has_host() || matches!(url.scheme(), "http" | "https"));
    if is_absolute
        || text.starts_with("//")
        || text.starts_with(' ')
        || text.ends_with(' ')
        || text.chars().any(char::is_control)
        || path.contains('\\')
        || climbs(path)
    {
        return Err(LEAVES_BASE);
    }
    let start = base.as_str().trim_end_matches('/');
    let joined = if text.is_empty() {
        base.as_str().to_owned()
    } else if text.starts_with(['?', '#']) {
        format!("{}{text}", base.as_str())
    } else {
        format!("{start}/{}", text.strip_prefix('/').unwrap_or(text))
    };
    let url = Url::parse(&joined).map_err(|_| LEAVES_BASE)?;
    let base_path = base.path().trim_end_matches('/');
    let below = url
        .path()
        .strip_prefix(base_path)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
    let same_origin =
        url.origin() == base.origin() && url.username().is_empty() && url.password().is_none();
    if below && same_origin {
        Ok(url)
    } else {
        Err(LEAVES_BASE)
    }
}

/// Returns whether a path has a segment that a server could read as `..`: written so, percent-encoded any number of
/// times, between encoded slashes or backslashes, or followed by `;` parameters.
fn climbs(path: &str) -> bool {
    let mut bytes = path.as_bytes().to_vec();
    loop {
        let decoded = percent_decode(&bytes);
        if decoded.len() == bytes.len() {
            break;
        }
        bytes = decoded;
    }
    bytes
        .split(|byte| matches!(byte, b'/' | b'\\'))
        .any(|segment| segment.split(|byte| *byte == b';').next() == Some(b"..".as_slice()))
}

/// Decodes every `%XX` once; a `%` without two hex digits stays.
fn percent_decode(bytes: &[u8]) -> Vec<u8> {
    let hex = |byte: u8| char::from(byte).to_digit(16);
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut rest = bytes;
    while let Some((&first, tail)) = rest.split_first() {
        if first == b'%'
            && let [high, low, after @ ..] = tail
            && let (Some(high), Some(low)) = (hex(*high), hex(*low))
            && let Ok(byte) = u8::try_from(high * 16 + low)
        {
            decoded.push(byte);
            rest = after;
            continue;
        }
        decoded.push(first);
        rest = tail;
    }
    decoded
}
