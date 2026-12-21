//! `info`, `cut`, `convert` and compressed recording with the installed FFmpeg.

mod support;

use std::path::Path;
use std::process::Command;

use hear_core::media::FORMATS;
use serde_json::{Value, json};
use support::{Sandbox, clip_path, ffmpeg, samples};

/// Two seconds of a stereo tone in a file whose name has a space, with a title.
fn track(sandbox: &Sandbox) -> String {
    let path = sandbox.path("a träck.wav").to_str().unwrap().to_owned();
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=330:duration=2",
        "-ac",
        "2",
        "-metadata",
        "title=Tést track",
        "-metadata",
        "artist=Someone",
        &path,
    ]);
    path
}

/// Noise, so that every position in it is recognizable.
fn noise(sandbox: &Sandbox, name: &str, seconds: u32) -> String {
    let path = sandbox.path(name).to_str().unwrap().to_owned();
    let source = format!("anoisesrc=r=48000:d={seconds}:seed=123:a=0.1");
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        &source,
        "-ac",
        "2",
        "-sample_fmt",
        "s16",
        &path,
    ]);
    path
}

/// Decodes the first audio stream of a whole file without hear.
fn decode(path: &Path) -> Vec<i16> {
    let run = Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-i"])
        .arg(path)
        .args(["-map", "0:a:0", "-f", "s16le", "-c:a", "pcm_s16le", "-"])
        .output()
        .unwrap();
    assert!(run.status.success());
    run.stdout
        .as_chunks()
        .0
        .iter()
        .map(|&sample| i16::from_le_bytes(sample))
        .collect()
}

fn run_json(sandbox: &Sandbox, shape: &str, args: &[&str]) -> Value {
    let args: Vec<&str> = args.iter().copied().chain(["--json"]).collect();
    sandbox.run("", &args).result(shape)
}

#[test]
fn info_reports_facts_and_tags() {
    let sandbox = Sandbox::new();
    let track = track(&sandbox);
    let info = run_json(&sandbox, "media", &["info", &track]);
    assert_eq!(info["path"], track.as_str());
    assert_eq!(info["bytes"], std::fs::metadata(&track).unwrap().len());
    assert_eq!(
        (&info["seconds"], &info["frames"]),
        (&json!(2.0), &json!(88_200))
    );
    assert_eq!(
        (&info["sampleRate"], &info["channels"]),
        (&json!(44_100), &json!(2))
    );
    assert_eq!(info["codec"], "pcm_s16le");
    assert_eq!(
        info["tags"],
        json!({"title": "Tést track", "artist": "Someone"})
    );

    let text = sandbox.run("", &["info", &track]);
    let lines: Vec<&str> = text.stdout().lines().collect();
    assert_eq!(lines[0], track);
    assert!(lines[1].starts_with("2.000 s · 344."), "{}", lines[1]);
    assert_eq!(lines[2], "Tést track · Someone");
}

