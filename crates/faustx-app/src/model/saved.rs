use super::{ItemSelection, Message, Model, bilingual_name, price::edit_search_price};
use crate::worker::{HISTORY_FILE, Job, SavedAction, SavedImportSummary, Search};

#[cfg(test)]
use faustx_core::SavedTradeFolder;
use faustx_core::live_search::BookmarkKey;
use faustx_core::service::LookupHit;
use faustx_core::trade_conditions::{ConditionEdits, apply_edits};
use faustx_core::trade_import::ImportedTrade;
use faustx_core::{
    BookmarkPatch, GameSavedTrades, GameVersion, LEGACY_SAVED_TRADES_FILE, MarketScope,
    SavedAppraisal, SavedTradeBookmark, TradeQuery, TradeRarity,
};
use faustx_data::{CatalogView, normalize};
use std::collections::HashMap;

impl Model {
    pub fn history_title(&self, entry: &faustx_core::SearchHistoryEntry) -> String {
        let query = &entry.query;
        if matches!(
            query.rarity,
            Some(
                TradeRarity::Normal
                    | TradeRarity::Magic
                    | TradeRarity::Rare
                    | TradeRarity::NonUnique
            )
        ) {
            if let Some(id) = &query.item_identity
                && let Some(catalog) = &self.dictionary
                && let Some(base) = catalog.items().find(|item| {
                    item.game == query.game
                        && item.id == *id
                        && item.kind == faustx_data::ItemKind::BaseType
                })
            {
                return bilingual_name(Some(&base.name.to_owned()), &entry.title, self.locale);
            }
            if let Some(base) = &query.base_type
                && !entry.title.contains(" / ")
            {
                return base.clone();
            }
        }
        entry.title.clone()
    }

    pub fn replay_search(&mut self, search: Search) {
        self.replay_search_from(search, None);
    }

    pub fn replay_bookmark(&mut self, mut search: Search, id: String) {
        self.active_league(search.query.game)
            .clone_into(&mut search.league);
        self.replay_search_from(search, Some(id));
    }

    fn replay_search_from(&mut self, mut search: Search, bookmark_id: Option<String>) {
        if !self.can_submit() {
            return;
        }
        if self.market.game != search.query.game {
            self.editing_bookmark = None;
        }
        let market = MarketScope {
            game: search.query.game,
            league: search.league.clone(),
        };
        let market_changed = self.market != market;
        self.market = market;
        self.clipboard_pending = None;
        self.clear_market_results(market_changed);
        self.price_bookmark = bookmark_id.map(|id| (search.query.game, id));
        let catalog = self
            .dictionary
            .as_ref()
            .map(|catalog| catalog.as_ref() as &dyn CatalogView);
        self.item = SavedAppraisal::restore(
            &search.query,
            &search.title,
            search.appraisal.take(),
            catalog,
        )
        .map(|snapshot| ItemSelection::from_snapshot(snapshot, catalog));
        self.item_revision = self.item_revision.wrapping_add(1);
        self.price_filters_dirty = false;
        if let Some(item) = &self.item {
            search.appraisal = Some(item.snapshot());
        } else {
            self.external_search = Some(search.clone());
        }
        // The first request uses the saved query, even if the snapshot includes
        // an uncommitted input. Subsequent searches use the current controls.
        self.submit_price_search(search);
        self.ensure_major_currency_rate();
    }

    pub fn lookup_browser_url(&self, hit: &LookupHit) -> Option<String> {
        let catalog = self.dictionary.as_ref()?;
        let query = faustx_core::query_from_lookup_hit(hit, catalog)?;
        Some(query.official_browser_url(catalog, self.locale, self.active_league(hit.game), None))
    }

    pub fn save_lookup(&mut self, hit: LookupHit) {
        let league = self.active_league(hit.game).to_owned();
        let folder = self.saved_folder(hit.game).map(str::to_owned);
        self.submit(
            Job::LookupSave(hit, league, self.locale, folder),
            Message::new("条件を保存中…", "Saving search conditions…"),
        );
    }

    pub fn save_prices(&mut self) {
        if self.can_save_prices()
            && let Some(search) = self.current_search()
        {
            let folder = self.saved_folder(search.query.game).map(str::to_owned);
            self.save_action(SavedAction::Add(search, folder));
        }
    }

    pub fn can_save_prices(&self) -> bool {
        self.can_submit()
            && (self.item.is_some() || self.external_search.is_some())
            && !self.has_uncommitted_price_filters()
    }

    fn price_bookmark(&self) -> Option<&SavedTradeBookmark> {
        let (game, id) = self
            .price_bookmark
            .as_ref()
            .filter(|(game, _)| *game == self.market.game)?;
        self.saved_bookmark(*game, id)
    }

    pub fn price_bookmark_title(&self) -> Option<String> {
        self.price_bookmark()
            .map(|bookmark| self.saved_bookmark_title(bookmark))
    }

