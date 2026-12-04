use faustx_core::{GameVersion, ItemRarity, Locale, ParsedItem, parse_item_text};
use faustx_data::CatalogView;

use super::{ItemSelection, Message, MinimumFilter, Model, PendingResult};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClipboardLoad {
    New,
    Same,
    Ignored,
}

impl Model {
    pub(super) fn refresh_item_from_dictionary(&mut self, game: GameVersion) {
        if let Some(catalog) = &self.dictionary
            && let Some(selection) = &mut self.item
            && selection.item.game == game
            && !selection.item.raw_text.is_empty()
            && let Ok(item) = parse_item_text(&selection.item.raw_text, catalog, Some(game))
        {
            let unidentified = item.is_unidentified_unique();
            if selection.refresh_item(item, Some(catalog), self.settings.auto_select_key_mods) {
                self.item_revision = self.item_revision.wrapping_add(1);
                let pending_trade = self.appraisal_requests.trade;
                let pending_reference = self.appraisal_requests.reference
                    || matches!(
                        self.pending_result,
                        Some(PendingResult::ReferencePrice { automatic: true })
                    );
                self.clear_prices();
                self.appraisal_requests.trade = pending_trade;
                self.clear_reference_price();
                self.appraisal_requests.reference = pending_reference;
            }
            if unidentified {
                self.appraisal_requests.reference = true;
            }
            self.run_pending_appraisal();
        }
    }

    pub(super) fn set_item(&mut self, item: Option<ParsedItem>) {
        self.external_search = None;
        self.price_bookmark = None;
        self.price_filters_dirty = false;
        self.item = item.map(|item| {
            let catalog = self
                .dictionary
                .as_ref()
                .map(|catalog| catalog.as_ref() as &dyn CatalogView);
            let mut selection = ItemSelection::new(item, catalog);
            if self.settings.auto_select_key_mods {
                selection.select_key_mods(catalog);
            }
            selection.restore_trade_filters(&self.settings);
            selection
        });
        self.item_revision = self.item_revision.wrapping_add(1);
        self.clear_reference_price();
    }

    pub fn update_trade_filters(&mut self, update: impl FnOnce(&mut ItemSelection)) {
        if let Some(selection) = &mut self.item {
            update(selection);
            self.capture_trade_filters();
            self.price_filters_changed();
        }
    }

    pub fn edit_trade_filters(&mut self, edit: impl FnOnce(&mut ItemSelection) -> bool) -> bool {
        let changed = self.item.as_mut().is_some_and(edit);
        if changed {
            self.price_filters_changed();
        }
        changed
    }

    pub fn edit_price_minimum(&mut self, filter: MinimumFilter, value: &str) {
        if let Some(item) = &mut self.item
            && item.minimum_text(filter).is_some_and(|text| text != value)
        {
            self.price_filters_dirty = true;
            if item.edit_minimum(filter, value) {
                self.clear_prices();
            }
        }
    }

    pub fn edit_price_range(&mut self, min: &str, max: &str) -> bool {
        let was_invalid = self.has_invalid_price_range();
        let changed = self.edit_trade_filters(|item| {
            let previous = item.options.price_range;
            item.edit_price_range(min, max) && item.options.price_range != previous
        });
        changed || was_invalid != self.has_invalid_price_range()
    }

    pub(super) fn has_invalid_price_range(&self) -> bool {
        self.item
            .as_ref()
            .is_some_and(ItemSelection::invalid_price_range)
    }

    fn capture_trade_filters(&mut self) {
        if let Some(selection) = &self.item {
            selection.save_trade_filters(&mut self.settings);
        }
    }

    pub fn load_manual_clipboard(&mut self, result: Result<Option<String>, String>) {
        self.apply_clipboard(result, None, false);
    }

    pub fn apply_hotkey_copy(
        &mut self,
        result: Result<Option<String>, String>,
        game: Option<GameVersion>,
    ) -> ClipboardLoad {
        self.apply_clipboard(result, game, true)
    }

