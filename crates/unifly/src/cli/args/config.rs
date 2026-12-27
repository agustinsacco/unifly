use std::path::PathBuf;

use clap::{Args, Subcommand};

#[derive(Debug, Args)]
pub struct ConfigArgs {
    #[command(subcommand)]
    pub command: ConfigCommand,
}

#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    /// Add or update a local controller profile with guided setup
    Init,

    /// Set up cloud profiles with a Site Manager key: guided, or by flags
    ///
    /// Without its own flags this is a guided setup. With any of them it never
    /// asks: it reads the key from a file or standard input, checks it, and
    /// saves one profile for each chosen console.
    CloudSetup(CloudSetupArgs),

    /// Display the saved configuration, with secrets masked
    Show,

    /// Set a configuration value
    Set {
        /// Key to set on the active profile, such as `controller`, or on a named
        /// one, such as `profiles.home.controller`
        key: String,

        /// Value to set
        value: String,
    },

    /// List configured profiles
    Profiles,

    /// Set the default profile
    Use {
        /// Profile name to set as default
        name: String,
    },

    /// Show or set the color theme (shared by CLI and TUI)
    Theme {
        /// Theme name to activate (omit to show current + list available)
        name: Option<String>,
    },

    /// Store a profile's API key or password in the system keyring
    SetPassword {
        /// Profile name
        #[arg(value_name = "PROFILE", conflicts_with = "profile_flag")]
        profile: Option<String>,

        /// Profile name
        #[arg(long = "profile", value_name = "PROFILE")]
        profile_flag: Option<String>,

        /// Read the secret from standard input instead of asking for it. A
        /// hybrid profile takes two lines: the API key, then the password
        #[arg(long)]
        stdin: bool,
    },
}

/// Flags that set up cloud profiles without a prompt. None takes the key.
#[derive(Debug, Default, Args)]
#[allow(clippy::struct_excessive_bools)]
pub struct CloudSetupArgs {
    /// Read the key from this file, which only you may read, and save its path
    /// in each profile
    #[arg(long, value_name = "PATH", conflicts_with = "key_stdin")]
    pub key_file: Option<PathBuf>,

    /// Read the key from standard input and store it in the system keyring
    #[arg(long)]
    pub key_stdin: bool,

    /// Set up every console the key can reach
    #[arg(long, conflicts_with = "console")]
    pub all_consoles: bool,

    /// Set up this console (repeatable)
    #[arg(long, value_name = "ID_OR_NAME")]
    pub console: Vec<String>,

    /// Name a console's profile, instead of after the console (repeatable)
    #[arg(long, value_name = "CONSOLE=NAME")]
    pub name: Vec<String>,

    /// Make this profile the default
    #[arg(long, value_name = "NAME")]
    pub default: Option<String>,

    /// Overwrite profiles that exist with other settings
    #[arg(long)]
    pub replace: bool,

    /// Check everything and show the result without saving it
    #[arg(long)]
    pub dry_run: bool,
}
