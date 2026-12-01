use faustx_core::{GameVersion, SavedTradeFolder, SavedTradeStore};
use faustx_data::normalize;

use super::folders::{folder_bookmarks, folder_forced_open};
use crate::model::Model;

fn folder() -> SavedTradeFolder {
    serde_json::from_value(serde_json::json!({
        "id": "gear",
        "title": "Ｇｅａｒ",
        "bookmarks": [
            {
                "id": "ring",
                "title": "Ruby Ring",
                "game": "poe1",
                "league": "Mirage",
                "query": {"game": "poe1", "status": "available", "stats": []},
                "note": "カオス耐性",
                "tags": ["Upgrade"],
                "target_price_note": "Budget"
            },
            {
                "id": "boots",
                "title": "Boots",
                "game": "poe2",
                "league": "Mirage",
                "query": {"game": "poe2", "status": "available", "stats": []}
            }
        ]
    }))
    .unwrap()
}

#[test]
fn folder_filter_matches_the_saved_trade_store() {
    let model = Model::new(None, None);
    let store = SavedTradeStore {
        folders: vec![folder()],
        ..SavedTradeStore::default()
    };
    let folder = &store.folders[0];
    for (query, expected) in [
        ("  ", vec!["ring", "boots"]),
        (" gear ", vec!["ring", "boots"]),
        ("ＲＩＮＧ", vec!["ring"]),
        ("ｶｵｽ耐性", vec!["ring"]),
        ("upgrade", vec!["ring"]),
        ("budget", vec![]),
        ("Mirage", vec![]),
    ] {
        let query = query.trim();
        let visible = folder_bookmarks(&model, folder, &normalize(query), !query.is_empty());
        let actual: Vec<_> = visible
            .into_iter()
            .flatten()
            .map(|bookmark| bookmark.id.as_str())
            .collect();
        let store_matches: Vec<_> = store
            .filter_bookmarks(None, query)
            .into_iter()
            .map(|(_, bookmark)| bookmark.id.as_str())
            .collect();
        assert_eq!(actual, expected, "query: {query}");
        assert_eq!(actual, store_matches, "query: {query}");
    }
}

#[test]
fn folder_filter_matches_lookup_item_names_in_both_languages() {
    use faustx_core::CoreService;
    use faustx_data::{LookupKind, LookupRequest};

    let service = CoreService::default();
    let hit = service
        .lookup_cross_locale(&LookupRequest {
            query: "Two-Stone Ring".into(),
            game: Some(GameVersion::Poe1),
            kind: Some(LookupKind::Item),
            limit: Some(1),
        })
        .remove(0);
    assert_eq!(hit.text.en, "Two-Stone Ring");
    assert!(!hit.text.ja.is_empty());
    let trade_query = service.query_from_lookup_hit(&hit).unwrap();
    assert!(trade_query.item_identity.is_some());

    let mut model = Model::new(None, None);
    model.dictionary = Some(service.dictionary());
    let mut folder = folder();
    folder.bookmarks[0].query = trade_query;
    for (title, other_name) in [(&hit.text.ja, &hit.text.en), (&hit.text.en, &hit.text.ja)] {
        let query = normalize(other_name);
        assert!(!normalize(title).contains(&query));
        folder.bookmarks[0].title = title.clone();
        let visible = folder_bookmarks(&model, &folder, &query, true).unwrap();
        assert_eq!(visible, vec![&folder.bookmarks[0]]);
        assert_eq!(&visible[0].title, title);
        assert_eq!(
            model.saved_bookmark_title(visible[0]),
            format!("{} / {}", hit.text.ja, hit.text.en)
        );
    }
    folder.bookmarks[0].title = "My ring".into();
    assert_eq!(model.saved_bookmark_title(&folder.bookmarks[0]), "My ring");
}

#[test]
fn tree_shows_empty_folders_only_without_a_filter() {
    let model = Model::new(None, None);
    let mut folder = folder();
    assert!(folder_bookmarks(&model, &folder, "missing", true).is_none());
    folder.bookmarks.clear();
    assert_eq!(folder_bookmarks(&model, &folder, "", false), Some(vec![]));
    assert!(folder_bookmarks(&model, &folder, "gear", true).is_none());
}

#[test]
fn filters_and_editing_force_the_folder_open() {
    let folder = folder();
    assert!(folder_forced_open(&folder, true, None));
    assert!(folder_forced_open(&folder, false, Some("ring")));
    assert!(!folder_forced_open(&folder, false, Some("other")));
    assert!(!folder_forced_open(&folder, false, None));
}
