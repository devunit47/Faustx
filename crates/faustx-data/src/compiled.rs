use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::{self, BufReader},
    path::Path,
};

#[cfg(windows)]
#[path = "compiled/windows.rs"]
#[allow(unsafe_code)]
mod mapping;

use crate::{
    Catalog, CatalogView, ComponentRef, CurrencyEntry, CurrencyRef, GameVersion, ItemEntry,
    ItemKind, ItemRef, LookupHit, LookupKind, LookupRequest, PseudoComponent, PseudoRef,
    PseudoRule, StatEntry, StatKind, StatRef, TextRef,
    search::{ItemLookupMetadata, lookup_ranked, normalized_keys},
    view::{ComponentRefs, Components, StringRefs, Strings},
};

const MAGIC: &[u8; 4] = b"FXCT";
// Version 1 could contain positional matches between unrelated unique items.
const FORMAT_VERSION: u32 = 2;
const IMPORT_REVISION: u32 = 1;

#[derive(serde::Deserialize, serde::Serialize)]
struct CatalogCacheJson<C> {
    #[serde(default)]
    import_revision: u32,
    #[serde(flatten)]
    catalog: C,
}

const ABSENT: u32 = u32::MAX;
const GAMES: [GameVersion; 2] = [GameVersion::Poe1, GameVersion::Poe2];
const ITEM_KINDS: [ItemKind; 7] = [
    ItemKind::Unique,
    ItemKind::BaseType,
    ItemKind::Currency,
    ItemKind::Gem,
    ItemKind::DivinationCard,
    ItemKind::Map,
    ItemKind::Other,
];
const STAT_KINDS: [StatKind; 8] = [
    StatKind::Explicit,
    StatKind::Implicit,
    StatKind::Crafted,
    StatKind::Fractured,
    StatKind::Enchant,
    StatKind::Pseudo,
    StatKind::Rune,
    StatKind::Other,
];

// The little-endian header stores byte lengths for these sections in this order.
// All record fields are u32 words. Component weights occupy two words (f64 bits).
// Strings are concatenated in the pool and addressed by their ordinal in the end-offset table.
const WIDTHS: [usize; 9] = [1, 4, 48, 28, 40, 24, 12, 4, 8];
const POOL: usize = 0;
const ENDS: usize = 1;
const ITEMS: usize = 2;
const STATS: usize = 3;
const CURRENCIES: usize = 4;
const PSEUDOS: usize = 5;
const COMPONENTS: usize = 6;
const REFS: usize = 7;
const SEARCH: usize = 8;
const HEADER_LEN: usize = 12 + WIDTHS.len() * 4;

#[derive(Debug)]
enum Storage {
    Bytes(Vec<u8>),
    #[cfg(windows)]
    Mapped(mapping::Mapping),
}

/// Immutable, validated catalog. On Windows, opening a file borrows records from
/// a read-only file mapping for the entire lifetime of the catalog.
#[derive(Debug)]
pub struct CompiledCatalog {
    storage: Storage,
    lengths: [usize; WIDTHS.len()],
}

/// Source selected by the compiled catalog loader.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CatalogSource {
    Cache,
    Bundled,
}

impl CompiledCatalog {
    /// Builds a flat catalog in memory for callers with an editable catalog.
    ///
    /// # Errors
    /// Returns an error if the catalog version or encoded size is unsupported.
    pub fn from_catalog(catalog: &Catalog) -> io::Result<Self> {
        Self::open(Storage::Bytes(encode(catalog)?))
    }

    /// Generates a catalog file and atomically replaces the destination.
    ///
    /// # Errors
    /// Returns an error if encoding or writing fails.
    pub fn write_to_path(catalog: &Catalog, path: &Path) -> io::Result<()> {
        crate::atomic_file::write(path, &encode(catalog)?)
    }

    /// Opens and validates a compiled file.
    ///
    /// # Errors
    /// Returns an error for I/O failures or invalid/unsupported files.
    pub fn open_mapped(path: &Path) -> io::Result<Self> {
        #[cfg(windows)]
        let storage = Storage::Mapped(mapping::Mapping::open(path)?);
        #[cfg(not(windows))]
        let storage = Storage::Bytes(fs::read(path)?);
        Self::open(storage)
    }

