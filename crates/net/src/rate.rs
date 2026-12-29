//! Decides how much video a connection can carry. Ordinary congestion control waits until packets are lost, which means
//! that every buffer on the way is full, and the picture late. This one watches how long packets take, and slows down
//! as soon as they start to wait. The encoder follows the bitrate that it finds.

use std::any::Any;
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use iroh::endpoint::Connection;
use noq_proto::RttEstimator;
use noq_proto::congestion::{Controller, ControllerFactory, ControllerMetrics};

const START: f64 = 10e6;
const LEAST: f64 = 500e3;
const MOST: f64 = 50e6;
/// Waiting this long means that more is sent than the network carries.
const LONGEST_QUEUE: Duration = Duration::from_millis(15);
/// Radio networks lose a few packets without being full.
const WORST_LOSS: f64 = 0.1;
/// How long the shortest way is remembered, in case the network changes.
const MEMORY: Duration = Duration::from_secs(10);
/// Pictures leave faster than on average, so they don't trickle in.
const HURRY: f64 = 2.5;

pub(crate) struct RateFactory;

impl ControllerFactory for RateFactory {
    fn build(self: Arc<Self>, now: Instant, _: u16) -> Box<dyn Controller> {
        Box::new(Rate::new(now))
    }
}

#[derive(Debug, Clone)]
struct Round {
    start: Instant,
    /// The shortest and only the shortest matters: one picture always waits behind itself.
    shortest: Duration,
    delivered: u64,
    lost: u64,
}

impl Round {
    fn new(start: Instant) -> Self {
        Self {
            start,
            shortest: Duration::MAX,
            delivered: 0,
            lost: 0,
        }
    }
}

#[derive(Debug, Clone)]
struct Rate {
    /// Bits per second.
    target: f64,
    rtt: Duration,
    /// The shortest times lately, with when they were measured. Each is shorter than those after it.
    shortest: VecDeque<(Instant, Duration)>,
    round: Round,
    /// Until something was in the way, it grows quickly.
    is_starting: bool,
    /// Changes need a while to show.
    calm_until: Instant,
    loss: f64,
}

impl Rate {
    fn new(now: Instant) -> Self {
        Self {
            target: START,
            rtt: Duration::from_millis(50),
            shortest: VecDeque::new(),
            round: Round::new(now),
            is_starting: true,
            calm_until: now,
            loss: 0.,
        }
    }

    fn remember(&mut self, now: Instant, time: Duration) {
        while self.shortest.back().is_some_and(|(_, longer)| *longer >= time) {
            self.shortest.pop_back();
        }
        self.shortest.push_back((now, time));
        while self
            .shortest
            .front()
            .is_some_and(|(at, _)| now.duration_since(*at) > MEMORY)
        {
            self.shortest.pop_front();
        }
    }

    fn finish_round(&mut self, now: Instant) {
        let round = std::mem::replace(&mut self.round, Round::new(now));
        if round.shortest == Duration::MAX && round.lost == 0 {
            return;
        }
        let total = round.delivered + round.lost;
        let loss = round.lost as f64 / total.max(1) as f64;
        self.loss = self.loss * 0.8 + loss * 0.2;
        if now < self.calm_until {
            return;
        }
        let seconds = now.duration_since(round.start).as_secs_f64().max(0.001);
        let delivered = round.delivered as f64 * 8. / seconds;
        let base = self.shortest.front().map_or(Duration::ZERO, |(_, time)| *time);
        let queue = round.shortest.saturating_sub(base);
        // A few small packets say little about the network.
        let is_queueing = round.shortest != Duration::MAX && queue > LONGEST_QUEUE.max(base / 4);
        let is_losing = loss > WORST_LOSS && total > 20_000;
        if is_queueing || is_losing {
            // What got through is what the network carries. A little less lets the queue drain.
            let carried = (delivered * 0.85).max(self.target * 0.5);
            self.target = carried.min(self.target * 0.95);
            self.is_starting = false;
            self.calm_until = now + self.rtt + round_length(self.rtt);
        } else if delivered > self.target * 0.5 {
            // Only what is used was tested.
            self.target *= if self.is_starting { 1.2 } else { 1.03 };
        }
        self.target = self.target.clamp(LEAST, MOST);
    }
}

fn round_length(rtt: Duration) -> Duration {
    rtt.max(Duration::from_millis(60))
}

impl Controller for Rate {
    fn on_ack(&mut self, now: Instant, sent: Instant, bytes: u64, _: u64, _: bool, rtt: &RttEstimator) {
        let time = now.saturating_duration_since(sent);
        self.rtt = rtt.get();
        self.round.shortest = self.round.shortest.min(time);
        self.round.delivered += bytes;
        self.remember(now, time);
    }

    fn on_end_acks(&mut self, now: Instant, _: u64, _: bool, _: Option<u64>) {
        if now.saturating_duration_since(self.round.start) >= round_length(self.rtt) {
            self.finish_round(now);
        }
    }

    fn on_congestion_event(&mut self, now: Instant, _: Instant, is_persistent: bool, _: bool, lost: u64, _: u64) {
        self.round.lost += lost;
        if is_persistent {
            self.target = (self.target * 0.5).max(LEAST);
            self.is_starting = false;
            self.calm_until = now + round_length(self.rtt);
        }
    }

    fn on_mtu_update(&mut self, _: u16) {}

    fn window(&self) -> u64 {
        let seconds = self.rtt.as_secs_f64() + 0.05;
        (self.target / 8. * seconds * 2.) as u64 + 32_000
    }

    fn metrics(&self) -> ControllerMetrics {
        let mut metrics = ControllerMetrics::default();
        metrics.congestion_window = self.window();
        metrics.pacing_rate = Some((self.target / 8. * HURRY) as u64);
        metrics.bandwidth_estimate = Some(self.target as u64);
        metrics
    }

    fn clone_box(&self) -> Box<dyn Controller> {
        Box::new(self.clone())
    }

    fn initial_window(&self) -> u64 {
        Self::new(Instant::now()).window()
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}

/// How the way to the other computer looks right now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Link {
    /// What the network carries, with everything around the video.
    pub bits_per_second: u32,
    /// The share of packets that get lost, from 0 to 1.
    pub loss: f64,
    pub round_trip: Duration,
    /// Through the relay, because no direct way was found.
    pub is_relayed: bool,
}

/// `None` while there is no way at all.
pub fn link(connection: &Connection) -> Option<Link> {
    let paths = connection.paths();
    let path = paths.iter().find(|path| path.is_selected()).or(paths.iter().next())?;
    let state = connection.congestion_state(path.id())?;
    let rate = state.into_any().downcast::<Rate>().ok()?;
    Some(Link {
        bits_per_second: rate.target as u32,
        loss: rate.loss,
        round_trip: rate.rtt,
        is_relayed: path.is_relay(),
    })
}
