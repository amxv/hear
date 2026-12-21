//! The shapes of events and results that live commands share, checked against
//! the published schema.

mod support;

use std::path::PathBuf;

use hear::events::{Assertion, Detection, Event, Level, Loss, Moment, Ready, Verdict};
use hear::output::json_line;
use hear_core::{CaptureTarget, ChannelLevel, SampleFormat, StreamFormat, TargetKind, TargetScope};
use serde::Serialize;
use serde_json::Value;

fn valid(shape: &str, body: &impl Serialize) -> Value {
    support::parse(
        shape,
        std::str::from_utf8(&json_line(body).unwrap()).unwrap(),
    )
}

#[test]
fn live_events_and_results_match_the_schema() {
    let target = CaptureTarget {
        kind: TargetKind::Application,
        scope: TargetScope::ProcessTree,
        name: "Game".to_owned(),
        id: None,
        pid: Some(42),
        backend: "test".to_owned(),
    };
    let source = StreamFormat {
        sample_rate: 44_100,
        channels: 2,
        sample_format: SampleFormat::F32,
    };
    let channels = [
        ChannelLevel {
            peak_dbfs: Some(-3.0),
            rms_dbfs: Some(-12.5),
        },
        ChannelLevel {
            peak_dbfs: None,
            rms_dbfs: None,
        },
    ];
    let ready = valid(
        "event",
        &Event::Ready(Ready {
            target: &target,
            source,
            output: None,
            requested_seconds: None,
            timeout_seconds: Some(60.0),
            buffer_seconds: None,
        }),
    );
    assert_eq!(ready["event"], "ready");
    assert!(ready.get("output").is_none());
    let moment = Moment { at_seconds: 1.5 };
    assert_eq!(valid("event", &Event::Sound(moment))["event"], "sound");
    assert_eq!(valid("event", &Event::Quiet(moment))["event"], "quiet");
    let level = Event::Level(Level {
        at_seconds: 1.0,
        seconds: 0.25,
        channels: &channels,
        audible: true,
        clipping: false,
    });
    assert_eq!(
        valid("event", &level)["channels"][1]["peakDbfs"],
        Value::Null
    );
    for frames in [Some(480), None] {
        let loss = Loss {
            at_seconds: 2.0,
            frames,
        };
        assert_eq!(valid("event", &Event::Loss(loss))["event"], "loss");
    }
    valid(
        "detection",
        &Detection {
            target: &target,
            source,
            at_seconds: 2.0,
            seconds: 2.1,
            channels: &channels,
        },
    );
    let path = PathBuf::from("/tmp/a.wav");
    for (assertion, target, path) in [
        (Assertion::Audible, Some(&target), None),
        (Assertion::NoClipping, None, Some(&path)),
    ] {
        valid(
            "verdict",
            &Verdict {
                assertion,
                passed: false,
                at_seconds: None,
                seconds: 5.0,
                channels: &channels,
                target,
                path,
            },
        );
    }
}