    /// Uses the current binary cache, or rebuilds it from the current JSON cache.
    /// Uses the built-in seed when no cache exists or the JSON predates the current importer.
    ///
    /// # Errors
    /// Returns an error if the available sources cannot be read or the cache cannot be rebuilt.
    pub fn load_or_build(dir: &Path) -> io::Result<Self> {
        Self::load_or_build_with_source(dir).map(|(catalog, _)| catalog)
    }

    /// Loads the catalog and identifies the cache or bundled seed the loader selected.
    ///
    /// # Errors
    /// Returns an error if the available sources cannot be read or the cache cannot be rebuilt.
    pub fn load_or_build_with_source(dir: &Path) -> io::Result<(Self, CatalogSource)> {
        let json = dir.join("catalog.json");
        let binary = dir.join("catalog.bin");
        let json_time = modified(&json)?;
        match open_current(&binary, json_time) {
            Ok(Some(catalog)) => return Ok((catalog, CatalogSource::Cache)),
            Ok(None) if json_time.is_none() => return Self::bundled(),
            Err(error) if json_time.is_none() => return Err(error),
            _ => {}
        }
        let _lock = lock_updates(&binary)?;
        let json_time = modified(&json)?;
        if let Ok(Some(catalog)) = open_current(&binary, json_time) {
            return Ok((catalog, CatalogSource::Cache));
        }
        {
            let CatalogCacheJson {
                import_revision,
                mut catalog,
            } = serde_json::from_reader::<_, CatalogCacheJson<Catalog>>(BufReader::new(
                File::open(json)?,
            ))?;
            if catalog.schema_version != Catalog::SCHEMA_VERSION {
                return Err(invalid("unsupported catalog schema version"));
            }
            if import_revision != IMPORT_REVISION {
                return Self::bundled();
            }
            catalog.refresh_builtin_pseudos();
            // Preserve the source's timestamp so an editor replacing JSON during
            // compilation cannot leave a stale cache marked as current.
            crate::atomic_file::write_at(&binary, &encode(&catalog)?, json_time)?;
        }
        Self::open_mapped(&binary).map(|catalog| (catalog, CatalogSource::Cache))
    }

    fn bundled() -> io::Result<(Self, CatalogSource)> {
        Self::from_catalog(&Catalog::builtin_seed())
            .map(|catalog| (catalog, CatalogSource::Bundled))
    }

    /// Saves compatible JSON and publishes a matching binary cache, then opens the mapping.
    ///
    /// # Errors
    /// Returns an error if either file cannot be written or the mapping cannot be opened.
    pub fn save(&self, json: &Path) -> io::Result<Self> {
        let binary = write_pair(&self.to_catalog(), self.storage.bytes(), json)?;
        Self::open_mapped(&binary)
    }

    /// Compiles an edited catalog and, when a path is supplied, publishes both formats.
    /// Returns the in-memory image and a warning if publishing or mapping fails.
    ///
    /// # Errors
    /// Returns an error if the catalog cannot be compiled.
    pub fn compile_and_save(
        catalog: Catalog,
        json: Option<&Path>,
    ) -> io::Result<(Self, Option<io::Error>)> {
        let compiled = Self::from_catalog(&catalog)?;
        let pending = json.map(|json| write_pair(&catalog, compiled.storage.bytes(), json));
        drop(catalog);
        Ok(match pending {
            Some(result) => match result.and_then(|path| Self::open_mapped(&path)) {
                Ok(mapped) => (mapped, None),
                Err(error) => (compiled, Some(error)),
            },
            None => (compiled, None),
        })
    }

