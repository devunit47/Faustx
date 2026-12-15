use std::collections::BTreeSet;
use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

use faustx_core::exchange::{DIVINE_METADATA, base_metadata, latest_completed_hour};
use faustx_core::{
    AppraisalConditions, BookmarkFilter, ConvertCurrencyRequest, GameVersion, HistoryFilter,
    Locale, MarketCurrency, MarketScope, ParseItemRequest, QueryOptions, ReferenceTarget,
    SavedTradeBookmark, SavedTradeError, SavedTradeStore, SyncExchangeRequest, TargetPrice,
    TradeQuery,
    trade_import::{IMPORTED_FOLDER_TITLE, parse_trade_import},
};
use faustx_data::{LookupHit, LookupRequest};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::{HISTORY_FILE, McpServer};

#[derive(Debug)]
pub(crate) enum ToolError {
    UnknownTool(String),
    Execution(String),
}

impl ToolError {
    fn invalid(message: &str) -> Self {
        Self::execution(message)
    }

    pub(crate) fn execution(error: impl fmt::Display) -> Self {
        Self::Execution(error.to_string())
    }
}

type ToolResult = Result<Value, ToolError>;

fn decode<T: DeserializeOwned>(arguments: Value) -> Result<T, ToolError> {
    serde_json::from_value(arguments).map_err(ToolError::execution)
}

fn encode(value: impl Serialize) -> ToolResult {
    serde_json::to_value(value).map_err(ToolError::execution)
}

#[derive(Deserialize)]
struct BuildArgs {
    text: Option<String>,
    hit: Option<LookupHit>,
    game_hint: Option<GameVersion>,
    #[serde(default)]
    options: QueryOptions,
    league: String,
    locale: Option<Locale>,
}

#[derive(Deserialize)]
struct RatesArgs {
    #[serde(flatten)]
    market: MarketScope,
    from: Option<String>,
    to: Option<String>,
    amount: Option<f64>,
    #[serde(default)]
    include_trend: bool,
    #[serde(default)]
    offline: bool,
}

#[derive(Deserialize)]
struct ReferenceArgs {
    #[serde(flatten)]
    market: MarketScope,
    name: Option<String>,
    text: Option<String>,
    #[serde(default)]
    offline: bool,
}

#[derive(Deserialize)]
struct SaveArgs {
    folder_id: Option<String>,
    folder_title: Option<String>,
    title: String,
    league: String,
    query: TradeQuery,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    note: String,
    #[serde(default)]
    target_price_note: String,
    #[serde(default)]
    follow_active_league: bool,
    target_price: Option<TargetPrice>,
    #[serde(default)]
    alert_only_under_target: bool,
}

#[derive(Deserialize)]
struct ImportTradeArgs {
    input: String,
    game: Option<GameVersion>,
    league: Option<String>,
    title: Option<String>,
    folder_id: Option<String>,
    folder_title: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    note: String,
    #[serde(default)]
    follow_active_league: bool,
    target_price: Option<TargetPrice>,
    #[serde(default)]
    alert_only_under_target: bool,
}

#[derive(Deserialize)]
struct ExportArgs {
    game: Option<GameVersion>,
    folder_id: Option<String>,
}

impl McpServer {
    pub(super) fn call_tool(&mut self, name: &str, arguments: Value) -> ToolResult {
        match name {
            "lookup_cross_locale" => {
                let request: LookupRequest = decode(arguments)?;
                let hits = self.core.lookup_cross_locale(&request);
                Ok(json!({"hits": hits}))
            }
            "parse_item_text" => {
                let request = decode(arguments)?;
                encode(
                    self.core
                        .parse_clipboard_item(&request)
                        .map_err(ToolError::execution)?,
                )
            }
            "build_trade_query" => self.build_trade_query(decode(arguments)?),
            "get_currency_rates" => self.currency_rates(decode(arguments)?),
            "get_reference_price" => self.reference_price(decode(arguments)?),
            "list_saved_trades" => {
                let filter = decode::<BookmarkFilter>(arguments)?;
                self.reload_saved_trades()?;
                let mut folders = Vec::new();
                let mut bookmarks = Vec::new();
                for game in saved_games(filter.game) {
                    let store = self.core.saved_trades_for(game);
                    folders.extend(store.folders.iter().map(
                        |folder| json!({"id": folder.id, "title": folder.title, "game": game}),
                    ));
                    bookmarks.extend(store.filter_bookmarks(None, &filter.query).into_iter().map(
                        |(folder, bookmark)| faustx_core::BookmarkMatch {
                            folder_id: &folder.id,
                            folder_title: &folder.title,
                            bookmark,
                        },
                    ));
                }
                Ok(json!({"folders": folders, "bookmarks": bookmarks}))
            }
            "save_trade_bookmark" => self.save_bookmark(decode(arguments)?),
            "import_trade_url" => self.import_trade(decode(arguments)?),
            "export_saved_trades" => self.export_saved(decode(arguments)?),
            "list_search_history" => {
                let filter = decode::<HistoryFilter>(arguments)?;
                self.core
                    .reload_search_history(self.data_dir.join(HISTORY_FILE))
                    .map_err(ToolError::execution)?;
                Ok(json!({"entries": self.core.list_history(&filter)}))
            }
            _ => Err(ToolError::UnknownTool(format!("Unknown tool: {name}"))),
        }
    }

