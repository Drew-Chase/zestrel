//! Decodes video on Macs, with the hardware that Apple's own programs use.

use std::ffi::c_void;
use std::ptr::{NonNull, null, null_mut};
use std::sync::{Mutex, PoisonError};

use anyhow::{Context, Result, bail, ensure};
use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType, Type};
use objc2_core_media::*;
use objc2_core_video::*;
use objc2_video_toolbox::*;

use crate::VideoFormat;
use crate::units::units;

const KEYFRAME: u8 = 5;
const SEQUENCE: u8 = 7;
const PICTURES: u8 = 8;

/// Turns H.264 from a Zestrel encoder back into pictures.
pub struct Decoder {
    /// Where the system puts a decoded picture.
    result: Box<Mutex<Option<Decoded>>>,
    stream: Option<Stream>,
    /// Decoded pictures have the colors of television. The app's drawing code expects older ones.
    recolor: CFRetained<VTPixelTransferSession>,
    has_reference: bool,
}

struct Decoded(CFRetained<CVPixelBuffer>);

// Core Video's pictures may be used and let go on any thread.
unsafe impl Send for Decoded {}

/// What belongs to one kind of video.
struct Stream {
    sequence: Vec<u8>,
    pictures: Vec<u8>,
    description: CFRetained<CMFormatDescription>,
    session: CFRetained<VTDecompressionSession>,
    /// Reuses the memory of pictures that aren't shown any more.
    pool: CFRetained<CVPixelBufferPool>,
}

impl Drop for Stream {
    fn drop(&mut self) {
        unsafe { self.session.invalidate() };
    }
}

fn check(status: i32, what: &str) -> Result<()> {
    ensure!(status == 0, "{what} failed with {status}");
    Ok(())
}

/// The system hands over what it made, or nothing after an error.
unsafe fn made<T: Type>(new: *mut T) -> Result<CFRetained<T>> {
    let new = NonNull::new(new).context("the system made nothing")?;
    Ok(unsafe { CFRetained::from_raw(new) })
}

unsafe extern "C-unwind" fn keep(
    result: *mut c_void,
    _: *mut c_void,
    status: i32,
    _: VTDecodeInfoFlags,
    picture: *mut CVImageBuffer,
    _: CMTime,
    _: CMTime,
) {
    // The decoder outlives its session, and with it this pointer.
    let result = unsafe { &*result.cast::<Mutex<Option<Decoded>>>() };
    let picture = NonNull::new(picture).filter(|_| status == 0);
    let picture = picture.map(|picture| Decoded(unsafe { CFRetained::retain(picture) }));
    *result.lock().unwrap_or_else(PoisonError::into_inner) = picture;
}

impl Decoder {
    pub fn new() -> Result<Self> {
        let mut recolor = null_mut();
        let recolor = unsafe {
            check(
                VTPixelTransferSession::create(None, NonNull::from(&mut recolor)),
                "converting colors",
            )?;
            made(recolor)?
        };
        let settings = unsafe {
            [
                (
                    kVTPixelTransferPropertyKey_DestinationYCbCrMatrix,
                    kCVImageBufferYCbCrMatrix_ITU_R_601_4,
                ),
                (
                    kVTPixelTransferPropertyKey_DestinationColorPrimaries,
                    kCVImageBufferColorPrimaries_ITU_R_709_2,
                ),
            ]
        };
        for (name, value) in settings {
            let session: &CFType = recolor.as_ref();
            check(
                unsafe { VTSessionSetProperty(session, name, Some(value.as_ref())) },
                "choosing colors",
            )?;
        }
        Ok(Self {
            result: Box::default(),
            stream: None,
            recolor,
            has_reference: false,
        })
    }

