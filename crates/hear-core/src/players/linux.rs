//! Players on Linux, through MPRIS on the session's D-Bus.
//!
//! Players are addressed by the unique name of their connection. The bus would start
//! a closed player that is addressed by its well-known name.

use std::collections::HashMap;
use std::time::Instant;

use serde::Serialize;
use zbus::wire::{DynamicType, OwnedVariant, Type, Variant};
use zbus::{Connection, Error, block_on, fdo};

use super::{Asked, Player, PlayerState, link, number, seconds, spotify_uri, spotify_url, text};
use crate::cancel::CancelToken;
use crate::error::{ErrorCode, HearError, Result};
use crate::worker::start;

const PROVIDER: &str = "mpris";
pub(super) const LIMITED_TO: Option<&[&str]> = None;

const PREFIX: &str = "org.mpris.MediaPlayer2.";
const ROOT: &str = "org.mpris.MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
const PATH: &str = "/org/mpris/MediaPlayer2";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const BUS: &str = "org.freedesktop.DBus";
const BUS_PATH: &str = "/org/freedesktop/DBus";
/// Repeats what another player says.
const REPEATER: &str = "playerctld";
/// Stands between the bus and a player in a Flatpak sandbox.
const SANDBOX_PROXY: &str = "xdg-dbus-proxy";

type Values = HashMap<String, OwnedVariant>;

pub(super) fn ask(end: Instant, cancel: &CancelToken) -> Result<Vec<Asked>> {
    let found = start("hear-players", || block_on(open_players()))?;
    let Some(found) = found.wait(end, cancel)? else {
        return Err(
            HearError::new(ErrorCode::Timeout, "The D-Bus session does not answer")
                .with_hint("Sign in again, then retry."),
        );
    };
    found?
        .into_iter()
        .map(|(id, owner)| {
            let (player, name) = (id.clone(), id.clone());
            Asked::new(&id, &id, move || {
                block_on(look(&player, &owner)).or_else(|error| failure(&name, &error))
            })
        })
        .collect()
}

/// The end of the bus name and the connection of every open player.
async fn open_players() -> Result<Vec<(String, String)>> {
    let no_session = |error: Error| {
        HearError::new(
            ErrorCode::Unsupported,
            format!("Cannot reach the D-Bus session: {error}"),
        )
        .with_hint("Run hear inside the desktop session whose players you mean.")
    };
    let bus = Connection::session().await.map_err(no_session)?;
    let names: Vec<String> = call(&bus, BUS, BUS_PATH, BUS, "ListNames", &())
        .await
        .map_err(no_session)?;
    let mut players: Vec<(String, String)> = Vec::new();
    for name in names {
        let Some(id) = name.strip_prefix(PREFIX).filter(|&id| id != REPEATER) else {
            continue;
        };
        // A name without an owner belongs to a player that has just closed.
        let owner: zbus::Result<String> =
            call(&bus, BUS, BUS_PATH, BUS, "GetNameOwner", &name).await;
        if let Ok(owner) = owner
            // One player may have several names.
            && !players.iter().any(|(_, known)| *known == owner)
        {
            players.push((id.to_owned(), owner));
        }
    }
    Ok(players)
}

async fn look(id: &str, owner: &str) -> zbus::Result<Option<Player>> {
    let bus = Connection::session().await?;
    let values: Values = call(&bus, owner, PATH, PROPERTIES, "GetAll", &PLAYER).await?;
    let name: zbus::Result<OwnedVariant> =
        call(&bus, owner, PATH, PROPERTIES, "Get", &(ROOT, "Identity")).await;
    let pid: zbus::Result<u32> = call(
        &bus,
        BUS,
        BUS_PATH,
        BUS,
        "GetConnectionUnixProcessID",
        &owner,
    )
    .await;
    let name = name.ok().and_then(|name| words(&name));
    let pid = pid.ok().filter(|&pid| !is_proxy(pid));
    Ok(Some(player(id, name, pid, &values)))
}

async fn call<B, R>(
    bus: &Connection,
    to: &str,
    path: &str,
    interface: &str,
    method: &str,
    body: &B,
) -> zbus::Result<R>
where
    B: Serialize + DynamicType,
    R: serde::de::DeserializeOwned + Type,
{
    let reply = bus
        .call_method(Some(to), path, Some(interface), method, body)
        .await?;
    reply.body().deserialize()
}

fn failure(id: &str, error: &Error) -> Result<Option<Player>> {
    if let Error::FDO(error) = error {
        match **error {
            // The bus says so when the player has closed.
            fdo::Error::ServiceUnknown(_)
            | fdo::Error::NameHasNoOwner(_)
            | fdo::Error::NoReply(_)
            | fdo::Error::Disconnected(_) => return Ok(None),
            fdo::Error::AccessDenied(_) => {
                return Err(HearError::new(
                    ErrorCode::AccessDenied,
                    format!("The D-Bus session does not let hear look at {id}"),
                )
                .with_hint("Run hear outside of the sandbox or container it is in."));
            }
            _ => {}
        }
    }
    Err(HearError::new(
        ErrorCode::BrokenSource,
        format!("{id} gave no usable answer: {error}"),
    )
    .with_hint(format!("Start {id} again, then retry.")))
}

fn is_proxy(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/comm"))
        .is_ok_and(|name| name.trim() == SANDBOX_PROXY)
}

