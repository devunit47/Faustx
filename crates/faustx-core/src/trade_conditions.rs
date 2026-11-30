use std::collections::BTreeMap;

use serde_json::{Map, Number, Value};

const PRICE_PATH: &[&str] = &["filters", "trade_filters", "filters", "price"];
const INVALID_STRUCTURE: &str =
    "公式検索 JSON の構造を編集できません / This official search JSON structure cannot be edited.";
const INVALID_NUMBER: &str = "有限の数値を入力してください / Enter a finite number.";
const INVALID_RANGE: &str =
    "最小値は最大値以下にしてください / The minimum must not exceed the maximum.";
const INVALID_COUNT: &str = "Count の最小値は 0 以上の整数にしてください / The count minimum must be a nonnegative integer.";
const INVALID_PRICE: &str = "価格は 0 以上にしてください / Prices must be nonnegative.";

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum ConditionField {
    Min,
    Max,
    Weight,
    Option,
}

impl ConditionField {
    fn key(self) -> &'static str {
        match self {
            Self::Min => "min",
            Self::Max => "max",
            Self::Weight => "weight",
            Self::Option => "option",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ConditionValues<'a>(&'a Value);

impl ConditionValues<'_> {
    #[must_use]
    pub fn option_text(self) -> Option<String> {
        self.0.get(ConditionField::Option.key()).map(|value| {
            value
                .as_str()
                .map_or_else(|| value.to_string(), str::to_owned)
        })
    }

    #[must_use]
    pub fn text(self, field: ConditionField) -> String {
        match &self.0[field.key()] {
            Value::String(text) => text.clone(),
            Value::Number(number) => number.to_string(),
            _ => String::new(),
        }
    }
}

#[derive(Debug)]
pub struct StatGroup<'a> {
    pub kind: &'a str,
    pub enabled: bool,
    pub values: ConditionValues<'a>,
    pub filters: Vec<StatFilter<'a>>,
}

#[derive(Debug)]
pub struct StatFilter<'a> {
    pub id: &'a str,
    pub enabled: bool,
    pub values: ConditionValues<'a>,
}

#[derive(Debug)]
pub struct TradeConditions<'a> {
    pub status: ConditionValues<'a>,
    pub price: ConditionValues<'a>,
    pub groups: Vec<StatGroup<'a>>,
}

#[must_use]
pub fn editable_group(kind: &str) -> bool {
    matches!(kind, "and" | "not" | "count" | "weight" | "weight2" | "if")
}

#[must_use]
pub fn weighted_group(kind: &str) -> bool {
    matches!(kind, "weight" | "weight2")
}

#[must_use]
pub fn group_has_range(kind: &str) -> bool {
    kind == "count" || weighted_group(kind)
}

#[must_use]
pub fn read_conditions(payload: &Value) -> Option<TradeConditions<'_>> {
    let query = &payload["query"];
    query.as_object()?;
    Some(TradeConditions {
        status: ConditionValues(&query["status"]),
        price: ConditionValues(PRICE_PATH.iter().fold(query, |value, key| &value[*key])),
        groups: array(&query["stats"])
            .iter()
            .map(|group| StatGroup {
                kind: group["type"].as_str().unwrap_or_default(),
                enabled: is_enabled(group),
                values: ConditionValues(&group["value"]),
                filters: array(&group["filters"])
                    .iter()
                    .map(|filter| StatFilter {
                        id: filter["id"].as_str().unwrap_or_default(),
                        enabled: is_enabled(filter),
                        values: ConditionValues(&filter["value"]),
                    })
                    .collect(),
            })
            .collect(),
    })
}

fn array(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn is_enabled(row: &Value) -> bool {
    row["disabled"].as_bool() != Some(true)
}

/// A missing field is unchanged, and a field mapped to `None` is cleared.
pub type FieldEdits = BTreeMap<ConditionField, Option<String>>;

#[derive(Debug, Default)]
pub struct StatEdits {
    pub remove: bool,
    pub enabled: Option<bool>,
    pub values: FieldEdits,
}

impl StatEdits {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        !self.remove && self.enabled.is_none() && self.values.is_empty()
    }
}

