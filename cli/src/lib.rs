//! Discovery is complete before application startup.
#[cfg(feature = "commands")]
mod program;
pub mod skill;
#[cfg(feature = "commands")]
pub use program::*;

use serde::Serialize;
use std::io::{self, Write};

/// One JSON value per line, including in pipes. Propagate a closed pipe to the caller.
pub fn emit(value: &impl Serialize) -> anyhow::Result<()> {
    let mut line = serde_json::to_vec(value)?;
    line.push(b'\n');
    let mut stdout = io::stdout().lock();
    stdout.write_all(&line)?;
    stdout.flush()?;
    Ok(())
}
