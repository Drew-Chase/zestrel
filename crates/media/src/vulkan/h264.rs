//! Reads the parts of H.264 that the graphics card doesn't read itself. The data comes from another computer, so
//! everything that Zestrel's encoders don't write is refused.

use anyhow::{Context, Result, bail, ensure};
use ash::vk::native::*;

/// Reads single bits, without the bytes that only keep start codes out of the data.
struct Bits {
    data: Vec<u8>,
    at: usize,
    end: usize,
}

impl Bits {
    /// `unit` includes its first byte, which names its kind.
    fn new(unit: &[u8]) -> Self {
        let mut data = Vec::with_capacity(unit.len());
        let mut zeros = 0;
        for byte in unit.iter().skip(1) {
            if zeros >= 2 && *byte == 3 {
                zeros = 0;
                continue;
            }
            zeros = if *byte == 0 { zeros + 1 } else { 0 };
            data.push(*byte);
        }
        // The contents end before the last bit that is set.
        let end = data.iter().rposition(|byte| *byte != 0);
        let end = end.map_or(0, |last| last * 8 + 7 - data[last].trailing_zeros() as usize);
        Self { data, at: 0, end }
    }

    fn has_more(&self) -> bool {
        self.at < self.end
    }

    fn bits(&mut self, count: u32) -> Result<u32> {
        let mut value = 0;
        for _ in 0..count {
            ensure!(self.has_more(), "the video ends too early");
            let bit = self.data[self.at / 8] >> (7 - self.at % 8) & 1;
            value = value << 1 | u32::from(bit);
            self.at += 1;
        }
        Ok(value)
    }

    fn flag(&mut self) -> Result<bool> {
        Ok(self.bits(1)? == 1)
    }

    /// A number that takes more bits the larger it is.
    fn number(&mut self, most: u32) -> Result<u32> {
        let mut zeros = 0;
        while !self.flag()? {
            zeros += 1;
            ensure!(zeros < 32, "a number in the video is too large");
        }
        let value = (1u64 << zeros) - 1 + u64::from(self.bits(zeros)?);
        ensure!(value <= u64::from(most), "a number in the video is too large");
        Ok(value as u32)
    }

    fn signed(&mut self, most: u32) -> Result<i8> {
        let value = self.number(most * 2)? as i32;
        let half = (value + 1) / 2;
        Ok(if value % 2 == 1 { half } else { -half } as i8)
    }
}

/// Describes a stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sequence {
    profile: u32,
    level: u32,
    id: u8,
    number_bits: u32,
    order_bits: u32,
    pub blocks_wide: u32,
    pub blocks_high: u32,
    direct_8x8: bool,
    /// Left, right, top and bottom, in steps of two pixels.
    crop: Option<[u32; 4]>,
}

const LEVELS: [u32; 19] = [
    10, 11, 12, 13, 20, 21, 22, 30, 31, 32, 40, 41, 42, 50, 51, 52, 60, 61, 62,
];

impl Sequence {
    fn read(unit: &[u8]) -> Result<Self> {
        let mut bits = Bits::new(unit);
        let profile = bits.bits(8)?;
        bits.bits(8)?;
        let level = bits.bits(8)?;
        ensure!(LEVELS.contains(&level), "unknown level {level}");
        let id = bits.number(31)? as u8;
        match profile {
            66 | 77 => {}
            100 => {
                ensure!(bits.number(3)? == 1, "the video has unusual colors");
                ensure!(
                    bits.number(6)? == 0 && bits.number(6)? == 0,
                    "the video has too many colors"
                );
                ensure!(!bits.flag()? && !bits.flag()?, "the video is encoded in an unusual way");
            }
            _ => bail!("unknown profile {profile}"),
        }
        let number_bits = bits.number(12)? + 4;
        ensure!(bits.number(2)? == 0, "the video has an unusual order");
        let order_bits = bits.number(12)? + 4;
        ensure!(bits.number(16)? == 1, "the video refers to too many pictures");
        ensure!(!bits.flag()?, "the video may skip pictures");
        let blocks_wide = bits.number(1023)? + 1;
        let blocks_high = bits.number(1023)? + 1;
        ensure!(bits.flag()?, "the video is interlaced");
        let direct_8x8 = bits.flag()?;
        let crop = match bits.flag()? {
            true => {
                let mut crop = [0; 4];
                for side in &mut crop {
                    *side = bits.number(7)?;
                }
                Some(crop)
            }
            false => None,
        };
        // The rest is only advice.
        Ok(Self {
            profile,
            level,
            id,
            number_bits,
            order_bits,
            blocks_wide,
            blocks_high,
            direct_8x8,
            crop,
        })
    }

