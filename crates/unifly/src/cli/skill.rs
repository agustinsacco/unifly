//! Offline, version-matched agent guidance shipped inside the CLI package.

use std::io::{self, Write};

use clap::CommandFactory;

use super::args::{Cli, SkillArgs, SkillTopic};
use super::error::CliError;

mod install;

const CORE: &str = include_str!("../../skill/core.md");
const SETUP: &str = include_str!("../../skill/setup.md");
const COMMANDS: &str = include_str!("../../skill/commands.md");
const CONCEPTS: &str = include_str!("../../skill/concepts.md");
const WORKFLOWS: &str = include_str!("../../skill/workflows.md");

/// The sections of [`COMMANDS`], by the command families each one covers. A
/// section with no family is about all of them.
const SECTIONS: &[(&str, &[&str])] = &[
    ("Files and writes", &[]),
    ("Devices and switch ports", &["devices"]),
    ("Clients and WiFi diagnostics", &["clients", "wifi"]),
    ("Networks", &["networks"]),
    ("WiFi", &["wifi"]),
    ("Firewall, NAT, and ACL", &["firewall", "nat", "acl"]),
    ("DNS and traffic lists", &["dns", "traffic-lists"]),
    ("Hotspot and guests", &["hotspot"]),
    ("Events, alarms, and stats", &["events", "alarms", "stats"]),
    ("System, sites, and admins", &["system", "sites", "admin"]),
    ("VPN", &["vpn"]),
    ("Site settings", &["settings"]),
    ("Cloud", &["cloud"]),
    ("Protect", &["protect"]),
    ("Release checks", &["check-update"]),
    ("Demo fleet", &[]),
];

macro_rules! examples {
    ($($name:literal),+ $(,)?) => {
        &[$(($name, include_str!(concat!("../../skill/examples/", $name)))),+]
    };
}

const EXAMPLES: &[(&str, &str)] = examples![
    "config.toml",
    "firewall-block-iot.json",
    "nat-masquerade.json",
    "nat-port-forward.json",
    "network-iot-vlan.json",
    "switch-ports.jsonc",
    "vpn-client-openvpn.json",
    "vpn-remote-access-wireguard.json",
    "vpn-site-to-site-ipsec.json",
    "vpn-wireguard-peer.json",
    "wifi-iot.json",
];

/// Print guidance, or install the discovery skill, without reading
/// configuration, credentials, or the network. A closed downstream pipe is
/// normal for documentation consumers such as `head`.
pub fn handle(args: &SkillArgs, quiet: bool) -> Result<(), CliError> {
    let output = &mut io::stdout().lock();
    let result = if args.install {
        install::run(args, quiet, output)
    } else {
        write_guide(args, output)
    };
    match result {
        Err(CliError::Io(error)) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        result => result,
    }
}

fn write_guide(args: &SkillArgs, output: &mut impl Write) -> Result<(), CliError> {
    if let Some(name) = &args.name {
        if args.topic == SkillTopic::Commands {
            return write_family(name, output);
        }
        if args.topic != SkillTopic::Examples {
            return Err(CliError::Validation {
                field: "NAME".into(),
                reason: "a name is only accepted with `unifly skill examples` or \
                         `unifly skill commands`"
                    .into(),
            });
        }
        let (_, content) = EXAMPLES
            .iter()
            .find(|(candidate, _)| candidate == name)
            .ok_or_else(|| CliError::Validation {
                field: "NAME".into(),
                reason: format!(
                    "unknown example '{name}'; run `unifly skill examples` to list names"
                ),
            })?;
        output.write_all(content.as_bytes())?;
        return Ok(());
    }

    writeln!(
        output,
        "# unifly {} agent guide\n",
        env!("CARGO_PKG_VERSION")
    )?;
    match args.topic {
        SkillTopic::Core => output.write_all(CORE.as_bytes())?,
        SkillTopic::Setup => output.write_all(SETUP.as_bytes())?,
        SkillTopic::Concepts => output.write_all(CONCEPTS.as_bytes())?,
        SkillTopic::Workflows => output.write_all(WORKFLOWS.as_bytes())?,
        SkillTopic::Commands => {
            output.write_all(COMMANDS.as_bytes())?;
            writeln!(output, "\n## Command inventory\n")?;
            writeln!(
                output,
                "Generated from this binary's command definitions. Run any path with `--help` for its flags, defaults, and accepted values.\n"
            )?;
            write_commands(&Cli::command(), "unifly", output)?;
        }
        SkillTopic::Examples => {
            writeln!(
                output,
                "Print a template with `unifly skill examples NAME`. To save it, redirect to a new file without overwriting existing configuration. Replace placeholders and inspect it before applying.\n"
            )?;
            for (name, _) in EXAMPLES {
                writeln!(output, "- `{name}`")?;
            }
        }
    }
    Ok(())
}

