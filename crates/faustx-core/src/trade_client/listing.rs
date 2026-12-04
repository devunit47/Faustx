use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

use crate::VisceraGrade;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SellerStatus {
    Online,
    Afk,
    Offline,
    #[default]
    Unknown,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct PriceListing {
    pub id: String,
    pub amount: f64,
    pub currency: String,
    pub account_name: Option<String>,
    pub indexed_at: Option<String>,
    pub item_name: String,
    #[serde(default)]
    pub item_level: Option<u32>,
    #[serde(default)]
    pub seller_status: SellerStatus,
    #[serde(default)]
    pub tab_wide_price: bool,
    #[serde(default)]
    pub instant_buyout: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub whisper: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_details: Option<ListingItemDetails>,
}

impl PriceListing {
    #[must_use]
    pub fn purchase_whisper(&self) -> Option<&str> {
        self.whisper
            .as_deref()
            .filter(|text| !text.trim().is_empty())
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent item flags in Trade JSON"
)]
pub struct ListingItemDetails {
    #[serde(
        default,
        alias = "frameType",
        deserialize_with = "from_json_or_default",
        skip_serializing_if = "Option::is_none"
    )]
    pub frame_type: Option<u8>,
    #[serde(
        default,
        deserialize_with = "deserialize_nonempty_text",
        skip_serializing_if = "Option::is_none"
    )]
    pub name: Option<String>,
    #[serde(
        default,
        alias = "typeLine",
        deserialize_with = "deserialize_nonempty_text",
        skip_serializing_if = "Option::is_none"
    )]
    pub type_line: Option<String>,
    #[serde(
        default,
        deserialize_with = "deserialize_nonempty_text",
        skip_serializing_if = "Option::is_none"
    )]
    pub note: Option<String>,
    #[serde(
        default,
        deserialize_with = "deserialize_properties",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub properties: Vec<ListingProperty>,
    #[serde(
        default,
        deserialize_with = "deserialize_properties",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub requirements: Vec<ListingProperty>,
    #[serde(
        default,
        deserialize_with = "deserialize_extended",
        skip_serializing_if = "Option::is_none"
    )]
    pub extended: Option<ListingExtended>,
    #[serde(default, deserialize_with = "from_json_or_default")]
    pub corrupted: bool,
    #[serde(default, deserialize_with = "from_json_or_default")]
    pub mirrored: bool,
    #[serde(default, deserialize_with = "from_json_or_default")]
    pub fractured: bool,
    #[serde(default, deserialize_with = "from_json_or_default")]
    pub synthesised: bool,
    #[serde(default, deserialize_with = "from_json_or_default")]
    pub split: bool,
    #[serde(default, deserialize_with = "from_json_or_default")]
    pub unidentified: bool,
    #[serde(
        default,
        alias = "enchantMods",
        deserialize_with = "deserialize_list",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub enchant_mods: Vec<ListingMod>,
    #[serde(
        default,
        alias = "implicitMods",
        deserialize_with = "deserialize_list",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub implicit_mods: Vec<ListingMod>,
    #[serde(
        default,
        alias = "fracturedMods",
        deserialize_with = "deserialize_list",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub fractured_mods: Vec<ListingMod>,
    #[serde(
        default,
        alias = "runeMods",
        deserialize_with = "deserialize_list",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub rune_mods: Vec<ListingMod>,
    #[serde(
        default,
        alias = "explicitMods",
        deserialize_with = "deserialize_list",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub explicit_mods: Vec<ListingMod>,
    #[serde(
        default,
        alias = "craftedMods",
        deserialize_with = "deserialize_list",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub crafted_mods: Vec<ListingMod>,
    #[serde(
        default,
        alias = "veiledMods",
        deserialize_with = "deserialize_list",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub veiled_mods: Vec<ListingMod>,
    #[serde(
        default,
        alias = "utilityMods",
        deserialize_with = "deserialize_list",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub utility_mods: Vec<ListingMod>,
    #[serde(
        default,
        alias = "desecratedMods",
        deserialize_with = "deserialize_list",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub desecrated_mods: Vec<ListingMod>,
}

impl ListingItemDetails {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    #[must_use]
    pub fn stored_experience(&self) -> Option<u64> {
        self.properties
            .iter()
            .find_map(ListingProperty::stored_experience)
    }
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct ListingProperty {
    #[serde(default, deserialize_with = "from_json_or_default")]
    pub name: String,
    #[serde(default, deserialize_with = "deserialize_property_values")]
    pub values: Vec<(String, u8)>,
    #[serde(
        default,
        alias = "displayMode",
        deserialize_with = "from_json_or_default"
    )]
    pub display_mode: u8,
    #[serde(
        default,
        rename = "type",
        deserialize_with = "from_json_or_default",
        skip_serializing_if = "Option::is_none"
    )]
    pub type_id: Option<u32>,
}