    pub fn native(&self) -> StdVideoH264SequenceParameterSet {
        let mut native: StdVideoH264SequenceParameterSet = unsafe { std::mem::zeroed() };
        native.flags.set_frame_mbs_only_flag(1);
        native.flags.set_direct_8x8_inference_flag(u32::from(self.direct_8x8));
        native.profile_idc = self.profile as StdVideoH264ProfileIdc;
        native.level_idc = LEVELS.iter().position(|level| *level == self.level).unwrap_or(0) as StdVideoH264LevelIdc;
        native.chroma_format_idc = StdVideoH264ChromaFormatIdc_STD_VIDEO_H264_CHROMA_FORMAT_IDC_420;
        native.seq_parameter_set_id = self.id;
        native.log2_max_frame_num_minus4 = (self.number_bits - 4) as u8;
        native.pic_order_cnt_type = StdVideoH264PocType_STD_VIDEO_H264_POC_TYPE_0;
        native.log2_max_pic_order_cnt_lsb_minus4 = (self.order_bits - 4) as u8;
        native.max_num_ref_frames = 1;
        native.pic_width_in_mbs_minus1 = self.blocks_wide - 1;
        native.pic_height_in_map_units_minus1 = self.blocks_high - 1;
        if let Some([left, right, top, bottom]) = self.crop {
            native.flags.set_frame_cropping_flag(1);
            native.frame_crop_left_offset = left;
            native.frame_crop_right_offset = right;
            native.frame_crop_top_offset = top;
            native.frame_crop_bottom_offset = bottom;
        }
        native
    }
}

/// Describes how the pictures of a stream are written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    id: u8,
    sequence: u8,
    arithmetic: bool,
    references: [u8; 2],
    weighted: bool,
    weighted_both: u32,
    quality: [i8; 3],
    deblocking: bool,
    constrained: bool,
    redundant: bool,
    transform_8x8: bool,
    second_quality: i8,
}

impl Settings {
    fn read(unit: &[u8]) -> Result<Self> {
        let mut bits = Bits::new(unit);
        let id = bits.number(255)? as u8;
        let sequence = bits.number(31)? as u8;
        let arithmetic = bits.flag()?;
        ensure!(!bits.flag()?, "the video is interlaced");
        ensure!(bits.number(7)? == 0, "the video's parts are out of order");
        let references = [bits.number(31)? as u8, bits.number(31)? as u8];
        let weighted = bits.flag()?;
        let weighted_both = bits.bits(2)?;
        ensure!(weighted_both < 3, "the video is encoded in an unusual way");
        let quality = [bits.signed(26)?, bits.signed(26)?, bits.signed(12)?];
        let (deblocking, constrained, redundant) = (bits.flag()?, bits.flag()?, bits.flag()?);
        let (mut transform_8x8, mut second_quality) = (false, quality[2]);
        if bits.has_more() {
            transform_8x8 = bits.flag()?;
            ensure!(!bits.flag()?, "the video is encoded in an unusual way");
            second_quality = bits.signed(12)?;
        }
        Ok(Self {
            id,
            sequence,
            arithmetic,
            references,
            weighted,
            weighted_both,
            quality,
            deblocking,
            constrained,
            redundant,
            transform_8x8,
            second_quality,
        })
    }

    pub fn native(&self) -> StdVideoH264PictureParameterSet {
        let mut native: StdVideoH264PictureParameterSet = unsafe { std::mem::zeroed() };
        let flags = &mut native.flags;
        flags.set_transform_8x8_mode_flag(u32::from(self.transform_8x8));
        flags.set_redundant_pic_cnt_present_flag(u32::from(self.redundant));
        flags.set_constrained_intra_pred_flag(u32::from(self.constrained));
        flags.set_deblocking_filter_control_present_flag(u32::from(self.deblocking));
        flags.set_weighted_pred_flag(u32::from(self.weighted));
        flags.set_entropy_coding_mode_flag(u32::from(self.arithmetic));
        native.seq_parameter_set_id = self.sequence;
        native.pic_parameter_set_id = self.id;
        [
            native.num_ref_idx_l0_default_active_minus1,
            native.num_ref_idx_l1_default_active_minus1,
        ] = self.references;
        native.weighted_bipred_idc = self.weighted_both as StdVideoH264WeightedBipredIdc;
        [
            native.pic_init_qp_minus26,
            native.pic_init_qs_minus26,
            native.chroma_qp_index_offset,
        ] = self.quality;
        native.second_chroma_qp_index_offset = self.second_quality;
        native
    }
}

