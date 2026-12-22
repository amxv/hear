//! Waiting, sound-triggered recording, monitoring and assertions, against
//! signals whose every frame is known.

mod support;

use std::io::{BufRead, BufReader};
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde_json::Value;
use support::{Sandbox, clip_path, ffmpeg, parse, samples};

const RATE: u32 = 48_000;

/// Writes a float WAV fixture. `value` gives each frame and channel.
fn fixture(
    sandbox: &Sandbox,
    name: &str,
    (rate, channels): (u32, u16),
    seconds: f64,
    value: impl Fn(f64, u16) -> f64,
) -> String {
    let spec = hound::WavSpec {
        channels,
        sample_rate: rate,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut writer = hound::WavWriter::create(sandbox.path(name), spec).unwrap();
    for frame in 0..(seconds * f64::from(rate)).round() as u64 {
        for channel in 0..channels {
            let sample = value(frame as f64 / f64::from(rate), channel);
            writer.write_sample(sample as f32).unwrap();
        }
    }
    writer.finalize().unwrap();
    // hear runs in the sandbox directory.
    format!("file={name}")
}

/// A 997 Hz tone at its peak from its first sample on.
fn tone(time: f64, from: f64, to: f64, amplitude: f64) -> f64 {
    if time >= from && time < to {
        (std::f64::consts::TAU * 997.0 * (time - from)).cos() * amplitude
    } else {
        0.0
    }
}

/// Asserts that a reported time is right to within `frames` at 48 kHz.
fn near(value: &Value, expected: f64, frames: f64) {
    let value = value.as_f64().unwrap();
    assert!(
        (value - expected).abs() <= frames / f64::from(RATE) + 1e-9,
        "{value} is not {expected}"
    );
}

#[test]
fn wait_reports_the_moment_of_the_sound() {
    let sandbox = Sandbox::new();
    for (rate, channels) in [(44_100, 1), (48_000, 2), (96_000, 2)] {
        let source = fixture(&sandbox, "a.wav", (rate, channels), 5.0, |time, channel| {
            // Only the last channel plays.
            if channel + 1 == channels {
                tone(time, 2.345, 9.0, 0.25)
            } else {
                0.0
            }
        });
        for block in [97, 480, 4800] {
            let source = format!("{source},block={block}");
            let found = sandbox
                .run(&source, &["wait", "--sound", "--timeout", "4", "--json"])
                .result("detection");
            near(&found["atSeconds"], 2.345, 2.0);
            let noticed = found["seconds"].as_f64().unwrap() - 2.345;
            assert!((0.02..=0.06).contains(&noticed), "noticed after {noticed}");
            let level = &found["channels"][usize::from(channels) - 1]["peakDbfs"];
            assert!((level.as_f64().unwrap() + 12.04).abs() < 0.1, "{level}");
        }
    }
    let run = sandbox.run("sound_from=1", &["wait"]);
    assert_eq!((run.status(), run.stderr()), (0, ""));
    assert!(
        run.stdout().starts_with("Sound began at 1.000 s"),
        "{}",
        run.stdout()
    );
}

#[test]
fn wait_events_and_failures() {
    let sandbox = Sandbox::new();
    let events = sandbox.run("sound_from=1", &["wait", "--events"]).events();
    let names: Vec<_> = events.iter().map(|event| &event["event"]).collect();
    assert_eq!(names, ["ready", "sound", "complete"]);
    assert_eq!(events[0]["timeoutSeconds"], 60.0);
    assert_eq!(events[1]["atSeconds"], events[2]["atSeconds"]);

    // An absent sound, a lost source and a source that says nothing differ.
    for (source, code) in [
        ("wave=silence", "timeout"),
        ("amp=0.002", "timeout"),
        ("sound_from=2", "timeout"),
        (
            "wave=silence,fail_at=1,fail_code=target_lost",
            "target_lost",
        ),
        ("wave=silence,loss_at=1", "discontinuity"),
        ("wave=silence,seconds=1", "broken_source"),
        ("wave=silence,stall_at=1", "broken_source"),
        ("start_delay_ms=60000", "no_frames"),
        ("open_error=access_denied", "access_denied"),
    ] {
        let args = ["wait", "--timeout", "2", "--json"];
        let error = sandbox.run(source, &args).error(code, 1);
        assert!(error["hint"].is_string(), "{source}");
        assert_eq!(error.get("soundAtSeconds"), None);
    }
    // A lower threshold finds the faint sound, a higher one misses a loud one.
    let args = ["wait", "--threshold-db", "-60", "--json"];
    sandbox.run("amp=0.002", &args).result("detection");
    let args = ["wait", "--threshold-db", "-5", "--timeout", "1", "--json"];
    sandbox.run("", &args).error("timeout", 1);
    assert!(sandbox.files().is_empty());
}

#[test]
fn recording_until_silence_is_the_same_at_any_block_size() {
    let sandbox = Sandbox::new();
    let args = ["record", "--until-silence", "1", "--json"];
    // The silence is complete at frame 168,480. All but the first end a block
    // between that and the end of the 20 ms in which it is noticed.
    let mut takes = [480, 97, 1009, 5620, 7026].map(|block| {
        let source = format!("sound_from=1.003,sound_until=2.51,block={block}");
        let report = sandbox.run(&source, &args).report();
        (block, samples(&report["clips"][0]))
    });
    let expected = std::mem::take(&mut takes[0].1);
    assert!(
        expected.len().abs_diff(132_336) <= 2,
        "{} frames",
        expected.len()
    );
    for (block, found) in &takes[1..] {
        assert_eq!(found.len(), expected.len(), "blocks of {block}");
        assert!(*found == expected, "blocks of {block}");
    }
}

#[test]
fn recording_until_silence_keeps_pre_roll_and_tail() {
    let sandbox = Sandbox::new();
    for (rate, stereo) in [
        (44_100, false),
        (48_000, false),
        (48_000, true),
        (96_000, true),
    ] {
        // Sound, a pause shorter than the silence, and sound again.
        let channels = if stereo { 2 } else { 1 };
        let source = fixture(&sandbox, "a.wav", (rate, channels), 8.0, |time, _| {
            tone(time, 2.345, 3.2, 0.25) + tone(time, 4.0, 4.5, 0.25)
        });
        for block in [97, 441, 4800, 96_000] {
            let source = format!("{source},block={block}");
            let mut args = vec!["record", "--until-silence", "1.5s", "--json"];
            if stereo {
                args.push("--stereo");
            }
            let report = sandbox.run(&source, &args).report();
            assert_eq!(report["requestedSeconds"], Value::Null);
            near(&report["soundAtSeconds"], 2.345, 2.0);
            near(&report["silenceAtSeconds"], 4.5, 3.0);
            near(&report["seconds"], 0.25 + (4.5 - 2.345) + 1.5, 6.0);
            let clip = &report["clips"][0];
            near(&clip["startSeconds"], 2.345 - 0.25, 2.0);
            // The file itself says the same.
            let data = samples(clip);
            let width = usize::from(channels);
            let first = data.iter().position(|sample| sample.abs() > 4000).unwrap() / width;
            assert!((12_000 - 3..=12_000 + 3).contains(&first), "{first}");
            let last = data.iter().rposition(|sample| sample.abs() > 1000).unwrap() / width;
            let tail = data.len() / width - 1 - last;
            assert!((72_000 - 9..=72_000 + 9).contains(&tail), "{tail}");
            let peak = report["levels"]["channels"][0]["peakDbfs"]
                .as_f64()
                .unwrap();
            assert!((peak + 12.04).abs() < 0.1);
            std::fs::remove_file(clip_path(clip)).unwrap();
        }
    }
}

#[test]
fn a_noisy_background_is_quiet_only_below_the_threshold() {
    let sandbox = Sandbox::new();
    let noisy = |name: &str, level: f64| {
        let seed = std::cell::Cell::new(1_u32);
        fixture(&sandbox, name, (RATE, 1), 6.0, |time, _| {
            seed.set(
                seed.get()
                    .wrapping_mul(1_664_525)
                    .wrapping_add(1_013_904_223),
            );
            let noise = f64::from(seed.get()) / f64::from(u32::MAX) * 2.0 - 1.0;
            noise * level + tone(time, 2.0, 3.0, 0.25)
        })
    };
    // Noise of -61 dBFS RMS does not hide either end of the sound.
    let faint = noisy("faint.wav", 0.0015);
    let args = ["--until-silence", "1", "--timeout", "5", "--json"];
    let report = sandbox.run(&faint, &args).report();
    near(&report["soundAtSeconds"], 2.0, 1.0);
    near(&report["silenceAtSeconds"], 3.0, 3.0);
    // Noise of -45 dBFS is a sound without an end, unless the threshold is
    // above it.
    let strong = noisy("strong.wav", 0.01);
    let error = sandbox.run(&strong, &args).error("timeout", 1);
    near(&error["soundAtSeconds"], 0.0, 20.0);
    let args = [&args[..], &["--threshold-db", "-35"]].concat();
    let report = sandbox.run(&strong, &args).report();
    near(&report["soundAtSeconds"], 2.0, 1.0);
    near(&report["silenceAtSeconds"], 3.0, 3.0);
}

#[test]
fn recording_until_silence_edges() {
    let sandbox = Sandbox::new();
    // Sound from the first frame on: there is no pre-roll to keep.
    let args = ["record", "--until-silence", "1", "take.wav", "--events"];
    let events = sandbox.run("wave=ramp,sound_until=2", &args).events();
    let names: Vec<_> = events.iter().map(|event| &event["event"]).collect();
    assert_eq!(names, ["ready", "sound", "quiet", "complete"]);
    assert_eq!(events[0]["timeoutSeconds"], 60.0);
    let report = &events[3];
    assert_eq!(report["soundAtSeconds"], 0.0);
    assert_eq!(report["silenceAtSeconds"], events[2]["atSeconds"]);
    assert_eq!(report["clips"][0]["startSeconds"], 0.0);
    let data = samples(&report["clips"][0]);
    let wrong = data[..96_000]
        .iter()
        .zip(0..)
        .position(|(&sample, frame)| sample != hear_core::replay::ramp_value(frame, 0));
    assert_eq!(wrong, None);
    assert_eq!(sandbox.files(), ["take.wav"]);

    // Compressed formats keep their place too.
    let args = ["record", "--until-silence", "1", "take.flac", "--json"];
    let report = sandbox.run("sound_from=3,sound_until=4", &args).report();
    near(&report["clips"][0]["startSeconds"], 2.75, 6.0);
    near(&report["clips"][0]["seconds"], 2.25, 12.0);

    // The timeout says whether the sound began. Nothing is saved.
    let args = ["--until-silence", "1", "--timeout", "3", "--json"];
    let error = sandbox.run("wave=silence", &args).error("timeout", 1);
    assert_eq!(error.get("soundAtSeconds"), None);
    let error = sandbox.run("sound_from=1", &args).error("timeout", 1);
    near(&error["soundAtSeconds"], 1.0, 4.0);
    // Quiet that a lost source cuts short is not silence.
    for (source, code) in [
        (
            "sound_until=1,fail_at=1.5,fail_code=target_lost",
            "target_lost",
        ),
        ("sound_until=1,loss_at=1.5", "discontinuity"),
        ("sound_until=1,stall_at=1.5", "broken_source"),
    ] {
        sandbox.run(source, &args).error(code, 1);
    }
    // Sound that cancels in mono starts a recording that would be silent.
    let source = "wave=antiphase,channels=2,sound_until=1";
    let error = sandbox.run(source, &args).error("silence", 1);
    assert!(error["hint"].as_str().unwrap().contains("--stereo"));
    let stereo = ["--until-silence", "1", "--stereo", "--json"];
    sandbox.run(source, &stereo).report();
    assert_eq!(sandbox.files().len(), 3);
}

#[test]
fn live_assertions_decide_or_fail() {
    let sandbox = Sandbox::new();
    let audible = ["assert", "--audible", "--within", "2s", "--json"];
    let verdict = sandbox.run("sound_from=1", &audible).result("verdict");
    assert_eq!(verdict["passed"], true);
    near(&verdict["atSeconds"], 1.0, 4.0);
    assert!(verdict["seconds"].as_f64().unwrap() < 1.1);
    assert_eq!(verdict["target"]["backend"], "replay");

    let negative = |source: &str, args: &[&str]| {
        let run = sandbox.run(source, args);
        assert_eq!((run.status(), run.stderr()), (3, ""));
        parse("verdict", run.stdout())
    };
    for source in ["wave=silence", "sound_from=2", "amp=0.002"] {
        let verdict = negative(source, &audible);
        assert_eq!(verdict["passed"], false);
        assert_eq!(verdict["atSeconds"], Value::Null);
        assert_eq!(verdict["seconds"], 2.0);
    }
    // Opposite channels are sound although their mix is silent.
    let verdict = sandbox
        .run("wave=antiphase,channels=2", &audible)
        .result("verdict");
    assert_eq!(verdict["passed"], true);

    // One channel clips for three samples, across a block boundary.
    let source = fixture(&sandbox, "clip.wav", (RATE, 2), 3.0, |time, channel| {
        let frame = (time * f64::from(RATE)).round() as u64;
        if channel == 1 && (47_999..48_002).contains(&frame) {
            1.0
        } else {
            tone(time, 0.0, 9.0, 0.5)
        }
    });
    let clipping = ["assert", "--no-clipping", "--within", "2", "--json"];
    for block in [1, 480, 4800] {
        let verdict = negative(&format!("{source},block={block}"), &clipping);
        assert_eq!(verdict["assertion"], "noClipping");
        near(&verdict["atSeconds"], 47_999.0 / 48_000.0, 0.0);
        assert_eq!(verdict["channels"][1]["peakDbfs"], 0.0);
        assert!(verdict["channels"][0]["peakDbfs"].as_f64().unwrap() < -5.9);
    }
    let verdict = sandbox.run("", &clipping).result("verdict");
    assert_eq!(
        (&verdict["passed"], &verdict["seconds"]),
        (&true.into(), &2.0.into())
    );

    // What cannot be observed has no verdict.
    for args in [&audible, &clipping] {
        for (source, code) in [
            (
                "wave=silence,fail_at=1,fail_code=target_lost",
                "target_lost",
            ),
            ("wave=silence,loss_at=1", "discontinuity"),
            ("wave=silence,seconds=1", "broken_source"),
            ("wave=silence,stall_at=1", "broken_source"),
            ("start_delay_ms=60000", "no_frames"),
        ] {
            sandbox.run(source, args).error(code, 1);
        }
    }
    let events = sandbox.run("wave=silence", &["assert", "--audible", "--events"]);
    assert_eq!(events.status(), 3);
    let events = events.events();
    assert_eq!(events.len(), 2);
    assert_eq!(
        (&events[1]["event"], &events[1]["passed"]),
        (&"complete".into(), &false.into())
    );
    let text = sandbox.run("wave=silence", &["assert", "--audible"]);
    assert_eq!(
        (text.status(), text.stdout()),
        (3, "failed: no sound in 5.000 s · digital silence\n")
    );
}

#[test]
fn file_assertions_use_the_same_analysis() {
    let sandbox = Sandbox::new();
    fixture(&sandbox, "clean.wav", (44_100, 1), 2.0, |time, _| {
        tone(time, 1.25, 9.0, 0.5)
    });
    // The last three samples of the right channel, in the unfinished window.
    fixture(
        &sandbox,
        "clipped.wav",
        (44_100, 2),
        1.005,
        |time, channel| {
            let left = 1.005 * 44_100.0 - time * 44_100.0;
            if channel == 1 && left < 3.6 {
                -1.0
            } else {
                0.0
            }
        },
    );
    fixture(&sandbox, "silent.wav", (RATE, 2), 1.0, |_, _| 0.0);
    // No source can open: file tests never touch live audio.
    let check = |args: &[&str]| sandbox.run("open_error=internal", args);
    let clean = check(&["assert", "clean.wav", "--no-clipping", "--json"]).result("verdict");
    assert_eq!(clean["passed"], true);
    assert_eq!(clean["seconds"], 2.0);
    assert!(clean.get("target").is_none());
    assert!(clean["path"].as_str().unwrap().ends_with("clean.wav"));
    let sound = check(&["assert", "clean.wav", "--audible", "--json"]).result("verdict");
    near(&sound["atSeconds"], 1.25, 2.0);

    for (args, at) in [
        (
            ["assert", "clipped.wav", "--no-clipping", "--json"],
            Some(1.005 - 3.0 / 44_100.0),
        ),
        (["assert", "silent.wav", "--audible", "--json"], None),
    ] {
        let run = check(&args);
        assert_eq!((run.status(), run.stderr()), (3, ""), "{args:?}");
        let verdict = parse("verdict", run.stdout());
        match at {
            Some(at) => near(&verdict["atSeconds"], at, 1.5),
            None => assert_eq!(verdict["atSeconds"], Value::Null),
        }
    }
    // Clipping survives a lossless conversion to 16 bits.
    let input = sandbox.path("clipped.wav");
    let output = sandbox.path("clipped.flac");
    ffmpeg(&[
        "-i",
        input.to_str().unwrap(),
        "-sample_fmt",
        "s16",
        output.to_str().unwrap(),
    ]);
    assert_eq!(
        check(&["assert", "clipped.flac", "--no-clipping"]).status(),
        3
    );

    // Damage, no audio and a missing file are failures, not verdicts.
    let input = sandbox.path("clean.wav");
    let mp3 = sandbox.path("damaged.mp3");
    ffmpeg(&["-i", input.to_str().unwrap(), mp3.to_str().unwrap()]);
    let mut bytes = std::fs::read(&mp3).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle..middle + 3000].fill(0x55);
    std::fs::write(&mp3, bytes).unwrap();
    std::fs::write(sandbox.path("text.wav"), "not audio").unwrap();
    for (file, code, status) in [
        ("damaged.mp3", "broken_source", 1),
        ("text.wav", "unsupported", 1),
        ("missing.wav", "invalid_input", 2),
    ] {
        check(&["assert", file, "--no-clipping", "--json"]).error(code, status);
    }
}

