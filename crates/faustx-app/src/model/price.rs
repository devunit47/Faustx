use std::time::{Duration, Instant};

use faustx_core::{
    RangeFilter, ReferenceError, ReferencePriceResult, TradeQuery, official_trade_url,
    trade_client::{LISTINGS_PER_FETCH, PriceCheckResult},
    trade_conditions::{ConditionEdits, ConditionField, apply_edits},
};
use faustx_win32::open_url_in_browser;
use gpui_kit::{AsyncApp, BackgroundExecutor, Task, WeakEntity};

use super::{Message, Model, PendingResult, display_item_name, selection::parse_bound};
use crate::{
    listing_sort::ListingSort,
    worker::{Job, ListingMarket, PricesOutput, Search, TradeWait, TradeWaitReason},
};

impl Model {
    pub fn clear_prices(&mut self) {
        if self.in_flight_trade.as_ref().is_some_and(|request| {
            request.results_revision == self.price_results_revision
                && self.status == request.loading_message
        }) {
            self.status = conditions_changed();
        }
        self.replace_prices(None);
        self.appraisal_requests.trade = false;
    }

    pub fn replace_prices(&mut self, prices: Option<PriceCheckResult>) {
        self.prices = prices;
        self.listing_market = ListingMarket::default();
        self.listing_sort = ListingSort::default();
        self.price_results_revision = self.price_results_revision.wrapping_add(1);
    }

    pub(super) fn clear_reference_price(&mut self) {
        self.reference_price = None;
        self.appraisal_requests.reference = false;
        if matches!(
            self.pending_result,
            Some(PendingResult::ReferencePrice { .. })
        ) {
            self.pending_result = None;
        }
    }

    pub(super) fn price_filters_changed(&mut self) {
        self.price_filters_dirty = true;
        self.clear_prices();
    }

    pub fn trade_retry_wait(&self) -> Option<Duration> {
        self.trade_retry_deadline()
            .and_then(|until| until.checked_duration_since(Instant::now()))
            .filter(|wait| !wait.is_zero())
    }

    pub(crate) fn trade_retry_deadline(&self) -> Option<Instant> {
        self.trade_retry.map(|(until, _)| until)
    }

    pub(crate) fn trade_retry_notice(&self) -> Option<Message> {
        let (_, reason) = self.trade_retry?;
        let wait = self.trade_retry_wait()?;
        let seconds = wait.as_secs() + u64::from(wait.subsec_nanos() != 0);
        let (ja, en) = match reason {
            TradeWaitReason::Site => ("429", "429"),
            TradeWaitReason::LocalPace => ("制限予防待機", "Pacing"),
        };
        Some(Message::new(
            format!("{ja} · {seconds} 秒後に再試行"),
            format!("{en} · retry in {seconds} s"),
        ))
    }

    pub(super) fn trade_rate_limited(&self) -> bool {
        self.trade_retry_wait().is_some()
    }

    pub fn can_hover_search(&self, input_pending: bool, roll_dragging: bool) -> bool {
        self.price_filters_dirty
            && (self.item.is_some() || self.external_search.is_some())
            && self.can_submit()
            && !self.trade_rate_limited()
            && !input_pending
            && !roll_dragging
            && !self.has_uncommitted_price_filters()
    }

    pub(super) fn can_auto_search_item(&self) -> bool {
        self.settings.auto_search_on_hotkey
            && !self.trade_rate_limited()
            && self
                .item
                .as_ref()
                .is_some_and(|item| item.can_auto_search(self.settings.auto_search_rare_on_hotkey))
    }

    pub(super) fn defer_trade_searches(&mut self, wait: TradeWait) {
        let retry = Instant::now()
            .checked_add(Duration::from_secs(wait.seconds))
            .map(|until| (until, wait.reason));
        self.trade_retry = self.trade_retry.max(retry);
        self.appraisal_requests.trade = false;
    }

    pub(super) fn run_pending_appraisal(&mut self) {
        if self.appraisal_requests.trade && self.can_submit() {
            self.appraisal_requests.trade = false;
            if self.can_auto_search_item() {
                self.search_prices();
            }
        }
        if self.appraisal_requests.reference && self.can_submit() {
            self.appraisal_requests.reference = false;
            self.request_reference_price(true);
        }
    }