    pub fn can_overwrite_prices(&self) -> bool {
        self.can_save_prices() && self.price_bookmark().is_some()
    }

    pub fn overwrite_prices(&mut self) {
        if self.can_overwrite_prices()
            && let Some((game, id)) = self.price_bookmark.clone()
            && let Some(search) = self.current_search()
        {
            self.save_action(SavedAction::Edit(
                game,
                id,
                BookmarkPatch {
                    query: Some(search.query),
                    appraisal: search.appraisal,
                    ..BookmarkPatch::default()
                },
            ));
        }
    }

    fn imported_search(&self, imported: ImportedTrade) -> Search {
        Search {
            league: imported
                .league
                .unwrap_or_else(|| self.active_league(imported.query.game).to_owned()),
            query: imported.query,
            title: imported.title,
            appraisal: None,
        }
    }

    pub fn import_official_clipboard(&mut self, result: Result<Option<String>, String>) {
        if !self.can_submit() {
            return;
        }
        let text = match result {
            Ok(Some(text))
                if !text
                    .trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
                    .is_empty() =>
            {
                text
            }
            Ok(_) => {
                self.status = Message::new(
                    "クリップボードに公式 Trade URL または JSON がありません",
                    "The clipboard contains no official Trade URL or JSON",
                );
                return;
            }
            Err(error) => {
                self.status = error.split_once(" / ").map_or_else(
                    || {
                        Message::new(
                            format!("クリップボード読込に失敗しました · {error}"),
                            format!("Could not read the clipboard · {error}"),
                        )
                    },
                    |(ja, en)| Message::new(ja, en),
                );
                return;
            }
        };
        let Some(catalog) = &self.dictionary else {
            return;
        };
        match faustx_core::trade_import::parse_trade_import(
            &text,
            self.market.game,
            self.locale,
            catalog,
        ) {
            Ok(imported) => {
                let folder = self.saved_folder(imported.query.game).map(str::to_owned);
                self.save_action(SavedAction::ImportOfficial(
                    self.imported_search(imported),
                    folder,
                ));
            }
            Err(error) => {
                let (ja, en) = error.split_once(" / ").unwrap_or((error, error));
                self.status = Message::new(ja, en);
            }
        }
    }

    pub fn saved_folder(&self, game: GameVersion) -> Option<&str> {
        self.saved_folders[usize::from(game == GameVersion::Poe2)].as_deref()
    }

    pub fn set_saved_folder(&mut self, game: GameVersion, folder: Option<String>) {
        self.saved_folders[usize::from(game == GameVersion::Poe2)] = folder;
    }

    fn saved_item_name(
        &self,
        query: &TradeQuery,
    ) -> Option<&(faustx_data::LocalizedText, [String; 2])> {
        let (Some(id), Some(catalog)) = (query.item_identity.as_deref(), &self.dictionary) else {
            return None;
        };
        let names = self.saved_item_names.get_or_init(|| {
            let mut names = HashMap::<_, HashMap<_, _>>::new();
            let items = catalog
                .items()
                .map(|entry| (entry.game, entry.id, entry.name));
            let currencies = catalog
                .currencies()
                .map(|entry| (entry.game, entry.id, entry.name));
            for (game, id, name) in items.chain(currencies) {
                names
                    .entry(game)
                    .or_default()
                    .entry(id.to_owned())
                    .or_insert_with(|| (name.to_owned(), [normalize(name.ja), normalize(name.en)]));
            }
            names
        });
        names.get(&query.game).and_then(|entries| entries.get(id))
    }

    pub fn saved_item_name_matches(&self, query: &TradeQuery, normalized_text: &str) -> bool {
        self.saved_item_name(query)
            .is_some_and(|(_, names)| names.iter().any(|name| name.contains(normalized_text)))
    }

    pub fn saved_bookmark_title(&self, bookmark: &SavedTradeBookmark) -> String {
        if let Some((name, _)) = self.saved_item_name(&bookmark.query) {
            let title = bookmark.title.trim();
            if title == name.ja || title == name.en {
                return bilingual_name(Some(name), &bookmark.title, self.locale);
            }
        }
        bookmark.title.clone()
    }

    #[cfg(test)]
    pub fn saved_bookmarks(
        &self,
        query: &str,
    ) -> impl Iterator<Item = (&SavedTradeFolder, &SavedTradeBookmark)> {
        self.local
            .saved
            .get(self.market.game)
            .filter_bookmarks(None, query)
            .into_iter()
            .filter(|(folder, _)| {
                self.saved_folder(self.market.game)
                    .is_none_or(|id| folder.id == id)
            })
    }

    pub fn save_action(&mut self, action: SavedAction) {
        self.submit(
            Job::Saved(action),
            Message::new("保存トレードを処理中…", "Working with saved trades…"),
        );
    }

    #[cfg(test)]
    pub fn external_bookmark_id(&self) -> Option<&str> {
        self.official_external_search()?;
        self.price_bookmark.as_ref().map(|(_, id)| id.as_str())
    }

