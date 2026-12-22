//! Players on Windows, through the media controls that the system shows for every
//! program with a media session.

use std::time::{Duration, Instant, SystemTime};

use windows::ApplicationModel::AppInfo;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::core::{Error, HRESULT, HSTRING};

use super::{Asked, Player, PlayerState, number, seconds, text};
use crate::cancel::CancelToken;
use crate::error::{ErrorCode, HearError, Result};
use crate::worker::start;

const PROVIDER: &str = "mediaControls";
pub(super) const LIMITED_TO: Option<&[&str]> = None;

/// E_ACCESSDENIED.
const ACCESS_DENIED: HRESULT = HRESULT(0x8007_0005_u32.cast_signed());
/// The player or its session is gone: RPC_E_DISCONNECTED, RPC_E_SERVER_DIED,
/// RPC_E_SERVER_DIED_DNE and RPC_S_SERVER_UNAVAILABLE.
const GONE: [HRESULT; 4] = [
    HRESULT(0x8001_0108_u32.cast_signed()),
    HRESULT(0x8001_0007_u32.cast_signed()),
    HRESULT(0x8001_0012_u32.cast_signed()),
    HRESULT(0x8007_06BA_u32.cast_signed()),
];
/// From the epoch of Windows, 1601, to that of Unix.
const EPOCHS_APART: Duration = Duration::from_secs(11_644_473_600);
/// Windows counts time in units of 100 ns.
const TICKS: f64 = 1e7;

pub(super) fn ask(end: Instant, cancel: &CancelToken) -> Result<Vec<Asked>> {
    let found = start("hear-players", sessions)?;
    let Some(found) = found.wait(end, cancel)? else {
        return Err(HearError::new(
            ErrorCode::Timeout,
            "The media controls of Windows do not answer",
        )
        .with_hint("Close players that no longer react, then retry. One can hold up the others."));
    };
    found
        .map_err(|error| no_controls(&error))?
        .into_iter()
        .map(|(id, session)| {
            let (name, player) = (app_name(&id).to_owned(), id.clone());
            let failed = name.clone();
            Asked::new(&name, &id, move || {
                look(&player, &session).or_else(|error| failure(&failed, &error))
            })
        })
        .collect()
}

/// Every media session with the identifier of its application. Windows itself hangs
/// here while a player with a session is suspended, and then tells about none.
fn sessions() -> windows::core::Result<Vec<(String, Session)>> {
    let sessions = Manager::RequestAsync()?.join()?.GetSessions()?;
    Ok(sessions
        .into_iter()
        .filter_map(|session| {
            let id = session.SourceAppUserModelId().ok()?;
            Some((id.to_string_lossy(), session))
        })
        .collect())
}

fn look(id: &str, session: &Session) -> windows::core::Result<Option<Player>> {
    let info = session.GetPlaybackInfo()?;
    let state = match info.PlaybackStatus()? {
        Status::Closed => return Ok(None),
        Status::Playing => PlayerState::Playing,
        Status::Changing => PlayerState::Changing,
        Status::Paused => PlayerState::Paused,
        _ => PlayerState::Stopped,
    };
    let track = session.TryGetMediaPropertiesAsync()?.join()?;
    let words = |value: windows::core::Result<HSTRING>| {
        value.ok().and_then(|value| text(&value.to_string_lossy()))
    };
    // Windows keeps the last track of a player that has stopped.
    let known = state != PlayerState::Stopped;
    let rate = match state {
        PlayerState::Playing => info
            .PlaybackRate()
            .and_then(|rate| rate.Value())
            .unwrap_or(1.0),
        _ => 0.0,
    };
    let (position, duration) = known
        .then(|| timeline(session, rate))
        .and_then(windows::core::Result::ok)
        .flatten()
        .unzip();
    let words = |value| known.then(|| words(value)).flatten();
    Ok(Some(Player {
        name: display_name(id).unwrap_or_else(|| app_name(id).to_owned()),
        id: id.to_owned(),
        provider: PROVIDER.to_owned(),
        // Windows does not tell which process a session belongs to.
        pid: None,
        current: false,
        state,
        title: words(track.Title()),
        artist: words(track.Artist()),
        album: words(track.AlbumTitle()),
        album_artist: words(track.AlbumArtist()),
        track_number: track
            .TrackNumber()
            .ok()
            .filter(|_| known)
            .and_then(|value| number(value.into())),
        disc_number: None,
        position_seconds: position.and_then(seconds),
        duration_seconds: duration.and_then(seconds),
        url: None,
        artwork_url: None,
        spotify_uri: None,
    }))
}

/// Position and length in seconds, if the player reports them. It does so only now
/// and then, so the position has moved on since.
fn timeline(session: &Session, rate: f64) -> windows::core::Result<Option<(f64, f64)>> {
    let timeline = session.GetTimelineProperties()?;
    let start = timeline.StartTime()?.Duration;
    let length = (timeline.EndTime()?.Duration - start) as f64 / TICKS;
    if length <= 0.0 {
        return Ok(None);
    }
    let reported = (timeline.Position()?.Duration - start) as f64 / TICKS;
    let updated = timeline.LastUpdatedTime()?.UniversalTime as f64 / TICKS;
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        + EPOCHS_APART;
    let since = (now.as_secs_f64() - updated).max(0.0);
    Ok(Some(((reported + since * rate).clamp(0.0, length), length)))
}

/// The name people know an application by, which only installed ones have.
fn display_name(id: &str) -> Option<String> {
    let name = AppInfo::GetFromAppUserModelId(&HSTRING::from(id))
        .and_then(|app| app.DisplayInfo())
        .and_then(|info| info.DisplayName())
        .ok()?;
    text(&name.to_string_lossy())
}

/// A readable part of an identifier such as `Spotify.exe` or `Vendor.App_1a2b!App`.
fn app_name(id: &str) -> &str {
    let id = id.rsplit(['\\', '/']).next().unwrap_or(id);
    let name = id.split_once('!').map_or(id, |(_, app)| app);
    name.strip_suffix(".exe").unwrap_or(name)
}

fn no_controls(error: &Error) -> HearError {
    let code = match error.code() {
        ACCESS_DENIED => ErrorCode::AccessDenied,
        _ => ErrorCode::Unsupported,
    };
    HearError::new(
        code,
        format!("Cannot reach the media controls of Windows: {error}"),
    )
    .with_hint("Run hear on Windows 10 version 1809 or later, signed in to the desktop whose players you mean.")
}

fn failure(name: &str, error: &Error) -> Result<Option<Player>> {
    if GONE.contains(&error.code()) {
        return Ok(None);
    }
    let code = match error.code() {
        ACCESS_DENIED => ErrorCode::AccessDenied,
        _ => ErrorCode::BrokenSource,
    };
    Err(
        HearError::new(code, format!("{name} gave no usable answer: {error}"))
            .with_hint(format!("Start {name} again, then retry.")),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_become_names() {
        for (id, name) in [
            ("Spotify.exe", "Spotify"),
            ("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify", "Spotify"),
            (r"C:\Apps\Player.exe", "Player"),
            ("308046B0AF4A39CB", "308046B0AF4A39CB"),
        ] {
            assert_eq!(app_name(id), name);
        }
    }
}
