use std::collections::{BTreeMap, HashSet};

use faustx_data::CatalogView;
use serde_json::{Value, json};

use crate::TempleRoomPriority;
use crate::appraisal::AppraisalRows;
use crate::model::{
    AutoBoundMode, FracturedFilter, GameVersion, ItemRarity, ParsedItem, PseudoStat, RangeFilter,
    StatFilter, TradeQuery,
};

use super::QueryOptions;

/// Combines selected rows that share the same set of trade stat IDs.
#[derive(Debug, Default)]
pub struct StatBounds {
    min: f64,
    max: f64,
    has_min: bool,
    has_max: bool,
}

impl StatBounds {
    /// Converts a row to API bounds before adding its contribution.
    pub fn add(&mut self, min: Option<f64>, max: Option<f64>, roll: Option<f64>, negated: bool) {
        let (min, max, roll) = if negated {
            (
                max.map(|value| -value),
                min.map(|value| -value),
                roll.map(|value| -value),
            )
        } else {
            (min, max, roll)
        };
        // When another row supplies a bound, this row contributes its copied roll
        // to that side. Clamp the fallback to any bound supplied by this row.
        let roll = roll.map(|roll| {
            let roll = min.map_or(roll, |min| roll.max(min));
            max.map_or(roll, |max| roll.min(max))
        });
        self.min += min.or(roll).or(max).unwrap_or_default();
        self.max += max.or(roll).or(min).unwrap_or_default();
        self.has_min |= min.is_some();
        self.has_max |= max.is_some();
    }

    #[must_use]
    pub fn into_filter(self, stat_id: String) -> StatFilter {
        let range = self.range();
        StatFilter {
            stat_id,
            alternate_stat_ids: Vec::new(),
            min: range.min,
            max: range.max,
        }
    }

    #[must_use]
    pub fn range(self) -> RangeFilter {
        RangeFilter {
            min: (self.has_min && self.min.is_finite()).then_some(self.min),
            max: (self.has_max && self.max.is_finite()).then_some(self.max),
        }
    }
}

#[derive(Default)]
struct StatGroup {
    automatic: StatBounds,
    with_overrides: StatBounds,
    has_override: bool,
}

impl StatGroup {
    fn add_override(
        &mut self,
        bounds: RangeFilter,
        roll: Option<f64>,
        margin: f64,
        negated: bool,
        mode: AutoBoundMode,
    ) {
        self.has_override |= !bounds.is_empty();
        self.with_overrides.add(
            bounds.effective_min(roll, margin, negated, mode),
            bounds.effective_max(roll, margin, mode),
            roll,
            negated,
        );
    }
}

fn selected_modifier(
    matched_ids: &[&str],
    room: Option<TempleRoomPriority>,
    rarity: ItemRarity,
    options: &QueryOptions,
    explicit_rows: bool,
) -> bool {
    !matched_ids.is_empty()
        && room != Some(TempleRoomPriority::Excluded)
        && (explicit_rows
            || options.selected_stat_ids.as_ref().map_or_else(
                || {
                    room.map_or(
                        matches!(rarity, ItemRarity::Magic | ItemRarity::Rare)
                            || matched_ids.iter().any(|id| {
                                id.starts_with(crate::ParsedModifier::MAGE_LEGACY_PREFIX)
                            }),
                        |room| room == TempleRoomPriority::Selected,
                    )
                },
                |ids| ids.iter().any(|id| matched_ids.contains(&id.as_str())),
            ))
}

