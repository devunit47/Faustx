use std::{fs, io};

use faustx_data::Locale;
use gpui_kit::{AppContext, Context};

use super::{Message, Model};
use crate::{
    settings::game_key,
    theme::{self, Themes},
    worker::Job,
};

impl Model {
    pub fn price_window_dimensions(&self) -> (u16, u16) {
        self.settings
            .price_window_size
            .unwrap_or_default()
            .dimensions(self.settings.price_window_height)
    }

    pub fn persist_settings(&mut self) {
        if self.settings.game != self.market.game {
            self.settings.remember_legacy_client_log_path();
        }
        self.settings.game = self.market.game;
        self.settings.locale = self.locale;
        if self.settings.league(self.market.game) != self.market.league {
            self.settings.leagues.insert(
                game_key(self.market.game).into(),
                self.market.league.clone(),
            );
        }
        if self.data_dir.is_some() {
            let mut leagues = self.settings.active_leagues();
            leagues.set(self.market.game, &self.market.league);
            if leagues != self.workflow.active_leagues
                && let Some(jobs) = &self.jobs
            {
                self.workflow.active_leagues = leagues.clone();
                drop(jobs.send(Job::ActiveLeagues(leagues)));
            }
        }
        self.save_settings();
        self.run_pending_watched_rates();
    }

    pub fn begin_tray_guidance(&mut self) -> bool {
        if self.settings.tray_guidance_shown || self.tray_guidance.is_some() {
            return false;
        }
        self.tray_guidance = Some(Message::new(
            "Faustx はトレイで動作中です。終了はトレイアイコンの右クリックメニューから行えます",
            "Faustx is still running in the tray. Quit from the tray icon's right-click menu.",
        ));
        true
    }

    pub fn mark_tray_guidance_shown(&mut self) {
        self.settings.tray_guidance_shown = true;
        self.persist_settings();
    }

    pub fn set_grouped_listings(&mut self, grouped: bool) {
        self.settings.grouped_listings = grouped;
        self.save_settings();
    }

    pub fn set_unique_seller_listings(&mut self, unique: bool) {
        self.settings.unique_seller_listings = unique;
        self.save_settings();
    }

    pub fn resume_settings_saving(&mut self) {
        let Some(directory) = self.data_dir.as_deref() else {
            return;
        };
        if self.settings_warning.is_none() {
            return;
        }
        match self.settings.resume_saving(directory) {
            Ok(()) => {
                self.saved_settings = self.settings.clone();
                self.settings_warning = None;
                self.settings_save_warning = None;
            }
            Err(error) => {
                let warning = format!("settings.json · {error}");
                log::warn!("settings.json recovery failed: {}", error.kind());
                self.settings_save_warning = Some(warning);
            }
        }
    }

    pub(super) fn save_settings(&mut self) {
        if let Some(directory) = &self.data_dir
            && self.settings_warning.is_none()
            && self.settings != self.saved_settings
        {
            match self.settings.save(directory) {
                Ok(()) => {
                    self.saved_settings = self.settings.clone();
                    self.settings_save_warning = None;
                }
                Err(error) => {
                    let warning = format!("settings.json · {error}");
                    if self.settings_save_warning.as_deref() != Some(&warning) {
                        log::warn!("settings.json save failed: {}", error.kind());
                    }
                    self.settings_save_warning = Some(warning);
                }
            }
        }
    }

    pub fn reload_themes(&mut self) {
        self.themes = Themes::load(self.data_dir.as_deref());
        if !self.themes.warnings.is_empty() {
            log::warn!(
                "custom theme reload warnings={}",
                self.themes.warnings.len()
            );
        }
    }

    pub fn open_themes_directory(&self, cx: &mut Context<Self>) {
        let Some(directory) = self.data_dir.as_deref().map(theme::themes_directory) else {
            return;
        };
        let task = cx.background_spawn(async move {
            fs::create_dir_all(&directory)?;
            faustx_win32::open_in_explorer(&directory, false)?;
            Ok::<(), io::Error>(())
        });
        cx.spawn(async move |model, cx| {
            let status = match task.await {
                Ok(()) => Message::new("テーマフォルダを開きました", "Themes folder opened"),
                Err(error) => Message::new(
                    format!("テーマフォルダを開けませんでした · {error}"),
                    format!("Could not open the themes folder · {error}"),
                ),
            };
            drop(model.update(cx, |model, cx| {
                model.status = status;
                cx.notify();
            }));
        })
        .detach();
    }

    pub fn selected_theme_id(&self) -> &str {
        if self.themes.find(&self.settings.theme_id).is_some() {
            &self.settings.theme_id
        } else {
            theme::DEFAULT_ID
        }
    }

    pub fn configured_font_family(&self) -> Option<&str> {
        self.settings.font_family.as_deref().or_else(|| {
            self.themes
                .find(self.selected_theme_id())?
                .font_family
                .as_deref()
        })
    }

    pub fn load_available_fonts(&mut self, list: impl FnOnce() -> Vec<String>) -> bool {
        if self.available_fonts.is_some() {
            return false;
        }
        let mut fonts = list();
        fonts.sort_unstable();
        fonts.dedup();
        self.available_fonts = Some(fonts);
        true
    }

    pub fn available_fonts(&self) -> &[String] {
        self.available_fonts.as_deref().unwrap_or_default()
    }

    pub fn installed_font_family(&self, family: &str) -> Option<&str> {
        self.available_fonts()
            .iter()
            .find(|name| name.as_str() == family)
            .or_else(|| {
                self.available_fonts()
                    .iter()
                    .find(|name| name.eq_ignore_ascii_case(family))
            })
            .map(String::as_str)
    }

    pub fn resolved_font_family(&self) -> &str {
        let configured = self.configured_font_family();
        if self.available_fonts().is_empty() {
            return configured.unwrap_or(theme::DEFAULT_FONT_FAMILY);
        }
        let japanese = (self.locale == Locale::Ja).then_some(theme::JAPANESE_FONT_FAMILY);
        [configured, japanese, Some(theme::DEFAULT_FONT_FAMILY)]
            .into_iter()
            .flatten()
            .find_map(|family| self.installed_font_family(family))
            .unwrap_or(".SystemUIFont")
    }

    pub fn unavailable_font_family(&self) -> Option<&str> {
        self.configured_font_family().filter(|family| {
            !self.available_fonts().is_empty() && self.installed_font_family(family).is_none()
        })
    }

    pub fn resolved_font_size(&self) -> u8 {
        self.settings
            .font_size
            .or_else(|| self.themes.find(self.selected_theme_id())?.font_size)
            .unwrap_or(theme::DEFAULT_FONT_SIZE)
            .clamp(theme::MIN_FONT_SIZE, theme::MAX_FONT_SIZE)
    }

    pub fn appearance(&self) -> theme::Appearance {
        theme::Appearance {
            palette: self.themes.palette(self.selected_theme_id()),
            font_family: self.resolved_font_family().into(),
            font_size: self.resolved_font_size(),
        }
    }

    pub fn select_font_family(&mut self, family: Option<String>) {
        self.settings.font_family = family;
        self.settings.normalize_typography();
    }

    pub fn select_font_size(&mut self, size: Option<u8>) {
        self.settings.font_size = size;
        self.settings.normalize_typography();
    }

    pub fn select_theme(&mut self, id: &str) {
        if self.themes.find(id).is_some() {
            id.clone_into(&mut self.settings.theme_id);
        }
    }
}
