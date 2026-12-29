//! `unifly protect` against a mocked console.

use serde_json::{Value, json};
use wiremock::matchers::{body_json, method, path, query_param};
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

// ── Recorded video ───────────────────────────────────────────────────

const EXPORT: &str = "/proxy/protect/api/video/export";
const MP4: &[u8] = b"\0\0\0\x08ftyp";

fn clip(server: &MockServer, args: &[&str]) -> assert_cmd::Command {
    let mut command = mock_cmd(server);
    command
        .args(["protect", "cameras", "clip", "c1"])
        .args(args);
    command
}

#[tokio::test]
async fn a_clip_covers_the_time_asked_for() {
    let server = console().await;
    Mock::given(method("GET"))
        .and(path(EXPORT))
        .and(query_param("camera", "c1"))
        .and(query_param("start", "1767225600000"))
        .and(query_param("end", "1767225610000"))
        .and(query_param("channel", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(MP4, "video/mp4"))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().expect("dir");
    let args = [
        "--start",
        "2026-01-01T00:00:00Z",
        "--duration",
        "10s",
        "--quality",
        "low",
    ];
    let saved = clip(&server, &args)
        .args(["-o", "json", "--out"])
        .arg(dir.path())
        .output()
        .expect("unifly runs");
    let answer: Value = serde_json::from_slice(&saved.stdout).expect("json");
    assert_eq!(answer["start"], "2026-01-01T00:00:00Z");
    assert_eq!(answer["bytes"], MP4.len());
    let file = dir.path().join("front-door-20260101T000000Z.mp4");
    assert_eq!(std::fs::read(&file).expect("video"), MP4);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = file.metadata().expect("file").permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    // A name unifly chose never replaces a file, and nothing else is left.
    clip(&server, &args)
        .arg("--out")
        .arg(dir.path())
        .assert()
        .failure();
    assert_eq!(std::fs::read_dir(dir.path()).expect("dir").count(), 1);
    // One the user chose does.
    std::fs::write(&file, "old").expect("written");
    clip(&server, &args)
        .arg("--out")
        .arg(&file)
        .assert()
        .success();
    assert_eq!(std::fs::read(&file).expect("video"), MP4);

    let piped = clip(&server, &args)
        .args(["--out", "-"])
        .output()
        .expect("unifly runs");
    assert_eq!(piped.stdout, MP4);
}

#[tokio::test]
async fn the_last_event_gives_the_time() {
    let server = console().await;
    Mock::given(method("GET"))
        .and(path("/proxy/protect/api/events"))
        .and(query_param("cameras", "c1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"type": "motion", "camera": "c1", "start": 1_767_225_700_000_i64, "end": null},
            {"type": "motion", "camera": "c2", "start": 1, "end": 2},
            {"type": "ring", "camera": "c1", "start": 1_767_225_600_000_i64,
             "end": 1_767_225_600_000_i64},
        ])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(EXPORT))
        .and(query_param("start", "1767225600000"))
        .and(query_param("end", "1767225610000"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(MP4, "video/mp4"))
        .expect(1)
        .mount(&server)
        .await;
    clip(&server, &["--last-event", "--out", "-"])
        .assert()
        .success();
}

/// Protect fails in two ways when it has no recording. The same failure from a
/// console that is in trouble must not read as "nothing was recorded".
#[tokio::test]
async fn a_time_without_a_recording_is_not_found() {
    for (failure, when_healthy) in [
        (ResponseTemplate::new(500), 4),
        (ResponseTemplate::new(502).set_body_string("Bad Gateway"), 4),
        (
            ResponseTemplate::new(502).set_body_string("export failed"),
            1,
        ),
    ] {
        for (healthy, code) in [(true, when_healthy), (false, 1)] {
            let server = console().await;
            Mock::given(method("GET"))
                .and(path(EXPORT))
                .respond_with(failure.clone())
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path(format!("{BASE}/meta/info")))
                .respond_with(
                    ResponseTemplate::new(if healthy { 200 } else { 502 }).set_body_json(json!({})),
                )
                .mount(&server)
                .await;
            let dir = tempfile::tempdir().expect("dir");
            clip(&server, &["--duration", "5s"])
                .current_dir(dir.path())
                .assert()
                .code(code);
            assert_eq!(std::fs::read_dir(dir.path()).expect("dir").count(), 0);
        }
    }
}

#[tokio::test]
async fn a_success_that_is_not_a_video_is_an_error() {
    let server = console().await;
    Mock::given(method("GET"))
        .and(path(EXPORT))
        .respond_with(ResponseTemplate::new(200).set_body_string("<html>sign in</html>"))
        .mount(&server)
        .await;
    let output = clip(&server, &["--duration", "5s", "--out", "-"])
        .output()
        .expect("unifly runs");
    assert!(!output.status.success() && output.stdout.is_empty());
}

#[tokio::test]
async fn an_unclear_time_costs_no_request() {
    let server = console().await;
    for args in [
        &[][..],
        &["--start", "soon", "--duration", "5s"],
        &["--start", "09:20"],
        &["--last-event", "--duration", "5s"],
    ] {
        clip(&server, args).assert().code(2);
    }
    assert!(
        server
            .received_requests()
            .await
            .expect("requests")
            .is_empty()
    );
}

/// The connector answers 408 both when the console is offline and when the
/// video is too large.
#[tokio::test]
async fn a_scene_too_large_to_deliver_is_not_called_offline() {
    let server = console().await;
    Mock::given(method("GET"))
        .and(path(EXPORT))
        .respond_with(ResponseTemplate::new(408))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{BASE}/meta/info")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;
    let output = clip(&server, &["--duration", "5s", "--out", "-"])
        .output()
        .expect("unifly runs");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("--quality low"), "{stderr}");
}
