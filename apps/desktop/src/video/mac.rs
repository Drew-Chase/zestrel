use anyhow::Result;
use gpui_kit::{ObjectFit, Styled, surface};
use objc2_core_foundation::CFRetained;
use objc2_core_video::CVPixelBuffer;
use tokio::sync::watch;
use zestrel_media::{Decoder, VideoFormat};
use zestrel_net::Frame;

#[derive(Clone)]
pub struct Picture(CFRetained<CVPixelBuffer>);

// Core Video's pictures may be used and let go on any thread. Nobody writes to them after decoding.
unsafe impl Send for Picture {}
unsafe impl Sync for Picture {}

pub fn draw(picture: &Picture) -> impl gpui_kit::IntoElement + use<> {
    surface(picture.0.clone()).size_full().object_fit(ObjectFit::Contain)
}

pub struct Player {
    decoder: Decoder,
    picture: watch::Sender<Option<Picture>>,
    last: Option<u32>,
}

impl Player {
    pub fn new(picture: watch::Sender<Option<Picture>>) -> Result<Self> {
        Ok(Self {
            decoder: Decoder::new()?,
            picture,
            last: None,
        })
    }

    pub fn show(&mut self, frame: &Frame, is_late: bool) -> Result<()> {
        let header = frame.header;
        let format = VideoFormat {
            width: header.width.into(),
            height: header.height.into(),
            fps: header.fps.into(),
        };
        let follows = self.last.replace(header.id) == header.id.checked_sub(1);
        let picture = self.decoder.decode(&frame.data, format, follows)?;
        if !is_late {
            self.picture.send_replace(Some(Picture(picture)));
        }
        Ok(())
    }

    /// The app draws the picture again by itself.
    pub fn again(&mut self) {}

    pub fn card(&self) -> String {
        "Apple".to_owned()
    }
}
