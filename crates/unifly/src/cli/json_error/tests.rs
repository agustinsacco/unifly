use super::*;

fn argv(line: &str) -> Vec<OsString> {
    line.split(' ').map(OsString::from).collect()
}

fn api_error(message: &str) -> CliError {
    CliError::ApiError {
        code: String::new(),
        message: message.into(),
        request_id: None,
    }
}

fn unreachable(reason: &str) -> CliError {
    CliError::ConnectionFailed {
        url: "https://192.0.2.1".into(),
        source: reason.into(),
    }
}

#[test]
fn a_write_that_may_have_landed_is_never_retryable() {
    let timeout = CliError::Timeout { seconds: 1 };
    for (effect, sent, outcome, retryable) in [
        (Effect::Read, true, None, true),
        (Effect::Console, false, Some(Outcome::NotSent), true),
        (Effect::Console, true, Some(Outcome::Unknown), false),
        (Effect::Dashboard, false, Some(Outcome::Unknown), false),
        (Effect::Local, false, Some(Outcome::NotSent), true),
    ] {
        let body = describe(&timeout, effect, sent, &[]);
        assert_eq!(body.outcome, outcome, "{effect:?} {sent}");
        assert_eq!(body.retryable, retryable, "{effect:?} {sent}");
        assert_eq!(body.kind, "timeout");
        assert_eq!(body.exit_code, exit_code::TIMEOUT);
    }
    let lost = describe(&unreachable("reset"), Effect::Console, true, &[]);
    assert_eq!(lost.outcome, Some(Outcome::Unknown));
    let full = CliError::Io(std::io::Error::other("disk full"));
    let local = describe(&full, Effect::Local, false, &[]);
    assert_eq!(
        (local.outcome, &*local.kind),
        (Some(Outcome::Unknown), "io")
    );
}

#[test]
fn only_trouble_that_can_pass_is_retryable() {
    let retryable = |error: &CliError| describe(error, Effect::Read, false, &[]).retryable;
    assert!(retryable(&unreachable("connection refused")));
    assert!(!retryable(&unreachable(
        "invalid peer certificate: UnknownIssuer"
    )));
    assert!(!retryable(&api_error("HTTP 400")));
    assert!(retryable(&CliError::ApiError {
        code: "rate_limited".into(),
        message: String::new(),
        request_id: None,
    }));
}

#[test]
fn a_message_holds_its_cause_but_no_secret_and_no_escape() {
    let body = describe(&unreachable("connection refused"), Effect::Read, false, &[]);
    assert_eq!(
        body.message,
        "Could not connect to controller at https://192.0.2.1: connection refused"
    );
    let hostile = "\u{1b}[31mred\u{1b}[0m \u{1b}]0;title\u{7}hunter2\u{8}\r\nnext\u{9b}2J \
                   \u{1b}]8;;http://x\u{1b}\\link";
    let body = describe(
        &api_error(hostile),
        Effect::Read,
        false,
        &["hunter2".into()],
    );
    assert_eq!(body.message, "API error: red ***\nnext link");
}

#[test]
fn secrets_are_found_wherever_the_command_line_puts_them() {
    let found = |line: &str| known_secrets(&argv(line));
    for line in [
        "unifly --api-key s3cret-value devices list",
        "unifly --api-key=s3cret-value devices list",
        "unifly wifi update x --passphrase s3cret-value",
        "unifly config set api_key s3cret-value",
        "unifly config set profiles.home.api-key s3cret-value",
    ] {
        assert!(found(line).contains(&"s3cret-value".to_owned()), "{line}");
    }
}

#[test]
fn the_requested_format_is_read_from_a_refused_command_line() {
    let json = |line: &str, variable: Option<&str>| {
        requested_format(&argv(line), variable.map(OsStr::new)).is_some_and(|f| is_json(&f))
    };
    for line in [
        "unifly -o json nope",
        "unifly nope -ojson",
        "unifly -o=json nope",
        "unifly -qo json nope",
        "unifly --output json-compact nope",
        "unifly nope --output=json",
    ] {
        assert!(json(line, None), "{line}");
    }
    assert!(json("unifly nope", Some("json")));
    assert!(!json("unifly nope -o table", Some("json")));
    assert!(!json("unifly nope", None));
    assert!(!json("unifly nope -- -o json", None));
    assert!(!json("unifly -o jason nope", None));
}
