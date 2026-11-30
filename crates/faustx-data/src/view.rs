use crate::compiled::StringPool;
use crate::{Catalog, GameVersion, ItemKind, Locale, LocalizedText, StatKind};

#[derive(Clone, Copy, Debug)]
pub struct TextRef<'a> {
    pub ja: &'a str,
    pub en: &'a str,
}

impl<'a> TextRef<'a> {
    #[must_use]
    pub fn get(self, locale: Locale) -> &'a str {
        match locale {
            Locale::Ja => self.ja,
            Locale::En => self.en,
        }
    }

    #[must_use]
    pub fn to_owned(self) -> LocalizedText {
        LocalizedText::new(self.ja, self.en)
    }
}

impl<'a> From<&'a LocalizedText> for TextRef<'a> {
    fn from(text: &'a LocalizedText) -> Self {
        Self {
            ja: &text.ja,
            en: &text.en,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct StringRefs<'a>(pub(crate) Strings<'a>);

#[derive(Clone, Copy, Debug)]
pub(crate) enum Strings<'a> {
    Owned(&'a [String]),
    Flat(StringPool<'a>, &'a [u8]),
}

impl<'a> StringRefs<'a> {
    pub fn iter(self) -> impl Iterator<Item = &'a str> + Clone {
        let (owned, flat) = match self.0 {
            Strings::Owned(strings) => (strings, None),
            Strings::Flat(pool, bytes) => (&[][..], Some((pool, bytes))),
        };
        owned
            .iter()
            .map(String::as_str)
            .chain(flat.into_iter().flat_map(|(pool, bytes)| {
                bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(move |word| pool.text(crate::compiled::word(word, 0)))
            }))
    }

    #[must_use]
    pub fn is_empty(self) -> bool {
        match self.0 {
            Strings::Owned(strings) => strings.is_empty(),
            Strings::Flat(_, bytes) => bytes.is_empty(),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ItemRef<'a> {
    pub game: GameVersion,
    pub id: &'a str,
    pub kind: ItemKind,
    pub category: &'a str,
    pub name: TextRef<'a>,
    pub base_type: Option<TextRef<'a>>,
    pub aliases: StringRefs<'a>,
    pub discriminator: Option<&'a str>,
    pub trade_type: Option<&'a str>,
}

#[derive(Clone, Copy, Debug)]
pub struct StatRef<'a> {
    pub game: GameVersion,
    pub stat_id: &'a str,
    pub template: TextRef<'a>,
    pub kind: StatKind,
    pub local_categories: StringRefs<'a>,
}

#[derive(Clone, Copy, Debug)]
pub struct CurrencyRef<'a> {
    pub game: GameVersion,
    pub id: &'a str,
    pub category: Option<&'a str>,
    pub metadata_id: &'a str,
    pub exchange_icon_stem: Option<&'a str>,
    pub icon_path: Option<&'a str>,
    pub name: TextRef<'a>,
    pub aliases: StringRefs<'a>,
}

#[derive(Clone, Copy, Debug)]
pub struct ComponentRef<'a> {
    pub stat_id: &'a str,
    pub weight: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct ComponentRefs<'a>(pub(crate) Components<'a>);

#[derive(Clone, Copy, Debug)]
pub(crate) enum Components<'a> {
    Owned(&'a [crate::PseudoComponent]),
    Flat(StringPool<'a>, &'a [u8]),
}

impl<'a> ComponentRefs<'a> {
    pub fn iter(self) -> impl Iterator<Item = ComponentRef<'a>> + Clone {
        let (owned, flat) = match self.0 {
            Components::Owned(components) => (components, None),
            Components::Flat(pool, bytes) => (&[][..], Some((pool, bytes))),
        };
        owned
            .iter()
            .map(|component| ComponentRef {
                stat_id: &component.stat_id,
                weight: component.weight,
            })
            .chain(flat.into_iter().flat_map(|(pool, bytes)| {
                bytes
                    .as_chunks::<12>()
                    .0
                    .iter()
                    .map(move |record| pool.component(record))
            }))
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PseudoRef<'a> {
    pub game: GameVersion,
    pub pseudo_stat_id: &'a str,
    pub label: TextRef<'a>,
    pub components: ComponentRefs<'a>,
}

impl PseudoRef<'_> {
    #[must_use]
    pub fn weight_for(self, id: &str) -> Option<f64> {
        self.components
            .iter()
            .find(|component| component.stat_id == id)
            .map(|component| component.weight)
    }
}

impl<T: CatalogView + ?Sized> CatalogView for std::sync::Arc<T> {
    fn items(&self) -> Box<dyn Iterator<Item = ItemRef<'_>> + '_> {
        self.as_ref().items()
    }
    fn stats(&self) -> Box<dyn Iterator<Item = StatRef<'_>> + '_> {
        self.as_ref().stats()
    }
    fn currencies(&self) -> Box<dyn Iterator<Item = CurrencyRef<'_>> + '_> {
        self.as_ref().currencies()
    }
    fn pseudo_rules(&self) -> Box<dyn Iterator<Item = PseudoRef<'_>> + '_> {
        self.as_ref().pseudo_rules()
    }
}

/// Borrows dictionary fields from either the editable JSON model or the compiled catalog.
pub trait CatalogView {
    fn items(&self) -> Box<dyn Iterator<Item = ItemRef<'_>> + '_>;
    fn stats(&self) -> Box<dyn Iterator<Item = StatRef<'_>> + '_>;
    fn currencies(&self) -> Box<dyn Iterator<Item = CurrencyRef<'_>> + '_>;
    fn pseudo_rules(&self) -> Box<dyn Iterator<Item = PseudoRef<'_>> + '_>;
}

impl CatalogView for Catalog {
    fn items(&self) -> Box<dyn Iterator<Item = ItemRef<'_>> + '_> {
        Box::new(self.items.iter().map(|entry| ItemRef {
            game: entry.game,
            id: &entry.id,
            kind: entry.kind,
            category: &entry.category,
            name: (&entry.name).into(),
            base_type: entry.base_type.as_ref().map(Into::into),
            aliases: StringRefs(Strings::Owned(&entry.aliases)),
            discriminator: entry.discriminator.as_deref(),
            trade_type: entry.trade_type.as_deref(),
        }))
    }

    fn stats(&self) -> Box<dyn Iterator<Item = StatRef<'_>> + '_> {
        Box::new(self.stats.iter().map(|entry| StatRef {
            game: entry.game,
            stat_id: &entry.stat_id,
            template: (&entry.template).into(),
            kind: entry.kind,
            local_categories: StringRefs(Strings::Owned(&entry.local_categories)),
        }))
    }

    fn currencies(&self) -> Box<dyn Iterator<Item = CurrencyRef<'_>> + '_> {
        Box::new(self.currencies.iter().map(|entry| CurrencyRef {
            game: entry.game,
            id: &entry.id,
            category: entry.category.as_deref(),
            metadata_id: &entry.metadata_id,
            exchange_icon_stem: entry.exchange_icon_stem.as_deref(),
            icon_path: entry.icon_path.as_deref(),
            name: (&entry.name).into(),
            aliases: StringRefs(Strings::Owned(&entry.aliases)),
        }))
    }

    fn pseudo_rules(&self) -> Box<dyn Iterator<Item = PseudoRef<'_>> + '_> {
        Box::new(self.pseudo_rules.iter().map(|rule| PseudoRef {
            game: rule.game,
            pseudo_stat_id: &rule.pseudo_stat_id,
            label: (&rule.label).into(),
            components: ComponentRefs(Components::Owned(&rule.components)),
        }))
    }
}
