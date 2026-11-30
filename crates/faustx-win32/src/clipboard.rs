use std::{
    io,
    ptr::NonNull,
    sync::atomic::{AtomicU32, Ordering},
    thread,
    time::{Duration, Instant},
};

use windows::Win32::{
    Foundation::{ERROR_SUCCESS, GetLastError, GlobalFree, HANDLE, HGLOBAL, HWND, SetLastError},
    Graphics::Gdi::{CopyEnhMetaFileW, DeleteEnhMetaFile, DeleteObject, HENHMETAFILE, HGDIOBJ},
    System::{
        DataExchange::{
            CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
            GetClipboardFormatNameW, GetClipboardOwner, GetClipboardSequenceNumber,
            IsClipboardFormatAvailable, OpenClipboard, SetClipboardData,
        },
        Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
        Ole::{
            CF_BITMAP, CF_DSPBITMAP, CF_DSPENHMETAFILE, CF_DSPMETAFILEPICT, CF_ENHMETAFILE,
            CF_GDIOBJFIRST, CF_GDIOBJLAST, CF_METAFILEPICT, CF_OWNERDISPLAY, CF_PALETTE,
            CF_PRIVATEFIRST, CF_PRIVATELAST, CF_UNICODETEXT, CLIPBOARD_FORMAT, OleDuplicateData,
        },
    },
    UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, GetWindowThreadProcessId, HWND_MESSAGE, WINDOW_EX_STYLE,
        WINDOW_STYLE,
    },
};

static OWN_CLIPBOARD_SEQUENCE: AtomicU32 = AtomicU32::new(0);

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

/// Reads a newer external clipboard revision. A busy clipboard can be retried with
/// the same previous sequence. An observed revision without readable external text
/// is returned with no text, so it does not trigger repeated reads.
#[must_use]
pub fn read_changed_external_clipboard_text(previous: u32) -> Option<(u32, Option<String>)> {
    let clipboard = Clipboard::open(None).ok()?;
    let sequence = clipboard_sequence_number();
    if sequence == 0 || sequence == previous {
        return None;
    }
    if sequence == OWN_CLIPBOARD_SEQUENCE.load(Ordering::Relaxed) || clipboard_owned_by_process() {
        return Some((sequence, None));
    }
    let text = clipboard
        .unicode_text()
        .ok()
        .flatten()
        .and_then(|text| text.read().ok());
    // Delayed rendering may advance the sequence while getting the text.
    Some((clipboard_sequence_number(), text))
}

#[allow(unsafe_code)]
fn clipboard_owned_by_process() -> bool {
    // SAFETY: GetClipboardOwner does not take any arguments.
    let Ok(owner) = (unsafe { GetClipboardOwner() }) else {
        return false;
    };
    let mut process = 0;
    // SAFETY: Win32 writes at most one process ID to this local variable.
    unsafe { GetWindowThreadProcessId(owner, Some(&raw mut process)) };
    process == std::process::id()
}

fn record_own_clipboard_write() {
    // Call while the clipboard is still open so this sequence belongs to our write.
    OWN_CLIPBOARD_SEQUENCE.store(clipboard_sequence_number(), Ordering::Relaxed);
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
    fn publish(self, clipboard: &Clipboard) -> windows::core::Result<()> {
        // SAFETY: The caller holds the clipboard open with a live owner and the
        // moveable allocation is unlocked. SetClipboardData transfers ownership on success.
        unsafe {
            EmptyClipboard()?;
        }
        let result = self.publish_text(clipboard);
        record_own_clipboard_write();
        result
    }

    #[allow(unsafe_code)]
    fn publish_text(mut self, _clipboard: &Clipboard) -> windows::core::Result<()> {
        // SAFETY: The clipboard is open with a live owner and the allocation is unlocked.
        unsafe { SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(self.0.0)))? };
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

const RESTORE_WAIT: Duration = Duration::from_millis(150);

pub(crate) struct TemporaryClipboard {
    owner: ClipboardOwner,
    saved: Vec<ClipboardFormat>,
}

impl TemporaryClipboard {
    #[allow(unsafe_code)]
    pub(crate) fn replace<E>(
        text: &str,
        clipboard_error: impl Fn(String) -> E,
        before_replace: impl FnOnce() -> Result<(), E>,
    ) -> Result<Self, E> {
        let units: Vec<_> = text.encode_utf16().chain([0]).collect();
        let convert = |error: windows::core::Error| clipboard_error(error.to_string());
        let memory = ClipboardMemory::from_units(&units).map_err(&convert)?;
        let owner = ClipboardOwner::new().map_err(&convert)?;
        let clipboard = Clipboard::open(Some(&owner)).map_err(&convert)?;
        let saved = clipboard.snapshot().map_err(&clipboard_error)?;
        before_replace()?;
        // SAFETY: The clipboard is open on this thread with a live owner.
        unsafe { EmptyClipboard() }.map_err(&convert)?;
        let mut temporary = Self { owner, saved };
        if let Err(error) = memory.publish_text(&clipboard) {
            let restored = temporary.restore_formats(&clipboard).err().unwrap_or(error);
            drop(clipboard);
            return Err(convert(restored));
        }
        record_own_clipboard_write();
        Ok(temporary)
    }

    #[allow(unsafe_code)]
    pub(crate) fn still_owns(&self) -> bool {
        // SAFETY: This query takes no arguments and our owner remains live.
        unsafe { GetClipboardOwner() }.is_ok_and(|hwnd| hwnd == self.owner.0)
    }

