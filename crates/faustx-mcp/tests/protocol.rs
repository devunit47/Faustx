use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read as _, Write as _};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use faustx_core::exchange::{DIVINE_METADATA, base_metadata, latest_completed_hour};
use faustx_core::http::{HttpError, HttpResponse, HttpTransport};
use faustx_core::{CoreService, GameVersion, SearchHistoryEntry};
use faustx_mcp::McpServer;
use proptest::prelude::*;
use serde_json::{Value, json};

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: Some(Box::new(proptest::test_runner::FileFailurePersistence::Direct(
            concat!(env!("CARGO_MANIFEST_DIR"), "/proptest-regressions/integration/protocol.txt")
        ))),
        ..ProptestConfig::default()
    })]
    // 0332f62: IDs are echoed exactly, notifications stay silent, invalid params do not dispatch.
    #[test]
    fn prop_rpc_ids_notifications_and_invalid_params(
        id in prop_oneof![any::<i64>().prop_map(|id| json!(id)), ".{0,80}".prop_map(|id| json!(id))],
        invalid in prop_oneof![Just(Value::Null), any::<bool>().prop_map(|v| json!(v)), any::<i64>().prop_map(|v| json!(v)), Just(json!([]))],
    ) {
        let directory = TestDirectory::new().unwrap();
        let transport = Arc::new(Official::default());
        let mut server = McpServer::with_transport(&directory.0, transport.clone()).unwrap();
        let ping = json!({"jsonrpc":"2.0","id":id,"method":"ping"});
        let response: Value = serde_json::from_str(&server.handle_json_line(&ping.to_string()).unwrap()).unwrap();
        prop_assert_eq!(&response["id"], &id);
        prop_assert_eq!(&response["result"], &json!({}));
        for method in ["ping", "tools/call", "unrecognized"] {
            let notification = json!({"jsonrpc":"2.0","method":method,"params":invalid});
            prop_assert!(server.handle_json_line(&notification.to_string()).is_none());
            let request = json!({"jsonrpc":"2.0","id":id,"method":method,"params":invalid});
            let response: Value = serde_json::from_str(&server.handle_json_line(&request.to_string()).unwrap()).unwrap();
            prop_assert_eq!(&response["id"], &id);
            prop_assert_eq!(&response["error"]["code"], &json!(-32602));
        }
        prop_assert_eq!(transport.requests.load(Ordering::Relaxed), 0);
    }
}

struct TestDirectory(PathBuf);

impl TestDirectory {
    fn new() -> io::Result<Self> {
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos();
        let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "faustx-mcp-{}-{stamp}-{sequence}",
            std::process::id()
        ));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        drop(fs::remove_dir_all(&self.0));
    }
}

#[derive(Default)]
struct Official {
    requests: AtomicUsize,
    offline: bool,
}

impl HttpTransport for Official {
    fn get(&self, url: &str) -> Result<HttpResponse, HttpError> {
        self.requests.fetch_add(1, Ordering::Relaxed);
        if self.offline {
            return Err(HttpError::Timeout);
        }
        assert!(url.starts_with("https://web.poecdn.com/api/currency-exchange/poe2/"));
        let currency = DIVINE_METADATA;
        let base = base_metadata(GameVersion::Poe2);
        let digest = json!({"markets": [{
            "league": "Standard", "market_pair": [currency, base],
            "volume_traded": { (currency): 4, (base): 800 },
            "lowest_ratio": { (currency): 1, (base): 200 },
            "highest_ratio": { (currency): 1, (base): 200 },
            "lowest_stock": { (currency): 5, (base): 5 },
            "highest_stock": { (currency): 5, (base): 5 }
        }]});
        Ok(HttpResponse {
            status: 200,
            headers: BTreeMap::new(),
            body: digest.to_string(),
        })
    }

    fn post_json(&self, _url: &str, _body: &Value) -> Result<HttpResponse, HttpError> {
        self.requests.fetch_add(1, Ordering::Relaxed);
        Err(HttpError::Timeout)
    }
}

fn request(server: &mut McpServer, method: &str, params: Value) -> Value {
    let mut message = json!({"jsonrpc": "2.0", "id": "test", "method": method});
    message["params"] = params;
    line(server, &message.to_string())
}

#[expect(
    clippy::unwrap_used,
    reason = "Assertion helper fails on a missing or invalid test response."
)]
fn line(server: &mut McpServer, input: &str) -> Value {
    serde_json::from_str(&server.handle_json_line(input).unwrap()).unwrap()
}