    /// `data` has to hold exactly one picture. `follows` says whether the one right before was given to this decoder
    /// too. After an error, only a keyframe helps.
    pub fn decode(&mut self, data: &[u8], format: VideoFormat, follows: bool) -> Result<CFRetained<CVPixelBuffer>> {
        let had_reference = std::mem::take(&mut self.has_reference);
        let (mut sequence, mut pictures, mut is_keyframe) = (None, None, false);
        // The system wants each unit's length instead of a start code.
        let mut slices = Vec::with_capacity(data.len() + 64);
        for unit in units(data) {
            match unit.first().map(|first| first & 0x1F) {
                Some(SEQUENCE) => sequence = Some(unit),
                Some(PICTURES) => pictures = Some(unit),
                Some(kind @ 1..=KEYFRAME) => {
                    is_keyframe |= kind == KEYFRAME;
                    slices.extend(u32::try_from(unit.len())?.to_be_bytes());
                    slices.extend_from_slice(unit);
                }
                _ => {}
            }
        }
        ensure!(!slices.is_empty(), "there is no picture");
        ensure!(is_keyframe || (follows && had_reference), "a picture is missing");
        if let (Some(sequence), Some(pictures)) = (sequence, pictures) {
            let is_known = |stream: &Stream| stream.sequence == sequence && stream.pictures == pictures;
            if !self.stream.as_ref().is_some_and(is_known) {
                self.stream = None;
                self.stream = Some(self.open(sequence, pictures, format)?);
            }
        }
        let stream = self.stream.as_ref().context("the video has no description")?;
        self.lock().take();
        unsafe {
            let sample = sample(&stream.description, &slices)?;
            // Waits for the picture, because nothing else was asked for.
            let status = stream
                .session
                .decode_frame(&sample, VTDecodeFrameFlags(0), null_mut(), null_mut());
            check(status, "decoding")?;
            check(stream.session.wait_for_asynchronous_frames(), "decoding")?;
        }
        let Some(Decoded(picture)) = self.lock().take() else {
            bail!("the picture can't be decoded");
        };
        let size = (CVPixelBufferGetWidth(&picture), CVPixelBufferGetHeight(&picture));
        ensure!(
            size == (format.width as usize, format.height as usize),
            "the picture has the wrong size"
        );
        let mut shown = null_mut();
        let shown = unsafe {
            check(
                CVPixelBufferPool::create_pixel_buffer(None, &stream.pool, NonNull::from(&mut shown)),
                "making a picture",
            )?;
            made(shown)?
        };
        check(
            unsafe { self.recolor.transfer_image(&picture, &shown) },
            "converting colors",
        )?;
        self.has_reference = true;
        Ok(shown)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Decoded>> {
        self.result.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn open(&self, sequence: &[u8], pictures: &[u8], format: VideoFormat) -> Result<Stream> {
        let sizes = [sequence.len(), pictures.len()];
        let starts = [sequence, pictures].map(|unit| NonNull::from(unit).cast::<u8>());
        let mut description = null();
        let number = |number: i32| CFNumber::new_i32(number);
        unsafe {
            let status = CMVideoFormatDescriptionCreateFromH264ParameterSets(
                None,
                2,
                NonNull::from(&starts).cast(),
                NonNull::from(&sizes).cast(),
                4,
                NonNull::from(&mut description),
            );
            check(status, "reading the video's description")?;
            let description = made(description.cast_mut())?;

            let native = attributes(&[(
                kCVPixelBufferPixelFormatTypeKey,
                &number(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange as i32),
            )]);
            let callback = VTDecompressionOutputCallbackRecord {
                decompressionOutputCallback: Some(keep),
                decompressionOutputRefCon: std::ptr::from_ref(&*self.result).cast_mut().cast(),
            };
            let mut session = null_mut();
            let status = VTDecompressionSession::create(
                None,
                &description,
                None,
                Some(native.as_opaque()),
                &callback,
                NonNull::from(&mut session),
            );
            check(status, "starting the decoder")?;
            let session = made(session)?;
            // Not every decoder knows it.
            let _ = VTSessionSetProperty(
                session.as_ref(),
                kVTDecompressionPropertyKey_RealTime,
                Some(CFBoolean::new(true).as_ref()),
            );

            // The only kind of picture that the app's drawing code takes.
            let anywhere = CFDictionary::<CFString, CFType>::from_slices(&[], &[]);
            let shown = attributes(&[
                (
                    kCVPixelBufferPixelFormatTypeKey,
                    &number(kCVPixelFormatType_420YpCbCr8BiPlanarFullRange as i32),
                ),
                (kCVPixelBufferWidthKey, &number(format.width as i32)),
                (kCVPixelBufferHeightKey, &number(format.height as i32)),
                (kCVPixelBufferMetalCompatibilityKey, CFBoolean::new(true).as_ref()),
                (kCVPixelBufferIOSurfacePropertiesKey, anywhere.as_opaque().as_ref()),
            ]);
            let mut pool = null_mut();
            let status = CVPixelBufferPool::create(None, None, Some(shown.as_opaque()), NonNull::from(&mut pool));
            check(status, "making room for pictures")?;
            Ok(Stream {
                sequence: sequence.to_vec(),
                pictures: pictures.to_vec(),
                description,
                session,
                pool: made(pool)?,
            })
        }
    }
}

fn attributes(list: &[(&CFString, &CFType)]) -> CFRetained<CFDictionary<CFString, CFType>> {
    let (names, values): (Vec<_>, Vec<_>) = list.iter().copied().unzip();
    CFDictionary::from_slices(&names, &values)
}

/// Copies the data, because the system may keep it.
unsafe fn sample(description: &CMFormatDescription, data: &[u8]) -> Result<CFRetained<CMSampleBuffer>> {
    let (mut block, mut sample) = (null_mut(), null_mut());
    unsafe {
        let status = CMBlockBuffer::create_with_memory_block(
            None,
            null_mut(),
            data.len(),
            None,
            null(),
            0,
            data.len(),
            kCMBlockBufferAssureMemoryNowFlag,
            NonNull::from(&mut block),
        );
        check(status, "making room for the video")?;
        let block = made(block)?;
        let status = CMBlockBuffer::replace_data_bytes(NonNull::from(data).cast(), &block, 0, data.len());
        check(status, "copying the video")?;
        let status = CMSampleBuffer::create_ready(
            None,
            Some(&block),
            Some(description),
            1,
            0,
            null(),
            1,
            &data.len(),
            NonNull::from(&mut sample),
        );
        check(status, "describing the video")?;
        made(sample)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample;

    /// Reads a color like the app's drawing code does.
    fn color(picture: &CVPixelBuffer, x: u32, y: u32) -> [u8; 3] {
        let plane = |index: usize, x: usize, y: usize| unsafe {
            let start = CVPixelBufferGetBaseAddressOfPlane(picture, index).cast::<u8>();
            f32::from(*start.add(y * CVPixelBufferGetBytesPerRowOfPlane(picture, index) + x))
        };
        let (x, y) = (x as usize, y as usize);
        let light = plane(0, x, y);
        let blue = plane(1, x / 2 * 2, y / 2) - 128.;
        let red = plane(1, x / 2 * 2 + 1, y / 2) - 128.;
        let result = [
            light + 1.772 * blue,
            light - 0.3441 * blue - 0.7141 * red,
            light + 1.402 * red,
        ];
        result.map(|color| color.round().clamp(0., 255.) as u8)
    }

    #[test]
    fn the_sample_looks_right() {
        let mut decoder = Decoder::new().unwrap();
        assert_eq!(sample::pictures().count() as u32, sample::COUNT);
        let mut last = None;
        for (step, data) in (0..).zip(sample::pictures()) {
            let picture = decoder.decode(data, sample::FORMAT, true).unwrap();
            unsafe {
                assert_eq!(CVPixelBufferLockBaseAddress(&picture, CVPixelBufferLockFlags(1)), 0);
                sample::check(step, |x, y| color(&picture, x, y));
                CVPixelBufferUnlockBaseAddress(&picture, CVPixelBufferLockFlags(1));
            }
            last = Some(data);
        }
        // After a gap only a keyframe helps.
        assert!(decoder.decode(last.unwrap(), sample::FORMAT, false).is_err());
        assert!(decoder.decode(last.unwrap(), sample::FORMAT, true).is_err());
        let first = sample::pictures().next().unwrap();
        assert!(decoder.decode(first, sample::FORMAT, false).is_ok());
    }
}