    fn open(storage: Storage) -> io::Result<Self> {
        let bytes = storage.bytes();
        if bytes.len() < HEADER_LEN
            || &bytes[..4] != MAGIC
            || word(bytes, 1) != FORMAT_VERSION
            || word(bytes, 2) != Catalog::SCHEMA_VERSION
        {
            return Err(invalid("unsupported catalog header"));
        }
        let lengths = std::array::from_fn(|i| word(bytes, i + 3) as usize);
        let expected = lengths
            .into_iter()
            .zip(WIDTHS)
            .try_fold(HEADER_LEN, |total, (len, width)| {
                (len % width == 0).then(|| total.checked_add(len)).flatten()
            });
        if expected != Some(bytes.len()) {
            return Err(invalid("invalid catalog section lengths"));
        }
        let catalog = Self { storage, lengths };
        catalog.tables().validate()?;
        Ok(catalog)
    }

    fn tables(&self) -> Tables<'_> {
        let mut bytes = &self.storage.bytes()[HEADER_LEN..];
        let sections = self.lengths.map(|len| {
            let (section, tail) = bytes.split_at(len);
            bytes = tail;
            section
        });
        // Validation checks the pool once. Subsequent calls do not decode the entire pool.
        Tables { sections }
    }

    #[must_use]
    pub fn lookup(&self, request: &LookupRequest) -> Vec<LookupHit> {
        self.lookup_with_count(request).0
    }

    /// Returns ranked hits and the deduplicated match count before the display limit.
    #[must_use]
    pub fn lookup_with_count(&self, request: &LookupRequest) -> (Vec<LookupHit>, usize) {
        let tables = self.tables();
        let entries = [
            (ITEMS, LookupKind::Item),
            (STATS, LookupKind::Stat),
            (CURRENCIES, LookupKind::Currency),
        ]
        .into_iter()
        .flat_map(|(section, kind)| tables.records(section).map(move |record| (record, kind)))
        .zip(tables.records(SEARCH))
        .filter_map(|((record, kind), keys)| {
            let game = GAMES[word(record, 0) as usize];
            (request.game.is_none_or(|filter| game == filter)
                && request.kind.is_none_or(|filter| kind == filter))
            .then(|| ((record, game, kind), tables.refs(keys, 0).iter()))
        });
        lookup_ranked(
            request,
            entries,
            |&(record, game, kind)| {
                (kind == LookupKind::Item).then(|| ItemLookupMetadata {
                    game,
                    kind: ITEM_KINDS[word(record, 1) as usize],
                    category: tables.pool().text(word(record, 3)),
                    name: tables.label(record, 4),
                    has_discriminator: word(record, 10) != ABSENT,
                })
            },
            |score, (record, game, kind)| {
                let (id, name) = match kind {
                    LookupKind::Item => (2, 4),
                    LookupKind::Stat => (2, 3),
                    LookupKind::Currency => (1, 6),
                };
                LookupHit {
                    id: tables.pool().text(word(record, id)).to_owned(),
                    game,
                    kind,
                    text: tables.label(record, name).to_owned(),
                    score,
                }
            },
        )
    }

    #[must_use]
    pub fn to_catalog(&self) -> Catalog {
        Catalog {
            items: self
                .items()
                .map(|entry| ItemEntry {
                    game: entry.game,
                    id: entry.id.to_owned(),
                    kind: entry.kind,
                    category: entry.category.to_owned(),
                    name: entry.name.to_owned(),
                    base_type: entry.base_type.map(TextRef::to_owned),
                    aliases: entry.aliases.iter().map(str::to_owned).collect(),
                    discriminator: entry.discriminator.map(str::to_owned),
                    trade_type: entry.trade_type.map(str::to_owned),
                })
                .collect(),
            stats: self
                .stats()
                .map(|entry| StatEntry {
                    game: entry.game,
                    stat_id: entry.stat_id.to_owned(),
                    kind: entry.kind,
                    template: entry.template.to_owned(),
                    local_categories: entry.local_categories.iter().map(str::to_owned).collect(),
                })
                .collect(),
            currencies: self
                .currencies()
                .map(|entry| CurrencyEntry {
                    game: entry.game,
                    id: entry.id.to_owned(),
                    category: entry.category.map(str::to_owned),
                    metadata_id: entry.metadata_id.to_owned(),
                    exchange_icon_stem: entry.exchange_icon_stem.map(str::to_owned),
                    icon_path: entry.icon_path.map(str::to_owned),
                    name: entry.name.to_owned(),
                    aliases: entry.aliases.iter().map(str::to_owned).collect(),
                })
                .collect(),
            pseudo_rules: self
                .pseudo_rules()
                .map(|rule| PseudoRule {
                    game: rule.game,
                    pseudo_stat_id: rule.pseudo_stat_id.to_owned(),
                    label: rule.label.to_owned(),
                    components: rule
                        .components
                        .iter()
                        .map(|component| PseudoComponent {
                            stat_id: component.stat_id.to_owned(),
                            weight: component.weight,
                        })
                        .collect(),
                })
                .collect(),
            ..Catalog::default()
        }
    }
}

