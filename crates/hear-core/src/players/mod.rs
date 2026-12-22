//! What media players say they are playing.
//!
//! Only [`now`] asks, and nothing else in hear calls it. Each system has one public
//! interface for this, in a file of its own: the scripting interface of single
//! players on macOS, the media controls of Windows and MPRIS on Linux. None of them
//! starts a player, controls one or downloads anything.
//!
//! Every player is asked at the same time and all share one deadline, so a player
//! that hangs costs neither the answers of the others nor more than that time.
//!
//! No player answering "playing" means that nothing plays only if every player
//! answered. Otherwise the question is open, and that is an error.

use std::any::Any;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::cancel::CancelToken;
use crate::error::{ErrorCode, HearError, Result};
use crate::worker::{Pending, start};

#[cfg(feature = "native")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(windows, path = "windows.rs")]
mod platform;
#[cfg(feature = "replay")]
pub mod replay;

/// How long all players together may take. The command promises five seconds.
const LIMIT: Duration = Duration::from_millis(4500);

/// What a player is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlayerState {
    Playing,
    /// Between two tracks. Only Windows tells.
    Changing,
    Paused,
    Stopped,
}

/// One open player and its track. What the player does not tell is `None`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Player {
    pub name: String,
    /// The system's identifier: a bundle identifier, the end of an MPRIS bus name or
    /// an application user model ID.
    pub id: String,
    /// The interface that answered: `appleEvents`, `mediaControls` or `mpris`.
    pub provider: String,
    /// The process of the player. `--pid` takes it.
    pub pid: Option<u32>,
    /// Whether this is the player to look at, see [`now`].
    #[serde(default)]
    pub current: bool,
    pub state: PlayerState,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub track_number: Option<u32>,
    pub disc_number: Option<u32>,
    pub position_seconds: Option<f64>,
    pub duration_seconds: Option<f64>,
    /// A link to the track.
    pub url: Option<String>,
    /// A link to the cover. It is never downloaded.
    pub artwork_url: Option<String>,
    /// Such as `spotify:track:…`.
    pub spotify_uri: Option<String>,
}

/// A player that is open but did not say what it plays.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Unavailable {
    pub name: String,
    pub id: String,
    pub code: ErrorCode,
    pub message: String,
    pub hint: Option<String>,
}

/// The answer of every open player.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NowPlaying {
    /// The current player first, then the others, those playing before the rest.
    pub players: Vec<Player>,
    /// Players that failed to answer while another one was playing.
    pub unavailable: Vec<Unavailable>,
    /// The only players hear can ask on this system. `None` when every player that
    /// uses the system's media controls is asked.
    pub limited_to: Option<&'static [&'static str]>,
}

/// A question to one player, already on its way.
struct Asked {
    name: String,
    id: String,
    /// `Ok(None)` when the player has closed meanwhile.
    answer: Pending<Result<Option<Player>>>,
    /// Set while the system asks a person whether hear may ask the player.
    prompted: Arc<AtomicBool>,
    /// Released with the question, such as a child process to end.
    _held: Option<Box<dyn Any>>,
}

impl Asked {
    fn new(
        name: &str,
        id: &str,
        work: impl FnOnce() -> Result<Option<Player>> + Send + 'static,
    ) -> Result<Asked> {
        Ok(Asked {
            name: name.to_owned(),
            id: id.to_owned(),
            answer: start("hear-player", work)?,
            prompted: Arc::default(),
            _held: None,
        })
    }

    fn unanswered(&self) -> HearError {
        let name = &self.name;
        if self.prompted.load(Ordering::Relaxed) {
            return HearError::new(
                ErrorCode::AccessDenied,
                format!("macOS is asking whether hear may look at {name}"),
            )
            .with_hint("Answer the macOS prompt, then retry. hear only reads what is playing.");
        }
        HearError::new(ErrorCode::Timeout, format!("{name} does not answer"))
            .with_hint(format!("Close {name} or start it again, then retry."))
    }
}

