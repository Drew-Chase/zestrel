//! Measures the encoder and the decoder with moving noise, the hardest thing to encode.

#[cfg(not(target_os = "macos"))]
fn main() -> anyhow::Result<()> {
    use std::time::Instant;

    use zestrel_media::{Changes, Decoder, Encoder, Gpu, Image, VideoFormat};

    let (width, height) = (1920, 1080);
    let gpu = Gpu::new()?;
    println!("{}", gpu.name());
    let mut seed = 1u32;
    let pictures: Vec<_> = (0..8)
        .map(|_| {
            let blocks: Vec<u32> = (0..240 * 135)
                .map(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 17;
                    seed ^= seed << 5;
                    seed | 0xFF00_0000
                })
                .collect();
            let pixels: Vec<u8> = (0..height)
                .flat_map(|y| (0..width).map(move |x| (x, y)))
                .flat_map(|(x, y)| blocks[y / 8 * 240 + x / 8].to_ne_bytes())
                .collect();
            Image::from_pixels(&gpu, width as u32, height as u32, &pixels)
        })
        .collect::<Result<_, _>>()?;
    let format = VideoFormat::fitting(width as u32, height as u32, 60);
    let mut encoder = Encoder::new(&gpu, format, 30_000_000)?;
    let mut decoder = Decoder::new(&gpu, format)?;
    let (mut encoding, mut decoding, mut bytes) = (Vec::new(), Vec::new(), 0);
    for number in 0..300 {
        let start = Instant::now();
        let data = encoder.encode(
            &pictures[number % 8],
            &Changes::everything(1920, 1080),
            number % 100 == 0,
        )?;
        encoding.push(start.elapsed());
        bytes += data.len();
        let start = Instant::now();
        decoder.decode(&data)?;
        decoding.push(start.elapsed());
    }
    for (name, times) in [("encode", &mut encoding), ("decode", &mut decoding)] {
        times.sort();
        println!(
            "{name}: p50 {:?}, p95 {:?}, p99 {:?}",
            times[150], times[285], times[297]
        );
    }
    println!("{:.1} Mbit/s at 60 fps", bytes as f64 * 8. / 5. / 1e6);
    Ok(())
}

#[cfg(target_os = "macos")]
fn main() {}
