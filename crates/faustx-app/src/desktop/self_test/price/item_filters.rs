use std::time::Duration;

use faustx_core::{CoreService, GameVersion, Locale};
use faustx_data::Catalog;
use gpui_kit::AsyncApp;

use super::{Desktop, PriceWindowHeight, PriceWindowSizePreset, Surface};

pub(super) async fn verify_unique_filters(desktop: &Desktop, cx: &mut AsyncApp) -> bool {
    const CATALOG: &[u8] =
        include_bytes!("../../../../../faustx-core/tests/fixtures/unique_filters_catalog.json");
    const UNIDENTIFIED: &str =
        "Item Class: Belts\nRarity: Unique\nHeavy Belt\n--------\nUnidentified";
    const MAGEBLOOD: &str =
        "Item Class: Belts\nRarity: Unique\nMageblood\nUtility Belt\n--------\nLegacy of Gold";
    let (Some(open), Ok(catalog)) = (desktop.open(Surface::Price), Catalog::read_json(CATALOG))
    else {
        return false;
    };
    let dictionary = CoreService::new(catalog).dictionary();
    let (game, locale, font_size, previous) = cx.update(|cx| {
        let model = desktop.model.read(cx);
        (
            model.market.game,
            model.locale,
            model.settings.font_size,
            model.dictionary.clone(),
        )
    });
    let mut passed = true;
    for locale in [Locale::Ja, Locale::En] {
        for (game, text, candidates) in [
            (GameVersion::Poe1, UNIDENTIFIED, 2),
            (GameVersion::Poe2, UNIDENTIFIED, 1),
            (GameVersion::Poe2, MAGEBLOOD, 0),
        ] {
            open.view.update(cx, |view, cx| {
                view.start_roll_layout_check(0, cx);
                view.update_model(cx, |model| {
                    model.dictionary = Some(dictionary.clone());
                    model.locale = locale;
                    model.select_font_size(Some(crate::theme::MAX_FONT_SIZE));
                    model.settings.price_window_size = Some(PriceWindowSizePreset::Compact);
                    model.settings.price_window_height = PriceWindowHeight::Standard;
                    model.switch_game(game);
                    model.load_manual_clipboard(Ok(Some(text.to_owned())));
                    if candidates == 2
                        && let Some(item) = &mut model.item
                    {
                        item.set_identification_filter(None);
                    }
                });
            });
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            let (fits, filters) = cx.update(|cx| {
                let view = open.view.read(cx);
                let fits = if candidates == 0 {
                    view.legacy_exclusion_control_fits()
                } else {
                    view.unidentified_controls_fit()
                };
                let filters = desktop.model.read(cx).item.as_ref().is_some_and(|item| {
                    let query = item.query();
                    item.unique_candidates.len() == candidates
                        && match candidates {
                            0 => query.excluded_stats.len() == 13,
                            1 => query.identified == Some(false) && query.item_identity.is_some(),
                            _ => query.identified.is_none() && query.item_identity.is_none(),
                        }
                });
                (fits, filters)
            });
            let control = if candidates == 0 {
                "Mage's Legacy exclusion"
            } else {
                "unique picker"
            };
            println!(
                "price Compact {control} at 24px ({game:?}/{locale:?}): fit {fits}, filters {filters}"
            );
            passed &= fits && filters;
        }
    }
    open.view.update(cx, |view, cx| {
        view.update_model(cx, |model| {
            model.dictionary = previous;
            model.switch_game(game);
            model.locale = locale;
            model.select_font_size(font_size);
        });
    });
    passed
}
