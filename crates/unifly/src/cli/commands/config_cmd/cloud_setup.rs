//! `config cloud-setup` driven by flags: no prompt, and the key never
//! printed. Without these flags the wizard in `interactive` runs instead.

use std::collections::BTreeMap;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};

use secrecy::{ExposeSecret, SecretString};
use serde::Serialize;
use unifly_api::SiteManagerClient;
use unifly_api::site_manager_types::Host;

use super::interactive::{cloud_setup_url, run_cloud_setup, slugify_profile_name};
use super::pending_secrets::PendingSecrets;
use super::support::empty_profile;
use crate::cli::args::{CloudSetupArgs, Command, ConfigCommand, GlobalOpts, OutputFormat};
use crate::cli::commands::cloud;
use crate::cli::error::{CliError, shell_quote};
use crate::cli::output;
use crate::cli::terminal_text::printable;
use crate::config::note_secret;
use crate::config::{
    Config, OsKeyring, Profile, SecretStore, api_key_keyring_key, config_path, key_file,
    load_config, load_config_from, save_config_to,
};

const KEY_FLAGS: &str = "--key-file PATH or --key-stdin";
const CONSOLE_FLAGS: &str = "--all-consoles or --console ID_OR_NAME";

/// Whether `command` sets up cloud profiles from flags. Its key comes from
/// those flags, so a rejected one says nothing about a saved profile.
pub fn is_unattended_setup(command: &Command) -> bool {
    matches!(command, Command::Config(config)
        if matches!(&config.command, ConfigCommand::CloudSetup(args) if is_unattended(args)))
}

fn is_unattended(args: &CloudSetupArgs) -> bool {
    args.key_file.is_some()
        || args.key_stdin
        || args.all_consoles
        || !args.console.is_empty()
        || !args.name.is_empty()
        || args.default.is_some()
        || args.replace
        || args.dry_run
}

/// Where the key came from, and so where the profiles find it again.
enum KeySource {
    /// Every profile names this file.
    File(PathBuf),
    /// The keyring holds one copy for each profile.
    Keyring,
}

