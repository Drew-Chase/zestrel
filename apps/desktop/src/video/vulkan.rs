use std::sync::Arc;

use anyhow::{Context, Result};
use gpui_kit::{ObjectFit, RenderImage, Styled, StyledImage, img};
use image::{Frame as ImageFrame, RgbaImage};
use tokio::sync::watch;
use zestrel_media::{Decoder, Gpu, ToMemory, VideoFormat};
use zestrel_net::Frame;

pub type Picture = Arc<RenderImage>;

pub fn draw(picture: &Picture) -> impl gpui_kit::IntoElement + use<> {
    // In the normal flow, a picture gets the height that suits its width, even if that is more than there is.
    img(picture.clone())
        .absolute()
        .inset_0()
        .size_full()
        .object_fit(ObjectFit::Contain)
}

pub struct Player {
    // Everything else goes before the graphics card does.
    decoder: Option<Decoder>,
    #[cfg(windows)]
    presenter: Option<(zestrel_media::Presenter, super::child_window::Handle)>,
    memory: Option<ToMemory>,
    gpu: Gpu,
    picture: watch::Sender<Option<Picture>>,
}

impl Player {
    pub fn new(
        picture: watch::Sender<Option<Picture>>,
        #[cfg(windows)] window: Option<super::child_window::Handle>,
    ) -> Result<Self> {
        let gpu = Gpu::for_showing()?;
        #[cfg(windows)]
        let presenter = window.and_then(|window| match window.presenter(&gpu) {
            Ok(presenter) => Some((presenter, window)),
            Err(error) => {
                tracing::warn!("videos take the long way: {error:#}");
                None
            }
        });
        Ok(Self {
            decoder: None,
            #[cfg(windows)]
            presenter,
            memory: None,
            gpu,
            picture,
        })
    }

    pub fn card(&self) -> String {
        self.gpu.name().to_owned()
    }

    pub fn show(&mut self, frame: &Frame, is_late: bool) -> Result<()> {
        let header = frame.header;
        let format = VideoFormat {
            width: header.width.into(),
            height: header.height.into(),
            fps: header.fps.into(),
        };
        if self.decoder.as_ref().is_none_or(|decoder| decoder.format() != format) {
            self.decoder = None;
            self.decoder = Some(Decoder::new(&self.gpu, format)?);
        }
        let decoder = self.decoder.as_mut().context("there is no decoder")?;
        decoder.decode(&frame.data)?;
        if !is_late {
            self.again();
        }
        Ok(())
    }

    /// Problems here have nothing to do with the video, so they are not worth a keyframe.
    pub fn again(&mut self) {
        if let Err(error) = self.draw() {
            tracing::warn!("a picture was not shown: {error:#}");
        }
    }

    fn draw(&mut self) -> Result<()> {
        let Some(picture) = self.decoder.as_ref().and_then(Decoder::last_picture) else {
            return Ok(());
        };
        #[cfg(windows)]
        if let Some((presenter, window)) = &mut self.presenter {
            return presenter.show(&picture, window.size());
        }
        if self.memory.is_none() {
            self.memory = Some(ToMemory::new(&self.gpu)?);
        }
        let memory = self.memory.as_mut().context("there is no memory")?;
        let (width, height) = picture.size();
        let pixels = memory.paint(&picture)?.to_vec();
        // The app wants the colors in this order too, in spite of the name.
        let pixels = RgbaImage::from_raw(width, height, pixels).context("the picture has the wrong size")?;
        self.picture
            .send_replace(Some(Arc::new(RenderImage::new([ImageFrame::new(pixels)]))));
        Ok(())
    }
}
