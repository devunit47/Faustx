use std::{os::windows::ffi::OsStrExt, path::Path, ptr, slice};

use windows::{
    Win32::{
        Foundation::E_FAIL,
        Media::MediaFoundation::{
            IMFMediaBuffer, IMFSourceReader, MF_ACCESSMODE_READ, MF_FILEFLAGS_NONE,
            MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND,
            MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_OPENMODE_FAIL_IF_NOT_EXIST,
            MF_SOURCE_READER_ALL_STREAMS, MF_SOURCE_READER_FIRST_AUDIO_STREAM,
            MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED, MF_SOURCE_READERF_ENDOFSTREAM,
            MF_SOURCE_READERF_ERROR, MF_VERSION, MFAudioFormat_PCM, MFCreateFile,
            MFCreateMediaType, MFCreateSourceReaderFromByteStream, MFMediaType_Audio,
            MFSTARTUP_LITE, MFShutdown, MFStartup,
        },
        System::Com::COINIT_MULTITHREADED,
    },
    core::{PCWSTR, Result},
};

use crate::com::ComApartment;

use super::Pcm;

pub(super) const MAX_SECONDS: usize = 12;
const ALL_STREAMS: u32 = u32::from_ne_bytes(MF_SOURCE_READER_ALL_STREAMS.0.to_ne_bytes());
const AUDIO_STREAM: u32 = u32::from_ne_bytes(MF_SOURCE_READER_FIRST_AUDIO_STREAM.0.to_ne_bytes());

pub(super) fn read(path: &Path, cancelled: impl Fn() -> bool) -> Result<Pcm> {
    let _apartment = ComApartment::initialize(COINIT_MULTITHREADED)?;
    let _platform = MediaFoundation::start()?;
    let path: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let reader = create_reader(&path)?;
    let format = Format::read(&reader)?;
    let mut pcm = Pcm {
        rate: format.rate,
        channels: format.channels,
        samples: Vec::new(),
    };
    let limit = format.rate as usize * usize::from(format.channels) * MAX_SECONDS;
    // Also bound reads through empty samples or stream ticks.
    for _ in 0..32_768 {
        if cancelled() {
            return Err(E_FAIL.into());
        }
        let mut sample = None;
        let mut flags = 0;
        // SAFETY: Synchronous reader, with live out parameters for its flags and sample.
        unsafe {
            reader.ReadSample(
                AUDIO_STREAM,
                0,
                None,
                Some(&raw mut flags),
                None,
                Some(&raw mut sample),
            )?;
        }
        if flagged(flags, MF_SOURCE_READERF_ERROR.0)
            || (flagged(flags, MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0)
                && Format::read(&reader)? != format)
        {
            return Err(E_FAIL.into());
        }
        if let Some(sample) = sample {
            // SAFETY: The sample is live, and the indices are within its buffer count.
            unsafe {
                for index in 0..sample.GetBufferCount()? {
                    let buffer = sample.GetBufferByIndex(index)?;
                    append_buffer(&buffer, format, &mut pcm.samples, limit)?;
                    if pcm.samples.len() == limit {
                        return Ok(pcm);
                    }
                }
            }
        }
        if flagged(flags, MF_SOURCE_READERF_ENDOFSTREAM.0) && !pcm.samples.is_empty() {
            return Ok(pcm);
        }
        if flagged(flags, MF_SOURCE_READERF_ENDOFSTREAM.0) {
            break;
        }
    }
    Err(E_FAIL.into())
}

fn flagged(flags: u32, flag: i32) -> bool {
    flags & u32::from_ne_bytes(flag.to_ne_bytes()) != 0
}

fn create_reader(path: &[u16]) -> Result<IMFSourceReader> {
    // SAFETY: COM and MF are initialized, the path is NUL-terminated and remains alive,
    // and SetCurrentMediaType takes a live, configured media type.
    unsafe {
        let file = MFCreateFile(
            MF_ACCESSMODE_READ,
            MF_OPENMODE_FAIL_IF_NOT_EXIST,
            MF_FILEFLAGS_NONE,
            PCWSTR(path.as_ptr()),
        )?;
        let reader = MFCreateSourceReaderFromByteStream(&file, None)?;
        reader.SetStreamSelection(ALL_STREAMS, false)?;
        reader.SetStreamSelection(AUDIO_STREAM, true)?;
        let output = MFCreateMediaType()?;
        output.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        output.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
        reader.SetCurrentMediaType(AUDIO_STREAM, None, &output)?;
        Ok(reader)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Format {
    rate: u32,
    channels: u16,
    sample_bytes: usize,
}

impl Format {
    fn read(reader: &IMFSourceReader) -> Result<Self> {
        // SAFETY: The reader and current media type are live, with static attribute keys.
        let (rate, channels, bits) = unsafe {
            let media_type = reader.GetCurrentMediaType(AUDIO_STREAM)?;
            if media_type.GetGUID(&MF_MT_SUBTYPE)? != MFAudioFormat_PCM {
                return Err(E_FAIL.into());
            }
            (
                media_type.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?,
                media_type.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)?,
                media_type.GetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE)?,
            )
        };
        if !(1..=192_000).contains(&rate)
            || !matches!(channels, 1 | 2)
            || !matches!(bits, 8 | 16 | 24 | 32)
        {
            return Err(E_FAIL.into());
        }
        Ok(Self {
            rate,
            channels: u16::try_from(channels).map_err(|_| E_FAIL)?,
            sample_bytes: (bits / 8) as usize,
        })
    }
}

fn append_buffer(
    buffer: &IMFMediaBuffer,
    format: Format,
    samples: &mut Vec<i16>,
    limit: usize,
) -> Result<()> {
    let mut address = ptr::null_mut();
    let mut length = 0;
    // SAFETY: Both out pointers live for the call and the buffer is locked until Unlock below.
    unsafe { buffer.Lock(&raw mut address, None, Some(&raw mut length))? };
    let frame_bytes = format.sample_bytes * usize::from(format.channels);
    let length = length as usize;
    let result = if length == 0 {
        Ok(())
    } else if address.is_null() || !length.is_multiple_of(frame_bytes) {
        Err(E_FAIL.into())
    } else {
        let count = (length / format.sample_bytes).min(limit - samples.len());
        // SAFETY: The media buffer reports a live allocation of at least length bytes while
        // locked. Only the aligned PCM prefix that fits the remaining playback budget is read.
        let prefix = unsafe { slice::from_raw_parts(address, count * format.sample_bytes) };
        samples.extend(prefix.chunks_exact(format.sample_bytes).map(|sample| {
            if let [byte] = *sample {
                (i16::from(byte) - 128) << 8
            } else {
                i16::from_le_bytes([sample[sample.len() - 2], sample[sample.len() - 1]])
            }
        }));
        Ok(())
    };
    // SAFETY: There is exactly one matching Lock on this buffer.
    let unlock = unsafe { buffer.Unlock() };
    result.and(unlock)
}

struct MediaFoundation;

impl MediaFoundation {
    fn start() -> Result<Self> {
        // SAFETY: Called on our COM worker, and paired with MFShutdown after all MF objects drop.
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE)? };
        Ok(Self)
    }
}

impl Drop for MediaFoundation {
    fn drop(&mut self) {
        // SAFETY: This guard owns one successful MFStartup on this thread.
        drop(unsafe { MFShutdown() });
    }
}
