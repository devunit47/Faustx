use std::{
    sync::atomic::{AtomicIsize, Ordering::Relaxed},
    time::Duration,
};

use global_hotkey::hotkey::Modifiers;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    MAPVK_VK_TO_VSC, MapVirtualKeyW, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN,
    VK_SHIFT,
};

use crate::ForegroundWindow;

pub(super) const POLL: Duration = Duration::from_millis(10);
pub(super) const RELEASE_WAIT: Duration = Duration::from_millis(250);
const COPY_MARKER: usize = 0x4658_4350;
pub(super) static COPY_TARGET: AtomicIsize = AtomicIsize::new(0);

pub(super) struct CopyTarget;

impl CopyTarget {
    pub(super) fn acquire(target: ForegroundWindow) -> Option<Self> {
        COPY_TARGET
            .compare_exchange(0, target.id(), Relaxed, Relaxed)
            .ok()?;
        Some(Self)
    }
}

impl Drop for CopyTarget {
    fn drop(&mut self) {
        COPY_TARGET.store(0, Relaxed);
    }
}

pub(super) fn key_down(vk: u16) -> bool {
    // SAFETY: This query accepts a virtual-key code and returns the key state by value.
    unsafe { GetAsyncKeyState(i32::from(vk)) < 0 }
}

const MODIFIER_KEYS: [(VIRTUAL_KEY, Modifiers); 5] = [
    (VK_CONTROL, Modifiers::CONTROL),
    (VK_MENU, Modifiers::ALT),
    (VK_SHIFT, Modifiers::SHIFT),
    (VK_LWIN, Modifiers::META),
    (VK_RWIN, Modifiers::META),
];

pub(super) fn modifiers() -> Modifiers {
    MODIFIER_KEYS
        .into_iter()
        .filter_map(|(vk, modifier)| key_down(vk.0).then_some(modifier))
        .fold(Modifiers::empty(), std::ops::BitOr::bitor)
}

pub(super) fn key_input(vk: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    // SAFETY: MapVirtualKeyW takes a virtual-key code and a mapping mode by value.
    let scan = unsafe { MapVirtualKeyW(u32::from(vk.0), MAPVK_VK_TO_VSC) };
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: u16::try_from(scan).unwrap_or_default(),
                dwFlags: flags,
                dwExtraInfo: copy_marker(),
                ..Default::default()
            },
        },
    }
}

pub(super) fn copy_marker() -> usize {
    // Other Faustx instances on this desktop should ignore our dispatch marker.
    COPY_MARKER ^ usize::try_from(std::process::id()).unwrap_or(0)
}

pub(super) fn inject(inputs: &[INPUT]) -> usize {
    let Ok(size) = i32::try_from(size_of::<INPUT>()) else {
        return 0;
    };
    // SAFETY: The initialized INPUTs contain only keyboard events. The binding
    // supplies the slice length, and size is the ABI size of one INPUT.
    usize::try_from(unsafe { SendInput(inputs, size) }).unwrap_or(0)
}
