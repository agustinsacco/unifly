use clap::{CommandFactory, FromArgMatches};

use super::*;
use crate::cli::args::Cli;
use crate::cli::contract::{self, CONTRACTS};

/// The least each command needs to parse, by its last word or its path.
fn arguments(path: &str) -> &'static str {
    match path {
        "api" | "protect api" => "x --method post",
        "acl create" => "--name x --rule-type ipv4 --action block",
        "acl update" => "550e8400-e29b-41d4-a716-446655440000",
        "acl reorder" => "--set a",
        "admin invite" => "--name x --email x@example.invalid",
        "admin update" => "x --role admin",
        "alarms archive-all"
        | "devices speedtest"
        | "dpi enable"
        | "dpi disable"
        | "system backup create"
        | "system reboot"
        | "system poweroff"
        | "protect arm enable"
        | "protect arm disable" => "",
        "clients authorize" => "x --minutes 5",
        "clients set-ip" => "x --ip 192.0.2.2",
        "devices port-cycle" => "x 1",
        "devices port-set" => "x 1 --name y",
        "dns create" => "--record-type a --domain x.invalid --value 192.0.2.2",
        "dns update" => "x --ttl 60",
        "firewall policies create" => "--name x --action block --source-zone a --dest-zone b",
        "firewall policies reorder" => "--source-zone a --dest-zone b --set c",
        "firewall zones create" | "firewall groups create" | "sites create" => "--name x",
        "hotspot create" => "--name x --minutes 5",
        "hotspot purge" | "hotspot guests end-matching" => "--filter x",
        "nat policies create" => "--name x --type masquerade",
        "networks create" => "--name x --management gateway",
        "protect cameras ptz" => "x goto 1",
        "settings set" => "dpi enabled true",
        "traffic-lists create" => "--name x --list-type ports --items 80",
        "vpn settings set" => "teleport --enabled false",
        "vpn settings patch" => "teleport -F file.json",
        "vpn site-to-site create" | "vpn remote-access create" | "vpn clients create" => {
            "-F file.json"
        }
        "vpn peers update" => "x y -F file.json",
        "vpn peers delete" => "x y",
        "vpn peers create"
        | "vpn site-to-site update"
        | "vpn remote-access update"
        | "vpn clients update" => "x -F file.json",
        "wifi create" => "--name x --network y",
        path if path.starts_with("protect ") => "x --data {}",
        _ => "x",
    }
}

fn parse(line: &str) -> (GlobalOpts, Effect) {
    let matches = Cli::command()
        .mut_args(|arg| arg.env(None::<&str>))
        .try_get_matches_from(line.split_whitespace())
        .unwrap_or_else(|error| panic!("{line}: {error}"));
    let global = Cli::from_arg_matches(&matches).expect("matches").global;
    (global, contract::effect(&matches))
}

fn config(source: &str) -> Config {
    toml::from_str(source).expect("fixture")
}

fn is_refused(result: &Result<(), CliError>) -> bool {
    matches!(result, Err(error @ CliError::ReadOnly { .. }) if error.exit_code() == 5)
}

#[test]
fn every_command_that_writes_to_a_console_is_refused_without_reading_the_config() {
    let mut checked = 0;
    for contract in CONTRACTS {
        if contract.effect != Effect::Console {
            continue;
        }
        let path = contract.command;
        let line = format!("unifly --read-only {path} {}", arguments(path));
        let (global, effect) = parse(&line);
        let result = check(path, effect, &global, || panic!("{path} read the config"));
        assert!(is_refused(&result), "{path}: {result:?}");
        checked += 1;
    }
    assert!(checked > 90, "only {checked} commands checked");
}

#[test]
fn reads_and_local_changes_still_run() {
    for contract in CONTRACTS {
        if contract.effect == Effect::Console {
            continue;
        }
        let (mut global, _) = parse("unifly doctor");
        global.read_only = Some(true);
        let result = check(contract.command, contract.effect, &global, || {
            panic!("{} read the config", contract.command)
        });
        assert!(result.is_ok(), "{}", contract.command);
    }
}

#[test]
fn any_source_turns_it_on_and_none_turns_another_off() {
    let guarded = "[profiles.default]\nread_only = true\n[profiles.other]\n";
    let run = |flags: &str, variable: Option<&str>, source: &str| {
        let (mut global, effect) = parse(&format!("unifly {flags} system reboot"));
        honor_environment(&mut global, variable.map(OsStr::new));
        is_refused(&check("system reboot", effect, &global, || {
            Ok(config(source))
        }))
    };
    assert!(!run("", None, ""), "off by default");
    assert!(run("--read-only", None, ""));
    assert!(run("--read-only=yes", None, ""));
    assert!(run("", Some("1"), ""));
    assert!(run("--read-only=false", Some("true"), ""));
    assert!(run("--read-only=false", Some("maybe"), ""));
    assert!(!run("--read-only=false", Some("off"), ""));
    assert!(run("", None, guarded));
    assert!(run("--read-only=false", Some("false"), guarded));
    assert!(!run("-p other", None, guarded), "another profile");
}

#[test]
fn a_config_that_cannot_be_loaded_does_not_lift_the_flag() {
    let broken = || Err(ConfigError::Io(std::io::Error::other("broken")));
    let (global, effect) = parse("unifly --read-only system reboot");
    assert!(is_refused(&check("system reboot", effect, &global, broken)));
}
