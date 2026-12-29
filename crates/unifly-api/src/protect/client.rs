// Async client for the UniFi Protect Integration API (v7.4.119).
//
// Base path: /proxy/protect/integration/v1/
// Auth: X-API-KEY header, on the console or through the cloud connector.

use std::time::Duration;

use reqwest::{Method, StatusCode};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tracing::debug;
use url::Url;

use super::types::{ProtectDevice, ProtectDeviceKind, SnapshotOptions};
use crate::config::{AuthCredentials, ControllerConfig};
use crate::controller::support::build_transport;
use crate::error::{Error, body_preview};
use crate::transport::{
    WriteMark, api_key_headers, connector_url, retry_after_secs, send_patiently, url_below,
};

pub(super) const PREFIX: &str = "/proxy/protect/integration/";

/// Protect answers a refusal as `{"error": "...", "name": "NOT_FOUND"}`;
/// UniFi OS and the connector use `{"error": {"message": "..."}}` or a
/// top-level `message`.
fn refusal_text(body: &[u8]) -> Option<(String, Option<String>)> {
    let answer: Value = serde_json::from_slice(body).ok()?;
    let error = answer.get("error");
    let message = error
        .and_then(Value::as_str)
        .or_else(|| error.and_then(|error| error.get("message")?.as_str()))
        .or_else(|| answer.get("message")?.as_str())?;
    let code = answer
        .get("name")
        .or_else(|| answer.get("code"))
        .and_then(Value::as_str);
    Some((message.to_owned(), code.map(str::to_owned)))
}

/// What the console sent back, before anyone judged it.
pub(super) struct Answer {
    pub(super) status: StatusCode,
    retry_after: Option<u64>,
    pub(super) body: Vec<u8>,
}

/// Async client for UniFi Protect.
///
/// Independent of [`Controller`](crate::Controller), so cameras stay reachable
/// when the Network application is not.
pub struct ProtectClient {
    http: reqwest::Client,
    /// Always ends with [`PREFIX`].
    pub(super) base_url: Url,
    /// Set when requests go through the cloud connector.
    cloud_host_id: Option<String>,
    pub(super) timeout: Duration,
    read_only: bool,
    writes: WriteMark,
}

impl ProtectClient {
    /// Build a client for the console `config` describes. Needs an API key;
    /// the Protect API does not accept a username and password.
    pub fn from_config(config: &ControllerConfig) -> Result<Self, Error> {
        let root = config.url.as_str().trim_end_matches('/');
        let (key, base, cloud_host_id) = match &config.auth {
            AuthCredentials::ApiKey(key) | AuthCredentials::Hybrid { api_key: key, .. } => {
                (key, format!("{root}{PREFIX}"), None)
            }
            AuthCredentials::Cloud { api_key, host_id } => (
                api_key,
                format!("{}{PREFIX}", connector_url(config.url.as_str(), host_id)?),
                Some(host_id.clone()),
            ),
            AuthCredentials::Credentials { .. } => {
                return Err(Error::WrongAuthStrategy {
                    expected: "an API key".into(),
                    got: "username and password".into(),
                });
            }
        };
        Ok(Self {
            http: build_transport(config).build_client_with_headers(api_key_headers(key)?)?,
            base_url: Url::parse(&base)?,
            cloud_host_id,
            timeout: config.timeout,
            read_only: config.read_only,
            writes: WriteMark::default(),
        })
    }

    /// Protect application version and similar facts.
    pub async fn info(&self) -> Result<Value, Error> {
        self.get("v1/meta/info").await
    }

    /// The recorder: name, storage, and doorbell settings.
    pub async fn nvr(&self) -> Result<Value, Error> {
        self.get("v1/nvrs").await
    }

    pub async fn list(&self, kind: ProtectDeviceKind) -> Result<Vec<ProtectDevice>, Error> {
        self.get(&format!("v1/{}", kind.collection())).await
    }

    /// Change the fields named in `patch` and return the updated record.
    pub async fn update(
        &self,
        kind: ProtectDeviceKind,
        id: &str,
        patch: &Value,
    ) -> Result<Value, Error> {
        self.request(
            Method::PATCH,
            &format!("v1/{}/{id}", kind.collection()),
            Some(patch),
        )
        .await
    }

    /// A still image, as the JPEG bytes the camera produced.
    pub async fn snapshot(&self, id: &str, options: SnapshotOptions) -> Result<Vec<u8>, Error> {
        let mut query = Vec::new();
        if options.high_quality {
            query.push("highQuality=true");
        }
        if options.package_camera {
            query.push("channel=package");
        }
        let mut path = format!("v1/cameras/{id}/snapshot");
        if !query.is_empty() {
            path = format!("{path}?{}", query.join("&"));
        }
        let image = self.send(Method::GET, &path, None).await?;
        // A proxy page or JSON with a success status must not become a file
        // that only looks like a picture.
        if !image.starts_with(&[0xFF, 0xD8, 0xFF]) {
            return Err(Error::Deserialization {
                message: "the console did not answer with a JPEG image".into(),
                body: body_preview(&image).into(),
            });
        }
        Ok(image)
    }

