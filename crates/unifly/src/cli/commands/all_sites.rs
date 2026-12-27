//! `--all-sites`: one read, answered by every console a Site Manager key sees.
//!
//! Consoles are told apart by host ID. Their Integration site IDs do not do:
//! two unrelated consoles can report the same UUID for their default site.

use std::future::Future;

use serde::Serialize;
use serde_json::Value;

use super::cloud;
use crate::cli::args::{GlobalOpts, OutputFormat};
use crate::cli::demo_fleet;
use crate::cli::error::CliError;
use crate::cli::output;

/// Reads that make sense on every console, beside those the demo fleet lists.
const READS: &[&str] = &[
    "devices pending",
    "firewall groups list",
    "stats device",
    "stats client",
    "traffic-lists list",
    "vpn health",
    "vpn servers",
    "vpn status",
    "vpn tunnels",
    "protect info",
    "protect nvr",
    "protect arm list",
    "protect cameras list",
    "protect sensors list",
    "protect lights list",
    "protect chimes list",
    "protect sirens list",
    "protect speakers list",
    "protect relays list",
    "protect viewers list",
    "protect liveviews list",
    "protect bridges list",
    "protect fobs list",
    "protect link-stations list",
    "protect alarm-hubs list",
];

/// Whether `path` may run on every console at once. An allowlist, so a new
/// command that writes is refused until someone decides otherwise.
pub fn supports(path: &str) -> bool {
    READS.contains(&path) || demo_fleet::SUPPORTED.contains(&path)
}

#[derive(Serialize)]
struct Console {
    id: String,
    name: String,
}

#[derive(Serialize)]
struct Answer {
    console: Console,
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

/// Run `read` once per console and print the answers together. `read` gets
/// the options that select the console. One that fails does not hide the
/// others, but the command still exits with an error.
#[allow(clippy::future_not_send)]
pub async fn handle<F, Fut>(path: &str, global: &GlobalOpts, read: F) -> Result<(), CliError>
where
    F: Fn(GlobalOpts) -> Fut,
    Fut: Future<Output = Result<(), CliError>>,
{
    if !supports(path) {
        return Err(CliError::Validation {
            field: "all-sites".into(),
            reason: format!(
                "`{path}` cannot run on every console. --all-sites is for reads; \
                 pick one console with a profile (-p)"
            ),
        });
    }
    let hosts = cloud::build_site_manager_client(global)?
        .list_hosts()
        .await
        .map_err(cloud::api_error)?;
    if hosts.is_empty() {
        return Err(CliError::Validation {
            field: "all-sites".into(),
            reason: "no cloud consoles are accessible with the current API key".into(),
        });
    }

    let mut answers = Vec::with_capacity(hosts.len());
    for host in hosts {
        let mut selected = global.clone();
        selected.host_id = Some(host.id.clone());
        selected.all_sites = false;
        if is_structured(&global.output) {
            selected.output = OutputFormat::JsonCompact;
        }
        let console = Console {
            name: host.display_name(),
            id: host.id,
        };
        if !global.quiet {
            eprintln!("Reading {}...", console.name);
        }
        let (result, printed) = output::captured(read(selected)).await;
        answers.push((console, result, printed));
    }

    let labels: Vec<String> = answers
        .iter()
        .map(|(console, ..)| label(console, answers.iter().map(|(other, ..)| other)))
        .collect();
    let failed: Vec<String> = answers
        .iter()
        .zip(&labels)
        .filter_map(|((_, result, _), label)| {
            let error = result.as_ref().err()?;
            Some(format!("{label}: {error}"))
        })
        .collect();
    let total = answers.len();
    let rendered = render(answers, &labels, global);
    output::print_output(&rendered, global.quiet)?;

    if failed.is_empty() {
        return Ok(());
    }
    Err(CliError::ApiError {
        code: "all_sites".into(),
        message: format!(
            "{} of {total} consoles failed: {}",
            failed.len(),
            failed.join("; ")
        ),
        request_id: None,
    })
}

/// A console's name, with its ID when another console has the same name.
fn label<'a>(console: &Console, all: impl Iterator<Item = &'a Console>) -> String {
    if all.filter(|other| other.name == console.name).count() > 1 {
        format!("{} ({})", console.name, console.id)
    } else {
        console.name.clone()
    }
}

/// JSON and YAML runs are collected as JSON, then printed as one document.
fn is_structured(format: &OutputFormat) -> bool {
    matches!(
        format,
        OutputFormat::Json | OutputFormat::JsonCompact | OutputFormat::Yaml
    )
}

/// Every console's answer in one text: a heading each, one document, or
/// lines that start with the console ID.
fn render(
    answers: Vec<(Console, Result<(), CliError>, String)>,
    labels: &[String],
    global: &GlobalOpts,
) -> String {
    if is_structured(&global.output) {
        let answers: Vec<Answer> = answers
            .into_iter()
            .map(|(console, result, printed)| Answer {
                console,
                ok: result.is_ok(),
                data: result
                    .is_ok()
                    .then(|| serde_json::from_str(&printed).unwrap_or(Value::String(printed))),
                error: result.err().map(|error| error.to_string()),
            })
            .collect();
        output::render_single(
            &global.output,
            &answers,
            |_| String::new(),
            |_| String::new(),
        )
    } else if matches!(global.output, OutputFormat::Plain) {
        answers
            .iter()
            .flat_map(|(console, _, printed)| {
                printed
                    .lines()
                    .map(move |line| format!("{}\t{line}", console.id))
            })
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        let painter = output::Painter::new(global);
        answers
            .iter()
            .zip(labels)
            .map(|((_, result, printed), label)| {
                let body = match result {
                    Ok(()) => printed.trim_end().to_owned(),
                    Err(error) => painter.error(&format!("failed: {error}")),
                };
                format!("{}\n{body}", painter.keyword(label))
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    }
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;
    use crate::cli::args::Cli;

    #[test]
    fn every_read_is_a_real_command() {
        let root = Cli::command();
        for path in READS {
            let mut command = &root;
            for part in path.split(' ') {
                command = command
                    .find_subcommand(part)
                    .unwrap_or_else(|| panic!("`{path}` is not a command"));
            }
        }
    }

    #[test]
    fn writes_are_refused() {
        for path in [
            "networks create",
            "devices restart",
            "system reboot",
            "protect cameras set",
            "protect api",
            "api",
        ] {
            assert!(!supports(path), "{path}");
        }
    }
}
