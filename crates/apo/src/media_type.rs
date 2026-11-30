//! Format audio float32 proposé au moteur quand il demande un format que l'APO ne traite pas.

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
        // SAFETY: appel COM sur l'interface fournie ; f est local.
        unsafe { other.ok()?.GetUncompressedAudioFormat(&mut f)? };
        // AUDIOMEDIATYPE_EQUAL_FORMAT_TYPES | _DATA | _USER_DATA quand tout correspond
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
        // SAFETY: pointeur de sortie fourni par l'appelant.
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
