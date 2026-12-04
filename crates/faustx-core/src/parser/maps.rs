use faustx_data::{CatalogView, ItemRef, Locale, normalize};

use crate::model::{GameVersion, ItemRarity, LocalizedText, MapBlight, ParsedItem, PseudoStat};
use crate::modifier::take_decimal;

use super::{ClipboardLine, sections::field};

const BLIGHTED: &[&str] = &["blighted map", "ブライトに覆われたマップ", "ブライトマップ"];
const RAVAGED: &[&str] = &[
    "blight-ravaged map",
    "ブライトに破壊されたマップ",
    "ブライトに蹂躙されたマップ",
    "ブライト荒廃マップ",
];

pub(super) fn blight_state<'a>(
    name: &str,
    base: &str,
    lines: impl Iterator<Item = &'a ClipboardLine<'a>>,
) -> Option<MapBlight> {
    let mut blighted = false;
    let mut fungus = false;
    let mut anoint = false;
    for text in [without_tier(name), without_tier(base)].into_iter().chain(
        lines
            .map(|line| line.clean)
            .filter(|line| !line.starts_with('{') && field(line).is_none()),
    ) {
        let text = normalize(text);
        if RAVAGED.iter().any(|label| text.contains(label))
            || text.contains("blight-ravaged")
            || text.contains("ブライトに破壊")
        {
            return Some(MapBlight::Uberblighted);
        }
        blighted |= BLIGHTED.iter().any(|label| text.contains(label))
            || text.starts_with("blighted ") && text.ends_with(" map");
        fungus |= text.starts_with("エリアは真菌に覆われている")
            || text.starts_with("エリアは成長する真菌に寄生されている");
        anoint |= text.starts_with("3回アノイントすることができる")
            || text.starts_with("最大3回アノイントできる");
    }
    (blighted || fungus && anoint).then_some(MapBlight::Blighted)
}

pub(super) fn map_area<'a>(
    name: &str,
    base: &str,
    lines: impl Iterator<Item = &'a ClipboardLine<'a>>,
) -> Option<String> {
    lines
        .filter_map(|line| field(line.clean))
        .find_map(|(label, area)| {
            (matches!(label, "Map Area" | "マップエリア") && !area.is_empty()).then_some(area)
        })
        .map(str::to_owned)
        .or_else(|| {
            named_area(base)
                .or_else(|| named_area(name))
                .map(str::to_owned)
        })
        .or_else(|| {
            let plain = without_tier(base);
            let lower = normalize(plain);
            if BLIGHTED.contains(&lower.as_str()) || RAVAGED.contains(&lower.as_str()) {
                return None;
            }
            let area = if lower.ends_with(" map") {
                plain.get(..plain.len() - " map".len())
            } else {
                plain.strip_suffix("マップ")
            };
            area.map(str::trim)
                .filter(|area| !area.is_empty())
                .map(str::to_owned)
        })
}

pub(crate) fn named_area(text: &str) -> Option<&str> {
    let text = without_tier(text);
    let lower = text.to_ascii_lowercase();
    if let Some((label, area)) = parenthetical_suffix(text)
        && BLIGHTED
            .iter()
            .chain(RAVAGED)
            .any(|prefix| normalize(label) == *prefix)
    {
        return (!area.is_empty()).then_some(area);
    }
    let prefix = ["blight-ravaged ", "blighted "]
        .into_iter()
        .find(|prefix| lower.starts_with(prefix))?;
    let end = lower.strip_suffix(" map")?.len();
    text.get(prefix.len()..end)
        .map(str::trim)
        .filter(|area| !area.is_empty())
}

fn without_tier(text: &str) -> &str {
    parenthetical_suffix(text).map_or(text, |(label, suffix)| {
        let suffix = normalize(suffix);
        if suffix.starts_with("tier ") || suffix.starts_with("ティア ") {
            label
        } else {
            text
        }
    })
}

fn parenthetical_suffix(text: &str) -> Option<(&str, &str)> {
    let (text, area) = text
        .strip_suffix(')')
        .and_then(|line| line.rsplit_once('('))
        .or_else(|| {
            text.strip_suffix('）')
                .and_then(|line| line.rsplit_once('（'))
        })?;
    Some((text.trim_end(), area.trim()))
}

pub(super) fn find_blighted_item<'a>(
    catalog: &'a dyn CatalogView,
    locale: Locale,
    state: MapBlight,
    area: Option<&str>,
) -> Option<ItemRef<'a>> {
    let area = normalize(area?);
    let discriminator = match state {
        MapBlight::Blighted => "blighted",
        MapBlight::Uberblighted => "uberblighted",
    };
    let mut matches = catalog.items().filter(|entry| {
        entry.game == GameVersion::Poe1
            && entry.category == "map"
            && entry.discriminator == Some(discriminator)
            && entry
                .trade_type
                .is_some_and(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()))
            && [entry.name.get(locale), entry.name.en]
                .into_iter()
                .any(|name| {
                    named_area(name)
                        .or_else(|| parenthetical_suffix(name).map(|(_, area)| area))
                        .is_some_and(|candidate| normalize(candidate) == area)
                })
    });
    let entry = matches.next()?;
    matches.next().is_none().then_some(entry)
}

pub(crate) fn property_value(item: &ParsedItem, key: &str) -> Option<f64> {
    let value = normalize(item.properties.get(key)?);
    take_decimal(&value).map(|(number, _)| number)
}

pub(super) fn add_map_pseudos(item: &mut ParsedItem, affix_count: u32) {
    if item.is_poe1_map() {
        add_poe1_map_drop_pseudos(item);
    }
    if item.rarity != ItemRarity::Unique
        && ((item.is_poe1_map() && affix_count >= 8)
            || (item.is_poe2_waystone() && affix_count > 0))
    {
        item.pseudos.push(PseudoStat {
            stat_id: PseudoStat::MAP_AFFIX_COUNT.into(),
            label: LocalizedText::new("Mod 数", "Affix Mods"),
            value: f64::from(affix_count),
        });
    }
}

fn add_poe1_map_drop_pseudos(item: &mut ParsedItem) {
    let use_threads = item.properties.contains_key("map_more_threads");
    let (scarab_key, scarab_ja, scarab_en) = if use_threads {
        ("map_more_threads", "スレッド量", "More Threads")
    } else {
        ("map_more_scarabs", "スカラベ量", "More Scarabs")
    };
    for (key, id, ja, en) in [
        (
            "map_more_maps",
            "pseudo.pseudo_map_more_map_drops",
            "マップ量",
            "More Maps",
        ),
        (
            scarab_key,
            PseudoStat::MAP_MORE_SCARABS,
            scarab_ja,
            scarab_en,
        ),
        (
            "map_more_currency",
            "pseudo.pseudo_map_more_currency_drops",
            "カレンシー量",
            "More Currency",
        ),
        (
            "map_more_divination_cards",
            PseudoStat::MAP_MORE_DIVINATION_CARDS,
            "占いカード量",
            "More Divination Cards",
        ),
    ] {
        if let Some(value) = property_value(item, key) {
            item.pseudos.push(PseudoStat {
                stat_id: id.into(),
                label: LocalizedText::new(ja, en),
                value,
            });
        }
    }
}