    fn reference_price(&mut self, args: ReferenceArgs) -> ToolResult {
        require_league(&args.market.league)?;
        let item;
        let target = match (args.name.as_deref(), args.text) {
            (Some(name), None) if !name.trim().is_empty() => ReferenceTarget::Name(name),
            (None, Some(text)) => {
                item = self
                    .core
                    .parse_clipboard_item(&ParseItemRequest {
                        text,
                        game_hint: Some(args.market.game),
                    })
                    .map_err(ToolError::execution)?;
                ReferenceTarget::Item(&item)
            }
            _ => return Err(ToolError::invalid("provide exactly one of name or text")),
        };
        if !matches!(target, ReferenceTarget::Item(item) if item.is_unidentified_unique()) {
            self.prepare_exchange(&args.market, 1, true)?;
        }
        encode(
            self.core
                .resolve_reference_price(&args.market, target, args.offline)
                .map_err(ToolError::execution)?,
        )
    }

    fn build_trade_query(&self, args: BuildArgs) -> ToolResult {
        let requested_base_match = args.text.is_some() && args.options.match_base_type;
        let query = match (args.text, args.hit) {
            (Some(text), None) => {
                let request = ParseItemRequest {
                    text,
                    game_hint: args.game_hint,
                };
                let item = self
                    .core
                    .parse_clipboard_item(&request)
                    .map_err(ToolError::execution)?;
                let mut options = args.options;
                if item.game == GameVersion::Poe2 && options.identified != Some(true) {
                    options.unidentified_tier =
                        options.unidentified_tier.or(item.unidentified_tier);
                }
                AppraisalConditions::from(options).build_query(&item)
            }
            (None, Some(hit)) => {
                let mut query = self
                    .core
                    .query_from_lookup_hit(&hit)
                    .ok_or_else(|| ToolError::invalid("lookup hit is not in the catalog"))?;
                query.status = args.options.status;
                query
            }
            _ => return Err(ToolError::invalid("provide exactly one of text or hit")),
        };
        require_league(&args.league)?;
        let (payload, url) =
            self.core
                .trade_query_link(&query, &args.league, args.locale.unwrap_or(Locale::En));
        let mut result = json!({
            "query": query,
            "payload": payload,
            "official_trade_url": url
        });
        if requested_base_match && result["payload"]["query"].get("type").is_none() {
            result["warnings"] = json!(["Exact base type could not be applied to this item."]);
        }
        Ok(result)
    }

    fn currency_rates(&mut self, args: RatesArgs) -> ToolResult {
        require_league(&args.market.league)?;
        if args.from.is_none() && (args.to.is_some() || args.amount.is_some()) {
            return Err(ToolError::invalid("to and amount require from"));
        }
        if args
            .amount
            .is_some_and(|amount| amount < 0.0 || !amount.is_finite())
        {
            return Err(ToolError::invalid("amount must be finite and nonnegative"));
        }
        let hours = if args.include_trend { 24 } else { 1 };
        let warning = self.prepare_exchange(&args.market, hours, args.offline)?;
        let snapshot = self.core.exchange_snapshot(&args.market);
        let base = base_metadata(args.market.game);
        let mut result = json!({
            "market": args.market,
            "base_currency": base,
            "snapshot_hour": snapshot.map(|snapshot| snapshot.latest_hour),
            "hours_available": snapshot.map_or(0, |snapshot| snapshot.hours_available),
            "refresh_error": warning,
        });
        if let Some(from) = args.from {
            let conversion = self
                .core
                .convert_currency_with_reference(
                    &ConvertCurrencyRequest {
                        market: args.market.clone(),
                        from: from.clone(),
                        to: args.to.unwrap_or_else(|| base.to_owned()),
                        amount: args.amount.unwrap_or(1.0),
                    },
                    args.offline,
                )
                .map_err(ToolError::execution)?;
            let trend = args
                .include_trend
                .then(|| {
                    self.core.price_trend(&MarketCurrency {
                        market: args.market,
                        currency_id: from,
                    })
                })
                .flatten();
            result["conversion"] = encode(conversion)?;
            if args.include_trend {
                result["trend"] = encode(trend)?;
            }
        } else {
            self.list_exchange_rates(&args, &mut result)?;
        }
        Ok(result)
    }

