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

/// Collects changed areas until they are encoded. They never overlap.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changes(Vec<Area>);

impl Changes {
    pub fn everything(width: u32, height: u32) -> Self {
        Self(vec![Area::whole(width, height)])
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
}
