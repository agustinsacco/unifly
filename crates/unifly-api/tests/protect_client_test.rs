#![allow(clippy::unwrap_used)]

use reqwest::Method;
use secrecy::SecretString;
use serde_json::json;
use wiremock::matchers::{body_json, header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use unifly_api::{
    AuthCredentials, ControllerConfig, Error, ProtectClient, ProtectDeviceKind, SnapshotOptions,
    Timestamp, VideoTrack,
};

const LOCAL: &str = "/proxy/protect/integration";
const CLOUD: &str = "/v1/connector/consoles/lab:1/proxy/protect/integration";
const JPEG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3];

fn key() -> SecretString {
    SecretString::from("fixture-key")
}

fn client(server: &MockServer, auth: AuthCredentials) -> ProtectClient {
    ProtectClient::from_config(&ControllerConfig {
        url: server.uri().parse().unwrap(),
        auth,
        ..ControllerConfig::default()
    })
    .unwrap()
}

fn cloud(server: &MockServer) -> ProtectClient {
    client(
        server,
        AuthCredentials::Cloud {
            api_key: key(),
            host_id: "lab:1".into(),
        },
    )
}

#[tokio::test]
async fn the_same_calls_reach_a_console_directly_and_through_the_connector() {
    let server = MockServer::start().await;
    for base in [LOCAL, CLOUD] {
        Mock::given(method("GET"))
            .and(path(format!("{base}/v1/cameras")))
            .and(header("X-API-KEY", "fixture-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
                "id": "c1", "name": "Door", "state": "CONNECTED", "type": "UVC G4",
                "mac": "AABBCCDDEEFF", "hasPackageCamera": true, "futureField": 7
            }])))
            .expect(1)
            .mount(&server)
            .await;
    }
    for client in [
        client(&server, AuthCredentials::ApiKey(key())),
        cloud(&server),
    ] {
        let cameras = client.list(ProtectDeviceKind::Camera).await.unwrap();
        assert_eq!(cameras[0].display_name(), "Door");
        assert!(cameras[0].has_package_camera());
        // Fields this version does not know still reach JSON output.
        let printed = serde_json::to_value(&cameras[0]).unwrap();
        assert_eq!(printed["futureField"], 7);
        assert_eq!(printed["type"], "UVC G4");
    }
}

#[tokio::test]
async fn a_snapshot_returns_the_image_and_sends_only_the_options_asked_for() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("{CLOUD}/v1/cameras/c1/snapshot")))
        .and(query_param("highQuality", "true"))
        .and(query_param("channel", "package"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(JPEG, "image/jpeg"))
        .expect(1)
        .mount(&server)
        .await;
    let options = SnapshotOptions {
        high_quality: true,
        package_camera: true,
    };
    assert_eq!(cloud(&server).snapshot("c1", options).await.unwrap(), JPEG);
}

#[tokio::test]
async fn a_success_that_is_not_a_picture_is_an_error() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_string("<html>sign in</html>"))
        .mount(&server)
        .await;
    let error = cloud(&server)
        .snapshot("c1", SnapshotOptions::default())
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Deserialization { .. }), "{error}");
}

#[tokio::test]
async fn refusals_keep_what_the_console_said() {
    let server = MockServer::start().await;
    Mock::given(path(format!("{CLOUD}/v1/nvrs")))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({
            "error": "Entity 'nvr' not found", "name": "NOT_FOUND"
        })))
        .mount(&server)
        .await;
    let error = cloud(&server).nvr().await.unwrap_err();
    assert!(error.is_not_found());
    assert_eq!(error.api_error_code(), Some("NOT_FOUND"));
    assert!(error.to_string().contains("Entity 'nvr' not found"));

    for (status, expected) in [
        (401, "Invalid API key"),
        (403, "Not authorized"),
        (408, "offline"),
    ] {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(status))
            .mount(&server)
            .await;
        let error = cloud(&server).info().await.unwrap_err().to_string();
        assert!(error.contains(expected), "{status}: {error}");
    }

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "77"))
        .mount(&server)
        .await;
    let error = cloud(&server).info().await.unwrap_err();
    assert!(matches!(
        error,
        Error::RateLimited {
            retry_after_secs: 77
        }
    ));
}