fn player(id: &str, name: Option<String>, pid: Option<u32>, values: &Values) -> Player {
    let state = values.get("PlaybackStatus").and_then(|value| words(value));
    let state = match state.as_deref() {
        Some("Playing") => PlayerState::Playing,
        Some("Paused") => PlayerState::Paused,
        _ => PlayerState::Stopped,
    };
    let track: Values = values
        .get("Metadata")
        .filter(|_| state != PlayerState::Stopped)
        .and_then(|track| track.try_clone().ok()?.try_into().ok())
        .unwrap_or_default();
    let words = |key: &str| track.get(key).and_then(|value| words(value));
    let count = |key: &str| track.get(key).and_then(|value| amount(value));
    let micros = |value: f64| seconds(value / 1e6);
    let page = words("xesam:url");
    let uri = words("mpris:trackid")
        .as_deref()
        .and_then(spotify_uri)
        .or_else(|| page.as_deref().and_then(spotify_uri));
    Player {
        name: name.unwrap_or_else(|| id.to_owned()),
        id: id.to_owned(),
        provider: PROVIDER.to_owned(),
        pid,
        current: false,
        state,
        title: words("xesam:title"),
        artist: words("xesam:artist"),
        album: words("xesam:album"),
        album_artist: words("xesam:albumArtist"),
        track_number: count("xesam:trackNumber").and_then(|value| number(value as i64)),
        disc_number: count("xesam:discNumber").and_then(|value| number(value as i64)),
        position_seconds: values
            .get("Position")
            .filter(|_| state != PlayerState::Stopped)
            .and_then(|value| amount(value))
            .and_then(micros),
        // Live streams have no length or a length of zero.
        duration_seconds: count("mpris:length")
            .filter(|&length| length > 0.0)
            .and_then(micros),
        url: page
            .as_deref()
            .and_then(link)
            .or_else(|| uri.as_deref().and_then(spotify_url)),
        artwork_url: words("mpris:artUrl").as_deref().and_then(link),
        spotify_uri: uri,
    }
}

/// A text or a list of texts, as for several artists. Players mix them up.
fn words(value: &Variant) -> Option<String> {
    match value {
        Variant::Str(value) => text(value.as_str()),
        Variant::ObjectPath(value) => text(value.as_str()),
        Variant::Variant(value) => words(value),
        Variant::Array(values) => {
            let values: Vec<String> = values.inner().iter().filter_map(words).collect();
            text(&values.join(", "))
        }
        _ => None,
    }
}

/// A number of any type. Players do not agree on one for lengths.
fn amount(value: &Variant) -> Option<f64> {
    match value {
        Variant::I32(value) => Some(f64::from(*value)),
        Variant::U32(value) => Some(f64::from(*value)),
        Variant::I64(value) => Some(*value as f64),
        Variant::U64(value) => Some(*value as f64),
        Variant::F64(value) => Some(*value),
        Variant::Variant(value) => amount(value),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owned(value: Variant) -> OwnedVariant {
        value.try_into_owned().unwrap()
    }

    fn values(state: &str, track: HashMap<&str, Variant>) -> Values {
        HashMap::from([
            ("PlaybackStatus".to_owned(), owned(Variant::from(state))),
            ("Position".to_owned(), owned(Variant::from(1_500_000_i64))),
            ("Metadata".to_owned(), owned(Variant::from(track))),
        ])
    }

    #[test]
    fn spotify_metadata_is_kept_whole() {
        let track = HashMap::from([
            ("mpris:trackid", Variant::from("/com/spotify/track/abc")),
            ("mpris:length", Variant::from(200_000_000_u64)),
            ("mpris:artUrl", Variant::from("https://i.scdn.co/image/1")),
            ("xesam:album", Variant::from("Album")),
            ("xesam:albumArtist", Variant::from(vec!["All"])),
            ("xesam:artist", Variant::from(vec!["One", "Two"])),
            ("xesam:discNumber", Variant::from(1_i32)),
            ("xesam:title", Variant::from("Title")),
            ("xesam:trackNumber", Variant::from(4_i32)),
            (
                "xesam:url",
                Variant::from("https://open.spotify.com/track/abc"),
            ),
        ]);
        let found = player("spotify", None, Some(7), &values("Playing", track));
        assert_eq!(
            serde_json::to_value(&found).unwrap(),
            serde_json::json!({
                "name": "spotify", "id": "spotify", "provider": "mpris", "pid": 7,
                "current": false, "state": "playing", "title": "Title",
                "artist": "One, Two", "album": "Album", "albumArtist": "All",
                "trackNumber": 4, "discNumber": 1, "positionSeconds": 1.5,
                "durationSeconds": 200.0, "url": "https://open.spotify.com/track/abc",
                "artworkUrl": "https://i.scdn.co/image/1", "spotifyUri": "spotify:track:abc",
            })
        );
    }

    #[test]
    fn missing_and_odd_metadata_is_unknown() {
        let odd = HashMap::from([
            ("mpris:length", Variant::from(0_i64)),
            ("mpris:artUrl", Variant::from("data:image/png;base64,AAAA")),
            ("xesam:artist", Variant::from(vec![""])),
            ("xesam:title", Variant::from(5_i32)),
        ]);
        let found = player("odd", Some("Odd".to_owned()), None, &values("Paused", odd));
        assert_eq!(found.state, PlayerState::Paused);
        assert_eq!(found.position_seconds, Some(1.5));
        for value in [&found.title, &found.artist, &found.artwork_url] {
            assert_eq!(*value, None);
        }
        assert_eq!(found.duration_seconds, None);
        let empty = player("empty", None, None, &Values::new());
        assert_eq!(empty.state, PlayerState::Stopped);
        assert_eq!(empty.position_seconds, None);
    }
}
