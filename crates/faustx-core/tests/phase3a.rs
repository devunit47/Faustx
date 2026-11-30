use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use faustx_core::exchange::{DIVINE_METADATA, base_metadata};
use faustx_core::http::{HttpError, HttpResponse, HttpTransport};
use faustx_core::live_search::{LiveSearchEntry, LiveSearchTracker};
use faustx_core::trade_client::{PriceCheckResult, PriceListing, PriceSummary};
use faustx_core::whisper::{
    AreaEvent, ClientLogEvent, ClientLogTailer, TradeWhisper, WhisperAction, WhisperDirection,
    format_chat_command, parse_client_log_line,
};
use faustx_core::{
    CoreService, GameVersion, Locale, MarketScope, SyncExchangeRequest, TargetPrice, TradeQuery,
    TradeStatus,
};
use faustx_data::Catalog;
use serde_json::{Value, json};

fn whisper(line: &str) -> Option<TradeWhisper> {
    parse_client_log_line(line).and_then(|event| match event {
        ClientLogEvent::TradeWhisper(whisper) => Some(whisper),
        _ => None,
    })
}

fn close(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
}

#[test]
fn parses_bilingual_trade_whispers_with_tab_coordinates() {
    let en = whisper(concat!(
        "2026/11/27 10:00:00 100 abc [INFO Client 123] ",
        "@From <Guild> Buyer: Hi, I would like to buy your Ailment Loop listed for ",
        "1.5 divine in Hardcore Standard (stash tab \"~price 1.5 divine\"; position: left 5, top 12)"
    )).unwrap();
    assert_eq!(en.direction, WhisperDirection::Incoming);
    assert_eq!(en.log_timestamp.as_deref(), Some("2026/11/27 10:00:00"));
    assert_eq!(en.player, "Buyer");
    assert_eq!(en.item_name, "Ailment Loop");
    close(en.price_amount.unwrap(), 1.5);
    assert_eq!(en.price_currency.as_deref(), Some("divine"));
    assert_eq!(en.league.as_deref(), Some("Hardcore Standard"));
    assert_eq!(en.stash_tab.as_deref(), Some("~price 1.5 divine"));
    assert_eq!(en.position, Some((5, 12)));
    assert_eq!(en.locale, Locale::En);
    assert!(en.raw_message.starts_with("Hi,"));

    let ja = whisper(
        "@To Player: こんにちは、スタンダードで3 カオスオーブで出品されているあなたの指輪を購入したいです（スタッシュタブ「倉庫」、位置：左２、上４）",
    ).unwrap();
    assert_eq!(ja.direction, WhisperDirection::Outgoing);
    assert_eq!(ja.log_timestamp, None);
    assert_eq!(ja.player, "Player");
    assert_eq!(ja.item_name, "指輪");
    close(ja.price_amount.unwrap(), 3.0);
    assert_eq!(ja.price_currency.as_deref(), Some("カオスオーブ"));
    assert_eq!(ja.league.as_deref(), Some("スタンダード"));
    assert_eq!(ja.stash_tab.as_deref(), Some("倉庫"));
    assert_eq!(ja.position, Some((2, 4)));
    assert_eq!(ja.locale, Locale::Ja);
}