    pub(crate) fn restore(mut self) -> windows::core::Result<()> {
        let started = Instant::now();
        loop {
            match Clipboard::open(Some(&self.owner)) {
                Ok(clipboard) => {
                    return if self.still_owns() {
                        self.restore_formats(&clipboard)
                    } else {
                        // Keep a newer clipboard written by the user or another application.
                        Ok(())
                    };
                }
                Err(error) if started.elapsed() >= RESTORE_WAIT => return Err(error),
                Err(_) => thread::sleep(Duration::from_millis(10)),
            }
        }
    }

    #[allow(unsafe_code)]
    fn restore_formats(&mut self, clipboard: &Clipboard) -> windows::core::Result<()> {
        // SAFETY: The clipboard is open on this thread with our live owner.
        unsafe { EmptyClipboard()? };
        let mut result = Ok(());
        for format in self.saved.drain(..) {
            if let Err(error) = format.publish(clipboard) {
                result = Err(error);
            }
        }
        record_own_clipboard_write();
        result
    }
}

impl Clipboard {
    #[allow(unsafe_code)]
    fn snapshot(&self) -> Result<Vec<ClipboardFormat>, String> {
        let mut formats = Vec::new();
        let mut previous = 0;
        loop {
            // SAFETY: This guard keeps the clipboard open throughout enumeration.
            let format = unsafe {
                SetLastError(ERROR_SUCCESS);
                let format = EnumClipboardFormats(previous);
                if format == 0 && GetLastError() != ERROR_SUCCESS {
                    return Err(windows::core::Error::from_thread().to_string());
                }
                format
            };
            if format == 0 {
                return Ok(formats);
            }
            previous = format;
            let format = u16::try_from(format).map_err(|error| error.to_string())?;
            let mut name = [0; 64];
            // SAFETY: The name buffer is writable. Built-in formats return no name.
            let size = unsafe { GetClipboardFormatNameW(u32::from(format), &mut name) };
            let name = &name[..usize::try_from(size).unwrap_or_default()];
            // OLE uses these formats to describe the old clipboard owner's live data object.
            // Preserve the actual data formats that Windows can render below.
            if name.iter().copied().eq("DataObject".encode_utf16())
                || name.iter().copied().eq("Ole Private Data".encode_utf16())
            {
                continue;
            }
            formats.push(ClipboardFormat::duplicate(format, self)?);
        }
    }
}

struct ClipboardFormat {
    format: u16,
    handle: HANDLE,
}

impl ClipboardFormat {
    #[allow(unsafe_code)]
    fn duplicate(format: u16, _clipboard: &Clipboard) -> Result<Self, String> {
        let source_format = match CLIPBOARD_FORMAT(format) {
            CF_DSPBITMAP => CF_BITMAP,
            CF_DSPENHMETAFILE => CF_ENHMETAFILE,
            CF_DSPMETAFILEPICT | CF_METAFILEPICT | CF_OWNERDISPLAY => {
                return Err("Unsupported clipboard format".into());
            }
            format
                if (CF_PRIVATEFIRST.0..=CF_PRIVATELAST.0).contains(&format.0)
                    || (CF_GDIOBJFIRST.0..=CF_GDIOBJLAST.0).contains(&format.0) =>
            {
                return Err("Unsupported private clipboard format".into());
            }
            format => format,
        };
        // SAFETY: The clipboard remains open and owns the source handle. Use the
        // Win32 copy function for its handle type, or require global memory.
        let handle = unsafe {
            let source = GetClipboardData(u32::from(format)).map_err(|error| error.to_string())?;
            match source_format {
                CF_ENHMETAFILE => HANDLE(CopyEnhMetaFileW(HENHMETAFILE(source.0), None).0),
                CF_BITMAP | CF_PALETTE => OleDuplicateData(source, source_format, GMEM_MOVEABLE),
                _ if GlobalSize(HGLOBAL(source.0)) > 0 => {
                    OleDuplicateData(source, source_format, GMEM_MOVEABLE)
                }
                _ => return Err("Unsupported clipboard data handle".into()),
            }
        };
        if handle.is_invalid() {
            return Err("Could not duplicate clipboard data".into());
        }
        Ok(Self { format, handle })
    }

    #[allow(unsafe_code)]
    fn publish(mut self, _clipboard: &Clipboard) -> windows::core::Result<()> {
        // SAFETY: The clipboard is open and takes ownership of the unlocked handle on success.
        unsafe { SetClipboardData(u32::from(self.format), Some(self.handle))? };
        self.handle = HANDLE::default();
        Ok(())
    }
}

impl Drop for ClipboardFormat {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        if self.handle.is_invalid() {
            return;
        }
        // SAFETY: These handles still belong to this snapshot. Match their allocation type.
        unsafe {
            match CLIPBOARD_FORMAT(self.format) {
                CF_ENHMETAFILE | CF_DSPENHMETAFILE => {
                    let _deleted = DeleteEnhMetaFile(Some(HENHMETAFILE(self.handle.0)));
                }
                CF_BITMAP | CF_DSPBITMAP | CF_PALETTE => {
                    let _deleted = DeleteObject(HGDIOBJ(self.handle.0));
                }
                _ => drop(GlobalFree(Some(HGLOBAL(self.handle.0)))),
            }
        }
    }
}