    fn list_exchange_rates(&self, args: &RatesArgs, result: &mut Value) -> Result<(), ToolError> {
        let snapshot = self.core.exchange_snapshot(&args.market);
        let base = base_metadata(args.market.game);
        let queries: BTreeSet<_> = snapshot
            .into_iter()
            .flat_map(|snapshot| snapshot.quotes.keys().map(String::as_str))
            .chain(std::iter::once(base))
            .collect();
        let divine_rate = self
            .core
            .exchange_rate(&args.market, DIVINE_METADATA)
            .map(|(_, _, rate)| rate);
        let mut returned = BTreeSet::new();
        let mut trends = Vec::new();
        let mut rows = Vec::new();
        for query in queries {
            let Some((id, name, rate)) = self.core.exchange_rate(&args.market, query) else {
                continue;
            };
            if !returned.insert(id.clone()) {
                continue;
            }
            let divine = divine_rate
                .map(|divine| rate / divine)
                .filter(|value| value.is_finite());
            let mut row = json!({
                "input": {"query": query, "quantity": 1.0},
                "resolved_currency_id": id,
                "localized_name": name,
                "quantity": 1.0,
                "unit_base_price": rate,
                "subtotal_base_price": rate,
                "subtotal_divine": divine,
            });
            if let Some(divine) = divine {
                row["unit_divine_price"] = json!(divine);
            }
            if snapshot.is_some_and(|snapshot| snapshot.hours_available > 0) {
                row["source"] = json!("official_exchange");
            }
            rows.push(row);
            if args.include_trend
                && let Some(trend) = self.core.price_trend(&MarketCurrency {
                    market: args.market.clone(),
                    currency_id: id,
                })
            {
                trends.push(trend);
            }
        }
        if args.include_trend {
            result["trends"] = encode(trends)?;
        }
        result["rates"] = Value::Array(rows);
        Ok(())
    }

    fn prepare_exchange(
        &mut self,
        market: &MarketScope,
        hours: u8,
        offline: bool,
    ) -> Result<Option<String>, ToolError> {
        let now_unix_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        if self.core.exchange_snapshot(market).is_some_and(|snapshot| {
            snapshot.latest_hour == latest_completed_hour(now_unix_secs)
                && snapshot.hours_requested == hours
                && snapshot.hours_available >= hours
        }) {
            return Ok(None);
        }
        let mut request = SyncExchangeRequest {
            market: market.clone(),
            now_unix_secs,
            hours,
        };
        if offline {
            request.hours = 24;
            self.core
                .load_cached_exchange(&request)
                .map_err(ToolError::execution)?;
            return Ok(None);
        }
        let warning = match self.core.sync_exchange(&request) {
            Ok(snapshot) if snapshot.hours_available > 0 => return Ok(None),
            Ok(_) => "Recent exchange data has not been published".to_owned(),
            Err(error) => error.to_string(),
        };
        request.hours = 24;
        let warning = match self.core.load_cached_exchange(&request) {
            Ok(()) => warning,
            Err(error) => format!("{warning}; cache fallback: {error}"),
        };
        Ok(Some(warning))
    }

    fn reload_saved_trades(&mut self) -> Result<(), ToolError> {
        self.core
            .reload_game_saved_trades(&self.data_dir)
            .map_err(ToolError::execution)
    }

