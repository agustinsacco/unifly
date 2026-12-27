//! `config cloud-setup` by flags, against a mock Site Manager: what it
//! saves, what it refuses, and that the key shows up nowhere.

use std::path::{Path, PathBuf};
use std::process::Output;

use serde_json::{Value, json};
use wiremock::matchers::{header, method, path, path_regex};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{MOCK_SITE_ID, unifly_cmd_in};

const KEY: &str = "fixture-key-7f3a9c";

/// A Site Manager that knows [`KEY`], reaches `hosts`, and has one Network
/// site on every console.
async fn site_manager(hosts: Value) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(path_regex("^/"))
        .respond_with(ResponseTemplate::new(401))
        .with_priority(9)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/hosts"))
        .and(header("X-API-KEY", KEY))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": hosts })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path_regex(
            "^/v1/connector/consoles/[^/]+/proxy/network/integration/v1/sites$",
        ))
        .and(header("X-API-KEY", KEY))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "offset": 0, "limit": 50, "count": 1, "totalCount": 1,
            "data": [{"id": MOCK_SITE_ID, "internalReference": "default", "name": "Default"}]
        })))
        .mount(&server)
        .await;
    server
}

fn two_consoles() -> Value {
    json!([
        {"id": "host-b", "name": "Office"},
        {"id": "host-a", "name": "Home"},
    ])
}

fn twins() -> Value {
    json!([{"id": "host-b", "name": "Home"}, {"id": "host-a", "name": "home"}])
}

struct Lab {
    home: tempfile::TempDir,
    server: MockServer,
}

impl Lab {
    async fn new(hosts: Value) -> Self {
        let lab = Self {
            home: tempfile::tempdir().expect("home"),
            server: site_manager(hosts).await,
        };
        lab.write_key(&format!("{KEY}\n"), 0o600);
        lab
    }

    fn key_path(&self) -> PathBuf {
        self.home.path().join("site manager.key")
    }

    fn write_key(&self, content: &str, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(self.key_path(), content).expect("key file");
        std::fs::set_permissions(self.key_path(), std::fs::Permissions::from_mode(mode))
            .expect("mode");
    }

    fn command(&self) -> assert_cmd::Command {
        let mut command = unifly_cmd_in(self.home.path());
        command.args(["-vvv", "-c", &self.server.uri(), "config", "cloud-setup"]);
        no_keyring(&mut command, self.home.path());
        command
    }

    /// Run the setup with the key file and `args`, and check that the key
    /// stays out of everything the command leaves behind.
    fn run(&self, args: &[&str]) -> Output {
        let mut command = self.command();
        command.arg("--key-file").arg(self.key_path()).args(args);
        self.check(&mut command)
    }

    fn check(&self, command: &mut assert_cmd::Command) -> Output {
        let output = command.output().expect("unifly runs");
        self.assert_no_key(&output);
        output
    }

    fn assert_no_key(&self, output: &Output) {
        for text in [
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
            self.config().unwrap_or_default(),
        ] {
            assert!(!text.contains(KEY), "the key is in: {text}");
        }
    }

    fn run_json(&self, args: &[&str]) -> Value {
        let output = self.run(&[args, &["-o", "json"]].concat());
        assert!(output.status.success(), "{}", stderr(&output));
        serde_json::from_slice(&output.stdout).expect("one JSON document")
    }

    fn config_path(&self) -> PathBuf {
        self.home.path().join("unifly/config.toml")
    }

    fn config(&self) -> Option<String> {
        std::fs::read_to_string(self.config_path()).ok()
    }

    fn write_config(&self, text: &str) {
        let path = self.config_path();
        std::fs::create_dir_all(path.parent().expect("parent")).expect("directory");
        std::fs::write(path, text).expect("config");
    }

