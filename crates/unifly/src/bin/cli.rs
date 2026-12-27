//! `unifly` — kubectl-style CLI for managing UniFi Network controllers.

use std::io::Write as _;

use clap::parser::ValueSource;
use clap::{CommandFactory, FromArgMatches, Parser, ValueEnum};
use tracing_subscriber::EnvFilter;

use unifly::cli::args::{Cli, Command, ConfigCommand, EventsCommand, GlobalOpts};
use unifly::cli::contract::{self, Effect};
use unifly::cli::demo_fleet::{self, DemoSwitch};
use unifly::cli::error::{CliError, CredentialSource};
use unifly::cli::terminal_text::colors_only;
use unifly::cli::{commands, json_error, notes, read_only, updates};
use unifly::config::resolve;

use unifly_api::Controller;

/// Parses the CLI, then builds the runtime by hand rather than using
/// `#[tokio::main]`, so the worker-thread count can depend on the command.
fn main() {
    let argv: Vec<_> = std::env::args_os().collect();
    let matches = Cli::command()
        .try_get_matches_from(&argv)
        .unwrap_or_else(|err| refuse_usage(&err, &argv));
    let command_path = demo_fleet::command_path(&matches);
    let effect = contract::effect(&matches);
    let mut cli = Cli::from_arg_matches(&matches).unwrap_or_else(|err| refuse_usage(&err, &argv));
    read_only::honor_environment(
        &mut cli.global,
        std::env::var_os(read_only::VARIABLE).as_deref(),
    );
    hold_notes(&cli);
    let unset = UnsetOptions {
        output: matches.value_source("output") == Some(ValueSource::DefaultValue),
        color: matches.value_source("color") == Some(ValueSource::DefaultValue),
    };

    // Asked for by flag, the demo fleet is no surprise. From an environment
    // someone else set, its data passes for the real network's.
    if matches.value_source("demo_fleet") == Some(ValueSource::EnvVariable)
        && cli.global.demo_fleet
        && !cli.global.quiet
    {
        notes::note(format_args!(
            "note: UNIFI_DEMO_FLEET is set, so this is synthetic data, not your network"
        ));
    }

    let runtime = match build_runtime(worker_threads_for(&cli.command)) {
        Ok(runtime) => runtime,
        Err(err) => {
            let _ = writeln!(std::io::stderr(), "failed to start async runtime: {err}");
            std::process::exit(1);
        }
    };

    let ready = apply_output_defaults(&mut cli, &unset);
    let ready = ready.and_then(|()| match &cli.global.controller {
        Some(url)
            if matches.value_source("controller") == Some(ValueSource::EnvVariable)
                && commands::config_cmd::is_unattended_setup(&cli.command) =>
        {
            commands::config_cmd::refuse_server_from_environment(url)
        }
        _ => Ok(()),
    });
    hold_notes(&cli);
    let format = cli.global.output.clone();
    if let Err(err) = ready.and_then(|()| runtime.block_on(run(cli, &command_path, effect))) {
        let code = err.exit_code();
        // Not eprintln!, which panics once the terminal window is gone.
        let _ = if json_error::is_json(&format) {
            notes::discard();
            let object = json_error::render(&err, effect, &format);
            writeln!(std::io::stderr(), "{object}")
        } else {
            let read_first = json_error::read_first(&err, effect).unwrap_or_default();
            let report = format!("{:?}", miette::Report::new(err));
            let report = json_error::conceal(&colors_only(&report));
            writeln!(std::io::stderr(), "{report}{read_first}")
        };
        std::process::exit(code);
    }
    notes::release();
}

/// Exit on a command line clap refused: as a JSON object when it asks for
/// JSON, else the way clap does. `--help` and `--version` always go to clap.
fn refuse_usage(err: &clap::Error, argv: &[std::ffi::OsString]) -> ! {
    let Some(object) = json_error::render_usage(err, argv) else {
        err.exit();
    };
    let _ = writeln!(std::io::stderr(), "{object}");
    std::process::exit(err.exit_code());
}

