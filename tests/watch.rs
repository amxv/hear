//! A watch and the commands that reach it, as separate processes that share
//! nothing but the private endpoint.

mod support;

use std::io::{BufRead, BufReader, Read};
use std::process::{Child, ChildStdout, Stdio};
use std::time::{Duration, Instant};

use hear_core::replay::ramp_value;
use serde_json::Value;
use support::{Sandbox, clip_path, parse, samples};

/// Every frame of this source tells its own position.
const MARKED: &str = "wave=ramp,channels=2,pace=realtime";

/// A running `hear watch --events`. Killed when dropped.
struct Watch {
    child: Child,
    events: BufReader<ChildStdout>,
    ready: Value,
}

impl Watch {
    fn start(sandbox: &Sandbox, source: &str, args: &[&str]) -> Watch {
        let mut child = sandbox
            .hear(source, &[&["watch", "--events"], args].concat())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut watch = Watch {
            events: BufReader::new(child.stdout.take().unwrap()),
            child,
            ready: Value::Null,
        };
        watch.ready = watch.event();
        assert_eq!(watch.ready["event"], "ready", "{}", watch.ready);
        watch
    }

    fn event(&mut self) -> Value {
        let mut line = String::new();
        self.events.read_line(&mut line).unwrap();
        parse("event", &line)
    }

