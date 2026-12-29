use std::collections::BTreeSet;

use clap::CommandFactory;

use super::*;
use crate::cli::demo_fleet;

fn effect_of(line: &str) -> Effect {
    let matches = Cli::command()
        .mut_args(|arg| arg.env(None::<&str>))
        .try_get_matches_from(line.split(' '))
        .unwrap_or_else(|error| panic!("{line}: {error}"));
    effect(&matches)
}

#[test]
fn every_command_has_one_record_and_every_record_a_command() {
    let commands: BTreeSet<String> = command_paths().into_iter().collect();
    let records: BTreeSet<String> = CONTRACTS.iter().map(|c| c.command.to_owned()).collect();
    assert_eq!(records.len(), CONTRACTS.len(), "a command has two records");
    let missing: Vec<_> = commands.difference(&records).collect();
    assert!(missing.is_empty(), "commands without a record: {missing:?}");
    let stale: Vec<_> = records.difference(&commands).collect();
    assert!(stale.is_empty(), "records that name no command: {stale:?}");
}

/// What `--all-sites` accepted before these records existed.
#[test]
fn all_sites_accepts_the_same_reads_as_before() {
    let extra = "devices pending|firewall groups list|stats device|stats client|\
        traffic-lists list|vpn health|vpn servers|vpn status|vpn tunnels|protect info|\
        protect nvr|protect arm list|protect cameras list|protect sensors list|\
        protect lights list|protect chimes list|protect sirens list|protect speakers list|\
        protect relays list|protect viewers list|protect liveviews list|protect bridges list|\
        protect fobs list|protect link-stations list|protect alarm-hubs list";
    let before: BTreeSet<&str> = extra
        .split('|')
        .chain(demo_fleet::SUPPORTED.iter().copied())
        .collect();
    let now: BTreeSet<&str> = CONTRACTS
        .iter()
        .filter(|contract| contract.all_sites)
        .map(|contract| contract.command)
        .collect();
    assert_eq!(now, before);
}

#[test]
fn no_command_that_writes_runs_on_every_console() {
    for contract in CONTRACTS {
        assert!(
            !contract.all_sites || contract.effect == Effect::Read,
            "{}",
            contract.command
        );
        assert!(
            !contract.disruptive || contract.effect != Effect::Read,
            "{} is disruptive but only reads",
            contract.command
        );
    }
}

#[test]
fn a_dry_run_flag_is_only_on_commands_that_write() {
    for path in command_paths() {
        let words: Vec<String> = path.split(' ').map(str::to_owned).collect();
        let shown = serde_json::to_value(schema(&Cli::command(), &words).expect("a command"))
            .expect("JSON");
        let shown = shown.get(0).unwrap_or(&shown).clone();
        assert_eq!(shown["command"], path.as_str());
        assert_ne!(shown["about"], "", "{path} has no description");
        if shown["dry_run"] == true {
            assert_eq!(shown["mutating"], true, "{path}");
        }
    }
}

#[test]
fn a_command_counts_as_a_write_only_in_its_write_form() {
    let zones = "unifly firewall policies reorder --source-zone a --dest-zone b";
    let port = "unifly devices port-set sw 3 --name x";
    let policy = "unifly firewall policies create --name x --action block --source-zone a \
                  --dest-zone b"
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    for (line, expected) in [
        ("unifly api x", Effect::Read),
        ("unifly api x --method get", Effect::Read),
        ("unifly api x --method post", Effect::Console),
        ("unifly protect api x", Effect::Read),
        ("unifly protect api x --method delete", Effect::Console),
        (zones, Effect::Read),
        (&format!("{zones} --get"), Effect::Read),
        (&format!("{zones} --set a,b"), Effect::Console),
        ("unifly acl reorder --get", Effect::Read),
        ("unifly acl reorder --set a", Effect::Console),
        (port, Effect::Console),
        (&format!("{port} --dry-run"), Effect::Read),
        (&policy, Effect::Console),
        (&format!("{policy} --dry-run"), Effect::Read),
        ("unifly config theme", Effect::Read),
        ("unifly config theme nord", Effect::Local),
        ("unifly skill", Effect::Read),
        ("unifly skill examples nat-masquerade.json", Effect::Read),
        ("unifly skill --install", Effect::Local),
        ("unifly protect cameras snapshot c1", Effect::Local),
        ("unifly protect cameras snapshot c1 --out -", Effect::Read),
        ("unifly protect cameras clip c1 --last-event", Effect::Local),
        (
            "unifly protect cameras clip c1 --last-event --out -",
            Effect::Read,
        ),
        ("unifly d ls", Effect::Read),
        ("unifly d restart sw", Effect::Console),
    ] {
        assert_eq!(effect_of(line), expected, "{line}");
    }
}

#[test]
fn a_path_selects_one_command_or_the_ones_below_a_group() {
    let root = Cli::command();
    let of = |path: &str| {
        let words: Vec<String> = path.split_whitespace().map(str::to_owned).collect();
        schema(&root, &words).map(|found| serde_json::to_value(found).expect("JSON"))
    };
    let all = of("").expect("all");
    assert_eq!(all.as_array().map(Vec::len), Some(CONTRACTS.len()));
    let one = of("fw policies create").expect("an alias");
    assert_eq!(one["command"], "firewall policies create");
    assert_eq!(one["mutating_unless"], serde_json::json!(["--dry-run"]));
    let group = of("firewall groups").expect("a group");
    assert_eq!(group.as_array().map(Vec::len), Some(5));
    let both = of("vpn servers").expect("runs and has subcommands");
    assert_eq!(both.as_array().map(Vec::len), Some(3));
    let error = of("firewall nope").expect_err("unknown");
    assert_eq!(error.exit_code(), 2);
}
