//! `--all-sites`, and what a cloud profile reaches through the connector.

use serde_json::{Value, json};
use wiremock::matchers::{method, path, path_regex};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{MOCK_API_KEY, MOCK_SITE_ID, unifly_cmd_in};

fn connector(host: &str, rest: &str) -> String {
    format!("/v1/connector/consoles/{host}/proxy/{rest}")
}

/// Two consoles that report the same site ID, as real ones do.
async fn fleet() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/hosts"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [
            {"id": "home", "name": "Home", "isOwner": true},
            {"id": "cottage", "name": "Cottage", "isOwner": true},
        ]})))
        .mount(&server)
        .await;
    for host in ["home", "cottage"] {
        Mock::given(method("GET"))
            .and(path(connector(host, "network/integration/v1/sites")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "offset": 0, "limit": 50, "count": 1, "totalCount": 1,
                "data": [{"id": MOCK_SITE_ID, "internalReference": "default", "name": "Default"}]
            })))
            .mount(&server)
            .await;
    }
    server
}

async fn camera(server: &MockServer, host: &str) {
    Mock::given(method("GET"))
        .and(path(connector(host, "protect/integration/v1/cameras")))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!([{"id": format!("{host}-cam"), "name": host}])),
        )
        .mount(server)
        .await;
}

fn cloud_cmd(server: &MockServer, home: &tempfile::TempDir) -> assert_cmd::Command {
    let mut cmd = unifly_cmd_in(home.path());
    cmd.args(["-c", &server.uri(), "--api-key", MOCK_API_KEY]);
    cmd
}

#[tokio::test]
async fn each_answer_names_its_console() {
    let server = fleet().await;
    camera(&server, "home").await;
    camera(&server, "cottage").await;
    let home = tempfile::tempdir().expect("home");
    let args = ["--all-sites", "protect", "cameras", "list", "-o"];
    let output = cloud_cmd(&server, &home)
        .args(args)
        .arg("json")
        .output()
        .expect("unifly runs");
    assert!(output.status.success());
    let answers: Value = serde_json::from_slice(&output.stdout).expect("one JSON document");
    for (index, host) in ["home", "cottage"].iter().enumerate() {
        assert_eq!(answers[index]["console"]["id"], *host);
        assert_eq!(answers[index]["data"][0]["id"], format!("{host}-cam"));
    }
    let plain = cloud_cmd(&server, &home)
        .args(args)
        .arg("plain")
        .output()
        .expect("unifly runs");
    assert_eq!(
        String::from_utf8_lossy(&plain.stdout),
        "home\thome-cam\ncottage\tcottage-cam\n"
    );
}

#[tokio::test]
async fn a_console_that_is_offline_does_not_hide_the_other() {
    let server = fleet().await;
    camera(&server, "home").await;
    Mock::given(method("GET"))
        .and(path(connector("cottage", "protect/integration/v1/cameras")))
        .respond_with(ResponseTemplate::new(408))
        .mount(&server)
        .await;
    let home = tempfile::tempdir().expect("home");
    let output = cloud_cmd(&server, &home)
        .args(["--all-sites", "protect", "cameras", "list", "-o", "json"])
        .output()
        .expect("unifly runs");
    assert!(!output.status.success());
    let answers: Value = serde_json::from_slice(&output.stdout).expect("json");
    assert_eq!(answers[0]["ok"], true);
    assert_eq!(answers[1]["ok"], false);
    assert!(String::from_utf8_lossy(&output.stderr).contains("1 of 2 consoles"));
}

#[tokio::test]
async fn a_write_never_fans_out() {
    let server = fleet().await;
    let home = tempfile::tempdir().expect("home");
    for args in [
        &["devices", "restart", "aa:bb:cc:dd:ee:ff"][..],
        &["protect", "cameras", "set", "x", "-d", "{\"name\":\"y\"}"],
        &["protect", "arm", "disable"],
    ] {
        cloud_cmd(&server, &home)
            .args(["--all-sites", "--yes"])
            .args(args)
            .assert()
            .failure();
    }
    assert!(
        server
            .received_requests()
            .await
            .expect("requests")
            .is_empty()
    );
}

#[tokio::test]
async fn session_commands_go_through_the_connector() {
    let server = fleet().await;
    Mock::given(method("GET"))
        .and(path(connector(
            "cottage",
            "network/api/s/default/stat/health",
        )))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "meta": {"rc": "ok"}, "data": [{"subsystem": "wan", "status": "ok"}]
        })))
        .expect(1)
        .mount(&server)
        .await;
    let home = tempfile::tempdir().expect("home");
    cloud_cmd(&server, &home)
        .args(["--host-id", "cottage", "system", "health"])
        .assert()
        .success();
}