struct Console {
    id: String,
    /// The display name, safe to print. Two consoles can share one.
    name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Status {
    Created,
    Unchanged,
    Replaced,
}

struct PlannedProfile {
    name: String,
    console: Console,
    profile: Profile,
    status: Status,
}

#[derive(Default, Serialize)]
struct Report {
    profiles: Vec<ProfileReport>,
    config_path: String,
    dry_run: bool,
    /// Flags to add before the setup can run.
    missing: Vec<&'static str>,
    /// Commands to run next, quoted for a shell.
    next_steps: Vec<String>,
}

#[derive(Serialize)]
struct ProfileReport {
    name: String,
    console: String,
    host_id: String,
    default: bool,
    status: Status,
}

pub(super) async fn handle(args: &CloudSetupArgs, global: &GlobalOpts) -> Result<(), CliError> {
    if !is_unattended(args) && std::io::stdin().is_terminal() {
        return run_cloud_setup(global).await;
    }
    // Before anything is read or sent, so a broken config stops it here.
    let timeout = load_config()?.defaults.timeout;
    let mut report = Report {
        config_path: config_path().display().to_string(),
        dry_run: args.dry_run,
        ..Report::default()
    };
    let chooses_consoles = args.all_consoles || !args.console.is_empty();
    if args.key_file.is_none() && !args.key_stdin {
        report.missing.push(KEY_FLAGS);
        if !chooses_consoles {
            report.missing.push(CONSOLE_FLAGS);
        }
        return Err(incomplete(&report, "", global)?);
    }
    let controller = cloud_setup_url(global.controller.as_deref())?;
    let names = parse_names(&args.name)?;
    let (source, key) = read_key(args)?;
    if global.api_key.is_some() && !global.quiet {
        eprintln!(
            "note: this setup does not use --api-key or UNIFI_API_KEY, but while one is set it \
             is used instead of every profile's own key"
        );
    }

    let transport = cloud::cloud_transport(global, None, Some(timeout));
    let hosts = match SiteManagerClient::from_api_key(controller, &key, &transport) {
        Ok(client) => client.list_hosts().await,
        Err(error) => Err(error),
    }
    .map_err(|error| rejected_key(cloud::api_error(error), &source))?;
    let consoles = usable_consoles(&hosts, global.quiet)?;

    let setup = Setup {
        args,
        controller,
        site: global.site.as_deref(),
        source,
        key,
    };
    if !chooses_consoles && consoles.len() > 1 {
        report.missing.push(CONSOLE_FLAGS);
        report.next_steps.push(setup.list_consoles_command());
        let seen = format!("\nThe key can reach:\n{}", describe(&consoles));
        return Err(incomplete(&report, &seen, global)?);
    }
    let chosen = setup.choose(consoles)?;
    let names = setup.resolve_names(&names, &chosen)?;

    // Loaded again: the request above can take as long as the timeout.
    let path = config_path();
    let mut cfg = load_config_from(&path)?;
    let plan = setup.plan(&cfg, chosen, &names, &OsKeyring)?;
    let default = setup.default_profile(&cfg, &plan)?;
    if !args.dry_run {
        setup.save(&path, &mut cfg, &plan, &default, &OsKeyring)?;
    }

    report.next_steps = if args.dry_run {
        vec![setup.apply_command(&plan)]
    } else {
        plan.iter()
            .map(|planned| format!("unifly -p {} doctor", shell_quote(&planned.name)))
            .collect()
    };
    report.profiles = plan
        .into_iter()
        .map(|planned| ProfileReport {
            default: planned.name == default,
            name: planned.name,
            console: planned.console.name,
            host_id: planned.console.id,
            status: planned.status,
        })
        .collect();
    let rendered = render(&report, global);
    if args.dry_run {
        output::print_output(&rendered, global.quiet)?;
    } else {
        output::print_after_write(&rendered, global.quiet);
    }
    Ok(())
}

// ── Flags ────────────────────────────────────────────────────────────

fn invalid(field: &str, reason: impl Into<String>) -> CliError {
    CliError::Validation {
        field: field.into(),
        reason: reason.into(),
    }
}

/// The error for a setup that would have to ask. A structured format also
/// gets the report on stdout, whose `missing` lists the flags.
fn incomplete(report: &Report, seen: &str, global: &GlobalOpts) -> Result<CliError, CliError> {
    if matches!(
        global.output,
        OutputFormat::Json | OutputFormat::JsonCompact | OutputFormat::Yaml
    ) {
        output::print_output(&render(report, global), global.quiet)?;
    }
    Ok(invalid(
        "cloud-setup",
        format!(
            "nothing was asked or saved. Add {}{seen}",
            report.missing.join(", and ")
        ),
    ))
}

fn read_key(args: &CloudSetupArgs) -> Result<(KeySource, SecretString), CliError> {
    if let Some(typed) = &args.key_file {
        // Saved in full, since the config resolves a relative path from its
        // own directory and not from this one.
        let here = std::env::current_dir()?;
        let path = key_file::resolve_against(typed, &here);
        let path = std::path::absolute(&path).unwrap_or(path);
        let key = key_file::read(&path).map_err(|reason| invalid("key-file", reason))?;
        note_secret(&key);
        return Ok((KeySource::File(path), key));
    }
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        return Err(invalid(
            "key-stdin",
            "pipe the key in; it is not read from a terminal, which would show it",
        ));
    }
    let key = key_file::read_key(stdin.lock())
        .map_err(|problem| invalid("key-stdin", format!("standard input {problem}")))?;
    note_secret(&key);
    Ok((KeySource::Keyring, key))
}

