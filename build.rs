//! Embeds an Info.plist in the macOS binary.
//!
//! Apple requires a usage text from a program that records system audio. macOS
//! 27.2 does not show it: a program outside an application bundle gets a prompt
//! without a reason. It asks in hear's own name only when hear answers for itself,
//! for example under launchd. From a terminal the terminal is responsible, and
//! one without such a text of its own is refused without a prompt.

use std::path::Path;
use std::{env, fs};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS")? != "macos" {
        return Ok(());
    }
    let version = env::var("CARGO_PKG_VERSION")?;
    let path = Path::new(&env::var("OUT_DIR")?).join("Info.plist");
    fs::write(
        &path,
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleIdentifier</key>
	<string>io.github.amxv.hear</string>
	<key>CFBundleName</key>
	<string>hear</string>
	<key>CFBundleShortVersionString</key>
	<string>{version}</string>
	<key>NSAudioCaptureUsageDescription</key>
	<string>hear records the audio your computer plays, only while you run it.</string>
</dict>
</plist>
"#
        ),
    )?;
    println!(
        "cargo:rustc-link-arg-bins=-Wl,-sectcreate,__TEXT,__info_plist,{}",
        path.display()
    );
    Ok(())
}
