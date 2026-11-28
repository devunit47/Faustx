use std::collections::BTreeMap;

use faustx_data::normalize;
use serde::{Deserialize, Serialize};

use crate::{EquipmentMetrics, LocalizedText, ParsedItem};

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ItemComparison {
    pub metrics: Vec<MetricDelta>,
    pub stats: Vec<StatDelta>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct MetricDelta {
    pub metric: String,
    pub baseline: Option<f64>,
    pub candidate: Option<f64>,
    pub delta: Option<f64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct StatDelta {
    pub stat_id: String,
    pub label: LocalizedText,
    pub baseline_value: Option<f64>,
    pub candidate_value: Option<f64>,
    pub delta: f64,
}

#[must_use]
pub fn compare_items(baseline: &ParsedItem, candidate: &ParsedItem) -> ItemComparison {
    let metrics = equipment_deltas(baseline, candidate);
    let mut stats = BTreeMap::new();
    for (side, item) in [baseline, candidate].into_iter().enumerate() {
        for modifier in &item.modifiers {
            let ids = modifier.matched_stat_ids();
            if !ids.is_empty() {
                let value = modifier.values.iter().sum();
                add_stat(&mut stats, side, &ids, value, || {
                    modifier.matched_template.clone().unwrap_or_else(|| {
                        LocalizedText::new(&modifier.raw_text, &modifier.raw_text)
                    })
                });
            }
        }
        for pseudo in &item.pseudos {
            add_stat(&mut stats, side, &[&pseudo.stat_id], pseudo.value, || {
                pseudo.label.clone()
            });
        }
    }
    let stats = stats
        .into_iter()
        .filter_map(|(ids, (label, [baseline_value, candidate_value]))| {
            let delta = candidate_value.unwrap_or_default() - baseline_value.unwrap_or_default();
            delta.is_finite().then_some(StatDelta {
                stat_id: ids.into_iter().next()?,
                label,
                baseline_value,
                candidate_value,
                delta,
            })
        })
        .collect();
    ItemComparison { metrics, stats }
}

fn add_stat(
    stats: &mut BTreeMap<Vec<String>, (LocalizedText, [Option<f64>; 2])>,
    side: usize,
    ids: &[&str],
    value: f64,
    label: impl FnOnce() -> LocalizedText,
) {
    let values = &mut stats
        .entry(ids.iter().map(|id| normalize(id)).collect())
        .or_insert_with(|| (label(), [None; 2]))
        .1;
    values[side] = Some(values[side].unwrap_or_default() + value);
}

fn equipment_deltas(baseline: &ParsedItem, candidate: &ParsedItem) -> Vec<MetricDelta> {
    let values = |item: &ParsedItem| {
        let metrics = item
            .metrics
            .clone()
            .or_else(|| EquipmentMetrics::from_item(item))
            .unwrap_or_default();
        let q20 = |estimated, actual| {
            if item.quality == Some(20) {
                actual
            } else {
                estimated
            }
        };
        [
            metrics.physical_dps,
            metrics.total_dps,
            q20(metrics.physical_dps_at_q20, metrics.physical_dps),
            q20(metrics.total_dps_at_q20, metrics.total_dps),
            metrics.armour,
            metrics.evasion,
            metrics.energy_shield,
            metrics.ward,
            q20(metrics.armour_at_q20, metrics.armour),
            q20(metrics.evasion_at_q20, metrics.evasion),
            q20(metrics.energy_shield_at_q20, metrics.energy_shield),
            q20(metrics.ward_at_q20, metrics.ward),
        ]
    };
    [
        "physical_dps",
        "total_dps",
        "physical_dps_at_q20",
        "total_dps_at_q20",
        "armour",
        "evasion",
        "energy_shield",
        "ward",
        "armour_at_q20",
        "evasion_at_q20",
        "energy_shield_at_q20",
        "ward_at_q20",
    ]
    .into_iter()
    .zip(values(baseline).into_iter().zip(values(candidate)))
    .filter(|(_, (baseline, candidate))| baseline.is_some() || candidate.is_some())
    .map(|(metric, (baseline, candidate))| MetricDelta {
        metric: metric.to_owned(),
        baseline,
        candidate,
        delta: baseline.zip(candidate).map(|(from, to)| to - from),
    })
    .collect()
}
