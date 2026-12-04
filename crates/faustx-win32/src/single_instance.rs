use std::{
    io,
    sync::mpsc,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use futures::channel::mpsc::UnboundedSender;
use windows::{
    Win32::{
        Foundation::{
            CloseHandle, ERROR_ALREADY_EXISTS, ERROR_CLASS_ALREADY_EXISTS, ERROR_SUCCESS,
            GetLastError, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, SetLastError, WPARAM,
        },
        System::{
            LibraryLoader::GetModuleHandleW,
            Threading::{CreateMutexW, GetCurrentThreadId},
        },
        UI::WindowsAndMessaging::{
            AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, DestroyWindow,
            DispatchMessageW, FindWindowExW, GetMessageW, GetWindowThreadProcessId, HWND_MESSAGE,
            MSG, PostMessageW, PostThreadMessageW, RegisterClassW, WINDOW_EX_STYLE, WINDOW_STYLE,
            WM_APP, WM_QUIT, WNDCLASSW,
        },
    },
    core::{PCWSTR, w},
};

use crate::Command;

pub const NAME: &str = r"Local\Faustx-SingleInstance-v1";
const WINDOW_CLASS: PCWSTR = w!("Faustx.SingleInstance.v1");
const ACTIVATE: u32 = WM_APP + 1;

#[derive(Clone, Copy, Debug)]
#[repr(usize)]
pub enum Activation {
    Main = 1,
    Price,
}

#[derive(Debug)]
struct InstanceMutex(HANDLE);

impl Drop for InstanceMutex {
    fn drop(&mut self) {
        // SAFETY: This guard owns the returned handle and closes it once.
        drop(unsafe { CloseHandle(self.0) });
    }
}

/// Keeps the session's primary instance and its activation window alive.
#[derive(Debug)]
pub struct SingleInstance {
    thread: Option<JoinHandle<()>>,
    thread_id: u32,
    _mutex: InstanceMutex,
}

impl SingleInstance {
    /// Returns the primary guard, or `None` after an existing instance was found.
    /// A secondary optionally asks the primary to open the specified surface.
    ///
    /// # Errors
    /// Returns an error if the mutex or the primary's message window cannot be created.
    pub fn acquire(
        name: &str,
        activation: Option<Activation>,
        commands: UnboundedSender<Command>,
    ) -> io::Result<Option<Self>> {
        let name: Vec<_> = name.encode_utf16().chain([0]).collect();
        // SAFETY: The name is NUL-terminated and attributes are omitted. The open handle
        // itself keeps the named object alive, so the calling thread need not own the mutex.
        let (mutex, existing) = unsafe {
            SetLastError(ERROR_SUCCESS);
            let handle = CreateMutexW(None, false, PCWSTR(name.as_ptr()))?;
            (
                InstanceMutex(handle),
                GetLastError() == ERROR_ALREADY_EXISTS,
            )
        };
        if existing {
            if let Some(activation) = activation {
                notify_primary(&name, activation);
            }
            return Ok(None);
        }

        let (ready, receiver) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("faustx-activation".into())
            .spawn(move || message_loop(&name, &commands, &ready))?;
        let thread_id = match receiver
            .recv()
            .map_err(io::Error::other)
            .and_then(std::convert::identity)
        {
            Ok(id) => id,
            Err(error) => {
                drop(thread.join());
                return Err(error);
            }
        };
        Ok(Some(Self {
            thread: Some(thread),
            thread_id,
            _mutex: mutex,
        }))
    }
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        // SAFETY: The thread ID was sent after creation of its message queue. WM_QUIT
        // carries no pointers and lets that thread destroy its own window before joining.
        drop(unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) });
        if let Some(thread) = self.thread.take() {
            drop(thread.join());
        }
    }
}

fn notify_primary(name: &[u16], activation: Activation) {
    let deadline = Instant::now() + Duration::from_millis(500);
    loop {
        // SAFETY: The window name is NUL-terminated and the class name is static.
        if let Ok(window) = unsafe {
            FindWindowExW(
                Some(HWND_MESSAGE),
                None,
                WINDOW_CLASS,
                PCWSTR(name.as_ptr()),
            )
        } {
            let mut pid = 0;
            // SAFETY: The output PID is writable, and the posted message has only scalar data.
            unsafe {
                GetWindowThreadProcessId(window, Some(&raw mut pid));
                if pid != 0 {
                    drop(AllowSetForegroundWindow(pid));
                    if PostMessageW(
                        Some(window),
                        ACTIVATE,
                        WPARAM(activation as usize),
                        LPARAM(0),
                    )
                    .is_ok()
                    {
                        return;
                    }
                }
            }
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return;
        }
        thread::sleep(remaining.min(Duration::from_millis(20)));
    }
}