/// Keep notes off stderr until the command has worked, when a failure is to
/// be one JSON object there. Not for a command someone sits in front of or
/// that streams until it is stopped.
fn hold_notes(cli: &Cli) {
    let live = match &cli.command {
        Command::Config(args) => {
            matches!(
                args.command,
                ConfigCommand::Init
                    | ConfigCommand::CloudSetup(_)
                    | ConfigCommand::SetPassword { .. }
            ) && !commands::config_cmd::is_unattended_setup(&cli.command)
        }
        Command::Events(args) => matches!(args.command, EventsCommand::Watch { .. }),
        #[cfg(feature = "tui")]
        Command::Tui(_) => true,
        _ => false,
    };
    if json_error::is_json(&cli.global.output) && !live {
        notes::hold();
    }
}

/// Which output options neither a flag nor the environment set.
struct UnsetOptions {
    output: bool,
    color: bool,
}

/// Fill output options left unset from `[defaults]` in the config. Commands
/// that promise not to read the config keep the built-in values, and a
/// config that fails to load is left for the command itself to report.
fn apply_output_defaults(cli: &mut Cli, unset: &UnsetOptions) -> Result<(), CliError> {
    let reads_config = !matches!(
        cli.command,
        Command::Skill(_) | Command::Schema(_) | Command::Completions(_) | Command::CheckUpdate
    );
    if cli.global.demo_fleet || !reads_config {
        return Ok(());
    }
    let Ok(cfg) = resolve::load_config() else {
        return Ok(());
    };
    if unset.output {
        cli.global.output = default_value("output", &cfg.defaults.output)?;
    }
    if unset.color {
        cli.global.color = default_value("color", &cfg.defaults.color)?;
    }
    Ok(())
}

/// Parse one `[defaults]` value the way its flag would be parsed.
fn default_value<T: ValueEnum>(key: &str, value: &str) -> Result<T, CliError> {
    T::from_str(value, true).map_err(|_| {
        let choices: Vec<_> = T::value_variants()
            .iter()
            .filter_map(|choice| Some(choice.to_possible_value()?.get_name().to_owned()))
            .collect();
        CliError::Validation {
            field: format!("defaults.{key}"),
            reason: format!("'{value}' is not one of: {}", choices.join(", ")),
        }
    })
}

/// Pick the tokio worker-thread count for a command.
///
/// Tokio's default is one worker per core, which on a many-core machine
/// means dozens of idle threads and, with glibc malloc, one heap arena per
/// thread that touched the allocator. Every path in unifly is I/O bound and
/// nothing blocks the runtime, so the TUI runs on a single worker and the
/// CLI on two.
fn worker_threads_for(command: &Command) -> usize {
    match command {
        #[cfg(feature = "tui")]
        Command::Tui(_) => 1,
        _ => 2,
    }
}

/// Build the tokio runtime with an explicit worker count; see
/// [`worker_threads_for`] for why the default is not one-per-core.
fn build_runtime(worker_threads: usize) -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(worker_threads)
        .thread_name("unifly-rt")
        .enable_all()
        .build()
}

fn init_tracing(verbosity: u8) {
    let filter = match verbosity {
        0 => "warn",
        1 => "info",
        2 => "debug",
        _ => "trace",
    };

    let chosen = EnvFilter::try_from_default_env();
    // Logs someone asked for are shown as they come. The default warnings
    // are notes like any other.
    let live = verbosity > 0 || chosen.is_ok();

    tracing_subscriber::fmt()
        // It reports a failed write with `eprintln!`, which panics when
        // stderr is what failed.
        .log_internal_errors(false)
        .with_env_filter(chosen.unwrap_or_else(|_| EnvFilter::new(filter)))
        .with_writer(move || -> Box<dyn std::io::Write> {
            if live {
                Box::new(std::io::stderr())
            } else {
                Box::new(notes::LogWriter)
            }
        })
        .with_target(false)
        .init();
}

