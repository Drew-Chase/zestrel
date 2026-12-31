//! How PipeWire describes formats and wishes. Every value has its size and its type in front, and starts at a multiple
//! of eight bytes.

const ID: u32 = 3;
const INT: u32 = 4;
const LONG: u32 = 5;
const RECTANGLE: u32 = 10;
const FRACTION: u32 = 11;
const ARRAY: u32 = 13;
const OBJECT: u32 = 15;
const CHOICE: u32 = 19;

const MANDATORY: u32 = 1 << 3;
const DONT_FIXATE: u32 = 1 << 4;

/// Kinds of objects.
pub const FORMAT: u32 = 0x4_0003;
pub const BUFFERS: u32 = 0x4_0004;
pub const META: u32 = 0x4_0005;

/// What an object is about.
pub const ENUM_FORMAT: u32 = 3;
pub const CHOSEN_FORMAT: u32 = 4;
pub const PARAM_BUFFERS: u32 = 5;
pub const PARAM_META: u32 = 6;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Id(u32),
    Int(i32),
    Long(i64),
    Rectangle(u32, u32),
    Fraction(u32, u32),
    /// Several at once.
    Ids(Vec<u32>),
    /// One of these, the first one preferred.
    AnyId(Vec<u32>),
    AnyLong(Vec<i64>),
    /// The preferred one, the smallest and the largest.
    IntRange([i32; 3]),
    RectangleRange([(u32, u32); 3]),
    FractionRange([(u32, u32); 3]),
    /// Any combination of these bits.
    IntFlags(i32),
}

const RANGE: u32 = 1;
const ENUM: u32 = 3;
const FLAGS: u32 = 4;

impl Value {
    /// The type and the bytes, without a filling at the end.
    fn body(&self) -> (u32, Vec<u8>) {
        let pair = |(left, right): (u32, u32)| [left.to_ne_bytes(), right.to_ne_bytes()].concat();
        let choice = |kind: u32, item_type: u32, items: Vec<Vec<u8>>| {
            let size = items.first().map_or(0, Vec::len) as u32;
            let mut body: Vec<u8> = [kind, 0, size, item_type]
                .into_iter()
                .flat_map(u32::to_ne_bytes)
                .collect();
            body.extend(items.concat());
            (CHOICE, body)
        };
        // The first one is there twice: as the default, and as one of them.
        fn doubled<T: Copy>(all: &[T]) -> impl Iterator<Item = T> + '_ {
            all.first().into_iter().chain(all).copied()
        }
        match self {
            Self::Id(id) => (ID, id.to_ne_bytes().to_vec()),
            Self::Int(int) => (INT, int.to_ne_bytes().to_vec()),
            Self::Long(long) => (LONG, long.to_ne_bytes().to_vec()),
            Self::Rectangle(width, height) => (RECTANGLE, pair((*width, *height))),
            Self::Fraction(above, below) => (FRACTION, pair((*above, *below))),
            Self::Ids(ids) => {
                let numbers = [4, ID].into_iter().chain(ids.iter().copied());
                (ARRAY, numbers.flat_map(u32::to_ne_bytes).collect())
            }
            Self::AnyId(ids) => choice(ENUM, ID, doubled(ids).map(|id| id.to_ne_bytes().to_vec()).collect()),
            Self::AnyLong(longs) => {
                let longs = doubled(longs).map(|long| long.to_ne_bytes().to_vec());
                choice(ENUM, LONG, longs.collect())
            }
            Self::IntRange(range) => choice(RANGE, INT, range.iter().map(|int| int.to_ne_bytes().to_vec()).collect()),
            Self::RectangleRange(range) => choice(RANGE, RECTANGLE, range.map(pair).to_vec()),
            Self::FractionRange(range) => choice(RANGE, FRACTION, range.map(pair).to_vec()),
            Self::IntFlags(flags) => choice(FLAGS, INT, vec![flags.to_ne_bytes().to_vec()]),
        }
    }
}

fn put(bytes: &mut Vec<u8>, (kind, body): (u32, Vec<u8>)) {
    bytes.extend((body.len() as u32).to_ne_bytes());
    bytes.extend(kind.to_ne_bytes());
    bytes.extend(body);
    bytes.resize(bytes.len().next_multiple_of(8), 0);
}

/// Builds an object.
pub struct Builder {
    kind: u32,
    about: u32,
    properties: Vec<u8>,
}

impl Builder {
    pub fn new(kind: u32, about: u32) -> Self {
        Self {
            kind,
            about,
            properties: Vec::new(),
        }
    }

    pub fn with(self, key: u32, value: &Value) -> Self {
        self.property(key, 0, value)
    }