impl Storage {
    fn bytes(&self) -> &[u8] {
        match self {
            Self::Bytes(bytes) => bytes,
            #[cfg(windows)]
            Self::Mapped(mapping) => mapping.bytes(),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct StringPool<'a> {
    bytes: &'a [u8],
    ends: &'a [u8],
}

impl<'a> StringPool<'a> {
    pub(crate) fn text(self, id: u32) -> &'a str {
        let id = id as usize;
        let start = id.checked_sub(1).map_or(0, |i| word(self.ends, i) as usize);
        let end = word(self.ends, id) as usize;
        // Validated UTF-8 boundaries guarantee this conversion succeeds.
        std::str::from_utf8(&self.bytes[start..end]).unwrap_or_default()
    }

    fn optional(self, id: u32) -> Option<&'a str> {
        (id != ABSENT).then(|| self.text(id))
    }
}

#[derive(Clone, Copy)]
struct Tables<'a> {
    sections: [&'a [u8]; WIDTHS.len()],
}

impl<'a> Tables<'a> {
    fn records(self, section: usize) -> std::slice::ChunksExact<'a, u8> {
        self.sections[section].chunks_exact(WIDTHS[section])
    }

    fn pool(self) -> StringPool<'a> {
        StringPool {
            bytes: self.sections[POOL],
            ends: self.sections[ENDS],
        }
    }

    fn label(self, record: &[u8], column: usize) -> TextRef<'a> {
        let pool = self.pool();
        TextRef {
            ja: pool.text(word(record, column)),
            en: pool.text(word(record, column + 1)),
        }
    }

    fn range(self, section: usize, record: &[u8], column: usize) -> &'a [u8] {
        let width = WIDTHS[section];
        let start = word(record, column) as usize * width;
        let len = word(record, column + 1) as usize * width;
        &self.sections[section][start..start + len]
    }

    fn refs(self, record: &[u8], column: usize) -> StringRefs<'a> {
        StringRefs(Strings::Flat(self.pool(), self.range(REFS, record, column)))
    }

    fn validate(self) -> io::Result<()> {
        let pool = std::str::from_utf8(self.sections[POOL]).map_err(io::Error::other)?;
        let mut previous = 0;
        for offset in self.records(ENDS) {
            let next = word(offset, 0) as usize;
            if next < previous || !pool.is_char_boundary(next) {
                return Err(invalid("invalid catalog string offset"));
            }
            previous = next;
        }
        if previous != pool.len() {
            return Err(invalid("unreferenced catalog string data"));
        }
        let len = |section: usize| self.sections[section].len() / WIDTHS[section];
        let string = |record: &[u8], col| (word(record, col) as usize) < len(ENDS);
        let optional = |record: &[u8], col| word(record, col) == ABSENT || string(record, col);
        let game = |record: &[u8]| (word(record, 0) as usize) < GAMES.len();
        let range = |record: &[u8], col, section| {
            (word(record, col) as usize)
                .checked_add(word(record, col + 1) as usize)
                .is_some_and(|end| end <= len(section))
        };
        let valid_items = self.records(ITEMS).all(|r| {
            game(r)
                && (word(r, 1) as usize) < ITEM_KINDS.len()
                && (2..6).all(|col| string(r, col))
                && optional(r, 6)
                && optional(r, 7)
                && (word(r, 6) == ABSENT) == (word(r, 7) == ABSENT)
                && range(r, 8, REFS)
                && optional(r, 10)
                && optional(r, 11)
        });
        let valid_stats = self.records(STATS).all(|r| {
            game(r)
                && (word(r, 1) as usize) < STAT_KINDS.len()
                && (2..5).all(|col| string(r, col))
                && range(r, 5, REFS)
        });
        let valid_currencies = self.records(CURRENCIES).all(|r| {
            game(r)
                && [1, 3, 6, 7].into_iter().all(|col| string(r, col))
                && [2, 4, 5].into_iter().all(|col| optional(r, col))
                && range(r, 8, REFS)
        });
        let valid_pseudos = self
            .records(PSEUDOS)
            .all(|r| game(r) && (1..4).all(|col| string(r, col)) && range(r, 4, COMPONENTS));
        let valid_components = self.records(COMPONENTS).all(|r| string(r, 0));
        let valid_refs = self.records(REFS).all(|r| string(r, 0));
        let valid_search = len(SEARCH) == len(ITEMS) + len(STATS) + len(CURRENCIES)
            && self.records(SEARCH).all(|r| range(r, 0, REFS));
        if valid_items
            && valid_stats
            && valid_currencies
            && valid_pseudos
            && valid_components
            && valid_refs
            && valid_search
        {
            Ok(())
        } else {
            Err(invalid("invalid catalog record reference"))
        }
    }
}

