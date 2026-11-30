use std::{
    io::ErrorKind,
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    thread,
};

use futures::channel::oneshot;

#[allow(unsafe_code)]
mod decode;
#[allow(unsafe_code)]
mod output;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AlertSound {
    LiveListing,
    LiveTargetHit,
    Whisper,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AlertSoundError {
    MissingFile,
    UnreadableFile,
    FileTooLarge,
    Decode,
    Playback,
}

struct Pcm {
    rate: u32,
    channels: u16,
    samples: Vec<i16>,
}

impl AlertSound {
    pub const ALL: [Self; 3] = [Self::LiveListing, Self::LiveTargetHit, Self::Whisper];

    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Self::LiveListing => 0,
            Self::LiveTargetHit => 1,
            Self::Whisper => 2,
        }
    }

    /// Queues a notification, falling back to the built-in chime on file failure.
    pub fn play(self, path: Option<&str>, volume: u8) {
        if volume != 0 {
            enqueue(self, path, volume, None);
        }
    }

    /// Queues a preview and reports errors without substituting a different sound.
    /// A newer request may cancel the receiver before playback completes.
    pub fn preview(
        self,
        path: Option<&str>,
        volume: u8,
    ) -> oneshot::Receiver<Result<(), AlertSoundError>> {
        let (send, receive) = oneshot::channel();
        enqueue(self, path, volume, Some(send));
        receive
    }
}

type Reply = oneshot::Sender<Result<(), AlertSoundError>>;

struct Request {
    sound: AlertSound,
    path: Option<String>,
    volume: u8,
    generation: u64,
    reply: Option<Reply>,
}

struct Queue {
    running: bool,
    pending: Option<Request>,
}

static QUEUE: Mutex<Queue> = Mutex::new(Queue {
    running: false,
    pending: None,
});
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Cancels active and pending playback without starting a worker.
pub fn mute_alert_sound() {
    let mut queue = QUEUE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    GENERATION.fetch_add(1, Ordering::Relaxed);
    queue.pending = None;
}

fn enqueue(sound: AlertSound, path: Option<&str>, volume: u8, reply: Option<Reply>) {
    let mut queue = QUEUE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let generation = GENERATION.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    queue.pending = Some(Request {
        sound,
        path: path.map(str::to_owned),
        volume,
        generation,
        reply,
    });
    if !queue.running {
        queue.running = thread::Builder::new()
            .name("faustx-alert-sound".into())
            .spawn(run_queue)
            .is_ok();
        if !queue.running
            && let Some(reply) = queue.pending.take().and_then(|request| request.reply)
        {
            let _receiver_dropped = reply.send(Err(AlertSoundError::Playback));
        }
    }
}

fn run_queue() {
    loop {
        let request = {
            let mut queue = QUEUE
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some(request) = queue.pending.take() else {
                queue.running = false;
                return;
            };
            request
        };
        let cancelled = || GENERATION.load(Ordering::Relaxed) != request.generation;
        let result = if cancelled() {
            Ok(())
        } else {
            resolve(
                request.sound,
                request.path.as_deref(),
                request.reply.is_none(),
                cancelled,
            )
            .and_then(|mut pcm| {
                if request.volume == 0 || cancelled() {
                    return Ok(());
                }
                scale(&mut pcm.samples, request.volume);
                output::play(pcm, cancelled)
            })
        };
        if !cancelled()
            && let Some(reply) = request.reply
        {
            let _receiver_dropped = reply.send(result);
        }
    }
}

/// Checks existence and decodes the playable portion without opening an audio device.
///
/// # Errors
///
/// Returns a file or decoder error if the selected sound cannot be read.
pub fn validate_alert_sound(path: &Path) -> Result<(), AlertSoundError> {
    decode_file(path, || false).map(|_| ())
}

fn decode_file(path: &Path, cancelled: impl Fn() -> bool) -> Result<Pcm, AlertSoundError> {
    let metadata = path.metadata().map_err(|error| {
        if error.kind() == ErrorKind::NotFound {
            AlertSoundError::MissingFile
        } else {
            AlertSoundError::UnreadableFile
        }
    })?;
    if !metadata.is_file() {
        return Err(AlertSoundError::UnreadableFile);
    }
    if metadata.len() > 128 * 1024 * 1024 {
        return Err(AlertSoundError::FileTooLarge);
    }
    decode::read(path, cancelled).map_err(|_| AlertSoundError::Decode)
}

fn resolve(
    sound: AlertSound,
    path: Option<&str>,
    fallback: bool,
    cancelled: impl Fn() -> bool,
) -> Result<Pcm, AlertSoundError> {
    if let Some(path) = path {
        match decode_file(Path::new(path), cancelled) {
            Ok(pcm) => return Ok(pcm),
            Err(error) if !fallback => return Err(error),
            Err(_) => {}
        }
    }
    Ok(chime(sound))
}

fn scale(samples: &mut [i16], volume: u8) {
    if volume >= 100 {
        return;
    }
    // Square-law gain gives more travel to the quieter, commonly used part of the range.
    let gain = i32::from(volume).pow(2);
    for sample in samples {
        let scaled = i32::from(*sample) * gain;
        let rounded = (scaled + scaled.signum() * 5_000) / 10_000;
        *sample = i16::try_from(rounded).unwrap_or_default();
    }
}

const CHIME_RATE: u32 = 48_000;

fn chime(sound: AlertSound) -> Pcm {
    const FRAMES_PER_MS: u32 = CHIME_RATE / 1_000;
    let notes: &[(f32, u32, u32)] = match sound {
        AlertSound::LiveListing => &[(659.25, 0, 135), (880., 95, 170)],
        AlertSound::LiveTargetHit => &[(523.25, 0, 125), (659.25, 80, 155), (1046.5, 160, 205)],
        AlertSound::Whisper => &[(783.99, 0, 140), (587.33, 100, 185)],
    };
    let end = notes
        .iter()
        .map(|(_, start, length)| start + length)
        .max()
        .unwrap_or_default();
    let samples = (0..end * FRAMES_PER_MS)
        .map(|frame| {
            let mixed: f32 = notes
                .iter()
                .map(|&(hz, start, length)| {
                    note(frame, start * FRAMES_PER_MS, length * FRAMES_PER_MS, hz)
                })
                .sum();
            // Even three fully overlapping notes fit in the range of i16.
            #[allow(clippy::cast_possible_truncation)]
            let sample = (mixed * 5_000.).round() as i16;
            sample
        })
        .collect();
    Pcm {
        rate: CHIME_RATE,
        channels: 1,
        samples,
    }
}

#[allow(clippy::cast_precision_loss)] // All frame indices fit exactly in f32.
fn note(frame: u32, start: u32, length: u32, hz: f32) -> f32 {
    const ATTACK: u32 = CHIME_RATE / 100;
    let Some(age) = frame.checked_sub(start).filter(|&age| age < length) else {
        return 0.;
    };
    let fade_in = age.min(ATTACK) as f32 / ATTACK as f32;
    let fade_out = 1. - age as f32 / length as f32;
    let phase = std::f32::consts::TAU * hz * age as f32 / CHIME_RATE as f32;
    (phase.sin() + 0.15 * (2. * phase).sin()) * fade_in * fade_out.powi(2)
}

#[cfg(test)]
mod tests;