    pub fn can_save_external_bookmark(&self) -> bool {
        self.official_external_search().is_some() && self.can_overwrite_prices()
    }

    pub fn save_external_bookmark(&mut self, edits: &ConditionEdits) -> Result<(), &'static str> {
        // The active query still identifies the displayed search results.
        if self.can_save_external_bookmark()
            && let Some((game, id)) = self.price_bookmark.clone()
            && let Some(search) = self.edited_external_search(edits)?
        {
            self.save_action(SavedAction::Edit(
                game,
                id,
                BookmarkPatch {
                    query: Some(search.query),
                    ..BookmarkPatch::default()
                },
            ));
        }
        Ok(())
    }

    pub(super) fn saved_bookmark(
        &self,
        game: GameVersion,
        id: &str,
    ) -> Option<&SavedTradeBookmark> {
        self.local.saved.find_bookmark(game, id)
    }

    pub fn save_bookmark_edit(
        &mut self,
        game: GameVersion,
        id: &str,
        mut patch: BookmarkPatch,
        edits: &ConditionEdits,
    ) -> Result<(), &'static str> {
        if !edits.is_empty() {
            let Some(query) = self
                .saved_bookmark(game, id)
                .map(|bookmark| &bookmark.query)
            else {
                return Err("保存トレードが見つかりません / The saved trade was not found.");
            };
            let mut updated = query.clone();
            if let Some(payload) = &query.raw_official_payload {
                updated.raw_official_payload = Some(apply_edits(payload, edits)?);
            } else {
                edit_search_price(&mut updated, edits)?;
            }
            if updated != *query {
                patch.query = Some(updated);
            }
        }
        self.save_action(SavedAction::Edit(game, id.to_owned(), patch));
        Ok(())
    }

    pub fn import_clipboard(&mut self, result: Result<Option<String>, String>) {
        if self.can_submit() {
            match result {
                Ok(Some(text)) if !text.trim().is_empty() => {
                    self.save_action(SavedAction::Import(self.market.game, text));
                }
                Ok(_) => {
                    self.status = Message::new(
                        "クリップボードに JSON がありません",
                        "The clipboard contains no JSON",
                    );
                }
                Err(error) => {
                    self.status = Message::new(
                        format!("クリップボード読込に失敗しました · {error}"),
                        format!("Could not read the clipboard · {error}"),
                    );
                }
            }
        }
    }

    pub(super) fn apply_price_history(
        &mut self,
        history: Vec<faustx_core::SearchHistoryEntry>,
        warning: Option<String>,
    ) {
        self.local.history = history;
        self.clear_warning(HISTORY_FILE);
        if let Some(error) = warning {
            self.warnings.push(format!("{HISTORY_FILE} · {error}"));
        }
    }

    pub(super) fn apply_saved(
        &mut self,
        store: GameSavedTrades,
        imported: Option<SavedImportSummary>,
        edited: Option<&BookmarkKey>,
        saved_game: Option<GameVersion>,
    ) -> Message {
        for game in [GameVersion::Poe1, GameVersion::Poe2] {
            if self
                .saved_folder(game)
                .is_some_and(|id| !store.get(game).folders.iter().any(|folder| folder.id == id))
            {
                self.set_saved_folder(game, None);
            }
        }
        if self
            .editing_bookmark
            .as_ref()
            .is_some_and(|key| edited == Some(key) || store.find_bookmark(key.0, &key.1).is_none())
        {
            self.editing_bookmark = None;
        }
        if self
            .price_bookmark
            .as_ref()
            .is_some_and(|(game, id)| store.find_bookmark(*game, id).is_none())
        {
            self.price_bookmark = None;
        }
        self.workflow.reconcile(&store, edited);
        self.local.saved = store;
        self.clear_warning(LEGACY_SAVED_TRADES_FILE);
        if let Some(game) = saved_game.filter(|&game| game != self.market.game) {
            let game = crate::overlay::game_label(game);
            return Message::new(
                format!("{game} の保存トレードに追加しました（上部の切替で確認できます）"),
                format!("Added to {game} saved trades (switch game above to view)"),
            );
        }
        if let Some(SavedImportSummary { poe1, poe2 }) = imported {
            return Message::new(
                format!(
                    "PoE 1 に {} フォルダ・{} 件、PoE 2 に {} フォルダ・{} 件を追加しました",
                    poe1.added_folders,
                    poe1.added_bookmarks,
                    poe2.added_folders,
                    poe2.added_bookmarks,
                ),
                format!(
                    "PoE 1 (folders +{}, saved +{}) · PoE 2 (folders +{}, saved +{})",
                    poe1.added_folders,
                    poe1.added_bookmarks,
                    poe2.added_folders,
                    poe2.added_bookmarks,
                ),
            );
        }
        Message::new("保存トレードを更新しました", "Saved trades updated")
    }
}
