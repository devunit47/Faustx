use super::{ExchangeOverview, GameVersion};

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