#[allow(clippy::future_not_send)]
async fn run(cli: Cli, command_path: &str, effect: Effect) -> Result<(), CliError> {
    read_only::check(command_path, effect, &cli.global, resolve::load_config)?;
    // Refuse before anything reads config, the keyring, or the network.
    if cli.global.demo_fleet
        && !demo_fleet::supports(command_path)
        && !demo_fleet::previews(&cli.command)
    {
        return Err(demo_fleet::refuse(command_path));
    }
    // Demo mode comes from the flag, UNIFI_DEMO, or `[demo] enabled` in the
    // config; the config is read only for commands that would refuse it. A
    // config that fails to load cannot switch it on: the command reports the
    // load error itself.
    if !demo_fleet::honors_demo(command_path, cli.global.demo_fleet) {
        if cli.global.demo {
            return Err(demo_fleet::refuse_demo(command_path, &DemoSwitch::Flag));
        }
        if resolve::load_config().is_ok_and(|cfg| cfg.demo.enabled) {
            let file = unifly::config::config_path();
            return Err(demo_fleet::refuse_demo(
                command_path,
                &DemoSwitch::ConfigFile(file),
            ));
        }
    }

    let Cli { global, command } = cli;
    let brings_its_key = commands::config_cmd::is_unattended_setup(&command);
    let result = if global.all_sites {
        Box::pin(run_on_all_sites(&global, command_path)).await
    } else {
        Box::pin(run_command(command, &global, command_path)).await
    };
    if brings_its_key {
        return result;
    }
    result.map_err(|err| explain_credentials(err, &global))
}

/// Answer one read from every console. Commands are consumed when they run,
/// so each console parses the same arguments again.
#[allow(clippy::future_not_send)]
async fn run_on_all_sites(global: &GlobalOpts, command_path: &str) -> Result<(), CliError> {
    init_tracing(global.verbose);
    commands::all_sites::handle(command_path, global, |selected| {
        Box::pin(async move {
            match Cli::parse().command {
                Command::Protect(args) => commands::protect::handle(args, &selected).await,
                command => run_on_controller(command, &selected, command_path, false).await,
            }
        })
    })
    .await
}

#[allow(clippy::future_not_send)]
async fn run_command(
    command: Command,
    global: &GlobalOpts,
    command_path: &str,
) -> Result<(), CliError> {
    match command {
        Command::CheckUpdate => updates::handle(global).await,

        Command::Doctor => commands::doctor::handle(global).await,

        Command::Schema(args) => commands::schema::handle(&args, global),

        Command::Skill(args) => unifly::cli::skill::handle(&args, global.quiet),

        Command::Cloud(args) => {
            if !matches!(args.command, unifly::cli::args::CloudCommand::Whoami) {
                init_tracing(global.verbose);
            }
            commands::cloud::handle(args, global).await
        }

        Command::Protect(args) => {
            init_tracing(global.verbose);
            commands::protect::handle(args, global).await
        }

        Command::Config(args) => {
            if matches!(&args.command, ConfigCommand::CloudSetup(_)) {
                init_tracing(global.verbose);
            }
            commands::config_cmd::handle(args, global).await
        }

        Command::Completions(args) => {
            use clap::CommandFactory;
            use clap_complete::generate;

            let mut cmd = Cli::command();
            // Written whole: `generate` panics when its writer fails.
            let mut script = Vec::new();
            generate(args.shell, &mut cmd, "unifly", &mut script);
            unifly::cli::output::write_stdout(&String::from_utf8_lossy(&script))?;
            Ok(())
        }

        #[cfg(feature = "tui")]
        Command::Tui(args) => unifly::tui::launch(global, args).await.map_err(|e| {
            match e.downcast::<unifly::config::ConfigError>() {
                Ok(error) => CliError::from(error),
                Err(e) => CliError::ApiError {
                    code: "tui".into(),
                    message: e.to_string(),
                    request_id: None,
                },
            }
        }),

        cmd => {
            init_tracing(global.verbose);
            run_on_controller(cmd, global, command_path, true).await
        }
    }
}