/// Starts a monitor of a source without an end and returns its next events.
fn monitor(sandbox: &Sandbox, source: &str, count: usize) -> Vec<Value> {
    let mut child = sandbox
        .hear(source, &["monitor", "--json"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let events = BufReader::new(child.stdout.take().unwrap())
        .lines()
        .take(count)
        .map(|line| parse("event", &line.unwrap()))
        .collect();
    // Its reader is gone, so it ends by itself.
    assert!(child.wait().unwrap().success());
    events
}

#[test]
fn monitor_reports_levels_and_changes_at_a_bounded_rate() {
    let sandbox = Sandbox::new();
    let source = fixture(&sandbox, "a.wav", (44_100, 2), 40.0, |time, channel| {
        // The left channel changes its level twice per second, then stops.
        let level = if ((time * 2.0) as u64).is_multiple_of(2) {
            0.5
        } else {
            0.1
        };
        if channel == 0 {
            tone(time, 1.0, 11.0, level)
        } else {
            0.0
        }
    });
    let events = sandbox.run(&source, &["monitor", "--json"]).events();
    assert_eq!(events[0]["event"], "ready");
    let last = events.last().unwrap();
    assert_eq!(
        (&last["event"], &last["code"]),
        (&"error".into(), &"broken_source".into())
    );
    let at = |name: &str| -> Vec<f64> {
        events
            .iter()
            .filter(|event| event["event"] == name)
            .map(|event| event["atSeconds"].as_f64().unwrap())
            .collect()
    };
    let (sound, quiet) = (at("sound"), at("quiet"));
    assert_eq!((sound.len(), quiet.len()), (1, 2), "{sound:?} {quiet:?}");
    assert!((sound[0] - 1.0).abs() < 1e-3 && quiet[0] == 0.0 && (quiet[1] - 11.0).abs() < 1e-3);
    let levels = at("level");
    for pair in levels.windows(2) {
        assert!(pair[1] - pair[0] >= 0.25, "{pair:?}");
        assert!(pair[1] - pair[0] < 5.3, "{pair:?}");
    }
    // Silence is repeated every five seconds only.
    let silent = levels.iter().filter(|&&at| at > 12.0).count();
    assert!((5..=7).contains(&silent), "{silent}");
    let during = levels.iter().filter(|&&at| at > 1.0 && at < 11.0).count();
    assert!((30..=40).contains(&during), "{during}");
    for event in events.iter().filter(|event| event["event"] == "level") {
        assert_eq!(event["channels"][1]["peakDbfs"], Value::Null);
        assert_eq!(event["clipping"], false);
        let time = event["atSeconds"].as_f64().unwrap();
        if (1.3..10.5).contains(&time) {
            assert_eq!(event["audible"], true, "{event}");
        }
    }
}

#[test]
fn monitor_goes_on_after_a_loss_and_starts_over() {
    let sandbox = Sandbox::new();
    let events = monitor(&sandbox, "loss_at=1", 9);
    let names: Vec<_> = events
        .iter()
        .map(|event| event["event"].as_str().unwrap())
        .collect();
    let lost = names.iter().position(|name| *name == "loss").unwrap();
    assert_eq!(events[lost]["atSeconds"], 1.0);
    assert_eq!(events[lost]["frames"], 480);
    // The sound is found anew and measured from after the gap.
    assert_eq!(names[lost + 1..lost + 3], ["sound", "level"]);
    near(&events[lost + 1]["atSeconds"], 1.01, 4.0);
    near(&events[lost + 2]["atSeconds"], 1.01, 0.0);
    let text = sandbox.run("seconds=1", &["monitor"]);
    assert_eq!(text.status(), 1);
    assert!(
        text.stdout()
            .starts_with("     0.00 s   sound\n     0.00 s     -6.0 peak   -9.0 rms\n"),
        "{}",
        text.stdout()
    );
    assert!(text.stderr().starts_with("hear: The source ended"));
}

#[test]
fn a_monitor_whose_reader_leaves_ends_even_in_silence() {
    let sandbox = Sandbox::new();
    let started = Instant::now();
    let events = monitor(&sandbox, "wave=silence,pace=realtime", 1);
    assert_eq!(events[0]["event"], "ready");
    assert!(started.elapsed() < Duration::from_secs(7));
}

#[test]
fn limits_are_checked_before_the_source_opens() {
    let sandbox = Sandbox::new();
    for args in [
        &["wait", "--timeout", "0", "--json"][..],
        &["wait", "--timeout", "1201", "--json"],
        &["wait", "--threshold-db", "1", "--json"],
        &["wait", "--threshold-db", "loud", "--json"],
        &["record", "--until-silence", "3", "--timeout", "3", "--json"],
        &["record", "--until-silence", "0", "--json"],
        &["record", "--until-silence", "3", "5", "a.wav", "--json"],
        &["record", "5", "--timeout", "3", "--json"],
        &["record", "5", "--threshold-db", "-40", "--json"],
        &["assert", "--json"],
        &["assert", "--audible", "--no-clipping", "--json"],
        &["assert", "--audible", "--within", "0", "--json"],
        &["assert", "a.wav", "--audible", "--within", "5", "--json"],
        &["assert", "a.wav", "--audible", "--app", "Player", "--json"],
        &["assert", "--no-clipping", "--threshold-db", "-40", "--json"],
        &["stream", "--json"],
        &["stream", "--format", "s16le", "--json"],
    ] {
        sandbox
            .run("open_error=internal", args)
            .error("invalid_input", 2);
    }
    // A monitor reports on its event stream, whatever goes wrong.
    for args in [
        &["monitor", "--json", "--nope"][..],
        &["monitor", "--json", "--pid", "7"],
    ] {
        let events = sandbox.run("", args).events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["event"], "error");
    }
    assert!(sandbox.files().is_empty());
}
