use faustx_data::{CatalogView, LookupIndex};
use serde::{Deserialize, Serialize};

use crate::exchange::{ConversionRates, DIVINE_METADATA, ExchangeError, base_metadata};
use crate::poe_ninja::positive;
use crate::{GameVersion, LocalizedText, MarketScope, ReferencePrice, ReferenceSource};

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct BulkLineInput {
    pub query: String,
    pub quantity: f64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct BulkAssessRequest {
    pub market: MarketScope,
    pub items: Vec<BulkLineInput>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct BulkValuationItem {
    pub input: BulkLineInput,
    pub resolved_currency_id: String,
    pub localized_name: Option<LocalizedText>,
    pub quantity: f64,
    pub unit_base_price: f64,
    pub subtotal_base_price: f64,
    pub subtotal_divine: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit_divine_price: Option<f64>,
    pub used_custom_rate: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<ReferenceSource>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct BulkValuationReport {
    pub game: GameVersion,
    pub league: String,
    pub base_currency: String,
    pub divine_rate: Option<f64>,
    pub valued: Vec<BulkValuationItem>,
    pub unvalued: Vec<BulkLineInput>,
    pub total_base: f64,
    pub total_divine: Option<f64>,
}

/// Parses a list of names and quantities or newline-delimited `PoE` item clipboard blocks.
#[must_use]
pub fn parse_bulk_text(text: &str) -> Vec<BulkLineInput> {
    let lines: Vec<_> = text
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let mut items = Vec::new();
    let mut remaining = lines.as_slice();
    while let [line, rest @ ..] = remaining {
        if is_class(line) || is_rarity(line) {
            // The class and rarity lines of a single clipboard block are adjacent.
            let contents = if is_class(line) && rest.first().is_some_and(|line| is_rarity(line)) {
                &rest[1..]
            } else {
                rest
            };
            let end = contents
                .iter()
                .position(|line| is_class(line) || is_rarity(line))
                .unwrap_or(contents.len());
            let (block, next) = contents.split_at(end);
            if let Some(query) = block.first().filter(|line| !line.starts_with("--------")) {
                let quantity = block
                    .iter()
                    .find_map(|line| {
                        field(line, &["Stack Size", "スタック数", "スタックサイズ"])
                            .and_then(|value| parse_quantity(value.split('/').next()?))
                    })
                    .unwrap_or(1.0);
                items.push(BulkLineInput {
                    query: (*query).to_owned(),
                    quantity,
                });
            }
            remaining = next;
        } else {
            items.push(parse_line(line));
            remaining = rest;
        }
    }
    items
}

fn field<'a>(line: &'a str, labels: &[&str]) -> Option<&'a str> {
    let (label, value) = line.split_once([':', '：'])?;
    labels.contains(&label.trim()).then_some(value.trim())
}

fn is_class(line: &str) -> bool {
    field(line, &["Item Class", "アイテムクラス"]).is_some()
}

fn is_rarity(line: &str) -> bool {
    field(line, &["Rarity", "レアリティ"]).is_some()
}

fn parse_quantity(text: &str) -> Option<f64> {
    let amount: f64 = text.trim().replace(',', "").parse().ok()?;
    amount.is_finite().then_some(amount)
}

fn parse_line(line: &str) -> BulkLineInput {
    let suffix = line
        .rsplit_once(char::is_whitespace)
        .and_then(|(name, amount)| {
            let name = name.trim_end();
            let name = if let Some((words, marker)) = name.rsplit_once(char::is_whitespace)
                && matches!(marker, "x" | "X" | "×")
            {
                words
            } else {
                name
            };
            Some((name, parse_quantity(amount)?))
        });
    let prefix = || {
        let (amount, name) = line.split_once(['x', 'X', '×'])?;
        Some((name.trim(), parse_quantity(amount)?))
    };
    let inline_suffix = || {
        let (name, amount) = line.rsplit_once(['x', 'X', '×'])?;
        Some((name.trim(), parse_quantity(amount)?))
    };
    let (query, quantity) = prefix()
        .or(suffix)
        .or_else(inline_suffix)
        .filter(|(name, _)| !name.is_empty())
        .unwrap_or((line, 1.0));
    BulkLineInput {
        query: query.trim().to_owned(),
        quantity,
    }
}

pub(crate) fn assess(
    request: &BulkAssessRequest,
    rates: &ConversionRates<'_>,
    catalog: &dyn CatalogView,
    index: &dyn LookupIndex,
    mut reference: impl FnMut(&str, bool) -> Option<(ReferencePrice, Option<LocalizedText>)>,
) -> Result<BulkValuationReport, ExchangeError> {
    let divine_rate = rates
        .valuation_quote(catalog, index, DIVINE_METADATA)
        .ok()
        .map(|(_, _, rate, _)| rate);
    let mut report = BulkValuationReport {
        game: rates.game,
        league: rates.league.to_owned(),
        base_currency: base_metadata(rates.game).to_owned(),
        divine_rate,
        valued: Vec::new(),
        unvalued: Vec::new(),
        total_base: 0.0,
        total_divine: None,
    };
    let mut reference_divine_rate = None;
    for input in &request.items {
        if !positive(input.quantity) {
            report.unvalued.push(input.clone());
            continue;
        }
        let quote = match rates.valuation_quote(catalog, index, &input.query) {
            Ok((id, entry, unit, custom)) => Some((
                id.to_owned(),
                entry.map(|entry| entry.name.to_owned()),
                unit,
                if custom {
                    Some(ReferenceSource::CustomRate)
                } else if rates
                    .snapshot
                    .is_some_and(|snapshot| snapshot.hours_available > 0)
                {
                    Some(ReferenceSource::OfficialExchange)
                } else {
                    None
                },
            )),
            Err(_) => reference(&input.query, false).map(|(price, labels)| {
                reference_divine_rate = reference_divine_rate.or_else(|| {
                    price
                        .divine_amount
                        .map(|divine| price.base_amount / divine)
                        .filter(|rate| positive(*rate))
                });
                let id = rates
                    .resolve(catalog, index, &input.query)
                    .map_or(price.name, |(id, _)| id.to_owned());
                (id, labels, price.base_amount, Some(price.source))
            }),
        };
        let Some((id, localized_name, unit_base_price, source)) = quote else {
            report.unvalued.push(input.clone());
            continue;
        };
        let subtotal_base_price = input.quantity * unit_base_price;
        if !subtotal_base_price.is_finite() {
            report.unvalued.push(input.clone());
            continue;
        }
        report.total_base += subtotal_base_price;
        report.valued.push(BulkValuationItem {
            input: input.clone(),
            resolved_currency_id: id,
            localized_name,
            quantity: input.quantity,
            unit_base_price,
            subtotal_base_price,
            subtotal_divine: None,
            unit_divine_price: None,
            used_custom_rate: source == Some(ReferenceSource::CustomRate),
            source,
        });
    }
    if !report.total_base.is_finite() {
        return Err(ExchangeError::InvalidAmount);
    }
    report.divine_rate = divine_rate
        .or_else(|| reference("Divine Orb", true).map(|(quote, _)| quote.base_amount))
        .or(reference_divine_rate);
    for item in &mut report.valued {
        item.unit_divine_price = in_divine(item.unit_base_price, report.divine_rate)?;
        item.subtotal_divine = in_divine(item.subtotal_base_price, report.divine_rate)?;
    }
    report.total_divine = in_divine(report.total_base, report.divine_rate)?;
    Ok(report)
}

fn in_divine(value: f64, rate: Option<f64>) -> Result<Option<f64>, ExchangeError> {
    let amount = rate.map(|rate| value / rate);
    if amount.is_some_and(|amount| !amount.is_finite()) {
        return Err(ExchangeError::InvalidAmount);
    }
    Ok(amount)
}