#[derive(Debug, Default)]
pub struct GroupEdits {
    pub row: StatEdits,
    /// Indices refer to the original array, including rows marked for removal.
    pub filters: BTreeMap<usize, StatEdits>,
}

#[derive(Debug, Default)]
pub struct ConditionEdits {
    pub status: FieldEdits,
    pub price: FieldEdits,
    /// Indices refer to the original array, including groups marked for removal.
    pub groups: BTreeMap<usize, GroupEdits>,
}

impl ConditionEdits {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.status.is_empty() && self.price.is_empty() && self.groups.is_empty()
    }
}

/// Applies edits atomically, preserving the JSON values outside the edited fields.
///
/// # Errors
/// Returns a bilingual error for unsupported structures or invalid field values.
pub fn apply_edits(payload: &Value, edits: &ConditionEdits) -> Result<Value, &'static str> {
    let mut updated = payload.clone();
    let query = updated
        .get_mut("query")
        .and_then(Value::as_object_mut)
        .ok_or(INVALID_STRUCTURE)?;
    edit_path(query, &["status"], &edits.status, FieldRules::Status)?;
    edit_path(query, PRICE_PATH, &edits.price, FieldRules::Price)?;
    if !edits.groups.is_empty() {
        let groups = array_at(query, "stats")?;
        // Work backwards so every edit targets its original index.
        for (&index, edit) in edits.groups.iter().rev() {
            let group = object_at(groups, index)?;
            let kind = group.get("type").and_then(Value::as_str).unwrap_or("");
            if !editable_group(kind) {
                return Err(INVALID_STRUCTURE);
            }
            if edit.row.remove {
                groups.remove(index);
                continue;
            }
            let filter_rules = FieldRules::Stat {
                weight: weighted_group(kind),
            };
            let group_rules = FieldRules::Group {
                range: group_has_range(kind),
                count: kind == "count",
            };
            edit_stat(group, &edit.row, group_rules)?;
            if !edit.filters.is_empty() {
                let filters = array_at(group, "filters")?;
                for (&index, edit) in edit.filters.iter().rev() {
                    let filter = object_at(filters, index)?;
                    if edit.remove {
                        filters.remove(index);
                    } else {
                        edit_stat(filter, edit, filter_rules)?;
                    }
                }
            }
        }
    }
    Ok(updated)
}

fn array_at<'a>(
    object: &'a mut Map<String, Value>,
    key: &str,
) -> Result<&'a mut Vec<Value>, &'static str> {
    object
        .get_mut(key)
        .and_then(Value::as_array_mut)
        .ok_or(INVALID_STRUCTURE)
}

fn object_at(rows: &mut [Value], index: usize) -> Result<&mut Map<String, Value>, &'static str> {
    rows.get_mut(index)
        .and_then(Value::as_object_mut)
        .ok_or(INVALID_STRUCTURE)
}

#[derive(Clone, Copy)]
enum FieldRules {
    Status,
    Price,
    Group { range: bool, count: bool },
    Stat { weight: bool },
}

impl FieldRules {
    fn allows(self, field: ConditionField) -> bool {
        match field {
            ConditionField::Option => matches!(self, Self::Status | Self::Price),
            ConditionField::Weight => matches!(self, Self::Stat { weight: true }),
            ConditionField::Min | ConditionField::Max => {
                matches!(
                    self,
                    Self::Price | Self::Group { range: true, .. } | Self::Stat { .. }
                )
            }
        }
    }
}

fn edit_stat(
    row: &mut Map<String, Value>,
    edit: &StatEdits,
    rules: FieldRules,
) -> Result<(), &'static str> {
    if let Some(enabled) = edit.enabled {
        row.insert("disabled".into(), Value::Bool(!enabled));
    }
    edit_path(row, &["value"], &edit.values, rules)
}

