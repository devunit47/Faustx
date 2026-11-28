use faustx_core::{EquipmentMetrics, Locale, ParsedItem, SavedEquipmentMetric};

use super::{HiddenModReason, ModBounds};

pub struct EquipmentRow {
    pub(super) metric: SavedEquipmentMetric,
    pub label: (&'static str, &'static str),
    pub value: Option<f64>,
    pub weapon: bool,
    pub enabled: bool,
    pub bounds: ModBounds,
    pub hidden: Option<HiddenModReason>,
    pub(super) key_mod_score: u8,
}

impl EquipmentRow {
    pub fn label(&self, locale: Locale) -> &'static str {
        match locale {
            Locale::Ja => self.label.0,
            Locale::En => self.label.1,
        }
    }

    fn new(
        metric: SavedEquipmentMetric,
        weapon: bool,
        label: (&'static str, &'static str),
        value: Option<f64>,
        key_mod_score: Option<u8>,
    ) -> Self {
        Self {
            metric,
            label,
            value,
            weapon,
            enabled: false,
            bounds: ModBounds::default(),
            hidden: key_mod_score
                .is_none()
                .then_some(HiddenModReason::RedundantMetric),
            key_mod_score: key_mod_score.unwrap_or_default(),
        }
    }
}

pub(super) fn equipment_rows(item: &ParsedItem) -> Vec<EquipmentRow> {
    equipment_rows_with(item, |_| false)
}

pub(super) fn equipment_rows_with(
    item: &ParsedItem,
    include: impl FnMut(SavedEquipmentMetric) -> bool,
) -> Vec<EquipmentRow> {
    use SavedEquipmentMetric as Metric;

    let metrics = item
        .metrics
        .clone()
        .or_else(|| EquipmentMetrics::from_item(item))
        .unwrap_or_default();
    let mut rows = Vec::new();
    let mut include = include;
    let mut add = |metric, weapon, label, value: Option<f64>, key_mod_score| {
        let value = value.filter(|value| value.is_finite() && *value > 0.0);
        if value.is_some() || include(metric) {
            rows.push(EquipmentRow::new(
                metric,
                weapon,
                label,
                value,
                key_mod_score,
            ));
        }
    };
    let no_damage = |dps: Option<f64>| dps.is_none_or(|value| value <= 0.0);
    let show_split_dps = |other_dps| {
        metrics.total_dps.is_none() || !no_damage(metrics.chaos_dps) || !no_damage(other_dps)
    };
    let manual = Some(0);
    add(
        Metric::Dps,
        true,
        ("合計 DPS", "Total DPS"),
        metrics.total_dps,
        Some(140),
    );
    add(
        Metric::Pdps,
        true,
        ("物理 DPS", "Physical DPS"),
        metrics.physical_dps,
        show_split_dps(metrics.elemental_dps).then_some(139),
    );
    add(
        Metric::Edps,
        true,
        ("元素 DPS", "Elemental DPS"),
        metrics.elemental_dps,
        show_split_dps(metrics.physical_dps).then_some(0),
    );
    add(
        Metric::Aps,
        true,
        ("秒間アタック回数", "Attacks per Second"),
        metrics.attacks_per_second,
        manual,
    );
    add(
        Metric::Crit,
        true,
        ("クリティカル率", "Critical Chance"),
        metrics.critical_chance,
        manual,
    );
    add(
        Metric::Armour,
        false,
        ("アーマー", "Armour"),
        metrics.armour,
        Some(defence_score(metrics.armour, 350.0)),
    );
    add(
        Metric::Evasion,
        false,
        ("回避力", "Evasion"),
        metrics.evasion,
        Some(defence_score(metrics.evasion, 350.0)),
    );
    add(
        Metric::EnergyShield,
        false,
        ("エナジーシールド", "Energy Shield"),
        metrics.energy_shield,
        Some(defence_score(metrics.energy_shield, 120.0)),
    );
    add(
        Metric::Ward,
        false,
        ("ウォード", "Ward"),
        metrics.ward,
        manual,
    );
    add(
        Metric::Block,
        false,
        ("ブロック率", "Block"),
        metrics.block_chance,
        manual,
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