    /// Run a suggested command as it is printed, in a shell.
    fn shell(&self, line: &str) -> Output {
        let binary = assert_cmd::cargo::cargo_bin!("unifly");
        let path = format!(
            "{}:{}",
            binary.parent().expect("directory").display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let mut command = assert_cmd::Command::new("sh");
        command
            .env_clear()
            .env("PATH", path)
            .env("HOME", self.home.path())
            .env("XDG_CONFIG_HOME", self.home.path())
            .args(["-c", line]);
        no_keyring(&mut command, self.home.path());
        self.check(&mut command)
    }
}

/// Point the keyring at a session bus that is not there.
fn no_keyring(command: &mut assert_cmd::Command, home: &Path) {
    command
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent/bus")
        .env("XDG_RUNTIME_DIR", home);
}

/// Stderr with the diagnostic's line wrapping undone.
fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr)
        .replace('│', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[tokio::test]
async fn two_consoles_become_two_profiles_and_a_rerun_changes_nothing() {
    let lab = Lab::new(two_consoles()).await;
    let first = lab.run_json(&["--all-consoles"]);
    assert_eq!(
        first,
        json!({
            "profiles": [
                {"name": "home", "console": "Home", "host_id": "host-a",
                 "default": true, "status": "created"},
                {"name": "office", "console": "Office", "host_id": "host-b",
                 "default": false, "status": "created"},
            ],
            "config_path": lab.config_path(),
            "dry_run": false,
            "missing": [],
            "next_steps": ["unifly -p home doctor", "unifly -p office doctor"],
        })
    );
    let saved = lab.config().expect("saved");
    let config: toml::Value = toml::from_str(&saved).expect("TOML");
    assert_eq!(config["default_profile"].as_str(), Some("home"));
    let office = &config["profiles"]["office"];
    assert_eq!(office["auth_mode"].as_str(), Some("cloud"));
    assert_eq!(office["host_id"].as_str(), Some("host-b"));
    assert_eq!(office["api_key_file"].as_str(), lab.key_path().to_str());
    assert!(!saved.contains("read_only"));

    for step in first["next_steps"].as_array().expect("steps") {
        let output = lab.shell(step.as_str().expect("command"));
        assert!(output.status.success(), "{step}: {}", stderr(&output));
    }

    let again = lab.run_json(&["--all-consoles"]);
    for profile in again["profiles"].as_array().expect("profiles") {
        assert_eq!(profile["status"], "unchanged");
    }
    assert_eq!(lab.config().expect("saved"), saved);
}

#[tokio::test]
async fn consoles_and_names_follow_the_flags() {
    let lab = Lab::new(two_consoles()).await;
    lab.write_config(
        "# mine\ndefault_profile = 'lab'\nfuture = 1\n[defaults]\ntimeout = 7\n\
         [profiles.lab]\ncontroller = 'https://lab.invalid'\n",
    );
    let report = lab.run_json(&[
        "--console",
        "office",
        "--console",
        "host-a",
        "--name",
        "host-a=my home",
        "--name",
        "Office=work",
    ]);
    assert_eq!(report["profiles"][0]["name"], "work");
    assert_eq!(report["profiles"][1]["name"], "my home");
    assert_eq!(report["next_steps"][1], "unifly -p 'my home' doctor");
    assert_eq!(report["profiles"][0]["default"], false);
    let saved = lab.config().expect("saved");
    for kept in [
        "# mine",
        "'lab' ",
        "future = 1",
        "timeout = 7",
        "lab.invalid",
    ] {
        assert!(saved.contains(kept.trim()), "{kept} is gone: {saved}");
    }

    let report = lab.run_json(&["--console", "host-a", "--default", "my home"]);
    assert_eq!(report["profiles"][0]["status"], "unchanged");
    assert_eq!(report["profiles"][0]["default"], true);
    let config: toml::Value = toml::from_str(&lab.config().expect("saved")).expect("TOML");
    assert_eq!(config["default_profile"].as_str(), Some("my home"));

    let output = lab.run(&["--all-consoles", "--default", "nowhere"]);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
}

#[tokio::test]
async fn an_existing_profile_needs_replace_and_nothing_is_written_without_it() {
    let lab = Lab::new(two_consoles()).await;
    lab.write_config("[profiles.office]\ncontroller = 'https://office.invalid'\n");
    let before = lab.config();
    for extra in [&[][..], &["--dry-run"]] {
        let output = lab.run(&[&["--all-consoles"], extra].concat());
        assert_eq!(output.status.code(), Some(6), "{}", stderr(&output));
        assert_eq!(String::from_utf8_lossy(&output.stdout), "");
        assert!(stderr(&output).contains("office"), "{}", stderr(&output));
        assert!(stderr(&output).contains("--replace"), "{}", stderr(&output));
        assert_eq!(lab.config(), before);
    }
    let report = lab.run_json(&["--all-consoles", "--replace"]);
    assert_eq!(report["profiles"][0]["status"], "created");
    assert_eq!(report["profiles"][1]["status"], "replaced");
    assert!(!lab.config().expect("saved").contains("office.invalid"));
}

/// `--replace` points a name at another console. It does not lift the guard
/// someone put on that name.
#[tokio::test]
async fn a_replaced_profile_stays_read_only() {
    let lab = Lab::new(two_consoles()).await;
    lab.write_config(
        "[profiles.office]\ncontroller = 'https://office.invalid'\nread_only = true\n",
    );
    lab.run_json(&["--all-consoles", "--replace"]);
    let saved: toml::Value = toml::from_str(&lab.config().expect("saved")).expect("toml");
    assert_eq!(
        saved["profiles"]["office"]["read_only"].as_bool(),
        Some(true)
    );
    assert!(saved["profiles"]["home"].get("read_only").is_none());
    lab.run_json(&["--all-consoles"]);
}

/// With JSON asked for, a failed setup leaves one JSON object on stderr.
#[tokio::test]
async fn a_failed_setup_reports_json() {
    let lab = Lab::new(two_consoles()).await;
    lab.write_key("rejected-key", 0o600);
    let mut command = unifly_cmd_in(lab.home.path());
    no_keyring(&mut command, lab.home.path());
    command
        .args(["-c", &lab.server.uri(), "-o", "json", "config"])
        .args(["cloud-setup", "--all-consoles", "--key-file"])
        .arg(lab.key_path());
    let output = lab.check(&mut command);
    let report: Value = serde_json::from_slice(&output.stderr)
        .unwrap_or_else(|error| panic!("{error}: {}", stderr(&output)));
    assert_eq!(report["error"]["exit_code"], 3);
    assert_eq!(report["error"]["outcome"], "not_sent");
}

#[tokio::test]
async fn a_dry_run_saves_nothing_and_suggests_the_command_that_does() {
    let lab = Lab::new(json!([
        {"id": "host-a", "name": "$(touch pwned)\u{1b}[2J'; reboot\n"},
        {"id": "host-b", "name": "Office"},
    ]))
    .await;
    let args = ["--all-consoles", "--name", "host-a=it's $(home)"];
    let report = lab.run_json(&[&args[..], &["--dry-run"]].concat());
    assert_eq!(report["dry_run"], true);
    assert_eq!(report["profiles"][0]["status"], "created");
    assert_eq!(
        report["profiles"][0]["console"],
        "$(touch pwned)[2J'; reboot"
    );
    assert_eq!(lab.config(), None);

    let output = lab.shell(report["next_steps"][0].as_str().expect("command"));
    assert!(output.status.success(), "{}", stderr(&output));
    let table = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(!table.contains('\u{1b}'), "{table:?}");
    assert!(
        table.contains("unifly -p 'it'\\''s $(home)' doctor"),
        "{table}"
    );
    let config: toml::Value = toml::from_str(&lab.config().expect("saved")).expect("TOML");
    assert_eq!(
        config["profiles"]["it's $(home)"]["host_id"].as_str(),
        Some("host-a")
    );
    assert!(config["profiles"].get("office").is_some());
}

#[tokio::test]
async fn a_key_file_that_cannot_be_trusted_is_refused_before_any_request() {
    let lab = Lab::new(two_consoles()).await;
    for (content, mode, problem) in [
        (KEY, 0o644, "chmod 600"),
        (KEY, 0o620, "chmod 600"),
        ("\n", 0o600, "is empty"),
        (&"k".repeat(5000), 0o600, "more than 4096 bytes"),
        (&format!("{KEY}\n{KEY}\n"), 0o600, "one API key"),
    ] {
        lab.write_key(content, mode);
        let output = lab.run(&["--all-consoles"]);
        assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
        assert!(stderr(&output).contains(problem), "{}", stderr(&output));
        assert!(
            stderr(&output).contains("manager.key"),
            "{}",
            stderr(&output)
        );
    }
    assert_eq!(lab.config(), None);
    let requests = lab.server.received_requests().await.expect("requests");
    assert!(requests.is_empty());
}

#[tokio::test]
async fn a_key_site_manager_rejects_is_an_auth_error_about_that_key() {
    let lab = Lab::new(two_consoles()).await;
    lab.write_config("[profiles.default]\ncontroller = 'https://lab.invalid'\n");
    lab.write_key("wrong-key", 0o600);
    let output = lab.run(&["--all-consoles"]);
    let stderr = stderr(&output);
    assert_eq!(output.status.code(), Some(3), "{stderr}");
    assert!(stderr.contains("manager.key"), "{stderr}");
    assert!(!stderr.contains("wrong-key"), "{stderr}");
    assert!(!stderr.contains("set-password"), "{stderr}");
}

#[tokio::test]
async fn a_key_without_consoles_is_refused() {
    let lab = Lab::new(json!([])).await;
    let output = lab.run(&["--all-consoles"]);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(stderr(&output).contains("no cloud consoles"));
    assert_eq!(lab.config(), None);
}

#[tokio::test]
async fn a_name_two_consoles_share_lists_their_ids() {
    let lab = Lab::new(twins()).await;
    for args in [
        &["--console", "Home"][..],
        &["--all-consoles", "--name", "Home=main"],
    ] {
        let output = lab.run(args);
        let stderr = stderr(&output);
        assert_eq!(output.status.code(), Some(2), "{stderr}");
        assert!(
            stderr.contains("host-a") && stderr.contains("host-b"),
            "{stderr}"
        );
        assert_eq!(lab.config(), None);
    }
    let output = lab.run(&["--console", "Cottage"]);
    assert_eq!(output.status.code(), Some(4), "{}", stderr(&output));

    let report = lab.run_json(&["--all-consoles"]);
    let names: Vec<_> = report["profiles"]
        .as_array()
        .expect("profiles")
        .iter()
        .map(|profile| (&profile["host_id"], &profile["name"]))
        .collect();
    assert!(names.contains(&(&json!("host-a"), &json!("home"))));
    assert!(names.contains(&(&json!("host-b"), &json!("home-2"))));
}

#[tokio::test]
async fn missing_choices_are_named_instead_of_asked_for() {
    let lab = Lab::new(two_consoles()).await;
    let output = lab.check(&mut lab.command());
    assert_eq!(output.status.code(), Some(2));
    for flag in ["--key-file", "--key-stdin", "--all-consoles", "--console"] {
        assert!(stderr(&output).contains(flag), "{}", stderr(&output));
    }

    let output = lab.run(&["-o", "json"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        stderr(&output).contains("host-b Office"),
        "{}",
        stderr(&output)
    );
    let report: Value = serde_json::from_slice(&output.stdout).expect("JSON");
    assert_eq!(
        report["missing"],
        json!(["--all-consoles or --console ID_OR_NAME"])
    );
    let listed = lab.shell(report["next_steps"][0].as_str().expect("command"));
    assert!(listed.status.success(), "{}", stderr(&listed));
    assert_eq!(lab.config(), None);

    // With one console there is nothing to choose.
    let lab = Lab::new(json!([{"id": "host-a", "name": "Home"}])).await;
    assert_eq!(lab.run_json(&[])["profiles"][0]["name"], "home");
}

/// Linux only: elsewhere the keyring would be the real one.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_piped_key_without_a_keyring_fails_without_a_trace() {
    let lab = Lab::new(two_consoles()).await;
    for (piped, problem) in [(format!("{KEY}\n"), "keyring"), (String::new(), "is empty")] {
        let mut command = lab.command();
        command
            .args(["--key-stdin", "--all-consoles"])
            .write_stdin(piped);
        let output = lab.check(&mut command);
        assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
        assert!(stderr(&output).contains(problem), "{}", stderr(&output));
        assert_eq!(lab.config(), None);
    }
    lab.write_config("[profiles.lab]\nauth_mode = 'cloud'\n");
    let mut command = unifly_cmd_in(lab.home.path());
    no_keyring(&mut command, lab.home.path());
    command
        .args(["config", "set-password", "lab", "--stdin"])
        .write_stdin(KEY);
    let output = lab.check(&mut command);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(stderr(&output).contains("keyring"), "{}", stderr(&output));
}

/// Every command that reads a profile finds its key in the file, a flag or
/// variable still wins, and edits keep the setting.
#[tokio::test]
async fn a_saved_key_file_serves_every_client_and_survives_edits() {
    let lab = Lab::new(json!([{"id": "host-a", "name": "Home"}])).await;
    Mock::given(path_regex("/proxy/protect/integration/v1/cameras$"))
        .and(header("X-API-KEY", KEY))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&lab.server)
        .await;
    lab.run_json(&["--all-consoles"]);
    let run = |key: Option<&str>, args: &[&str]| {
        let mut command = unifly_cmd_in(lab.home.path());
        no_keyring(&mut command, lab.home.path());
        if let Some(key) = key {
            command.env("UNIFI_API_KEY", key);
        }
        lab.check(command.args(args))
    };
    // A path relative to the config directory names the same file.
    let edits = [
        ["config", "set", "timeout", "9"],
        ["config", "set", "api_key_file", "../site manager.key"],
    ];
    for edit in edits {
        assert!(run(None, &edit).status.success());
    }
    for args in [
        &["cloud", "hosts"][..],
        &["protect", "cameras", "list"],
        &["doctor"],
    ] {
        let output = run(None, args);
        assert!(output.status.success(), "{args:?}: {}", stderr(&output));
        let output = run(Some("wrong-key"), args);
        assert!(!output.status.success(), "{args:?} ignored the variable");
    }
    let shown = run(None, &["config", "show"]);
    let shown = String::from_utf8_lossy(&shown.stdout).into_owned();
    assert!(
        shown.contains("api_key_file = \"../site manager.key\""),
        "{shown}"
    );

    lab.write_key("rejected-key", 0o600);
    let output = run(None, &["cloud", "hosts"]);
    assert_eq!(output.status.code(), Some(3), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("manager.key"),
        "{}",
        stderr(&output)
    );

    // A rejected key from a variable says nothing about the file.
    let edit = ["config", "set", "api_key_env", "UNIFLY_TEST_KEY"];
    assert!(run(None, &edit).status.success());
    let mut command = unifly_cmd_in(lab.home.path());
    no_keyring(&mut command, lab.home.path());
    command.env("UNIFLY_TEST_KEY", "wrong-key");
    let output = lab.check(command.args(["cloud", "hosts"]));
    assert_eq!(output.status.code(), Some(3), "{}", stderr(&output));
    assert!(
        !stderr(&output).contains("manager.key"),
        "{}",
        stderr(&output)
    );

    lab.write_key(KEY, 0o640);
    let output = run(None, &["cloud", "hosts"]);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(stderr(&output).contains("chmod 600"), "{}", stderr(&output));
    let output = run(None, &["doctor"]);
    let report = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(report.contains("mode 600"), "{report}");
}

