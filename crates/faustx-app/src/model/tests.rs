mod appraisal;
mod bookmark_edits;
mod currency_rates;
mod filters;
mod market;
mod preferences;
mod prices;
mod properties;
mod rolls;
mod saved;
mod special_items;
mod workflow;

use std::{
    collections::BTreeMap,
    sync::{Arc, mpsc},
};

use faustx_core::{
    CoreService, GameSavedTrades, SavedTradeStore,
    live_search::BookmarkKey,
    trade_client::{PriceCheckResult, PriceSummary},
};

use super::Model;
use crate::worker::{Event, Job, LocalData, Output};

const ITEM: &str = "Item Class: Rings\nRarity: Rare\nStorm Coil\nTwo-Stone Ring\n--------\nItem Level: 84\n--------\n+80 to maximum Life\n+20 to maximum Life";

fn ready_model() -> (Model, mpsc::Receiver<Job>) {
    let (sender, jobs) = mpsc::channel();
    let mut model = Model::new(Some(Arc::new(sender)), None);
    model.receive(Event::Ready {
        dictionary: CoreService::default().dictionary(),
        catalog_file_modified_at: None,
        catalog_syncing: Vec::new(),
        local: LocalData::default(),
        warnings: Vec::new(),
    });
    (model, jobs)
}

fn receive_poe1_saved(model: &mut Model, store: SavedTradeStore, edited: Option<BookmarkKey>) {
    model.receive(Event::Complete(Ok(Output::Saved {
        saved: GameSavedTrades {
            poe1: store,
            ..GameSavedTrades::default()
        },
        imported: None,
        edited,
        saved_game: None,
    })));
}

fn empty_result() -> PriceCheckResult {
    PriceCheckResult {
        search_id: "mock".into(),
        remaining_ids: Vec::new(),
        total: Some(0),
        listings: Vec::new(),
        summary: PriceSummary {
            count: 0,
            by_currency: BTreeMap::new(),
        },
        official_trade_url: "https://www.pathofexile.com/trade/search/Standard/mock".into(),
    }
}
