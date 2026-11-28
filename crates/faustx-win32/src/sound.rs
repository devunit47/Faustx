use windows::Win32::{
    System::Diagnostics::Debug::MessageBeep,
    UI::WindowsAndMessaging::{MB_ICONASTERISK, MB_ICONEXCLAMATION, MB_OK},
};

#[derive(Clone, Copy, Debug)]
pub enum AlertSound {
    LiveListing,
    LiveTargetHit,
    Whisper,
}

/// Queues a Windows system sound. Muted or unavailable sounds are ignored.
pub fn play_alert_sound(sound: AlertSound) {
    let style = match sound {
        AlertSound::LiveListing => MB_ICONASTERISK,
        AlertSound::LiveTargetHit => MB_ICONEXCLAMATION,
        AlertSound::Whisper => MB_OK,
    };
    // SAFETY: MessageBeep accepts these system sound flags and owns playback.
    drop(unsafe { MessageBeep(style) });
}