impl CatalogView for CompiledCatalog {
    fn items(&self) -> Box<dyn Iterator<Item = ItemRef<'_>> + '_> {
        let tables = self.tables();
        let pool = tables.pool();
        Box::new(tables.records(ITEMS).map(move |r| ItemRef {
            game: GAMES[word(r, 0) as usize],
            kind: ITEM_KINDS[word(r, 1) as usize],
            id: pool.text(word(r, 2)),
            category: pool.text(word(r, 3)),
            name: tables.label(r, 4),
            base_type: (word(r, 6) != ABSENT).then(|| tables.label(r, 6)),
            aliases: tables.refs(r, 8),
            discriminator: pool.optional(word(r, 10)),
            trade_type: pool.optional(word(r, 11)),
        }))
    }

    fn stats(&self) -> Box<dyn Iterator<Item = StatRef<'_>> + '_> {
        let tables = self.tables();
        let pool = tables.pool();
        Box::new(tables.records(STATS).map(move |r| StatRef {
            game: GAMES[word(r, 0) as usize],
            kind: STAT_KINDS[word(r, 1) as usize],
            stat_id: pool.text(word(r, 2)),
            template: tables.label(r, 3),
            local_categories: tables.refs(r, 5),
        }))
    }

    fn currencies(&self) -> Box<dyn Iterator<Item = CurrencyRef<'_>> + '_> {
        let tables = self.tables();
        let pool = tables.pool();
        Box::new(tables.records(CURRENCIES).map(move |r| CurrencyRef {
            game: GAMES[word(r, 0) as usize],
            id: pool.text(word(r, 1)),
            category: pool.optional(word(r, 2)),
            metadata_id: pool.text(word(r, 3)),
            exchange_icon_stem: pool.optional(word(r, 4)),
            icon_path: pool.optional(word(r, 5)),
            name: tables.label(r, 6),
            aliases: tables.refs(r, 8),
        }))
    }

    fn pseudo_rules(&self) -> Box<dyn Iterator<Item = PseudoRef<'_>> + '_> {
        let tables = self.tables();
        let pool = tables.pool();
        Box::new(tables.records(PSEUDOS).map(move |r| PseudoRef {
            game: GAMES[word(r, 0) as usize],
            pseudo_stat_id: pool.text(word(r, 1)),
            label: tables.label(r, 2),
            components: ComponentRefs(Components::Flat(pool, tables.range(COMPONENTS, r, 4))),
        }))
    }
}

