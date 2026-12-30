//! Which parts of a picture are new, so the rest needs no work.

/// A part of a picture, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
}

impl Area {
    pub fn whole(width: u32, height: u32) -> Self {
        Self {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        }
    }

    fn is_empty(&self) -> bool {
        self.left >= self.right || self.top >= self.bottom
    }

    fn touches(&self, other: &Self) -> bool {
        self.left < other.right && other.left < self.right && self.top < other.bottom && other.top < self.bottom
    }

    fn around(&self, other: &Self) -> Self {
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }
}

/// Many small steps take longer than a few large ones.
const MOST: usize = 16;
/// Looking for the best pairs among more takes too long.
const MANY: usize = 48;
/// Changed tiles with fewer unchanged ones between them count as one area.
const GAP: u32 = 1;

/// Collects changed areas until they are encoded. They never overlap.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changes(Vec<Area>);

impl Changes {
    pub fn everything(width: u32, height: u32) -> Self {
        Self(vec![Area::whole(width, height)])
    }

    /// From a picture cut into square tiles, line by line, of which some changed.
    #[cfg_attr(not(any(target_os = "linux", test)), expect(dead_code))]
    pub(crate) fn from_tiles(tiles: &[bool], tile: u32, width: u32, height: u32) -> Self {
        // In tiles until the end.
        let mut areas: Vec<Area> = Vec::new();
        let across = width.div_ceil(tile).max(1);
        for (top, line) in (0..).zip(tiles.chunks(across as usize)) {
            let mut runs: Vec<Area> = Vec::new();
            for (left, _) in (0..).zip(line).filter(|(_, is_new)| **is_new) {
                match runs.last_mut() {
                    Some(run) if left <= run.right + GAP => run.right = left + 1,
                    _ => runs.push(Area {
                        left,
                        top,
                        right: left + 1,
                        bottom: top + 1,
                    }),
                }
            }
            for run in runs {
                let above = areas
                    .iter_mut()
                    .find(|area| (area.left, area.right, area.bottom) == (run.left, run.right, top));
                match above {
                    Some(area) => area.bottom += 1,
                    None => areas.push(run),
                }
            }
        }
        // Whichever two waste the least become one, until few enough are left.
        while areas.len() > MOST {
            if areas.len() > MANY {
                areas = areas
                    .chunks(2)
                    .filter_map(|pair| pair.iter().copied().reduce(|one, other| one.around(&other)))
                    .collect();
                continue;
            }
            let size = |area: &Area| u64::from(area.right - area.left) * u64::from(area.bottom - area.top);
            let pairs = (0..areas.len()).flat_map(|one| (0..one).map(move |other| (one, other)));
            let waste = |(one, other): &(usize, usize)| {
                let (one, other) = (&areas[*one], &areas[*other]);
                size(&one.around(other)).saturating_sub(size(one) + size(other))
            };
            let Some((one, other)) = pairs.min_by_key(waste) else {
                break;
            };
            let removed = areas.swap_remove(one);
            areas[other] = areas[other].around(&removed);
        }
        let mut changes = Self::default();
        for area in areas {
            changes.add(Area {
                left: area.left * tile,
                top: area.top * tile,
                right: (area.right * tile).min(width),
                bottom: (area.bottom * tile).min(height),
            });
        }
        changes
    }

    pub fn add(&mut self, area: Area) {
        if area.is_empty() {
            return;
        }
        let mut area = area;
        while let Some(index) = self.0.iter().position(|other| other.touches(&area)) {
            area = area.around(&self.0.swap_remove(index));
        }
        self.0.push(area);
        if self.0.len() > MOST {
            let all = self.0.drain(..).reduce(|one, other| one.around(&other));
            self.0.extend(all);
        }
    }

    pub fn add_all(&mut self, other: &Self) {
        other.0.iter().for_each(|area| self.add(*area));
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn areas(&self) -> &[Area] {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(left: u32, top: u32, right: u32, bottom: u32) -> Area {
        Area {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn overlapping_areas_become_one() {
        let mut changes = Changes::default();
        changes.add(area(0, 0, 10, 10));
        changes.add(area(20, 0, 30, 10));
        // Side by side isn't overlapping.
        changes.add(area(10, 0, 20, 10));
        assert_eq!(changes.areas().len(), 3);
        changes.add(area(5, 5, 25, 6));
        assert_eq!(changes.areas(), [area(0, 0, 30, 10)]);
        changes.add(area(5, 5, 5, 9));
        assert_eq!(changes.areas().len(), 1);
    }

    #[test]
    fn there_are_never_too_many() {
        let mut changes = Changes::default();
        for step in 0..100 {
            changes.add(area(step * 10, 0, step * 10 + 5, 5));
            assert!(changes.areas().len() <= MOST);
        }
        let right = changes.areas().iter().map(|area| area.right).max();
        assert_eq!(right, Some(995));
    }

    #[test]
    fn tiles_become_areas() {
        let tiles =
            |text: &str| Changes::from_tiles(&text.bytes().map(|tile| tile == b'x').collect::<Vec<_>>(), 32, 250, 90);
        assert!(tiles("........................").is_empty());
        assert_eq!(tiles("xxxxxxxxxxxxxxxxxxxxxxxx"), Changes::everything(250, 90));
        // Two places far from each other, one of them at the edge.
        let two = tiles("xx.....xxx.....x.......x");
        assert_eq!(two.areas(), [area(0, 0, 64, 64), area(224, 0, 250, 90)]);
    }

    #[test]
    fn many_changed_tiles_are_all_covered() {
        // Every pattern of a simple random number generator.
        let mut number = 1u32;
        for step in 1..40 {
            let (width, height) = (5120, 1440);
            let tiles: Vec<bool> = (0..160 * 45)
                .map(|_| {
                    number = number.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (number >> 16).is_multiple_of(step * step)
                })
                .collect();
            let changes = Changes::from_tiles(&tiles, 32, width, height);
            assert!(changes.areas().len() <= MOST);
            for (index, _) in tiles.iter().enumerate().filter(|(_, is_new)| **is_new) {
                let (x, y) = (index as u32 % 160 * 32, index as u32 / 160 * 32);
                let covers = |area: &Area| (area.left..area.right).contains(&x) && (area.top..area.bottom).contains(&y);
                assert!(changes.areas().iter().any(covers));
            }
        }
    }
}
