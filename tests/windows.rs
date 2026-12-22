//! What only Windows does: console interrupts, named pipes and its kinds of
//! paths.
#![cfg(windows)]

mod support;

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;
use support::{Sandbox, clip_path, parse, samples};

const CREATE_NEW_CONSOLE: u32 = 0x10;
const CTRL_C: &str = "0";
const CTRL_BREAK: &str = "1";

/// Says when it is ready, then reads a process ID and sends event KIND to the
/// console of that process.
const SEND: &str = r#"
Add-Type -Namespace Win -Name Console -MemberDefinition @'
[DllImport("kernel32.dll", SetLastError = true)] public static extern bool FreeConsole();
[DllImport("kernel32.dll", SetLastError = true)] public static extern bool AttachConsole(uint pid);
[DllImport("kernel32.dll", SetLastError = true)] public static extern bool SetConsoleCtrlHandler(IntPtr handler, bool add);
[DllImport("kernel32.dll", SetLastError = true)] public static extern bool GenerateConsoleCtrlEvent(uint kind, uint group);
'@
[Console]::Out.WriteLine('ready')
$target = [uint32][Console]::In.ReadLine()
[void][Win.Console]::FreeConsole()
if (-not [Win.Console]::AttachConsole($target)) { exit 7 }
[void][Win.Console]::SetConsoleCtrlHandler([IntPtr]::Zero, $true)
[void][Win.Console]::GenerateConsoleCtrlEvent(KIND, 0)
"#;

/// Starts hear in a console of its own, so that events reach no other test.
fn start(sandbox: &Sandbox, source: &str, args: &[&str]) -> Child {
    sandbox
        .hear(source, args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NEW_CONSOLE)
        .spawn()
        .unwrap()
}

/// Starts a program that can send a console event. That takes seconds on a busy
/// machine, and some commands end by themselves after five, so do it first.
fn sender(kind: &str) -> Child {
    let mut sender = Command::new("powershell")
        .args(["-NoProfile", "-Command", &SEND.replace("KIND", kind)])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut ready = String::new();
    let mut lines = BufReader::new(sender.stdout.as_mut().unwrap());
    lines.read_line(&mut ready).unwrap();
    assert_eq!(ready.trim(), "ready");
    sender
}

fn send(mut sender: Child, child: &Child) {
    let mut input = sender.stdin.take().unwrap();
    writeln!(input, "{}", child.id()).unwrap();
    drop(input);
    // Ctrl-Break may end the sender too, so its status says nothing.
    let status = sender.wait().unwrap();
    assert_ne!(status.code(), Some(7), "no console to attach to");
}