/// Refuse a setup by flags while `UNIFI_URL` names another server than the
/// one this setup uses. It is often a console's address, and it wins over the
/// saved profile, so the Site Manager key would go there: now, or in the next
/// command. The value is not repeated, since a URL can hold a password.
pub fn refuse_other_server(variable: &str, flag: Option<&str>) -> Result<(), CliError> {
    let bare = |url: &str| url.trim().trim_end_matches('/').to_owned();
    let used = flag.map_or_else(
        || crate::config::DEFAULT_CLOUD_CONTROLLER_URL.to_owned(),
        bare,
    );
    if bare(variable) == used {
        return Ok(());
    }
    Err(invalid(
        "UNIFI_URL",
        "it is set, so the Site Manager key would be sent to the server it names. Nothing was \
         sent. Unset UNIFI_URL and run this again",
    ))
}

/// Split each `CONSOLE=NAME` at its last `=`, which no profile name holds.
fn parse_names(pairs: &[String]) -> Result<Vec<(&str, &str)>, CliError> {
    pairs
        .iter()
        .map(|pair| match pair.rsplit_once('=') {
            Some((console, name)) if !console.is_empty() => {
                if name.trim() != name
                    || name.is_empty()
                    || name.starts_with('-')
                    || printable(name) != name
                {
                    return Err(invalid(
                        "name",
                        format!(
                            "'{}' cannot name a profile: use visible text that does not start \
                             with a dash",
                            printable(name)
                        ),
                    ));
                }
                Ok((console, name))
            }
            _ => Err(invalid(
                "name",
                format!("expected CONSOLE=NAME, got '{}'", printable(pair)),
            )),
        })
        .collect()
}

// ── Consoles ─────────────────────────────────────────────────────────

fn rejected_key(error: CliError, source: &KeySource) -> CliError {
    match error {
        CliError::AuthFailed { message, .. } => CliError::AuthFailed {
            message,
            help: format!(
                "Site Manager did not accept the key from {}, and nothing was saved.\n\
                 It must be a Site Manager key from unifi.ui.com, not a key made on a console.",
                match source {
                    KeySource::File(path) => path.display().to_string(),
                    KeySource::Keyring => "standard input".into(),
                }
            ),
        },
        other => other,
    }
}

/// The consoles a profile can point at, by name and then ID so that every
/// run sees one order.
fn usable_consoles(hosts: &[Host], quiet: bool) -> Result<Vec<Console>, CliError> {
    let mut consoles: Vec<Console> = Vec::new();
    for host in hosts {
        let shown = printable(&host.display_name());
        let shown = shown.trim();
        if host.id.trim().is_empty() || printable(&host.id) != host.id {
            if !quiet {
                eprintln!("warning: skipped console '{shown}', which has no usable ID");
            }
        } else if consoles.iter().all(|console| console.id != host.id) {
            consoles.push(Console {
                id: host.id.clone(),
                name: if shown.is_empty() { &host.id } else { shown }.to_owned(),
            });
        }
    }
    if consoles.is_empty() {
        return Err(invalid(
            "api_key",
            "no cloud consoles are accessible with this API key",
        ));
    }
    consoles.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
    Ok(consoles)
}

fn describe<'a>(consoles: impl IntoIterator<Item = &'a Console>) -> String {
    consoles
        .into_iter()
        .map(|console| format!("  {}  {}", console.id, console.name))
        .collect::<Vec<_>>()
        .join("\n")
}

struct Setup<'a> {
    args: &'a CloudSetupArgs,
    controller: &'a str,
    site: Option<&'a str>,
    source: KeySource,
    key: SecretString,
}