#[test]
fn parses_unpriced_whispers_exchange_and_area_events() {
    let exchange = whisper(
        "@To Seller: Hi, I'd like to buy your 2 Divine Orb for my 1,000 Chaos Orb in Standard.",
    )
    .unwrap();
    assert_eq!(exchange.item_name, "2 Divine Orb");
    assert_eq!(exchange.league.as_deref(), Some("Standard"));
    close(exchange.price_amount.unwrap(), 1_000.0);
    assert_eq!(exchange.price_currency.as_deref(), Some("Chaos Orb"));
    assert_eq!(exchange.position, None);

    let unpriced = whisper(
        "@From Buyer: Hi, I would like to buy your Ring in Standard (stash tab \"tab\"; position: left 1, top 2)",
    ).unwrap();
    assert_eq!(unpriced.price_amount, None);
    assert_eq!(unpriced.price_currency, None);
    assert_eq!(unpriced.item_name, "Ring");

    for (text, joined) in [
        (": Person has joined the area.", true),
        ("Person has left the area.", false),
        ("Personがエリアに入りました。", true),
        ("Personがエリアから離れました", false),
    ] {
        assert_eq!(
            parse_client_log_line(text),
            Some(ClientLogEvent::Area(AreaEvent {
                player: "Person".to_owned(),
                joined
            }))
        );
    }
    assert!(matches!(
        parse_client_log_line("@From Player: Person has joined the area."),
        Some(ClientLogEvent::IncomingWhisper { player, message })
            if player == "Player" && message == "Person has joined the area."
    ));
    assert!(
        parse_client_log_line("#Player: @From Buyer: Hi, I would like to buy your Ring").is_none()
    );
}

#[test]
fn manual_commands_validate_player_and_localize_replies() {
    for (action, prefix) in [
        (WhisperAction::Invite, "/invite "),
        (WhisperAction::Trade, "/tradewith "),
        (WhisperAction::Kick, "/kick "),
        (WhisperAction::Thanks, "@"),
        (WhisperAction::Wait, "@"),
        (WhisperAction::Sold, "@"),
    ] {
        for bad in [
            "User\r\n/kick Other",
            "User\t",
            "User\0",
            "User name",
            "",
            "/User",
        ] {
            assert!(format_chat_command(bad, action, Locale::En).is_empty());
        }
        assert!(
            format_chat_command("Player_Name", action, Locale::En)
                .starts_with(&format!("{prefix}Player_Name"))
        );
    }
    assert_eq!(
        format_chat_command("買い手", WhisperAction::Thanks, Locale::Ja),
        "@買い手 ありがとうございました！"
    );
}

#[test]
fn tailer_handles_partial_utf8_lossy_rotation_and_retries() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("Faustx-{}-{nonce}.log", std::process::id()));
    fs::write(&path, b"Old has joined the area.\r\nOld incomplete").unwrap();
    let mut tailer = ClientLogTailer::new(&path).unwrap();
    assert!(tailer.poll_events().unwrap().is_empty());
    let mut file = OpenOptions::new().append(true).open(&path).unwrap();
    let text = " Rest has joined the area.\nBuyerがエリアに入りました\r\n";
    let split = text.find('が').unwrap() + 1;
    file.write_all(&text.as_bytes()[..split]).unwrap();
    assert!(tailer.poll_events().unwrap().is_empty());
    file.write_all(&text.as_bytes()[split..]).unwrap();
    file.write_all(
        b"@From Buyer: Hi, I would like to buy your Item \xff listed for 2 chaos in Standard\n",
    )
    .unwrap();
    let events = tailer.poll_events().unwrap();
    assert_eq!(events.len(), 2);
    assert!(
        matches!(&events[0], ClientLogEvent::Area(event) if event.player == "Buyer" && event.joined)
    );
    assert!(
        matches!(&events[1], ClientLogEvent::TradeWhisper(event) if event.item_name == "Item �")
    );
    assert!(tailer.poll_events().unwrap().is_empty());
    drop(file);

    fs::write(&path, b"New has left the area.\n").unwrap();
    assert!(tailer.poll_events().unwrap().is_empty());
    fs::write(
        &path,
        b"Different has joined the area.\nDifferent has left the area.\n",
    )
    .unwrap();
    assert!(tailer.poll_events().unwrap().is_empty());
    fs::remove_file(&path).unwrap();
    assert!(tailer.poll_events().unwrap().is_empty());
    assert!(tailer.poll_events().unwrap().is_empty());
    fs::write(&path, b"Retry has joined the area.\n").unwrap();
    assert!(tailer.poll_events().unwrap().is_empty());
    let mut file = OpenOptions::new().append(true).open(&path).unwrap();
    file.write_all(b"NewBuyer has joined the area.\n").unwrap();
    assert!(matches!(&tailer.poll_events().unwrap()[..],
        [ClientLogEvent::Area(event)] if event.player == "NewBuyer" && event.joined));
    drop(file);
    let replacement = path.with_extension("rotated");
    fs::rename(&path, &replacement).unwrap();
    fs::write(
        &path,
        b"Replacement has left the area.\nReplacement partial",
    )
    .unwrap();
    assert!(tailer.poll_events().unwrap().is_empty());
    let mut file = OpenOptions::new().append(true).open(&path).unwrap();
    file.write_all(b" has left the area.\nAfterRotation has left the area.\n")
        .unwrap();
    assert!(matches!(&tailer.poll_events().unwrap()[..],
        [ClientLogEvent::Area(event)] if event.player == "AfterRotation" && !event.joined));
    drop(file);
    fs::remove_file(replacement).unwrap();
    fs::remove_file(path).unwrap();
}