pub(crate) fn collect_stats(
    item: &ParsedItem,
    options: &QueryOptions,
    rows: Option<&AppraisalRows>,
) -> Vec<StatFilter> {
    let margin = if options.min_margin.is_finite() {
        options.min_margin.clamp(0.0, 1.0)
    } else {
        QueryOptions::default().min_margin
    };
    let mut selected: BTreeMap<Vec<&str>, StatGroup> = BTreeMap::new();
    let mut selected_ids = HashSet::new();
    let has_overrides = rows.is_some_and(|rows| {
        rows.modifiers
            .iter()
            .chain(&rows.pseudos)
            .flatten()
            .any(|bounds| !bounds.is_empty())
    });
    for (index, modifier) in item.modifiers.iter().enumerate() {
        let bounds = rows.and_then(|rows| rows.modifier(index));
        if rows.is_some() && bounds.is_none() {
            continue;
        }
        let matched_ids = modifier.matched_stat_ids();
        let room = modifier.temple_room_priority();
        if !selected_modifier(&matched_ids, room, item.rarity, options, rows.is_some()) {
            continue;
        }
        if rows.is_some()
            && !item.pseudos.is_empty()
            && let Some(id) = modifier
                .stat_id
                .as_ref()
                .or(modifier.ambiguous_stat_ids.first())
        {
            selected_ids.insert(id.as_str());
        }
        let roll = modifier.trade_value();
        let mode = modifier.auto_bound_mode();
        let group = selected.entry(matched_ids).or_default();
        group.automatic.add(
            roll.and_then(|value| mode.automatic_min(value, margin)),
            roll.and_then(|value| mode.automatic_max(value, margin)),
            roll,
            modifier.negated,
        );
        if room.is_none()
            && has_overrides
            && let Some(bounds) = bounds
        {
            let bounds = if modifier.mage_legacy_id().is_some() || modifier.presence_only() {
                RangeFilter::default()
            } else {
                bounds
            };
            group.add_override(bounds, roll, options.min_margin, modifier.negated, mode);
        }
    }
    for (index, pseudo) in item.pseudos.iter().enumerate() {
        if rows.is_some_and(|rows| rows.pseudo(index).is_some()) {
            selected_ids.insert(pseudo.stat_id.as_str());
        }
    }
    for (index, pseudo) in item.pseudos.iter().enumerate() {
        let id = pseudo.stat_id.as_str();
        let enabled = if rows.is_some() {
            selected_ids.contains(id)
        } else {
            options
                .selected_stat_ids
                .as_ref()
                .is_some_and(|ids| ids.contains(&pseudo.stat_id))
        };
        if !enabled {
            continue;
        }
        let group = selected.entry(vec![id]).or_default();
        let mode = pseudo.auto_bound_mode();
        let roll = Some(pseudo.value);
        // For an unedited filter the last pseudo with the same ID takes precedence.
        group.automatic = StatBounds::default();
        group
            .automatic
            .add(mode.automatic_min(pseudo.value, margin), None, roll, false);
        if has_overrides && let Some(bounds) = rows.and_then(|rows| rows.pseudo(index)) {
            group.add_override(bounds, roll, options.min_margin, false, mode);
        }
    }
    selected
        .into_iter()
        .filter_map(|(ids, group)| {
            let (first, rest) = ids.split_first()?;
            let bounds = if group.has_override {
                group.with_overrides
            } else {
                group.automatic
            };
            let mut filter = bounds.into_filter((*first).to_owned());
            filter.alternate_stat_ids = rest.iter().copied().map(str::to_owned).collect();
            Some(filter)
        })
        .collect()
}

