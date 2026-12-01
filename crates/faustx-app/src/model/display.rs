use faustx_core::{ItemRarity, Locale, ParsedItem};

pub fn display_item_name(item: &ParsedItem, locale: Locale) -> String {
    if matches!(
        item.rarity,
        ItemRarity::Normal | ItemRarity::Magic | ItemRarity::Rare
    ) {
        display_base_type(item, locale)
    } else {
        bilingual_name(item.localized_name.as_ref(), &item.name, locale)
    }
}

pub fn display_base_type(item: &ParsedItem, locale: Locale) -> String {
    let localized = if item.rarity == ItemRarity::Unique {
        item.localized_base_type.as_ref()
    } else {
        item.localized_base_type
            .as_ref()
            .or(item.localized_name.as_ref())
    };
    let fallback = if item.base_type.is_empty() {
        &item.name
    } else if unknown_base_type(item) {
        match locale {
            Locale::Ja => "ベースタイプ不明",
            Locale::En => "Unknown base type",
        }
    } else {
        &item.base_type
    };
    bilingual_name(localized, fallback, locale)
}

pub fn unknown_base_type(item: &ParsedItem) -> bool {
    item.localized_base_type.is_none()
        && item.localized_name.is_none()
        && item.rarity == ItemRarity::Magic
        && item.base_type == item.name
}

pub(crate) fn bilingual_name(
    name: Option<&faustx_data::LocalizedText>,
    fallback: &str,
    locale: Locale,
) -> String {
    let Some(name) = name else {
        return fallback.to_owned();
    };
    match (name.ja.as_str(), name.en.as_str()) {
        ("", "") => fallback.to_owned(),
        ("", en) => en.to_owned(),
        (ja, "") => ja.to_owned(),
        (ja, en) if ja == en => ja.to_owned(),
        (ja, en) if locale == Locale::Ja => format!("{ja} / {en}"),
        (ja, en) => format!("{en} / {ja}"),
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Message {
    pub(super) ja: String,
    en: String,
}

impl Message {
    pub fn new(ja: impl Into<String>, en: impl Into<String>) -> Self {
        Self {
            ja: ja.into(),
            en: en.into(),
        }
    }

    pub fn text(&self, locale: Locale) -> &str {
        match locale {
            Locale::Ja => &self.ja,
            Locale::En => &self.en,
        }
    }
}
