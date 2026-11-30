use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

use super::{AlertSound, AlertSoundError, chime, decode::MAX_SECONDS, decode_file, resolve, scale};

#[test]
fn chimes_are_distinct_short_and_faded() {
    let [listing, target, whisper] = AlertSound::ALL.map(chime);
    for pcm in [&listing, &target, &whisper] {
        assert_eq!(pcm.rate, 48_000);
        assert_eq!(pcm.channels, 1);
        assert!(pcm.samples.len() < pcm.rate as usize / 2);
        assert_eq!(pcm.samples.first(), Some(&0));
        assert_eq!(pcm.samples.last(), Some(&0));
        assert!(
            pcm.samples
                .iter()
                .any(|sample| sample.unsigned_abs() > 1_000)
        );
        assert!(
            pcm.samples
                .iter()
                .all(|sample| sample.unsigned_abs() < 16_000)
        );
    }
    assert_ne!(listing.samples, target.samples);
    assert_ne!(target.samples, whisper.samples);
    assert_ne!(whisper.samples, listing.samples);
}

#[test]
fn gain_preserves_the_peak_and_sign_and_mutes_exactly() {
    let original = [i16::MIN, -4_000, 0, 4_000, i16::MAX];
    let mut samples = original;
    scale(&mut samples, 100);
    assert_eq!(samples, original);
    scale(&mut samples, 50);
    assert_eq!(samples, [-8192, -1000, 0, 1000, 8192]);
    scale(&mut samples, 0);
    assert_eq!(samples, [0; 5]);
}

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> io::Result<Self> {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let index = COUNTER.fetch_add(1, Ordering::Relaxed);
        let mut path = std::env::temp_dir();
        path.push(format!("faustx-audio-{}-{index}.wav", std::process::id()));
        fs::File::create_new(&path)?;
        Ok(Self(path))
    }

    fn write_pcm(&self, frames: usize) -> io::Result<()> {
        let mut file = io::BufWriter::new(fs::File::create(&self.0)?);
        let bytes = u32::try_from(frames * 2).map_err(io::Error::other)?;
        file.write_all(b"RIFF")?;
        file.write_all(&(36 + bytes).to_le_bytes())?;
        file.write_all(b"WAVEfmt ")?;
        file.write_all(&16u32.to_le_bytes())?;
        file.write_all(&[1, 0, 1, 0])?; // PCM, mono.
        file.write_all(&8_000u32.to_le_bytes())?;
        file.write_all(&16_000u32.to_le_bytes())?;
        file.write_all(&[2, 0, 16, 0])?;
        file.write_all(b"data")?;
        file.write_all(&bytes.to_le_bytes())?;
        for _ in 0..frames {
            file.write_all(&(-1_234i16).to_le_bytes())?;
        }
        file.flush()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        drop(fs::remove_file(&self.0));
    }
}

#[test]
fn media_foundation_reads_and_caps_pcm_without_a_device() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let limit = 8_000 * MAX_SECONDS;
    for (frames, expected) in [(1_600, 1_600), (limit + 8_000, limit)] {
        fixture.write_pcm(frames)?;
        let pcm = decode_file(&fixture.0, || false)
            .map_err(|err| io::Error::other(format!("{err:?}")))?;
        assert_eq!(pcm.rate, 8_000);
        assert_eq!(pcm.channels, 1);
        assert_eq!(pcm.samples.len(), expected);
        assert!(pcm.samples.iter().all(|&sample| sample == -1_234));
    }
    Ok(())
}

#[test]
fn missing_and_invalid_files_fall_back_only_for_notifications() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fs::write(&fixture.0, b"not a wave file")?;
    let missing = fixture.0.with_extension("missing");
    let sound = AlertSound::Whisper;
    for (path, expected) in [
        (&fixture.0, AlertSoundError::Decode),
        (&missing, AlertSoundError::MissingFile),
    ] {
        let path = path.to_string_lossy();
        assert_eq!(
            resolve(sound, Some(&path), false, || false).err(),
            Some(expected)
        );
        let fallback = resolve(sound, Some(&path), true, || false)
            .map_err(|err| io::Error::other(format!("{err:?}")))?;
        assert_eq!(fallback.samples, chime(sound).samples);
    }
    fs::OpenOptions::new()
        .write(true)
        .open(&fixture.0)?
        .set_len(128 * 1024 * 1024 + 1)?;
    assert_eq!(
        decode_file(Path::new(&fixture.0), || false).err(),
        Some(AlertSoundError::FileTooLarge)
    );
    Ok(())
}
