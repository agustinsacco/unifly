//! `unifly schema`: the command contract as JSON, offline.

use clap::CommandFactory;

use crate::cli::args::{Cli, GlobalOpts, OutputFormat, SchemaArgs};
use crate::cli::contract;
use crate::cli::error::CliError;
use crate::cli::output;

/// Print the records as JSON whatever `--output` says: programs read this.
pub fn handle(args: &SchemaArgs, global: &GlobalOpts) -> Result<(), CliError> {
    let found = contract::schema(&Cli::command(), &args.command)?;
    let rendered = if matches!(global.output, OutputFormat::JsonCompact) {
        output::render_json_compact(&found)
    } else {
        output::render_json_pretty(&found)
    };
    output::print_output(&rendered, false)?;
    Ok(())
}
