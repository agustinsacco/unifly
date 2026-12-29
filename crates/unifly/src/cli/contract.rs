//! What each command does to the network and to this machine.
//!
//! One record per command, reviewed by hand against its handler, because
//! neither a name nor a clap definition says whether a command writes. The
//! read-only guard, `--all-sites`, JSON errors, and `unifly schema` all
//! read this table, so they cannot disagree.

use clap::ArgMatches;
use serde::Serialize;

use super::args::{ApiMethod, Cli};
use super::error::CliError;

/// What a command can change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// Nothing.
    Read,
    /// Files or the keyring on this machine, and no console.
    Local,
    /// A console.
    Console,
    /// A console, by what the user does after launch. The connection
    /// refuses those writes itself, so read-only mode still opens it.
    Dashboard,
}

/// The one API a command cannot work without.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Needs {
    /// Any connection will do, or none is used.
    Any,
    Integration,
    Session,
    SiteManager,
    Protect,
}

/// The arguments with which a command that writes only reads. `--dry-run`
/// is not listed: it comes from the command's own flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReadForm {
    MethodGet,
    WithoutSet,
    WithoutName,
    WithoutInstall,
    OutToStdout,
}

impl ReadForm {
    const fn describe(self) -> &'static str {
        match self {
            Self::MethodGet => "--method get, the default",
            Self::WithoutSet => "--set is left out",
            Self::WithoutName => "NAME is left out",
            Self::WithoutInstall => "--install is left out",
            Self::OutToStdout => "--out -",
        }
    }

    fn applies(self, args: &ArgMatches) -> bool {
        match self {
            Self::MethodGet => matches!(args.get_one("method"), Some(ApiMethod::Get)),
            Self::WithoutSet => !args.contains_id("set"),
            Self::WithoutName => !args.contains_id("name"),
            Self::WithoutInstall => !args.get_flag("install"),
            Self::OutToStdout => args
                .get_one::<std::path::PathBuf>("out")
                .is_some_and(|file| file.as_os_str() == "-"),
        }
    }
}

/// The record of one command.
#[derive(Debug, Clone, Copy)]
pub struct Contract {
    pub command: &'static str,
    pub effect: Effect,
    /// Can drop clients or cut off access.
    pub disruptive: bool,
    /// Can run on every console with `--all-sites`.
    pub all_sites: bool,
    needs: Needs,
    confirms: bool,
    confirms_when: Option<&'static str>,
    reads: Option<ReadForm>,
}

impl Contract {
    const fn new(command: &'static str, effect: Effect, needs: Needs) -> Self {
        Self {
            command,
            effect,
            disruptive: false,
            all_sites: false,
            needs,
            confirms: false,
            confirms_when: None,
            reads: None,
        }
    }

    const fn disruptive(mut self) -> Self {
        self.disruptive = true;
        self
    }

    /// Asks before it runs, unless `--yes` is given.
    const fn confirms(mut self) -> Self {
        self.confirms = true;
        self
    }

    const fn confirms_when(mut self, when: &'static str) -> Self {
        self.confirms_when = Some(when);
        self.confirms()
    }

    const fn all_sites(mut self) -> Self {
        self.all_sites = true;
        self
    }

    const fn reads_if(mut self, form: ReadForm) -> Self {
        self.reads = Some(form);
        self
    }

    /// What this command changes when run with `args`.
    fn effect_of(&self, args: &ArgMatches) -> Effect {
        let previews = matches!(args.try_get_one("dry_run"), Ok(Some(true)));
        if previews || self.reads.is_some_and(|form| form.applies(args)) {
            Effect::Read
        } else {
            self.effect
        }
    }
}

const fn read(command: &'static str, needs: Needs) -> Contract {
    Contract::new(command, Effect::Read, needs)
}

const fn local(command: &'static str, needs: Needs) -> Contract {
    Contract::new(command, Effect::Local, needs)
}

const fn write(command: &'static str, needs: Needs) -> Contract {
    Contract::new(command, Effect::Console, needs)
}

const WIZARD: &str = "always; an interactive prompt that --yes does not answer";
const SETUP_WIZARD: &str = "only without flags, as an interactive prompt; any flag of its own \
                            means it never asks";