/// Asks every open player what it is doing.
///
/// The current player is the one that plays, or the one that is paused if none does,
/// or else the one that is stopped. If several are, none is current and the caller
/// has to choose. No open player is a valid, empty answer.
///
/// # Errors
///
/// Fails if a player does not answer and none of the others is playing, because then
/// nobody knows whether something plays.
pub fn now(cancel: &CancelToken) -> Result<NowPlaying> {
    let end = Instant::now() + LIMIT;
    let mut players = Vec::new();
    let mut failed = Vec::new();
    for asked in ask(end, cancel)? {
        match asked.answer.wait(end, cancel)? {
            Some(Ok(Some(player))) => players.push(player),
            Some(Ok(None)) => {}
            Some(Err(error)) => failed.push((asked, error)),
            None => {
                let error = asked.unanswered();
                failed.push((asked, error));
            }
        }
    }
    if cancel.is_cancelled() {
        return Err(HearError::new(ErrorCode::Interrupted, "Interrupted"));
    }
    arrange(&mut players);
    let playing = players.first().is_some_and(|player| active(player.state));
    if !playing && let Some((_, first)) = failed.first() {
        let messages: Vec<&str> = failed.iter().map(|(_, e)| e.message.as_str()).collect();
        let error = HearError::new(first.code, messages.join(". "));
        return Err(match &first.hint {
            Some(hint) => error.with_hint(hint),
            None => error,
        });
    }
    Ok(NowPlaying {
        players,
        unavailable: failed
            .into_iter()
            .map(|(asked, error)| Unavailable {
                name: asked.name.clone(),
                id: asked.id.clone(),
                code: error.code,
                message: error.message.clone(),
                hint: error.hint.clone(),
            })
            .collect(),
        limited_to: limited_to(),
    })
}

fn active(state: PlayerState) -> bool {
    matches!(state, PlayerState::Playing | PlayerState::Changing)
}

/// Marks the current player and sorts it first.
fn arrange(players: &mut [Player]) {
    let rank = |player: &Player| (!active(player.state), player.state == PlayerState::Stopped);
    players.sort_by_cached_key(|player| (rank(player), player.name.clone(), player.id.clone()));
    let best = players.first().map(rank);
    let alone = players
        .iter()
        .filter(|player| Some(rank(player)) == best)
        .count()
        == 1;
    for (index, player) in players.iter_mut().enumerate() {
        player.current = alone && index == 0;
    }
}

/// Finds the open players and starts asking each of them.
fn ask(end: Instant, cancel: &CancelToken) -> Result<Vec<Asked>> {
    #[cfg(feature = "replay")]
    {
        replay::note_lookup();
        if let Some(asked) = replay::ask() {
            return asked;
        }
    }
    #[cfg(feature = "native")]
    return platform::ask(end, cancel);
    #[cfg(not(feature = "native"))]
    {
        let _ = (end, cancel);
        Err(HearError::new(
            ErrorCode::Unsupported,
            "This build of hear cannot ask media players",
        )
        .with_hint("Install a release build of hear."))
    }
}

fn limited_to() -> Option<&'static [&'static str]> {
    #[cfg(feature = "replay")]
    if replay::is_set() {
        return None;
    }
    #[cfg(feature = "native")]
    return platform::LIMITED_TO;
    #[cfg(not(feature = "native"))]
    None
}