#[expect(
    clippy::unwrap_used,
    reason = "Assertion helper checks both representations of test tool responses."
)]
fn call(server: &mut McpServer, name: &str, arguments: Value) -> Value {
    let mut params = json!({"name":name});
    params["arguments"] = arguments;
    let response = request(server, "tools/call", params);
    let result = &response["result"];
    assert_eq!(result["isError"], false, "{response}");
    assert_eq!(result["content"][0]["type"], "text");
    let text: Value = serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(text, result["structuredContent"]);
    text
}

fn query() -> Value {
    json!({"game":"poe1","status":"available","stats":[],"name":"Headhunter"})
}

#[test]
fn appraisal_query_matches_the_app_golden_cases() {
    let dir = TestDirectory::new().unwrap();
    let transport = Arc::new(Official {
        offline: true,
        ..Official::default()
    });
    let mut server = McpServer::with_transport(&dir.0, transport.clone()).unwrap();
    let cases: Value = serde_json::from_str(include_str!(
        "../../faustx-app/src/model/query_characterization.json"
    ))
    .unwrap();
    for name in [
        "poe1_rare_automatic_en",
        "poe1_rare_unchecked_en",
        "poe2_gem_en",
        "poe2_unique_ja",
    ] {
        let case = &cases[name];
        let actual = call(&mut server, "build_trade_query", case["mcp"].clone());
        assert_eq!(actual, case["output"], "{name}");
    }
    assert_eq!(transport.requests.load(Ordering::Relaxed), 0);
}

#[test]
fn reference_price_returns_names_for_unidentified_uniques_offline() {
    let dir = TestDirectory::new().unwrap();
    let transport = Arc::new(Official {
        offline: true,
        ..Official::default()
    });
    let mut server = McpServer::with_transport(&dir.0, transport.clone()).unwrap();
    let result = call(
        &mut server,
        "get_reference_price",
        json!({
            "game":"poe1","league":"Standard",
            "text":"Item Class: Belts\nRarity: Unique\nHeavy Belt\n--------\nUnidentified",
            "offline":true,
        }),
    );
    assert_eq!(
        result,
        json!({"unidentified_candidates":[{"name":{"ja":"メイジブラッド","en":"Mageblood"}}]})
    );
    assert_eq!(transport.requests.load(Ordering::Relaxed), 0);
}

#[test]
fn negotiates_initialize_and_handles_ping_and_notifications() {
    let dir = TestDirectory::new().unwrap();
    let mut server = McpServer::new(&dir.0).unwrap();
    for (requested, returned) in [("2025-06-18", "2025-06-18"), ("future", "2025-11-25")] {
        let init = request(
            &mut server,
            "initialize",
            json!({
                "protocolVersion": requested, "capabilities": {}, "clientInfo": {"name":"test","version":"1"}
            }),
        );
        assert_eq!(init["jsonrpc"], "2.0");
        assert_eq!(init["id"], "test");
        assert_eq!(init["result"]["protocolVersion"], returned);
        assert_eq!(init["result"]["capabilities"], json!({"tools":{}}));
        assert_eq!(init["result"]["serverInfo"]["name"], "faustx-mcp");
        assert_eq!(
            init["result"]["serverInfo"]["version"],
            env!("CARGO_PKG_VERSION")
        );
    }
    assert_eq!(request(&mut server, "ping", json!({}))["result"], json!({}));
    for notification in [
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","method":"tools/call","params":{"name":"save_trade_bookmark"}}"#,
    ] {
        assert!(server.handle_json_line(notification).is_none());
    }
    assert!(!dir.0.join("saved-trades.json").exists());
}