const HIDDEN_PROMPT: &str = "without --stdin, as an interactive prompt that --yes does not answer";

/// Every command that runs, in the order `--help` lists them.
#[rustfmt::skip]
pub const CONTRACTS: &[Contract] = {
    use Needs::{Any, Integration, Protect, Session, SiteManager};
    &[
        write("api", Any).disruptive().reads_if(ReadForm::MethodGet),

        read("acl list", Integration).all_sites(),
        read("acl get", Integration).all_sites(),
        write("acl create", Integration).disruptive(),
        write("acl update", Integration).disruptive(),
        write("acl delete", Integration).disruptive().confirms(),
        write("acl reorder", Integration).disruptive().reads_if(ReadForm::WithoutSet),

        read("admin list", Session),
        write("admin invite", Session),
        write("admin revoke", Session).disruptive().confirms(),
        write("admin update", Session).disruptive(),

        read("alarms list", Session).all_sites(),
        write("alarms archive", Session),
        write("alarms archive-all", Session).confirms(),

        read("check-update", Any),

        read("clients list", Any).all_sites(),
        read("clients find", Any).all_sites(),
        read("clients get", Any).all_sites(),
        read("clients diagnose", Session).all_sites(),
        read("clients roams", Session).all_sites(),
        read("clients wifi", Session).all_sites(),
        write("clients authorize", Session),
        write("clients unauthorize", Session).disruptive(),
        write("clients block", Any).disruptive(),
        write("clients unblock", Any),
        write("clients kick", Any).disruptive(),
        write("clients forget", Session).disruptive().confirms(),
        read("clients reservations", Session),
        write("clients set-ip", Session).disruptive(),
        write("clients remove-ip", Session).disruptive(),

        read("completions", Any),

        read("cloud whoami", SiteManager),
        read("cloud hosts", SiteManager),
        read("cloud hosts get", SiteManager),
        read("cloud sites", SiteManager),
        local("cloud switch", SiteManager),
        read("cloud devices", SiteManager),
        read("cloud isp", SiteManager),
        read("cloud isp query", SiteManager),
        read("cloud sdwan", SiteManager),
        read("cloud sdwan get", SiteManager),
        read("cloud sdwan status", SiteManager),

        local("config init", Any).confirms_when(WIZARD),
        local("config cloud-setup", SiteManager).confirms_when(SETUP_WIZARD),
        read("config show", Any),
        local("config set", Any),
        read("config profiles", Any),
        local("config use", Any),
        local("config theme", Any).reads_if(ReadForm::WithoutName),
        local("config set-password", Any).confirms_when(HIDDEN_PROMPT),

        read("countries", Integration),

        read("devices lags list", Integration),
        read("devices lags get", Integration),
        read("devices mc-lag-domains list", Integration),
        read("devices mc-lag-domains get", Integration),
        read("devices switch-stacks list", Integration),
        read("devices switch-stacks get", Integration),
        read("devices list", Any).all_sites(),
        read("devices get", Any).all_sites(),
        write("devices adopt", Any),
        write("devices remove", Integration).disruptive().confirms(),
        write("devices restart", Any).disruptive().confirms(),
        write("devices locate", Any),
        write("devices port-cycle", Integration).disruptive().confirms(),
        read("devices stats", Any).all_sites(),
        read("devices pending", Any).all_sites(),
        write("devices upgrade", Session).disruptive().confirms(),
        write("devices provision", Session).disruptive().confirms(),
        write("devices speedtest", Session),
        read("devices tags", Integration),
        read("devices ports", Session).all_sites(),
        read("devices ports-export", Session).all_sites(),
        write("devices port-set", Session).disruptive()
            .confirms_when("--from-file, --reset, or --mode trunk without --tagged-vlans"),

        read("doctor", Any),

        read("dns list", Integration).all_sites(),
        read("dns get", Integration).all_sites(),
        write("dns create", Integration).disruptive(),
        write("dns update", Integration).disruptive(),
        write("dns delete", Integration).disruptive().confirms(),

        read("dpi apps", Integration),
        read("dpi categories", Integration),
        read("dpi status", Session),
        write("dpi enable", Session),
        write("dpi disable", Session),

        read("events list", Session).all_sites(),
        read("events watch", Session),

        read("firewall audit", Integration).all_sites(),
        read("firewall policies list", Integration).all_sites(),
        read("firewall policies get", Integration).all_sites(),
        write("firewall policies create", Integration).disruptive(),
        write("firewall policies update", Integration).disruptive(),
        write("firewall policies patch", Integration).disruptive(),
        write("firewall policies delete", Integration).disruptive().confirms(),
        write("firewall policies reorder", Integration).disruptive().reads_if(ReadForm::WithoutSet),
        read("firewall zones list", Integration).all_sites(),
        read("firewall zones get", Integration).all_sites(),
        read("firewall zones refs", Integration).all_sites(),
        write("firewall zones create", Integration).disruptive(),
        write("firewall zones update", Integration).disruptive(),
        write("firewall zones delete", Integration).disruptive().confirms(),
        read("firewall groups list", Session).all_sites(),
        read("firewall groups get", Session),
        write("firewall groups create", Session),
        write("firewall groups update", Session).disruptive(),
        write("firewall groups delete", Session).disruptive().confirms(),

        read("hotspot guests list", Integration),
        read("hotspot guests get", Integration),
        write("hotspot guests end", Integration).disruptive().confirms(),
        write("hotspot guests end-matching", Integration).disruptive().confirms(),
        write("hotspot guests issue-password", Integration).disruptive().confirms(),
        write("hotspot guests revoke-password", Integration).disruptive().confirms(),
        read("hotspot list", Integration).all_sites(),
        read("hotspot get", Integration).all_sites(),
        write("hotspot create", Integration),
        write("hotspot delete", Integration).disruptive().confirms(),
        write("hotspot purge", Integration).disruptive().confirms(),

        read("nat policies list", Session).all_sites(),
        read("nat policies get", Session).all_sites(),
        write("nat policies create", Session).disruptive(),
        write("nat policies update", Session).disruptive(),
        write("nat policies delete", Session).disruptive().confirms(),

        read("networks list", Integration).all_sites(),
        read("networks get", Integration).all_sites(),
        write("networks create", Integration),
        write("networks update", Integration).disruptive(),
        write("networks delete", Integration).disruptive().confirms(),
        read("networks refs", Integration),

        read("protect info", Protect).all_sites(),
        read("protect nvr", Protect).all_sites(),
        read("protect cameras list", Protect).all_sites(),
        read("protect cameras get", Protect),
        local("protect cameras snapshot", Protect).reads_if(ReadForm::OutToStdout),
        local("protect cameras clip", Protect).reads_if(ReadForm::OutToStdout),
        write("protect cameras set", Protect),
        write("protect cameras ptz", Protect),
        read("protect sensors list", Protect).all_sites(),
        read("protect sensors get", Protect),
        write("protect sensors set", Protect),
        read("protect lights list", Protect).all_sites(),
        read("protect lights get", Protect),
        write("protect lights set", Protect),
        read("protect chimes list", Protect).all_sites(),
        read("protect chimes get", Protect),
        write("protect chimes set", Protect),
        read("protect sirens list", Protect).all_sites(),
        read("protect sirens get", Protect),
        write("protect sirens set", Protect),
        read("protect speakers list", Protect).all_sites(),
        read("protect speakers get", Protect),
        write("protect speakers set", Protect),
        read("protect relays list", Protect).all_sites(),
        read("protect relays get", Protect),
        write("protect relays set", Protect),
        read("protect viewers list", Protect).all_sites(),
        read("protect viewers get", Protect),
        write("protect viewers set", Protect),
        read("protect liveviews list", Protect).all_sites(),
        read("protect liveviews get", Protect),
        write("protect liveviews set", Protect),
        read("protect bridges list", Protect).all_sites(),
        read("protect bridges get", Protect),
        write("protect bridges set", Protect),
        read("protect fobs list", Protect).all_sites(),
        read("protect fobs get", Protect),
        write("protect fobs set", Protect),
        read("protect link-stations list", Protect).all_sites(),
        read("protect link-stations get", Protect),
        write("protect link-stations set", Protect),
        read("protect alarm-hubs list", Protect).all_sites(),
        read("protect alarm-hubs get", Protect),
        write("protect alarm-hubs set", Protect),
        read("protect arm list", Protect).all_sites(),
        write("protect arm enable", Protect).confirms(),
        write("protect arm disable", Protect).confirms(),
        write("protect api", Protect).disruptive()
            .confirms_when("--method is not get").reads_if(ReadForm::MethodGet),

        read("radius profiles", Integration),

        read("schema", Any),

        read("settings list", Session),
        read("settings get", Session),
        write("settings set", Session).disruptive(),
        read("settings export", Session),

        read("sites list", Any).all_sites(),
        write("sites create", Session),
        write("sites delete", Session).disruptive().confirms(),

        local("skill", Any).reads_if(ReadForm::WithoutInstall),

        read("stats site", Session).all_sites(),
        read("stats device", Session).all_sites(),
        read("stats client", Session).all_sites(),
        read("stats gateway", Session).all_sites(),
        read("stats dpi", Session).all_sites(),

        read("system info", Any).all_sites(),
        read("system health", Session).all_sites(),
        read("system sysinfo", Session),
        write("system backup create", Session),
        read("system backup list", Session),
        local("system backup download", Session),
        write("system backup delete", Session).confirms(),
        write("system reboot", Session).disruptive().confirms(),
        write("system poweroff", Session).disruptive().confirms(),

        read("topology", Any).all_sites(),

        read("traffic-lists list", Integration).all_sites(),
        read("traffic-lists get", Integration),
        read("traffic-lists refs", Integration),
        write("traffic-lists create", Integration),
        write("traffic-lists update", Integration).disruptive(),
        write("traffic-lists delete", Integration).disruptive().confirms(),

        read("vpn servers", Integration).all_sites(),
        read("vpn servers list", Integration),
        read("vpn servers get", Integration),
        read("vpn tunnels", Integration).all_sites(),
        read("vpn tunnels list", Integration),
        read("vpn tunnels get", Integration),
        read("vpn status", Session).all_sites(),
        read("vpn health", Session).all_sites(),
        read("vpn site-to-site list", Session),
        read("vpn site-to-site get", Session),
        write("vpn site-to-site create", Session).disruptive(),
        write("vpn site-to-site update", Session).disruptive(),
        write("vpn site-to-site delete", Session).disruptive().confirms(),
        read("vpn remote-access list", Session),
        read("vpn remote-access get", Session),
        write("vpn remote-access create", Session),
        write("vpn remote-access update", Session).disruptive(),
        read("vpn remote-access suggest-port", Session),
        local("vpn remote-access download-config", Session),
        write("vpn remote-access delete", Session).disruptive().confirms(),
        read("vpn clients list", Session),
        read("vpn clients get", Session),
        write("vpn clients create", Session),
        write("vpn clients update", Session).disruptive(),
        write("vpn clients delete", Session).disruptive().confirms(),
        read("vpn connections list", Session),
        read("vpn connections get", Session),
        write("vpn connections restart", Session).disruptive().confirms(),
        read("vpn peers list", Session),
        read("vpn peers get", Session),
        write("vpn peers create", Session),
        write("vpn peers update", Session).disruptive(),
        write("vpn peers delete", Session).disruptive().confirms(),
        read("vpn peers subnets", Session),
        read("vpn magic-site-to-site list", Session),
        read("vpn magic-site-to-site get", Session),
        read("vpn settings list", Session),
        read("vpn settings get", Session),
        write("vpn settings set", Session).disruptive(),
        write("vpn settings patch", Session).disruptive(),

        read("wans list", Integration).all_sites(),

        read("wifi list", Integration).all_sites(),
        read("wifi get", Integration).all_sites(),
        read("wifi neighbors", Session).all_sites(),
        read("wifi channels", Session).all_sites(),
        write("wifi create", Integration).disruptive(),
        write("wifi update", Integration).disruptive(),
        write("wifi delete", Integration).disruptive().confirms(),

        #[cfg(feature = "tui")]
        Contract::new("tui", Effect::Dashboard, Any).disruptive()
            .confirms_when("the dashboard asks for itself; --yes does not answer it"),
    ]
};

