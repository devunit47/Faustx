use faustx_data::{CatalogView, LocalizedText, StatKind, normalize};

use crate::{GameVersion, Locale, ParsedItem, ParsedModifier};

use super::{ClipboardLine, sections::field};

const ROOM_PREFIX: &str = "pseudo.pseudo_temple_";

pub(super) fn chronicle_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("Chronicle of Atzoatl")
        || matches!(
            name,
            "アトゾアトルの年代記"
                | "アッツォアトルの年代記"
                | "アトゾアトルの歴史書"
                | "アッツォアトルの歴史書"
        )
}

impl ParsedItem {
    #[must_use]
    pub fn is_atzoatl_chronicle(&self) -> bool {
        self.game == GameVersion::Poe1
            && (chronicle_name(&self.name) || chronicle_name(&self.base_type))
    }

    #[must_use]
    pub fn chronicle_area_level_minimum(&self) -> Option<u32> {
        if !self.is_atzoatl_chronicle() {
            return None;
        }
        let level: u32 = self.properties.get("area_level")?.parse().ok()?;
        [84, 80, 78, 75, 73, 68, 1]
            .into_iter()
            .find(|&bracket| bracket <= level)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TempleRoomPriority {
    Selected,
    Visible,
    Hidden,
    Excluded,
}

impl TempleRoomPriority {
    #[must_use]
    pub fn from_stat_id(id: &str) -> Option<Self> {
        let room = id.strip_prefix(ROOM_PREFIX)?;
        Some(match room {
            "apex" | "queens_chambers_3" | "corruption_room_3" | "gem_room_3"
            | "sacrifice_room_3" | "currency_vault_3" | "cartography_room_3" => Self::Selected,
            "currency_vault_1" | "cartography_room_1" | "legion_1" | "chests_2"
            | "breeding_room_2" | "workshop_2" | "torment_2" | "strongbox_2" | "trinket_room_2"
            | "breach_room_2" | "storm_room_3" | "armour_room_3" | "weapon_room_3"
            | "poison_room_3" | "boss_minions_3" | "trap_room_3" | "boss_fire_3"
            | "boss_lightning_3" | "healing_room_3" => Self::Hidden,
            "banquet_hall" | "antechamber" | "passageways" | "cloister" | "tunnels" | "cellar"
            | "chasm_room" | "halls" | "tombs" | "the_pits" | "chests_1" | "breeding_room_1"
            | "workshop_1" | "torment_1" | "strongbox_1" | "trinket_room_1" | "breach_room_1" => {
                Self::Excluded
            }
            _ => match room.rsplit_once('_') {
                Some(
                    ("empowering_room" | "explosives_room", "1" | "2" | "3")
                    | (
                        "corruption_room" | "gem_room" | "sacrifice_room" | "storm_room"
                        | "armour_room" | "weapon_room" | "poison_room" | "boss_minions"
                        | "trap_room" | "boss_fire" | "boss_lightning" | "healing_room",
                        "1" | "2",
                    ),
                ) => Self::Excluded,
                _ => Self::Visible,
            },
        })
    }
}

impl ParsedModifier {
    #[must_use]
    pub fn temple_room_priority(&self) -> Option<TempleRoomPriority> {
        TempleRoomPriority::from_stat_id(self.stat_id.as_deref()?)
    }
}

fn room_heading(label: &str) -> bool {
    matches!(
        label,
        "開放された部屋"
            | "塞がれた部屋"
            | "Open Rooms"
            | "Opened Rooms"
            | "Obstructed Rooms"
            | "Blocked Rooms"
    )
}

pub(crate) fn room_label(template: &str) -> &str {
    field(template).map_or(template, |(_, room)| room)
}

fn alias(room: &str) -> Option<&'static str> {
    Some(match room {
        "創造の揺りかご(ティア1)" => "queens_chambers_1",
        "アノマリー研究ラボ(ティア1)" => "breach_room_1",
        "創造の揺りかご(ティア2)" => "queens_chambers_2",
        "武器庫(ティア2)" => "armour_room_2",
        "王家の鍛造場(ティア2)" => "boss_fire_2",
        "大規模動力室(ティア2)" => "boss_lightning_2",
        "創造の揺りかご(ティア3)" => "queens_chambers_3",
        _ => return None,
    })
}

fn room_key(text: &str) -> String {
    let mut key = normalize(text);
    key.retain(|ch| ch != ' ');
    key
}

pub(super) fn parse_room_section<'a, 'text>(
    section: &'a [ClipboardLine<'text>],
    item: &mut ParsedItem,
    catalog: &dyn CatalogView,
) -> &'a [ClipboardLine<'text>] {
    if !item.is_atzoatl_chronicle() {
        return section;
    }
    let Some(start) = section
        .iter()
        .position(|line| field(line.clean).is_some_and(|(label, _)| room_heading(label)))
    else {
        return section;
    };
    let (properties, rooms) = section.split_at(start);
    add_rooms(
        item,
        catalog,
        rooms
            .iter()
            .map(|line| {
                field(line.clean)
                    .filter(|(label, _)| room_heading(label))
                    .map_or(line.clean, |(_, value)| value)
            })
            .filter(|line| !line.is_empty()),
    );
    properties
}

fn add_rooms<'a>(
    item: &mut ParsedItem,
    catalog: &dyn CatalogView,
    lines: impl Iterator<Item = &'a str>,
) {
    let entries: Vec<_> = catalog
        .stats()
        .filter_map(|stat| {
            let suffix = stat.stat_id.strip_prefix(ROOM_PREFIX)?;
            (stat.game == GameVersion::Poe1).then(|| {
                (
                    suffix,
                    stat.template,
                    room_key(room_label(stat.template.get(item.source_locale))),
                )
            })
        })
        .collect();
    for line in lines {
        let name = room_key(line);
        let alias = alias(&name);
        let entry = alias
            .and_then(|id| entries.iter().find(|(suffix, _, _)| *suffix == id))
            .or_else(|| {
                entries
                    .iter()
                    .find(|(_, _, normalized)| normalized == &name)
            });
        let (suffix, mut template) = if let Some((suffix, template, _)) = entry {
            (
                *suffix,
                LocalizedText::new(room_label(template.ja), room_label(template.en)),
            )
        } else if let Some(suffix) = alias {
            (suffix, LocalizedText::new(line, ""))
        } else {
            continue;
        };
        if item.source_locale == Locale::Ja {
            line.clone_into(&mut template.ja);
        } else {
            line.clone_into(&mut template.en);
        }
        let id = format!("{ROOM_PREFIX}{suffix}");
        if item
            .modifiers
            .iter()
            .any(|room| room.stat_id.as_deref() == Some(&id))
        {
            continue;
        }
        item.modifiers.push(ParsedModifier {
            raw_text: line.to_owned(),
            kind: StatKind::Pseudo,
            values: Vec::new(),
            negated: false,
            tier: None,
            affix: None,
            affix_kind: None,
            rare_only: false,
            quality_effect_percent: None,
            effective_values: Vec::new(),
            roll_ranges: Vec::new(),
            roll_min: None,
            roll_max: None,
            stat_id: Some(id),
            ambiguous_stat_ids: Vec::new(),
            matched_template: Some(template),
            is_local: false,
        });
    }
}
