use std::{io, ptr::NonNull};

use windows::Win32::{
    Foundation::HGLOBAL,
    System::{
        DataExchange::{
            CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
        },
        Memory::{GlobalLock, GlobalSize, GlobalUnlock},
        Ole::CF_UNICODETEXT,
    },
};

struct Clipboard;

impl Clipboard {
    #[allow(unsafe_code)]
    fn open() -> windows::core::Result<Self> {
        // SAFETY: A null owner opens the clipboard for reading on the calling thread.
        unsafe { OpenClipboard(None)? };
        Ok(Self)
    }

    #[allow(unsafe_code)]
    fn unicode_text(&self) -> windows::core::Result<Option<LockedText<'_>>> {
        let format = u32::from(CF_UNICODETEXT.0);
        // SAFETY: The clipboard remains open on this thread for the lifetime of self.
        if unsafe { IsClipboardFormatAvailable(format) }.is_err() {
            return Ok(None);
        }
        // SAFETY: CF_UNICODETEXT supplies a clipboard-owned global memory handle.
        let handle = HGLOBAL(unsafe { GetClipboardData(format)? }.0);
        // SAFETY: The clipboard-owned handle remains valid while the clipboard is open.
        let units = unsafe { GlobalSize(handle) } / size_of::<u16>();
        // SAFETY: The handle belongs to the open clipboard and is not freed by this reader.
        let pointer = NonNull::new(unsafe { GlobalLock(handle) }.cast::<u16>())
            .ok_or_else(windows::core::Error::from_thread)?;
        Ok(Some(LockedText {
            handle,
            pointer,
            units,
            _clipboard: self,
        }))
    }
}

impl Drop for Clipboard {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: This guard closes its successful OpenClipboard on the same thread.
        let _closed = unsafe { CloseClipboard() };
    }
}

struct LockedText<'a> {
    handle: HGLOBAL,
    pointer: NonNull<u16>,
    units: usize,
    _clipboard: &'a Clipboard,
}

impl LockedText<'_> {
    #[allow(unsafe_code)]
    fn read(&self) -> io::Result<String> {
        const MAX_TEXT_UNITS: usize = 512 * 1024;
        let mut text = Vec::new();
        for index in 0..self.units.min(MAX_TEXT_UNITS) {
            // SAFETY: GlobalLock keeps the allocation live, and index is bounded by
            // GlobalSize. CF_UNICODETEXT is UTF-16 followed by NUL. Stop before padding.
            let unit = unsafe { self.pointer.as_ptr().add(index).read_unaligned() };
            if unit == 0 {
                return String::from_utf16(&text)
                    .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error));
            }
            text.push(unit);
        }
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "clipboard text is unterminated or exceeds 512 Ki UTF-16 units",
        ))
    }
}

impl Drop for LockedText<'_> {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: This handle was locked once by the guard and the clipboard is still open.
        // A zero return also occurs when the final lock is released successfully.
        let _unlocked = unsafe { GlobalUnlock(self.handle) };
    }
}

/// Copies the clipboard's Unicode text without modifying the clipboard.
///
/// # Errors
/// Returns an error if the clipboard is busy or its Unicode data cannot be read.
pub fn read_clipboard_text() -> Result<Option<String>, Box<dyn std::error::Error>> {
    let clipboard = Clipboard::open()?;
    Ok(clipboard
        .unicode_text()?
        .as_ref()
        .map(LockedText::read)
        .transpose()?)
}