/// The record for the canonical command path `path`.
pub fn find(path: &str) -> Option<&'static Contract> {
    CONTRACTS.iter().find(|contract| contract.command == path)
}

/// What the parsed command line changes. A command without a record counts
/// as one that writes, so an omission can only refuse too much.
pub fn effect(matches: &ArgMatches) -> Effect {
    let mut args = matches;
    while let Some((_, sub)) = args.subcommand() {
        args = sub;
    }
    find(&super::demo_fleet::command_path(matches))
        .map_or(Effect::Console, |contract| contract.effect_of(args))
}

/// One command as `unifly schema` prints it.
#[derive(Debug, Serialize)]
#[allow(clippy::struct_excessive_bools)] // independent facts, each a JSON field
pub struct Description {
    command: String,
    about: String,
    mutating: bool,
    /// The arguments that make a mutating command only read.
    mutating_unless: Vec<&'static str>,
    /// `console`, `local`, or null for a command that only reads.
    writes: Option<&'static str>,
    disruptive: bool,
    confirms: bool,
    /// When it asks, if not every time.
    confirms_when: Option<&'static str>,
    dry_run: bool,
    all_sites: bool,
    needs: &'static str,
}

fn describe(contract: &Contract, command: &clap::Command) -> Description {
    let dry_run = command.get_arguments().any(|arg| arg.get_id() == "dry_run");
    Description {
        command: contract.command.to_owned(),
        about: command
            .get_about()
            .map(ToString::to_string)
            .unwrap_or_default(),
        mutating: contract.effect != Effect::Read,
        mutating_unless: contract
            .reads
            .map(ReadForm::describe)
            .into_iter()
            .chain(dry_run.then_some("--dry-run"))
            .collect(),
        writes: match contract.effect {
            Effect::Read => None,
            Effect::Local => Some("local"),
            Effect::Console | Effect::Dashboard => Some("console"),
        },
        disruptive: contract.disruptive,
        confirms: contract.confirms,
        confirms_when: contract.confirms_when,
        dry_run,
        all_sites: contract.all_sites,
        needs: match contract.needs {
            Needs::Any => "",
            Needs::Integration => "integration",
            Needs::Session => "session",
            Needs::SiteManager => "site_manager",
            Needs::Protect => "protect",
        },
    }
}

