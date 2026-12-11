use std::time::{Duration, SystemTime, UNIX_EPOCH};

use faustx_core::{ReferencePrice, ReferenceSource};
use faustx_data::Locale;
use gpui_kit::{
    Context, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled,
    assets::IconName,
    component::{Icon, Sizable, tooltip::Tooltip},
    div, rgb,
};
use gpui_kit::{Div, base::Disableable, component::button::ButtonVariants};

use super::{Overlay, Tab, hint, tr};
use crate::{
    model::Model,
    settings::{CATALOG_STALE_SECS, SECONDS_PER_DAY},
    theme::{Palette, category_text, readable_text},
};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Stage {
    Fresh,
    Aging,
    Stale,
}

pub(super) struct Freshness {
    pub stage: Stage,
    age_secs: u64,
    pub(super) label: String,
    pub tooltip: String,
}

impl Freshness {
    pub fn can_refresh(&self) -> bool {
        self.stage != Stage::Fresh
    }

    pub fn refresh_label(&self, locale: Locale) -> &'static str {
        match self.stage {
            Stage::Fresh => tr(locale, "更新不要", "Up to date"),
            Stage::Aging => tr(locale, "更新", "Refresh"),
            Stage::Stale => tr(locale, "最新を取得", "Refresh now"),
        }
    }

    pub fn for_price(price: &ReferencePrice, locale: Locale) -> Option<Self> {
        let fetched = price.fetched_at_unix_secs?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
        Some(freshness(fetched, now, locale, price.source))
    }

    pub fn most_urgent<'a>(
        prices: impl IntoIterator<Item = &'a ReferencePrice>,
        locale: Locale,
    ) -> Option<Self> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
        most_urgent_at(prices, now, locale)
    }

    pub fn confirmed_label(
        &self,
        id: &'static str,
        palette: Palette,
        cx: &Context<Overlay>,
    ) -> Div {
        div()
            .flex()
            .items_center()
            .gap_1()
            .text_color(rgb(category_text(palette.success, palette.surface)))
            .child(Icon::new(IconName::Check).small())
            .child(self.label(id, palette, cx))
    }

    pub fn label(
        &self,
        id: &'static str,
        palette: Palette,
        cx: &Context<Overlay>,
    ) -> impl IntoElement {
        let tooltip = self.tooltip.clone();
        let mut label = hint(cx, self.label.clone()).text_xs();
        if self.stage == Stage::Stale {
            label = label.text_color(rgb(readable_text(palette.warning, palette.surface)));
        }
        div()
            .id(id)
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            .child(label)
    }
}

fn most_urgent_at<'a>(
    prices: impl IntoIterator<Item = &'a ReferencePrice>,
    now: u64,
    locale: Locale,
) -> Option<Freshness> {
    prices
        .into_iter()
        .filter_map(|price| {
            Some(freshness(
                price.fetched_at_unix_secs?,
                now,
                locale,
                price.source,
            ))
        })
        .max_by_key(|item| (item.stage, item.age_secs))
}

pub(super) fn observe_age(cx: &mut Context<Overlay>) {
    cx.spawn(async move |overlay, cx| {
        loop {
            cx.background_executor()
                .timer(Duration::from_secs(60))
                .await;
            if overlay
                .update(cx, |overlay, cx| {
                    if matches!(
                        overlay.tab,
                        Tab::Price | Tab::Exchange | Tab::Lookup | Tab::Settings
                    ) {
                        cx.notify();
                    }
                })
                .is_err()
            {
                break;
            }
        }
    })
    .detach();
}

const HOUR_SECS: u64 = 3600;
const NINJA_TTL_SECS: u64 = 600;
const EXCHANGE_PUBLISH_GRACE_SECS: u64 = 600;

impl Overlay {
    pub(super) fn dictionary_sync(model: &Model, id: &'static str, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let game = model.market.game;
        let age = model.catalog_synced_at(game).map(|synced| {
            catalog_freshness(synced, crate::worker::now().unwrap_or(synced), locale)
        });
        let can_sync = model.can_sync_catalog(game);
        let (label, tooltip) = if model.catalog_syncing(game) {
            (
                tr(locale, "同期中…", "Syncing…"),
                tr(
                    locale,
                    "公式辞書を同期中です",
                    "Syncing the official dictionary.",
                )
                .into(),
            )
        } else {
            let label = match age.as_ref().map(|age| age.stage) {
                None => tr(locale, "辞書を同期", "Sync dictionary"),
                Some(Stage::Fresh) => tr(locale, "更新不要", "Up to date"),
                Some(_) => tr(locale, "辞書を更新", "Update dictionary"),
            };
            let tooltip = if !can_sync {
                tr(
                    locale,
                    "現在は辞書を同期できません",
                    "Dictionary sync is currently unavailable.",
                )
                .into()
            } else if let Some(age) = &age {
                age.tooltip.clone()
            } else {
                tr(
                    locale,
                    "公式の日英辞書を取得します",
                    "Download the official bilingual dictionary.",
                )
                .into()
            };
            (label, tooltip)
        };
        let button = Self::model_button(cx, id, label, move |model| model.sync_catalog(game))
            .disabled(!can_sync || age.as_ref().is_some_and(|age| !age.can_refresh()));
        let button = if age.as_ref().is_none_or(|age| age.stage == Stage::Stale) {
            button.primary()
        } else {
            button
        };
        div()
            .min_w_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .children(
                age.as_ref()
                    .map(|age| age.label("dictionary-age", super::active_palette(model), cx)),
            )
            .child(
                div()
                    .id((id, 0_u32))
                    .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
                    .child(button),
            )
    }
}