impl Setup<'_> {
    /// The console `query` names: by ID, else by a name only one has.
    fn find(&self, consoles: &[Console], query: &str) -> Result<usize, CliError> {
        if let Some(index) = consoles.iter().position(|console| console.id == query) {
            return Ok(index);
        }
        let wanted = printable(query).trim().to_lowercase();
        let matches: Vec<usize> = (0..consoles.len())
            .filter(|&index| consoles[index].name.to_lowercase() == wanted)
            .collect();
        let list_command = self.list_consoles_command();
        let list_command = list_command.trim_start_matches("unifly ").to_owned();
        match matches.as_slice() {
            [index] => Ok(*index),
            [] => Err(CliError::NotFound {
                resource_type: "console".into(),
                identifier: printable(query),
                list_command,
            }),
            several => Err(CliError::Ambiguous {
                resource_type: "console".into(),
                identifier: printable(query),
                count: several.len(),
                candidates: describe(several.iter().map(|&index| &consoles[index])),
                list_command,
            }),
        }
    }

    /// The consoles to set up, in the order the flags name them.
    fn choose(&self, consoles: Vec<Console>) -> Result<Vec<Console>, CliError> {
        if self.args.console.is_empty() {
            return Ok(consoles);
        }
        let mut order: Vec<usize> = Vec::new();
        for query in &self.args.console {
            let index = self.find(&consoles, query)?;
            if !order.contains(&index) {
                order.push(index);
            }
        }
        let mut consoles: Vec<Option<Console>> = consoles.into_iter().map(Some).collect();
        Ok(order
            .into_iter()
            .filter_map(|index| consoles[index].take())
            .collect())
    }

    /// The profile name asked for each console, by console ID.
    fn resolve_names(
        &self,
        pairs: &[(&str, &str)],
        chosen: &[Console],
    ) -> Result<BTreeMap<String, String>, CliError> {
        let mut names: BTreeMap<String, String> = BTreeMap::new();
        for (console, name) in pairs {
            let id = &chosen[self.find(chosen, console)?].id;
            if names.contains_key(id) {
                return Err(invalid("name", format!("console {id} is named twice")));
            }
            if names.values().any(|taken| taken == name) {
                return Err(invalid("name", format!("two consoles are named '{name}'")));
            }
            names.insert(id.clone(), (*name).to_owned());
        }
        Ok(names)
    }

    // ── Plan ─────────────────────────────────────────────────────────

    /// The profile for `console`. One that already serves it keeps the
    /// settings this command does not decide, such as its site and timeout.
    fn profile_for(&self, console: &Console, existing: Option<&Profile>) -> Profile {
        let mut profile = existing
            .filter(|profile| serves(profile, console))
            .cloned()
            .unwrap_or_else(empty_profile);
        self.controller.clone_into(&mut profile.controller);
        profile.auth_mode = "cloud".into();
        profile.host_id = Some(console.id.clone());
        profile.host_id_env = None;
        profile.api_key = None;
        profile.api_key_env = None;
        profile.api_key_file = match &self.source {
            KeySource::File(path) => Some(path.clone()),
            KeySource::Keyring => None,
        };
        if let Some(site) = self.site {
            site.clone_into(&mut profile.site);
        }
        // The guard belongs to the profile name. Someone set it on purpose,
        // and `--replace` is no reason to lift it.
        profile.read_only = existing.and_then(|existing| existing.read_only);
        profile
    }

    /// What saving `console` as `name` would do to `cfg` and the keyring.
    fn status(
        &self,
        cfg: &Config,
        name: &str,
        console: &Console,
        store: &dyn SecretStore,
    ) -> Result<Status, CliError> {
        let key_is_stored = match &self.source {
            KeySource::File(_) => true,
            // Asked for a new profile too: a keyring that cannot be used
            // has to stop the setup before it writes anything.
            KeySource::Keyring => {
                let stored = store.get(&api_key_keyring_key(name)).map_err(|error| {
                    invalid(
                        "keyring",
                        format!(
                            "{error}. Nothing was saved. Without a keyring, keep the key in a \
                             file only you can read and pass --key-file"
                        ),
                    )
                })?;
                stored.as_deref() == Some(self.key.expose_secret())
            }
        };
        Ok(match cfg.profiles.get(name) {
            None => Status::Created,
            Some(existing)
                if key_is_stored && *existing == self.profile_for(console, Some(existing)) =>
            {
                Status::Unchanged
            }
            Some(_) => Status::Replaced,
        })
    }

    /// The profile that an earlier run made for `console`, if one is there:
    /// first any that needs no change, then one named after the console. It
    /// keeps its name, so a console added or renamed since moves nothing.
    fn earlier_name(
        &self,
        cfg: &Config,
        console: &Console,
        store: &dyn SecretStore,
    ) -> Result<Option<String>, CliError> {
        let slug = slugify_profile_name(&console.name);
        let from_slug = |name: &str| {
            name.strip_prefix(&slug).is_some_and(|rest| {
                rest.is_empty()
                    || rest
                        .strip_prefix('-')
                        .is_some_and(|number| number.parse::<u32>().is_ok())
            })
        };
        let mut serving: Vec<&String> = cfg
            .profiles
            .iter()
            .filter(|(_, profile)| serves(profile, console))
            .map(|(name, _)| name)
            .collect();
        serving.sort_by_key(|name| (!from_slug(name), *name));
        for name in &serving {
            if self.status(cfg, name, console, store)? == Status::Unchanged {
                return Ok(Some((*name).clone()));
            }
        }
        Ok(serving.into_iter().find(|name| from_slug(name)).cloned())
    }

    /// Decide every profile before any is written. `names` holds the ones
    /// asked for by console ID; the others take a slug of the console's
    /// name, and consoles that share one are numbered in order of their IDs.
    fn plan(
        &self,
        cfg: &Config,
        chosen: Vec<Console>,
        names: &BTreeMap<String, String>,
        store: &dyn SecretStore,
    ) -> Result<Vec<PlannedProfile>, CliError> {
        let mut assigned = names.clone();
        let mut by_id: Vec<&Console> = chosen
            .iter()
            .filter(|console| !names.contains_key(&console.id))
            .collect();
        by_id.sort_by(|a, b| a.id.cmp(&b.id));
        for console in &by_id {
            if let Some(name) = self.earlier_name(cfg, console, store)?
                && !assigned.values().any(|taken| *taken == name)
            {
                assigned.insert(console.id.clone(), name);
            }
        }
        for console in by_id {
            if assigned.contains_key(&console.id) {
                continue;
            }
            let slug = slugify_profile_name(&console.name);
            let mut name = slug.clone();
            let mut number = 2;
            while assigned.values().any(|taken| *taken == name) {
                name = format!("{slug}-{number}");
                number += 1;
            }
            assigned.insert(console.id.clone(), name);
        }

        let mut plan = Vec::with_capacity(chosen.len());
        for console in chosen {
            let name = assigned.remove(&console.id).unwrap_or_default();
            plan.push(PlannedProfile {
                status: self.status(cfg, &name, &console, store)?,
                profile: self.profile_for(&console, cfg.profiles.get(&name)),
                name,
                console,
            });
        }
        let taken: Vec<&str> = plan
            .iter()
            .filter(|planned| planned.status == Status::Replaced)
            .map(|planned| planned.name.as_str())
            .collect();
        if taken.is_empty() || self.args.replace {
            Ok(plan)
        } else {
            Err(CliError::ProfilesExist {
                names: taken.join(", "),
            })
        }
    }

    /// The default profile after the setup: the one asked for, else the one
    /// the config already names, else the first of `plan`.
    fn default_profile(&self, cfg: &Config, plan: &[PlannedProfile]) -> Result<String, CliError> {
        if let Some(name) = &self.args.default {
            if plan.iter().any(|planned| planned.name == *name) || cfg.profiles.contains_key(name) {
                return Ok(name.clone());
            }
            let names: Vec<&str> = plan.iter().map(|planned| planned.name.as_str()).collect();
            return Err(invalid(
                "default",
                format!(
                    "no profile is called '{}'. This setup makes: {}",
                    printable(name),
                    names.join(", ")
                ),
            ));
        }
        // A config without this key loads with "default", which names a
        // profile only when there is one.
        Ok(cfg
            .default_profile
            .clone()
            .filter(|name| cfg.profiles.contains_key(name))
            .or_else(|| plan.first().map(|planned| planned.name.clone()))
            .unwrap_or_default())
    }

    // ── Save ─────────────────────────────────────────────────────────

    /// Write what `plan` changes, the keyring first, and undo the keyring
    /// if the config cannot be saved. A plan without changes writes nothing.
    fn save(
        &self,
        path: &Path,
        cfg: &mut Config,
        plan: &[PlannedProfile],
        default: &str,
        store: &dyn SecretStore,
    ) -> Result<(), CliError> {
        let mut changed = cfg.default_profile.as_deref() != Some(default);
        cfg.default_profile = Some(default.to_owned());
        let mut secrets = PendingSecrets::default();
        for planned in plan {
            if planned.status == Status::Unchanged {
                continue;
            }
            changed = true;
            cfg.profiles
                .insert(planned.name.clone(), planned.profile.clone());
            if matches!(self.source, KeySource::Keyring) {
                secrets.add(
                    api_key_keyring_key(&planned.name),
                    "API key",
                    self.key.clone(),
                );
            }
        }
        if changed {
            secrets.commit(store, || save_config_to(path, cfg).map_err(CliError::from))?;
        }
        Ok(())
    }

    // ── Commands to suggest ──────────────────────────────────────────

    /// This command up to the flags that choose consoles.
    fn command(&self) -> String {
        let mut words = vec!["unifly".to_owned()];
        if self.controller != crate::config::DEFAULT_CLOUD_CONTROLLER_URL {
            words.extend(["-c".into(), shell_quote(self.controller)]);
        }
        if let Some(site) = self.site {
            words.push(format!("--site={}", shell_quote(&printable(site))));
        }
        words.push("config cloud-setup".into());
        words.push(match &self.source {
            KeySource::File(path) => format!("--key-file={}", shell_quote(&path.to_string_lossy())),
            KeySource::Keyring => "--key-stdin".into(),
        });
        words.join(" ")
    }

    fn list_consoles_command(&self) -> String {
        format!("{} --all-consoles --dry-run", self.command())
    }

    /// The command that does what this dry run showed, consoles named by
    /// ID. With `--key-stdin` the key has to be piped in again.
    fn apply_command(&self, plan: &[PlannedProfile]) -> String {
        let mut words = vec![self.command()];
        for planned in plan {
            let id = &planned.console.id;
            words.push(format!("--console={}", shell_quote(id)));
            let pair = format!("{id}={}", planned.name);
            words.push(format!("--name={}", shell_quote(&pair)));
        }
        if let Some(name) = &self.args.default {
            words.push(format!("--default={}", shell_quote(name)));
        }
        if self.args.replace {
            words.push("--replace".into());
        }
        words.join(" ")
    }
}

