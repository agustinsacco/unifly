#![allow(clippy::unwrap_used)]
//! Credentials stay on the server they were meant for.

use std::time::Duration;

use reqwest::Method;
use secrecy::SecretString;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use unifly_api::transport::connector_url;
use unifly_api::{
    ControllerPlatform, IntegrationClient, SiteManagerClient, TlsMode, TransportConfig,
};

fn transport() -> TransportConfig {
    TransportConfig {
        tls: TlsMode::System,
        timeout: Duration::from_secs(5),
        cookie_jar: None,
    }
}

async fn redirecting_to(location: &str) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(wiremock::matchers::any())
        .respond_with(ResponseTemplate::new(307).insert_header("Location", location))
        .mount(&server)
        .await;
    server
}

#[tokio::test]
async fn an_api_key_follows_no_redirect() {
    let elsewhere = MockServer::start().await;
    let key = SecretString::from("fixture-key");
    // Another server, and another console on the same one.
    for location in [elsewhere.uri(), "/v1/connector/consoles/other/x".into()] {
        let server = redirecting_to(&location).await;
        let connector = connector_url(&server.uri(), "lab:1").unwrap();
        let integration = IntegrationClient::from_api_key(
            connector.as_str(),
            &key,
            &transport(),
            ControllerPlatform::Cloud,
        )
        .unwrap();
        integration.list_sites(0, 1).await.unwrap_err();
        let fleet = SiteManagerClient::from_api_key(&server.uri(), &key, &transport()).unwrap();
        fleet.list_hosts().await.unwrap_err();
        assert_eq!(server.received_requests().await.unwrap().len(), 2);
    }
    assert!(elsewhere.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_login_is_redirected_only_on_its_own_server() {
    let elsewhere = MockServer::start().await;
    let http = transport().build_client().unwrap();
    let server = redirecting_to(&elsewhere.uri()).await;
    let answer = http
        .request(Method::POST, server.uri())
        .body("password")
        .send()
        .await
        .unwrap();
    assert_eq!(answer.status(), 307);
    assert!(elsewhere.received_requests().await.unwrap().is_empty());

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/old"))
        .respond_with(ResponseTemplate::new(302).insert_header("Location", "/new"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/new"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    let answer = http.get(format!("{}/old", server.uri())).send().await;
    assert_eq!(answer.unwrap().status(), 200);
}

#[test]
fn a_console_id_is_one_path_segment() {
    let url = |id: &str| connector_url("https://api.example.com/", id).map(|url| url.to_string());
    assert_eq!(
        url("lab:1").unwrap(),
        "https://api.example.com/v1/connector/consoles/lab:1"
    );
    assert_eq!(
        url("a/../b?c#d").unwrap(),
        "https://api.example.com/v1/connector/consoles/a%2F..%2Fb%3Fc%23d"
    );
    for id in ["", " ", ".", ".."] {
        url(id).unwrap_err();
    }
}
