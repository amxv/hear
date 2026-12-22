//! Parsing of user-supplied times.
//!
//! Accepted forms are decimal seconds (`2.25`) and `[HH:]MM:SS[.fraction]`
//! clock times (`1:02.25`, `1:02:03.5`). Duration flags also accept a
//! trailing `s` (`3s`). Signs, exponents, empty components, minutes or
//! seconds of 60 or more and values too large to represent are rejected.

use crate::OUTPUT_SAMPLE_RATE;
use crate::error::{HearError, Result};

/// Parses a time position or length in seconds.
pub fn parse_seconds(text: &str) -> Result<f64> {
    let invalid = || {
        HearError::invalid(format!("Invalid time {text:?}"))
            .with_hint("Use seconds such as 2.5 or a clock time such as 1:02.25 or 1:02:03.5.")
    };
    let parts: Vec<&str> = text.split(':').collect();
    if parts.is_empty() || parts.len() > 3 {
        return Err(invalid());
    }
    let last = parts.len() - 1;
    let mut total = 0.0_f64;
    for (index, part) in parts.iter().enumerate() {
        let (whole, fraction) = match part.split_once('.') {
            Some((whole, fraction)) if index == last => (whole, Some(fraction)),
            Some(_) => return Err(invalid()),
            None => (*part, None),
        };
        if whole.is_empty() || !whole.bytes().all(|b| b.is_ascii_digit()) {
            return Err(invalid());
        }
        if let Some(fraction) = fraction
            && (fraction.is_empty() || !fraction.bytes().all(|b| b.is_ascii_digit()))
        {
            return Err(invalid());
        }
        if whole.len() > 12 {
            return Err(invalid());
        }
        let value: f64 = match fraction {
            Some(fraction) => format!("{whole}.{fraction}")
                .parse()
                .map_err(|_| invalid())?,
            None => whole.parse().map_err(|_| invalid())?,
        };
        if index > 0 && value >= 60.0 {
            return Err(invalid());
        }
        total = total * 60.0 + value;
    }
    if !total.is_finite() {
        return Err(invalid());
    }
    Ok(total)
}

/// Parses a duration, also accepting a trailing `s` such as `3s` or `0.5s`.
pub fn parse_duration(text: &str) -> Result<f64> {
    match text.strip_suffix('s') {
        Some(rest) if !rest.contains(':') => parse_seconds(rest),
        Some(_) => Err(HearError::invalid(format!("Invalid duration {text:?}"))
            .with_hint("Use seconds such as 3, 3s or 0.5s, or a clock time such as 1:30.")),
        None => parse_seconds(text),
    }
}

/// Converts seconds to a whole number of frames at `rate`, rounding to the
/// nearest frame.
pub fn seconds_to_frames(seconds: f64, rate: u32) -> u64 {
    (seconds * f64::from(rate)).round() as u64
}

/// Converts frames at `rate` to seconds.
pub fn frames_to_seconds(frames: u64, rate: u32) -> f64 {
    frames as f64 / f64::from(rate)
}

/// The output frame at the time of a source frame.
pub(crate) fn to_output_frame(frame: u64, rate: u32) -> u64 {
    let scaled = u128::from(frame) * u128::from(OUTPUT_SAMPLE_RATE);
    ((scaled + u128::from(rate / 2)) / u128::from(rate)) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_decimal_and_clock_forms() {
        assert_eq!(parse_seconds("10").unwrap(), 10.0);
        assert_eq!(parse_seconds("2.25").unwrap(), 2.25);
        assert_eq!(parse_seconds("0:12.5").unwrap(), 12.5);
        assert_eq!(parse_seconds("1:02.25").unwrap(), 62.25);
        assert_eq!(parse_seconds("1:02:03.25").unwrap(), 3723.25);
        assert_eq!(parse_seconds("20:00").unwrap(), 1200.0);
    }

    #[test]
    fn rejects_malformed_values() {
        for value in [
            "",
            "-1",
            "+1",
            "1:60",
            "1:2:60",
            "a",
            "1::1",
            "2e10",
            "1.",
            ".5",
            "1.2.3",
            "1:2:3:4",
            "1.5:20",
            "NaN",
            "inf",
            " 1",
            "1 ",
            "1_000",
            "9999999999999",
        ] {
            assert!(
                parse_seconds(value).is_err(),
                "{value:?} should be rejected"
            );
        }
    }

    #[test]
    fn duration_suffix() {
        assert_eq!(parse_duration("3s").unwrap(), 3.0);
        assert_eq!(parse_duration("0.5s").unwrap(), 0.5);
        assert_eq!(parse_duration("1:30").unwrap(), 90.0);
        assert!(parse_duration("s").is_err());
        assert!(parse_duration("1:30s").is_err());
        assert!(parse_duration("3ss").is_err());
    }

    #[test]
    fn frame_conversion_rounds() {
        assert_eq!(seconds_to_frames(10.0, 48_000), 480_000);
        assert_eq!(seconds_to_frames(0.01, 48_000), 480);
        assert_eq!(seconds_to_frames(1200.0, 48_000), 57_600_000);
        assert_eq!(frames_to_seconds(24_000, 48_000), 0.5);
    }
}