    pub async fn ptz_goto(&self, id: &str, slot: i32) -> Result<(), Error> {
        self.command(&format!("v1/cameras/{id}/ptz/goto/{slot}"))
            .await
    }

    pub async fn ptz_patrol_start(&self, id: &str, slot: i32) -> Result<(), Error> {
        self.command(&format!("v1/cameras/{id}/ptz/patrol/start/{slot}"))
            .await
    }

    pub async fn ptz_patrol_stop(&self, id: &str) -> Result<(), Error> {
        self.command(&format!("v1/cameras/{id}/ptz/patrol/stop"))
            .await
    }

    pub async fn list_arm_profiles(&self) -> Result<Value, Error> {
        self.get("v1/arm-profiles").await
    }

    /// Arm or disarm with the arm profile currently selected in Protect.
    pub async fn set_armed(&self, armed: bool) -> Result<(), Error> {
        let action = if armed { "enable" } else { "disable" };
        self.command(&format!("v1/arm-profiles/{action}")).await
    }

    /// Send any request below the Protect Integration API. `null` stands for
    /// an empty answer.
    pub async fn request(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, Error> {
        let answer = self.send(method, path, body).await?;
        if answer.trim_ascii().is_empty() {
            return Ok(Value::Null);
        }
        decode(&answer)
    }

    /// Whether this client has sent a request other than a GET, so the
    /// console may have changed even when the call failed.
    pub fn write_sent(&self) -> bool {
        self.writes.is_set()
    }

    async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, Error> {
        decode(&self.send(Method::GET, path, None).await?)
    }

    async fn command(&self, path: &str) -> Result<(), Error> {
        self.send(Method::POST, path, None).await.map(drop)
    }

    async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Vec<u8>, Error> {
        let writes = method != Method::GET;
        if writes && self.read_only {
            return Err(Error::ReadOnly);
        }
        let url = url_below(self.base_url.as_str(), path.trim_start_matches('/'))?;
        let answer = self.answer(method, url, body, self.timeout).await?;
        let body = self.accepted(answer)?;
        // UniFi OS can wrap a refusal in a 200. A change must not look made
        // when it was not.
        if writes
            && let Some(error) =
                crate::integration::client::refusal(&String::from_utf8_lossy(&body))
        {
            return Err(error);
        }
        Ok(body)
    }

    pub(super) async fn answer(
        &self,
        method: Method,
        url: Url,
        body: Option<&Value>,
        timeout: Duration,
    ) -> Result<Answer, Error> {
        debug!("{method} {url}");
        let writes = method != Method::GET;
        let mut request = self.http.request(method, url).timeout(timeout);
        if let Some(body) = body {
            request = request.json(body);
        }
        let transport = |error| Error::from_transport(error, Some(timeout));
        let sent = if self.cloud_host_id.is_some() {
            Box::pin(send_patiently(request, false)).await
        } else {
            request.send().await
        };
        if writes {
            self.writes.note(&sent);
        }
        let response = sent.map_err(transport)?;
        let status = response.status();
        let retry_after = retry_after_secs(response.headers());
        let body = response.bytes().await.map_err(transport)?.into();
        Ok(Answer {
            status,
            retry_after,
            body,
        })
    }

    /// The body of a success; anything else is an error.
    pub(super) fn accepted(&self, answer: Answer) -> Result<Vec<u8>, Error> {
        if answer.status.is_success() {
            Ok(answer.body)
        } else {
            Err(self.refused(answer.status, answer.retry_after, &answer.body))
        }
    }

    fn refused(&self, status: StatusCode, retry_after: Option<u64>, body: &[u8]) -> Error {
        match (status, &self.cloud_host_id) {
            (StatusCode::UNAUTHORIZED, _) => return Error::InvalidApiKey,
            (StatusCode::TOO_MANY_REQUESTS, _) => {
                return Error::RateLimited {
                    retry_after_secs: retry_after.unwrap_or(5),
                };
            }
            (StatusCode::FORBIDDEN, Some(host_id)) => {
                return Error::ConsoleAccessDenied {
                    host_id: host_id.clone(),
                };
            }
            (StatusCode::REQUEST_TIMEOUT, Some(host_id)) => {
                return Error::ConsoleOffline {
                    host_id: host_id.clone(),
                };
            }
            _ => {}
        }
        let (message, code) = refusal_text(body).unwrap_or_else(|| {
            let message = if body.is_empty() {
                status.to_string()
            } else {
                body_preview(body)
            };
            (message, None)
        });
        Error::Integration {
            status: status.as_u16(),
            message,
            code,
        }
    }
}

pub(super) fn decode<T: DeserializeOwned>(body: &[u8]) -> Result<T, Error> {
    serde_json::from_slice(body).map_err(|error| Error::undecodable(&error, body))
}