/// The exit status and standard error of a child that must end soon.
fn end(mut child: Child) -> (Option<i32>, String) {
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if started.elapsed() > Duration::from_secs(2) {
            child.kill().unwrap();
            panic!("still running");
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let mut stderr = String::new();
    let mut pipe = child.stderr.take().unwrap();
    pipe.read_to_string(&mut stderr).unwrap();
    (status.code(), stderr)
}

#[test]
fn console_interrupts_save_nothing() {
    let sandbox = Sandbox::new();
    for (args, kind) in [
        (&["record", "60", "stopped é.wav", "--events"][..], CTRL_C),
        (&["record", "60", "stopped é.wav", "--events"], CTRL_BREAK),
        (&["wait", "--threshold-db", "0", "--events"], CTRL_C),
        (&["monitor", "--json"], CTRL_C),
        (&["watch", "--events"], CTRL_C),
    ] {
        let sender = sender(kind);
        let mut child = start(&sandbox, "wave=ramp,pace=realtime", args);
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let ready = parse("event", &lines.next().unwrap().unwrap());
        assert_eq!(ready["event"], "ready");
        send(sender, &child);
        let last = parse("event", &lines.last().unwrap().unwrap());
        assert_eq!(last["code"], "interrupted", "{args:?} {last}");
        assert_eq!(end(child), (Some(130), String::new()), "{args:?}");
    }
    let files = sandbox.files();
    assert!(files.is_empty() || files == ["hear"], "{files:?}");
}

/// The pipe is full, so a write is blocked when the interrupt comes.
#[test]
fn interrupts_end_commands_that_nobody_reads() {
    let sandbox = Sandbox::new();
    for (args, source) in [
        (&["stream"][..], "wave=ramp,pace=realtime"),
        (&["monitor", "--json"], "wave=ramp"),
    ] {
        let sender = sender(CTRL_C);
        let mut child = start(&sandbox, source, args);
        let unread = child.stdout.take().unwrap();
        std::thread::sleep(Duration::from_millis(1000));
        send(sender, &child);
        let (status, stderr) = end(child);
        assert_eq!(status, Some(130), "{args:?} {stderr}");
        assert!(stderr.starts_with("hear: Interrupted"), "{stderr}");
        drop(unread);
    }
}

/// Opens the pipe of a watch the way any program could.
fn connect(sandbox: &Sandbox) -> File {
    let name = std::fs::read_to_string(sandbox.path("hear").join("watch.pipe")).unwrap();
    let path = format!(r"\\.\pipe\{name}");
    let started = Instant::now();
    loop {
        match File::options().read(true).write(true).open(&path) {
            Ok(pipe) => return pipe,
            Err(error) => assert!(started.elapsed() < Duration::from_secs(2), "{error}"),
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn clients_that_misbehave_hold_up_nobody() {
    let sandbox = Sandbox::new();
    let source = "wave=ramp,channels=2,pace=realtime";
    let mut watch = start(&sandbox, source, &["watch", "--events", "--buffer", "3"]);
    let mut lines = BufReader::new(watch.stdout.take().unwrap()).lines();
    parse("event", &lines.next().unwrap().unwrap());
    std::thread::sleep(Duration::from_millis(3200));
    let request = "{\"protocol\":1,\"request\":\"last\",\"frames\":144000}\n";
    // Some that leave in the middle of their samples.
    for _ in 0..3 {
        let mut client = connect(&sandbox);
        client.write_all(request.as_bytes()).unwrap();
        client.read_exact(&mut [0; 10_000]).unwrap();
    }
    // One that never says anything, and one that never reads its samples.
    let _silent = connect(&sandbox);
    let mut stalled = connect(&sandbox);
    stalled.write_all(request.as_bytes()).unwrap();
    stalled.read_exact(&mut [0; 1]).unwrap();
    let started = Instant::now();
    let status = sandbox.run("", &["status", "--json"]).result("watchStatus");
    assert_eq!(status["watching"], true);
    assert!(started.elapsed() < Duration::from_secs(1));
    // It waits until the stalled client is given up.
    let report = sandbox
        .run("", &["last", "3", "--stereo", "--json"])
        .report();
    assert_eq!(samples(&report["clips"][0]).len(), 288_000);
    assert!(started.elapsed() < Duration::from_secs(8));
    // Without its address nobody could stop it, so it ends.
    std::fs::remove_file(sandbox.path("hear").join("watch.pipe")).unwrap();
    let last = parse("event", &lines.last().unwrap().unwrap());
    assert_eq!(last["code"], "io_error", "{last}");
    assert_eq!(end(watch).0, Some(1));
}

#[test]
fn unusual_paths_are_saved_and_read_back() {
    let sandbox = Sandbox::new();
    // Longer than the 260 characters old programs allow.
    let deep = sandbox.path(&["資料 é 🎧"; 24].join("\\"));
    std::fs::create_dir_all(&deep).unwrap();
    let deep = deep.to_str().unwrap();
    std::fs::create_dir(sandbox.path("with space")).unwrap();
    assert!(deep.encode_utf16().count() > 200);
    for name in [
        r"音 🎵.wav".to_owned(),
        r".\with space/forward.wav".to_owned(),
        format!(r"{deep}\{}.wav", "長".repeat(80)),
    ] {
        let report = sandbox
            .run("wave=ramp", &["record", "0.5", &name, "--json"])
            .report();
        let clip = &report["clips"][0];
        assert_eq!(samples(clip).len(), 24_000);
        let path = clip_path(clip);
        assert_eq!(path.file_name(), std::path::Path::new(&name).file_name());
        assert!(!path.to_str().unwrap().starts_with(r"\\?\"), "{path:?}");
        sandbox
            .run("", &["record", "0.5", &name, "--json"])
            .error("output_exists", 1);
        let info = sandbox.run("", &["info", &name, "--json"]).result("media");
        assert_eq!(info["seconds"], 0.5);
    }
}

/// File names ignore case here, so these two outputs are one file.
#[test]
fn outputs_that_differ_in_case_are_one_file() {
    let sandbox = Sandbox::new();
    sandbox
        .run("", &["record", "1", "in.wav", "--json"])
        .report();
    let error: Value = sandbox
        .run(
            "",
            &[
                "cut", "in.wav", "0", "0.2", "É.wav", "0.3", "0.5", "é.WAV", "--json",
            ],
        )
        .error("invalid_input", 2);
    assert!(error["message"].as_str().unwrap().contains("two ranges"));
    assert_eq!(sandbox.files(), ["in.wav"]);
}
