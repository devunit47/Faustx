use faustx_core::{EquipmentFilters, EquipmentMetrics, Locale, ParsedItem, RangeFilter};

use super::{HiddenModReason, ModBounds};

pub struct EquipmentRow {
    pub label: (&'static str, &'static str),
    pub value: f64,
    pub weapon: bool,
    pub enabled: bool,
    pub bounds: ModBounds,
    pub hidden: Option<HiddenModReason>,
    pub(super) key_mod_score: u8,
    pub filter: fn(&mut EquipmentFilters) -> &mut RangeFilter,
}

impl EquipmentRow {
    pub fn label(&self, locale: Locale) -> &'static str {
        match locale {
            Locale::Ja => self.label.0,
            Locale::En => self.label.1,
        }
    }

    fn new(
        weapon: bool,
        label: (&'static str, &'static str),
        value: f64,
        key_mod_score: Option<u8>,
        filter: fn(&mut EquipmentFilters) -> &mut RangeFilter,
    ) -> Self {
        Self {
            label,
            value,
            weapon,
            enabled: false,
            bounds: ModBounds::default(),
            hidden: key_mod_score
                .is_none()
                .then_some(HiddenModReason::RedundantMetric),
            key_mod_score: key_mod_score.unwrap_or_default(),
            filter,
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
                   key_mod_score,
                   filter: fn(&mut EquipmentFilters) -> &mut RangeFilter| {
        if let Some(value) = value.filter(|value| value.is_finite() && *value > 0.0) {
            rows.push(EquipmentRow::new(
                weapon,
                label,
                value,
                key_mod_score,
                filter,
            ));
        }
    };
    let no_damage = |dps: Option<f64>| dps.is_none_or(|value| value <= 0.0);
    let show_split_dps = |other_dps| {
        metrics.total_dps.is_none() || !no_damage(metrics.chaos_dps) || !no_damage(other_dps)
    };
    let manual = Some(0);
    add(
        true,
        ("合計 DPS", "Total DPS"),
        metrics.total_dps,
        Some(140),
        |f| &mut f.dps,
    );
    add(
        true,
        ("物理 DPS", "Physical DPS"),
        metrics.physical_dps,
        show_split_dps(metrics.elemental_dps).then_some(139),
        |f| &mut f.pdps,
    );
    add(
        true,
        ("元素 DPS", "Elemental DPS"),
        metrics.elemental_dps,
        show_split_dps(metrics.physical_dps).then_some(0),
        |f| &mut f.edps,
    );
    add(
        true,
        ("秒間アタック回数", "Attacks per Second"),
        metrics.attacks_per_second,
        manual,
        |f| &mut f.aps,
    );
    add(
        true,
        ("クリティカル率", "Critical Chance"),
        metrics.critical_chance,
        manual,
        |f| &mut f.crit,
    );
    add(
        false,
        ("アーマー", "Armour"),
        metrics.armour,
        Some(defence_score(metrics.armour, 350.0)),
        |f| &mut f.armour,
    );
    add(
        false,
        ("回避力", "Evasion"),
        metrics.evasion,
        Some(defence_score(metrics.evasion, 350.0)),
        |f| &mut f.evasion,
    );
    add(
        false,
        ("エナジーシールド", "Energy Shield"),
        metrics.energy_shield,
        Some(defence_score(metrics.energy_shield, 120.0)),
        |f| &mut f.energy_shield,
    );
    add(false, ("ウォード", "Ward"), metrics.ward, manual, |f| {
        &mut f.ward
    });
    add(
        false,
        ("ブロック率", "Block"),
        metrics.block_chance,
        manual,
        |f| &mut f.block,
    );
    rows
}

fn defence_score(value: Option<f64>, threshold: f64) -> u8 {
    let value = value.unwrap_or_default();
    if value >= threshold * 2.0 {
        72
    } else if value >= threshold {
        56
    } else {
        0
    }
}
