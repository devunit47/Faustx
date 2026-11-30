use std::{fs, io};

use gpui_kit::{AppContext, Context};

use crate::diagnostics;

use super::{Message, Model};

impl Model {
    pub fn save_diagnostics(&self, cx: &mut Context<Self>) {
        let Some(directory) = self.data_dir.clone() else {
            return;
        };
        let settings = self.settings.clone();
        let warnings = self.diagnostic_warnings();
        Self::diagnostic_task(cx, move || {
            let path = diagnostics::save(&directory, &settings, &warnings)?;
            if let Err(error) = faustx_win32::open_in_explorer(&path, true) {
                log::warn!(
                    "diagnostic export saved; Explorer selection failed: {}",
                    error.kind()
                );
                return Ok(Message::new(
                    "診断情報を diagnostics フォルダに保存しました。Explorer で表示できませんでした。",
                    "Diagnostics saved to the diagnostics folder. Explorer could not select the file.",
                ));
            }
            Ok(Message::new("診断情報を保存しました", "Diagnostics saved"))
        });
    }

    pub fn open_log_directory(&self, cx: &mut Context<Self>) {
        let Some(directory) = self.data_dir.as_deref().map(diagnostics::log_directory) else {
            return;
        };
        Self::diagnostic_task(cx, move || {
            fs::create_dir_all(&directory)?;
            faustx_win32::open_in_explorer(&directory, false)?;
            Ok(Message::new(
                "ログフォルダを開きました",
                "Log folder opened",
            ))
        });
    }

    fn diagnostic_task(
        cx: &mut Context<Self>,
        task: impl FnOnce() -> io::Result<Message> + Send + 'static,
    ) {
        let task = cx.background_spawn(async move { task() });
        cx.spawn(async move |model, cx| {
            let message = match task.await {
                Ok(message) => message,
                Err(error) => {
                    log::warn!("diagnostic action failed: {}", error.kind());
                    Message::new(
                        format!("診断操作に失敗しました · {error}"),
                        format!("Diagnostic action failed · {error}"),
                    )
                }
            };
            drop(model.update(cx, |model, cx| {
                model.diagnostic_status = Some(message);
                cx.notify();
            }));
        })
        .detach();
    }

    fn diagnostic_warnings(&self) -> Vec<String> {
        let mut warnings = Vec::new();
        for (active, description) in [
            (
                self.settings_warning.is_some(),
                "settings.json could not be loaded; saving paused",
            ),
            (
                self.settings_save_warning.is_some(),
                "settings.json could not be saved",
            ),
            (self.jobs.is_none(), "core worker unavailable"),
            (
                self.workflow.log_error.is_some(),
                "Client.txt monitoring error",
            ),
            (
                self.selected_theme_id() != self.settings.theme_id,
                "selected theme unavailable",
            ),
            (
                self.unavailable_font_family().is_some(),
                "selected font unavailable",
            ),
            (self.update_check.failed, "update check failed"),
        ] {
            if active {
                warnings.push(description.into());
            }
        }
        for (label, count) in [
            ("Custom theme load", self.themes.warnings.len()),
            (
                "Chat hotkey registration",
                self.workflow.chat_shortcut_warnings.len(),
            ),
        ] {
            if count > 0 {
                warnings.push(format!("{label} warnings={count}"));
            }
        }
        // Serde and filesystem errors in the UI may embed private values or arbitrary filenames.
        for warning in &self.warnings {
            let (file, _) = warning.split_once(" · ").unwrap_or((warning, ""));
            warnings.push(match file {
                "catalog.bin"
                | "catalog.json"
                | crate::worker::HISTORY_FILE
                | faustx_core::LEGACY_SAVED_TRADES_FILE => format!("{file} data warning"),
                _ => "Local data warning".into(),
            });
        }
        warnings
    }
}
