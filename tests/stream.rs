//! Raw samples and live events through real pipes: complete, closed, blocked
//! and interrupted.

mod support;

use std::io::Read;
#[cfg(unix)]
use std::io::{PipeReader, Write};
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

use support::{Sandbox, parse};

fn start(sandbox: &Sandbox, source: &str, args: &[&str]) -> Child {
    sandbox
        .hear(source, args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

/// Starts hear with a pipe that is already full, so its first write blocks.
#[cfg(unix)]
fn start_blocked(sandbox: &Sandbox, source: &str, args: &[&str]) -> (Child, PipeReader) {
    let (reader, mut writer) = std::io::pipe().unwrap();
    writer.write_all(&[b'\n'; 65_536]).unwrap();
    let child = sandbox
        .hear(source, args)
        .stdout(writer)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    (child, reader)
}

/// Waits for hear and returns its exit status and what it said.
fn end(mut child: Child, within: Duration) -> (Option<i32>, String) {
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if started.elapsed() > within {
            child.kill().unwrap();
            panic!("still running after {within:?}");
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let mut stderr = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut stderr)
        .unwrap();
    (status.code(), stderr)
}

fn floats(bytes: &[u8]) -> Vec<f32> {
    let (values, rest) = bytes.as_chunks::<4>();
    assert!(
        rest.is_empty() && values.len().is_multiple_of(2),
        "{} bytes",
        bytes.len()
    );
    values
        .iter()
        .map(|value| f32::from_le_bytes(*value))
        .collect()
}

/// Amplitude of one frequency in one channel, by correlation.
fn amplitude(samples: &[f32], channel: usize, frequency: f64) -> f64 {
    let frames = samples.len() / 2;
    let (mut real, mut imaginary) = (0.0, 0.0);
    for (frame, pair) in samples.as_chunks::<2>().0.iter().enumerate() {
        let angle = std::f64::consts::TAU * frequency * frame as f64 / 48_000.0;
        real += f64::from(pair[channel]) * angle.cos();
        imaginary += f64::from(pair[channel]) * angle.sin();
    }
    2.0 * real.hypot(imaginary) / frames as f64
}

#[test]
fn the_stream_is_nothing_but_samples() {
    let sandbox = Sandbox::new();
    for rate in [44_100_u32, 48_000] {
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: rate,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let mut writer = hound::WavWriter::create(sandbox.path("two.wav"), spec).unwrap();
        for frame in 0..rate * 3 {
            for frequency in [1000.0, 1700.0] {
                let time = f64::from(frame) / f64::from(rate);
                let value = (std::f64::consts::TAU * frequency * time).sin() * 0.4;
                writer.write_sample(value as f32).unwrap();
            }
        }
        writer.finalize().unwrap();
        let run = sandbox.run("file=two.wav", &["stream", "--format", "f32le"]);
        // The fixture ends, which a live source never does by itself.
        assert_eq!(run.status(), 1);
        assert!(
            run.stderr()
                .starts_with("hear: The source ended after 3.000 seconds")
        );
        let samples = floats(&run.0.stdout);
        let frames = samples.len() / 2;
        assert!((144_000 - 1200..=144_000).contains(&frames), "{frames}");
        let second = &samples[48_000..144_000];
        for (channel, own, other) in [(0, 1000.0, 1700.0), (1, 1700.0, 1000.0)] {
            assert!((amplitude(second, channel, own) - 0.4).abs() < 0.001);
            assert!(amplitude(second, channel, other) < 0.0005);
        }
    }
    // A mono source is on both channels, sample for sample.
    let run = sandbox.run("wave=ramp,seconds=1", &["stream"]);
    let samples = floats(&run.0.stdout);
    assert_eq!(samples.len(), 96_000);
    for (frame, pair) in samples.as_chunks::<2>().0.iter().enumerate() {
        let expected = f32::from(hear_core::replay::ramp_value(frame as u64, 0)) / 32_768.0;
        assert_eq!(*pair, [expected, expected]);
    }
}

#[test]
fn a_gap_ends_the_stream_where_it_is() {
    let sandbox = Sandbox::new();
    let run = sandbox.run("wave=ramp,loss_at=0.5", &["stream"]);
    assert_eq!(run.status(), 1);
    assert_eq!(floats(&run.0.stdout).len(), 48_000);
    assert!(
        run.stderr().contains("lost 480 frames at 0.500 s"),
        "{}",
        run.stderr()
    );
}

#[test]
fn a_reader_that_closes_early_ends_the_stream_quietly() {
    let sandbox = Sandbox::new();
    let mut child = start(&sandbox, "pace=realtime", &["stream"]);
    let mut bytes = vec![0; 8 * 4_800];
    let mut stdout = child.stdout.take().unwrap();
    stdout.read_exact(&mut bytes).unwrap();
    drop(stdout);
    let (status, stderr) = end(child, Duration::from_secs(2));
    assert_eq!((status, stderr.as_str()), (Some(0), ""));
}

/// Neither command may wait for a reader that never reads.
#[test]
fn a_reader_that_never_reads_cannot_hold_hear() {
    let sandbox = Sandbox::new();
    let mut child = start(&sandbox, "pace=realtime", &["stream"]);
    let _unread = child.stdout.take().unwrap();
    let (status, stderr) = end(child, Duration::from_secs(12));
    assert_eq!(status, Some(1));
    assert!(stderr.contains("stopped reading"), "{stderr}");

    // Ten minutes of changing levels, delivered much faster than they are read.
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 8_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(sandbox.path("long.wav"), spec).unwrap();
    for frame in 0..600 * 8_000 {
        let level = 1_000 * (1 + frame / 4_000 % 7);
        let sign = if frame % 16 < 8 { 1 } else { -1 };
        writer.write_sample((level * sign) as i16).unwrap();
    }
    writer.finalize().unwrap();
    let mut child = start(&sandbox, "file=long.wav", &["monitor", "--json"]);
    let mut stdout = child.stdout.take().unwrap();
    std::thread::sleep(Duration::from_secs(1));
    let mut first = [0; 1];
    stdout.read_exact(&mut first).unwrap();
    let mut rest = String::new();
    stdout.read_to_string(&mut rest).unwrap();
    let (status, stderr) = end(child, Duration::from_secs(2));
    assert_eq!((status, stderr.as_str()), (Some(1), ""));
    let text = format!("{}{rest}", char::from(first[0]));
    let events: Vec<_> = text.lines().map(|line| parse("event", line)).collect();
    assert_eq!(events[0]["event"], "ready");
    assert_eq!(events.last().unwrap()["code"], "broken_source");
    // What did not fit was dropped, oldest first. The newest is there.
    let levels: Vec<f64> = events
        .iter()
        .filter(|event| event["event"] == "level")
        .map(|event| event["atSeconds"].as_f64().unwrap())
        .collect();
    let gap = levels
        .windows(2)
        .map(|pair| pair[1] - pair[0])
        .fold(0.0, f64::max);
    assert!(gap > 10.0, "{gap}");
    assert!(*levels.last().unwrap() > 599.0);
}

#[cfg(unix)]
#[test]
fn interrupts_end_live_commands_at_once() {
    let sandbox = Sandbox::new();
    for (args, reads) in [
        (&["stream"][..], true),
        (&["stream"], false),
        (&["monitor", "--json"], true),
        (&["monitor", "--json"], false),
        (&["wait", "--threshold-db", "0", "--events"], true),
        (
            &["assert", "--no-clipping", "--within", "60", "--events"],
            true,
        ),
        (&["record", "--until-silence", "3", "--events"], true),
    ] {
        let source = "wave=ramp,pace=realtime";
        let (child, mut stdout, mut unread) = if reads {
            let mut child = start(&sandbox, source, args);
            let stdout = child.stdout.take();
            (child, stdout, None)
        } else {
            let (child, reader) = start_blocked(&sandbox, source, args);
            (child, None, Some(reader))
        };
        let reading = stdout.take().map(|mut stdout| {
            std::thread::spawn(move || {
                let mut bytes = Vec::new();
                stdout.read_to_end(&mut bytes).unwrap();
                bytes
            })
        });
        std::thread::sleep(Duration::from_millis(1500));
        let killed = std::process::Command::new("kill")
            .args(["-s", "INT", &child.id().to_string()])
            .status()
            .unwrap();
        assert!(killed.success());
        let (status, stderr) = end(child, Duration::from_secs(1));
        assert_eq!(status, Some(130), "{args:?} {stderr}");
        let Some(bytes) = reading.map(|reading| reading.join().unwrap()) else {
            assert!(stderr.starts_with("hear: Interrupted"), "{stderr}");
            drop(unread.take());
            continue;
        };
        if args[0] == "stream" {
            assert!(floats(&bytes).len() > 48_000);
        } else {
            let text = String::from_utf8(bytes).unwrap();
            let last = parse("event", text.lines().last().unwrap());
            assert_eq!(
                (&last["event"], &last["code"]),
                (&"error".into(), &"interrupted".into())
            );
            assert_eq!(stderr, "");
        }
    }
    assert!(sandbox.files().is_empty(), "{:?}", sandbox.files());
}
