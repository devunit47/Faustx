use faustx_win32::{AlertSound, AlertSoundError};

use super::*;
use crate::model::Model;

#[test]
fn alert_sound_choices_round_trip_and_preview_reports_file_errors() -> std::io::Result<()> {
    use crate::settings::tests::TestDirectory;

    let directory = TestDirectory::new()?;
    let mut model = Model::new(None, Some(directory.0.clone()));
    model.set_alert_sound_volume(200);
    assert_eq!(model.settings.alert_sound_volume, 100);
    model.set_alert_sound_volume(42);
    for (sound, path) in
        AlertSound::ALL
            .into_iter()
            .zip(["  \"listing.wav\"  ", "target.mp3", "whisper.flac"])
    {
        model.set_alert_sound(sound, Some(path));
    }
    assert_eq!(
        model.settings.alert_sounds.get(AlertSound::LiveListing),
        Some("listing.wav")
    );
    assert_eq!(
        model.settings.alert_sounds.get(AlertSound::LiveTargetHit),
        Some("target.mp3")
    );
    assert_eq!(
        model.settings.alert_sounds.get(AlertSound::Whisper),
        Some("whisper.flac")
    );
    let path = directory.0.join("preview.wav");
    model.set_alert_sound(AlertSound::Whisper, Some(path.to_string_lossy().as_ref()));
    let preview =
        |model: &Model| futures::executor::block_on(model.preview_alert_sound(AlertSound::Whisper));
    assert_eq!(preview(&model), Ok(Err(AlertSoundError::MissingFile)));
    std::fs::write(&path, b"invalid WAV")?;
    assert_eq!(preview(&model), Ok(Err(AlertSoundError::Decode)));
    model.play_notification_sound(AlertSound::Whisper);
    assert_eq!(
        model.settings.alert_sounds.get(AlertSound::Whisper),
        path.to_str()
    );

    model.set_alert_sound(AlertSound::Whisper, None);
    assert_eq!(preview(&model), Ok(Ok(())));
    model.persist_settings();
    let restored = Model::new(None, Some(directory.0.clone()));
    assert_eq!(restored.settings.alert_sound_volume, 42);
    assert_eq!(restored.settings.alert_sounds, model.settings.alert_sounds);
    Ok(())
}

#[test]
fn resolves_distinct_whisper_contacts_without_using_outgoing_or_test_rows() {
    let mut workflow = WorkflowModel::default();
    workflow.add_log_events(
        [
            "@From Buyer: Hi, I would like to buy your Ring in Standard.",
            "@To Seller: Hi, I would like to buy your Ring in Standard.",
            "@From <Guild> Visitor: hello",
        ]
        .into_iter()
        .filter_map(faustx_core::whisper::parse_client_log_line)
        .collect(),
        GameVersion::Poe1,
        Instant::now(),
        false,
    );
    assert_eq!(
        workflow
            .resolve_chat_command("@{last_whisper} thanks", Some(GameVersion::Poe1))
            .ok()
            .as_deref(),
        Some("@Buyer thanks")
    );
    assert_eq!(
        workflow
            .resolve_chat_command("/invite {last_incoming}", Some(GameVersion::Poe1))
            .ok()
            .as_deref(),
        Some("/invite Visitor")
    );
    workflow.whispers.clear();
    assert!(
        workflow
            .resolve_chat_command("@{last_whisper} thanks", Some(GameVersion::Poe1))
            .is_ok()
    );
    workflow.stop_monitors();
    assert!(
        workflow
            .resolve_chat_command("@{last_whisper} thanks", Some(GameVersion::Poe1))
            .is_err()
    );
    assert!(
        workflow
            .resolve_chat_command("/invite {last_incoming}", Some(GameVersion::Poe1))
            .is_err()
    );
}

#[test]
fn rejects_missing_or_unknown_placeholders_and_multi_line_templates() {
    assert_eq!(
        resolve_chat_template("@{last_whisper} thanks", None, Some("Visitor")),
        Err(Some("{last_whisper}"))
    );
    assert_eq!(
        resolve_chat_template("/hideout {last_incoming}", Some("Buyer"), None),
        Err(Some("{last_incoming}"))
    );
    assert_eq!(
        resolve_chat_template("{last_incoming}{last_whisper}", Some("B"), Some("A")),
        Ok("AB".into())
    );
    for text in ["{seller}", "}/exit", "/hideout\n/exit"] {
        assert!(!valid_chat_template(text));
    }
}