/// Whether `profile` reaches `console` through the cloud connector.
fn serves(profile: &Profile, console: &Console) -> bool {
    profile.auth_mode == "cloud" && profile.host_id.as_deref() == Some(console.id.as_str())
}

// ── Output ───────────────────────────────────────────────────────────

fn render(report: &Report, global: &GlobalOpts) -> String {
    output::render_single(&global.output, report, summary, |report| {
        report
            .profiles
            .iter()
            .map(|profile| profile.name.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    })
}

fn summary(report: &Report) -> String {
    let mut lines: Vec<String> = report
        .profiles
        .iter()
        .map(|profile| {
            let status = match profile.status {
                Status::Created => "created",
                Status::Unchanged => "unchanged",
                Status::Replaced => "replaced",
            };
            let default = if profile.default { "  default" } else { "" };
            format!(
                "{status:<9}  {}  {} ({}){default}",
                profile.name, profile.console, profile.host_id
            )
        })
        .collect();
    lines.push(if report.dry_run {
        format!("Dry run: {} was not changed", report.config_path)
    } else {
        format!("Config: {}", report.config_path)
    });
    lines.push("Next:".into());
    lines.extend(report.next_steps.iter().map(|step| format!("  {step}")));
    lines.join("\n")
}

#[cfg(test)]
mod tests;
