//! `ControllerConfig::read_only`, and what `write_sent` reports.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use reqwest::Method;
use secrecy::SecretString;
use serde_json::json;
use wiremock::matchers::any;
use wiremock::{Mock, MockServer, ResponseTemplate};

use unifly_api::{
    ApplyPortsRequest, AuthCredentials, Command, Controller, ControllerConfig, CoreError, EntityId,
    Error, MacAddress, ProtectClient,
};

fn config(server: &MockServer, read_only: bool) -> ControllerConfig {
    ControllerConfig {
        url: server.uri().parse().unwrap(),
        auth: AuthCredentials::ApiKey(SecretString::from("fixture-key")),
        timeout: Duration::from_millis(200),
        no_session_cache: true,
        read_only,
        ..ControllerConfig::default()
    }
}

#[tokio::test]
async fn a_read_only_controller_refuses_every_write_and_sends_nothing() {
    let server = MockServer::start().await;
    let controller = Controller::new(config(&server, true));
    let id = EntityId::from("550e8400-e29b-41d4-a716-446655440000".to_owned());
    let mac = MacAddress::new("aa:bb:cc:dd:ee:ff");
    let body = json!({});
    let ports: ApplyPortsRequest = serde_json::from_value(json!({"ports": []})).unwrap();

    let answers = [
        controller
            .execute(Command::RebootController)
            .await
            .map(|_| ()),
        controller.raw_post("api/x", &body).await.map(|_| ()),
        controller.raw_put("api/x", &body).await.map(|_| ()),
        controller
            .raw_patch("integration/x", &body)
            .await
            .map(|_| ()),
        controller.raw_delete("api/x").await,
        controller
            .update_vpn_setting("teleport", &body)
            .await
            .map(|_| ()),
        controller.update_site_setting("dpi", &body).await,
        controller.end_guest(&id).await.map(|_| ()),
        controller.end_guests("x").await.map(|_| ()),
        controller.issue_guest_password(&id).await.map(|_| ()),
        controller.revoke_guest_password(&id).await,
        controller
            .apply_device_ports(&mac, &ports)
            .await
            .map(|_| ()),
    ];
    for (index, answer) in answers.into_iter().enumerate() {
        assert!(
            matches!(answer, Err(CoreError::ReadOnly)),
            "{index}: {answer:?}"
        );
    }
    // A read gets past the guard and fails only for want of a connection.
    assert!(!matches!(
        controller.raw_get("api/x").await,
        Err(CoreError::ReadOnly)
    ));

    let protect = ProtectClient::from_config(&config(&server, true)).unwrap();
    assert!(matches!(
        protect.request(Method::POST, "v1/x", None).await,
        Err(Error::ReadOnly)
    ));
    assert!(matches!(
        protect.set_armed(true).await,
        Err(Error::ReadOnly)
    ));
    assert!(!protect.write_sent());
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_write_that_timed_out_counts_as_sent_and_a_refused_connection_does_not() {
    let server = MockServer::start().await;
    Mock::given(any())
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(5)))
        .mount(&server)
        .await;
    let protect = ProtectClient::from_config(&config(&server, false)).unwrap();
    assert!(protect.info().await.is_err());
    assert!(!protect.write_sent(), "a read is not a write");
    assert!(protect.set_armed(true).await.is_err());
    assert!(protect.write_sent());

    let mut nowhere = config(&server, false);
    nowhere.url = "http://127.0.0.1:1".parse().unwrap();
    let protect = ProtectClient::from_config(&nowhere).unwrap();
    assert!(protect.set_armed(true).await.is_err());
    assert!(!protect.write_sent());
}
