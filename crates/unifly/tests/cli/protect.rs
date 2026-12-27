//! `unifly protect` against a mocked console.

use serde_json::{Value, json};
use wiremock::matchers::{body_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{mock_api_key_controller, mock_cmd, unifly_cmd_in, write_session_profile};

const BASE: &str = "/proxy/protect/integration/v1";
const JPEG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 9, 9];

async fn console() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("{BASE}/cameras")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"id": "c1", "name": "Front Door", "mac": "AABBCCDDEE01", "state": "CONNECTED",
             "type": "UVC G4 Doorbell Pro", "hasPackageCamera": true},
            {"id": "c2", "name": "Garage", "mac": "AABBCCDDEE02", "state": "CONNECTED"},
            {"id": "c3", "name": "garage", "mac": "AABBCCDDEE03", "state": "DISCONNECTED"},
        ])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{BASE}/cameras/c1/snapshot")))
        .respond_with(ResponseTemplate::new(200).set_body_raw(JPEG, "image/jpeg"))
        .mount(&server)
        .await;
    server
}

#[tokio::test]
async fn cameras_are_listed_without_touching_the_network_application() {
    let server = console().await;
    let output = mock_cmd(&server)
        .args(["protect", "cameras", "list", "-o", "json"])
        .output()
        .expect("unifly runs");
    assert!(output.status.success());
    let cameras: Value = serde_json::from_slice(&output.stdout).expect("json");
    assert_eq!(cameras[0]["name"], "Front Door");
    assert_eq!(server.received_requests().await.expect("requests").len(), 1);
}

#[tokio::test]
async fn a_snapshot_is_saved_by_name_or_mac_and_can_go_to_stdout() {
    let server = console().await;
    let dir = tempfile::tempdir().expect("dir");
    let file = dir.path().join("door.jpg");
    for camera in ["front door", "aabb.ccdd.ee01", " C1 "] {
        mock_cmd(&server)
            .args(["protect", "cameras", "snapshot", camera, "--out"])
            .arg(&file)
            .assert()
            .success();
        assert_eq!(std::fs::read(&file).expect("image"), JPEG);
        std::fs::remove_file(&file).expect("removed");
    }
    let piped = mock_cmd(&server)
        .args(["protect", "cameras", "snapshot", "c1", "--out", "-"])
        .output()
        .expect("unifly runs");
    assert_eq!(piped.stdout, JPEG);

    mock_cmd(&server)
        .current_dir(dir.path())
        .args(["protect", "cameras", "snapshot", "c1"])
        .assert()
        .success();
    // A directory gets the default name, as other downloads do.
    let inside = tempfile::tempdir().expect("dir");
    mock_cmd(&server)
        .args(["protect", "cameras", "snapshot", "c1", "--out"])
        .arg(inside.path())
        .assert()
        .success();
    assert_eq!(std::fs::read_dir(inside.path()).expect("dir").count(), 1);
    let named = std::fs::read_dir(dir.path())
        .expect("dir")
        .next()
        .expect("one file")
        .expect("entry")
        .file_name();
    assert!(named.to_string_lossy().starts_with("front-door-"));
}

#[tokio::test]
async fn a_name_two_cameras_share_is_refused() {
    let server = console().await;
    let output = mock_cmd(&server)
        .args(["protect", "cameras", "get", "Garage"])
        .output()
        .expect("unifly runs");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(stderr.contains("c2") && stderr.contains("c3"), "{stderr}");
}

#[tokio::test]
async fn settings_are_patched_on_the_camera_the_name_resolves_to() {
    let server = console().await;
    Mock::given(method("PATCH"))
        .and(path(format!("{BASE}/cameras/c1")))
        .and(body_json(json!({"micVolume": 40})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": "c1"})))
        .expect(1)
        .mount(&server)
        .await;
    let set = ["protect", "cameras", "set", "Front Door", "--data"];
    mock_cmd(&server)
        .args(set)
        .arg(r#"{"micVolume": 40}"#)
        .assert()
        .success();
    for bad in ["{}", "[]", "not json"] {
        mock_cmd(&server).args(set).arg(bad).assert().failure();
    }
}

#[tokio::test]
async fn a_password_profile_is_told_it_needs_a_key() {
    let server = mock_api_key_controller().await;
    let home = tempfile::tempdir().expect("home");
    write_session_profile(home.path(), "lab", &server.uri());
    let output = unifly_cmd_in(home.path())
        .env("UNIFI_USERNAME", "user")
        .env("UNIFI_PASSWORD", "password")
        .args(["-p", "lab", "protect", "info"])
        .output()
        .expect("unifly runs");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("API key"), "{stderr}");
}

/// The key must stay with the console the user chose, and the message has to
/// say what happened.
#[tokio::test]
async fn a_redirect_is_reported_and_not_followed() {
    let console = MockServer::start().await;
    let elsewhere = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("Location", format!("{}/taken", elsewhere.uri()).as_str()),
        )
        .mount(&console)
        .await;
    let output = mock_cmd(&console)
        .args(["protect", "info"])
        .output()
        .expect("unifly runs");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    // Wrapping can fall anywhere in the message, the address included.
    let unwrapped: String = stderr
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '│')
        .collect();
    assert!(
        unwrapped.contains(&format!("refusedaredirectto{}", elsewhere.uri())),
        "{stderr}"
    );
    assert!(!stderr.contains("/taken"), "{stderr}");
    let reached = elsewhere.received_requests().await.expect("requests");
    assert!(reached.is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn a_snapshot_is_private() {
    use std::os::unix::fs::PermissionsExt;

    let server = console().await;
    let dir = tempfile::tempdir().unwrap();
    mock_cmd(&server)
        .args(["protect", "cameras", "snapshot", "c1", "--out"])
        .arg(dir.path())
        .assert()
        .success();
    let file = std::fs::read_dir(dir.path())
        .unwrap()
        .next()
        .unwrap()
        .unwrap();
    let mode = file.metadata().unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[tokio::test]
async fn a_refusal_with_a_success_status_is_an_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            json!({"error": {"code": 403, "message": "alarm is managed elsewhere"}}),
        ))
        .mount(&server)
        .await;
    let output = mock_cmd(&server)
        .args(["--yes", "protect", "arm", "enable"])
        .output()
        .unwrap();
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(errors.contains("alarm is managed elsewhere"), "{errors}");
}
