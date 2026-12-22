//! The binary's public surface: help, invocation forms, files, errors and
//! events, exercised through real dispatch with a replay source.

mod support;

use std::io::{BufRead, BufReader, Read};
use std::process::Stdio;
use std::time::{Duration, Instant};

use hear_core::replay::ramp_value;
use support::{Sandbox, clip_path, parse, samples};

#[test]
fn help_and_version() {
    let sandbox = Sandbox::new();
    let help = sandbox.run("", &["--help"]);
    assert_eq!(help.status(), 0);
    assert!(help.stdout().contains("hear [SECONDS]"));
    let record = sandbox.run("", &["record", "--help"]);
    assert_eq!(record.status(), 0);
    for expected in [
        "--json",
        "--events",
        "--stereo",
        "Examples:",
        "Exit status:",
    ] {
        assert!(record.stdout().contains(expected), "{expected}");
    }
    let version = sandbox.run("", &["--version"]);
    assert_eq!(
        version.stdout(),
        format!("hear {}\n", env!("CARGO_PKG_VERSION"))
    );
    assert!(sandbox.files().is_empty());
}

#[test]
fn bare_numeric_and_named_forms_agree() {
    let sandbox = Sandbox::new();
    for (args, seconds) in [
        (vec!["--json"], 10.0),
        (vec!["10", "--json"], 10.0),
        (vec!["--json", "10"], 10.0),
        (vec!["record", "10", "--json"], 10.0),
        (vec!["0:02.25", "--json"], 2.25),
        (vec!["record", "2.25s", "--json"], 2.25),
        (vec!["0.01", "--json"], 0.01),
    ] {
        let report = sandbox.run("wave=ramp", &args).report();
        assert_eq!(report["requestedSeconds"], seconds, "{args:?}");
        assert_eq!(report["seconds"], seconds, "{args:?}");
        let clips = report["clips"].as_array().unwrap();
        assert_eq!(clips.len(), 1);
        assert_eq!(clips[0]["codec"], "pcm_s16le");
        assert_eq!(clips[0]["startSeconds"], 0.0);
        assert!(clips[0]["tags"].as_object().unwrap().is_empty());
        let samples = samples(&clips[0]);
        assert_eq!(samples.len(), (seconds * 48_000.0) as usize);
        for (frame, &sample) in samples.iter().enumerate() {
            assert_eq!(sample, ramp_value(frame as u64, 0), "frame {frame}");
        }
    }
    assert_eq!(sandbox.files().len(), 7);
}

