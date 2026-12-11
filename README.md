# Faustx

Path of Exile 1 / Path of Exile 2 向けの、超軽量・日英両対応の Windows 用トレード支援ツールです。

> **English summary**: Faustx is a lightweight, native Rust Windows trade companion and bilingual (Japanese/English) price-check overlay for Path of Exile 1 and 2 — built without WebView/Electron. Official Windows binaries are built exclusively via GitHub Actions. See [Code Signing & Privacy Policy](CODE_SIGNING_POLICY.md) and [Security Policy](SECURITY.md).

![Faustx の動作デモ](docs/assets/faustx-demo.webp)

## 特長

- **超軽量な常駐** — WebView を使わないネイティブ UI で、待機中はタスクトレイとホットキーのみで動作します。
- **PoE 1・PoE 2 に対応** — 起動中のゲームクライアントを自動判別します。
- **日英両対応** — コピーしたテキストの言語を自動判定し、日英の対訳併記やクロス言語検索（日本語アイテム → 英語の公式 Trade 検索、英語名 ↔ 日本語名の辞書検索）に対応します。日本語で PoE を遊びたいけれど英語環境に慣れすぎて日本語アイテム名が分からない方や、英語のリーグ情報を見るたびに毎回英日変換で調べているぽえおじにおすすめです。
- **トレードに特化** — 出品の検索、相場の確認、検索条件の保存、ウィスパーへの返信を支援します。

## はじめ方

