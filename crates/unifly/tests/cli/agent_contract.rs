//! What a program can rely on: `unifly schema`, read-only mode, and errors
//! as one JSON object.

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
use wiremock::matchers::{any, method, path_regex};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{MOCK_API_KEY, mock_api_key_controller, mock_cmd, unifly_cmd, unifly_cmd_in};

const ID: &str = "00000000-0000-0000-0000-000000000042";
const MAC: &str = "aa:bb:cc:dd:ee:ff";

/// Write `source` where the binary looks for its config under `home`.
fn write_config(home: &Path, source: &str) {
    #[cfg(not(windows))]
    let file = home.join("unifly/config.toml");
    #[cfg(windows)]
    let file = home.join("unifly/config/config.toml");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, source).unwrap();
}

/// The error of a failed run: the only thing on stderr, with stdout empty.
fn error_of(output: &std::process::Output) -> Value {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(output.stdout.is_empty(), "stdout is not empty");
    let mut object: Value =
        serde_json::from_slice(&output.stderr).unwrap_or_else(|e| panic!("{e}: {stderr}"));
    assert_eq!(object.as_object().unwrap().len(), 1, "{stderr}");
    let error = object["error"].take();
    assert_eq!(
        error["exit_code"],
        output.status.code().unwrap(),
        "{stderr}"
    );
    for key in ["kind", "message"] {
        assert!(error[key].is_string(), "{key}: {stderr}");
    }
    assert!(error["retryable"].is_boolean(), "{stderr}");
    assert!(!stderr.contains(MOCK_API_KEY), "{stderr}");
    error
}

async fn assert_nothing_sent(server: &MockServer) {
    assert!(server.received_requests().await.unwrap().is_empty());
}

// ── Schema ───────────────────────────────────────────────────────────

#[test]
fn schema_needs_no_config_and_ignores_the_output_format() {
    let home = tempfile::tempdir().unwrap();
    write_config(home.path(), "this is not toml");
    for format in ["table", "yaml", "plain", "json"] {
        let output = unifly_cmd_in(home.path())
            .args(["schema", "-o", format])
            .output()
            .unwrap();
        assert!(output.status.success(), "{format}");
        let all: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(all.as_array().unwrap().len() > 200);
    }
    let output = unifly_cmd()
        .args(["schema", "networks", "delete"])
        .output()
        .unwrap();
    let one: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        one,
        json!({
            "command": "networks delete", "about": "Delete a network",
            "mutating": true, "mutating_unless": [], "writes": "console",
            "disruptive": true, "confirms": true, "confirms_when": null,
            "dry_run": false, "all_sites": false, "needs": "integration",
        })
    );
    unifly_cmd().args(["schema", "nope"]).assert().code(2);
}

// ── Read-only mode ───────────────────────────────────────────────────

/// One write from each family, with the arguments it needs to parse.
fn writes() -> Vec<Vec<&'static str>> {
    [
        "api rest/x --method post",
        "acl delete ID",
        "admin revoke ID",
        "alarms archive-all",
        "clients block MAC",
        "devices restart MAC",
        "devices port-set MAC 1 --name x",
        "dns delete ID",
        "dpi disable",
        "firewall policies delete ID",
        "firewall policies reorder --source-zone a --dest-zone b --set ID",
        "firewall zones delete ID",
        "firewall groups delete ID",
        "hotspot purge --filter x",
        "hotspot guests end ID",
        "nat policies delete ID",
        "networks delete ID",
        "protect cameras set c1 --data {}",
        "protect arm disable",
        "protect api v1/x --method delete",
        "settings set dpi enabled true",
        "sites delete x",
        "system reboot",
        "traffic-lists delete ID",
        "vpn site-to-site delete ID",
        "vpn settings set teleport --enabled false",
        "vpn connections restart ID",
        "wifi delete ID",
    ]
    .iter()
    .map(|line| {
        line.split(' ')
            .map(|word| match word {
                "ID" => ID,
                "MAC" => MAC,
                word => word,
            })
            .collect()
    })
    .collect()
}

