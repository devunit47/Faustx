use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use faustx_core::exchange::{DIVINE_METADATA, ExchangeSnapshot, base_metadata};
use faustx_core::http::{HttpError, HttpResponse, HttpTransport};
use faustx_core::{
    BookmarkFilter, BookmarkPatch, CoreService, GameVersion, HistoryFilter, MarketCurrency,
    MarketScope, SavedTradeBookmark, SavedTradeError, SavedTradeFolder, SavedTradeStore,
    SearchHistoryEntry, SearchHistoryError, SearchHistoryStore, SyncExchangeRequest, TradeQuery,
    query_from_lookup_hit,
};
use faustx_data::{Catalog, ItemEntry, ItemKind, LocalizedText, LookupKind, LookupRequest};
use serde_json::{Value, json};

const POE1: GameVersion = GameVersion::Poe1;
const POE2: GameVersion = GameVersion::Poe2;
const STANDARD: &str = "Standard";
const REGAL: &str = "Metadata/Items/Currency/CurrencyUpgradeMagicToRare";
const HOUR: u64 = 3600;

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> io::Result<Self> {
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos();
        let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "faustx-phase2a-{}-{stamp}-{sequence}",
            std::process::id()
        ));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        drop(fs::remove_dir_all(&self.0));
    }
}

fn query(game: GameVersion, id: &str) -> TradeQuery {
    TradeQuery {
        item_identity: Some(id.to_owned()),
        ..TradeQuery::empty(game)
    }
}

fn bookmark(id: &str) -> SavedTradeBookmark {
    SavedTradeBookmark {
        id: id.to_owned(),
        title: "Headhunter".to_owned(),
        game: POE1,
        league: STANDARD.to_owned(),
        query: query(POE1, "head"),
        appraisal: None,
        tags: vec!["Build".to_owned()],
        note: "価格比較".to_owned(),
        target_price_note: String::new(),
        follow_active_league: false,
        target_price: None,
        alert_only_under_target: false,
    }
}

#[test]
fn saved_trade_migration_partitions_folders_and_preserves_backup() {
    use faustx_core::{LEGACY_SAVED_TRADES_FILE, saved_trades_file_name};

    let directory = TempDir::new().unwrap();
    let path = directory.0.join(LEGACY_SAVED_TRADES_FILE);
    let mut legacy = SavedTradeStore::default();
    let one = legacy.create_folder("First").unwrap();
    let two = legacy.create_folder("Second").unwrap();
    let both = legacy.create_folder("Mixed").unwrap();
    let empty = legacy.create_folder("Empty").unwrap();
    let first = bookmark("");
    let second = SavedTradeBookmark {
        game: POE2,
        query: query(POE2, "ring"),
        ..bookmark("")
    };
    legacy.add_bookmark(&one, first.clone()).unwrap();
    legacy.add_bookmark(&two, second.clone()).unwrap();
    let first_id = legacy.add_bookmark(&both, first).unwrap();
    let second_id = legacy.add_bookmark(&both, second).unwrap();
    legacy.save_to_path(&path).unwrap();
    let before = fs::read(&path).unwrap();

    assert_eq!(
        legacy.validate_for_game(POE1),
        Err(SavedTradeError::GameMismatch(
            legacy.folders[1].bookmarks[0].id.clone()
        ))
    );
    let mut core = CoreService::default();
    let split = core.load_game_saved_trades(&directory.0).unwrap().clone();
    for (game, only, shared_id) in [(POE1, &one, first_id), (POE2, &two, second_id)] {
        let store = split.get(game);
        store.validate_for_game(game).unwrap();
        assert_eq!(
            store
                .folders
                .iter()
                .map(|folder| &folder.id)
                .collect::<Vec<_>>(),
            vec![only, &both, &empty]
        );
        assert_eq!(store.folders[1].title, "Mixed");
        assert_eq!(store.folders[1].bookmarks[0].id, shared_id);
        assert_eq!(
            *store,
            SavedTradeStore::load_from_path(directory.0.join(saved_trades_file_name(game)))
                .unwrap()
        );
    }
    assert_eq!(fs::read(&path).unwrap(), before);
    assert!(!CoreService::migrate_legacy_saved_trades(&directory.0).unwrap());
    let (first, second) = legacy.split_for_import(POE2);
    assert_eq!(first.folders.len(), 2);
    assert_eq!(second.folders[2].id, empty);
    assert_eq!(second.folders.len(), 3);
    let (first, second) = legacy.split_for_import(POE1);
    assert_eq!(first.folders[2].id, empty);
    assert_eq!(second.folders.len(), 2);
}

