//! Measures the Vulkan encoder with moving pictures. On Windows, its own decoder checks the result.

#[cfg(not(target_os = "macos"))]
fn main() -> anyhow::Result<()> {
    use std::time::Instant;

    use zestrel_media::vulkan::{Encoder, Gpu, Image};
    use zestrel_media::{Changes, VideoFormat};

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
    #[cfg(windows)]
    let mut decoder = zestrel_media::Decoder::new(&zestrel_media::Gpu::preferred()?, format)?;
    let (mut times, mut bytes, mut decoded) = (Vec::new(), 0, 0);
    let mut stream = Vec::new();
    for number in 0..300 {
        let start = Instant::now();
        let data = encoder.encode(
            &pictures[number % 8],
            &Changes::everything(1920, 1080),
            number % 100 == 0,
        )?;
        times.push(start.elapsed());
        bytes += data.len();
        #[cfg(windows)]
        {
            decoded += usize::from(decoder.decode(&data)?.is_some());
        }
        stream.extend(data);
    }
    if let Some(path) = std::env::args().nth(1) {
        std::fs::write(path, &stream)?;
    }
    times.sort();
    println!("p50 {:?}, p95 {:?}, p99 {:?}", times[150], times[285], times[297]);
    println!(
        "{decoded} of 300 decoded, {:.1} Mbit/s at 60 fps",
        bytes as f64 * 8. / 5. / 1e6
    );
    Ok(())
}

#[cfg(target_os = "macos")]
fn main() {}
