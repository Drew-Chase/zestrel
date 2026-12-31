//! Captures, encodes, decodes and shows the screen. Frames stay on the GPU all the way.
//! Encoding, decoding and drawing go through Vulkan on Windows and Linux. Capturing works on Windows, and on
//! Linux with Wayland desktops that offer `ext-image-copy-capture`, such as Hyprland, or a stream of PipeWire.

#[cfg(target_os = "macos")]
mod apple;
mod changes;
#[cfg(test)]
mod sample;
mod units;
#[cfg(target_os = "macos")]
pub use apple::Decoder;
#[cfg(not(target_os = "macos"))]
mod vulkan;
#[cfg(not(target_os = "macos"))]
pub use vulkan::{Decoder, Encoder, Gpu, Image, Picture, Presenter, ToMemory};
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::*;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

pub use changes::{Area, Changes};

/// What a video stream looks like. H.264 needs even sizes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoFormat {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

/// The largest picture every hardware encoder takes for H.264.
const LARGEST: u32 = 4096;

impl VideoFormat {
    /// The closest format to a screen of this size.
    pub fn fitting(width: u32, height: u32, fps: u32) -> Self {
        let longest = width.max(height).max(1);
        let fit = |side: u32| {
            let side = match longest > LARGEST {
                true => (u64::from(side) * u64::from(LARGEST) / u64::from(longest)) as u32,
                false => side,
            };
            (side & !1).max(2)
        };
        Self {
            width: fit(width),
            height: fit(height),
            fps,
        }
    }
}

/// Where a video goes in a window so all of it shows undistorted: left, top, width and height.
pub fn placed(video: (u32, u32), window: (u32, u32)) -> (u32, u32, u32, u32) {
    let [video_width, video_height, width, height] =
        [video.0, video.1, window.0, window.1].map(|side| u64::from(side.max(1)));
    let (wide, high) = match video_width * height > width * video_height {
        true => (width, (width * video_height / video_width).max(1)),
        false => ((height * video_width / video_height).max(1), height),
    };
    let numbers = [(width - wide) / 2, (height - high) / 2, wide, high].map(|number| number as u32);
    (numbers[0], numbers[1], numbers[2], numbers[3])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_suit_the_encoder() {
        let size = |width, height| {
            let format = VideoFormat::fitting(width, height, 60);
            (format.width, format.height)
        };
        assert_eq!(size(1920, 1080), (1920, 1080));
        assert_eq!(size(1367, 769), (1366, 768));
        assert_eq!(size(5120, 1440), (4096, 1152));
        assert_eq!(size(0, 0), (2, 2));
    }

    #[test]
    fn videos_keep_their_shape() {
        assert_eq!(placed((1920, 1080), (960, 540)), (0, 0, 960, 540));
        assert_eq!(placed((1920, 1080), (1000, 1000)), (0, 219, 1000, 562));
        assert_eq!(placed((1000, 1000), (1920, 1080)), (420, 0, 1080, 1080));
        assert_eq!(placed((1920, 1080), (0, 0)), (0, 0, 1, 1));
    }
}
