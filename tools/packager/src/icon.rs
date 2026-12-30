use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use resvg::{tiny_skia, usvg};

const SIZES: [u32; 6] = [16, 32, 48, 64, 128, 256];

/// Writes the icon in the format of Windows, which holds one PNG for each size.
pub fn write_ico(source: &Path, target: &Path) -> Result<()> {
    let svg = fs::read_to_string(source).with_context(|| format!("could not read {}", source.display()))?;
    let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).context("the icon is not valid SVG")?;
    let images = SIZES
        .map(|size| png(&tree, size))
        .into_iter()
        .collect::<Result<Vec<_>>>()?;
    let mut bytes = vec![0, 0, 1, 0];
    bytes.extend((images.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * images.len() as u32;
    for (size, image) in SIZES.iter().zip(&images) {
        // 256 is written as zero.
        let side = u8::try_from(*size).unwrap_or(0);
        bytes.extend([side, side, 0, 0, 1, 0, 32, 0]);
        bytes.extend((image.len() as u32).to_le_bytes());
        bytes.extend(offset.to_le_bytes());
        offset += image.len() as u32;
    }
    bytes.extend(images.into_iter().flatten());
    fs::write(target, bytes).with_context(|| format!("could not write {}", target.display()))
}

fn png(tree: &usvg::Tree, size: u32) -> Result<Vec<u8>> {
    let mut image = tiny_skia::Pixmap::new(size, size).context("the icon size is zero")?;
    let drawn = tree.size();
    let scale = tiny_skia::Transform::from_scale(size as f32 / drawn.width(), size as f32 / drawn.height());
    resvg::render(tree, scale, &mut image.as_mut());
    image.encode_png().context("the icon could not be written as PNG")
}