impl ListingProperty {
    #[must_use]
    pub fn stored_experience(&self) -> Option<u64> {
        if self.type_id != Some(31) {
            return None;
        }
        let (value, _) = self.values.first()?;
        crate::model::parse_stored_experience(value)
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct ListingExtended {
    #[serde(
        default,
        alias = "baseDefencePercentile",
        deserialize_with = "from_json_or_default",
        skip_serializing_if = "Option::is_none"
    )]
    pub base_defence_percentile: Option<u32>,
    #[serde(
        default,
        deserialize_with = "from_json_or_default",
        skip_serializing_if = "Option::is_none"
    )]
    pub dps: Option<f64>,
    #[serde(
        default,
        deserialize_with = "from_json_or_default",
        skip_serializing_if = "Option::is_none"
    )]
    pub pdps: Option<f64>,
    #[serde(
        default,
        deserialize_with = "from_json_or_default",
        skip_serializing_if = "Option::is_none"
    )]
    pub edps: Option<f64>,
    #[serde(
        default,
        deserialize_with = "from_json_or_default",
        skip_serializing_if = "Option::is_none"
    )]
    pub ar: Option<u32>,
    #[serde(
        default,
        deserialize_with = "from_json_or_default",
        skip_serializing_if = "Option::is_none"
    )]
    pub ev: Option<u32>,
    #[serde(
        default,
        deserialize_with = "from_json_or_default",
        skip_serializing_if = "Option::is_none"
    )]
    pub es: Option<u32>,
    #[serde(
        default,
        deserialize_with = "from_json_or_default",
        skip_serializing_if = "Option::is_none"
    )]
    pub ward: Option<u32>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ListingModStyle {
    #[default]
    Normal,
    Fractured,
    Crafted,
    Desecrated,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ListingMod {
    pub text: String,
    pub tier: Option<String>,
    pub style: ListingModStyle,
}

impl Serialize for ListingMod {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct StructuredMod<'a> {
            text: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            tier: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            style: Option<ListingModStyle>,
        }

        if self.tier.is_none() && self.style == ListingModStyle::Normal {
            serializer.serialize_str(&self.text)
        } else {
            StructuredMod {
                text: &self.text,
                tier: self.tier.as_deref(),
                style: (self.style != ListingModStyle::Normal).then_some(self.style),
            }
            .serialize(serializer)
        }
    }
}

impl<'de> Deserialize<'de> for ListingMod {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let entry = Value::deserialize(deserializer)?;
        let text = entry.as_str().or_else(|| {
            ["description", "text"]
                .into_iter()
                .find_map(|key| entry.get(key)?.as_str())
        });
        let text = text.map_or_else(String::new, strip_trade_mod_markup);
        if text.is_empty() {
            return Err(serde::de::Error::custom("missing listing mod text"));
        }
        let tier = entry
            .get("tier")
            .and_then(Value::as_str)
            .or_else(|| {
                entry.get("mods")?.as_array()?.iter().find_map(|mod_info| {
                    mod_info
                        .get("tier")?
                        .as_str()
                        .filter(|tier| !tier.trim().is_empty())
                })
            })
            .map(str::trim)
            .filter(|tier| !tier.is_empty())
            .map(str::to_owned);
        let style = parse_mod_style(&entry);
        Ok(Self { text, tier, style })
    }
}

fn parse_mod_style(entry: &Value) -> ListingModStyle {
    let flag = |key| {
        entry
            .get("flags")
            .and_then(|flags| flags.get(key))
            .and_then(Value::as_bool)
            == Some(true)
    };
    let tag = entry
        .get("style")
        .or_else(|| entry.get("domain"))
        .and_then(Value::as_str);
    if flag("fractured") || tag.is_some_and(|tag| tag.eq_ignore_ascii_case("fractured")) {
        ListingModStyle::Fractured
    } else if flag("crafted") || tag.is_some_and(|tag| tag.eq_ignore_ascii_case("crafted")) {
        ListingModStyle::Crafted
    } else if flag("desecrated") || tag.is_some_and(|tag| tag.eq_ignore_ascii_case("desecrated")) {
        ListingModStyle::Desecrated
    } else {
        ListingModStyle::Normal
    }
}

fn from_json_or_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: DeserializeOwned + Default,
{
    Ok(serde_json::from_value(Value::deserialize(deserializer)?).unwrap_or_default())
}

fn deserialize_list<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: DeserializeOwned,
{
    let entries: Vec<Value> = from_json_or_default(deserializer)?;
    Ok(entries
        .into_iter()
        .filter_map(|entry| serde_json::from_value(entry).ok())
        .collect())
}

fn deserialize_nonempty_text<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let text: Option<String> = from_json_or_default(deserializer)?;
    Ok(text.filter(|text| !text.trim().is_empty()))
}

fn deserialize_property_values<'de, D>(deserializer: D) -> Result<Vec<(String, u8)>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let entries: Vec<Value> = from_json_or_default(deserializer)?;
    Ok(entries
        .into_iter()
        .map(|entry| {
            // Preserve the index for displayMode 3 placeholders.
            let value = entry.get(0).and_then(Value::as_str).unwrap_or_default();
            let kind = entry
                .get(1)
                .and_then(Value::as_u64)
                .and_then(|kind| u8::try_from(kind).ok())
                .unwrap_or_default();
            (strip_trade_mod_markup(value), kind)
        })
        .collect())
}