    fn export_saved(&mut self, args: ExportArgs) -> ToolResult {
        self.reload_saved_trades()?;
        let mut exported = SavedTradeStore::default();
        for game in saved_games(args.game) {
            let store = self.core.saved_trades_for(game);
            let incoming = if let Some(id) = &args.folder_id {
                let Some(folder) = store.folders.iter().find(|folder| &folder.id == id) else {
                    continue;
                };
                SavedTradeStore {
                    folders: vec![folder.clone()],
                    ..SavedTradeStore::default()
                }
            } else {
                store.clone()
            };
            exported
                .merge_store(incoming)
                .map_err(ToolError::execution)?;
        }
        if let Some(id) = args.folder_id
            && exported.folders.is_empty()
        {
            return Err(ToolError::execution(SavedTradeError::FolderNotFound(id)));
        }
        serde_json::to_value(exported).map_err(ToolError::execution)
    }

    fn import_trade(&mut self, args: ImportTradeArgs) -> ToolResult {
        let mut imported = parse_trade_import(
            &args.input,
            args.game.unwrap_or(GameVersion::Poe1),
            Locale::En,
            self.core.catalog(),
        )
        .map_err(ToolError::invalid)?;
        if let Some(game) = args.game {
            imported.query.game = game;
        }
        let folder_title = args.folder_title.or_else(|| {
            args.folder_id
                .is_none()
                .then(|| IMPORTED_FOLDER_TITLE.to_owned())
        });
        self.save_bookmark(SaveArgs {
            folder_id: args.folder_id,
            folder_title,
            title: args.title.unwrap_or(imported.title),
            league: args
                .league
                .or(imported.league)
                .unwrap_or_else(|| "Standard".into()),
            query: imported.query,
            tags: args.tags,
            note: args.note,
            target_price_note: String::new(),
            follow_active_league: args.follow_active_league,
            target_price: args.target_price,
            alert_only_under_target: args.alert_only_under_target,
        })
    }

    fn save_bookmark(&mut self, args: SaveArgs) -> ToolResult {
        if args.folder_id.is_some() && args.folder_title.is_some() {
            return Err(ToolError::invalid(
                "provide at most one of folder_id or folder_title",
            ));
        }
        require_league(&args.league)?;
        let bookmark = SavedTradeBookmark {
            id: String::new(),
            title: args.title,
            game: args.query.game,
            league: args.league,
            query: args.query,
            tags: args.tags,
            appraisal: None,
            note: args.note,
            target_price_note: args.target_price_note,
            follow_active_league: args.follow_active_league,
            target_price: args.target_price,
            alert_only_under_target: args.alert_only_under_target,
        };
        let game = bookmark.game;
        let (folder, bookmark) = self
            .core
            .edit_game_saved_trades(&self.data_dir, game, |store| {
                store.add_to_folder(
                    args.folder_id.as_deref(),
                    args.folder_title.as_deref().unwrap_or("MCP"),
                    bookmark,
                )
            })
            .map_err(ToolError::execution)?;
        Ok(json!({"folder_id": folder, "bookmark_id": bookmark, "game": game}))
    }
}

fn saved_games(game: Option<GameVersion>) -> impl Iterator<Item = GameVersion> {
    [GameVersion::Poe1, GameVersion::Poe2]
        .into_iter()
        .filter(move |&candidate| game.is_none_or(|game| candidate == game))
}

fn require_league(league: &str) -> Result<(), ToolError> {
    if league.trim().is_empty() {
        return Err(ToolError::invalid("league must not be empty"));
    }
    Ok(())
}