#[tokio::test]
async fn read_only_refuses_every_family_before_the_first_request() {
    let server = mock_api_key_controller().await;
    for args in writes() {
        let output = mock_cmd(&server)
            .args(["--read-only", "--yes", "-o", "json"])
            .args(&args)
            .output()
            .unwrap();
        let error = error_of(&output);
        assert_eq!(output.status.code(), Some(5), "{args:?}: {error}");
        assert_eq!(error["kind"], "read_only", "{args:?}");
        assert_eq!(error["outcome"], "not_sent", "{args:?}");
        assert_eq!(error["retryable"], false, "{args:?}");
    }
    assert_nothing_sent(&server).await;
}

#[tokio::test]
async fn a_profile_can_be_read_only_and_no_flag_or_variable_lifts_that() {
    let server = mock_api_key_controller().await;
    let home = tempfile::tempdir().unwrap();
    // No credentials are stored, so getting as far as looking them up
    // would fail with another code.
    write_config(
        home.path(),
        &format!(
            "[profiles.default]\ncontroller = '{0}'\nread_only = true\n\
             [profiles.open]\ncontroller = '{0}'\napi_key = '{MOCK_API_KEY}'\n",
            server.uri()
        ),
    );
    let reboot = ["system", "reboot", "--yes"];
    for flags in [&[][..], &["--read-only=false"][..]] {
        let output = unifly_cmd_in(home.path())
            .env("UNIFI_READ_ONLY", "false")
            .args(flags)
            .args(reboot)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(5), "{flags:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("read_only"), "{stderr}");
    }
    unifly_cmd_in(home.path())
        .env("UNIFI_READ_ONLY", "1")
        .args(["-p", "open", "--read-only=false"])
        .args(reboot)
        .assert()
        .code(5);
    assert_nothing_sent(&server).await;

    // The owner can see it and turn it off.
    let shown = unifly_cmd_in(home.path())
        .args(["config", "show"])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&shown.stdout).contains("read_only = true"));
    unifly_cmd_in(home.path())
        .args(["--read-only", "config", "set", "read_only", "false"])
        .assert()
        .success();
    let output = unifly_cmd_in(home.path()).args(reboot).output().unwrap();
    assert_ne!(output.status.code(), Some(5));
}

#[tokio::test]
async fn read_only_holds_with_a_broken_config_and_lets_reads_through() {
    let home = tempfile::tempdir().unwrap();
    write_config(home.path(), "this is not toml");
    unifly_cmd_in(home.path())
        .args(["--read-only", "system", "reboot"])
        .assert()
        .code(5);

    let server = mock_api_key_controller().await;
    for args in [
        &["networks", "list"][..],
        &["api", "api/s/default/stat/health"][..],
        &["acl", "reorder", "--get"][..],
        &["config", "theme"][..],
    ] {
        let output = mock_cmd(&server)
            .arg("--read-only")
            .args(args)
            .output()
            .unwrap();
        assert_ne!(output.status.code(), Some(5), "{args:?}");
        assert!(
            !String::from_utf8_lossy(&output.stderr).contains("Read-only"),
            "{args:?}"
        );
    }
    for request in server.received_requests().await.unwrap() {
        assert_eq!(request.method, "GET", "{}", request.url);
    }
}

#[test]
fn help_says_read_only_is_no_security_boundary() {
    let output = unifly_cmd().arg("--help").output().unwrap();
    let help = String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(help.contains("not a security boundary"), "{help}");
}

// ── JSON errors ──────────────────────────────────────────────────────