/// A key without the private API grant still reads what it could before.
#[tokio::test]
async fn a_key_without_session_access_still_lists_networks() {
    let server = fleet().await;
    Mock::given(method("GET"))
        .and(path_regex("/proxy/network/(v2/)?api/"))
        .respond_with(ResponseTemplate::new(403))
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path_regex("/proxy/network/integration/v1/sites/.+"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "offset": 0, "limit": 200, "count": 0, "totalCount": 0, "data": []
        })))
        .mount(&server)
        .await;
    let home = tempfile::tempdir().expect("home");
    let output = cloud_cmd(&server, &home)
        .args(["--host-id", "cottage", "networks", "list"])
        .output()
        .expect("unifly runs");
    assert!(output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("private API"), "{stderr}");
    let refused = server
        .received_requests()
        .await
        .expect("requests")
        .iter()
        .filter(|request| request.url.path().contains("/api/"))
        .count();
    assert_eq!(refused, 1, "only the probe asks");
}

/// The console asked for must not quietly become the profile's own.
#[tokio::test]
async fn a_console_id_on_a_direct_profile_is_refused() {
    let server = fleet().await;
    let home = tempfile::tempdir().expect("home");
    super::write_session_profile(home.path(), "lab", &server.uri());
    let config = super::config_file(&home);
    let direct = std::fs::read_to_string(&config)
        .expect("config")
        .replace("\"session\"", "\"integration\"")
        + "\napi_key = \"local\"\n";
    std::fs::write(&config, direct).expect("config");
    let output = unifly_cmd_in(home.path())
        .args([
            "-p",
            "lab",
            "--host-id",
            "cottage",
            "-y",
            "protect",
            "arm",
            "disable",
        ])
        .output()
        .expect("unifly runs");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(stderr.contains("Site Manager key"), "{stderr}");
    assert!(
        server
            .received_requests()
            .await
            .expect("requests")
            .is_empty()
    );
}

#[tokio::test]
async fn a_raw_path_stays_on_the_selected_console() {
    let server = fleet().await;
    let home = tempfile::tempdir().expect("home");
    for escape in [
        "../../../home/proxy/network/api/s/default/cmd/devmgr",
        "integration/../../../../home/proxy/network/integration/v1/sites",
        "api/..%2f..%2f..%2fhome/proxy/network/api/self",
    ] {
        cloud_cmd(&server, &home)
            .args(["--host-id", "cottage", "api", escape, "-m", "post"])
            .assert()
            .failure();
    }
    for request in server.received_requests().await.expect("requests") {
        assert_eq!(request.method, "GET", "{}", request.url);
    }
}

#[tokio::test]
async fn consoles_that_share_a_name_are_told_apart_by_id() {
    let server = fleet().await;
    Mock::given(method("GET"))
        .and(path("/v1/hosts"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [
            {"id": "home", "name": "Router"}, {"id": "cottage", "name": "Router"},
        ]})))
        .with_priority(1)
        .mount(&server)
        .await;
    camera(&server, "home").await;
    let home = tempfile::tempdir().expect("home");
    let output = cloud_cmd(&server, &home)
        .args(["--all-sites", "protect", "cameras", "list"])
        .output()
        .expect("unifly runs");
    let table = String::from_utf8_lossy(&output.stdout);
    assert!(table.contains("Router (home)"), "{table}");
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(errors.contains("Router (cottage)"), "{errors}");
}

/// Listing backups is a POST that changes nothing, so it waits its turn.
#[tokio::test]
async fn a_throttled_backup_list_is_read_again() {
    let server = fleet().await;
    let route = connector("home", "network/api/s/default/cmd/backup");
    Mock::given(method("POST"))
        .and(path(&route))
        .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "1"))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(&route))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"meta": {"rc": "ok"}, "data": [{"filename": "a.unf"}]})),
        )
        .mount(&server)
        .await;
    let home = tempfile::tempdir().expect("home");
    let output = cloud_cmd(&server, &home)
        .args([
            "--host-id",
            "home",
            "system",
            "backup",
            "list",
            "-o",
            "json",
        ])
        .output()
        .expect("unifly runs");
    let printed = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && printed.contains("a.unf"),
        "{output:?}"
    );
}