/// Connect to one controller, run `cmd` against it, and disconnect.
#[allow(clippy::future_not_send)]
async fn run_on_controller(
    cmd: Command,
    global: &GlobalOpts,
    command_path: &str,
    check_updates: bool,
) -> Result<(), CliError> {
    let controller = if global.demo_fleet {
        demo_fleet::controller(global)
    } else {
        let mut controller_config = build_controller_config(global).await?;
        commands::util::require_http_url(controller_config.url.as_str())?;
        controller_config.websocket_enabled = command_uses_websocket(&cmd);
        if !controller_config.websocket_enabled {
            // One answer needs no polling, which would outlast a throttled read.
            controller_config.polling_interval_secs = 0;
        }
        Controller::new(controller_config)
    };
    let check = (check_updates && updates::enabled(global)).then(|| updates::background(false));
    if command_needs_initial_refresh(&cmd)
        && !matches!(
            command_path,
            "vpn health"
                | "firewall audit"
                | "firewall policies list"
                | "firewall policies get"
                | "firewall zones list"
                | "firewall zones get"
                | "firewall groups list"
                | "firewall groups get"
        )
    {
        controller
            .connect_inventory()
            .await
            .map_err(CliError::from)?;
    } else {
        controller
            .connect_lightweight()
            .await
            .map_err(CliError::from)?;
    }
    for warning in controller.take_warnings().await {
        if !global.quiet {
            notes::note(format_args!("warning: {warning}"));
        }
    }

    tracing::debug!(command = command_path, "dispatching command");
    let result = commands::dispatch(cmd, &controller, global).await;
    json_error::note_write_sent(controller.write_sent().await);

    controller.disconnect().await;
    // Never wait for GitHub or interrupt a confirmation prompt.
    if result.is_ok()
        && let Some(mut task) = check
        && let Ok(notice) = task.try_recv()
    {
        notes::note(format_args!("{}", notice.message()));
        notice.shown();
    }
    result
}

/// Fit credential hints to the command's actual source of credentials:
/// an explicit `--api-key`, or the profile it ran with and that profile's
/// auth mode. The config is only read on these failure paths, and never for
/// the demo fleet, which keeps its promise not to open the config file.
fn explain_credentials(err: CliError, global: &GlobalOpts) -> CliError {
    if global.demo_fleet {
        return err;
    }
    match err {
        CliError::AuthFailed { .. } if global.api_key.is_some() => {
            err.with_credential_source(CredentialSource::ApiKeyFlag)
        }
        CliError::AuthFailed { .. } => {
            let Ok(cfg) = resolve::load_config() else {
                return err;
            };
            let name = resolve::active_profile_name(global, &cfg);
            let Some(profile) = cfg.profiles.get(&name) else {
                return err;
            };
            // A variable that is set wins over the file, so the file is not
            // what was rejected.
            let from_variable = profile
                .api_key_env
                .as_ref()
                .is_some_and(|variable| std::env::var_os(variable).is_some());
            let source = match &profile.api_key_file {
                Some(file)
                    if !from_variable
                        && matches!(profile.auth_mode.as_str(), "integration" | "cloud") =>
                {
                    CredentialSource::KeyFile(file)
                }
                _ => CredentialSource::Profile(&name),
            };
            err.with_credential_source(source)
        }
        CliError::NoCredentials {
            profile: Some(name),
            ..
        } => {
            let cfg = resolve::load_config().ok();
            let profile = cfg.as_ref().and_then(|cfg| cfg.profiles.get(&name));
            let has_username = profile.is_some_and(|p| p.username.is_some())
                || std::env::var_os("UNIFI_USERNAME").is_some();
            CliError::profile_missing_credentials(
                &name,
                profile.map(|p| p.auth_mode.as_str()),
                has_username,
            )
        }
        other => other,
    }
}

fn command_uses_websocket(command: &Command) -> bool {
    matches!(
        command,
        Command::Events(args) if matches!(args.command, EventsCommand::Watch { .. })
    )
}

fn command_needs_initial_refresh(command: &Command) -> bool {
    match command {
        Command::System(_)
        | Command::Alarms(_)
        | Command::Api(_)
        | Command::Dns(_)
        | Command::Hotspot(_)
        | Command::Acl(_)
        | Command::Nat(_)
        | Command::TrafficLists(_) => false,
        Command::Events(args) => !matches!(args.command, EventsCommand::List { .. }),
        _ => true,
    }
}

async fn build_controller_config(
    global: &GlobalOpts,
) -> Result<unifly_api::ControllerConfig, CliError> {
    let cfg = resolve::load_config()?;
    build_controller_config_from(global, &cfg).await
}

async fn build_controller_config_from(
    global: &GlobalOpts,
    cfg: &unifly::config::Config,
) -> Result<unifly_api::ControllerConfig, CliError> {
    resolve::resolve_startup(cfg, global, unifly::config::ConnectionUsage::Command).await
}

#[cfg(test)]
mod tests {
    use super::{command_needs_initial_refresh, command_uses_websocket};
    use unifly::cli::args::{
        BackupArgs, BackupCommand, Command, EventsArgs, EventsCommand, SystemArgs, SystemCommand,
    };
    use unifly::config::resolve::controller_points_to_cloud;

