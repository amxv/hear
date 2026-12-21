//! Listing and choosing what to capture, against the replay targets.

mod support;

use serde_json::json;
use support::Sandbox;

#[test]
fn devices_and_apps_are_listed_without_capturing() {
    let sandbox = Sandbox::new();
    let devices = sandbox.run("", &["devices", "--json"]).result("devices");
    assert_eq!(
        devices["devices"],
        json!([
            {"id": "replay", "name": "Replay source", "default": true, "backend": "replay"},
            {"id": "replay-2", "name": "Second replay source", "default": false, "backend": "replay"},
        ])
    );
    let apps = sandbox.run("", &["apps", "--json"]).result("apps");
    assert_eq!(
        apps["apps"][0],
        json!({"name": "Player", "pid": 4001, "id": "test.player", "playing": true, "backend": "replay"})
    );
    let text = sandbox.run("", &["devices"]);
    assert_eq!(
        text.stdout(),
        "ID        NAME\nreplay    Replay source (default)\nreplay-2  Second replay source\n"
    );
    let text = sandbox.run("", &["apps"]);
    assert!(
        text.stdout()
            .starts_with("PID   NAME\n4001  Player (playing)\n4002  Quiet\n")
    );
    for command in ["devices", "apps"] {
        sandbox
            .run("open_error=unsupported", &[command, "--json"])
            .error("unsupported", 1);
    }
    assert!(sandbox.files().is_empty());
}

#[test]
fn a_selected_target_is_the_one_recorded() {
    let sandbox = Sandbox::new();
    let app = json!({
        "kind": "application", "scope": "processTree", "name": "Player",
        "id": null, "pid": 4001, "backend": "replay",
    });
    let device = json!({
        "kind": "device", "scope": "deviceMix", "name": "Second replay source",
        "id": "replay-2", "pid": null, "backend": "replay",
    });
    for (args, target) in [
        (["1", "--app", "player", "--events"], &app),
        (["1", "--app", "test.player", "--events"], &app),
        (["1", "--pid", "4001", "--events"], &app),
        (["1", "--device", "replay-2", "--events"], &device),
    ] {
        let events = sandbox.run("", &args).events();
        assert_eq!(events.len(), 2);
        assert_eq!(&events[0]["target"], target, "{args:?}");
        assert_eq!(&events[1]["target"], target, "{args:?}");
    }
}

#[test]
fn missing_ambiguous_and_lost_targets_fail_clearly() {
    let sandbox = Sandbox::new();
    for args in [
        ["1", "--app", "Play", "--json"],
        ["1", "--pid", "7", "--json"],
        ["1", "--device", "Replay source", "--json"],
    ] {
        let error = sandbox.run("", &args).error("target_not_found", 1);
        assert!(error["hint"].as_str().unwrap().contains("hear "), "{error}");
    }
    let error = sandbox
        .run("", &["1", "--app", "twin", "--json"])
        .error("ambiguous_target", 1);
    assert!(error["message"].as_str().unwrap().contains("4003, 4004"));
    let pids: Vec<_> = error["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|app| app["pid"].clone())
        .collect();
    assert_eq!(pids, [4003, 4004]);

    // The application exits half way.
    let source = "fail_at=0.5,fail_code=target_lost";
    let error = sandbox
        .run(source, &["1", "--app", "Player", "--json"])
        .error("target_lost", 1);
    assert_eq!(error["target"]["pid"], 4001);
    assert!(sandbox.files().is_empty());
}

/// A sound that starts long after the source was armed lands where it belongs.
#[test]
fn silence_before_a_late_sound_is_kept() {
    let sandbox = Sandbox::new();
    let report = sandbox
        .run(
            "wave=ramp,sound_from=7,sound_until=7.5",
            &["8", "--app", "Quiet", "--json"],
        )
        .report();
    let samples = support::samples(&report["clips"][0]);
    let first = samples.iter().position(|&sample| sample != 0).unwrap();
    let last = samples.iter().rposition(|&sample| sample != 0).unwrap();
    assert!((336_000..336_010).contains(&first), "{first}");
    assert!((359_990..360_000).contains(&last), "{last}");
    assert_eq!(samples.len(), 384_000);
}
