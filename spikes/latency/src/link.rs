use std::collections::{BTreeMap, VecDeque};
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use bytes::{BufMut, Bytes, BytesMut};
use iroh::endpoint::Connection;

const HEADER: usize = 12;

/// Splits a frame into datagrams, with extra ones that can stand in for lost ones.
pub fn send_frame(connection: &Connection, id: u32, data: &[u8], parity_percent: usize) -> Result<()> {
    let room = connection.max_datagram_size().unwrap_or(1100).min(1200) - HEADER;
    let shard = room & !1;
    let count = data.len().div_ceil(shard);
    let parity = if parity_percent == 0 {
        0
    } else {
        (count * parity_percent).div_ceil(100).max(2)
    };
    let mut padded = data.to_vec();
    padded.resize(count * shard, 0);
    let recovery = match parity {
        0 => Vec::new(),
        _ => reed_solomon_simd::encode(count, parity, padded.chunks(shard))?,
    };
    let all = padded.chunks(shard).chain(recovery.iter().map(Vec::as_slice));
    for (index, piece) in all.enumerate() {
        let mut packet = BytesMut::with_capacity(HEADER + shard);
        packet.put_u32(id);
        packet.put_u16(index as u16);
        packet.put_u16(count as u16);
        packet.put_u32(data.len() as u32);
        packet.put_slice(piece);
        connection.send_datagram(packet.freeze())?;
    }
    Ok(())
}

struct Partial {
    count: usize,
    length: usize,
    data: BTreeMap<usize, Bytes>,
    recovery: BTreeMap<usize, Bytes>,
}

#[derive(Default)]
pub struct Assembler {
    partial: BTreeMap<u32, Partial>,
    newest_done: Option<u32>,
    pub repaired: u32,
}

impl Assembler {
    /// Returns a frame once enough of it arrived. Frames never go backwards.
    pub fn add(&mut self, packet: Bytes, parity_percent: usize) -> Result<Option<(u32, Vec<u8>)>> {
        if packet.len() <= HEADER {
            return Ok(None);
        }
        let number = |from: usize, to: usize| packet[from..to].iter().fold(0, |n, b| n << 8 | *b as usize);
        let (id, index, count, length) = (number(0, 4) as u32, number(4, 6), number(6, 8), number(8, 12));
        if self.newest_done.is_some_and(|done| id <= done) {
            return Ok(None);
        }
        let partial = self.partial.entry(id).or_insert_with(|| Partial {
            count,
            length,
            data: BTreeMap::new(),
            recovery: BTreeMap::new(),
        });
        let piece = packet.slice(HEADER..);
        match index < count {
            true => partial.data.insert(index, piece),
            false => partial.recovery.insert(index - count, piece),
        };
        if partial.data.len() + partial.recovery.len() < partial.count {
            return Ok(None);
        }
        let mut done = self.partial.remove(&id).expect("just used");
        self.partial.retain(|other, _| *other > id);
        self.newest_done = Some(id);
        if done.data.len() < done.count {
            self.repaired += 1;
            let parity = (done.count * parity_percent).div_ceil(100).max(2);
            let have = done.data.iter().map(|(i, piece)| (*i, piece));
            let extra = done.recovery.iter().map(|(i, piece)| (*i, piece));
            let restored = reed_solomon_simd::decode(done.count, parity, have, extra)?;
            done.data
                .extend(restored.into_iter().map(|(i, piece)| (i, Bytes::from(piece))));
        }
        let mut frame = Vec::with_capacity(done.count * 1200);
        done.data.values().for_each(|piece| frame.extend_from_slice(piece));
        frame.truncate(done.length);
        Ok(Some((id, frame)))
    }
}

#[derive(Default)]
struct Queue {
    packets: Mutex<VecDeque<(Instant, Vec<u8>)>>,
    ready: Condvar,
}

/// A bad network: a UDP relay that delays every packet and loses some of them.
pub struct Proxy {
    pub address: SocketAddr,
    pub passed: Arc<AtomicU64>,
    pub lost: Arc<AtomicU64>,
}

impl Proxy {
    pub fn start(server: SocketAddr, delay: Duration, loss_percent: f64) -> Result<Self> {
        let front = Arc::new(UdpSocket::bind("127.0.0.1:0")?);
        let back = Arc::new(UdpSocket::bind("[::1]:0")?);
        let client = Arc::new(Mutex::new(None));
        let proxy = Self {
            address: front.local_addr()?,
            passed: Arc::default(),
            lost: Arc::default(),
        };
        let threshold = (loss_percent / 100. * u32::MAX as f64) as u32;
        for to_server in [true, false] {
            let (from, to) = if to_server { (&front, &back) } else { (&back, &front) };
            let (from, to) = (Arc::clone(from), Arc::clone(to));
            let (client, queue) = (Arc::clone(&client), Arc::new(Queue::default()));
            let (passed, lost, sending) = (Arc::clone(&proxy.passed), Arc::clone(&proxy.lost), Arc::clone(&queue));
            let sender_client = Arc::clone(&client);
            std::thread::spawn(move || {
                let mut seed = 0xA5A5_1234_u32 ^ u32::from(to_server);
                let mut buffer = vec![0; 65536];
                loop {
                    // Windows reports earlier unreachable sends here; they don't matter.
                    let Ok((length, address)) = from.recv_from(&mut buffer) else {
                        continue;
                    };
                    if to_server {
                        *client.lock().unwrap() = Some(address);
                    }
                    seed ^= seed << 13;
                    seed ^= seed >> 17;
                    seed ^= seed << 5;
                    if seed < threshold {
                        lost.fetch_add(1, Ordering::Relaxed);
                        continue;
                    }
                    passed.fetch_add(1, Ordering::Relaxed);
                    let due = Instant::now() + delay;
                    queue
                        .packets
                        .lock()
                        .unwrap()
                        .push_back((due, buffer[..length].to_vec()));
                    queue.ready.notify_one();
                }
            });
            std::thread::spawn(move || {
                loop {
                    let mut packets = sending.packets.lock().unwrap();
                    while packets.is_empty() {
                        packets = sending.ready.wait(packets).unwrap();
                    }
                    let (due, packet) = packets.pop_front().expect("not empty");
                    drop(packets);
                    std::thread::sleep(due.saturating_duration_since(Instant::now()));
                    let target = if to_server {
                        Some(server)
                    } else {
                        *sender_client.lock().unwrap()
                    };
                    if let Some(target) = target {
                        let _ = to.send_to(&packet, target);
                    }
                }
            });
        }
        Ok(proxy)
    }
}