pub(super) fn definitions() -> Vec<Value> {
    let game = json!({"type": "string", "enum": ["poe1", "poe2"]});
    let kind = json!({"type": "string", "enum": ["item", "stat", "currency"]});
    let locale = json!({"type": "string", "enum": ["ja", "en"]});
    let string = json!({"type": "string"});
    let boolean = json!({"type": "boolean", "default": false});
    let query = json!({
        "type":"object", "required":["game", "status", "stats"], "properties": {
            "game":game, "status":{"enum":["instant", "available", "online", "any"]},
            "stats":{"type":"array", "items":{"type":"object","required":["stat_id"],
                "properties":{"stat_id":string, "alternate_stat_ids":{"type":"array","items":{"type":"string","minLength":1}},
                    "min":{"type":["number","null"]}, "max":{"type":["number","null"]}}}},
            "item_identity":{"type":["string","null"]}, "category":{"type":["string","null"]},
            "rarity":{"type":["string","null"]}, "base_type":{"type":["string","null"]}, "name":{"type":["string","null"]},
            "raw_official_payload":{"type":["object","null"],"required":["query"],"properties":{"query":{"type":"object"}}}
        }
    });
    let mut tools = vec![
        tool(
            "lookup_cross_locale",
            "Look up bilingual item, stat, or currency names.",
            json!({"query":string,"game":game,"kind":kind,"limit":{"type":"integer","minimum":0}}),
            &["query"],
        ),
        tool(
            "parse_item_text",
            "Parse a Japanese or English PoE item clipboard block.",
            json!({"text":string,"game_hint":game}),
            &["text"],
        ),
        alternatives(
            tool(
                "build_trade_query",
                "Build an official Trade query and browser URL locally. hit is an entry from lookup_cross_locale.",
                json!({"text":string,"hit":{"type":"object","required":["id","game","kind","text","score"],
                "properties":{"id":string,"game":game,"kind":kind,"score":{"type":"integer","minimum":0},
                    "text":{"type":"object","required":["ja","en"],"properties":{"ja":string,"en":string}}}},
                "game_hint":game,"league":string,"locale":locale,
                "options":{"type":"object","properties":{
                    "status":{"enum":["instant","available","online","any"]},
                    "match_base_type":{"type":"boolean","default":true},
                    "min_margin":{"type":"number","minimum":0,"maximum":1},
                    "selected_stat_ids":{"type":"array","items":string},
                    "identified":boolean,
                    "unidentified_tier":{"type":"integer","minimum":1},
                    "selected_unique_identity":string,
                    "excluded_stats":{"type":"array","items":string}
                }}}),
                &["league"],
            ),
            "text",
            "hit",
        ),
        tool(
            "get_currency_rates",
            "List official exchange rates, or convert using official exchange and poe.ninja fallback. include_trend loads up to 24 completed hours. offline uses local data.",
            json!({"game":game,"league":string,"from":string,"to":string,"amount":{"type":"number","minimum":0},
                "include_trend":boolean,"offline":boolean}),
            &["game", "league"],
        ),
        tool(
            "list_saved_trades",
            "List folders and filter bookmarks by game or search text.",
            json!({"game":game,"query":string}),
            &[],
        ),
        tool(
            "save_trade_bookmark",
            "Save a query to a folder. Provide folder_id or folder_title; the default folder is MCP.",
            json!({"folder_id":string,"folder_title":string,"title":string,"league":string,"query":query,
                "tags":{"type":"array","items":string},"note":string,"target_price_note":string,
                "target_price":target_price_schema(),
                "alert_only_under_target":boolean}),
            &["title", "league", "query"],
        ),
        tool(
            "export_saved_trades",
            "Export saved-trade JSON for one or both games, optionally restricted to a folder ID.",
            json!({"folder_id":string,"game":game}),
            &[],
        ),
        tool(
            "list_search_history",
            "List previous searches, with an option for pinned favorites only.",
            json!({"game":game,"pinned_only":boolean,"query":string}),
            &[],
        ),
    ];
    tools.push(reference_price_tool(&game, &string, &boolean));
    tools.push(import_trade_tool(&game, &string, &boolean));
    tools
}

fn import_trade_tool(game: &Value, string: &Value, boolean: &Value) -> Value {
    tool(
        "import_trade_url",
        "Save an official Trade URL that includes search criteria or an official search JSON string.",
        json!({"input":string,"game":game,"league":string,"title":string,
        "folder_id":string,"folder_title":string,"tags":{"type":"array","items":string},"note":string,
        "target_price":target_price_schema(),
        "alert_only_under_target":boolean}),
        &["input"],
    )
}

fn target_price_schema() -> Value {
    json!({"type":"object","properties":{
        "max_amount":{"type":"number","exclusiveMinimum":0},
        "currency":{"type":"string","minLength":1}
    },"required":["max_amount","currency"],"additionalProperties":false})
}

fn reference_price_tool(game: &Value, string: &Value, boolean: &Value) -> Value {
    alternatives(
        tool(
            "get_reference_price",
            "Get a one-unit reference price, its source, and available seven-day trend and related prices. Unidentified unique clipboard text returns up to four candidates with prices when available. Offline never makes HTTP requests.",
            json!({"game":game,"league":string,"name":string,"text":string,"offline":boolean}),
            &["game", "league"],
        ),
        "name",
        "text",
    )
}

fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    let mut tool = json!({
        "name": name, "description": description,
        "inputSchema": {"type": "object", "required": required}
    });
    tool["inputSchema"]["properties"] = properties;
    tool
}

fn alternatives(mut tool: Value, first: &str, second: &str) -> Value {
    tool["inputSchema"]["oneOf"] = json!([{"required":[first]}, {"required":[second]}]);
    tool
}