/// The notes and command paths of one family, so that a task about one does
/// not have to read them all.
fn write_family(name: &str, output: &mut impl Write) -> Result<(), CliError> {
    let root = Cli::command();
    let family = root
        .find_subcommand(name)
        .filter(|family| !family.is_hide_set())
        .ok_or_else(|| CliError::Validation {
            field: "NAME".into(),
            reason: format!(
                "'{name}' is not a command family; it is the first word of a command, \
                 such as `firewall`"
            ),
        })?;
    let mut notes = String::new();
    for (heading, families) in SECTIONS {
        if families.contains(&family.get_name()) {
            notes.push_str(section(heading));
        }
    }
    if !notes.is_empty() {
        writeln!(output, "{}\n", notes.trim_end())?;
    }
    writeln!(output, "## Command inventory\n")?;
    let path = format!("unifly {}", family.get_name());
    write!(output, "- `{path}`")?;
    if let Some(about) = family.get_about() {
        write!(output, ": {about}")?;
    }
    writeln!(output)?;
    write_commands(family, &path, output)?;
    writeln!(
        output,
        "\nFor payload files and which commands ask first, read \"Files and writes\" in \
         `unifly skill commands`. `unifly schema {}` says what each one changes.",
        family.get_name()
    )?;
    Ok(())
}

/// One `## ` section of [`COMMANDS`], heading included.
fn section(heading: &str) -> &'static str {
    let title = format!("## {heading}\n");
    let Some(start) = COMMANDS.find(&title) else {
        return "";
    };
    let body = &COMMANDS[start..];
    body[title.len()..]
        .find("\n## ")
        .map_or(body, |end| &body[..=title.len() + end])
}

fn write_commands(command: &clap::Command, path: &str, output: &mut impl Write) -> io::Result<()> {
    for child in command
        .get_subcommands()
        .filter(|child| !child.is_hide_set())
    {
        let child_path = format!("{path} {}", child.get_name());
        write!(output, "- `{child_path}`")?;
        if let Some(about) = child.get_about() {
            write!(output, ": {about}")?;
        }
        writeln!(output)?;
        write_commands(child, &child_path, output)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inventory_tracks_nested_commands_and_omits_hidden_entries() {
        let command = clap::Command::new("test")
            .subcommand(
                clap::Command::new("new-resource").subcommand(clap::Command::new("inspect")),
            )
            .subcommand(clap::Command::new("internal").hide(true));
        let mut output = Vec::new();
        write_commands(&command, "test", &mut output).expect("write inventory");
        assert_eq!(
            output,
            b"- `test new-resource`\n- `test new-resource inspect`\n"
        );
    }

    #[test]
    fn every_section_of_the_command_notes_is_registered() {
        let written: Vec<_> = COMMANDS
            .lines()
            .filter_map(|line| line.strip_prefix("## "))
            .collect();
        let registered: Vec<_> = SECTIONS.iter().map(|(heading, _)| *heading).collect();
        assert_eq!(written, registered);
        let root = Cli::command();
        for family in SECTIONS.iter().flat_map(|(_, families)| *families) {
            let found = root.find_subcommand(family).expect("a command");
            assert_eq!(found.get_name(), *family, "an alias hides the section");
        }
    }

    #[test]
    fn one_family_prints_its_own_notes_and_paths() {
        let print = |name: &str| {
            let mut output = Vec::new();
            write_family(name, &mut output).map(|()| String::from_utf8(output).expect("text"))
        };
        let firewall = print("fw").expect("an alias works");
        assert!(firewall.contains("## Firewall, NAT, and ACL"));
        assert!(firewall.contains("`unifly firewall policies create`"));
        assert!(!firewall.contains("## Protect") && !firewall.contains("`unifly vpn"));
        let clients = print("clients").expect("family");
        assert!(clients.contains("## Clients and WiFi") && !clients.contains("## Networks"));
        // One without notes still lists its paths.
        assert!(
            print("topology")
                .expect("family")
                .contains("`unifly topology`")
        );
        print("nosuch").expect_err("not a family");
    }

    #[test]
    fn every_packaged_example_is_registered() {
        let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("skill/examples");
        let mut actual: Vec<_> = std::fs::read_dir(directory)
            .expect("example directory")
            .map(|entry| {
                entry
                    .expect("example entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        actual.sort();
        let mut registered: Vec<_> = EXAMPLES
            .iter()
            .map(|(name, _)| (*name).to_owned())
            .collect();
        registered.sort();
        assert_eq!(actual, registered);
    }
}
