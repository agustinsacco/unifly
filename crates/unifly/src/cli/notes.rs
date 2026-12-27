//! Notes on stderr: warnings, progress, and confirmations.
//!
//! A caller that asked for JSON gets one JSON object on stderr when a
//! command fails, and nothing around it. Notes are held back for such a run
//! until it is known to have worked.

use std::fmt::Arguments;
use std::io::{self, Write};
use std::sync::{Mutex, PoisonError};

/// What is held back, or `None` while notes go straight out.
static HELD: Mutex<Option<Vec<u8>>> = Mutex::new(None);

fn write(bytes: &[u8]) {
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    match held.as_mut() {
        Some(held) => held.extend_from_slice(bytes),
        // The standard macros panic once stderr is gone, and a panic after
        // a write would report a change that was made as a crash.
        None => drop(io::stderr().write_all(bytes)),
    }
}

/// Write one line to stderr, or hold it.
pub fn note(line: Arguments<'_>) {
    write(format!("{line}\n").as_bytes());
}

/// Keep notes back from here on.
pub fn hold() {
    HELD.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_or_insert_default();
}

/// Write out what was held and stop holding: the command worked, or it is
/// about to ask someone at the keyboard.
pub fn release() {
    let held = HELD.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some(held) = held {
        write(&held);
    }
}

/// Drop what was held: an error object takes its place.
pub fn discard() {
    HELD.lock().unwrap_or_else(PoisonError::into_inner).take();
}

/// Log lines as notes, for the tracing subscriber.
pub struct LogWriter;

impl Write for LogWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        write(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