#[test]
fn one_cut_keeps_channels_title_and_exact_times() {
    let sandbox = Sandbox::new();
    let track = track(&sandbox);
    let cut = run_json(
        &sandbox,
        "clips",
        &["cut", &track, "0:00.25", "1.5", "a cut.wav"],
    );
    let clip = &cut["clips"][0];
    assert_eq!(cut["clips"].as_array().unwrap().len(), 1);
    assert_eq!(
        (&clip["seconds"], &clip["startSeconds"]),
        (&json!(1.25), &json!(0.25))
    );
    assert_eq!(clip["channels"], 2);
    assert_eq!(
        clip["tags"],
        json!({"title": "Tést track", "artist": "Someone"})
    );
    let whole = decode(Path::new(&track));
    let from = 44_100 / 4 * 2;
    assert_eq!(samples(clip), whole[from..from + 44_100 * 5 / 4 * 2]);

    // Without an output the clip is a private temporary WAV.
    let run = sandbox.run("", &["cut", &track, "1", "1.5"]);
    assert_eq!((run.status(), run.stderr()), (0, ""));
    let path = Path::new(run.stdout().lines().next().unwrap());
    assert!(path.is_absolute() && path.extension().unwrap() == "wav");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[test]
fn every_format_converts_and_decodes() {
    let sandbox = Sandbox::new();
    let track = track(&sandbox);
    for format in FORMATS {
        let name = format!("converted.{}", format.extension);
        let result = run_json(&sandbox, "clips", &["convert", &track, &name]);
        let clip = &result["clips"][0];
        let path = clip_path(clip);
        assert_eq!(path, std::path::absolute(sandbox.path(&name)).unwrap());
        assert_eq!(clip["bytes"], std::fs::metadata(path).unwrap().len());
        assert_eq!(clip["channels"], 2);
        let seconds = clip["seconds"].as_f64().unwrap();
        assert!((seconds - 2.0).abs() < 0.08, "{name}: {seconds} s");
        // Decoding agrees with the stated length and finds the tone.
        let decoded = decode(path);
        let rate = clip["sampleRate"].as_f64().unwrap();
        let length = decoded.len() as f64 / 2.0 / rate;
        assert!(
            (length - seconds).abs() < 0.04,
            "{name}: {length} s decoded"
        );
        assert!(decoded.iter().any(|&sample| sample.abs() > 2000), "{name}");
        // A bare AAC stream has no place for tags.
        if format.extension != "aac" {
            assert_eq!(clip["tags"]["title"], "Tést track", "{name}");
        }
        // hear's own reading and ffprobe's agree.
        let info = run_json(&sandbox, "media", &["info", &name]);
        for key in [
            "bytes",
            "seconds",
            "frames",
            "codec",
            "sampleRate",
            "channels",
            "tags",
        ] {
            assert_eq!(info[key], clip[key], "{name}: {key}");
        }
    }
}

/// Ogg files keep their tags in the stream, others in the container.
#[test]
fn tags_survive_every_kind_of_container() {
    let sandbox = Sandbox::new();
    track(&sandbox);
    let mut last = "a träck.wav".to_owned();
    for extension in ["ogg", "mp3", "opus", "flac", "m4a", "webm", "wav"] {
        let next = format!("next.{extension}");
        let result = run_json(&sandbox, "clips", &["convert", &last, &next]);
        let tags = &result["clips"][0]["tags"];
        assert_eq!(tags["title"], "Tést track", "{last} to {next}");
        assert_eq!(tags["artist"], "Someone", "{last} to {next}");
        last = next;
    }
}

#[test]
fn a_batch_is_ordered_and_matches_single_cuts() {
    let sandbox = Sandbox::new();
    let source = noise(&sandbox, "source.flac", 120);
    let whole = decode(Path::new(&source));
    let ranges = [
        ("1:02.25", "1:04.25", 62.25),
        ("2.25", "4.25", 2.25),
        ("115.75", "118", 115.75),
    ];
    let mut args = vec!["cut", &source];
    for ((start, end, _), output) in ranges.iter().zip(["b.wav", "a.wav", "c.wav"]) {
        args.extend([start, end, output]);
    }
    let batch = run_json(&sandbox, "clips", &args);
    let clips = batch["clips"].as_array().unwrap();
    assert_eq!(clips.len(), 3);
    for (index, (clip, (start, end, at))) in clips.iter().zip(ranges).enumerate() {
        assert_eq!(clip["startSeconds"], at);
        let from = (at * 48_000.0) as usize * 2;
        let batched = samples(clip);
        assert!(
            batched == whole[from..from + batched.len()],
            "range {index}"
        );
        let output = format!("single {index}.wav");
        let single = run_json(&sandbox, "clips", &["cut", &source, start, end, &output]);
        assert!(batched == samples(&single["clips"][0]), "range {index}");
    }
}

/// Cuts from compressed files start where they should. WebM counts its times in
/// milliseconds and starts Opus 7 ms before zero, so it may be 8 ms off.
#[test]
fn cuts_from_compressed_files_are_accurate() {
    let sandbox = Sandbox::new();
    let source = noise(&sandbox, "source.flac", 30);
    for format in FORMATS {
        let name = format!("long.{}", format.extension);
        ffmpeg(&["-i", &source, sandbox.path(&name).to_str().unwrap()]);
        let whole = decode(&sandbox.path(&name));
        let result = run_json(
            &sandbox,
            "clips",
            &["cut", &name, "21.5", "23.5", &format!("{name}.wav")],
        );
        let clip = samples(&result["clips"][0]);
        assert_eq!(clip.len(), 192_000, "{name}");
        let expected = 21 * 48_000 + 24_000;
        // Compare a stretch in the middle, after the decoder has settled.
        let probe: Vec<i64> = clip
            .chunks(2)
            .skip(48_000)
            .take(400)
            .map(|f| f[0].into())
            .collect();
        let offset = (-960_i64..=960)
            .min_by_key(|offset| {
                let from = (expected + 48_000 + offset) as usize;
                let there = whole.chunks(2).skip(from).take(400);
                probe
                    .iter()
                    .zip(there)
                    .map(|(a, b)| (a - i64::from(b[0])).abs())
                    .sum::<i64>()
            })
            .unwrap();
        let allowed = if format.extension == "webm" { 384 } else { 0 };
        assert!(offset.abs() <= allowed, "{name} is {offset} frames off");
    }
}

#[test]
fn audio_that_begins_late_keeps_its_place() {
    let sandbox = Sandbox::new();
    let source = noise(&sandbox, "source.wav", 3);
    let late = sandbox.path("late.mka").to_str().unwrap().to_owned();
    // The first audio stream begins 1.5 s after the second one.
    ffmpeg(&[
        "-i",
        &source,
        "-itsoffset",
        "1.5",
        "-i",
        &source,
        "-map",
        "1:a",
        "-map",
        "0:a",
        "-c:a",
        "pcm_s16le",
        &late,
    ]);
    let whole = decode(Path::new(&source));
    let result = run_json(&sandbox, "clips", &["cut", &late, "1", "3", "cut.wav"]);
    let clip = samples(&result["clips"][0]);
    assert_eq!(clip.len(), 192_000);
    assert!(clip[..48_000].iter().all(|&sample| sample == 0));
    assert!(clip[48_000..] == whole[..144_000]);
}

#[test]
fn a_cut_past_the_end_is_shorter_and_says_so() {
    let sandbox = Sandbox::new();
    let track = track(&sandbox);
    let result = run_json(&sandbox, "clips", &["cut", &track, "1.5", "60", "tail.wav"]);
    assert_eq!(result["clips"][0]["seconds"], 0.5);
    let error = sandbox
        .run(
            "",
            &[
                "cut", &track, "0", "1", "a.wav", "3", "4", "b.wav", "--json",
            ],
        )
        .error("invalid_input", 2);
    let message = error["message"].as_str().unwrap();
    assert!(
        message.contains("starting at 3 s") && message.contains("2.000 s"),
        "{message}"
    );
    assert_eq!(sandbox.files(), ["a träck.wav", "tail.wav"]);
}

#[test]
fn invalid_requests_change_nothing() {
    let sandbox = Sandbox::new();
    let track = track(&sandbox);
    let before = std::fs::read(&track).unwrap();
    std::fs::write(sandbox.path("notes.txt"), "no audio").unwrap();
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        "color=s=16x16:d=1:r=5",
        "-c:v",
        "mpeg4",
        sandbox.path("silent film.mp4").to_str().unwrap(),
    ]);
    let files = sandbox.files();
    let nine: Vec<String> = (0..9)
        .flat_map(|i| ["0".to_owned(), "1".to_owned(), format!("{i}.wav")])
        .collect();
    let nine: Vec<&str> = ["cut", &track]
        .into_iter()
        .chain(nine.iter().map(String::as_str))
        .collect();
    for (args, code, status) in [
        (&["cut", &track, "1", "0", "x.wav"][..], "invalid_input", 2),
        (&["cut", &track, "1", "1", "x.wav"], "invalid_input", 2),
        (&["cut", &track, "a", "1", "x.wav"], "invalid_input", 2),
        (&["cut", &track, "1"], "invalid_input", 2),
        (
            &["cut", &track, "0", "1", "x.wav", "1", "2"],
            "invalid_input",
            2,
        ),
        (
            &["cut", &track, "0", "1", "x.wav", "1", "2", "./x.wav"],
            "invalid_input",
            2,
        ),
        (&["cut", &track, "0", "1", "x.bad"], "invalid_input", 2),
        (
            &["cut", &track, "0", "1", "missing/x.wav"],
            "invalid_input",
            2,
        ),
        (&nine, "invalid_input", 2),
        (&["cut", &track, "0", "1", &track], "output_exists", 1),
        (&["convert", &track, &track], "output_exists", 1),
        (&["convert", "missing.wav", "x.wav"], "invalid_input", 2),
        (&["convert", ".", "x.wav"], "invalid_input", 2),
        (&["convert", "notes.txt", "x.wav"], "unsupported", 1),
        (&["convert", "silent film.mp4", "x.wav"], "unsupported", 1),
        (&["info", "notes.txt"], "unsupported", 1),
        (&["info", "silent film.mp4"], "unsupported", 1),
        (&["info", "missing.wav"], "invalid_input", 2),
    ] {
        let args: Vec<&str> = args.iter().copied().chain(["--json"]).collect();
        let error = sandbox.run("", &args).error(code, status);
        assert!(error["hint"].is_string(), "{args:?}");
        assert_eq!(sandbox.files(), files, "{args:?}");
    }
    assert_eq!(std::fs::read(&track).unwrap(), before);
}

