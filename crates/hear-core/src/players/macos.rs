//! Players on macOS, through the scripting interface each of them publishes.
//!
//! macOS has no public way to ask for the media session of any program, so only the
//! players below can be asked. The system's own `osascript` sends the questions. It
//! runs as a child, which can be ended when a player hangs.
//!
//! macOS asks a person once per player whether the program that runs hear, such as a
//! terminal, may control it. `player.js` finds out first whether that prompt is due.

use std::io::{BufRead, BufReader};
use std::os::unix::process::CommandExt;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use serde::Deserialize;

use super::{Asked, Player, PlayerState, link, number, seconds, spotify_uri, spotify_url, text};
use crate::cancel::CancelToken;
use crate::error::{ErrorCode, HearError, Result};

const PROVIDER: &str = "appleEvents";
const SCRIPT: &str = include_str!("player.js");

/// Name and bundle identifier.
const PLAYERS: [(&str, &str); 2] = [
    ("Spotify", "com.spotify.client"),
    ("Music", "com.apple.Music"),
];

pub(super) const LIMITED_TO: Option<&[&str]> = Some(&[PLAYERS[0].0, PLAYERS[1].0]);

/// Errors of Apple events, from MacErrors.h.
const NOT_PERMITTED: i64 = -1743;
const NOT_RUNNING: i64 = -600;
const CONNECTION_INVALID: i64 = -609;

pub(super) fn ask(_end: Instant, _cancel: &CancelToken) -> Result<Vec<Asked>> {
    #[cfg(feature = "replay")]
    if let Some(players) = super::replay::bundles() {
        return players
            .iter()
            .map(|(name, id)| question(name, id))
            .collect();
    }
    PLAYERS
        .iter()
        .map(|(name, id)| question(name, id))
        .collect()
}

fn question(name: &str, id: &str) -> Result<Asked> {
    let mut child = Command::new("/usr/bin/osascript")
        .args(["-l", "JavaScript", "-e", SCRIPT, id])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        // Ctrl-C reaches hear alone, which then ends the child itself.
        .process_group(0)
        .spawn()
        .map_err(|error| HearError::io("Cannot run /usr/bin/osascript", &error))?;
    let output = child.stdout.take();
    let prompted = Arc::new(AtomicBool::new(false));
    let (asking, player, bundle) = (Arc::clone(&prompted), name.to_owned(), id.to_owned());
    let child = Script(child);
    let asked = Asked::new(name, id, move || read(output, &player, &bundle, &asking))?;
    Ok(Asked {
        prompted,
        _held: Some(Box::new(child)),
        ..asked
    })
}

/// A running script, which ends with its owner.
struct Script(Child);

impl Drop for Script {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// One line that `player.js` prints.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", tag = "is")]
enum Line {
    /// The next question makes macOS ask a person.
    Prompting,
    Closed,
    Failed {
        code: i64,
        message: String,
    },
    Open(Box<Track>),
}

/// What a player told, in its own words.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Track {
    pid: u32,
    state: String,
    title: Option<String>,
    artist: Option<String>,
    album: Option<String>,
    album_artist: Option<String>,
    track: Option<i64>,
    disc: Option<i64>,
    position: Option<f64>,
    duration: Option<f64>,
    uri: Option<String>,
    artwork: Option<String>,
}

fn read(
    output: Option<ChildStdout>,
    name: &str,
    id: &str,
    prompting: &AtomicBool,
) -> Result<Option<Player>> {
    for line in output
        .into_iter()
        .flat_map(|output| BufReader::new(output).lines())
    {
        let line = line.map_err(|error| HearError::io("Cannot read from osascript", &error))?;
        return match serde_json::from_str(&line) {
            Ok(Line::Prompting) => {
                prompting.store(true, Ordering::Relaxed);
                continue;
            }
            Ok(Line::Closed) => Ok(None),
            Ok(Line::Failed { code, message }) => failure(name, code, &message),
            Ok(Line::Open(track)) => Ok(Some(player(name, id, *track))),
            Err(_) => failure(name, 0, "osascript printed something else"),
        };
    }
    failure(name, 0, "osascript ended without an answer")
}

fn failure(name: &str, code: i64, message: &str) -> Result<Option<Player>> {
    match code {
        NOT_RUNNING | CONNECTION_INVALID => Ok(None),
        NOT_PERMITTED => Err(HearError::new(
            ErrorCode::AccessDenied,
            format!("macOS does not let hear look at {name}"),
        )
        .with_hint(format!(
            "Open System Settings, Privacy & Security, Automation, and allow {name} for the app that runs hear, such as your terminal. hear only reads what is playing."
        ))),
        _ => Err(HearError::new(
            ErrorCode::BrokenSource,
            format!("{name} gave no usable answer: {message} ({code})"),
        )
        .with_hint(format!("Start {name} again, then retry."))),
    }
}

fn player(name: &str, id: &str, track: Track) -> Player {
    let words = |value: Option<String>| value.as_deref().and_then(text);
    let uri = track.uri.as_deref().and_then(spotify_uri);
    Player {
        name: name.to_owned(),
        id: id.to_owned(),
        provider: PROVIDER.to_owned(),
        pid: Some(track.pid),
        current: false,
        state: match track.state.as_str() {
            "stopped" => PlayerState::Stopped,
            "paused" => PlayerState::Paused,
            // Music also plays while it is "fast forwarding" and "rewinding".
            _ => PlayerState::Playing,
        },
        title: words(track.title),
        artist: words(track.artist),
        album: words(track.album),
        album_artist: words(track.album_artist),
        track_number: track.track.and_then(number),
        disc_number: track.disc.and_then(number),
        position_seconds: track.position.and_then(seconds),
        duration_seconds: track.duration.and_then(seconds),
        url: uri.as_deref().and_then(spotify_url),
        artwork_url: track.artwork.as_deref().and_then(link),
        spotify_uri: uri,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(line: &str) -> Result<Option<Player>> {
        let mut child = Command::new("/bin/echo")
            .arg(line)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = child.stdout.take();
        let read = read(output, "Spotify", "test", &AtomicBool::new(false));
        child.wait().unwrap();
        read
    }

    #[test]
    fn answers_of_the_script_are_understood() {
        let line = r#"{"is":"open","pid":7,"state":"playing","title":"T","artist":"","track":0,
            "position":1.5,"duration":200,"uri":"spotify:track:x"}"#
            .replace('\n', "");
        let player = answer(&line).unwrap().unwrap();
        assert_eq!(player.pid, Some(7));
        assert_eq!(player.artist, None);
        assert_eq!(player.track_number, None);
        assert_eq!(player.url.unwrap(), "https://open.spotify.com/track/x");
        assert!(answer(r#"{"is":"closed"}"#).unwrap().is_none());
        assert!(
            answer(r#"{"is":"failed","code":-600,"message":""}"#)
                .unwrap()
                .is_none()
        );
        for (line, code) in [
            (
                r#"{"is":"failed","code":-1743,"message":""}"#,
                ErrorCode::AccessDenied,
            ),
            (
                r#"{"is":"failed","code":-1712,"message":""}"#,
                ErrorCode::BrokenSource,
            ),
            ("", ErrorCode::BrokenSource),
        ] {
            assert_eq!(answer(line).unwrap_err().code, code, "{line}");
        }
    }
}
