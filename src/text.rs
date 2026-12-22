//! Text for people. Files come first, one absolute path per line.

use std::collections::BTreeMap;

use hear_core::live::LevelReading;
use hear_core::media::Exported;
use hear_core::{
    Application, CaptureReport, ChannelLevel, Clip, Device, HearError, MediaInfo, NowPlaying,
    Player, PlayerState,
};

use crate::events::{Assertion, Detection, Verdict, WatchStatus, WatchSummary};

pub fn recording(report: &CaptureReport) -> String {
    let mut text = paths(&report.clips);
    let bytes = report.clips.iter().map(|clip| clip.bytes).sum();
    let mut summary = vec![format!("{:.3} s", report.seconds), size(bytes)];
    if report.clips.len() > 1 {
        summary.insert(0, format!("{} files", report.clips.len()));
    }
    if let Some(clip) = report.clips.first() {
        summary.push(sound(clip.sample_rate, clip.channels, &clip.codec));
    }
    summary.push(peak(&report.levels.channels));
    line(&mut text, &summary.join(" · "));
    if report.levels.mono_cancellation && report.clips.iter().all(|clip| clip.channels == 1) {
        line(
            &mut text,
            "The channels largely cancel in mono. Retry with --stereo.",
        );
    }
    text
}

/// Cut and converted files. Several are described in the order of their paths.
pub fn exported(saved: &Exported) -> String {
    let clips = &saved.clips;
    let mut text = paths(clips);
    for (index, clip) in clips.iter().enumerate() {
        let mut summary = format!(
            "{:.3} s · {} · {}",
            clip.seconds,
            size(clip.bytes),
            sound(clip.sample_rate, clip.channels, &clip.codec)
        );
        if clips.len() > 1 {
            summary = format!("{}. {summary}", index + 1);
        }
        line(&mut text, &summary);
    }
    if let Some(clip) = clips.first() {
        text.push_str(&title(&clip.tags));
    }
    if let Some(warning) = &saved.warning {
        line(&mut text, &format!("warning: {warning}"));
    }
    text
}

pub fn info(info: &MediaInfo) -> String {
    let mut text = format!("{}\n", info.path.display());
    let mut summary = vec![
        size(info.bytes),
        sound(info.sample_rate, info.channels, &info.codec),
    ];
    if let Some(seconds) = info.seconds {
        summary.insert(0, format!("{seconds:.3} s"));
    }
    line(&mut text, &summary.join(" · "));
    text.push_str(&title(&info.tags));
    text
}

pub fn detection(found: &Detection) -> String {
    format!(
        "Sound began at {:.3} s · {}\n",
        found.at_seconds,
        peak(found.channels)
    )
}

pub fn verdict(verdict: &Verdict) -> String {
    let found = match (verdict.assertion, verdict.at_seconds) {
        (Assertion::Audible, Some(at)) => format!("sound at {at:.3} s"),
        (Assertion::Audible, None) => format!("no sound in {:.3} s", verdict.seconds),
        (Assertion::NoClipping, Some(at)) => format!("clipping at {at:.3} s"),
        (Assertion::NoClipping, None) => format!("no clipping in {:.3} s", verdict.seconds),
    };
    let result = if verdict.passed { "passed" } else { "failed" };
    format!("{result}: {found} · {}\n", peak(verdict.channels))
}

pub fn status(status: &WatchStatus) -> String {
    let Some(watch) = &status.watch else {
        return "No watch is running.\n".to_owned();
    };
    let summary = &watch.summary;
    let mut text = format!(
        "Watching {} for {:.1} s (process {})\n{:.1} of {} s can be saved\n",
        summary.target.name,
        summary.seconds,
        summary.pid,
        watch.available_seconds,
        summary.buffer_seconds,
    );
    if summary.losses > 0 {
        line(
            &mut text,
            &format!("Audio was lost {} times", summary.losses),
        );
    }
    text
}

/// The end of a watch.
pub fn watched(summary: &WatchSummary) -> String {
    format!(
        "Stopped watching {} after {:.1} s\n",
        summary.target.name, summary.seconds
    )
}

/// One line per reading: the peak and RMS level of every channel.
pub fn level(reading: &LevelReading) -> String {
    let db = |level: Option<f64>| {
        level.map_or_else(|| format!("{:>6}", "-"), |level| format!("{level:6.1}"))
    };
    let mut text = format!("{:9.2} s", reading.at_seconds);
    for channel in &reading.channels {
        text.push_str(&format!(
            "   {} peak {} rms",
            db(channel.peak_dbfs),
            db(channel.rms_dbfs)
        ));
    }
    if reading.clipping {
        text.push_str("   clipping");
    }
    text.push('\n');
    text
}

pub fn moment(at_seconds: f64, what: &str) -> String {
    format!("{at_seconds:9.2} s   {what}\n")
}

pub fn devices(devices: &[Device]) -> String {
    if devices.is_empty() {
        return "There are no output devices.\n".to_owned();
    }
    let rows = devices.iter().map(|device| {
        let mark = if device.default { " (default)" } else { "" };
        [device.id.clone(), format!("{}{mark}", device.name)]
    });
    table(["ID", "NAME"], rows.collect())
}