proptest::proptest! {
#![proptest_config(proptest::test_runner::Config {
    failure_persistence: Some(Box::new(proptest::test_runner::FileFailurePersistence::Direct(
        concat!(env!("CARGO_MANIFEST_DIR"), "/proptest-regressions/integration/phase2a.txt")
    ))),
    ..proptest::test_runner::Config::default()
})]
#[test]
fn prop_saved_trade_migration_resumes_without_replacing_the_written_game(one_count in 1..8, two_count in 1..8) {
    use faustx_core::{LEGACY_SAVED_TRADES_FILE, saved_trades_file_name};

    let mut legacy = SavedTradeStore::default();
    let folder = legacy.create_folder("Builds").unwrap();
    for (game, count) in [(POE1, one_count), (POE2, two_count)] {
        for _ in 0..count {
            legacy.add_bookmark(&folder, SavedTradeBookmark {
                game, query: query(game, "ring"), ..bookmark("")
            }).unwrap();
        }
    }
    let (one, two) = legacy.split_by_game();
    for (written, missing, expected) in [(POE1, POE2, &two), (POE2, POE1, &one)] {
        let directory = TempDir::new().unwrap();
        let legacy_path = directory.0.join(LEGACY_SAVED_TRADES_FILE);
        let written_path = directory.0.join(saved_trades_file_name(written));
        let missing_path = directory.0.join(saved_trades_file_name(missing));
        legacy.save_to_path(&legacy_path).unwrap();
        let legacy_bytes = fs::read(&legacy_path).unwrap();
        let mut existing = if written == POE1 {
            one.clone()
        } else {
            two.clone()
        };
        existing
            .create_folder("Created after interruption")
            .unwrap();
        existing.save_to_path(&written_path).unwrap();
        let written_bytes = fs::read(&written_path).unwrap();
        assert!(!missing_path.exists());

        let mut core = CoreService::default();
        let stores = core.load_game_saved_trades(&directory.0).unwrap();
        assert_eq!(stores.get(written), &existing);
        assert_eq!(stores.get(missing), expected);
        assert_eq!(fs::read(&written_path).unwrap(), written_bytes);
        assert_eq!(fs::read(&legacy_path).unwrap(), legacy_bytes);

        fs::remove_file(&missing_path).unwrap();
        core.reload_game_saved_trades(&directory.0).unwrap();
        assert!(!missing_path.exists());
        assert_eq!(core.saved_trades_for(missing), &SavedTradeStore::default());
    }
}
}

#[test]
fn saved_trade_migration_preserves_invalid_legacy_and_existing_game_file() {
    use faustx_core::{LEGACY_SAVED_TRADES_FILE, saved_trades_file_name};

    let directory = TempDir::new().unwrap();
    let legacy = directory.0.join(LEGACY_SAVED_TRADES_FILE);
    let first = directory.0.join(saved_trades_file_name(POE1));
    let second = directory.0.join(saved_trades_file_name(POE2));
    fs::write(&legacy, b"{invalid").unwrap();
    assert!(CoreService::migrate_legacy_saved_trades(&directory.0).is_err());
    assert!(!first.exists());
    assert!(!second.exists());
    let mut core = CoreService::default();
    core.edit_game_saved_trades(&directory.0, POE2, |_| Ok(()))
        .unwrap_err();
    assert_eq!(fs::read(&legacy).unwrap(), b"{invalid");
    SavedTradeStore::default().save_to_path(&second).unwrap();
    let before = fs::read(&second).unwrap();
    assert!(CoreService::migrate_legacy_saved_trades(&directory.0).is_err());
    assert!(!first.exists());
    assert_eq!(fs::read(&second).unwrap(), before);
    assert_eq!(fs::read(&legacy).unwrap(), b"{invalid");

    SavedTradeStore::default().save_to_path(&first).unwrap();
    assert!(!CoreService::migrate_legacy_saved_trades(&directory.0).unwrap());
    core.reload_game_saved_trades(&directory.0).unwrap();

    let mut wrong = SavedTradeStore::default();
    let folder = wrong.create_folder("Wrong game").unwrap();
    let id = wrong.add_bookmark(&folder, bookmark("")).unwrap();
    let replace = core.edit_game_saved_trades(&directory.0, POE2, |store| {
        *store = wrong.clone();
        Ok(())
    });
    assert_eq!(replace, Err(SavedTradeError::GameMismatch(id.clone())));
    assert_eq!(fs::read(&second).unwrap(), before);
    wrong.save_to_path(second).unwrap();
    assert_eq!(
        core.reload_game_saved_trades(&directory.0),
        Err(SavedTradeError::GameMismatch(id))
    );
    assert_eq!(core.saved_trades_for(POE2), &SavedTradeStore::default());
}