    /// Streams that don't know this property don't fit.
    pub fn with_mandatory(self, key: u32, value: &Value) -> Self {
        self.property(key, MANDATORY, value)
    }

    /// The other side tells which of these it can do, and the choice is made afterwards.
    pub fn with_open(self, key: u32, value: &Value) -> Self {
        self.property(key, MANDATORY | DONT_FIXATE, value)
    }

    fn property(mut self, key: u32, flags: u32, value: &Value) -> Self {
        self.properties.extend(key.to_ne_bytes());
        self.properties.extend(flags.to_ne_bytes());
        put(&mut self.properties, value.body());
        self
    }

    pub fn build(self) -> Vec<u8> {
        let mut body = Vec::with_capacity(8 + self.properties.len());
        body.extend(self.kind.to_ne_bytes());
        body.extend(self.about.to_ne_bytes());
        body.extend(self.properties);
        let mut bytes = Vec::new();
        put(&mut bytes, (OBJECT, body));
        bytes
    }
}

/// A property of an object that PipeWire sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Property<'a> {
    pub key: u32,
    flags: u32,
    kind: u32,
    body: &'a [u8],
}

fn number(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_ne_bytes(*bytes.get(at..)?.first_chunk()?))
}

impl Property<'_> {
    /// Whether the choice is still open.
    pub fn is_open(&self) -> bool {
        self.flags & DONT_FIXATE != 0
    }

    /// The type of the values, and all of their bytes.
    fn values(&self) -> Option<(u32, &[u8])> {
        match self.kind {
            CHOICE => Some((number(self.body, 12)?, self.body.get(16..)?)),
            kind => Some((kind, self.body)),
        }
    }

    pub fn number(&self) -> Option<u32> {
        let (kind, bytes) = self.values()?;
        matches!(kind, ID | INT).then(|| number(bytes, 0)).flatten()
    }

    pub fn pair(&self) -> Option<(u32, u32)> {
        let (kind, bytes) = self.values()?;
        let pair = (number(bytes, 0)?, number(bytes, 4)?);
        matches!(kind, RECTANGLE | FRACTION).then_some(pair)
    }

    /// One, or all that can be chosen from.
    pub fn longs(&self) -> Vec<i64> {
        let Some((LONG, bytes)) = self.values() else {
            return Vec::new();
        };
        let (longs, _) = bytes.as_chunks::<8>();
        longs.iter().copied().map(i64::from_ne_bytes).collect()
    }
}

/// Reads the properties of an object.
pub fn properties(object: &[u8]) -> impl Iterator<Item = Property<'_>> {
    let size = number(object, 0).unwrap_or(0) as usize;
    let is_object = number(object, 4) == Some(OBJECT);
    // After the size, the type, the kind and what it is about.
    let end = (8 + size).min(object.len());
    let mut rest = object.get(16..end).filter(|_| is_object).unwrap_or_default();
    std::iter::from_fn(move || {
        let (key, flags) = (number(rest, 0)?, number(rest, 4)?);
        let (size, kind) = (number(rest, 8)? as usize, number(rest, 12)?);
        let body = rest.get(16..16usize.checked_add(size)?)?;
        rest = rest.get(16 + size.next_multiple_of(8)..).unwrap_or_default();
        Some(Property { key, flags, kind, body })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_built_can_be_read() {
        let object = Builder::new(FORMAT, ENUM_FORMAT)
            .with(1, &Value::Id(7))
            .with_mandatory(2, &Value::AnyLong(vec![5, 6]))
            .with_open(3, &Value::AnyLong(vec![9]))
            .with(4, &Value::RectangleRange([(1920, 1080), (1, 1), (8192, 8192)]))
            .with(5, &Value::Ids(vec![3, 4, 5]))
            .with(6, &Value::Fraction(60, 1))
            .with(7, &Value::IntRange([4, 2, 8]))
            .build();
        assert_eq!(object.len() % 8, 0);
        let found: Vec<_> = properties(&object).collect();
        assert_eq!(
            found.iter().map(|property| property.key).collect::<Vec<_>>(),
            [1, 2, 3, 4, 5, 6, 7]
        );
        assert_eq!(found[0].number(), Some(7));
        assert_eq!(found[1].longs(), [5, 5, 6]);
        assert!(!found[1].is_open() && found[2].is_open());
        assert_eq!(found[3].pair(), Some((1920, 1080)));
        assert_eq!(found[5].pair(), Some((60, 1)));
        assert_eq!(found[6].number(), Some(4));
        // Whatever is cut off is left out.
        for length in 0..object.len() {
            assert!(properties(&object[..length]).count() <= 7);
        }
    }
}