/// What is known about a picture before it is decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    /// Can be decoded without any earlier picture.
    pub is_keyframe: bool,
    pub is_intra: bool,
    pub settings: u8,
    pub sequence: u8,
    pub number: u16,
    pub keyframe: u16,
    pub order: i32,
}

/// One picture, ready for the graphics card.
#[derive(Debug)]
pub struct Frame<'a> {
    pub header: Header,
    pub slices: Vec<&'a [u8]>,
}

/// Follows a stream from picture to picture.
#[derive(Debug, Default)]
pub struct Reader {
    pub headers: Option<(Sequence, Settings)>,
    /// The last picture. Without one, only a keyframe helps.
    last: Option<Header>,
}

/// More would only be made to keep the graphics card busy.
const MOST_SLICES: usize = 256;

impl Reader {
    /// `data` has to hold exactly one picture.
    pub fn read<'a>(&mut self, data: &'a [u8]) -> Result<Frame<'a>> {
        let last = self.last.take();
        let mut frame: Option<Frame> = None;
        let (mut sequence, mut settings, mut last_block) = (None, None, 0);
        for unit in units(data) {
            let Some(first) = unit.first() else { continue };
            ensure!(first & 0x80 == 0, "the video is damaged");
            match first & 0x1F {
                7 => sequence = Some(Sequence::read(unit)?),
                8 => settings = Some(Settings::read(unit)?),
                kind @ (1 | 5) => {
                    if let (Some(sequence), Some(settings)) = (&sequence, &settings) {
                        self.headers = Some((Sequence::clone(sequence), Settings::clone(settings)));
                    }
                    ensure!(first & 0x60 != 0, "nothing may refer to this picture");
                    let (block, header) = self.header(unit, kind == 5, last)?;
                    let is_next = if frame.is_some() {
                        block > last_block
                    } else {
                        block == 0
                    };
                    ensure!(is_next, "the video's parts are out of order");
                    last_block = block;
                    match &mut frame {
                        None => {
                            frame = Some(Frame {
                                header,
                                slices: vec![unit],
                            });
                        }
                        Some(frame) => {
                            let is_intra = frame.header.is_intra && header.is_intra;
                            frame.header.is_intra = is_intra;
                            ensure!(
                                frame.header == Header { is_intra, ..header },
                                "there is more than one picture"
                            );
                            ensure!(frame.slices.len() < MOST_SLICES, "the picture has too many parts");
                            frame.slices.push(unit);
                        }
                    }
                }
                // Dividers, extra information and filling.
                6 | 9..=12 => {}
                kind => bail!("unknown part {kind} in the video"),
            }
        }
        let frame = frame.context("there is no picture")?;
        self.last = Some(frame.header);
        Ok(frame)
    }

    /// Starts over with the next keyframe.
    pub fn forget(&mut self) {
        self.last = None;
    }

    /// Also returns the first block that this part covers.
    fn header(&self, unit: &[u8], is_keyframe: bool, last: Option<Header>) -> Result<(u32, Header)> {
        let (sequence, settings) = self.headers.as_ref().context("the video has no description yet")?;
        // The start of a slice is short. This much holds all that is read here.
        let mut bits = Bits::new(&unit[..unit.len().min(64)]);
        bits.end = bits.data.len() * 8;
        let block = bits.number(1 << 20)?;
        let kind = bits.number(9)? % 5;
        ensure!(kind == 0 || kind == 2, "the video refers to later pictures");
        ensure!(!is_keyframe || kind == 2, "a keyframe refers to other pictures");
        let id = bits.number(255)? as u8;
        ensure!(
            id == settings.id && sequence.id == settings.sequence,
            "the video's description is missing"
        );
        let number = bits.bits(sequence.number_bits)?;
        let keyframe = if is_keyframe { bits.number(65535)? as u16 } else { 0 };
        let low = bits.bits(sequence.order_bits)? as i32;
        let order = match (is_keyframe, last) {
            (true, _) => {
                ensure!(number == 0, "a keyframe has the wrong number");
                low
            }
            (false, None) => bail!("a keyframe is missing"),
            (false, Some(last)) => {
                let expected = (u32::from(last.number) + 1) % (1 << sequence.number_bits);
                ensure!(number == expected, "a picture is missing");
                // Only the low bits are sent.
                let range = 1 << sequence.order_bits;
                let before = last.order.rem_euclid(range);
                let high = last.order.wrapping_sub(before);
                let step = match low - before {
                    step if step <= -range / 2 => range,
                    step if step > range / 2 => -range,
                    _ => 0,
                };
                high.wrapping_add(step).wrapping_add(low)
            }
        };
        let header = Header {
            is_keyframe,
            is_intra: kind == 2,
            settings: id,
            sequence: sequence.id,
            number: number as u16,
            keyframe,
            order,
        };
        Ok((block, header))
    }
}

