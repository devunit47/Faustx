use faustx_core::{GameVersion, Locale, parse_item_text};
use faustx_data::Catalog;

use super::{ITEM, ready_model};
use crate::{
    model::{ClipboardLoad, Model, display_item_name},
    settings::Settings,
    theme,
};

#[test]
fn reloading_a_deleted_theme_removes_it_and_restores_the_default_appearance() -> std::io::Result<()>
{
    let directory = crate::settings::tests::TestDirectory::new()?;
    let mut model = Model::new(None, Some(directory.0.clone()));
    let themes_dir = theme::themes_directory(&directory.0);
    std::fs::create_dir(&themes_dir)?;
    let path = themes_dir.join("custom-1.json");
    std::fs::write(
        &path,
        r#"{"id":"custom-1","name":"Custom 1","base":"tokyo-night","colors":{}}"#,
    )?;
    model.reload_themes();
    model.select_theme("custom-1");
    assert_eq!(model.selected_theme_id(), "custom-1");
    let custom = model.appearance().palette;

    std::fs::remove_file(path)?;
    model.reload_themes();
    assert!(model.themes.find("custom-1").is_none());
    assert_eq!(model.selected_theme_id(), theme::DEFAULT_ID);
    assert_ne!(model.appearance().palette, custom);
    assert_eq!(
        model.appearance().palette,
        model.themes.palette(theme::DEFAULT_ID)
    );
    Ok(())
}

#[test]
fn japanese_font_choice_respects_locale_theme_and_user_overrides() {
    let mut model = Model::new(None, None);
    model.load_available_fonts(|| {
        ["Noto Sans JP", "Yu Gothic UI", "Meiryo", "Segoe UI"]
            .map(str::to_owned)
            .into()
    });
    model.select_locale(Locale::Ja);
    assert_eq!(model.resolved_font_family(), "Noto Sans JP");
    model.select_locale(Locale::En);
    assert_eq!(model.resolved_font_family(), "Yu Gothic UI");
    model.select_locale(Locale::Ja);
    model.themes.choices[0].font_family = Some("Meiryo".into());
    assert_eq!(model.resolved_font_family(), "Meiryo");
    model.select_font_family(Some("Segoe UI".into()));
    assert_eq!(model.resolved_font_family(), "Segoe UI");
    model.select_font_family(None);
    assert_eq!(model.resolved_font_family(), "Meiryo");
}

#[test]
fn caches_installed_fonts_on_first_use_even_if_empty() {
    let mut model = Model::new(None, None);
    let calls = std::cell::Cell::new(0);
    assert!(model.available_fonts.is_none());
    assert_eq!(model.resolved_font_family(), theme::DEFAULT_FONT_FAMILY);
    assert_eq!(calls.get(), 0);

    model.load_available_fonts(|| {
        calls.set(calls.get() + 1);
        vec!["Segoe UI".into(), "Meiryo UI".into(), "Segoe UI".into()]
    });
    model.load_available_fonts(|| {
        calls.set(calls.get() + 1);
        Vec::new()
    });
    assert_eq!(model.available_fonts(), ["Meiryo UI", "Segoe UI"]);
    assert_eq!(calls.get(), 1);

    let mut empty = Model::new(None, None);
    empty.load_available_fonts(Vec::new);
    empty.load_available_fonts(|| vec!["Meiryo UI".into()]);
    assert_eq!(empty.available_fonts, Some(Vec::new()));
}

#[test]
fn typography_resolves_settings_theme_and_installed_fallbacks() {
    let mut model = Model::new(None, None);
    assert_eq!(model.resolved_font_family(), theme::DEFAULT_FONT_FAMILY);
    assert_eq!(model.resolved_font_size(), theme::DEFAULT_FONT_SIZE);

    let choice = &mut model.themes.choices[0];
    choice.font_family = Some("meiryo ui".into());
    choice.font_size = Some(18);
    model.available_fonts = Some(
        [
            "Meiryo UI",
            "MEIRYO UI",
            "Segoe UI",
            theme::DEFAULT_FONT_FAMILY,
        ]
        .map(str::to_owned)
        .to_vec(),
    );
    assert_eq!(model.configured_font_family(), Some("meiryo ui"));
    assert_eq!(model.resolved_font_family(), "Meiryo UI");
    assert_eq!(model.resolved_font_size(), 18);

    model.select_font_family(Some(" MEIRYO UI ".into()));
    model.select_font_size(Some(u8::MAX));
    assert_eq!(model.resolved_font_family(), "MEIRYO UI");
    assert_eq!(model.resolved_font_size(), theme::MAX_FONT_SIZE);
    model.select_font_family(Some("Missing".into()));
    assert_eq!(model.unavailable_font_family(), Some("Missing"));
    assert_eq!(model.resolved_font_family(), theme::DEFAULT_FONT_FAMILY);
    model
        .available_fonts
        .as_mut()
        .unwrap()
        .retain(|name| name != theme::DEFAULT_FONT_FAMILY);
    assert_eq!(model.resolved_font_family(), ".SystemUIFont");

    model.select_font_family(None);
    model.select_font_size(None);
    assert_eq!(model.unavailable_font_family(), None);
    assert_eq!(model.resolved_font_size(), 18);
    model
        .available_fonts
        .as_mut()
        .unwrap()
        .retain(|name| name == "Segoe UI");
    assert_eq!(model.unavailable_font_family(), Some("meiryo ui"));
    model.available_fonts.as_mut().unwrap().clear();
    assert_eq!(model.unavailable_font_family(), None);
    assert_eq!(model.resolved_font_family(), "meiryo ui");
}

