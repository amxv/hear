//! `hear now`, the only command that asks media players.

use hear_core::{Result, players};

use super::cancel_on_signal;
use crate::Outcome;
use crate::output::Output;
use crate::text;

pub fn run(output: Output) -> Result<Outcome> {
    let cancel = cancel_on_signal()?;
    output.result(&players::now(&cancel)?, text::now_playing)?;
    Ok(Outcome::Success)
}
