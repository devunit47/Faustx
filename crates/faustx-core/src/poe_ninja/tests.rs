use super::{ReferencePrice, all_types, currency_types, preferred_types};
use crate::GameVersion;

#[test]
fn poe1_overviews_never_select_retired_scarab_category() {
    let game = GameVersion::Poe1;
    assert!(!currency_types(game).contains(&"Scarab"));
    assert!(!all_types(game).contains(&"Scarab"));
    assert_eq!(preferred_types(game, "expedition scarab"), [] as [&str; 0]);
}

#[test]
fn older_reference_payload_defaults_to_empty_trend_and_related() -> serde_json::Result<()> {
    let price: ReferencePrice = serde_json::from_value(serde_json::json!({
        "name":"Divine Orb", "source":"poe_ninja", "base_amount":200.0, "base_currency":"Chaos Orb"
    }))?;
    assert_eq!(price.sparkline_7d, []);
    assert_eq!(price.trend_currency, None);
    assert_eq!(price.related, []);
    assert_eq!(price.icon_url, None);
    assert_eq!(price.fetched_at_unix_secs, None);
    let encoded = serde_json::to_value(price)?;
    assert!(encoded.get("sparkline_7d").is_none());
    assert!(encoded.get("trend_currency").is_none());
    assert!(encoded.get("related").is_none());
    assert!(encoded.get("icon_url").is_none());
    assert!(encoded.get("fetched_at_unix_secs").is_none());
    Ok(())
}