#[cfg(windows)]
#[test]
fn tailer_detects_replacement_with_the_same_timestamp_and_old_anchor() {
    use std::{
        fs::{File, FileTimes},
        os::windows::fs::FileTimesExt as _,
    };

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path =
        std::env::temp_dir().join(format!("Faustx-replace-{}-{nonce}.log", std::process::id()));
    let replacement = path.with_extension("replacement");
    let mut original = vec![b'x'; 8 * 1024];
    original[8191] = b'\n';
    fs::write(&path, &original).unwrap();
    let created = fs::metadata(&path).unwrap().created().unwrap();
    let mut tailer = ClientLogTailer::new(&path).unwrap();
    let replace = |bytes: &[u8]| {
        let mut file = File::create(&replacement).unwrap();
        file.write_all(bytes).unwrap();
        file.set_times(FileTimes::new().set_created(created))
            .unwrap();
        drop(file);
        fs::remove_file(&path).unwrap();
        fs::rename(&replacement, &path).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().created().unwrap(), created);
    };

    let mut contents = original.clone();
    contents[8192 - 128] = b'y';
    contents.extend_from_slice(b"Rotated has joined the area.\n");
    replace(&contents);
    assert!(tailer.poll_events().unwrap().is_empty());

    replace(&contents);
    assert!(tailer.poll_events().unwrap().is_empty());
    let mut file = OpenOptions::new().append(true).open(&path).unwrap();
    file.write_all(b"After has joined the area.\n").unwrap();
    assert!(matches!(&tailer.poll_events().unwrap()[..],
        [ClientLogEvent::Area(event)] if event.player == "After"));
    drop(file);
    fs::remove_file(path).unwrap();
}

#[test]
fn tailer_detects_truncate_and_regrowth_between_polls() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path =
        std::env::temp_dir().join(format!("Faustx-regrow-{}-{nonce}.log", std::process::id()));
    let mut original = vec![b'x'; 8 * 1024];
    original[8191] = b'\n';
    fs::write(&path, &original).unwrap();
    let mut tailer = ClientLogTailer::new(&path).unwrap();
    let mut file = OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(&path)
        .unwrap();
    original[8192 - 128] = b'y';
    file.write_all(&original).unwrap();
    file.write_all(b"Regrown has joined the area.\n").unwrap();
    assert!(tailer.poll_events().unwrap().is_empty());
    file.write_all(b"New has joined the area.\n").unwrap();
    assert!(matches!(&tailer.poll_events().unwrap()[..],
        [ClientLogEvent::Area(event)] if event.player == "New"));
    drop(file);
    fs::remove_file(path).unwrap();
}

struct Digest;

impl HttpTransport for Digest {
    fn get(&self, _url: &str) -> Result<HttpResponse, HttpError> {
        let currency = DIVINE_METADATA;
        let base = base_metadata(GameVersion::Poe2);
        Ok(HttpResponse {
            status: 200,
            headers: BTreeMap::new(),
            body: json!({"markets": [{
                "league": "Standard", "market_pair": [currency, base],
                "volume_traded": { (currency): 2, (base): 200 },
                "lowest_ratio": { (currency): 1, (base): 100 },
                "highest_ratio": { (currency): 1, (base): 100 },
                "lowest_stock": { (currency): 5, (base): 5 },
                "highest_stock": { (currency): 5, (base): 5 }
            }]})
            .to_string(),
        })
    }