    #[tokio::test]
    async fn cloud_flags_do_not_send_a_key_to_the_saved_lan_controller() {
        use clap::{CommandFactory, FromArgMatches};
        use unifly::cli::args::Cli;
        use unifly::config::Config;
        let lan = wiremock::MockServer::start().await;
        let mut cfg = toml::from_str::<Config>(&format!(
            "[profiles.default]\ncontroller = '{}'\nauth_mode = 'session'\n\
             username = 'saved-user'\npassword = 'saved-password'\n",
            lan.uri()
        ))
        .expect("fixture");
        for mode in ["integration", "session", "legacy", "hybrid", "cloud"] {
            let profile = cfg.profiles.get_mut("default").expect("profile");
            profile.auth_mode = mode.into();
            profile.controller = if mode == "cloud" {
                "https://saved-cloud.invalid".into()
            } else {
                lan.uri()
            };
            for custom in [false, true] {
                let mut argv = vec![
                    "unifly",
                    "--api-key",
                    "one-shot-key",
                    "--host-id",
                    "console",
                ];
                if custom {
                    argv.extend(["--controller", "https://custom-cloud.invalid"]);
                }
                argv.extend(["system", "info"]);
                let matches = Cli::command()
                    .mut_args(|arg| arg.env(None::<&str>))
                    .try_get_matches_from(argv)
                    .expect("flags");
                let flags = Cli::from_arg_matches(&matches).expect("flags").global;
                let resolved = super::build_controller_config_from(&flags, &cfg)
                    .await
                    .expect("cloud");
                let expected = if custom {
                    "https://custom-cloud.invalid/"
                } else if mode == "cloud" {
                    "https://saved-cloud.invalid/"
                } else {
                    "https://api.ui.com/"
                };
                assert_eq!(resolved.url.as_str(), expected, "saved {mode}");
                assert!(matches!(
                    resolved.auth,
                    unifly_api::AuthCredentials::Cloud { .. }
                ));
            }
        }
        assert!(lan.received_requests().await.expect("requests").is_empty());
    }

    #[test]
    fn only_events_watch_enables_websocket() {
        let watch = Command::Events(EventsArgs {
            command: EventsCommand::Watch { types: None },
        });
        let list = Command::Events(EventsArgs {
            command: EventsCommand::List {
                limit: 100,
                all: false,
                within: 24,
                include_firewall: false,
            },
        });

        assert!(command_uses_websocket(&watch));
        assert!(!command_uses_websocket(&list));
        assert!(!command_needs_initial_refresh(&list));
    }

    #[test]
    fn system_commands_skip_initial_refresh() {
        let info = Command::System(SystemArgs {
            command: SystemCommand::Info,
        });
        let sysinfo = Command::System(SystemArgs {
            command: SystemCommand::Sysinfo,
        });
        let backup = Command::System(SystemArgs {
            command: SystemCommand::Backup(BackupArgs {
                command: BackupCommand::List,
            }),
        });

        assert!(!command_needs_initial_refresh(&info));
        assert!(!command_needs_initial_refresh(&sysinfo));
        assert!(!command_needs_initial_refresh(&backup));
    }

    #[test]
    fn insecure_reads_boolish_values_and_keeps_its_tri_state() {
        use clap::{CommandFactory, FromArgMatches};
        use unifly::cli::args::Cli;

        let parse = |flag: &str| {
            let matches = Cli::command()
                .mut_args(|arg| arg.env(None::<&str>))
                .try_get_matches_from(["unifly", flag, "devices", "list"])
                .expect("valid arguments");
            Cli::from_arg_matches(&matches)
                .expect("valid arguments")
                .global
                .insecure
        };
        for (flag, expected) in [
            ("-k", Some(true)),
            ("--insecure", Some(true)),
            ("--insecure=1", Some(true)),
            ("--insecure=yes", Some(true)),
            ("--insecure=0", Some(false)),
            ("--insecure=false", Some(false)),
            ("--insecure=off", Some(false)),
        ] {
            assert_eq!(parse(flag), expected, "{flag}");
        }
    }

    #[test]
    fn api_ui_url_is_detected_as_cloud() {
        assert!(controller_points_to_cloud(Some("https://api.ui.com")));
        assert!(!controller_points_to_cloud(Some("https://192.168.1.1")));
        assert!(!controller_points_to_cloud(None));
    }
}
