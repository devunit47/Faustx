use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use faustx_data::normalize;
use serde::{Deserialize, Serialize};

use crate::http::{HttpError, HttpTransport};
use crate::query::encode_segment;
use crate::{GameVersion, LocalizedText, MarketScope, ParsedItem};

const TTL: Duration = Duration::from_secs(600);
const MAX_ENTRIES: usize = 64;
const DISK_SCHEMA_VERSION: u32 = 1;
const DISK_RETENTION: Duration = Duration::from_hours(24);
const DISK_MAX_ENTRIES: usize = 128;
const POE1_CURRENCY_TYPES: &[&str] = &[
    "Currency",
    "Fragment",
    "ExchangeFragment",
    "Essence",
    "Oil",
    "Fossil",
    "Resonator",
    "DeliriumOrb",
    "Omen",
    "Tattoo",
    "Invitation",
    "DivinationCard",
    "Thread",
    "Astrolabe",
    "AllflameEmber",
    "Runegraft",
    "EnshroudingCrystal",
    "Artifact",
];
const POE2_TYPES: &[&str] = &[
    "Currency",
    "Fragments",
    "Runes",
    "SoulCores",
    "Essences",
    "Delirium",
    "Breach",
    "Ritual",
    "Expedition",
    "Abyss",
    "UncutGems",
    "Idols",
    "LineageSupportGems",
    "Verisium",
];
const UNIQUE_TYPES: &[&str] = &[
    "UniqueWeapon",
    "UniqueArmour",
    "UniqueAccessory",
    "UniqueJewel",
    "UniqueFlask",
    "UniqueMap",
];
const POE1_TYPES: &[&str] = &[
    "Currency",
    "Fragment",
    "ExchangeFragment",
    "Essence",
    "Oil",
    "Fossil",
    "Resonator",
    "DeliriumOrb",
    "Omen",
    "Tattoo",
    "Invitation",
    "Thread",
    "Astrolabe",
    "AllflameEmber",
    "Runegraft",
    "EnshroudingCrystal",
    "Artifact",
    "UniqueWeapon",
    "UniqueArmour",
    "UniqueAccessory",
    "UniqueJewel",
    "UniqueFlask",
    "UniqueMap",
    "DivinationCard",
    "SkillGem",
];

pub(crate) fn currency_types(game: GameVersion) -> &'static [&'static str] {
    match game {
        GameVersion::Poe1 => POE1_CURRENCY_TYPES,
        GameVersion::Poe2 => POE2_TYPES,
    }
}

pub(crate) fn all_types(game: GameVersion) -> &'static [&'static str] {
    match game {
        GameVersion::Poe1 => POE1_TYPES,
        GameVersion::Poe2 => POE2_TYPES,
    }
}

type RelatedItem = (&'static str, &'static [&'static str]);

fn related_group(game: GameVersion, name: &str) -> Option<&'static [RelatedItem]> {
    const FRAGMENTS: &[&str] = &["Fragment", "ExchangeFragment"];
    const POE1: &[&[RelatedItem]] = &[
        &[
            ("Fragment of the Phoenix", FRAGMENTS),
            ("Fragment of the Hydra", FRAGMENTS),
            ("Fragment of the Minotaur", FRAGMENTS),
            ("Fragment of the Chimera", FRAGMENTS),
            ("Fragment of Shape", FRAGMENTS),
        ],
        &[
            ("The Maven's Writ", FRAGMENTS),
            ("Cortex", &["UniqueMap"]),
            ("Synthesising Fragment", FRAGMENTS),
        ],
        &[
            ("Screaming Invitation", &["Invitation"]),
            ("Incandescent Invitation", &["Invitation"]),
            ("Writhing Invitation", &["Invitation"]),
            ("Polaric Invitation", &["Invitation"]),
        ],
        &[
            ("Simulacrum", FRAGMENTS),
            ("Simulacrum Splinter", FRAGMENTS),
        ],
    ];
    const POE2: &[&[RelatedItem]] = &[
        &[
            ("An Audience with the King", &["Ritual"]),
            ("Head of the King", &["Ritual"]),
            ("Breachstone", &["Breach"]),
            ("Simulacrum", &["Fragments"]),
        ],
        &[
            ("Ancient Crisis Fragment", &["Fragments"]),
            ("Faded Crisis Fragment", &["Fragments"]),
            ("Weathered Crisis Fragment", &["Fragments"]),
        ],
    ];
    let groups = match game {
        GameVersion::Poe1 => POE1,
        GameVersion::Poe2 => POE2,
    };
    groups.iter().copied().find(|group| {
        group
            .iter()
            .any(|(member, _)| name.eq_ignore_ascii_case(member))
    })
}

pub(crate) fn related_items(game: GameVersion, name: &str) -> impl Iterator<Item = RelatedItem> {
    related_group(game, name)
        .into_iter()
        .flat_map(|group| group.iter().copied())
        .filter(move |(member, _)| !name.eq_ignore_ascii_case(member))
        .take(4)
}

pub(crate) fn preferred_types(game: GameVersion, name: &str) -> &'static [&'static str] {
    if let Some((_, categories)) = related_group(game, name)
        .into_iter()
        .flatten()
        .find(|(member, _)| name.eq_ignore_ascii_case(member))
    {
        return categories;
    }
    match game {
        GameVersion::Poe1 if name.contains("essence of ") => &["Essence"],
        GameVersion::Poe1 if name.ends_with(" oil") => &["Oil"],
        GameVersion::Poe1 if name.ends_with(" fossil") => &["Fossil"],
        GameVersion::Poe1 if name.ends_with(" resonator") => &["Resonator"],
        GameVersion::Poe1 if name.ends_with(" delirium orb") => &["DeliriumOrb"],
        GameVersion::Poe1 if name.starts_with("omen of ") => &["Omen"],
        GameVersion::Poe1 if name.starts_with("tattoo of ") => &["Tattoo"],
        GameVersion::Poe1 if name.ends_with(" thread") => &["Thread"],
        GameVersion::Poe1 if name.ends_with(" astrolabe") => &["Astrolabe"],
        GameVersion::Poe1 if name.starts_with("allflame ember ") => &["AllflameEmber"],
        GameVersion::Poe1 if name.starts_with("runegraft of ") => &["Runegraft"],
        GameVersion::Poe1 if name.ends_with(" enshrouding crystal") => &["EnshroudingCrystal"],
        GameVersion::Poe1
            if matches!(
                name,
                "astragali" | "exotic coinage" | "scrap metal" | "burial medallion"
            ) =>
        {
            &["Artifact"]
        }
        GameVersion::Poe2 if name.ends_with(" rune") || name.contains(" rune of ") => &["Runes"],
        GameVersion::Poe2 if name.starts_with("soul core of ") => &["SoulCores"],
        GameVersion::Poe2 if name.starts_with("uncut ") => &["UncutGems"],
        GameVersion::Poe2 if name.starts_with("omen of ") => &["Ritual"],
        GameVersion::Poe2 if name.ends_with(" idol") || name.starts_with("idol of ") => &["Idols"],
        _ => &[],
    }
}