    fn post_json(&self, _url: &str, _body: &Value) -> Result<HttpResponse, HttpError> {
        Err(HttpError::Timeout)
    }
}

fn entry() -> LiveSearchEntry {
    let game = GameVersion::Poe2;
    LiveSearchEntry {
        bookmark_id: "saved-1".to_owned(),
        title: "Example".to_owned(),
        game,
        league: "Standard".to_owned(),
        query: TradeQuery {
            raw_official_payload: None,
            game,
            category: None,
            item_identity: None,
            rarity: None,
            status: TradeStatus::Available,
            listed_within: faustx_core::ListedWithin::Any,
            corrupted: faustx_core::CorruptedFilter::Any,
            fractured: faustx_core::FracturedFilter::Any,
            min_item_level: None,
            min_gem_level: None,
            min_quality: None,
            min_memory_strands: None,
            min_empty_prefixes: None,
            min_empty_suffixes: None,
            equipment: faustx_core::EquipmentFilters::default(),
            price_currency: None,
            price_range: faustx_core::RangeFilter::default(),
            influences: Vec::new(),
            stats: vec![],
            base_type: Some("Ring".to_owned()),
            name: None,
        },
        enabled: true,
        target_price: None,
        alert_only_under_target: false,
    }
}

fn result(ids: &[&str]) -> PriceCheckResult {
    PriceCheckResult {
        search_id: "search".to_owned(),
        remaining_ids: Vec::new(),
        total: u64::try_from(ids.len()).ok(),
        listings: ids
            .iter()
            .map(|id| PriceListing {
                id: (*id).to_owned(),
                amount: 1.0,
                currency: "divine".to_owned(),
                account_name: None,
                seller_status: faustx_core::trade_client::SellerStatus::Unknown,
                tab_wide_price: false,
                instant_buyout: false,
                whisper: None,
                item_details: None,
                indexed_at: None,
                item_name: "Ring".to_owned(),
                item_level: None,
            })
            .collect(),
        summary: PriceSummary {
            count: ids.len(),
            by_currency: BTreeMap::new(),
        },
        official_trade_url: "https://www.pathofexile.com/trade2/search/poe2/Standard/search"
            .to_owned(),
    }
}

#[test]
fn live_search_baselines_new_queries_and_deduplicates_reappearing_results() {
    let mut tracker = LiveSearchTracker::default();
    let mut entry = entry();
    assert!(
        tracker
            .apply_result(&entry, &result(&["a", "b"]), 1)
            .is_none()
    );
    let recent = result(&["b", "c", "c", ""]);
    let notification = tracker.apply_result(&entry, &recent, 2).unwrap();
    assert_eq!(notification.new_listings.len(), 1);
    assert_eq!(notification.new_listings[0].id, "c");
    assert_eq!(notification.official_trade_url, recent.official_trade_url);
    assert_eq!(notification.checked_at_unix_secs, 2);
    assert!(
        tracker
            .apply_result(&entry, &result(&["a", "c"]), 3)
            .is_none()
    );
    entry.league = "Hardcore".to_owned();
    assert!(tracker.apply_result(&entry, &result(&["d"]), 4).is_none());
    entry.enabled = false;
    assert!(tracker.apply_result(&entry, &result(&["e"]), 5).is_none());
    entry.enabled = true;
    assert!(tracker.apply_result(&entry, &result(&["f"]), 6).is_none());
}

#[test]
fn live_search_evicts_old_ids_and_keeps_bookmarks_independent() {
    let mut tracker = LiveSearchTracker::default();
    let entry = entry();
    let mut other = entry.clone();
    other.bookmark_id = "saved-2".to_owned();
    assert!(
        tracker
            .apply_result(&entry, &result(&["oldest"]), 0)
            .is_none()
    );
    let names: Vec<_> = (0..500).map(|index| index.to_string()).collect();
    for name in &names {
        assert!(tracker.apply_result(&entry, &result(&[name]), 1).is_some());
    }
    assert!(
        tracker
            .apply_result(&other, &result(&["oldest"]), 2)
            .is_none()
    );
    assert!(
        tracker
            .apply_result(&entry, &result(&["oldest"]), 3)
            .is_some()
    );
}