fn edit_path(
    parent: &mut Map<String, Value>,
    path: &[&str],
    edits: &FieldEdits,
    rules: FieldRules,
) -> Result<(), &'static str> {
    if edits.is_empty() {
        return Ok(());
    }
    if !edits.keys().all(|&field| rules.allows(field)) {
        return Err(INVALID_STRUCTURE);
    }
    let Some((&key, rest)) = path.split_first() else {
        return Ok(());
    };
    if !parent.contains_key(key) && edits.values().any(Option::is_some) {
        parent.insert(key.into(), Value::Object(Map::new()));
    }
    let Some(value) = parent.get_mut(key) else {
        return Ok(());
    };
    let object = value.as_object_mut().ok_or(INVALID_STRUCTURE)?;
    if rest.is_empty() {
        edit_fields(object, edits, rules)?;
        if object.is_empty() {
            parent.remove(key);
        }
    } else {
        edit_path(object, rest, edits, rules)?;
    }
    Ok(())
}

fn edit_fields(
    object: &mut Map<String, Value>,
    edits: &FieldEdits,
    rules: FieldRules,
) -> Result<(), &'static str> {
    use ConditionField::{Max, Min};

    for (&field, text) in edits {
        if let Some(text) = text {
            let value = if field == ConditionField::Option {
                Value::String(text.clone())
            } else {
                let number = text.parse::<Number>().map_err(|_| INVALID_NUMBER)?;
                let real = number
                    .as_f64()
                    .filter(|real| real.is_finite())
                    .ok_or(INVALID_NUMBER)?;
                if field == Min && matches!(rules, FieldRules::Group { count: true, .. }) {
                    if real < 0.0 || real.fract() != 0.0 {
                        return Err(INVALID_COUNT);
                    }
                    Value::Number(if number.is_f64() {
                        format!("{real:.0}").parse().unwrap_or(number)
                    } else {
                        number
                    })
                } else {
                    if matches!(rules, FieldRules::Price) && real < 0.0 {
                        return Err(INVALID_PRICE);
                    }
                    Value::Number(number)
                }
            };
            object.insert(field.key().into(), value);
        } else {
            object.remove(field.key());
        }
    }
    if (edits.contains_key(&Min) || edits.contains_key(&Max))
        && let Some(min) = object.get("min").and_then(Value::as_number)
        && let Some(max) = object.get("max").and_then(Value::as_number)
        && exceeds(min, max)
    {
        return Err(INVALID_RANGE);
    }
    Ok(())
}