impl<'a> StringPool<'a> {
    pub(crate) fn component(self, record: &[u8]) -> ComponentRef<'a> {
        let bits = u64::from(word(record, 1)) | (u64::from(word(record, 2)) << 32);
        ComponentRef {
            stat_id: self.text(word(record, 0)),
            weight: f64::from_bits(bits),
        }
    }
}

#[derive(Default)]
struct Encoder {
    sections: [Vec<u8>; WIDTHS.len()],
    strings: HashMap<String, u32>,
}

impl Encoder {
    fn push(&mut self, section: usize, fields: &[u32]) {
        self.sections[section].extend(fields.iter().flat_map(|word| word.to_le_bytes()));
    }

    fn len(&self, section: usize) -> io::Result<u32> {
        narrow(self.sections[section].len() / WIDTHS[section])
    }

    fn string(&mut self, value: &str) -> io::Result<u32> {
        if let Some(&id) = self.strings.get(value) {
            return Ok(id);
        }
        let id = self.len(ENDS)?;
        self.sections[POOL].extend_from_slice(value.as_bytes());
        let end = narrow(self.sections[POOL].len())?;
        self.push(ENDS, &[end]);
        let _previous = self.strings.insert(value.to_owned(), id);
        Ok(id)
    }

    fn optional(&mut self, value: Option<&str>) -> io::Result<u32> {
        value.map_or(Ok(ABSENT), |text| self.string(text))
    }

    fn label(&mut self, label: TextRef<'_>) -> io::Result<[u32; 2]> {
        Ok([self.string(label.ja)?, self.string(label.en)?])
    }

    fn refs<'a>(&mut self, refs: impl Iterator<Item = &'a str>) -> io::Result<[u32; 2]> {
        let start = self.len(REFS)?;
        for text in refs {
            let id = self.string(text)?;
            self.push(REFS, &[id]);
        }
        Ok([start, self.len(REFS)? - start])
    }

    fn search<'a>(
        &mut self,
        label: TextRef<'a>,
        extra: impl Iterator<Item = &'a str>,
    ) -> io::Result<()> {
        let keys = normalized_keys(label, extra);
        let range = self.refs(keys.iter().map(String::as_str))?;
        self.push(SEARCH, &range);
        Ok(())
    }

    fn item(&mut self, entry: ItemRef<'_>) -> io::Result<()> {
        let [ja, en] = self.label(entry.name)?;
        let [base_ja, base_en] = entry
            .base_type
            .map_or(Ok([ABSENT; 2]), |base| self.label(base))?;
        let [aliases, count] = self.refs(entry.aliases.iter())?;
        let fields = [
            code(&GAMES, entry.game),
            code(&ITEM_KINDS, entry.kind),
            self.string(entry.id)?,
            self.string(entry.category)?,
            ja,
            en,
            base_ja,
            base_en,
            aliases,
            count,
            self.optional(entry.discriminator)?,
            self.optional(entry.trade_type)?,
        ];
        self.push(ITEMS, &fields);
        self.search(
            entry.name,
            entry.aliases.iter().chain(
                entry
                    .base_type
                    .into_iter()
                    .flat_map(|base| [base.en, base.ja]),
            ),
        )
    }

    fn stat(&mut self, entry: StatRef<'_>) -> io::Result<()> {
        let [ja, en] = self.label(entry.template)?;
        let [categories, count] = self.refs(entry.local_categories.iter())?;
        let fields = [
            code(&GAMES, entry.game),
            code(&STAT_KINDS, entry.kind),
            self.string(entry.stat_id)?,
            ja,
            en,
            categories,
            count,
        ];
        self.push(STATS, &fields);
        self.search(entry.template, std::iter::empty())
    }

    fn currency(&mut self, entry: CurrencyRef<'_>) -> io::Result<()> {
        let [ja, en] = self.label(entry.name)?;
        let [aliases, count] = self.refs(entry.aliases.iter())?;
        let fields = [
            code(&GAMES, entry.game),
            self.string(entry.id)?,
            self.optional(entry.category)?,
            self.string(entry.metadata_id)?,
            self.optional(entry.exchange_icon_stem)?,
            self.optional(entry.icon_path)?,
            ja,
            en,
            aliases,
            count,
        ];
        self.push(CURRENCIES, &fields);
        self.search(
            entry.name,
            entry.aliases.iter().chain([entry.id, entry.metadata_id]),
        )
    }

    fn pseudo(&mut self, rule: PseudoRef<'_>) -> io::Result<()> {
        let start = self.len(COMPONENTS)?;
        for component in rule.components.iter() {
            let id = self.string(component.stat_id)?;
            self.push(COMPONENTS, &[id]);
            self.sections[COMPONENTS].extend(component.weight.to_le_bytes());
        }
        let [ja, en] = self.label(rule.label)?;
        let fields = [
            code(&GAMES, rule.game),
            self.string(rule.pseudo_stat_id)?,
            ja,
            en,
            start,
            self.len(COMPONENTS)? - start,
        ];
        self.push(PSEUDOS, &fields);
        Ok(())
    }
}

