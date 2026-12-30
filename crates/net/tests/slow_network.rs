//! Sends made-up video through a simulated network, and checks that it adapts and arrives in time.

use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use zestrel_net::{Assembler, FrameHeader, Link, Network, SecretKey, link, send_frame};
use zestrel_protocol::{RelayPass, Route};

const FPS: u16 = 60;

#[derive(Clone, Copy)]
struct Way {
    bits_per_second: f64,
    /// In one direction.
    delay: Duration,
    /// From 0 to 1.
    loss: f64,
    /// How often nothing gets through for a moment, and for how long. Radio networks do that all the time.
    hiccups: Option<(Duration, Duration)>,
    /// How much of what it may use the video needs. Little while somebody types.
    used: f64,
}

/// Packets wait this long at most before the network throws them away.
const BUFFER: Duration = Duration::from_millis(200);

/// Stands between two computers. One only speaks IPv6 and the other IPv4, so they can't go around it.
fn network(host: SocketAddr, way: Way) -> (SocketAddr, Arc<AtomicU64>) {
    let front = Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap());
    let back = Arc::new(UdpSocket::bind("[::1]:0").unwrap());
    let address = front.local_addr().unwrap();
    let passed = Arc::new(AtomicU64::new(0));
    let viewer = Arc::new(Mutex::new(None));
    for to_host in [true, false] {
        let (from, to) = if to_host { (&front, &back) } else { (&back, &front) };
        let (from, to, viewer, passed) = (from.clone(), to.clone(), viewer.clone(), passed.clone());
        let (sender, packets) = mpsc::channel::<(Instant, Vec<u8>, SocketAddr)>();
        std::thread::spawn(move || {
            for (due, packet, target) in packets {
                std::thread::sleep(due.saturating_duration_since(Instant::now()));
                let _ = to.send_to(&packet, target);
            }
        });
        std::thread::spawn(move || {
            let mut buffer = vec![0; 65536];
            let start = Instant::now();
            let mut free_at = start;
            let mut seed = 0xA5A5_1234_u32;
            loop {
                // Windows reports earlier unreachable sends here. They don't matter.
                let Ok((length, address)) = from.recv_from(&mut buffer) else {
                    continue;
                };
                if to_host {
                    *viewer.lock().unwrap() = Some(address);
                }
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                let now = Instant::now();
                free_at = free_at.max(now);
                if f64::from(seed) / f64::from(u32::MAX) < way.loss || free_at - now > BUFFER {
                    continue;
                }
                free_at += Duration::from_secs_f64(length as f64 * 8. / way.bits_per_second);
                if let Some((every, pause)) = way.hiccups {
                    let since = Duration::from_nanos(((free_at - start).as_nanos() % every.as_nanos()) as u64);
                    free_at += pause.saturating_sub(since);
                }
                let target = if to_host { Some(host) } else { *viewer.lock().unwrap() };
                if let Some(target) = target {
                    passed.fetch_add(1, Ordering::Relaxed);
                    let _ = sender.send((free_at + way.delay, buffer[..length].to_vec(), target));
                }
            }
        });
    }
    (address, passed)
}

struct Outcome {
    link: Link,
    /// Of the second half, sorted.
    times: Vec<Duration>,
    sent: usize,
    repaired: u32,
}