fn deserialize_properties<'de, D>(deserializer: D) -> Result<Vec<ListingProperty>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let mut properties: Vec<ListingProperty> = deserialize_list(deserializer)?;
    properties.retain_mut(|property| {
        property.name = strip_trade_mod_markup(&property.name);
        property.values.iter().any(|(value, _)| !value.is_empty())
    });
    Ok(properties)
}

fn deserialize_extended<'de, D>(deserializer: D) -> Result<Option<ListingExtended>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let extended: Option<ListingExtended> = from_json_or_default(deserializer)?;
    Ok(extended.filter(|extended| *extended != ListingExtended::default()))
}

fn strip_trade_mod_markup(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        output.push_str(&rest[..open]);
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find(']') else {
            output.push('[');
            rest = after_open;
            continue;
        };
        let inner = &after_open[..close];
        let label = inner.rsplit_once('|').map_or(inner, |(_, label)| label);
        output.push_str(label);
        rest = &after_open[close + 1..];
    }
    output.push_str(rest);
    output.trim().to_owned()
}

#[derive(Deserialize)]
pub(super) struct FetchedListing {
    id: String,
    listing: ListingData,
    #[serde(default, deserialize_with = "from_json_or_default")]
    item: ItemData,
}

#[derive(Deserialize)]
struct ListingData {
    price: Option<PriceData>,
    indexed: Option<String>,
    account: Option<AccountData>,
    stash: Option<StashData>,
    fee: Option<Value>,
    hideout_token: Option<String>,
    #[serde(default, deserialize_with = "from_json_or_default")]
    whisper: Option<String>,
}

#[derive(Deserialize)]
struct StashData {
    name: Option<String>,
}

#[derive(Deserialize)]
struct PriceData {
    amount: f64,
    currency: String,
}

#[derive(Deserialize)]
struct AccountData {
    name: Option<String>,
    #[serde(default, deserialize_with = "from_json_or_default")]
    online: Option<OnlineField>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum OnlineField {
    Bool(bool),
    Object(OnlineData),
}

#[derive(Deserialize)]
struct OnlineData {
    #[serde(default, deserialize_with = "from_json_or_default")]
    status: Option<String>,
}

impl AccountData {
    fn status(&self) -> SellerStatus {
        match &self.online {
            None | Some(OnlineField::Bool(false)) => SellerStatus::Offline,
            Some(OnlineField::Object(online))
                if online
                    .status
                    .as_deref()
                    .is_some_and(|status| status.eq_ignore_ascii_case("afk")) =>
            {
                SellerStatus::Afk
            }
            Some(OnlineField::Bool(true) | OnlineField::Object(_)) => SellerStatus::Online,
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ItemData {
    #[serde(default, deserialize_with = "deserialize_nonempty_text")]
    base_type: Option<String>,
    #[serde(default, deserialize_with = "from_json_or_default")]
    ilvl: Option<u32>,
    #[serde(default, deserialize_with = "from_json_or_default")]
    identified: Option<bool>,
    #[serde(default, deserialize_with = "from_json_or_default")]
    duplicated: bool,
    #[serde(flatten)]
    details: ListingItemDetails,
}

impl FetchedListing {
    pub(super) fn viscera_grade(&self) -> Option<VisceraGrade> {
        [
            self.item.base_type.as_deref(),
            self.item.details.type_line.as_deref(),
        ]
        .into_iter()
        .flatten()
        .find_map(|text| VisceraGrade::split_from(text).1)
    }

    pub(super) fn priced(self) -> Option<PriceListing> {
        let price = self.listing.price?;
        if !price.amount.is_finite() || price.amount <= 0.0 || price.currency.is_empty() {
            return None;
        }
        let mut details = self.item.details;
        let item_name = [
            details.name.as_ref(),
            details.type_line.as_ref(),
            self.item.base_type.as_ref(),
        ]
        .into_iter()
        .flatten()
        .next()
        .cloned()
        .unwrap_or_default();
        let seller_status = self
            .listing
            .account
            .as_ref()
            .map_or(SellerStatus::Unknown, AccountData::status);
        let tab_wide_price = details.note.is_none()
            && self
                .listing
                .stash
                .and_then(|stash| stash.name)
                .is_some_and(|name| name.starts_with("~price ") || name.starts_with("~b/o "));
        details.unidentified |= self.item.identified == Some(false);
        details.mirrored |= self.item.duplicated;
        Some(PriceListing {
            id: self.id,
            amount: price.amount,
            currency: price.currency,
            account_name: self.listing.account.and_then(|account| account.name),
            indexed_at: self.listing.indexed,
            item_name,
            item_level: self.item.ilvl,
            seller_status,
            tab_wide_price,
            instant_buyout: self.listing.fee.is_some()
                || self
                    .listing
                    .hideout_token
                    .is_some_and(|token| !token.is_empty()),
            whisper: self.listing.whisper.filter(|text| !text.trim().is_empty()),
            item_details: (!details.is_empty()).then_some(details),
        })
    }
}
