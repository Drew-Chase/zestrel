//! WASAPI, where a program can listen to everything that a device plays.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::KernelStreaming::{SPEAKER_FRONT_LEFT, SPEAKER_FRONT_RIGHT, WAVE_FORMAT_EXTENSIBLE};
use windows::Win32::Media::Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, CreateEventW, WaitForSingleObject,
};
use windows::core::w;

use crate::{Fill, RATE, Sample, Take, lock};

/// What Windows keeps for us, in units of 100 ns. Much more only adds delay.
const LENGTH: i64 = 20 * 10_000;
const LONGEST_WAIT: u32 = 100;
/// How often to look whether the user chose other speakers.
const LOOK_EVERY: Duration = Duration::from_secs(1);

pub fn record(is_over: &AtomicBool, take: &Take) -> Result<()> {
    let _com = Com::new();
    let device = Device::open(AUDCLNT_STREAMFLAGS_LOOPBACK)?;
    let capture: IAudioCaptureClient = unsafe { device.client.GetService()? };
    device.run(is_over, || {
        unsafe {
            while capture.GetNextPacketSize()? > 0 {
                let (mut data, mut count, mut flags) = (std::ptr::null_mut(), 0, 0);
                capture.GetBuffer(&mut data, &mut count, &mut flags, None, None)?;
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                    lock(take)(&vec![[0.; 2]; count as usize]);
                } else if !data.is_null() {
                    lock(take)(std::slice::from_raw_parts(data.cast(), count as usize));
                }
                capture.ReleaseBuffer(count)?;
            }
        }
        Ok(())
    })
}

pub fn play(is_over: &AtomicBool, fill: &Fill) -> Result<()> {
    let _com = Com::new();
    let device = Device::open(0)?;
    let render: IAudioRenderClient = unsafe { device.client.GetService()? };
    let length = unsafe { device.client.GetBufferSize()? };
    device.run(is_over, || {
        unsafe {
            let count = length.saturating_sub(device.client.GetCurrentPadding()?);
            if count > 0 {
                let data = render.GetBuffer(count)?;
                lock(fill)(std::slice::from_raw_parts_mut(data.cast(), count as usize));
                render.ReleaseBuffer(count, 0)?;
            }
        }
        Ok(())
    })
}

/// The speakers that the user chose.
struct Device {
    devices: IMMDeviceEnumerator,
    id: String,
    client: IAudioClient,
    /// Windows signals it when there is something to do.
    event: Event,
}

impl Device {
    fn open(flags: u32) -> Result<Self> {
        unsafe {
            let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let device = devices
                .GetDefaultAudioEndpoint(eRender, eConsole)
                .context("this computer has no speakers")?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let flags = flags
                | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            client
                .Initialize(AUDCLNT_SHAREMODE_SHARED, flags, LENGTH, 0, &format().Format, None)
                .context("the speakers can't be used")?;
            let event = Event(CreateEventW(None, false, false, None)?);
            client.SetEventHandle(event.0)?;
            Ok(Self {
                id: id_of(&device)?,
                devices,
                client,
                event,
            })
        }
    }

    /// Returns without an error when the user chose others.
    fn run(&self, is_over: &AtomicBool, mut work: impl FnMut() -> Result<()>) -> Result<()> {
        let _hurry = Hurry::new();
        unsafe { self.client.Start()? };
        let mut looked = Instant::now();
        while !is_over.load(Ordering::Relaxed) {
            // While nothing is played, there is nothing to hear about either.
            let _ = unsafe { WaitForSingleObject(self.event.0, LONGEST_WAIT) } == WAIT_OBJECT_0;
            work()?;
            if looked.elapsed() > LOOK_EVERY {
                looked = Instant::now();
                let now = unsafe { self.devices.GetDefaultAudioEndpoint(eRender, eConsole)? };
                if id_of(&now)? != self.id {
                    break;
                }
            }
        }
        unsafe { self.client.Stop()? };
        Ok(())
    }
}

fn id_of(device: &IMMDevice) -> Result<String> {
    unsafe {
        let id = device.GetId()?;
        let text = id.to_string();
        CoTaskMemFree(Some(id.0.cast()));
        Ok(text?)
    }
}

/// Windows turns everything else into this.
fn format() -> WAVEFORMATEXTENSIBLE {
    let bytes = size_of::<Sample>() as u16;
    WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
            nChannels: 2,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * u32::from(bytes),
            nBlockAlign: bytes,
            wBitsPerSample: 32,
            cbSize: (size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>()) as u16,
        },
        Samples: WAVEFORMATEXTENSIBLE_0 {
            wValidBitsPerSample: 32,
        },
        dwChannelMask: SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT,
        SubFormat: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
    }
}

struct Com;

impl Com {
    fn new() -> Self {
        // Fails only if the thread uses it already, which is as good.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Self
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

struct Event(HANDLE);

impl Drop for Event {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Asks Windows to run this thread in time, also when a game keeps the computer busy.
struct Hurry(Option<HANDLE>);

impl Hurry {
    fn new() -> Self {
        let mut task = 0;
        Self(unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task) }.ok())
    }
}

impl Drop for Hurry {
    fn drop(&mut self) {
        if let Some(handle) = self.0 {
            let _ = unsafe { AvRevertMmThreadCharacteristics(handle) };
        }
    }
}