pub(crate) fn static_group_types(
    game: GameVersion,
    group: &str,
    normalized_name: &str,
) -> Option<&'static [&'static str]> {
    Some(match (game, group) {
        (_, "Currency") | (GameVersion::Poe1, "Catalysts" | "Keepers") => &["Currency"],
        (GameVersion::Poe1, "Cards") => &["DivinationCard"],
        (GameVersion::Poe1, "DeliriumOrbs") => &["DeliriumOrb"],
        (GameVersion::Poe1, "Essences") => &["Essence"],
        (GameVersion::Poe1, "Oils") => &["Oil"],
        (GameVersion::Poe1, "Delve") if normalized_name.contains("resonator") => {
            &["Resonator", "Fossil"]
        }
        (GameVersion::Poe1, "Delve") => &["Fossil", "Resonator"],
        (GameVersion::Poe1, "Ancestor") if normalized_name.starts_with("omen of ") => {
            &["Omen", "Tattoo"]
        }
        (GameVersion::Poe1, "Ancestor") => &["Tattoo", "Omen"],
        (GameVersion::Poe1, "Runegrafts") => &["Runegraft"],
        (GameVersion::Poe1, "EnshroudingCrystals") => &["EnshroudingCrystal"],
        (GameVersion::Poe1, "Expedition") => &["Artifact"],
        (GameVersion::Poe1, "Fragments") => match preferred_types(game, normalized_name) {
            ["Thread"] => &["Thread", "ExchangeFragment", "Fragment"],
            ["Astrolabe"] => &["Astrolabe", "ExchangeFragment", "Fragment"],
            ["AllflameEmber"] => &["AllflameEmber", "ExchangeFragment", "Fragment"],
            ["Invitation"] => &["Invitation", "ExchangeFragment", "Fragment"],
            ["Fragment", "ExchangeFragment"] => &[
                "Fragment",
                "ExchangeFragment",
                "Thread",
                "Astrolabe",
                "AllflameEmber",
                "Invitation",
            ],
            _ if normalized_name.contains("invitation") => {
                &["Invitation", "ExchangeFragment", "Fragment"]
            }
            _ => &[
                "ExchangeFragment",
                "Fragment",
                "Thread",
                "Astrolabe",
                "AllflameEmber",
                "Invitation",
            ],
        },
        (GameVersion::Poe2, "Fragments") => &["Fragments"],
        (GameVersion::Poe2, "Verisium") => &["Verisium"],
        (GameVersion::Poe2, "Runes") => &["Runes", "SoulCores"],
        (GameVersion::Poe2, "Expedition") => &["Expedition", "Idols", "Runes"],
        (GameVersion::Poe2, "Vaal") => &["Currency", "SoulCores"],
        (GameVersion::Poe2, "Delirium") if normalized_name == "simulacrum" => {
            &["Fragments", "Delirium"]
        }
        (GameVersion::Poe2, "Delirium") => &["Delirium", "Fragments"],
        (GameVersion::Poe2, "Breach") => &["Breach"],
        (GameVersion::Poe2, "Ritual") => &["Ritual", "Fragments", "Idols", "SoulCores"],
        (GameVersion::Poe2, "Abyss") => &["Abyss"],
        (GameVersion::Poe2, "Essences") => &["Essences"],
        (GameVersion::Poe2, "UncutGems") => &["UncutGems"],
        (GameVersion::Poe2, "LineageSupportGems") => &["LineageSupportGems"],
        _ => return None,
    })
}

pub(crate) fn unique_types(category: &str) -> &'static [&'static str] {
    match category.split('.').next().unwrap_or_default() {
        "weapon" => &["UniqueWeapon"],
        "armour" => &["UniqueArmour"],
        "accessory" => &["UniqueAccessory"],
        "jewel" => &["UniqueJewel"],
        "flask" => &["UniqueFlask"],
        "map" => &["UniqueMap"],
        _ => UNIQUE_TYPES,
    }
}

pub(crate) fn poe2_unique_types(category: &str) -> &'static [&'static str] {
    match category.split('.').next().unwrap_or_default() {
        "weapon" => &["UniqueWeapons"],
        "armour" => &["UniqueArmours"],
        "accessory" => &["UniqueAccessories"],
        "flask" if category == "flask.charm" => &["UniqueCharms"],
        "flask" => &["UniqueFlasks"],
        "jewel" => &["UniqueJewels"],
        "sanctum" => &["UniqueSanctumRelics"],
        "map" if category == "map.tablet" => &["UniqueTablets"],
        _ => &[],
    }
}