    pub fn search_prices(&mut self) {
        if !self.has_uncommitted_price_filters()
            && let Some(search) = self.current_search()
        {
            self.submit_price_search(search);
        }
    }

    pub(super) fn submit_price_search(&mut self, search: Search) {
        let id = self.last_trade_request_id.wrapping_add(1);
        self.submit(Job::Prices(search, self.locale, id), searching());
    }

    pub fn official_external_search(&self) -> Option<&Search> {
        self.external_search
            .as_ref()
            .filter(|search| self.item.is_none() && search.query.raw_official_payload.is_some())
    }

    pub(super) fn edited_external_search(
        &self,
        edits: &ConditionEdits,
    ) -> Result<Option<Search>, &'static str> {
        let Some(mut search) = self.official_external_search().cloned() else {
            return Ok(None);
        };
        if !edits.is_empty()
            && let Some(payload) = &search.query.raw_official_payload
        {
            search.query.raw_official_payload = Some(apply_edits(payload, edits)?);
        }
        Ok(Some(search))
    }

    pub fn search_external_prices(&mut self, edits: &ConditionEdits) -> Result<(), &'static str> {
        if self.can_submit()
            && let Some(search) = self.edited_external_search(edits)?
        {
            self.submit_price_search(search.clone());
            if self.busy {
                self.external_search = Some(search);
                if !edits.is_empty() {
                    // Removals can shift group and filter indices in the draft.
                    self.item_revision = self.item_revision.wrapping_add(1);
                }
            }
        }
        Ok(())
    }

    pub(super) fn has_uncommitted_price_filters(&self) -> bool {
        self.item
            .as_ref()
            .is_some_and(|item| item.invalid_price_range() || item.has_uncommitted_minimum())
    }

    pub fn fetch_more_prices(&mut self) {
        if !self.can_submit() || self.trade_rate_limited() {
            return;
        }
        if let Some(prices) = &self.prices
            && !prices.remaining_ids.is_empty()
        {
            self.submit(
                Job::FetchMorePrices {
                    request_id: self.last_trade_request_id.wrapping_add(1),
                    game: self
                        .external_search
                        .as_ref()
                        .map_or(self.market.game, |search| search.query.game),
                    search_id: prices.search_id.clone(),
                    ids: prices.remaining_ids[..prices.remaining_ids.len().min(LISTINGS_PER_FETCH)]
                        .to_vec(),
                    locale: self.locale,
                    viscera_grade: self.item.as_ref().map_or_else(
                        || {
                            self.external_search
                                .as_ref()
                                .and_then(|search| search.query.viscera_grade)
                        },
                        |selection| {
                            selection
                                .options
                                .viscera_grade
                                .or(selection.item.viscera_grade)
                        },
                    ),
                },
                Message::new("追加の出品を取得中…", "Loading more listings…"),
            );
        }
    }

    pub fn search_reference_price(&mut self) {
        if self.reference_price.is_some() {
            self.refresh_reference_price();
        } else {
            self.request_reference_price(false);
        }
    }

    pub fn refresh_reference_price(&mut self) {
        self.submit_reference_price(false, true);
    }

    fn request_reference_price(&mut self, automatic: bool) {
        self.submit_reference_price(automatic, false);
    }

    fn submit_reference_price(&mut self, automatic: bool, force_refresh: bool) {
        if self.can_submit()
            && let Some(selection) = &self.item
        {
            let message = if automatic {
                self.status.clone()
            } else if force_refresh {
                Message::new("参考価格を更新中…", "Refreshing reference price…")
            } else {
                Message::new("参考価格を取得中…", "Loading reference price…")
            };
            self.submit(
                Job::ReferencePrice {
                    market: self.market.clone(),
                    item: Box::new(selection.item.clone()),
                    force_refresh,
                },
                message,
            );
            if self.busy {
                if !force_refresh {
                    self.reference_price = None;
                }
                self.pending_result = Some(PendingResult::ReferencePrice { automatic });
            }
        }
    }

    pub(super) fn current_search(&self) -> Option<Search> {
        self.item.as_ref().map_or_else(
            || self.external_search.clone(),
            |item| {
                let appraisal = item.snapshot();
                Some(Search {
                    query: appraisal.build_query(),
                    league: self.market.league.clone(),
                    title: display_item_name(&item.item, self.locale),
                    appraisal: Some(appraisal),
                })
            },
        )
    }

    pub fn price_browser_url(&self) -> String {
        if let Some(prices) = &self.prices {
            return prices.official_trade_url.clone();
        }
        if let Some(catalog) = &self.dictionary
            && let Some(search) = self.current_search()
        {
            return search
                .query
                .official_browser_url(catalog, self.locale, &search.league, None);
        }
        let page = official_trade_url(self.market.game, self.locale, &self.market.league, "");
        page.trim_end_matches('/').to_owned()
    }

    pub async fn open_trade_url(
        model: WeakEntity<Self>,
        url: String,
        cx: &mut AsyncApp,
    ) -> Message {
        // The shell can dispatch Windows messages while it resolves the default
        // browser. Keep it off GPUI's thread, even when called from a click handler.
        let result = Self::launch_browser(cx.background_executor(), url, open_url_in_browser).await;
        let message = match result {
            Ok(()) => Message::new(
                "公式 Trade をブラウザで開きました",
                "Opened official Trade in the browser",
            ),
            Err(error) => Message::new(
                format!("ブラウザ起動に失敗しました · {error}"),
                format!("Could not open the browser · {error}"),
            ),
        };
        drop(model.update(cx, |model, cx| {
            model.status = message.clone();
            cx.notify();
        }));
        message
    }

    pub(super) fn launch_browser(
        executor: &BackgroundExecutor,
        url: String,
        open: impl FnOnce(&str) -> std::io::Result<()> + Send + 'static,
    ) -> Task<std::io::Result<()>> {
        executor.spawn(async move { open(&url) })
    }

    pub(super) fn apply_reference_price(
        &mut self,
        result: Result<ReferencePriceResult, ReferenceError>,
    ) -> Message {
        let Some(PendingResult::ReferencePrice { automatic }) = self.pending_result else {
            return conditions_changed();
        };
        self.pending_result = None;
        if automatic && matches!(result, Err(ReferenceError::Unavailable)) {
            return self.status.clone();
        }
        let message = match &result {
            Ok(ReferencePriceResult::Quote(_)) => {
                Message::new("参考価格を取得しました", "Reference price loaded")
            }
            Ok(ReferencePriceResult::Unidentified { .. }) => {
                Message::new("未鑑定候補を表示しました", "Unidentified candidates loaded")
            }
            Err(_) => Message::new(
                "参考価格を取得できませんでした",
                "Reference price unavailable",
            ),
        };
        let keep_trade_status = automatic && self.prices.is_some();
        self.reference_price = Some(result);
        if keep_trade_status {
            self.status.clone()
        } else {
            message
        }
    }

    pub(super) fn apply_prices(&mut self, output: PricesOutput) -> Message {
        self.apply_price_history(output.history, output.history_warning);
        let count = output.prices.summary.count;
        self.price_search_status = output.search.query.status;
        if self.item.is_none() {
            self.external_search = Some(output.search);
        }
        self.replace_prices(Some(output.prices));
        self.listing_market = output.listing_market;
        Message::new(
            format!("価格付き出品を {count} 件取得しました"),
            format!("Fetched {count} priced listings"),
        )
    }
}

pub(super) fn edit_search_price(
    query: &mut TradeQuery,
    edits: &ConditionEdits,
) -> Result<(), &'static str> {
    use ConditionField::{Max, Min, Option as Currency};

    let parse = |field, current| match edits.price.get(&field) {
        Some(text) => parse_bound(text.as_deref().unwrap_or_default())
            .map_err(|_| "検索価格に有限の数値を入力してください / Enter a finite search price."),
        None => Ok(current),
    };
    let range = RangeFilter {
        min: parse(Min, query.price_range.min)?,
        max: parse(Max, query.price_range.max)?,
    };
    if !range.is_valid_price() {
        return Err(
            "検索価格は 0 以上の有限値で、最小値は最大値以下にしてください / Enter finite nonnegative search prices with Min ≤ Max.",
        );
    }
    query.price_range = range;
    if let Some(currency) = edits.price.get(&Currency) {
        query.price_currency.clone_from(currency);
    }
    Ok(())
}

pub(super) fn searching() -> Message {
    Message::new("公式 Trade を検索中…", "Searching official Trade…")
}

pub(super) fn conditions_changed() -> Message {
    Message::new(
        "条件が変更されました。新しい条件で実行できます",
        "Conditions changed. Run again with the current values.",
    )
}
