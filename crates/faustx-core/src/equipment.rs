use faustx_data::normalize;
use serde::{Deserialize, Serialize};

use crate::model::{ItemRarity, ParsedItem};
use crate::modifier::take_decimal;

/// Values from an item's displayed properties. Q20 values estimate the effect of
/// changing the item's quality to 20%, holding its other modifiers constant.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct EquipmentMetrics {
    pub physical_dps: Option<f64>,
    pub elemental_dps: Option<f64>,
    pub chaos_dps: Option<f64>,
    pub total_dps: Option<f64>,
    pub physical_dps_at_q20: Option<f64>,
    pub total_dps_at_q20: Option<f64>,
    pub critical_chance: Option<f64>,
    #[serde(default)]
    pub attacks_per_second: Option<f64>,
    #[serde(default)]
    pub block_chance: Option<f64>,
    pub armour: Option<f64>,
    pub evasion: Option<f64>,
    pub energy_shield: Option<f64>,
    pub ward: Option<f64>,
    pub armour_at_q20: Option<f64>,
    pub evasion_at_q20: Option<f64>,
    pub energy_shield_at_q20: Option<f64>,
    pub ward_at_q20: Option<f64>,
}

impl EquipmentMetrics {
    #[must_use]
    pub fn from_item(item: &ParsedItem) -> Option<Self> {
        if matches!(
            item.rarity,
            ItemRarity::Gem | ItemRarity::Currency | ItemRarity::DivinationCard | ItemRarity::Quest
        ) {
            return None;
        }
        let quality = item.quality.unwrap_or_default();
        // These are displayed values, so the current quality is already included.
        // The augmented tag also marks unrelated local modifiers.
        let q20 = (quality < 20).then(|| 120.0 / (100.0 + f64::from(quality)));
        let property = |key| item.properties.get(key).map(|value| normalize(value));
        let scalar = |key, unit| {
            let value = property(key)?;
            let (number, rest) = take_decimal(strip_annotation(&value))?;
            (number >= 0.0 && rest.trim() == unit).then_some(number)
        };
        let aps = scalar("attacks_per_second", "").filter(|aps| *aps > 0.0);
        let dps = |key| {
            let value = property(key)?;
            finite(average_damage(strip_annotation(&value))? * aps?)
        };
        let physical_dps = dps("physical_damage");
        let elemental_dps = dps("elemental_damage").or_else(|| {
            sum_dps([
                dps("fire_damage"),
                dps("cold_damage"),
                dps("lightning_damage"),
            ])
        });
        let chaos_dps = dps("chaos_damage");
        let total_dps = sum_dps([physical_dps, elemental_dps, chaos_dps]);
        let physical_dps_at_q20 = physical_dps.zip(q20).and_then(|(dps, q20)| {
            (!quality_redirected(item, "physical damage", "物理ダメージ"))
                .then(|| finite(dps * q20))
                .flatten()
        });
        let total_dps_at_q20 = physical_dps_at_q20
            .and_then(|physical| sum_dps([Some(physical), elemental_dps, chaos_dps]));
        let armour = scalar("armour", "");
        let evasion = scalar("evasion", "");
        let energy_shield = scalar("energy_shield", "");
        let ward = scalar("ward", "");
        let defence_q20 = q20.filter(|_| !quality_redirected(item, "defences", "防御"));
        let estimate = |value: Option<f64>| {
            value
                .zip(defence_q20)
                .and_then(|(value, q20)| finite((value * q20).round()))
        };
        let critical_chance = scalar("critical_chance", "%");
        let block_chance = scalar("block_chance", "%");
        (total_dps.is_some()
            || aps.is_some()
            || critical_chance.is_some()
            || block_chance.is_some()
            || [armour, evasion, energy_shield, ward]
                .iter()
                .any(Option::is_some))
        .then(|| Self {
            physical_dps,
            elemental_dps,
            chaos_dps,
            total_dps,
            physical_dps_at_q20,
            total_dps_at_q20,
            critical_chance,
            attacks_per_second: aps,
            block_chance,
            armour,
            evasion,
            energy_shield,
            ward,
            armour_at_q20: estimate(armour),
            evasion_at_q20: estimate(evasion),
            energy_shield_at_q20: estimate(energy_shield),
            ward_at_q20: estimate(ward),
        })
    }
}

fn finite(value: f64) -> Option<f64> {
    value.is_finite().then_some(value)
}

fn strip_annotation(value: &str) -> &str {
    value
        .strip_suffix("(augmented)")
        .or_else(|| value.strip_suffix("(増加済み)"))
        .or_else(|| value.strip_suffix("(増加済)"))
        .unwrap_or(value)
        .trim_end()
}

fn average_damage(value: &str) -> Option<f64> {
    let mut total = 0.0;
    for range in value.split([',', '、']) {
        let (min, rest) = take_decimal(range.trim())?;
        let (max, rest) = take_decimal(
            rest.trim_start()
                .strip_prefix(['-', '–', '−', '〜', '～', '~'])?
                .trim_start(),
        )?;
        let suffix = strip_annotation(rest.trim());
        if min < 0.0
            || max < min
            || !matches!(
                suffix,
                "" | "(fire)" | "(cold)" | "(lightning)" | "(chaos)" | "(physical)"
            )
        {
            return None;
        }
        total += min * 0.5 + max * 0.5;
    }
    finite(total)
}

fn sum_dps(values: [Option<f64>; 3]) -> Option<f64> {
    values
        .iter()
        .any(Option::is_some)
        .then(|| finite(values.into_iter().flatten().sum()))
        .flatten()
}

fn quality_redirected(item: &ParsedItem, en: &str, ja: &str) -> bool {
    item.modifiers.iter().any(|row| {
        let text = normalize(&row.raw_text);
        text.contains("quality does not increase") && text.contains(en)
            || text.contains("品質")
                && text.contains(ja)
                && (text.contains("増加させない") || text.contains("増加しない"))
    })
}