#[derive(Clone, Copy, Debug)]
pub enum ReferenceTarget<'a> {
    Name(&'a str),
    Item(&'a ParsedItem),
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReferenceSource {
    CustomRate,
    OfficialExchange,
    PoeNinja,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ReferencePrice {
    pub name: String,
    pub source: ReferenceSource,
    pub base_amount: f64,
    pub base_currency: String,
    pub divine_amount: Option<f64>,
    pub change_7d_percent: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trend_currency: Option<String>,
    pub listing_count: Option<u64>,
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_url: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sparkline_7d: Vec<Option<f64>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub related: Vec<RelatedReferencePrice>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(untagged)]
pub enum ReferencePriceResult {
    Quote(Box<ReferencePrice>),
    Unidentified {
        unidentified_candidates: Vec<UnidentifiedCandidate>,
    },
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct UnidentifiedCandidate {
    pub name: LocalizedText,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<ReferencePrice>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct RelatedReferencePrice {
    pub name: String,
    pub localized_name: Option<LocalizedText>,
    pub base_amount: f64,
    pub base_currency: String,
    pub divine_amount: Option<f64>,
    pub change_7d_percent: Option<f64>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReferenceError {
    Unavailable,
    Http(HttpError),
    Status(u16),
}

impl fmt::Display for ReferenceError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable => {
                out.write_str("Reference price unavailable for this item or market")
            }
            Self::Http(error) => write!(out, "poe.ninja: {error}"),
            Self::Status(status) => write!(out, "poe.ninja HTTP {status}"),
        }
    }
}

impl std::error::Error for ReferenceError {}

#[derive(Deserialize)]
struct Overview {
    lines: Vec<OverviewRow>,
    #[serde(default, rename = "currencyDetails")]
    currency_details: Vec<StashCurrencyDetails>,
    #[serde(skip)]
    primary_rates: Option<(f64, Option<f64>)>,
}

#[derive(Deserialize)]
struct StashCurrencyDetails {
    name: String,
    icon: Option<String>,
    image: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OverviewRow {
    #[serde(alias = "currencyTypeName")]
    name: String,
    #[serde(
        rename = "chaosValue",
        alias = "chaosEquivalent",
        alias = "primaryValue"
    )]
    base_value: f64,
    divine_value: Option<f64>,
    icon: Option<String>,
    image: Option<String>,
    listing_count: Option<u64>,
    #[serde(alias = "spark_line")]
    spark_line: Option<SparkLine>,
    #[serde(alias = "receive_spark_line")]
    receive_spark_line: Option<SparkLine>,
    #[serde(alias = "pay_spark_line")]
    pay_spark_line: Option<SparkLine>,
    #[serde(skip)]
    trend_in_base: Option<bool>,
    #[serde(skip)]
    trend_currency: Option<String>,
    receive: Option<CurrencySide>,
    pay: Option<CurrencySide>,
    base_type: Option<String>,
    gem_level: Option<u32>,
    gem_quality: Option<u32>,
    corrupted: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SparkLine {
    #[serde(alias = "total_change")]
    total_change: Option<f64>,
    data: Vec<Option<f64>>,
}

impl SparkLine {
    fn has_points(&self) -> bool {
        self.data
            .iter()
            .flatten()
            .filter(|value| value.is_finite())
            .nth(1)
            .is_some()
    }
}

#[derive(Deserialize)]
struct CurrencySide {
    listing_count: Option<u64>,
}

#[derive(Deserialize)]
struct ExchangeOverview {
    core: ExchangeCurrencies,
    items: Vec<ExchangeItem>,
    lines: Vec<ExchangeTrade>,
}

#[derive(Deserialize)]
struct ExchangeCurrencies {
    primary: String,
    rates: HashMap<String, f64>,
    #[serde(default)]
    items: Vec<ExchangeItem>,
}

#[derive(Deserialize)]
struct ExchangeItem {
    id: String,
    name: String,
    icon: Option<String>,
    image: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExchangeTrade {
    id: String,
    primary_value: f64,
    max_volume_currency: Option<String>,
    sparkline: Option<SparkLine>,
}

impl ExchangeCurrencies {
    fn units_per_primary(&self, currency: &str) -> Option<f64> {
        if self.primary == currency {
            return Some(1.0);
        }
        self.rates
            .get(currency)
            .copied()
            .filter(|value| positive(*value))
    }
}

impl ExchangeOverview {
    fn into_overview(self, game: GameVersion, category: &str) -> Overview {
        let base = match game {
            GameVersion::Poe1 => "chaos",
            GameVersion::Poe2 => "exalted",
        };
        let base_rate = self.core.units_per_primary(base);
        let divine_rate = self.core.units_per_primary("divine");
        let items: HashMap<_, _> = self
            .core
            .items
            .into_iter()
            .chain(self.items)
            .map(|item| (item.id.clone(), item))
            .collect();
        let mut overview = Overview {
            primary_rates: base_rate.map(|rate| (rate, divine_rate)),
            currency_details: Vec::new(),
            lines: self
                .lines
                .into_iter()
                .filter_map(|trade| {
                    let primary_value = match trade.id.as_str() {
                        id if id == base => 1.0 / base_rate?,
                        "divine" => divine_rate.map_or(trade.primary_value, |rate| 1.0 / rate),
                        _ => trade.primary_value,
                    };
                    let item = items.get(&trade.id)?;
                    let trend_currency =
                        trade
                            .max_volume_currency
                            .as_deref()
                            .and_then(|id| match id {
                                "chaos" => Some("Chaos Orb".into()),
                                "exalted" => Some("Exalted Orb".into()),
                                "divine" => Some("Divine Orb".into()),
                                _ => items.get(id).map(|item| item.name.clone()),
                            });
                    Some(OverviewRow {
                        name: item.name.clone(),
                        icon: icon_url(item.icon.as_deref(), item.image.as_deref()),
                        base_value: if trade.id == base {
                            1.0
                        } else {
                            primary_value * base_rate?
                        },
                        divine_value: if trade.id == "divine" {
                            Some(1.0)
                        } else {
                            divine_rate.map(|rate| primary_value * rate)
                        },
                        // A PoE1 percentage has historically described the Chaos pair.
                        trend_in_base: (game == GameVersion::Poe1)
                            .then(|| trade.max_volume_currency.as_deref() == Some(base)),
                        trend_currency,
                        spark_line: trade.sparkline,
                        ..OverviewRow::default()
                    })
                })
                .collect(),
        };
        for (id, name, value) in [
            (base, base_currency(game), base_rate.map(|_| 1.0)),
            (
                "divine",
                "Divine Orb",
                base_rate
                    .zip(divine_rate)
                    .map(|(base, divine)| base / divine),
            ),
        ] {
            if category == "Currency"
                && let Some(base_value) = value
                && !overview.lines.iter().any(|row| row.name == name)
            {
                overview.lines.push(OverviewRow {
                    name: name.into(),
                    base_value,
                    divine_value: if id == base {
                        base_rate
                            .zip(divine_rate)
                            .map(|(base, divine)| divine / base)
                    } else {
                        Some(1.0)
                    },
                    icon: items
                        .get(id)
                        .and_then(|item| icon_url(item.icon.as_deref(), item.image.as_deref())),
                    ..OverviewRow::default()
                });
            }
        }
        overview
    }
}

fn icon_url(icon: Option<&str>, image: Option<&str>) -> Option<String> {
    icon.and_then(crate::icon_cache::official_icon_url)
        .or_else(|| image.and_then(crate::icon_cache::official_icon_url))
}

impl Overview {
    fn icon(&self, line: &OverviewRow) -> Option<String> {
        icon_url(line.icon.as_deref(), line.image.as_deref()).or_else(|| {
            let details = self
                .currency_details
                .iter()
                .find(|details| details.name == line.name)?;
            icon_url(details.icon.as_deref(), details.image.as_deref())
        })
    }
}

pub(crate) const fn base_currency(game: GameVersion) -> &'static str {
    match game {
        GameVersion::Poe1 => "Chaos Orb",
        GameVersion::Poe2 => "Exalted Orb",
    }
}

impl OverviewRow {
    fn divine_amount(&self, divine_in_base: Option<f64>) -> Option<f64> {
        self.divine_value
            .filter(|value| positive(*value))
            .or_else(|| {
                divine_in_base
                    .map(|rate| self.base_value / rate)
                    .filter(|value| positive(*value))
            })
    }

    fn listing_count(&self) -> Option<u64> {
        self.listing_count.or_else(|| {
            self.receive
                .iter()
                .chain(&self.pay)
                .find_map(|side| side.listing_count)
        })
    }

    fn trend(&self) -> Option<&SparkLine> {
        let trends = [
            &self.spark_line,
            &self.receive_spark_line,
            &self.pay_spark_line,
        ];
        trends
            .into_iter()
            .flatten()
            .find(|trend| trend.has_points())
            .or_else(|| trends.into_iter().flatten().next())
    }

    fn trend_currency(&self, game: GameVersion) -> Option<String> {
        self.trend_currency.clone().or_else(|| {
            (game == GameVersion::Poe1 && self.trend_in_base.is_none())
                .then(|| base_currency(game).into())
        })
    }
}

struct CachedOverview {
    expires_at: Instant,
    etag: Option<String>,
    overview: Overview,
}

#[derive(Deserialize, Serialize)]
struct DiskOverview {
    schema_version: u32,
    url: String,
    fetched_at_unix_secs: u64,
    etag: Option<String>,
    body: String,
}

struct PoeNinjaDiskCache {
    directory: PathBuf,
}

impl PoeNinjaDiskCache {
    fn path(&self, url: &str) -> PathBuf {
        let hash = url.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
        self.directory.join(format!("{hash:016x}.json"))
    }

    fn load(&self, url: &str) -> Option<(DiskOverview, Duration)> {
        let bytes = fs::read(self.path(url)).ok()?;
        let entry: DiskOverview = serde_json::from_slice(&bytes).ok()?;
        if entry.schema_version != DISK_SCHEMA_VERSION || entry.url != url {
            return None;
        }
        let age = unix_secs()?.checked_sub(entry.fetched_at_unix_secs)?;
        Some((entry, Duration::from_secs(age)))
    }

    fn save(&self, entry: &DiskOverview) -> Option<()> {
        let bytes = serde_json::to_vec(entry).ok()?;
        let path = self.path(&entry.url);
        fs::create_dir_all(&self.directory).ok()?;
        crate::atomic_file::write(&path, &bytes).ok()?;
        self.prune(&path);
        Some(())
    }

    fn files(&self) -> impl Iterator<Item = fs::DirEntry> {
        fs::read_dir(&self.directory)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| {
                entry.file_type().is_ok_and(|kind| kind.is_file())
                    && entry.file_name().to_str().is_some_and(|name| {
                        name.strip_suffix(".json").is_some_and(|stem| {
                            stem.len() == 16 && stem.bytes().all(|byte| byte.is_ascii_hexdigit())
                        })
                    })
            })
    }

    fn prune(&self, saved_path: &Path) {
        let now = SystemTime::now();
        let mut retained = Vec::new();
        for entry in self.files() {
            let path = entry.path();
            if path == saved_path {
                continue;
            }
            let modified = entry.metadata().and_then(|meta| meta.modified());
            let modified = modified.unwrap_or(UNIX_EPOCH);
            if now
                .duration_since(modified)
                .is_ok_and(|age| age > DISK_RETENTION)
            {
                drop(fs::remove_file(path));
            } else {
                retained.push((modified, path));
            }
        }
        retained.sort_unstable();
        let excess = retained.len().saturating_sub(DISK_MAX_ENTRIES - 1);
        for (_, path) in retained.into_iter().take(excess) {
            drop(fs::remove_file(path));
        }
    }
}

fn unix_secs() -> Option<u64> {
    Some(SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs())
}

pub struct PoeNinjaClient {
    transport: Arc<dyn HttpTransport>,
    cache: HashMap<String, CachedOverview>,
    disk: Option<PoeNinjaDiskCache>,
    retry_at: Option<Instant>,
}

impl fmt::Debug for PoeNinjaClient {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("PoeNinjaClient").finish_non_exhaustive()
    }
}

impl PoeNinjaClient {
    #[must_use]
    pub fn new(transport: Arc<dyn HttpTransport>) -> Self {
        Self::with_cache_directory(transport, None)
    }

    #[must_use]
    pub fn with_cache_directory(
        transport: Arc<dyn HttpTransport>,
        directory: Option<PathBuf>,
    ) -> Self {
        Self {
            transport,
            cache: HashMap::new(),
            disk: directory.map(|directory| PoeNinjaDiskCache { directory }),
            retry_at: None,
        }
    }

    pub(crate) fn set_cache_directory(&mut self, directory: Option<PathBuf>) {
        self.disk = directory.map(|directory| PoeNinjaDiskCache { directory });
    }

    /// Clears in-memory overviews and removes disk entries on a best-effort basis.
    pub fn clear_cache(&mut self) {
        self.cache.clear();
        if let Some(disk) = &self.disk {
            for entry in disk.files() {
                drop(fs::remove_file(entry.path()));
            }
        }
    }

    pub(crate) fn lookup_best_effort(
        &mut self,
        market: &MarketScope,
        name: &str,
        categories: &[&str],
        base_type: Option<&str>,
        offline: &mut bool,
    ) -> Option<ReferencePrice> {
        let cached = self.lookup(market, name, categories, base_type, None, true);
        cached.ok().or_else(|| {
            if *offline {
                return None;
            }
            match self.lookup(market, name, categories, base_type, None, false) {
                Ok(quote) => Some(quote),
                Err(ReferenceError::Unavailable) => None,
                Err(_) => {
                    *offline = true;
                    None
                }
            }
        })
    }

    pub(crate) fn lookup(
        &mut self,
        market: &MarketScope,
        name: &str,
        categories: &[&str],
        base_type: Option<&str>,
        item: Option<&ParsedItem>,
        offline: bool,
    ) -> Result<ReferencePrice, ReferenceError> {
        let name = normalize(name);
        let base_type = base_type.map(normalize);
        let mut divine_rate = self.cached_currency_rate(market, "Divine Orb");
        let preferred = preferred_types(market.game, &name);
        let categories = preferred
            .iter()
            .filter(|category| categories.contains(category))
            .chain(
                categories
                    .iter()
                    .filter(|category| !preferred.contains(category)),
            );
        for &category in categories {
            let Some(overview) = self.overview(market, category, offline, Instant::now())? else {
                continue;
            };
            if category == "Currency" {
                divine_rate = overview
                    .lines
                    .iter()
                    .find(|row| normalize(&row.name) == "divine orb" && positive(row.base_value))
                    .map(|row| row.base_value)
                    .or(divine_rate);
            }
            // The PoE1 stash overview omits the Chaos row, although its prices use Chaos.
            let implied_base = (category == "Currency"
                && market.game == GameVersion::Poe1
                && name == "chaos orb"
                && divine_rate.is_some())
            .then(|| OverviewRow {
                name: "Chaos Orb".into(),
                base_value: 1.0,
                ..OverviewRow::default()
            });
            if let Some(line) = overview
                .lines
                .iter()
                .filter(|line| {
                    normalize(&line.name) == name
                        && positive(line.base_value)
                        && base_type.as_ref().is_none_or(|base| {
                            line.base_type
                                .as_deref()
                                .is_none_or(|value| normalize(value) == *base)
                        })
                        && (category != "SkillGem"
                            || item.is_none_or(|item| gem_matches(line, item)))
                })
                .max_by_key(|line| line.listing_count().unwrap_or_default())
                .or(implied_base.as_ref())
            {
                let trend = line.trend();
                let mut price = ReferencePrice {
                    name: line.name.clone(),
                    source: ReferenceSource::PoeNinja,
                    base_amount: line.base_value,
                    base_currency: base_currency(market.game).into(),
                    divine_amount: line.divine_amount(divine_rate),
                    change_7d_percent: trend
                        .filter(|trend| line.trend_in_base != Some(false) && trend.has_points())
                        .and_then(|trend| trend.total_change)
                        .filter(|change| change.is_finite()),
                    trend_currency: trend.and_then(|_| line.trend_currency(market.game)),
                    listing_count: line.listing_count(),
                    note: None,
                    icon_url: overview.icon(line),
                    sparkline_7d: trend.map_or_else(Vec::new, |trend| {
                        trend
                            .data
                            .iter()
                            .map(|point| point.filter(|point| point.is_finite()))
                            .collect()
                    }),
                    related: Vec::new(),
                };
                if market.game == GameVersion::Poe2 && category.starts_with("Unique") {
                    let (base_rate, divine_rate) = self
                        .overview(market, "Currency", offline, Instant::now())?
                        .and_then(|overview| overview.primary_rates)
                        .ok_or(ReferenceError::Unavailable)?;
                    price.divine_amount = divine_rate
                        .map(|rate| price.base_amount * rate)
                        .filter(|value| positive(*value));
                    price.base_amount *= base_rate;
                    if !positive(price.base_amount) {
                        return Err(ReferenceError::Unavailable);
                    }
                }
                return Ok(price);
            }
        }
        Err(ReferenceError::Unavailable)
    }

    pub(crate) fn cached_currency_rate(&self, market: &MarketScope, name: &str) -> Option<f64> {
        let name = normalize(name);
        let now = Instant::now();
        let categories = match market.game {
            GameVersion::Poe1 => &["Currency", "Fragment", "ExchangeFragment"][..],
            GameVersion::Poe2 => &["Currency", "Fragments"][..],
        };
        categories.iter().find_map(|category| {
            let rate = |overview: &Overview| {
                overview.lines.iter().find_map(|row| {
                    (normalize(&row.name) == name && positive(row.base_value))
                        .then_some(row.base_value)
                })
            };
            let (url, exchange) = overview_url(market, category);
            if let Some(entry) = self.fresh_overview(&url, now) {
                return rate(entry);
            }
            let (entry, age) = self.disk.as_ref()?.load(&url)?;
            if age >= TTL {
                return None;
            }
            rate(&decode_overview(&entry.body, market.game, category, exchange).ok()?)
        })
    }

    pub(crate) fn divine_in_base(&mut self, market: &MarketScope, offline: bool) -> Option<f64> {
        self.cached_currency_rate(market, "Divine Orb").or_else(|| {
            self.lookup(market, "Divine Orb", &["Currency"], None, None, offline)
                .ok()
                .map(|quote| quote.base_amount)
        })
    }

    fn overview(
        &mut self,
        market: &MarketScope,
        category: &str,
        offline: bool,
        now: Instant,
    ) -> Result<Option<&Overview>, ReferenceError> {
        let (url, exchange) = overview_url(market, category);
        if self.fresh_overview(&url, now).is_some() {
            return Ok(self.fresh_overview(&url, now));
        }
        let disk_entry = self.disk.as_ref().and_then(|disk| disk.load(&url));
        let decode = |body: &str| decode_overview(body, market.game, category, exchange);
        let stale = if let Some((entry, age)) = disk_entry
            && (!offline || age < TTL)
            && let Ok(overview) = decode(&entry.body)
        {
            if age < TTL {
                self.insert_overview(
                    url.clone(),
                    overview,
                    entry.etag,
                    now,
                    TTL.saturating_sub(age),
                );
                return Ok(self.fresh_overview(&url, now));
            }
            Some((entry, overview))
        } else {
            None
        };
        if offline {
            return Ok(None);
        }
        if self.retry_at.is_some_and(|retry_at| now < retry_at) {
            return Err(ReferenceError::Status(429));
        }
        let etag = if self.disk.is_some() {
            stale.as_ref().and_then(|(entry, _)| entry.etag.as_deref())
        } else {
            self.cache.get(&url).and_then(|entry| entry.etag.as_deref())
        };
        let response = match etag {
            Some(etag) => self.transport.get_if_changed(&url, etag),
            None => self.transport.get(&url),
        }
        .map_err(ReferenceError::Http)?;
        if response.status == 304 && etag.is_some() {
            if let Some((mut entry, overview)) = stale {
                if let Some(etag) = response.headers.get("etag") {
                    entry.etag = Some(etag.clone());
                }
                if let Some(disk) = &self.disk
                    && let Some(timestamp) = unix_secs()
                {
                    entry.fetched_at_unix_secs = timestamp;
                    let _ = disk.save(&entry);
                }
                self.insert_overview(url.clone(), overview, entry.etag, now, TTL);
            } else if let Some(entry) = self.cache.get_mut(&url) {
                entry.expires_at = now + TTL;
            }
        } else {
            if !response.is_success() {
                if response.status == 429 {
                    let delay = response
                        .headers
                        .get("retry-after")
                        .and_then(|value| value.parse().ok())
                        .map_or(TTL, Duration::from_secs);
                    let received_at = now.max(Instant::now());
                    self.retry_at = received_at
                        .checked_add(delay)
                        .or_else(|| received_at.checked_add(TTL));
                }
                return Err(ReferenceError::Status(response.status));
            }
            let overview = decode(&response.body)
                .map_err(|error| ReferenceError::Http(HttpError::Decode(error.to_string())))?;
            let etag = response.headers.get("etag").cloned();
            if let Some(disk) = &self.disk
                && let Some(fetched_at_unix_secs) = unix_secs()
            {
                let _ = disk.save(&DiskOverview {
                    schema_version: DISK_SCHEMA_VERSION,
                    url: url.clone(),
                    fetched_at_unix_secs,
                    etag: etag.clone(),
                    body: response.body,
                });
            }
            self.insert_overview(url.clone(), overview, etag, now, TTL);
        }
        Ok(self.fresh_overview(&url, now))
    }

    fn fresh_overview(&self, url: &str, now: Instant) -> Option<&Overview> {
        self.cache
            .get(url)
            .filter(|entry| now < entry.expires_at)
            .map(|entry| &entry.overview)
    }

    fn insert_overview(
        &mut self,
        url: String,
        overview: Overview,
        etag: Option<String>,
        now: Instant,
        remaining: Duration,
    ) {
        self.cache.retain(|_, entry| now < entry.expires_at);
        if self.cache.len() >= MAX_ENTRIES
            && !self.cache.contains_key(&url)
            && let Some(oldest) = self
                .cache
                .iter()
                .min_by_key(|(_, entry)| entry.expires_at)
                .map(|(key, _)| key.clone())
        {
            self.cache.remove(&oldest);
        }
        self.cache.insert(
            url,
            CachedOverview {
                expires_at: now + remaining,
                etag,
                overview,
            },
        );
    }
}

fn decode_overview(
    body: &str,
    game: GameVersion,
    category: &str,
    exchange: bool,
) -> serde_json::Result<Overview> {
    if exchange {
        serde_json::from_str::<ExchangeOverview>(body)
            .map(|overview| overview.into_overview(game, category))
    } else {
        serde_json::from_str(body)
    }
}

fn overview_url(market: &MarketScope, category: &str) -> (String, bool) {
    let (game, endpoint) = match (market.game, category) {
        (GameVersion::Poe2, category) if category.starts_with("Unique") => {
            ("poe2", "stash/current/item")
        }
        (GameVersion::Poe2, _) => ("poe2", "exchange/current"),
        (GameVersion::Poe1, "Currency" | "Fragment") => ("poe1", "stash/current/currency"),
        (
            GameVersion::Poe1,
            "UniqueWeapon" | "UniqueArmour" | "UniqueAccessory" | "UniqueJewel" | "UniqueFlask"
            | "UniqueMap" | "SkillGem" | "Invitation",
        ) => ("poe1", "stash/current/item"),
        (GameVersion::Poe1, _) => ("poe1", "exchange/current"),
    };
    let league = encode_segment(&market.league);
    let category = if category == "ExchangeFragment" {
        "Fragment"
    } else {
        category
    };
    (
        format!(
            "https://poe.ninja/{game}/api/economy/{endpoint}/overview?league={league}&type={category}"
        ),
        endpoint == "exchange/current",
    )
}

pub(crate) fn positive(value: f64) -> bool {
    value.is_finite() && value > 0.0
}

fn gem_matches(line: &OverviewRow, item: &ParsedItem) -> bool {
    item.gem_level()
        .is_none_or(|level| line.gem_level == Some(level))
        && line.gem_quality.unwrap_or_default() == item.quality.unwrap_or_default()
        && line.corrupted.unwrap_or_default() == item.flags.corrupted
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use serde_json::Value;

    use super::*;
    use crate::http::HttpResponse;

    #[test]
    fn poe1_overviews_never_select_retired_scarab_category() {
        let game = GameVersion::Poe1;
        assert!(!currency_types(game).contains(&"Scarab"));
        assert!(!all_types(game).contains(&"Scarab"));
        assert!(preferred_types(game, "expedition scarab").is_empty());
    }

    #[test]
    fn poe2_exchange_converts_both_primary_units() -> serde_json::Result<()> {
        for (primary, rates, primary_value) in [
            ("divine", serde_json::json!({"exalted": 200.0}), 0.05),
            ("exalted", serde_json::json!({"divine": 0.005}), 10.0),
        ] {
            let raw: ExchangeOverview = serde_json::from_value(serde_json::json!({
                "core": {"primary": primary, "rates": rates, "items":[
                    {"id":"exalted","name":"Exalted Orb","image":"/gen/image/test/Exalted.png"},
                    {"id":"divine","name":"Divine Orb"}
                ]},
                "items":[{"id":"desert-rune","name":"Desert Rune"}],
                "lines":[
                    {"id":"desert-rune","primaryValue":primary_value,
                        "sparkline":{"data":[0.0,null,5.0],"totalChange":5.0}},
                    {"id":"exalted","primaryValue":0.0049},
                    {"id":"divine","primaryValue":201.0}
                ]
            }))?;
            let overview = raw.into_overview(GameVersion::Poe2, "Currency");
            assert_eq!(overview.lines.len(), 3);
            assert_eq!(
                overview.icon(&overview.lines[1]).as_deref(),
                Some("https://web.poecdn.com/gen/image/test/Exalted.png")
            );
            for (row, (base, divine)) in
                overview
                    .lines
                    .iter()
                    .zip([(10.0, 0.05), (1.0, 0.005), (200.0, 1.0)])
            {
                assert!((row.base_value - base).abs() < 1e-9);
                assert!(
                    row.divine_value
                        .is_some_and(|value| (value - divine).abs() < 1e-9)
                );
            }
            assert_eq!(
                overview.lines[0].trend().map(|trend| trend.data.as_slice()),
                Some(&[Some(0.0), None, Some(5.0)][..])
            );
        }
        Ok(())
    }

    #[test]
    fn older_reference_payload_defaults_to_empty_trend_and_related() -> serde_json::Result<()> {
        let price: ReferencePrice = serde_json::from_value(serde_json::json!({
            "name":"Divine Orb", "source":"poe_ninja", "base_amount":200.0, "base_currency":"Chaos Orb"
        }))?;
        assert!(price.sparkline_7d.is_empty());
        assert_eq!(price.trend_currency, None);
        assert!(price.related.is_empty());
        assert_eq!(price.icon_url, None);
        let encoded = serde_json::to_value(price)?;
        assert!(encoded.get("sparkline_7d").is_none());
        assert!(encoded.get("trend_currency").is_none());
        assert!(encoded.get("related").is_none());
        assert!(encoded.get("icon_url").is_none());
        Ok(())
    }

    #[derive(Default)]
    struct Transport {
        gets: AtomicUsize,
        conditional_gets: AtomicUsize,
    }

    impl HttpTransport for Transport {
        fn get(&self, _url: &str) -> Result<HttpResponse, HttpError> {
            self.gets.fetch_add(1, Ordering::Relaxed);
            Ok(HttpResponse {
                status: 200,
                headers: BTreeMap::from([("etag".into(), "\"sample\"".into())]),
                body: r#"{"lines":[{"name":"Sample","chaosValue":1}]}"#.into(),
            })
        }

        fn get_if_changed(&self, _url: &str, etag: &str) -> Result<HttpResponse, HttpError> {
            assert_eq!(etag, "\"sample\"");
            self.conditional_gets.fetch_add(1, Ordering::Relaxed);
            Ok(HttpResponse {
                status: 304,
                headers: BTreeMap::new(),
                body: String::new(),
            })
        }

        fn post_json(&self, _url: &str, _body: &Value) -> Result<HttpResponse, HttpError> {
            Err(HttpError::Transport("unexpected POST".into()))
        }
    }

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> std::io::Result<Self> {
            static SEQUENCE: AtomicUsize = AtomicUsize::new(0);
            let stamp = SystemTime::now().duration_since(UNIX_EPOCH);
            let path = std::env::temp_dir().join(format!(
                "faustx-poe-ninja-{}-{}-{}",
                std::process::id(),
                stamp.unwrap_or_default().as_nanos(),
                SEQUENCE.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path)?;
            Ok(Self(path))
        }

        fn client(&self, transport: &Arc<Transport>) -> PoeNinjaClient {
            PoeNinjaClient::with_cache_directory(transport.clone(), Some(self.0.clone()))
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            drop(fs::remove_dir_all(&self.0));
        }
    }

    fn disk_market() -> MarketScope {
        MarketScope {
            game: GameVersion::Poe1,
            league: "League: Example / 東京".into(),
        }
    }

    fn disk_quote(
        client: &mut PoeNinjaClient,
        offline: bool,
    ) -> Result<Option<&Overview>, ReferenceError> {
        client.overview(&disk_market(), "Currency", offline, Instant::now())
    }

    #[test]
    fn fresh_disk_cache_survives_restart_and_can_be_cleared()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = TestDirectory::new()?;
        let transport = Arc::new(Transport::default());
        assert!(disk_quote(&mut directory.client(&transport), false)?.is_some());
        for offline in [true, false] {
            let mut client = directory.client(&transport);
            assert_eq!(
                client.cached_currency_rate(&disk_market(), "sample"),
                Some(1.0)
            );
            assert!(disk_quote(&mut client, offline)?.is_some());
            assert_eq!(client.cache.len(), 1);
        }
        assert_eq!(transport.gets.load(Ordering::Relaxed), 1);
        assert_eq!(transport.conditional_gets.load(Ordering::Relaxed), 0);

        let mut client = directory.client(&transport);
        assert!(disk_quote(&mut client, true)?.is_some());
        client.clear_cache();
        assert!(disk_quote(&mut client, true)?.is_none());
        assert!(disk_quote(&mut directory.client(&transport), true)?.is_none());
        assert!(disk_quote(&mut client, false)?.is_some());
        assert_eq!(transport.gets.load(Ordering::Relaxed), 2);
        Ok(())
    }

    #[test]
    fn stale_disk_cache_revalidates_and_refreshes_timestamp()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = TestDirectory::new()?;
        let transport = Arc::new(Transport::default());
        assert!(disk_quote(&mut directory.client(&transport), false)?.is_some());
        let disk = PoeNinjaDiskCache {
            directory: directory.0.clone(),
        };
        let url = overview_url(&disk_market(), "Currency").0;
        let path = disk.path(&url);
        let mut saved: DiskOverview = serde_json::from_slice(&fs::read(&path)?)?;
        saved.fetched_at_unix_secs -= TTL.as_secs() + 1;
        fs::write(&path, serde_json::to_vec(&saved)?)?;

        let mut client = directory.client(&transport);
        assert!(disk_quote(&mut client, true)?.is_none());
        assert_eq!(client.cached_currency_rate(&disk_market(), "sample"), None);
        assert_eq!(transport.conditional_gets.load(Ordering::Relaxed), 0);
        let restored = disk_quote(&mut client, false)?.and_then(|overview| overview.lines.first());
        assert_eq!(restored.map(|row| row.name.as_str()), Some("Sample"));
        assert_eq!(transport.gets.load(Ordering::Relaxed), 1);
        assert_eq!(transport.conditional_gets.load(Ordering::Relaxed), 1);
        let refreshed: DiskOverview = serde_json::from_slice(&fs::read(&path)?)?;
        assert!(refreshed.fetched_at_unix_secs > saved.fetched_at_unix_secs);
        assert_eq!(refreshed.body, saved.body);
        assert_eq!(refreshed.etag, saved.etag);
        assert!(disk_quote(&mut directory.client(&transport), true)?.is_some());
        Ok(())
    }

    #[test]
    fn invalid_disk_entries_are_cache_misses() -> Result<(), Box<dyn std::error::Error>> {
        let directory = TestDirectory::new()?;
        let transport = Arc::new(Transport::default());
        assert!(disk_quote(&mut directory.client(&transport), false)?.is_some());
        let disk = PoeNinjaDiskCache {
            directory: directory.0.clone(),
        };
        let url = overview_url(&disk_market(), "Currency").0;
        let path = disk.path(&url);
        let valid: Value = serde_json::from_slice(&fs::read(&path)?)?;
        for (key, invalid) in [
            ("schema_version", Value::from(DISK_SCHEMA_VERSION + 1)),
            ("url", Value::from("https://poe.ninja/other")),
            ("body", Value::from("invalid JSON")),
            ("fetched_at_unix_secs", Value::from(u64::MAX)),
            ("", Value::Null),
        ] {
            let mut corrupted = valid.clone();
            corrupted[key] = invalid;
            let bytes = if key.is_empty() {
                b"invalid JSON".to_vec()
            } else {
                serde_json::to_vec(&corrupted)?
            };
            fs::write(&path, bytes)?;
            let mut client = directory.client(&transport);
            assert!(disk_quote(&mut client, true)?.is_none(), "{key}");
            assert!(disk_quote(&mut client, false)?.is_some(), "{key}");
        }
        assert_eq!(transport.gets.load(Ordering::Relaxed), 6);
        assert_eq!(transport.conditional_gets.load(Ordering::Relaxed), 0);
        Ok(())
    }

    #[test]
    fn writes_prune_old_and_excess_cache_files() -> Result<(), Box<dyn std::error::Error>> {
        let directory = TestDirectory::new()?;
        let transport = Arc::new(Transport::default());
        let disk = PoeNinjaDiskCache {
            directory: directory.0.clone(),
        };
        let old = disk.path("old");
        let excess = disk.path("excess");
        let unrelated = directory.0.join("unrelated.json");
        let now = SystemTime::now();
        for (path, age) in [
            (&old, DISK_RETENTION + Duration::from_secs(1)),
            (&excess, Duration::from_hours(1)),
            (&unrelated, DISK_RETENTION + Duration::from_secs(1)),
        ] {
            fs::File::create(path)?.set_modified(now - age)?;
        }
        for index in 0..DISK_MAX_ENTRIES - 1 {
            fs::File::create(disk.path(&index.to_string()))?;
        }
        assert!(disk_quote(&mut directory.client(&transport), false)?.is_some());
        assert!(!old.exists());
        assert!(!excess.exists());
        assert!(unrelated.exists());
        assert_eq!(disk.files().count(), DISK_MAX_ENTRIES);
        Ok(())
    }

    #[test]
    fn expires_overviews_revalidates_and_evicts_oldest_entry() -> Result<(), ReferenceError> {
        let transport = Arc::new(Transport::default());
        let mut client = PoeNinjaClient::new(transport.clone());
        let start = Instant::now();
        let market = |league: &str| MarketScope {
            game: GameVersion::Poe1,
            league: league.into(),
        };
        assert!(
            client
                .overview(&market("First"), "SkillGem", false, start)?
                .is_some()
        );
        let expiry = start + TTL;
        assert!(
            client
                .overview(
                    &market("First"),
                    "SkillGem",
                    true,
                    start + Duration::from_secs(599)
                )?
                .is_some()
        );
        assert!(
            client
                .overview(&market("First"), "SkillGem", true, expiry)?
                .is_none()
        );
        assert_eq!(transport.conditional_gets.load(Ordering::Relaxed), 0);
        let refreshed = client.overview(&market("First"), "SkillGem", false, expiry)?;
        assert_eq!(
            refreshed
                .and_then(|overview| overview.lines.first())
                .map(|row| row.name.as_str()),
            Some("Sample")
        );
        assert_eq!(transport.gets.load(Ordering::Relaxed), 1);
        assert_eq!(transport.conditional_gets.load(Ordering::Relaxed), 1);

        let later = expiry + Duration::from_secs(1);
        for i in 0..MAX_ENTRIES {
            assert!(
                client
                    .overview(&market(&format!("League {i}")), "SkillGem", false, later)?
                    .is_some()
            );
        }
        assert_eq!(client.cache.len(), MAX_ENTRIES);
        assert!(
            client
                .overview(&market("First"), "SkillGem", true, later)?
                .is_none()
        );
        assert!(
            client
                .overview(&market("League 0"), "SkillGem", true, later)?
                .is_some()
        );
        Ok(())
    }

    #[test]
    fn inserting_an_overview_reclaims_expired_entries_for_other_urls() -> Result<(), ReferenceError>
    {
        let mut client = PoeNinjaClient::new(Arc::new(Transport::default()));
        let start = Instant::now();
        let market = |league: &str| MarketScope {
            game: GameVersion::Poe1,
            league: league.into(),
        };
        client.overview(&market("Expired"), "SkillGem", false, start)?;
        client.overview(
            &market("Fresh"),
            "SkillGem",
            false,
            start + Duration::from_secs(1),
        )?;
        client.overview(&market("New"), "SkillGem", false, start + TTL)?;

        assert_eq!(client.cache.len(), 2);
        assert!(
            !client
                .cache
                .contains_key(&overview_url(&market("Expired"), "SkillGem").0)
        );
        assert!(
            client
                .cache
                .contains_key(&overview_url(&market("Fresh"), "SkillGem").0)
        );
        Ok(())
    }
}