    fn apply_clipboard(
        &mut self,
        result: Result<Option<String>, String>,
        game: Option<GameVersion>,
        automatic: bool,
    ) -> ClipboardLoad {
        match result {
            Ok(Some(text)) if !text.trim().is_empty() => {
                self.parse_clipboard(text, game, automatic)
            }
            Ok(_) if automatic => {
                self.status = Message::new(
                    "コピーできませんでした。PoE でアイテムにカーソルを合わせて再試行してください。PoE を管理者として実行している場合、Windows が自動コピーをブロックします。Faustx も同じ権限で起動するか、手動コピーを使ってください。",
                    "Could not copy the item. Hover over an item in PoE and try again. If PoE runs as administrator, Windows blocks automatic copy unless Faustx runs with matching privileges. You can also use Manual Copy mode.",
                );
                ClipboardLoad::Ignored
            }
            Ok(_) => {
                self.status = Message::new(
                    "クリップボードにテキストがありません",
                    "The clipboard contains no text",
                );
                ClipboardLoad::Ignored
            }
            Err(error) => {
                self.status = Message::new(
                    format!("クリップボード読込に失敗しました · {error}"),
                    format!("Could not read the clipboard · {error}"),
                );
                ClipboardLoad::Ignored
            }
        }
    }

    pub(super) fn parse_clipboard(
        &mut self,
        text: String,
        game: Option<GameVersion>,
        automatic: bool,
    ) -> ClipboardLoad {
        let game = game.unwrap_or(self.market.game);
        if automatic {
            if game == self.market.game
                && self
                    .item
                    .as_ref()
                    .is_some_and(|item| item.item.raw_text.trim().lines().eq(text.trim().lines()))
            {
                return ClipboardLoad::Same;
            }
            if faustx_core::detect_locale(text.trim_start().trim_start_matches('\u{feff}'))
                .is_none()
            {
                return ClipboardLoad::Ignored;
            }
        }
        let Some(catalog) = &self.dictionary else {
            if self.jobs.is_some() {
                self.clipboard_pending = Some((text, Some(game), automatic));
                return ClipboardLoad::New;
            }
            return ClipboardLoad::Ignored;
        };
        match parse_item_text(&text, catalog, Some(game)) {
            Ok(item) => {
                self.switch_game(item.game);
                let game = item.game;
                let catalog_miss = item.source_locale == Locale::Ja
                    && item.item_identity.is_none()
                    && item
                        .category
                        .as_deref()
                        .and_then(|category| category.split('.').next())
                        != Some("viscera");
                self.set_item(Some(item));
                self.clear_prices();
                self.status = Message::new("アイテムを読み込みました", "Item loaded");
                self.appraisal_requests.trade = automatic && self.can_auto_search_item();
                self.appraisal_requests.reference = self.item.as_ref().is_some_and(|selection| {
                    let item = &selection.item;
                    item.is_unidentified_unique()
                        || match item.rarity {
                            ItemRarity::Currency if selection.uses_currency_panel() => {
                                !automatic || self.settings.auto_search_on_hotkey
                            }
                            ItemRarity::Unique | ItemRarity::DivinationCard | ItemRarity::Gem => {
                                automatic && self.settings.auto_search_on_hotkey
                            }
                            _ => false,
                        }
                });
                self.run_pending_appraisal();
                if catalog_miss
                    && self.can_sync_catalog(game)
                    && !self.trade_rate_limited()
                    && self.catalog_miss_refreshed.insert(game)
                {
                    self.sync_catalog(game);
                }
                self.ensure_major_currency_rate();
                ClipboardLoad::New
            }
            Err(error) => {
                log::debug!("item parse failed game={game:?} reason={error}");
                self.status = Message::new(
                    format!("PoE アイテムを読み込めませんでした · {error}"),
                    format!("Could not parse a PoE item · {error}"),
                );
                ClipboardLoad::Ignored
            }
        }
    }
}