/// Every path under `command` that runs, itself included. One with
/// subcommands runs too when it can go without them, as `vpn servers` can.
fn leaves<'a>(
    command: &'a clap::Command,
    path: &str,
    found: &mut Vec<(String, &'a clap::Command)>,
) {
    let runs = !command.has_subcommands() || !command.is_subcommand_required_set();
    if runs && !path.is_empty() {
        found.push((path.to_owned(), command));
    }
    for sub in command.get_subcommands() {
        let name = sub.get_name();
        let below = if path.is_empty() {
            name.to_owned()
        } else {
            format!("{path} {name}")
        };
        leaves(sub, &below, found);
    }
}

/// What `unifly schema` prints for `wanted`: one record for a command, or
/// a list for a group and for no path at all. Aliases work.
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum Schema {
    One(Description),
    Many(Vec<Description>),
}

pub fn schema(root: &clap::Command, wanted: &[String]) -> Result<Schema, CliError> {
    let mut command = root;
    let mut path = Vec::new();
    for word in wanted.iter().flat_map(|part| part.split_whitespace()) {
        command = command.find_subcommand(word).ok_or_else(|| {
            let parent = path.join(" ");
            CliError::Validation {
                field: "COMMAND".into(),
                reason: format!(
                    "`{}` is not a unifly command. `unifly schema{}{parent}` lists what there is",
                    wanted.join(" "),
                    if parent.is_empty() { "" } else { " " },
                ),
            }
        })?;
        path.push(command.get_name());
    }
    let mut found = Vec::new();
    leaves(command, &path.join(" "), &mut found);
    let mut described: Vec<Description> = found
        .iter()
        .filter_map(|(path, command)| Some(describe(find(path)?, command)))
        .collect();
    if !command.has_subcommands() && described.len() == 1 {
        return Ok(Schema::One(described.remove(0)));
    }
    Ok(Schema::Many(described))
}

/// Every command path that runs, from the clap definitions.
pub fn command_paths() -> Vec<String> {
    let root = <Cli as clap::CommandFactory>::command();
    let mut found = Vec::new();
    leaves(&root, "", &mut found);
    found.into_iter().map(|(path, _)| path).collect()
}

#[cfg(test)]
mod tests;
