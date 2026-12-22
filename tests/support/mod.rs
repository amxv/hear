//! Runs the real binary against the replay source.
//!
//! Test builds enable hear-core's `replay` feature, so `HEAR_TEST_SOURCE`
//! selects a deterministic source below the ordinary dispatch path. Its
//! settings are documented in `crates/hear-core/src/replay.rs`.
#![allow(dead_code, reason = "each test binary uses part of the harness")]

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::OnceLock;

use serde_json::{Value, json};
use tempfile::TempDir;

/// A private directory that also serves as the binary's temporary directory.
pub struct Sandbox {
    root: TempDir,
}

impl Sandbox {
    pub fn new() -> Self {
        Sandbox {
            root: tempfile::Builder::new()
                .prefix("hear é test ")
                .tempdir()
                .unwrap(),
        }
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    /// The binary with `source` as its audio, isolated in this directory.
    pub fn hear(&self, source: &str, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_hear"));
        command
            .args(args)
            .current_dir(self.root.path())
            .env("TMPDIR", self.root.path())
            .env("TMP", self.root.path())
            .env("TEMP", self.root.path())
            // Where a watch is reached, on each system.
            .env("XDG_RUNTIME_DIR", self.root.path())
            .env("HOME", self.root.path())
            .env("LOCALAPPDATA", self.root.path())
            .env("HEAR_TEST_SOURCE", source)
            .stdin(Stdio::null());
        command
    }

    pub fn run(&self, source: &str, args: &[&str]) -> Finished {
        Finished(self.hear(source, args).output().unwrap())
    }

    /// Names in the directory, sorted. Staging leftovers would show up here.
    pub fn files(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.root.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }
}

pub struct Finished(pub Output);

impl Finished {
    pub fn stdout(&self) -> &str {
        std::str::from_utf8(&self.0.stdout).unwrap()
    }

    pub fn stderr(&self) -> &str {
        std::str::from_utf8(&self.0.stderr).unwrap()
    }

    pub fn status(&self) -> i32 {
        self.0.status.code().unwrap()
    }

    /// The one report of a successful `--json` recording.
    pub fn report(&self) -> Value {
        self.result("report")
    }

    /// The one result of a successful `--json` run, as `shape` in the schema.
    pub fn result(&self, shape: &str) -> Value {
        assert_eq!(self.status(), 0, "{}", self.stderr());
        assert_eq!(self.stderr(), "");
        only_line(shape, self.stdout())
    }

    /// The one error of a failed `--json` run.
    pub fn error(&self, code: &str, status: i32) -> Value {
        assert_eq!(self.stdout(), "");
        let error = only_line("error", self.stderr());
        assert_eq!(error["code"], code, "{error}");
        assert_eq!(self.status(), status);
        error
    }

    /// Every event of an `--events` run.
    pub fn events(&self) -> Vec<Value> {
        assert_eq!(self.stderr(), "");
        assert!(self.stdout().ends_with('\n'));
        self.stdout()
            .lines()
            .map(|line| parse("event", line))
            .collect()
    }
}

/// Runs the installed FFmpeg to make or decode a fixture.
pub fn ffmpeg(args: &[&str]) {
    let run = Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-y"])
        .args(args)
        .output()
        .expect("the file tests need ffmpeg on the PATH");
    assert!(
        run.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&run.stderr)
    );
}

fn only_line(shape: &str, text: &str) -> Value {
    assert_eq!(text.matches('\n').count(), 1, "{text:?}");
    assert!(text.ends_with('\n'));
    parse(shape, text)
}

/// Parses `text` and validates it as `shape` in the published schema.
pub fn parse(shape: &str, text: &str) -> Value {
    static SCHEMA: OnceLock<Value> = OnceLock::new();
    let schema = SCHEMA.get_or_init(|| {
        serde_json::from_str(include_str!("../../schemas/hear-v1.schema.json")).unwrap()
    });
    let value: Value = serde_json::from_str(text).unwrap();
    let validator = jsonschema::validator_for(&json!({
        "$schema": schema["$schema"],
        "$defs": schema["$defs"],
        "$ref": format!("#/$defs/{shape}"),
    }))
    .unwrap();
    let problems: Vec<String> = validator
        .iter_errors(&value)
        .map(|error| format!("{}: {error}", error.instance_path()))
        .collect();
    assert!(problems.is_empty(), "{shape} {value}: {problems:?}");
    value
}

pub fn clip_path(clip: &Value) -> &Path {
    Path::new(clip["path"].as_str().unwrap())
}

/// Reads a clip with an independent WAV parser and checks its stated facts.
pub fn samples(clip: &Value) -> Vec<i16> {
    let path = clip_path(clip);
    assert!(path.is_absolute());
    assert_eq!(clip["bytes"], std::fs::metadata(path).unwrap().len());
    let mut reader = hound::WavReader::open(path).unwrap();
    let spec = reader.spec();
    assert_eq!(clip["sampleRate"], spec.sample_rate);
    assert_eq!(clip["channels"], spec.channels);
    assert_eq!(clip["frames"], reader.duration());
    let seconds = f64::from(reader.duration()) / f64::from(spec.sample_rate);
    assert_eq!(clip["seconds"], seconds);
    reader
        .samples::<i16>()
        .map(|sample| sample.unwrap())
        .collect()
}