#[test]
fn live_search_isolates_equal_bookmark_ids_between_games() {
    let mut tracker = LiveSearchTracker::default();
    let poe2 = entry();
    let mut poe1 = poe2.clone();
    poe1.game = GameVersion::Poe1;
    poe1.query.game = GameVersion::Poe1;
    for (watch, id) in [(&poe1, "first"), (&poe2, "second")] {
        assert!(tracker.apply_result(watch, &result(&[id]), 0).is_none());
    }
    let notice = tracker
        .apply_result(&poe1, &result(&["first", "new"]), 1)
        .unwrap();
    assert_eq!(notice.game, GameVersion::Poe1);
    assert_eq!(notice.bookmark_id, poe2.bookmark_id);
    assert_eq!(notice.new_listings[0].id, "new");
    tracker.reset(&(poe1.game, poe1.bookmark_id.clone()));
    assert!(
        tracker
            .apply_result(&poe1, &result(&["after reset"]), 2)
            .is_none()
    );
    let notice = tracker
        .apply_result(&poe2, &result(&["second", "new"]), 2)
        .unwrap();
    assert_eq!(notice.game, GameVersion::Poe2);
    assert_eq!(notice.new_listings[0].id, "new");
}

#[test]
fn live_target_matches_aliases_and_local_rates_and_keeps_suppressed_ids_seen() {
    let mut entry = entry();
    entry.target_price = Some(TargetPrice {
        max_amount: 1.0,
        currency: " DIV ".into(),
    });
    entry.alert_only_under_target = true;
    let market = MarketScope {
        game: entry.game,
        league: entry.league.clone(),
    };
    let mut core = CoreService::with_transport(Catalog::builtin_seed(), Arc::new(Digest), None);
    core.sync_exchange(&SyncExchangeRequest {
        market: market.clone(),
        hours: 1,
        now_unix_secs: 7_200,
    })
    .unwrap();
    let mut tracker = LiveSearchTracker::default();
    let convert =
        |amount, from: &str, to: &str| core.convert_live_price_at(&market, amount, from, to, 7_200);
    assert!(
        tracker
            .apply_result_with_rates(&entry, &result(&["baseline"]), 1, convert)
            .is_none()
    );

    let mut expensive = result(&["expensive", "unknown"]);
    expensive.listings[0].amount = 2.0;
    expensive.listings[1].currency = "unknown".into();
    assert!(
        tracker
            .apply_result_with_rates(&entry, &expensive, 2, convert)
            .is_none()
    );

    let mut recent = result(&["expensive", "same", "converted", "localized", "over"]);
    recent.listings[2].currency = "ex".into();
    recent.listings[2].amount = 100.0;
    recent.listings[3].currency = "神のオーブ".into();
    recent.listings[4].currency = "exalted".into();
    recent.listings[4].amount = 101.0;
    let notice = tracker
        .apply_result_with_rates(&entry, &recent, 3, convert)
        .unwrap();
    assert_eq!(notice.new_listings.len(), 4);
    assert_eq!(notice.matched_target_count, 3);
    assert_eq!(
        notice
            .matched_target_listings
            .iter()
            .map(|listing| listing.id.as_str())
            .collect::<Vec<_>>(),
        ["same", "converted", "localized"]
    );
    assert!(
        tracker
            .apply_result_with_rates(&entry, &recent, 4, convert)
            .is_none()
    );

    entry.alert_only_under_target = false;
    let mut unmatched = result(&["unmatched"]);
    unmatched.listings[0].currency = "unknown".into();
    let notice = tracker
        .apply_result_with_rates(&entry, &unmatched, 5, convert)
        .unwrap();
    assert_eq!(notice.matched_target_count, 0);
}