fn catalog_freshness(synced: u64, now: u64, locale: Locale) -> Freshness {
    let age_secs = now.saturating_sub(synced);
    let days = age_secs / SECONDS_PER_DAY;
    let hours = age_secs / HOUR_SECS;
    let minutes = age_secs / 60;
    let label = match (locale, days, hours, minutes) {
        (Locale::Ja, 0, 0, 0) => "たった今".into(),
        (Locale::En, 0, 0, 0) => "Just now".into(),
        (Locale::Ja, 0, 0, _) => format!("{minutes}分前"),
        (Locale::En, 0, 0, _) => format!("{minutes}m ago"),
        (Locale::Ja, 0, _, _) => format!("{hours}時間前"),
        (Locale::En, 0, _, _) => format!("{hours}h ago"),
        (Locale::Ja, _, _, _) => format!("{days}日前"),
        (Locale::En, _, _, _) => format!("{days}d ago"),
    };
    let (stage, label, tooltip) = if age_secs < SECONDS_PER_DAY {
        let remaining = SECONDS_PER_DAY - age_secs;
        let wait = match (locale, remaining >= HOUR_SECS) {
            (Locale::Ja, true) => format!("{}時間", remaining.div_ceil(HOUR_SECS)),
            (Locale::En, true) => format!("{}h", remaining.div_ceil(HOUR_SECS)),
            (Locale::Ja, false) => format!("{}分", remaining.div_ceil(60)),
            (Locale::En, false) => format!("{}m", remaining.div_ceil(60)),
        };
        let tooltip = match locale {
            Locale::Ja => format!("最新の辞書のため更新不要です（あと約{wait}後に更新できます）"),
            Locale::En => format!("The dictionary is up to date (update available in ~{wait})."),
        };
        (Stage::Fresh, label, tooltip)
    } else if age_secs < CATALOG_STALE_SECS {
        let tooltip = tr(
            locale,
            "最終同期から24時間が経過しました。必要に応じて辞書を更新できます",
            "The last sync was at least 24 hours ago. Update the dictionary as needed.",
        );
        (Stage::Aging, label, tooltip.into())
    } else {
        let recommendation = tr(locale, "更新推奨", "Refresh recommended");
        let tooltip = tr(
            locale,
            "最終同期から7日以上経過しています。辞書の更新をおすすめします",
            "The last sync was at least 7 days ago. Updating the dictionary is recommended.",
        );
        (
            Stage::Stale,
            format!("{label} · {recommendation}"),
            tooltip.into(),
        )
    };
    Freshness {
        stage,
        age_secs,
        label,
        tooltip,
    }
}

pub(super) fn freshness(
    fetched: u64,
    now: u64,
    locale: Locale,
    source: ReferenceSource,
) -> Freshness {
    if source == ReferenceSource::OfficialExchange {
        return exchange_freshness(fetched, now, locale);
    }
    let age_secs = now.saturating_sub(fetched);
    let minutes = age_secs / 60;
    let (stage, label) = match minutes {
        0 => (Stage::Fresh, tr(locale, "たった今", "Just now").to_owned()),
        1..=59 => {
            let stage = if age_secs < NINJA_TTL_SECS {
                Stage::Fresh
            } else {
                Stage::Aging
            };
            let label = match locale {
                Locale::Ja => format!("{minutes}分前"),
                Locale::En => format!("{minutes}m ago"),
            };
            (stage, label)
        }
        _ => {
            let hours = minutes / 60;
            let label = match locale {
                Locale::Ja => format!("{hours}時間前 · 更新推奨"),
                Locale::En => format!("{hours}h ago · Refresh recommended"),
            };
            (Stage::Stale, label)
        }
    };
    let tooltip = match stage {
        Stage::Fresh => {
            let remaining = NINJA_TTL_SECS.saturating_sub(age_secs).div_ceil(60).max(1);
            match locale {
                Locale::Ja => format!("最新のため更新不要です（あと約{remaining}分後に更新できます）"),
                Locale::En => format!("Up to date; no refresh needed (available in ~{remaining}m)"),
            }
        }
        Stage::Aging => tr(
            locale,
            "自動更新の間隔（10分）を過ぎています。高額取引の前や最新相場を確認したいときに更新してください",
            "Past the 10-minute auto-refresh window. Refresh before high-value trades to check current prices.",
        ).to_owned(),
        Stage::Stale => tr(
            locale,
            "1時間以上前の相場です。リーグ初期や相場変動時は大きくずれている可能性があるため、更新をおすすめします",
            "Price data is over 1 hour old. Refresh is recommended, especially early in a league or during volatility.",
        ).to_owned(),
    };
    Freshness {
        stage,
        age_secs,
        label,
        tooltip,
    }
}