#[test]
fn browser_launch_dispatches_off_the_gpui_thread() {
    let app = gpui_kit::application();
    let calling_thread = std::thread::current().id();
    let task = Model::launch_browser(
        &app.background_executor(),
        "https://www.pathofexile.com/trade".into(),
        move |url| {
            assert_ne!(std::thread::current().id(), calling_thread);
            assert_eq!(url, "https://www.pathofexile.com/trade");
            Ok(())
        },
    );
    futures::executor::block_on(task).unwrap();
}

#[test]
fn display_item_name_uses_unique_names_and_equipment_base_types() {
    let catalog = Catalog::builtin_seed();
    for (text, ja, en) in [
        (
            "Rarity: Unique\nHeadhunter\nLeather Belt",
            "ヘッドハンター",
            "Headhunter",
        ),
        (
            "Rarity: Rare\nStorm Coil\nLeather Belt",
            "革のベルト",
            "Leather Belt",
        ),
        (
            "Rarity: Magic\nShining Leather Belt of the Whale",
            "革のベルト",
            "Leather Belt",
        ),
        ("Rarity: Normal\nLeather Belt", "革のベルト", "Leather Belt"),
        ("Rarity: Currency\nChaos Orb", "カオスオーブ", "Chaos Orb"),
    ] {
        let item = parse_item_text(text, &catalog, Some(GameVersion::Poe1)).unwrap();
        assert_eq!(display_item_name(&item, Locale::Ja), format!("{ja} / {en}"));
        assert_eq!(display_item_name(&item, Locale::En), format!("{en} / {ja}"));
    }
    let item = parse_item_text(
        "Rarity: Rare\nStorm Coil\nUncatalogued Ring",
        &catalog,
        Some(GameVersion::Poe1),
    )
    .unwrap();
    assert_eq!(display_item_name(&item, Locale::En), "Uncatalogued Ring");
    let item = parse_item_text(
        "Rarity: Magic\nShining Uncatalogued Ring of the Whale",
        &catalog,
        Some(GameVersion::Poe1),
    )
    .unwrap();
    assert_eq!(display_item_name(&item, Locale::En), "Unknown base type");
}

#[test]
fn listing_display_preferences_survive_new_items_and_restarts() -> std::io::Result<()> {
    let directory = crate::settings::tests::TestDirectory::new()?;
    let (mut model, _) = ready_model();
    model.data_dir = Some(directory.0.clone());

    model.set_grouped_listings(false);
    let (saved, warning) = Settings::load(Some(&directory.0));
    assert!(warning.is_none());
    assert!(!saved.grouped_listings);
    assert!(saved.unique_seller_listings);

    model.set_unique_seller_listings(false);
    assert_eq!(
        model.parse_clipboard(ITEM.into(), None, false),
        ClipboardLoad::New
    );
    assert!(!model.settings.grouped_listings);
    assert!(!model.settings.unique_seller_listings);
    let restarted = Model::new(None, Some(directory.0.clone()));
    assert!(!restarted.settings.grouped_listings);
    assert!(!restarted.settings.unique_seller_listings);
    let json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(directory.0.join("settings.json"))?)?;
    assert_eq!(json["schema_version"], 1);
    Ok(())
}

#[test]
fn settings_recovery_preserves_original_and_saves_current_settings() -> std::io::Result<()> {
    let directory = crate::settings::tests::TestDirectory::new()?;
    let original = b"{ broken JSON";
    std::fs::write(directory.0.join("settings.json"), original)?;
    let mut model = Model::new(None, Some(directory.0.clone()));
    model.resume_settings_saving();
    assert!(model.settings_warning.is_none());
    assert_eq!(
        Settings::load(Some(&directory.0)),
        (Settings::default(), None)
    );
    let backup = std::fs::read_dir(&directory.0)?
        .filter_map(Result::ok)
        .find(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("settings.json.broken-")
        })
        .unwrap();
    assert_eq!(std::fs::read(backup.path())?, original);
    model.set_grouped_listings(!model.settings.grouped_listings);
    assert_eq!(Settings::load(Some(&directory.0)), (model.settings, None));
    Ok(())
}