fn encode(catalog: &Catalog) -> io::Result<Vec<u8>> {
    if catalog.schema_version != Catalog::SCHEMA_VERSION {
        return Err(invalid("unsupported catalog schema version"));
    }
    let mut encoder = Encoder::default();
    for item in catalog.items() {
        encoder.item(item)?;
    }
    for stat in catalog.stats() {
        encoder.stat(stat)?;
    }
    for currency in catalog.currencies() {
        encoder.currency(currency)?;
    }
    for rule in catalog.pseudo_rules() {
        encoder.pseudo(rule)?;
    }
    let mut bytes =
        Vec::with_capacity(HEADER_LEN + encoder.sections.iter().map(Vec::len).sum::<usize>());
    bytes.extend(MAGIC);
    bytes.extend(FORMAT_VERSION.to_le_bytes());
    bytes.extend(Catalog::SCHEMA_VERSION.to_le_bytes());
    for section in &encoder.sections {
        bytes.extend(narrow(section.len())?.to_le_bytes());
    }
    for section in encoder.sections {
        bytes.extend(section);
    }
    Ok(bytes)
}

fn code<T: Copy + PartialEq>(variants: &[T], value: T) -> u32 {
    variants
        .iter()
        .zip(0..)
        .find_map(|(variant, index)| (*variant == value).then_some(index))
        .unwrap_or(ABSENT)
}

fn narrow(value: usize) -> io::Result<u32> {
    u32::try_from(value).map_err(|_| invalid("catalog section exceeds 4 GiB"))
}

pub(crate) fn word(bytes: &[u8], index: usize) -> u32 {
    let (words, _) = bytes.as_chunks::<4>();
    u32::from_le_bytes(words[index])
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn modified(path: &Path) -> io::Result<Option<std::time::SystemTime>> {
    match fs::metadata(path) {
        Ok(metadata) => metadata.modified().map(Some),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn open_current(
    binary: &Path,
    json_time: Option<std::time::SystemTime>,
) -> io::Result<Option<CompiledCatalog>> {
    if modified(binary)?.is_some_and(|time| json_time.is_none_or(|json| time >= json)) {
        CompiledCatalog::open_mapped(binary).map(Some)
    } else {
        Ok(None)
    }
}

fn write_pair(catalog: &Catalog, encoded: &[u8], json: &Path) -> io::Result<std::path::PathBuf> {
    let binary = json.with_extension("bin");
    let _lock = lock_updates(&binary)?;
    let bytes = serde_json::to_vec(&CatalogCacheJson {
        import_revision: IMPORT_REVISION,
        catalog,
    })?;
    crate::atomic_file::write(json, &bytes)?;
    crate::atomic_file::write_at(&binary, encoded, modified(json)?)?;
    Ok(binary)
}

fn lock_updates(binary: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(binary.with_extension("lock"))?;
    file.lock()?;
    Ok(file)
}

#[cfg(test)]
mod tests;
