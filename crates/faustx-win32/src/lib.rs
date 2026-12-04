pub use faustx_data::GameVersion;

mod browser;
#[cfg(windows)]
mod clipboard;
#[cfg(windows)]
#[allow(unsafe_code)]
mod com;
#[cfg(windows)]
#[allow(unsafe_code)]
mod diagnostics;
#[cfg(windows)]
#[allow(unsafe_code)]
mod file_dialog;
#[cfg(windows)]
mod icon;
#[cfg(windows)]
#[allow(unsafe_code)]
mod input;
#[cfg(windows)]
mod resident;
#[cfg(windows)]
#[allow(unsafe_code)]
pub mod single_instance;
#[cfg(windows)]
mod sound;
#[cfg(windows)]
#[allow(unsafe_code)]
mod system_proxy;
#[cfg(windows)]
#[allow(unsafe_code)]
mod window;

#[cfg(windows)]
pub use browser::{open_in_explorer, open_url_in_browser};
#[cfg(windows)]
pub use clipboard::{clipboard_sequence_number, read_clipboard_text, write_clipboard_text};
#[cfg(windows)]
pub use diagnostics::{
    NativeFrame, NativeStack, attach_parent_console, capture_native_stack, monitor_dpis,
    utc_components, windows_version,
};
#[cfg(windows)]
pub use input::{
    ChatError, ChatTarget, CopyMode, HotkeyPress, cursor_position, is_single_chat_command,
    send_chat_command,
};
#[cfg(windows)]
pub use resident::{
    ChatShortcutIssue, Command, DEFAULT_PINNED_HOTKEY, DEFAULT_UNPINNED_HOTKEY, Resident,
    validate_chat_hotkey_spec, validate_hotkey_spec,
};
#[cfg(windows)]
pub use sound::{AlertSound, AlertSoundError, mute_alert_sound, validate_alert_sound};
#[cfg(windows)]
pub use system_proxy::{SystemProxyConfig, read_system_proxy};
#[cfg(windows)]
pub use window::{
    ForegroundWindow, OverlayWindow, cursor_monitor, process_cpu_time, process_memory,
};

/// Resolves the application data directory without creating it.
#[must_use]
pub fn app_data_directory() -> std::path::PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .filter(|value| !value.is_empty())
        .map_or_else(
            || std::path::PathBuf::from(".dev-user-data"),
            std::path::PathBuf::from,
        )
        .join("Faustx")
}

#[derive(Clone, Copy, Debug)]
pub struct MemoryUsage {
    pub working_set_bytes: usize,
    pub private_bytes: usize,
    pub peak_working_set_bytes: usize,
}

impl std::fmt::Display for MemoryUsage {
    // The display rounds to one decimal place in MB, so byte-level precision is unnecessary.
    #[allow(clippy::cast_precision_loss)]
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        const BYTES_PER_MB: f64 = 1_000_000.0;
        write!(
            f,
            "Working Set {:.1} MB / Private Bytes {:.1} MB",
            self.working_set_bytes as f64 / BYTES_PER_MB,
            self.private_bytes as f64 / BYTES_PER_MB
        )
    }
}

#[cfg(test)]
mod tests {
    use super::MemoryUsage;

    #[test]
    fn formats_memory_in_decimal_megabytes() {
        let usage = MemoryUsage {
            working_set_bytes: 2_340_000,
            private_bytes: 1_280_000,
            peak_working_set_bytes: 2_340_000,
        };
        assert_eq!(
            usage.to_string(),
            "Working Set 2.3 MB / Private Bytes 1.3 MB"
        );
    }
}