**動作環境**は Windows 10 / 11（64-bit）です。公式リリースの ZIP をダウンロードして展開し、`faustx-app.exe` を起動します。初回はメイン画面が開きます。 [GitHub Releases](https://github.com/devunit47/Faustx/releases)

未署名版で Microsoft Defender SmartScreen の「Windows によって PC が保護されました」が出る場合は、公式リリースの ZIP であることを確認してください。同じリリースの `SHA256SUMS.txt` を開き、`Get-FileHash -Algorithm SHA256 -LiteralPath .\Faustx-vX.Y.Z-windows-x64.zip` のハッシュが ZIP 名に対応する行と一致することを確認します。`X.Y.Z` はダウンロードした版に置き換えてください。

- 展開前なら、ZIP を右クリックして「プロパティ」を開き、「許可する」にチェックを入れて適用します。PowerShell では `Unblock-File -LiteralPath .\Faustx-vX.Y.Z-windows-x64.zip` でも解除できます。
- 実行時にダイアログが出た場合は「詳細情報」から「実行」を選びます。

- ゲーム内でアイテムにカーソルを合わせて **`Alt+D`** を押すと、アイテムをコピーして価格チェックを開きます。
- トレイアイコンを左クリックすると、メイン画面が開きます。ゲーム外でコピー済みのアイテムを調べるには、右上の「価格チェック」から「クリップボードから読み込む」を選びます。
- 2 回目以降は既定でタスクトレイに常駐します。「設定 → 一般 → 起動時の動作」でメイン画面を開くように変更できます。起動中に exe をもう一度開くと、実行中の Faustx のメイン画面が前面に出ます。
- 右上の歯車から設定を開き、「一般」の「表示言語」で日本語と English を切り替えられます。ホットキーやテーマも変更できます。
- 終了するには、トレイの右クリックメニューか、「設定 → システム」の一番下にある「Faustx を終了」を使います。

## 主な機能

### 価格チェック（`Alt+D`）

- 公式 Trade の出品と、Currency Exchange や poe.ninja の参考相場を表示します。出品一覧は実勢レート換算で並べ替えられ、列ヘッダー（価格・ilvl／経験値・出品日時）でのソートや、隠れた主力通貨出品の自動追加検索に対応します。
- 主要 Mod を自動選択し、ロール調整バーで下限を変えられます。マップやウェイストーンの危険 Mod には印を付けられ、未鑑定ユニークの候補選択や PoE 1 / PoE 2 固有のアイテム状態フィルタにも対応します。
- 価格行から購入ウィスパーをコピーできます。「直接送信」を有効にするとボタンから送信でき、「個別」の出品ではホバーでアイテムカードを確認できます。
- 通貨には専用のレートカードを表示します。検索履歴から再検索やお気に入り登録ができます。

[価格チェックの詳細ガイド](docs/guide/price-check.md)

### メイン画面のトレード支援

| タブ・機能 | できること |
| --- | --- |
| [通貨相場](docs/guide/dictionary-and-currency.md#通貨相場) | よく使う通貨を登録し、1 個あたりの価格と推移を確認 |
| [保存・履歴](docs/guide/saved-trades.md) | 保存した条件や履歴から再検索。定期巡回を有効にすると約 60 秒ごとに 1 件ずつ検索し、新着や目標価格以下の出品を確認 |
| [辞書検索](docs/guide/dictionary-and-currency.md#辞書検索) | アイテム・Mod・通貨を日英どちらからでも引いて公式 Trade で検索 |
| [ウィスパーとミニ通知バー](docs/guide/whisper.md) | `Client.txt` の取引ウィスパーとスタッシュ位置を表示し、定型返信や最前面のミニ通知を利用 |

`Client.txt` の監視と疑似ライブサーチ（定期巡回）は毎回の起動時に OFF です。使うときに各タブで有効にします。疑似ライブサーチは非リアルタイムで、WebSocket は使いません。

### 設定と不具合報告

- 表示言語とホットキー、「藍墨」を含む内蔵 5 種またはカスタムのテーマ、フォントと文字サイズを変更できます。更新確認も設定から行えます。
- データは通常 `%LOCALAPPDATA%\Faustx` に保存します。
- 不具合を報告するときは、「設定 → システム」で「診断情報を保存」を押し、内容を確認してから GitHub Issue に手動で添付します。診断情報の自動送信はありません。

[設定・カスタマイズ・診断ガイド](docs/guide/settings.md)

## 規約遵守（Grinding Gear Games Developer Policy）

- ゲームプロセスと独立して動作し、ゲームメモリの読み取り・書き換え、コード注入、パケット傍受は行いません。
- ゲームへのキー入力は、アイテムをコピーする価格チェックと、ボタンやホットキーでユーザーが実行するチャット操作に限ります。チャットの直接送信は 1 操作につき 1 件で、既定は「コピーのみ」です。
- 出品の検索・取得は公式 Trade サイトの経路を使い、応答のレート制限・再試行間隔に加えてアプリ側でも連続送信のペースを制御します。この経路は公開開発者 API リファレンスの掲載対象外です。疑似ライブサーチ（定期巡回）を有効にすると、公式 Trade を約60秒ごとに1件ずつ巡回検索します。WebSocket は使いません。[GGG API Reference](https://www.pathofexile.com/developer/docs/reference)

Faustx は非公式ツールです。Grinding Gear Games との提携、同社による承認・推奨はありません。

---

## 開発者向け情報

### ワークスペース構成

| クレート | 役割 |
| --- | --- |
| `faustx-app` | オーバーレイとトレード UI（Rust / GPUI + gpui-component） |
| `faustx-core` | アイテム解析、公式 Trade、相場、保存トレード |
| `faustx-data` | 日英辞書とクロス言語検索 |
| `faustx-win32` | トレイ、ホットキー、クリップボード、ゲーム検知、ログ監視 |
| `faustx-mcp` | 解析・辞書・相場・保存トレードを公開する stdio サーバー |

### ビルドと実行

Windows の MSVC ツールチェーンを使用します。通常起動は `cargo run -p faustx-app` です。開発・テストビルド（`[profile.dev]`）は行番号テーブルのみ・インクリメンタル無効（依存クレートはデバッグ情報なし）として `target/` の肥大化を抑えています。

| オプション | 用途 |
| --- | --- |
| `--show` | メイン画面を表示 |
| `--price-check` | 価格チェック画面を直接表示 |
| `--tray` | 今回は画面を開かずにタスクトレイに常駐 |
| `--console` | 親コンソールにもログを出力 |
| `--self-test` | ウィンドウとホットキーのセルフテストを実行して終了 |

アプリのオプションは Cargo の `--` の後に渡します。セルフテストは `cargo run --release -p faustx-app -- --self-test` で実行できます。`FAUSTX_LOG` でログレベルを上書きできます。[起動オプション・ログ・セルフテスト](docs/guide/settings.md#開発時のコンソールとセルフテスト)

### 検証・テスト

ローカルでは `pwsh -File scripts/verify.ps1` で fmt・Clippy・全テスト・セルフテストを実行します。`cargo-sweep` を導入済みの場合は、検証後に今回使わなかった `target/` の古い成果物を掃除します（導入は `cargo install cargo-sweep`、掃除を省く場合は `-NoSweep`）。

[Windows CI](.github/workflows/ci.yml) は main への push とプルリクエスト（ドキュメントのみの変更を除く）で次を実行します（CI 上では依存クレートの `opt-level=0` を指定してビルド時間を短縮しています）。

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --workspace --bins
```

- プロパティテストは通常のテストに含まれ、単独では `cargo test --workspace prop_` で実行できます。テスト専用依存の `proptest` は各性質を既定で 256 ケース検証します。ケース数は `PROPTEST_CASES`、再現用シードは `PROPTEST_RNG_SEED` で指定できます。[proptest 設定](https://proptest-rs.github.io/proptest/proptest/tutorial/config.html)
- 失敗入力は自動縮小され、`crates/*/proptest-regressions/`（`tests/` の統合テストはその下の `integration/`）に保存されます。保存済みシードは通常のテストで再実行されます。原因を確認し、修正と一緒にシードも管理します。
- 辞書照合の回帰テストには、報告されたアビスジュエルと追い剥ぎの詳細コピー、必要な辞書データを同梱しています。UI の配置・ホバー操作と OS の実動作は、既存テストと `--self-test` で確認します。
- `pwsh -File scripts/prune-worktrees.ps1` でマージ済み・変更なしの worktree を確認し、`-Apply` で削除できます。ブランチ先頭が main と同じものや実行中プロセスが使用中のものは対象外で、ブランチは残ります。

### MCP サーバー

`cargo build -p faustx-mcp` で stdio サーバーをビルドできます。クライアント設定例と全 10 ツールの使い方は [MCP サーバーガイド](docs/mcp.md) を参照してください。

### リリース・クラッシュ解析

配布 ZIP の作成、シンボルの保管、クラッシュ記録の解析は [Windows リリース手順](docs/release.md) を参照してください。

## ライセンス・ポリシー

`MIT OR Apache-2.0` のデュアルライセンスで提供します。[MIT License](LICENSE-MIT) · [Apache License, Version 2.0](LICENSE-APACHE)

- サードパーティクレートと公開データの出典: [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)
- コード署名・プライバシーポリシー: [CODE_SIGNING_POLICY.md](CODE_SIGNING_POLICY.md)
- セキュリティ・脆弱性報告: [SECURITY.md](SECURITY.md)