pub fn applications(applications: &[Application]) -> String {
    if applications.is_empty() {
        return "No application is using audio.\n".to_owned();
    }
    let rows = applications.iter().map(|application| {
        let mark = if application.playing {
            " (playing)"
        } else {
            ""
        };
        [
            application.pid.to_string(),
            format!("{}{mark}", application.name),
        ]
    });
    table(["PID", "NAME"], rows.collect())
}

pub fn now_playing(now: &NowPlaying) -> String {
    let mut text = now
        .players
        .iter()
        .map(player)
        .collect::<Vec<_>>()
        .join("\n");
    if now.players.is_empty() {
        let what = now.limited_to.map_or_else(
            || "No media player".to_owned(),
            |names| format!("None of {}", names.join(", ")),
        );
        line(&mut text, &format!("{what} is open."));
    }
    if !now.unavailable.is_empty() {
        text.push('\n');
    }
    for player in &now.unavailable {
        line(&mut text, &plain(&player.message));
        if let Some(hint) = &player.hint {
            line(&mut text, &plain(&format!("hint: {hint}")));
        }
    }
    text
}

/// A player, its track and where it is, as far as they are known.
fn player(player: &Player) -> String {
    let state = match player.state {
        PlayerState::Playing => "playing",
        PlayerState::Changing => "changing track",
        PlayerState::Paused => "paused",
        PlayerState::Stopped => "stopped",
    };
    let track = [&player.title, &player.artist, &player.album];
    let clock = |seconds: f64| {
        let seconds = seconds as u64;
        format!("{}:{:02}", seconds / 60, seconds % 60)
    };
    let place = match (player.position_seconds, player.duration_seconds) {
        (Some(position), Some(length)) => Some(format!("{} of {}", clock(position), clock(length))),
        (Some(position), None) => Some(clock(position)),
        (None, length) => length.map(clock),
    };
    let details = [
        place,
        player.disc_number.map(|disc| format!("disc {disc}")),
        player.track_number.map(|track| format!("track {track}")),
        player.url.clone(),
    ];
    let mut text = format!("{} · {state}\n", plain(&player.name));
    for parts in [
        track.into_iter().flatten().cloned().collect::<Vec<_>>(),
        details.into_iter().flatten().collect(),
    ] {
        if !parts.is_empty() {
            line(&mut text, &plain(&parts.join(" · ")));
        }
    }
    text
}

pub fn failure(error: &HearError) -> String {
    let mut text = format!("hear: {error}\n");
    if let Some(hint) = &error.hint {
        line(&mut text, &format!("hint: {hint}"));
    }
    for path in &error.committed {
        line(&mut text, &format!("saved: {}", path.display()));
    }
    text
}

/// Text that another program chose, such as a title, without what would control the
/// terminal.
fn plain(text: &str) -> String {
    text.replace(char::is_control, " ")
}

fn line(text: &mut String, line: &str) {
    text.push_str(line);
    text.push('\n');
}

fn paths(clips: &[Clip]) -> String {
    clips
        .iter()
        .map(|clip| format!("{}\n", clip.path.display()))
        .collect()
}

/// Two columns, the first padded to its widest entry.
fn table(header: [&str; 2], rows: Vec<[String; 2]>) -> String {
    let width = rows
        .iter()
        .map(|[first, _]| first.chars().count())
        .chain([header[0].len()])
        .max()
        .unwrap_or_default();
    let mut text = format!("{:width$}  {}\n", header[0], header[1]);
    for [first, second] in rows {
        text.push_str(&format!("{first:width$}  {}\n", plain(&second)));
    }
    text
}

fn title(tags: &BTreeMap<String, String>) -> String {
    let parts: Vec<&str> = ["title", "artist", "album"]
        .iter()
        .filter_map(|tag| tags.get(*tag))
        .map(String::as_str)
        .collect();
    if parts.is_empty() {
        String::new()
    } else {
        format!("{}\n", plain(&parts.join(" · ")))
    }
}

fn peak(channels: &[ChannelLevel]) -> String {
    channels
        .iter()
        .filter_map(|channel| channel.peak_dbfs)
        .reduce(f64::max)
        .map_or_else(
            || "digital silence".to_owned(),
            |peak| format!("peak {peak:.1} dBFS"),
        )
}

fn sound(sample_rate: u32, channels: u16, codec: &str) -> String {
    let channels = match channels {
        1 => "mono".to_owned(),
        2 => "stereo".to_owned(),
        count => format!("{count} channels"),
    };
    format!("{sample_rate} Hz · {channels} · {codec}")
}

fn size(bytes: u64) -> String {
    let kib = bytes as f64 / 1024.0;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if kib < 1024.0 {
        format!("{kib:.1} KiB")
    } else {
        format!("{:.1} MiB", kib / 1024.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_tables() {
        assert_eq!(size(512), "512 B");
        assert_eq!(size(1_572_864), "1.5 MiB");
        let rows = vec![
            ["7".to_owned(), "a".to_owned()],
            ["42000".to_owned(), "b".to_owned()],
        ];
        assert_eq!(
            table(["PID", "NAME"], rows),
            "PID    NAME\n7      a\n42000  b\n"
        );
    }
}
