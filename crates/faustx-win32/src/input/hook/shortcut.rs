use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_ADD, VK_APPS, VK_BACK, VK_BROWSER_BACK, VK_BROWSER_FAVORITES, VK_BROWSER_FORWARD,
    VK_BROWSER_HOME, VK_BROWSER_REFRESH, VK_BROWSER_SEARCH, VK_BROWSER_STOP, VK_CANCEL, VK_CAPITAL,
    VK_CLEAR, VK_CONVERT, VK_DECIMAL, VK_DELETE, VK_DIVIDE, VK_DOWN, VK_END, VK_ESCAPE, VK_F1,
    VK_HELP, VK_HOME, VK_INSERT, VK_KANA, VK_LAUNCH_APP1, VK_LAUNCH_APP2, VK_LAUNCH_MAIL,
    VK_LAUNCH_MEDIA_SELECT, VK_LEFT, VK_MEDIA_NEXT_TRACK, VK_MEDIA_PLAY_PAUSE, VK_MEDIA_PREV_TRACK,
    VK_MEDIA_STOP, VK_MULTIPLY, VK_NEXT, VK_NONCONVERT, VK_NUMLOCK, VK_NUMPAD0, VK_OEM_1, VK_OEM_2,
    VK_OEM_3, VK_OEM_4, VK_OEM_5, VK_OEM_6, VK_OEM_7, VK_OEM_102, VK_OEM_COMMA, VK_OEM_MINUS,
    VK_OEM_NEC_EQUAL, VK_OEM_PERIOD, VK_OEM_PLUS, VK_PAUSE, VK_PLAY, VK_PRIOR, VK_RETURN, VK_RIGHT,
    VK_SCROLL, VK_SEPARATOR, VK_SLEEP, VK_SNAPSHOT, VK_SPACE, VK_SUBTRACT, VK_TAB, VK_UP,
    VK_VOLUME_DOWN, VK_VOLUME_MUTE, VK_VOLUME_UP,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct HookShortcut {
    pub(super) vk: u16,
    pub(super) modifiers: Modifiers,
}

impl HookShortcut {
    pub(super) fn encode(vk: u16, modifiers: Modifiers) -> u64 {
        (u64::from(vk) << 16) | u64::from(modifiers.bits())
    }

    pub(crate) fn supports_chat(self) -> bool {
        has_keyup(self.vk)
    }
}

impl TryFrom<HotKey> for HookShortcut {
    type Error = String;

    fn try_from(key: HotKey) -> Result<Self, Self::Error> {
        let modifiers = key.mods;
        let vk = virtual_key(key.key, modifiers)
            .ok_or_else(|| format!("Windows で使えないキーです (unsupported key: {})", key.key))?;
        Ok(Self { vk, modifiers })
    }
}

fn numbered_virtual_key(name: &str) -> Option<u16> {
    if let Some(&[letter]) = name
        .strip_prefix("Key")
        .map(str::as_bytes)
        .filter(|bytes| bytes.len() == 1)
    {
        return Some(u16::from(letter));
    }
    if let Some(&[digit]) = name
        .strip_prefix("Digit")
        .map(str::as_bytes)
        .filter(|bytes| bytes.len() == 1)
    {
        return Some(u16::from(digit));
    }
    if let Some(index) = name
        .strip_prefix('F')
        .and_then(|n| n.parse::<u16>().ok())
        .filter(|n| (1..=24).contains(n))
    {
        return Some(VK_F1.0 + index - 1);
    }
    if let Some(index) = name
        .strip_prefix("Numpad")
        .and_then(|n| n.parse::<u16>().ok())
        .filter(|n| *n < 10)
    {
        return Some(VK_NUMPAD0.0 + index);
    }
    None
}

