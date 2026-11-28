use std::{io, ptr::NonNull};

use windows::Win32::{
    Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND},
    System::{
        DataExchange::{
            CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
            IsClipboardFormatAvailable, OpenClipboard, SetClipboardData,
        },
        Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
        Ole::CF_UNICODETEXT,
    },
    UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE,
    },
};

#[must_use]
#[allow(unsafe_code)]
pub fn clipboard_sequence_number() -> u32 {
    // SAFETY: This query takes no arguments and does not open the clipboard.
    unsafe { GetClipboardSequenceNumber() }
}

struct Clipboard;

impl Clipboard {
    #[allow(unsafe_code)]
    fn open(owner: Option<&ClipboardOwner>) -> windows::core::Result<Self> {
        // SAFETY: The optional owner is a live window created on the calling thread.
        unsafe { OpenClipboard(owner.map(|owner| owner.0))? };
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
    let clipboard = Clipboard::open(None)?;
    Ok(clipboard
        .unicode_text()?
        .as_ref()
        .map(LockedText::read)
        .transpose()?)
}

struct ClipboardOwner(HWND);

impl ClipboardOwner {
    #[allow(unsafe_code)]
    fn new() -> windows::core::Result<Self> {
        use windows::core::w;

        // SAFETY: STATIC is a system-provided window class. This message-only
        // window is owned and destroyed on the current thread.
        unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!(""),
                WINDOW_STYLE::default(),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
            .map(Self)
        }
    }
}

impl Drop for ClipboardOwner {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: This is the live message-only window created by this guard.
        drop(unsafe { DestroyWindow(self.0) });
    }
}

struct ClipboardMemory(HGLOBAL);

impl ClipboardMemory {
    #[allow(unsafe_code)]
    fn from_units(units: &[u16]) -> windows::core::Result<Self> {
        // SAFETY: The allocation has room for every code unit, including the terminator.
        let memory = Self(unsafe { GlobalAlloc(GMEM_MOVEABLE, size_of_val(units))? });
        // SAFETY: The handle is live and exclusively owned by memory.
        let pointer = NonNull::new(unsafe { GlobalLock(memory.0) }.cast::<u16>())
            .ok_or_else(windows::core::Error::from_thread)?;
        // SAFETY: The locked allocation is disjoint from units and can hold its contents.
        unsafe {
            pointer
                .as_ptr()
                .copy_from_nonoverlapping(units.as_ptr(), units.len());
        };
        // SAFETY: Release the one successful lock before passing the handle to Windows.
        // GlobalUnlock also returns zero when the final lock is released successfully.
        drop(unsafe { GlobalUnlock(memory.0) });
        Ok(memory)
    }

    #[allow(unsafe_code)]
    fn publish(mut self, _clipboard: &Clipboard) -> windows::core::Result<()> {
        // SAFETY: The caller holds the clipboard open with a live owner and the
        // moveable allocation is unlocked. SetClipboardData transfers ownership on success.
        unsafe {
            EmptyClipboard()?;
            SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(self.0.0)))?;
        }
        self.0 = HGLOBAL::default();
        Ok(())
    }
}

impl Drop for ClipboardMemory {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: The guard still owns this unlocked allocation.
            drop(unsafe { GlobalFree(Some(self.0)) });
        }
    }
}

/// Replaces the clipboard with NUL-terminated Unicode text.
///
/// # Errors
/// Returns an error for embedded NULs or a Win32 allocation or clipboard failure.
pub fn write_clipboard_text(text: &str) -> Result<(), Box<dyn std::error::Error>> {
    if text.contains('\0') {
        return Err(
            io::Error::new(io::ErrorKind::InvalidInput, "clipboard text contains NUL").into(),
        );
    }
    let units: Vec<_> = text.encode_utf16().chain([0]).collect();
    let memory = ClipboardMemory::from_units(&units)?;
    let owner = ClipboardOwner::new()?;
    let clipboard = Clipboard::open(Some(&owner))?;
    memory.publish(&clipboard)?;
    Ok(())
}
