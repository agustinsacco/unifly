/// Write a note to stderr through [`notes`], which can hold it back. The
/// standard macro would also panic once stderr is gone.
macro_rules! eprintln {
    () => { $crate::cli::notes::note(format_args!("")) };
    ($($note:tt)*) => { $crate::cli::notes::note(format_args!($($note)*)) };
}

pub mod args;
pub mod commands;
pub mod contract;
pub mod demo_fleet;
pub(crate) mod diagnosis;
pub mod error;
#[cfg(feature = "tui")]
pub(crate) mod event_name;
pub mod json_error;
pub mod notes;
pub mod output;
pub mod read_only;
pub mod skill;
pub mod terminal_text;
pub mod updates;

pub use args::{Cli, Command, GlobalOpts, OutputFormat};
