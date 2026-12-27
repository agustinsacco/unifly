//! Errors as one JSON object on stderr, for callers that asked for JSON.

use std::ffi::{OsStr, OsString};
use std::sync::atomic::{AtomicBool, Ordering};

use clap::error::{ContextKind, ContextValue, ErrorKind};
use clap::{CommandFactory, ValueEnum};
use miette::Diagnostic;
use serde::Serialize;

use super::args::{Cli, OutputFormat};
use super::contract::{self, Effect};
use super::error::{CliError, exit_code};
use super::terminal_text::without_escapes;

#[derive(Debug, Serialize)]
struct Report {
    error: Body,
}

#[derive(Debug, Serialize)]
struct Body {
    kind: String,
    message: String,
    help: Option<String>,
    exit_code: i32,
    /// Whether the same command may work if it is run again unchanged.
    retryable: bool,
    /// For a command that writes: whether the change may have been made.
    #[serde(skip_serializing_if = "Option::is_none")]
    outcome: Option<Outcome>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Unknown,
    NotSent,
}

/// Whether this process has sent a console something that may have changed it.
static WRITE_SENT: AtomicBool = AtomicBool::new(false);

/// Record what a client says about the requests it sent.
pub fn note_write_sent(sent: bool) {
    WRITE_SENT.fetch_or(sent, Ordering::AcqRel);
}

/// Whether errors go out as JSON in this format.
pub fn is_json(format: &OutputFormat) -> bool {
    matches!(format, OutputFormat::Json | OutputFormat::JsonCompact)
}

/// The JSON object for an error a command returned.
pub fn render(error: &CliError, effect: Effect, format: &OutputFormat) -> String {
    let secrets = known_secrets(&std::env::args_os().collect::<Vec<_>>());
    let sent = WRITE_SENT.load(Ordering::Acquire);
    write_out(describe(error, effect, sent, &secrets), format)
}

fn describe(error: &CliError, effect: Effect, sent: bool, secrets: &[String]) -> Body {
    let outcome = outcome(error, effect, sent);
    Body {
        kind: kind(error),
        message: clean(&with_causes(error), secrets),
        help: if outcome == Some(Outcome::Unknown) && is_transient(error) {
            Some(READ_FIRST.into())
        } else {
            error.help().map(|help| clean(&help.to_string(), secrets))
        },
        exit_code: error.exit_code(),
        retryable: is_transient(error) && outcome != Some(Outcome::Unknown),
        outcome,
    }
}

/// What to do after a change got no answer. The usual advice, to try again
/// with more time, could make it twice.
const READ_FIRST: &str =
    "The change may have been made. Read the current state before you try again.";

/// [`READ_FIRST`] for a report in text, when it applies.
pub fn read_first(error: &CliError, effect: Effect) -> Option<&'static str> {
    let sent = WRITE_SENT.load(Ordering::Acquire);
    (effect == Effect::Console && sent && is_transient(error)).then_some(READ_FIRST)
}

/// `text` without the secrets this process knows.
pub fn conceal(text: &str) -> String {
    known_secrets(&std::env::args_os().collect::<Vec<_>>())
        .iter()
        .fold(text.to_owned(), |text, secret| {
            text.replace(secret.as_str(), "***")
        })
}

/// The last part of the diagnostic code: `unifi::not_found` is `not_found`.
fn kind(error: &CliError) -> String {
    error.code().map_or_else(
        || "io".to_owned(),
        |code| {
            let code = code.to_string();
            code.rsplit("::").next().unwrap_or(&code).to_owned()
        },
    )
}

fn outcome(error: &CliError, effect: Effect, sent: bool) -> Option<Outcome> {
    let unknown = match effect {
        Effect::Read => return None,
        Effect::Console => sent,
        // What was done in the dashboard is not tracked.
        Effect::Dashboard => true,
        Effect::Local => matches!(
            error,
            CliError::Io(_)
                | CliError::ConfigError(_)
                | CliError::KeyringLeftChanged { .. }
                | CliError::SkillInstallFailed { .. }
        ),
    };
    Some(if unknown {
        Outcome::Unknown
    } else {
        Outcome::NotSent
    })
}

/// Whether waiting is all it may take. A certificate that does not verify
/// also fails to connect, and will do so again.
fn is_transient(error: &CliError) -> bool {
    match error {
        CliError::Timeout { .. } => true,
        CliError::ConnectionFailed { source, .. } => {
            !source.to_string().to_lowercase().contains("certificate")
        }
        CliError::ApiError { code, .. } => code == "rate_limited",
        _ => false,
    }
}

/// The error and its causes on one line. The table output shows the causes
/// under the error, and for a failed connection they hold the reason.
fn with_causes(error: &CliError) -> String {
    let mut message = error.to_string();
    let mut cause = std::error::Error::source(error);
    while let Some(inner) = cause {
        let text = inner.to_string();
        if !text.is_empty() && !message.contains(&text) {
            message = format!("{message}: {text}");
        }
        cause = inner.source();
    }
    message
}

/// The JSON object for a command line clap refused, when `argv` or the
/// environment asks for JSON. `None` leaves the error to clap, as it does
/// for `--help` and `--version`.
pub fn render_usage(error: &clap::Error, argv: &[OsString]) -> Option<String> {
    let asked = std::env::var_os("UNIFI_OUTPUT");
    let format = requested_format(argv, asked.as_deref()).filter(is_json)?;
    if matches!(
        error.kind(),
        ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
    ) {
        return None;
    }
    let path = path_in(argv);
    let mutating = contract::find(&path).is_some_and(|contract| contract.effect != Effect::Read);
    let (message, help) = usage_text(error, &path);
    let secrets = known_secrets(argv);
    let body = Body {
        kind: "usage".into(),
        message: clean(&message, &secrets),
        help: help.map(|help| clean(&help, &secrets)),
        exit_code: exit_code::USAGE,
        retryable: false,
        outcome: mutating.then_some(Outcome::NotSent),
    };
    Some(write_out(body, &format))
}