/// `UNIFI_URL` often holds a console's address, where this key must not go.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_only_the_environment_names_gets_no_key() {
    let lab = Lab::new(two_consoles()).await;
    let run = |url: &str| {
        let mut command = unifly_cmd_in(lab.home.path());
        no_keyring(&mut command, lab.home.path());
        command
            .env("UNIFI_URL", url)
            .args(["config", "cloud-setup", "--all-consoles", "--dry-run"])
            .arg("--key-file")
            .arg(lab.key_path());
        lab.check(&mut command)
    };
    let output = run(&lab.server.uri());
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(stderr(&output).contains("UNIFI_URL"), "{}", stderr(&output));
    // Naming the server by flag is no help while the variable stays: the
    // next command would follow it. The value itself is not repeated.
    let mut command = lab.command();
    command
        .env("UNIFI_URL", "https://me:hunter22@192.0.2.1")
        .args(["--all-consoles", "--key-file"])
        .arg(lab.key_path());
    let output = lab.check(&mut command);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(!stderr(&output).contains("hunter22"), "{}", stderr(&output));
    assert!(lab.config().is_none());
    assert!(lab.server.received_requests().await.unwrap().is_empty());
}

/// A server that repeats the key it was sent does not get it printed, and
/// text it sends cannot drive the terminal.
#[tokio::test(flavor = "multi_thread")]
async fn a_repeated_key_and_escapes_stay_out_of_errors() {
    let lab = Lab::new(two_consoles()).await;
    let server = MockServer::start().await;
    Mock::given(path_regex("^/"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "message": format!("bad \u{1b}]52;c;aGk=\u{7}key {KEY}")
        })))
        .mount(&server)
        .await;
    for format in ["json", "table"] {
        let mut command = unifly_cmd_in(lab.home.path());
        no_keyring(&mut command, lab.home.path());
        command
            .args(["-o", format, "-c", &server.uri(), "config", "cloud-setup"])
            .args(["--all-consoles", "--key-file"])
            .arg(lab.key_path());
        let output = command.output().expect("runs");
        let text = stderr(&output);
        assert!(!output.status.success());
        assert!(text.contains("bad"), "{format}: {text}");
        assert!(
            !text.contains("]52;") && !text.contains('\u{7}'),
            "{format}: {text:?}"
        );
        assert!(!text.contains(KEY), "{format}: {text}");
    }
}