fn exceeds(min: &Number, max: &Number) -> bool {
    fn integer(number: &Number) -> Option<i128> {
        number
            .as_i64()
            .map(i128::from)
            .or_else(|| number.as_u64().map(i128::from))
    }
    match (integer(min), integer(max)) {
        (Some(min), Some(max)) => min > max,
        _ => min
            .as_f64()
            .zip(max.as_f64())
            .is_some_and(|(min, max)| min > max),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{ConditionField::*, *};

    fn set(field: ConditionField, text: &str) -> FieldEdits {
        [(field, Some(text.to_owned()))].into()
    }

    fn advanced_payload() -> Value {
        json!({
            "query": {
                "status": {"option": "online", "extra": true},
                "stats": [
                    {"type": "weight", "value": {"min": 8, "max": 99, "extra": 1}, "filters": [
                        {"id": "weighted-a", "value": {"min": 5, "weight": 2, "option": "future"}},
                        {"id": "weighted-b", "value": {"weight": -1}}
                    ], "extension": "keep"},
                    {"type": "not", "filters": [
                        {"id": "excluded-a"}, {"id": "excluded-b", "disabled": true, "value": {"min": 7}}
                    ]},
                    {"type": "count", "disabled": true, "value": {"min": 1, "max": 3}, "filters": [{"id": "counted"}]},
                    {"type": "and", "filters": [{"id": "required"}]},
                    {"type": "future", "disabled": true, "filters": [{"id": "unknown", "extra": "a"}]}
                ],
                "filters": {
                    "trade_filters": {"filters": {
                        "price": {"min": 1, "max": 20, "option": "chaos", "extra": []},
                        "indexed": {"option": "1day"}
                    }},
                    "type_filters": {"filters": {"rarity": {"option": "rare"}}},
                    "misc_filters": {"disabled": true},
                    "map_filters": {"custom": {}}, "heist_filters": {"custom": []}
                },
                "extra": ["unchanged"]
            },
            "sort": {"price": "desc"}, "realm": "pc"
        })
    }

    #[test]
    fn reads_advanced_groups_without_changing_unedited_json() {
        let payload = advanced_payload();
        let view = read_conditions(&payload).unwrap();
        assert_eq!(view.status.text(Option), "online");
        assert_eq!(view.price.text(Max), "20");
        assert_eq!(view.groups[0].values.text(Min), "8");
        assert_eq!(view.groups[0].filters[1].values.text(Weight), "-1");
        assert_eq!(view.groups[1].kind, "not");
        assert!(!view.groups[1].filters[1].enabled);
        assert!(!view.groups[2].enabled);
        assert_eq!(view.groups[2].values.text(Max), "3");
        assert_eq!(view.groups[3].filters[0].id, "required");
        assert_eq!(view.groups[4].kind, "future");
        assert_eq!(
            apply_edits(&payload, &ConditionEdits::default()),
            Ok(payload.clone())
        );
    }

    #[test]
    fn edits_advanced_groups_without_changing_unedited_json() {
        let payload = advanced_payload();
        let mut price = set(Max, "30");
        price.extend([(Min, None), (Option, Some("divine".into()))]);
        let edits = ConditionEdits {
            status: set(Option, "securable"),
            price,
            groups: [
                (
                    0,
                    GroupEdits {
                        row: StatEdits {
                            values: [(Min, Some("15".into())), (Max, None)].into(),
                            ..StatEdits::default()
                        },
                        filters: [
                            (
                                0,
                                StatEdits {
                                    enabled: Some(false),
                                    values: [(Min, None), (Weight, Some("4.5".into()))].into(),
                                    ..StatEdits::default()
                                },
                            ),
                            (
                                1,
                                StatEdits {
                                    values: set(Weight, "-3"),
                                    ..StatEdits::default()
                                },
                            ),
                        ]
                        .into(),
                    },
                ),
                (
                    1,
                    GroupEdits {
                        filters: [
                            (
                                0,
                                StatEdits {
                                    remove: true,
                                    ..StatEdits::default()
                                },
                            ),
                            (
                                1,
                                StatEdits {
                                    enabled: Some(true),
                                    values: [(Min, None)].into(),
                                    ..StatEdits::default()
                                },
                            ),
                        ]
                        .into(),
                        ..GroupEdits::default()
                    },
                ),
                (
                    2,
                    GroupEdits {
                        row: StatEdits {
                            enabled: Some(true),
                            values: [(Min, Some("4.0".into())), (Max, Some("5".into()))].into(),
                            ..StatEdits::default()
                        },
                        ..GroupEdits::default()
                    },
                ),
                (
                    3,
                    GroupEdits {
                        row: StatEdits {
                            remove: true,
                            ..StatEdits::default()
                        },
                        ..GroupEdits::default()
                    },
                ),
            ]
            .into(),
        };
        let mut expected = payload.clone();
        expected["query"]["status"]["option"] = json!("securable");
        expected["query"]["filters"]["trade_filters"]["filters"]["price"] =
            json!({"max": 30, "option": "divine", "extra": []});
        let groups = expected["query"]["stats"].as_array_mut().unwrap();
        groups[0] = json!({
            "type": "weight", "extension": "keep", "value": {"min": 15, "extra": 1},
            "filters": [
                {"id": "weighted-a", "disabled": true, "value": {"weight": 4.5, "option": "future"}},
                {"id": "weighted-b", "value": {"weight": -3}}
            ]
        });
        groups[1]["filters"] = json!([{"id": "excluded-b", "disabled": false}]);
        groups[2]["disabled"] = json!(false);
        groups[2]["value"] = json!({"min": 4, "max": 5});
        groups.remove(3);
        assert_eq!(apply_edits(&payload, &edits), Ok(expected));
    }

    #[test]
    fn supports_weight2_if_and_creating_or_clearing_absent_fields() {
        let payload = json!({"query":{"stats":[
            {"type":"weight2","filters":[{"id":"weighted"}]},
            {"type":"if","filters":[{"id":"conditional","value":{"max":5}}]}
        ]}});
        let edits = ConditionEdits {
            status: set(Option, "online"),
            price: [(Min, Some("0".into())), (Option, Some("chaos".into()))].into(),
            groups: [
                (
                    0,
                    GroupEdits {
                        row: StatEdits {
                            values: set(Max, "100"),
                            ..StatEdits::default()
                        },
                        filters: [(
                            0,
                            StatEdits {
                                values: set(Weight, "1.5"),
                                ..StatEdits::default()
                            },
                        )]
                        .into(),
                    },
                ),
                (
                    1,
                    GroupEdits {
                        filters: [(
                            0,
                            StatEdits {
                                values: [(Max, None)].into(),
                                ..StatEdits::default()
                            },
                        )]
                        .into(),
                        ..GroupEdits::default()
                    },
                ),
            ]
            .into(),
        };
        let result = apply_edits(&payload, &edits).unwrap();
        let cleared = apply_edits(
            &result,
            &ConditionEdits {
                status: [(Option, None)].into(),
                price: [(Min, None), (Option, None)].into(),
                ..ConditionEdits::default()
            },
        )
        .unwrap();
        assert_eq!(
            result["query"]["stats"],
            json!([
                {"type":"weight2","value":{"max":100},"filters":[{"id":"weighted","value":{"weight":1.5}}]},
                {"type":"if","filters":[{"id":"conditional"}]}
            ])
        );
        assert_eq!(result["query"]["status"], json!({"option":"online"}));
        assert_eq!(
            result["query"]["filters"]["trade_filters"]["filters"]["price"],
            json!({"min":0,"option":"chaos"})
        );
        assert!(cleared["query"].get("status").is_none());
        assert!(
            cleared["query"]["filters"]["trade_filters"]["filters"]
                .get("price")
                .is_none()
        );
    }

    #[test]
    fn rejects_invalid_values_and_read_only_edits() {
        let payload = json!({"query":{"stats":[
            {"type":"count","value":{"max":5},"filters":[{"id":"one","value":{"min":1,"max":10}}]},
            {"type":"future"}
        ]}});
        let count_min = |text| ConditionEdits {
            groups: [(
                0,
                GroupEdits {
                    row: StatEdits {
                        values: set(Min, text),
                        ..StatEdits::default()
                    },
                    ..GroupEdits::default()
                },
            )]
            .into(),
            ..ConditionEdits::default()
        };
        for (text, error) in [
            ("NaN", INVALID_NUMBER),
            ("inf", INVALID_NUMBER),
            ("1e999", INVALID_NUMBER),
            ("-1", INVALID_COUNT),
            ("1.5", INVALID_COUNT),
            ("6", INVALID_RANGE),
        ] {
            assert_eq!(apply_edits(&payload, &count_min(text)), Err(error));
        }
        assert_eq!(
            apply_edits(
                &payload,
                &ConditionEdits {
                    price: set(Max, "-0.01"),
                    ..ConditionEdits::default()
                }
            ),
            Err(INVALID_PRICE)
        );
        for (group, field, text, error) in [
            (0, Weight, "2", INVALID_STRUCTURE),
            (0, Max, "0", INVALID_RANGE),
            (1, Min, "3", INVALID_STRUCTURE),
        ] {
            let edits = ConditionEdits {
                groups: [(
                    group,
                    GroupEdits {
                        filters: [(
                            0,
                            StatEdits {
                                values: set(field, text),
                                ..StatEdits::default()
                            },
                        )]
                        .into(),
                        ..GroupEdits::default()
                    },
                )]
                .into(),
                ..ConditionEdits::default()
            };
            assert_eq!(apply_edits(&payload, &edits), Err(error));
        }
        assert_eq!(
            apply_edits(
                &json!({"query":{"filters":1}}),
                &ConditionEdits {
                    price: set(Min, "1"),
                    ..ConditionEdits::default()
                }
            ),
            Err(INVALID_STRUCTURE)
        );
        assert_eq!(
            apply_edits(&json!(1), &ConditionEdits::default()),
            Err(INVALID_STRUCTURE)
        );
    }
}