#[tokio::test]
async fn failures_are_one_json_object_on_stderr() {
    let denied = MockServer::start().await;
    Mock::given(any())
        .respond_with(ResponseTemplate::new(401))
        .mount(&denied)
        .await;
    for format in ["json", "json-compact"] {
        let output = mock_cmd(&denied)
            .args(["networks", "list", "-o", format])
            .output()
            .unwrap();
        let error = error_of(&output);
        assert_eq!(error["kind"], "auth_failed");
        assert_eq!(error["exit_code"], 3);
        assert_eq!(error["retryable"], false);
        assert!(error.get("outcome").is_none(), "a read has no outcome");
        assert!(error["help"].is_string());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(stderr.lines().count() == 1, format == "json-compact");
    }

    let server = mock_api_key_controller().await;
    let output = mock_cmd(&server)
        .args(["-o", "json", "networks", "get", "nope"])
        .output()
        .unwrap();
    let error = error_of(&output);
    assert_eq!(
        (&error["kind"], &error["exit_code"]),
        (&json!("not_found"), &json!(4))
    );

    // Without JSON the report looks as it always has.
    let table = mock_cmd(&server)
        .args(["networks", "get", "nope"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&table.stderr);
    assert!(stderr.starts_with("unifi::not_found"), "{stderr}");
}

#[test]
fn the_format_may_come_from_the_config() {
    let home = tempfile::tempdir().unwrap();
    write_config(home.path(), "[defaults]\noutput = 'json'\n");
    let output = unifly_cmd_in(home.path())
        .args(["networks", "list"])
        .output()
        .unwrap();
    assert_eq!(error_of(&output)["exit_code"], 1);
}

#[test]
fn usage_errors_are_json_only_when_asked_for() {
    for (args, variable) in [
        (&["-o", "json", "networks", "delete"][..], None),
        (&["networks", "delete", "--output=json"][..], None),
        (&["networks", "delete"][..], Some("json")),
    ] {
        let mut command = unifly_cmd();
        if let Some(value) = variable {
            command.env("UNIFI_OUTPUT", value);
        }
        let error = error_of(&command.args(args).output().unwrap());
        assert_eq!(error["kind"], "usage", "{args:?}");
        assert_eq!(error["exit_code"], 2);
        assert_eq!(error["outcome"], "not_sent");
        assert!(
            error["message"].as_str().unwrap().contains("<ID>"),
            "{error}"
        );
    }

    let group = unifly_cmd()
        .args(["-o", "json", "networks"])
        .output()
        .unwrap();
    assert_eq!(error_of(&group)["kind"], "usage");

    let args = ["-o", "json", "config", "set-password", "home", "hunter2"];
    let stray = unifly_cmd().args(args).output().unwrap();
    assert!(!error_of(&stray).to_string().contains("hunter2"));

    for flag in ["--help", "--version"] {
        let output = unifly_cmd().args(["-o", "json", flag]).output().unwrap();
        assert!(output.status.success(), "{flag}");
        assert!(output.stderr.is_empty() && !output.stdout.starts_with(b"{"));
    }
    let table = unifly_cmd().args(["networks", "delete"]).output().unwrap();
    assert!(table.stderr.starts_with(b"error: "));
}

/// The `system reboot` route takes longer than the request may.
async fn slow_to_write() -> MockServer {
    let server = mock_api_key_controller().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(20)))
        .with_priority(1)
        .mount(&server)
        .await;
    server
}

#[tokio::test]
async fn a_write_that_timed_out_has_an_unknown_outcome_and_a_read_can_be_retried() {
    let server = slow_to_write().await;
    let base = [
        "--api-key",
        MOCK_API_KEY,
        "--timeout",
        "1",
        "--yes",
        "-o",
        "json",
    ];
    let run = |args: &[&str]| {
        let output = unifly_cmd()
            .args(["-c", &server.uri()])
            .args(base)
            .args(args)
            .output()
            .unwrap();
        error_of(&output)
    };
    for args in [
        &["system", "reboot"][..],
        &["api", "api/s/default/cmd/x", "--method", "post"][..],
        &["protect", "arm", "enable"][..],
    ] {
        let error = run(args);
        assert_eq!(error["kind"], "timeout", "{args:?}");
        assert_eq!(error["exit_code"], 8, "{args:?}");
        assert_eq!(error["outcome"], "unknown", "{args:?}");
        assert_eq!(error["retryable"], false, "{args:?}");
        let help = error["help"].as_str().unwrap();
        assert!(help.contains("Read the current state"), "{help}");
    }

    Mock::given(method("GET"))
        .and(path_regex("/stat/sysinfo"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(20)))
        .with_priority(1)
        .mount(&server)
        .await;
    let error = run(&["system", "sysinfo"]);
    assert_eq!(
        (&error["kind"], &error["retryable"]),
        (&json!("timeout"), &json!(true))
    );
    assert!(error.get("outcome").is_none());
}

