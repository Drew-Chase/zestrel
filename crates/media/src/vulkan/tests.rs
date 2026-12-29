//! These need a graphics card that encodes video, and pass without one.

use ash::vk;

use super::convert::Converter;
use super::memory::{Buffer, Commands, layers};
use super::present::Painter;
use super::{Decoder, Encoder, Gpu, Image, Picture};
use crate::{Area, Changes, VideoFormat};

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

/// Draws a picture like a window would, and returns its pixels.
fn paint(gpu: &Gpu, painter: &Painter, picture: &Picture) -> Vec<u8> {
    let target = Image::new(
        gpu,
        vk::ImageCreateInfo::default()
            .format(vk::Format::B8G8R8A8_UNORM)
            .extent(vk::Extent3D {
                width: WIDTH,
                height: HEIGHT,
                depth: 1,
            })
            .array_layers(1)
            .usage(vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC),
    )
    .unwrap();
    let length = (WIDTH * HEIGHT * 4) as usize;
    let result = Buffer::new(gpu, length as u64, vk::BufferUsageFlags::TRANSFER_DST, None).unwrap();
    let commands = Commands::new(gpu, gpu.compute.family).unwrap();
    commands
        .record(|device, commands| {
            let source = vk::ImageLayout::TRANSFER_SRC_OPTIMAL;
            painter.record(commands, picture, (target.handle, target.views[0], target.size), source);
            let copy = [vk::BufferImageCopy::default()
                .image_subresource(layers(vk::ImageAspectFlags::COLOR))
                .image_extent(target.size.into())];
            unsafe { device.cmd_copy_image_to_buffer(commands, target.handle, source, result.handle, &copy) };
        })
        .unwrap();
    let list = [vk::CommandBufferSubmitInfo::default().command_buffer(commands.buffer)];
    let work = vk::SubmitInfo2::default().command_buffer_infos(&list);
    gpu.submit(&gpu.compute, &work, commands.done).unwrap();
    commands.wait().unwrap();
    result.read(0, length).unwrap().to_vec()
}

#[test]
fn what_is_shown_looks_like_the_screen() {
    let Some(gpu) = card() else { return };
    let format = VideoFormat::fitting(WIDTH, HEIGHT, 60);
    let decoders = [Decoder::new(&gpu, format), Decoder::with_separate(&gpu, format)];
    let Ok(painter) = Painter::new(&gpu, vk::Format::B8G8R8A8_UNORM) else {
        panic!("the graphics card can't draw");
    };
    for decoder in decoders {
        let mut decoder = decoder.unwrap();
        let mut encoder = Encoder::new(&gpu, format, 100_000_000).unwrap();
        for step in 0..12 {
            let pixels = soft_screen(step);
            let picture = Image::from_pixels(&gpu, WIDTH, HEIGHT, &pixels).unwrap();
            let data = encoder.encode(&picture, &changes(step), step == 7).unwrap();
            let shown = paint(&gpu, &painter, &decoder.decode(&data).unwrap());
            let differences = pixels.iter().zip(&shown).map(|(one, other)| one.abs_diff(*other));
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
