# Faustx

Path of Exile 1 / Path of Exile 2 向けの、超軽量・日英両対応 Rust 製トレード支援ツール（Windows 向け）。

## コンセプト

- **超軽量な常駐**：待機中はタスクトレイ＋グローバルホットキー監視のみで最小フットプリントを維持
- **PoE1 / PoE2 両対応**：起動中のゲームクライアントを自動判別し、統一アーキテクチャで処理
- **日本語 / 英語 両対応**：クリップボード入力の自動言語判定・UI言語切替・クロス言語検索（例：日本語コピー → 英語公式Trade検索）
- **トレード特化**：高速プライスチェック、Currency Exchange 相場確認、保存トレード管理、ウィスパー補助など、トレードに必要な機能群に絞って拡張可能な構成
- **ネイティブ GPU UI**：`GPUI + gpui-component` を採用（WebView 不使用）

## 設計・ロードマップ

詳細は [docs/architecture.md](docs/architecture.md) を参照してください。

## Milestone 1 のオーバーレイ

- **プライスチェック**では手動コピーした日英アイテムを解析し、レアリティ、アイテムレベル、状態、Mod を表示します。Mod と Pseudo の採否や下限マージンを調整し、条件を保存できます。選択中のゲームとリーグの公式 Trade ページをブラウザで開けます。
- **英日クロス検索**では日英のアイテム名、Mod、通貨を検索し、日本語と英語を並べて表示します。同梱辞書とローカルの `catalog.json` を利用できます。
- **Currency Exchange 相場**では公開データの直近 1 完了時間を取得します。PoE 1 は Chaos、PoE 2 は Exalted を基準に Divine などのレートを表示します。換算フォームには日英の通貨名を入力できます。リーグ更新では同じ公開データに現れたリーグを取得し、初期値は `Standard` です。

アプリ内の公式 Trade 検索・出品取得・リーグ一覧取得・公式日英辞書同期は、レート制限とキャッシュを利用して動作します。

## 起動方法

Windows の MSVC ツールチェーンを使用します。

```powershell
cargo run -p faustx-app
cargo run -p faustx-app -- --show
cargo run --release -p faustx-app -- --self-test
```

- 通常起動ではトレイに常駐します。`Ctrl+Alt+Space` またはトレイの左クリックで表示を切り替えます。既定キーが競合した場合は `Ctrl+Alt+Shift+Space` を試し、有効なキーを起動ログとトレイのツールチップに表示します。ホットキーで開いたときは、クリップボードを一度読み取り、PoE アイテムのテキストをプライスチェックに表示します。
- `--show` は起動直後からオーバーレイを表示します。トレイの右クリックメニューからメモリの再計測と終了ができます。オーバーレイを閉じると HWND を破棄し、Windows が許可する範囲で直前のウィンドウにフォーカスを戻します。
- 上部の「Faustx」タイトルやボタン横の余白をドラッグすると、オーバーレイを移動できます。常駐中は閉じても位置を記憶し、画面外になった場合は中央に表示します。
- `--self-test` はトレイとホットキーの初期化、枠なし最前面、閉じた後の HWND 破棄を確認して自動終了します。各状態の Working Set、Private Bytes、1 論理 CPU 基準の使用率を出力します。自動検証ではアプリ用データディレクトリへのアクセスが発生しません。

通常起動時のデータは `%LOCALAPPDATA%\Faustx` に保存します。環境変数が取得できない場合はカレントディレクトリ配下の `.dev-user-data\Faustx` を使います。辞書または保存トレードの読み込みに失敗した場合は同梱辞書または空のストアに切り替え、フッタに警告を表示します。

## 開発時の検証

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build -p faustx-app
cargo build --release -p faustx-app
cargo run --release -p faustx-app -- --self-test
```

## 規約遵守（Grinding Gear Games Developer Policy）

Faustx はゲームプロセスとは独立して動作し、ゲームメモリの読み取り・書き換え、コード注入、パケット傍受、自動操作は一切行いません。すべての検索・送信操作はユーザーの明示的な手動操作を起点とします。

Faustx は Grinding Gear Games と提携しておらず、同社の承認・推奨を受けていません。
