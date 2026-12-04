use faustx_core::{SavedAppraisal, SavedAppraisalPreset, SavedEquipmentFilter};
use faustx_data::CatalogView;

use super::{ItemSelection, MinimumFilter, ModSelectionSource, equipment::equipment_rows_with};

impl ItemSelection {
    pub(super) fn snapshot(&self) -> SavedAppraisal {
        SavedAppraisal {
            item: self.item.clone(),
            mods: self.mods.clone(),
            mod_bounds: self.mod_bounds.clone(),
            pseudos: self.pseudos.clone(),
            pseudo_bounds: self.pseudo_bounds.clone(),
            equipment: self
                .equipment
                .iter()
                .map(|row| {
                    (
                        row.metric,
                        SavedEquipmentFilter {
                            enabled: row.enabled,
                            bounds: row.bounds,
                        },
                    )
                })
                .collect(),
            margin: self.margin,
            options: self.options.clone(),
            scope_base: self.scope_base(),
            preset: SavedAppraisalPreset::Finished,
            influences: self.influences.clone(),
            price_currency: self.price_currency.clone(),
            price_range_texts: self.price_range_texts.clone(),
            minimum_texts: MinimumFilter::ALL
                .into_iter()
                .filter_map(|filter| {
                    Some((
                        filter.key().to_owned(),
                        self.minimum_text(filter)?.to_owned(),
                    ))
                })
                .collect(),
            show_hidden_mods: self.show_hidden_mods,
            conditions_collapsed: self.conditions_collapsed,
            query_shape: self.query_shape.clone(),
        }
    }

    pub(super) fn from_snapshot(
        mut snapshot: SavedAppraisal,
        catalog: Option<&dyn CatalogView>,
    ) -> Self {
        let mut selection = Self::new(snapshot.item, catalog);
        for (selected, saved) in selection.mods.iter_mut().zip(snapshot.mods) {
            *selected = saved;
        }
        for (bounds, saved) in selection.mod_bounds.iter_mut().zip(snapshot.mod_bounds) {
            *bounds = saved;
        }
        for (selected, saved) in selection.pseudos.iter_mut().zip(snapshot.pseudos) {
            *selected = saved;
        }
        for (bounds, saved) in selection
            .pseudo_bounds
            .iter_mut()
            .zip(snapshot.pseudo_bounds)
        {
            *bounds = saved;
        }
        for (enabled, saved) in selection.influences.iter_mut().zip(snapshot.influences) {
            *enabled = saved;
        }
        if snapshot.query_shape.is_some() {
            selection.equipment = equipment_rows_with(&selection.item, |metric| {
                snapshot.equipment.contains_key(&metric)
            });
        }
        for row in &mut selection.equipment {
            if let Some(saved) = snapshot.equipment.get(&row.metric) {
                row.enabled = saved.enabled;
                row.bounds = saved.bounds;
            }
        }
        selection.margin = snapshot.margin;
        selection.options = snapshot.options;
        selection.set_scope_base(snapshot.scope_base);
        selection.price_currency = snapshot.price_currency;
        selection.price_range_texts = snapshot.price_range_texts;
        selection.minimum_texts = MinimumFilter::ALL.map(|filter| {
            snapshot
                .minimum_texts
                .remove(filter.key())
                .or_else(|| match filter {
                    MinimumFilter::AreaLevel | MinimumFilter::StoredExperience => {
                        filter.initial_text(&selection.item)
                    }
                    _ => None,
                })
        });
        selection.show_hidden_mods = snapshot.show_hidden_mods;
        selection.conditions_collapsed = snapshot.conditions_collapsed;
        selection.mod_selection_source = ModSelectionSource::Edited;
        selection.query_shape = snapshot.query_shape;
        if snapshot.preset == SavedAppraisalPreset::BaseItem {
            // The legacy preset ignored checked rows. Restore them unchecked so
            // the user can edit the conditions directly in the current UI.
            selection.set_all_filters(false);
            if let Some(shape) = &mut selection.query_shape
                && shape.preset == SavedAppraisalPreset::BaseItem
            {
                shape.preset = SavedAppraisalPreset::Finished;
            }
        }
        selection
    }
}