fn usage_text(error: &clap::Error, path: &str) -> (String, Option<String>) {
    if error.kind() == ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand {
        let command = format!("unifly {path}").trim_end().to_owned();
        return (
            format!("`{command}` needs a subcommand or an argument"),
            Some(format!("See: {command} --help")),
        );
    }
    let mut text = error.to_string();
    // A stray word may be a secret typed in the wrong place.
    if error.kind() == ErrorKind::UnknownArgument
        && let Some(ContextValue::String(word)) = error.get(ContextKind::InvalidArg)
        && !word.is_empty()
        && !word.starts_with('-')
    {
        text = text.replace(word.as_str(), "***");
    }
    let text = text.trim();
    let text = text.strip_prefix("error: ").unwrap_or(text);
    match text.split_once("\n\n") {
        Some((message, help)) => (message.to_owned(), Some(help.trim().to_owned())),
        None => (text.to_owned(), None),
    }
}

fn write_out(body: Body, format: &OutputFormat) -> String {
    let report = Report { error: body };
    if matches!(format, OutputFormat::JsonCompact) {
        super::output::render_json_compact(&report)
    } else {
        super::output::render_json_pretty(&report)
    }
}

// ── What a refused command line asked for ────────────────────────────

/// The output format `argv` names, else the one in `UNIFI_OUTPUT`. Clap
/// returns no values with an error, so this reads the words itself.
fn requested_format(argv: &[OsString], variable: Option<&OsStr>) -> Option<OutputFormat> {
    // The short flags that take no value, which can stand in front of `o`.
    let switches: Vec<char> = Cli::command()
        .get_arguments()
        .filter(|arg| arg.get_short() == Some('k') || !arg.get_action().takes_values())
        .filter_map(clap::Arg::get_short)
        .collect();
    let mut words = argv.iter().skip(1).map(|word| word.to_string_lossy());
    let mut named = None;
    while let Some(word) = words.next() {
        if word == "--" {
            break;
        }
        if word == "--output" {
            named = words.next().map(std::borrow::Cow::into_owned);
        } else if let Some(value) = word.strip_prefix("--output=") {
            named = Some(value.to_owned());
        } else if let Some(cluster) = word.strip_prefix('-')
            && !cluster.starts_with('-')
        {
            // `-o json`, `-ojson`, `-o=json`, and flags in front: `-qo json`.
            let value = cluster
                .trim_start_matches(|flag| switches.contains(&flag))
                .strip_prefix('o');
            match value {
                Some("") => named = words.next().map(std::borrow::Cow::into_owned),
                Some(value) => {
                    named = Some(value.strip_prefix('=').unwrap_or(value).to_owned());
                }
                None => {}
            }
        }
    }
    let name = named.or_else(|| variable.map(|value| value.to_string_lossy().into_owned()))?;
    OutputFormat::from_str(&name, false).ok()
}

/// The command `argv` seems to name, by the words that are subcommands. It
/// only picks what a usage error says about itself.
fn path_in(argv: &[OsString]) -> String {
    let root = Cli::command();
    let mut command = &root;
    let mut path = Vec::new();
    for word in argv.iter().skip(1) {
        if let Some(sub) = command.find_subcommand(word) {
            path.push(sub.get_name());
            command = sub;
        }
    }
    path.join(" ")
}

// ── What must not be printed ─────────────────────────────────────────

/// Secrets this process was started with, or has read for a connection. No error is meant to repeat one;
/// this is what makes sure.
fn known_secrets(argv: &[OsString]) -> Vec<String> {
    const FLAGS: [&str; 3] = ["--api-key", "--totp", "--passphrase"];
    const VARIABLES: [&str; 3] = ["UNIFI_API_KEY", "UNIFI_TOTP", "UNIFI_PASSWORD"];
    let words: Vec<_> = argv.iter().map(|word| word.to_string_lossy()).collect();
    let mut found: Vec<String> = VARIABLES
        .iter()
        .filter_map(std::env::var_os)
        .map(|value| value.to_string_lossy().into_owned())
        .collect();
    for (index, word) in words.iter().enumerate() {
        let next = || words.get(index + 1).map(ToString::to_string);
        let (flag, value) = match word.split_once('=') {
            Some((flag, value)) => (flag, Some(value.to_owned())),
            None => (&**word, next()),
        };
        // `config set api_key VALUE` names the secret before giving it.
        let field = word.rsplit('.').next().unwrap_or(word);
        if FLAGS.contains(&flag) {
            found.extend(value);
        } else if matches!(field, "api_key" | "api-key" | "password") {
            found.extend(next());
        }
    }
    found.extend(crate::config::secrets_in_use());
    // A shorter one would blank out ordinary words.
    found.retain(|secret| secret.chars().count() >= 4);
    found.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
    found
}

/// `text` without secrets or anything a terminal would act on.
fn clean(text: &str, secrets: &[String]) -> String {
    let mut text = without_escapes(text);
    for secret in secrets {
        text = text.replace(secret.as_str(), "***");
    }
    text
}

#[cfg(test)]
mod tests;
