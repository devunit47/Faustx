# Third-Party Notices and Attribution

Faustx is developed primarily as an original codebase. Whenever third-party crates, upstream data schemas, or reference implementations are used or adapted, their licenses and attributions are recorded here in accordance with each upstream license.

## Rust Crate Dependencies

Faustx relies on open-source Rust crates listed in [Cargo.toml](Cargo.toml) (including `gpui-kit` / `gpui-component` / GPUI, `tray-icon`, `global-hotkey`, `windows`, `serde`, `serde_json`, `futures`, and `raw-window-handle`). All direct dependencies are used under their respective open-source licenses (such as Apache-2.0 and MIT).

- [base64](https://crates.io/crates/base64) (MIT OR Apache-2.0) and [flate2](https://crates.io/crates/flate2) (MIT OR Apache-2.0) support encoded and compressed trade data.
- [ureq](https://crates.io/crates/ureq) (MIT OR Apache-2.0) provides synchronous HTTP and uses [native-tls](https://crates.io/crates/native-tls) (MIT OR Apache-2.0) and [schannel](https://crates.io/crates/schannel) (MIT) for TLS on Windows.
- [log](https://crates.io/crates/log) (MIT OR Apache-2.0) provides the logging facade.
- [proptest](https://crates.io/crates/proptest) (MIT OR Apache-2.0) generates and shrinks regression inputs as a development-only dependency.

## Upstream Data Sources

- **Path of Exile / Path of Exile 2 Official Trade API & Static Data**: Game item, stat, and currency data belong to Grinding Gear Games. Faustx adheres to the Grinding Gear Games Developer Policy and operates strictly outside the game client. Test fixtures in `crates/faustx-core/tests/fixtures/` containing copied item text and dictionary JSON derive from in-game text and official Trade data, belong to Grinding Gear Games, and are included solely for regression testing.
- **[poe.ninja](https://poe.ninja/) economy data** — Thanks to poe.ninja for providing public Path of Exile economy overviews. Faustx uses the public PoE 1 and PoE 2 economy endpoints for on-demand reference prices, credits poe.ninja in results, and caches responses in memory and on disk, with conditional requests when an ETag is available. See the [poe.ninja API reference and usage guidelines](https://poe.ninja/docs/api).

## Derived Code / Data Attributions

- The built-in seed in `crates/faustx-data/src/seed.rs` contains a small selection of item and currency names, Trade identifiers, and stat templates from Grinding Gear Games. The bilingual values were checked against the [PoE1 English Trade data](https://www.pathofexile.com/api/trade/data/items), [PoE1 Japanese Trade data](https://jp.pathofexile.com/api/trade/data/items), [PoE2 English Trade data](https://www.pathofexile.com/api/trade2/data/items), and [PoE2 Japanese Trade data](https://jp.pathofexile.com/api/trade2/data/items), including their corresponding `data/stats` and `data/static` endpoints. The upstream game data belong to Grinding Gear Games.
