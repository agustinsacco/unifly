// Shared transport configuration for building reqwest::Client instances.
//
// Both Session and Integration clients share TLS, timeout, and cookie
// settings through this module, avoiding duplicated builder logic.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use reqwest::cookie::Jar;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::redirect;
use secrecy::ExposeSecret;

/// TLS verification mode (api-level mirror of core's TlsVerification).
#[derive(Debug, Clone)]
pub enum TlsMode {
    /// Use the system certificate store.
    System,
    /// Use a custom CA certificate from the given PEM file.
    CustomCa(PathBuf),
    /// Accept any certificate (for self-signed controllers).
    DangerAcceptInvalid,
}

/// Shared transport configuration for building HTTP clients.
#[derive(Debug, Clone)]
pub struct TransportConfig {
    pub tls: TlsMode,
    pub timeout: Duration,
    pub cookie_jar: Option<Arc<Jar>>,
}

/// Install `ring` as the process-wide rustls crypto provider.
///
/// reqwest is built with `rustls-no-provider`, so a single provider (ring,
/// enabled on our direct `rustls` dependency) is linked instead of both
/// ring and aws-lc-rs. Installing is idempotent; a second call is a no-op.
pub fn ensure_crypto_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

impl Default for TransportConfig {
    fn default() -> Self {
        Self {
            tls: TlsMode::DangerAcceptInvalid,
            timeout: Duration::from_secs(30),
            cookie_jar: None,
        }
    }
}

/// Resolve a caller-supplied `path` below `base`, which ends with a slash.
/// Dot segments could otherwise climb out to another application or, behind
/// the cloud connector, to another console. Encoded separators are refused
/// because a proxy may decode them after this check.
pub(crate) fn url_below(base: &str, path: &str) -> Result<url::Url, crate::error::Error> {
    let refused = crate::error::Error::UnsupportedOperation("a path outside this API");
    let route = path.split(['?', '#']).next().unwrap_or_default();
    let route = route.to_ascii_lowercase();
    if route.contains('\\') || route.contains("%2f") || route.contains("%5c") {
        return Err(refused);
    }
    let root = url::Url::parse(base)?;
    let url = url::Url::parse(&format!("{base}{path}"))?;
    if url.path().starts_with(root.path()) {
        Ok(url)
    } else {
        Err(refused)
    }
}

/// Where the cloud connector serves the console `host_id`. The ID becomes one
/// path segment, so nothing in it can select another route.
pub fn connector_url(controller: &str, host_id: &str) -> Result<url::Url, crate::error::Error> {
    if matches!(host_id.trim(), "" | "." | "..") {
        return Err(crate::error::Error::UnsupportedOperation(
            "a console without a valid ID",
        ));
    }
    let mut url = url::Url::parse(controller)?;
    url.path_segments_mut()
        .map_err(|()| url::ParseError::RelativeUrlWithCannotBeABaseBase)?
        .pop_if_empty()
        .extend(["v1", "connector", "consoles", host_id]);
    Ok(url)
}

/// The header that carries an API key, marked so that it is never logged.
pub(crate) fn api_key_headers(
    key: &secrecy::SecretString,
) -> Result<HeaderMap, crate::error::Error> {
    let mut value = HeaderValue::from_str(key.expose_secret()).map_err(|error| {
        crate::error::Error::Authentication {
            message: format!("invalid API key header value: {error}"),
        }
    })?;
    value.set_sensitive(true);
    Ok(HeaderMap::from_iter([(
        HeaderName::from_static("x-api-key"),
        value,
    )]))
}

/// Follow no redirect. reqwest drops only `Authorization` and `Cookie` when a
/// redirect changes host, so an API key would travel along, and a redirect on
/// the same host can lead to another console.
fn refuse_redirects() -> redirect::Policy {
    redirect::Policy::custom(|attempt| {
        let target = attempt.url().origin().ascii_serialization();
        attempt.error(format!(
            "refused a redirect to {target}; if that is the console's address, \
             set it as the controller URL"
        ))
    })
}

/// Follow a redirect only on the same host, and never from HTTPS to HTTP, so
/// a login is not handed to another server.
fn stay_on_host() -> redirect::Policy {
    redirect::Policy::custom(|attempt| {
        let stays = attempt.previous().len() < 10
            && attempt.previous().last().is_some_and(|from| {
                let to = attempt.url();
                from.origin() == to.origin()
                    || (from.host() == to.host()
                        && from.scheme() == "http"
                        && to.scheme() == "https")
            });
        if stays {
            REDIRECTED.store(true, std::sync::atomic::Ordering::Release);
            attempt.follow()
        } else {
            attempt.stop()
        }
    })
}

/// Whether this process has followed a redirect. reqwest does not say on which
/// hop a connection failed.
static REDIRECTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether a client has sent a request that may have changed something.
///
/// A failed connect does not count: the request never left. Everything else
/// does, a timeout and a refusal included.
#[derive(Debug, Default)]
pub(crate) struct WriteMark(std::sync::atomic::AtomicBool);

