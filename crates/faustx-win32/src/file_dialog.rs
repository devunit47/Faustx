use std::{io, thread};

use futures::channel::oneshot;
use windows::{
    Win32::{
        Foundation::{ERROR_CANCELLED, HWND, RECT},
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
            CoCreateInstance, CoTaskMemFree,
        },
        UI::{
            Shell::{
                Common::COMDLG_FILTERSPEC, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR,
                FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH,
            },
            WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, GetWindowRect, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
                WS_POPUP,
            },
        },
    },
    core::{HSTRING, PCWSTR, Result, w},
};

use crate::{OverlayWindow, com::ComApartment};

impl OverlayWindow {
    /// Opens the native audio picker on a dedicated STA and returns its selection asynchronously.
    ///
    /// # Errors
    ///
    /// Returns an error if the main window bounds or picker thread cannot be obtained.
    pub fn pick_alert_sound(
        self,
        title: &str,
        audio_files: &str,
        all_files: &str,
    ) -> io::Result<oneshot::Receiver<Result<Option<String>>>> {
        let mut bounds = RECT::default();
        // SAFETY: The output points to a live RECT. Win32 validates the window handle.
        unsafe { GetWindowRect(self.hwnd(), &raw mut bounds) }.map_err(io::Error::other)?;
        let topmost = self.is_topmost();
        let labels = [title, audio_files, all_files].map(str::to_owned);
        let (send, receive) = oneshot::channel();
        thread::Builder::new()
            .name("faustx-audio-picker".into())
            .spawn(move || drop(send.send(pick(bounds, topmost, &labels))))?;
        Ok(receive)
    }
}

fn pick(bounds: RECT, topmost: bool, labels: &[String; 3]) -> Result<Option<String>> {
    let _apartment = ComApartment::initialize(COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE)?;
    let owner = PickerOwner::new(bounds, topmost)?;
    let [title, audio_files, all_files] =
        labels.each_ref().map(|label| HSTRING::from(label.as_str()));
    let filters = [
        COMDLG_FILTERSPEC {
            pszName: PCWSTR(audio_files.as_ptr()),
            pszSpec: w!("*.wav;*.mp3;*.flac;*.m4a;*.ogg;*.wma"),
        },
        COMDLG_FILTERSPEC {
            pszName: PCWSTR(all_files.as_ptr()),
            pszSpec: w!("*.*"),
        },
    ];
    // SAFETY: COM is initialized on this thread. The strings survive Show, and the owner
    // is a window on this same STA, so the dialog's modal loop cannot disable the GPUI window.
    let selected = unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetTitle(&title)?;
        dialog.SetFileTypes(&filters)?;
        dialog.SetOptions(
            dialog.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST | FOS_NOCHANGEDIR,
        )?;
        match dialog.Show(Some(owner.0)) {
            Err(error) if error.code() == ERROR_CANCELLED.to_hresult() => return Ok(None),
            result => result?,
        }
        dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?
    };
    // SAFETY: GetDisplayName returns a NUL-terminated COM-task-allocated string to free here.
    unsafe {
        let path = selected.to_string();
        CoTaskMemFree(Some(selected.0.cast()));
        Ok(Some(path?))
    }
}

struct PickerOwner(HWND);

impl PickerOwner {
    fn new(bounds: RECT, topmost: bool) -> Result<Self> {
        let mut style = WS_EX_TOOLWINDOW;
        if topmost {
            style |= WS_EX_TOPMOST;
        }
        // SAFETY: STATIC is a predefined window class. The hidden popup has the initiating
        // window's screen bounds for dialog placement. Its owned dialog inherits topmost.
        unsafe {
            CreateWindowExW(
                style,
                w!("STATIC"),
                w!(""),
                WS_POPUP,
                bounds.left,
                bounds.top,
                bounds.right.saturating_sub(bounds.left),
                bounds.bottom.saturating_sub(bounds.top),
                None,
                None,
                None,
                None,
            )
        }
        .map(Self)
    }
}

impl Drop for PickerOwner {
    fn drop(&mut self) {
        // SAFETY: This popup was created on the current STA and is no longer in use.
        drop(unsafe { DestroyWindow(self.0) });
    }
}