#[test]
fn tracks_outgoing_requests_and_the_latest_matching_purchase_reply() {
    let start = Instant::now();
    let mut workflow = WorkflowModel {
        monitoring_log: true,
        log_game: Some(GameVersion::Poe2),
        ..WorkflowModel::default()
    };
    let raw = "Hi, I would like to buy your Belt listed for 3 chaos in Standard (stash tab \"Sale\"; position: left 19, top 12)";
    let sent = format!("2026/11/27 10:00:00 100 abc [INFO Client 123] @To <Guild> Seller: {raw}");
    let events = |lines: &[&str]| {
        lines
            .iter()
            .filter_map(|line| faustx_core::whisper::parse_client_log_line(line))
            .collect()
    };
    assert!(!workflow.add_log_events(
        events(&[
            "@To Seller: Hi, I would like to buy your Ring in Standard.",
            "@To Seller: thanks",
            &sent,
            "@From Unrelated: hello",
        ]),
        GameVersion::Poe1,
        start,
        true
    ));
    assert_eq!(workflow.purchases.len(), 2);
    assert!(workflow.whispers.is_empty());
    let row = &workflow.purchases[0];
    assert_eq!(row.trade.item_name, "Belt");
    assert_eq!(row.trade.player, "Seller");
    assert_eq!(row.trade.position, Some((19, 12)));
    assert_eq!(row.trade.stash_tab.as_deref(), Some("Sale"));
    assert_eq!(row.trade.league.as_deref(), Some("Standard"));
    assert_eq!(row.trade.price_currency.as_deref(), Some("chaos"));
    assert_eq!(
        row.trade.log_timestamp.as_deref(),
        Some("2026/11/27 10:00:00")
    );
    assert!(
        matches!(row.resend(), Command::ChatAction { text, game: Some(GameVersion::Poe2), copy_only: false, .. } if text == format!("@Seller {raw}"))
    );
    assert!(
        matches!(row.visit_hideout(), Command::ChatAction { text, copy_only: true, .. } if text == "/hideout Seller")
    );

    let id = row.id;
    let reply = events(&["@From <Guild> SELLER: one minute"]);
    assert!(workflow.add_log_events(reply.clone(), GameVersion::Poe1, start, true));
    assert!(
        workflow
            .resolve_chat_command("@{last_incoming} thanks", Some(GameVersion::Poe1))
            .is_err()
    );
    assert!(workflow.purchases[1].reply.is_none());
    assert_eq!(
        workflow
            .toast_purchase_replies()
            .next()
            .map(|(row, reply)| (row.id, reply.message.as_str())),
        Some((id, "one minute"))
    );
    workflow.dismiss_toasts();
    assert_eq!(workflow.toast_purchase_replies().count(), 0);
    assert!(workflow.purchases[0].reply.is_some());
    workflow.complete_purchase(id);
    assert!(!workflow.purchases[0].is_pending(start));
    assert!(
        workflow.purchases[1]
            .is_pending(start + PURCHASE_LIFETIME.saturating_sub(Duration::from_secs(1)))
    );
    assert!(!workflow.add_log_events(reply, GameVersion::Poe1, start + PURCHASE_LIFETIME, true));
    assert!(!workflow.purchases[1].is_pending(start + PURCHASE_LIFETIME));
    assert_eq!(workflow.purchases.len(), 2);
}

#[test]
fn identifies_standard_install_log_paths_and_allows_custom_paths() {
    use std::path::Path;

    use crate::settings::game_for_log;

    assert_eq!(
        game_for_log(Path::new(r"C:\GameLibrary\PATH OF EXILE 2\logs\Client.txt")),
        Some(GameVersion::Poe2)
    );
    assert_eq!(
        game_for_log(Path::new(r"C:\GameLibrary\Path of Exile\logs\Client.txt")),
        Some(GameVersion::Poe1)
    );
    assert_eq!(game_for_log(Path::new(r"C:\fixture\Client.txt")), None);
}
