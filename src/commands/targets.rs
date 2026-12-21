//! `hear devices` and `hear apps`. Neither starts a capture.

use hear_core::{Application, Device, Result, catalog};
use serde::Serialize;

use crate::Outcome;
use crate::output::Output;
use crate::text;

#[derive(Serialize)]
struct Devices {
    devices: Vec<Device>,
}

#[derive(Serialize)]
struct Applications {
    apps: Vec<Application>,
}

pub fn devices(output: Output) -> Result<Outcome> {
    let found = Devices {
        devices: catalog::devices()?,
    };
    output.result(&found, |found| text::devices(&found.devices))?;
    Ok(Outcome::Success)
}

pub fn applications(output: Output) -> Result<Outcome> {
    let found = Applications {
        apps: catalog::applications()?,
    };
    output.result(&found, |found| text::applications(&found.apps))?;
    Ok(Outcome::Success)
}
