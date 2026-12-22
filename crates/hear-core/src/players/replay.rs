//! Media players for tests (feature `replay`).
//!
//! `HEAR_TEST_PLAYERS` replaces the players of the system. It is a JSON list with one
//! object per player:
//!
//! | Key | Meaning |
//! |---|---|
//! | `player` | Answer with this [`Player`]. Fields it lacks are unknown |
//! | `error` | Fail with this error code, such as `access_denied` |
//! | `stall` | A player with this name never answers |
//! | `closed` | A player with this name closes before it answers |
//!
//! An object instead of a list fails before any player is found, with its `error`.
//!
//! `HEAR_TEST_PLAYERS_LOG` names a file that gets one line whenever hear is about to
//! ask players, whichever they are. A command that leaves no file asked none.
//!
//! On macOS `HEAR_TEST_BUNDLES` replaces the players hear knows, as a list of
//! `NAME=BUNDLE_ID` with commas between them. They answer like Spotify.

use std::io::Write;

use serde::Deserialize;

use super::{Asked, Player};
use crate::error::{ErrorCode, HearError, Result};

const PLAYERS: &str = "HEAR_TEST_PLAYERS";
#[cfg(target_os = "macos")]
const BUNDLES: &str = "HEAR_TEST_BUNDLES";
const LOG: &str = "HEAR_TEST_PLAYERS_LOG";

#[derive(Deserialize)]
#[serde(untagged)]
enum Spec {
    Players(Vec<Behavior>),
    Broken { error: ErrorCode },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum Behavior {
    Player(Box<Player>),
    Error(ErrorCode),
    Stall(String),
    Closed(String),
}

pub(super) fn is_set() -> bool {
    std::env::var_os(PLAYERS).is_some()
}

/// Leaves a trace that players are asked.
pub(super) fn note_lookup() {
    if let Some(path) = std::env::var_os(LOG) {
        let mut log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .expect("the log of player lookups can be opened");
        writeln!(log, "asked").expect("the log of player lookups can be written");
    }
}

pub(super) fn ask() -> Option<Result<Vec<Asked>>> {
    let spec = std::env::var(PLAYERS).ok()?;
    Some(match serde_json::from_str(&spec) {
        Ok(Spec::Players(players)) => players.into_iter().map(question).collect(),
        Ok(Spec::Broken { error }) => Err(refused(error)),
        Err(error) => Err(HearError::invalid(format!("Invalid {PLAYERS}: {error}"))),
    })
}

#[cfg(target_os = "macos")]
pub(super) fn bundles() -> Option<Vec<(String, String)>> {
    let list = std::env::var(BUNDLES).ok()?;
    Some(
        list.split(',')
            .filter_map(|item| item.split_once('='))
            .map(|(name, id)| (name.to_owned(), id.to_owned()))
            .collect(),
    )
}

fn question(behavior: Behavior) -> Result<Asked> {
    match behavior {
        Behavior::Player(player) => {
            Asked::new(&player.name.clone(), &player.id.clone(), move || {
                Ok(Some(*player))
            })
        }
        Behavior::Error(code) => Asked::new("Broken", "test.broken", move || Err(refused(code))),
        Behavior::Stall(name) => Asked::new(&name, &format!("test.{name}"), || {
            loop {
                std::thread::park();
            }
        }),
        Behavior::Closed(name) => Asked::new(&name, &format!("test.{name}"), || Ok(None)),
    }
}

fn refused(code: ErrorCode) -> HearError {
    HearError::new(code, format!("The test player failed ({code})"))
        .with_hint("This failure was requested by HEAR_TEST_PLAYERS.")
}
