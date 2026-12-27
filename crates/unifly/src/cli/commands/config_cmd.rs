//! Config subcommand handlers.

mod cloud_setup;
mod handler;
mod interactive;
mod pending_secrets;
mod support;

pub use cloud_setup::{is_unattended_setup, refuse_server_from_environment};

use crate::cli::args::{ConfigArgs, GlobalOpts};
use crate::cli::error::CliError;

pub async fn handle(args: ConfigArgs, global: &GlobalOpts) -> Result<(), CliError> {
    handler::handle(args, global).await
}
