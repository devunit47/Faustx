use std::time::{Duration, Instant};

use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
        Media::{
            Audio::{
                CALLBACK_FUNCTION, HWAVEOUT, WAVE_MAPPER, WAVEFORMATEX, WAVEHDR, waveOutClose,
                waveOutOpen, waveOutPrepareHeader, waveOutReset, waveOutUnprepareHeader,
                waveOutWrite,
            },
            MM_WOM_DONE,
        },
        System::Threading::{CreateEventW, SetEvent, WaitForSingleObject},
    },
    core::{PCWSTR, PSTR},
};

use super::{AlertSoundError, Pcm};

#[allow(clippy::cast_possible_truncation)] // WAVEHDR is under 64 bytes on all supported targets.
const HEADER_BYTES: u32 = size_of::<WAVEHDR>() as u32;

pub(super) fn play(mut pcm: Pcm, cancelled: impl Fn() -> bool) -> Result<(), AlertSoundError> {
    const SAMPLE_BYTES: u16 = 2;
    if cancelled() {
        return Ok(());
    }
    let frame_bytes = pcm.channels * SAMPLE_BYTES;
    let format = WAVEFORMATEX {
        wFormatTag: 1, // WAVE_FORMAT_PCM
        nChannels: pcm.channels,
        nSamplesPerSec: pcm.rate,
        nAvgBytesPerSec: pcm.rate * u32::from(frame_bytes),
        nBlockAlign: frame_bytes,
        wBitsPerSample: 16,
        cbSize: 0,
    };
    let length = pcm.samples.len() * usize::from(SAMPLE_BYTES);
    let mut header = Box::new(WAVEHDR {
        lpData: PSTR(pcm.samples.as_mut_ptr().cast()),
        dwBufferLength: u32::try_from(length).map_err(|_| AlertSoundError::Playback)?,
        ..WAVEHDR::default()
    });
    let done = Event::new()?;
    let mut device = HWAVEOUT::default();
    // SAFETY: The format and out parameter live through open. The callback context stays
    // alive until close, and the callback only signals completion for this device.
    check(unsafe {
        waveOutOpen(
            Some(&raw mut device),
            WAVE_MAPPER,
            &raw const format,
            Some(completed as *const () as usize),
            Some(done.0.0.addr()),
            CALLBACK_FUNCTION,
        )
    })?;
    let header_ptr = &raw mut *header;
    // SAFETY: The header and PCM allocation are stable until unprepare or successful close.
    let prepared = unsafe { waveOutPrepareHeader(device, header_ptr, HEADER_BYTES) } == 0;
    let result = if prepared {
        // SAFETY: The preparation succeeded on this device for the same stable header.
        let written = unsafe { waveOutWrite(device, header_ptr, HEADER_BYTES) };
        check(written).and_then(|()| {
            let maximum = Duration::from_secs(super::decode::MAX_SECONDS as u64 + 2);
            done.wait(maximum, cancelled)
        })
    } else {
        Err(AlertSoundError::Playback)
    };
    // SAFETY: The device is open and owned by this worker. Reset returns any queued data
    // before unprepare. Close ends callbacks before we release their event.
    let (unprepared, closed) = unsafe {
        let unprepared = if prepared {
            let _reset_status = waveOutReset(device);
            waveOutUnprepareHeader(device, header_ptr, HEADER_BYTES)
        } else {
            0
        };
        (unprepared, waveOutClose(device))
    };
    if closed != 0 {
        // A driver that refuses to close may still reference the event or the queued buffer.
        std::mem::forget(done);
        if unprepared != 0 {
            std::mem::forget(header);
            std::mem::forget(pcm);
        }
    }
    result.and(check(unprepared)).and(check(closed))
}

fn check(status: u32) -> Result<(), AlertSoundError> {
    if status == 0 {
        Ok(())
    } else {
        Err(AlertSoundError::Playback)
    }
}

struct Event(HANDLE);

impl Event {
    fn new() -> Result<Self, AlertSoundError> {
        // SAFETY: No security attributes or shared name. The worker owns the returned handle.
        unsafe { CreateEventW(None, false, false, PCWSTR::null()) }
            .map(Self)
            .map_err(|_| AlertSoundError::Playback)
    }

    fn wait(&self, maximum: Duration, cancelled: impl Fn() -> bool) -> Result<(), AlertSoundError> {
        let start = Instant::now();
        while !cancelled() && start.elapsed() < maximum {
            // SAFETY: The handle belongs to this Event and remains open.
            match unsafe { WaitForSingleObject(self.0, 15) } {
                WAIT_OBJECT_0 => return Ok(()),
                WAIT_TIMEOUT => {}
                _ => return Err(AlertSoundError::Playback),
            }
        }
        if cancelled() {
            Ok(())
        } else {
            Err(AlertSoundError::Playback)
        }
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: The handle was created by this guard and is no longer used by the driver.
        drop(unsafe { CloseHandle(self.0) });
    }
}

extern "system" fn completed(_: HWAVEOUT, message: u32, event: usize, _: usize, _: usize) {
    if message == MM_WOM_DONE {
        // SAFETY: waveOutOpen passed a valid event kept alive through close. SetEvent is
        // permitted in a waveOut callback and does not call back into the audio driver.
        drop(unsafe { SetEvent(HANDLE(std::ptr::without_provenance_mut(event))) });
    }
}
