//! These need a graphics card that encodes video, and pass without one.

use ash::vk;

use super::convert::Converter;
use super::differences::Differences;
use super::memory::{Buffer, Commands};
use super::{Decoder, Encoder, Gpu, Image, ToMemory};
use crate::{Area, Changes, VideoFormat, sample};

const WIDTH: u32 = 1920;
const HEIGHT: u32 = 1080;

fn card() -> Option<Gpu> {
    Gpu::new()
        .inspect_err(|error| eprintln!("skipped, because there is no fitting graphics card: {error:#}"))
        .ok()
}

/// Fine lines like text, and a box that moves.
fn screen(step: u32) -> Vec<u8> {
    let (left, top) = moved(step);
    (0..HEIGHT)
        .flat_map(|y| (0..WIDTH).map(move |x| (x, y)))
        .flat_map(
            |(x, y)| match (left..left + 90).contains(&x) && (top..top + 50).contains(&y) {
                true => [40, 200, (x - left) as u8 * 2, 255],
                false => {
                    let light = if (x * 7 + y * 3) % 11 < 4 { 230 } else { 20 };
                    [light, light, light / 2, 255]
                }
            },
        )
        .collect()
}

fn moved(step: u32) -> (u32, u32) {
    // Not on the edges of any block, and down to the last line.
    (101 + step * 37, HEIGHT - 50 - (step * 13) % 200)
}

fn changes(step: u32) -> Changes {
    let mut changes = Changes::default();
    for step in [step.saturating_sub(1), step] {
        let (left, top) = moved(step);
        changes.add(Area {
            left,
            top,
            right: left + 90,
            bottom: top + 50,
        });
    }
    changes
}

#[test]
fn encoding_only_changes_gives_the_same_video() {
    let Some(gpu) = card() else { return };
    let format = VideoFormat::fitting(WIDTH, HEIGHT, 60);
    let mut partly = Encoder::new(&gpu, format, 30_000_000).unwrap();
    let mut fully = Encoder::new(&gpu, format, 30_000_000).unwrap();
    for step in 0..30 {
        let picture = Image::from_pixels(&gpu, WIDTH, HEIGHT, &screen(step)).unwrap();
        let everything = Changes::everything(WIDTH, HEIGHT);
        let one = partly.encode(&picture, &changes(step), false).unwrap();
        let other = fully.encode(&picture, &everything, false).unwrap();
        assert!(one == other, "picture {step} differs");
    }
}

#[test]
fn every_pixel_stays_sharp() {
    let Some(gpu) = card() else { return };
    let size = |width, height| vk::Extent2D { width, height };
    // The encoder needs blocks of 16 lines.
    let coded = size(WIDTH, 1088);
    let converter = Converter::new(&gpu, coded, size(WIDTH, HEIGHT)).unwrap();
    let pixels = screen(0);
    let picture = Image::from_pixels(&gpu, WIDTH, HEIGHT, &pixels).unwrap();
    let length = (WIDTH * 1088) as usize;
    let result = Buffer::new(&gpu, length as u64, vk::BufferUsageFlags::TRANSFER_DST, None).unwrap();
    let commands = Commands::new(&gpu, gpu.compute.family).unwrap();
    commands
        .record(|_, commands| converter.record_planes(commands, &picture, &result))
        .unwrap();
    let list = [vk::CommandBufferSubmitInfo::default().command_buffer(commands.buffer)];
    let work = vk::SubmitInfo2::default().command_buffer_infos(&list);
    gpu.submit(&gpu.compute, &work, commands.done).unwrap();
    commands.wait().unwrap();
    let planes = result.read(0, length).unwrap();
    for (index, brightness) in planes.iter().enumerate() {
        let (x, y) = (index as u32 % WIDTH, (index as u32 / WIDTH).min(HEIGHT - 1));
        let at = ((y * WIDTH + x) * 4) as usize;
        let [blue, green, red] = [0, 1, 2].map(|color| f32::from(pixels[at + color]) / 255.);
        let wanted = 16. + 219. * (0.2126 * red + 0.7152 * green + 0.0722 * blue);
        assert!(
            (f32::from(*brightness) - wanted).abs() < 1.1,
            "{x}, {y}: {brightness} instead of {wanted}"
        );
    }
}

/// Soft colors, and a box that moves.
fn soft_screen(step: u32) -> Vec<u8> {
    let (left, top) = moved(step);
    (0..HEIGHT)
        .flat_map(|y| (0..WIDTH).map(move |x| (x, y)))
        .flat_map(
            |(x, y)| match (left..left + 90).contains(&x) && (top..top + 50).contains(&y) {
                true => [40, 200, 90, 255],
                false => [(x / 8) as u8, (y / 5) as u8, 200 - (x / 12) as u8, 255],
            },
        )
        .collect()
}