fn message_loop(
    name: &[u16],
    commands: &UnboundedSender<Command>,
    ready: &mpsc::SyncSender<io::Result<u32>>,
) {
    let window = match create_window(name) {
        Ok(window) => window,
        Err(error) => {
            drop(ready.send(Err(error)));
            return;
        }
    };
    // SAFETY: GetCurrentThreadId has no preconditions. The window now has a message queue.
    let thread_id = unsafe { GetCurrentThreadId() };
    if ready.send(Ok(thread_id)).is_ok() {
        let mut message = MSG::default();
        // SAFETY: GetMessageW writes to live MSG storage on the window's owning thread.
        while unsafe { GetMessageW(&raw mut message, None, 0, 0) }.0 > 0 {
            if message.hwnd == window && message.message == ACTIVATE {
                let command = match message.wParam.0 {
                    value if value == Activation::Main as usize => Command::ShowOverlay,
                    value if value == Activation::Price as usize => Command::ShowPriceCheck,
                    _ => continue,
                };
                drop(commands.unbounded_send(command));
            } else {
                // SAFETY: GetMessageW initialized the message for this thread's window.
                unsafe { DispatchMessageW(&raw const message) };
            }
        }
    }
    // SAFETY: The window was created on this thread and is no longer used by its loop.
    drop(unsafe { DestroyWindow(window) });
}

fn create_window(name: &[u16]) -> io::Result<HWND> {
    // SAFETY: A null module name requests the current process executable module.
    let module = unsafe { GetModuleHandleW(PCWSTR::null()) }?;
    let instance = HINSTANCE(module.0);
    let class = WNDCLASSW {
        lpfnWndProc: Some(window_proc),
        hInstance: instance,
        lpszClassName: WINDOW_CLASS,
        ..Default::default()
    };
    // SAFETY: The class is initialized with a static class name and Win32's own procedure.
    unsafe {
        if RegisterClassW(&raw const class) == 0 {
            let error = GetLastError();
            if error != ERROR_CLASS_ALREADY_EXISTS {
                return Err(windows::core::Error::from(error).into());
            }
        }
    }
    // SAFETY: The class is registered and the window name is NUL-terminated. No pointers
    // or state are retained by the window procedure.
    Ok(unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            WINDOW_CLASS,
            PCWSTR(name.as_ptr()),
            WINDOW_STYLE::default(),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(instance),
            None,
        )
    }?)
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: Forward the arguments provided by Win32 to its default window procedure.
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::channel::mpsc::unbounded;

    #[test]
    fn existing_instance_enqueues_activation_and_drop_releases_name() -> io::Result<()> {
        let name = format!("{NAME}-test-{}", std::process::id());
        let (commands, mut events) = unbounded();
        let primary = SingleInstance::acquire(&name, None, commands.clone())?
            .ok_or_else(|| io::Error::other("expected primary"))?;
        for activation in [Activation::Price, Activation::Main] {
            assert!(SingleInstance::acquire(&name, Some(activation), commands.clone())?.is_none());
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        for activation in [Activation::Price, Activation::Main] {
            let received = loop {
                if let Ok(command) = events.try_recv() {
                    break command;
                }
                if Instant::now() >= deadline {
                    return Err(io::Error::other("activation command missing"));
                }
                thread::sleep(Duration::from_millis(10));
            };
            assert!(matches!(
                (activation, received),
                (Activation::Price, Command::ShowPriceCheck)
                    | (Activation::Main, Command::ShowOverlay)
            ));
        }
        assert!(SingleInstance::acquire(&name, None, commands.clone())?.is_none());
        assert!(events.try_recv().is_err());
        drop(primary);
        assert!(SingleInstance::acquire(&name, None, commands)?.is_some());
        Ok(())
    }
}
