//! H.264 data is a list of units. A picture consists of some of them.

/// Splits data at its start codes: two zeros or more, and a one.
pub fn units(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    let next = |from: usize| {
        let place = data.get(from..)?.windows(3).position(|bytes| bytes == [0, 0, 1])?;
        Some(from + place)
    };
    let mut start = next(0);
    std::iter::from_fn(move || {
        let from = start? + 3;
        start = next(from);
        let unit = &data[from..start.unwrap_or(data.len())];
        // Zeros at the end belong to the next start code.
        let end = unit.iter().rposition(|byte| *byte != 0).map_or(0, |last| last + 1);
        Some(&unit[..end])
    })
}