#[test]
fn text_starts_with_the_absolute_path() {
    let sandbox = Sandbox::new();
    let run = sandbox.run("", &["0.5"]);
    assert_eq!((run.status(), run.stderr()), (0, ""));
    let mut lines = run.stdout().lines();
    let path = std::path::Path::new(lines.next().unwrap());
    assert!(path.is_absolute() && path.is_file());
    let summary = lines.next().unwrap();
    assert!(summary.starts_with("0.500 s · 46.9 KiB · 48000 Hz · mono · pcm_s16le"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[test]
fn named_output_is_never_replaced() {
    let sandbox = Sandbox::new();
    let report = sandbox
        .run("", &["record", "0.5", "a take.WAV", "--json"])
        .report();
    let path = sandbox.path("a take.WAV").canonicalize().unwrap();
    assert_eq!(clip_path(&report["clips"][0]).canonicalize().unwrap(), path);
    let before = std::fs::read(&path).unwrap();
    // A source that cannot open proves the destination is checked first.
    let error = sandbox
        .run(
            "open_error=access_denied",
            &["record", "1", "a take.WAV", "--json"],
        )
        .error("output_exists", 1);
    assert_eq!(error["paths"].as_array().unwrap().len(), 1);
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(sandbox.files(), ["a take.WAV"]);
}

#[test]
fn concurrent_creator_keeps_its_file() {
    let sandbox = Sandbox::new();
    let mut child = sandbox
        .hear("pace=realtime", &["record", "1", "race.wav", "--events"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    assert_eq!(
        parse("event", &lines.next().unwrap().unwrap())["event"],
        "ready"
    );
    std::fs::write(sandbox.path("race.wav"), "theirs").unwrap();
    let last = parse("event", &lines.next().unwrap().unwrap());
    assert_eq!(last["event"], "error");
    assert_eq!(last["code"], "output_exists");
    assert!(lines.next().is_none());
    assert_eq!(child.wait().unwrap().code(), Some(1));
    assert_eq!(std::fs::read(sandbox.path("race.wav")).unwrap(), b"theirs");
    assert_eq!(sandbox.files(), ["race.wav"]);
}

#[test]
fn stereo_and_mono_mapping() {
    let sandbox = Sandbox::new();
    let source = "wave=ramp,channels=2";
    let stereo = sandbox.run(source, &["1", "--stereo", "--json"]).report();
    assert_eq!(stereo["levels"]["channels"].as_array().unwrap().len(), 2);
    let stereo = samples(&stereo["clips"][0]);
    assert_eq!(stereo.len(), 96_000);
    for (frame, pair) in stereo.as_chunks::<2>().0.iter().enumerate() {
        assert_eq!(
            *pair,
            [ramp_value(frame as u64, 0), ramp_value(frame as u64, 1)]
        );
    }
    let mono = sandbox.run(source, &["1", "--json"]).report();
    let mono = samples(&mono["clips"][0]);
    for (pair, &mixed) in stereo.as_chunks::<2>().0.iter().zip(&mono) {
        let average = (f64::from(pair[0]) + f64::from(pair[1])) / 2.0;
        assert!((average - f64::from(mixed)).abs() <= 0.5);
    }
}

#[test]
fn other_sample_rates_become_48_khz() {
    let sandbox = Sandbox::new();
    for rate in [44_100, 96_000] {
        let source = format!("wave=sine,freq=1000,rate={rate},channels=2,block=441");
        let report = sandbox.run(&source, &["2", "--json"]).report();
        assert_eq!(report["source"]["sampleRate"], rate);
        let samples = samples(&report["clips"][0]);
        assert_eq!(samples.len(), 96_000);
        // The clip must be the same 1 kHz tone, in phase and at its level.
        let error = samples[4_800..91_200]
            .iter()
            .enumerate()
            .map(|(index, &sample)| {
                let time = (index + 4_800) as f64 / 48_000.0;
                let expected = (std::f64::consts::TAU * 1000.0 * time).sin() * 16_384.0;
                (f64::from(sample) - expected).abs()
            })
            .fold(0.0, f64::max);
        assert!(error < 50.0, "{rate} Hz differs by {error}");
    }
}

#[test]
fn opposite_channels_are_not_reported_as_quiet() {
    let sandbox = Sandbox::new();
    let source = "wave=antiphase,channels=2";
    let error = sandbox.run(source, &["1", "--json"]).error("silence", 1);
    assert!(error["hint"].as_str().unwrap().contains("--stereo"));
    let report = sandbox.run(source, &["1", "--stereo", "--json"]).report();
    assert_eq!(report["levels"]["monoCancellation"], true);
}

#[test]
fn malformed_arguments_are_usage_errors() {
    let sandbox = Sandbox::new();
    for args in [
        &["1:60", "--json"][..],
        &["nope", "--json"],
        &["0.009", "--json"],
        &["1200.1", "--json"],
        &["1", "out.wav", "extra", "--json"],
        &["record", "1", "out.txt", "--json"],
        &["record", "1", "missing/out.wav", "--json"],
        &["1", "--device", "a", "--app", "b", "--json"],
        &["1", "--pid", "x", "--json"],
    ] {
        let error = sandbox
            .run("open_error=internal", args)
            .error("invalid_input", 2);
        assert!(
            !error["message"].as_str().unwrap().contains('\n'),
            "{error}"
        );
        assert!(error["hint"].is_string());
    }
    let both = sandbox.run("", &["1", "--json", "--events"]);
    assert_eq!(both.status(), 2);
    let events = both.events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["code"], "invalid_input");
    let text = sandbox.run("", &["1:60"]);
    assert_eq!((text.status(), text.stdout()), (2, ""));
    assert!(text.stderr().starts_with("error: ") && text.stderr().contains("--help"));
    assert!(sandbox.files().is_empty());
}

#[test]
fn usage_errors_point_to_the_right_help() {
    let sandbox = Sandbox::new();
    for (args, hint) in [
        (&["cut", "a.wav", "--json"][..], "Run `hear cut --help`."),
        (&["5", "--bogus", "--json"], "Run `hear record --help`."),
        (&["nope", "--json"], "Run `hear --help`."),
    ] {
        let error = sandbox.run("", args).error("invalid_input", 2);
        assert_eq!(error["hint"], hint);
    }
    for command in ["devices", "apps", "info", "cut", "convert"] {
        let help = sandbox.run("", &[command, "--help"]);
        assert_eq!((help.status(), help.stderr()), (0, ""));
        assert!(help.stdout().contains("--json"));
    }
}

#[test]
fn failed_recordings_leave_nothing_behind() {
    let sandbox = Sandbox::new();
    for (source, code) in [
        ("wave=silence", "silence"),
        ("seconds=0.5", "broken_source"),
        ("fail_at=0.5", "broken_source"),
        ("loss_at=0.5", "discontinuity"),
        ("start_delay_ms=60000", "no_frames"),
        ("stall_at=0.5", "broken_source"),
        ("open_error=access_denied", "access_denied"),
    ] {
        let error = sandbox.run(source, &["1", "--json"]).error(code, 1);
        assert!(error["hint"].is_string(), "{source}");
        let events = sandbox.run(source, &["1", "--events"]).events();
        let last = events.last().unwrap();
        assert_eq!(
            (&last["event"], &last["code"]),
            (&"error".into(), &code.into())
        );
        assert_eq!(events.len(), if source.starts_with("open") { 1 } else { 2 });
    }
    let text = sandbox.run("wave=silence", &["1"]);
    assert_eq!((text.status(), text.stdout()), (1, ""));
    assert!(text.stderr().starts_with("hear: ") && text.stderr().contains("\nhint: "));
    assert!(sandbox.files().is_empty(), "{:?}", sandbox.files());
}

#[test]
fn ready_precedes_the_first_frame() {
    let sandbox = Sandbox::new();
    let mut child = sandbox
        .hear("start_delay_ms=1500,wave=ramp", &["1", "--events"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let started = Instant::now();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let ready = parse("event", &lines.next().unwrap().unwrap());
    assert!(started.elapsed() < Duration::from_millis(1400));
    assert_eq!(ready["event"], "ready");
    assert_eq!(ready["target"]["backend"], "replay");
    assert_eq!(ready["target"]["scope"], "deviceMix");
    let complete = parse("event", &lines.next().unwrap().unwrap());
    assert_eq!(complete["event"], "complete");
    assert_eq!(samples(&complete["clips"][0]).len(), 48_000);
    assert!(lines.next().is_none());
    assert!(child.wait().unwrap().success());
}

#[test]
fn closed_event_reader_stops_the_recording() {
    let sandbox = Sandbox::new();
    // Closed before hear starts, so its first event already fails.
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let mut child = sandbox
        .hear("pace=realtime", &["1", "--events"])
        .stdout(writer)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stderr = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut stderr)
        .unwrap();
    assert_eq!(child.wait().unwrap().code(), Some(1));
    assert!(stderr.contains("standard output"), "{stderr}");
    assert!(sandbox.files().is_empty());
}

#[cfg(unix)]
#[test]
fn interrupts_save_nothing() {
    let sandbox = Sandbox::new();
    for signal in ["INT", "TERM"] {
        let mut child = sandbox
            .hear("pace=realtime", &["60", "--events"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        lines.next().unwrap().unwrap();
        std::thread::sleep(Duration::from_millis(200));
        let sent = Instant::now();
        let killed = std::process::Command::new("kill")
            .args(["-s", signal, &child.id().to_string()])
            .status()
            .unwrap();
        assert!(killed.success());
        let last = parse("event", &lines.next().unwrap().unwrap());
        assert_eq!(
            (&last["event"], &last["code"]),
            (&"error".into(), &"interrupted".into())
        );
        assert_eq!(child.wait().unwrap().code(), Some(130));
        assert!(sent.elapsed() < Duration::from_secs(1));
        assert!(sandbox.files().is_empty());
    }
}

/// The npm package runs hear through a launcher that passes on no signal.
#[test]
#[cfg(unix)]
fn a_killed_npm_launcher_ends_the_recording() {
    let sandbox = Sandbox::new();
    let package = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let program = package.path().join(".bin_real/hear");
    std::fs::create_dir(program.parent().unwrap()).unwrap();
    std::fs::hard_link(env!("CARGO_BIN_EXE_hear"), &program).unwrap();

    let mut launcher = std::process::Command::new("sh")
        .args(["-c", "\"$0\" 60 --events; exit $?"])
        .arg(&program)
        .current_dir(sandbox.path(""))
        .env("TMPDIR", sandbox.path(""))
        .env("HEAR_TEST_SOURCE", "pace=realtime")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(launcher.stdout.take().unwrap()).lines();
    assert_eq!(
        parse("event", &lines.next().unwrap().unwrap())["event"],
        "ready"
    );
    // Long enough for hear to look for its launcher a few times.
    std::thread::sleep(Duration::from_millis(700));
    launcher.kill().unwrap();
    launcher.wait().unwrap();
    let killed = Instant::now();
    let last = parse("event", &lines.next().unwrap().unwrap());
    assert_eq!(last["code"], "interrupted");
    // The pipe closes when hear itself has ended.
    assert!(lines.next().is_none());
    assert!(killed.elapsed() < Duration::from_secs(1));
    assert!(sandbox.files().is_empty());
}

/// Twenty minutes split into 9, 9 and 2 minute files with every frame intact,
/// plus the exact frames around the first split.
#[test]
fn long_recordings_split_on_exact_frames() {
    let sandbox = Sandbox::new();
    let limit = 540 * 48_000_u64;
    for (frames, expected) in [
        (limit - 1, vec![limit - 1]),
        (limit, vec![limit]),
        (limit + 1, vec![limit, 1]),
        (546 * 48_000, vec![limit, 6 * 48_000]),
        (547 * 48_000, vec![limit, 7 * 48_000]),
        (1200 * 48_000, vec![limit, limit, 120 * 48_000]),
    ] {
        let seconds = format!("{:.7}", frames as f64 / 48_000.0);
        let report = sandbox
            .run("wave=ramp,block=4800", &[&seconds, "--json"])
            .report();
        assert_eq!(report["frames"], frames);
        let clips = report["clips"].as_array().unwrap();
        assert_eq!(clips.len(), expected.len());
        let mut position = 0_u64;
        for (clip, &length) in clips.iter().zip(&expected) {
            assert_eq!(clip["startSeconds"], position as f64 / 48_000.0);
            assert!(clip["bytes"].as_u64().unwrap() < 50 * 1024 * 1024);
            let samples = samples(clip);
            assert_eq!(samples.len() as u64, length);
            let wrong = samples
                .iter()
                .zip(position..)
                .position(|(&sample, frame)| sample != ramp_value(frame, 0));
            assert_eq!(wrong, None);
            position += length;
            std::fs::remove_file(clip_path(clip)).unwrap();
        }
        assert_eq!(position, frames);
    }
    let stereo = sandbox
        .run(
            "wave=ramp,channels=2,block=4800",
            &["271", "--stereo", "--json"],
        )
        .report();
    let frames: Vec<u64> = stereo["clips"]
        .as_array()
        .unwrap()
        .iter()
        .map(|clip| clip["frames"].as_u64().unwrap())
        .collect();
    assert_eq!(frames, [270 * 48_000, 48_000]);
    let named = sandbox
        .run(
            "wave=ramp,block=4800",
            &["record", "541", "long.wav", "--json"],
        )
        .report();
    assert_eq!(named["clips"].as_array().unwrap().len(), 1);
}
