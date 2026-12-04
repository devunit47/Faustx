use faustx_win32::AlertSound;
use gpui_kit::{px, size};

use super::types::{UPDATE_INTERVAL_SECS, UPDATE_REPOSITORY, valid_update_repository};

#[test]
fn first_run_requires_a_missing_settings_file_and_never_overwrites_existing_input() -> io::Result<()>
{
    let directory = TestDirectory::new()?;
    assert!(!Settings::load_with_first_run(None).1);
    let ((mut settings, warning), first_run) = Settings::load_with_first_run(Some(&directory.0));
    assert!(first_run);
    assert_eq!(warning, None);
    assert_eq!(settings.startup_behavior, StartupBehavior::Tray);
    settings.startup_behavior = StartupBehavior::ShowMain;
    settings.save_first_run(&directory.0)?;
    assert_eq!(
        Settings::load_with_first_run(Some(&directory.0)),
        ((settings.clone(), None), false)
    );

    let file = directory.0.join(FILE);
    fs::write(&file, br#"{"schema_version":1}"#)?;
    let ((legacy, warning), first_run) = Settings::load_with_first_run(Some(&directory.0));
    assert!(!first_run);
    assert_eq!(warning, None);
    assert_eq!(legacy.startup_behavior, StartupBehavior::Tray);
    fs::write(&file, b"corrupt")?;
    let ((_, warning), first_run) = Settings::load_with_first_run(Some(&directory.0));
    assert!(!first_run);
    assert!(warning.is_some());
    assert_eq!(
        settings
            .save_first_run(&directory.0)
            .err()
            .map(|error| error.kind()),
        Some(io::ErrorKind::AlreadyExists)
    );
    assert_eq!(fs::read(file)?, b"corrupt");
    Ok(())
}
#[test]
fn tray_guidance_defaults_to_unseen_and_round_trips() -> serde_json::Result<()> {
    let mut settings: Settings = serde_json::from_str(r#"{"schema_version":1}"#)?;
    assert!(!settings.tray_guidance_shown);
    settings.tray_guidance_shown = true;
    let reloaded: Settings = serde_json::from_str(&serde_json::to_string(&settings)?)?;
    assert!(reloaded.tray_guidance_shown);
    assert_eq!(reloaded.schema_version, 1);
    Ok(())
}

#[test]
fn notification_audio_preserves_schema_one_and_normalizes_paths_and_volume() -> io::Result<()> {
    let directory = TestDirectory::new()?;
    let file = directory.0.join(FILE);
    fs::write(&file, r#"{"schema_version":1,"live_alert_sound":false}"#)?;
    let (legacy, warning) = Settings::load(Some(&directory.0));
    assert_eq!(warning, None);
    assert!(!legacy.live_alert_sound);
    assert_eq!(legacy.alert_sound_volume, 100);
    assert!(legacy.alert_sounds.is_empty());
    legacy.save(&directory.0)?;
    let saved: serde_json::Value = serde_json::from_slice(&fs::read(&file)?)?;
    assert_eq!(saved["schema_version"], 1);
    assert!(saved.get("alert_sound_volume").is_none());
    assert!(saved.get("alert_sounds").is_none());

    fs::write(
        &file,
        r#"{"schema_version":1,"alert_sound_volume":255,"alert_sounds":{"live_listing":" \"  新着.wav  \" ","live_target_hit":" '' ","whisper":" 'whisper.mp3' "}}"#,
    )?;
    let (mut settings, warning) = Settings::load(Some(&directory.0));
    assert_eq!(warning, None);
    assert_eq!(settings.alert_sound_volume, 100);
    assert_eq!(
        settings.alert_sounds.get(AlertSound::LiveListing),
        Some("新着.wav")
    );
    assert_eq!(settings.alert_sounds.get(AlertSound::LiveTargetHit), None);
    assert_eq!(
        settings.alert_sounds.get(AlertSound::Whisper),
        Some("whisper.mp3")
    );

    settings.alert_sound_volume = 0;
    settings
        .alert_sounds
        .set(AlertSound::LiveTargetHit, Some("target.flac"));
    settings.save(&directory.0)?;
    assert_eq!(Settings::load(Some(&directory.0)), (settings, None));
    let saved: serde_json::Value = serde_json::from_slice(&fs::read(&file)?)?;
    assert_eq!(saved["schema_version"], 1);
    assert_eq!(saved["alert_sound_volume"], 0);
    Ok(())
}

#[test]
fn startup_league_cache_expires_at_twenty_four_hours() {
    let mut settings = Settings::default();
    let game = GameVersion::Poe1;
    let key = game_key(game);
    let synced_at = 1_000;
    settings.leagues_synced_at.insert(key.into(), synced_at);
    assert!(settings.leagues_need_startup_sync(game, synced_at));
    settings.league_lists.insert(key.into(), Vec::new());
    assert!(settings.leagues_need_startup_sync(game, synced_at));
    settings
        .league_lists
        .insert(key.into(), vec!["Standard".into()]);
    assert!(!settings.leagues_need_startup_sync(game, synced_at + SECONDS_PER_DAY - 1));
    assert!(settings.leagues_need_startup_sync(game, synced_at + SECONDS_PER_DAY));
    settings.leagues_synced_at.clear();
    assert!(settings.leagues_need_startup_sync(game, synced_at));
}

#[test]
fn sync_timestamps_are_optional_in_schema_one() -> serde_json::Result<()> {
    let mut settings: Settings = serde_json::from_str(r#"{"schema_version":1}"#)?;
    assert!(settings.catalog_synced_at.is_empty());
    assert!(settings.leagues_synced_at.is_empty());
    let json = serde_json::to_value(&settings)?;
    assert!(json.get("catalog_synced_at").is_none());
    assert!(json.get("leagues_synced_at").is_none());

    settings.catalog_synced_at = [("poe1".into(), 10), ("other".into(), 11)].into();
    settings.leagues_synced_at = [("poe2".into(), 20), ("other".into(), 21)].into();
    settings.normalize();
    let json = serde_json::to_value(&settings)?;
    assert_eq!(json["schema_version"], 1);
    assert_eq!(json["catalog_synced_at"], serde_json::json!({"poe1": 10}));
    assert_eq!(json["leagues_synced_at"], serde_json::json!({"poe2": 20}));
    assert_eq!(serde_json::from_value::<Settings>(json)?, settings);
    Ok(())
}
use std::{
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

use super::*;

#[test]
fn legacy_client_log_paths_keep_schema_v1_and_are_only_reused_for_the_right_game()
-> serde_json::Result<()> {
    let mut settings: Settings = serde_json::from_value(serde_json::json!({
        "schema_version": 1,
        "client_log_path": r"C:\Games\PATH OF EXILE 2\logs\Client.txt",
    }))?;
    let old = settings.client_log_path.clone();
    assert_eq!(settings.client_log_path(GameVersion::Poe1), None);
    assert_eq!(settings.client_log_path(GameVersion::Poe2), old.as_deref());
    assert!(
        serde_json::to_value(&settings)?
            .get("client_log_paths")
            .is_none()
    );

    let custom = "custom/Client.txt";
    settings.set_client_log_path(GameVersion::Poe1, custom);
    let json = serde_json::to_value(&settings)?;
    assert_eq!(json["schema_version"], 1);
    assert_eq!(json["client_log_path"], custom);
    assert_eq!(
        json["client_log_paths"],
        serde_json::json!({"poe1": custom, "poe2": old})
    );
    let mut restored: Settings = serde_json::from_value(json)?;
    assert_eq!(restored.client_log_path(GameVersion::Poe1), Some(custom));
    assert_eq!(restored.client_log_path(GameVersion::Poe2), old.as_deref());
    restored.set_client_log_path(GameVersion::Poe1, "");
    assert_eq!(restored.client_log_path(GameVersion::Poe1), None);
    assert_eq!(restored.client_log_path(GameVersion::Poe2), old.as_deref());

    let legacy_custom: Settings = serde_json::from_value(serde_json::json!({
        "schema_version": 1,
        "client_log_path": custom,
    }))?;
    for game in [GameVersion::Poe1, GameVersion::Poe2] {
        assert_eq!(legacy_custom.client_log_path(game), Some(custom));
    }
    Ok(())
}
use proptest::prelude::*;

proptest! {
    // 8b8cb70, 7389f56: unrelated old settings never enable direct chat or assign a shortcut.
    #[test]
    fn prop_legacy_settings_do_not_enable_chat(theme in "[a-z-]{0,30}", grouped in any::<bool>()) {
        let settings: Settings = serde_json::from_value(serde_json::json!({
            "schema_version":1, "theme_id":theme, "grouped_listings":grouped,
        })).unwrap();
        prop_assert_eq!(settings.chat_mode, ChatMode::CopyOnly);
        prop_assert!(settings.chat_shortcuts.iter().all(|entry| entry.hotkey.is_none()));
        prop_assert!(settings.chat_shortcuts.iter().all(|entry| entry.command != "/hideout"));
    }

    // ca08c75: explicit recovery preserves every original byte before saving current settings.
    #[test]
    fn prop_settings_recovery_preserves_corrupt_input(bytes in prop::collection::vec(any::<u8>(), 0..256), volume in any::<u8>()) {
        let directory = TestDirectory::new().unwrap();
        let path = directory.0.join(FILE);
        let mut original = b"{invalid-json:".to_vec();
        original.extend(bytes);
        fs::write(&path, &original).unwrap();
        let (mut settings, warning) = Settings::load(Some(&directory.0));
        prop_assert!(warning.is_some());
        prop_assert_eq!(fs::read(&path).unwrap(), original.clone());
        settings.alert_sound_volume = volume;
        settings.resume_saving(&directory.0).unwrap();
        let backups: Vec<_> = fs::read_dir(&directory.0).unwrap().map(|entry| entry.unwrap().path())
            .filter(|path| path.file_name().unwrap().to_string_lossy().starts_with(&format!("{FILE}.broken-"))).collect();
        prop_assert_eq!(backups.len(), 1);
        prop_assert_eq!(fs::read(&backups[0]).unwrap(), original);
        let (restored, warning) = Settings::load(Some(&directory.0));
        prop_assert!(warning.is_none());
        prop_assert_eq!(restored.alert_sound_volume, volume.min(100));
    }
}

#[test]
fn settings_default_to_copy_only_and_respect_explicit_chat_mode() -> serde_json::Result<()> {
    let settings: Settings = serde_json::from_str(r#"{"schema_version":1}"#)?;
    assert_eq!(settings.chat_mode, ChatMode::CopyOnly);
    assert_eq!(
        settings
            .chat_shortcuts
            .iter()
            .map(|entry| (entry.command.as_str(), entry.hotkey.as_deref()))
            .collect::<Vec<_>>(),
        vec![("/exit", None), ("@{last_whisper} thanks", None)]
    );
    let settings: Settings = serde_json::from_str(
        r#"{"schema_version":1,"chat_mode":"copy_only","chat_shortcuts":[]}"#,
    )?;
    assert_eq!(settings.chat_mode, ChatMode::CopyOnly);
    assert_eq!(settings.chat_shortcuts, []);
    let settings: Settings = serde_json::from_str(r#"{"schema_version":1,"chat_mode":"direct"}"#)?;
    assert_eq!(settings.chat_mode, ChatMode::Direct);
    Ok(())
}

#[test]
fn watched_currency_rates_round_trip_with_schema_one() -> io::Result<()> {
    let directory = TestDirectory::new()?;
    let path = directory.0.join(FILE);
    fs::write(&path, r#"{"schema_version":1,"game":"poe2"}"#)?;
    let (mut settings, warning) = Settings::load(Some(&directory.0));
    assert_eq!(warning, None);
    assert_eq!(settings.game, GameVersion::Poe2);
    assert!(settings.watched_currency_rates.is_empty());
    settings.save(&directory.0)?;
    let json: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
    assert!(json.get("watched_currency_rates").is_none());

    settings.watched_currency_rates = BTreeMap::from([
        (
            "poe1".into(),
            vec![WatchedCurrencyRate {
                from_id: "divine".into(),
                to: MajorCurrency::Base,
            }],
        ),
        (
            "poe2".into(),
            vec![WatchedCurrencyRate {
                from_id: "exalted".into(),
                to: MajorCurrency::Divine,
            }],
        ),
    ]);
    settings.save(&directory.0)?;
    let json: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
    assert_eq!(json["schema_version"], 1);
    assert_eq!(
        json["watched_currency_rates"],
        serde_json::json!({
            "poe1": [{"from_id":"divine", "to":"base"}],
            "poe2": [{"from_id":"exalted", "to":"divine"}],
        })
    );
    assert_eq!(Settings::load(Some(&directory.0)), (settings, None));
    Ok(())
}

#[test]
fn typography_is_optional_and_normalized_on_load_and_save() -> io::Result<()> {
    let directory = TestDirectory::new()?;
    let path = directory.0.join(FILE);
    fs::write(&path, r#"{"schema_version":1,"theme_id":"tokyo-night"}"#)?;
    let (legacy, warning) = Settings::load(Some(&directory.0));
    assert_eq!(warning, None);
    assert_eq!(legacy.font_family, None);
    assert_eq!(legacy.font_size, None);
    legacy.save(&directory.0)?;
    let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
    assert_eq!(saved["schema_version"], 1);
    assert!(saved.get("font_family").is_none());
    assert!(saved.get("font_size").is_none());

    fs::write(
        &path,
        r#"{"schema_version":1,"font_family":" Meiryo UI ","font_size":99}"#,
    )?;
    let (loaded, warning) = Settings::load(Some(&directory.0));
    assert_eq!(warning, None);
    assert_eq!(loaded.font_family.as_deref(), Some("Meiryo UI"));
    assert_eq!(loaded.font_size, Some(MAX_FONT_SIZE));

    let edited = Settings {
        font_family: Some("  ".into()),
        font_size: Some(1),
        ..loaded
    };
    edited.save(&directory.0)?;
    let saved: Settings = serde_json::from_slice(&fs::read(&path)?)?;
    assert_eq!(saved.font_family, None);
    assert_eq!(saved.font_size, Some(MIN_FONT_SIZE));
    Ok(())
}

#[test]
fn price_pin_defaults_to_settings_and_hotkeys_override_it() {
    for auto_hide_on_blur in [false, true] {
        let settings = Settings {
            auto_hide_on_blur,
            ..Settings::default()
        };
        assert_eq!(settings.initial_price_pin(None), !auto_hide_on_blur);
        assert!(settings.initial_price_pin(Some(true)));
        assert!(!settings.initial_price_pin(Some(false)));
    }
}

#[test]
fn schema_one_ignores_the_retired_clipboard_watch_setting() -> serde_json::Result<()> {
    let settings: Settings = serde_json::from_str(
        r#"{"schema_version":1,"offer_copied_trade_urls":true,"toast_notifications":false}"#,
    )?;
    assert!(!settings.toast_notifications);
    let json = serde_json::to_value(&settings)?;
    assert_eq!(json["schema_version"], 1);
    assert!(json.get("offer_copied_trade_urls").is_none());
    Ok(())
}

#[test]
fn window_size_presets_round_trip_without_changing_the_schema() -> serde_json::Result<()> {
    let legacy: Settings = serde_json::from_str(
        r#"{"schema_version":1,"window_bounds":{"x":50,"y":60,"width":800,"height":600}}"#,
    )?;
    assert!(legacy.window_size.is_none());
    assert!(legacy.price_window_bounds.is_none());
    assert_eq!(
        legacy.window_size.unwrap_or_default().size(),
        size(px(760.), px(680.))
    );
    for (preset, width, height) in [
        (WindowSizePreset::Compact, 680, 620),
        (WindowSizePreset::Standard, 760, 680),
        (WindowSizePreset::Wide, 920, 800),
    ] {
        let settings = Settings {
            window_size: Some(preset),
            price_window_bounds: Some(SavedWindowBounds {
                x: 10.,
                y: 20.,
                width: 500.,
                height: 740.,
            }),
            ..legacy.clone()
        };
        let json = serde_json::to_value(&settings)?;
        assert_eq!(json["schema_version"], 1);
        let restored: Settings = serde_json::from_value(json)?;
        assert_eq!(restored, settings);
        assert_eq!(restored.window_bounds, legacy.window_bounds);
        assert_eq!(preset.dimensions(), (width, height));
        assert_eq!(
            preset.size(),
            size(px(f32::from(width)), px(f32::from(height)))
        );
    }
    Ok(())
}

#[test]
fn price_window_presets_preserve_schema_one_and_legacy_bounds() -> serde_json::Result<()> {
    let legacy: Settings = serde_json::from_str(
        r#"{"schema_version":1,"price_window_bounds":{"x":10,"y":20,"width":500,"height":740}}"#,
    )?;
    assert!(legacy.price_window_size.is_none());
    assert!(legacy.price_window_bounds.is_some());
    assert_eq!(legacy.price_window_height, PriceWindowHeight::Standard);
    assert_eq!(legacy.listing_card_size, ListingCardSize::Medium);
    assert_eq!(
        legacy
            .price_window_size
            .unwrap_or_default()
            .size(legacy.price_window_height),
        size(px(580.), px(900.))
    );
    let old_wide: Settings =
        serde_json::from_str(r#"{"schema_version":1,"price_window_size":"wide"}"#)?;
    assert_eq!(
        old_wide
            .price_window_size
            .unwrap_or_default()
            .dimensions(old_wide.price_window_height),
        (660, 960)
    );
    for (preset, width, base_height) in [
        (PriceWindowSizePreset::Compact, 520, 780),
        (PriceWindowSizePreset::Standard, 580, 900),
        (PriceWindowSizePreset::Wide, 660, 960),
    ] {
        for (height, extra, card_size) in [
            (PriceWindowHeight::Standard, 0, ListingCardSize::Small),
            (PriceWindowHeight::Tall, 120, ListingCardSize::Medium),
            (PriceWindowHeight::Taller, 240, ListingCardSize::Large),
        ] {
            let settings = Settings {
                price_window_size: Some(preset),
                price_window_height: height,
                listing_card_size: card_size,
                ..legacy.clone()
            };
            let json = serde_json::to_value(&settings)?;
            assert_eq!(json["schema_version"], 1);
            let restored: Settings = serde_json::from_value(json)?;
            assert_eq!(restored, settings);
            assert_eq!(restored.price_window_bounds, legacy.price_window_bounds);
            assert_eq!(preset.dimensions(height), (width, base_height + extra));
        }
    }
    Ok(())
}

pub struct TestDirectory(pub PathBuf);

impl TestDirectory {
    pub fn new() -> io::Result<Self> {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos();
        let path = std::env::temp_dir().join(format!("faustx-test-{}-{nonce}", std::process::id()));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        drop(fs::remove_dir_all(&self.0));
    }
}

#[test]
fn round_trips_and_atomically_replaces_settings() -> io::Result<()> {
    let directory = TestDirectory::new()?;
    let mut settings = Settings {
        theme_id: "tokyo-night".into(),
        game: GameVersion::Poe2,
        locale: Locale::En,
        leagues: [
            ("poe1".into(), "Standard".into()),
            ("poe2".into(), "Dawn".into()),
        ]
        .into(),
        league_lists: [
            ("poe1".into(), vec!["Standard".into()]),
            ("poe2".into(), vec!["Dawn".into(), "Standard".into()]),
        ]
        .into(),
        client_log_path: Some("logs/Client.txt".into()),
        hotkey: Some("Ctrl+Alt+D".into()),
        unpinned_hotkey: Some("Alt+D".into()),
        main_window_hotkey: Some("Ctrl+Alt+F8".into()),
        hide_seller_names: true,
        poe_only_hotkey: false,
        copy_mode: CopyMode::ManualOnly,
        auto_search_on_hotkey: false,
        auto_select_key_mods: false,
        auto_search_rare_on_hotkey: false,
        auto_hide_on_blur: false,
        minimize_behavior: MinimizeBehavior::Tray,
        close_behavior: CloseBehavior::Quit,
        position_mode: OverlayPositionMode::NearCursor,
        toast_notifications: false,
        live_alert_sound: false,
        whisper_alert_sound: false,
        toast_corner: ToastCorner::TopLeft,
        window_bounds: Some(SavedWindowBounds {
            x: -120.,
            y: 45.,
            width: 760.,
            height: 560.,
        }),
        ..Settings::default()
    };
    settings.save(&directory.0)?;
    assert_eq!(Settings::load(Some(&directory.0)), (settings.clone(), None));
    settings.hide_seller_names = false;
    settings.client_log_path = None;
    settings.hotkey = None;
    settings.main_window_hotkey = None;
    settings.save(&directory.0)?;
    assert_eq!(Settings::load(Some(&directory.0)), (settings, None));
    assert_eq!(fs::read_dir(&directory.0)?.count(), 1);
    Ok(())
}

#[test]
fn reads_legacy_settings_and_normalizes_league_lists_on_load_and_save() -> io::Result<()> {
    let directory = TestDirectory::new()?;
    let path = directory.0.join(FILE);
    fs::write(
        &path,
        r#"{"schema_version":1,"leagues":{"poe2":"Dawn"},"hotkey":"Ctrl+Alt+D","remember_trade_filters":false,"saved_listed_within":"two_weeks"}"#,
    )?;
    let (mut settings, warning) = Settings::load(Some(&directory.0));
    assert!(warning.is_none());
    assert_eq!(settings.league(GameVersion::Poe2), "Dawn");
    assert!(settings.league_lists.is_empty());
    assert_eq!(settings.hotkey.as_deref(), Some("Ctrl+Alt+D"));
    assert!(settings.unpinned_hotkey.is_none());
    assert!(settings.main_window_hotkey.is_none());
    assert!(settings.poe_only_hotkey);
    assert!(settings.auto_search_on_hotkey);
    assert!(settings.auto_select_key_mods);
    assert!(settings.auto_search_rare_on_hotkey);
    assert!(settings.auto_hide_on_blur);
    assert!(settings.grouped_listings);
    assert!(settings.unique_seller_listings);
    assert!(!settings.hide_seller_names);
    assert_eq!(settings.minimize_behavior, MinimizeBehavior::Taskbar);
    assert_eq!(settings.close_behavior, CloseBehavior::Tray);
    assert_eq!(settings.copy_mode, CopyMode::AdvancedWithFallback);
    assert_eq!(settings.position_mode, OverlayPositionMode::Remembered);
    assert!(settings.toast_notifications);
    assert!(settings.live_alert_sound);
    assert!(settings.whisper_alert_sound);
    assert_eq!(settings.toast_corner, ToastCorner::BottomRight);
    assert_eq!(settings.saved_trade_status, TradeStatus::Available);
    assert_eq!(settings.saved_price_currency, None);
    assert_eq!(settings.saved_corrupted, CorruptedFilter::Any);
    assert_eq!(settings.saved_mod_margin, 10);

    let dirty = [" Dawn ", "SSF Dawn", "Dawn", "Standard"].map(str::to_owned);
    settings.league_lists.insert("poe2".into(), dirty.to_vec());
    settings.save(&directory.0)?;
    let saved_json: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
    assert!(saved_json.get("remember_trade_filters").is_none());
    assert!(saved_json.get("saved_listed_within").is_none());
    let saved: Settings = serde_json::from_value(saved_json)?;
    assert_eq!(saved.league_lists["poe2"], ["Dawn", "Standard"]);

    fs::write(&path, serde_json::to_vec(&settings)?)?;
    assert_eq!(Settings::load(Some(&directory.0)), (saved, None));
    Ok(())
}

#[test]
fn update_repository_uses_valid_build_default_and_honors_explicit_settings()
-> serde_json::Result<()> {
    assert_eq!(valid_update_repository(None), None);
    assert_eq!(
        valid_update_repository(Some("  owner/repo  ")),
        Some("owner/repo")
    );
    assert_eq!(
        valid_update_repository(Some("https://github.com/owner/repo")),
        None
    );

    let missing: Settings = serde_json::from_str("{}")?;
    let omitted: Settings = serde_json::from_str(r#"{"updates":{}}"#)?;
    let expected = valid_update_repository(UPDATE_REPOSITORY);
    assert_eq!(missing.updates.release_repository(), expected);
    assert_eq!(omitted.updates.release_repository(), expected);

    for (json, expected) in [
        (r#"{"repository":"other/project"}"#, Some("other/project")),
        (r#"{"repository":"invalid"}"#, None),
        (r#"{"repository":null}"#, None),
    ] {
        let settings: UpdateSettings = serde_json::from_str(json)?;
        assert_eq!(settings.release_repository(), expected);
    }
    Ok(())
}

#[test]
fn release_checks_use_the_current_repository_and_a_24_hour_interval() -> io::Result<()> {
    let directory = TestDirectory::new()?;
    let mut settings = Settings::default();
    assert!(settings.updates.check_on_startup);
    assert_eq!(
        settings.updates.startup_check_due(100),
        UPDATE_REPOSITORY.is_some()
    );
    settings.updates.repository = Some("owner/repo".into());
    assert!(settings.updates.startup_check_due(100));
    settings.updates.previous = Some(CheckedRelease {
        repository: "Owner/Repo".into(),
        checked_at: 100,
        cache: faustx_core::releases::ReleaseCache::default(),
    });
    settings.save(&directory.0)?;
    let (mut settings, warning) = Settings::load(Some(&directory.0));
    assert!(warning.is_none());
    assert!(
        !settings
            .updates
            .startup_check_due(100 + UPDATE_INTERVAL_SECS - 1)
    );
    assert!(
        settings
            .updates
            .startup_check_due(100 + UPDATE_INTERVAL_SECS)
    );
    settings.updates.repository = Some("owner/other-repo".into());
    assert!(settings.updates.startup_check_due(100));
    settings.updates.check_on_startup = false;
    assert!(!settings.updates.startup_check_due(100));
    Ok(())
}

#[test]
fn falls_back_on_corruption_and_skips_io_when_disabled() -> io::Result<()> {
    let directory = TestDirectory::new()?;
    let path = directory.0.join(FILE);
    for json in ["{", r#"{"schema_version":2,"theme_id":"tokyo-night"}"#] {
        fs::write(&path, json)?;
        let (settings, warning) = Settings::load(Some(&directory.0));
        assert_eq!(settings, Settings::default());
        assert!(warning.is_some());
    }
    assert_eq!(Settings::load(None), (Settings::default(), None));
    Ok(())
}