#[tokio::test]
async fn an_update_sends_only_the_patch() {
    let server = MockServer::start().await;
    Mock::given(method("PATCH"))
        .and(path(format!("{LOCAL}/v1/lights/l1")))
        .and(body_json(json!({"name": "Porch"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": "l1"})))
        .expect(1)
        .mount(&server)
        .await;
    client(&server, AuthCredentials::ApiKey(key()))
        .update(ProtectDeviceKind::Light, "l1", &json!({"name": "Porch"}))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_raw_path_cannot_climb_out_to_another_application() {
    let server = MockServer::start().await;
    for escape in [
        "../../network/api/self",
        "v1/../../../network/integration/v1/sites",
        "v1/..%2f..%2f..%2fnetwork/api/self",
        "%2e%2e/%2e%2e/network/api/self",
    ] {
        let error = cloud(&server)
            .request(Method::GET, escape, None)
            .await
            .unwrap_err();
        assert!(matches!(error, Error::UnsupportedOperation(_)), "{escape}");
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[test]
fn a_password_alone_is_refused_before_any_request() {
    let config = ControllerConfig::default();
    assert!(matches!(
        ProtectClient::from_config(&config),
        Err(Error::WrongAuthStrategy { .. })
    ));
}

#[tokio::test]
async fn a_throttled_read_waits_and_goes_again_but_a_write_does_not() {
    let server = MockServer::start().await;
    for verb in ["GET", "PATCH"] {
        Mock::given(method(verb))
            .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "1"))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method(verb))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": "x"})))
            .mount(&server)
            .await;
    }
    let client = cloud(&server);
    assert_eq!(client.info().await.unwrap()["id"], "x");
    let error = client
        .update(ProtectDeviceKind::Camera, "x", &json!({"name": "y"}))
        .await
        .unwrap_err();
    assert!(matches!(error, Error::RateLimited { .. }), "{error}");
    let sent = server.received_requests().await.unwrap();
    assert_eq!(sent.iter().filter(|r| r.method == "GET").count(), 2);
    assert_eq!(sent.iter().filter(|r| r.method == "PATCH").count(), 1);
}

/// Recordings come from another API of the same console, also through the
/// connector, and one that is too large must be told from a missing one.
#[tokio::test]
async fn recorded_video_is_found_missing_or_too_large() {
    let server = MockServer::start().await;
    let app = CLOUD.replace("/integration", "/api");
    for (channel, answer) in [
        (
            "0",
            ResponseTemplate::new(200).set_body_bytes(b"\0\0\0\x08ftyp"),
        ),
        (
            "2",
            ResponseTemplate::new(502).set_body_string("Bad Gateway"),
        ),
        ("3", ResponseTemplate::new(408)),
    ] {
        Mock::given(method("GET"))
            .and(path(format!("{app}/video/export")))
            .and(query_param("camera", "c1&x=y"))
            .and(query_param("start", "1000"))
            .and(query_param("end", "2000"))
            .and(query_param("channel", channel))
            .respond_with(answer)
            .mount(&server)
            .await;
    }
    Mock::given(method("GET"))
        .and(path(format!("{CLOUD}/v1/meta/info")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;
    let client = cloud(&server);
    let [start, end] = [1, 2].map(|at| Timestamp::from_second(at).unwrap());
    let get = |track| client.recorded_video("c1&x=y", start, end, track);
    assert!(get(VideoTrack::High).await.unwrap().is_some());
    assert!(get(VideoTrack::Low).await.unwrap().is_none());
    assert!(matches!(
        get(VideoTrack::Package).await,
        Err(Error::ConsoleOffline { .. })
    ));
}