/// Video that always uses everything it may, like a game.
async fn play(way: Way) -> Outcome {
    let host_key = SecretKey::generate();
    let host = Network::open_at(host_key.clone(), "[::1]:0".parse().unwrap())
        .await
        .unwrap();
    let viewer = Network::open_at(SecretKey::generate(), "127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    let place: SocketAddr = host.addresses().borrow()[0].parse().unwrap();
    let (proxy, passed) = network(place, way);
    let route = Route {
        key: host_key.public().to_string(),
        addresses: vec![proxy.to_string()],
        relay: RelayPass {
            url: String::new(),
            token: String::new(),
        },
    };
    let accept = async { host.incoming().await.unwrap().await.unwrap() };
    let (to_viewer, to_host) = tokio::join!(accept, viewer.connect(&route));
    let to_host = to_host.unwrap();

    let start = Instant::now();
    let length = Duration::from_secs(12);
    let receiving = tokio::spawn(async move {
        let mut assembler = Assembler::default();
        let mut arrived = Vec::new();
        while let Ok(packet) = to_host.read_datagram().await {
            if let Some(frame) = assembler.add(packet) {
                arrived.push((frame.header.id, start.elapsed()));
            }
        }
        (arrived, assembler.repaired())
    });
    let sending = std::thread::spawn(move || {
        let mut sent = Vec::new();
        for id in 0..(length.as_secs() as u32 * u32::from(FPS)) {
            let due = Duration::from_secs_f64(f64::from(id) / f64::from(FPS));
            std::thread::sleep(due.saturating_sub(start.elapsed()));
            let link = link(&to_viewer).unwrap();
            let extra = (link.loss * 2. + 0.05).min(0.4);
            let bytes = f64::from(link.bits_per_second) * 0.9 / (1. + extra) / 8. / f64::from(FPS) * way.used;
            let header = FrameHeader {
                id,
                width: 1920,
                height: 1080,
                fps: FPS,
            };
            sent.push(start.elapsed());
            send_frame(&to_viewer, header, &vec![7; bytes as usize], extra).unwrap();
        }
        let link = link(&to_viewer).unwrap();
        std::thread::sleep(Duration::from_millis(400));
        to_viewer.close(0u32.into(), b"");
        (sent, link)
    });
    let (sent, link) = tokio::task::spawn_blocking(move || sending.join().unwrap())
        .await
        .unwrap();
    let (arrived, repaired) = receiving.await.unwrap();
    assert!(
        passed.load(Ordering::Relaxed) > 1000,
        "the video went around the simulated network"
    );
    let half = length / 2;
    let late = |id: &u32| sent[*id as usize] >= half;
    let mut times: Vec<_> = arrived
        .iter()
        .filter(|(id, _)| late(id))
        .map(|(id, at)| *at - sent[*id as usize])
        .collect();
    times.sort();
    let outcome = Outcome {
        link,
        sent: sent.iter().filter(|at| **at >= half).count(),
        times,
        repaired,
    };
    let at = |percent: usize| outcome.times[(outcome.times.len() - 1) * percent / 100];
    eprintln!(
        "{:.0} Mbit/s, {:.0}% loss, hiccups {:?}, {:.0}% used: found {:.1} Mbit/s, {} of {} pictures, p50 {:?}, p95 {:?}, {} repaired",
        way.bits_per_second / 1e6,
        way.loss * 100.,
        way.hiccups,
        way.used * 100.,
        f64::from(link.bits_per_second) / 1e6,
        outcome.times.len(),
        outcome.sent,
        at(50),
        at(95),
        outcome.repaired
    );
    outcome
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn video_adapts_to_the_network() {
    let way = |megabits: f64, loss| Way {
        bits_per_second: megabits * 1e6,
        delay: Duration::from_millis(10),
        loss,
        hiccups: None,
        used: 1.,
    };
    let (narrow, lossy, wide) = tokio::join!(play(way(6., 0.)), play(way(100., 0.03)), play(way(100., 0.)));

    let at = |outcome: &Outcome, percent: usize| outcome.times[(outcome.times.len() - 1) * percent / 100];
    let share = |outcome: &Outcome| outcome.times.len() as f64 / outcome.sent as f64;
    // Starts with more than fits, and has to find out.
    assert!(
        (2_500_000..7_000_000).contains(&narrow.link.bits_per_second),
        "{:?}",
        narrow.link
    );
    assert!(share(&narrow) > 0.95 && at(&narrow, 95) < Duration::from_millis(90));
    assert!(share(&lossy) > 0.97 && at(&lossy, 95) < Duration::from_millis(60));
    assert!(
        lossy.repaired > 50 && lossy.link.bits_per_second > 15_000_000,
        "{:?}",
        lossy.link
    );
    assert!(share(&wide) > 0.99 && at(&wide, 95) < Duration::from_millis(50));
    assert!(wide.link.bits_per_second > 25_000_000, "{:?}", wide.link);
}

/// Most of the time, a delay has nothing to do with the video. The picture must not get worse each time.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hiccups_of_wifi_dont_spoil_the_picture() {
    let way = |every, pause, used| Way {
        bits_per_second: 40e6,
        delay: Duration::from_millis(25),
        loss: 0.005,
        hiccups: Some((Duration::from_millis(every), Duration::from_millis(pause))),
        used,
    };
    let (typing, moving, bad) = tokio::join!(
        play(way(900, 150, 0.05)),
        play(way(700, 60, 1.)),
        play(way(2500, 180, 0.3))
    );
    for outcome in [&typing, &moving, &bad] {
        assert!(outcome.link.bits_per_second > 8_000_000, "{:?}", outcome.link);
        assert!(outcome.times.len() as f64 > outcome.sent as f64 * 0.9);
    }
    // More speed is not worth a queue.
    assert!(moving.times[moving.times.len() / 2] < Duration::from_millis(60));
}