#[tokio::test]
async fn a_gateway_error_after_a_write_is_unknown_and_no_connection_is_not_sent() {
    let server = mock_api_key_controller().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(502))
        .mount(&server)
        .await;
    let output = mock_cmd(&server)
        .args(["-o", "json", "--yes", "system", "reboot"])
        .output()
        .unwrap();
    let error = error_of(&output);
    assert_eq!(
        (&error["outcome"], &error["retryable"]),
        (&json!("unknown"), &json!(false))
    );

    let output = unifly_cmd()
        .args(["-c", "http://127.0.0.1:1", "--api-key", MOCK_API_KEY])
        .args(["-o", "json", "--yes", "system", "reboot"])
        .output()
        .unwrap();
    let error = error_of(&output);
    assert_eq!(error["kind"], "connection_failed");
    assert_eq!(
        (&error["outcome"], &error["retryable"]),
        (&json!("not_sent"), &json!(true))
    );
}

/// `port-set` previews a reset before it asks. When nobody can answer, a JSON
/// run fails with the error alone.
#[tokio::test]
async fn a_refused_confirmation_prints_no_preview_beside_the_error() {
    let server = mock_api_key_controller().await;
    // Read by GET for the inventory and by POST for one device.
    Mock::given(path_regex("^/proxy/network/api/s/default/stat/device"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "meta": { "rc": "ok" },
            "data": [{
                "_id": "d1", "mac": MAC, "name": "sw-lab", "type": "usw", "state": 1,
                "port_table": [{ "port_idx": 1, "name": "Port 1" }],
                "port_overrides": [{ "port_idx": 1, "name": "camera" }],
            }],
        })))
        .with_priority(1)
        .mount(&server)
        .await;
    let reset = ["devices", "port-set", MAC, "1", "--reset"];
    let table = mock_cmd(&server).args(reset).output().unwrap();
    assert_eq!(table.status.code(), Some(2));
    assert!(
        !table.stdout.is_empty(),
        "a table run still shows the preview"
    );

    let output = mock_cmd(&server)
        .args(["-o", "json"])
        .args(reset)
        .output()
        .unwrap();
    let error = error_of(&output);
    assert_eq!(error["kind"], "confirmation_required");
    assert_eq!(error["outcome"], "not_sent");
}

/// Warnings go to stderr when a command works, and never beside an error.
#[tokio::test]
async fn notes_wait_until_the_command_has_worked() {
    let home = tempfile::tempdir().unwrap();
    let output = unifly_cmd_in(home.path())
        .args(["-o", "json", "config", "set", "site", "lab"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Created profile"));

    let output = unifly_cmd_in(home.path())
        .env("UNIFI_DEMO_FLEET", "true")
        .args(["-o", "json", "devices", "get", "nope"])
        .output()
        .unwrap();
    assert_eq!(error_of(&output)["kind"], "not_found");
}

#[tokio::test]
async fn a_leftover_rust_log_does_not_break_the_json_error() {
    let server = mock_api_key_controller().await;
    let output = mock_cmd(&server)
        .env("RUST_LOG", "debug")
        .args(["-o", "json", "networks", "get", "nosuch"])
        .output()
        .unwrap();
    error_of(&output);
}
