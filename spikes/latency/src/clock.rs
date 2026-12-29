use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

pub fn ticks_to_us(ticks: i64) -> i64 {
    static FREQUENCY: OnceLock<i64> = OnceLock::new();
    let frequency = *FREQUENCY.get_or_init(|| {
        let mut value = 0;
        unsafe { QueryPerformanceFrequency(&mut value) }.unwrap();
        value
    });
    (ticks as i128 * 1_000_000 / frequency as i128) as i64
}

/// Same clock as DXGI's present times.
pub fn now_us() -> i64 {
    let mut ticks = 0;
    unsafe { QueryPerformanceCounter(&mut ticks) }.unwrap();
    ticks_to_us(ticks)
}

/// When one frame passed each stage. Host and viewer share a process here, so they share a clock.
#[derive(Default, Clone, Copy)]
pub struct Times {
    pub shown_by_source: i64,
    pub acquired: i64,
    pub encoded: i64,
    pub received: i64,
    pub decoded: i64,
    pub presented: i64,
    pub bytes: usize,
}

#[derive(Default)]
pub struct Log(Mutex<HashMap<u32, Times>>);

impl Log {
    pub fn update(&self, frame: u32, change: impl FnOnce(&mut Times)) {
        change(self.0.lock().unwrap().entry(frame).or_default());
    }

    /// Prints the stages, ignoring the first second while everything warms up.
    pub fn report(&self) {
        let frames = self.0.lock().unwrap();
        let Some(start) = frames.values().map(|t| t.acquired).filter(|t| *t > 0).min() else {
            println!("no frames");
            return;
        };
        let sent: Vec<_> = frames.values().filter(|t| t.acquired > start + 1_000_000).collect();
        let shown: Vec<_> = sent.iter().filter(|t| t.presented > 0).collect();
        let received = sent.iter().filter(|t| t.received > 0).count();
        let last = |stage: fn(&Times) -> i64| sent.iter().map(|t| stage(t)).max().unwrap_or(0);
        println!(
            "frames received {received}; last one received {:.0} ms and shown {:.0} ms after the last was sent",
            (last(|t| t.received) - last(|t| t.encoded)) as f64 / 1000.,
            (last(|t| t.presented) - last(|t| t.encoded)) as f64 / 1000.
        );
        let bytes: usize = sent.iter().map(|t| t.bytes).sum();
        println!(
            "frames sent {}, shown {} ({:.1}%), average {} KB",
            sent.len(),
            shown.len(),
            100. * shown.len() as f64 / sent.len().max(1) as f64,
            bytes / sent.len().max(1) / 1000
        );
        type Stage = (&'static str, fn(&Times) -> i64);
        let stages: [Stage; 6] = [
            ("screen change -> captured", |t| t.acquired - t.shown_by_source),
            ("captured -> encoded", |t| t.encoded - t.acquired),
            ("encoded -> received", |t| t.received - t.encoded),
            ("received -> decode submitted", |t| t.decoded - t.received),
            ("decode submitted -> GPU done", |t| t.presented - t.decoded),
            ("TOTAL", |t| t.presented - t.shown_by_source),
        ];
        println!("{:<32}{:>9}{:>9}{:>9}  ms", "", "p50", "p95", "p99");
        for (name, stage) in stages {
            let mut values: Vec<_> = shown.iter().map(|t| stage(t)).collect();
            values.sort_unstable();
            let at = |p: usize| {
                values
                    .get((values.len() * p / 100).min(values.len().saturating_sub(1)))
                    .copied()
            };
            let ms = |p| at(p).unwrap_or(0) as f64 / 1000.;
            println!("{name:<32}{:>9.2}{:>9.2}{:>9.2}", ms(50), ms(95), ms(99));
        }
        let mut order: Vec<_> = shown.iter().map(|t| t.presented).collect();
        order.sort_unstable();
        let gap = order.windows(2).map(|w| w[1] - w[0]).max().unwrap_or(0);
        println!("longest gap between shown frames {:.1} ms", gap as f64 / 1000.);
    }
}