#[test]
fn failed_two_game_edit_restores_the_first_file() {
    use faustx_core::saved_trades_file_name;

    let directory = TempDir::new().unwrap();
    let first = directory.0.join(saved_trades_file_name(POE1));
    let second = directory.0.join(saved_trades_file_name(POE2));
    let mut core = CoreService::default();
    core.edit_game_saved_trades(&directory.0, POE1, |store| store.create_folder("Original"))
        .unwrap();
    let original = core.game_saved_trades().clone();
    let original_bytes = fs::read(&first).unwrap();
    let result = core.edit_all_game_saved_trades(&directory.0, |stores| {
        stores.poe1.create_folder("First")?;
        stores.poe2.create_folder("Second")?;
        // Simulate a destination that becomes unwritable after both stores are loaded.
        fs::create_dir(&second)?;
        Ok(())
    });
    assert!(matches!(result, Err(SavedTradeError::Io(_))));
    assert_eq!(fs::read(first).unwrap(), original_bytes);
    assert_eq!(core.game_saved_trades(), &original);
}

#[test]
fn saved_trade_crud_filters_and_persists_through_service() {
    let directory = TempDir::new().unwrap();
    let path = directory.0.join("saved.json");
    let mut service = CoreService::default();
    let source = service.create_folder("Equipment".to_owned()).unwrap();
    let destination = service.create_folder("次のビルド".to_owned()).unwrap();
    let id = service.add_bookmark(&source, bookmark("ignored")).unwrap();
    assert_ne!(id, "ignored");
    let new_query = query(POE1, "new-unique");
    service
        .rename_folder(&destination, "Ｂｅｌｔ collection".to_owned())
        .unwrap();
    service
        .update_bookmark(
            &id,
            BookmarkPatch {
                folder_id: Some(destination.clone()),
                title: Some("Mageblood".to_owned()),
                tags: Some(vec!["Upgrade".to_owned()]),
                note: Some("ﾍﾞﾙﾄ交換".to_owned()),
                target_price_note: Some("80 div".to_owned()),
                league: Some("Hardcore".to_owned()),
                query: Some(new_query.clone()),
                ..BookmarkPatch::default()
            },
        )
        .unwrap();
    assert!(service.saved_trades().folders[0].bookmarks.is_empty());
    for text in ["　ＭＡＧＥ　", "upgrade", "ベルト交換", "belt collection"] {
        let rows = service.filter_bookmarks(&BookmarkFilter {
            game: Some(POE1),
            query: text.to_owned(),
        });
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].folder_id, destination);
        assert_eq!(rows[0].bookmark.id, id);
        assert_eq!(rows[0].bookmark.query, new_query);
        assert_eq!(rows[0].bookmark.target_price_note, "80 div");
    }
    assert!(
        service
            .filter_bookmarks(&BookmarkFilter {
                game: Some(POE2),
                ..BookmarkFilter::default()
            })
            .is_empty()
    );
    for patch in [
        BookmarkPatch {
            folder_id: Some("missing".to_owned()),
            ..BookmarkPatch::default()
        },
        BookmarkPatch {
            query: Some(query(POE2, "head")),
            ..BookmarkPatch::default()
        },
    ] {
        let before = service.saved_trades().clone();
        assert!(service.update_bookmark(&id, patch).is_err());
        assert_eq!(service.saved_trades(), &before);
    }
    service.persist_saved_trades(&path).unwrap();
    assert_eq!(
        SavedTradeStore::load_from_path(&path).unwrap(),
        *service.saved_trades()
    );
    assert_eq!(service.delete_bookmark(&id).unwrap().id, id);
    let second = service.add_bookmark(&destination, bookmark("")).unwrap();
    assert_eq!(
        service.delete_folder(&destination).unwrap().bookmarks[0].id,
        second
    );
    assert!(service.delete_bookmark(&second).is_err());
}

#[test]
fn saved_trade_merge_reassigns_only_collisions() {
    let mut service = CoreService::default();
    let folder = service.create_folder("Uniques".to_owned()).unwrap();
    let id = service.add_bookmark(&folder, bookmark("")).unwrap();
    let exported = service.export_folder_json(&folder).unwrap();
    let mut incoming = SavedTradeStore::import_json(&exported).unwrap();
    incoming.folders.push(SavedTradeFolder {
        id: "incoming-folder".to_owned(),
        title: "Items".to_owned(),
        bookmarks: vec![bookmark("incoming-bookmark")],
    });
    let summary = service
        .import_json_merge(&incoming.export_all_json().unwrap())
        .unwrap();
    assert_eq!(summary.added_folders, 2);
    assert_eq!(summary.added_bookmarks, 2);
    let result = SavedTradeStore::import_json(&service.export_all_json().unwrap()).unwrap();
    assert_eq!(result.folders[0], incoming.folders[0]);
    assert_ne!(result.folders[1].id, folder);
    assert_ne!(result.folders[1].bookmarks[0].id, id);
    assert_eq!(
        result.folders[1].bookmarks[0].query,
        incoming.folders[0].bookmarks[0].query
    );
    assert_eq!(result.folders[2], incoming.folders[1]);
}