/// Text that says something.
fn text(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

/// A link that leads somewhere. Some players embed the whole cover instead.
#[cfg_attr(windows, allow(dead_code, reason = "Windows gives no links"))]
fn link(value: &str) -> Option<String> {
    ["https://", "http://", "file:"]
        .iter()
        .any(|scheme| value.starts_with(scheme))
        .then(|| value.to_owned())
}

/// A number of a track or disc, which players leave at zero when they have none.
fn number(value: i64) -> Option<u32> {
    u32::try_from(value).ok().filter(|&number| number > 0)
}

/// A length or position a player can mean.
fn seconds(value: f64) -> Option<f64> {
    (value.is_finite() && value >= 0.0).then_some(value)
}

/// Spotify's own name for a track, from any of the forms it uses: `spotify:track:ID`,
/// `/com/spotify/track/ID` and `https://open.spotify.com/track/ID`.
#[cfg_attr(windows, allow(dead_code, reason = "Windows gives no identifiers"))]
fn spotify_uri(value: &str) -> Option<String> {
    if value.starts_with("spotify:") {
        return Some(value.to_owned());
    }
    let (kind, id) = value
        .strip_prefix("/com/spotify/")
        .or_else(|| value.strip_prefix("https://open.spotify.com/"))?
        .split_once('/')?;
    let id = id.split(['?', '/']).next()?;
    (!id.is_empty()).then(|| format!("spotify:{kind}:{id}"))
}

/// The web page of what a Spotify identifier names, if it has one.
#[cfg_attr(windows, allow(dead_code, reason = "Windows gives no identifiers"))]
fn spotify_url(uri: &str) -> Option<String> {
    let (kind, id) = uri.strip_prefix("spotify:")?.split_once(':')?;
    matches!(kind, "track" | "episode").then(|| format!("https://open.spotify.com/{kind}/{id}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player(name: &str, state: PlayerState) -> Player {
        Player {
            name: name.to_owned(),
            id: name.to_owned(),
            provider: "test".to_owned(),
            pid: None,
            current: false,
            state,
            title: None,
            artist: None,
            album: None,
            album_artist: None,
            track_number: None,
            disc_number: None,
            position_seconds: None,
            duration_seconds: None,
            url: None,
            artwork_url: None,
            spotify_uri: None,
        }
    }

    #[test]
    fn the_current_player_is_the_most_active_one_if_it_is_alone() {
        use PlayerState::{Changing, Paused, Playing, Stopped};
        for (states, current) in [
            (&[][..], None),
            (&[Stopped], Some("0")),
            (&[Paused, Playing, Stopped], Some("1")),
            (&[Stopped, Paused], Some("1")),
            (&[Paused, Changing], Some("1")),
            (&[Playing, Paused, Playing], None),
            (&[Playing, Changing], None),
            (&[Paused, Paused, Stopped], None),
        ] {
            let mut players: Vec<Player> = states
                .iter()
                .enumerate()
                .map(|(index, &state)| player(&index.to_string(), state))
                .collect();
            arrange(&mut players);
            let found: Vec<&str> = players
                .iter()
                .filter(|player| player.current)
                .map(|player| player.name.as_str())
                .collect();
            assert_eq!(found, Vec::from_iter(current), "{states:?}");
            assert!(current.is_none() || players[0].current);
        }
    }

    #[test]
    fn every_form_of_a_spotify_identifier_is_understood() {
        for form in [
            "spotify:track:4uLU6hMCjMI75M1A2tKUQC",
            "/com/spotify/track/4uLU6hMCjMI75M1A2tKUQC",
            "https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC?si=1",
        ] {
            let uri = spotify_uri(form).unwrap();
            assert_eq!(uri, "spotify:track:4uLU6hMCjMI75M1A2tKUQC");
            assert_eq!(
                spotify_url(&uri).unwrap(),
                "https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC"
            );
        }
        for other in ["", "/org/mpris/1", "https://example.org/track/1"] {
            assert_eq!(spotify_uri(other), None);
        }
        assert_eq!(spotify_url("spotify:local:a:b:c:200"), None);
    }

    #[test]
    fn values_that_say_nothing_are_left_out() {
        assert_eq!(text("  "), None);
        assert_eq!(text(" a "), Some("a".to_owned()));
        assert_eq!(link("data:image/png;base64,AAAA"), None);
        assert_eq!(number(0), None);
        assert_eq!(number(-1), None);
        assert_eq!(seconds(f64::NAN), None);
        assert_eq!(seconds(-1.0), None);
    }
}
