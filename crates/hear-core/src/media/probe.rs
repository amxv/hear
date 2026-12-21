//! What a media file contains.
//!
//! WAV files that hear made are read directly. Everything else goes through
//! ffprobe.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Stdio;

use lofty::config::ParseOptions;
use lofty::file::TaggedFileExt;
use lofty::probe::Probe;
use lofty::tag::ItemKey;
use serde_json::Value;

use super::tools::{Tool, run};
use super::{MediaInfo, file_url};
use crate::cancel::CancelToken;
use crate::error::{ErrorCode, HearError, Result};
use crate::time::frames_to_seconds;

/// Tags worth reporting, by the names FFmpeg gives them.
const TAGS: [(&str, ItemKey); 10] = [
    ("title", ItemKey::TrackTitle),
    ("artist", ItemKey::TrackArtist),
    ("album", ItemKey::AlbumTitle),
    ("album_artist", ItemKey::AlbumArtist),
    ("composer", ItemKey::Composer),
    ("genre", ItemKey::Genre),
    ("date", ItemKey::RecordingDate),
    ("track", ItemKey::TrackNumber),
    ("disc", ItemKey::DiscNumber),
    ("comment", ItemKey::Comment),
];

/// Describes the first audio stream of a file.
pub(super) fn probe(ffprobe: &Tool, path: &Path, cancel: &CancelToken) -> Result<MediaInfo> {
    let bytes = size(path)?;
    let found = streams(ffprobe, path, &[], cancel)?;
    let Some(stream) = found["streams"].get(0) else {
        return Err(HearError::new(
            ErrorCode::Unsupported,
            format!("{} has no audio stream", path.display()),
        )
        .with_hint("Choose a file that contains audio.")
        .with_path(path));
    };
    let container = &found["format"];
    let sample_rate = number(&stream["sample_rate"]).unwrap_or_default() as u32;
    let codec = stream["codec_name"]
        .as_str()
        .unwrap_or("unknown")
        .to_owned();
    let mut seconds = number(&stream["duration"]).or_else(|| number(&container["duration"]));
    if container["format_name"] == "aac" {
        // A bare AAC stream states no length and ffprobe guesses one from the
        // bit rate, so count its packets.
        let counted = streams(ffprobe, path, &["-count_packets"], cancel)?;
        let packets = number(&counted["streams"][0]["nb_read_packets"]);
        let high_efficiency = stream["profile"]
            .as_str()
            .is_some_and(|profile| profile.starts_with("HE-AAC"));
        let samples = if high_efficiency { 2048.0 } else { 1024.0 };
        seconds = packets.map(|packets| packets * samples / f64::from(sample_rate));
    }
    // Lossless streams count their length in frames.
    let lossless = codec.starts_with("pcm_") || codec == "flac" || codec == "alac";
    let frames = (lossless && stream["time_base"] == format!("1/{sample_rate}").as_str())
        .then(|| stream["duration_ts"].as_u64())
        .flatten();
    let mut tags = BTreeMap::new();
    for source in [&stream["tags"], &container["tags"]] {
        for (key, value) in source.as_object().into_iter().flatten() {
            let key = key.to_ascii_lowercase();
            if let Some(value) = value.as_str()
                && TAGS.iter().any(|(name, _)| *name == key)
            {
                tags.insert(key, value.to_owned());
            }
        }
    }
    Ok(MediaInfo {
        path: path.to_path_buf(),
        bytes,
        seconds: seconds.filter(|seconds| *seconds > 0.0),
        frames: frames.filter(|&frames| frames > 0),
        codec,
        sample_rate,
        channels: number(&stream["channels"]).unwrap_or_default() as u16,
        tags,
    })
}

fn streams(ffprobe: &Tool, path: &Path, extra: &[&str], cancel: &CancelToken) -> Result<Value> {
    let tags: Vec<&str> = TAGS.iter().map(|(name, _)| *name).collect();
    let tags = tags.join(",");
    let entries = format!(
        "stream=codec_name,profile,channels,sample_rate,duration,duration_ts,time_base,nb_read_packets\
         :format=format_name,duration:format_tags={tags}:stream_tags={tags}"
    );
    let mut command = ffprobe.command();
    command
        .args(["-v", "error", "-protocol_whitelist", "file"])
        .args(["-select_streams", "a:0", "-show_entries", &entries])
        .args(extra)
        .args(["-of", "json", "-i"])
        .arg(file_url(path))
        .stdout(Stdio::piped());
    let finished = run(command, cancel)?;
    if !finished.status.success() {
        return Err(HearError::new(
            ErrorCode::Unsupported,
            format!("Cannot read {}: {}", path.display(), finished.complaint()),
        )
        .with_hint("Check that the file is complete and contains audio.")
        .with_path(path));
    }
    serde_json::from_slice(&finished.stdout).map_err(|error| {
        HearError::new(
            ErrorCode::Internal,
            format!("Cannot understand ffprobe's answer: {error}"),
        )
    })
}

/// ffprobe prints most numbers as strings.
fn number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str()?.parse().ok())
        .filter(|number| number.is_finite())
}

/// Describes a WAV file with 16-bit samples from its own header and tags.
pub(super) fn wav(path: &Path) -> Result<MediaInfo> {
    let unreadable = |error: &dyn std::fmt::Display| {
        HearError::new(
            ErrorCode::Internal,
            format!("Cannot read back {}: {error}", path.display()),
        )
    };
    let reader = hound::WavReader::open(path).map_err(|error| unreadable(&error))?;
    let spec = reader.spec();
    let frames = u64::from(reader.duration());
    let tagged = Probe::open(path)
        .map(|probe| probe.options(ParseOptions::new().read_properties(false)))
        .and_then(|probe| probe.read())
        .map_err(|error| unreadable(&error))?;
    let mut tags = BTreeMap::new();
    for tag in tagged.tags() {
        for (name, key) in TAGS {
            if let Some(value) = tag.get_string(key) {
                tags.entry(name.to_owned())
                    .or_insert_with(|| value.to_owned());
            }
        }
    }
    Ok(MediaInfo {
        path: path.to_path_buf(),
        bytes: size(path)?,
        seconds: (frames > 0).then(|| frames_to_seconds(frames, spec.sample_rate)),
        frames: (frames > 0).then_some(frames),
        codec: "pcm_s16le".to_owned(),
        sample_rate: spec.sample_rate,
        channels: spec.channels,
        tags,
    })
}

fn size(path: &Path) -> Result<u64> {
    fs::metadata(path)
        .map(|metadata| metadata.len())
        .map_err(|error| HearError::io(format_args!("Cannot read {}", path.display()), &error))
}