#[test]
fn saved_trade_rejects_malformed_unknown_or_duplicate_imports_atomically() {
    let mut store = SavedTradeStore::default();
    let folder = store.create_folder("Existing").unwrap();
    store.add_bookmark(&folder, bookmark("")).unwrap();
    let before = store.clone();
    assert!(matches!(
        store.import_json_merge("{"),
        Err(SavedTradeError::Json(_))
    ));
    assert_eq!(
        store.import_json_merge(r#"{"schema_version":9,"folders":[]}"#),
        Err(SavedTradeError::UnsupportedVersion(9))
    );
    let mut duplicate = before.clone();
    let entry = duplicate.folders[0].bookmarks[0].clone();
    duplicate.folders[0].bookmarks.push(entry);
    let json = serde_json::to_string(&duplicate).unwrap();
    assert!(matches!(
        store.import_json_merge(&json),
        Err(SavedTradeError::DuplicateBookmarkId(_))
    ));
    assert_eq!(store, before);
}

fn history(game: GameVersion, item: &str, time: u64) -> SearchHistoryEntry {
    SearchHistoryEntry {
        id: String::new(),
        title: item.to_owned(),
        game,
        league: STANDARD.to_owned(),
        query: query(game, item),
        appraisal: None,
        pinned: false,
        searched_at_unix_secs: time,
        total_matches: Some(42),
        summary_label: Some("最安".to_owned()),
        official_trade_url: Some(
            "https://jp.pathofexile.com/trade/search/Standard/test".to_owned(),
        ),
    }
}

fn sample_appraisal() -> Option<faustx_core::SavedAppraisal> {
    use faustx_core::{QueryOptions, SavedAppraisal, SavedAppraisalPreset, parse_item_text};

    Some(SavedAppraisal {
        item: parse_item_text(
            "Rarity: Rare\nStorm Coil\nTwo-Stone Ring\n--------\nItem Level: 84",
            &Catalog::builtin_seed(),
            Some(POE1),
        )
        .ok()?,
        mods: Vec::new(),
        mod_bounds: Vec::new(),
        pseudos: Vec::new(),
        pseudo_bounds: Vec::new(),
        equipment: BTreeMap::new(),
        margin: 5,
        options: QueryOptions::default(),
        scope_base: true,
        preset: SavedAppraisalPreset::Finished,
        influences: Vec::new(),
        price_currency: None,
        price_range_texts: [String::new(), String::new()],
        minimum_texts: BTreeMap::from([("item_level".into(), "84".into())]),
        show_hidden_mods: true,
        conditions_collapsed: false,
        query_shape: None,
    })
}

#[test]
fn bookmark_patch_replaces_the_appraisal_and_preserves_bookmark_metadata() {
    use faustx_core::{RangeFilter, TargetPrice};

    let mut store = SavedTradeStore::default();
    let folder = store.create_folder("Appraisals").unwrap();
    let mut original = bookmark("");
    let mut appraisal = sample_appraisal().unwrap();
    original.query = appraisal.build_query();
    original.appraisal = Some(appraisal.clone());
    original.target_price = Some(TargetPrice {
        max_amount: 6.0,
        currency: "divine".into(),
    });
    original.target_price_note = "Budget".into();
    original.alert_only_under_target = true;
    original.follow_active_league = true;
    let id = store.add_bookmark(&folder, original).unwrap();
    let original = store.folders[0].bookmarks[0].clone();

    appraisal.scope_base = false;
    appraisal.show_hidden_mods = false;
    let edited_query = appraisal.build_query();
    let patch = BookmarkPatch {
        query: Some(edited_query.clone()),
        appraisal: Some(appraisal.clone()),
        ..BookmarkPatch::default()
    };
    let decoded = serde_json::from_value(serde_json::to_value(patch).unwrap()).unwrap();
    store.update_bookmark(&id, decoded).unwrap();
    assert_eq!(store.folders[0].id, folder);
    assert_eq!(
        store.folders[0].bookmarks,
        [SavedTradeBookmark {
            query: edited_query.clone(),
            appraisal: Some(appraisal.clone()),
            ..original
        }]
    );

    let mut price_only = edited_query;
    price_only.price_range = RangeFilter {
        min: Some(2.0),
        max: None,
    };
    let legacy_patch = serde_json::to_value(BookmarkPatch {
        query: Some(price_only.clone()),
        ..BookmarkPatch::default()
    })
    .unwrap();
    assert!(legacy_patch.get("appraisal").is_none());
    store
        .update_bookmark(&id, serde_json::from_value(legacy_patch).unwrap())
        .unwrap();
    appraisal.options.price_range = price_only.price_range;
    appraisal.price_range_texts = ["2".into(), String::new()];
    assert_eq!(store.folders[0].bookmarks[0].appraisal, Some(appraisal));
}

#[test]
fn appraisal_round_trips_in_both_version_one_stores() {
    let appraisal = sample_appraisal().unwrap();
    let mut saved = SavedTradeStore::default();
    let folder = saved.create_folder("Fixtures").unwrap();
    let legacy_id = saved.add_bookmark(&folder, bookmark("")).unwrap();
    let mut entry = bookmark("");
    entry.appraisal = Some(appraisal.clone());
    let id = saved.add_bookmark(&folder, entry).unwrap();
    let json = saved.export_json().unwrap();
    let value: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(value["schema_version"], 1);
    assert!(
        value["folders"][0]["bookmarks"][0]
            .get("appraisal")
            .is_none()
    );
    let mut saved = SavedTradeStore::import_json(&json).unwrap();
    assert_eq!(saved.folders[0].bookmarks[0].id, legacy_id);
    assert!(saved.folders[0].bookmarks[0].appraisal.is_none());
    assert_eq!(
        saved.folders[0].bookmarks[1].appraisal.as_ref(),
        Some(&appraisal)
    );
    saved
        .update_bookmark(
            &id,
            BookmarkPatch {
                note: Some("updated".into()),
                ..BookmarkPatch::default()
            },
        )
        .unwrap();
    assert_eq!(
        saved.folders[0].bookmarks[1].appraisal.as_ref(),
        Some(&appraisal)
    );
    let query = saved.folders[0].bookmarks[1].query.clone();
    saved
        .update_bookmark(
            &id,
            BookmarkPatch {
                query: Some(query),
                ..BookmarkPatch::default()
            },
        )
        .unwrap();
    assert!(saved.folders[0].bookmarks[1].appraisal.is_none());

    let mut store = SearchHistoryStore::default();
    store.record(history(POE1, "Legacy", 1)).unwrap();
    let mut entry = history(POE1, "New", 2);
    entry.appraisal = Some(appraisal);
    store.record(entry).unwrap();
    let directory = TempDir::new().unwrap();
    let path = directory.0.join("search-history.json");
    store.save_to_path(&path).unwrap();
    let value: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(value["schema_version"], 1);
    assert!(value["entries"][1].get("appraisal").is_none());
    assert_eq!(SearchHistoryStore::load_from_path(&path).unwrap(), store);
}

#[test]
fn history_deduplicates_unpinned_searches_and_keeps_pinned_records() {
    let mut store = SearchHistoryStore::with_max_entries(3);
    let first = store.record(history(POE1, "First", 1)).unwrap().unwrap();
    let old = store.record(history(POE1, "Other", 2)).unwrap().unwrap();
    let mut retry = history(POE1, "First", 3);
    retry.title = "First (updated)".to_owned();
    retry.total_matches = Some(55);
    assert_eq!(
        store.record(retry).unwrap().as_deref(),
        Some(first.as_str())
    );
    assert_eq!(store.list(None, false, "")[0].searched_at_unix_secs, 3);
    assert_eq!(store.list(None, false, "")[0].total_matches, Some(55));
    assert!(store.toggle_pin(&first).unwrap());
    let newest = store.record(history(POE1, "First", 4)).unwrap().unwrap();
    assert_ne!(newest, first);
    let poe2 = store.record(history(POE2, "First", 5)).unwrap().unwrap();
    assert_eq!(store.list(Some(POE2), false, "ｆｉｒｓｔ")[0].id, poe2);
    assert!(store.remove(&old).is_err());
    assert_eq!(store.list(None, true, "最安")[0].id, first);
    assert_eq!(store.remove(&newest).unwrap().id, newest);
    assert_eq!(store.clear_unpinned(), 1);
    assert!(!store.toggle_pin(&first).unwrap());
    assert_eq!(store.clear_unpinned(), 1);
}

#[test]
fn history_default_limit_trims_the_oldest_unpinned_entries() {
    let mut store = SearchHistoryStore::default();
    let pinned = store.record(history(POE1, "Keep", 0)).unwrap().unwrap();
    store.toggle_pin(&pinned).unwrap();
    for time in 1..=101 {
        assert!(
            store
                .record(history(POE1, &time.to_string(), time))
                .unwrap()
                .is_some()
        );
    }
    let listed = store.list(None, false, "");
    assert_eq!(listed.len(), 100);
    assert_eq!(listed[0].searched_at_unix_secs, 101);
    assert_eq!(listed[98].searched_at_unix_secs, 3);
    assert_eq!(listed[99].id, pinned);
}

#[test]
fn history_persists_and_failed_load_leaves_state_intact() {
    let directory = TempDir::new().unwrap();
    let path = directory.0.join("history.json");
    let mut service = CoreService::default();
    let id = service
        .record_search(history(POE2, "Keep", 15))
        .unwrap()
        .unwrap();
    service.save_search_history(&path).unwrap();
    service.toggle_history_pin(&id).unwrap();
    service.save_search_history(&path).unwrap();
    let mut restored = CoreService::default();
    restored.load_search_history(&path).unwrap();
    let filter = HistoryFilter {
        game: Some(POE2),
        pinned_only: true,
        query: "keep".to_owned(),
    };
    assert_eq!(
        restored.list_history(&filter),
        service.list_history(&filter)
    );
    fs::write(&path, r#"{"schema_version":2,"entries":[]}"#).unwrap();
    assert_eq!(
        restored.load_search_history(&path),
        Err(SearchHistoryError::UnsupportedVersion(2))
    );
    fs::write(&path, "{").unwrap();
    assert!(matches!(
        restored.load_search_history(&path),
        Err(SearchHistoryError::Json(_))
    ));
    assert_eq!(restored.clear_unpinned_history(), 0);
    assert_eq!(restored.remove_history_entry(&id).unwrap().id, id);
}

#[test]
fn history_edits_preserve_invalid_files_and_memory() {
    let directory = TempDir::new().unwrap();
    let path = directory.0.join("history.json");
    let mut service = CoreService::default();
    service.record_search(history(POE1, "Keep", 1)).unwrap();
    let filter = HistoryFilter::default();
    let previous = service.list_history(&filter)[0].clone();
    for bytes in ["{", r#"{"schema_version":2,"entries":[]}"#] {
        fs::write(&path, bytes).unwrap();
        let result =
            service.edit_search_history(&path, |core| core.record_search(history(POE2, "New", 2)));
        assert!(result.is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), bytes);
        assert_eq!(service.list_history(&filter), vec![&previous]);
    }
}

#[test]
fn history_edits_reload_the_latest_store_between_instances() {
    let directory = TempDir::new().unwrap();
    let path = directory.0.join("history.json");
    let mut first = CoreService::default();
    let mut second = CoreService::default();
    let id = first
        .edit_search_history(&path, |core| core.record_search(history(POE1, "First", 1)))
        .unwrap()
        .unwrap();
    second.load_search_history(&path).unwrap();
    first
        .edit_search_history(&path, |core| core.toggle_history_pin(&id))
        .unwrap();
    second
        .edit_search_history(&path, |core| core.record_search(history(POE2, "Second", 2)))
        .unwrap();
    first
        .edit_search_history(&path, |core| core.remove_history_entry(&id))
        .unwrap();
    let stored = SearchHistoryStore::load_from_path(&path).unwrap();
    assert_eq!(stored.list(None, false, "").len(), 1);
    assert_eq!(stored.list(None, false, "")[0].title, "Second");
    assert!(second.list_history(&HistoryFilter::default())[1].pinned);
}

#[derive(Debug)]
struct ExchangeDigests {
    game: GameVersion,
    hours: BTreeMap<u64, Vec<Value>>,
}

impl HttpTransport for ExchangeDigests {
    fn get(&self, url: &str) -> Result<HttpResponse, HttpError> {
        let path = if self.game == POE2 { "poe2/" } else { "" };
        let prefix = format!("https://web.poecdn.com/api/currency-exchange/{path}");
        let hour: u64 = url
            .strip_prefix(&prefix)
            .and_then(|hour| hour.parse().ok())
            .ok_or_else(|| HttpError::Transport(format!("unexpected digest URL: {url}")))?;
        let (status, body) = match self.hours.get(&hour) {
            Some(rows) => (
                200,
                json!({ "next_change_id": hour + HOUR, "markets": rows }).to_string(),
            ),
            None => (404, String::new()),
        };
        Ok(HttpResponse {
            status,
            headers: BTreeMap::new(),
            body,
        })
    }

    fn post_json(&self, url: &str, _: &Value) -> Result<HttpResponse, HttpError> {
        Err(HttpError::Transport(format!("unexpected POST to {url}")))
    }
}

fn market(currency: &str, quote: &str, price: u64, volume: u64) -> Value {
    json!({
        "league": STANDARD,
        "market_pair": [currency, quote],
        "volume_traded": { (currency): volume, (quote): price * volume },
        "lowest_ratio": { (currency): 1, (quote): price },
        "highest_ratio": { (currency): 1, (quote): price },
        "lowest_stock": { (currency): 100, (quote): 100 },
        "highest_stock": { (currency): 100, (quote): 100 }
    })
}

fn exchange_service(game: GameVersion, hours: BTreeMap<u64, Vec<Value>>) -> CoreService {
    CoreService::with_transport(
        Catalog::builtin_seed(),
        Arc::new(ExchangeDigests { game, hours }),
        None,
    )
}

fn standard(game: GameVersion) -> MarketScope {
    MarketScope {
        game,
        league: STANDARD.to_owned(),
    }
}

fn close(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
}

#[test]
fn price_trend_keeps_24_hours_sorted_and_excludes_invalid_samples() {
    let base = base_metadata(POE1);
    let rows = (0..=25)
        .filter(|hour| *hour != 8)
        .map(|hour| {
            let price = match hour {
                0 | 1 | 2 | 12 => 500,
                3 => 100,
                25 => 120,
                _ => 110,
            };
            (hour * HOUR, vec![market(REGAL, base, price, hour + 1)])
        })
        .collect();
    let mut service = exchange_service(POE1, rows);
    let request = SyncExchangeRequest {
        market: standard(POE1),
        now_unix_secs: 27 * HOUR,
        hours: 25,
    };
    let snapshot = service.sync_exchange(&request).unwrap();
    assert_eq!(snapshot.hours_requested, 24);
    assert_eq!(snapshot.hours_available, 22);
    assert!(snapshot.price_trend("missing").is_none());
    let trend = service
        .price_trend(&MarketCurrency {
            market: request.market,
            currency_id: "regal".to_owned(),
        })
        .unwrap();
    assert_eq!(trend.currency_id, REGAL);
    assert_eq!(trend.quote_currency, base);
    assert_eq!(trend.points.len(), 21);
    assert_eq!(trend.points[0].hour_unix_secs, 3 * HOUR);
    assert!(
        trend
            .points
            .windows(2)
            .all(|pair| pair[0].hour_unix_secs < pair[1].hour_unix_secs)
    );
    assert_eq!(trend.points.last().unwrap().hour_unix_secs, 25 * HOUR);
    assert_eq!(trend.points.last().unwrap().volume, 26);
    close(trend.min_price, 100.0);
    close(trend.max_price, 120.0);
    close(trend.latest_price, 120.0);
    close(trend.change_percent.unwrap(), 20.0);
}

#[test]
fn bridged_trend_joins_same_hour_legs_and_legacy_snapshot_has_empty_trends() {
    let base = base_metadata(POE2);
    let rows = BTreeMap::from([
        (HOUR, vec![market(REGAL, DIVINE_METADATA, 2, 7)]),
        (2 * HOUR, vec![market(DIVINE_METADATA, base, 100, 3)]),
        (
            3 * HOUR,
            vec![
                market(REGAL, DIVINE_METADATA, 2, 9),
                market(DIVINE_METADATA, base, 110, 3),
            ],
        ),
    ]);
    let mut service = exchange_service(POE2, rows);
    let snapshot = service
        .sync_exchange(&SyncExchangeRequest {
            market: standard(POE2),
            now_unix_secs: 4 * HOUR,
            hours: 3,
        })
        .unwrap();
    let trend = snapshot.price_trend(REGAL).unwrap();
    assert_eq!(trend.points.len(), 1);
    assert_eq!(trend.points[0].hour_unix_secs, 3 * HOUR);
    assert_eq!(trend.points[0].volume, 9);
    close(trend.latest_price, 220.0);
    assert_eq!(trend.change_percent, None);
    let mut legacy = serde_json::to_value(snapshot).unwrap();
    legacy
        .as_object_mut()
        .unwrap()
        .remove("hourly_prices")
        .unwrap();
    let decoded: ExchangeSnapshot = serde_json::from_value(legacy).unwrap();
    assert_eq!(decoded.quotes, snapshot.quotes);
    assert!(decoded.price_trend(REGAL).is_none());
}

#[test]
fn english_and_japanese_lookup_hits_build_official_item_currency_and_stat_queries() {
    let mut catalog = Catalog::builtin_seed();
    catalog.items.push(ItemEntry {
        id: "phase2a.gem".to_owned(),
        game: POE1,
        kind: ItemKind::Gem,
        category: "gem".to_owned(),
        name: LocalizedText::new("ファイアボール", "Fireball"),
        base_type: None,
        aliases: Vec::new(),
        discriminator: None,
        trade_type: None,
    });
    let service = CoreService::new(catalog);
    let mut request = LookupRequest {
        query: "Headhunter".to_owned(),
        game: Some(POE1),
        kind: Some(LookupKind::Item),
        limit: Some(1),
    };
    let english = service.lookup_cross_locale(&request).remove(0);
    assert_eq!(english.text.ja, "ヘッドハンター");
    let unique = service.query_from_lookup_hit(&english).unwrap();
    request.query = english.text.ja.clone();
    let japanese = service.lookup_cross_locale(&request).remove(0);
    assert_eq!(
        query_from_lookup_hit(&japanese, service.catalog()),
        Some(unique.clone())
    );
    let payload = unique.to_official_payload(service.catalog());
    assert_eq!(payload["query"]["name"], "Headhunter");
    assert_eq!(
        payload["query"]["filters"]["type_filters"]["filters"]["rarity"]["option"],
        "unique"
    );
    for (name, kind) in [
        ("Leather Belt", LookupKind::Item),
        ("Fireball", LookupKind::Item),
        ("Divine Orb", LookupKind::Item),
        ("Divine Orb", LookupKind::Currency),
    ] {
        request.query = name.to_owned();
        request.kind = Some(kind);
        request.limit = None;
        let hit = service
            .lookup_cross_locale(&request)
            .into_iter()
            .find(|hit| hit.text.en == name)
            .unwrap();
        let query = service.query_from_lookup_hit(&hit).unwrap();
        let payload = query.to_official_payload(service.catalog());
        assert_eq!(payload["query"]["type"], name);
        assert!(query.rarity.is_none());
    }
    request.query = "maximum life".to_owned();
    request.kind = Some(LookupKind::Stat);
    let mut hit = service.lookup_cross_locale(&request).remove(0);
    assert!(hit.text.ja.contains("最大ライフ"));
    let query = service.query_from_lookup_hit(&hit).unwrap();
    assert_eq!(
        query.to_official_payload(service.catalog())["query"]["stats"][0]["filters"],
        json!([{"id": hit.id}])
    );
    hit.id = "stale-id".to_owned();
    assert!(service.query_from_lookup_hit(&hit).is_none());
}

#[test]
fn bookmark_v1_patch_updates_clears_and_rejects_targets_atomically() {
    use faustx_core::{TargetPrice, TargetPricePatch};
    let mut store = SavedTradeStore::default();
    let folder = store.create_folder("Targets").unwrap();
    let id = store.add_bookmark(&folder, bookmark("ignored")).unwrap();
    let encoded = store.export_all_json().unwrap();
    let mut legacy: Value = serde_json::from_str(&encoded).unwrap();
    let raw = legacy["folders"][0]["bookmarks"][0]
        .as_object_mut()
        .unwrap();
    raw.remove("follow_active_league");
    raw.remove("alert_only_under_target");
    let mut store = SavedTradeStore::import_json(&legacy.to_string()).unwrap();
    assert_eq!(store.schema_version, 1);
    let saved = &store.folders[0].bookmarks[0];
    assert!(!saved.follow_active_league);
    assert!(!saved.alert_only_under_target);
    assert!(saved.target_price.is_none());

    let patch: BookmarkPatch = serde_json::from_str(
        r#"{
        "follow_active_league":true,"alert_only_under_target":true,
        "target_price":{"max_amount":2.0,"currency":"divine"}
    }"#,
    )
    .unwrap();
    store.update_bookmark(&id, patch).unwrap();
    let saved = &store.folders[0].bookmarks[0];
    assert!(!saved.follow_active_league);
    assert!(saved.alert_only_under_target);
    let previous = store.clone();
    for (max_amount, currency) in [(f64::INFINITY, "divine"), (0.0, "divine"), (2.0, " ")] {
        assert!(
            store
                .update_bookmark(
                    &id,
                    BookmarkPatch {
                        target_price: TargetPricePatch::Set(TargetPrice {
                            max_amount,
                            currency: currency.into()
                        }),
                        ..BookmarkPatch::default()
                    }
                )
                .is_err()
        );
        assert_eq!(store, previous);
    }
    let keep: BookmarkPatch = serde_json::from_str("{}").unwrap();
    assert_eq!(keep.target_price, TargetPricePatch::Unchanged);
    let clear = serde_json::from_str(r#"{"target_price":null}"#).unwrap();
    store.update_bookmark(&id, clear).unwrap();
    assert!(store.folders[0].bookmarks[0].target_price.is_none());
}