fn virtual_key(code: Code, modifiers: Modifiers) -> Option<u16> {
    if let Some(vk) = numbered_virtual_key(&code.to_string()) {
        return Some(vk);
    }
    Some(
        match code {
            Code::Space => VK_SPACE,
            Code::Enter | Code::NumpadEnter => VK_RETURN,
            Code::Tab => VK_TAB,
            Code::Escape => VK_ESCAPE,
            Code::Backspace => VK_BACK,
            Code::Insert => VK_INSERT,
            Code::Delete => VK_DELETE,
            Code::Home => VK_HOME,
            Code::End => VK_END,
            Code::PageUp => VK_PRIOR,
            Code::PageDown => VK_NEXT,
            Code::ArrowLeft => VK_LEFT,
            Code::ArrowRight => VK_RIGHT,
            Code::ArrowUp => VK_UP,
            Code::ArrowDown => VK_DOWN,
            Code::PrintScreen => VK_SNAPSHOT,
            Code::Pause if modifiers.contains(Modifiers::CONTROL) => VK_CANCEL,
            Code::Pause | Code::MediaPause => VK_PAUSE,
            Code::CapsLock => VK_CAPITAL,
            Code::ScrollLock => VK_SCROLL,
            Code::NumLock => VK_NUMLOCK,
            Code::ContextMenu => VK_APPS,
            Code::Help => VK_HELP,
            Code::Equal => VK_OEM_PLUS,
            Code::Minus => VK_OEM_MINUS,
            Code::Comma => VK_OEM_COMMA,
            Code::Period => VK_OEM_PERIOD,
            Code::Semicolon => VK_OEM_1,
            Code::Slash => VK_OEM_2,
            Code::Backquote => VK_OEM_3,
            Code::BracketLeft => VK_OEM_4,
            Code::Backslash | Code::IntlYen => VK_OEM_5,
            Code::BracketRight => VK_OEM_6,
            Code::Quote => VK_OEM_7,
            Code::IntlBackslash | Code::IntlRo => VK_OEM_102,
            Code::Convert => VK_CONVERT,
            Code::NonConvert => VK_NONCONVERT,
            Code::KanaMode => VK_KANA,
            Code::NumpadAdd => VK_ADD,
            Code::NumpadSubtract => VK_SUBTRACT,
            Code::NumpadMultiply => VK_MULTIPLY,
            Code::NumpadDivide => VK_DIVIDE,
            Code::NumpadDecimal => VK_DECIMAL,
            Code::NumpadClear => VK_CLEAR,
            Code::NumpadComma => VK_SEPARATOR,
            Code::NumpadEqual => VK_OEM_NEC_EQUAL,
            Code::BrowserBack => VK_BROWSER_BACK,
            Code::BrowserFavorites => VK_BROWSER_FAVORITES,
            Code::BrowserForward => VK_BROWSER_FORWARD,
            Code::BrowserHome => VK_BROWSER_HOME,
            Code::BrowserRefresh => VK_BROWSER_REFRESH,
            Code::BrowserSearch => VK_BROWSER_SEARCH,
            Code::BrowserStop => VK_BROWSER_STOP,
            Code::LaunchApp1 => VK_LAUNCH_APP1,
            Code::LaunchApp2 => VK_LAUNCH_APP2,
            Code::LaunchMail => VK_LAUNCH_MAIL,
            Code::MediaSelect => VK_LAUNCH_MEDIA_SELECT,
            Code::Sleep => VK_SLEEP,
            Code::AudioVolumeDown => VK_VOLUME_DOWN,
            Code::AudioVolumeUp => VK_VOLUME_UP,
            Code::AudioVolumeMute => VK_VOLUME_MUTE,
            Code::MediaPlay => VK_PLAY,
            Code::MediaPlayPause => VK_MEDIA_PLAY_PAUSE,
            Code::MediaStop => VK_MEDIA_STOP,
            Code::MediaTrackNext => VK_MEDIA_NEXT_TRACK,
            Code::MediaTrackPrevious => VK_MEDIA_PREV_TRACK,
            _ => return None,
        }
        .0,
    )
}

pub(super) fn has_keyup(trigger: u16) -> bool {
    trigger != VK_PAUSE.0 && trigger != VK_CANCEL.0
}