#[test]
fn what_is_shown_looks_like_the_screen() {
    let Some(gpu) = card() else { return };
    let format = VideoFormat::fitting(WIDTH, HEIGHT, 60);
    let decoders = [Decoder::new(&gpu, format), Decoder::with_separate(&gpu, format)];
    let mut painter = ToMemory::new(&gpu).unwrap();
    for decoder in decoders {
        let mut decoder = decoder.unwrap();
        let mut encoder = Encoder::new(&gpu, format, 100_000_000).unwrap();
        for step in 0..12 {
            let pixels = soft_screen(step);
            let picture = Image::from_pixels(&gpu, WIDTH, HEIGHT, &pixels).unwrap();
            let data = encoder.encode(&picture, &changes(step), step == 7).unwrap();
            let shown = painter.paint(&decoder.decode(&data).unwrap()).unwrap();
            let differences = pixels.iter().zip(shown).map(|(one, other)| one.abs_diff(*other));
            let average = differences.map(f64::from).sum::<f64>() / pixels.len() as f64;
            assert!(average < 1.5, "picture {step} differs by {average} on average");
            // The middle of the box, which has to be where it is now.
            let (left, top) = moved(step);
            let middle = (((top + 25) * WIDTH + left + 45) * 4) as usize;
            for color in 0..3 {
                assert!(
                    shown[middle + color].abs_diff(pixels[middle + color]) < 6,
                    "picture {step}"
                );
            }
        }
        // A lost picture is noticed, and a keyframe repairs it.
        let picture = Image::from_pixels(&gpu, WIDTH, HEIGHT, &soft_screen(0)).unwrap();
        let everything = Changes::everything(WIDTH, HEIGHT);
        encoder.encode(&picture, &everything, false).unwrap();
        let late = encoder.encode(&picture, &everything, false).unwrap();
        assert!(decoder.decode(&late).is_err());
        let repair = encoder.encode(&picture, &everything, true).unwrap();
        decoder.decode(&repair).unwrap();
    }
}

#[test]
fn the_sample_looks_right() {
    let Some(gpu) = card() else { return };
    let mut decoder = Decoder::new(&gpu, sample::FORMAT).unwrap();
    let mut painter = ToMemory::new(&gpu).unwrap();
    for (step, data) in (0..).zip(sample::pictures()) {
        let picture = decoder.decode(data).unwrap();
        let pixels = painter.paint(&picture).unwrap();
        sample::check(step, |x, y| {
            let at = ((y * sample::FORMAT.width + x) * 4) as usize;
            [pixels[at], pixels[at + 1], pixels[at + 2]]
        });
    }
}

/// Only when the stream changes on purpose.
#[test]
#[ignore = "writes the sample anew"]
fn write_sample() {
    let gpu = card().unwrap();
    let VideoFormat { width, height, .. } = sample::FORMAT;
    let mut encoder = Encoder::new(&gpu, sample::FORMAT, 3_000_000).unwrap();
    let mut file = Vec::new();
    for step in 0..sample::COUNT {
        let pixels: Vec<_> = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .flat_map(|(x, y)| {
                let [blue, green, red] = sample::color(step, x, y);
                [blue, green, red, 255]
            })
            .collect();
        let picture = Image::from_pixels(&gpu, width, height, &pixels).unwrap();
        let data = encoder
            .encode(&picture, &Changes::everything(width, height), false)
            .unwrap();
        file.extend((data.len() as u32).to_be_bytes());
        file.extend(data);
    }
    std::fs::write(concat!(env!("CARGO_MANIFEST_DIR"), "/src/sample.h264"), file).unwrap();
}

#[test]
fn differences_are_found() {
    let Some(gpu) = card() else { return };
    let mut differences = Differences::new(&gpu, (WIDTH, HEIGHT)).unwrap();
    let screens = [0, 1, 1].map(screen);
    let pictures = screens
        .each_ref()
        .map(|pixels| Image::from_pixels(&gpu, WIDTH, HEIGHT, pixels).unwrap());
    let found = differences.between(&pictures[0], &pictures[1]).unwrap();
    for (index, (old, new)) in screens[0].chunks(4).zip(screens[1].chunks(4)).enumerate() {
        let (x, y) = (index as u32 % WIDTH, index as u32 / WIDTH);
        let covers = |area: &Area| (area.left..area.right).contains(&x) && (area.top..area.bottom).contains(&y);
        assert!(
            old == new || found.areas().iter().any(covers),
            "{x}, {y} isn't in {found:?}"
        );
    }
    let size = |area: &Area| (area.right - area.left) * (area.bottom - area.top);
    assert!(found.areas().iter().map(size).sum::<u32>() < 200 * 200, "{found:?}");
    assert!(differences.between(&pictures[1], &pictures[2]).unwrap().is_empty());
}
