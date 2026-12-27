//! Read-only mode: refuse to change a console, before anything is looked up
//! or sent. It prevents mistakes. It is not a security boundary, since the
//! caller could run the same request with the same credentials elsewhere.

use std::ffi::OsStr;

use super::args::GlobalOpts;
use super::contract::Effect;
use super::error::CliError;
use crate::config::{Config, ConfigError, resolve};

/// The variable behind `--read-only`.
pub const VARIABLE: &str = "UNIFI_READ_ONLY";

/// Let the environment turn the mode on when a flag says no: clap keeps
/// only the flag then. A value clap would not accept counts as on.
pub fn honor_environment(global: &mut GlobalOpts, value: Option<&OsStr>) {
    const OFF: [&str; 7] = ["", "n", "no", "f", "false", "off", "0"];
    let on = value.is_some_and(|value| {
        let value = value.to_string_lossy().trim().to_lowercase();
        !OFF.contains(&value.as_str())
    });
    if on {
        global.read_only = Some(true);
    }
}

/// Refuse the command at `path` if it changes a console and read-only mode
/// is on. The flag and the environment are checked before the config is
/// read, so a config that cannot be loaded does not lift them. Without
/// them, that config stops the command by itself.
pub fn check(
    path: &str,
    effect: Effect,
    global: &GlobalOpts,
    load: impl FnOnce() -> Result<Config, ConfigError>,
) -> Result<(), CliError> {
    if effect != Effect::Console {
        return Ok(());
    }
    let refuse = |help: String| {
        Err(CliError::ReadOnly {
            refused: format!("`unifly {path}`"),
            help,
        })
    };
    if global.read_only == Some(true) {
        return refuse(format!(
            "Read-only mode comes from --read-only or {VARIABLE}. Nothing was sent."
        ));
    }
    if global.demo_fleet {
        return Ok(());
    }
    let Ok(cfg) = load() else {
        return Ok(());
    };
    let name = resolve::active_profile_name(global, &cfg);
    let guarded = cfg
        .profiles
        .get(&name)
        .is_some_and(|profile| profile.read_only == Some(true));
    if guarded {
        return refuse(format!(
            "Read-only mode comes from `read_only = true` in profile '{name}'. Nothing was sent.\n\
             Whoever owns the profile can turn it off: unifly -p {} config set read_only false",
            super::error::shell_quote(&name)
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