impl WriteMark {
    pub(crate) fn note(&self, sent: &reqwest::Result<reqwest::Response>) {
        // After a redirect, it can be the second server that did not answer.
        let redirected = REDIRECTED.load(std::sync::atomic::Ordering::Acquire);
        if redirected || !sent.as_ref().is_err_and(reqwest::Error::is_connect) {
            self.0.store(true, std::sync::atomic::Ordering::Release);
        }
    }

    pub(crate) fn is_set(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::Acquire)
    }
}

/// How long a throttled read waits in total before it gives up. The cloud
/// connector counts requests over a rolling minute, so this outlasts a burst.
/// A `Retry-After` that does not fit is reported instead of waited for.
const THROTTLE_PATIENCE: Duration = Duration::from_secs(60);

/// Send a read through the cloud connector, which allows each console 100
/// requests a minute. A throttled read waits as long as it is told to and
/// goes again; anything else, a write above all, is sent exactly once. A GET
/// is a read; `reads` marks a POST that only carries a query.
pub(crate) async fn send_patiently(
    request: reqwest::RequestBuilder,
    reads: bool,
) -> reqwest::Result<reqwest::Response> {
    let (client, request) = request.build_split();
    let request = request?;
    let mut waited = Duration::ZERO;
    loop {
        let again = (reads || request.method() == reqwest::Method::GET)
            .then(|| request.try_clone())
            .flatten();
        let Some(attempt) = again else {
            return client.execute(request).await;
        };
        let response = client.execute(attempt).await?;
        if response.status() != reqwest::StatusCode::TOO_MANY_REQUESTS {
            return Ok(response);
        }
        let pause = retry_after_secs(response.headers()).unwrap_or(5).max(1);
        if waited.saturating_add(Duration::from_secs(pause)) > THROTTLE_PATIENCE {
            return Ok(response);
        }
        tracing::warn!("Site Manager is limiting requests to this console; waiting {pause}s");
        let pause = Duration::from_secs(pause);
        tokio::time::sleep(pause).await;
        waited += pause;
    }
}

/// The seconds in a `Retry-After` header, such as `5` or `2.345s`, rounded up.
pub(crate) fn retry_after_secs(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    let value = headers.get(reqwest::header::RETRY_AFTER)?.to_str().ok()?;
    let value = value.trim();
    let value = value.strip_suffix('s').unwrap_or(value);
    let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
    let rounds_up = fraction.chars().any(|digit| digit != '0');
    Some(whole.parse::<u64>().ok()? + u64::from(rounds_up))
}

/// How unifly names itself to controllers and the cloud API.
const USER_AGENT: &str = concat!("unifly/", env!("CARGO_PKG_VERSION"));

impl TransportConfig {
    /// Build a `reqwest::Client` from this config. It follows redirects only
    /// on the same host.
    pub fn build_client(&self) -> Result<reqwest::Client, crate::error::Error> {
        self.build(reqwest::Client::builder().redirect(stay_on_host()))
    }

    /// Build a `reqwest::Client` with additional default headers.
    ///
    /// The API clients use it for the `X-API-KEY` header, so it follows no
    /// redirect: a default header would go wherever the redirect leads.
    pub fn build_client_with_headers(
        &self,
        headers: HeaderMap,
    ) -> Result<reqwest::Client, crate::error::Error> {
        self.build(
            reqwest::Client::builder()
                .default_headers(headers)
                .redirect(refuse_redirects()),
        )
    }

    fn build(
        &self,
        builder: reqwest::ClientBuilder,
    ) -> Result<reqwest::Client, crate::error::Error> {
        ensure_crypto_provider();
        let mut builder = builder.timeout(self.timeout).user_agent(USER_AGENT);

        match &self.tls {
            TlsMode::System => {}
            TlsMode::CustomCa(path) => {
                let cert_pem = std::fs::read(path).map_err(|e| {
                    crate::error::Error::Tls(format!("failed to read CA cert: {e}"))
                })?;
                let cert = reqwest::Certificate::from_pem(&cert_pem)
                    .map_err(|e| crate::error::Error::Tls(format!("invalid CA cert: {e}")))?;
                builder = builder.add_root_certificate(cert);
            }
            TlsMode::DangerAcceptInvalid => {
                builder = builder.danger_accept_invalid_certs(true);
            }
        }

        if let Some(ref jar) = self.cookie_jar {
            builder = builder.cookie_provider(Arc::clone(jar));
        }

        builder
            .build()
            .map_err(|e| crate::error::Error::Tls(format!("failed to build HTTP client: {e}")))
    }

    /// Create a config with a fresh cookie jar (for session auth).
    pub fn with_cookie_jar(mut self) -> Self {
        self.cookie_jar = Some(Arc::new(Jar::default()));
        self
    }
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::{TransportConfig, WriteMark};

    /// The first server got the write, though the last connection failed.
    #[tokio::test]
    async fn a_write_that_was_redirected_counts_as_sent() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(307).insert_header("Location", "https://127.0.0.1:1/"),
            )
            .mount(&server)
            .await;
        let client = TransportConfig::default().build_client().expect("client");
        let sent = client.post(server.uri()).send().await;
        assert!(sent.as_ref().is_err_and(reqwest::Error::is_connect));
        let mark = WriteMark::default();
        mark.note(&sent);
        assert!(mark.is_set());
    }
}