#[test]
fn reports_json_rpc_and_tool_errors() {
    let dir = TestDirectory::new().unwrap();
    let mut server = McpServer::new(&dir.0).unwrap();
    for (input, code) in [
        ("{", -32700),
        ("[]", -32600),
        (r#"{"jsonrpc":"1.0","method":"ping","id":7}"#, -32600),
        (r#"{"jsonrpc":"2.0","method":"ping","id":[]}"#, -32600),
        (r#"{"jsonrpc":"2.0","method":"ping","id":null}"#, -32600),
        (r#"{"jsonrpc":"2.0","method":"ping","id":1.5}"#, -32600),
        (r#"{"jsonrpc":"2.0","method":"invalid","id":7}"#, -32601),
        (
            r#"{"jsonrpc":"2.0","method":"ping","id":7,"params":[]}"#,
            -32602,
        ),
    ] {
        assert_eq!(line(&mut server, input)["error"]["code"], code);
    }
    for params in [
        json!({"name":"unknown"}),
        json!({"name":"parse_item_text","arguments":false}),
    ] {
        assert_eq!(
            request(&mut server, "tools/call", params)["error"]["code"],
            -32602
        );
    }
    for params in [
        json!({"name":"parse_item_text","arguments":{"text":"invalid"}}),
        json!({"name":"lookup_cross_locale","arguments":{"query":"x","game":"invalid"}}),
        json!({"name":"get_currency_rates","arguments":{"game":"poe1","league":"Standard","from":"chaos","amount":-1}}),
    ] {
        let result = request(&mut server, "tools/call", params);
        assert_eq!(result["result"]["isError"], true);
        assert!(result["result"]["content"][0]["text"].is_string());
    }
}

#[test]
fn discovers_all_ten_tools_with_input_schemas() {
    let dir = TestDirectory::new().unwrap();
    let mut server = McpServer::new(&dir.0).unwrap();
    let reply = request(&mut server, "tools/list", json!({}));
    let tools = reply["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 10);
    for name in [
        "lookup_cross_locale",
        "parse_item_text",
        "build_trade_query",
        "get_currency_rates",
        "get_reference_price",
        "list_saved_trades",
        "save_trade_bookmark",
        "import_trade_url",
        "export_saved_trades",
        "list_search_history",
    ] {
        let tool = tools.iter().find(|tool| tool["name"] == name).unwrap();
        assert_ne!(tool["description"].as_str().unwrap(), "");
        assert_eq!(tool["inputSchema"]["type"], "object");
        assert!(tool["inputSchema"]["properties"].is_object());
    }
}

#[test]
fn reference_price_accepts_names_and_copy_text_without_network_in_offline_mode() {
    let dir = TestDirectory::new().unwrap();
    let transport = Arc::new(Official::default());
    let mut server = McpServer::with_transport(&dir.0, transport.clone()).unwrap();
    let legacy = dir.0.join("custom-rates.json");
    let legacy_contents = br#"{"schema_version":1,"entries":[{"game":"poe2","league":"Standard","currency_id":"divine","base_amount":125.0,"note":"manual"}]}"#;
    fs::write(&legacy, legacy_contents).unwrap();
    call(
        &mut server,
        "get_currency_rates",
        json!({"game":"poe2","league":"Standard"}),
    );
    let requests = transport.requests.load(Ordering::Relaxed);
    let mut server = McpServer::with_transport(&dir.0, transport.clone()).unwrap();
    for target in [
        json!({"name":"神のオーブ"}),
        json!({"text":"Rarity: Currency\nDivine Orb"}),
    ] {
        let mut args = target;
        args["game"] = json!("poe2");
        args["league"] = json!("Standard");
        args["offline"] = json!(true);
        let price = call(&mut server, "get_reference_price", args);
        assert_eq!(price["source"], "official_exchange");
        assert_eq!(price["base_amount"], json!(200.0));
        assert!(price.get("note").is_none());
    }
    let unavailable = request(
        &mut server,
        "tools/call",
        json!({
            "name":"get_reference_price",
            "arguments":{"game":"poe1","league":"Standard","name":"Mageblood","offline":true}
        }),
    );
    assert_eq!(unavailable["result"]["isError"], true);
    assert_eq!(transport.requests.load(Ordering::Relaxed), requests);
    assert_eq!(fs::read(legacy).unwrap(), legacy_contents);
}

#[test]
fn poe2_mcp_reuses_reference_prices_and_conversion_rates_from_disk() {
    #[derive(Default)]
    struct Prices(AtomicUsize);

    impl HttpTransport for Prices {
        fn get(&self, url: &str) -> Result<HttpResponse, HttpError> {
            self.0.fetch_add(1, Ordering::Relaxed);
            let body = if url.starts_with("https://web.poecdn.com/api/currency-exchange/poe2/") {
                json!({"markets":[]})
            } else if url
                == "https://poe.ninja/poe2/api/economy/exchange/current/overview?league=Standard&type=Fragments"
            {
                json!({
                    "core":{"primary":"exalted","rates":{"divine":0.005}},
                    "items":[
                        {"id":"ancient","name":"Ancient Crisis Fragment"},
                        {"id":"weathered","name":"Weathered Crisis Fragment"}
                    ],
                    "lines":[
                        {"id":"ancient","primaryValue":100.0,"sparkline":{"data":[0.0,null,1.5],"totalChange":1.5}},
                        {"id":"weathered","primaryValue":25.0}
                    ]
                })
            } else if url.ends_with("&type=Currency") {
                json!({"core":{"primary":"exalted","rates":{"divine":0.005}},"items":[],"lines":[]})
            } else {
                return Err(HttpError::Transport(format!("unexpected URL {url}")));
            };
            Ok(HttpResponse {
                status: 200,
                headers: BTreeMap::new(),
                body: body.to_string(),
            })
        }

        fn post_json(&self, _url: &str, _body: &Value) -> Result<HttpResponse, HttpError> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Err(HttpError::Transport("unexpected POST".into()))
        }
    }

    let dir = TestDirectory::new().unwrap();
    let transport = Arc::new(Prices::default());
    let mut server = McpServer::with_transport(&dir.0, transport.clone()).unwrap();
    let mut args = json!({"game":"poe2","league":"Standard","name":"Ancient Crisis Fragment"});
    let price = call(&mut server, "get_reference_price", args.clone());
    assert_eq!(price["base_currency"], "Exalted Orb");
    assert_eq!(price["divine_amount"], json!(0.5));
    assert_eq!(price["sparkline_7d"], json!([0.0, null, 1.5]));
    assert_eq!(price["related"][0]["name"], "Weathered Crisis Fragment");
    assert_eq!(price["related"][0]["base_amount"], json!(25.0));

    let conversion_args = json!({"game":"poe2","league":"Standard","from":"神のオーブ","amount":2});
    let converted = call(&mut server, "get_currency_rates", conversion_args.clone());
    assert_eq!(converted["conversion"]["amount"], json!(400.0));
    assert!(converted["conversion"].get("used_custom_rate").is_none());

    let requests = transport.0.load(Ordering::Relaxed);
    drop(server);
    let mut reopened = McpServer::with_transport(&dir.0, transport.clone()).unwrap();
    args["offline"] = json!(true);
    let restored = call(&mut reopened, "get_reference_price", args);
    assert_eq!(restored, price);
    let mut conversion_args = conversion_args;
    conversion_args["offline"] = json!(true);
    let cached = call(&mut reopened, "get_currency_rates", conversion_args);
    assert_eq!(cached["conversion"], converted["conversion"]);
    assert_eq!(transport.0.load(Ordering::Relaxed), requests);
}

#[test]
fn looks_up_both_languages_and_parses_both_games() {
    let dir = TestDirectory::new().unwrap();
    let mut server = McpServer::new(&dir.0).unwrap();
    for query in ["Headhunter", "ヘッドハンター"] {
        let lookup = call(
            &mut server,
            "lookup_cross_locale",
            json!({
                "query":query,"kind":"item","game":"poe1","limit":1
            }),
        );
        let hits = lookup["hits"].as_array().unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(
            hits[0]["text"],
            json!({"en":"Headhunter","ja":"ヘッドハンター"})
        );
    }
    for game in ["poe1", "poe2"] {
        for (locale, text) in [
            (
                "en",
                "Item Class: Stackable Currency\nRarity: Currency\nChaos Orb\n--------\nStack Size: 2/20",
            ),
            (
                "ja",
                "アイテムクラス: スタック可能な通貨\nレアリティ: 通貨\nカオスオーブ\n--------\nスタック数: 2/20",
            ),
        ] {
            let parsed = call(
                &mut server,
                "parse_item_text",
                json!({"text":text,"game_hint":game}),
            );
            assert_eq!(parsed["game"], game);
            assert_eq!(parsed["source_locale"], locale);
            assert_eq!(parsed["localized_name"]["en"], "Chaos Orb");
        }
    }
}

#[test]
fn poe2_clipboard_queries_keep_tier_and_equipment_scope() {
    let dir = TestDirectory::new().unwrap();
    let mut server = McpServer::with_transport(&dir.0, Arc::new(Official::default())).unwrap();
    for text in [
        "アイテムクラス: 弓\nレアリティ: マジック\nウォーボウ\n--------\n未鑑定 (ティア2)",
        "Item Class: Bows\nRarity: Magic\nWarbow\n--------\nUnidentified (Tier: 2)",
    ] {
        let built = call(
            &mut server,
            "build_trade_query",
            json!({"text":text,"game_hint":"poe2","league":"Standard"}),
        );
        let misc = &built["payload"]["query"]["filters"]["misc_filters"]["filters"];
        assert_eq!(misc["identified"]["option"], "false");
        assert_eq!(misc["unidentified_tier"], json!({"min":2,"max":2}));
    }
    for (class, base, category) in [
        ("トラップ", "籠のトラップ", "weapon.trap"),
        (
            "クレストシールド",
            "神聖なクレストシールド",
            "armour.shield",
        ),
    ] {
        let text = format!("アイテムクラス: {class}\nレアリティ: レア\n試験\n{base}");
        let built = call(
            &mut server,
            "build_trade_query",
            json!({"text":text,"league":"Standard","options":{"match_base_type":false}}),
        );
        let query = &built["payload"]["query"];
        assert!(query.get("type").is_none());
        assert_eq!(
            query["filters"]["type_filters"]["filters"]["category"]["option"],
            category
        );
    }
}

#[test]
fn builds_official_queries_from_text_and_dictionary_hit() {
    let dir = TestDirectory::new().unwrap();
    let transport = Arc::new(Official::default());
    let mut server = McpServer::with_transport(&dir.0, transport.clone()).unwrap();
    let lookup = call(
        &mut server,
        "lookup_cross_locale",
        json!({
            "query":"Headhunter","kind":"item","game":"poe1","limit":1
        }),
    );
    let built = call(
        &mut server,
        "build_trade_query",
        json!({
            "hit":lookup["hits"][0],"league":"Standard","locale":"ja"
        }),
    );
    assert_eq!(built["payload"]["query"]["name"], "Headhunter");
    let url = built["official_trade_url"].as_str().unwrap();
    assert!(url.starts_with("https://jp.pathofexile.com/trade/search/Standard?q=%7B"));
    assert!(url.contains(
        "%22name%22%3A%22%E3%83%98%E3%83%83%E3%83%89%E3%83%8F%E3%83%B3%E3%82%BF%E3%83%BC%22"
    ));
    assert!(!url.contains("Headhunter"));
    assert!(built.get("warnings").is_none());

    let built = call(
        &mut server,
        "build_trade_query",
        json!({
            "text":"Item Class: Belts\nRarity: Normal\nUncatalogued Belt",
            "game_hint":"poe1","league":"Standard","locale":"ja",
            "options":{"listed_within":"one_week"}
        }),
    );
    assert_eq!(built["payload"]["query"]["type"], "Uncatalogued Belt");
    assert!(built["query"].get("listed_within").is_none());
    assert!(
        built["payload"]["query"]["filters"]["trade_filters"]["filters"]
            .get("indexed")
            .is_none()
    );
    let url = built["official_trade_url"].as_str().unwrap();
    assert!(url.starts_with("https://www.pathofexile.com/"));
    assert!(url.contains("Uncatalogued%20Belt"));
    assert!(built.get("warnings").is_none());

    let built = call(
        &mut server,
        "build_trade_query",
        json!({
            "text":"レアリティ: 通貨\nカオスオーブ","game_hint":"poe2","league":"Hardcore Standard"
        }),
    );
    assert_eq!(built["payload"]["query"]["type"], "Chaos Orb");
    let url = built["official_trade_url"].as_str().unwrap();
    assert!(
        url.starts_with("https://www.pathofexile.com/trade2/search/poe2/Hardcore%20Standard?q=%7B")
    );
    assert!(url.contains("%22type%22%3A%22Chaos%20Orb%22"));
    assert_eq!(transport.requests.load(Ordering::Relaxed), 0);
}

#[test]
fn warns_when_exact_base_matching_cannot_be_applied() {
    let dir = TestDirectory::new().unwrap();
    let mut server = McpServer::new(&dir.0).unwrap();
    for enabled in [true, false] {
        let built = call(
            &mut server,
            "build_trade_query",
            json!({
                "text":"アイテムクラス: ベルト\nレアリティ: ノーマル\n未登録のベルト",
                "game_hint":"poe1","league":"Standard",
                "options":{"match_base_type":enabled}
            }),
        );
        assert!(built["payload"]["query"].get("type").is_none());
        assert_eq!(built.get("warnings").is_some(), enabled);
    }
}

#[test]
fn returns_market_rates_conversion_and_cached_24_hour_trend() {
    let dir = TestDirectory::new().unwrap();
    let transport = Arc::new(Official::default());
    let mut server = McpServer::with_transport(&dir.0, transport.clone()).unwrap();
    let args = json!({"game":"poe2","league":"Standard","from":"神のオーブ","to":"exalted","amount":2,"include_trend":true});
    let result = call(&mut server, "get_currency_rates", args.clone());
    assert_eq!(result["conversion"]["amount"], json!(400.0));
    assert_eq!(result["trend"]["points"].as_array().unwrap().len(), 24);
    assert_eq!(transport.requests.load(Ordering::Relaxed), 24);

    let mut reopened = McpServer::with_transport(&dir.0, transport.clone()).unwrap();
    let cached = call(&mut reopened, "get_currency_rates", args);
    assert_eq!(cached["trend"], result["trend"]);
    assert_eq!(transport.requests.load(Ordering::Relaxed), 24);
    let result = call(
        &mut reopened,
        "get_currency_rates",
        json!({"game":"poe2","league":"Standard","offline":true}),
    );
    let rates = result["rates"].as_array().unwrap();
    assert_eq!(rates.len(), 2);
    let divine = rates
        .iter()
        .find(|row| row["resolved_currency_id"] == DIVINE_METADATA)
        .unwrap();
    assert_eq!(
        divine["input"],
        json!({"query":DIVINE_METADATA,"quantity":1.0})
    );
    assert_eq!(divine["unit_base_price"], json!(200.0));
    assert_eq!(divine["unit_divine_price"], json!(1.0));
    assert_eq!(divine["source"], "official_exchange");
    assert!(divine.get("used_custom_rate").is_none());
}

#[test]
fn falls_back_to_partial_disk_cache_when_latest_hour_is_unreachable() {
    let dir = TestDirectory::new().unwrap();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let previous = latest_completed_hour(now) - 3600;
    let cache = dir.0.join("exchange-cache");
    fs::create_dir(&cache).unwrap();
    let digest = Official::default()
        .get("https://web.poecdn.com/api/currency-exchange/poe2/fixture")
        .unwrap();
    fs::write(cache.join(format!("poe2-{previous}.json")), digest.body).unwrap();
    let mut server = McpServer::with_transport(
        &dir.0,
        Arc::new(Official {
            offline: true,
            ..Official::default()
        }),
    )
    .unwrap();
    let result = call(
        &mut server,
        "get_currency_rates",
        json!({
            "game":"poe2","league":"Standard","from":"divine","include_trend":true
        }),
    );
    assert_eq!(result["conversion"]["amount"], json!(200.0));
    assert_eq!(result["hours_available"], 1);
    assert_eq!(result["trend"]["points"][0]["hour_unix_secs"], previous);
    assert!(result["refresh_error"].is_string());
}

#[test]
fn saves_lists_exports_and_reopens_bookmarks_without_lost_updates() {
    let dir = TestDirectory::new().unwrap();
    let first = McpServer::new(&dir.0).unwrap();
    let second = McpServer::new(&dir.0).unwrap();
    let save = |mut server, title| {
        call(
            &mut server,
            "save_trade_bookmark",
            json!({
                "folder_title":"装備","title":title,"league":"Standard","query":query(),"tags":["Build"]
            }),
        )
    };
    let a = std::thread::spawn(move || save(first, "First"));
    let b = std::thread::spawn(move || save(second, "Second"));
    let saved = a.join().unwrap();
    assert_eq!(saved["folder_id"], b.join().unwrap()["folder_id"]);
    let mut server = McpServer::new(&dir.0).unwrap();
    let list = call(
        &mut server,
        "list_saved_trades",
        json!({"query":"Build","game":"poe1","league":"Covens"}),
    );
    assert_eq!(list["folders"][0]["title"], "装備");
    assert_eq!(list["bookmarks"].as_array().unwrap().len(), 2);
    for args in [json!({}), json!({"folder_id":saved["folder_id"]})] {
        let exported = call(&mut server, "export_saved_trades", args);
        assert_eq!(exported["schema_version"], 1);
        assert_eq!(
            exported["folders"][0]["bookmarks"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
    }
}

#[test]
fn imports_official_search_to_selected_folder_and_preserves_advanced_query() -> io::Result<()> {
    let dir = TestDirectory::new()?;
    let mut server = McpServer::new(&dir.0)?;
    let payload = json!({"query":{"type":"Divine Orb","stats":[{"type":"weight","value":{"min":5},
        "filters":[{"id":"explicit.example","value":{"weight":2}}]}]},"sort":{"price":"desc"}});
    let url = faustx_core::query::official_trade_query_url(
        GameVersion::Poe2,
        faustx_core::Locale::En,
        "Hardcore Test",
        &payload,
    );
    let saved = call(
        &mut server,
        "import_trade_url",
        json!({
            "input":url,"folder_title":"Imported fixture","tags":["build"],"note":"note",
            "follow_active_league":true,"target_price":{"max_amount":2,"currency":"divine"},
            "alert_only_under_target":true
        }),
    );
    let second = call(
        &mut server,
        "import_trade_url",
        json!({
            "input":r#"{"type":"Divine Orb"}"#,"folder_id":saved["folder_id"],"game":"poe2","league":"Standard","title":"Manual title"
        }),
    );
    assert_eq!(saved["folder_id"], second["folder_id"]);
    let exported = call(
        &mut server,
        "export_saved_trades",
        json!({"folder_id":saved["folder_id"]}),
    );
    assert_eq!(exported["schema_version"], 1);
    let bookmarks = &exported["folders"][0]["bookmarks"];
    assert_eq!(bookmarks[0]["id"], saved["bookmark_id"]);
    assert_eq!(bookmarks[0]["game"], "poe2");
    assert_eq!(bookmarks[0]["league"], "Hardcore Test");
    assert_eq!(bookmarks[0]["title"], "Divine Orb");
    assert_eq!(bookmarks[0]["tags"], json!(["build"]));
    assert_eq!(bookmarks[0]["note"], "note");
    assert_eq!(bookmarks[0]["query"]["raw_official_payload"], payload);
    assert_eq!(bookmarks[0]["target_price"]["currency"], "divine");
    assert_eq!(bookmarks[0]["alert_only_under_target"], true);
    assert_eq!(bookmarks[0]["follow_active_league"], true);
    assert_eq!(bookmarks[1]["title"], "Manual title");

    let error = request(
        &mut server,
        "tools/call",
        json!({
            "name":"import_trade_url","arguments":{"input":"https://www.pathofexile.com/trade/search/Standard/id"}
        }),
    );
    assert_eq!(error["result"]["isError"], true);
    let error_text = error.to_string();
    assert!(error_text.contains("?q="));
    assert!(error_text.contains("search JSON"));
    assert_eq!(
        call(&mut server, "export_saved_trades", json!({}))["folders"][0]["bookmarks"],
        *bookmarks
    );
    Ok(())
}

#[test]
fn preserves_corrupted_saved_trade_file_on_failed_write() {
    let dir = TestDirectory::new().unwrap();
    for name in ["saved-trades.json", "saved-trades-poe1.json"] {
        let path = dir.0.join(name);
        fs::write(&path, "corrupted").unwrap();
        let mut server = McpServer::new(&dir.0).unwrap();
        let result = request(
            &mut server,
            "tools/call",
            json!({
                "name":"save_trade_bookmark","arguments":{"title":"test","league":"Standard","query":query()}
            }),
        );
        assert_eq!(result["result"]["isError"], true);
        assert_eq!(fs::read_to_string(&path).unwrap(), "corrupted");
        assert!(!dir.0.join("saved-trades-poe2.json").exists());
        if name == "saved-trades.json" {
            assert!(!dir.0.join("saved-trades-poe1.json").exists());
        }
        fs::remove_file(path).unwrap();
    }
}

#[test]
fn migrates_legacy_records_and_exports_game_scoped_or_combined_data() {
    use faustx_core::SavedTradeStore;

    let dir = TestDirectory::new().unwrap();
    let legacy_path = dir.0.join("saved-trades.json");
    let mut poe2_query = query();
    poe2_query["game"] = json!("poe2");
    let legacy = json!({"schema_version":1,"folders":[{"id":"shared","title":"Builds","bookmarks":[
        {"id":"one","title":"First","game":"poe1","league":"Standard","query":query()},
        {"id":"two","title":"Second","game":"poe2","league":"Standard","query":poe2_query}
    ]}]})
    .to_string();
    fs::write(&legacy_path, &legacy).unwrap();
    let mut server = McpServer::new(&dir.0).unwrap();
    let list = call(&mut server, "list_saved_trades", json!({}));
    assert_eq!(list["folders"].as_array().unwrap().len(), 2);
    assert_eq!(list["bookmarks"].as_array().unwrap().len(), 2);
    for (game, id) in [("poe1", "one"), ("poe2", "two")] {
        let list = call(&mut server, "list_saved_trades", json!({"game":game}));
        assert_eq!(list["folders"][0]["game"], game);
        assert_eq!(list["bookmarks"].as_array().unwrap().len(), 1);
        let exported = call(
            &mut server,
            "export_saved_trades",
            json!({"game":game,"folder_id":"shared"}),
        );
        assert_eq!(exported["folders"][0]["bookmarks"][0]["id"], id);
        assert!(dir.0.join(format!("saved-trades-{game}.json")).exists());
    }

    let first_before = fs::read(dir.0.join("saved-trades-poe1.json")).unwrap();
    let result = call(
        &mut server,
        "save_trade_bookmark",
        json!({
            "folder_id":"shared", "title":"New", "league":"Standard","query":poe2_query,
        }),
    );
    assert_eq!(result["game"], "poe2");
    assert_eq!(
        fs::read(dir.0.join("saved-trades-poe1.json")).unwrap(),
        first_before
    );
    let poe2 = SavedTradeStore::load_from_path(dir.0.join("saved-trades-poe2.json")).unwrap();
    assert_eq!(poe2.folders[0].bookmarks.len(), 2);
    for args in [json!({}), json!({"folder_id":"shared"})] {
        let exported = call(&mut server, "export_saved_trades", args);
        let store = SavedTradeStore::import_json(&exported.to_string()).unwrap();
        assert_eq!(store.folders.len(), 2);
        assert_eq!(store.filter_bookmarks(None, "").len(), 3);
    }
    assert_eq!(fs::read_to_string(legacy_path).unwrap(), legacy);
}

#[test]
fn lists_search_history_and_filters_favorites() {
    let dir = TestDirectory::new().unwrap();
    let mut core = CoreService::default();
    for (name, pinned) in [("Favorite", true), ("Other", false)] {
        let mut query = query();
        query["name"] = json!(name);
        core.record_search(SearchHistoryEntry {
            id: String::new(),
            title: name.to_owned(),
            game: GameVersion::Poe1,
            league: "Standard".to_owned(),
            query: serde_json::from_value(query).unwrap(),
            appraisal: None,
            pinned,
            searched_at_unix_secs: 123,
            total_matches: None,
            summary_label: None,
            official_trade_url: None,
        })
        .unwrap();
    }
    core.save_search_history(dir.0.join("search-history.json"))
        .unwrap();
    let mut server = McpServer::new(&dir.0).unwrap();
    let list = call(&mut server, "list_search_history", json!({}));
    assert_eq!(list["entries"].as_array().unwrap().len(), 2);
    let favorites = call(
        &mut server,
        "list_search_history",
        json!({"pinned_only":true,"game":"poe1"}),
    );
    assert_eq!(favorites["entries"].as_array().unwrap().len(), 1);
    assert_eq!(favorites["entries"][0]["title"], "Favorite");

    fs::remove_file(dir.0.join("search-history.json")).unwrap();
    let list = call(&mut server, "list_search_history", json!({}));
    assert_eq!(list["entries"], json!([]));
}

#[test]
fn runs_real_stdio_binary_with_one_response_line_per_request() {
    struct ChildGuard(std::process::Child);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            drop(self.0.kill());
            drop(self.0.wait());
        }
    }

    let dir = TestDirectory::new().unwrap();
    let mut child = ChildGuard(
        Command::new(env!("CARGO_BIN_EXE_faustx-mcp"))
            .arg("--data-dir")
            .arg(&dir.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut stdout = child.0.stdout.take().unwrap();
    let mut stderr = child.0.stderr.take().unwrap();
    let stdout_reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout.read_to_end(&mut bytes).unwrap();
        bytes
    });
    let stderr_reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stderr.read_to_end(&mut bytes).unwrap();
        bytes
    });
    let input = concat!(
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2025-11-25\"}}\n",
        "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n"
    );
    let mut stdin = child.0.stdin.take().unwrap();
    stdin.write_all(input.as_bytes()).unwrap();
    stdin.write_all(b"\xff\n").unwrap();
    let ping = br#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#;
    let remaining = 4 * 1024 * 1024 - ping.len();
    for extra in [1, 0] {
        stdin.write_all(ping).unwrap();
        stdin.write_all(&vec![b' '; remaining + extra]).unwrap();
        stdin.write_all(b"\n").unwrap();
    }
    drop(stdin);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            break Some(status);
        }
        if std::time::Instant::now() >= deadline {
            drop(child.0.kill());
            child.0.wait().unwrap();
            break None;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    let stdout = stdout_reader.join().unwrap();
    let stderr = stderr_reader.join().unwrap();
    assert!(
        status.is_some(),
        "server timed out; stderr: {}",
        String::from_utf8_lossy(&stderr)
    );
    assert!(status.unwrap().success());
    assert_eq!(stderr, [] as [u8; 0]);
    let stdout = String::from_utf8(stdout).unwrap();
    let messages: Vec<Value> = stdout
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(messages.len(), 4);
    assert_eq!(messages[0]["id"], 1);
    for message in &messages[1..3] {
        assert_eq!(message["id"], Value::Null);
        assert_eq!(message["error"]["code"], -32700);
    }
    assert_eq!(messages[3]["id"], 2);
    assert_eq!(messages[3]["result"], json!({}));
}
