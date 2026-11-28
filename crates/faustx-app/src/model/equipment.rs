use faustx_core::{EquipmentFilters, EquipmentMetrics, Locale, ParsedItem, RangeFilter};

use super::{HiddenModReason, ModBounds};

pub struct EquipmentRow {
    pub label: (&'static str, &'static str),
    pub value: f64,
    pub weapon: bool,
    pub enabled: bool,
    pub bounds: ModBounds,
    pub hidden: Option<HiddenModReason>,
    pub filter: fn(&mut EquipmentFilters) -> &mut RangeFilter,
}

impl EquipmentRow {
    pub fn label(&self, locale: Locale) -> &'static str {
        match locale {
            Locale::Ja => self.label.0,
            Locale::En => self.label.1,
        }
    }
}

pub(super) fn equipment_rows(item: &ParsedItem) -> Vec<EquipmentRow> {
    let Some(metrics) = item
        .metrics
        .clone()
        .or_else(|| EquipmentMetrics::from_item(item))
    else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    let mut add = |weapon,
                   label,
                   value: Option<f64>,
                   redundant: bool,
                   filter: fn(&mut EquipmentFilters) -> &mut RangeFilter| {
        if let Some(value) = value.filter(|value| value.is_finite() && *value > 0.0) {
            rows.push(EquipmentRow {
                label,
                value,
                weapon,
                enabled: false,
                bounds: ModBounds::default(),
                hidden: redundant.then_some(HiddenModReason::RedundantMetric),
                filter,
            });
        }
    };
    let no_damage = |dps: Option<f64>| dps.is_none_or(|value| value <= 0.0);
    let no_chaos = no_damage(metrics.chaos_dps);
    add(
        true,
        ("合計 DPS", "Total DPS"),
        metrics.total_dps,
        false,
        |f| &mut f.dps,
    );
    add(
        true,
        ("物理 DPS", "Physical DPS"),
        metrics.physical_dps,
        metrics.total_dps.is_some() && no_chaos && no_damage(metrics.elemental_dps),
        |f| &mut f.pdps,
    );
    add(
        true,
        ("元素 DPS", "Elemental DPS"),
        metrics.elemental_dps,
        metrics.total_dps.is_some() && no_chaos && no_damage(metrics.physical_dps),
        |f| &mut f.edps,
    );
    add(
        true,
        ("秒間アタック回数", "Attacks per Second"),
        metrics.attacks_per_second,
        false,
        |f| &mut f.aps,
    );
    add(
        true,
        ("クリティカル率", "Critical Chance"),
        metrics.critical_chance,
        false,
        |f| &mut f.crit,
    );
    add(
        false,
        ("アーマー", "Armour"),
        metrics.armour,
        false,
        |f| &mut f.armour,
    );
    add(
        false,
        ("回避力", "Evasion"),
        metrics.evasion,
        false,
        |f| &mut f.evasion,
    );
    add(
        false,
        ("エナジーシールド", "Energy Shield"),
        metrics.energy_shield,
        false,
        |f| &mut f.energy_shield,
    );
    add(false, ("ウォード", "Ward"), metrics.ward, false, |f| {
        &mut f.ward
    });
    add(
        false,
        ("ブロック率", "Block"),
        metrics.block_chance,
        false,
        |f| &mut f.block,
    );
    rows
}
