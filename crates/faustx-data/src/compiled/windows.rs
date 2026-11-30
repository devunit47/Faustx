use std::{
    fs::{File, OpenOptions},
    io,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
};

use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE},
        Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ},
        System::Memory::{
            CreateFileMappingW, FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
            PAGE_READONLY, UnmapViewOfFile,
        },
    },
    core::PCWSTR,
};

#[derive(Debug)]
pub(super) struct Mapping {
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    len: usize,
    // Keep the share mode active until the view is unmapped. Atomic replacements
    // publish a different file object, leaving this one readable.
    _file: File,
}

// SAFETY: The view is read-only, belongs to this value, and unmapping does not
// require the creating thread. The file stays open with write sharing denied.
unsafe impl Send for Mapping {}
// SAFETY: Shared references expose only immutable bytes. The view is unmapped
// only after the last borrow ends and the owning value is dropped.
unsafe impl Sync for Mapping {}

impl Mapping {
    pub(super) fn open(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .share_mode((FILE_SHARE_READ | FILE_SHARE_DELETE).0)
            .open(path)?;
        let len = usize::try_from(file.metadata()?.len())
            .ok()
            .filter(|&len| len > 0 && isize::try_from(len).is_ok())
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid mapping size"))?;
        // SAFETY: The borrowed handle is valid and opened for read access.
        // The unnamed, read-only section has the same size as the file.
        let section = unsafe {
            CreateFileMappingW(
                HANDLE(file.as_raw_handle()),
                None,
                PAGE_READONLY,
                0,
                0,
                PCWSTR::null(),
            )
        }
        .map_err(io::Error::from)?;
        // SAFETY: The handle refers to the read-only section. Offset zero is
        // aligned and len is the verified length of the backing file.
        let view = unsafe { MapViewOfFile(section, FILE_MAP_READ, 0, 0, len) };
        let error = view.Value.is_null().then(io::Error::last_os_error);
        // SAFETY: This is the sole owner of the section handle. A successful
        // view retains its own kernel reference after the handle is closed.
        drop(unsafe { CloseHandle(section) });
        if let Some(error) = error {
            return Err(error);
        }
        Ok(Self {
            view,
            len,
            _file: file,
        })
    }

    pub(super) fn bytes(&self) -> &[u8] {
        // SAFETY: The live view is non-null and maps len initialized read-only
        // bytes. The file is opened with write sharing denied and published by
        // atomic replacement. The returned borrow cannot outlive the view.
        unsafe { std::slice::from_raw_parts(self.view.Value.cast(), self.len) }
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: This value owns the live view and no borrows remain.
        drop(unsafe { UnmapViewOfFile(self.view) });
    }
}
