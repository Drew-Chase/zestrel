//! Sound travels between the packets of the video. Late sound is worthless, so nothing is sent twice.

use anyhow::Result;
use bytes::{BufMut, Bytes, BytesMut};
use iroh::endpoint::Connection;

/// Stands where video has the number of its picture, which never gets this far.
const MARK: [u8; 4] = [0xFF; 4];

#[derive(Debug, PartialEq, Eq)]
pub enum Packet {
    /// For the [`Assembler`](crate::Assembler).
    Video(Bytes),
    Sound(Bytes),
}

/// Older viewers don't expect this, so they have to ask for it first.
pub fn send_sound(connection: &Connection, sound: &[u8]) -> Result<()> {
    let mut packet = BytesMut::with_capacity(MARK.len() + sound.len());
    packet.put_slice(&MARK);
    packet.put_slice(sound);
    connection.send_datagram(packet.freeze())?;
    Ok(())
}

/// Tells what arrived.
pub fn sort(mut packet: Bytes) -> Packet {
    match packet.starts_with(&MARK) {
        true => Packet::Sound(packet.split_off(MARK.len())),
        false => Packet::Video(packet),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_marked_packets_are_sound() {
        let (video, sound) = (Bytes::from_static(&[0, 0, 0, 1, 7]), [0xFF, 0xFF, 0xFF, 0xFF, 7]);
        assert_eq!(sort(video.clone()), Packet::Video(video));
        assert_eq!(
            sort(Bytes::copy_from_slice(&sound)),
            Packet::Sound(Bytes::from_static(&[7]))
        );
        assert_eq!(sort(Bytes::new()), Packet::Video(Bytes::new()));
    }
}
