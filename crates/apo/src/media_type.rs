//! Float32 audio format offered to the engine when it asks for a format the APO does not handle.

use std::cell::UnsafeCell;

use windows::core::{implement, Ref, BOOL};
use windows::Win32::Media::Audio::Apo::{IAudioMediaType, IAudioMediaType_Impl, UNCOMPRESSEDAUDIOFORMAT};
use windows::Win32::Media::Audio::WAVEFORMATEX;
use windows::Win32::Media::Multimedia::{KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT};
use windows_core::Result;

#[implement(IAudioMediaType)]
pub struct FloatFormat {
    wfx: UnsafeCell<WAVEFORMATEX>,
    channels: u32,
    rate: f32,
    channel_mask: u32,
}

impl FloatFormat {
    pub fn create(channels: u32, rate: f32, channel_mask: u32) -> IAudioMediaType {
        let wfx = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_IEEE_FLOAT as u16,
            nChannels: channels as u16,
            nSamplesPerSec: rate as u32,
            nAvgBytesPerSec: rate as u32 * channels * 4,
            nBlockAlign: (channels * 4) as u16,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        FloatFormat { wfx: UnsafeCell::new(wfx), channels, rate, channel_mask }.into()
    }
}

impl IAudioMediaType_Impl for FloatFormat_Impl {
    fn IsCompressedFormat(&self) -> Result<BOOL> {
        Ok(false.into())
    }

    fn IsEqual(&self, other: Ref<IAudioMediaType>) -> Result<u32> {
        let mut f = UNCOMPRESSEDAUDIOFORMAT::default();
        // SAFETY: COM call on the supplied interface; f is local.
        unsafe { other.ok()?.GetUncompressedAudioFormat(&mut f)? };
        // AUDIOMEDIATYPE_EQUAL_FORMAT_TYPES | _DATA | _USER_DATA when everything matches
        let same = f.guidFormatType == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
            && f.dwSamplesPerFrame == self.channels
            && f.dwBytesPerSampleContainer == 4
            && f.fFramesPerSecond == self.rate;
        Ok(if same { 0x7 } else { 0x1 })
    }

    fn GetAudioFormat(&self) -> *mut WAVEFORMATEX {
        self.wfx.get()
    }

    fn GetUncompressedAudioFormat(&self, out: *mut UNCOMPRESSEDAUDIOFORMAT) -> Result<()> {
        // SAFETY: output pointer supplied by the caller.
        unsafe {
            *out = UNCOMPRESSEDAUDIOFORMAT {
                guidFormatType: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
                dwSamplesPerFrame: self.channels,
                dwBytesPerSampleContainer: 4,
                dwValidBitsPerSample: 32,
                fFramesPerSecond: self.rate,
                dwChannelMask: self.channel_mask,
            };
        }
        Ok(())
    }
}