/// A header without audio, as an aborted recording may leave behind.
#[test]
fn an_empty_stream_has_no_length_and_no_clips() {
    let sandbox = Sandbox::new();
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let writer = hound::WavWriter::create(sandbox.path("empty.wav"), spec).unwrap();
    writer.finalize().unwrap();
    let info = run_json(&sandbox, "media", &["info", "empty.wav"]);
    assert_eq!(
        (&info["seconds"], &info["frames"]),
        (&Value::Null, &Value::Null)
    );
    for args in [
        &["convert", "empty.wav", "x.wav", "--json"][..],
        &["convert", "empty.wav", "x.mp3", "--json"],
        &["cut", "empty.wav", "0", "1", "x.wav", "--json"],
    ] {
        sandbox.run("", args).error("invalid_input", 2);
    }
    assert_eq!(sandbox.files(), ["empty.wav"]);
}

/// FFmpeg reads past damage and succeeds, so hear has to say what happened.
#[test]
fn a_damaged_source_is_never_cut_silently() {
    let sandbox = Sandbox::new();
    let source = noise(&sandbox, "source.wav", 6);
    let damaged = sandbox.path("damaged.mp3");
    ffmpeg(&["-i", &source, damaged.to_str().unwrap()]);
    let mut bytes = std::fs::read(&damaged).unwrap();
    let half = bytes.len() / 2;
    bytes[half..half + 4000].fill(0);
    std::fs::write(&damaged, bytes).unwrap();
    let whole = run_json(&sandbox, "clips", &["convert", "damaged.mp3", "whole.wav"]);
    assert!(whole["warning"].as_str().unwrap().contains("damaged.mp3"));
    // The audio after the damage is there.
    assert!(whole["clips"][0]["seconds"].as_f64().unwrap() > 5.0);
    let text = sandbox.run("", &["convert", "damaged.mp3", "again.wav"]);
    assert!(text.stdout().contains("\nwarning: "), "{}", text.stdout());
    let before = run_json(
        &sandbox,
        "clips",
        &["cut", "damaged.mp3", "0", "1", "intact.wav"],
    );
    assert!(before.get("warning").is_none());
}