fn exchange_freshness(hour_start: u64, now: u64, locale: Locale) -> Freshness {
    // Official Currency Exchange publishes completed hourly windows; `hour_start`
    // is the start of that hour, so it becomes available at `hour_start + 3600`.
    let published_at = hour_start.saturating_add(HOUR_SECS);
    let age_secs = now.saturating_sub(published_at);
    if age_secs < HOUR_SECS {
        let remaining = HOUR_SECS.saturating_sub(age_secs).div_ceil(60).max(1);
        return Freshness {
            stage: Stage::Fresh,
            age_secs,
            label: tr(locale, "最新", "Up to date").to_owned(),
            tooltip: match locale {
                Locale::Ja => format!(
                    "公式通貨交換の最新公開分です（あと約{remaining}分後の毎時更新以降に更新できます）"
                ),
                Locale::En => format!(
                    "Latest hourly official exchange snapshot (available in ~{remaining}m after the next hour closes)"
                ),
            },
        };
    }
    if age_secs < HOUR_SECS + EXCHANGE_PUBLISH_GRACE_SECS {
        return Freshness {
            stage: Stage::Aging,
            age_secs,
            label: tr(locale, "更新可能", "Update available").to_owned(),
            tooltip: tr(
                locale,
                "新しい時間別データが公開されている可能性があります。必要に応じて更新してください",
                "A newer hourly official exchange snapshot may be available. Refresh to check.",
            )
            .to_owned(),
        };
    }
    let hours = (age_secs / HOUR_SECS).max(1);
    let label = match locale {
        Locale::Ja => format!("{hours}時間前 · 更新推奨"),
        Locale::En => format!("{hours}h ago · Refresh recommended"),
    };
    Freshness {
        stage: Stage::Stale,
        age_secs,
        label,
        tooltip: tr(
            locale,
            "新しい公式通貨交換データが公開されています。更新をおすすめします",
            "A newer hourly official exchange snapshot is available. Refresh is recommended.",
        )
        .to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dictionary_cooldown_and_recommendation_boundaries() {
        let at = |age: u64, locale| catalog_freshness(100, 100 + age, locale);
        let fresh = at(SECONDS_PER_DAY - 1, Locale::Ja);
        assert!(!fresh.can_refresh());
        assert_eq!(fresh.label, "23時間前");
        assert!(fresh.tooltip.contains("あと約1分後"));
        assert!(at(0, Locale::En).tooltip.contains("~24h"));
        let aging = at(SECONDS_PER_DAY, Locale::En);
        assert!(aging.can_refresh());
        assert_eq!(
            (aging.stage, aging.label.as_str()),
            (Stage::Aging, "1d ago")
        );
        assert_eq!(at(CATALOG_STALE_SECS - 1, Locale::Ja).stage, Stage::Aging);
        let stale = at(CATALOG_STALE_SECS, Locale::En);
        assert!(stale.can_refresh());
        assert_eq!(
            (stale.stage, stale.label.as_str()),
            (Stage::Stale, "7d ago · Refresh recommended")
        );
    }

    #[test]
    fn freshness_boundaries_provide_localized_labels_and_guidance() {
        let cases = [
            (0, Stage::Fresh, "たった今", "Just now"),
            (59, Stage::Fresh, "たった今", "Just now"),
            (599, Stage::Fresh, "9分前", "9m ago"),
            (600, Stage::Aging, "10分前", "10m ago"),
            (3599, Stage::Aging, "59分前", "59m ago"),
            (
                3600,
                Stage::Stale,
                "1時間前 · 更新推奨",
                "1h ago · Refresh recommended",
            ),
            (
                7200,
                Stage::Stale,
                "2時間前 · 更新推奨",
                "2h ago · Refresh recommended",
            ),
        ];
        for (age, stage, ja, en) in cases {
            let tooltips = match stage {
                Stage::Fresh => None,
                Stage::Aging => Some((
                    "自動更新の間隔（10分）を過ぎています。高額取引の前や最新相場を確認したいときに更新してください",
                    "Past the 10-minute auto-refresh window. Refresh before high-value trades to check current prices.",
                )),
                Stage::Stale => Some((
                    "1時間以上前の相場です。リーグ初期や相場変動時は大きくずれている可能性があるため、更新をおすすめします",
                    "Price data is over 1 hour old. Refresh is recommended, especially early in a league or during volatility.",
                )),
            };
            for (locale, label) in [(Locale::Ja, ja), (Locale::En, en)] {
                let result = freshness(100, 100 + age, locale, ReferenceSource::PoeNinja);
                assert_eq!((result.stage, result.label.as_str()), (stage, label));
                if let Some((ja, en)) = tooltips {
                    assert_eq!(result.tooltip, tr(locale, ja, en));
                }
            }
        }
        assert_eq!(
            freshness(100, 99, Locale::En, ReferenceSource::PoeNinja).stage,
            Stage::Fresh
        );
    }

    #[test]
    fn poe_ninja_refresh_unlocks_at_ten_minutes() {
        let at = |age: u64, locale| freshness(100, 100 + age, locale, ReferenceSource::PoeNinja);
        assert!(!at(599, Locale::Ja).can_refresh());
        assert!(at(600, Locale::Ja).can_refresh());
        assert_eq!(
            at(599, Locale::Ja).tooltip,
            "最新のため更新不要です（あと約1分後に更新できます）"
        );
        assert_eq!(
            at(479, Locale::En).tooltip,
            "Up to date; no refresh needed (available in ~3m)"
        );
    }

    #[test]
    fn official_exchange_refresh_unlocks_at_the_next_hour() {
        let at = |now, locale| {
            freshness(
                10 * HOUR_SECS,
                now,
                locale,
                ReferenceSource::OfficialExchange,
            )
        };
        let latest = at(12 * HOUR_SECS - 1, Locale::Ja);
        assert!(!latest.can_refresh());
        assert!(at(12 * HOUR_SECS, Locale::Ja).can_refresh());
        assert_eq!(
            latest.tooltip,
            "公式通貨交換の最新公開分です（あと約1分後の毎時更新以降に更新できます）"
        );
        assert_eq!(
            at(11 * HOUR_SECS + 14 * 60, Locale::En).tooltip,
            "Latest hourly official exchange snapshot (available in ~46m after the next hour closes)"
        );
    }

    #[test]
    fn official_exchange_treats_the_latest_completed_hour_as_fresh() {
        let hour_start = 10 * HOUR_SECS;
        // At 11:14, the latest completed window is 10:00..11:00 (published at 11:00).
        let current = freshness(
            hour_start,
            11 * HOUR_SECS + 14 * 60,
            Locale::Ja,
            ReferenceSource::OfficialExchange,
        );
        assert_eq!(current.stage, Stage::Fresh);
        assert_eq!(current.label, "最新");

        // At 12:05 (5 minutes after next hour closes), still inside publish grace.
        let grace = freshness(
            hour_start,
            12 * HOUR_SECS + 5 * 60,
            Locale::Ja,
            ReferenceSource::OfficialExchange,
        );
        assert_eq!(grace.stage, Stage::Aging);
        assert_eq!(grace.label, "更新可能");

        // At 12:10 (10 minutes past the next hour boundary), recommend refreshing.
        let stale = freshness(
            hour_start,
            12 * HOUR_SECS + 10 * 60,
            Locale::Ja,
            ReferenceSource::OfficialExchange,
        );
        assert_eq!(stale.stage, Stage::Stale);
        assert_eq!(stale.label, "1時間前 · 更新推奨");
    }

    #[test]
    fn most_urgent_prefers_higher_stage_over_raw_timestamp() {
        let now = 11 * HOUR_SECS + 14 * 60;
        let sample = |source, fetched| ReferencePrice {
            name: String::new(),
            source,
            base_amount: 1.0,
            base_currency: "chaos".into(),
            divine_amount: None,
            change_7d_percent: None,
            trend_currency: None,
            listing_count: None,
            icon_url: None,
            fetched_at_unix_secs: Some(fetched),
            sparkline_7d: Vec::new(),
            related: Vec::new(),
        };
        let exchange_latest = sample(ReferenceSource::OfficialExchange, 10 * HOUR_SECS);
        let ninja_aging = sample(ReferenceSource::PoeNinja, now - 15 * 60);
        let picked = most_urgent_at([&exchange_latest, &ninja_aging], now, Locale::Ja).unwrap();
        assert_eq!(picked.stage, Stage::Aging);
        assert_eq!(picked.label, "15分前");
    }
}