/// Splits data at its start codes: two zeros or more, and a one.
fn units(data: &[u8]) -> impl Iterator<Item = &[u8]> {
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes bits, for making streams.
    #[derive(Default)]
    struct Writer(Vec<bool>);

    impl Writer {
        fn bits(mut self, value: u32, count: u32) -> Self {
            self.0.extend((0..count).rev().map(|bit| value >> bit & 1 == 1));
            self
        }

        fn number(self, value: u32) -> Self {
            let bits = 32 - (value + 1).leading_zeros();
            self.bits(0, bits - 1).bits(value + 1, bits)
        }

        fn unit(self, kind: u8) -> Vec<u8> {
            let mut bits = self.bits(1, 1).0;
            bits.resize(bits.len().next_multiple_of(8), false);
            let bytes = bits
                .chunks(8)
                .map(|bits| bits.iter().fold(0, |byte, bit| byte << 1 | u8::from(*bit)));
            [0, 0, 0, 1, kind].into_iter().chain(bytes).collect()
        }
    }

    fn description() -> Vec<u8> {
        let sequence = Writer::default().bits(100, 8).bits(0, 8).bits(52, 8);
        let sequence = [0, 1, 0, 0].into_iter().fold(sequence, Writer::number).bits(0, 2);
        // Numbers and orders of 4 bits, one reference, 120 by 68 blocks, cropped by 8 lines.
        let sequence = [0, 0, 0, 1].into_iter().fold(sequence, Writer::number).bits(0, 1);
        let sequence = sequence.number(119).number(67).bits(0b111, 3);
        let sequence = [0, 0, 0, 4].into_iter().fold(sequence, Writer::number).bits(0, 1);
        let settings = Writer::default().number(0).number(0).bits(0b10, 2);
        let settings = [0, 0, 0].into_iter().fold(settings, Writer::number).bits(0, 3);
        let settings = [0, 0, 0].into_iter().fold(settings, Writer::number).bits(0b100, 3);
        let settings = settings.bits(0b10, 2).number(3);
        [sequence.unit(0x67), settings.unit(0x68)].concat()
    }

    fn keyframe() -> Vec<u8> {
        let slice = Writer::default().number(0).number(7).number(0).bits(0, 4);
        [description(), slice.number(9).bits(0, 4).bits(0xABCD, 16).unit(0x65)].concat()
    }

    fn picture(number: u32) -> Vec<u8> {
        let slice = Writer::default().number(0).number(5).number(0);
        slice
            .bits(number % 16, 4)
            .bits(number * 2 % 16, 4)
            .bits(0xABCD, 16)
            .unit(0x41)
    }

    #[test]
    fn a_stream_is_followed() {
        let mut reader = Reader::default();
        let data = keyframe();
        let frame = reader.read(&data).unwrap();
        assert!(frame.header.is_keyframe && frame.header.is_intra);
        assert_eq!((frame.header.keyframe, frame.slices.len()), (9, 1));
        let (sequence, settings) = reader.headers.clone().unwrap();
        assert_eq!((sequence.blocks_wide, sequence.blocks_high), (120, 68));
        assert_eq!(sequence.crop, Some([0, 0, 0, 4]));
        assert!(settings.transform_8x8 && settings.arithmetic && settings.deblocking);
        assert_eq!(settings.second_quality, 2);
        for number in 1..100 {
            let header = reader.read(&picture(number)).unwrap().header;
            assert_eq!(i32::from(header.number), number as i32 % 16);
            assert_eq!(header.order, number as i32 * 2);
        }
    }

    #[test]
    fn a_gap_needs_a_keyframe() {
        let mut reader = Reader::default();
        assert!(reader.read(&picture(1)).is_err());
        reader.read(&keyframe()).unwrap();
        assert!(reader.read(&picture(2)).is_err());
        assert!(reader.read(&picture(1)).is_err());
        reader.read(&keyframe()).unwrap();
        reader.read(&picture(1)).unwrap();
    }

    #[test]
    fn damaged_data_is_refused() {
        let good = keyframe();
        let mut seed = 1u32;
        for _ in 0..20_000 {
            let mut data = good.clone();
            for _ in 0..3 {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                let at = seed as usize % data.len();
                data[at] = (seed >> 16) as u8;
            }
            data.truncate(data.len() - (seed >> 8) as usize % 8);
            // Only has to survive.
            let _ = Reader::default().read(&data);
        }
        assert!(Reader::default().read(&[]).is_err());
        assert!(Reader::default().read(&[0, 0, 1]).is_err());
        assert!(Reader::default().read(&[good.clone(), good].concat()).is_err());
    }
}
