//! Macs stay silent for now.

use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::sleep;
use std::time::Duration;

use anyhow::Result;

use crate::{Fill, Sample, Take};

pub fn record(_: &AtomicBool, _: &Take) -> Result<()> {
    anyhow::bail!("Macs can't do that yet")
}

pub fn play(is_over: &AtomicBool, _: &Fill) -> Result<()> {
    while !is_over.load(Ordering::Relaxed) {
        sleep(Duration::from_millis(100));
    }
    Ok(())
}
