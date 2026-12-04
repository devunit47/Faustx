use std::io::{Read, Write};

use serde::{Deserialize, Serialize};

/// Dictionary namespaces are independent even when two games share a trade ID.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum GameVersion {
    Poe1,
    Poe2,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Locale {
    Ja,
    En,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct LocalizedText {
    pub ja: String,
    pub en: String,
}

impl LocalizedText {
    #[must_use]
    pub fn new(ja: impl Into<String>, en: impl Into<String>) -> Self {
        Self {
            ja: ja.into(),
            en: en.into(),
        }
    }

    #[must_use]
    pub fn get(&self, locale: Locale) -> &str {
        match locale {
            Locale::Ja => &self.ja,
            Locale::En => &self.en,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    Unique,
    BaseType,
    Currency,
    Gem,
    DivinationCard,
    Map,
    Other,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ItemEntry {
    pub game: GameVersion,
    pub id: String,
    pub kind: ItemKind,
    pub category: String,
    pub name: LocalizedText,
    pub base_type: Option<LocalizedText>,
    #[serde(default)]
    pub aliases: Vec<String>,
    /// Official search option discriminator for variants such as legacy uniques.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discriminator: Option<String>,
    /// Official type selector when the API supplies a numeric type and a separate label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trade_type: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StatKind {
    #[default]
    Explicit,
    Implicit,
    Crafted,
    Fractured,
    Enchant,
    Pseudo,
    Rune,
    Other,
}

impl StatKind {
    #[must_use]
    pub fn from_trade_kind(kind: &str) -> Self {
        match kind {
            "explicit" => Self::Explicit,
            "implicit" => Self::Implicit,
            "crafted" => Self::Crafted,
            "fractured" => Self::Fractured,
            "enchant" => Self::Enchant,
            "pseudo" => Self::Pseudo,
            "rune" | "augment" => Self::Rune,
            _ => Self::Other,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct StatEntry {
    pub game: GameVersion,
    pub stat_id: String,
    pub template: LocalizedText,
    #[serde(default)]
    pub kind: StatKind,
    #[serde(default)]
    pub local_categories: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct CurrencyEntry {
    pub game: GameVersion,
    pub id: String,
    /// Group ID from the official static trade data, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    /// Empty when the source provides no metadata path.
    #[serde(default)]
    pub metadata_id: String,
    /// Optional basename of the official icon, used to match observed exchange IDs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exchange_icon_stem: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_path: Option<String>,
    pub name: LocalizedText,
    #[serde(default)]
    pub aliases: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct PseudoComponent {
    pub stat_id: String,
    pub weight: f64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct PseudoRule {
    pub game: GameVersion,
    pub pseudo_stat_id: String,
    pub label: LocalizedText,
    pub components: Vec<PseudoComponent>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Catalog {
    pub schema_version: u32,
    #[serde(default)]
    pub items: Vec<ItemEntry>,
    #[serde(default)]
    pub stats: Vec<StatEntry>,
    #[serde(default)]
    pub currencies: Vec<CurrencyEntry>,
    #[serde(default)]
    pub pseudo_rules: Vec<PseudoRule>,
}

impl Default for Catalog {
    fn default() -> Self {
        Self {
            schema_version: Self::SCHEMA_VERSION,
            items: Vec::new(),
            stats: Vec::new(),
            currencies: Vec::new(),
            pseudo_rules: Vec::new(),
        }
    }
}

impl Catalog {
    pub const SCHEMA_VERSION: u32 = 1;

    /// Loads the compact UTF-8 JSON representation from a reader.
    ///
    /// # Errors
    /// Returns an error on I/O failure, malformed data or an unsupported schema version.
    pub fn read_json(reader: impl Read) -> serde_json::Result<Self> {
        let catalog: Self = serde_json::from_reader(reader)?;
        catalog.check_version()?;
        Ok(catalog)
    }

    /// Writes compact UTF-8 JSON bytes without requiring a separate binary codec.
    ///
    /// # Errors
    /// Returns an error on I/O failure or an unsupported schema version.
    pub fn write_json(&self, writer: impl Write) -> serde_json::Result<()> {
        self.check_version()?;
        serde_json::to_writer(writer, self)
    }

    fn check_version(&self) -> serde_json::Result<()> {
        use serde::de::Error as _;
        if self.schema_version == Self::SCHEMA_VERSION {
            Ok(())
        } else {
            Err(serde_json::Error::custom(format_args!(
                "unsupported catalog schema version {}",
                self.schema_version
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_legacy_stats_with_default_metadata() {
        let json = r#"{"game":"poe2","stat_id":"explicit.stat_1","template":{"ja":"最大ライフ +#","en":"+# to maximum Life"}}"#;
        let entry: StatEntry = serde_json::from_str(json).unwrap();
        assert_eq!(entry.game, GameVersion::Poe2);
        assert_eq!(entry.template.get(Locale::Ja), "最大ライフ +#");
        assert_eq!(entry.template.get(Locale::En), "+# to maximum Life");
        assert_eq!(entry.kind, StatKind::Explicit);
        assert_eq!(entry.local_categories, [] as [String; 0]);
    }

    #[test]
    fn compact_catalog_round_trip_and_version_guard() {
        let catalog = Catalog::builtin_seed();
        let mut bytes = Vec::new();
        catalog.write_json(&mut bytes).unwrap();
        assert_eq!(Catalog::read_json(&bytes[..]).unwrap(), catalog);
        assert!(Catalog::read_json(&br#"{"schema_version":2}"#[..]).is_err());
    }
}
