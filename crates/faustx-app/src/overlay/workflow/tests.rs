use std::{fs, io, path::PathBuf};

use faustx_core::{GameVersion, Locale};
use futures::channel::oneshot::Canceled;

use super::{
    client_log::{
        client_log_selection, client_log_setup_hint, client_log_status, client_log_unset,
        existing_client_logs,
    },
    stash::{StashCell, stash_cell},
};
use crate::settings::tests::TestDirectory;

#[test]
fn locates_normal_and_quad_stash_cells_from_one_based_coordinates() {
    for (position, side, column, row) in [
        ((1, 1), 12, 0, 0),
        ((5, 12), 12, 4, 11),
        ((13, 1), 24, 12, 0),
        ((1, 13), 24, 0, 12),
        ((24, 24), 24, 23, 23),
    ] {
        assert_eq!(stash_cell(position), Some(StashCell { side, column, row }));
    }
    for position in [(0, 1), (1, 0), (25, 1), (1, 25), (u32::MAX, 1)] {
        assert_eq!(stash_cell(position), None);
    }
}

#[test]
fn client_log_status_reflects_monitoring_and_path_in_both_locales() {
    let palette = crate::theme::Themes::load(None).palette(crate::theme::DEFAULT_ID);
    for (active, path, ja, en, color) in [
        (
            true,
            "",
            "● 監視中",
            "● Monitoring",
            palette.categories().live_search,
        ),
        (false, "", "未設定", "Not set", palette.warning),
        (false, " \t", "未設定", "Not set", palette.warning),
        (false, "Client.txt", "停止中", "Stopped", palette.muted),
    ] {
        let unset = client_log_unset(active, path);
        assert_eq!(
            client_log_status(active, unset, Locale::Ja, palette),
            (ja, color)
        );
        assert_eq!(
            client_log_status(active, unset, Locale::En, palette),
            (en, color)
        );
    }
}

#[test]
fn client_log_setup_hint_reflects_available_suggestions() {
    assert!(client_log_setup_hint(Locale::Ja, true).contains("下の候補"));
    assert!(client_log_setup_hint(Locale::En, true).contains("suggestion below"));
    assert!(client_log_setup_hint(Locale::Ja, false).contains("パスを入力"));
    assert!(client_log_setup_hint(Locale::En, false).contains("enter its path"));
}

#[test]
fn client_log_selection_uses_first_path_only_when_stopped() {
    let path = PathBuf::from(r"C:\Path of Exile\logs\Client.txt");
    let result = client_log_selection(
        Ok(Ok(Some(vec![path.clone(), PathBuf::from("another.txt")]))),
        false,
    );
    assert!(matches!(result, Ok(Some(selected)) if selected == path));
    assert!(matches!(
        client_log_selection(Ok(Ok(Some(vec![path]))), true),
        Ok(None)
    ));
}

#[test]
fn client_log_selection_preserves_input_on_cancellation() {
    for result in [Ok(Ok(None)), Ok(Ok(Some(Vec::new()))), Err(Canceled)] {
        assert!(matches!(client_log_selection(result, false), Ok(None)));
    }
}

#[test]
fn client_log_selection_reports_dialog_errors_in_both_locales() {
    let result = client_log_selection(Ok(Err(io::Error::other("test error").into())), false);
    assert!(matches!(result, Err(message)
        if message.text(Locale::Ja).contains("ファイル選択ダイアログ")
        && message.text(Locale::En).contains("file picker")
        && message.text(Locale::En).contains("test error")));
}

#[test]
fn suggests_existing_log_files_once_without_reading_or_writing_them() -> io::Result<()> {
    let directory = TestDirectory::new()?;
    let steam = directory
        .0
        .join(r"Steam\steamapps\common\Path of Exile 2\logs");
    let standalone = directory
        .0
        .join(r"Grinding Gear Games\Path of Exile\logs\Client.txt");
    fs::create_dir_all(&steam)?;
    fs::create_dir_all(standalone)?;
    let path = steam.join("Client.txt");
    fs::write(&path, b"test log")?;

    let candidates = existing_client_logs([directory.0.clone(), directory.0.clone()]);
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].path, path);
    assert_eq!(candidates[0].game, GameVersion::Poe2);
    assert_eq!(candidates[0].source, "Steam");
    assert_eq!(fs::read(path)?, b"test log");
    Ok(())
}
