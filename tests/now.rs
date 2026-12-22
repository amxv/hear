//! What media players say, from players that HEAR_TEST_PLAYERS describes. Its
//! settings are documented in `crates/hear-core/src/players/replay.rs`.

mod support;

use std::collections::BTreeSet;
use std::process::Command;
use std::time::{Duration, Instant};

use clap::CommandFactory;
use serde_json::{Value, json};
use support::{Finished, Sandbox};

fn now(sandbox: &Sandbox, players: &Value, args: &[&str]) -> Command {
    let mut command = sandbox.hear("", &[&["now"], args].concat());
    command.env("HEAR_TEST_PLAYERS", players.to_string());
    command
}

fn run(players: &Value, args: &[&str]) -> Finished {
    Finished(now(&Sandbox::new(), players, args).output().unwrap())
}

/// A player with only what every player tells.
fn player(name: &str, state: &str) -> Value {
    json!({"player": {
        "name": name, "id": format!("test.{name}"), "provider": "replay", "state": state,
    }})
}

fn names(result: &Value) -> Vec<(&str, bool)> {
    result["players"]
        .as_array()
        .unwrap()
        .iter()
        .map(|player| {
            (
                player["name"].as_str().unwrap(),
                player["current"].as_bool().unwrap(),
            )
        })
        .collect()
}

#[test]
fn every_detail_of_a_track_is_passed_on() {
    let mut track = json!({
        "name": "Spotify", "id": "com.spotify.client", "provider": "replay", "pid": 42,
        "state": "playing", "title": "Title", "artist": "One, Two", "album": "Album",
        "albumArtist": "All", "trackNumber": 4, "discNumber": 1, "positionSeconds": 65.5,
        "durationSeconds": 200.0, "url": "https://open.spotify.com/track/x",
        "artworkUrl": "https://i.scdn.co/image/x", "spotifyUri": "spotify:track:x",
    });
    let players = json!([{"player": track}]);
    let result = run(&players, &["--json"]).result("nowPlaying");
    track["current"] = json!(true);
    assert_eq!(
        result,
        json!({"schemaVersion": 1, "players": [track], "unavailable": [], "limitedTo": null})
    );
    let text = run(&players, &[]);
    assert_eq!(text.status(), 0);
    assert_eq!(
        text.stdout(),
        "Spotify · playing\nTitle · One, Two · Album\n\
         1:05 of 3:20 · disc 1 · track 4 · https://open.spotify.com/track/x\n"
    );
}

#[test]
fn unknown_details_are_null() {
    let players = json!([player("Radio", "paused")]);
    let result = run(&players, &["--json"]).result("nowPlaying");
    let radio = &result["players"][0];
    assert_eq!(radio["state"], "paused");
    for key in [
        "pid",
        "title",
        "trackNumber",
        "durationSeconds",
        "spotifyUri",
    ] {
        assert_eq!(radio[key], Value::Null, "{key}");
    }
    assert_eq!(run(&players, &[]).stdout(), "Radio · paused\n");
}

#[test]
fn no_open_player_is_an_answer() {
    for players in [json!([]), json!([{"closed": "A"}, {"closed": "B"}])] {
        let result = run(&players, &["--json"]).result("nowPlaying");
        assert_eq!(result["players"], json!([]));
        assert_eq!(run(&players, &[]).stdout(), "No media player is open.\n");
    }
}

#[test]
fn the_choice_between_several_players_is_the_callers() {
    let players = json!([
        player("Stopped", "stopped"),
        player("Paused", "paused"),
        player("Playing", "playing"),
    ]);
    let result = run(&players, &["--json"]).result("nowPlaying");
    assert_eq!(
        names(&result),
        [("Playing", true), ("Paused", false), ("Stopped", false)]
    );
    let players = json!([
        player("Paused", "paused"),
        player("B", "playing"),
        player("A", "playing"),
    ]);
    let result = run(&players, &["--json"]).result("nowPlaying");
    assert_eq!(
        names(&result),
        [("A", false), ("B", false), ("Paused", false)]
    );
    assert_eq!(
        run(&players, &[]).stdout(),
        "A · playing\n\nB · playing\n\nPaused · paused\n"
    );
}

#[test]
fn refusals_say_what_to_do() {
    for code in ["access_denied", "unsupported", "broken_source"] {
        for players in [
            json!({"error": code}),
            json!([{"error": code}, player("Paused", "paused")]),
        ] {
            let error = run(&players, &["--json"]).error(code, 1);
            assert!(error["hint"].is_string(), "{error}");
        }
    }
    // It is known what plays, so the failure is only a remark.
    let players = json!([{"error": "access_denied"}, player("Radio", "playing")]);
    let result = run(&players, &["--json"]).result("nowPlaying");
    assert_eq!(names(&result), [("Radio", true)]);
    assert_eq!(result["unavailable"][0]["code"], "access_denied");
    let text = run(&players, &[]);
    assert!(
        text.stdout()
            .starts_with("Radio · playing\n\nThe test player failed")
    );
}

