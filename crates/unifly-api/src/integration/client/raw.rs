use reqwest::Method;
use serde_json::Value;

use super::IntegrationClient;
use crate::Error;

impl IntegrationClient {
    /// Raw requests retain the Integration client's API-key authentication and
    /// cloud connector prefix. Appending keeps user input on this controller.
    pub(crate) async fn raw_request(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, Error> {
        let url = crate::transport::url_below(self.base_url.as_str(), path)?;
        let deleting = method == Method::DELETE;
        let mut request = self.http.request(method, url);
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = self.send(request).await?;
        if deleting {
            self.handle_empty(response).await?;
            return Ok(Value::Null);
        }
        let body = self.accepted_body(response).await?;
        if body.trim().is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&body).map_err(|error| Error::undecodable(&error, body.as_bytes()))
    }
}
