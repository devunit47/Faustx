use faustx_core::{ReferencePrice, exchange::PriceTrend};
use faustx_data::GameVersion;
use gpui_kit::{Div, ParentElement, Styled, div, px, rgb};

use crate::{
    settings::{MajorCurrency, WatchedCurrencyRate},
    theme::Palette,
    worker::TREND_HOURS,
};

pub(super) struct RateTrend {
    pub(super) points: Vec<Option<f64>>,
    pub(super) first: f64,
    pub(super) last: f64,
    pub(super) min: f64,
    pub(super) max: f64,
}

impl RateTrend {
    fn new(mut points: Vec<Option<f64>>) -> Option<Self> {
        for point in &mut points {
            *point = point.filter(|value| value.is_finite());
        }
        let mut valid = points.iter().flatten().copied();
        let first = valid.next()?;
        let second = valid.next()?;
        let (min, max, last) = valid.fold(
            (first.min(second), first.max(second), second),
            |(min, max, _), point| (min.min(point), max.max(point), point),
        );
        Some(Self {
            points,
            first,
            last,
            min,
            max,
        })
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "Chart heights fit in 22 pixels."
    )]
    pub(super) fn render(&self, palette: Palette) -> Div {
        let color = if self.last > self.first {
            palette.success
        } else if self.last < self.first {
            palette.danger
        } else {
            palette.highlight
        };
        let scale = self.min.abs().max(self.max.abs()).max(f64::MIN_POSITIVE);
        let minimum = self.min / scale;
        let span = self.max / scale - minimum;
        div()
            .flex()
            .flex_shrink_0()
            .items_end()
            .gap(px(1.))
            .w(px(84.))
            .h(px(22.))
            .children(self.points.iter().map(|point| {
                let Some(value) = point else {
                    return div()
                        .flex_1()
                        .h(px(1.))
                        .bg(rgb(palette.secondary).opacity(0.35));
                };
                let height = if span > 0.0 {
                    3.0 + 19.0 * ((value / scale - minimum) / span)
                } else {
                    11.0
                };
                div().flex_1().h(px(height as f32)).bg(rgb(color))
            }))
    }
}

fn hourly_grid(trend: Option<&PriceTrend>, latest_hour: u64) -> Vec<Option<f64>> {
    const HOUR: u64 = 3600;
    let mut slots = vec![None; usize::from(TREND_HOURS)];
    for point in trend.into_iter().flat_map(|trend| &trend.points) {
        if let Some(age) = latest_hour.checked_sub(point.hour_unix_secs)
            && age % HOUR == 0
            && let Ok(offset) = u8::try_from(age / HOUR)
            && offset < TREND_HOURS
            && point.price.is_finite()
            && point.price > 0.0
        {
            slots[usize::from(TREND_HOURS - 1 - offset)] = Some(point.price);
        }
    }
    slots
}

pub(super) fn official_trend(
    pair: &WatchedCurrencyRate,
    game: GameVersion,
    latest_hour: u64,
    from: Option<&PriceTrend>,
    divine: Option<&PriceTrend>,
) -> Option<(RateTrend, MajorCurrency)> {
    let base = hourly_grid(from, latest_hour);
    if pair.to == MajorCurrency::Divine {
        let divine = hourly_grid(divine, latest_hour);
        let points = if pair.from_id == MajorCurrency::Base.id(game) {
            return RateTrend::new(
                divine
                    .into_iter()
                    .map(|point| point.map(f64::recip))
                    .collect(),
            )
            .map(|chart| (chart, MajorCurrency::Divine));
        } else {
            base.iter()
                .zip(divine)
                .map(|(from, divine)| from.zip(divine).map(|(from, divine)| from / divine))
                .collect()
        };
        if let Some(chart) = RateTrend::new(points) {
            return Some((chart, MajorCurrency::Divine));
        }
    }
    RateTrend::new(base).map(|chart| (chart, MajorCurrency::Base))
}

pub(super) fn ninja_trend(price: &ReferencePrice) -> Option<RateTrend> {
    let points = &price.sparkline_7d;
    RateTrend::new(points[points.len().saturating_sub(7)..].to_vec())
}