#[test]
fn compressed_recordings_match_the_source() {
    let sandbox = Sandbox::new();
    for format in FORMATS {
        let name = format!("take.{}", format.extension);
        let report = sandbox
            .run(
                "wave=sine,freq=1000,channels=2",
                &["record", "3", &name, "--stereo", "--json"],
            )
            .report();
        assert_eq!(
            (&report["seconds"], &report["frames"]),
            (&json!(3.0), &json!(144_000))
        );
        let clip = &report["clips"][0];
        assert_eq!(report["clips"].as_array().unwrap().len(), 1);
        assert!(
            (clip["seconds"].as_f64().unwrap() - 3.0).abs() < 0.06,
            "{clip}"
        );
        let decoded = decode(clip_path(clip));
        let peak = decoded
            .iter()
            .map(|sample| sample.unsigned_abs())
            .max()
            .unwrap();
        assert!((15_000..18_000).contains(&peak), "{name}: peak {peak}");
        if format.extension == "flac" {
            let wav = sandbox
                .run(
                    "wave=sine,freq=1000,channels=2",
                    &["3", "--stereo", "--json"],
                )
                .report();
            assert!(decoded == samples(&wav["clips"][0]));
        }
    }
    let error = sandbox
        .run("wave=silence", &["record", "1", "quiet.mp3", "--json"])
        .error("silence", 1);
    assert_eq!(error["target"]["backend"], "replay");
    assert!(
        !sandbox
            .files()
            .iter()
            .any(|name| name.starts_with(".hear-") || name == "quiet.mp3")
    );
}

/// Stand-ins for the tools on a private PATH.
#[cfg(unix)]
mod tools {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::os::unix::fs::PermissionsExt;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    use support::Finished;

