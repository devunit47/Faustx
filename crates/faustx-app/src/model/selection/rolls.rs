use faustx_core::{AutoBoundMode, RangeFilter};

use super::{super::RollRange, ItemSelection, ModBounds, ModRow, ModSelectionSource, parse_bound};

impl RollRange {
    pub fn ratio(self, value: f64) -> f64 {
        (value.clamp(self.min, self.max) - self.min) / (self.max - self.min)
    }

    pub(in crate::model) fn value_at(self, ratio: f64) -> f64 {
        if ratio <= 0. {
            return self.min;
        }
        if ratio >= 1. {
            return self.max;
        }
        let value = (self.max - self.min).mul_add(ratio, self.min);
        let scale = self.tick_scale();
        let rounded = if value.fract() == 0. {
            value
        } else {
            (value * scale).round() / scale
        };
        rounded.clamp(self.min, self.max) + 0.
    }

    fn tick_scale(self) -> f64 {
        if self.min.fract() == 0. && self.max.fract() == 0. {
            1.
        } else {
            10.
        }
    }
}

impl ItemSelection {
    pub fn bounds(&self, row: ModRow) -> ModBounds {
        match row {
            ModRow::Modifier(index) => self.mod_bounds[index],
            ModRow::Pseudo(index) => self.pseudo_bounds[index],
            ModRow::Equipment(index) => self.equipment[index].bounds,
        }
    }

    pub fn roll_range(&self, row: ModRow) -> Option<RollRange> {
        let ModRow::Modifier(index) = row else {
            return None;
        };
        let modifier = self.item.modifiers.get(index)?;
        let [current] = modifier.values.as_slice() else {
            return None;
        };
        let (min, max) = (modifier.roll_min?, modifier.roll_max?);
        (modifier.is_matched() && current.is_finite() && max > min && (max - min).is_finite())
            .then_some(RollRange {
                min,
                max,
                current: *current,
            })
    }

    pub fn margin_fraction(&self) -> f64 {
        f64::from(self.margin) / 100.0
    }

    pub fn row_auto_bound_mode(&self, row: ModRow) -> AutoBoundMode {
        match row {
            ModRow::Modifier(index) => self.item.modifiers[index].auto_bound_mode(),
            ModRow::Pseudo(index) => self.item.pseudos[index].auto_bound_mode(),
            ModRow::Equipment(_) => AutoBoundMode::MinWithMargin,
        }
    }

    pub fn roll_search_min(&self, row: ModRow, range: RollRange) -> f64 {
        let (_, negated) = self.row_roll(row);
        self.bounds(row)
            .effective_min(
                Some(range.current),
                self.margin_fraction(),
                negated,
                self.row_auto_bound_mode(row),
            )
            .unwrap_or(range.min)
    }

    pub fn roll_search_max(&self, row: ModRow, range: RollRange) -> f64 {
        self.bounds(row)
            .effective_max(
                Some(range.current),
                self.margin_fraction(),
                self.row_auto_bound_mode(row),
            )
            .unwrap_or(range.max)
    }

    /// Moves the displayed bound on the automatic side of the filter.
    pub fn set_roll_bound(&mut self, row: ModRow, ratio: Option<f64>) -> bool {
        let Some(range) = self.roll_range(row) else {
            return false;
        };
        if self.conditions_collapsed || !self.is_row_visible(row) {
            return false;
        }
        let mut bounds = self.bounds(row);
        let uses_max = self.row_auto_bound_mode(row).uses_max();
        let value = if let Some(ratio) = ratio {
            if !ratio.is_finite() {
                return false;
            }
            let value = range.value_at(ratio);
            if uses_max {
                if bounds.min.is_some_and(|min| min > range.max) {
                    return false;
                }
                Some(bounds.min.filter(|&min| min > value).map_or(value, |min| {
                    let scale = range.tick_scale();
                    if min.fract() == 0. {
                        min
                    } else {
                        ((min * scale).ceil() / scale).min(range.max) + 0.
                    }
                }))
            } else {
                if bounds.max.is_some_and(|max| max < range.min) {
                    return false;
                }
                let limit = bounds.max.filter(|&max| max < value);
                Some(limit.map_or(value, |max| {
                    let scale = range.tick_scale();
                    if max.fract() == 0. {
                        max
                    } else {
                        ((max * scale).floor() / scale).max(range.min) + 0.
                    }
                }))
            }
        } else {
            None
        };
        let bound = if uses_max {
            &mut bounds.max
        } else {
            &mut bounds.min
        };
        if value == *bound && (value.is_none() || self.row_selected(row)) {
            return false;
        }
        *bound = value;
        let keep_unchecked = value.is_none() && !self.row_selected(row);
        let updated = self.set_bounds(row, bounds);
        if updated && keep_unchecked {
            self.set_row_selected(row, false);
        }
        updated
    }

    pub fn set_bounds(&mut self, row: ModRow, bounds: ModBounds) -> bool {
        if self.is_temple_room(row)
            || !(RangeFilter {
                min: bounds.min,
                max: bounds.max,
            })
            .is_valid()
        {
            return false;
        }
        let (stored, selected) = match row {
            ModRow::Modifier(index) => {
                if !self.item.modifiers[index].is_matched() {
                    return false;
                }
                (&mut self.mod_bounds[index], &mut self.mods[index])
            }
            ModRow::Pseudo(index) => (&mut self.pseudo_bounds[index], &mut self.pseudos[index]),
            ModRow::Equipment(index) => {
                let row = &mut self.equipment[index];
                (&mut row.bounds, &mut row.enabled)
            }
        };
        self.mod_selection_source = ModSelectionSource::Edited;
        *stored = bounds;
        if bounds != ModBounds::default() {
            *selected = true;
        }
        true
    }

    pub fn edit_bounds(&mut self, row: ModRow, min: &str, max: &str) -> bool {
        let (Ok(min), Ok(max)) = (parse_bound(min), parse_bound(max)) else {
            return false;
        };
        self.set_bounds(row, ModBounds { min, max })
    }
}