#[test]
fn players_that_hang_share_one_deadline() {
    let begun = Instant::now();
    let players = json!([{"stall": "A"}, {"stall": "B"}, player("Paused", "paused")]);
    let error = run(&players, &["--json"]).error("timeout", 1);
    assert_eq!(error["message"], "A does not answer. B does not answer");
    assert!(begun.elapsed() < Duration::from_secs(5), "{begun:?}");

    let begun = Instant::now();
    let players = json!([{"stall": "A"}, player("Radio", "playing")]);
    let result = run(&players, &["--json"]).result("nowPlaying");
    assert!(begun.elapsed() < Duration::from_secs(5), "{begun:?}");
    assert_eq!(names(&result), [("Radio", true)]);
    assert_eq!(result["unavailable"][0]["name"], "A");
    assert_eq!(result["unavailable"][0]["code"], "timeout");
}

#[test]
fn titles_cannot_control_the_terminal() {
    let mut players = json!([player("Web", "playing")]);
    players[0]["player"]["title"] = json!("a\u{1b}[2Jb\nc");
    assert_eq!(run(&players, &[]).stdout(), "Web · playing\na [2Jb c\n");
    let result = run(&players, &["--json"]).result("nowPlaying");
    assert_eq!(result["players"][0]["title"], "a\u{1b}[2Jb\nc");
}

#[cfg(unix)]
#[test]
fn an_interrupt_does_not_wait_for_a_player() {
    use std::process::Stdio;
    let sandbox = Sandbox::new();
    let child = now(&sandbox, &json!([{"stall": "A"}]), &["--json"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(500));
    let sent = Instant::now();
    let killed = Command::new("kill")
        .args(["-s", "INT", &child.id().to_string()])
        .status()
        .unwrap();
    assert!(killed.success());
    let ended = Finished(child.wait_with_output().unwrap());
    assert!(sent.elapsed() < Duration::from_secs(1));
    ended.error("interrupted", 130);
}

/// Runs every command there is and looks for a trace of a question to a player.
#[test]
fn no_other_command_asks_a_player() {
    let sandbox = Sandbox::new();
    let log = sandbox.path("lookups");
    let run = |args: &[&str]| {
        sandbox
            .hear("channels=2,pace=realtime", args)
            .env("HEAR_TEST_PLAYERS_LOG", &log)
            .output()
            .unwrap()
    };
    let mut watch = sandbox
        .hear("pace=realtime", &["watch"])
        .env("HEAR_TEST_PLAYERS_LOG", &log)
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    let mut tested = BTreeSet::from(["watch".to_owned()]);
    let take = sandbox.path("take.wav");
    let take = take.to_str().unwrap();
    for (args, status) in [
        (&["record", "0.5", take, "--json"][..], 0),
        (&["record", "0.5", "--app", "Player", "--events"], 0),
        (&["wait", "--sound"], 0),
        (&["assert", "--audible"], 0),
        (&["last", "1"], 0),
        (&["status", "--json"], 0),
        (&["devices"], 0),
        (&["apps", "--json"], 0),
        (&["info", take], 0),
        (&["cut", take, "0", "0.2"], 0),
        (&["convert", take, "take.flac"], 0),
        (&["stop"], 0),
        (&["--help"], 0),
        (&["now", "--help"], 0),
        (&["now", "--wrong"], 2),
    ] {
        let done = run(args);
        let stderr = String::from_utf8_lossy(&done.stderr);
        assert_eq!(done.status.code(), Some(status), "{args:?} {stderr}");
        if status == 0 {
            tested.insert(args[0].to_owned());
        }
    }
    assert!(watch.wait().unwrap().success());
    // These two run until their reader has enough.
    for command in ["monitor", "stream"] {
        let mut child = sandbox
            .hear("pace=realtime", &[command])
            .env("HEAR_TEST_PLAYERS_LOG", &log)
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_millis(500));
        drop(child.stdout.take());
        assert!(child.wait().unwrap().success(), "{command}");
        tested.insert(command.to_owned());
    }
    for command in hear::cli::Cli::command().get_subcommands() {
        let name = command.get_name();
        assert!(
            name == "now" || tested.contains(name),
            "{name} is not tested"
        );
    }
    assert!(!log.exists(), "a command asked a player");

    let asked = now(&sandbox, &json!([]), &[])
        .env("HEAR_TEST_PLAYERS_LOG", &log)
        .output()
        .unwrap();
    assert!(asked.status.success());
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "asked\n");
}
