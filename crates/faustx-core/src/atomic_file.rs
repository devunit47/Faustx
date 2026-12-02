pub use faustx_data::atomic_file::write;

use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;

pub(crate) fn lock(path: &Path) -> io::Result<File> {
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_extension("lock"))?;
    lock.lock()?;
    Ok(lock)
}
