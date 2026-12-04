# MCP サーバー

[README に戻る](../README.md)

## ビルドとクライアント設定

Windows の MSVC ツールチェーンで `cargo build -p faustx-mcp` を実行すると、stdio サーバーをビルドできます。クライアントの設定例です。パスは実際の配置先に置き換えてください。

```json
{
  "mcpServers": {
    "faustx": {
      "command": "C:\\path\\to\\Faustx\\target\\debug\\faustx-mcp.exe",
      "args": ["--data-dir", "C:\\path\\to\\Faustx-data"]
    }
  }
}
```

`--data-dir` を省略すると、アプリと同じ既定のデータ保存先を使います。ゲームの引数は `poe1` または `poe2` です。

## ツール一覧

`tools/list` で全 10 ツールと入力スキーマを確認できます。

| ツール | 用途と主な引数 |
| --- | --- |
| `lookup_cross_locale` | `query` で日英辞書を検索します。`game`、`kind`（`item`、`stat`、`currency`）、`limit` で絞れます。 |
| `parse_item_text` | アイテムのコピー `text` を解析します。`game_hint` を指定できます。 |
| `build_trade_query` | `league` と、コピー `text` または辞書検索の結果 `hit` の一方から公式 Trade の検索条件と URL をローカルで組み立てます。 |
| `get_currency_rates` | `game`・`league` ごとの公式 Currency Exchange レートを一覧表示または換算します。 |
| `get_reference_price` | `game`・`league` と、`name` またはアイテムのコピー `text` の一方から 1 個あたりの参考価格を取得します。 |
| `list_saved_trades` | フォルダと保存トレードを取得します。`game` と検索テキスト `query` で絞れます。旧クライアントから渡された `league` は無視します。 |
| `save_trade_bookmark` | `title`、`league`、構造化した `query` を保存します。 |
| `import_trade_url` | 公式 Trade の検索条件付き URL または検索 JSON を、文字列の `input` として受け取り保存します。 |
| `export_saved_trades` | 保存トレードを JSON で出力します。`game` または `folder_id` を指定すると範囲を絞れます。 |
| `list_search_history` | 履歴を取得します。`game`、`query` で絞り、`pinned_only: true` でお気に入りだけを取得できます。 |

## レートと参考価格

### `get_currency_rates`

- `from` を省くとレートの一覧、指定するとその通貨の換算を返します。`to` の既定はゲームの基準通貨（PoE 1 の Chaos Orb、PoE 2 の Exalted Orb）、`amount` の既定は 1 です。どちらも `from` の指定が必要です。
- 換算は公式 Currency Exchange を優先し、必要に応じて poe.ninja を参照します。`include_trend: true` で最大 24 完了時間の推移を取得します。`offline: true` では外部通信を行わず、ローカルの相場キャッシュを使います。

### `get_reference_price`

- 公式相場は同期済みのメモリまたはディスクのキャッシュを使います。`offline: true` は外部通信を行わず、取得済みの poe.ninja データを同じプロセスで有効期限の 10 分以内に限り再利用します。
- データがあるときは `sparkline_7d` と `related` が追加されます。推移は提供元が集計した取引ペアに基づきます。
- 未鑑定ユニークのコピーを `text` で渡すと、`unidentified_candidates` に最大 4 件の日英候補名と、取得できた候補の `price` が入ります。オフライン時の候補価格は、同じプロセスの有効なキャッシュを使います。[アプリの参考価格表示](guide/price-check.md#参考価格と通貨のレートカード)

## 検索条件の作成、保存、取り込み

- `build_trade_query` の `game_hint` はコピー解析の補助、`locale` はリンクの言語指定（既定は `en`）です。`options` には `status`（`instant`、`available`、`online`、`any`）を指定でき、`text` から作る場合は `match_base_type`（既定 `true`）、`min_margin`（0〜1）、`selected_stat_ids`、`identified`、`selected_unique_identity`、`excluded_stats` も指定できます。
- 複数候補がある Mod の条件は `stat_id` と任意の `alternate_stat_ids` で返ります。`save_trade_bookmark` の構造化クエリでも同じ形式を使えます。既存の保存データはスキーマ v1 のまま読み込めます。
- `save_trade_bookmark` の保存先は `folder_id` または `folder_title` で指定でき、省略時は `MCP` フォルダを使います。`tags`、`note`、`target_price_note` も指定できます。
- `import_trade_url` は `game`、`league`、`title`、`folder_id` または `folder_title`、`tags`、`note` を指定できます。ゲームやリーグの情報が入力にも引数にもない場合は、それぞれ PoE 1、`Standard` を記録します。[取り込める URL の形式](guide/saved-trades.md)
- `import_trade_url` と `save_trade_bookmark` の両方が `target_price`（正の `max_amount` と `currency`）と `alert_only_under_target` を受け付けます。