impl TradeQuery {
    pub(super) fn stat_groups(&self, catalog: &dyn CatalogView) -> Vec<Value> {
        let explicit_ids = self.matching_explicit_ids(catalog);
        let resolve_id = |id| {
            self.explicit_variant(id)
                .and_then(|explicit| explicit_ids.get(&explicit))
                .map_or(id, String::as_str)
        };
        let mut and_filters = Vec::new();
        let mut groups = vec![Value::Null];
        for stat in &self.stats {
            let mut ids: Vec<_> = std::iter::once(stat.stat_id.as_str())
                .chain(stat.alternate_stat_ids.iter().map(String::as_str))
                .map(resolve_id)
                .collect();
            ids.sort_unstable();
            ids.dedup();
            let filter = |id| stat_payload(id, stat);
            if let [id] = ids.as_slice()
                && (stat.alternate_stat_ids.is_empty() || explicit_ids.contains(*id))
            {
                let next = filter(id);
                if explicit_ids.contains(*id)
                    && let Some(current) = and_filters
                        .iter_mut()
                        .find(|entry: &&mut Value| entry["id"].as_str() == Some(id))
                {
                    intersect_stat_bounds(current, &next);
                } else {
                    and_filters.push(next);
                }
            } else {
                let mapped = ids.iter().any(|id| explicit_ids.contains(*id));
                let filters: Vec<_> = ids.into_iter().map(filter).collect();
                let group = json!({ "type": "count", "value": { "min": 1 }, "filters": filters });
                if !mapped || !groups.contains(&group) {
                    groups.push(group);
                }
            }
        }
        for (id, min) in [
            (
                "pseudo.pseudo_number_of_empty_prefix_mods",
                self.min_empty_prefixes,
            ),
            (
                "pseudo.pseudo_number_of_empty_suffix_mods",
                self.min_empty_suffixes,
            ),
        ] {
            if let Some(min) = min
                && !self.stats.iter().any(|stat| stat.stat_id == id)
            {
                and_filters.push(json!({ "id": id, "value": { "min": min } }));
            }
        }
        groups[0] = json!({ "type": "and", "filters": and_filters });
        if !self.excluded_stats.is_empty() {
            let mut seen = HashSet::new();
            let filters: Vec<_> = self
                .excluded_stats
                .iter()
                .filter(|id| seen.insert(*id))
                .map(|id| json!({ "id": id }))
                .collect();
            groups.push(json!({ "type": "not", "filters": filters }));
        }
        groups
    }

    fn explicit_variant(&self, id: &str) -> Option<String> {
        if self.game != GameVersion::Poe2 {
            return None;
        }
        let (kind, hash) = id.split_once(".stat_")?;
        match kind {
            "fractured" if self.fractured == FracturedFilter::Yes => None,
            "fractured" | "desecrated" | "crafted" => Some(format!("explicit.stat_{hash}")),
            _ => None,
        }
    }

    fn matching_explicit_ids(&self, catalog: &dyn CatalogView) -> HashSet<String> {
        let mut pending: HashSet<_> = self
            .stats
            .iter()
            .flat_map(|stat| std::iter::once(&stat.stat_id).chain(&stat.alternate_stat_ids))
            .filter_map(|id| self.explicit_variant(id))
            .collect();
        let mut found = HashSet::new();
        if !pending.is_empty() {
            for stat in catalog.stats().filter(|stat| stat.game == self.game) {
                if let Some(id) = pending.take(stat.stat_id) {
                    found.insert(id);
                    if pending.is_empty() {
                        break;
                    }
                }
            }
        }
        found
    }
}

fn intersect_stat_bounds(current: &mut Value, next: &Value) {
    for (bound, stricter) in [("min", f64::max as fn(f64, f64) -> f64), ("max", f64::min)] {
        if let Some(next) = next["value"][bound].as_f64() {
            let value = current["value"][bound]
                .as_f64()
                .map_or(next, |current| stricter(current, next));
            current["value"][bound] = json!(value);
        }
    }
}

fn stat_payload(id: &str, stat: &StatFilter) -> Value {
    let id = if id == PseudoStat::MAP_MORE_DIVINATION_CARDS {
        PseudoStat::OFFICIAL_MAP_MORE_CARDS
    } else {
        id
    };
    let mut filter = json!({ "id": id });
    if TempleRoomPriority::from_stat_id(id).is_some() {
        return filter;
    }
    if let Some(min) = stat.min.filter(|value| value.is_finite()) {
        filter["value"]["min"] = json!(min);
    }
    if let Some(max) = stat.max.filter(|value| value.is_finite()) {
        filter["value"]["max"] = json!(max);
    }
    filter
}
