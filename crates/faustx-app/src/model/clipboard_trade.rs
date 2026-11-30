use std::time::{Duration, Instant};

use faustx_core::trade_import::{ImportedTrade, official_trade_url_has_query, parse_trade_import};

use crate::worker::{OfficialImport, SavedAction, Search};

use super::{Message, Model};

pub(crate) enum ClipboardTradeNotice {
    Offer(Box<Search>),
    AlreadySaved(String),
    MissingQuery,
    InvalidQuery,
}

#[derive(Default)]
pub(crate) struct ClipboardTrade {
    last_url: Option<String>,
    pub notice: Option<(u32, ClipboardTradeNotice)>,
    saving: Option<u32>,
    feedback: Option<(Message, Instant)>,
}

impl ClipboardTrade {
    pub fn feedback(&self) -> Option<&Message> {
        self.feedback.as_ref().map(|(message, _)| message)
    }

    pub fn expire_feedback(&mut self, now: Instant) -> bool {
        if self
            .feedback
            .as_ref()
            .is_some_and(|(_, expiry)| now >= *expiry)
        {
            self.feedback = None;
            return true;
        }
        false
    }
}

impl Model {
    pub fn watches_copied_trade_urls(&self) -> bool {
        self.settings.offer_copied_trade_urls && self.settings.toast_notifications
    }

    pub fn set_offer_copied_trade_urls(&mut self, enabled: bool) {
        self.settings.offer_copied_trade_urls = enabled;
        if !enabled {
            self.clear_copied_trade_notices();
        }
    }

    pub(super) fn clear_copied_trade_notices(&mut self) {
        self.clipboard_trade = ClipboardTrade::default();
    }

    pub fn dismiss_toasts(&mut self) {
        self.crash_notice = None;
        self.tray_guidance = None;
        self.workflow.dismiss_toasts();
        self.clipboard_trade.notice = None;
        self.clipboard_trade.feedback = None;
        self.clipboard_trade.saving = None;
    }

    pub fn dismiss_copied_trade_notice(&mut self, sequence: u32) {
        if self
            .clipboard_trade
            .notice
            .as_ref()
            .is_some_and(|(id, _)| *id == sequence)
        {
            self.clipboard_trade.notice = None;
        }
    }

    pub fn notice_copied_trade_url(&mut self, sequence: u32, input: &str) -> bool {
        let input = input.trim().trim_start_matches('\u{feff}').trim_start();
        if !self.watches_copied_trade_urls()
            || self.clipboard_trade.last_url.as_deref() == Some(input)
        {
            return false;
        }
        let Some(has_query) = official_trade_url_has_query(input) else {
            return false;
        };
        let notice = if has_query {
            let Some(catalog) = &self.dictionary else {
                return false;
            };
            match parse_trade_import(input, self.market.game, self.locale, catalog) {
                Ok(imported) => {
                    let search = self.imported_search(imported);
                    if search.is_saved(self.local.saved.get(search.query.game), catalog) {
                        ClipboardTradeNotice::AlreadySaved(search.title)
                    } else {
                        ClipboardTradeNotice::Offer(Box::new(search))
                    }
                }
                Err(_) => ClipboardTradeNotice::InvalidQuery,
            }
        } else {
            ClipboardTradeNotice::MissingQuery
        };
        self.clipboard_trade.last_url = Some(input.to_owned());
        self.clipboard_trade.notice = Some((sequence, notice));
        true
    }

    pub(super) fn imported_search(&self, imported: ImportedTrade) -> Search {
        Search {
            league: imported
                .league
                .unwrap_or_else(|| self.active_league(imported.query.game).to_owned()),
            query: imported.query,
            title: imported.title,
            appraisal: None,
        }
    }

    pub fn save_copied_trade(&mut self, sequence: u32) {
        if !self.watches_copied_trade_urls() || !self.can_submit() {
            return;
        }
        let Some((id, ClipboardTradeNotice::Offer(search))) = &self.clipboard_trade.notice else {
            return;
        };
        if *id != sequence {
            return;
        }
        let search = search.as_ref().clone();
        self.clipboard_trade.saving = Some(sequence);
        self.save_action(SavedAction::ImportOfficial(
            search,
            OfficialImport::Clipboard,
        ));
    }

    pub(super) fn finish_copied_trade_save(&mut self, saved: Option<bool>) {
        let Some(sequence) = self.clipboard_trade.saving.take() else {
            return;
        };
        let feedback = match saved {
            Some(saved) => {
                self.dismiss_copied_trade_notice(sequence);
                if saved {
                    Message::new("公式検索を保存しました", "Official search saved")
                } else {
                    Message::new("公式検索は保存済みです", "Official search already saved")
                }
            }
            None => Message::new(
                "公式検索を保存できませんでした",
                "Could not save the official search",
            ),
        };
        self.clipboard_trade.feedback = Some((feedback, Instant::now() + Duration::from_secs(5)));
    }
}
