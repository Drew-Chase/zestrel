//! A short video from our own encoder, so every decoder can be tested without a graphics card that encodes.

use crate::VideoFormat;

/// Its height is no multiple of 16, like most screens.
pub const FORMAT: VideoFormat = VideoFormat {
    width: 640,
    height: 360,
    fps: 60,
};
pub const COUNT: u32 = 4;
const BOX: (u32, u32) = (120, 80);

fn moved(step: u32) -> (u32, u32) {
    (100 + step * 38, 270 - step * 22)
}

/// Blue, green and red.
pub fn color(step: u32, x: u32, y: u32) -> [u8; 3] {
    let (left, top) = moved(step);
    match (left..left + BOX.0).contains(&x) && (top..top + BOX.1).contains(&y) {
        true => [40, 200, 90],
        false => [(x / 4) as u8, (y / 2) as u8, 200 - (x / 5) as u8],
    }
}

pub fn pictures() -> impl Iterator<Item = &'static [u8]> {
    let mut rest: &[u8] = include_bytes!("sample.h264");
    std::iter::from_fn(move || {
        let (length, data) = rest.split_first_chunk()?;
        let (picture, after) = data.split_at(u32::from_be_bytes(*length) as usize);
        rest = after;
        Some(picture)
    })
}

/// Compares some places, away from edges where video is never exact.
pub fn check(step: u32, shown: impl Fn(u32, u32) -> [u8; 3]) {
    let (left, top) = moved(step);
    let places = [(20, 20), (600, 30), (40, 340), (620, 340), (320, 60)];
    for (x, y) in places.into_iter().chain([(left + 60, top + 40)]) {
        let (wanted, shown) = (color(step, x, y), shown(x, y));
        let is_close = wanted.iter().zip(shown).all(|(one, other)| one.abs_diff(other) <= 8);
        assert!(is_close, "picture {step} at {x}, {y}: {shown:?} instead of {wanted:?}");
    }
}