    /// The exit status, which must come soon.
    fn end(&mut self) -> i32 {
        let started = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status.code().unwrap();
            }
            assert!(started.elapsed() < Duration::from_secs(3), "still running");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn status(sandbox: &Sandbox) -> Value {
    sandbox.run("", &["status", "--json"]).result("watchStatus")
}

/// Waits until the watch can give this much.
fn holds(sandbox: &Sandbox, seconds: f64) {
    let started = Instant::now();
    while status(sandbox)["availableSeconds"].as_f64().unwrap() < seconds {
        assert!(started.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Saves the last seconds in stereo and checks every sample against the
/// position the clip states. Returns that position.
fn exact(sandbox: &Sandbox, seconds: &str) -> u64 {
    let report = sandbox
        .run("", &["last", seconds, "--stereo", "--json"])
        .report();
    let clip = &report["clips"][0];
    let frames = (seconds.parse::<f64>().unwrap() * 48_000.0).round() as u64;
    assert_eq!(report["frames"], frames);
    let start = clip["startSeconds"].as_f64().unwrap() * 48_000.0;
    assert!((start - start.round()).abs() < 1e-3, "{start}");
    let start = start.round() as u64;
    let data = samples(clip);
    assert_eq!(data.len() as u64, frames * 2);
    let wrong = data
        .chunks(2)
        .zip(start..)
        .position(|(frame, position)| frame != [ramp_value(position, 0), ramp_value(position, 1)]);
    assert_eq!(wrong, None, "from {start}");
    std::fs::remove_file(clip_path(clip)).unwrap();
    start
}

#[test]
fn the_last_seconds_are_exact_across_many_wraps() {
    let sandbox = Sandbox::new();
    let watch = Watch::start(&sandbox, MARKED, &["--buffer", "1"]);
    assert_eq!(watch.ready["bufferSeconds"], 1.0);
    assert_eq!(watch.ready["output"]["channels"], 2);
    let mut starts = Vec::new();
    let started = Instant::now();
    holds(&sandbox, 1.0);
    while started.elapsed() < Duration::from_secs(5) {
        // Overlapping parts, asked for at the same time.
        starts.extend(std::thread::scope(|scope| {
            ["1", "0.75", "0.1", "0.01"]
                .map(|seconds| scope.spawn(|| exact(&sandbox, seconds)))
                .map(|part| part.join().unwrap())
        }));
    }
    let (first, last) = (starts.iter().min().unwrap(), starts.iter().max().unwrap());
    assert!(last - first > 3 * 48_000, "{first} to {last}");
    assert_eq!(sandbox.files(), ["hear"]);
}

#[test]
fn parts_stay_exact_while_the_history_races_ahead() {
    let sandbox = Sandbox::new();
    // Hundreds of times faster than real time, so the whole history is replaced
    // while a part is on its way.
    let _watch = Watch::start(
        &sandbox,
        "wave=ramp,channels=2,pace=fast",
        &["--buffer", "5"],
    );
    holds(&sandbox, 5.0);
    let starts = std::thread::scope(|scope| {
        [(); 4]
            .map(|()| scope.spawn(|| [(); 5].map(|()| exact(&sandbox, "5"))))
            .map(|client| client.join().unwrap())
    });
    for starts in starts {
        assert!(starts.is_sorted());
        assert!(starts[4] - starts[0] > 5 * 48_000, "{starts:?}");
    }
}

#[test]
fn a_moment_keeps_its_place_at_other_rates() {
    let sandbox = Sandbox::new();
    let source = "rate=44100,channels=1,freq=1000,sound_from=1,pace=realtime";
    let _watch = Watch::start(&sandbox, source, &["--buffer", "3"]);
    holds(&sandbox, 1.5);
    let report = sandbox
        .run("", &["last", "1.2", "take.wav", "--json"])
        .report();
    let clip = &report["clips"][0];
    assert_eq!(
        (&clip["channels"], &report["source"]["channels"]),
        (&1.into(), &1.into())
    );
    assert_eq!(report["levels"]["channels"].as_array().unwrap().len(), 1);
    assert_eq!(report["requestedSeconds"], 1.2);
    let onset = samples(clip)
        .iter()
        .position(|sample| sample.abs() > 1000)
        .unwrap();
    let at = clip["startSeconds"].as_f64().unwrap() + onset as f64 / 48_000.0;
    assert!((at - 1.0).abs() < 4.0 / 48_000.0, "{at}");
}

#[test]
fn a_watch_is_reported_and_limits_are_stated() {
    let sandbox = Sandbox::new();
    assert_eq!(status(&sandbox)["watching"], false);
    let text = sandbox.run("", &["status"]);
    assert_eq!(
        (text.status(), text.stdout()),
        (0, "No watch is running.\n")
    );
    for args in [&["last", "1", "--json"][..], &["stop", "--json"]] {
        let error = sandbox.run("", args).error("not_watching", 1);
        assert!(error["hint"].as_str().unwrap().contains("hear watch"));
    }
    assert!(sandbox.files().is_empty());

    let watch = Watch::start(&sandbox, MARKED, &["--app", "Player"]);
    holds(&sandbox, 0.5);
    let found = status(&sandbox);
    assert_eq!(found["watching"], true);
    assert_eq!(found["pid"], watch.child.id());
    assert_eq!(found["target"], watch.ready["target"]);
    assert_eq!(found["target"]["pid"], 4001);
    assert_eq!(
        (&found["bufferSeconds"], &found["losses"]),
        (&60.0.into(), &0.into())
    );
    assert!(
        sandbox
            .run("", &["status"])
            .stdout()
            .starts_with("Watching Player for ")
    );

    let error = sandbox
        .run("", &["last", "30", "--json"])
        .error("insufficient_history", 1);
    let available = error["availableSeconds"].as_f64().unwrap();
    assert!((0.5..5.0).contains(&available), "{available}");
    // What it says is there can be had.
    exact(&sandbox, &available.to_string());
    let error = sandbox
        .run("", &["last", "61", "--json"])
        .error("insufficient_history", 1);
    assert!(error["hint"].as_str().unwrap().contains("--buffer"));

    // Outputs work as they do for a recording.
    let report = sandbox
        .run("", &["last", "0.5", "take.flac", "--json"])
        .report();
    assert_eq!(report["clips"][0]["codec"], "flac");
    sandbox
        .run("", &["last", "0.5", "take.flac", "--json"])
        .error("output_exists", 1);
    assert_eq!(sandbox.files(), ["hear", "take.flac"]);
}

#[test]
fn stop_ends_the_only_watch() {
    let sandbox = Sandbox::new();
    let mut watch = Watch::start(&sandbox, MARKED, &[]);
    // A second one never opens its source.
    for args in [
        &["watch", "--json"][..],
        &["watch", "--app", "Player", "--json"],
    ] {
        let error = sandbox
            .run("open_error=internal", args)
            .error("already_watching", 1);
        assert_eq!(error["target"], watch.ready["target"]);
        let pid = format!("process {}", watch.child.id());
        assert!(error["message"].as_str().unwrap().contains(&pid));
    }
    holds(&sandbox, 0.1);
    exact(&sandbox, "0.1");

    let stopped = sandbox.run("", &["stop", "--json"]).result("watched");
    // The next one can start at once, although the first may still be leaving.
    let mut next = Watch::start(&sandbox, MARKED, &[]);
    let complete = watch.event();
    assert_eq!(complete["event"], "complete");
    for field in ["pid", "target", "seconds", "bufferSeconds", "losses"] {
        assert_eq!(complete[field], stopped[field]);
    }
    assert_eq!(watch.end(), 0);
    let text = sandbox.run("", &["stop"]);
    assert!(
        text.stdout()
            .starts_with("Stopped watching Replay source after ")
    );
    assert_eq!(next.end(), 0);
    assert_eq!(status(&sandbox)["watching"], false);
}

#[test]
fn a_killed_watch_leaves_nothing_in_the_way() {
    let sandbox = Sandbox::new();
    for _ in 0..3 {
        let mut watch = Watch::start(&sandbox, MARKED, &[]);
        holds(&sandbox, 0.05);
        exact(&sandbox, "0.05");
        watch.child.kill().unwrap();
        watch.child.wait().unwrap();
        #[cfg(unix)]
        assert!(sandbox.path("hear/watch.sock").exists());
        assert_eq!(status(&sandbox)["watching"], false);
        for args in [&["last", "0.05", "--json"][..], &["stop", "--json"]] {
            sandbox.run("", args).error("not_watching", 1);
        }
    }
}

#[test]
fn one_of_many_that_start_together_wins() {
    let sandbox = Sandbox::new();
    let mut children: Vec<_> = (0..8)
        .map(|_| {
            sandbox
                .hear(MARKED, &["watch", "--json"])
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    let started = Instant::now();
    loop {
        children.retain_mut(|child| match child.try_wait().unwrap() {
            Some(status) => {
                assert_eq!(status.code(), Some(1));
                false
            }
            None => true,
        });
        if children.len() == 1 && started.elapsed() > Duration::from_secs(1) {
            break;
        }
        assert!(!children.is_empty() && started.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(20));
    }
    holds(&sandbox, 0.1);
    exact(&sandbox, "0.1");
    sandbox.run("", &["stop", "--json"]).result("watched");
    assert!(children[0].wait().unwrap().success());
}

#[test]
fn lost_audio_starts_the_history_again() {
    let sandbox = Sandbox::new();
    let source = format!("{MARKED},loss_at=1");
    let mut watch = Watch::start(&sandbox, &source, &["--buffer", "10"]);
    let loss = watch.event();
    assert_eq!(
        (&loss["event"], &loss["atSeconds"]),
        (&"loss".into(), &1.0.into())
    );
    holds(&sandbox, 0.4);
    let found = status(&sandbox);
    assert_eq!(found["losses"], 1);
    let (available, seconds) = (&found["availableSeconds"], &found["seconds"]);
    let gap = seconds.as_f64().unwrap() - available.as_f64().unwrap();
    assert!((1.009..1.02).contains(&gap), "{found}");
    // Positions go on after the 480 lost frames, and none before is offered.
    assert!(exact(&sandbox, "0.4") >= 48_480);
    sandbox
        .run("", &["last", "2", "--json"])
        .error("insufficient_history", 1);
}

#[test]
fn a_lost_source_ends_the_watch() {
    let sandbox = Sandbox::new();
    let source = format!("{MARKED},fail_at=0.5,fail_code=target_lost");
    let mut watch = Watch::start(&sandbox, &source, &[]);
    let error = watch.event();
    assert_eq!(
        (&error["event"], &error["code"]),
        (&"error".into(), &"target_lost".into())
    );
    assert_eq!(watch.end(), 1);
    assert_eq!(status(&sandbox)["watching"], false);
    // One that cannot open leaves the way free too.
    sandbox
        .run("open_error=access_denied", &["watch", "--json"])
        .error("access_denied", 1);
    Watch::start(&sandbox, MARKED, &[]);
}

/// Ends without any event: the source is silent and nothing else happens.
#[test]
fn a_watch_ends_with_the_reader_of_its_events() {
    let sandbox = Sandbox::new();
    let mut watch = Watch::start(&sandbox, "wave=silence,pace=realtime", &[]);
    holds(&sandbox, 0.2);
    assert_eq!(watch.child.try_wait().unwrap(), None);
    let closed = Instant::now();
    drop(std::mem::replace(
        &mut watch.events,
        BufReader::new(other_pipe()),
    ));
    assert_eq!(watch.end(), 0);
    // Windows notices it with the next write, once per second.
    let limit = if cfg!(windows) { 2500 } else { 500 };
    assert!(closed.elapsed() < Duration::from_millis(limit));
    let mut errors = String::new();
    let mut stderr = watch.child.stderr.take().unwrap();
    stderr.read_to_string(&mut errors).unwrap();
    assert_eq!(errors, "");
    assert_eq!(status(&sandbox)["watching"], false);
    Watch::start(&sandbox, MARKED, &[]);
}

/// The output of a program that has ended.
fn other_pipe() -> ChildStdout {
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_hear"))
        .arg("--version")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let output = child.stdout.take().unwrap();
    child.wait().unwrap();
    output
}

#[test]
fn a_watch_without_events_needs_no_reader() {
    let sandbox = Sandbox::new();
    for args in [&["watch"][..], &["watch", "--json"]] {
        let mut child = sandbox
            .hear(MARKED, args)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        drop(child.stdout.take());
        let started = Instant::now();
        while status(&sandbox)["watching"] == false {
            assert!(started.elapsed() < Duration::from_secs(5));
        }
        std::thread::sleep(Duration::from_millis(1500));
        exact(&sandbox, "1");
        sandbox.run("", &["stop", "--json"]).result("watched");
        child.wait().unwrap();
    }
}

#[test]
fn silence_is_not_saved() {
    let sandbox = Sandbox::new();
    let _watch = Watch::start(&sandbox, "wave=silence,pace=realtime", &[]);
    holds(&sandbox, 0.2);
    let args = ["last", "0.2", "--json"];
    let error = sandbox.run("", &args).error("silence", 1);
    assert_eq!(error["target"]["backend"], "replay");
    sandbox.run("", &["stop"]);
    let source = "wave=antiphase,channels=2,pace=realtime";
    let _watch = Watch::start(&sandbox, source, &[]);
    holds(&sandbox, 0.2);
    let error = sandbox.run("", &args).error("silence", 1);
    assert!(error["hint"].as_str().unwrap().contains("--stereo"));
    assert_eq!(sandbox.files(), ["hear"]);
}

#[test]
fn arguments_are_checked_first() {
    let sandbox = Sandbox::new();
    for args in [
        &["watch", "--buffer", "0.5", "--json"][..],
        &["watch", "--buffer", "301", "--json"],
        &["watch", "--buffer", "all", "--json"],
        &["watch", "10", "--json"],
        &["last", "--json"],
        &["last", "0", "--json"],
        &["last", "301", "--json"],
        &["last", "1", "take.xyz", "--json"],
        &["status", "now", "--json"],
    ] {
        sandbox
            .run("open_error=internal", args)
            .error("invalid_input", 2);
    }
    assert!(sandbox.files().is_empty());
}

/// Misuse of the endpoint, which takes direct access to it.
#[cfg(unix)]
mod endpoint {
    use std::fs::{self, Permissions};
    use std::io::Write;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::os::unix::net::UnixStream;

    use super::*;

    fn connect(sandbox: &Sandbox) -> UnixStream {
        UnixStream::connect(sandbox.path("hear/watch.sock")).unwrap()
    }

    fn ask(sandbox: &Sandbox, request: &str) -> UnixStream {
        let mut stream = connect(sandbox);
        writeln!(stream, "{request}").unwrap();
        stream
    }

    const LAST_FIVE: &str = r#"{"protocol":1,"request":"last","frames":240000}"#;

    #[test]
    fn clients_that_misbehave_hold_up_nobody() {
        let sandbox = Sandbox::new();
        let _watch = Watch::start(&sandbox, MARKED, &["--buffer", "5"]);
        holds(&sandbox, 5.0);

        // Several that die in the middle of their samples.
        for _ in 0..5 {
            let mut stream = ask(&sandbox, LAST_FIVE);
            stream.read_exact(&mut [0; 10_000]).unwrap();
        }
        let started = Instant::now();
        exact(&sandbox, "5");
        assert!(started.elapsed() < Duration::from_secs(1));

        // One that never says anything, and one that never reads its samples.
        let _silent = connect(&sandbox);
        let mut stalled = ask(&sandbox, LAST_FIVE);
        stalled.read_exact(&mut [0; 1]).unwrap();
        let started = Instant::now();
        status(&sandbox);
        assert!(started.elapsed() < Duration::from_secs(1));
        // The next excerpt is that of the moment it was asked for, although it
        // has to wait for the stalled client to be given up.
        let before = (status(&sandbox)["seconds"].as_f64().unwrap() * 48_000.0) as u64;
        let end = exact(&sandbox, "5") + 240_000;
        let waited = started.elapsed();
        assert!((3..8).contains(&waited.as_secs()), "{waited:?}");
        assert!((before..before + 48_000).contains(&end), "{before} {end}");
        let mut rest = Vec::new();
        stalled.read_to_end(&mut rest).unwrap();
        assert!(rest.len() < 960_000);
    }

    #[test]
    fn requests_that_make_no_sense_are_refused() {
        let sandbox = Sandbox::new();
        let _watch = Watch::start(&sandbox, MARKED, &[]);
        for request in [
            "hello",
            "{}",
            r#"{"protocol":2,"request":"stop"}"#,
            r#"{"protocol":1,"request":"last","frames":-1}"#,
            r#"{"protocol":1,"request":"last","path":"/tmp/x"}"#,
        ] {
            let mut answer = String::new();
            ask(&sandbox, request).read_to_string(&mut answer).unwrap();
            let answer: Value = serde_json::from_str(&answer).unwrap();
            assert_eq!(answer["code"], "unsupported", "{request}");
        }
        let request = r#"{"protocol":1,"request":"last","frames":18446744073709551615}"#;
        let mut answer = String::new();
        ask(&sandbox, request).read_to_string(&mut answer).unwrap();
        assert!(answer.contains("insufficient_history"), "{answer}");
        // A line without an end is given up.
        let mut endless = connect(&sandbox);
        while endless.write_all(&[b'x'; 4096]).is_ok() {}
        assert_eq!(status(&sandbox)["watching"], true);
    }

    #[test]
    fn too_many_connections_are_turned_away_for_a_while() {
        let sandbox = Sandbox::new();
        let _watch = Watch::start(&sandbox, MARKED, &[]);
        let crowd: Vec<_> = (0..40).map(|_| connect(&sandbox)).collect();
        std::thread::sleep(Duration::from_millis(200));
        sandbox
            .run("", &["status", "--json"])
            .error("broken_source", 1);
        // Those that say nothing are dropped after 5 seconds, although they stay.
        std::thread::sleep(Duration::from_secs(5));
        assert_eq!(status(&sandbox)["watching"], true);
        exact(&sandbox, "1");
        drop(crowd);
    }

    #[test]
    fn a_suspended_watch_does_not_hang_its_clients() {
        let sandbox = Sandbox::new();
        let watch = Watch::start(&sandbox, MARKED, &[]);
        signal(&watch, "STOP");
        let started = Instant::now();
        sandbox.run("", &["status", "--json"]).error("timeout", 1);
        assert!(started.elapsed() < Duration::from_secs(6));
        // It keeps its place, and works again when it is continued.
        sandbox
            .run("", &["watch", "--json"])
            .error("already_watching", 1);
        signal(&watch, "CONT");
        assert_eq!(status(&sandbox)["watching"], true);
    }

    fn signal(watch: &Watch, name: &str) {
        let status = std::process::Command::new("kill")
            .args([format!("-{name}"), watch.child.id().to_string()])
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[test]
    fn signals_end_a_watch_and_its_endpoint() {
        let sandbox = Sandbox::new();
        for name in ["INT", "TERM", "HUP"] {
            let mut watch = Watch::start(&sandbox, MARKED, &[]);
            let _silent = connect(&sandbox);
            let started = Instant::now();
            signal(&watch, name);
            let error = watch.event();
            assert_eq!(error["code"], "interrupted");
            assert_eq!(watch.end(), 130);
            assert!(started.elapsed() < Duration::from_secs(1));
            assert!(!sandbox.path("hear/watch.sock").exists());
        }
    }

    /// Some programs give their children sockets instead of pipes.
    #[test]
    fn the_reader_of_events_can_hold_a_socket() {
        let sandbox = Sandbox::new();
        let (ours, theirs) = UnixStream::pair().unwrap();
        let mut child = sandbox
            .hear(MARKED, &["watch", "--events"])
            .stdout(std::os::fd::OwnedFd::from(theirs))
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(&ours).read_line(&mut line).unwrap();
        assert_eq!(parse("event", &line)["event"], "ready");
        holds(&sandbox, 0.2);
        drop(ours);
        assert_eq!(child.wait().unwrap().code(), Some(0));
        assert_eq!(status(&sandbox)["watching"], false);
    }

    #[test]
    fn only_a_private_directory_is_used() {
        let sandbox = Sandbox::new();
        let dir = sandbox.path("hear");
        let watch = Watch::start(&sandbox, MARKED, &[]);
        let mode = |path: &std::path::Path| fs::metadata(path).unwrap().mode() & 0o777;
        assert_eq!((mode(&dir), mode(&dir.join("watch.sock"))), (0o700, 0o600));
        drop(watch);
        fs::set_permissions(&dir, Permissions::from_mode(0o755)).unwrap();
        for args in [&["watch", "--json"][..], &["last", "1", "--json"]] {
            sandbox.run("", args).error("access_denied", 1);
        }
        // A link to a private directory could be changed to lead elsewhere.
        fs::rename(&dir, sandbox.path("real")).unwrap();
        fs::set_permissions(sandbox.path("real"), Permissions::from_mode(0o700)).unwrap();
        std::os::unix::fs::symlink(sandbox.path("real"), &dir).unwrap();
        sandbox
            .run("", &["status", "--json"])
            .error("access_denied", 1);
    }

    #[test]
    fn a_watch_that_nobody_can_reach_ends() {
        let sandbox = Sandbox::new();
        for name in ["hear/watch.sock", "hear/watch.lock"] {
            let mut watch = Watch::start(&sandbox, MARKED, &[]);
            fs::remove_file(sandbox.path(name)).unwrap();
            let error = watch.event();
            assert_eq!(error["code"], "io_error", "{name}");
            assert_eq!(watch.end(), 1);
        }
    }
}