    fn install(sandbox: &Sandbox, name: &str, script: &str) {
        let dir = sandbox.path("bin");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn real(name: &str) -> String {
        let path = std::env::var_os("PATH").unwrap();
        std::env::split_paths(&path)
            .map(|dir| dir.join(name))
            .find(|path| path.is_file())
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned()
    }

    /// Records every start of a tool in `log`, then runs the real one.
    fn trace(sandbox: &Sandbox) {
        std::fs::create_dir_all(sandbox.path("bin")).unwrap();
        for name in ["ffmpeg", "ffprobe"] {
            let log = sandbox.path("bin").join("log");
            let script = format!(
                "echo \"{name} $*\" >> '{}'\nexec '{}' \"$@\"",
                log.display(),
                real(name)
            );
            install(sandbox, name, &script);
        }
    }

    fn log(sandbox: &Sandbox) -> Vec<String> {
        let path = sandbox.path("bin").join("log");
        let log = std::fs::read_to_string(&path).unwrap_or_default();
        let _ = std::fs::remove_file(path);
        log.lines().map(str::to_owned).collect()
    }

    fn run(sandbox: &Sandbox, args: &[&str]) -> Finished {
        let mut command = sandbox.hear("", args);
        command.env("PATH", sandbox.path("bin"));
        Finished(command.output().unwrap())
    }

    #[test]
    fn a_batch_starts_one_ffmpeg_and_probes_no_wav() {
        let sandbox = Sandbox::new();
        let source = noise(&sandbox, "source.flac", 10);
        trace(&sandbox);
        let args = [
            "cut", &source, "1", "2", "a.wav", "5", "6", "b.wav", "8", "9", "c.wav", "--json",
        ];
        run(&sandbox, &args).result("clips");
        let started = log(&sandbox);
        assert_eq!(started.len(), 1, "{started:?}");
        assert!(started[0].starts_with("ffmpeg "));
        assert_eq!(started[0].matches("-protocol_whitelist file").count(), 3);

        // Only compressed outputs are probed, once each.
        run(
            &sandbox,
            &[
                "cut", &source, "1", "2", "d.mp3", "3", "4", "e.wav", "--json",
            ],
        )
        .result("clips");
        let started = log(&sandbox);
        assert_eq!(started.len(), 2, "{started:?}");

        // Recording WAV starts nothing.
        run(&sandbox, &["1", "--json"]).report();
        assert!(log(&sandbox).is_empty());
    }

    #[test]
    fn missing_tools_are_named_with_a_remedy() {
        let sandbox = Sandbox::new();
        let track = track(&sandbox);
        std::fs::create_dir(sandbox.path("bin")).unwrap();
        for (args, tool) in [
            (&["info", &track, "--json"][..], "ffprobe"),
            (&["cut", &track, "0", "1", "x.wav", "--json"], "ffmpeg"),
            (&["convert", &track, "x.mp3", "--json"], "ffmpeg"),
            (&["record", "1", "x.mp3", "--json"], "ffmpeg"),
        ] {
            let error = run(&sandbox, args).error("missing_dependency", 1);
            assert!(
                error["message"].as_str().unwrap().starts_with(tool),
                "{error}"
            );
            assert!(error["hint"].as_str().unwrap().contains("Install FFmpeg"));
        }
        // Recording WAV needs neither.
        let report = run(&sandbox, &["record", "1", "take.wav", "--json"]).report();
        assert_eq!(samples(&report["clips"][0]).len(), 48_000);
        assert_eq!(sandbox.files(), ["a träck.wav", "bin", "take.wav"]);
    }

    #[test]
    fn a_missing_encoder_is_found_before_recording() {
        let sandbox = Sandbox::new();
        let track = track(&sandbox);
        trace(&sandbox);
        // An FFmpeg without its MP3 encoder.
        let script = format!(
            "case \"$*\" in\n*-encoders*) echo ' A....D flac  FLAC'; exit 0;;\n*libmp3lame*) \
             echo \"[aost#0:0 @ 0x1] Unknown encoder 'libmp3lame'\" >&2; exit 8;;\nesac\nexec '{}' \"$@\"",
            real("ffmpeg")
        );
        install(&sandbox, "ffmpeg", &script);
        for args in [
            &["convert", &track, "x.mp3", "--json"][..],
            &["record", "1", "x.mp3", "--json"],
        ] {
            let error = run(&sandbox, args).error("missing_dependency", 1);
            assert!(error["message"].as_str().unwrap().contains("libmp3lame"));
            // The source was never opened, so the error has no target.
            assert!(error.get("target").is_none());
        }
        assert_eq!(sandbox.files(), ["a träck.wav", "bin"]);
    }

    /// Someone else creates one of the outputs while FFmpeg runs.
    #[test]
    fn a_late_conflict_saves_nothing_and_replaces_nothing() {
        let sandbox = Sandbox::new();
        let track = track(&sandbox);
        for late in ["b.wav", "a.wav"] {
            let script = format!(
                "'{}' \"$@\" || exit\nprintf theirs > '{}'",
                real("ffmpeg"),
                sandbox.path(late).display()
            );
            install(&sandbox, "ffmpeg", &script);
            let args = [
                "cut", &track, "0", "1", "a.wav", "1", "2", "b.wav", "--json",
            ];
            // Both outputs are checked again before the first is published.
            let error = run(&sandbox, &args).error("output_exists", 1);
            assert!(error["paths"][0].as_str().unwrap().ends_with(late));
            assert!(error.get("committed").is_none());
            assert_eq!(std::fs::read(sandbox.path(late)).unwrap(), b"theirs");
            assert_eq!(sandbox.files().len(), 3);
            std::fs::remove_file(sandbox.path(late)).unwrap();
        }
    }

    #[test]
    fn a_full_disk_and_a_dead_encoder_are_reported() {
        let sandbox = Sandbox::new();
        let track = track(&sandbox);
        let encoders = "case \"$*\" in *-encoders*) echo ' A....D libmp3lame MP3'; exit 0;; esac";
        trace(&sandbox);
        install(
            &sandbox,
            "ffmpeg",
            &format!(
                "{encoders}\necho 'av_interleaved_write_frame(): No space left on device' >&2; exit 1"
            ),
        );
        for args in [
            &["convert", &track, "x.mp3", "--json"][..],
            &["record", "10", "x.mp3", "--json"],
        ] {
            let error = run(&sandbox, args).error("io_error", 1);
            assert_eq!(error["message"], "The disk is full");
        }
        install(&sandbox, "ffmpeg", &format!("{encoders}\nkill -9 $$"));
        run(&sandbox, &["record", "10", "x.mp3", "--json"]).error("io_error", 1);
        assert_eq!(sandbox.files(), ["a träck.wav", "bin"]);
    }

    #[test]
    fn an_interrupt_stops_ffmpeg_and_saves_nothing() {
        let sandbox = Sandbox::new();
        let track = track(&sandbox);
        trace(&sandbox);
        let pid = sandbox.path("bin").join("pid");
        let hang = format!(
            "case \"$*\" in *-encoders*) echo ' A....D libmp3lame MP3'; exit 0;; esac\n\
             echo $$ > '{}'\nexec /bin/sleep 60",
            pid.display()
        );
        install(&sandbox, "ffmpeg", &hang);
        for args in [
            &["convert", &track, "x.mp3", "--json"][..],
            &["record", "60", "x.mp3", "--json"],
        ] {
            let _ = std::fs::remove_file(&pid);
            let mut command = sandbox.hear("pace=realtime", args);
            command.env("PATH", sandbox.path("bin"));
            let mut child = command
                .stderr(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let deadline = Instant::now() + Duration::from_secs(10);
            let tool = loop {
                match std::fs::read_to_string(&pid) {
                    Ok(text) if text.ends_with('\n') => break text.trim().to_owned(),
                    _ => assert!(Instant::now() < deadline, "ffmpeg did not start"),
                }
                std::thread::sleep(Duration::from_millis(10));
            };
            let signal = |pid: &str, signal: &str| {
                Command::new("kill")
                    .args([signal, pid])
                    .stderr(Stdio::null())
                    .status()
                    .unwrap()
                    .success()
            };
            assert!(signal(&child.id().to_string(), "-INT"));
            let error = BufReader::new(child.stderr.take().unwrap())
                .lines()
                .next()
                .unwrap()
                .unwrap();
            assert_eq!(support::parse("error", &error)["code"], "interrupted");
            assert_eq!(child.wait().unwrap().code(), Some(130));
            assert!(!signal(&tool, "-0"), "ffmpeg survived");
            assert_eq!(sandbox.files(), ["a träck.wav", "bin"]);
        }
    }
}
