use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

/// Writes a sibling temporary file and atomically replaces the destination.
///
/// # Errors
/// Returns an I/O error if the temporary file cannot be written or moved into place.
pub fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_at(path, bytes, None)
}

pub(crate) fn write_at(
    path: &Path,
    bytes: &[u8],
    modified: Option<std::time::SystemTime>,
) -> io::Result<()> {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);

    let (temporary, mut file) = loop {
        let number = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let temporary = path.with_file_name(format!(".faustx-{}-{number}.tmp", std::process::id()));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(file) => break (temporary, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    };
    let written = file.write_all(bytes).and_then(|()| {
        if let Some(time) = modified {
            file.set_modified(time)?;
        }
        file.sync_all()
    });
    drop(file);
    let result = written.and_then(|()| fs::rename(&temporary, path));
    if result.is_err() {
        drop(fs::remove_file(&temporary));
    }
    result
}
