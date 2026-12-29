use std::any::Any;
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Result, bail};
use noq_proto::congestion::{Bbr3Config, Controller, ControllerFactory, CubicConfig};

pub fn named(name: &str) -> Result<Arc<dyn ControllerFactory + Send + Sync>> {
    Ok(match name {
        "cubic" => Arc::new(CubicConfig::default()),
        "bbr" => Arc::new(Bbr3Config::default()),
        "fixed" => Arc::new(FixedConfig),
        _ => bail!("unknown congestion controller {name}"),
    })
}

/// Never slows down. Shows what the network allows at best. Not for real networks: there the encoder has to adapt.
#[derive(Debug, Clone)]
struct Fixed;
struct FixedConfig;

const WINDOW: u64 = 4_000_000;

impl ControllerFactory for FixedConfig {
    fn build(self: Arc<Self>, _: Instant, _: u16) -> Box<dyn Controller> {
        Box::new(Fixed)
    }
}

impl Controller for Fixed {
    fn on_congestion_event(&mut self, _: Instant, _: Instant, _: bool, _: bool, _: u64, _: u64) {}
    fn on_mtu_update(&mut self, _: u16) {}
    fn window(&self) -> u64 {
        WINDOW
    }
    fn clone_box(&self) -> Box<dyn Controller> {
        Box::new(self.clone())
    }
    fn initial_window(&self) -> u64 {
        WINDOW
    }
    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}
